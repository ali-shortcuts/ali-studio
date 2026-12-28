//! JSON/CSV export schema (mr-scanner `ScanExportDto` + `ResultJsonCodec` /
//! `ResultCsvCodec` / `ExportRedactor` parity).
//!
//! Schema v1:
//! ```json
//! {
//!   "schema_version": 1,
//!   "engine": "confidence-v3",
//!   "app_version": "0.1",
//!   "config_hash": "<sha256 hex of the scan config string>",
//!   "scan_id": "...", "profile": "desktop-audit",
//!   "started_at": "2026-12-21T00:00:00Z", "finished_at": "...",
//!   "hosts": [{
//!     "input": "example.test", "resolved": ["192.0.2.1"],
//!     "confidence": 0.5, "log_odds": 0.0,
//!     "verdict": "WEAK_SIGNAL_ONLY", "explanation": "...",
//!     "signals": [{"plugin_id": "...", "polarity": "ABSTAIN",
//!                  "evidence_class": "WEAK", "reason": "..."}],
//!     "plugin_summaries": ["dns: ..."],
//!     "dns": {…}, "ports": {…}, "tls": {…}, "http": {…}   // optional
//!   }]
//! }
//! ```
//! Field names are snake_case here; mr-scanner's Kotlin DTO is camelCase —
//! the shape and semantics match, the casing follows Rust/serde convention
//! and is documented rather than silently different. Optional per-host
//! sections carry the typed section reports as JSON values so the schema
//! can grow without breaking v1 readers (unknown fields are ignored on
//! decode, like the Kotlin codec).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::confidence::{ConfidenceReport, Signal};

