//! Patch apply / rollback. Two edit formats agents actually emit:
//! 1. Unified diffs (git style, incl. new/deleted files).
//! 2. Exact search/replace anchors (aider's dominant format idea).
//! Safety: path-escape guard, context verification with offset
//! search ("fuzz" by relocation, never by ignoring context),
//! all-or-nothing multi-file apply, in-memory backup journal with
//! explicit `rollback()`.

use crate::error::{io, CodeError, Result};
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatchLine {
    Context(String),
    Add(String),
    Remove(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    pub old_start: usize, // 1-based
    pub old_count: usize,
    pub new_start: usize,
    pub new_count: usize,
    pub lines: Vec<PatchLine>,
    /// `\ No newline at end of file` followed an old-side line.
    pub old_no_newline: bool,
    /// `\ No newline at end of file` followed a new-side line.
    pub new_no_newline: bool,
}

/// What kind of file entry a diff section describes. Pure renames,
/// copies, mode changes and binary entries carry no hunks, so the
/// kind cannot be inferred from hunks alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FilePatchKind {
    #[default]
    Content,
    Rename,
    Copy,
    Binary,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePatch {
    /// None => file creation (/dev/null source).
    pub old_path: Option<String>,
    /// None => file deletion.
    pub new_path: Option<String>,
    pub hunks: Vec<Hunk>,
    pub kind: FilePatchKind,
    /// An `old mode`/`new mode` header was present. A complete pair
    /// is applied on Unix (100644/100755) and is a no-op on Windows;
    /// an incomplete pair or an unsupported mode fails closed.
    pub mode_change: bool,
    /// The effective new mode is 100755 (`new file mode 100755` or
    /// `new mode 100755`): the file must end up executable.
    /// Ignoring it silently produced a non-executable script.
    pub executable: bool,
    /// Git mode before the patch, as an octal value (`0o100644`,
    /// `0o100755`, `0o120000`, ...), from `old mode` or
    /// `deleted file mode`. None when the diff carries no old mode.
    pub old_mode: Option<u32>,
    /// Git mode after the patch, same encoding, from `new mode` or
    /// `new file mode`. Only 100644/100755 are applied; anything
    /// else (symlink 120000, gitlink 160000) fails closed.
    pub new_mode: Option<u32>,
}

impl FilePatch {
    fn new() -> Self {
        FilePatch {
            old_path: None, new_path: None, hunks: vec![],
            kind: FilePatchKind::Content, mode_change: false, executable: false,
            old_mode: None, new_mode: None,
        }
    }
    fn is_meaningful(&self) -> bool {
        self.old_path.is_some() || self.new_path.is_some()
            || !self.hunks.is_empty() || self.kind != FilePatchKind::Content
            || self.mode_change || self.executable
            || self.old_mode.is_some() || self.new_mode.is_some()
    }
}

fn strip_prefix(p: &str) -> Option<String> {
    let p = p.trim().trim_matches('"');
    if p == "/dev/null" {
        return None;
    }
    let p = p.strip_prefix("a/").or_else(|| p.strip_prefix("b/")).unwrap_or(p);
    // Drop trailing tab+timestamp some diff tools append.
    let p = p.split('\t').next().unwrap_or(p);
    Some(p.to_string())
}

fn parse_range(s: &str) -> (usize, usize) {
    // "-12,3" / "+12" (leading sign already present). Strip the
    // first *char*, not byte: a malformed LLM diff header such as
    // "@@ اا بب @@" must parse to (0, 1), not panic on a
    // non-char-boundary slice.
    let s = s.char_indices().nth(1).map_or("", |(i, _)| &s[i..]);
    match s.split_once(',') {
        Some((a, b)) => (a.parse().unwrap_or(0), b.parse().unwrap_or(0)),
        None => (s.parse().unwrap_or(0), 1),
    }
}

/// Best-effort `a/<old> b/<new>` split of a `diff --git` line. Only
/// used when no `---`/`+++` or rename/copy headers follow (empty-file
/// creation/deletion, mode-only and binary entries); those headers,
/// when present, overwrite these tentative paths. Paths containing
/// " b/" are inherently ambiguous here and git quotes unusual paths,
/// in which case this returns None and the explicit headers decide.
fn diff_git_paths(rest: &str) -> Option<(String, String)> {
    let rest = rest.strip_prefix("a/")?;
    let idx = rest.find(" b/")?;
    Some((rest[..idx].to_string(), rest[idx + 3..].to_string()))
}

fn note_no_newline(h: &mut Hunk) {
    match h.lines.last() {
        Some(PatchLine::Add(_)) => h.new_no_newline = true,
        Some(PatchLine::Remove(_)) => h.old_no_newline = true,
        Some(PatchLine::Context(_)) => {
            h.old_no_newline = true;
            h.new_no_newline = true;
        }
        None => {}
    }
}

/// Parse the mode token of a git mode header (`100644`, `100755`,
/// `120000`, ...) as the octal value it denotes. A malformed token
/// is an error, never a silently dropped chmod.
fn parse_git_mode(raw: &str, prefix: &str) -> Result<u32> {
    let tok = raw[prefix.len()..].trim();
    u32::from_str_radix(tok, 8).map_err(|_| CodeError::InvalidInput(format!(
        "malformed git mode in header: {raw}")))
}

pub fn parse_unified_diff(diff: &str) -> Result<Vec<FilePatch>> {
    let mut files: Vec<FilePatch> = Vec::new();
    let mut cur: Option<FilePatch> = None;
    let mut hunk: Option<Hunk> = None;
    let flush_hunk = |cur: &mut Option<FilePatch>, hunk: &mut Option<Hunk>| {
        if let (Some(c), Some(h)) = (cur.as_mut(), hunk.take()) {
            c.hunks.push(h);
        }
    };
    let finish = |cur: &mut Option<FilePatch>, files: &mut Vec<FilePatch>| {
        if let Some(c) = cur.take() {
            if c.is_meaningful() {
                files.push(c);
            }
        }
    };
    for raw in diff.lines() {
        // Inside an unsatisfied hunk every line is content, even one
        // that looks like a file header: removing the line "-- old"
        // produces "--- old" and adding "++ new" produces "+++ new".
        // Header checks must wait until the hunk's declared old/new
        // counts are fulfilled, or such a patch is split into bogus
        // extra files and the real edit is lost.
        if let Some(h) = hunk.as_mut() {
            let old_seen = h.lines.iter().filter(|l| !matches!(l, PatchLine::Add(_))).count();
            let new_seen = h.lines.iter().filter(|l| !matches!(l, PatchLine::Remove(_))).count();
            if old_seen < h.old_count || new_seen < h.new_count {
                if raw.starts_with('\\') {
                    note_no_newline(h);
                    continue; // "\ No newline at end of file"
                }
                let (tag, rest) = if raw.is_empty() {
                    (' ', "")
                } else {
                    let tag = raw.chars().next().unwrap();
                    (tag, &raw[tag.len_utf8()..])
                };
                match tag {
                    ' ' => h.lines.push(PatchLine::Context(rest.to_string())),
                    '+' => h.lines.push(PatchLine::Add(rest.to_string())),
                    '-' => h.lines.push(PatchLine::Remove(rest.to_string())),
                    _ => {}
                }
                continue;
            }
        }
        if let Some(rest) = raw.strip_prefix("diff --git ") {
            flush_hunk(&mut cur, &mut hunk);
            finish(&mut cur, &mut files);
            let mut fp = FilePatch::new();
            if let Some((old, new)) = diff_git_paths(rest.trim()) {
                fp.old_path = Some(old);
                fp.new_path = Some(new);
            }
            cur = Some(fp);
            continue;
        }
        // Extended git headers (rename/copy/mode/binary). These are
        // the only description of a pure rename/copy, an empty-file
        // creation/deletion, a mode-only change or a binary entry.
        {
            let mut handled = true;
            if cur.is_none() {
                cur = Some(FilePatch::new());
            }
            let c = cur.as_mut().unwrap();
            if let Some(p) = raw.strip_prefix("rename from ") {
                c.kind = FilePatchKind::Rename;
                c.old_path = Some(p.trim().to_string());
            } else if let Some(p) = raw.strip_prefix("rename to ") {
                c.kind = FilePatchKind::Rename;
                c.new_path = Some(p.trim().to_string());
            } else if let Some(p) = raw.strip_prefix("copy from ") {
                c.kind = FilePatchKind::Copy;
                c.old_path = Some(p.trim().to_string());
            } else if let Some(p) = raw.strip_prefix("copy to ") {
                c.kind = FilePatchKind::Copy;
                c.new_path = Some(p.trim().to_string());
            } else if raw.starts_with("old mode ") {
                c.mode_change = true;
                c.old_mode = Some(parse_git_mode(raw, "old mode ")?);
            } else if raw.starts_with("new mode ") {
                c.mode_change = true;
                let mode = parse_git_mode(raw, "new mode ")?;
                c.new_mode = Some(mode);
                c.executable = mode == 0o100755;
            } else if raw.starts_with("new file mode ") {
                let mode = parse_git_mode(raw, "new file mode ")?;
                c.new_mode = Some(mode);
                c.executable = mode == 0o100755;
                // Empty-file creation has no ---/+++; the tentative
                // diff --git paths are equal, so creation is old=None.
                if c.old_path.is_some() && c.old_path == c.new_path {
                    c.old_path = None;
                }
            } else if raw.starts_with("deleted file mode ") {
                c.old_mode = Some(parse_git_mode(raw, "deleted file mode ")?);
                if c.old_path.is_some() && c.old_path == c.new_path {
                    c.new_path = None;
                }
            } else if raw.starts_with("Binary files ") || raw == "GIT binary patch" {
                c.kind = FilePatchKind::Binary;
            } else {
                handled = false;
            }
            if handled {
                continue;
            }
        }
        if let Some(p) = raw.strip_prefix("--- ") {
            // A --- after hunks of a previous file (no diff --git) starts a new file.
            if cur.as_ref().map(|c| !c.hunks.is_empty()).unwrap_or(false) || hunk.is_some() {
                flush_hunk(&mut cur, &mut hunk);
                finish(&mut cur, &mut files);
            }
            if cur.is_none() {
                cur = Some(FilePatch::new());
            }
            if let Some(c) = cur.as_mut() {
                c.old_path = strip_prefix(p);
            }
            continue;
        }
        if let Some(p) = raw.strip_prefix("+++ ") {
            if cur.is_none() {
                cur = Some(FilePatch::new());
            }
            if let Some(c) = cur.as_mut() {
                c.new_path = strip_prefix(p);
            }
            continue;
        }
        if raw.starts_with("@@") {
            flush_hunk(&mut cur, &mut hunk);
            let parts: Vec<&str> = raw.split_whitespace().collect();
            if parts.len() < 3 {
                return Err(CodeError::InvalidInput(format!("bad hunk header: {raw}")));
            }
            let (old_start, old_count) = parse_range(parts[1]);
            let (new_start, new_count) = parse_range(parts[2]);
            hunk = Some(Hunk { old_start, old_count, new_start, new_count, lines: vec![],
                old_no_newline: false, new_no_newline: false });
            continue;
        }
        if let Some(h) = hunk.as_mut() {
            if raw.starts_with('\\') {
                note_no_newline(h);
                continue; // "\ No newline at end of file"
            }
            // Stop collecting once hunk counts are satisfied.
            let old_seen = h.lines.iter().filter(|l| !matches!(l, PatchLine::Add(_))).count();
            let new_seen = h.lines.iter().filter(|l| !matches!(l, PatchLine::Remove(_))).count();
            if old_seen >= h.old_count && new_seen >= h.new_count {
                continue;
            }
            let (tag, rest) = if raw.is_empty() {
                (' ', "")
            } else {
                // len_utf8, not 1: a hunk line starting with a
                // multibyte char (malformed diff) must be ignored
                // by the match below, not panic on &raw[1..].
                let tag = raw.chars().next().unwrap();
                (tag, &raw[tag.len_utf8()..])
            };
            match tag {
                ' ' => h.lines.push(PatchLine::Context(rest.to_string())),
                '+' => h.lines.push(PatchLine::Add(rest.to_string())),
                '-' => h.lines.push(PatchLine::Remove(rest.to_string())),
                _ => {}
            }
        }
    }
    flush_hunk(&mut cur, &mut hunk);
    finish(&mut cur, &mut files);
    if files.is_empty() {
        return Err(CodeError::InvalidInput("no file patches found in diff".into()));
    }
    Ok(files)
}

/// Resolve `rel` under `root`, rejecting absolute paths, `..`, and
/// any symlink component under `root` (a lexical check alone let
/// `link/secret.txt` read/write/delete outside the root, since the
/// later fs calls follow symlinks). The root itself may be a symlink
/// (e.g. a temp dir); only components below it are checked. This is
/// a check-then-use guard, not openat2/O_NOFOLLOW TOCTOU-proofing.
pub fn safe_join(root: &Path, rel: &str) -> Result<PathBuf> {
    let p = Path::new(rel);
    if p.is_absolute() {
        return Err(CodeError::PathEscape(rel.to_string()));
    }
    let mut out = root.to_path_buf();
    for comp in p.components() {
        match comp {
            Component::Normal(c) => {
                out.push(c);
                if std::fs::symlink_metadata(&out)
                    .map(|m| m.file_type().is_symlink())
                    .unwrap_or(false)
                {
                    return Err(CodeError::PathEscape(rel.to_string()));
                }
            }
            Component::CurDir => {}
            _ => return Err(CodeError::PathEscape(rel.to_string())),
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, Default)]
pub struct PatchOptions {
    pub dry_run: bool,
    /// Max lines to search around the stated position for context.
    pub max_offset: usize,
}
impl PatchOptions {
    pub fn new() -> Self {
        PatchOptions { dry_run: false, max_offset: 50 }
    }
}

/// How to undo one touched path.
#[derive(Debug, Clone)]
enum Backup {
    /// The patch created it; rollback removes it.
    Created,
    /// Restore pre-patch bytes and the exact pre-patch unix mode.
    Restore { bytes: Vec<u8>, mode: Option<u32> },
    /// Mode-only change: content was never rewritten, so rollback
    /// only restores the exact pre-patch unix mode. Keeping this
    /// separate means a mode-only patch never has to read (or
    /// rewrite) a binary, huge or unreadable file.
    ModeOnly { mode: Option<u32> },
}

/// One applied (or dry-run) change, with everything needed to undo.
#[derive(Debug, Clone)]
pub struct AppliedPatch {
    pub changed: Vec<String>,
    pub created: Vec<String>,
    pub deleted: Vec<String>,
    backups: Vec<(String, Backup)>,
    pub dry_run: bool,
}

impl AppliedPatch {
    /// Restore every touched file to its pre-patch bytes and mode
    /// (or remove files the patch created). Idempotent enough for
    /// agent retry.
    pub fn rollback(&self, root: &Path) -> Result<()> {
        if self.dry_run {
            return Ok(());
        }
        for (rel, backup) in &self.backups {
            let full = safe_join(root, rel)?;
            match backup {
                Backup::Restore { bytes, mode } => {
                    if let Some(parent) = full.parent() {
                        std::fs::create_dir_all(parent).map_err(|e| io(parent, e))?;
                    }
                    std::fs::write(&full, bytes).map_err(|e| io(&full, e))?;
                    set_mode(&full, *mode)?;
                }
                Backup::ModeOnly { mode } => {
                    // The file may not have been reached yet when a
                    // later plan failed; restoring its (unchanged)
                    // mode is still correct. If it is gone, there
                    // is no mode left to restore.
                    if full.exists() {
                        set_mode(&full, *mode)?;
                    }
                }
                Backup::Created => {
                    let _ = std::fs::remove_file(&full);
                }
            }
        }
        Ok(())
    }
}

#[cfg(unix)]
fn file_mode(path: &Path) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).ok().map(|m| m.permissions().mode() & 0o7777)
}
#[cfg(not(unix))]
fn file_mode(_path: &Path) -> Option<u32> { None }

