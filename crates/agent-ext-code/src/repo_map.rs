//! Repo map: aider-pattern ranked symbol map, clean-room.
//! Extract definition "tags" per file (line-pattern based, not a
//! full parser — the honest tree-sitter substitute for a std-only
//! crate), build a reference graph (file A mentions a symbol defined
//! in file B => edge A->B), rank files by in-degree (a small
//! PageRank-style iteration), render within a character budget.

use crate::error::{io, Result};
use crate::walk::{is_probably_binary, language_of, read_file_capped, walk_files};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymbolKind {
    Function,
    Class,
    Struct,
    Enum,
    Trait,
    Interface,
    Type,
    Const,
    Module,
    Method,
}

impl SymbolKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            SymbolKind::Function => "fn", SymbolKind::Class => "class",
            SymbolKind::Struct => "struct", SymbolKind::Enum => "enum",
            SymbolKind::Trait => "trait", SymbolKind::Interface => "interface",
            SymbolKind::Type => "type", SymbolKind::Const => "const",
            SymbolKind::Module => "mod", SymbolKind::Method => "method",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    pub name: String,
    pub kind: SymbolKind,
    /// 1-based line number.
    pub line: usize,
    /// Trimmed defining line, truncated to 160 chars.
    pub signature: String,
}

#[derive(Debug, Clone)]
pub struct FileEntry {
    pub path: PathBuf, // relative to root, forward-slash on every OS
    pub language: &'static str,
    pub lines: usize,
    pub bytes: usize,
    pub symbols: Vec<Symbol>,
    /// Rank score (higher = more referenced / more central).
    pub rank: f64,
}

#[derive(Debug, Clone)]
pub struct RepoMap {
    pub root: PathBuf,
    pub files: Vec<FileEntry>,
}

#[derive(Debug, Clone)]
pub struct RepoMapOptions {
    pub max_files: usize,
    pub max_file_bytes: usize,
    pub include_hidden: bool,
}
impl Default for RepoMapOptions {
    fn default() -> Self {
        RepoMapOptions { max_files: 5000, max_file_bytes: 1_000_000, include_hidden: false }
    }
}

fn ident_after<'a>(line: &'a str, kw: &str) -> Option<&'a str> {
    let rest = line.strip_prefix(kw)?.trim_start();
    let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len());
    if end == 0 { None } else { Some(&rest[..end]) }
}

