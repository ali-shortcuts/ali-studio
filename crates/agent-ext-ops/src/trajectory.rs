//! Trajectory recording + replay: hash-chained JSONL steps (concept
//! after agent trajectory/rollout recorders), deterministic replay
//! diff against an expected step list, secret redaction on record.

use crate::fnv1a;
use crate::secret_scan::{scan_text_spans, ScanConfig};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub seq: u64,
    pub kind: String,      // e.g. "tool_call" | "tool_result" | "message"
    pub name: String,
    pub payload: String,   // redacted on record
    pub prev_hash: String,
    pub hash: String,
}

#[derive(Debug, Default)]
pub struct Recorder { steps: Vec<Step> }

fn step_hash(prev: &str, seq: u64, kind: &str, name: &str, payload: &str) -> String {
    // Length-prefixed fields: a bare "{prev}|{seq}|{kind}|{name}|{payload}"
    // join let a tamperer move the '|' boundary between fields
    // (kind "a|b"/name "c" -> kind "a"/name "b|c") with the hash
    // unchanged. Note: this changes hashes vs the earlier format, so
    // chains recorded before this fix no longer verify.
    let mut buf = Vec::new();
    for field in [prev, &seq.to_string(), kind, name, payload] {
        buf.extend_from_slice(field.len().to_string().as_bytes());
        buf.push(b':');
        buf.extend_from_slice(field.as_bytes());
        buf.push(b'|');
    }
    format!("{:016x}", fnv1a(&buf))
}

/// Replace any secret-shaped substring with its redacted form.
pub fn redact_payload(payload: &str) -> String {
    // Mask exactly the byte spans the scanner matched. Token-wise
    // rescanning leaked assignment values (`api_key = "…"`) because
    // the value token alone, without its key, matches nothing.
    let (_, mut spans) = scan_text_spans(payload, &ScanConfig::default());
    if spans.is_empty() { return payload.to_string(); }
    spans.sort_unstable();
    let mut out = String::with_capacity(payload.len());
    let mut cursor = 0;
    for (a, b) in spans {
        if b <= cursor { continue; } // contained in an earlier span
        if a > cursor { out.push_str(&payload[cursor..a]); }
        out.push_str("[REDACTED]");
        cursor = b;
    }
    out.push_str(&payload[cursor..]);
    out
}

impl Recorder {
    pub fn new() -> Self { Self::default() }
    pub fn record(&mut self, kind: &str, name: &str, payload: &str) -> &Step {
        let seq = self.steps.len() as u64;
        let prev = self.steps.last().map(|s| s.hash.clone()).unwrap_or_else(|| "genesis".into());
        let payload = redact_payload(payload);
        // kind/name are stored verbatim in JSONL too; a secret-shaped
        // tool name must not leak through them.
        let kind = redact_payload(kind);
        let name = redact_payload(name);
        let hash = step_hash(&prev, seq, &kind, &name, &payload);
        self.steps.push(Step { seq, kind, name, payload, prev_hash: prev, hash });
        self.steps.last().unwrap()
    }
    pub fn steps(&self) -> &[Step] { &self.steps }
    pub fn to_jsonl(&self) -> String {
        self.steps.iter().map(|s| serde_json::to_string(s).unwrap()).collect::<Vec<_>>().join("\n")
    }
}

pub fn from_jsonl(text: &str) -> Result<Vec<Step>, String> {
    text.lines().filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).map_err(|e| e.to_string())).collect()
}

