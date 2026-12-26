//! TLS inspection (mr-scanner `TlsProbe` / `CertificatePlugin` parity,
//! detection only).
//!
//! rustls is a dependency of the gateway crate, not of this scanner crate,
//! and this lane may not edit `Cargo.toml` — so instead of a labelled stub
//! this module speaks just enough TLS by hand with std only: it sends a
//! standard ClientHello (correct SNI for the explicitly named host, no
//! fragmentation, no spoofed SNI, no payload tricks), reads the server's
//! flight, and parses ServerHello + the plaintext TLS 1.2 Certificate
//! message, including a minimal X.509 DER walk (validity window, SANs,
//! subject/issuer, serial, CA flag). A second hello offering TLS 1.3
//! detects 1.3 support from the ServerHello `supported_versions` extension
//! (in 1.3 the certificate itself is encrypted, hence the 1.2 probe for the
//! cert). The handshake is never completed and no application data is sent,
//! so this proves what the server *presents*, not that a full session or
//! chain-of-trust validation succeeds — `chain_trust_verified` is therefore
//! always `false` and labelled as such. What IS validated locally is
//! the presented chain's structure ([`validate_chain`]): issuer/subject
//! name linking leaf-to-root, CA flags, keyCertSign, path-length,
//! validity windows and weak signature algorithms, proven against
//! locally generated openssl chains in tests. Signature verification
//! and root-store trust remain honestly unproven (no crypto stack).

use serde::Serialize;
use std::io::{Read, Write};
use std::net::{IpAddr, TcpStream};
use std::time::Duration;

use crate::timeutil::{now_unix, parse_x509_time, unix_to_iso8601};

pub const TLS_METHOD: &str = "std-only ClientHello inspection (scanner crate has no rustls dependency); \
handshake not completed, no application data, chain of trust not verified";

#[derive(Debug, Clone, Serialize)]
pub struct CertificateInfo {
    pub subject_cn: Option<String>,
    pub subject_org: Option<String>,
    pub issuer_cn: Option<String>,
    pub issuer_org: Option<String>,
    pub serial_hex: String,
    pub not_before_unix: i64,
    pub not_before_iso: String,
    pub not_after_unix: i64,
    pub not_after_iso: String,
    pub san_dns: Vec<String>,
    pub san_ips: Vec<String>,
    /// BasicConstraints CA flag, when the extension is present.
    pub is_ca: Option<bool>,
    /// Issuer name bytes equal subject name bytes (heuristic, not a
    /// signature check).
    pub self_signed: bool,
    pub signature_algorithm_oid: String,
    pub public_key_algorithm_oid: String,
    /// Raw subject/issuer Name DER (hex) for exact chain linking;
    /// empty for hand-built snapshots that never went through DER.
    #[serde(default)]
    pub subject_name_hex: String,
    #[serde(default)]
    pub issuer_name_hex: String,
    /// BasicConstraints pathLenConstraint, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path_len_constraint: Option<u32>,
    /// KeyUsage keyCertSign bit, when the extension is present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_usage_cert_sign: Option<bool>,
    /// KeyUsage digitalSignature bit (wave 16), when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_usage_digital_signature: Option<bool>,
    /// KeyUsage keyEncipherment bit (wave 16), when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_usage_key_encipherment: Option<bool>,
    /// Public-key size in bits: RSA modulus / DSA p / EC curve order /
    /// Ed25519 256 / Ed448 448. `None` when the SPKI could not be read
    /// (hand-built snapshots, malformed key material) — never guessed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_bits: Option<u32>,
    /// EC named-curve OID from the SPKI parameters, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_curve_oid: Option<String>,
    /// ExtendedKeyUsage OIDs (2.5.29.37); empty when the extension is
    /// absent (which means "any usage" in X.509, not "no usage").
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ext_key_usage_oids: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum CertValidity {
    #[serde(rename = "VALID")]
    Valid,
    #[serde(rename = "NOT_YET_VALID")]
    NotYetValid,
    #[serde(rename = "EXPIRED")]
    Expired,
}

#[derive(Debug, Clone, Serialize)]
pub struct TlsInspection {
    pub host: String,
    pub port: u16,
    pub sni: Option<String>,
    pub reachable: bool,
    /// Negotiated version on the TLS 1.2 cert probe, e.g. "TLS 1.2".
    pub protocol_version: Option<String>,
    /// From a second hello offering TLS 1.3; `None` if that probe was
    /// inconclusive (timeout / unparseable reply).
    pub tls13_supported: Option<bool>,
    pub cipher_suite: Option<String>,
    pub alpn: Option<String>,
    pub certificate: Option<CertificateInfo>,
    /// Every presented certificate, leaf first (parsed; unparseable
    /// entries are reported in `chain_report`, not silently dropped).
    #[serde(default)]
    pub chain: Vec<CertificateInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chain_report: Option<ChainReport>,
    pub chain_len: usize,
    pub validity: Option<CertValidity>,
    pub days_remaining: Option<i64>,
    /// SAN (or CN fallback) covers the inspected host/IP.
    pub hostname_matches: Option<bool>,
    pub chain_trust_verified: bool,
    pub findings: Vec<String>,
    pub error: Option<String>,
    pub method: &'static str,
}

/// Wildcard-aware DNS name match, same rule as mr-scanner's
/// `TlsProbe.matchDnsName`: `*.example.com` covers one left label only.
pub fn match_dns_name(pattern: &str, host: &str) -> bool {
    let p = pattern.trim().trim_end_matches('.').to_ascii_lowercase();
    let h = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if p == h {
        return true;
    }
    let Some(suffix) = p.strip_prefix('*') else { return false };
    if !h.ends_with(suffix) {
        return false;
    }
    let left = &h[..h.len() - suffix.len()];
    !left.is_empty() && !left.contains('.')
}

pub fn hostname_matches_cert(cert: &CertificateInfo, host: &str) -> bool {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return cert.san_ips.iter().any(|san| san.parse::<IpAddr>().ok() == Some(ip));
    }
    if cert.san_dns.iter().any(|san| match_dns_name(san, host)) {
        return true;
    }
    // CN fallback only when there are no DNS SANs (modern practice).
    cert.san_dns.is_empty()
        && cert
            .subject_cn
            .as_deref()
            .map(|cn| match_dns_name(cn, host))
            .unwrap_or(false)
}

pub fn cert_validity(cert: &CertificateInfo, now_unix: i64) -> (CertValidity, i64) {
    let days_remaining = (cert.not_after_unix - now_unix).div_euclid(86_400);
    let validity = if now_unix < cert.not_before_unix {
        CertValidity::NotYetValid
    } else if now_unix > cert.not_after_unix {
        CertValidity::Expired
    } else {
        CertValidity::Valid
    };
    (validity, days_remaining)
}

/// One structural chain problem. `code` is stable; `cert_index` is the
/// position in the presented chain (0 = leaf).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChainIssue {
    pub code: String,
    pub cert_index: usize,
    pub detail: String,
}

/// Structural validation of the presented chain. This is NOT trust
/// validation: signatures are never verified and no root store is
/// consulted, so `signature_verified`/`trust_verified` stay `false`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChainReport {
    pub cert_count: usize,
    /// Every issuer links to the next subject and the last certificate
    /// is self-signed (a complete presented path, trusted or not).
    pub structurally_complete: bool,
    pub signature_verified: bool,
    pub trust_verified: bool,
    pub issues: Vec<ChainIssue>,
}

const WEAK_SIGNATURE_OIDS: &[&str] = &[
    "1.2.840.113549.1.1.4", // md5WithRSAEncryption
    "1.2.840.113549.1.1.5", // sha1WithRSAEncryption
    "1.2.840.10045.4.1",    // ecdsa-with-SHA1
    "1.3.14.3.2.29",        // sha1WithRSA (OIW)
];

fn names_link(child: &CertificateInfo, parent: &CertificateInfo) -> bool {
    if !child.issuer_name_hex.is_empty() && !parent.subject_name_hex.is_empty() {
        return child.issuer_name_hex == parent.subject_name_hex;
    }
    // Hand-built certs without raw names: fall back to CN/org equality.
    child.issuer_cn.is_some()
        && child.issuer_cn == parent.subject_cn
        && child.issuer_org == parent.subject_org
}

/// Validate the presented chain (leaf first) at `now_unix`.
pub fn validate_chain(certs: &[CertificateInfo], now_unix: i64) -> ChainReport {
    let mut issues: Vec<ChainIssue> = Vec::new();
    let mut issue = |code: &str, cert_index: usize, detail: String| {
        issues.push(ChainIssue { code: code.to_string(), cert_index, detail });
    };
    if certs.is_empty() {
        issue("empty_chain", 0, "no certificates presented".into());
        return ChainReport {
            cert_count: 0, structurally_complete: false,
            signature_verified: false, trust_verified: false, issues,
        };
    }
    for (i, cert) in certs.iter().enumerate() {
        let (validity, _days) = cert_validity(cert, now_unix);
        match validity {
            CertValidity::Expired => issue("expired", i, format!(
                "certificate {i} (cn={:?}) expired {}", cert.subject_cn, cert.not_after_iso)),
            CertValidity::NotYetValid => issue("not_yet_valid", i, format!(
                "certificate {i} (cn={:?}) not valid before {}", cert.subject_cn, cert.not_before_iso)),
            CertValidity::Valid => {}
        }
        if WEAK_SIGNATURE_OIDS.contains(&cert.signature_algorithm_oid.as_str()) {
            issue("weak_signature", i, format!(
                "certificate {i} signed with weak algorithm OID {}", cert.signature_algorithm_oid));
        }
        if i > 0 {
            // Every issuer in the path must be a CA allowed to sign certs.
            if cert.is_ca != Some(true) {
                issue("intermediate_not_ca", i, format!(
                    "issuer certificate {i} (cn={:?}) lacks BasicConstraints CA=true",
                    cert.subject_cn));
            }
            if cert.key_usage_cert_sign == Some(false) {
                issue("intermediate_no_cert_sign", i, format!(
                    "issuer certificate {i} (cn={:?}) KeyUsage lacks keyCertSign",
                    cert.subject_cn));
            }
            if let Some(path_len) = cert.path_len_constraint {
                // Non-self-issued CA certs below this one.
                let ca_below = certs[1..i].iter()
                    .filter(|c| c.is_ca == Some(true) && !c.self_signed)
                    .count() as u32;
                if ca_below > path_len {
                    issue("path_len_exceeded", i, format!(
                        "certificate {i} pathLenConstraint={path_len} but {ca_below} CA certificates below it"));
                }
            }
        }
        if certs[..i].iter().any(|prev| {
            prev.serial_hex == cert.serial_hex
                && !cert.serial_hex.is_empty()
                && prev.subject_name_hex == cert.subject_name_hex
                && !cert.subject_name_hex.is_empty()
        }) {
            issue("duplicate_certificate", i, format!(
                "certificate {i} duplicates an earlier chain entry (same subject+serial)"));
        }
    }
    let mut links_ok = true;
    for i in 0..certs.len() - 1 {
        if !names_link(&certs[i], &certs[i + 1]) {
            links_ok = false;
            issue("issuer_mismatch", i, format!(
                "certificate {i} issuer (cn={:?}) does not match certificate {} subject (cn={:?})",
                certs[i].issuer_cn, i + 1, certs[i + 1].subject_cn));
        }
    }
    let last = &certs[certs.len() - 1];
    let complete = links_ok && last.self_signed;
    if !last.self_signed {
        issue("incomplete_chain", certs.len() - 1, format!(
            "chain ends at non-self-signed certificate (cn={:?}, issuer cn={:?}); issuing CA not presented",
            last.subject_cn, last.issuer_cn));
    }
    if certs.len() > 1 && certs[0].is_ca == Some(true) && !certs[0].self_signed {
        issue("leaf_is_ca", 0,
            "leaf certificate has BasicConstraints CA=true".into());
    }
    ChainReport {
        cert_count: certs.len(),
        structurally_complete: complete,
        signature_verified: false,
        trust_verified: false,
        issues,
    }
}

