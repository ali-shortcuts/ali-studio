//! Diff review: deterministic checks an agent (or human) should see
//! before accepting a patch — secret-shaped strings, debug leftovers,
//! deleted tests, code change without test change, oversized hunks,
//! panic-prone constructs. Pattern-based, no model call.

use crate::patch::{parse_unified_diff, FilePatchKind, PatchLine};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Info,
    Warning,
    Error,
}
impl Severity {
    pub fn as_str(&self) -> &'static str {
        match self { Severity::Info => "info", Severity::Warning => "warning", Severity::Error => "error" }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub severity: Severity,
    pub path: String,
    pub rule: &'static str,
    pub message: String,
}

#[derive(Debug, Clone, Default)]
pub struct ReviewReport {
    pub files_changed: usize,
    pub additions: usize,
    pub deletions: usize,
    pub findings: Vec<Finding>,
}

impl ReviewReport {
    pub fn has_errors(&self) -> bool {
        self.findings.iter().any(|f| f.severity == Severity::Error)
    }
    pub fn render(&self) -> String {
        let mut out = format!(
            "{} file(s), +{} -{}\n",
            self.files_changed, self.additions, self.deletions
        );
        if self.findings.is_empty() {
            out.push_str("no findings\n");
        }
        for f in &self.findings {
            out.push_str(&format!("[{}] {} {}: {}\n", f.severity.as_str(), f.path, f.rule, f.message));
        }
        out
    }
    pub fn to_json(&self) -> String {
        let mut out = format!(
            "{{\"files_changed\":{},\"additions\":{},\"deletions\":{},\"findings\":[",
            self.files_changed, self.additions, self.deletions);
        for (i, f) in self.findings.iter().enumerate() {
            if i > 0 { out.push(','); }
            out.push_str(&format!(
                "{{\"severity\":\"{}\",\"path\":\"{}\",\"rule\":\"{}\",\"message\":\"{}\"}}",
                f.severity.as_str(), crate::json_escape(&f.path), f.rule,
                crate::json_escape(&f.message)));
        }
        out.push_str("]}");
        out
    }
}

fn is_test_path(p: &str) -> bool {
    // Token-based, not substring: "latest.rs", "contest.py",
    // "inspect.rs" and "special.rs" are production code, but the
    // substring check classified them as tests and suppressed the
    // panic/debug checks (and counted them as test changes).
    let lower = p.to_lowercase();
    lower.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .flat_map(|seg| seg.split('_'))
        .any(|tok| matches!(tok, "test" | "tests" | "spec" | "specs" | "__tests__"))
        || lower.split('/').any(|seg| seg == "__tests__")
}

/// `needle` occurring with a non-word byte before it, so
/// `sprint(` is not `print(` and `risk-` is not an `sk-` token.
fn contains_at_boundary(hay: &str, needle: &str) -> bool {
    let mut from = 0;
    while let Some(idx) = hay[from..].find(needle) {
        let at = from + idx;
        let before_ok = at == 0
            || !hay[..at].chars().last().map(|c| c.is_alphanumeric() || c == '_')
                .unwrap_or(false);
        if before_ok {
            return true;
        }
        from = at + needle.len();
    }
    false
}

fn contains_word(hay: &str, word: &str) -> bool {
    let mut from = 0;
    while let Some(idx) = hay[from..].find(word) {
        let at = from + idx;
        let before_ok = at == 0
            || !hay[..at].chars().last().map(|c| c.is_alphanumeric() || c == '_')
                .unwrap_or(false);
        let after = at + word.len();
        let after_ok = after >= hay.len()
            || !hay[after..].chars().next().map(|c| c.is_alphanumeric() || c == '_')
                .unwrap_or(false);
        if before_ok && after_ok {
            return true;
        }
        from = at + word.len();
    }
    false
}

fn looks_like_secret(line: &str) -> bool {
    let l = line.to_lowercase();
    // Key assigned a quoted literal of plausible length. The value
    // must follow the key's own `=`/`:` — taking the first quoted
    // string on the line missed `x = "short"; api_key = "..."`.
    for key in ["api_key", "apikey", "secret", "password", "passwd", "token", "private_key"] {
        let mut from = 0;
        while let Some(idx) = l[from..].find(key) {
            let after = &line[from + idx + key.len()..];
            let after = after.trim_start_matches([' ', '\t', '"', '\'']);
            if let Some(rest) = after.strip_prefix('=').or_else(|| after.strip_prefix(':')) {
                // Allow a type annotation (`API_KEY: &str = "..."`):
                // the literal must directly follow an `=`/`:` in this
                // assignment, not a call like env::var("...").
                let segment = rest.split(';').next().unwrap_or(rest);
                let quoted = segment.find(['"', '\'']).and_then(|q| {
                    let prefix = segment[..q].trim_end();
                    if prefix.is_empty() || prefix.ends_with('=') || prefix.ends_with(':') {
                        Some((segment[q..].chars().next().unwrap(), &segment[q + 1..]))
                    } else {
                        None
                    }
                });
                if let Some((q, rest)) = quoted {
                    if let Some(end) = rest.find(q) {
                        let val = &rest[..end];
                        let vl = val.to_lowercase();
                        if val.len() >= 12
                            && !vl.contains("example")
                            && !vl.contains("placeholder")
                            && !vl.contains("your-")
                            && !val.contains("{{")
                            && !val.contains("${")
                        {
                            return true;
                        }
                    }
                }
            }
            from += idx + key.len();
        }
    }
    if line.contains("PRIVATE KEY-----") && line.contains("BEGIN ") {
        return true;
    }
    // Well-known token shapes (prefixes only, no real secrets here),
    // at a token boundary with a plausible token body after them.
    ["ghp_", "github_pat_", "gho_", "ghu_", "ghs_", "ghr_", "glpat-",
     "sk-ant-", "sk_live_", "rk_live_", "xoxb-", "xoxp-", "xoxa-",
     "xoxs-", "npm_", "pypi-", "AIza", "AKIA", "ASIA"]
        .iter().any(|p| {
            let mut from = 0;
            while let Some(idx) = line[from..].find(p) {
                let at = from + idx;
                let before_ok = at == 0 || !line[..at].chars().last()
                    .map(|c| c.is_alphanumeric() || c == '_' || c == '-')
                    .unwrap_or(false);
                let body: usize = line[at + p.len()..].chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
                    .count();
                if before_ok && body >= 10 {
                    return true;
                }
                from = at + p.len();
            }
            false
        })
}

