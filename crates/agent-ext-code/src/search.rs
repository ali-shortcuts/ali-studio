//! Text + symbol search (ripgrep patterns, clean-room): ignore-aware
//! walk, binary skip, literal or whole-word matching, include glob,
//! result cap, context lines. No regex engine (std-only): literal
//! search is the honest subset; integrators may layer regex later.

use crate::error::Result;
use crate::repo_map::{build_repo_map, RepoMapOptions, Symbol};
use crate::walk::{glob_match, is_probably_binary, read_file_capped, walk_files};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct SearchOptions {
    pub case_sensitive: bool,
    pub whole_word: bool,
    /// Glob matched against the relative path, e.g. "*.rs".
    pub include_glob: Option<String>,
    pub max_results: usize,
    pub context_lines: usize,
    pub max_file_bytes: usize,
}
impl Default for SearchOptions {
    fn default() -> Self {
        SearchOptions {
            case_sensitive: true, whole_word: false, include_glob: None,
            max_results: 500, context_lines: 0, max_file_bytes: 1_000_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub path: PathBuf,
    pub line: usize, // 1-based
    pub column: usize, // 1-based byte column
    pub text: String,
    pub context_before: Vec<String>,
    pub context_after: Vec<String>,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn find_in_line(line: &str, needle: &str, case_sensitive: bool, whole_word: bool) -> Option<usize> {
    // Lowercasing can change byte lengths (e.g. 'İ' -> "i̇", 2 -> 3
    // bytes), so a match offset in the folded haystack is NOT a byte
    // column in the original line. Keep a per-char map from folded
    // byte ranges back to original byte ranges and report/check
    // whole-word boundaries in original coordinates.
    let mut hay = String::with_capacity(line.len());
    // (folded_start, folded_end, orig_start, orig_end) per original char.
    let mut map: Vec<(usize, usize, usize, usize)> = Vec::new();
    for (orig_start, ch) in line.char_indices() {
        let folded_start = hay.len();
        if case_sensitive {
            hay.push(ch);
        } else {
            hay.extend(ch.to_lowercase());
        }
        map.push((folded_start, hay.len(), orig_start, orig_start + ch.len_utf8()));
    }
    let ndl = if case_sensitive { needle.to_string() } else { needle.to_lowercase() };
    let orig_start_at = |pos: usize| -> usize {
        if pos >= hay.len() { return line.len(); }
        map.iter().find(|(fs, fe, _, _)| pos >= *fs && pos < *fe)
            .map_or(line.len(), |(_, _, os, _)| *os)
    };
    let orig_end_at = |pos: usize| -> usize {
        if pos == 0 { return 0; }
        map.iter().find(|(fs, fe, _, _)| pos > *fs && pos <= *fe)
            .map_or(line.len(), |(_, _, _, oe)| *oe)
    };
    let mut from = 0usize;
    while let Some(idx) = hay[from..].find(&ndl) {
        let at = from + idx;
        let orig_at = orig_start_at(at);
        if whole_word {
            let before_ok = orig_at == 0
                || !is_word(line[..orig_at].chars().last().unwrap());
            let orig_after = orig_end_at(at + ndl.len());
            let after_ok = orig_after >= line.len()
                || !is_word(line[orig_after..].chars().next().unwrap());
            if !(before_ok && after_ok) {
                // Advance by one whole char, not one byte: `at + 1`
                // lands inside a multibyte char (e.g. a rejected
                // whole-word match on Persian/accented text) and the
                // next `hay[from..]` slice panics.
                from = at + hay[at..].chars().next().map_or(1, |c| c.len_utf8());
                continue;
            }
        }
        return Some(orig_at);
    }
    None
}

pub fn search_text(root: &Path, query: &str, opts: &SearchOptions) -> Result<Vec<Hit>> {
    if query.is_empty() || query.contains(['\n', '\r']) {
        // A multi-line query can never match a single line; saying
        // so beats a silently empty result the agent reads as
        // "not present in the repo".
        return Err(crate::error::CodeError::InvalidInput(
            "query must be a single non-empty line".into()));
    }
    let mut hits = Vec::new();
    for rel in walk_files(root, false, 20_000) {
        if hits.len() >= opts.max_results {
            break;
        }
        if let Some(g) = &opts.include_glob {
            if !glob_match(g, &rel.to_string_lossy().replace('\\', "/")) {
                continue;
            }
        }
        let Some(bytes) = read_file_capped(&root.join(&rel), opts.max_file_bytes)
        else { continue };
        if is_probably_binary(&bytes) {
            continue;
        }
        let text = String::from_utf8_lossy(&bytes);
        let lines: Vec<&str> = text.lines().collect();
        for (i, line) in lines.iter().enumerate() {
            if let Some(col) = find_in_line(line, query, opts.case_sensitive, opts.whole_word) {
                let before: Vec<String> = lines[i.saturating_sub(opts.context_lines)..i]
                    .iter().map(|s| s.to_string()).collect();
                let after_end = (i + 1).saturating_add(opts.context_lines).min(lines.len());
                let after: Vec<String> = lines[(i + 1)..after_end]
                    .iter().map(|s| s.to_string()).collect();
                hits.push(Hit {
                    path: rel.clone(), line: i + 1, column: col + 1,
                    text: line.trim_end().to_string(),
                    context_before: before, context_after: after,
                });
                if hits.len() >= opts.max_results {
                    break;
                }
            }
        }
    }
    Ok(hits)
}

/// Definition sites of `name` (exact, or prefix when `prefix` true).
pub fn find_symbol_definitions(
    root: &Path,
    name: &str,
    prefix: bool,
) -> Result<Vec<(PathBuf, Symbol)>> {
    let map = build_repo_map(root, &RepoMapOptions::default())?;
    let mut out = Vec::new();
    for f in &map.files {
        for s in &f.symbols {
            if s.name == name || (prefix && s.name.starts_with(name)) {
                out.push((f.path.clone(), s.clone()));
            }
        }
    }
    Ok(out)
}

/// All whole-word occurrences of `name` (definitions + call sites).
pub fn find_references(root: &Path, name: &str, max_results: usize) -> Result<Vec<Hit>> {
    search_text(root, name, &SearchOptions {
        whole_word: true, max_results, ..SearchOptions::default()
    })
}