/// Parse + validate a presented chain from DER. An unparseable entry
/// becomes an `unparseable_certificate` issue (never silently dropped)
/// and breaks structural completeness.
pub fn validate_chain_der(ders: &[Vec<u8>], now_unix: i64) -> (Vec<CertificateInfo>, ChainReport) {
    let mut certs = Vec::new();
    let mut parse_issues = Vec::new();
    for (i, der) in ders.iter().enumerate() {
        match parse_certificate(der) {
            Ok(cert) => certs.push(cert),
            Err(e) => parse_issues.push(ChainIssue {
                code: "unparseable_certificate".to_string(),
                cert_index: i,
                detail: format!("certificate {i} unparseable: {e}"),
            }),
        }
    }
    let mut report = validate_chain(&certs, now_unix);
    if !parse_issues.is_empty() {
        report.structurally_complete = false;
        report.cert_count = ders.len();
        report.issues.extend(parse_issues);
        report.issues.sort_by_key(|i| i.cert_index);
    }
    (certs, report)
}

// ---------------------------------------------------------------------------
// Minimal DER reader
// ---------------------------------------------------------------------------

struct Der<'a> {
    data: &'a [u8],
    pos: usize,
}

struct Tlv<'a> {
    tag: u8,
    content: &'a [u8],
    raw: &'a [u8],
}

impl<'a> Der<'a> {
    fn new(data: &'a [u8]) -> Self {
        Der { data, pos: 0 }
    }
    fn read(&mut self) -> Result<Tlv<'a>, String> {
        let start = self.pos;
        let tag = *self.data.get(self.pos).ok_or("der: truncated tag")?;
        self.pos += 1;
        if tag & 0x1F == 0x1F {
            return Err("der: multi-byte tags unsupported".into());
        }
        let first_len = *self.data.get(self.pos).ok_or("der: truncated length")? as usize;
        self.pos += 1;
        let len = if first_len & 0x80 == 0 {
            first_len
        } else {
            let n = first_len & 0x7F;
            if n == 0 || n > 4 || self.pos + n > self.data.len() {
                return Err("der: invalid long length".into());
            }
            let mut len = 0usize;
            for i in 0..n {
                len = (len << 8) | self.data[self.pos + i] as usize;
            }
            self.pos += n;
            len
        };
        if self.pos + len > self.data.len() {
            return Err("der: content overruns buffer".into());
        }
        let content = &self.data[self.pos..self.pos + len];
        self.pos += len;
        Ok(Tlv { tag, content, raw: &self.data[start..self.pos] })
    }
    fn expect(&mut self, tag: u8, what: &str) -> Result<Tlv<'a>, String> {
        let tlv = self.read()?;
        if tlv.tag != tag {
            return Err(format!("der: expected {what} tag {tag:#04x}, got {:#04x}", tlv.tag));
        }
        Ok(tlv)
    }
    fn done(&self) -> bool {
        self.pos >= self.data.len()
    }
}

fn oid_to_string(content: &[u8]) -> String {
    if content.is_empty() {
        return String::new();
    }
    let mut parts = vec![(content[0] / 40) as u64, (content[0] % 40) as u64];
    let mut value: u64 = 0;
    for &byte in &content[1..] {
        value = value.saturating_mul(128).saturating_add((byte & 0x7F) as u64);
        if byte & 0x80 == 0 {
            parts.push(value);
            value = 0;
        }
    }
    // Unterminated final arc (adversarial DER): keep the saturated
    // value instead of silently dropping it.
    if content.len() > 1 && content[content.len() - 1] & 0x80 != 0 {
        parts.push(value);
    }
    parts.iter().map(u64::to_string).collect::<Vec<_>>().join(".")
}

fn der_string(tlv: &Tlv) -> Option<String> {
    match tlv.tag {
        0x0C | 0x13 | 0x16 | 0x14 => Some(String::from_utf8_lossy(tlv.content).into_owned()),
        0x1E => {
            // BMPString: UTF-16BE.
            let units: Vec<u16> = tlv
                .content
                .chunks_exact(2)
                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                .collect();
            String::from_utf16(&units).ok()
        }
        _ => None,
    }
}

/// Parse an X.501 Name into (CN, O).
fn parse_name(content: &[u8]) -> (Option<String>, Option<String>) {
    let (mut cn, mut org) = (None, None);
    let mut rdns = Der::new(content);
    while !rdns.done() {
        let Ok(set) = rdns.read() else { break };
        let mut attrs = Der::new(set.content);
        while !attrs.done() {
            let Ok(attr) = attrs.read() else { break };
            let mut parts = Der::new(attr.content);
            let Ok(oid) = parts.read() else { continue };
            let Ok(value) = parts.read() else { continue };
            match oid_to_string(oid.content).as_str() {
                "2.5.4.3" => cn = der_string(&value),
                "2.5.4.10" => org = der_string(&value),
                _ => {}
            }
        }
    }
    (cn, org)
}

