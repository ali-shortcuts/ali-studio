//! Ignore-aware directory walk (ripgrep pattern, reimplemented):
//! skip VCS/build/vendor dirs, honour a pragmatic subset of
//! `.gitignore` (names, `*.ext`, `dir/`, `/anchored`, `!negation`
//! is NOT supported — documented limitation), skip binary files.

use std::path::{Path, PathBuf};

pub const SKIP_DIRS: &[&str] = &[
    ".git", ".hg", ".svn", "target", "node_modules", "__pycache__",
    ".venv", "venv", "dist", "build", ".idea", ".vscode", "vendor",
    ".tox", ".mypy_cache", ".pytest_cache",
];

#[derive(Debug, Clone, Default)]
pub struct IgnoreRules {
    /// (anchored to root, pattern). A leading `/` anchors, and so
    /// does any `/` inside the pattern (gitignore rule); a bare
    /// name/glob matches any path segment at any depth.
    patterns: Vec<(bool, String)>,
}

/// Segment-wise glob: `*` stays inside one segment, `**` crosses
/// zero or more segments.
fn match_segments(pat: &[&str], segs: &[&str]) -> bool {
    if pat.is_empty() {
        return segs.is_empty();
    }
    if pat[0] == "**" {
        return (0..=segs.len()).any(|k| match_segments(&pat[1..], &segs[k..]));
    }
    !segs.is_empty() && glob_match(pat[0], segs[0])
        && match_segments(&pat[1..], &segs[1..])
}

impl IgnoreRules {
    pub fn load(root: &Path) -> Self {
        let mut patterns = Vec::new();
        for name in [".gitignore", ".ignore"] {
            if let Ok(text) = std::fs::read_to_string(root.join(name)) {
                for line in text.lines() {
                    // `\#` / `\!` escape a literal leading # / !.
                    let l = if let Some(rest) = line.strip_prefix("\\#")
                        .or_else(|| line.strip_prefix("\\!"))
                    {
                        let mut s = line[1..2].to_string();
                        s.push_str(rest);
                        s
                    } else {
                        let l = line.trim();
                        if l.is_empty() || l.starts_with('#') || l.starts_with('!') {
                            continue;
                        }
                        l.to_string()
                    };
                    let anchored = l.starts_with('/');
                    let p = l.trim_start_matches('/').trim_end_matches('/').to_string();
                    if p.is_empty() {
                        continue;
                    }
                    // Slash inside the pattern anchors it to the root.
                    patterns.push((anchored || p.contains('/'), p));
                }
            }
        }
        IgnoreRules { patterns }
    }

    pub fn is_ignored(&self, rel: &Path) -> bool {
        let rel_s = rel.to_string_lossy().replace('\\', "/");
        let segs: Vec<&str> = rel_s.split('/').filter(|s| !s.is_empty()).collect();
        self.patterns.iter().any(|(anchored, p)| {
            if p.contains('/') {
                // Anchored path glob; matching an ancestor directory
                // ignores everything below it. `*.tar.gz`-style
                // multi-dot suffixes work because the segment glob
                // is a real `*` match, not an extension compare.
                let pat: Vec<&str> = p.split('/').collect();
                (1..=segs.len()).any(|k| match_segments(&pat, &segs[..k]))
            } else if *anchored {
                segs.first().map(|s| glob_match(p, s)).unwrap_or(false)
            } else {
                segs.iter().any(|seg| glob_match(p, seg))
            }
        })
    }
}

/// Read at most `max_bytes` of a file; `None` when it is larger or
/// unreadable. Checking the size only after `fs::read` loaded a
/// multi-GB file into memory despite the caller's cap.
pub(crate) fn read_file_capped(path: &Path, max_bytes: usize) -> Option<Vec<u8>> {
    use std::io::Read;
    if std::fs::metadata(path).map(|m| m.len()).unwrap_or(0) > max_bytes as u64 {
        return None;
    }
    let f = std::fs::File::open(path).ok()?;
    let mut buf = Vec::new();
    f.take((max_bytes as u64).saturating_add(1)).read_to_end(&mut buf).ok()?;
    if buf.len() > max_bytes {
        return None;
    }
    Some(buf)
}

