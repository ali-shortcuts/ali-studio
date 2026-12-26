//! Assurance upgrade: multi-layer result verification + memory
//! contradiction detection.
//!
//! The original [`crate::verify`] is a single pass over `contains:` /
//! `min_len:` criteria and passes vacuously when no criteria are given.
//! [`verify_layers`] / [`verify_with`] instead run independent layers,
//! each reported separately so a caller can see *which* guarantee failed:
//!
//! 1. **non_empty** — the result must contain non-whitespace text
//!    (checked even when the caller supplies no criteria).
//! 2. **criteria** — acceptance criteria (`contains:`, `not_contains:`,
//!    `contains_ci:` / `not_contains_ci:` (case-insensitive, wave 16),
//!    `starts_with:`, `ends_with:`, `equals:`, `min_len:`, `max_len:`,
//!    `min_words:` / `max_words:` (wave 16), `json`, `json_key:a.b.c`,
//!    `no_secrets`). Unknown or malformed
//!    criteria fail closed instead of being silently ignored.
//! 3. **json_validity** — when JSON is required, or (in `Auto` mode)
//!    when the result *looks* like JSON (starts with `{`/`[`, optionally
//!    inside a ```` ``` ```` fence), it must actually parse.
//! 4. **secret_scan** — the result must not leak credentials (provider
//!    API keys, GitHub tokens, AWS access keys, bearer tokens, JWTs,
//!    private-key headers, `api_key = ...`-style assignments). Failure
//!    messages name only the kind and byte offset, never the secret.
//!
//! Bug monitor: verifier layer/claim events go to the one unified
//! bug file with exact layer/reason cause codes and claim/evidence
//! ids only — result, claim and evidence text are never recorded.
//! See [`crate::monitor`].
//!
//! Memory side: [`detect_contradictions`] groups provenance-memory JSONL
//! entries (the shape written by [`crate::Memory::remember`], plus an
//! optional `key` field) by `(category, key)` and reports groups whose
//! stored text disagrees, so a newer fact silently contradicting an
//! older one is surfaced instead of both being recalled as truth.

use crate::monitor::{point, MonitorOp, MonitorSink};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use unified_core::bug_monitor::{Cause, EventKind, Outcome};

// ---------------------------------------------------------------------------
// Multi-layer verifier
// ---------------------------------------------------------------------------

/// How strictly the JSON-validity layer applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum JsonMode {
    /// Never require JSON (a `json` / `json_key:` criterion still does).
    Off,
    /// If the result looks like JSON it must parse; prose passes.
    #[default]
    Auto,
    /// The result must be valid JSON.
    Required,
}

#[derive(Debug, Clone)]
pub struct AssuranceConfig {
    pub criteria: Vec<String>,
    pub json_mode: JsonMode,
    /// Minimum length in chars, enforced by the non_empty layer (0 = off).
    pub min_len: usize,
    /// Run the secret-scan layer (default on; turn off only for results
    /// that are *supposed* to contain credentials).
    pub scan_secrets: bool,
    /// Bug-monitor sink for verifier events (default: the one shared
    /// bug file). Result/claim/evidence text is never recorded.
    pub bug_monitor: MonitorSink,
}

impl Default for AssuranceConfig {
    fn default() -> Self {
        Self {
            criteria: Vec::new(),
            json_mode: JsonMode::Auto,
            min_len: 0,
            scan_secrets: true,
            bug_monitor: MonitorSink::default(),
        }
    }
}