/// Verify seq order + hash chain. Returns first broken seq, if any.
pub fn verify_chain(steps: &[Step]) -> Result<(), u64> {
    let mut prev = "genesis".to_string();
    for (i, s) in steps.iter().enumerate() {
        if s.seq != i as u64 || s.prev_hash != prev
            || s.hash != step_hash(&s.prev_hash, s.seq, &s.kind, &s.name, &s.payload) {
            return Err(s.seq);
        }
        prev = s.hash.clone();
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReplayDiff {
    pub matched: usize,
    pub first_divergence: Option<usize>,
    pub expected_len: usize,
    pub actual_len: usize,
}

/// Deterministic replay comparison: (kind, name) sequence must match;
/// payloads compared only when `compare_payload` is set.
pub fn replay_diff(expected: &[Step], actual: &[Step], compare_payload: bool) -> ReplayDiff {
    let mut matched = 0; let mut div = None;
    for i in 0..expected.len().max(actual.len()) {
        match (expected.get(i), actual.get(i)) {
            (Some(e), Some(a)) if e.kind == a.kind && e.name == a.name && (!compare_payload || e.payload == a.payload) => matched += 1,
            _ => { div = Some(i); break; }
        }
    }
    ReplayDiff { matched, first_divergence: div, expected_len: expected.len(), actual_len: actual.len() }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rec() -> Recorder {
        let mut r = Recorder::new();
        r.record("message", "user", "fix the bug");
        r.record("tool_call", "read_file", "src/main.rs");
        r.record("tool_result", "read_file", "ok 42 lines");
        r
    }
    #[test] fn chain_roundtrip_and_tamper() {
        let r = rec();
        let steps = from_jsonl(&r.to_jsonl()).unwrap();
        assert_eq!(steps.len(), 3); assert!(verify_chain(&steps).is_ok());
        let mut bad = steps.clone(); bad[1].payload = "tampered".into();
        assert_eq!(verify_chain(&bad), Err(1));
    }
    #[test] fn secrets_redacted_on_record() {
        let mut r = Recorder::new();
        let fake = format!("ghp_{}", "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8");
        r.record("tool_call", "http", &format!("Authorization {fake} done"));
        assert!(!r.steps()[0].payload.contains("A1b2C3"));
        assert!(r.steps()[0].payload.contains("[REDACTED]"));
    }
    #[test] fn assignment_secret_redacted_on_record() {
        // Key and value are separate whitespace tokens; token-wise
        // rescanning alone misses the value and leaks it verbatim.
        let mut r = Recorder::new();
        r.record("tool_call", "http", "api_key = \"kX9mQ2vR7zL4wP8nB3tY6sD1\" please");
        assert!(!r.steps()[0].payload.contains("kX9mQ2"), "{}", r.steps()[0].payload);
        assert!(r.steps()[0].payload.contains("[REDACTED]"));
        // Surrounding text and spacing survive redaction.
        assert!(r.steps()[0].payload.contains("please"));
    }
    #[test] fn private_key_body_redacted_on_record() {
        // Header-only matching leaked the base64 key material; the
        // whole PEM block (incl. ENCRYPTED/PGP headers) must go.
        for hdr in ["PRIVATE KEY", "ENCRYPTED PRIVATE KEY", "PGP PRIVATE KEY BLOCK"] {
            let payload = format!(
                "key:\n-----BEGIN {hdr}-----\nMIIEvQIBADANBgSECRETLINE\n-----END {hdr}-----\ndone");
            let out = redact_payload(&payload);
            assert!(!out.contains("SECRETLINE"), "{hdr}: {out}");
            assert!(!out.contains("BEGIN"), "{hdr}: {out}");
            assert!(out.contains("done"), "{hdr}: {out}");
        }
        // Truncated block (no END) is still fully redacted.
        let out = redact_payload("-----BEGIN RSA PRIVATE KEY-----\nSECRETLINE");
        assert!(!out.contains("SECRETLINE"), "{out}");
    }
    #[test] fn replay_diff_cases() {
        let a = rec(); let b = rec();
        let d = replay_diff(a.steps(), b.steps(), true);
        assert_eq!(d.matched, 3); assert_eq!(d.first_divergence, None);
        let mut c = Recorder::new(); c.record("message", "user", "fix the bug");
        c.record("tool_call", "write_file", "x");
        let d2 = replay_diff(a.steps(), c.steps(), false);
        assert_eq!(d2.first_divergence, Some(1));
    }
}
