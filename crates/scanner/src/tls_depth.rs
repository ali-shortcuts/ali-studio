//! Wave-18 TLS depth: live HTTPS header audit, real DoH/DoT answers,
//! JARM-equivalent 10-probe fingerprint, JA3/JA3S-equivalent strings,
//! ALPN matrix, and HTTPS-RR/SVCB + ECH config parsing.
//!
//! Safety model (unchanged from [`crate::depth`]): every network entry
//! point takes an explicit [`TargetPolicy`] and validates the target
//! *before* any DNS or socket traffic. The default a caller should
//! pass is [`TargetPolicy::LoopbackOnly`]; auditing a named public
//! host is the caller's explicit `NamedHost` choice for that one host.
//! Probes send at most one bounded request/hello per connection, never
//! follow redirects, never send application data on fingerprint
//! probes, and cap every read. ECH is *reported* from DNS; no ECH
//! handshake is attempted (this rustls build has no ECH client), and
//! the JARM-equivalent hash is a documented 10-probe fingerprint, not
//! byte-identical to Salesforce's JARM encoding.

use serde::Serialize;
use std::io::{Read, Write};
use std::net::{IpAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::time::{Duration, Instant};

use crate::depth::{validate_target, TargetPolicy};
use crate::dns::{build_query, decode_name, query_id, skip_name, RecordType};
use crate::export::sha256_hex;
use crate::http::{audit_http_response, HttpAudit, MAX_HTTP_RESPONSE_BYTES};

pub const HTTPS_METHOD: &str = "live HTTPS GET (rustls, webpki roots verified, bounded read, \
redirects recorded not followed, target-policy gated)";
pub const JARM_METHOD: &str = "JARM-equivalent: 10 crafted ClientHellos (version/cipher-order/\
GREASE/ALPN/extension-order matrix), ServerHello cipher+version+ALPN+extensions per probe, \
SHA-256 of the raw fingerprint; not byte-identical to Salesforce JARM encoding";

fn clamp_timeout(timeout: Duration) -> Duration {
    timeout.clamp(Duration::from_millis(100), Duration::from_secs(15))
}

fn validate_host_shape(host: &str) -> Result<(), String> {
    if crate::is_invalid_ip_literal(host) {
        return Err(format!(
            "invalid IP literal {host:?}: dotted numeric address is not a valid IPv4 address"
        ));
    }
    if host.is_empty()
        || host.len() > 253
        || host.chars().any(|c| c.is_control() || c.is_whitespace() || c == '/' || c == '@')
    {
        return Err(format!("invalid host {host:?}"));
    }
    Ok(())
}

fn validate_path(path: &str) -> Result<(), String> {
    if !path.starts_with('/')
        || path.len() > 2048
        || path.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err("path must start with / and contain no spaces or controls".into());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// rustls client plumbing (HTTPS / DoH / DoT share it)
// ---------------------------------------------------------------------------

type TlsStream = rustls::StreamOwned<rustls::ClientConnection, TcpStream>;

fn tls_config(
    alpn: &[&[u8]],
    extra_roots_pem: Option<&str>,
) -> Result<std::sync::Arc<rustls::ClientConfig>, String> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    if let Some(pem) = extra_roots_pem {
        use rustls::pki_types::pem::PemObject;
        let mut added = 0usize;
        for cert in rustls::pki_types::CertificateDer::pem_slice_iter(pem.as_bytes()) {
            let cert = cert.map_err(|e| format!("extra root PEM parse failed: {e}"))?;
            roots.add(cert).map_err(|e| format!("extra root rejected: {e}"))?;
            added += 1;
        }
        if added == 0 {
            return Err("extra roots PEM contained no certificate".into());
        }
    }
    let mut config = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|e| format!("TLS config failed: {e}"))?
    .with_root_certificates(roots)
    .with_no_client_auth();
    config.alpn_protocols = alpn.iter().map(|a| a.to_vec()).collect();
    Ok(std::sync::Arc::new(config))
}

/// Connect + wrap in TLS. Certificate verification is always on
/// (webpki roots plus any caller-supplied extra roots, e.g. a local
/// test CA); there is deliberately no insecure mode.
fn tls_connect(
    host: &str,
    port: u16,
    policy: TargetPolicy,
    timeout: Duration,
    alpn: &[&[u8]],
    extra_roots_pem: Option<&str>,
) -> Result<TlsStream, String> {
    validate_host_shape(host)?;
    validate_target(host, policy)?;
    let timeout = clamp_timeout(timeout);
    let config = tls_config(alpn, extra_roots_pem)?;
    let server_name = rustls::pki_types::ServerName::try_from(host.to_string())
        .map_err(|_| format!("invalid TLS server name {host:?}"))?;
    let addrs: Vec<std::net::SocketAddr> = (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("dns {host}: {e}"))?
        .collect();
    if addrs.is_empty() {
        return Err(format!("dns {host}: no addresses"));
    }
    let deadline = Instant::now() + timeout;
    let mut last_err = String::new();
    for addr in &addrs {
        let left = deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| "connect deadline exceeded".to_string())?;
        match unified_core::net::connect_timeout(addr, left) {
            Ok(tcp) => {
                tcp.set_read_timeout(Some(timeout)).ok();
                tcp.set_write_timeout(Some(timeout)).ok();
                let conn = rustls::ClientConnection::new(config.clone(), server_name.clone())
                    .map_err(|e| format!("TLS setup failed: {e}"))?;
                return Ok(rustls::StreamOwned::new(conn, tcp));
            }
            Err(e) => last_err = format!("connect {addr}: {e}"),
        }
    }
    Err(last_err)
}

fn negotiated(stream: &TlsStream) -> (Option<String>, Option<String>) {
    let version = stream
        .conn
        .protocol_version()
        .map(|v| format!("{v:?}").replace("TLSv1_3", "TLS 1.3").replace("TLSv1_2", "TLS 1.2"));
    let alpn = stream
        .conn
        .alpn_protocol()
        .map(|a| String::from_utf8_lossy(a).into_owned());
    (version, alpn)
}

fn read_bounded(stream: &mut TlsStream, cap: usize) -> Result<Vec<u8>, String> {
    let mut raw = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&buf[..n]);
                if raw.len() > cap {
                    raw.truncate(cap);
                    break;
                }
                // Header audit only needs the final header block.
                // An interim 1xx block (103 Early Hints) ending
                // past 4096 bytes must not stop the read before
                // the final response arrives.
                if crate::checks::final_header_block_complete(&raw) && raw.len() > 4096 {
                    break;
                }
            }
            Err(e) if raw.is_empty() => return Err(format!("read failed: {e}")),
            Err(_) => break,
        }
    }
    Ok(raw)
}

fn dechunk_bytes(payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = payload;
    loop {
        let Some(nl) = rest.windows(2).position(|w| w == b"\r\n") else { break };
        let size_text = String::from_utf8_lossy(&rest[..nl]).into_owned();
        let Ok(size) = usize::from_str_radix(size_text.trim().split(';').next().unwrap_or(""), 16)
        else {
            break;
        };
        if size == 0 {
            break;
        }
        let start = nl + 2;
        let end = (start + size).min(rest.len());
        if start > rest.len() {
            break;
        }
        out.extend_from_slice(&rest[start..end]);
        let next = end + 2;
        if next >= rest.len() {
            break;
        }
        rest = &rest[next..];
    }
    out
}

// ---------------------------------------------------------------------------
// Live HTTPS header audit (mr-scanner `https` plugin gap)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct HttpsAudit {
    pub host: String,
    pub port: u16,
    pub path: String,
    /// Negotiated TLS version, e.g. "TLS 1.3" (None on failure).
    pub tls_version: Option<String>,
    pub alpn: Option<String>,
    /// True only when the handshake completed with a verified chain.
    pub certificate_verified: bool,
    /// Full header/cookie/catalog audit of the live response.
    pub http: HttpAudit,
    pub error: Option<String>,
    pub method: &'static str,
}