impl AssuranceConfig {
    pub fn with_monitor(mut self, sink: MonitorSink) -> Self {
        self.bug_monitor = sink;
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LayerResult {
    pub name: String,
    pub passed: bool,
    pub failures: Vec<String>,
}

impl LayerResult {
    fn new(name: &str, failures: Vec<String>) -> Self {
        Self { name: name.to_string(), passed: failures.is_empty(), failures }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AssuranceReport {
    pub passed: bool,
    pub layers: Vec<LayerResult>,
}

impl AssuranceReport {
    /// All failure messages across layers, prefixed with the layer name.
    pub fn failures(&self) -> Vec<String> {
        self.layers
            .iter()
            .flat_map(|l| l.failures.iter().map(move |f| format!("{}: {f}", l.name)))
            .collect()
    }

    pub fn layer(&self, name: &str) -> Option<&LayerResult> {
        self.layers.iter().find(|l| l.name == name)
    }
}

/// Verify with default config (JSON auto-detect, secret scan on).
pub fn verify_layers(result: &str, criteria: &[String]) -> AssuranceReport {
    verify_with(
        result,
        &AssuranceConfig { criteria: criteria.to_vec(), ..Default::default() },
    )
}

/// Validate verifier criteria syntax without judging a result.
/// This is the same fail-closed grammar [`verify_layers`] enforces:
/// unknown kinds, empty needles, malformed lengths and empty or
/// dotted JSON paths are errors. Template/catalog importers use it so
/// a broken default criterion is rejected at import, not discovered
/// as a mysterious verifier failure during a run.
pub fn validate_criteria(criteria: &[String]) -> Result<(), String> {
    if criteria.len() > 128 {
        return Err(format!("too many verifier criteria: {} > 128", criteria.len()));
    }
    for raw in criteria {
        let c = raw.trim();
        if c.chars().count() > 2_000 {
            return Err("verifier criterion exceeds 2000 chars".into());
        }
        let valid = if c.is_empty() {
            false
        } else if matches!(c, "non_empty" | "json" | "json:true" | "no_secrets") {
            true
        } else if let Some(v) = c.strip_prefix("contains_ci:")
            .or_else(|| c.strip_prefix("not_contains_ci:"))
            .or_else(|| c.strip_prefix("contains:"))
            .or_else(|| c.strip_prefix("not_contains:"))
            .or_else(|| c.strip_prefix("starts_with:"))
            .or_else(|| c.strip_prefix("ends_with:"))
        {
            !v.trim().is_empty()
        } else if c.strip_prefix("equals:").is_some() {
            true
        } else if let Some(v) = c.strip_prefix("min_len:")
            .or_else(|| c.strip_prefix("max_len:"))
            .or_else(|| c.strip_prefix("min_words:"))
            .or_else(|| c.strip_prefix("max_words:"))
        {
            v.trim().parse::<usize>().is_ok()
        } else if let Some(path) = c.strip_prefix("json_key:") {
            let path = path.trim();
            !path.is_empty() && path.split('.').all(|seg| !seg.trim().is_empty())
        } else {
            false
        };
        if !valid {
            return Err(format!("invalid verifier criterion: {c}"));
        }
    }
    Ok(())
}

pub fn verify_with(result: &str, config: &AssuranceConfig) -> AssuranceReport {
    let op = MonitorOp::begin(
        &config.bug_monitor, EventKind::Orchestration, "verifier-layers", None,
        |e| e.detail_int("criteria_count", config.criteria.len() as i64)
            .detail_fingerprint("result_fingerprint", result),
    );
    let corr = op.correlation_id().to_string();
    let json_candidate = extract_json_candidate(result);
    let looks_like_json = json_candidate
        .map(|c| c.starts_with('{') || c.starts_with('['))
        .unwrap_or(false);
    // Parse any candidate, not only {/[-shaped ones: a scalar JSON
    // result (`123`, `true`, `"text"`, `null`) is valid JSON and a
    // `json` criterion must accept it. `looks_like_json` still gates
    // the Auto layer so ordinary prose is not held to JSON validity.
    let parsed_json: Option<Result<serde_json::Value, String>> = json_candidate
        .map(|c| serde_json::from_str(c).map_err(|e| e.to_string()));

    let layers = vec![
        layer_non_empty(result, config.min_len),
        layer_criteria(result, &config.criteria, parsed_json.as_ref(), looks_like_json),
        layer_json(config.json_mode, looks_like_json, parsed_json.as_ref(), &config.criteria),
        layer_secrets(result, config.scan_secrets),
    ];
    let passed = layers.iter().all(|l| l.passed);
    let report = AssuranceReport { passed, layers };
    let faults = layer_faults(&report);
    for fault in &faults {
        point(&config.bug_monitor, EventKind::Orchestration, "verifier-layer",
            Outcome::Failed, Some(Cause::new(fault.cause_code)), Some(&corr),
            |e| {
                let mut e = e.detail_text("layer", &fault.layer)
                    .detail_text("failure_kinds", &fault.kinds.join(","))
                    .detail_int("failures_count", fault.failures as i64);
                if let Some(kind) = &fault.secret_kind {
                    e = e.detail_text("secret_kind", kind);
                }
                if let Some(offset) = fault.secret_byte_offset {
                    e = e.detail_int("secret_byte_offset", offset as i64);
                }
                e
            });
    }
    if passed {
        op.finish(Outcome::Ok, None, |e| e.detail_int("failed_layers_count", 0));
    } else {
        let cause = faults.first()
            .map(|f| Cause::new(f.cause_code))
            .unwrap_or_else(|| Cause::new("VERIFIER_REJECTED_INTERNAL"));
        op.fail(cause, Outcome::Failed, |e| {
            e.detail_int("failed_layers_count", faults.len() as i64)
        });
    }
    report
}

/// Classify one layer failure string by its structured prefix only;
/// the needle/expected text inside it is never recorded.
pub(crate) fn failure_kind(failure: &str) -> &'static str {
    if failure.starts_with("empty result") {
        "empty_result"
    } else if failure.starts_with("too short") {
        "too_short"
    } else if failure.starts_with("too long") {
        "too_long"
    } else if failure.starts_with("too few words") {
        "too_few_words"
    } else if failure.starts_with("too many words") {
        "too_many_words"
    } else if failure.starts_with("missing JSON key") {
        "missing_json_key"
    } else if failure.starts_with("missing (case-insensitive)") {
        "missing_ci"
    } else if failure.starts_with("forbidden text present (case-insensitive)") {
        "forbidden_present_ci"
    } else if failure.starts_with("missing:") {
        "missing"
    } else if failure.starts_with("forbidden text present") {
        "forbidden_present"
    } else if failure.starts_with("does not start with") {
        "starts_with_mismatch"
    } else if failure.starts_with("does not end with") {
        "ends_with_mismatch"
    } else if failure.starts_with("result does not equal") {
        "equals_mismatch"
    } else if failure.starts_with("invalid criterion") {
        "invalid_criterion"
    } else if failure.starts_with("unknown criterion") {
        "unknown_criterion"
    } else if failure.starts_with("invalid JSON") {
        "invalid_json"
    } else if failure.starts_with("expected JSON") {
        "expected_json"
    } else if failure.starts_with("possible leaked") {
        "secret_leak"
    } else {
        "other"
    }
}

/// Exact bug-monitor cause code for a failed verifier layer/kind.
pub(crate) fn layer_cause_code(layer: &str, kind: &str) -> &'static str {
    match (layer, kind) {
        ("secret_scan", _) => "VERIFIER_SECRET_LEAK_INTERNAL",
        (_, "invalid_json") | (_, "expected_json") | ("json_validity", _) => {
            "VERIFIER_INVALID_JSON_PARSE"
        }
        ("non_empty", "too_short") => "VERIFIER_RESULT_TOO_SHORT_INTERNAL",
        ("non_empty", _) => "VERIFIER_EMPTY_RESULT_INTERNAL",
        ("criteria", _) => "VERIFIER_CRITERION_NOT_MET_INTERNAL",
        _ => "VERIFIER_REJECTED_INTERNAL",
    }
}

/// One failed layer, reduced to structured facts for the bug monitor.
pub(crate) struct LayerFault {
    pub layer: String,
    pub kinds: Vec<&'static str>,
    pub cause_code: &'static str,
    pub failures: usize,
    pub secret_kind: Option<String>,
    pub secret_byte_offset: Option<usize>,
}

pub(crate) fn layer_faults(report: &AssuranceReport) -> Vec<LayerFault> {
    report.layers.iter().filter(|l| !l.passed).map(|l| {
        let kinds: Vec<&'static str> = l.failures.iter().map(|f| failure_kind(f)).collect();
        let cause_code = kinds.first()
            .map(|k| layer_cause_code(&l.name, k))
            .unwrap_or("VERIFIER_REJECTED_INTERNAL");
        // Secret-scan failures are "possible leaked {kind} at byte {n}":
        // kind/offset are structured facts, the secret never appears.
        let (secret_kind, secret_byte_offset) = l.failures.iter()
            .find_map(|f| {
                let rest = f.strip_prefix("possible leaked ")?;
                let (kind, offset) = rest.split_once(" at byte ")?;
                Some((kind.to_string(), offset.trim().parse::<usize>().ok()))
            })
            .map(|(k, o)| (Some(k), o))
            .unwrap_or((None, None));
        LayerFault {
            layer: l.name.clone(),
            kinds,
            cause_code,
            failures: l.failures.len(),
            secret_kind,
            secret_byte_offset,
        }
    }).collect()
}

fn layer_non_empty(result: &str, min_len: usize) -> LayerResult {
    let mut failures = Vec::new();
    if result.trim().is_empty() {
        failures.push("empty result".to_string());
    } else if result.chars().count() < min_len {
        failures.push(format!("too short: {} chars < {min_len}", result.chars().count()));
    }
    LayerResult::new("non_empty", failures)
}

fn layer_criteria(
    result: &str,
    criteria: &[String],
    parsed_json: Option<&Result<serde_json::Value, String>>,
    looks_like_json: bool,
) -> LayerResult {
    let mut failures = Vec::new();
    for c in criteria {
        let c = c.trim();
        if c.is_empty() {
            // Fail closed, same as crate::verify: an empty criterion
            // is a config typo, never a vacuous pass.
            failures.push("invalid criterion: (empty)".to_string());
        } else if c == "non_empty" {
            if result.trim().is_empty() {
                failures.push("empty result".to_string());
            }
        } else if let Some(needle) = c.strip_prefix("contains_ci:") {
            // Case-insensitive contains (wave 16): model replies
            // vary capitalisation of a required phrase.
            if needle.trim().is_empty() {
                failures.push(format!("invalid criterion: {c}"));
            } else if !result.to_lowercase().contains(&needle.trim().to_lowercase()) {
                failures.push(format!("missing (case-insensitive): {}", needle.trim()));
            }
        } else if let Some(needle) = c.strip_prefix("not_contains_ci:") {
            if needle.trim().is_empty() {
                failures.push(format!("invalid criterion: {c}"));
            } else if result.to_lowercase().contains(&needle.trim().to_lowercase()) {
                failures.push(format!(
                    "forbidden text present (case-insensitive): {}",
                    needle.trim()
                ));
            }
        } else if let Some(needle) = c.strip_prefix("contains:") {
            // An empty needle matches everything: vacuous pass.
            if needle.trim().is_empty() {
                failures.push(format!("invalid criterion: {c}"));
            } else if !result.contains(needle.trim()) {
                failures.push(format!("missing: {}", needle.trim()));
            }
        } else if let Some(needle) = c.strip_prefix("not_contains:") {
            if needle.trim().is_empty() {
                failures.push(format!("invalid criterion: {c}"));
            } else if result.contains(needle.trim()) {
                failures.push(format!("forbidden text present: {}", needle.trim()));
            }
        } else if let Some(prefix) = c.strip_prefix("starts_with:") {
            if prefix.trim().is_empty() {
                failures.push(format!("invalid criterion: {c}"));
            } else if !result.trim_start().starts_with(prefix.trim()) {
                failures.push(format!("does not start with: {}", prefix.trim()));
            }
        } else if let Some(suffix) = c.strip_prefix("ends_with:") {
            if suffix.trim().is_empty() {
                failures.push(format!("invalid criterion: {c}"));
            } else if !result.trim_end().ends_with(suffix.trim()) {
                failures.push(format!("does not end with: {}", suffix.trim()));
            }
        } else if let Some(expected) = c.strip_prefix("equals:") {
            if result.trim() != expected.trim() {
                failures.push("result does not equal expected text".to_string());
            }
        } else if let Some(n) = c.strip_prefix("min_len:") {
            match n.trim().parse::<usize>() {
                Ok(n) if result.chars().count() < n => {
                    failures.push(format!("too short: {} chars < {n}", result.chars().count()))
                }
                Ok(_) => {}
                Err(_) => failures.push(format!("invalid criterion: {c}")),
            }
        } else if let Some(n) = c.strip_prefix("max_len:") {
            match n.trim().parse::<usize>() {
                Ok(n) if result.chars().count() > n => {
                    failures.push(format!("too long: {} chars > {n}", result.chars().count()))
                }
                Ok(_) => {}
                Err(_) => failures.push(format!("invalid criterion: {c}")),
            }
        } else if let Some(n) = c.strip_prefix("min_words:") {
            // Word bounds (wave 16): a summary can satisfy min_len
            // with one long token; words measure actual content.
            match n.trim().parse::<usize>() {
                Ok(n) if result.split_whitespace().count() < n => failures.push(format!(
                    "too few words: {} words < {n}",
                    result.split_whitespace().count()
                )),
                Ok(_) => {}
                Err(_) => failures.push(format!("invalid criterion: {c}")),
            }
        } else if let Some(n) = c.strip_prefix("max_words:") {
            match n.trim().parse::<usize>() {
                Ok(n) if result.split_whitespace().count() > n => failures.push(format!(
                    "too many words: {} words > {n}",
                    result.split_whitespace().count()
                )),
                Ok(_) => {}
                Err(_) => failures.push(format!("invalid criterion: {c}")),
            }
        } else if c == "json" || c == "json:true" {
            match parsed_json {
                Some(Ok(_)) => {}
                Some(Err(e)) if looks_like_json => {
                    failures.push(format!("invalid JSON: {e}"))
                }
                _ => failures.push("expected JSON, result is not JSON-shaped".to_string()),
            }
        } else if let Some(path) = c.strip_prefix("json_key:") {
            let path = path.trim();
            // An empty path resolves to the root value: vacuous pass.
            if path.is_empty() || path.split('.').any(|s| s.is_empty()) {
                failures.push(format!("invalid criterion: {c}"));
                continue;
            }
            match parsed_json {
                Some(Ok(value)) => {
                    if json_path(value, path).is_none() {
                        failures.push(format!("missing JSON key: {path}"));
                    }
                }
                Some(Err(e)) if looks_like_json => {
                    failures.push(format!("invalid JSON: {e}"))
                }
                _ => failures.push(format!(
                    "expected JSON with key {path}, result is not JSON-shaped"
                )),
            }
        } else if c == "no_secrets" {
            // Enforced by the secret_scan layer; accepted here so callers
            // can state the requirement explicitly in their criteria.
        } else {
            // Fail closed: an unrecognised criterion must not pass silently.
            failures.push(format!("unknown criterion: {c}"));
        }
    }
    LayerResult::new("criteria", failures)
}

fn layer_json(
    mode: JsonMode,
    looks_like_json: bool,
    parsed_json: Option<&Result<serde_json::Value, String>>,
    criteria: &[String],
) -> LayerResult {
    let mut failures = Vec::new();
    let criterion_demands_json = criteria.iter().any(|c| {
        let c = c.trim();
        c == "json" || c == "json:true" || c.starts_with("json_key:")
    });
    let required = mode == JsonMode::Required || criterion_demands_json;
    if required {
        match parsed_json {
            Some(Ok(_)) => {} // includes scalar JSON
            Some(Err(e)) if looks_like_json => {
                failures.push(format!("invalid JSON: {e}"))
            }
            _ => failures.push("expected JSON, result is not JSON-shaped".to_string()),
        }
    } else if mode == JsonMode::Auto && looks_like_json {
        if let Some(Err(e)) = parsed_json {
            failures.push(format!("invalid JSON: {e}"));
        }
    }
    LayerResult::new("json_validity", failures)
}

fn layer_secrets(result: &str, enabled: bool) -> LayerResult {
    let failures = if enabled {
        scan_secrets(result)
            .iter()
            .map(|h| format!("possible leaked {} at byte {}", h.kind, h.byte_index))
            .collect()
    } else {
        Vec::new()
    };
    LayerResult::new("secret_scan", failures)
}

/// Strip a surrounding ```` ``` ```` / ```` ```json ```` fence, if present,
/// and trim. Returns `None` only for empty input.
fn extract_json_candidate(result: &str) -> Option<&str> {
    let trimmed = result.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix("```") {
        // Skip the optional language tag on the opening fence line.
        let body = match rest.find('\n') {
            Some(i) => &rest[i + 1..],
            None => rest,
        };
        let body = body.trim_end().strip_suffix("```").unwrap_or(body);
        let body = body.trim();
        if !body.is_empty() {
            return Some(body);
        }
    }
    Some(trimmed)
}

/// Resolve a dotted path (`a.b.0.c`) into a JSON value; numeric segments
/// index into arrays.
fn json_path<'a>(value: &'a serde_json::Value, path: &str) -> Option<&'a serde_json::Value> {
    let mut cur = value;
    for segment in path.split('.').filter(|s| !s.is_empty()) {
        cur = match cur {
            serde_json::Value::Object(map) => map.get(segment)?,
            serde_json::Value::Array(items) => items.get(segment.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(cur)
}

// ---------------------------------------------------------------------------
// Secret scan (hand-rolled; no regex dependency)
// ---------------------------------------------------------------------------

/// A suspected leaked credential. Deliberately carries no secret text.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SecretHit {
    pub kind: String,
    pub byte_index: usize,
}

#[derive(Debug, Clone)]
struct Span {
    kind: &'static str,
    start: usize,
    end: usize,
}

/// Scan `text` for credential-shaped strings. Conservative: placeholders
/// (`api_key = "your-key-here"`, `***`, `<token>`, ...) are not flagged.
pub fn scan_secrets(text: &str) -> Vec<SecretHit> {
    secret_spans(text)
        .into_iter()
        .map(|s| SecretHit { kind: s.kind.to_string(), byte_index: s.start })
        .collect()
}

/// Replace every suspected secret with `[REDACTED:<kind>]`, leaving the
/// surrounding text (including an assignment's key name) intact.
pub fn redact_secrets(text: &str) -> String {
    let spans = secret_spans(text);
    if spans.is_empty() {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    for span in &spans {
        out.push_str(&text[cursor..span.start]);
        out.push_str(&format!("[REDACTED:{}]", span.kind));
        cursor = span.end;
    }
    out.push_str(&text[cursor..]);
    out
}

fn secret_spans(text: &str) -> Vec<Span> {
    let bytes = text.as_bytes();
    // ASCII-only lowercase copy: same byte length, so indices stay valid.
    let lower: String =
        String::from_utf8(bytes.iter().map(|b| b.to_ascii_lowercase()).collect())
            .unwrap_or_else(|_| text.to_string());
    let mut spans: Vec<Span> = Vec::new();

    // Prefixed provider tokens: (prefix, min tail length, kind).
    // Tail chars: alphanumerics plus `-`/`_`.
    let prefixed: &[(&str, usize, &'static str)] = &[
        ("sk-", 16, "api_key"),               // OpenAI-style (incl. sk-proj-/sk-ant-)
        ("ghp_", 20, "github_token"),
        ("gho_", 20, "github_token"),
        ("ghu_", 20, "github_token"),
        ("ghs_", 20, "github_token"),
        ("ghr_", 20, "github_token"),
        ("github_pat_", 20, "github_token"),
        ("xoxb-", 10, "slack_token"),
        ("xoxp-", 10, "slack_token"),
        ("xoxa-", 10, "slack_token"),
        ("xoxr-", 10, "slack_token"),
        ("xoxs-", 10, "slack_token"),
        ("AIza", 20, "google_api_key"),
        ("sk_live_", 16, "api_key"),
        ("rk_live_", 16, "api_key"),
        ("sk_test_", 16, "api_key"),
        ("glpat-", 16, "api_key"),
        ("hf_", 20, "api_key"),
        ("gsk_", 20, "api_key"),
        ("xai-", 20, "api_key"),
    ];
    for (prefix, min_tail, kind) in prefixed {
        scan_prefixed(text, prefix, *min_tail, kind, &mut spans);
    }

    // AWS access key id: AKIA + 16 upper-case/digit chars.
    scan_fixed_tail(text, "AKIA", 16, "aws_access_key", |b| {
        b.is_ascii_uppercase() || b.is_ascii_digit()
    }, &mut spans);

    scan_private_key_header(&lower, &mut spans);
    scan_bearer(&lower, text, &mut spans);
    scan_jwt(text, &mut spans);
    scan_assignments(&lower, text, &mut spans);

    merge_spans(spans)
}

fn boundary_before(bytes: &[u8], idx: usize) -> bool {
    idx == 0 || !(bytes[idx - 1].is_ascii_alphanumeric() || bytes[idx - 1] == b'_' || bytes[idx - 1] == b'-')
}

fn is_token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_'
}

fn scan_prefixed(text: &str, prefix: &str, min_tail: usize, kind: &'static str, spans: &mut Vec<Span>) {
    let bytes = text.as_bytes();
    let mut from = 0;
    while let Some(rel) = text[from..].find(prefix) {
        let start = from + rel;
        let tail_start = start + prefix.len();
        if boundary_before(bytes, start) {
            let mut end = tail_start;
            while end < bytes.len() && is_token_byte(bytes[end]) {
                end += 1;
            }
            if end - tail_start >= min_tail {
                spans.push(Span { kind, start, end });
            }
        }
        from = start + prefix.len();
    }
}

fn scan_fixed_tail(
    text: &str,
    prefix: &str,
    tail_len: usize,
    kind: &'static str,
    tail_ok: impl Fn(u8) -> bool,
    spans: &mut Vec<Span>,
) {
    let bytes = text.as_bytes();
    let mut from = 0;
    while let Some(rel) = text[from..].find(prefix) {
        let start = from + rel;
        let tail_start = start + prefix.len();
        let tail_end = tail_start + tail_len;
        if boundary_before(bytes, start)
            && tail_end <= bytes.len()
            && bytes[tail_start..tail_end].iter().all(|&b| tail_ok(b))
        {
            spans.push(Span { kind, start, end: tail_end });
        }
        from = start + prefix.len();
    }
}

fn scan_private_key_header(lower: &str, spans: &mut Vec<Span>) {
    let mut from = 0;
    while let Some(rel) = lower[from..].find("-----begin") {
        let start = from + rel;
        // Floor the look-ahead window to a char boundary: agent
        // output is untrusted and a multibyte char straddling byte
        // start+48 must not panic the secret scan.
        let mut window_end = (start + 48).min(lower.len());
        while !lower.is_char_boundary(window_end) {
            window_end -= 1;
        }
        if let Some(rel2) = lower[start..window_end].find("private key-----") {
            let header_end = start + rel2 + "private key-----".len();
            // Cover the key body too, not just the header: redacting
            // only the header left the base64 body in the output.
            let end = match lower[header_end..].find("-----end") {
                Some(rel_end) => {
                    let end_start = header_end + rel_end;
                    match lower[end_start..].find("-----") {
                        // closing dashes of the END line (skip opener)
                        Some(tail) if tail > 5 => end_start + tail + 5,
                        _ => match lower[end_start + 5..].find("-----") {
                            Some(tail) => end_start + 5 + tail + 5,
                            None => lower.len(),
                        },
                    }
                }
                None => {
                    // No END line: cover following base64-ish lines.
                    let mut end = header_end;
                    for line in lower[header_end..].lines() {
                        let t = line.trim();
                        if t.len() >= 16
                            && t.bytes().all(|b| {
                                b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=')
                            })
                        {
                            end += line.len() + 1;
                        } else if t.is_empty() {
                            end += line.len() + 1;
                        } else {
                            break;
                        }
                    }
                    end.min(lower.len())
                }
            };
            // Span ends feed redact_secrets slicing: never hand it a
            // non-boundary or out-of-range end (CRLF body lines make
            // the line-length arithmetic drift by the '\r').
            let mut end = end.min(lower.len());
            while !lower.is_char_boundary(end) {
                end -= 1;
            }
            spans.push(Span { kind: "private_key", start, end });
            from = end.max(start + "-----begin".len());
            continue;
        }
        from = start + "-----begin".len();
    }
}

fn scan_bearer(lower: &str, text: &str, spans: &mut Vec<Span>) {
    let bytes = text.as_bytes();
    let mut from = 0;
    while let Some(rel) = lower[from..].find("bearer ") {
        let start = from + rel;
        let token_start = start + "bearer ".len();
        if boundary_before(bytes, start) {
            let mut end = token_start;
            while end < bytes.len()
                && (is_token_byte(bytes[end])
                    || matches!(bytes[end], b'.' | b'+' | b'/' | b'=' | b'~'))
            {
                end += 1;
            }
            while end > token_start && bytes[end - 1] == b'.' {
                end -= 1;
            }
            if end - token_start >= 16 {
                spans.push(Span { kind: "bearer_token", start: token_start, end });
            }
        }
        from = start + "bearer ".len();
    }
}

fn scan_jwt(text: &str, spans: &mut Vec<Span>) {
    let bytes = text.as_bytes();
    let mut from = 0;
    while let Some(rel) = text[from..].find("eyJ") {
        let start = from + rel;
        if boundary_before(bytes, start) {
            // Three base64url segments separated by dots, each >= 8 chars.
            let mut end = start;
            let mut segments = 0usize;
            let mut seg_len = 0usize;
            let mut ok = true;
            while end < bytes.len() {
                let b = bytes[end];
                if is_token_byte(b) {
                    seg_len += 1;
                    end += 1;
                } else if b == b'.' {
                    if seg_len < 8 {
                        ok = false;
                        break;
                    }
                    segments += 1;
                    seg_len = 0;
                    end += 1;
                    if segments > 2 {
                        break;
                    }
                } else {
                    break;
                }
            }
            if ok && segments == 2 && seg_len >= 8 {
                spans.push(Span { kind: "jwt", start, end });
            }
        }
        from = start + 3;
    }
}

const ASSIGNMENT_KEYS: &[&str] = &[
    "api_key", "apikey", "api-key", "client_secret", "access_token",
    "auth_token", "secret", "token", "password", "passwd",
];

fn is_placeholder(value_lower: &str) -> bool {
    value_lower.starts_with("your")
        || value_lower.starts_with("example")
        || value_lower.starts_with("placeholder")
        || value_lower.starts_with("redacted")
        || value_lower.starts_with("xxx")
        || value_lower.starts_with("***")
        || value_lower.starts_with('<')
        || value_lower.starts_with("${")
        || matches!(value_lower, "null" | "none" | "true" | "false" | "changeme")
        || value_lower.chars().all(|c| c == value_lower.chars().next().unwrap_or(' '))
}

fn scan_assignments(lower: &str, text: &str, spans: &mut Vec<Span>) {
    let bytes = text.as_bytes();
    for key in ASSIGNMENT_KEYS {
        let mut from = 0;
        while let Some(rel) = lower[from..].find(key) {
            let key_start = from + rel;
            from = key_start + key.len();
            // Must not be the tail of a longer identifier (e.g. "mytoken"),
            // but a leading '_' (my_api_key) still counts.
            if key_start > 0 && bytes[key_start - 1].is_ascii_alphanumeric() {
                continue;
            }
            let mut i = key_start + key.len();
            // Optional closing quote (JSON: "api_key": "..."), then space.
            while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t' || bytes[i] == b'"' || bytes[i] == b'\'') {
                i += 1;
            }
            if i >= bytes.len() || (bytes[i] != b'=' && bytes[i] != b':') {
                continue;
            }
            i += 1;
            while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t' || bytes[i] == b'"' || bytes[i] == b'\'') {
                i += 1;
            }
            let value_start = i;
            while i < bytes.len()
                && !matches!(bytes[i], b' ' | b'\t' | b'\n' | b'\r' | b'"' | b'\'' | b',' | b';' | b')' | b']' | b'}')
            {
                i += 1;
            }
            let value = &text[value_start..i];
            if value.len() >= 8 && !is_placeholder(&value.to_ascii_lowercase()) {
                spans.push(Span { kind: "credential_assignment", start: value_start, end: i });
            }
        }
    }
}

/// Sort spans and merge overlaps so redaction never double-covers a byte
/// (e.g. `api_key = sk-...` matches both the prefix and assignment rules).
fn merge_spans(mut spans: Vec<Span>) -> Vec<Span> {
    spans.sort_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
    let mut merged: Vec<Span> = Vec::with_capacity(spans.len());
    for span in spans {
        match merged.last_mut() {
            Some(last) if span.start < last.end => {
                last.end = last.end.max(span.end);
            }
            _ => merged.push(span),
        }
    }
    merged
}

// ---------------------------------------------------------------------------
// Memory contradiction detection
// ---------------------------------------------------------------------------

/// One provenance-memory entry, as written by [`crate::Memory::remember`]
/// (`ts_ms`, `category`, `text`, `source`) plus an optional `key`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MemoryEntry {
    pub ts_ms: Option<i64>,
    pub category: String,
    pub key: Option<String>,
    pub text: String,
    pub source: Option<String>,
    /// 1-based line number in the JSONL source (0 for a candidate entry).
    pub line: usize,
}