/// Apply a unix permission mode. On Windows the executable bit
/// does not exist, so this is a no-op that never errors: a patch
/// carrying 100644/100755 must still apply there. On Unix a failed
/// chmod is an error, not a silently dropped mode change.
#[cfg(unix)]
fn set_mode(path: &Path, mode: Option<u32>) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if let Some(m) = mode {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(m))
            .map_err(|e| io(path, e))?;
    }
    Ok(())
}
#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: Option<u32>) -> Result<()> { Ok(()) }

/// Map a git mode to the unix permissions to apply. Only regular
/// files are supported (100644/100755); symlink (120000), gitlink
/// (160000) and anything else fail closed with an explicit error
/// instead of being turned into a regular file with a wrong mode.
fn git_perm(mode: Option<u32>, shown: &str) -> Result<Option<u32>> {
    match mode {
        None => Ok(None),
        Some(0o100644) => Ok(Some(0o644)),
        Some(0o100755) => Ok(Some(0o755)),
        Some(m) => Err(CodeError::InvalidInput(format!(
            "unsupported git mode {m:o} for {shown}; only 100644/100755 regular files are supported"))),
    }
}

fn apply_hunks(path: &str, original: &str, hunks: &[Hunk], max_offset: usize) -> Result<String> {
    let mut trailing_nl = original.ends_with('\n') || original.is_empty();
    let mut lines: Vec<String> = original.lines().map(|s| s.to_string()).collect();
    let mut shift: isize = 0;
    // Smallest old_start the next hunk may claim: hunks must be
    // sorted and non-overlapping in old-file coordinates, or a later
    // hunk can silently re-edit an earlier hunk's output.
    let mut min_old_start = 0usize;
    for (hi, h) in hunks.iter().enumerate() {
        let old_block: Vec<&str> = h.lines.iter().filter_map(|l| match l {
            PatchLine::Context(s) | PatchLine::Remove(s) => Some(s.as_str()),
            PatchLine::Add(_) => None,
        }).collect();
        let new_block: Vec<String> = h.lines.iter().filter_map(|l| match l {
            PatchLine::Context(s) | PatchLine::Add(s) => Some(s.clone()),
            PatchLine::Remove(_) => None,
        }).collect();
        // A truncated or count-lying hunk must fail closed: applying
        // the lines that happen to be present silently drops the rest
        // of the declared edit.
        if old_block.len() != h.old_count || new_block.len() != h.new_count {
            return Err(CodeError::InvalidInput(format!(
                "hunk {hi} in {path} declares -{},{} +{},{} but carries {} old / {} new lines",
                h.old_start, h.old_count, h.new_start, h.new_count,
                old_block.len(), new_block.len())));
        }
        if (h.old_count > 0 && h.old_start == 0) || (h.new_count > 0 && h.new_start == 0) {
            return Err(CodeError::InvalidInput(format!(
                "hunk {hi} in {path} has a zero start with a non-zero count")));
        }
        if h.old_start < min_old_start {
            return Err(CodeError::InvalidInput(format!(
                "hunk {hi} in {path} overlaps or precedes an earlier hunk")));
        }
        min_old_start = min_old_start.max(h.old_start.saturating_add(h.old_count));
        // i128 math: a huge old_start cast to isize wraps negative
        // and used to relocate the hunk to the top of the file.
        let stated = h.old_start as i128 - 1 + shift as i128;
        if stated > lines.len() as i128 + max_offset as i128 {
            return Err(CodeError::ContextMismatch {
                path: path.to_string(), hunk: hi,
                detail: format!("stated line {} is past end of file", h.old_start),
            });
        }
        let expected = stated.max(0) as usize;
        // Pure insertion (old_count == 0): insert after old_start line.
        let insert_at = if h.old_count == 0 {
            Some((h.old_start as i128 + shift as i128)
                .clamp(0, lines.len() as i128) as usize)
        } else {
            // Find context match at/near expected position.
            let matches_at = |at: usize| -> bool {
                at + old_block.len() <= lines.len()
                    && old_block.iter().enumerate().all(|(i, s)| lines[at + i] == *s)
            };
            if matches_at(expected) {
                Some(expected)
            } else {
                let mut found = None;
                for delta in 1..=max_offset {
                    if expected >= delta && matches_at(expected - delta) {
                        found = Some(expected - delta);
                        break;
                    }
                    if matches_at(expected + delta) {
                        found = Some(expected + delta);
                        break;
                    }
                }
                found
            }
        };
        let at = insert_at.ok_or_else(|| CodeError::ContextMismatch {
            path: path.to_string(),
            hunk: hi,
            detail: format!("expected {:?} near line {}", old_block.first().unwrap_or(&""), h.old_start),
        })?;
        let remove_n = if h.old_count == 0 { 0 } else { old_block.len() };
        let new_len = new_block.len();
        lines.splice(at..at + remove_n, new_block.iter().cloned());
        shift += new_len as isize - remove_n as isize;
        // Honour "\ No newline at end of file" when this hunk reaches
        // EOF: the marker on the new side removes the trailing
        // newline, a marker only on the old side (with new lines
        // present) means the file gains one.
        if at + new_len == lines.len() {
            if h.new_no_newline {
                trailing_nl = false;
            } else if h.old_no_newline && new_len > 0 {
                trailing_nl = true;
            }
        }
    }
    // Preserve the file's line-ending style: rewriting a CRLF
    // (Windows) file as LF makes every line look changed.
    let eol = if original.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out = lines.join(eol);
    if trailing_nl && !out.is_empty() {
        out.push_str(eol);
    }
    Ok(out)
}