/// Raw HTTPS GET for the wave-19 suite HTTP probe: bounded body,
/// verified certificates, redirects NOT followed (caller records the
/// chain). Returns (raw response bytes, TLS version, ALPN).
pub(crate) fn https_get_raw(
    host: &str,
    port: u16,
    path: &str,
    policy: TargetPolicy,
    timeout: Duration,
    cap: usize,
) -> Result<(Vec<u8>, Option<String>, Option<String>), String> {
    validate_path(path)?;
    let mut stream = tls_connect(host, port, policy, timeout, &[b"http/1.1"], None)?;
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: unified-scanner/0.1\r\nAccept: */*\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).map_err(|e| format!("https write: {e}"))?;
    let mut raw = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&buf[..n]);
                if raw.len() >= cap { raw.truncate(cap); break; }
            }
            // A missing close_notify after data is not a failure.
            Err(_) if !raw.is_empty() => break,
            Err(e) => return Err(format!("https read: {e}")),
        }
    }
    let (version, alpn) = negotiated(&stream);
    Ok((raw, version, alpn))
}

/// Live HTTPS `GET {path}` header audit under an explicit target
/// policy. Redirects are recorded, never followed.
pub fn audit_https(
    host: &str,
    port: u16,
    path: &str,
    policy: TargetPolicy,
    timeout: Duration,
) -> HttpsAudit {
    audit_https_with_roots(host, port, path, policy, timeout, None)
}

/// [`audit_https`] with extra trust roots (PEM), e.g. a local test CA
/// or an internal PKI root. Verification stays on.
pub fn audit_https_with_roots(
    host: &str,
    port: u16,
    path: &str,
    policy: TargetPolicy,
    timeout: Duration,
    extra_roots_pem: Option<&str>,
) -> HttpsAudit {
    let started = Instant::now();
    let fail = |error: String| {
        let (latency_ms, latency_us) = crate::latency_pair(started);
        let mut http = audit_http_response(host, port, "", latency_ms);
        http.latency_us = latency_us;
        // Wave 21: a failed verified fetch (e.g. self-signed) is
        // not a grade-F header audit — not graded, no findings.
        http.header_audit = crate::checks::HeaderAudit {
            status: None,
            present: Vec::new(),
            missing: Vec::new(),
            findings: Vec::new(),
            score: 0,
            grade: '-',
        };
        http.error = Some(error.clone());
        http.method = HTTPS_METHOD;
        HttpsAudit {
            host: host.to_string(),
            port,
            path: path.to_string(),
            tls_version: None,
            alpn: None,
            certificate_verified: false,
            http,
            error: Some(error),
            method: HTTPS_METHOD,
        }
    };
    if let Err(e) = validate_path(path) {
        return fail(e);
    }
    let mut stream = match tls_connect(host, port, policy, timeout, &[b"http/1.1"], extra_roots_pem)
    {
        Ok(s) => s,
        Err(e) => return fail(e),
    };
    let host_header = if port == 443 {
        host.to_string()
    } else if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {host_header}\r\nUser-Agent: unified-scanner\r\n\
         Accept: */*\r\nConnection: close\r\n\r\n"
    );
    if let Err(e) = stream.write_all(request.as_bytes()) {
        return fail(format!("write failed: {e}"));
    }
    let raw = match read_bounded(&mut stream, MAX_HTTP_RESPONSE_BYTES) {
        Ok(r) if !r.is_empty() => r,
        Ok(_) => return fail("empty HTTPS response".into()),
        Err(e) => return fail(e),
    };
    let (tls_version, alpn) = negotiated(&stream);
    let text = String::from_utf8_lossy(&raw).into_owned();
    let (latency_ms, latency_us) = crate::latency_pair(started);
    let mut http = audit_http_response(host, port, &text, latency_ms);
    http.latency_us = latency_us;
    http.method = HTTPS_METHOD;
    if http.status.is_none() && http.error.is_none() {
        http.error = Some("response was not parseable HTTP".into());
    }
    HttpsAudit {
        host: host.to_string(),
        port,
        path: path.to_string(),
        tls_version,
        alpn,
        certificate_verified: true,
        error: http.error.clone(),
        http,
        method: HTTPS_METHOD,
    }
}

// ---------------------------------------------------------------------------
// Real DoH / DoT answers (mr-scanner `dnstransport` partial)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct DnsTransportAnswer {
    /// "doh" or "dot".
    pub protocol: String,
    pub resolver_host: String,
    pub query_host: String,
    pub record_type: String,
    /// True only when a well-formed DNS answer was parsed over the
    /// encrypted transport (not mere TCP reachability).
    pub protocol_verified: bool,
    pub addresses: Vec<String>,
    pub error: Option<String>,
}

/// DNS-over-HTTPS (RFC 8484 wire format) to an explicitly named
/// resolver host. Policy-gated like every other probe: a public
/// resolver needs `NamedHost`.
#[allow(clippy::too_many_arguments)]
pub fn doh_query(
    query_host: &str,
    record: RecordType,
    resolver_host: &str,
    resolver_port: u16,
    path: &str,
    policy: TargetPolicy,
    timeout: Duration,
    extra_roots_pem: Option<&str>,
) -> DnsTransportAnswer {
    let mut out = DnsTransportAnswer {
        protocol: "doh".into(),
        resolver_host: resolver_host.to_string(),
        query_host: query_host.to_string(),
        record_type: record.label().into(),
        protocol_verified: false,
        addresses: Vec::new(),
        error: None,
    };
    let run = |out: &mut DnsTransportAnswer| -> Result<(), String> {
        validate_path(path)?;
        let id = query_id();
        let packet = build_query(query_host, record, id)?;
        let mut stream = tls_connect(
            resolver_host,
            resolver_port,
            policy,
            timeout,
            &[b"http/1.1"],
            extra_roots_pem,
        )?;
        let head = format!(
            "POST {path} HTTP/1.1\r\nHost: {resolver_host}\r\n\
             Content-Type: application/dns-message\r\nAccept: application/dns-message\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n",
            packet.len()
        );
        stream.write_all(head.as_bytes()).map_err(|e| format!("write failed: {e}"))?;
        stream.write_all(&packet).map_err(|e| format!("write failed: {e}"))?;
        let raw = read_bounded(&mut stream, 65_536)?;
        // Interim 1xx blocks (except 101) precede the final DoH
        // response; an interim-only reply is an error, not a 103
        // status with the final response parsed as its body.
        let (raw, interim_only) = crate::checks::skip_interim_blocks(&raw);
        if let Some(code) = interim_only {
            return Err(format!(
                "DoH resolver sent only interim HTTP {code}; no final response"
            ));
        }
        let split = raw
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .ok_or("DoH response had no header terminator")?;
        let head_text = String::from_utf8_lossy(&raw[..split]).to_ascii_lowercase();
        let status: u16 = head_text
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|c| c.parse().ok())
            .unwrap_or(0);
        if status != 200 {
            return Err(format!("DoH resolver answered HTTP {status}"));
        }
        let body = &raw[split + 4..];
        let body = if head_text.contains("transfer-encoding: chunked") {
            dechunk_bytes(body)
        } else {
            body.to_vec()
        };
        let (addresses, _truncated) = crate::dns::parse_answers(&body, id, record)?;
        out.addresses = addresses;
        out.protocol_verified = true;
        Ok(())
    };
    if let Err(e) = run(&mut out) {
        out.error = Some(e);
    }
    out
}

/// DNS-over-TLS (RFC 7858, ALPN `dot`, length-prefixed wire format)
/// to an explicitly named resolver host.
#[allow(clippy::too_many_arguments)]
pub fn dot_query(
    query_host: &str,
    record: RecordType,
    resolver_host: &str,
    resolver_port: u16,
    policy: TargetPolicy,
    timeout: Duration,
    extra_roots_pem: Option<&str>,
) -> DnsTransportAnswer {
    let mut out = DnsTransportAnswer {
        protocol: "dot".into(),
        resolver_host: resolver_host.to_string(),
        query_host: query_host.to_string(),
        record_type: record.label().into(),
        protocol_verified: false,
        addresses: Vec::new(),
        error: None,
    };
    let run = |out: &mut DnsTransportAnswer| -> Result<(), String> {
        let id = query_id();
        let packet = build_query(query_host, record, id)?;
        let mut stream = tls_connect(
            resolver_host,
            resolver_port,
            policy,
            timeout,
            &[b"dot"],
            extra_roots_pem,
        )?;
        stream
            .write_all(&(packet.len() as u16).to_be_bytes())
            .map_err(|e| format!("write failed: {e}"))?;
        stream.write_all(&packet).map_err(|e| format!("write failed: {e}"))?;
        let mut len_buf = [0u8; 2];
        stream.read_exact(&mut len_buf).map_err(|e| format!("read failed: {e}"))?;
        let len = u16::from_be_bytes(len_buf) as usize;
        if len == 0 || len > 65_535 {
            return Err(format!("DoT answer length {len} implausible"));
        }
        let mut body = vec![0u8; len];
        stream.read_exact(&mut body).map_err(|e| format!("read failed: {e}"))?;
        let (addresses, _truncated) = crate::dns::parse_answers(&body, id, record)?;
        out.addresses = addresses;
        out.protocol_verified = true;
        Ok(())
    };
    if let Err(e) = run(&mut out) {
        out.error = Some(e);
    }
    out
}