/// Normalise a relative path to forward-slash (git-style) form.
///
/// Relative paths from this crate are logical repo paths: they are
/// rendered into the repo map, serialised to JSON and handed to an
/// agent, which compares and reuses them as `src/lib.rs` on every
/// platform. `strip_prefix` on Windows yields `src\lib.rs`, so the
/// same repo produced different path strings (and failed string
/// comparisons, focus-term matching and glob matching against
/// `/`-style patterns) depending on the OS. Joining the components
/// with `/` keeps one canonical form; `root.join(rel)` still opens
/// the file on Windows, which accepts both separators. Built from
/// components rather than a string replace so a Unix filename that
/// literally contains a backslash (or non-UTF-8 bytes) survives.
fn portable_rel(rel: &Path) -> PathBuf {
    let mut out = std::ffi::OsString::new();
    for component in rel.components() {
        if let std::path::Component::Normal(part) = component {
            if !out.is_empty() {
                out.push("/");
            }
            out.push(part);
        }
    }
    PathBuf::from(out)
}

/// Recursively list files under `root`, sorted, as forward-slash
/// paths relative to root (see `portable_rel`).
pub fn walk_files(root: &Path, include_hidden: bool, max_files: usize) -> Vec<PathBuf> {
    let rules = IgnoreRules::load(root);
    let mut out = Vec::new();
    // Breadth-first in sorted order: a LIFO stack visited the last
    // directory first, so a max_files cap kept a reverse-alphabetical
    // subset instead of the shallowest, earliest files.
    let mut queue = std::collections::VecDeque::from([root.to_path_buf()]);
    while let Some(dir) = queue.pop_front() {
        if out.len() >= max_files {
            break;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let path = e.path();
            let Ok(rel) = path.strip_prefix(root) else { continue };
            let name = e.file_name().to_string_lossy().into_owned();
            let ft = e.file_type().ok();
            if ft.map(|t| t.is_symlink()).unwrap_or(false) {
                continue; // never follow symlinks: loop + escape safety
            }
            if ft.map(|t| t.is_dir()).unwrap_or(false) {
                if SKIP_DIRS.contains(&name.as_str()) {
                    continue;
                }
                if !include_hidden && name.starts_with('.') {
                    continue;
                }
                if rules.is_ignored(rel) {
                    continue;
                }
                queue.push_back(path);
            } else if ft.map(|t| t.is_file()).unwrap_or(false) {
                if !include_hidden && name.starts_with('.') && name != ".gitignore" && name != ".ignore" {
                    continue;
                }
                if rules.is_ignored(rel) {
                    continue;
                }
                out.push(portable_rel(rel));
                if out.len() >= max_files {
                    break;
                }
            }
        }
    }
    out.sort();
    out
}

pub fn is_probably_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(8192).any(|&b| b == 0)
}

pub fn language_of(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "rs" => "rust", "py" => "python", "js" | "mjs" | "cjs" => "javascript",
        "ts" | "tsx" => "typescript", "jsx" => "javascript", "go" => "go",
        "java" => "java", "c" | "h" => "c", "cpp" | "cc" | "cxx" | "hpp" => "cpp",
        "rb" => "ruby", "php" => "php", "cs" => "csharp", "swift" => "swift",
        "kt" | "kts" => "kotlin", "sh" | "bash" => "shell", "toml" => "toml",
        "json" => "json", "md" => "markdown", "yaml" | "yml" => "yaml",
        "html" => "html", "css" => "css", _ => "other",
    }
}

/// Simple glob: `*` wildcard only (e.g. `*.rs`, `src/*`).
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == text;
    }
    let mut pos = 0usize;
    for (i, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        if i == 0 {
            if !text.starts_with(part) {
                return false;
            }
            pos = part.len();
        } else if i == parts.len() - 1 {
            return text.len() >= pos + part.len() && text.ends_with(part);
        } else {
            match text[pos..].find(part) {
                Some(idx) => pos += idx + part.len(),
                None => return false,
            }
        }
    }
    true
}