/// Extract definition symbols from source text for `language`.
/// Deliberately conservative: top-level-ish definitions only.
pub fn extract_symbols(language: &str, text: &str) -> Vec<Symbol> {
    let mut out = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with("//") || line.starts_with('#') && language != "rust" {
            // '#' comments (python/shell); rust attributes handled below
            if !(language == "rust" && line.starts_with("#[")) {
                continue;
            }
        }
        // Strip common visibility / modifier prefixes repeatedly.
        let mut s = line;
        for p in ["pub(crate) ", "pub(super) ", "pub ", "export ", "public ", "private ",
                  "protected ", "static ", "async ", "unsafe ", "final ", "abstract ",
                  "default ", "declare ", "extern "] {
            if p == "static " && language == "rust" {
                continue; // a Rust static is itself the symbol
            }
            while let Some(r) = s.strip_prefix(p) {
                s = r.trim_start();
            }
        }
        let found: Option<(SymbolKind, &str)> = match language {
            "rust" => ident_after(s, "const fn ").map(|n| (SymbolKind::Function, n))
                .or_else(|| ident_after(s, "const unsafe fn ").map(|n| (SymbolKind::Function, n)))
                .or_else(|| ident_after(s, "static mut ").map(|n| (SymbolKind::Const, n)))
                .or_else(|| ident_after(s, "static ").map(|n| (SymbolKind::Const, n)))
                .or_else(|| {
                    // extern "C" fn name: the prefix stripper ate
                    // `extern `, leaving the quoted ABI behind.
                    let rest = s.strip_prefix('"')?;
                    let close = rest.find('"')?;
                    ident_after(rest[close + 1..].trim_start(), "fn ")
                        .map(|n| (SymbolKind::Function, n))
                })
                .or_else(|| ident_after(s, "fn ").map(|n| (SymbolKind::Function, n)))
                .or_else(|| ident_after(s, "struct ").map(|n| (SymbolKind::Struct, n)))
                .or_else(|| ident_after(s, "enum ").map(|n| (SymbolKind::Enum, n)))
                .or_else(|| ident_after(s, "trait ").map(|n| (SymbolKind::Trait, n)))
                .or_else(|| ident_after(s, "type ").map(|n| (SymbolKind::Type, n)))
                .or_else(|| ident_after(s, "const ").map(|n| (SymbolKind::Const, n)))
                .or_else(|| ident_after(s, "mod ").map(|n| (SymbolKind::Module, n)))
                .or_else(|| ident_after(s, "impl ").map(|n| (SymbolKind::Type, n))),
            "python" => ident_after(s, "def ").map(|n| (SymbolKind::Function, n))
                .or_else(|| ident_after(s, "class ").map(|n| (SymbolKind::Class, n))),
            "javascript" | "typescript" => {
                ident_after(s, "function* ").map(|n| (SymbolKind::Function, n))
                    .or_else(|| ident_after(s, "function ").map(|n| (SymbolKind::Function, n)))
                    .or_else(|| ident_after(s, "class ").map(|n| (SymbolKind::Class, n)))
                    .or_else(|| ident_after(s, "interface ").map(|n| (SymbolKind::Interface, n)))
                    .or_else(|| ident_after(s, "enum ").map(|n| (SymbolKind::Enum, n)))
                    .or_else(|| ident_after(s, "type ").map(|n| (SymbolKind::Type, n)))
                    .or_else(|| {
                        // const name = (...) => / const name = function
                        let r = s.strip_prefix("const ")
                            .or_else(|| s.strip_prefix("let "))
                            .or_else(|| s.strip_prefix("var "))?;
                        if r.contains("=>") || r.contains("= function") || r.contains("= async") {
                            let end = r.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(r.len());
                            if end > 0 { Some((SymbolKind::Function, &r[..end])) } else { None }
                        } else {
                            None
                        }
                    })
            }
            "go" => {
                if let Some(r) = s.strip_prefix("func ") {
                    let r = r.trim_start();
                    // func (recv) Name(  |  func Name(
                    let name_src = if r.starts_with('(') {
                        r.split(')').nth(1).map(|t| t.trim_start()).unwrap_or("")
                    } else {
                        r
                    };
                    let end = name_src.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(name_src.len());
                    if end > 0 { Some((SymbolKind::Function, &name_src[..end])) } else { None }
                } else {
                    ident_after(s, "type ").map(|n| (SymbolKind::Type, n))
                }
            }
            "java" | "csharp" | "kotlin" | "swift" => {
                ident_after(s, "class ").map(|n| (SymbolKind::Class, n))
                    .or_else(|| ident_after(s, "interface ").map(|n| (SymbolKind::Interface, n)))
                    .or_else(|| ident_after(s, "enum ").map(|n| (SymbolKind::Enum, n)))
                    .or_else(|| ident_after(s, "struct ").map(|n| (SymbolKind::Struct, n)))
                    .or_else(|| ident_after(s, "fun ").map(|n| (SymbolKind::Function, n)))
                    .or_else(|| ident_after(s, "func ").map(|n| (SymbolKind::Function, n)))
            }
            "c" | "cpp" => ident_after(s, "struct ").map(|n| (SymbolKind::Struct, n))
                .or_else(|| ident_after(s, "class ").map(|n| (SymbolKind::Class, n)))
                .or_else(|| ident_after(s, "enum ").map(|n| (SymbolKind::Enum, n))),
            "ruby" => ident_after(s, "def ").map(|n| (SymbolKind::Method, n))
                .or_else(|| ident_after(s, "class ").map(|n| (SymbolKind::Class, n)))
                .or_else(|| ident_after(s, "module ").map(|n| (SymbolKind::Module, n))),
            "php" => ident_after(s, "function ").map(|n| (SymbolKind::Function, n))
                .or_else(|| ident_after(s, "class ").map(|n| (SymbolKind::Class, n))),
            "shell" => {
                // name() {  |  function name {  |  function name() {
                let body = s.strip_prefix("function ").map(|r| r.trim_start()).unwrap_or(s);
                let end = body.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(0);
                let tail = body[end..].trim_start();
                if end > 0 && (tail.starts_with("()")
                    || (body.len() != s.len() && (tail.is_empty() || tail.starts_with('{'))))
                {
                    Some((SymbolKind::Function, &body[..end]))
                } else {
                    None
                }
            }
            _ => None,
        };
        if let Some((kind, name)) = found {
            if name.len() >= 2 && !matches!(name, "if" | "for" | "while" | "return") {
                out.push(Symbol {
                    name: name.to_string(),
                    kind,
                    line: i + 1,
                    signature: line.chars().take(160).collect(),
                });
            }
        }
    }
    out
}

pub fn build_repo_map(root: &Path, opts: &RepoMapOptions) -> Result<RepoMap> {
    if !root.is_dir() {
        return Err(crate::error::CodeError::InvalidInput(format!(
            "root is not a directory: {}", root.display())));
    }
    let rel_files = walk_files(root, opts.include_hidden, opts.max_files);
    let mut files: Vec<FileEntry> = Vec::new();
    let mut texts: Vec<String> = Vec::new();
    for rel in rel_files {
        let full = root.join(&rel);
        let Some(bytes) = read_file_capped(&full, opts.max_file_bytes) else { continue };
        if is_probably_binary(&bytes) {
            continue;
        }
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let language = language_of(&rel);
        let symbols = extract_symbols(language, &text);
        files.push(FileEntry {
            path: rel,
            language,
            lines: text.lines().count(),
            bytes: bytes.len(),
            symbols,
            rank: 0.0,
        });
        texts.push(text);
    }
    rank_files(&mut files, &texts);
    Ok(RepoMap { root: root.to_path_buf(), files })
}