// ---------------------------------------------------------------------------
// HTTPS-RR / SVCB + ECH (mr-scanner `plugin.host.ech` missing)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize)]
pub struct EchConfigInfo {
    pub config_id: u8,
    pub kem_id: u16,
    pub public_key_len: usize,
    pub cipher_suites: Vec<String>,
    pub maximum_name_length: u8,
    pub public_name: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SvcbRecord {
    pub priority: u16,
    /// 0 = AliasMode, >0 = ServiceMode.
    pub target_name: String,
    pub mandatory: Vec<u16>,
    pub alpn: Vec<String>,
    pub no_default_alpn: bool,
    pub port: Option<u16>,
    pub ipv4_hints: Vec<String>,
    pub ipv6_hints: Vec<String>,
    pub doh_path: Option<String>,
    /// Parsed ECHConfigList entries from the `ech` SvcParam (key 5).
    pub ech_configs: Vec<EchConfigInfo>,
    pub ech_present: bool,
    pub unknown_param_keys: Vec<u16>,
}

#[derive(Debug, Clone, Serialize)]
pub struct EchReport {
    pub host: String,
    pub resolver: String,
    pub records: Vec<SvcbRecord>,
    pub ech_present: bool,
    pub error: Option<String>,
    /// Honest scope note, always present.
    pub note: &'static str,
}

pub const ECH_NOTE: &str = "ECH is reported from the HTTPS DNS record only; \
no ECH handshake is attempted by this client";

/// Parse an ECHConfigList (RFC 9460 `ech` value / draft-ietf-tls-esni):
/// sequence of `version(2) length(2) contents`. Only version 0xFE0D
/// entries are decoded; others are skipped by length.
pub fn parse_ech_config_list(data: &[u8]) -> Result<Vec<EchConfigInfo>, String> {
    // The SvcParam value is the ECHConfigList: a 2-byte total length
    // followed by configs. Tolerate a bare config sequence too.
    let mut body = data;
    if data.len() >= 2 {
        let total = u16::from_be_bytes([data[0], data[1]]) as usize;
        if total + 2 == data.len() {
            body = &data[2..];
        }
    }
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + 4 <= body.len() {
        let version = u16::from_be_bytes([body[pos], body[pos + 1]]);
        let len = u16::from_be_bytes([body[pos + 2], body[pos + 3]]) as usize;
        pos += 4;
        if pos + len > body.len() {
            return Err("ech: config overruns list".into());
        }
        let contents = &body[pos..pos + len];
        pos += len;
        if version != 0xFE0D {
            continue;
        }
        // contents: config_id(1) kem_id(2) public_key<2..> suites<2..>
        //           maximum_name_length(1) public_name<1..> extensions<2..>
        let mut at = 0usize;
        let need = |at: usize, n: usize| -> Result<(), String> {
            if at + n > contents.len() {
                Err("ech: truncated config contents".into())
            } else {
                Ok(())
            }
        };
        need(at, 3)?;
        let config_id = contents[at];
        let kem_id = u16::from_be_bytes([contents[at + 1], contents[at + 2]]);
        at += 3;
        need(at, 2)?;
        let pk_len = u16::from_be_bytes([contents[at], contents[at + 1]]) as usize;
        at += 2;
        need(at, pk_len)?;
        at += pk_len;
        need(at, 2)?;
        let suites_len = u16::from_be_bytes([contents[at], contents[at + 1]]) as usize;
        at += 2;
        need(at, suites_len)?;
        let mut cipher_suites = Vec::new();
        let mut s = at;
        while s + 4 <= at + suites_len {
            let kdf = u16::from_be_bytes([contents[s], contents[s + 1]]);
            let aead = u16::from_be_bytes([contents[s + 2], contents[s + 3]]);
            cipher_suites.push(format!("kdf=0x{kdf:04x},aead=0x{aead:04x}"));
            s += 4;
        }
        at += suites_len;
        need(at, 1)?;
        let maximum_name_length = contents[at];
        at += 1;
        need(at, 1)?;
        let name_len = contents[at] as usize;
        at += 1;
        need(at, name_len)?;
        let public_name = String::from_utf8_lossy(&contents[at..at + name_len]).into_owned();
        out.push(EchConfigInfo {
            config_id,
            kem_id,
            public_key_len: pk_len,
            cipher_suites,
            maximum_name_length,
            public_name,
        });
    }
    Ok(out)
}

fn parse_svcb_rdata(packet: &[u8], rdata: usize, rdlen: usize) -> Result<SvcbRecord, String> {
    let end = rdata + rdlen;
    if rdlen < 3 || end > packet.len() {
        return Err("svcb: truncated rdata".into());
    }
    let priority = u16::from_be_bytes([packet[rdata], packet[rdata + 1]]);
    let target_name = decode_name(packet, rdata + 2)?;
    let mut pos = skip_name(packet, rdata + 2)?;
    // RFC 9460: TargetName in RDATA is never compressed; skip_name
    // still handles a pointer if a broken server sends one.
    let mut record = SvcbRecord {
        priority,
        target_name,
        ..Default::default()
    };
    while pos + 4 <= end {
        let key = u16::from_be_bytes([packet[pos], packet[pos + 1]]);
        let len = u16::from_be_bytes([packet[pos + 2], packet[pos + 3]]) as usize;
        pos += 4;
        if pos + len > end {
            return Err("svcb: param overruns rdata".into());
        }
        let value = &packet[pos..pos + len];
        match key {
            0 => {
                record.mandatory =
                    value.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect()
            }
            1 => {
                let mut at = 0usize;
                while at < value.len() {
                    let n = value[at] as usize;
                    at += 1;
                    if at + n > value.len() {
                        return Err("svcb: truncated alpn id".into());
                    }
                    record.alpn.push(String::from_utf8_lossy(&value[at..at + n]).into_owned());
                    at += n;
                }
            }
            2 => record.no_default_alpn = true,
            3 if len == 2 => record.port = Some(u16::from_be_bytes([value[0], value[1]])),
            4 => {
                record.ipv4_hints = value
                    .chunks_exact(4)
                    .map(|c| format!("{}.{}.{}.{}", c[0], c[1], c[2], c[3]))
                    .collect()
            }
            5 => {
                record.ech_present = true;
                record.ech_configs = parse_ech_config_list(value)?;
            }
            6 => {
                record.ipv6_hints = value
                    .chunks_exact(16)
                    .map(|c| {
                        let mut octets = [0u8; 16];
                        octets.copy_from_slice(c);
                        std::net::Ipv6Addr::from(octets).to_string()
                    })
                    .collect()
            }
            7 => record.doh_path = Some(String::from_utf8_lossy(value).into_owned()),
            other => record.unknown_param_keys.push(other),
        }
        pos += len;
    }
    Ok(record)
}

/// Parse HTTPS/SVCB answers from a DNS response packet.
pub fn parse_svcb_records(
    data: &[u8],
    expected_id: u16,
) -> Result<Vec<SvcbRecord>, String> {
    if data.len() < 12 {
        return Err("dns: response shorter than header".into());
    }
    let u16_at = |i: usize| u16::from_be_bytes([data[i], data[i + 1]]);
    if u16_at(0) != expected_id {
        return Err("dns: transaction id mismatch".into());
    }
    let flags = u16_at(2);
    if flags & 0x8000 == 0 {
        return Err("dns: packet is a query, not a response".into());
    }
    let rcode = flags & 0x000F;
    if rcode != 0 {
        return Err(format!("dns: rcode {rcode}"));
    }
    let qd = u16_at(4) as usize;
    let an = u16_at(6) as usize;
    let mut pos = 12usize;
    for _ in 0..qd {
        pos = skip_name(data, pos)? + 4;
        if pos > data.len() {
            return Err("dns: truncated question".into());
        }
    }
    let mut records = Vec::new();
    for _ in 0..an {
        pos = skip_name(data, pos)?;
        if pos + 10 > data.len() {
            return Err("dns: truncated answer header".into());
        }
        let rtype = u16_at(pos);
        let rdlen = u16_at(pos + 8) as usize;
        let rdata = pos + 10;
        if rdata + rdlen > data.len() {
            return Err("dns: truncated rdata".into());
        }
        if rtype == 65 || rtype == 64 {
            records.push(parse_svcb_rdata(data, rdata, rdlen)?);
        }
        pos = rdata + rdlen;
    }
    Ok(records)
}

/// Query the HTTPS record for `host` from one explicit resolver IP
/// literal (`ip` or `ip:port`) and report SVCB/ECH facts. Under
/// `LoopbackOnly`/`PrivateNetwork` the *resolver* must be in scope
/// (the queried name is just data in the packet).
pub fn query_ech(
    host: &str,
    resolver: &str,
    policy: TargetPolicy,
    timeout: Duration,
) -> EchReport {
    let fail = |error: String| EchReport {
        host: host.to_string(),
        resolver: resolver.to_string(),
        records: Vec::new(),
        ech_present: false,
        error: Some(error),
        note: ECH_NOTE,
    };
    let target: std::net::SocketAddr = if let Ok(addr) = resolver.parse() {
        addr
    } else {
        match resolver.parse::<IpAddr>() {
            Ok(ip) => (ip, 53).into(),
            Err(_) => return fail(format!("resolver {resolver:?} is not an IP literal")),
        }
    };
    if let Err(e) = validate_target(&target.ip().to_string(), policy) {
        return fail(e);
    }
    let id = query_id();
    let packet = match build_query(host, RecordType::Https, id) {
        Ok(p) => p,
        Err(e) => return fail(e),
    };
    let bind: std::net::SocketAddr =
        if target.is_ipv6() { "[::]:0".parse().unwrap() } else { "0.0.0.0:0".parse().unwrap() };
    let socket = match UdpSocket::bind(bind) {
        Ok(s) => s,
        Err(e) => return fail(format!("bind: {e}")),
    };
    if socket
        .set_read_timeout(Some(clamp_timeout(timeout).min(Duration::from_secs(10))))
        .is_err()
    {
        return fail("timeout setup failed".into());
    }
    if let Err(e) = socket.connect(target) {
        return fail(format!("connect {target}: {e}"));
    }
    if let Err(e) = socket.send(&packet) {
        return fail(format!("send {target}: {e}"));
    }
    let mut buf = [0u8; 4096];
    match socket.recv(&mut buf) {
        Ok(n) => match parse_svcb_records(&buf[..n], id) {
            Ok(records) => {
                let ech_present = records.iter().any(|r| r.ech_present);
                EchReport {
                    host: host.to_string(),
                    resolver: resolver.to_string(),
                    records,
                    ech_present,
                    error: None,
                    note: ECH_NOTE,
                }
            }
            Err(e) => fail(e),
        },
        Err(e) => fail(format!("recv {target}: {e}")),
    }
}

// ---------------------------------------------------------------------------
// Crafted ClientHellos: JARM-equivalent, JA3/JA3S, ALPN matrix
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct HelloSpec {
    pub label: &'static str,
    /// supported_versions values offered (empty = no extension).
    pub versions: &'static [u16],
    pub ciphers: &'static [u16],
    pub alpn: &'static [&'static str],
    pub grease: bool,
    pub reverse_extensions: bool,
}