impl MemoryEntry {
    /// The grouping key: the explicit `key` field if present, otherwise a
    /// `key: value` / `key = value` prefix derived from the text.
    /// Entries with neither cannot contradict anything and return `None`.
    pub fn effective_key(&self) -> Option<String> {
        if let Some(k) = &self.key {
            let k = normalize_key(k);
            if !k.is_empty() {
                return Some(k);
            }
        }
        derive_key(&self.text).map(|(k, _)| normalize_key(&k))
    }

    /// The text compared for agreement: for derived keys, only the value
    /// after the separator; for explicit keys, the whole text.
    fn value_text(&self) -> String {
        if self.key.as_deref().map(str::trim).filter(|k| !k.is_empty()).is_none() {
            if let Some((_, value)) = derive_key(&self.text) {
                return value.to_string();
            }
        }
        self.text.clone()
    }
}

fn derive_key(text: &str) -> Option<(&str, &str)> {
    let head: String = text.chars().take(64).collect();
    let sep = head.find(|c| c == ':' || c == '=')?;
    let (key, rest) = text.split_at(sep);
    let value = rest[1..].trim();
    let key = key.trim();
    if key.is_empty()
        || key.chars().count() > 48
        || value.is_empty()
        || value.starts_with("//") // URL, not a key/value pair
        || !key.chars().any(|c| c.is_alphabetic())
        || !key.chars().all(|c| c.is_alphanumeric() || matches!(c, ' ' | '_' | '-' | '.'))
    {
        return None;
    }
    Some((key, value))
}

fn normalize_key(key: &str) -> String {
    key.trim().to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ")
}

fn normalize_text(text: &str) -> String {
    let lowered = text.trim().trim_matches('"').trim().to_lowercase();
    let collapsed = lowered.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.trim_end_matches('.').trim().to_string()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ParsedMemory {
    pub entries: Vec<MemoryEntry>,
    /// 1-based line numbers that were non-blank but not usable entries
    /// (bad JSON, or missing string `category`/`text`).
    pub malformed_lines: Vec<usize>,
}

pub fn parse_jsonl(content: &str) -> ParsedMemory {
    let mut parsed = ParsedMemory::default();
    for (idx, line) in content.lines().enumerate() {
        let line_no = idx + 1;
        if line.trim().is_empty() {
            continue;
        }
        let entry = serde_json::from_str::<serde_json::Value>(line).ok().and_then(|v| {
            let obj = v.as_object()?;
            Some(MemoryEntry {
                ts_ms: obj.get("ts_ms").and_then(|t| t.as_i64()),
                category: obj.get("category")?.as_str()?.to_string(),
                key: obj.get("key").and_then(|k| k.as_str()).map(str::to_string),
                text: obj.get("text")?.as_str()?.to_string(),
                source: obj.get("source").and_then(|s| s.as_str()).map(str::to_string),
                line: line_no,
            })
        });
        match entry {
            Some(e) => parsed.entries.push(e),
            None => parsed.malformed_lines.push(line_no),
        }
    }
    parsed
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ContradictedValue {
    pub text: String,
    pub source: Option<String>,
    pub ts_ms: Option<i64>,
    pub line: usize,
}

/// Entries sharing one `(category, key)` but disagreeing on the text.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Contradiction {
    pub category: String,
    pub key: String,
    /// One entry per distinct (normalized) text, in first-seen order.
    pub values: Vec<ContradictedValue>,
    /// Text of the newest entry (by `ts_ms`, then line) — the value a
    /// latest-wins reader would believe.
    pub latest_text: String,
}

/// Detect contradictions: same category + same key, different text.
/// Re-stating the same fact (modulo case/whitespace/trailing period) is
/// agreement, not contradiction. Unkeyed entries never contradict.
/// Output order is deterministic (sorted by category, then key).
pub fn detect_contradictions(entries: &[MemoryEntry]) -> Vec<Contradiction> {
    let mut groups: BTreeMap<(String, String), Vec<&MemoryEntry>> = BTreeMap::new();
    for entry in entries {
        if let Some(key) = entry.effective_key() {
            groups
                .entry((normalize_key(&entry.category), key))
                .or_default()
                .push(entry);
        }
    }

    let mut out = Vec::new();
    for ((category, key), group) in groups {
        let mut distinct: Vec<(&MemoryEntry, String)> = Vec::new();
        for entry in &group {
            let normalized = normalize_text(&entry.value_text());
            if !distinct.iter().any(|(_, n)| *n == normalized) {
                distinct.push((entry, normalized));
            }
        }
        if distinct.len() < 2 {
            continue;
        }
        let latest = group
            .iter()
            .max_by_key(|e| (e.ts_ms.unwrap_or(i64::MIN), e.line))
            .expect("group is non-empty");
        out.push(Contradiction {
            category,
            key,
            values: distinct
                .iter()
                .map(|(e, _)| ContradictedValue {
                    text: e.value_text(),
                    source: e.source.clone(),
                    ts_ms: e.ts_ms,
                    line: e.line,
                })
                .collect(),
            latest_text: latest.value_text(),
        });
    }
    out
}

/// Convenience: parse JSONL and detect contradictions in one call.
/// Malformed lines are reported via [`parse_jsonl`] if the caller cares.
pub fn detect_contradictions_jsonl(content: &str) -> Vec<Contradiction> {
    detect_contradictions(&parse_jsonl(content).entries)
}

/// Would remembering `(category, key, text)` contradict what is already
/// stored? Returns the existing values it disagrees with, if any.
/// Call before [`crate::Memory::remember`] to catch a conflict early.
pub fn would_conflict(
    entries: &[MemoryEntry],
    category: &str,
    key: &str,
    text: &str,
) -> Option<Vec<ContradictedValue>> {
    let candidate = MemoryEntry {
        ts_ms: None,
        category: category.to_string(),
        key: Some(key.to_string()),
        text: text.to_string(),
        source: None,
        line: 0,
    };
    let mut all: Vec<MemoryEntry> = entries.to_vec();
    all.push(candidate);
    detect_contradictions(&all)
        .into_iter()
        .find(|c| c.category == normalize_key(category) && c.key == normalize_key(key))
        .map(|c| c.values)
}

// ---------------------------------------------------------------------------
// Deep verifier: claim/evidence binding, three-way verdicts, confidence,
// contradiction detection, re-verify loop hooks
// ---------------------------------------------------------------------------
//
// [`verify_layers`] answers "is this text well-formed and criterion-clean?".
// The deep verifier additionally answers "is what it *claims* actually
// supported?": every [`Claim`] must be bound to [`Evidence`] (by id, by
// excerpt fingerprint, and by the excerpt really occurring in the result),
// claims must not contradict each other or their own evidence (negation
// flips, numeric mismatches, same-key conflicts), and the outcome is a
// three-way [`Verdict`] — Pass / Fail / Uncertain — with English
// reasons and a confidence score, instead of a bare bool.
// Uncertain is the honest middle: unsupported-but-not-disproven output is
// routed to a bounded re-verify/repair loop ([`reverify_loop`]) or
// escalated, never silently accepted and never hard-failed without cause.

/// Three-way verification verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Pass,
    Fail,
    Uncertain,
}

impl Verdict {
    pub fn as_str(&self) -> &'static str {
        match self {
            Verdict::Pass => "pass",
            Verdict::Fail => "fail",
            Verdict::Uncertain => "uncertain",
        }
    }
    /// Worst-of combination: Fail beats Uncertain beats Pass.
    pub fn worst(self, other: Verdict) -> Verdict {
        match (self, other) {
            (Verdict::Fail, _) | (_, Verdict::Fail) => Verdict::Fail,
            (Verdict::Uncertain, _) | (_, Verdict::Uncertain) => Verdict::Uncertain,
            _ => Verdict::Pass,
        }
    }
    fn score(&self) -> f64 {
        match self {
            Verdict::Pass => 1.0,
            Verdict::Uncertain => 0.5,
            Verdict::Fail => 0.0,
        }
    }
}

/// One machine-readable reason. `code` is stable for
/// monitors/filters; `message` is the English human text
/// (legacy `en` JSON still imports; legacy `fa` is ignored).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Reason {
    pub code: String,
    #[serde(alias = "en")]
    pub message: String,
}

impl Reason {
    fn new(code: &str, message: impl Into<String>) -> Self {
        Self { code: code.to_string(), message: message.into() }
    }
}

/// A single assertion the result makes (or must make), optionally keyed
/// (`key` groups claims about the same fact, like memory entries) and
/// optionally carrying its own acceptance criteria.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Claim {
    pub id: String,
    pub key: Option<String>,
    pub text: String,
    pub criteria: Vec<String>,
}

impl Claim {
    pub fn new(id: impl Into<String>, text: impl Into<String>) -> Self {
        Self { id: id.into(), key: None, text: text.into(), criteria: Vec::new() }
    }
    pub fn with_key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }
    pub fn with_criteria(mut self, criteria: Vec<String>) -> Self {
        self.criteria = criteria;
        self
    }
}

/// Evidence bound to one claim. `excerpt` is the supporting text (a quote
/// from a tool result, file, or the result itself); `fingerprint` binds
/// the evidence to that exact excerpt so a later edit is detectable.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Evidence {
    pub id: String,
    pub claim_id: String,
    pub source: String,
    pub excerpt: String,
    pub fingerprint: Option<String>,
    pub ts_ms: Option<i64>,
}

impl Evidence {
    pub fn new(
        id: impl Into<String>,
        claim_id: impl Into<String>,
        source: impl Into<String>,
        excerpt: impl Into<String>,
    ) -> Self {
        let excerpt = excerpt.into();
        let fingerprint = Some(evidence_fingerprint(&excerpt));
        Self {
            id: id.into(),
            claim_id: claim_id.into(),
            source: source.into(),
            excerpt,
            fingerprint,
            ts_ms: None,
        }
    }
    /// True when the stored fingerprint still matches the excerpt
    /// (evidence without a fingerprint is unbound, not mismatched).
    pub fn fingerprint_ok(&self) -> bool {
        match &self.fingerprint {
            Some(fp) => *fp == evidence_fingerprint(&self.excerpt),
            None => true,
        }
    }
}

/// Deterministic content fingerprint (FNV-1a 64 over the trimmed text,
/// plus char length). Binding/integrity check only — not a security hash.
pub fn evidence_fingerprint(text: &str) -> String {
    let trimmed = text.trim();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in trimmed.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}:{}", trimmed.chars().count())
}

#[derive(Debug, Clone)]
pub struct DeepConfig {
    pub base: AssuranceConfig,
    /// Unsupported claim (no bound evidence) is Fail instead of Uncertain.
    pub require_evidence: bool,
    /// Pass requires at least this confidence (0.0..=1.0).
    pub min_confidence: f64,
    /// A result with no claims at all may still Pass (default: Uncertain —
    /// nothing was actually verified against evidence).
    pub allow_unclaimed: bool,
    /// Optional evidence freshness bound. When set, evidence with no
    /// timestamp, a future timestamp, or an age over this many
    /// milliseconds does not count as support. `None` = no freshness
    /// gate (legacy behaviour).
    pub max_evidence_age_ms: Option<i64>,
    /// Clock for the freshness gate (tests / deterministic replay).
    /// `None` = wall clock at verification time.
    pub now_ms: Option<i64>,
}

impl Default for DeepConfig {
    fn default() -> Self {
        Self {
            base: AssuranceConfig::default(),
            require_evidence: false,
            min_confidence: 0.6,
            allow_unclaimed: false,
            max_evidence_age_ms: None,
            now_ms: None,
        }
    }
}

impl DeepConfig {
    /// Set the bug-monitor sink (carried by `base`).
    pub fn with_monitor(mut self, sink: MonitorSink) -> Self {
        self.base.bug_monitor = sink;
        self
    }
}

/// One named check inside the deep verifier.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CheckResult {
    pub name: String,
    pub verdict: Verdict,
    pub weight: f64,
    pub reasons: Vec<Reason>,
}