/// Patching is line-based text surgery. Refuse non-UTF-8 files
/// instead of rewriting them through a lossy conversion, which
/// silently replaced every invalid byte with U+FFFD.
fn utf8_text(path: &str, bytes: Vec<u8>) -> Result<String> {
    String::from_utf8(bytes).map_err(|_| CodeError::InvalidInput(format!(
        "{path} is not valid UTF-8; refusing a lossy rewrite")))
}

/// Apply a unified diff all-or-nothing. On any failure mid-write,
/// already-written files are restored from the backup journal.
pub fn apply_patch(root: &Path, diff: &str, opts: &PatchOptions) -> Result<AppliedPatch> {
    let max_offset = if opts.max_offset == 0 { 50 } else { opts.max_offset };
    let file_patches = parse_unified_diff(diff)?;
    // Phase 1: compute new contents, verify all context. No writes.
    // kind: 0 = changed in place (new_content None means a
    // mode-only chmod, content untouched), 1 = created,
    // 2 = deleted (new_content None means remove the file).
    struct Plan { rel: String, new_content: Option<Vec<u8>>, existed: bool, kind: u8,
                  mode: Option<u32> }
    let mut plans: Vec<Plan> = Vec::new();
    let mut backups: Vec<(String, Backup)> = Vec::new();
    for fp in &file_patches {
        let shown = fp.new_path.clone().or_else(|| fp.old_path.clone())
            .unwrap_or_default();
        if fp.kind == FilePatchKind::Binary {
            return Err(CodeError::InvalidInput(format!(
                "binary patch for {shown} is not supported")));
        }
        // Mode headers: an `old mode`/`new mode` pair must be
        // complete, and every mode the diff names must be a regular
        // file mode this crate can apply (100644/100755). Anything
        // else fails closed here, before any file is touched,
        // rather than silently dropping the chmod. On Windows the
        // validated mode is a no-op at write time, never an error.
        if fp.mode_change && (fp.old_mode.is_none() || fp.new_mode.is_none()) {
            return Err(CodeError::InvalidInput(format!(
                "incomplete mode change for {shown}: old mode and new mode must appear together")));
        }
        git_perm(fp.old_mode, &shown)?;
        let target_mode = git_perm(fp.new_mode, &shown)?;
        // Mode-only change: same path, no hunks, complete mode
        // pair. Apply just the chmod; content bytes are neither
        // read nor rewritten, so this also works for binary or
        // unreadable files. Rollback restores the exact mode the
        // file had before, whatever the header claimed.
        if fp.mode_change && fp.hunks.is_empty()
            && fp.kind != FilePatchKind::Copy
            && fp.old_path.is_some() && fp.old_path == fp.new_path
        {
            let rel = fp.old_path.clone().unwrap();
            let full = safe_join(root, &rel)?;
            let meta = std::fs::metadata(&full).map_err(|e| io(&full, e))?;
            if !meta.is_file() {
                return Err(CodeError::InvalidInput(format!(
                    "mode change target is not a regular file: {rel}")));
            }
            backups.push((rel.clone(), Backup::ModeOnly { mode: file_mode(&full) }));
            plans.push(Plan { rel, new_content: None, existed: true, kind: 0,
                mode: target_mode });
            continue;
        }
        match (&fp.old_path, &fp.new_path) {
            (None, Some(new)) => {
                if fp.mode_change {
                    return Err(CodeError::InvalidInput(format!(
                        "mode change on created file {new}; use new file mode")));
                }
                let full = safe_join(root, new)?;
                if full.exists() {
                    return Err(CodeError::InvalidInput(format!("create target exists: {new}")));
                }
                // A creation hunk may only add lines; a context or
                // remove line means the diff does not describe a new
                // file and must not be silently turned into content.
                if fp.hunks.iter().flat_map(|h| &h.lines)
                    .any(|l| !matches!(l, PatchLine::Add(_)))
                {
                    return Err(CodeError::InvalidInput(format!(
                        "create patch for {new} contains non-add lines"
                    )));
                }
                let content = apply_hunks(new, "", &fp.hunks, max_offset)?;
                backups.push((new.clone(), Backup::Created));
                // `new file mode 100755` creates an executable
                // script; 100644 is applied exactly too, so the
                // result does not depend on the process umask. A
                // plain creation with no mode header keeps the
                // default mode (target_mode is None).
                plans.push(Plan { rel: new.clone(), new_content: Some(content.into_bytes()),
                    existed: false, kind: 1, mode: target_mode });
            }
            (Some(old), None) => {
                if fp.mode_change || fp.new_mode.is_some() {
                    return Err(CodeError::InvalidInput(format!(
                        "mode change on deleted file {old}")));
                }
                let full = safe_join(root, old)?;
                let bytes = std::fs::read(&full).map_err(|e| io(&full, e))?;
                // Verify deletion hunks match AND cover the whole
                // file before deleting: previously a hunk removing
                // only the first line deleted the unverified rest.
                let text = utf8_text(old, bytes.clone())?;
                let remaining = apply_hunks(old, &text, &fp.hunks, max_offset)?;
                if !remaining.is_empty() {
                    return Err(CodeError::InvalidInput(format!(
                        "delete patch for {old} does not cover the whole file"
                    )));
                }
                let src_mode = file_mode(&full);
                backups.push((old.clone(), Backup::Restore { bytes, mode: src_mode }));
                plans.push(Plan { rel: old.clone(), new_content: None, existed: true, kind: 2, mode: None });
            }
            (Some(old), Some(new)) => {
                // Rename/copy onto an existing file must fail closed
                // like create does: otherwise phase 2 silently
                // overwrites the target and rollback deletes it (its
                // backup is recorded as "did not exist"), losing its
                // contents. A copy onto itself is the same hazard.
                if (new != old || fp.kind == FilePatchKind::Copy)
                    && safe_join(root, new)?.exists()
                {
                    return Err(CodeError::InvalidInput(format!(
                        "rename/copy target exists: {new}"
                    )));
                }
                let full = safe_join(root, old)?;
                let bytes = std::fs::read(&full).map_err(|e| io(&full, e))?;
                // No hunks (pure rename/copy, or a rename carrying
                // only a mode pair) moves bytes exactly, binary
                // files included; anything with hunks is text
                // surgery and must be valid UTF-8.
                let content: Vec<u8> = if fp.hunks.is_empty() {
                    bytes.clone()
                } else {
                    let text = utf8_text(old, bytes.clone())?;
                    apply_hunks(old, &text, &fp.hunks, max_offset)?.into_bytes()
                };
                // Rename/copy keep the source mode (an executable
                // script stays executable) unless the diff carries
                // an explicit mode pair, which wins. A same-path
                // edit truncates in place and keeps its mode unless
                // a mode pair says otherwise. Rollback restores the
                // source bytes and its exact prior mode either way.
                let src_mode = file_mode(&full);
                if fp.kind == FilePatchKind::Copy {
                    // Source stays; only the new file needs a backup.
                    backups.push((new.clone(), Backup::Created));
                    plans.push(Plan { rel: new.clone(), new_content: Some(content),
                        existed: false, kind: 1, mode: target_mode.or(src_mode) });
                } else {
                    backups.push((old.clone(),
                        Backup::Restore { bytes, mode: src_mode }));
                    if new != old {
                        backups.push((new.clone(), Backup::Created));
                    }
                    plans.push(Plan { rel: new.clone(), new_content: Some(content),
                        existed: true, kind: 0,
                        mode: if new != old {
                            target_mode.or(src_mode)
                        } else {
                            target_mode
                        } });
                    if new != old {
                        plans.push(Plan { rel: old.clone(), new_content: None,
                            existed: true, kind: 2, mode: None });
                    }
                }
            }
            (None, None) => return Err(CodeError::InvalidInput("patch with no paths".into())),
        }
    }
    // Two entries touching the same path were each computed from the
    // original bytes, so the second write silently discarded the
    // first edit. Fail closed; multiple hunks in one entry are the
    // supported way to edit a file in several places.
    {
        let mut seen = std::collections::HashSet::new();
        for plan in &plans {
            if !seen.insert(plan.rel.clone()) {
                return Err(CodeError::InvalidInput(format!(
                    "patch touches {} more than once; combine its hunks into one entry",
                    plan.rel
                )));
            }
        }
    }
    let mut applied = AppliedPatch {
        changed: plans.iter().filter(|p| p.kind == 0).map(|p| p.rel.clone()).collect(),
        created: plans.iter().filter(|p| p.kind == 1).map(|p| p.rel.clone()).collect(),
        deleted: plans.iter().filter(|p| p.kind == 2).map(|p| p.rel.clone()).collect(),
        backups,
        dry_run: opts.dry_run,
    };
    if opts.dry_run {
        return Ok(applied);
    }
    // Phase 2: write; on any error, roll back everything. Every
    // fallible step goes through the closure: a bare `?` here used
    // to return straight past the rollback, leaving earlier plans
    // (including an applied chmod) in place.
    let write_all = |plans: &[Plan]| -> Result<()> {
        for plan in plans {
            let full = safe_join(root, &plan.rel)?;
            match &plan.new_content {
                Some(content) => {
                    if let Some(parent) = full.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    std::fs::write(&full, content).map_err(|e| io(&full, e))?;
                    set_mode(&full, plan.mode)?;
                }
                // Mode-only change: chmod in place, content
                // untouched. On Windows set_mode is a no-op and
                // this succeeds.
                None if plan.kind == 0 => set_mode(&full, plan.mode)?,
                None => std::fs::remove_file(&full).map_err(|e| io(&full, e))?,
            }
            let _ = plan.existed;
        }
        Ok(())
    };
    if let Err(e) = write_all(&plans) {
        let _ = applied.rollback(root);
        return Err(e);
    }
    applied.dry_run = false;
    Ok(applied)
}