const CIPHERS_ALL: &[u16] = &[
    0x1301, 0x1302, 0x1303, 0xC02F, 0xC030, 0xCCA9, 0xCCA8, 0xC02B, 0xC02C, 0x009C, 0x009D,
    0xC013, 0xC014, 0x002F, 0x0035,
];
const CIPHERS_REVERSED: &[u16] = &[
    0x0035, 0x002F, 0xC014, 0xC013, 0x009D, 0x009C, 0xC02C, 0xC02B, 0xCCA8, 0xCCA9, 0xC030,
    0xC02F, 0x1303, 0x1302, 0x1301,
];
const CIPHERS_TLS13: &[u16] = &[0x1301, 0x1302, 0x1303];
const CIPHERS_TLS12: &[u16] = &[0xC02F, 0xC030, 0xCCA9, 0xCCA8, 0xC02B, 0xC02C, 0x009C];

/// The 10-probe matrix (JARM-equivalent): version ceiling, cipher
/// order/subset, GREASE, ALPN rarity and extension order vary one
/// axis at a time so a server's choices fingerprint its stack.
pub fn jarm_probe_specs() -> Vec<HelloSpec> {
    vec![
        HelloSpec { label: "tls13+12 forward", versions: &[0x0304, 0x0303], ciphers: CIPHERS_ALL, alpn: &["h2", "http/1.1"], grease: false, reverse_extensions: false },
        HelloSpec { label: "tls13+12 reversed ciphers", versions: &[0x0304, 0x0303], ciphers: CIPHERS_REVERSED, alpn: &["h2", "http/1.1"], grease: false, reverse_extensions: false },
        HelloSpec { label: "tls12 only", versions: &[0x0303], ciphers: CIPHERS_TLS12, alpn: &["http/1.1"], grease: false, reverse_extensions: false },
        HelloSpec { label: "tls13 only", versions: &[0x0304], ciphers: CIPHERS_TLS13, alpn: &["h2"], grease: false, reverse_extensions: false },
        HelloSpec { label: "tls11 ceiling", versions: &[0x0302], ciphers: &[0x002F, 0x0035, 0xC013, 0xC014], alpn: &[], grease: false, reverse_extensions: false },
        HelloSpec { label: "grease", versions: &[0x0304, 0x0303], ciphers: CIPHERS_ALL, alpn: &["h2", "http/1.1"], grease: true, reverse_extensions: false },
        HelloSpec { label: "rare alpn", versions: &[0x0304, 0x0303], ciphers: CIPHERS_ALL, alpn: &["spdy/3.1", "http/1.1"], grease: false, reverse_extensions: false },
        HelloSpec { label: "no alpn", versions: &[0x0304, 0x0303], ciphers: CIPHERS_ALL, alpn: &[], grease: false, reverse_extensions: false },
        HelloSpec { label: "reversed extensions", versions: &[0x0304, 0x0303], ciphers: CIPHERS_ALL, alpn: &["h2", "http/1.1"], grease: false, reverse_extensions: true },
        HelloSpec { label: "tls12 reversed no-alpn", versions: &[0x0303], ciphers: CIPHERS_REVERSED, alpn: &[], grease: true, reverse_extensions: true },
    ]
}

fn push_ext(out: &mut Vec<u8>, ext_type: u16, body: &[u8]) {
    out.extend_from_slice(&ext_type.to_be_bytes());
    out.extend_from_slice(&(body.len() as u16).to_be_bytes());
    out.extend_from_slice(body);
}

/// Build one crafted ClientHello record from a spec. Random/key-share
/// bytes are filler: fingerprint probes never complete a handshake
/// and never send application data.
pub fn build_hello(sni: Option<&str>, spec: &HelloSpec) -> Vec<u8> {
    build_hello_alpn(sni, spec, spec.alpn)
}

fn build_hello_alpn(sni: Option<&str>, spec: &HelloSpec, alpn_offer: &[&str]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&[0x03, 0x03]);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mut seed = nanos ^ ((std::process::id() as u64) << 32) ^ 0xA076_1D64_78BD_642F;
    for _ in 0..32 {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        body.push((seed >> 32) as u8);
    }
    body.push(0); // session id
    let mut ciphers: Vec<u16> = Vec::new();
    if spec.grease {
        ciphers.push(0x0A0A);
    }
    ciphers.extend_from_slice(spec.ciphers);
    body.extend_from_slice(&((ciphers.len() * 2) as u16).to_be_bytes());
    for cipher in &ciphers {
        body.extend_from_slice(&cipher.to_be_bytes());
    }
    body.extend_from_slice(&[1, 0]); // null compression

    let mut exts: Vec<(u16, Vec<u8>)> = Vec::new();
    if spec.grease {
        exts.push((0x1A1A, Vec::new()));
    }
    if let Some(name) = sni {
        let mut sni_body = Vec::new();
        sni_body.extend_from_slice(&((1 + 2 + name.len()) as u16).to_be_bytes());
        sni_body.push(0);
        sni_body.extend_from_slice(&(name.len() as u16).to_be_bytes());
        sni_body.extend_from_slice(name.as_bytes());
        exts.push((0x0000, sni_body));
    }
    exts.push((0x000A, vec![0, 6, 0, 0x1D, 0, 0x17, 0, 0x18])); // supported_groups
    exts.push((0x000B, vec![1, 0])); // ec_point_formats
    exts.push((
        0x000D,
        vec![0, 12, 0x04, 0x03, 0x08, 0x04, 0x04, 0x01, 0x05, 0x03, 0x08, 0x05, 0x05, 0x01],
    ));
    if !alpn_offer.is_empty() {
        let mut alpn_body = Vec::new();
        let list_len: usize = alpn_offer.iter().map(|a| 1 + a.len()).sum();
        alpn_body.extend_from_slice(&(list_len as u16).to_be_bytes());
        for proto in alpn_offer {
            alpn_body.push(proto.len() as u8);
            alpn_body.extend_from_slice(proto.as_bytes());
        }
        exts.push((0x0010, alpn_body));
    }
    if !spec.versions.is_empty() {
        let mut versions_body = vec![(spec.versions.len() * 2) as u8];
        if spec.grease {
            versions_body[0] += 2;
            versions_body.extend_from_slice(&0x2A2Au16.to_be_bytes());
        }
        for version in spec.versions {
            versions_body.extend_from_slice(&version.to_be_bytes());
        }
        exts.push((0x002B, versions_body));
        if spec.versions.contains(&0x0304) {
            let mut share = vec![0u8, 36, 0, 0x1D, 0, 32];
            let mut s = seed;
            for _ in 0..32 {
                s ^= s << 13;
                s ^= s >> 7;
                s ^= s << 17;
                share.push((s >> 24) as u8);
            }
            exts.push((0x0033, share));
        }
    }
    if spec.reverse_extensions {
        exts.reverse();
    }
    let mut ext_bytes = Vec::new();
    for (ext_type, ext_body) in &exts {
        push_ext(&mut ext_bytes, *ext_type, ext_body);
    }
    body.extend_from_slice(&(ext_bytes.len() as u16).to_be_bytes());
    body.extend_from_slice(&ext_bytes);

    let mut handshake = vec![0x01];
    let len = body.len();
    handshake.extend_from_slice(&[(len >> 16) as u8, (len >> 8) as u8, len as u8]);
    handshake.extend_from_slice(&body);
    let mut record = vec![0x16, 0x03, 0x01];
    record.extend_from_slice(&(handshake.len() as u16).to_be_bytes());
    record.extend_from_slice(&handshake);
    record
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ServerHelloInfo {
    pub cipher: Option<u16>,
    pub version: Option<u16>,
    pub alpn: Option<String>,
    pub extensions: Vec<u16>,
    pub alert: Option<String>,
    pub hello_retry_request: bool,
}