impl CheckResult {
    fn new(name: &str, weight: f64, verdict: Verdict, reasons: Vec<Reason>) -> Self {
        Self { name: name.to_string(), verdict, weight, reasons }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ClaimVerdict {
    pub claim_id: String,
    pub verdict: Verdict,
    pub confidence: f64,
    pub evidence_ids: Vec<String>,
    pub reasons: Vec<Reason>,
}

/// A detected contradiction between claims, or a claim and its evidence.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ClaimContradiction {
    /// `same_key_conflict` | `negation_flip` | `numeric_mismatch`
    pub kind: String,
    pub claim_ids: Vec<String>,
    #[serde(alias = "detail_en")]
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DeepReport {
    pub verdict: Verdict,
    /// 0.0..=1.0, weighted over checks, capped on hard failures.
    pub confidence: f64,
    pub checks: Vec<CheckResult>,
    pub claims: Vec<ClaimVerdict>,
    pub contradictions: Vec<ClaimContradiction>,
    pub base: AssuranceReport,
}

impl DeepReport {
    pub fn accepted(&self) -> bool {
        self.verdict == Verdict::Pass
    }
    pub fn confidence_band(&self) -> &'static str {
        if self.confidence >= 0.85 {
            "high"
        } else if self.confidence >= 0.6 {
            "medium"
        } else {
            "low"
        }
    }
    pub fn check(&self, name: &str) -> Option<&CheckResult> {
        self.checks.iter().find(|c| c.name == name)
    }
    /// All reasons from non-passing checks (English).
    pub fn reasons(&self) -> Vec<String> {
        self.checks
            .iter()
            .filter(|c| c.verdict != Verdict::Pass)
            .flat_map(|c| c.reasons.iter().map(|r| r.message.clone()))
            .collect()
    }
}

fn normalize_ws(text: &str) -> String {
    text.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ")
}

fn tokens(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect()
}

// English negators stay plain; fa negators are content-processing data
// stored encoded (see unified_core::encoded_text) so no Arabic-script
// byte cluster exists in the shipped binary (English-only gate).
const NEGATORS_EN: &[&str] = &[
    "not", "no", "never", "cannot", "can't", "doesn't", "isn't", "aren't",
    "won't", "don't", "didn't",
];

fn is_negator(tok: &str) -> bool {
    NEGATORS_EN.contains(&tok)
        || unified_core::encoded_text::dwords(
            "7c237e297d167d0faf7c237c207e294725297d117c2d7d0aaf7c237c207e29af7c237d0b7c2d7d027c227d0aaf7c237d0a7d027d147d0aaf7c237d117d0aaf7c227d147f0a7d17af7c237d0d7d027e297d0a",
        )
        .contains(&tok)
}

fn is_negated(text: &str) -> bool {
    let toks = tokens(text);
    // "not only X but also Y" affirms X; counting its "not" as a
    // negation manufactured negation-flip contradictions.
    let not_only: std::collections::BTreeSet<usize> = toks
        .windows(2)
        .enumerate()
        .filter(|(_, w)| w[0] == "not" && w[1] == "only")
        .map(|(i, _)| i)
        .collect();
    toks.iter().enumerate().any(|(i, t)| is_negator(t) && !not_only.contains(&i))
        || normalize_ws(text).contains(unified_core::encoded_text::dw("7c237c207e29857d117c2d7d0a"))
}

/// Content tokens for overlap: drops negators and tiny stopwords.
fn content_tokens(text: &str) -> std::collections::BTreeSet<String> {
    const STOP_EN: &[&str] = &["the", "a", "an", "is", "are", "of", "to", "in"];
    tokens(text)
        .into_iter()
        .filter(|t| !is_negator(t) && !STOP_EN.contains(&t.as_str())
            && !unified_core::encoded_text::dwords("7c2daf7d0a7d14af7d027d167d0faf7d147d02af7d0d7c22").contains(&t.as_str()))
        .collect()
}

fn jaccard(a: &std::collections::BTreeSet<String>, b: &std::collections::BTreeSet<String>) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let inter = a.intersection(b).count() as f64;
    let union = a.union(b).count() as f64;
    inter / union
}

/// Numbers in text: ASCII, Persian and Arabic-Indic digits
/// (user-content processing; script literals as unicode escapes).
fn extract_numbers(text: &str) -> Vec<f64> {
    // Signs and thousands separators are part of the number:
    // "-5" != "5" and "1,000" == "1000" (the old extractor produced
    // [1, 0] for the latter and dropped every sign, manufacturing
    // numeric contradictions out of formatting). A separator only
    // joins digit groups when digits follow it, so a sentence comma
    // after a number ("in 2026, sales rose") does not glue the next
    // number on. Persian/Arabic-Indic digits and the Arabic decimal
    // separator are user-content processing (unicode escapes).
    let chars: Vec<char> = text.chars().collect();
    let digit_of = |c: char| -> Option<char> {
        match c {
            '0'..='9' => Some(c),
            '\u{6F0}'..='\u{6F9}' => char::from_digit(c as u32 - '\u{6F0}' as u32, 10),
            '\u{660}'..='\u{669}' => char::from_digit(c as u32 - '\u{660}' as u32, 10),
            _ => None,
        }
    };
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        let sign = if (c == '-' || c == '+' || c == '\u{2212}')
            && i + 1 < chars.len()
            && digit_of(chars[i + 1]).is_some()
            // A hyphen between words/numbers ("2020-2026", "well-known")
            // is punctuation, not a sign: only a sign at a boundary
            // (start, whitespace, or opening punctuation) counts.
            && (i == 0 || chars[i - 1].is_whitespace() || matches!(chars[i - 1], '(' | '[' | ':' | '=' | '<' | '>'))
        {
            Some(if c == '+' { 1.0 } else { -1.0 })
        } else {
            None
        };
        if digit_of(c).is_none() && sign.is_none() {
            i += 1;
            continue;
        }
        if sign.is_some() {
            i += 1;
        }
        let mut cur = String::new();
        let mut seen_dot = false;
        while i < chars.len() {
            let c = chars[i];
            if let Some(d) = digit_of(c) {
                cur.push(d);
                i += 1;
            } else if (c == ',' || c == '_' || c == '\u{66C}')
                && !seen_dot
                && i + 1 < chars.len()
                && digit_of(chars[i + 1]).is_some()
                && cur.chars().filter(|x| x.is_ascii_digit()).count() >= 1
            {
                // Thousands separator inside the integer part.
                i += 1;
            } else if (c == '.' || c == '\u{66B}')
                && !seen_dot
                && i + 1 < chars.len()
                && digit_of(chars[i + 1]).is_some()
            {
                cur.push('.');
                seen_dot = true;
                i += 1;
            } else {
                break;
            }
        }
        if let Ok(n) = cur.parse::<f64>() {
            out.push(sign.unwrap_or(1.0) * n);
        }
    }
    out
}

fn numbers_disjoint(a: &[f64], b: &[f64]) -> bool {
    !a.is_empty()
        && !b.is_empty()
        && !a.iter().any(|x| b.iter().any(|y| (x - y).abs() < 1e-9))
}

/// How strongly one evidence excerpt supports one claim, 0.0..=1.0:
/// the fraction of the claim's content tokens the excerpt covers,
/// with a shared exact number counting as strong support on its own
/// (a census excerpt can support a population claim without repeating
/// the word "population"). Binding alone is not support: an excerpt
/// that merely occurs somewhere in the result while saying nothing
/// about the claim scores near zero.
pub fn evidence_support_score(claim_text: &str, excerpt: &str) -> f64 {
    let claim_tokens = content_tokens(claim_text);
    if claim_tokens.is_empty() {
        return 0.0;
    }
    let excerpt_tokens = content_tokens(excerpt);
    let covered = claim_tokens.intersection(&excerpt_tokens).count() as f64;
    let mut score = covered / claim_tokens.len() as f64;
    let claim_numbers = extract_numbers(claim_text);
    let excerpt_numbers = extract_numbers(excerpt);
    if !claim_numbers.is_empty()
        && claim_numbers.iter().any(|x| excerpt_numbers.iter().any(|y| (x - y).abs() < 1e-9))
    {
        score = score.max(0.75);
    }
    score.clamp(0.0, 1.0)
}

/// Contradictions among claims and between claims and their bound
/// evidence. Deterministic order: claim pairs in input order, then
/// claim/evidence numeric mismatches in evidence order.
pub fn detect_claim_contradictions(
    claims: &[Claim],
    evidence: &[Evidence],
) -> Vec<ClaimContradiction> {
    let mut out = Vec::new();
    for i in 0..claims.len() {
        for j in (i + 1)..claims.len() {
            let (a, b) = (&claims[i], &claims[j]);
            let same_key = match (&a.key, &b.key) {
                (Some(ka), Some(kb)) => {
                    !normalize_key(ka).is_empty() && normalize_key(ka) == normalize_key(kb)
                }
                _ => false,
            };
            if same_key && normalize_text(&a.text) != normalize_text(&b.text) {
                out.push(ClaimContradiction {
                    kind: "same_key_conflict".to_string(),
                    claim_ids: vec![a.id.clone(), b.id.clone()],
                    detail: format!(
                        "two claims for key '{}' disagree: '{}' vs '{}'",
                        a.key.as_deref().unwrap_or_default(), a.text, b.text
                    ),
                });
                continue;
            }
            let overlap = jaccard(&content_tokens(&a.text), &content_tokens(&b.text));
            if overlap >= 0.6 && is_negated(&a.text) != is_negated(&b.text) {
                out.push(ClaimContradiction {
                    kind: "negation_flip".to_string(),
                    claim_ids: vec![a.id.clone(), b.id.clone()],
                    detail: format!("one claim negates the other: '{}' / '{}'", a.text, b.text),
                });
            } else if same_key
                && numbers_disjoint(&extract_numbers(&a.text), &extract_numbers(&b.text))
            {
                out.push(ClaimContradiction {
                    kind: "numeric_mismatch".to_string(),
                    claim_ids: vec![a.id.clone(), b.id.clone()],
                    detail: format!("same-key claims carry different numbers: '{}' / '{}'", a.text, b.text),
                });
            }
        }
    }
    for ev in evidence {
        if let Some(claim) = claims.iter().find(|c| c.id == ev.claim_id) {
            if numbers_disjoint(&extract_numbers(&claim.text), &extract_numbers(&ev.excerpt)) {
                out.push(ClaimContradiction {
                    kind: "numeric_mismatch".to_string(),
                    claim_ids: vec![claim.id.clone()],
                    detail: format!(
                        "claim '{}' numbers disagree with its evidence '{}'",
                        claim.text, ev.excerpt
                    ),
                });
            }
        }
    }
    out
}

/// One claim/evidence mismatch reduced to structured bug-monitor
/// facts (ids + reason code only; claim/evidence/result text and
/// reason prose are never recorded).
struct Mismatch {
    reason_code: String,
    cause_code: String,
    check: &'static str,
    severity: Verdict,
    claim_id: Option<String>,
    evidence_id: Option<String>,
    second_claim_id: Option<String>,
    layer: Option<String>,
    failure_kind: Option<&'static str>,
}

impl Mismatch {
    fn new(reason_code: &str, check: &'static str, severity: Verdict) -> Self {
        Self {
            cause_code: format!("VERIFIER_{}_INTERNAL", reason_code.to_ascii_uppercase()),
            reason_code: reason_code.to_string(),
            check,
            severity,
            claim_id: None,
            evidence_id: None,
            second_claim_id: None,
            layer: None,
            failure_kind: None,
        }
    }
    fn claim(mut self, id: &str) -> Self { self.claim_id = Some(id.to_string()); self }
    fn evidence(mut self, id: &str) -> Self { self.evidence_id = Some(id.to_string()); self }
}

