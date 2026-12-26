//! Secret scanning: known-prefix patterns + generic assignment +
//! Shannon entropy (concept after Gitleaks/Trivy descriptions; all
//! matchers hand-written here, no copied rule sets). Redacted output.

use crate::fnv1a;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Severity { Low, Medium, High, Critical }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    pub rule_id: String,
    pub severity: Severity,
    pub line: usize,          // 1-based
    pub column: usize,        // 1-based, byte column
    pub redacted: String,     // e.g. "ghp_…(36 chars)"
    pub fingerprint: String,  // fnv1a hex of the matched value
    pub entropy: f64,
}

#[derive(Debug, Clone)]
pub struct ScanConfig {
    pub entropy_threshold: f64, // default 4.5 for generic tokens
    pub min_generic_len: usize, // default 20
    pub allowlist_fingerprints: HashSet<String>,
}
impl Default for ScanConfig {
    fn default() -> Self { Self { entropy_threshold: 4.5, min_generic_len: 20, allowlist_fingerprints: HashSet::new() } }
}

pub fn shannon_entropy(s: &str) -> f64 {
    if s.is_empty() { return 0.0; }
    let mut counts = [0usize; 256];
    for b in s.bytes() { counts[b as usize] += 1; }
    let n = s.len() as f64;
    counts.iter().filter(|&&c| c > 0).map(|&c| { let p = c as f64 / n; -p * p.log2() }).sum()
}

fn redact(v: &str) -> String {
    let keep: String = v.chars().take(4).collect();
    format!("{keep}…({} chars)", v.chars().count())
}
fn fingerprint(v: &str) -> String { format!("{:016x}", fnv1a(v.as_bytes())) }

fn is_placeholder(v: &str) -> bool {
    let l = v.to_ascii_lowercase();
    // Template / fill-in markers anywhere mean "not a real value".
    if ["placeholder", "changeme", "your_", "your-", "<", "${", "{{", "redacted",
        "1234567890abcdef", "testtest", "dummy"]
        .iter().any(|p| l.contains(p))
    {
        return true;
    }
    // "example" only as a deliberate marker: the canonical AWS
    // docs key (…EXAMPLE / …EXAMPLEKEY) or a separated word
    // (example_key, key-example). A real random token that merely
    // contains the letters e-x-a-m-p-l-e must still be flagged —
    // substring suppression was a false-negative hole.
    if l.ends_with("example") || l.ends_with("examplekey")
        || l.contains("_example") || l.contains("example_")
        || l.contains("-example") || l.contains("example-")
        || l == "example"
    {
        return true;
    }
    // Repeated-character filler only when it dominates: a run of
    // 8+ x/0 (AKIAXXXXXXXXXXXXXXXX) is a placeholder; "xxxx" or
    // "0000" occurring inside an otherwise random token is not.
    for filler in ['x', '0'] {
        let mut run = 0usize;
        for c in l.chars() {
            run = if c == filler { run + 1 } else { 0 };
            if run >= 8 {
                return true;
            }
        }
    }
    false
}