const HELLO_RETRY_RANDOM: [u8; 32] = [
    0xCF, 0x21, 0xAD, 0x74, 0xE5, 0x9A, 0x61, 0x11, 0xBE, 0x1D, 0x8C, 0x02, 0x1E, 0x65, 0xB8, 0x91,
    0xC2, 0xA2, 0x11, 0x16, 0x7A, 0xBB, 0x8C, 0x5E, 0x07, 0x9E, 0x09, 0xE2, 0xC8, 0xA8, 0x33, 0x9C,
];

/// Parse the first TLS record of a server flight (ServerHello or
/// alert). Pure; fixture-testable.
pub fn parse_server_hello_record(record: &[u8]) -> Result<ServerHelloInfo, String> {
    if record.len() < 5 {
        return Err("tls: short record".into());
    }
    let len = u16::from_be_bytes([record[3], record[4]]) as usize;
    let payload = &record[5..(5 + len).min(record.len())];
    let mut info = ServerHelloInfo::default();
    match record[0] {
        0x15 => {
            info.alert = Some(if payload.len() >= 2 {
                format!("alert level {} description {}", payload[0], payload[1])
            } else {
                "alert (malformed)".into()
            });
            Ok(info)
        }
        0x16 => {
            if payload.len() < 4 || payload[0] != 0x02 {
                return Err("tls: first handshake message is not ServerHello".into());
            }
            let msg_len = ((payload[1] as usize) << 16)
                | ((payload[2] as usize) << 8)
                | payload[3] as usize;
            let body = &payload[4..(4 + msg_len).min(payload.len())];
            if body.len() < 38 {
                return Err("tls: short ServerHello".into());
            }
            info.version = Some(u16::from_be_bytes([body[0], body[1]]));
            info.hello_retry_request = body[2..34] == HELLO_RETRY_RANDOM;
            let session_len = body[34] as usize;
            let cipher_at = 35 + session_len;
            if cipher_at + 3 > body.len() {
                return Err("tls: short ServerHello cipher".into());
            }
            info.cipher = Some(u16::from_be_bytes([body[cipher_at], body[cipher_at + 1]]));
            let ext_at = cipher_at + 3;
            if ext_at + 2 <= body.len() {
                let ext_len = u16::from_be_bytes([body[ext_at], body[ext_at + 1]]) as usize;
                let mut pos = ext_at + 2;
                let end = (pos + ext_len).min(body.len());
                while pos + 4 <= end {
                    let ext_type = u16::from_be_bytes([body[pos], body[pos + 1]]);
                    let ext_body_len =
                        u16::from_be_bytes([body[pos + 2], body[pos + 3]]) as usize;
                    let value = &body[pos + 4..(pos + 4 + ext_body_len).min(end)];
                    info.extensions.push(ext_type);
                    match ext_type {
                        0x002B if value.len() >= 2 => {
                            info.version = Some(u16::from_be_bytes([value[0], value[1]]));
                        }
                        0x0010 if value.len() >= 3 => {
                            let name_len = value[2] as usize;
                            if 3 + name_len <= value.len() {
                                info.alpn = Some(
                                    String::from_utf8_lossy(&value[3..3 + name_len]).into_owned(),
                                );
                            }
                        }
                        _ => {}
                    }
                    pos += 4 + ext_body_len;
                }
            }
            Ok(info)
        }
        other => Err(format!("tls: unexpected record type {other:#04x}")),
    }
}

/// JA3-equivalent string for one of *our own* ClientHellos
/// (`version,ciphers,extensions,groups,point-formats`, GREASE
/// removed, decimal, `-`-joined — the JA3 field layout; the hash is
/// SHA-256 here, not JA3's MD5).
pub fn ja3_string(hello_record: &[u8]) -> Result<String, String> {
    if hello_record.len() < 5 || hello_record[0] != 0x16 {
        return Err("tls: not a handshake record".into());
    }
    let payload = &hello_record[5..];
    if payload.len() < 4 || payload[0] != 0x01 {
        return Err("tls: not a ClientHello".into());
    }
    let body = &payload[4..];
    if body.len() < 35 {
        return Err("tls: short ClientHello".into());
    }
    let version = u16::from_be_bytes([body[0], body[1]]);
    let session_len = body[34] as usize;
    let mut pos = 35 + session_len;
    if pos + 2 > body.len() {
        return Err("tls: short ClientHello ciphers".into());
    }
    let cipher_len = u16::from_be_bytes([body[pos], body[pos + 1]]) as usize;
    pos += 2;
    let is_grease = |v: u16| v & 0x0F0F == 0x0A0A && (v >> 8) == (v & 0xFF);
    let ciphers: Vec<String> = body[pos..(pos + cipher_len).min(body.len())]
        .chunks_exact(2)
        .map(|c| u16::from_be_bytes([c[0], c[1]]))
        .filter(|v| !is_grease(*v))
        .map(|v| v.to_string())
        .collect();
    pos += cipher_len;
    if pos >= body.len() {
        return Err("tls: short ClientHello compression".into());
    }
    let compression_len = body[pos] as usize;
    pos += 1 + compression_len;
    let mut extensions = Vec::new();
    let mut groups = Vec::new();
    let mut formats = Vec::new();
    if pos + 2 <= body.len() {
        let ext_len = u16::from_be_bytes([body[pos], body[pos + 1]]) as usize;
        pos += 2;
        let end = (pos + ext_len).min(body.len());
        while pos + 4 <= end {
            let ext_type = u16::from_be_bytes([body[pos], body[pos + 1]]);
            let ext_body_len = u16::from_be_bytes([body[pos + 2], body[pos + 3]]) as usize;
            let value = &body[pos + 4..(pos + 4 + ext_body_len).min(end)];
            if !is_grease(ext_type) {
                extensions.push(ext_type.to_string());
            }
            match ext_type {
                0x000A if value.len() >= 2 => {
                    groups = value[2..]
                        .chunks_exact(2)
                        .map(|c| u16::from_be_bytes([c[0], c[1]]))
                        .filter(|v| !is_grease(*v))
                        .map(|v| v.to_string())
                        .collect();
                }
                0x000B if !value.is_empty() => {
                    formats = value[1..].iter().map(|v| v.to_string()).collect();
                }
                _ => {}
            }
            pos += 4 + ext_body_len;
        }
    }
    Ok(format!(
        "{version},{},{},{},{}",
        ciphers.join("-"),
        extensions.join("-"),
        groups.join("-"),
        formats.join("-")
    ))
}

/// JA3S-equivalent string from a parsed ServerHello.
pub fn ja3s_string(info: &ServerHelloInfo) -> String {
    format!(
        "{},{},{}",
        info.version.map(|v| v.to_string()).unwrap_or_default(),
        info.cipher.map(|v| v.to_string()).unwrap_or_default(),
        info.extensions.iter().map(|v| v.to_string()).collect::<Vec<_>>().join("-")
    )
}