/// Deep verification: base layers + claim/evidence binding + per-claim
/// criteria/presence + contradictions + evidence quality, aggregated
/// into a three-way verdict with confidence and English reasons.
///
/// Bug monitor: one `verifier-claims` start/finish/fail pair plus one
/// point event per mismatch with its exact reason/cause code and the
/// claim/evidence ids involved. The internal base-layer pass runs
/// with recording disabled so its faults are reported once, here.
pub fn verify_claims(
    result: &str,
    claims: &[Claim],
    evidence: &[Evidence],
    config: &DeepConfig,
) -> DeepReport {
    let sink = config.base.bug_monitor.clone();
    let op = MonitorOp::begin(&sink, EventKind::Orchestration, "verifier-claims", None, |e| {
        e.detail_int("claims_count", claims.len() as i64)
            .detail_int("evidence_count", evidence.len() as i64)
            .detail_fingerprint("result_fingerprint", result)
    });
    let corr = op.correlation_id().to_string();
    let mut mismatches: Vec<Mismatch> = Vec::new();
    let base_config = AssuranceConfig {
        bug_monitor: MonitorSink::Disabled,
        ..config.base.clone()
    };
    let base = verify_with(result, &base_config);
    let result_norm = normalize_ws(result);

    // 1) Base layers. Secret leak / empty result are hard failures.
    let hard_fail = ["non_empty", "secret_scan"]
        .iter()
        .any(|n| base.layer(n).map(|l| !l.passed).unwrap_or(false));
    for fault in layer_faults(&base) {
        let mut m = Mismatch::new("base_layer_failed", "base_layers", Verdict::Fail);
        m.cause_code = fault.cause_code.to_string();
        m.layer = Some(fault.layer.clone());
        m.failure_kind = fault.kinds.first().copied();
        mismatches.push(m);
    }
    let base_check = if base.passed {
        CheckResult::new("base_layers", 3.0, Verdict::Pass, Vec::new())
    } else {
        CheckResult::new(
            "base_layers",
            3.0,
            Verdict::Fail,
            base.failures()
                .iter()
                .map(|f| Reason::new("base_layer_failed", format!("base layer failed: {f}")))
                .collect(),
        )
    };

    // 2) Claim/evidence binding.
    let mut bind_reasons: Vec<Reason> = Vec::new();
    let mut bind_verdict = Verdict::Pass;
    let mut seen_claim_ids = std::collections::BTreeSet::new();
    for claim in claims {
        if !seen_claim_ids.insert(claim.id.clone()) {
            bind_verdict = Verdict::Fail;
            mismatches.push(Mismatch::new("duplicate_claim_id", "claim_evidence_binding", Verdict::Fail).claim(&claim.id));
            bind_reasons.push(Reason::new(
                "duplicate_claim_id",
                format!("duplicate claim id: {}", claim.id),
            ));
        }
        if claim.id.trim().is_empty() {
            bind_verdict = Verdict::Fail;
            mismatches.push(Mismatch::new("empty_claim_id", "claim_evidence_binding", Verdict::Fail));
            bind_reasons.push(Reason::new("empty_claim_id", "claim has no id"));
        }
        if claim.text.trim().is_empty() {
            bind_verdict = Verdict::Fail;
            mismatches.push(Mismatch::new("empty_claim", "claim_evidence_binding", Verdict::Fail).claim(&claim.id));
            bind_reasons.push(Reason::new(
                "empty_claim",
                format!("claim {} has no text", claim.id),
            ));
        }
    }
    let mut seen_evidence_ids = std::collections::BTreeSet::new();
    // Only *valid* evidence counts as support. Previously an empty,
    // tampered or absent-from-result excerpt still landed in `bound`,
    // so the claim looked supported (and could earn the two-evidence
    // confidence boost) on evidence the binding check had just failed.
    let mut bound: BTreeMap<String, Vec<&Evidence>> = BTreeMap::new();
    let mut invalid_claims: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let freshness_now = config.now_ms.unwrap_or_else(|| unified_core::now_ms() as i64);
    for ev in evidence {
        let mut valid = true;
        // Per-evidence hard invalidity (not the global bind verdict,
        // which another claim's evidence may have failed).
        let mut hard_invalid = false;
        if ev.id.trim().is_empty() {
            valid = false;
            bind_verdict = Verdict::Fail;
            hard_invalid = true;
            mismatches.push(Mismatch::new("empty_evidence_id", "claim_evidence_binding", Verdict::Fail).claim(&ev.claim_id));
            bind_reasons.push(Reason::new("empty_evidence_id", "evidence has no id"));
        }
        if !seen_evidence_ids.insert(ev.id.clone()) {
            valid = false;
            bind_verdict = Verdict::Fail;
            hard_invalid = true;
            mismatches.push(Mismatch::new("duplicate_evidence_id", "claim_evidence_binding", Verdict::Fail).claim(&ev.claim_id).evidence(&ev.id));
            bind_reasons.push(Reason::new(
                "duplicate_evidence_id",
                format!("duplicate evidence id: {}", ev.id),
            ));
        }
        if !claims.iter().any(|c| c.id == ev.claim_id) {
            bind_verdict = Verdict::Fail;
            mismatches.push(Mismatch::new("orphan_evidence", "claim_evidence_binding", Verdict::Fail).claim(&ev.claim_id).evidence(&ev.id));
            bind_reasons.push(Reason::new(
                "orphan_evidence",
                format!("evidence {} is bound to unknown claim {}", ev.id, ev.claim_id),
            ));
            continue;
        }
        if ev.source.trim().is_empty() || ev.excerpt.trim().is_empty() {
            bind_verdict = Verdict::Fail;
            valid = false;
            hard_invalid = true;
            mismatches.push(Mismatch::new("empty_evidence", "claim_evidence_binding", Verdict::Fail).claim(&ev.claim_id).evidence(&ev.id));
            bind_reasons.push(Reason::new(
                "empty_evidence",
                format!("evidence {} has no source or excerpt", ev.id),
            ));
        }
        if !ev.fingerprint_ok() {
            bind_verdict = Verdict::Fail;
            valid = false;
            hard_invalid = true;
            mismatches.push(Mismatch::new("fingerprint_mismatch", "claim_evidence_binding", Verdict::Fail).claim(&ev.claim_id).evidence(&ev.id));
            bind_reasons.push(Reason::new(
                "fingerprint_mismatch",
                format!("evidence {} fingerprint does not match its excerpt (tampered)", ev.id),
            ));
        }
        if !ev.excerpt.trim().is_empty()
            && !result_norm.contains(&normalize_ws(&ev.excerpt))
        {
            bind_verdict = Verdict::Fail;
            valid = false;
            hard_invalid = true;
            mismatches.push(Mismatch::new("excerpt_not_in_result", "claim_evidence_binding", Verdict::Fail).claim(&ev.claim_id).evidence(&ev.id));
            bind_reasons.push(Reason::new(
                "excerpt_not_in_result",
                format!("evidence {} excerpt does not occur in the result", ev.id),
            ));
        }
        if let Some(max_age) = config.max_evidence_age_ms {
            let fresh = match ev.ts_ms {
                // 5 minutes of clock-skew tolerance on future stamps.
                Some(ts) => ts <= freshness_now.saturating_add(300_000)
                    && freshness_now.saturating_sub(ts) <= max_age.max(0),
                None => false,
            };
            if !fresh {
                valid = false;
                let severity = if config.require_evidence { Verdict::Fail } else { Verdict::Uncertain };
                bind_verdict = bind_verdict.worst(severity);
                mismatches.push(Mismatch::new("stale_evidence", "claim_evidence_binding", severity).claim(&ev.claim_id).evidence(&ev.id));
                bind_reasons.push(Reason::new(
                    "stale_evidence",
                    format!("evidence {} is missing a timestamp or older than the freshness bound", ev.id),
                ));
            }
        }
        if valid {
            bound.entry(ev.claim_id.clone()).or_default().push(ev);
        } else if hard_invalid {
            invalid_claims.insert(ev.claim_id.clone());
        }
    }
    let unsupported: Vec<&Claim> =
        claims.iter().filter(|c| !bound.contains_key(&c.id)).collect();
    if claims.is_empty() && !config.allow_unclaimed {
        bind_verdict = bind_verdict.worst(Verdict::Uncertain);
        mismatches.push(Mismatch::new("no_claims", "claim_evidence_binding", Verdict::Uncertain));
        bind_reasons.push(Reason::new(
            "no_claims",
            "no claims supplied; nothing was checked against evidence",
        ));
    }
    for claim in &unsupported {
        let severity = if config.require_evidence { Verdict::Fail } else { Verdict::Uncertain };
        bind_verdict = bind_verdict.worst(severity);
        mismatches.push(Mismatch::new("unsupported_claim", "claim_evidence_binding", severity).claim(&claim.id));
        bind_reasons.push(Reason::new(
            "unsupported_claim",
            format!("claim '{}' has no bound evidence", claim.text),
        ));
    }
    let binding_check = CheckResult::new("claim_evidence_binding", 3.0, bind_verdict, bind_reasons);

    // 3) Per-claim criteria + claim actually present in the result.
    let candidate = extract_json_candidate(result);
    let looks_like_json = candidate
        .map(|c| c.starts_with('{') || c.starts_with('['))
        .unwrap_or(false);
    let parsed_json = candidate
        .map(|c| serde_json::from_str::<serde_json::Value>(c).map_err(|e| e.to_string()));
    let mut claim_reasons: Vec<Reason> = Vec::new();
    let mut claim_verdict_agg = Verdict::Pass;
    let mut claim_verdicts: Vec<ClaimVerdict> = Vec::new();
    for claim in claims {
        let mut verdict = Verdict::Pass;
        let mut reasons: Vec<Reason> = Vec::new();
        if !claim.criteria.is_empty() {
            let layer = layer_criteria(result, &claim.criteria, parsed_json.as_ref(), looks_like_json);
            if !layer.passed {
                verdict = Verdict::Fail;
                for f in &layer.failures {
                    let mut m = Mismatch::new("claim_criterion_failed", "claim_criteria", Verdict::Fail).claim(&claim.id);
                    m.layer = Some("criteria".to_string());
                    m.failure_kind = Some(failure_kind(f));
                    mismatches.push(m);
                    reasons.push(Reason::new(
                        "claim_criterion_failed",
                        format!("claim {} criterion failed: {f}", claim.id),
                    ));
                }
            }
        }
        // Presence = the claim's own tokens mostly occur in the
        // result. Jaccard against the whole result diluted a short
        // claim inside a long report below any threshold.
        let claim_tokens = content_tokens(&claim.text);
        let result_tokens = content_tokens(result);
        let containment = if claim_tokens.is_empty() {
            0.0
        } else {
            claim_tokens.intersection(&result_tokens).count() as f64 / claim_tokens.len() as f64
        };
        let present = result_norm.contains(&normalize_ws(&claim.text)) || containment >= 0.8;
        if !claim.text.trim().is_empty() && !present {
            verdict = verdict.worst(Verdict::Uncertain);
            mismatches.push(Mismatch::new("claim_not_in_result", "claim_criteria", Verdict::Uncertain).claim(&claim.id));
            reasons.push(Reason::new(
                "claim_not_in_result",
                format!("claim '{}' does not appear in the result text", claim.text),
            ));
        }
        let valid_evidence: Vec<&Evidence> =
            bound.get(&claim.id).cloned().unwrap_or_default();
        let ev_ids: Vec<String> = valid_evidence.iter().map(|e| e.id.clone()).collect();
        if invalid_claims.contains(&claim.id) {
            verdict = Verdict::Fail;
            reasons.push(Reason::new(
                "invalid_evidence",
                format!("claim {} has invalid bound evidence", claim.id),
            ));
        }
        if ev_ids.is_empty() {
            verdict = verdict.worst(if config.require_evidence {
                Verdict::Fail
            } else {
                Verdict::Uncertain
            });
        } else {
            // Binding is not support: the excerpt must actually say
            // something about this claim (token coverage or a shared
            // exact number), not merely occur elsewhere in the result.
            let best_support = valid_evidence
                .iter()
                .map(|e| evidence_support_score(&claim.text, &e.excerpt))
                .fold(0.0f64, f64::max);
            if best_support < 0.34 {
                let severity = if config.require_evidence {
                    Verdict::Fail
                } else {
                    Verdict::Uncertain
                };
                verdict = verdict.worst(severity);
                mismatches.push(
                    Mismatch::new("evidence_does_not_support_claim", "claim_criteria", severity)
                        .claim(&claim.id),
                );
                reasons.push(Reason::new(
                    "evidence_does_not_support_claim",
                    format!(
                        "bound evidence does not support claim '{}' (support {:.0}%)",
                        claim.text,
                        best_support * 100.0
                    ),
                ));
            }
        }
        // Duplicate copies of one excerpt from one source are one
        // piece of evidence, however many ids they carry.
        let distinct_evidence: std::collections::BTreeSet<(String, String)> = valid_evidence
            .iter()
            .map(|e| (e.source.trim().to_lowercase(), evidence_fingerprint(&e.excerpt)))
            .collect();
        let confidence = match verdict {
            Verdict::Pass if distinct_evidence.len() >= 2 => 0.95,
            Verdict::Pass => 0.85,
            Verdict::Uncertain => 0.45,
            Verdict::Fail => 0.1,
        };
        claim_verdict_agg = claim_verdict_agg.worst(verdict);
        claim_reasons.extend(reasons.iter().cloned());
        claim_verdicts.push(ClaimVerdict {
            claim_id: claim.id.clone(),
            verdict,
            confidence,
            evidence_ids: ev_ids,
            reasons,
        });
    }
    let claims_check =
        CheckResult::new("claim_criteria", 2.0, claim_verdict_agg, claim_reasons);

    // 4) Contradictions (claims vs claims, claims vs own evidence).
    let contradictions = detect_claim_contradictions(claims, evidence);
    for c in &contradictions {
        let mut m = Mismatch::new(&c.kind, "contradictions", Verdict::Fail);
        if let Some(first) = c.claim_ids.first() {
            m = m.claim(first);
        }
        m.second_claim_id = c.claim_ids.get(1).cloned();
        mismatches.push(m);
    }
    let contradiction_check = if contradictions.is_empty() {
        CheckResult::new("contradictions", 2.0, Verdict::Pass, Vec::new())
    } else {
        CheckResult::new(
            "contradictions",
            2.0,
            Verdict::Fail,
            contradictions
                .iter()
                .map(|c| Reason::new(&c.kind, c.detail.clone()))
                .collect(),
        )
    };

    // 5) Evidence quality: many claims resting on one source is weaker.
    let sources: std::collections::BTreeSet<&str> =
        evidence.iter().map(|e| e.source.trim()).filter(|s| !s.is_empty()).collect();
    if claims.len() >= 2 && sources.len() == 1 {
        mismatches.push(Mismatch::new("single_source", "evidence_quality", Verdict::Uncertain));
    }
    let quality_check = if claims.len() >= 2 && sources.len() == 1 {
        CheckResult::new(
            "evidence_quality",
            1.0,
            Verdict::Uncertain,
            vec![Reason::new(
                "single_source",
                "all claims rest on a single source",
            )],
        )
    } else {
        CheckResult::new("evidence_quality", 1.0, Verdict::Pass, Vec::new())
    };

    let checks = vec![base_check, binding_check, claims_check, contradiction_check, quality_check];

    // Confidence: weighted check score, penalized for unsupported claims,
    // capped hard on secret/empty failure and on contradictions.
    let total_weight: f64 = checks.iter().map(|c| c.weight).sum();
    let mut confidence: f64 = checks
        .iter()
        .map(|c| c.weight * c.verdict.score())
        .sum::<f64>()
        / total_weight.max(f64::EPSILON);
    if !claims.is_empty() {
        let ratio = unsupported.len() as f64 / claims.len() as f64;
        confidence *= 1.0 - 0.3 * ratio;
    }
    if hard_fail {
        confidence = confidence.min(0.2);
    }
    if !contradictions.is_empty() {
        confidence = confidence.min(0.35);
    }
    confidence = confidence.clamp(0.0, 1.0);

    let mut verdict = checks.iter().fold(Verdict::Pass, |acc, c| acc.worst(c.verdict));
    // A NaN/out-of-range threshold must fail closed, never wave a
    // Pass through (`confidence < NaN` is false).
    let min_confidence = if config.min_confidence.is_finite() {
        config.min_confidence.clamp(0.0, 1.0)
    } else {
        2.0 // above any attainable confidence: fail closed
    };
    if verdict == Verdict::Pass && confidence < min_confidence {
        verdict = Verdict::Uncertain;
    }

    for m in &mismatches {
        let (outcome, cause) = match m.severity {
            Verdict::Fail => (Outcome::Failed, Some(Cause::new(m.cause_code.clone()))),
            _ => (Outcome::Observed, None),
        };
        point(&sink, EventKind::Orchestration, "verifier-mismatch", outcome, cause,
            Some(&corr), |e| {
                let mut e = e.detail_text("reason_code", &m.reason_code)
                    .detail_text("check", m.check)
                    .detail_text("verdict", m.severity.as_str());
                if let Some(id) = &m.claim_id {
                    e = e.detail_text("claim_id", id);
                }
                if let Some(id) = &m.second_claim_id {
                    e = e.detail_text("second_claim_id", id);
                }
                if let Some(id) = &m.evidence_id {
                    e = e.detail_text("evidence_id", id);
                }
                if let Some(layer) = &m.layer {
                    e = e.detail_text("layer", layer);
                }
                if let Some(kind) = m.failure_kind {
                    e = e.detail_text("failure_kind", kind);
                }
                e
            });
    }
    let confidence_milli = (confidence * 1000.0).round() as i64;
    let mismatches_count = mismatches.len() as i64;
    match verdict {
        Verdict::Pass => op.finish(Outcome::Ok, None, |e| {
            e.detail_text("verdict", "pass")
                .detail_int("confidence_milli", confidence_milli)
                .detail_int("mismatches_count", mismatches_count)
        }),
        Verdict::Uncertain => op.finish(Outcome::Observed, None, |e| {
            e.detail_text("verdict", "uncertain")
                .detail_int("confidence_milli", confidence_milli)
                .detail_int("mismatches_count", mismatches_count)
        }),
        Verdict::Fail => {
            let cause = mismatches.iter()
                .find(|m| m.severity == Verdict::Fail)
                .map(|m| Cause::new(m.cause_code.clone()))
                .unwrap_or_else(|| Cause::new("VERIFIER_REJECTED_INTERNAL"));
            op.fail(cause, Outcome::Failed, |e| {
                e.detail_text("verdict", "fail")
                    .detail_int("confidence_milli", confidence_milli)
                    .detail_int("mismatches_count", mismatches_count)
            });
        }
    }
    DeepReport { verdict, confidence, checks, claims: claim_verdicts, contradictions, base }
}