/// Parse the leaf certificate DER into [`CertificateInfo`].
pub fn parse_certificate(der_bytes: &[u8]) -> Result<CertificateInfo, String> {
    let mut outer = Der::new(der_bytes);
    let cert = outer.expect(0x30, "certificate SEQUENCE")?;
    if !outer.done() {
        return Err("x509: trailing bytes after certificate".into());
    }
    let mut cert_parts = Der::new(cert.content);
    let tbs = cert_parts.expect(0x30, "tbsCertificate")?;
    let mut t = Der::new(tbs.content);

    let mut first = t.read()?;
    if first.tag == 0xA0 {
        // [0] explicit version.
        first = t.read()?;
    }
    if first.tag != 0x02 {
        return Err("x509: serial INTEGER missing".into());
    }
    let serial_bytes: Vec<u8> = first
        .content
        .iter()
        .skip_while(|b| **b == 0)
        .copied()
        .collect();
    let serial_hex = serial_bytes.iter().map(|b| format!("{b:02X}")).collect::<String>();

    let sig_alg = t.expect(0x30, "signature AlgorithmIdentifier")?;
    let signature_algorithm_oid = Der::new(sig_alg.content)
        .read()
        .map(|oid| oid_to_string(oid.content))
        .unwrap_or_default();

    let issuer = t.expect(0x30, "issuer Name")?;
    let (issuer_cn, issuer_org) = parse_name(issuer.content);
    let issuer_name_hex = issuer.raw.iter().map(|b| format!("{b:02x}")).collect::<String>();

    let validity = t.expect(0x30, "validity")?;
    let mut times = Der::new(validity.content);
    let not_before_tlv = times.read()?;
    let not_after_tlv = times.read()?;
    let not_before_unix = parse_x509_time(
        not_before_tlv.tag,
        std::str::from_utf8(not_before_tlv.content).map_err(|_| "x509: bad notBefore")?,
    )
    .ok_or("x509: unparseable notBefore")?;
    let not_after_unix = parse_x509_time(
        not_after_tlv.tag,
        std::str::from_utf8(not_after_tlv.content).map_err(|_| "x509: bad notAfter")?,
    )
    .ok_or("x509: unparseable notAfter")?;

    let subject = t.expect(0x30, "subject Name")?;
    let (subject_cn, subject_org) = parse_name(subject.content);
    let subject_name_hex = subject.raw.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let self_signed = issuer.raw == subject.raw;

    let spki = t.expect(0x30, "subjectPublicKeyInfo")?;
    let (public_key_algorithm_oid, key_bits, key_curve_oid) = parse_spki(spki.content);

    // Optional [1]/[2] unique ids, then [3] extensions.
    let (mut san_dns, mut san_ips, mut is_ca) = (Vec::new(), Vec::new(), None);
    let (mut path_len_constraint, mut key_usage_cert_sign) = (None, None);
    let (mut key_usage_digital_signature, mut key_usage_key_encipherment) = (None, None);
    let mut ext_key_usage_oids: Vec<String> = Vec::new();
    while !t.done() {
        let item = t.read()?;
        if item.tag != 0xA3 {
            continue;
        }
        let mut explicit = Der::new(item.content);
        let extensions = explicit.expect(0x30, "extensions SEQUENCE")?;
        let mut exts = Der::new(extensions.content);
        while !exts.done() {
            let ext = exts.expect(0x30, "extension")?;
            let mut parts = Der::new(ext.content);
            let oid = oid_to_string(parts.read()?.content);
            let mut value = parts.read()?;
            if value.tag == 0x01 {
                value = parts.read()?; // skip critical BOOLEAN
            }
            if value.tag != 0x04 {
                continue;
            }
            match oid.as_str() {
                "2.5.29.17" => {
                    // subjectAltName: SEQUENCE of GeneralName.
                    if let Ok(names) = Der::new(value.content).expect(0x30, "SAN") {
                        let mut names = Der::new(names.content);
                        while !names.done() {
                            let Ok(name) = names.read() else { break };
                            match name.tag {
                                0x82 => san_dns.push(String::from_utf8_lossy(name.content).into_owned()),
                                0x87 => match name.content.len() {
                                    4 => san_ips.push(
                                        std::net::Ipv4Addr::new(
                                            name.content[0],
                                            name.content[1],
                                            name.content[2],
                                            name.content[3],
                                        )
                                        .to_string(),
                                    ),
                                    16 => {
                                        let mut octets = [0u8; 16];
                                        octets.copy_from_slice(name.content);
                                        san_ips.push(std::net::Ipv6Addr::from(octets).to_string());
                                    }
                                    _ => {}
                                },
                                _ => {}
                            }
                        }
                    }
                }
                "2.5.29.19" => {
                    // basicConstraints: SEQUENCE, optional BOOLEAN cA,
                    // optional INTEGER pathLenConstraint.
                    is_ca = Some(false);
                    if let Ok(bc) = Der::new(value.content).expect(0x30, "basicConstraints") {
                        let mut bc = Der::new(bc.content);
                        while !bc.done() {
                            let Ok(item) = bc.read() else { break };
                            match item.tag {
                                0x01 => is_ca = Some(item.content.iter().any(|b| *b != 0)),
                                0x02 => {
                                    let mut v: u64 = 0;
                                    for b in item.content {
                                        v = v.saturating_mul(256).saturating_add(*b as u64);
                                    }
                                    path_len_constraint = Some(v.min(u32::MAX as u64) as u32);
                                }
                                _ => {}
                            }
                        }
                    }
                }
                "2.5.29.15" => {
                    // keyUsage: BIT STRING; digitalSignature is bit 0
                    // (mask 0x80), keyEncipherment bit 2 (0x20),
                    // keyCertSign bit 5 (0x04), all in the first
                    // content byte after the unused-bits count.
                    if let Ok(bits) = Der::new(value.content).expect(0x03, "keyUsage") {
                        let byte = bits.content.get(1).copied().unwrap_or(0);
                        key_usage_digital_signature = Some(byte & 0x80 != 0);
                        key_usage_key_encipherment = Some(byte & 0x20 != 0);
                        key_usage_cert_sign = Some(byte & 0x04 != 0);
                    }
                }
                "2.5.29.37" => {
                    // extKeyUsage: SEQUENCE OF OID.
                    if let Ok(seq) = Der::new(value.content).expect(0x30, "extKeyUsage") {
                        let mut oids = Der::new(seq.content);
                        while !oids.done() {
                            let Ok(oid) = oids.read() else { break };
                            if oid.tag == 0x06 && ext_key_usage_oids.len() < 32 {
                                ext_key_usage_oids.push(oid_to_string(oid.content));
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    Ok(CertificateInfo {
        subject_cn,
        subject_org,
        issuer_cn,
        issuer_org,
        serial_hex,
        not_before_unix,
        not_before_iso: unix_to_iso8601(not_before_unix),
        not_after_unix,
        not_after_iso: unix_to_iso8601(not_after_unix),
        san_dns,
        san_ips,
        is_ca,
        self_signed,
        signature_algorithm_oid,
        public_key_algorithm_oid,
        subject_name_hex,
        issuer_name_hex,
        path_len_constraint,
        key_usage_cert_sign,
        key_usage_digital_signature,
        key_usage_key_encipherment,
        key_bits,
        key_curve_oid,
        ext_key_usage_oids,
    })
}

/// Bit length of a DER INTEGER's magnitude (sign/leading zeros ignored).
fn integer_bits(content: &[u8]) -> Option<u32> {
    let bytes: Vec<u8> = content.iter().skip_while(|b| **b == 0).copied().collect();
    let first = *bytes.first()?;
    Some((bytes.len() as u32 - 1) * 8 + (8 - first.leading_zeros()))
}

/// Parse subjectPublicKeyInfo into (algorithm OID, key bits, EC curve OID).
/// Every step is best-effort: malformed key material yields `None` sizes,
/// never a failed certificate parse and never a guessed size.
fn parse_spki(content: &[u8]) -> (String, Option<u32>, Option<String>) {
    let mut parts = Der::new(content);
    let Ok(alg) = parts.read() else { return (String::new(), None, None) };
    let mut alg_parts = Der::new(alg.content);
    let Ok(oid_tlv) = alg_parts.read() else { return (String::new(), None, None) };
    let oid = oid_to_string(oid_tlv.content);
    let params = alg_parts.read().ok();
    let bit_string = parts.read().ok().filter(|t| t.tag == 0x03);
    let (bits, curve) = match oid.as_str() {
        // rsaEncryption: BIT STRING wraps SEQUENCE { modulus, exponent }.
        "1.2.840.113549.1.1.1" => {
            let bits = bit_string.and_then(|bs| {
                let inner = bs.content.get(1..)?; // unused-bits byte
                let seq = Der::new(inner).expect(0x30, "RSAPublicKey").ok()?;
                let modulus = Der::new(seq.content).read().ok()?;
                if modulus.tag != 0x02 { return None; }
                integer_bits(modulus.content)
            });
            (bits, None)
        }
        // id-ecPublicKey: parameters are the named-curve OID.
        "1.2.840.10045.2.1" => {
            let curve = params.filter(|t| t.tag == 0x06).map(|t| oid_to_string(t.content));
            let bits = curve.as_deref().and_then(|c| match c {
                "1.2.840.10045.3.1.1" => Some(192), // prime192v1 / P-192
                "1.3.132.0.33" => Some(224),        // secp224r1 / P-224
                "1.2.840.10045.3.1.7" => Some(256), // prime256v1 / P-256
                "1.3.132.0.34" => Some(384),        // secp384r1 / P-384
                "1.3.132.0.35" => Some(521),        // secp521r1 / P-521
                "1.3.132.0.10" => Some(256),        // secp256k1
                _ => None,
            });
            (bits, curve)
        }
        // id-dsa: parameters SEQUENCE { p, q, g }.
        "1.2.840.10040.4.1" => {
            let bits = params.filter(|t| t.tag == 0x30).and_then(|seq| {
                let p = Der::new(seq.content).read().ok()?;
                if p.tag != 0x02 { return None; }
                integer_bits(p.content)
            });
            (bits, None)
        }
        "1.3.101.112" => (Some(256), None), // Ed25519
        "1.3.101.113" => (Some(448), None), // Ed448
        _ => (None, None),
    };
    (oid, bits, curve)
}

// ---------------------------------------------------------------------------
// ClientHello / server flight
// ---------------------------------------------------------------------------

fn push_ext(out: &mut Vec<u8>, ext_type: u16, body: &[u8]) {
    out.extend_from_slice(&ext_type.to_be_bytes());
    out.extend_from_slice(&(body.len() as u16).to_be_bytes());
    out.extend_from_slice(body);
}

/// Standard ClientHello. `offer_tls13` selects the supported_versions list
/// (and adds an x25519 key_share so a 1.3 server answers ServerHello
/// directly instead of HelloRetryRequest).
pub fn build_client_hello(sni: Option<&str>, offer_tls13: bool) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&[0x03, 0x03]); // legacy_version TLS 1.2
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mut seed = nanos ^ ((std::process::id() as u64) << 32) ^ 0x9E37_79B9_7F4A_7C15;
    for _ in 0..32 {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        body.push((seed >> 32) as u8);
    }
    body.push(0); // session id
    let ciphers: [u16; 10] = [
        0x1301, 0x1302, 0x1303, // TLS 1.3 suites
        0xC02F, 0xC030, 0xCCA9, 0xCCA8, 0xC02B, 0xC02C, 0x009C,
    ];
    body.extend_from_slice(&((ciphers.len() * 2) as u16).to_be_bytes());
    for cipher in ciphers {
        body.extend_from_slice(&cipher.to_be_bytes());
    }
    body.extend_from_slice(&[1, 0]); // null compression

    let mut exts = Vec::new();
    if let Some(name) = sni {
        let mut sni_body = Vec::new();
        let entry_len = 1 + 2 + name.len();
        sni_body.extend_from_slice(&(entry_len as u16).to_be_bytes());
        sni_body.push(0); // host_name
        sni_body.extend_from_slice(&(name.len() as u16).to_be_bytes());
        sni_body.extend_from_slice(name.as_bytes());
        push_ext(&mut exts, 0x0000, &sni_body);
    }
    // supported_groups: x25519, secp256r1, secp384r1
    push_ext(&mut exts, 0x000A, &[0, 6, 0, 0x1D, 0, 0x17, 0, 0x18]);
    push_ext(&mut exts, 0x000B, &[1, 0]); // ec_point_formats: uncompressed
    // signature_algorithms
    push_ext(
        &mut exts,
        0x000D,
        &[0, 12, 0x04, 0x03, 0x08, 0x04, 0x04, 0x01, 0x05, 0x03, 0x08, 0x05, 0x05, 0x01],
    );
    // ALPN: http/1.1
    push_ext(&mut exts, 0x0010, &[0, 9, 8, b'h', b't', b't', b'p', b'/', b'1', b'.', b'1']);
    if offer_tls13 {
        push_ext(&mut exts, 0x002B, &[4, 0x03, 0x04, 0x03, 0x03]);
        // key_share: one x25519 share (value only feeds the server's key
        // schedule; we never derive keys, we only read ServerHello).
        let mut share = vec![0u8, 36, 0, 0x1D, 0, 32];
        let mut s = seed;
        for _ in 0..32 {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            share.push((s >> 24) as u8);
        }
        push_ext(&mut exts, 0x0033, &share);
    } else {
        push_ext(&mut exts, 0x002B, &[2, 0x03, 0x03]);
    }
    body.extend_from_slice(&(exts.len() as u16).to_be_bytes());
    body.extend_from_slice(&exts);

    let mut handshake = vec![0x01]; // client_hello
    let len = body.len();
    handshake.extend_from_slice(&[(len >> 16) as u8, (len >> 8) as u8, len as u8]);
    handshake.extend_from_slice(&body);

    let mut record = vec![0x16, 0x03, 0x01];
    record.extend_from_slice(&(handshake.len() as u16).to_be_bytes());
    record.extend_from_slice(&handshake);
    record
}

/// Legacy ClientHello (wave 15): TLS 1.1 ceiling, CBC/static-RSA
/// suites, SNI only. Used only as a fallback when the modern hello
/// is refused with a protocol_version alert, so an old-protocol-only
/// server is *detected* (protocol + cipher + certificate) instead of
/// reading as a generic handshake failure. Detection only: the
/// handshake is never completed and no application data is sent.
pub fn build_client_hello_legacy(sni: Option<&str>) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&[0x03, 0x02]); // legacy_version TLS 1.1
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mut seed = nanos ^ ((std::process::id() as u64) << 32) ^ 0x2545_F491_4F6C_DD1D;
    for _ in 0..32 {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        body.push((seed >> 32) as u8);
    }
    body.push(0); // session id
    let ciphers: [u16; 5] = [0x002F, 0x0035, 0xC013, 0xC014, 0x009C];
    body.extend_from_slice(&((ciphers.len() * 2) as u16).to_be_bytes());
    for cipher in ciphers {
        body.extend_from_slice(&cipher.to_be_bytes());
    }
    body.extend_from_slice(&[1, 0]); // null compression
    if let Some(name) = sni {
        let mut sni_body = Vec::new();
        let entry_len = 1 + 2 + name.len();
        sni_body.extend_from_slice(&(entry_len as u16).to_be_bytes());
        sni_body.push(0);
        sni_body.extend_from_slice(&(name.len() as u16).to_be_bytes());
        sni_body.extend_from_slice(name.as_bytes());
        let mut exts = Vec::new();
        push_ext(&mut exts, 0x0000, &sni_body);
        body.extend_from_slice(&(exts.len() as u16).to_be_bytes());
        body.extend_from_slice(&exts);
    }
    let mut handshake = vec![0x01];
    let len = body.len();
    handshake.extend_from_slice(&[(len >> 16) as u8, (len >> 8) as u8, len as u8]);
    handshake.extend_from_slice(&body);
    let mut record = vec![0x16, 0x03, 0x01];
    record.extend_from_slice(&(handshake.len() as u16).to_be_bytes());
    record.extend_from_slice(&handshake);
    record
}

#[derive(Debug, Default)]
struct ServerFlight {
    protocol_version: Option<String>,
    cipher_suite: Option<String>,
    alpn: Option<String>,
    selected_version: Option<u16>,
    hello_retry_request: bool,
    certificates_der: Vec<Vec<u8>>,
    alert: Option<String>,
}

fn cipher_name(code: u16) -> String {
    let name = match code {
        0x1301 => "TLS_AES_128_GCM_SHA256",
        0x1302 => "TLS_AES_256_GCM_SHA384",
        0x1303 => "TLS_CHACHA20_POLY1305_SHA256",
        0xC02F => "TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256",
        0xC030 => "TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384",
        0xCCA9 => "TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256",
        0xCCA8 => "TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305_SHA256",
        0xC02B => "TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256",
        0xC02C => "TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384",
        0x009C => "TLS_RSA_WITH_AES_128_GCM_SHA256",
        0x009D => "TLS_RSA_WITH_AES_256_GCM_SHA384",
        0x002F => "TLS_RSA_WITH_AES_128_CBC_SHA",
        0x0035 => "TLS_RSA_WITH_AES_256_CBC_SHA",
        0x0004 => "TLS_RSA_WITH_RC4_128_MD5",
        0x0005 => "TLS_RSA_WITH_RC4_128_SHA",
        0x000A => "TLS_RSA_WITH_3DES_EDE_CBC_SHA",
        0xC013 => "TLS_ECDHE_RSA_WITH_AES_128_CBC_SHA",
        0xC014 => "TLS_ECDHE_RSA_WITH_AES_256_CBC_SHA",
        _ => return format!("unknown cipher 0x{code:04X}"),
    };
    name.to_string()
}

fn version_name(code: u16) -> String {
    match code {
        0x0304 => "TLS 1.3".into(),
        0x0303 => "TLS 1.2".into(),
        0x0302 => "TLS 1.1".into(),
        0x0301 => "TLS 1.0".into(),
        0x0300 => "SSL 3.0".into(),
        other => format!("unknown version 0x{other:04X}"),
    }
}

const HELLO_RETRY_RANDOM: [u8; 32] = [
    0xCF, 0x21, 0xAD, 0x74, 0xE5, 0x9A, 0x61, 0x11, 0xBE, 0x1D, 0x8C, 0x02, 0x1E, 0x65, 0xB8, 0x91,
    0xC2, 0xA2, 0x11, 0x16, 0x7A, 0xBB, 0x8C, 0x5E, 0x07, 0x9E, 0x09, 0xE2, 0xC8, 0xA8, 0x33, 0x9C,
];

fn parse_server_hello(body: &[u8], flight: &mut ServerFlight) -> Result<(), String> {
    if body.len() < 38 {
        return Err("tls: short ServerHello".into());
    }
    let legacy = u16::from_be_bytes([body[0], body[1]]);
    flight.hello_retry_request = body[2..34] == HELLO_RETRY_RANDOM;
    let session_len = body[34] as usize;
    let cipher_at = 35 + session_len;
    if cipher_at + 3 > body.len() {
        return Err("tls: short ServerHello cipher".into());
    }
    let cipher = u16::from_be_bytes([body[cipher_at], body[cipher_at + 1]]);
    flight.cipher_suite = Some(cipher_name(cipher));
    flight.selected_version = Some(legacy);
    let ext_at = cipher_at + 3;
    if ext_at + 2 <= body.len() {
        let ext_len = u16::from_be_bytes([body[ext_at], body[ext_at + 1]]) as usize;
        let mut pos = ext_at + 2;
        let end = (pos + ext_len).min(body.len());
        while pos + 4 <= end {
            let ext_type = u16::from_be_bytes([body[pos], body[pos + 1]]);
            let len = u16::from_be_bytes([body[pos + 2], body[pos + 3]]) as usize;
            let value = &body[pos + 4..(pos + 4 + len).min(end)];
            match ext_type {
                0x002B if value.len() >= 2 => {
                    flight.selected_version = Some(u16::from_be_bytes([value[0], value[1]]));
                }
                0x0010 if value.len() >= 3 => {
                    let name_len = value[2] as usize;
                    if 3 + name_len <= value.len() {
                        flight.alpn = Some(String::from_utf8_lossy(&value[3..3 + name_len]).into_owned());
                    }
                }
                _ => {}
            }
            pos += 4 + len;
        }
    }
    flight.protocol_version = flight.selected_version.map(version_name);
    Ok(())
}

fn parse_certificate_message(body: &[u8], flight: &mut ServerFlight) -> Result<(), String> {
    if body.len() < 3 {
        return Err("tls: short Certificate".into());
    }
    let total = ((body[0] as usize) << 16) | ((body[1] as usize) << 8) | body[2] as usize;
    let mut pos = 3usize;
    let end = (3 + total).min(body.len());
    while pos + 3 <= end {
        let len = ((body[pos] as usize) << 16) | ((body[pos + 1] as usize) << 8) | body[pos + 2] as usize;
        pos += 3;
        if pos + len > end {
            return Err("tls: certificate overruns message".into());
        }
        flight.certificates_der.push(body[pos..pos + len].to_vec());
        pos += len;
    }
    Ok(())
}

/// Read records until Certificate/alert/EOF/timeout, accumulating handshake
/// bytes (messages may span records). Caps total input at 256 KiB.
fn read_flight(stream: &mut TcpStream) -> Result<ServerFlight, String> {
    let mut flight = ServerFlight::default();
    let mut handshake_buf: Vec<u8> = Vec::new();
    let mut total_read = 0usize;
    let mut header = [0u8; 5];
    loop {
        match stream.read_exact(&mut header) {
            Ok(()) => {}
            Err(e) if total_read == 0 && handshake_buf.is_empty() && flight.protocol_version.is_none() => {
                return Err(format!("tls: no response ({e})"));
            }
            Err(_) => break,
        }
        let record_type = header[0];
        let len = u16::from_be_bytes([header[3], header[4]]) as usize;
        if len > 18_432 {
            return Err(format!("tls: record length {len} implausible; not a TLS server?"));
        }
        let mut payload = vec![0u8; len];
        stream
            .read_exact(&mut payload)
            .map_err(|e| format!("tls: truncated record ({e})"))?;
        total_read += 5 + len;
        if total_read > 262_144 {
            return Err("tls: server flight exceeds 256 KiB cap".into());
        }
        match record_type {
            0x16 => {
                handshake_buf.extend_from_slice(&payload);
                // Consume complete handshake messages.
                loop {
                    if handshake_buf.len() < 4 {
                        break;
                    }
                    let msg_len = ((handshake_buf[1] as usize) << 16)
                        | ((handshake_buf[2] as usize) << 8)
                        | handshake_buf[3] as usize;
                    if handshake_buf.len() < 4 + msg_len {
                        break;
                    }
                    let msg_type = handshake_buf[0];
                    let msg_body: Vec<u8> = handshake_buf[4..4 + msg_len].to_vec();
                    handshake_buf.drain(..4 + msg_len);
                    match msg_type {
                        0x02 => parse_server_hello(&msg_body, &mut flight)?,
                        0x0B => {
                            parse_certificate_message(&msg_body, &mut flight)?;
                            return Ok(flight);
                        }
                        _ => {}
                    }
                }
                if flight.hello_retry_request {
                    return Ok(flight);
                }
            }
            0x15 => {
                // Alert.
                if payload.len() >= 2 {
                    flight.alert = Some(format!(
                        "alert level {} description {}",
                        payload[0], payload[1]
                    ));
                } else {
                    flight.alert = Some("alert (malformed)".into());
                }
                return Ok(flight);
            }
            0x14 => {} // ChangeCipherSpec: keep reading.
            0x17 => return Ok(flight), // Encrypted (TLS 1.3 flight): stop.
            other => {
                return Err(format!(
                    "tls: unexpected record type {other:#04x}; not a TLS server?"
                ));
            }
        }
    }
    Ok(flight)
}

fn probe_once(
    addr: std::net::SocketAddr,
    sni: Option<&str>,
    offer_tls13: bool,
    timeout: Duration,
) -> Result<ServerFlight, String> {
    probe_hello(addr, &build_client_hello(sni, offer_tls13), timeout)
}

fn probe_legacy(
    addr: std::net::SocketAddr,
    sni: Option<&str>,
    timeout: Duration,
) -> Result<ServerFlight, String> {
    probe_hello(addr, &build_client_hello_legacy(sni), timeout)
}

fn probe_hello(
    addr: std::net::SocketAddr,
    hello: &[u8],
    timeout: Duration,
) -> Result<ServerFlight, String> {
    let timeout = timeout.clamp(Duration::from_millis(100), Duration::from_secs(15));
    let mut stream = unified_core::net::connect_timeout(&addr, timeout)
        .map_err(|e| format!("connect {addr}: {e}"))?;
    stream
        .set_read_timeout(Some(timeout))
        .map_err(|e| format!("timeout: {e}"))?;
    let _ = stream.set_write_timeout(Some(timeout));
    stream
        .write_all(hello)
        .map_err(|e| format!("send ClientHello: {e}"))?;
    read_flight(&mut stream)
}

/// Inspect TLS on an explicitly named host. SNI is the host itself when it
/// is a hostname (never a substitute name).
pub fn inspect_tls(host: &str, port: u16, timeout: Duration) -> TlsInspection {
    inspect_tls_at(host, port, timeout, now_unix())
}

/// [`inspect_tls`] recording into an explicit monitor.
pub fn inspect_tls_with_monitor(
    host: &str,
    port: u16,
    timeout: Duration,
    monitor: &unified_core::bug_monitor::BugMonitor,
) -> TlsInspection {
    inspect_tls_at_monitored(host, port, timeout, now_unix(), Some(monitor), None)
}

pub fn inspect_tls_at(host: &str, port: u16, timeout: Duration, now: i64) -> TlsInspection {
    inspect_tls_at_monitored(
        host, port, timeout, now, crate::monitor::default_monitor().as_ref(), None,
    )
}

/// [`inspect_tls_at`] recording into an explicit monitor: DNS/connect/
/// timeout/handshake failures, alert, unparseable or missing
/// certificate, hostname mismatch, and expired/not-yet-valid
/// certificate each record their exact particle. Lesser findings
/// (self-signed, no SAN, obsolete protocol) stay in the report only.
pub fn inspect_tls_at_with_monitor(
    host: &str,
    port: u16,
    timeout: Duration,
    now: i64,
    monitor: &unified_core::bug_monitor::BugMonitor,
) -> TlsInspection {
    inspect_tls_at_monitored(host, port, timeout, now, Some(monitor), None)
}

pub(crate) fn inspect_tls_at_monitored(
    host: &str,
    port: u16,
    timeout: Duration,
    now: i64,
    monitor: Option<&unified_core::bug_monitor::BugMonitor>,
    parent_correlation_id: Option<&str>,
) -> TlsInspection {
    let host = host.trim().trim_end_matches('.').to_string();
    let sni = if host.parse::<IpAddr>().is_ok() {
        None
    } else {
        Some(host.clone())
    };
    let mut result = TlsInspection {
        host: host.clone(),
        port,
        sni: sni.clone(),
        reachable: false,
        protocol_version: None,
        tls13_supported: None,
        cipher_suite: None,
        alpn: None,
        certificate: None,
        chain: Vec::new(),
        chain_report: None,
        chain_len: 0,
        validity: None,
        days_remaining: None,
        hostname_matches: None,
        chain_trust_verified: false,
        findings: Vec::new(),
        error: None,
        method: TLS_METHOD,
    };
    // One particle per exact TLS failure; structured details only
    // (port/timeout, cert facts), never handshake bytes.
    let record = |f: &crate::monitor::ScannerFailure,
                  extra: &dyn Fn(unified_core::bug_monitor::BugEvent)
                      -> unified_core::bug_monitor::BugEvent| {
        crate::monitor::record_failure(
            monitor, parent_correlation_id, "tls_inspect", Some(&host), f,
            |ev| {
                extra(
                    ev.detail_int("port", port as i64)
                        .detail_int("timeout_ms", timeout.as_millis() as i64),
                )
            },
        );
    };
    let record_err = |err: &str| {
        record(&crate::monitor::classify_scanner_error(err), &|ev| ev);
    };

    // Wave 21: try every resolved address, not just the first.
    // `localhost` commonly resolves to ::1 first while the service
    // listens on 127.0.0.1 only; first-address-only inspection
    // reported a live self-signed TLS service as unreachable and
    // collected no certificate evidence.
    if crate::is_invalid_ip_literal(&host) {
        result.error = Some(format!(
            "invalid IP literal {host:?}: dotted numeric address is not a valid IPv4 address"
        ));
        record_err(result.error.as_deref().unwrap());
        return result;
    }
    let addrs: Vec<std::net::SocketAddr> =
        match std::net::ToSocketAddrs::to_socket_addrs(&(host.as_str(), port)) {
            Ok(addrs) => {
                let addrs: Vec<_> = addrs.collect();
                if addrs.is_empty() {
                    result.error = Some(format!("dns {host}: no addresses"));
                    record_err(result.error.as_deref().unwrap());
                    return result;
                }
                addrs
            }
            Err(e) => {
                result.error = Some(format!("dns {host}: {e}"));
                record_err(result.error.as_deref().unwrap());
                return result;
            }
        };
    let mut addr = addrs[0];

    // Probe 1: TLS 1.2 ceiling so the Certificate message is plaintext.
    // Wave 15: a protocol_version alert (70) with no certificate
    // means an old-protocol-only server; retry once with the legacy
    // hello so it is detected and named, not just refused.
    let mut flight = Err("connect: no address tried".to_string());
    for candidate in &addrs {
        addr = *candidate;
        flight = match probe_once(addr, sni.as_deref(), false, timeout) {
            Ok(f) if f.certificates_der.is_empty()
                && f.alert.as_deref().is_some_and(|a| a.contains("description 70")) =>
            {
                match probe_legacy(addr, sni.as_deref(), timeout) {
                    Ok(legacy) if !legacy.certificates_der.is_empty() => Ok(legacy),
                    _ => Ok(f),
                }
            }
            other => other,
        };
        match &flight {
            Ok(_) => break,
            // Connect-level failure on this address: the next
            // resolved address may still serve TLS. A TLS-level
            // answer (alert/parse) is evidence — stop there.
            Err(e) if e.starts_with("connect ") => continue,
            Err(_) => break,
        }
    }
    let flight = match flight {
        Ok(f) => f,
        Err(e) => {
            record_err(&e);
            result.error = Some(e);
            return result;
        }
    };
    result.reachable = true;
    result.protocol_version = flight.protocol_version.clone();
    result.cipher_suite = flight.cipher_suite.clone();
    result.alpn = flight.alpn.clone();
    result.chain_len = flight.certificates_der.len();
    if let Some(alert) = &flight.alert {
        result.error = Some(format!("server sent {alert} to TLS 1.2 ClientHello"));
        record_err(result.error.as_deref().unwrap());
    }
    if !flight.certificates_der.is_empty() {
        let (chain, chain_report) = validate_chain_der(&flight.certificates_der, now);
        for issue in &chain_report.issues {
            if issue.code != "expired" && issue.code != "not_yet_valid" {
                result.findings.push(format!("chain: {}", issue.detail));
            }
        }
        result.chain = chain;
        result.chain_report = Some(chain_report);
    }
    if let Some(leaf) = flight.certificates_der.first() {
        match parse_certificate(leaf) {
            Ok(cert) => {
                let (validity, days) = cert_validity(&cert, now);
                result.validity = Some(validity);
                result.days_remaining = Some(days);
                result.hostname_matches = Some(hostname_matches_cert(&cert, &host));
                match validity {
                    CertValidity::Expired => result
                        .findings
                        .push(format!("certificate expired {} ({} days ago)", cert.not_after_iso, -days)),
                    CertValidity::NotYetValid => result
                        .findings
                        .push(format!("certificate not valid before {}", cert.not_before_iso)),
                    CertValidity::Valid if days < 30 => result
                        .findings
                        .push(format!("certificate expires in {days} days ({})", cert.not_after_iso)),
                    CertValidity::Valid => {}
                }
                if result.hostname_matches == Some(false) {
                    result.findings.push(format!(
                        "hostname {host} not covered by SANs {:?} / CN {:?}",
                        cert.san_dns, cert.subject_cn
                    ));
                    let f = crate::monitor::cert_failure(
                        "SCANNER_CERT_HOSTNAME_MISMATCH_INVALID",
                        format!("hostname {host} not covered by certificate SANs/CN"),
                    );
                    let san_count = (cert.san_dns.len() + cert.san_ips.len()) as i64;
                    let cn = cert.subject_cn.clone().unwrap_or_default();
                    record(&f, &|ev| {
                        let ev = ev.detail_int("san_count", san_count);
                        if cn.is_empty() { ev } else { ev.detail_text("subject_cn", &cn) }
                    });
                }
                match validity {
                    CertValidity::Expired => {
                        let f = crate::monitor::cert_failure(
                            "SCANNER_CERT_EXPIRED_INVALID",
                            format!("certificate expired {} ({} days ago)", cert.not_after_iso, -days),
                        );
                        record(&f, &|ev| {
                            ev.detail_int("days_remaining", days)
                                .detail_text("not_after", &cert.not_after_iso)
                        });
                    }
                    CertValidity::NotYetValid => {
                        let f = crate::monitor::cert_failure(
                            "SCANNER_CERT_NOT_YET_VALID_INVALID",
                            format!("certificate not valid before {}", cert.not_before_iso),
                        );
                        record(&f, &|ev| {
                            ev.detail_int("days_remaining", days)
                                .detail_text("not_before", &cert.not_before_iso)
                        });
                    }
                    CertValidity::Valid => {}
                }
                if cert.san_dns.is_empty() && cert.san_ips.is_empty() {
                    result.findings.push("certificate has no SAN extension".into());
                }
                if cert.self_signed {
                    result.findings.push("certificate appears self-signed (issuer == subject)".into());
                }
                result.certificate = Some(cert);
            }
            Err(e) => {
                let f = crate::monitor::cert_failure(
                    "SCANNER_CERT_UNPARSEABLE_PARSE",
                    format!("leaf certificate unparseable: {e}"),
                );
                record(&f, &|ev| ev);
                result.findings.push(format!("leaf certificate unparseable: {e}"));
            }
        }
    } else if flight.alert.is_none() {
        let f = crate::monitor::cert_failure(
            "SCANNER_TLS_NO_CERTIFICATE_BLOCKED",
            "no Certificate message received (server may require TLS 1.3 or client cert)".into(),
        );
        record(&f, &|ev| ev);
        result
            .findings
            .push("no Certificate message received (server may require TLS 1.3 or client cert)".into());
    }
    if let Some(version) = &result.protocol_version {
        if version == "TLS 1.0" || version == "TLS 1.1" || version == "SSL 3.0" {
            result.findings.push(format!("negotiated obsolete protocol {version}"));
        }
    }

    // Probe 2: offer TLS 1.3 and read only the ServerHello.
    match probe_once(addr, sni.as_deref(), true, timeout) {
        Ok(f) => {
            result.tls13_supported = if f.hello_retry_request || f.selected_version == Some(0x0304) {
                Some(true)
            } else if f.protocol_version.is_some() || f.alert.is_some() {
                Some(false)
            } else {
                None
            };
        }
        Err(e) => {
            // Probe 1 already proved reachability; a failed TLS 1.3
            // probe is its own particle, not a silent None.
            let f = crate::monitor::classify_scanner_error(&e);
            crate::monitor::record_failure(
                monitor, parent_correlation_id, "tls13_probe", Some(&host), &f,
                |ev| {
                    ev.detail_int("port", port as i64)
                        .detail_int("timeout_ms", timeout.as_millis() as i64)
                },
            );
            result.tls13_supported = None;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    // Self-signed fixture generated with openssl (CN=example.test,
    // SAN DNS:example.test, DNS:*.example.test, IP:127.0.0.1, 365 days).
    const FIXTURE_DER_HEX: &str = "308203743082025ca00302010202141b2fe615ae618344631580e59686822cfb1aa68c300d06092a864886f70d01010b050030313115301306035504030c0c6578616d706c652e7465737431183016060355040a0c0f5363616e6e65722046697874757265301e170d3236313232313135333533365a170d3237313232313135333533365a30313115301306035504030c0c6578616d706c652e7465737431183016060355040a0c0f5363616e6e6572204669787475726530820122300d06092a864886f70d01010105000382010f003082010a0282010100c773e3729d325db6c04e9a4c6ef2b7054c8bb6396465f21580f63f058d340c1cc07a7f41a9c3672904597e3571d83f131fdf2e00761840ae873be078de0646999718e36cc72490a6d63527998bb8ccee22e4ba68694e833da563352dc7a203ed66f6bb0b415b53e1c0347e958f8a99e8986c29064e634f4c259c03949fe160e8cb1dc0f5b443d45e8af649a092d2de5472fd246bee56c905117d7f62b7fdece154d664b02d88dd5cc16b1977d7a4e57ea180f40da1df2ad84fbeb2e86751236b0532b32c143cf2bb3bba2405927b2272bddec52a3912363bef58557dd2fe1dec2dc025d9203e21ae5fd3aa66bef6f78adf1b5cdff7f64340ded8d09775b081430203010001a38183308180301d0603551d0e04160414a3f0314f1a4628ce8af78ff64a2cc95003aed982301f0603551d23041830168014a3f0314f1a4628ce8af78ff64a2cc95003aed982300f0603551d130101ff040530030101ff302d0603551d1104263024820c6578616d706c652e74657374820e2a2e6578616d706c652e7465737487047f000001300d06092a864886f70d01010b050003820101002dff4287176f1db9ece3e71339bcd927985425168bc799ac530bf608370f69533a919ba2424760b975b7182fde7a044c5806352755048838c3c17f601745527d3910e220aca608d70ddce111b7d29e5c7cf2492351cfaafdbb3a052afb3b3150a4e0b55ad029adce430a9b0536f2fb4f1f074856a99c8502a5f7a011a9fb949562fad37666653a4bf697a522a0aa3be922750f97a15913fcf863f81c5465d1a93ac31e89bfdecfe664a982bc1f9c64f27e9f8beb22912347e3ab3ab9168a3da67dd7c872745d2534057b09d63098f36230215bae15f1e64d3f8a1c060d1e16bd16ac5a2c1801604aad5f52142b1c3d0cb85f9b7a525aadad64b0e65f18b628e8";

    fn fixture_der() -> Vec<u8> {
        (0..FIXTURE_DER_HEX.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&FIXTURE_DER_HEX[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn parse_fixture_certificate() {
        let cert = parse_certificate(&fixture_der()).unwrap();
        assert_eq!(cert.subject_cn.as_deref(), Some("example.test"));
        assert_eq!(cert.subject_org.as_deref(), Some("Scanner Fixture"));
        assert_eq!(cert.issuer_cn.as_deref(), Some("example.test"));
        assert!(cert.self_signed);
        assert_eq!(cert.san_dns, vec!["example.test", "*.example.test"]);
        assert_eq!(cert.san_ips, vec!["127.0.0.1"]);
        assert_eq!(cert.is_ca, Some(true)); // openssl -x509 adds CA:TRUE
        assert_eq!(cert.public_key_algorithm_oid, "1.2.840.113549.1.1.1"); // rsaEncryption
        assert!(!cert.serial_hex.is_empty());
        assert_eq!(cert.not_after_unix - cert.not_before_unix, 365 * 86_400);

        let mid = cert.not_before_unix + 86_400;
        assert_eq!(cert_validity(&cert, mid), (CertValidity::Valid, 364));
        assert_eq!(cert_validity(&cert, cert.not_before_unix - 1).0, CertValidity::NotYetValid);
        assert_eq!(cert_validity(&cert, cert.not_after_unix + 1).0, CertValidity::Expired);

        assert!(hostname_matches_cert(&cert, "example.test"));
        assert!(hostname_matches_cert(&cert, "www.example.test"));
        assert!(!hostname_matches_cert(&cert, "a.b.example.test"));
        assert!(!hostname_matches_cert(&cert, "other.test"));
        assert!(hostname_matches_cert(&cert, "127.0.0.1"));
        assert!(!hostname_matches_cert(&cert, "127.0.0.2"));
    }

    #[test]
    fn dns_name_matching() {
        assert!(match_dns_name("*.example.com", "www.example.com"));
        assert!(!match_dns_name("*.example.com", "example.com"));
        assert!(!match_dns_name("*.example.com", "a.b.example.com"));
        assert!(match_dns_name("Example.COM.", "example.com"));
    }

    fn record(record_type: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = vec![record_type, 0x03, 0x03];
        out.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        out.extend_from_slice(payload);
        out
    }

    fn handshake(msg_type: u8, body: &[u8]) -> Vec<u8> {
        let mut out = vec![msg_type, (body.len() >> 16) as u8, (body.len() >> 8) as u8, body.len() as u8];
        out.extend_from_slice(body);
        out
    }

    fn server_hello(selected: Option<u16>) -> Vec<u8> {
        let mut body = vec![0x03, 0x03];
        body.extend_from_slice(&[7u8; 32]);
        body.push(0); // session id
        body.extend_from_slice(&0xC02Fu16.to_be_bytes());
        body.push(0); // compression
        if let Some(version) = selected {
            let mut exts = Vec::new();
            push_ext(&mut exts, 0x002B, &version.to_be_bytes());
            body.extend_from_slice(&(exts.len() as u16).to_be_bytes());
            body.extend_from_slice(&exts);
        }
        handshake(0x02, &body)
    }

    fn certificate_message(der: &[u8]) -> Vec<u8> {
        let mut list = Vec::new();
        list.extend_from_slice(&[(der.len() >> 16) as u8, (der.len() >> 8) as u8, der.len() as u8]);
        list.extend_from_slice(der);
        let mut body = vec![(list.len() >> 16) as u8, (list.len() >> 8) as u8, list.len() as u8];
        body.extend_from_slice(&list);
        handshake(0x0B, &body)
    }

    /// Fake TLS server: conn 1 answers TLS 1.2 + cert, conn 2 answers a
    /// TLS 1.3 ServerHello. Returns the port.
    fn spawn_fake_tls() -> u16 {
        let listener = TcpListener::bind("0.0.0.0:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for conn in 0..2 {
                let Ok((mut stream, _)) = listener.accept() else { return };
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf);
                if conn == 0 {
                    let mut flight = server_hello(None);
                    flight.extend_from_slice(&certificate_message(&fixture_der()));
                    let _ = stream.write_all(&record(0x16, &flight));
                } else {
                    let _ = stream.write_all(&record(0x16, &server_hello(Some(0x0304))));
                }
            }
        });
        port
    }

    #[test]
    fn inspect_against_fake_tls_server() {
        let port = spawn_fake_tls();
        let cert = parse_certificate(&fixture_der()).unwrap();
        let now = cert.not_before_unix + 86_400;
        let result = inspect_tls_at("127.0.0.1", port, Duration::from_secs(2), now);
        assert!(result.reachable, "error: {:?}", result.error);
        assert_eq!(result.protocol_version.as_deref(), Some("TLS 1.2"));
        assert_eq!(result.tls13_supported, Some(true));
        assert_eq!(
            result.cipher_suite.as_deref(),
            Some("TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256")
        );
        assert_eq!(result.chain_len, 1);
        assert_eq!(result.validity, Some(CertValidity::Valid));
        assert_eq!(result.days_remaining, Some(364));
        assert_eq!(result.hostname_matches, Some(true)); // IP SAN
        assert!(!result.chain_trust_verified);
        assert!(result.findings.iter().any(|f| f.contains("self-signed")));
    }

    #[test]
    fn inspect_plain_http_and_closed_port() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n");
            }
        });
        let result = inspect_tls("127.0.0.1", port, Duration::from_secs(2));
        assert!(result.certificate.is_none());
        assert!(result.error.is_some(), "{result:?}");

        // Closed port: bind then drop to get a (very likely) closed port.
        let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let result = inspect_tls("127.0.0.1", closed, Duration::from_millis(500));
        assert!(!result.reachable);
        assert!(result.error.is_some());
    }

    #[test]
    fn client_hello_shape() {
        let hello = build_client_hello(Some("example.test"), false);
        assert_eq!(hello[0], 0x16);
        assert_eq!(hello[5], 0x01);
        assert!(hello.windows(12).any(|w| w == b"example.test"));
        let hello13 = build_client_hello(None, true);
        assert!(hello13.windows(2).any(|w| w == [0x03, 0x04]));
    }

    #[test]
    fn monitor_records_tls_mismatch_and_closed_port() {
        use crate::monitor::test_support::{find, read_events, temp_monitor};
        let (monitor, path) = temp_monitor("tls-mismatch");
        // Mismatch fixture: cert SAN IP is 127.0.0.1 only; inspecting
        // 127.0.0.2 (same fake server via 0.0.0.0 bind) must record
        // the exact hostname-mismatch cause.
        let mismatch_port = spawn_fake_tls();
        let cert = parse_certificate(&fixture_der()).unwrap();
        let now = cert.not_before_unix + 86_400;
        let result = inspect_tls_at_with_monitor(
            "127.0.0.2", mismatch_port, Duration::from_secs(2), now, &monitor,
        );
        assert_eq!(result.hostname_matches, Some(false), "{result:?}");
        // Expired fixture: same server shape, clock past not_after.
        let port = spawn_fake_tls();
        let result = inspect_tls_at_with_monitor(
            "127.0.0.1", port, Duration::from_secs(2), cert.not_after_unix + 86_400, &monitor,
        );
        assert_eq!(result.validity, Some(CertValidity::Expired));
        // Closed port: exact refused cause, distinct from mismatch.
        let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let result = inspect_tls_with_monitor(
            "127.0.0.1", closed, Duration::from_millis(500), &monitor,
        );
        assert!(!result.reachable);

        let events = read_events(&path);
        let tls_events: Vec<_> = events.iter()
            .filter(|e| e["operation"] == "tls_inspect").collect();
        let codes: Vec<&str> = tls_events.iter()
            .map(|e| e["cause"]["code"].as_str().unwrap()).collect();
        assert!(codes.contains(&"SCANNER_CERT_HOSTNAME_MISMATCH_INVALID"), "{codes:?}");
        assert!(codes.contains(&"SCANNER_CERT_EXPIRED_INVALID"), "{codes:?}");
        assert!(codes.contains(&"SCANNER_CONNECTION_REFUSED"), "{codes:?}");
        let mismatch = tls_events.iter()
            .find(|e| e["cause"]["code"] == "SCANNER_CERT_HOSTNAME_MISMATCH_INVALID").unwrap();
        assert_eq!(mismatch["site"], "127.0.0.2");
        assert_eq!(mismatch["outcome"], "refused");
        assert_eq!(mismatch["details"]["port"], mismatch_port);
        assert!(mismatch["details"]["san_count"].as_i64().unwrap() >= 1);
        assert!(mismatch["next_step"]["fa"].is_null() || mismatch["next_step"]["fa"] == mismatch["next_step"]["en"], "next step must be English-only");
        assert!(!mismatch["next_step"]["en"].as_str().unwrap().is_empty());
        let _ = find(&events, "tls_inspect");
        let _ = std::fs::remove_file(&path);
    }

    // Locally generated openssl chain fixtures (wave 10): root CA
    // (pathlen:1) -> intermediate CA (pathlen:0, keyCertSign) -> leaf
    // example.test; `wrong` is a self-signed CA:FALSE cert reusing the
    // intermediate's subject name. `openssl verify` accepted
    // leaf+intermediate against the root when generated.
    const ROOT_DER_HEX: &str = "3082033930820221a0030201020214042d75f82647e1bfb191e09ed1b60d2bf78d4676300d06092a864886f70d01010b050030333117301506035504030c0e57617665313020526f6f7420434131183016060355040a0c0f5363616e6e65722046697874757265301e170d3236313232323032333333355a170d3336313231393032333333355a30333117301506035504030c0e57617665313020526f6f7420434131183016060355040a0c0f5363616e6e6572204669787475726530820122300d06092a864886f70d01010105000382010f003082010a02820101009d64454f23225f6fd4d9121dd1b119d842a3b7a9fe0ddc322d0cdbdb790c17cea8496269660f9c63c633bfaa46eea625c5f5c4fda1b70f51d90f7f7d4f2e5376b93c03d3a9704e5bbcc230b6b8ae8f3e149ec724fd8aafab5fa9496284f5dd629ecd6d07d614c3a71043524f35ce020193e5c7813dbc90f614f26d100b0b6f64d5826508d65f287e1355af6b1238a71384add04ba1f77210ae03de919a34a657a9095b14505814bc5bcbf6dc43373e0b9bfb2f10edd8ce10374a367004cbe779e8128366ec11bdbf8d96bc1ebec00a655ac1e363e4a9bb99efcfab5d822fabfd0de57d4d2042abac137ed3abd2edf3b0c0e7b7da16fffa9fe5f76de87311963b0203010001a345304330120603551d130101ff040830060101ff020101300e0603551d0f0101ff040403020106301d0603551d0e04160414248167a2f58c10ff393871fec4c4839fbedbaae1300d06092a864886f70d01010b0500038201010081432d26ef48f53f0aa2850dabca69a1e1f1a452ab1d91a934579b6df845e1bb9ad49e1c4dfc1306675132ca7f48af6a0ccdafde035ea9516d78daab83f7a934080943fd701128739acc7e382cde212a76fa7e0f481b7578d29370cc43c6033a38205cc93ac7d5b395c043c37ea6b5e586c40c017401535c8e888e5a96bac1b8eb34dd3fff434084b15531b1bb0d4cf9f9df165c16714ae9bdc6a6ec532a276fd1c05c1136096732244b1a785d4701230cc053649a951a5d152a54e08daa8e04b32ec3b0f4951172b9f573ccb95c1d73fdd31f50fd807f390ecffa3102f4eadecf46e7777346bb49dea3615a4f3c2c27de351c31b9d378ac213185a1058d9389";
    const INTER_DER_HEX: &str = "308203623082024aa00302010202141a8616d87afc61f7605526e7de7cc163df9534e7300d06092a864886f70d01010b050030333117301506035504030c0e57617665313020526f6f7420434131183016060355040a0c0f5363616e6e65722046697874757265301e170d3236313232323032333333395a170d3331313232313032333333395a303b311f301d06035504030c1657617665313020496e7465726d65646961746520434131183016060355040a0c0f5363616e6e6572204669787475726530820122300d06092a864886f70d01010105000382010f003082010a0282010100ca674b4b472aac854679ff1cb81d9368f66dd1bd218b9ff8f7e7f3262cedc41e6030bc8d95b1310617dbdde67bd174d05d9809c640038ff0a0069b388786503f9ed2be96521ea3763e1da2b7e587e7026411f3add6fbd0346ba7587d9445071ee447601a3067361aa2dcb0afb7f2f2c7fef815db4785b4db071d71ad001a95b5cce620284edb40265ca603e739019fbf330b390c39cfdf75906a2c50b26ae8c95bfcebd066f38aa259c040749b7288c60f4951200c8f3227094e73963a42d368763f2b7048c620c9feedd0dfe2395e1584e2e303f2c01315afe7e6b198df2e5519e4eed4e7e9c454098f36c4afac1a440603b9f41bb4a40d3cb93fe69d9fdb070203010001a366306430120603551d130101ff040830060101ff020100300e0603551d0f0101ff040403020106301d0603551d0e04160414573a472f01d7cf63d8a60f63f8abac055116ef6e301f0603551d23041830168014248167a2f58c10ff393871fec4c4839fbedbaae1300d06092a864886f70d01010b050003820101002820584053af4acdccbb4c4a98c26d133ab3e6393a9fd02a727f71aaaf33df2cc9c88e0bc35f3c011e47abac0260493b3547112e314b58811bcbed6b1bd2839e87727eb7cc158d4c877db1890fd1223e456c020dc97b6e6481abe961610f954b5e40dacdd189f468a6bcf250f50112c66c5f28192737d0fd86932c423828c1e57bd81b4c32d4388c69663e1b8e557e2ebdd7d65f7b654ea2e4062ccfac9500774e2849d7879927d29bd8bec23daf9e9a47f612b9069aa9fd6fdeae7401da36b0d3942c430c4fa80ce2bb4b6ab1b95855dc7a9026228ff840f4bb038b9a85257ca6733eb1faf45b6e219d0e72d0d745b5564244a7223a902c79eeb50c12d82c09";
    const LEAF_DER_HEX: &str = "308203a23082028aa00302010202142fb1605da843a69f1cd3d3be37b82e3d37bc0395300d06092a864886f70d01010b0500303b311f301d06035504030c1657617665313020496e7465726d65646961746520434131183016060355040a0c0f5363616e6e65722046697874757265301e170d3236313232323032333334345a170d3237313232323032333334345a30313115301306035504030c0c6578616d706c652e7465737431183016060355040a0c0f5363616e6e6572204669787475726530820122300d06092a864886f70d01010105000382010f003082010a0282010100b1889b34aea75d96e321400a3c390953a5f6a4402925035d2cb8ef16911804b668e17647b05f6a884f49c9ad15072151023d1aae0cd648768750da4dcaede742e2e8863bd59a58a664c4827751c53de69749932f9b91f436e59503debb57987ab024aaf6a371cf0303491704a7a2377582b03bf79eab152da86484e6a77e296c6c18e5b0a2d53fc7a8a02e907e8890152c4adab12e5b779a98a3e793618f6900869e81f03124e6e8c44e9128518599c6df3c9917397d4a996781c404ddd675c66eef93fc8daac0ddc2a5fa730ca2a07d7d26e8277a6e2f838cbb571f1ae5b2b51c7720452dd0d1acf162236009ce6d10ac07593c6d8d69f84ae999786f50049d0203010001a381a73081a4300c0603551d130101ff04023000300e0603551d0f0101ff0404030205a030130603551d25040c300a06082b06010505070301302f0603551d1104283026820c6578616d706c652e7465737482107777772e6578616d706c652e7465737487047f000001301d0603551d0e041604143b45dc62aede04e517b1cb4188544741eb738d52301f0603551d23041830168014573a472f01d7cf63d8a60f63f8abac055116ef6e300d06092a864886f70d01010b050003820101006b9d5be386b6bef15148b6db132c41910fc60e00dd9f1a478cff7aa6933a08f83099bf46990abe6927478aff432263f8b57845ebaf89dc84f7fb74d43fbe4d9f23a63cb3db16f5cf48bf6366441fb772dcbb9d91ba658d59fc964b00b591b31c627639dee8288879f3f40860353a8312eae74156aa4c7e0e2e634722a19efa343e7732e65d41281fe027b21fca2691992d7987d074c2984143c279e882bc2860e3bfd663e051a9262278550ffde32f19a2737c8044363ca92477ce83d1de247baa41f631679f784f22103f41193aa4e319fe9086768da638989890221e5c7131d5762c6e349486a666b545e409bc64193b6f25750766a48159a3b33217453874";
    const WRONG_DER_HEX: &str = "308203723082025aa00302010202147b3dc3be09109a5f5b12f5b55c42b7f4f444dda2300d06092a864886f70d01010b0500303b311f301d06035504030c1657617665313020496e7465726d65646961746520434131183016060355040a0c0f5363616e6e65722046697874757265301e170d3236313232323032333335395a170d3237313232323032333335395a303b311f301d06035504030c1657617665313020496e7465726d65646961746520434131183016060355040a0c0f5363616e6e6572204669787475726530820122300d06092a864886f70d01010105000382010f003082010a0282010100a9d8d6fdffda3941365a31c1fee1196f234e5839fa05f5be09d205624ab116da1c857b1674fe24d228c440d0ba2768fad5010ca2a25a4c06036992198c133c7e6462d70eac23577a5be414c76f755519c5b8afa713ad9b4793cc8633c887fe86a507335de2914112f0139a11a9ad7dfaf509d20577879a2592f93db0e3f5a682cbc2d51e63156d23cc594496f187beccce97278517c90b9a10551abb5fe6fda28aa601babf51a9cdb162198e1e83454f40b7719e08c8ba462f6b52135b9bd91ad88e849b8b14ea1ced31417bc624bfbed4fae6abbbefb6100a067133a4211027b4aba703e8d0fb246f54955aba6eb80f6bfd8e420a284eea31b5d1bc76f03f2f0203010001a36e306c301d0603551d0e041604146d0c12f70e58b346692cffe8cf5424bfa53b8e16301f0603551d230418301680146d0c12f70e58b346692cffe8cf5424bfa53b8e16300c0603551d130101ff04023000301c0603551d11041530138211696e7465726d6564696174652e74657374300d06092a864886f70d01010b050003820101001c36571e241e99f1b944d66aaed871c137e5e59fdcbb1e5656788331d0b4f4db8202aa3f12fb2bdad911f0a3f60bec0d9b7c6f8f1ac1deae565c10a8c8502b17f88bd7c0f23df260d55b30f17a5fc5c517ad90b22bd6f2234e81f14cda2de0a941780b77a510fe0026c7c3835f939aeab2e156386e43465eeeccf2bcfcb98622d0663ae9ca0e747aa2dda934fec335a2ba7cdb97caf7c950ee370a6e9fef5975938584d91e81742320cc9c554475fe7e2baf08e01ab7c3207303fe2a5a6bc094afea624b0f0c0f4607aa0598db7ec533ea830de50a0f7d9ed1294a38926247b40fb946aa03691d94dc37011deba9f653b02fa8ceedd42bd5e83755bbf65ef10b";

    fn der_of(hex: &str) -> Vec<u8> {
        (0..hex.len()).step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect()
    }

    #[test]
    fn chain_validation_local_openssl_chain() {
        let leaf = parse_certificate(&der_of(LEAF_DER_HEX)).unwrap();
        let inter = parse_certificate(&der_of(INTER_DER_HEX)).unwrap();
        let root = parse_certificate(&der_of(ROOT_DER_HEX)).unwrap();
        assert_eq!(leaf.is_ca, Some(false));
        assert_eq!(inter.is_ca, Some(true));
        assert_eq!(inter.path_len_constraint, Some(0));
        assert_eq!(inter.key_usage_cert_sign, Some(true));
        assert_eq!(root.path_len_constraint, Some(1));
        assert!(root.self_signed && !leaf.self_signed);
        let now = leaf.not_before_unix + 86_400;

        // Complete presented path: no issues, structurally complete,
        // but signatures/trust honestly unverified.
        let (certs, report) = validate_chain_der(
            &[der_of(LEAF_DER_HEX), der_of(INTER_DER_HEX), der_of(ROOT_DER_HEX)], now);
        assert_eq!(certs.len(), 3);
        assert!(report.structurally_complete, "{report:?}");
        assert!(report.issues.is_empty(), "{report:?}");
        assert!(!report.signature_verified && !report.trust_verified);

        // Leaf only: incomplete (issuing CA not presented).
        let (_c, report) = validate_chain_der(&[der_of(LEAF_DER_HEX)], now);
        assert!(!report.structurally_complete);
        assert!(report.issues.iter().any(|i| i.code == "incomplete_chain"), "{report:?}");

        // Leaf + root (intermediate skipped): issuer mismatch.
        let (_c, report) = validate_chain_der(
            &[der_of(LEAF_DER_HEX), der_of(ROOT_DER_HEX)], now);
        assert!(report.issues.iter().any(|i| i.code == "issuer_mismatch"), "{report:?}");

        // Wrong intermediate: same subject name (link matches by name)
        // but CA:FALSE and self-signed by a different key — structural
        // validation must flag not-CA; signature forgery itself stays
        // unproven (signature_verified=false is the honest label).
        let (_c, report) = validate_chain_der(
            &[der_of(LEAF_DER_HEX), der_of(WRONG_DER_HEX)], now);
        assert!(report.issues.iter().any(|i| i.code == "intermediate_not_ca"), "{report:?}");
        assert!(!report.signature_verified);

        // Reversed order: broken links.
        let (_c, report) = validate_chain_der(
            &[der_of(ROOT_DER_HEX), der_of(INTER_DER_HEX), der_of(LEAF_DER_HEX)], now);
        assert!(report.issues.iter().any(|i| i.code == "issuer_mismatch"), "{report:?}");
        assert!(!report.structurally_complete);

        // Duplicate entry + unparseable entry are named, not dropped.
        let (_c, report) = validate_chain_der(
            &[der_of(LEAF_DER_HEX), der_of(INTER_DER_HEX), der_of(INTER_DER_HEX)], now);
        assert!(report.issues.iter().any(|i| i.code == "duplicate_certificate"), "{report:?}");
        let (certs, report) = validate_chain_der(
            &[der_of(LEAF_DER_HEX), vec![0x30, 0x03, 0x02, 0x01, 0x05]], now);
        assert_eq!(certs.len(), 1);
        assert_eq!(report.cert_count, 2);
        assert!(report.issues.iter().any(|i| i.code == "unparseable_certificate"), "{report:?}");

        // Expired intermediate (clock past intermediate expiry, leaf
        // long dead too): per-cert expired issues with indexes.
        let (_c, report) = validate_chain_der(
            &[der_of(LEAF_DER_HEX), der_of(INTER_DER_HEX), der_of(ROOT_DER_HEX)],
            inter.not_after_unix + 86_400);
        let expired: Vec<usize> = report.issues.iter()
            .filter(|i| i.code == "expired").map(|i| i.cert_index).collect();
        assert_eq!(expired, vec![0, 1], "{report:?}");

        // Empty chain.
        let report = validate_chain(&[], now);
        assert_eq!(report.issues[0].code, "empty_chain");
    }

    #[test]
    fn chain_path_len_and_key_usage_enforced() {
        // Hand-built path: leaf -> CA(pathlen 0) -> CA -> root; the
        // pathlen-0 CA has another CA below it only if ordered so.
        let mk = |cn: &str, issuer: &str, is_ca: bool, path_len: Option<u32>,
                  cert_sign: Option<bool>, self_signed: bool| CertificateInfo {
            subject_cn: Some(cn.into()), subject_org: None,
            issuer_cn: Some(issuer.into()), issuer_org: None,
            serial_hex: cn.into(), not_before_unix: 0, not_before_iso: String::new(),
            not_after_unix: 4_000_000_000, not_after_iso: String::new(),
            san_dns: vec![], san_ips: vec![], is_ca: Some(is_ca),
            self_signed, signature_algorithm_oid: "1.2.840.113549.1.1.11".into(),
            public_key_algorithm_oid: String::new(),
            subject_name_hex: format!("name-{cn}"), issuer_name_hex: format!("name-{issuer}"),
            path_len_constraint: path_len, key_usage_cert_sign: cert_sign,
            key_usage_digital_signature: None, key_usage_key_encipherment: None,
            key_bits: None, key_curve_oid: None, ext_key_usage_oids: Vec::new(),
        };
        let leaf = mk("leaf", "ca1", false, None, None, false);
        let ca1 = mk("ca1", "ca2", true, None, Some(true), false);
        let ca2 = mk("ca2", "root", true, Some(0), Some(false), false);
        let root = mk("root", "root", true, None, Some(true), true);
        let report = validate_chain(&[leaf, ca1, ca2, root], 1_000_000);
        let codes: Vec<&str> = report.issues.iter().map(|i| i.code.as_str()).collect();
        assert!(codes.contains(&"path_len_exceeded"), "{report:?}");
        assert!(codes.contains(&"intermediate_no_cert_sign"), "{report:?}");
        assert!(report.structurally_complete, "{report:?}");
    }

    #[test]
    fn der_adversarial_inputs_do_not_panic() {
        // Trailing garbage, truncated, absurd lengths, long OID arcs.
        let mut der = fixture_der();
        der.extend_from_slice(&[0x05, 0x00]);
        assert!(parse_certificate(&der).is_err());
        assert!(parse_certificate(&fixture_der()[..40]).is_err());
        assert!(parse_certificate(&[0x30, 0x84, 0xFF, 0xFF, 0xFF, 0xFF]).is_err());
        assert!(parse_certificate(&[]).is_err());
        assert!(parse_certificate(&[0x30, 0x00]).is_err());
        // OID with many continuation bytes: saturating, no overflow panic.
        let mut oid_bytes = vec![0x2A]; oid_bytes.extend_from_slice(&[0xFF; 40]);
        let oid = oid_to_string(&oid_bytes);
        assert!(oid.starts_with("1.2."));
    }

    #[test]
    fn wave11_key_bits_and_eku_parsed_from_fixtures() {
        let cert = parse_certificate(&fixture_der()).unwrap();
        assert_eq!(cert.key_bits, Some(2048), "RSA fixture modulus");
        assert!(cert.key_curve_oid.is_none());
        // Leaf fixture carries EKU serverAuth.
        let (certs, _report) = validate_chain_der(&[der_of(LEAF_DER_HEX)], 1_800_000_000);
        assert_eq!(certs[0].key_bits, Some(2048));
        assert!(certs[0].ext_key_usage_oids.iter().any(|o| o == "1.3.6.1.5.5.7.3.1"),
            "{:?}", certs[0].ext_key_usage_oids);
    }

    #[test]
    fn wave11_der_every_truncation_and_mutation_no_panic() {
        let der = fixture_der();
        for len in 0..der.len() {
            let _ = parse_certificate(&der[..len]); // error or ok, never panic
        }
        // Deterministic mutations (LCG): flip bytes across the structure.
        let mut state: u64 = 0x5eed_1234;
        for _ in 0..2000 {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            let pos = (state >> 33) as usize % der.len();
            let mut mutated = der.clone();
            mutated[pos] ^= (state >> 16) as u8;
            let _ = parse_certificate(&mutated);
            let _ = validate_chain_der(&[mutated], 1_800_000_000);
        }
    }

}