/// PageRank-style ranking over the symbol-reference graph.
/// Edge A->B when A's text mentions (word-boundary) a symbol defined
/// in B, A != B. 20 iterations, damping 0.85, dangling mass spread.
fn rank_files(files: &mut [FileEntry], texts: &[String]) {
    let n = files.len();
    if n == 0 {
        return;
    }
    let mut definer: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, f) in files.iter().enumerate() {
        for s in &f.symbols {
            if s.name.len() >= 3 {
                definer.entry(s.name.as_str()).or_default().push(i);
            }
        }
    }
    // out-edges per file (deduped)
    let mut out_edges: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (i, text) in texts.iter().enumerate() {
        let mut targets: Vec<usize> = Vec::new();
        for word in text.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
            if word.len() >= 3 {
                if let Some(defs) = definer.get(word) {
                    for &d in defs {
                        if d != i && !targets.contains(&d) {
                            targets.push(d);
                        }
                    }
                }
            }
        }
        out_edges[i] = targets;
    }
    let d = 0.85f64;
    let mut rank = vec![1.0 / n as f64; n];
    for _ in 0..20 {
        let dangling: f64 = (0..n)
            .filter(|&i| out_edges[i].is_empty())
            .map(|i| rank[i])
            .sum::<f64>() / n as f64;
        let mut next = vec![(1.0 - d) / n as f64 + d * dangling; n];
        for i in 0..n {
            if out_edges[i].is_empty() {
                continue;
            }
            let share = d * rank[i] / out_edges[i].len() as f64;
            for &t in &out_edges[i] {
                next[t] += share;
            }
        }
        rank = next;
    }
    for (f, r) in files.iter_mut().zip(rank) {
        // Small bonus for files that actually define symbols.
        f.rank = r + 0.001 * f.symbols.len().min(20) as f64;
    }
}

impl RepoMap {
    pub fn total_symbols(&self) -> usize {
        self.files.iter().map(|f| f.symbols.len()).sum()
    }

    /// Files sorted by rank desc; files defining/mentioning a focus
    /// term get a large boost (aider's personalised ranking idea).
    pub fn ranked_files<'a>(&'a self, focus: &[String]) -> Vec<&'a FileEntry> {
        let mut v: Vec<&FileEntry> = self.files.iter().collect();
        // Empty terms match every path (contains("") is true) and
        // duplicates double-boosted; both distort the ranking.
        let mut terms: Vec<&str> = Vec::new();
        for t in focus {
            if !t.is_empty() && !terms.contains(&t.as_str()) {
                terms.push(t.as_str());
            }
        }
        let score = |f: &FileEntry| {
            let mut s = if f.rank.is_finite() { f.rank } else { 0.0 };
            for term in &terms {
                if f.symbols.iter().any(|sym| sym.name == *term) {
                    s += 10.0;
                }
                if f.path.to_string_lossy().contains(term) {
                    s += 5.0;
                }
            }
            s
        };
        v.sort_by(|a, b| score(b).partial_cmp(&score(a)).unwrap_or(std::cmp::Ordering::Equal)
            .then(a.path.cmp(&b.path)));
        v
    }

    /// Render a compact map within `budget_chars` (approx. token
    /// budget * 4). Highest-ranked files first; symbols indented.
    pub fn render(&self, budget_chars: usize, focus: &[String]) -> String {
        let mut out = String::new();
        for f in self.ranked_files(focus) {
            let header = format!("{} ({} lines)\n", f.path.display(), f.lines);
            if out.len() + header.len() > budget_chars {
                break;
            }
            out.push_str(&header);
            for s in &f.symbols {
                let line = format!("  {} {}:{} {}\n", s.kind.as_str(), s.name, s.line, s.signature);
                if out.len() + line.len() > budget_chars {
                    break;
                }
                out.push_str(&line);
            }
        }
        out
    }

    pub fn to_json(&self) -> String {
        let mut out = String::from("{\"files\":[");
        for (i, f) in self.files.iter().enumerate() {
            if i > 0 { out.push(','); }
            out.push_str(&format!(
                "{{\"path\":\"{}\",\"language\":\"{}\",\"lines\":{},\"rank\":{:.6},\"symbols\":[",
                crate::json_escape(&f.path.to_string_lossy()), f.language, f.lines, f.rank));
            for (j, s) in f.symbols.iter().enumerate() {
                if j > 0 { out.push(','); }
                out.push_str(&format!(
                    "{{\"name\":\"{}\",\"kind\":\"{}\",\"line\":{}}}",
                    crate::json_escape(&s.name), s.kind.as_str(), s.line));
            }
            out.push_str("]}");
        }
        out.push_str("]}");
        out
    }
}

#[allow(dead_code)]
fn _io_check(p: &Path) -> Result<()> {
    std::fs::read(p).map(|_| ()).map_err(|e| io(p, e))
}