fn probe_hello(
    host: &str,
    port: u16,
    hello: &[u8],
    timeout: Duration,
) -> Result<ServerHelloInfo, String> {
    let timeout = clamp_timeout(timeout);
    let addrs: Vec<std::net::SocketAddr> = (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("dns {host}: {e}"))?
        .collect();
    if addrs.is_empty() {
        return Err(format!("dns {host}: no addresses"));
    }
    let mut stream = None;
    let mut last_err = String::new();
    for addr in &addrs {
        match unified_core::net::connect_timeout(addr, timeout) {
            Ok(s) => {
                stream = Some(s);
                break;
            }
            Err(e) => last_err = format!("connect {addr}: {e}"),
        }
    }
    let mut stream = stream.ok_or(last_err)?;
    stream.set_read_timeout(Some(timeout)).ok();
    stream.set_write_timeout(Some(timeout)).ok();
    stream.write_all(hello).map_err(|e| format!("send ClientHello: {e}"))?;
    let mut header = [0u8; 5];
    stream
        .read_exact(&mut header)
        .map_err(|e| format!("no ServerHello response ({e})"))?;
    let len = u16::from_be_bytes([header[3], header[4]]) as usize;
    if len > 18_432 {
        return Err(format!("tls: record length {len} implausible"));
    }
    let mut record = header.to_vec();
    let mut payload = vec![0u8; len];
    stream
        .read_exact(&mut payload)
        .map_err(|e| format!("truncated ServerHello record ({e})"))?;
    record.extend_from_slice(&payload);
    parse_server_hello_record(&record)
}