/// (rule_id, severity, prefixes, min total len, charset predicate name)
struct PrefixRule { id: &'static str, sev: Severity, prefixes: &'static [&'static str], min_len: usize }
const PREFIX_RULES: &[PrefixRule] = &[
    PrefixRule { id: "aws-access-key-id", sev: Severity::Critical, prefixes: &["AKIA", "ASIA"], min_len: 20 },
    PrefixRule { id: "github-token", sev: Severity::Critical, prefixes: &["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_"], min_len: 20 },
    PrefixRule { id: "slack-token", sev: Severity::High, prefixes: &["xoxb-", "xoxp-", "xoxa-", "xoxs-"], min_len: 12 },
    PrefixRule { id: "openai-style-key", sev: Severity::High, prefixes: &["sk-proj-", "sk-"], min_len: 24 },
    PrefixRule { id: "google-api-key", sev: Severity::High, prefixes: &["AIza"], min_len: 35 },
];

fn token_at(line: &str, start: usize) -> &str {
    let bytes = line.as_bytes();
    let mut end = start;
    while end < bytes.len() {
        let b = bytes[end];
        if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'/' | b'+' | b'=') { end += 1; } else { break; }
    }
    &line[start..end]
}

const ASSIGN_KEYS: &[&str] = &["api_key", "apikey", "api-key", "secret", "password", "passwd", "token", "access_key", "private_key", "authorization", "auth"];

/// Scan text line-by-line. Never returns the raw secret.
pub fn scan_text(text: &str, cfg: &ScanConfig) -> Vec<Finding> {
    scan_text_spans(text, cfg).0
}

/// Like `scan_text`, plus the byte span of each finding's value in
/// `text` (same order), so callers can mask exactly what matched —
/// including assignment values whose key is a separate token.
pub(crate) fn scan_text_spans(text: &str, cfg: &ScanConfig) -> (Vec<Finding>, Vec<(usize, usize)>) {
    let mut out = Vec::new();
    let mut spans: Vec<(usize, usize)> = Vec::new();
    // Private-key blocks: the WHOLE block (header + base64 body + END
    // line) is the secret. Matching only the header line left the key
    // material itself unredacted in trajectory payloads, and headers
    // outside a fixed list (ENCRYPTED / DSA / PGP ... BLOCK) matched
    // nothing at all. Generic BEGIN...PRIVATE KEY... scan instead.
    {
        let mut from = 0usize;
        while let Some(rel) = text[from..].find("-----BEGIN ") {
            let start = from + rel;
            let Some(hdr_end) = text[start + 11..].find("-----").map(|i| start + 11 + i + 5) else { break };
            let header = &text[start..hdr_end];
            if !header.contains("PRIVATE KEY") {
                from = hdr_end;
                continue;
            }
            // Span to the end of the matching END line, or EOF when the
            // block is truncated (a partial key is still secret).
            let end = match text[hdr_end..].find("-----END ") {
                Some(e) => {
                    let e = hdr_end + e;
                    text[e..].find('\n').map(|i| e + i).unwrap_or(text.len())
                }
                None => text.len(),
            };
            let line = text[..start].matches('\n').count() + 1;
            let col = start - text[..start].rfind('\n').map(|i| i + 1).unwrap_or(0) + 1;
            push(&mut out, &mut spans, cfg, "private-key-header", Severity::Critical,
                 line, col, &text[start..end], (start, end));
            from = end.max(hdr_end);
        }
    }
    let mut line_off = 0usize;
    for (i, chunk) in text.split_inclusive('\n').enumerate() {
        let line = chunk.trim_end_matches(['\n', '\r']);
        let off = line_off;
        line_off += chunk.len();
        let lineno = i + 1;
        let mut covered: Vec<(usize, usize)> = Vec::new();
        // A match glued to a preceding word character is part of a
        // longer word ("sk-" inside "disk-…"), not a credential.
        let glued = |start: usize| start > 0 && {
            let b = line.as_bytes()[start - 1];
            b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
        };
        // 1) Known-prefix rules.
        for rule in PREFIX_RULES {
            for prefix in rule.prefixes {
                let mut from = 0;
                while let Some(pos) = line[from..].find(prefix) {
                    let start = from + pos;
                    if glued(start) { from = start + prefix.len(); continue; }
                    let raw_value = token_at(line, start);
                    // Truncate at the first byte outside this rule's
                    // credential charset: "ghp_...." is punctuation,
                    // not a token, and a real token followed by
                    // "/path" in a URL still matches as itself.
                    let valid = |b: u8| match rule.id {
                        "github-token" => b.is_ascii_alphanumeric() || b == b'_',
                        "slack-token" => b.is_ascii_alphanumeric() || b == b'-',
                        _ => b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'),
                    };
                    let cut = raw_value.bytes().position(|b| !valid(b))
                        .unwrap_or(raw_value.len());
                    let value = &raw_value[..cut];
                    // AWS access key ids are exactly 20 chars of
                    // [A-Z0-9]; a longer/lowercase-glued token is a
                    // different identifier, not a key.
                    let shape_ok = if rule.id == "aws-access-key-id" {
                        value.len() == 20
                            && value.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
                    } else {
                        value.len() >= rule.min_len
                    };
                    if shape_ok && !is_placeholder(value) {
                        push(&mut out, &mut spans, cfg, rule.id, rule.sev, lineno, start + 1, value, (off + start, off + start + value.len()));
                        covered.push((start, start + value.len()));
                    }
                    from = start + prefix.len();
                }
            }
        }
        // 2) JWT shape: eyJ….….… (three base64url segments), every
        // occurrence on the line.
        let mut from = 0;
        while let Some(rel) = line[from..].find("eyJ") {
            let pos = from + rel;
            if !glued(pos) {
                let tok = token_at(line, pos);
                if tok.matches('.').count() == 2 && tok.len() >= 30 && !is_placeholder(tok) {
                    push(&mut out, &mut spans, cfg, "jwt", Severity::High, lineno, pos + 1, tok, (off + pos, off + pos + tok.len()));
                    covered.push((pos, pos + tok.len()));
                }
            }
            from = pos + 3;
        }
        // 3) Generic assignment: key = "value" with entropy gate, every
        // occurrence of every key. The key must end at a word boundary
        // so "auth" inside "author" / "token" inside "tokenizer" do
        // not count ("api_secret" still matches via its "secret" tail).
        let lower = line.to_ascii_lowercase();
        for key in ASSIGN_KEYS {
            let mut from = 0;
            while let Some(rel) = lower[from..].find(key) {
                let kpos = from + rel;
                from = kpos + key.len();
                // Identifier the key sits in: segments split on
                // _/-. The key must be a whole segment (or the
                // whole identifier, or a segment pair like
                // api_key) — "mytoken" / "author" do not count,
                // "csrf_token" / "api_secret" do. A plural tail
                // (tokens/secrets/passwords) still counts.
                let bytes = lower.as_bytes();
                let mut istart = kpos;
                while istart > 0 && (bytes[istart - 1].is_ascii_alphanumeric()
                    || matches!(bytes[istart - 1], b'_' | b'-')) { istart -= 1; }
                let mut iend = kpos + key.len();
                while iend < bytes.len() && (bytes[iend].is_ascii_alphanumeric()
                    || matches!(bytes[iend], b'_' | b'-')) { iend += 1; }
                let ident = &lower[istart..iend];
                let segments: Vec<&str> = ident.split(['_', '-']).filter(|x| !x.is_empty()).collect();
                let key_segments: Vec<&str> = key.split(['_', '-']).collect();
                let key_at = segments.windows(key_segments.len())
                    .position(|w| w == key_segments.as_slice())
                    .or_else(|| segments.iter().position(|seg| {
                        seg.strip_suffix('s') == Some(key) && key_segments.len() == 1
                    }));
                let Some(key_at) = key_at else { continue };
                // Metadata suffixes describe the token, they are
                // not the token: token_count/token_type/api_key_id
                // values are not credentials.
                const META_SUFFIX: &[&str] = &["count", "type", "url", "endpoint",
                    "header", "name", "id", "length", "expiry", "expires", "ttl",
                    "format", "version", "path", "file", "env", "scope", "scopes"];
                if segments[key_at + key_segments.len()..]
                    .iter().any(|seg| META_SUFFIX.contains(seg)) { continue; }
                // Operator: = , : , := (Go) or => (PHP/Ruby). The
                // first =/: after the identifier must be close
                // (only spaces/quotes between), so a key word in
                // prose does not claim a later assignment's value.
                let after_ident = &line[iend..];
                let gap = after_ident.len() - after_ident.trim_start_matches([' ', '\t', '"', '\'']).len();
                if gap > 4 { continue; }
                let rest0 = &after_ident[gap..];
                let Some(op_len) = (if rest0.starts_with(":=") || rest0.starts_with("=>") {
                    Some(2)
                } else if rest0.starts_with(['=', ':']) {
                    Some(1)
                } else {
                    None
                }) else { continue };
                let rest = rest0[op_len..].trim_start();
                // "Authorization: Bearer <token>" / token = "Bearer …":
                // the credential is what follows the scheme word.
                let rest = if rest.len() > 7 && rest[..7].eq_ignore_ascii_case("bearer ") {
                    rest[7..].trim_start()
                } else {
                    rest
                };
                // A quoted value runs to its closing quote, spaces
                // included (passphrases); an unquoted one ends at
                // the usual delimiters.
                let (value_owned, vstart) = match rest.chars().next() {
                    Some(q @ ('"' | '\'' | '`')) => {
                        let inner = &rest[q.len_utf8()..];
                        let end = inner.find(q).unwrap_or(inner.len());
                        (inner[..end].to_string(), line.len() - inner.len())
                    }
                    _ => {
                        let v: String = rest.chars()
                            .take_while(|c| !matches!(c, '"' | '\'' | '`' | ' ' | '\t' | ';' | ',' | ')' | ']' | '}' | '>'))
                            .collect();
                        (v.trim_end_matches('.').to_string(), line.len() - rest.len())
                    }
                };
                let value = value_owned.as_str();
                let already = covered.iter().any(|&(a, b)| vstart >= a && vstart < b);
                // Hex tokens cap at 4.0 bits/char, so the generic
                // 4.5 gate could never flag a 32+ char hex API key
                // in an assignment; use a hex-appropriate gate.
                let threshold = if value.len() >= 32
                    && value.bytes().all(|b| b.is_ascii_hexdigit())
                {
                    cfg.entropy_threshold.min(3.5)
                } else if segments.iter().any(|s| matches!(*s, "password" | "passwd")) {
                    // Natural-language passphrases sit near 3.6
                    // bits/char; the generic 4.5 gate could never
                    // flag one. A floor still excludes filler.
                    cfg.entropy_threshold.min(2.5)
                } else {
                    cfg.entropy_threshold
                };
                if !already && value.len() >= cfg.min_generic_len && !is_placeholder(value)
                    && shannon_entropy(value) >= threshold {
                    push(&mut out, &mut spans, cfg, "generic-high-entropy-assignment", Severity::Medium, lineno, vstart + 1, value, (off + vstart, off + vstart + value.len()));
                }
            }
        }
    }
    // Sort findings and their spans together, then dedup both.
    let mut pairs: Vec<(Finding, (usize, usize))> = out.into_iter().zip(spans).collect();
    pairs.sort_by_key(|(f, _)| (f.line, f.column));
    pairs.dedup_by(|a, b| a.0.line == b.0.line && a.0.fingerprint == b.0.fingerprint && a.0.rule_id == b.0.rule_id);
    pairs.into_iter().unzip()
}

fn push(out: &mut Vec<Finding>, spans: &mut Vec<(usize, usize)>, cfg: &ScanConfig, id: &str, sev: Severity, line: usize, col: usize, value: &str, span: (usize, usize)) {
    let fp = fingerprint(value);
    if cfg.allowlist_fingerprints.contains(&fp) { return; }
    out.push(Finding { rule_id: id.into(), severity: sev, line, column: col, redacted: redact(value), fingerprint: fp, entropy: shannon_entropy(value) });
    spans.push(span);
}

/// Baseline suppression (concept after Gitleaks `--baseline-path`):
/// drop findings whose fingerprint is in the baseline.
pub fn apply_baseline(findings: Vec<Finding>, baseline: &HashSet<String>) -> Vec<Finding> {
    findings.into_iter().filter(|f| !baseline.contains(&f.fingerprint)).collect()
}

/// SARIF-2.1.0-shaped subset (results only; honest subset, not full SARIF).
pub fn to_sarif_subset(findings: &[Finding], artifact_uri: &str) -> serde_json::Value {
    serde_json::json!({
        "version": "2.1.0",
        "$schema": "https://json.schemastore.org/sarif-2.1.0.json",
        "runs": [{ "tool": { "driver": { "name": "agent-ext-ops", "informationUri": "local" } },
            "results": findings.iter().map(|f| serde_json::json!({
                "ruleId": f.rule_id,
                "level": match f.severity { Severity::Critical|Severity::High => "error", Severity::Medium => "warning", Severity::Low => "note" },
                "message": { "text": format!("Possible secret ({}) redacted {}", f.rule_id, f.redacted) },
                "locations": [{ "physicalLocation": { "artifactLocation": { "uri": artifact_uri },
                    "region": { "startLine": f.line, "startColumn": f.column } } }],
                "partialFingerprints": { "fnv1a": f.fingerprint }
            })).collect::<Vec<_>>() }]
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    // Synthetic fixtures only — assembled at runtime so this file itself
    // contains no credential-shaped literal for other scanners to flag.
    fn fake_github() -> String { format!("ghp_{}", "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8") }
    #[test] fn detects_github_and_redacts() {
        let f = scan_text(&format!("token = \"{}\"", fake_github()), &ScanConfig::default());
        assert_eq!(f.len(), 1); assert_eq!(f[0].rule_id, "github-token");
        assert!(!f[0].redacted.contains("A1b2C3")); assert_eq!(f[0].line, 1);
    }
    #[test] fn detects_aws_and_private_key() {
        let text = format!("AKIA{}\n-----BEGIN PRIVATE KEY-----", "IOSFODNN7EXAMPLE"[..16].replace("EXAMPLE", "ZZZZZZZ"));
        let f = scan_text(&text, &ScanConfig::default());
        assert!(f.iter().any(|x| x.rule_id == "aws-access-key-id"), "{f:?}");
        assert!(f.iter().any(|x| x.rule_id == "private-key-header"));
    }
    #[test] fn placeholder_and_low_entropy_ignored() {
        let f = scan_text("api_key = \"your_api_key_here_please\"\npassword = \"aaaaaaaaaaaaaaaaaaaaaa\"", &ScanConfig::default());
        assert!(f.is_empty(), "{f:?}");
    }
    #[test] fn generic_high_entropy_assignment() {
        let v = "kX9$mQ2!vR7#zL4&wP8@nB3"; // not token charset; use alnum variant below
        let _ = v;
        let f = scan_text("api_secret = \"kX9mQ2vR7zL4wP8nB3tY6sD1\"", &ScanConfig::default());
        assert!(f.iter().any(|x| x.rule_id == "generic-high-entropy-assignment"), "{f:?}");
    }
    #[test] fn baseline_and_allowlist_suppress() {
        let text = format!("x {}", fake_github());
        let f = scan_text(&text, &ScanConfig::default());
        let base: HashSet<_> = f.iter().map(|x| x.fingerprint.clone()).collect();
        assert!(apply_baseline(f, &base).is_empty());
        let cfg = ScanConfig { allowlist_fingerprints: base, ..Default::default() };
        assert!(scan_text(&text, &cfg).is_empty());
    }
    #[test] fn entropy_sanity() { assert!(shannon_entropy("aaaa") < 0.1); assert!(shannon_entropy("abcdefghijklmnop") > 3.9); }
    #[test] fn second_secret_on_same_line_is_found() {
        // Two JWTs and two assignments of the same key on one line:
        // every occurrence must be reported, not just the first.
        let jwt1 = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.signaturepart123456";
        let jwt2 = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiI5ODc2NTQzMjEwIn0.othersignature7890ab";
        let f = scan_text(&format!("a {jwt1} b {jwt2}"), &ScanConfig::default());
        assert_eq!(f.iter().filter(|x| x.rule_id == "jwt").count(), 2, "{f:?}");
        let line = "api_key = \"kX9mQ2vR7zL4wP8nB3tY6sD1\"; api_key = \"Zx7Qw9Er2Ty5Ui8Op3As6Df1\"";
        let f = scan_text(line, &ScanConfig::default());
        assert_eq!(f.iter().filter(|x| x.rule_id == "generic-high-entropy-assignment").count(), 2, "{f:?}");
    }
    #[test] fn prefix_and_key_inside_longer_word_not_flagged() {
        // "sk-" inside "disk-…" is not an OpenAI key; "auth" inside
        // "author" is not an assignment key.
        let f = scan_text("name = \"disk-storage-management-01\"", &ScanConfig::default());
        assert!(f.is_empty(), "{f:?}");
        let f = scan_text("author = \"kX9mQ2vR7zL4wP8nB3tY6sD1\"", &ScanConfig::default());
        assert!(f.is_empty(), "{f:?}");
        // …while a real key after a quote/equals still matches.
        let f = scan_text(&format!("k=\"{}\"", fake_github()), &ScanConfig::default());
        assert_eq!(f.len(), 1, "{f:?}");
    }

    #[test] fn akia_example_placeholder_is_nuanced() {
        // Canonical AWS docs example: not a finding.
        let docs = format!("AKIA{}", "IOSFODNN7EXAMPLE");
        assert!(scan_text(&docs, &ScanConfig::default()).is_empty());
        assert!(scan_text(&format!("aws_key = \"{docs}\""), &ScanConfig::default()).is_empty());
        // One character off the example is a real-shaped key.
        let near = format!("AKIA{}F", &"IOSFODNN7EXAMPLE"[..15]);
        let f = scan_text(&near, &ScanConfig::default());
        assert_eq!(f.len(), 1, "{f:?}");
        assert_eq!(f[0].rule_id, "aws-access-key-id");
        // Filler run is a placeholder; longer/lowercase-glued
        // AKIA tokens are other identifiers, not access keys.
        assert!(scan_text(&format!("AKIA{}", "X".repeat(16)), &ScanConfig::default()).is_empty());
        assert!(scan_text(&format!("AKIA{}EXTRA", "IOSFODNN7ZZZZZZZ"), &ScanConfig::default()).is_empty());
        assert!(scan_text("AKIAiosfodnn7zzzzzzz", &ScanConfig::default()).is_empty());
        // "example"/"xxxx"/"0000" letters inside a real token do
        // not suppress it.
        let tok = format!("ghp_{}example{}xxxx0000", "A1b2C3d4", "E5f6G7h8I9j0");
        let f = scan_text(&tok, &ScanConfig::default());
        assert_eq!(f.len(), 1, "{f:?}");
    }
    #[test] fn token_assignment_forms() {
        let v = "kX9mQ2vR7zL4wP8nB3tY6sD1";
        for line in [
            format!("token := \"{v}\""),                 // Go
            format!("'token' => '{v}',"),                  // PHP/Ruby hash
            format!("Authorization: Bearer {v}"),           // header
            format!("tokens = \"{v}\""),                 // plural
            format!("api_key = \"0123456789abcdef0123456789abcdef\""),
        ] {
            let f = scan_text(&line, &ScanConfig::default());
            assert_eq!(f.len(), 1, "{line}: {f:?}");
            assert_eq!(f[0].rule_id, "generic-high-entropy-assignment");
        }
        // Metadata about a token is not the token; a key word glued
        // inside another identifier is not an assignment key.
        for line in [
            format!("token_count = \"{v}\""),
            format!("api_key_id = \"{v}\""),
            format!("mytoken = \"{v}\""),
            format!("token_type = \"{v}\""),
        ] {
            assert!(scan_text(&line, &ScanConfig::default()).is_empty(), "{line}");
        }
    }
    #[test] fn sarif_subset_shape() {
        let f = scan_text(&fake_github(), &ScanConfig::default());
        let s = to_sarif_subset(&f, "src/main.rs");
        assert_eq!(s["version"], "2.1.0");
        assert_eq!(s["runs"][0]["results"][0]["ruleId"], "github-token");
    }
}