/// Exact search/replace in one file; anchor must occur exactly once.
/// Returns an AppliedPatch that can roll the change back.
pub fn apply_search_replace(
    root: &Path,
    rel: &str,
    search: &str,
    replace: &str,
    dry_run: bool,
) -> Result<AppliedPatch> {
    if search.is_empty() {
        return Err(CodeError::InvalidInput("empty search anchor".into()));
    }
    let full = safe_join(root, rel)?;
    let bytes = std::fs::read(&full).map_err(|e| io(&full, e))?;
    let text = utf8_text(rel, bytes.clone())?;
    // Overlapping occurrences count: "aa" occurs twice in "aaa",
    // but str::matches is non-overlapping and reported one, so the
    // uniqueness guarantee was false.
    let step = search.chars().next().map_or(1, |c| c.len_utf8());
    let mut count = 0usize;
    let mut from = 0usize;
    while let Some(idx) = text[from..].find(search) {
        count += 1;
        from += idx + step;
    }
    if count != 1 {
        return Err(CodeError::AnchorCount { path: rel.to_string(), count });
    }
    if !dry_run {
        std::fs::write(&full, text.replacen(search, replace, 1)).map_err(|e| io(&full, e))?;
    }
    Ok(AppliedPatch {
        changed: vec![rel.to_string()],
        created: vec![],
        deleted: vec![],
        backups: vec![(rel.to_string(),
            Backup::Restore { bytes, mode: file_mode(&full) })],
        dry_run,
    })
}


#[cfg(test)]
mod symlink_tests {
    #[cfg(unix)]
    use super::*;
    #[test]
    #[cfg(unix)]
    fn symlink_component_cannot_escape_root() {
        let base = std::env::temp_dir()
            .join(format!("agent-ext-patch-symlink-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("root");
        let outside = base.join("outside");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.txt"), "ORIGINAL\n").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
        std::os::unix::fs::symlink(outside.join("secret.txt"), root.join("file-link")).unwrap();
        assert!(matches!(
            apply_search_replace(&root, "link/secret.txt", "ORIGINAL", "PWNED", false),
            Err(CodeError::PathEscape(_))));
        assert!(matches!(
            apply_search_replace(&root, "file-link", "ORIGINAL", "PWNED", false),
            Err(CodeError::PathEscape(_))));
        assert_eq!(std::fs::read_to_string(outside.join("secret.txt")).unwrap(), "ORIGINAL\n");
        let _ = std::fs::remove_dir_all(&base);
    }
}