pub fn review_diff(diff: &str) -> ReviewReport {
    let mut report = ReviewReport::default();
    let Ok(files) = parse_unified_diff(diff) else {
        report.findings.push(Finding {
            severity: Severity::Error, path: String::new(), rule: "unparseable-diff",
            message: "diff could not be parsed".into(),
        });
        return report;
    };
    report.files_changed = files.len();
    let mut code_changed = false;
    let mut tests_changed = false;
    for fp in &files {
        let path = fp.new_path.clone().or_else(|| fp.old_path.clone()).unwrap_or_default();
        if fp.kind == FilePatchKind::Binary {
            report.findings.push(Finding {
                severity: Severity::Warning, path: path.clone(), rule: "binary-change",
                message: "binary file changed; content cannot be reviewed here".into(),
            });
        }
        if fp.mode_change {
            report.findings.push(Finding {
                severity: Severity::Warning, path: path.clone(), rule: "mode-change",
                message: "file mode changed; verify the executable bit is intended".into(),
            });
        }
        let test_path = is_test_path(&path);
        if test_path { tests_changed = true; }
        if fp.new_path.is_none() && test_path {
            report.findings.push(Finding {
                severity: Severity::Warning, path: path.clone(), rule: "test-file-deleted",
                message: "a test file is deleted by this patch".into(),
            });
        }
        let mut file_add = 0usize;
        for h in &fp.hunks {
            for line in &h.lines {
                match line {
                    PatchLine::Add(s) => {
                        report.additions += 1;
                        file_add += 1;
                        if !test_path {
                            code_changed = true;
                        }
                        check_added_line(&mut report, &path, s, test_path);
                    }
                    PatchLine::Remove(s) => {
                        report.deletions += 1;
                        if test_path && (s.contains("fn test") || s.contains("def test")
                            || s.contains("it(") || s.contains("test(")) {
                            report.findings.push(Finding {
                                severity: Severity::Warning, path: path.clone(),
                                rule: "test-removed",
                                message: format!("test removed: {}", s.trim().chars().take(80).collect::<String>()),
                            });
                        }
                    }
                    PatchLine::Context(_) => {}
                }
            }
        }
        if file_add > 500 {
            report.findings.push(Finding {
                severity: Severity::Warning, path: path.clone(), rule: "large-file-change",
                message: format!("{file_add} lines added to one file; consider splitting"),
            });
        }
    }
    if code_changed && !tests_changed && report.additions >= 20 {
        report.findings.push(Finding {
            severity: Severity::Info, path: String::new(), rule: "no-test-change",
            message: "code changed (>=20 added lines) with no test file touched".into(),
        });
    }
    report.findings.sort_by(|a, b| b.severity.cmp(&a.severity).then(a.path.cmp(&b.path)));
    report
}

fn check_added_line(report: &mut ReviewReport, path: &str, s: &str, test_path: bool) {
    let t = s.trim();
    let mut push = |severity, rule, message: String| {
        report.findings.push(Finding { severity, path: path.to_string(), rule, message });
    };
    if looks_like_secret(s) {
        push(Severity::Error, "possible-secret",
             "added line looks like a hard-coded secret; use env/secret store".into());
    }
    if contains_word(t, "TODO") || contains_word(t, "FIXME") || contains_word(t, "XXX") {
        push(Severity::Info, "todo-added", format!("unresolved marker: {}", t.chars().take(80).collect::<String>()));
    }
    if !test_path {
        for pat in ["println!(", "eprintln!(", "dbg!(", "console.log(", "print("] {
            if contains_at_boundary(t, pat) && !path.ends_with(".md") {
                push(Severity::Info, "debug-output",
                     format!("possible debug output left in: {}", t.chars().take(80).collect::<String>()));
                break;
            }
        }
        if t.contains(".unwrap()") || contains_at_boundary(t, "panic!(")
            || contains_at_boundary(t, "todo!(") {
            push(Severity::Warning, "panic-prone",
                 format!("panic-prone construct in non-test code: {}", t.chars().take(80).collect::<String>()));
        }
        if t.starts_with("unsafe ") || t.contains("unsafe {") || t.contains("unsafe{") {
            push(Severity::Warning, "unsafe-added", "unsafe block added; needs justification/review".into());
        }
    }
}