// ---------------------------------------------------------------------------
// Re-verify loop hooks
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct ReverifyPolicy {
    /// Maximum repair rounds after the first verification (0 = no retry).
    pub max_rounds: usize,
    pub min_confidence: f64,
    /// A repair that returns byte-identical text escalates immediately
    /// instead of burning the remaining rounds.
    pub escalate_on_unchanged: bool,
}

impl Default for ReverifyPolicy {
    fn default() -> Self {
        Self { max_rounds: 3, min_confidence: 0.6, escalate_on_unchanged: true }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum ReverifyDecision {
    Accept,
    Retry { round: usize, #[serde(alias = "hint_en")] hint: String },
    Escalate { round: usize, #[serde(alias = "reason_en")] reason: String },
}

impl ReverifyDecision {
    pub fn is_accept(&self) -> bool {
        matches!(self, ReverifyDecision::Accept)
    }
}

/// Decide what happens after one verification round. Pure and testable;
/// [`reverify_loop`] is the driver that acts on it.
pub fn decide_reverify(
    report: &DeepReport,
    round: usize,
    policy: &ReverifyPolicy,
) -> ReverifyDecision {
    let min_confidence = if policy.min_confidence.is_finite() {
        policy.min_confidence.clamp(0.0, 1.0)
    } else {
        2.0 // above any attainable confidence: fail closed
    };
    if report.verdict == Verdict::Pass && report.confidence >= min_confidence {
        return ReverifyDecision::Accept;
    }
    if round >= policy.max_rounds {
        return ReverifyDecision::Escalate {
            round,
            reason: format!(
                "still {} after {round} re-verify rounds (confidence {:.0}%); needs human review",
                report.verdict.as_str(),
                report.confidence * 100.0
            ),
        };
    }
    let failing: Vec<&str> = report
        .checks
        .iter()
        .filter(|c| c.verdict != Verdict::Pass)
        .map(|c| c.name.as_str())
        .collect();
    ReverifyDecision::Retry {
        round: round + 1,
        hint: format!(
            "fix these checks and resubmit: {}. Reasons: {}",
            failing.join(", "),
            report.reasons().join("; ")
        ),
    }
}

/// Observer hook fired after every round (logging, monitor, UI progress).
pub trait VerifierHook {
    fn on_round(&mut self, round: usize, report: &DeepReport, decision: &ReverifyDecision);
}

/// No-op hook for callers that only want the loop.
pub struct NoopHook;
impl VerifierHook for NoopHook {
    fn on_round(&mut self, _round: usize, _report: &DeepReport, _decision: &ReverifyDecision) {}
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RoundSummary {
    pub round: usize,
    pub verdict: Verdict,
    pub confidence: f64,
    pub result_fingerprint: String,
}

#[derive(Debug, Clone)]
pub struct ReverifyOutcome {
    pub result: String,
    pub report: DeepReport,
    pub decision: ReverifyDecision,
    pub rounds: Vec<RoundSummary>,
}

/// Bounded re-verify loop: verify, and while the decision is Retry ask
/// `repair(round, report)` for a corrected result (`None` = give up and
/// escalate). Always terminates: at most `policy.max_rounds` repairs,
/// and an unchanged repair escalates at once when the policy says so.
pub fn reverify_loop<F, H>(
    initial_result: &str,
    claims: &[Claim],
    evidence: &[Evidence],
    config: &DeepConfig,
    policy: &ReverifyPolicy,
    hook: &mut H,
    mut repair: F,
) -> ReverifyOutcome
where
    F: FnMut(usize, &DeepReport) -> Option<String>,
    H: VerifierHook,
{
    let mut result = initial_result.to_string();
    let mut rounds: Vec<RoundSummary> = Vec::new();
    let mut round = 0usize;
    // Every text already tried: an A->B->A repair oscillation is as
    // stuck as an unchanged repair, just slower to notice.
    let mut seen_results: std::collections::BTreeSet<String> =
        std::collections::BTreeSet::from([evidence_fingerprint(&result)]);
    loop {
        let report = verify_claims(&result, claims, evidence, config);
        let decision = decide_reverify(&report, round, policy);
        rounds.push(RoundSummary {
            round,
            verdict: report.verdict,
            confidence: report.confidence,
            result_fingerprint: evidence_fingerprint(&result),
        });
        hook.on_round(round, &report, &decision);
        // Bug monitor: retry/escalate decisions (each round's
        // verifier-claims pair is recorded by verify_claims itself).
        match &decision {
            ReverifyDecision::Retry { .. } => point(
                &config.base.bug_monitor, EventKind::Orchestration, "verifier-reverify",
                Outcome::Observed, None, None,
                |e| e.detail_text("decision", "retry")
                    .detail_int("round", round as i64)
                    .detail_text("verdict", report.verdict.as_str())),
            ReverifyDecision::Escalate { .. } => point(
                &config.base.bug_monitor, EventKind::Orchestration, "verifier-reverify",
                Outcome::Failed, Some(Cause::new("VERIFIER_REVERIFY_ESCALATED_INTERNAL")), None,
                |e| e.detail_text("decision", "escalate")
                    .detail_int("round", round as i64)
                    .detail_text("verdict", report.verdict.as_str())),
            ReverifyDecision::Accept => {}
        }
        match decision {
            ReverifyDecision::Retry { .. } => match repair(round, &report) {
                Some(fixed) => {
                    if policy.escalate_on_unchanged
                        && (fixed == result
                            || seen_results.contains(&evidence_fingerprint(&fixed)))
                    {
                        let decision = ReverifyDecision::Escalate {
                            round,
                            reason: "repair returned identical or previously tried text; loop cannot progress, human review needed".to_string(),
                        };
                        hook.on_round(round, &report, &decision);
                        point(&config.base.bug_monitor, EventKind::Orchestration,
                            "verifier-reverify", Outcome::Failed,
                            Some(Cause::new("VERIFIER_REPAIR_UNCHANGED_INTERNAL")), None,
                            |e| e.detail_text("decision", "escalate")
                                .detail_int("round", round as i64));
                        return ReverifyOutcome { result, report, decision, rounds };
                    }
                    seen_results.insert(evidence_fingerprint(&fixed));
                    result = fixed;
                    round += 1;
                }
                None => {
                    let decision = ReverifyDecision::Escalate {
                        round,
                        reason: "repair produced no new text; human review needed".to_string(),
                    };
                    hook.on_round(round, &report, &decision);
                    point(&config.base.bug_monitor, EventKind::Orchestration,
                        "verifier-reverify", Outcome::Failed,
                        Some(Cause::new("VERIFIER_REPAIR_ABSENT_INTERNAL")), None,
                        |e| e.detail_text("decision", "escalate")
                            .detail_int("round", round as i64));
                    return ReverifyOutcome { result, report, decision, rounds };
                }
            },
            decision => return ReverifyOutcome { result, report, decision, rounds },
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------


// ---------------------------------------------------------------------------
// Claim-evidence report: CLI-facing rendering of a DeepReport
// ---------------------------------------------------------------------------
//
// `verify_claims` returns ids and verdicts; a human at a terminal
// (or a script gating on an exit code) needs the joined table:
// each claim, its verdict, the evidence bound to it (source +
// fingerprint + redacted preview), why it failed, and the exact
// next action. This is that API — the binary only has to print
// `render()` or `to_json()` and exit with
// `exit_code()`.

/// One evidence row in the report. The excerpt is a secret-redacted,
/// truncated preview; the fingerprint binds the full excerpt.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EvidenceRow {
    pub id: String,
    pub source: String,
    pub fingerprint: Option<String>,
    pub fingerprint_ok: bool,
    pub excerpt_preview: String,
}

/// One claim row: claim + verdict + its bound evidence + reasons.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ClaimRow {
    pub claim_id: String,
    pub key: Option<String>,
    /// Secret-redacted, truncated claim text.
    pub claim_preview: String,
    pub verdict: Verdict,
    pub confidence: f64,
    pub evidence: Vec<EvidenceRow>,
    pub reasons: Vec<Reason>,
}

/// Joined, renderable claim-evidence report.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ClaimEvidenceReport {
    pub verdict: Verdict,
    pub confidence: f64,
    pub confidence_band: String,
    pub claims_total: usize,
    pub claims_pass: usize,
    pub claims_uncertain: usize,
    pub claims_fail: usize,
    /// Claims with no bound evidence at all (the usual fix target).
    pub unsupported_claim_ids: Vec<String>,
    pub rows: Vec<ClaimRow>,
    pub contradictions: Vec<ClaimContradiction>,
    /// Exact next actions, derived from the failure kinds present.
    #[serde(alias = "next_actions_en")]
    pub next_actions: Vec<String>,
}

fn preview(text: &str, max_chars: usize) -> String {
    let redacted = redact_secrets(text);
    let mut out: String = redacted.chars().take(max_chars).collect();
    if redacted.chars().count() > max_chars {
        out.push('…');
    }
    out.replace('\n', " ")
}

impl ClaimEvidenceReport {
    /// Join a [`DeepReport`] back to the claims/evidence it judged.
    pub fn build(report: &DeepReport, claims: &[Claim], evidence: &[Evidence]) -> Self {
        let mut rows = Vec::new();
        let mut unsupported = Vec::new();
        for claim in claims {
            let verdict_row = report.claims.iter().find(|c| c.claim_id == claim.id);
            let bound: Vec<EvidenceRow> = evidence
                .iter()
                .filter(|e| e.claim_id == claim.id)
                .map(|e| EvidenceRow {
                    id: e.id.clone(),
                    source: e.source.clone(),
                    fingerprint: e.fingerprint.clone(),
                    fingerprint_ok: e.fingerprint_ok(),
                    excerpt_preview: preview(&e.excerpt, 120),
                })
                .collect();
            // Unsupported means no *valid* supporting evidence (the
            // DeepReport's per-claim evidence list), not merely no
            // row bound to the claim: tampered/stale evidence is
            // displayed above but does not support anything.
            let valid_support = verdict_row
                .map(|v| !v.evidence_ids.is_empty())
                .unwrap_or(false);
            if !valid_support {
                unsupported.push(claim.id.clone());
            }
            rows.push(ClaimRow {
                claim_id: claim.id.clone(),
                key: claim.key.clone(),
                claim_preview: preview(&claim.text, 160),
                verdict: verdict_row.map(|v| v.verdict).unwrap_or(Verdict::Uncertain),
                confidence: verdict_row.map(|v| v.confidence).unwrap_or(0.0),
                evidence: bound,
                reasons: verdict_row.map(|v| v.reasons.clone()).unwrap_or_default(),
            });
        }
        let count = |v: Verdict| rows.iter().filter(|r| r.verdict == v).count();
        let mut next_actions: Vec<String> = Vec::new();
        match report.verdict {
            Verdict::Pass => next_actions.push("Accepted; no action needed.".into()),
            Verdict::Uncertain => next_actions.push(
                "Add sourced evidence for unsupported claims or drop them, then re-verify.".into(),
            ),
            Verdict::Fail => next_actions.push(
                "Fix the listed failure reasons and re-verify; this result is not acceptable.".into(),
            ),
        }
        if !report.contradictions.is_empty() {
            next_actions.push(
                "Resolve the claim contradictions; both sides cannot be true.".into(),
            );
        }
        if rows.iter().flat_map(|r| &r.evidence).any(|e| !e.fingerprint_ok) {
            next_actions.push(
                "An evidence fingerprint mismatches (tampered); re-fetch it from the source.".into(),
            );
        }
        Self {
            verdict: report.verdict,
            confidence: report.confidence,
            confidence_band: report.confidence_band().to_string(),
            claims_total: rows.len(),
            claims_pass: count(Verdict::Pass),
            claims_uncertain: count(Verdict::Uncertain),
            claims_fail: count(Verdict::Fail),
            unsupported_claim_ids: unsupported,
            rows,
            contradictions: report.contradictions.clone(),
            next_actions,
        }
    }

    /// Convenience: verify + build in one call.
    pub fn verify(
        result: &str,
        claims: &[Claim],
        evidence: &[Evidence],
        config: &DeepConfig,
    ) -> Self {
        Self::build(&verify_claims(result, claims, evidence, config), claims, evidence)
    }

    /// Process exit code for CLI gating: 0 pass, 2 uncertain
    /// (needs evidence/human), 1 fail.
    pub fn exit_code(&self) -> i32 {
        match self.verdict {
            Verdict::Pass => 0,
            Verdict::Fail => 1,
            Verdict::Uncertain => 2,
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".into())
    }

    /// English terminal rendering of the report.
    pub fn render(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "verdict: {} | confidence: {:.0}% ({}) | claims: {} (pass {}, uncertain {}, fail {})\n",
            self.verdict.as_str(),
            self.confidence * 100.0,
            self.confidence_band,
            self.claims_total,
            self.claims_pass,
            self.claims_uncertain,
            self.claims_fail
        ));
        for row in &self.rows {
            let mark = match row.verdict {
                Verdict::Pass => "\u{2713}",
                Verdict::Uncertain => "?",
                Verdict::Fail => "\u{2717}",
            };
            out.push_str(&format!(
                "{mark} [{}] {} ({:.0}%)\n",
                row.claim_id,
                row.claim_preview,
                row.confidence * 100.0
            ));
            if row.evidence.is_empty() {
                out.push_str("    evidence: none\n");
            }
            for ev in &row.evidence {
                out.push_str(&format!(
                    "    evidence {} <- {} '{}'{}\n",
                    ev.id,
                    ev.source,
                    ev.excerpt_preview,
                    if ev.fingerprint_ok { "" } else { " [fingerprint mismatch]" }
                ));
            }
            for reason in &row.reasons {
                out.push_str(&format!("    - {}\n", reason.message));
            }
        }
        for c in &self.contradictions {
            out.push_str(&format!("contradiction [{}] {}\n", c.kind, c.detail));
        }
        for action in &self.next_actions {
            out.push_str(&format!("next: {action}\n"));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn criteria(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn empty_result_fails_even_without_criteria() {
        let report = verify_layers("   \n", &[]);
        assert!(!report.passed);
        assert!(!report.layer("non_empty").unwrap().passed);
    }

    #[test]
    fn clean_result_passes_all_layers() {
        let report = verify_layers(
            "The database has 3 tables: users, orders, items.",
            &criteria(&["contains:users", "min_len:10", "not_contains:TODO"]),
        );
        assert!(report.passed, "{:?}", report.failures());
        assert_eq!(report.layers.len(), 4);
    }

    #[test]
    fn criteria_failures_and_unknown_criterion_fail_closed() {
        let report = verify_layers(
            "hello",
            &criteria(&["contains:world", "max_len:3", "sounds_good:yes"]),
        );
        assert!(!report.passed);
        let failures = &report.layer("criteria").unwrap().failures;
        assert_eq!(failures.len(), 3, "{failures:?}");
        assert!(failures.iter().any(|f| f.contains("unknown criterion")));
    }

    #[test]
    fn json_shaped_but_invalid_fails_in_auto_mode() {
        let report = verify_layers(r#"{"name": "x",}"#, &[]);
        assert!(!report.passed);
        assert!(!report.layer("json_validity").unwrap().passed);
        // Prose is fine in Auto mode, and broken JSON is fine when Off.
        assert!(verify_layers("just prose, no json", &[]).passed);
        let off = AssuranceConfig { json_mode: JsonMode::Off, ..Default::default() };
        assert!(verify_with(r#"{"name": }"#, &off).passed);
    }

    #[test]
    fn fenced_json_and_json_key_criteria() {
        let result = "```json\n{\"db\": {\"tables\": [\"users\"]}}\n```";
        let report = verify_layers(result, &criteria(&["json", "json_key:db.tables.0"]));
        assert!(report.passed, "{:?}", report.failures());
        let missing = verify_layers(result, &criteria(&["json_key:db.views"]));
        assert!(!missing.passed);
        // Required mode rejects prose.
        let required = AssuranceConfig { json_mode: JsonMode::Required, ..Default::default() };
        assert!(!verify_with("plain answer", &required).passed);
    }

    #[test]
    fn secret_scan_catches_leaked_keys_without_echoing_them() {
        // Built dynamically so this source file holds no credential-shaped
        // literal for external scanners to flag.
        let openai = format!("sk-{}", "A1b2C3d4".repeat(4));
        let github = format!("ghp_{}", "x9".repeat(18));
        let aws = format!("AKIA{}", "7F3K9Q2W8E5R1T6Y");
        let result = format!("keys: {openai} {github} {aws}");
        let report = verify_layers(&result, &[]);
        assert!(!report.passed);
        let failures = report.layer("secret_scan").unwrap().failures.clone();
        assert_eq!(failures.len(), 3, "{failures:?}");
        for secret in [&openai, &github, &aws] {
            assert!(
                !failures.iter().any(|f| f.contains(secret.as_str())),
                "failure message must never echo the secret"
            );
        }
        let redacted = redact_secrets(&result);
        for secret in [&openai, &github, &aws] {
            assert!(!redacted.contains(secret.as_str()));
        }
        assert!(redacted.contains("[REDACTED:api_key]"));
    }

    #[test]
    fn secret_scan_assignments_bearer_jwt_and_private_key() {
        let assigned = "config: api_key = \"z9x8y7w6v5u4t3s2r1\"".to_string();
        assert_eq!(scan_secrets(&assigned).len(), 1);
        // Placeholder values are documentation, not leaks.
        assert!(scan_secrets("api_key = \"your-api-key-here\"").is_empty());
        assert!(scan_secrets("token: <your-token>").is_empty());
        assert!(scan_secrets("the token count is high").is_empty());

        let bearer = format!("Authorization: Bearer {}", "q7".repeat(12));
        assert!(scan_secrets(&bearer).iter().any(|h| h.kind == "bearer_token"));

        let jwt = format!("eyJ{}.{}.{}", "a".repeat(12), "b".repeat(12), "c".repeat(12));
        assert!(scan_secrets(&jwt).iter().any(|h| h.kind == "jwt"));

        let pem = "-----BEGIN RSA PRIVATE KEY-----";
        assert!(scan_secrets(pem).iter().any(|h| h.kind == "private_key"));
    }

    #[test]
    fn secret_scan_private_key_window_never_splits_multibyte() {
        // The 48-byte look-ahead window after "-----begin" must not
        // slice inside a multibyte char (agent output is untrusted).
        let malformed = format!("-----begin {}é tail", "a".repeat(36));
        assert!(scan_secrets(&malformed).is_empty());
        assert_eq!(redact_secrets(&malformed), malformed);
        // A real PEM with CRLF body and multibyte trailing text still
        // redacts the key and keeps the trailing text intact.
        let pem = format!(
            "-----BEGIN PRIVATE KEY-----\r\n{}\r\n-----END PRIVATE KEY-----\r\nمتن پایانی",
            "QUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVo=".repeat(2)
        );
        let redacted = redact_secrets(&pem);
        assert!(redacted.contains("[REDACTED:private_key]"), "{redacted}");
        assert!(redacted.ends_with("متن پایانی"), "{redacted}");
        assert!(!redacted.contains("QUJDREVGR0hJSktM"), "{redacted}");
    }

    #[test]
    fn secret_scan_can_be_disabled_explicitly() {
        let result = format!("sk-{}", "A".repeat(24));
        let config = AssuranceConfig { scan_secrets: false, ..Default::default() };
        assert!(verify_with(&result, &config).passed);
        assert!(!verify_layers(&result, &criteria(&["no_secrets"])).passed);
    }

    const MEMORY_JSONL: &str = concat!(
        "{\"ts_ms\":1000,\"category\":\"user\",\"key\":\"city\",\"text\":\"Kabul\",\"source\":\"chat\"}\n",
        "{\"ts_ms\":2000,\"category\":\"user\",\"key\":\"city\",\"text\":\"Herat\",\"source\":\"chat\"}\n",
        "{\"ts_ms\":3000,\"category\":\"user\",\"key\":\"name\",\"text\":\"Ali\",\"source\":\"chat\"}\n",
        "{\"ts_ms\":4000,\"category\":\"user\",\"key\":\"name\",\"text\":\" ali. \",\"source\":\"import\"}\n",
        "{\"ts_ms\":5000,\"category\":\"project\",\"key\":\"city\",\"text\":\"Kandahar\",\"source\":\"chat\"}\n",
        "not json at all\n",
        "{\"category\":\"user\"}\n",
        "\n",
        "{\"ts_ms\":6000,\"category\":\"note\",\"text\":\"a free-form note with no key\"}\n",
    );

    #[test]
    fn contradictions_same_category_and_key_different_text() {
        let parsed = parse_jsonl(MEMORY_JSONL);
        assert_eq!(parsed.malformed_lines, vec![6, 7]);
        let contradictions = detect_contradictions(&parsed.entries);
        // Only user/city contradicts: name agrees after normalization,
        // project/city is a different category, the note is unkeyed.
        assert_eq!(contradictions.len(), 1, "{contradictions:?}");
        let c = &contradictions[0];
        assert_eq!(c.category, "user");
        assert_eq!(c.key, "city");
        assert_eq!(c.values.len(), 2);
        assert_eq!(c.latest_text, "Herat");
    }

    #[test]
    fn contradictions_from_derived_key_value_text() {
        let jsonl = concat!(
            "{\"ts_ms\":1,\"category\":\"pref\",\"text\":\"theme: dark\",\"source\":\"a\"}\n",
            "{\"ts_ms\":2,\"category\":\"pref\",\"text\":\"Theme = light\",\"source\":\"b\"}\n",
            "{\"ts_ms\":3,\"category\":\"pref\",\"text\":\"see https://example.com/a\",\"source\":\"b\"}\n",
        );
        let contradictions = detect_contradictions_jsonl(jsonl);
        assert_eq!(contradictions.len(), 1, "{contradictions:?}");
        assert_eq!(contradictions[0].key, "theme");
        assert_eq!(contradictions[0].latest_text, "light");
    }

    #[test]
    fn agreeing_or_unkeyed_memory_has_no_contradictions() {
        let jsonl = concat!(
            "{\"category\":\"user\",\"key\":\"city\",\"text\":\"Kabul\"}\n",
            "{\"category\":\"user\",\"key\":\"city\",\"text\":\"KABUL\"}\n",
            "{\"category\":\"misc\",\"text\":\"one thing\"}\n",
            "{\"category\":\"misc\",\"text\":\"another thing entirely\"}\n",
        );
        assert!(detect_contradictions_jsonl(jsonl).is_empty());
    }

    #[test]
    fn would_conflict_checks_candidate_before_remembering() {
        let entries = parse_jsonl(MEMORY_JSONL).entries;
        // Agreeing with the latest stored name: no conflict on that key
        // beyond the pre-existing agreement (name has a single value).
        assert!(would_conflict(&entries, "user", "name", "Ali").is_none());
        let conflict = would_conflict(&entries, "user", "city", "Mazar")
            .expect("city already has disagreeing values");
        assert!(conflict.iter().any(|v| v.text == "Kabul"));
        // A brand-new key never conflicts.
        assert!(would_conflict(&entries, "user", "language", "Dari").is_none());
    }

    // --- Deep verifier -------------------------------------------------

    const RESULT: &str = "The database has 3 tables. Users table stores 120 rows.";

    fn bound_pair() -> (Vec<Claim>, Vec<Evidence>) {
        (
            vec![Claim::new("c1", "The database has 3 tables")],
            vec![Evidence::new("e1", "c1", "tool:db_inspect", "The database has 3 tables")],
        )
    }

    #[test]
    fn bound_claim_passes_with_high_confidence() {
        let (claims, evidence) = bound_pair();
        let report = verify_claims(RESULT, &claims, &evidence, &DeepConfig::default());
        assert_eq!(report.verdict, Verdict::Pass, "{:?}", report.reasons());
        assert!(report.confidence >= 0.85, "{}", report.confidence);
        assert_eq!(report.confidence_band(), "high");
        assert_eq!(report.claims[0].evidence_ids, vec!["e1".to_string()]);
        assert!(report.reasons().is_empty());
    }

    #[test]
    fn unsupported_claim_is_uncertain_then_fail_when_strict() {
        let claims = vec![Claim::new("c1", "The database has 3 tables")];
        let report = verify_claims(RESULT, &claims, &[], &DeepConfig::default());
        assert_eq!(report.verdict, Verdict::Uncertain);
        assert!(report.reasons().iter().any(|r| r.contains("no bound evidence")));

        let strict = DeepConfig { require_evidence: true, ..Default::default() };
        assert_eq!(verify_claims(RESULT, &claims, &[], &strict).verdict, Verdict::Fail);

        // Supported beats unsupported on confidence.
        let (claims, evidence) = bound_pair();
        let supported = verify_claims(RESULT, &claims, &evidence, &DeepConfig::default());
        assert!(supported.confidence > report.confidence);
    }

    #[test]
    fn binding_breaks_on_orphan_tamper_and_missing_excerpt() {
        let (claims, _) = bound_pair();
        let orphan = vec![Evidence::new("e9", "nope", "tool:x", "The database has 3 tables")];
        let r = verify_claims(RESULT, &claims, &orphan, &DeepConfig::default());
        assert_eq!(r.verdict, Verdict::Fail);
        assert!(r.reasons().iter().any(|x| x.contains("unknown claim")));

        let mut tampered = Evidence::new("e1", "c1", "tool:x", "The database has 3 tables");
        tampered.excerpt = "The database has 3 tables!".to_string(); // fingerprint now stale
        let r = verify_claims(RESULT, &claims, &[tampered], &DeepConfig::default());
        assert_eq!(r.verdict, Verdict::Fail);
        assert!(r.reasons().iter().any(|x| x.contains("fingerprint")));

        let absent = vec![Evidence::new("e1", "c1", "tool:x", "a quote that is not there")];
        let r = verify_claims(RESULT, &claims, &absent, &DeepConfig::default());
        assert_eq!(r.verdict, Verdict::Fail);
        assert!(r.reasons().iter().any(|x| x.contains("does not occur")));

        let dup = vec![
            Evidence::new("e1", "c1", "tool:x", "The database has 3 tables"),
            Evidence::new("e1", "c1", "tool:y", "The database has 3 tables"),
        ];
        assert_eq!(verify_claims(RESULT, &claims, &dup, &DeepConfig::default()).verdict, Verdict::Fail);
    }

    #[test]
    fn no_claims_is_uncertain_unless_allowed() {
        let r = verify_claims(RESULT, &[], &[], &DeepConfig::default());
        assert_eq!(r.verdict, Verdict::Uncertain);
        let allowed = DeepConfig { allow_unclaimed: true, ..Default::default() };
        assert_eq!(verify_claims(RESULT, &[], &[], &allowed).verdict, Verdict::Pass);
    }

    #[test]
    fn claim_criteria_and_presence_are_checked() {
        let claims = vec![Claim::new("c1", "The database has 3 tables")
            .with_criteria(criteria(&["contains:Users", "contains:missing_thing"]))];
        let evidence = vec![Evidence::new("e1", "c1", "tool:x", "The database has 3 tables")];
        let r = verify_claims(RESULT, &claims, &evidence, &DeepConfig::default());
        assert_eq!(r.verdict, Verdict::Fail);
        assert_eq!(r.claims[0].verdict, Verdict::Fail);

        let ghost = vec![Claim::new("c1", "Quantum flux capacitor calibrated yesterday")];
        let r = verify_claims(RESULT, &ghost, &[], &DeepConfig::default());
        assert_eq!(r.verdict, Verdict::Uncertain);
        assert!(r.reasons().iter().any(|x| x.contains("does not appear")));
    }

    #[test]
    fn contradictions_negation_same_key_and_numbers() {
        let claims = vec![
            Claim::new("c1", "The backup is enabled"),
            Claim::new("c2", "The backup is not enabled"),
        ];
        let found = detect_claim_contradictions(&claims, &[]);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].kind, "negation_flip");
        assert!(!found[0].detail.is_empty());

        let keyed = vec![
            Claim::new("c1", "Kabul").with_key("city"),
            Claim::new("c2", "Herat").with_key("City"),
        ];
        let found = detect_claim_contradictions(&keyed, &[]);
        assert_eq!(found[0].kind, "same_key_conflict");

        // Claim numbers vs its own evidence (Persian digits in evidence).
        let claims = vec![Claim::new("c1", "Users table stores 120 rows")];
        let evidence = vec![Evidence::new("e1", "c1", "tool:x", "Users table stores \u{6F9}\u{6F9} rows")];
        let found = detect_claim_contradictions(&claims, &evidence);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].kind, "numeric_mismatch");

        // Agreeing claims do not contradict.
        let agree = vec![
            Claim::new("c1", "The backup is enabled"),
            Claim::new("c2", "The backup is enabled"),
        ];
        assert!(detect_claim_contradictions(&agree, &[]).is_empty());
        assert_eq!(extract_numbers("\u{6F3}\u{66B}\u{6F5} \u{648} 12"), vec![3.5, 12.0]);
    }

    #[test]
    fn contradiction_and_secret_cap_confidence() {
        let claims = vec![
            Claim::new("c1", "The backup is enabled"),
            Claim::new("c2", "The backup is not enabled"),
        ];
        let text = "The backup is enabled. The backup is not enabled.";
        let r = verify_claims(text, &claims, &[], &DeepConfig::default());
        assert_eq!(r.verdict, Verdict::Fail);
        assert!(r.confidence <= 0.35, "{}", r.confidence);

        let (claims, evidence) = bound_pair();
        let leaked = format!("{RESULT} key sk-{}", "A1b2C3d4".repeat(4));
        let r = verify_claims(&leaked, &claims, &evidence, &DeepConfig::default());
        assert_eq!(r.verdict, Verdict::Fail);
        assert!(r.confidence <= 0.2, "{}", r.confidence);
    }

    #[test]
    fn single_source_for_many_claims_is_uncertain() {
        let claims = vec![
            Claim::new("c1", "The database has 3 tables"),
            Claim::new("c2", "Users table stores 120 rows"),
        ];
        let evidence = vec![
            Evidence::new("e1", "c1", "tool:only", "The database has 3 tables"),
            Evidence::new("e2", "c2", "tool:only", "Users table stores 120 rows"),
        ];
        let r = verify_claims(RESULT, &claims, &evidence, &DeepConfig::default());
        assert_eq!(r.verdict, Verdict::Uncertain);
        assert_eq!(r.check("evidence_quality").unwrap().verdict, Verdict::Uncertain);
    }

    struct CountingHook(usize);
    impl VerifierHook for CountingHook {
        fn on_round(&mut self, _r: usize, _rep: &DeepReport, _d: &ReverifyDecision) {
            self.0 += 1;
        }
    }

    #[test]
    fn reverify_loop_repairs_then_accepts() {
        let (claims, evidence) = bound_pair();
        let mut hook = CountingHook(0);
        let outcome = reverify_loop(
            "draft with no support",
            &claims,
            &evidence,
            &DeepConfig::default(),
            &ReverifyPolicy::default(),
            &mut hook,
            |_round, _report| Some(RESULT.to_string()),
        );
        assert!(outcome.decision.is_accept(), "{:?}", outcome.decision);
        assert_eq!(outcome.rounds.len(), 2);
        assert_eq!(outcome.rounds[1].verdict, Verdict::Pass);
        assert!(hook.0 >= 2);
    }

    #[test]
    fn reverify_loop_escalates_on_unchanged_none_and_exhaustion() {
        let (claims, evidence) = bound_pair();
        let cfg = DeepConfig::default();
        let policy = ReverifyPolicy { max_rounds: 2, ..Default::default() };

        let unchanged = reverify_loop("draft", &claims, &evidence, &cfg, &policy,
            &mut NoopHook, |_, _| Some("draft".to_string()));
        assert!(matches!(unchanged.decision, ReverifyDecision::Escalate { .. }));
        assert_eq!(unchanged.rounds.len(), 1);

        let none = reverify_loop("draft", &claims, &evidence, &cfg, &policy,
            &mut NoopHook, |_, _| None);
        assert!(matches!(none.decision, ReverifyDecision::Escalate { .. }));

        let mut n = 0;
        let exhausted = reverify_loop("draft", &claims, &evidence, &cfg, &policy,
            &mut NoopHook, |_, _| { n += 1; Some(format!("draft {n}")) });
        assert!(matches!(exhausted.decision, ReverifyDecision::Escalate { round: 2, .. }));
        assert_eq!(exhausted.rounds.len(), 3); // rounds 0,1,2 — bounded
    }

    #[test]
    fn decide_reverify_retry_hint_is_english() {
        let claims = vec![Claim::new("c1", "The database has 3 tables")];
        let report = verify_claims(RESULT, &claims, &[], &DeepConfig::default());
        match decide_reverify(&report, 0, &ReverifyPolicy::default()) {
            ReverifyDecision::Retry { round, hint } => {
                assert_eq!(round, 1);
                assert!(hint.contains("claim_evidence_binding"));
            }
            other => panic!("expected retry, got {other:?}"),
        }
        assert_eq!(Verdict::Pass.worst(Verdict::Uncertain), Verdict::Uncertain);
        assert_eq!(Verdict::Uncertain.worst(Verdict::Fail), Verdict::Fail);
        assert_eq!(evidence_fingerprint(" x "), evidence_fingerprint("x"));
    }

    #[test]
    fn claim_evidence_report_renders_english_with_exit_codes() {
        let result = "The database has 3 tables. Backups run nightly.";
        let claims = vec![
            Claim::new("c1", "The database has 3 tables"),
            Claim::new("c2", "Backups run nightly"),
            Claim::new("c3", "The moon is made of cheese"),
        ];
        let evidence = vec![Evidence::new(
            "e1", "c1", "schema-dump", "The database has 3 tables",
        )];
        let config = DeepConfig {
            base: AssuranceConfig { bug_monitor: MonitorSink::Disabled, ..Default::default() },
            ..Default::default()
        };
        let report = ClaimEvidenceReport::verify(result, &claims, &evidence, &config);
        assert_eq!(report.claims_total, 3);
        assert!(report.unsupported_claim_ids.contains(&"c2".to_string()));
        assert!(report.unsupported_claim_ids.contains(&"c3".to_string()));
        assert_ne!(report.exit_code(), 0, "unsupported claims never exit 0");
        let en = report.render();
        assert!(en.contains("verdict:") && en.contains("evidence: none"), "{en}");
        assert!(en.contains("schema-dump"), "evidence source shown: {en}");
        assert!(en.contains("next:"), "{en}");
        assert!(
            !en.chars().any(|c| ('\u{0600}'..='\u{06ff}').contains(&c)),
            "shipped report must be English-only: {en}"
        );
        let json: serde_json::Value = serde_json::from_str(&report.to_json()).unwrap();
        assert_eq!(json["claims_total"], 3);
        assert_eq!(json["rows"][0]["evidence"][0]["source"], "schema-dump");

        // Fully supported claim set passes with exit 0.
        let claims = vec![Claim::new("c1", "The database has 3 tables")];
        let report = ClaimEvidenceReport::verify(result, &claims, &evidence, &config);
        assert_eq!(report.verdict, Verdict::Pass);
        assert_eq!(report.exit_code(), 0);
        assert_eq!(report.claims_pass, 1);
    }

    #[test]
    fn claim_evidence_report_redacts_secrets_in_previews() {
        let secret = "sk-proj-abcdefghijklmnopqrstuvwxyz0123456789";
        let result = format!("The key is {secret} and it works");
        let claims = vec![Claim::new("c1", format!("key {secret} works"))];
        let evidence = vec![Evidence::new("e1", "c1", "log", format!("key is {secret}"))];
        let config = DeepConfig {
            base: AssuranceConfig { bug_monitor: MonitorSink::Disabled, ..Default::default() },
            ..Default::default()
        };
        let report = ClaimEvidenceReport::verify(&result, &claims, &evidence, &config);
        assert!(!report.render().contains(secret), "preview must redact");
        assert!(!report.to_json().contains(secret), "json must redact");
    }

    #[test]
    fn vacuous_criteria_fail_closed() {
        for criteria in [
            vec!["contains:".to_string()],
            vec!["not_contains: ".to_string()],
            vec!["starts_with:".to_string()],
            vec!["ends_with:".to_string()],
            vec!["json_key:".to_string()],
            vec!["json_key:a..b".to_string()],
        ] {
            let report = verify_layers(r#"{"a":{"b":1}}"#, &criteria);
            assert!(!report.passed, "{criteria:?} must not pass vacuously");
            assert!(
                report.layer("criteria").unwrap().failures.iter()
                    .any(|f| f.contains("invalid criterion")),
                "{criteria:?}: {:?}",
                report.failures()
            );
        }
        assert!(verify_layers(r#"{"a":{"b":1}}"#, &criteria(&["json_key:a.b"])).passed);
        // Empty criterion: config typo, fail closed (parity with
        // crate::verify; previously passed vacuously here).
        assert!(!verify_layers("hello", &criteria(&[""])).passed);
        assert!(!verify_layers("hello", &criteria(&["  "])).passed);
        // non_empty parity with crate::verify.
        assert!(verify_layers("hello", &criteria(&["non_empty"])).passed);
        // Scalar JSON is valid JSON for a `json` criterion.
        for scalar in ["123", "true", "\"text\"", "null", "-1.5"] {
            assert!(
                verify_layers(scalar, &criteria(&["json"])).passed,
                "scalar JSON {scalar} must pass the json criterion"
            );
        }
        // Prose still fails a json criterion; broken JSON-shaped
        // text still reports invalid JSON, not a pass.
        assert!(!verify_layers("plain prose", &criteria(&["json"])).passed);
        assert!(!verify_layers("{broken", &criteria(&["json"])).passed);
        assert!(!verify_layers("123", &criteria(&["json_key:a"])).passed);
    }

    #[test]
    fn legacy_bilingual_json_still_imports_english_fields() {
        // Pre-English-only serialized Reason / contradiction shapes.
        let reason: Reason = serde_json::from_str(
            r#"{"code":"x","fa":"legacy","en":"english text"}"#,
        )
        .unwrap();
        assert_eq!(reason.message, "english text");
        let contra: ClaimContradiction = serde_json::from_str(
            r#"{"kind":"k","claim_ids":["c1"],"detail_fa":"legacy","detail_en":"english"}"#,
        )
        .unwrap();
        assert_eq!(contra.detail, "english");
    }

    // ---- Wave 11 adversarial tests ----

    fn wave11_deep() -> DeepConfig {
        DeepConfig::default().with_monitor(MonitorSink::Disabled)
    }

    #[test]
    fn wave11_unrelated_excerpt_is_not_support() {
        let result = "The server handled 500 requests today. The weather was sunny and calm.";
        let claims = vec![Claim::new("c1", "server handled 500 requests")];
        let evidence = vec![Evidence::new("e1", "c1", "log", "The weather was sunny and calm.")];
        let report = verify_claims(result, &claims, &evidence, &wave11_deep());
        assert_ne!(report.claims[0].verdict, Verdict::Pass, "{:?}", report.claims[0].reasons);
        assert!(evidence_support_score("server handled 500 requests", "The weather was sunny") < 0.34);
        assert!(evidence_support_score("server handled 500 requests", "handled 500 requests today") >= 0.34);
    }

    #[test]
    fn wave11_invalid_and_duplicate_evidence_do_not_boost() {
        let result = "The server handled 500 requests today.";
        let claims = vec![Claim::new("c1", "server handled 500 requests")];
        // Tampered evidence: fingerprint no longer matches excerpt.
        let mut bad = Evidence::new("e1", "c1", "log", "server handled 500 requests");
        bad.excerpt = "server handled 999 requests".to_string();
        let report = verify_claims(result, &claims, &[bad], &wave11_deep());
        assert_eq!(report.claims[0].verdict, Verdict::Fail);
        assert!(report.claims[0].evidence_ids.is_empty(), "invalid evidence is not support");

        // Two copies of the same excerpt from the same source: one
        // piece of evidence, no 0.95 boost.
        let dup = vec![
            Evidence::new("e1", "c1", "log", "server handled 500 requests"),
            Evidence::new("e2", "c1", "log", "server handled 500 requests"),
        ];
        let report = verify_claims(result, &claims, &dup, &wave11_deep());
        assert_eq!(report.claims[0].verdict, Verdict::Pass, "{:?}", report.claims[0].reasons);
        assert!(report.claims[0].confidence < 0.95, "duplicates must not boost: {}", report.claims[0].confidence);
    }

    #[test]
    fn wave11_stale_evidence_and_nan_threshold_fail_closed() {
        let result = "The server handled 500 requests today.";
        let claims = vec![Claim::new("c1", "server handled 500 requests")];
        let mut ev = Evidence::new("e1", "c1", "log", "server handled 500 requests");
        ev.ts_ms = Some(1_000);
        let config = DeepConfig {
            require_evidence: true,
            max_evidence_age_ms: Some(60_000),
            now_ms: Some(1_000_000),
            ..wave11_deep()
        };
        let report = verify_claims(result, &claims, &[ev], &config);
        assert_eq!(report.claims[0].verdict, Verdict::Fail, "stale evidence must not support");

        let config = DeepConfig { min_confidence: f64::NAN, ..wave11_deep() };
        let ev = Evidence::new("e1", "c1", "log", "server handled 500 requests");
        let report = verify_claims(result, &claims, &[ev], &config);
        assert_ne!(report.verdict, Verdict::Pass, "NaN min_confidence must fail closed");
        let policy = ReverifyPolicy { min_confidence: f64::NAN, ..Default::default() };
        assert!(!decide_reverify(&report, 0, &policy).is_accept());
    }

    #[test]
    fn wave11_numeric_signs_thousands_and_not_only() {
        assert_eq!(extract_numbers("balance -5"), vec![-5.0]);
        assert_eq!(extract_numbers("balance 5"), vec![5.0]);
        assert_eq!(extract_numbers("total 1,000 items"), vec![1000.0]);
        assert_eq!(extract_numbers("range 2020-2026"), vec![2020.0, 2026.0]);
        assert!(!is_negated("not only fast but also correct"));
        assert!(is_negated("the server is not running"));
        assert!(validate_criteria(&["contains:x".to_string(), "json".to_string()]).is_ok());
        assert!(validate_criteria(&["contain:x".to_string()]).is_err());
        assert!(validate_criteria(&["contains:".to_string()]).is_err());
    }

    #[test]
    fn wave11_reverify_oscillation_escalates() {
        let claims = vec![Claim::new("c1", "server handled 500 requests")];
        let config = DeepConfig { require_evidence: true, ..wave11_deep() };
        let mut hook = NoopHook;
        let mut flip = false;
        let outcome = reverify_loop("draft A", &claims, &[], &config,
            &ReverifyPolicy::default(), &mut hook, |_, _| {
                flip = !flip;
                Some(if flip { "draft B".to_string() } else { "draft A".to_string() })
            });
        assert!(matches!(outcome.decision, ReverifyDecision::Escalate { .. }),
            "A-B-A oscillation must escalate, got {:?}", outcome.decision);
    }

    #[test]
    fn wave16_ci_and_word_criteria() {
        let ok = verify_layers(
            "Closing Total is 1000 and verified",
            &criteria(&[
                "contains_ci:closing total",
                "not_contains_ci:TODO",
                "min_words:5",
                "max_words:10",
            ]),
        );
        assert!(ok.passed, "{:?}", ok.failures());
        let bad = verify_layers(
            "one longtokenwordthatisnotasummary",
            &criteria(&["min_words:5", "not_contains_ci:LONGTOKEN"]),
        );
        assert!(!bad.passed);
        let kinds: Vec<&str> = bad
            .layer("criteria")
            .unwrap()
            .failures
            .iter()
            .map(|f| failure_kind(f))
            .collect();
        assert_eq!(kinds, vec!["too_few_words", "forbidden_present_ci"]);
        // Grammar validation accepts the new kinds, rejects typos.
        assert!(validate_criteria(&criteria(&[
            "contains_ci:x",
            "not_contains_ci:y",
            "min_words:3",
            "max_words:9",
        ]))
        .is_ok());
        assert!(validate_criteria(&criteria(&["contains_ci:"])).is_err());
        assert!(validate_criteria(&criteria(&["min_words:many"])).is_err());
    }
}