fn sni_for(host: &str) -> Option<&str> {
    if host.parse::<IpAddr>().is_ok() {
        None
    } else {
        Some(host)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct JarmProbe {
    pub index: usize,
    pub label: String,
    /// `cipher|version|alpn|ext-ext-…`, or `alert:…` / `error:…`.
    pub raw: String,
    pub cipher: Option<u16>,
    pub version: Option<u16>,
    pub alpn: Option<String>,
    pub extensions: Vec<u16>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct JarmReport {
    pub host: String,
    pub port: u16,
    pub probes: Vec<JarmProbe>,
    /// Ten raw probe strings joined with `,`.
    pub raw_fingerprint: String,
    /// SHA-256 of `raw_fingerprint` (documented equivalent encoding).
    pub sha256: String,
    /// JA3-equivalent of our first probe hello + its SHA-256.
    pub ja3_self: String,
    pub ja3_self_sha256: String,
    pub method: &'static str,
}

/// Ten-probe JARM-equivalent fingerprint of one explicitly named
/// host, policy-gated before any traffic. Sequential, bounded,
/// handshake never completed, no application data.
pub fn jarm_equivalent(
    host: &str,
    port: u16,
    policy: TargetPolicy,
    timeout_per_probe: Duration,
) -> Result<JarmReport, String> {
    validate_host_shape(host)?;
    validate_target(host, policy)?;
    let specs = jarm_probe_specs();
    let mut probes = Vec::new();
    let mut ja3_self = String::new();
    for (index, spec) in specs.iter().enumerate() {
        let hello = build_hello(sni_for(host), spec);
        if index == 0 {
            ja3_self = ja3_string(&hello).unwrap_or_default();
        }
        let probe = match probe_hello(host, port, &hello, timeout_per_probe) {
            Ok(info) => {
                let raw = if let Some(alert) = &info.alert {
                    format!("alert:{alert}")
                } else {
                    format!(
                        "{}|{}|{}|{}",
                        info.cipher.map(|c| format!("{c:04x}")).unwrap_or_else(|| "----".into()),
                        info.version.map(|v| format!("{v:04x}")).unwrap_or_else(|| "----".into()),
                        info.alpn.clone().unwrap_or_else(|| "-".into()),
                        info.extensions
                            .iter()
                            .map(|e| format!("{e:04x}"))
                            .collect::<Vec<_>>()
                            .join("-")
                    )
                };
                JarmProbe {
                    index,
                    label: spec.label.to_string(),
                    raw,
                    cipher: info.cipher,
                    version: info.version,
                    alpn: info.alpn,
                    extensions: info.extensions,
                    error: info.alert,
                }
            }
            Err(e) => JarmProbe {
                index,
                label: spec.label.to_string(),
                raw: format!("error:{e}"),
                cipher: None,
                version: None,
                alpn: None,
                extensions: Vec::new(),
                error: Some(e),
            },
        };
        probes.push(probe);
    }
    let raw_fingerprint = probes.iter().map(|p| p.raw.clone()).collect::<Vec<_>>().join(",");
    Ok(JarmReport {
        host: host.to_string(),
        port,
        sha256: sha256_hex(raw_fingerprint.as_bytes()),
        ja3_self_sha256: sha256_hex(ja3_self.as_bytes()),
        ja3_self,
        probes,
        raw_fingerprint,
        method: JARM_METHOD,
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct AlpnProbe {
    pub offered: Vec<String>,
    pub selected: Option<String>,
    pub version: Option<u16>,
    pub error: Option<String>,
}

/// ALPN matrix: offer several protocol lists one at a time and record
/// what the server selects (mr-scanner `alpnmatrix` partial).
pub fn alpn_matrix(
    host: &str,
    port: u16,
    policy: TargetPolicy,
    timeout_per_probe: Duration,
) -> Result<Vec<AlpnProbe>, String> {
    validate_host_shape(host)?;
    validate_target(host, policy)?;
    let offers: Vec<Vec<&str>> = vec![
        vec!["h2", "http/1.1"],
        vec!["http/1.1"],
        vec!["h2"],
        vec!["h3", "h2", "http/1.1"],
        vec![],
    ];
    // TLS 1.2 probe: in TLS 1.3 the selected ALPN travels in the
    // encrypted extensions, invisible to a hello-only probe.
    let spec = HelloSpec {
        label: "alpn-matrix",
        versions: &[0x0303],
        ciphers: CIPHERS_TLS12,
        alpn: &[],
        grease: false,
        reverse_extensions: false,
    };
    let mut out = Vec::new();
    for offered in offers {
        let hello = build_hello_alpn(sni_for(host), &spec, &offered);
        let probe = match probe_hello(host, port, &hello, timeout_per_probe) {
            Ok(info) => AlpnProbe {
                offered: offered.iter().map(|s| s.to_string()).collect(),
                selected: info.alpn,
                version: info.version,
                error: info.alert,
            },
            Err(e) => AlpnProbe {
                offered: offered.iter().map(|s| s.to_string()).collect(),
                selected: None,
                version: None,
                error: Some(e),
            },
        };
        out.push(probe);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    // Test-only CA + leaf fixture (CN=localhost, SAN DNS:localhost +
    // IP:127.0.0.1, EC P-256, 10 years). The CA is passed as an
    // extra root; without it verification must fail. Never a real
    // credential.
    const TEST_CA_PEM: &str = "-----BEGIN CERTIFICATE-----\n\
MIIBmDCCAT+gAwIBAgIUIaEyHA5Jwq6Mu0JDwZAfnuI99EowCgYIKoZIzj0EAwIw\n\
GjEYMBYGA1UEAwwPU2Nhbm5lciBUZXN0IENBMB4XDTI2MTIyMzEwMjIyNVoXDTM2\n\
MTIyMDEwMjIyNVowGjEYMBYGA1UEAwwPU2Nhbm5lciBUZXN0IENBMFkwEwYHKoZI\n\
zj0CAQYIKoZIzj0DAQcDQgAEFIJN9SzqXFss3YtP7jHUkZjyzW05fR8Fqb7JgY3G\n\
4UysnssxHpSo//15WrWTsNMlnQsOSNw2fQjLcg05FlKuu6NjMGEwHQYDVR0OBBYE\n\
FJHu/jIuqEcxE33MDWbVt01Kdcu2MB8GA1UdIwQYMBaAFJHu/jIuqEcxE33MDWbV\n\
t01Kdcu2MA8GA1UdEwEB/wQFMAMBAf8wDgYDVR0PAQH/BAQDAgEGMAoGCCqGSM49\n\
BAMCA0cAMEQCIC3wXu6p6hhYsp6/YCMNpFLUNlwyKEfsO8so5DeNpkEnAiABFv7n\n\
VrAmF5ntE/JcKBnCbCOmQ+Xu41kytqJlidJSAA==\n\
-----END CERTIFICATE-----\n";
    const TEST_CERT_PEM: &str = "-----BEGIN CERTIFICATE-----\n\
MIIBxDCCAWmgAwIBAgIUap2m5x+tHSV6B5eDItmUDj+aTNUwCgYIKoZIzj0EAwIw\n\
GjEYMBYGA1UEAwwPU2Nhbm5lciBUZXN0IENBMB4XDTI2MTIyMzEwMjIyNVoXDTM2\n\
MTIyMDEwMjIyNVowFDESMBAGA1UEAwwJbG9jYWxob3N0MFkwEwYHKoZIzj0CAQYI\n\
KoZIzj0DAQcDQgAEQEN8z6F/w3pizTNRnONHAYkvMbmoT2mb+MoF1qomBqW5KMfs\n\
tuXeK1GdBeoImBzopeojSA9e5MWEIY8NStMqHaOBkjCBjzAaBgNVHREEEzARggls\n\
b2NhbGhvc3SHBH8AAAEwDAYDVR0TAQH/BAIwADAOBgNVHQ8BAf8EBAMCB4AwEwYD\n\
VR0lBAwwCgYIKwYBBQUHAwEwHQYDVR0OBBYEFA1zhKqdYgYtwYA/YFVEa4H5hviP\n\
MB8GA1UdIwQYMBaAFJHu/jIuqEcxE33MDWbVt01Kdcu2MAoGCCqGSM49BAMCA0kA\n\
MEYCIQC/FM0689ufsZC8lyToPWlaQuuSl1Zz/GBndajwXwyk8wIhAMW8RRu7J85l\n\
AfFFe94hh4F6J/wEvB7UVV9bMXauS7Z9\n\
-----END CERTIFICATE-----\n";
    const TEST_KEY_PEM: &str = "-----BEGIN PRIVATE KEY-----\n\
MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQg9nnRc6X/IcST9nzH\n\
IvMW+SMxc9DbD/qx8F58VGFSVdChRANCAARAQ3zPoX/DemLNM1Gc40cBiS8xuahP\n\
aZv4ygXWqiYGpbkox+y25d4rUZ0F6giYHOil6iNID17kxYQhjw1K0yod\n\
-----END PRIVATE KEY-----\n";

    fn server_config(alpn: &[&[u8]]) -> std::sync::Arc<rustls::ServerConfig> {
        use rustls::pki_types::pem::PemObject;
        let certs: Vec<rustls::pki_types::CertificateDer<'static>> =
            rustls::pki_types::CertificateDer::pem_slice_iter(TEST_CERT_PEM.as_bytes())
                .map(|c| c.unwrap().into_owned())
                .collect();
        let key = rustls::pki_types::PrivateKeyDer::from_pem_slice(TEST_KEY_PEM.as_bytes())
            .unwrap()
            .clone_key();
        let mut config = rustls::ServerConfig::builder_with_provider(std::sync::Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .unwrap();
        config.alpn_protocols = alpn.iter().map(|a| a.to_vec()).collect();
        std::sync::Arc::new(config)
    }

    /// Spawn a loopback TLS server handling `connections` sessions
    /// with `handler(stream)`. Returns the port.
    fn spawn_tls_server<F>(alpn: &[&[u8]], connections: usize, handler: F) -> u16
    where
        F: Fn(&mut rustls::StreamOwned<rustls::ServerConnection, TcpStream>) + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let config = server_config(alpn);
        std::thread::spawn(move || {
            for _ in 0..connections {
                let Ok((tcp, _)) = listener.accept() else { return };
                tcp.set_read_timeout(Some(Duration::from_secs(5))).ok();
                let Ok(conn) = rustls::ServerConnection::new(config.clone()) else { continue };
                let mut stream = rustls::StreamOwned::new(conn, tcp);
                handler(&mut stream);
            }
        });
        port
    }

    fn dns_a_response(query: &[u8]) -> Vec<u8> {
        // Echo id+question, flags QR|RD|RA, one A answer 192.0.2.7
        // (TEST-NET-1 documentation address, fixture only).
        let mut out = Vec::new();
        out.extend_from_slice(&query[0..2]);
        out.extend_from_slice(&0x8180u16.to_be_bytes());
        out.extend_from_slice(&1u16.to_be_bytes());
        out.extend_from_slice(&1u16.to_be_bytes());
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&query[12..]);
        out.extend_from_slice(&[0xC0, 0x0C]);
        out.extend_from_slice(&1u16.to_be_bytes());
        out.extend_from_slice(&1u16.to_be_bytes());
        out.extend_from_slice(&300u32.to_be_bytes());
        out.extend_from_slice(&4u16.to_be_bytes());
        out.extend_from_slice(&[192, 0, 2, 7]);
        out
    }

    #[test]
    fn https_live_loopback_verified_and_audited() {
        let port = spawn_tls_server(&[b"http/1.1"], 1, |stream| {
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\nServer: fixture\r\n\
                  Strict-Transport-Security: max-age=31536000\r\n\
                  X-Content-Type-Options: nosniff\r\n\
                  Set-Cookie: sid=abc; Secure; HttpOnly; SameSite=Lax\r\n\
                  Content-Length: 2\r\nConnection: close\r\n\r\nok",
            );
        });
        let audit = audit_https_with_roots(
            "localhost",
            port,
            "/",
            TargetPolicy::LoopbackOnly,
            Duration::from_secs(5),
            Some(TEST_CA_PEM),
        );
        assert!(audit.error.is_none(), "{:?}", audit.error);
        assert!(audit.certificate_verified);
        assert_eq!(audit.http.status, Some(200));
        assert!(audit.tls_version.is_some());
        assert_eq!(audit.alpn.as_deref(), Some("http/1.1"));
        assert!(audit.http.header_audit.present.iter().any(|h| h.contains("Strict-Transport")));
        assert_eq!(audit.http.cookies.len(), 1);
        assert!(audit.http.cookies[0].secure && audit.http.cookies[0].http_only);
        // Without the fixture root the self-signed cert must fail
        // verification (no insecure mode), on a fresh server.
        let port2 = spawn_tls_server(&[b"http/1.1"], 1, |stream| {
            let mut buf = [0u8; 512];
            let _ = stream.read(&mut buf);
        });
        let refused = audit_https(
            "localhost",
            port2,
            "/",
            TargetPolicy::LoopbackOnly,
            Duration::from_secs(5),
        );
        assert!(!refused.certificate_verified);
        assert!(refused.error.is_some());
        // Policy refusal happens before traffic.
        let blocked = audit_https(
            "example.com",
            443,
            "/",
            TargetPolicy::LoopbackOnly,
            Duration::from_secs(1),
        );
        assert!(blocked.error.unwrap().contains("loopback-only"));
        // Bad path refused.
        let bad = audit_https(
            "127.0.0.1",
            port,
            "no-slash",
            TargetPolicy::LoopbackOnly,
            Duration::from_secs(1),
        );
        assert!(bad.error.is_some());
    }

    #[test]
    fn doh_and_dot_live_loopback_answers() {
        let doh_port = spawn_tls_server(&[b"http/1.1"], 1, |stream| {
            let mut raw = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                match stream.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        raw.extend_from_slice(&buf[..n]);
                        if let Some(split) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&raw[..split]).to_ascii_lowercase();
                            let len: usize = head
                                .lines()
                                .find_map(|l| l.strip_prefix("content-length:"))
                                .and_then(|v| v.trim().parse().ok())
                                .unwrap_or(0);
                            if raw.len() >= split + 4 + len {
                                let answer = dns_a_response(&raw[split + 4..split + 4 + len]);
                                let response = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/dns-message\r\n\
                                     Content-Length: {}\r\nConnection: close\r\n\r\n",
                                    answer.len()
                                );
                                let _ = stream.write_all(response.as_bytes());
                                let _ = stream.write_all(&answer);
                                break;
                            }
                        }
                    }
                    Err(_) => break,
                }
            }
        });
        let doh = doh_query(
            "example.com",
            RecordType::A,
            "localhost",
            doh_port,
            "/dns-query",
            TargetPolicy::LoopbackOnly,
            Duration::from_secs(5),
            Some(TEST_CA_PEM),
        );
        assert!(doh.protocol_verified, "{:?}", doh.error);
        assert_eq!(doh.addresses, vec!["192.0.2.7".to_string()]);

        let dot_port = spawn_tls_server(&[b"dot"], 1, |stream| {
            let mut len_buf = [0u8; 2];
            if stream.read_exact(&mut len_buf).is_ok() {
                let len = u16::from_be_bytes(len_buf) as usize;
                let mut query = vec![0u8; len];
                if stream.read_exact(&mut query).is_ok() {
                    let answer = dns_a_response(&query);
                    let _ = stream.write_all(&(answer.len() as u16).to_be_bytes());
                    let _ = stream.write_all(&answer);
                }
            }
        });
        let dot = dot_query(
            "example.com",
            RecordType::A,
            "localhost",
            dot_port,
            TargetPolicy::LoopbackOnly,
            Duration::from_secs(5),
            Some(TEST_CA_PEM),
        );
        assert!(dot.protocol_verified, "{:?}", dot.error);
        assert_eq!(dot.addresses, vec!["192.0.2.7".to_string()]);
        // Public resolver under loopback policy: refused pre-traffic.
        let blocked = doh_query(
            "example.com",
            RecordType::A,
            "dns.example",
            443,
            "/dns-query",
            TargetPolicy::LoopbackOnly,
            Duration::from_secs(1),
            None,
        );
        assert!(!blocked.protocol_verified && blocked.error.is_some());
    }

    #[test]
    fn jarm_and_alpn_matrix_live_loopback() {
        // 10 JARM probes + 5 ALPN probes; the server only needs to
        // emit ServerHello, handshake completion is not required.
        let port = spawn_tls_server(&[b"h2", b"http/1.1"], 15, |stream| {
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
        });
        let report = jarm_equivalent(
            "localhost",
            port,
            TargetPolicy::LoopbackOnly,
            Duration::from_secs(3),
        )
        .unwrap();
        assert_eq!(report.probes.len(), 10);
        let answered = report.probes.iter().filter(|p| p.cipher.is_some()).count();
        assert!(answered >= 6, "only {answered}/10 probes answered: {:?}", report.probes);
        assert_eq!(report.sha256.len(), 64);
        assert!(report.ja3_self.starts_with("771,"));
        assert!(report.method.contains("not byte-identical"));
        let matrix = alpn_matrix(
            "localhost",
            port,
            TargetPolicy::LoopbackOnly,
            Duration::from_secs(3),
        )
        .unwrap();
        assert_eq!(matrix.len(), 5);
        assert_eq!(matrix[0].selected.as_deref(), Some("h2"));
        assert_eq!(matrix[1].selected.as_deref(), Some("http/1.1"));
        assert_eq!(matrix[4].selected, None);
        // Policy refusal.
        assert!(jarm_equivalent(
            "example.com",
            443,
            TargetPolicy::LoopbackOnly,
            Duration::from_secs(1)
        )
        .is_err());
    }

    #[test]
    fn ja3_and_server_hello_fixtures() {
        let spec = &jarm_probe_specs()[5]; // grease probe
        let hello = build_hello(Some("example.com"), spec);
        let ja3 = ja3_string(&hello).unwrap();
        assert!(ja3.starts_with("771,4865-4866-4867-"), "{ja3}");
        assert!(!ja3.contains("2570"), "GREASE cipher leaked into JA3: {ja3}");
        // Hand-built ServerHello: TLS1.3, cipher 0x1301, ALPN h2.
        let mut body = vec![0x03, 0x03];
        body.extend_from_slice(&[9u8; 32]);
        body.push(0);
        body.extend_from_slice(&0x1301u16.to_be_bytes());
        body.push(0);
        let mut exts = Vec::new();
        push_ext(&mut exts, 0x002B, &[0x03, 0x04]);
        push_ext(&mut exts, 0x0010, &[0, 3, 2, b'h', b'2']);
        body.extend_from_slice(&(exts.len() as u16).to_be_bytes());
        body.extend_from_slice(&exts);
        let mut handshake = vec![0x02, 0, 0, body.len() as u8];
        handshake.extend_from_slice(&body);
        let mut record = vec![0x16, 0x03, 0x03, 0, handshake.len() as u8];
        record.extend_from_slice(&handshake);
        let info = parse_server_hello_record(&record).unwrap();
        assert_eq!(info.cipher, Some(0x1301));
        assert_eq!(info.version, Some(0x0304));
        assert_eq!(info.alpn.as_deref(), Some("h2"));
        assert_eq!(ja3s_string(&info), "772,4865,43-16");
        // Alert record.
        let alert = parse_server_hello_record(&[0x15, 0x03, 0x03, 0, 2, 2, 40]).unwrap();
        assert!(alert.alert.unwrap().contains("description 40"));
        assert!(parse_server_hello_record(&[0x16, 0x03]).is_err());
    }

    fn ech_config_list() -> Vec<u8> {
        // One 0xFE0D config: id 7, KEM 0x0020 (X25519), 32-byte key,
        // one suite, max name 0, public name "cover.example".
        let mut contents = vec![7u8, 0x00, 0x20, 0, 32];
        contents.extend_from_slice(&[0xAB; 32]);
        contents.extend_from_slice(&4u16.to_be_bytes());
        contents.extend_from_slice(&[0x00, 0x01, 0x00, 0x01]); // HKDF-SHA256 / AES-128-GCM
        contents.push(0);
        contents.push(13);
        contents.extend_from_slice(b"cover.example");
        contents.extend_from_slice(&0u16.to_be_bytes()); // extensions
        let mut config = Vec::new();
        config.extend_from_slice(&0xFE0Du16.to_be_bytes());
        config.extend_from_slice(&(contents.len() as u16).to_be_bytes());
        config.extend_from_slice(&contents);
        let mut list = Vec::new();
        list.extend_from_slice(&(config.len() as u16).to_be_bytes());
        list.extend_from_slice(&config);
        list
    }

    #[test]
    fn svcb_ech_parse_and_fake_resolver() {
        let ech = ech_config_list();
        let parsed = parse_ech_config_list(&ech).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].config_id, 7);
        assert_eq!(parsed[0].kem_id, 0x0020);
        assert_eq!(parsed[0].public_name, "cover.example");
        assert!(parse_ech_config_list(&[0, 9, 0xFE, 0x0D, 0, 40, 1]).is_err());

        // Build an HTTPS answer: priority 1, target ".", alpn h2/h3,
        // port 8443, ipv4hint, ech.
        let mut rdata = Vec::new();
        rdata.extend_from_slice(&1u16.to_be_bytes());
        rdata.push(0); // target "."
        let alpn_value = [2u8, b'h', b'2', 2, b'h', b'3'];
        rdata.extend_from_slice(&1u16.to_be_bytes());
        rdata.extend_from_slice(&(alpn_value.len() as u16).to_be_bytes());
        rdata.extend_from_slice(&alpn_value);
        rdata.extend_from_slice(&3u16.to_be_bytes());
        rdata.extend_from_slice(&2u16.to_be_bytes());
        rdata.extend_from_slice(&8443u16.to_be_bytes());
        rdata.extend_from_slice(&4u16.to_be_bytes());
        rdata.extend_from_slice(&4u16.to_be_bytes());
        rdata.extend_from_slice(&[192, 0, 2, 9]);
        rdata.extend_from_slice(&5u16.to_be_bytes());
        rdata.extend_from_slice(&(ech.len() as u16).to_be_bytes());
        rdata.extend_from_slice(&ech);

        let query = build_query("example.com", RecordType::Https, 0x1234).unwrap();
        let mut packet = Vec::new();
        packet.extend_from_slice(&0x1234u16.to_be_bytes());
        packet.extend_from_slice(&0x8180u16.to_be_bytes());
        packet.extend_from_slice(&1u16.to_be_bytes());
        packet.extend_from_slice(&1u16.to_be_bytes());
        packet.extend_from_slice(&[0; 4]);
        packet.extend_from_slice(&query[12..]);
        packet.extend_from_slice(&[0xC0, 0x0C]);
        packet.extend_from_slice(&65u16.to_be_bytes());
        packet.extend_from_slice(&1u16.to_be_bytes());
        packet.extend_from_slice(&300u32.to_be_bytes());
        packet.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
        packet.extend_from_slice(&rdata);
        let records = parse_svcb_records(&packet, 0x1234).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].alpn, vec!["h2", "h3"]);
        assert_eq!(records[0].port, Some(8443));
        assert_eq!(records[0].ipv4_hints, vec!["192.0.2.9"]);
        assert!(records[0].ech_present);
        assert_eq!(records[0].ech_configs[0].public_name, "cover.example");
        assert!(parse_svcb_records(&packet, 0x9999).is_err());

        // Fake UDP resolver on loopback answering the same packet
        // with the query's transaction id patched in. Some sandboxes
        // forbid UDP send entirely (EPERM even on loopback); probe
        // first and skip the live part honestly there — the wire
        // parse above is proven regardless (same pattern as dns.rs).
        let probe = UdpSocket::bind("127.0.0.1:0").unwrap();
        if probe.send_to(b"probe", "127.0.0.1:9").is_err() {
            eprintln!("skipping ECH fake-resolver live part: UDP send unavailable");
            let blocked = query_ech(
                "example.com",
                "8.8.8.8",
                TargetPolicy::LoopbackOnly,
                Duration::from_secs(1),
            );
            assert!(blocked.error.is_some() && !blocked.ech_present);
            return;
        }
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let resolver = socket.local_addr().unwrap().to_string();
        std::thread::spawn(move || {
            let mut buf = [0u8; 2048];
            match socket.recv_from(&mut buf) {
                Ok((_n, from)) => {
                let mut answer = packet.clone();
                answer[0..2].copy_from_slice(&buf[0..2]);
                let _ = socket.send_to(&answer, from);
                }
                Err(e) => eprintln!("fake resolver recv failed: {e}"),
            }
        });
        let report = query_ech(
            "example.com",
            &resolver,
            TargetPolicy::LoopbackOnly,
            Duration::from_secs(3),
        );
        assert!(report.error.is_none(), "{:?}", report.error);
        assert!(report.ech_present);
        assert_eq!(report.records[0].ech_configs.len(), 1);
        // Public resolver under loopback policy refused pre-traffic.
        let blocked = query_ech(
            "example.com",
            "8.8.8.8",
            TargetPolicy::LoopbackOnly,
            Duration::from_secs(1),
        );
        assert!(blocked.error.is_some() && !blocked.ech_present);
    }
}