pub const EXPORT_SCHEMA_VERSION: u32 = 1;
pub const EXPORT_ENGINE: &str = "confidence-v3";
/// Two-number version, per project rule.
pub const EXPORT_APP_VERSION: &str = "0.1";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SignalDto {
    pub plugin_id: String,
    pub polarity: String,
    pub evidence_class: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl From<&Signal> for SignalDto {
    fn from(signal: &Signal) -> Self {
        SignalDto {
            plugin_id: signal.plugin_id.clone(),
            polarity: signal.polarity.label().to_string(),
            evidence_class: signal.evidence_class.label().to_string(),
            reason: signal.reason.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostExport {
    pub input: String,
    #[serde(default)]
    pub resolved: Vec<String>,
    pub confidence: f64,
    pub log_odds: f64,
    pub verdict: String,
    pub explanation: String,
    #[serde(default)]
    pub signals: Vec<SignalDto>,
    #[serde(default)]
    pub plugin_summaries: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dns: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ports: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http: Option<Value>,
}

impl HostExport {
    pub fn from_report(
        input: &str,
        resolved: Vec<String>,
        report: &ConfidenceReport,
        plugin_summaries: Vec<String>,
    ) -> Self {
        HostExport {
            input: input.to_string(),
            resolved,
            confidence: report.confidence,
            log_odds: report.log_odds,
            verdict: report.verdict.label().to_string(),
            explanation: report.explanation.clone(),
            signals: report.contributing_signals.iter().map(SignalDto::from).collect(),
            plugin_summaries,
            dns: None,
            ports: None,
            tls: None,
            http: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScanExport {
    pub schema_version: u32,
    pub engine: String,
    pub app_version: String,
    pub config_hash: String,
    pub scan_id: String,
    pub profile: String,
    pub started_at: String,
    pub finished_at: String,
    pub hosts: Vec<HostExport>,
}

impl ScanExport {
    pub fn new(
        scan_id: &str,
        profile: &str,
        config_canonical: &str,
        started_at: &str,
        finished_at: &str,
        hosts: Vec<HostExport>,
    ) -> Self {
        ScanExport {
            schema_version: EXPORT_SCHEMA_VERSION,
            engine: EXPORT_ENGINE.to_string(),
            app_version: EXPORT_APP_VERSION.to_string(),
            config_hash: sha256_hex(config_canonical.as_bytes()),
            scan_id: scan_id.to_string(),
            profile: profile.to_string(),
            started_at: started_at.to_string(),
            finished_at: finished_at.to_string(),
            hosts,
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != EXPORT_SCHEMA_VERSION {
            return Err(format!(
                "export: unsupported schema_version {} (expected {EXPORT_SCHEMA_VERSION})",
                self.schema_version
            ));
        }
        for host in &self.hosts {
            if !(0.0..=1.0).contains(&host.confidence) {
                return Err(format!("export: host {} confidence out of range", host.input));
            }
            // NaN/inf would serialize as JSON null and fail decode, so
            // an export that encodes must also round-trip.
            if !host.log_odds.is_finite() {
                return Err(format!("export: host {} log_odds not finite", host.input));
            }
            if !matches!(
                host.verdict.as_str(),
                "CONFIRMED_CANDIDATE" | "CONFIRMED_NOT_VULNERABLE" | "WEAK_SIGNAL_ONLY"
            ) {
                return Err(format!("export: host {} unknown verdict {:?}", host.input, host.verdict));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedactionLevel {
    None,
    /// Mask private resolved IPs, scrub local paths from summaries.
    Standard,
    /// Hash the input host, drop resolved/summaries/sections/reasons.
    Strict,
}

fn is_private_ip(ip: &str) -> bool {
    match ip.parse::<std::net::IpAddr>() {
        Ok(addr) => match addr {
            std::net::IpAddr::V4(v4) => {
                let o = v4.octets();
                v4.is_private()
                    || v4.is_loopback()
                    || v4.is_link_local()
                    || v4.is_unspecified()
                    || v4.is_broadcast()
                    || (o[0] == 100 && (64..=127).contains(&o[1])) // CGNAT shared space
            }
            std::net::IpAddr::V6(v6) => {
                // An IPv4-mapped private address is still private.
                if let Some(v4) = v6.to_ipv4_mapped() {
                    return is_private_ip(&v4.to_string());
                }
                v6.is_loopback()
                    || v6.is_unspecified()
                    || (v6.segments()[0] & 0xFE00) == 0xFC00 // unique local
                    || (v6.segments()[0] & 0xFFC0) == 0xFE80 // link local
            }
        },
        Err(_) => false,
    }
}

fn scrub_paths(text: &str) -> String {
    // Replace /home/... /data/... /storage/... path tokens with <path>,
    // same prefixes as mr-scanner's ExportRedactor.
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let found = ["/home/", "/data/", "/storage/", "/Users/", "/root/"]
            .iter()
            .filter_map(|prefix| rest.find(prefix).map(|i| (i, *prefix)))
            .min_by_key(|(i, _)| *i);
        let Some((idx, _)) = found else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..idx]);
        out.push_str("<path>");
        let tail = &rest[idx..];
        // Stop at delimiters so a quoted/bracketed path does not eat
        // the closing quote or following prose punctuation.
        let end = tail
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>' | ')' | ']' | '}'))
            .unwrap_or(tail.len());
        rest = &tail[end..];
    }
    out
}

/// Recursively scrub a JSON section value for Standard redaction:
/// local paths inside any string, and whole-string private IPs.
fn scrub_value(value: &mut Value) {
    match value {
        Value::String(text) => {
            *text = if is_private_ip(text.trim()) {
                "x.x.x.x".to_string()
            } else {
                scrub_paths(text)
            };
        }
        Value::Array(items) => items.iter_mut().for_each(scrub_value),
        Value::Object(map) => map.values_mut().for_each(scrub_value),
        _ => {}
    }
}

pub fn redact(export: &ScanExport, level: RedactionLevel) -> ScanExport {
    if level == RedactionLevel::None {
        return export.clone();
    }
    let mut redacted = export.clone();
    for host in &mut redacted.hosts {
        match level {
            RedactionLevel::Standard => {
                host.resolved = host
                    .resolved
                    .iter()
                    .map(|ip| if is_private_ip(ip) { "x.x.x.x".to_string() } else { ip.clone() })
                    .collect();
                host.plugin_summaries = host.plugin_summaries.iter().map(|s| scrub_paths(s)).collect();
                // Explanation, signal reasons and the optional typed
                // sections carry the same paths/private IPs; scrubbing
                // only the summaries leaked them at Standard level.
                host.explanation = scrub_paths(&host.explanation);
                for signal in &mut host.signals {
                    if let Some(reason) = &mut signal.reason {
                        *reason = scrub_paths(reason);
                    }
                }
                for section in [&mut host.dns, &mut host.ports, &mut host.tls, &mut host.http] {
                    if let Some(value) = section {
                        scrub_value(value);
                    }
                }
            }
            RedactionLevel::Strict => {
                host.input = format!("h:{}", &sha256_hex(host.input.as_bytes())[..12]);
                host.resolved = Vec::new();
                host.explanation = host.verdict.clone();
                for signal in &mut host.signals {
                    signal.reason = None;
                }
                host.plugin_summaries = Vec::new();
                host.dns = None;
                host.ports = None;
                host.tls = None;
                host.http = None;
            }
            RedactionLevel::None => unreachable!(),
        }
    }
    redacted
}

pub fn encode_json(export: &ScanExport, level: RedactionLevel) -> Result<String, String> {
    export.validate()?;
    serde_json::to_string_pretty(&redact(export, level)).map_err(|e| format!("export json: {e}"))
}

pub fn decode_json(text: &str) -> Result<ScanExport, String> {
    let export: ScanExport =
        serde_json::from_str(text).map_err(|e| format!("export json decode: {e}"))?;
    export.validate()?;
    Ok(export)
}

/// Text fields are attacker-influenced (scan targets, explanations):
/// neutralize spreadsheet formula injection (leading =, +, -, @,
/// tab/CR, optionally after spaces) per OWASP. Numeric columns are
/// written raw by the caller so negative log-odds stay numeric.
fn csv_text_field(field: &str) -> String {
    let trimmed = field.trim_start_matches([' ', '\t']);
    let dangerous = trimmed.starts_with(['=', '+', '-', '@', '\t', '\r']);
    if dangerous {
        csv_field(&format!("'{field}"))
    } else {
        csv_field(field)
    }
}

fn csv_field(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_string()
    }
}

/// CSV sibling of the JSON export, same columns as mr-scanner.
pub fn encode_csv(export: &ScanExport, level: RedactionLevel) -> String {
    let redacted = redact(export, level);
    let mut out = String::from(
        "host,resolved,verdict,confidence,logOdds,explanation,signals,pluginSummaries\r\n",
    );
    for host in &redacted.hosts {
        let signals = host
            .signals
            .iter()
            .map(|s| format!("{}:{}:{}", s.plugin_id, s.polarity, s.evidence_class))
            .collect::<Vec<_>>()
            .join(";");
        let row = [
            csv_text_field(&host.input),
            csv_text_field(&host.resolved.join(";")),
            csv_text_field(&host.verdict),
            host.confidence.to_string(),
            host.log_odds.to_string(),
            csv_text_field(&host.explanation),
            csv_text_field(&signals),
            csv_text_field(&host.plugin_summaries.join(";")),
        ];
        out.push_str(&row.join(","));
        out.push_str("\r\n");
    }
    out
}

/// SHA-256 (FIPS 180-4), std-only. Used for config hashes and strict
/// redaction host hashing, matching mr-scanner's MessageDigest use.
pub fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for block in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([block[i * 4], block[i * 4 + 1], block[i * 4 + 2], block[i * 4 + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        for (slot, value) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(value);
        }
    }
    h.iter().map(|word| format!("{word:08x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::confidence::{compute, EvidenceClass, Signal, SignalPolarity};

    fn sample() -> ScanExport {
        let report = compute(&[Signal::new(
            "plugin.host.dnsconsistency",
            SignalPolarity::Refutes,
            EvidenceClass::Moderate,
            "consistent across 3 resolvers",
        )]);
        let host = HostExport::from_report(
            "example.test",
            vec!["192.168.1.5".into(), "192.0.2.1".into()],
            &report,
            vec!["dns: ok, see /home/user/scan.log".into()],
        );
        ScanExport::new(
            "scan-1",
            "desktop-audit",
            "ports=80,443",
            "2026-12-21T00:00:00Z",
            "2026-12-21T00:00:05Z",
            vec![host],
        )
    }

    #[test]
    fn sha256_known_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(&vec![b'a'; 1000]),
            "41edece42d63e8d9bf515a9ba6932e1c20cbc9f5a5d134645adb5db1b9737ea3"
        );
    }

    #[test]
    fn json_roundtrip_and_schema() {
        let export = sample();
        let json = encode_json(&export, RedactionLevel::None).unwrap();
        assert!(json.contains("\"schema_version\": 1"), "{json}");
        assert!(json.contains("\"engine\": \"confidence-v3\""));
        assert!(json.contains("WEAK_SIGNAL_ONLY"));
        let decoded = decode_json(&json).unwrap();
        assert_eq!(decoded, export);

        let mut bad = export.clone();
        bad.schema_version = 99;
        assert!(bad.validate().is_err());
        assert!(decode_json("{\"schema_version\":99}").is_err());
    }

    #[test]
    fn redaction_levels() {
        let export = sample();
        let standard = redact(&export, RedactionLevel::Standard);
        assert_eq!(standard.hosts[0].resolved, vec!["x.x.x.x", "192.0.2.1"]);
        assert_eq!(standard.hosts[0].plugin_summaries, vec!["dns: ok, see <path>"]);
        assert_eq!(standard.hosts[0].input, "example.test");

        let strict = redact(&export, RedactionLevel::Strict);
        assert!(strict.hosts[0].input.starts_with("h:"));
        assert_eq!(strict.hosts[0].input.len(), 14);
        assert!(strict.hosts[0].resolved.is_empty());
        assert!(strict.hosts[0].signals[0].reason.is_none());
        assert_eq!(strict.hosts[0].explanation, strict.hosts[0].verdict);
    }

    #[test]
    fn standard_redaction_covers_all_text_and_sections() {
        let mut export = sample();
        export.hosts[0].resolved = vec!["::ffff:192.168.1.5".into(), "100.64.1.2".into()];
        export.hosts[0].explanation = "see /home/ali/notes.txt".into();
        export.hosts[0].signals[0].reason = Some("log at \"/Users/ali/scan.log\" done".into());
        export.hosts[0].dns = Some(serde_json::json!({"server": "192.168.0.1", "note": "in /root/x"}));
        let standard = redact(&export, RedactionLevel::Standard);
        assert_eq!(standard.hosts[0].resolved, vec!["x.x.x.x", "x.x.x.x"]);
        assert_eq!(standard.hosts[0].explanation, "see <path>");
        // Closing quote and following prose survive the scrub.
        assert_eq!(
            standard.hosts[0].signals[0].reason.as_deref(),
            Some("log at \"<path>\" done")
        );
        let dns = standard.hosts[0].dns.as_ref().unwrap();
        assert_eq!(dns["server"], "x.x.x.x");
        assert_eq!(dns["note"], "in <path>");
    }

    #[test]
    fn csv_formula_injection_and_nonfinite_log_odds() {
        let mut export = sample();
        export.hosts[0].input = "=cmd|calc".into();
        export.hosts[0].explanation = "  @SUM(1+1)".into();
        export.hosts[0].log_odds = -1.25;
        let csv = encode_csv(&export, RedactionLevel::None);
        let line = csv.split("\r\n").nth(1).unwrap();
        assert!(line.starts_with("'=cmd|calc,"), "{line}");
        assert!(line.contains(",'  @SUM(1+1),"), "{line}");
        // Numeric columns stay numeric.
        assert!(line.contains(",-1.25,"), "{line}");

        export.hosts[0].log_odds = f64::NAN;
        assert!(export.validate().is_err());
        assert!(encode_json(&export, RedactionLevel::None).is_err());
    }

    #[test]
    fn csv_quoting() {
        let csv = encode_csv(&sample(), RedactionLevel::None);
        let lines: Vec<&str> = csv.split("\r\n").collect();
        assert_eq!(
            lines[0],
            "host,resolved,verdict,confidence,logOdds,explanation,signals,pluginSummaries"
        );
        // Summary contains a comma, so the field must be quoted.
        assert!(lines[1].contains("\"dns: ok, see /home/user/scan.log\""), "{}", lines[1]);
        assert!(lines[1].starts_with("example.test,192.168.1.5;192.0.2.1,WEAK_SIGNAL_ONLY,"));
    }
}
