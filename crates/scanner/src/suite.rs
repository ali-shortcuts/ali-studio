//! Wave-19 scanner suite: clean-room native equivalents of the
//! major scanner behaviours (nmap-style discovery/port/service/OS,
//! httpx-style HTTP probing, dnsx-style DNS records, subfinder-style
//! passive + wordlist subdomains, naabu/masscan-style fast connect
//! scanning, nuclei-style safe template checks, testssl-style TLS
//! facts via [`crate::tls`]/[`crate::tls_depth`]).
//!
//! Licence discipline: behaviour patterns only, from public
//! documentation. No code, fingerprint database, probe file, or
//! template content was copied from nmap (NPSL), masscan (AGPL),
//! testssl.sh (GPL), or the ProjectDiscovery tools. Registry facts
//! come from IANA (see [`crate::registry`]).
//!
//! Safety: one explicitly named target per run, target-policy gated
//! before traffic, bounded ports/concurrency/rate/reads, GET-only
//! template checks, no exploit/bruteforce/bypass/injection payloads.
//! Raw SYN/ICMP/SCTP/DCCP need privileges and socket APIs this crate
//! does not link: they fail closed and are labelled
//! permission-required, never faked. Output is one JSON schema.

use serde::Serialize;
use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::net::{ToSocketAddrs, UdpSocket};
use std::time::{Duration, Instant};

use crate::checks::fingerprint_banner;
use crate::depth::{validate_target, TargetPolicy};
use crate::dns::{udp_query, RecordType};
use crate::export::sha256_hex;
use crate::plugins::{favicon_hash, fingerprint_headers};
use crate::portscan::{scan_ports, PortScanOptions, PortScanReport};
use crate::registry::{lookup_service, registry_coverage, service_label, RegistryCoverage};
use crate::tls::{inspect_tls, TlsInspection};
use crate::tls_depth::{https_get_raw, jarm_equivalent, JarmReport};

// ---------------------------------------------------------------------------
// Timing templates (nmap -T0..-T5 behaviour pattern) + adaptive RTT
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct TimingTemplate {
    pub level: u8,
    pub name: &'static str,
    pub concurrency: usize,
    pub timeout_ms: u64,
    pub rate_per_sec: Option<u32>,
    pub retries: u8,
}

pub fn timing_template(level: u8) -> TimingTemplate {
    match level {
        0 => TimingTemplate { level: 0, name: "paranoid", concurrency: 1, timeout_ms: 5000, rate_per_sec: Some(1), retries: 2 },
        1 => TimingTemplate { level: 1, name: "sneaky", concurrency: 2, timeout_ms: 3000, rate_per_sec: Some(5), retries: 2 },
        2 => TimingTemplate { level: 2, name: "polite", concurrency: 4, timeout_ms: 2000, rate_per_sec: Some(20), retries: 1 },
        4 => TimingTemplate { level: 4, name: "aggressive", concurrency: 32, timeout_ms: 800, rate_per_sec: Some(500), retries: 1 },
        5 => TimingTemplate { level: 5, name: "insane", concurrency: 32, timeout_ms: 400, rate_per_sec: Some(2000), retries: 0 },
        _ => TimingTemplate { level: 3, name: "normal", concurrency: 8, timeout_ms: 1500, rate_per_sec: Some(100), retries: 1 },
    }
}

/// Jacobson/Karels RTT estimator: SRTT + 4*RTTVAR, clamped.
#[derive(Debug, Clone, Serialize)]
pub struct AdaptiveRtt {
    pub srtt_ms: f64,
    pub rttvar_ms: f64,
    pub samples: usize,
}

impl AdaptiveRtt {
    pub fn new(initial_ms: f64) -> Self {
        AdaptiveRtt { srtt_ms: initial_ms.max(1.0), rttvar_ms: initial_ms.max(1.0) / 2.0, samples: 0 }
    }
    pub fn observe(&mut self, rtt_ms: f64) {
        let rtt = rtt_ms.max(0.1);
        if self.samples == 0 {
            self.srtt_ms = rtt;
            self.rttvar_ms = rtt / 2.0;
        } else {
            let err = (self.srtt_ms - rtt).abs();
            self.rttvar_ms = 0.75 * self.rttvar_ms + 0.25 * err;
            self.srtt_ms = 0.875 * self.srtt_ms + 0.125 * rtt;
        }
        self.samples += 1;
    }
    pub fn timeout(&self) -> Duration {
        let ms = (self.srtt_ms + 4.0 * self.rttvar_ms).clamp(100.0, 10_000.0);
        Duration::from_millis(ms as u64)
    }
}

// ---------------------------------------------------------------------------
// Host discovery + raw-scan honesty
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct DiscoveryProbe {
    pub method: String,
    pub port: Option<u16>,
    /// up | down-or-filtered | permission-required | error
    pub result: String,
    pub detail: String,
    pub latency_ms: u128,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiscoveryReport {
    pub host: String,
    pub resolved: Vec<String>,
    pub up: bool,
    pub probes: Vec<DiscoveryProbe>,
}

/// Why raw packet scans are unavailable here, checked honestly:
/// effective uid (Linux) plus the missing raw-socket API. Fail
/// closed: the caller falls back to TCP connect, labelled as such.
pub fn raw_scan_unavailable_reason(kind: &str) -> String {
    let uid = std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines().find(|l| l.starts_with("Uid:")).map(|l| l.to_string())
        })
        .unwrap_or_else(|| "uid unknown on this platform".into());
    format!(
        "{kind} requires raw sockets (CAP_NET_RAW/root) and a raw-socket API this crate does not link; fail-closed, not faked ({uid})"
    )
}

pub fn syn_scan_status() -> DiscoveryProbe {
    DiscoveryProbe {
        method: "tcp-syn-raw".into(),
        port: None,
        result: "permission-required".into(),
        detail: raw_scan_unavailable_reason("TCP SYN scan"),
        latency_ms: 0,
    }
}

pub fn icmp_ping_status() -> DiscoveryProbe {
    DiscoveryProbe {
        method: "icmp-echo".into(),
        port: None,
        result: "permission-required".into(),
        detail: raw_scan_unavailable_reason("ICMP echo"),
        latency_ms: 0,
    }
}

/// Host discovery: DNS resolution + TCP ping (connect success OR
/// refusal both prove the host answered) on a small port set, plus
/// honestly-labelled ICMP/SYN permission-required entries.
pub fn discover_host(host: &str, policy: TargetPolicy, timeout: Duration) -> Result<DiscoveryReport, String> {
    validate_target(host, policy)?;
    let resolved = crate::resolve_inner(host)?;
    let ip = resolved[0].clone();
    let mut probes = vec![icmp_ping_status()];
    let mut up = false;
    for port in [443u16, 80, 22, 53] {
        let started = Instant::now();
        let addr: std::net::SocketAddr = match ip.parse::<std::net::IpAddr>() {
            Ok(a) => (a, port).into(),
            Err(e) => return Err(format!("bad resolved address {ip}: {e}")),
        };
        let (result, detail) = match unified_core::net::connect_timeout(&addr, timeout) {
            Ok(_) => { up = true; ("up", format!("tcp/{port} connect succeeded")) }
            Err(e)
                if unified_core::net::classify_io_error(&e)
                    == unified_core::net::NetErrorClass::Refused =>
            {
                up = true;
                ("up", format!("tcp/{port} refused: host answered RST"))
            }
            Err(e) => ("down-or-filtered", format!("tcp/{port}: {e}")),
        };
        probes.push(DiscoveryProbe {
            method: "tcp-ping".into(),
            port: Some(port),
            result: result.into(),
            detail,
            latency_ms: started.elapsed().as_millis(),
        });
        if up {
            break;
        }
    }
    Ok(DiscoveryReport { host: host.into(), resolved, up, probes })
}

// ---------------------------------------------------------------------------
// UDP probing (nmap -sU behaviour pattern, bounded payloads)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct UdpProbeResult {
    pub port: u16,
    pub service: String,
    /// open | closed | open-or-filtered
    pub state: String,
    pub response_preview: Option<String>,
    pub latency_ms: u128,
    pub detail: String,
}

fn udp_payload(port: u16, host: &str) -> Vec<u8> {
    match port {
        53 | 5353 | 5355 => crate::dns::build_query(
            if host.parse::<std::net::IpAddr>().is_ok() { "example.com" } else { host },
            RecordType::A,
            crate::dns::query_id(),
        )
        .unwrap_or_default(),
        123 => {
            let mut p = vec![0u8; 48];
            p[0] = 0x1b; // NTP client, version 3
            p
        }
        161 => vec![
            0x30, 0x26, 0x02, 0x01, 0x00, 0x04, 0x06, b'p', b'u', b'b', b'l', b'i', b'c',
            0xa0, 0x19, 0x02, 0x04, 0x71, 0x2b, 0x3c, 0x4d, 0x02, 0x01, 0x00, 0x02, 0x01,
            0x00, 0x30, 0x0b, 0x30, 0x09, 0x06, 0x05, 0x2b, 0x06, 0x01, 0x02, 0x01, 0x05,
            0x00,
        ],
        69 => {
            let mut p = vec![0, 1];
            p.extend_from_slice(b"probe\0octet\0");
            p
        }
        137 => {
            // NetBIOS name query for the wildcard name.
            let mut p = vec![0x82, 0x28, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0x20];
            p.extend_from_slice(b"CKAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA");
            p.extend_from_slice(&[0, 0, 0x21, 0, 1]);
            p
        }
        1900 => b"M-SEARCH * HTTP/1.1\r\nHost: 239.255.255.250:1900\r\nMan: \"ssdp:discover\"\r\nMX: 1\r\nST: ssdp:all\r\n\r\n".to_vec(),
        5060 => format!(
            "OPTIONS sip:probe@{host} SIP/2.0\r\nVia: SIP/2.0/UDP probe;branch=z9hG4bK1\r\nMax-Forwards: 0\r\nFrom: <sip:probe@probe>;tag=1\r\nTo: <sip:probe@{host}>\r\nCall-ID: 1@probe\r\nCSeq: 1 OPTIONS\r\nContent-Length: 0\r\n\r\n"
        )
        .into_bytes(),
        5683 => vec![0x40, 0x01, 0x00, 0x01], // CoAP GET, no options
        3478 => {
            // STUN binding request.
            let mut p = vec![0, 1, 0, 0, 0x21, 0x12, 0xa4, 0x42];
            p.extend_from_slice(&[7u8; 12]);
            p
        }
        500 => {
            // IKE SA init header shape (zero cookies, no payloads
            // beyond the header): identification only.
            let mut p = vec![0u8; 28];
            p[16] = 0x21; // IKEv2
            p[17] = 34; // IKE_SA_INIT
            p[19] = 28;
            p
        }
        67 | 68 => {
            let mut p = vec![0u8; 244];
            p[0] = 1; p[1] = 1; p[2] = 6;
            p[236..240].copy_from_slice(&[99, 130, 83, 99]);
            p[240] = 53; p[241] = 1; p[242] = 1; p[243] = 255;
            p
        }
        514 => b"<134>unified-scanner probe\n".to_vec(),
        1812 => vec![1, 1, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        _ => b"\r\n".to_vec(),
    }
}

/// True when a connected-UDP error proves ICMP port-unreachable
/// (closed). Unix surfaces it as `ConnectionRefused`; Windows
/// surfaces it as `WSAECONNRESET` (10054, class `Reset`) on recv or
/// the next send. A reset on a connected UDP socket has no other
/// source, so both classes mean closed here.
fn udp_icmp_closed(err: &std::io::Error) -> bool {
    use unified_core::net::NetErrorClass as N;
    matches!(unified_core::net::classify_io_error(err), N::Refused | N::Reset)
}

/// Probe UDP ports on the resolved target. A response proves open;
/// ICMP port-unreachable (connected-socket refusal) proves closed;
/// silence is honestly `open-or-filtered`.
pub fn udp_scan(
    host: &str,
    ip: &str,
    ports: &[u16],
    timeout: Duration,
    retries: u8,
) -> Vec<UdpProbeResult> {
    let mut out = Vec::new();
    for &port in ports.iter().take(256) {
        let started = Instant::now();
        let service = service_label(port, "udp");
        let target: std::net::SocketAddr = match ip.parse::<std::net::IpAddr>() {
            Ok(a) => (a, port).into(),
            Err(e) => {
                out.push(UdpProbeResult {
                    port, service, state: "open-or-filtered".into(),
                    response_preview: None, latency_ms: 0,
                    detail: format!("bad address {ip}: {e}"),
                });
                continue;
            }
        };
        let bind: std::net::SocketAddr =
            if target.is_ipv6() { "[::]:0".parse().unwrap() } else { "0.0.0.0:0".parse().unwrap() };
        let mut state = "open-or-filtered";
        let mut detail = "no response (open or filtered)".to_string();
        let mut preview = None;
        for _ in 0..=retries.min(2) {
            let Ok(socket) = UdpSocket::bind(bind) else { break };
            let _ = socket.set_read_timeout(Some(timeout.clamp(Duration::from_millis(50), Duration::from_secs(5))));
            if socket.connect(target).is_err() {
                break;
            }
            if let Err(e) = socket.send(&udp_payload(port, host)) {
                // Windows surfaces a prior ICMP port-unreachable on
                // the next send as WSAECONNRESET (10054), not refused.
                if udp_icmp_closed(&e) {
                    state = "closed";
                    detail = "ICMP port unreachable".into();
                }
                break;
            }
            let mut buf = [0u8; 2048];
            match socket.recv(&mut buf) {
                Ok(n) => {
                    state = "open";
                    detail = format!("{n} byte response");
                    preview = Some(
                        String::from_utf8_lossy(&buf[..n.min(120)])
                            .chars()
                            .filter(|c| !c.is_control() || *c == ' ')
                            .collect::<String>()
                            .trim()
                            .to_string(),
                    )
                    .filter(|s| !s.is_empty());
                    break;
                }
                Err(e) if udp_icmp_closed(&e) => {
                    state = "closed";
                    detail = "ICMP port unreachable".into();
                    break;
                }
                Err(_) => continue,
            }
        }
        out.push(UdpProbeResult {
            port,
            service,
            state: state.into(),
            response_preview: preview,
            latency_ms: started.elapsed().as_millis(),
            detail,
        });
    }
    out
}

// ---------------------------------------------------------------------------
// Service/version identification + OS heuristic
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct ServiceIdentification {
    pub port: u16,
    pub transport: String,
    pub registry_service: String,
    pub probe_kind: String,
    pub identified_service: String,
    pub product: Option<String>,
    pub version: Option<String>,
    pub confidence: f64,
    pub evidence: String,
}

/// Identify a service from banner + registry: banner evidence beats
/// the port guess (nmap -sV behaviour pattern, own rules).
pub fn identify_service(port: u16, transport: &str, banner: Option<&str>) -> ServiceIdentification {
    let entry = lookup_service(port, transport);
    let registry_service = service_label(port, transport);
    let probe_kind = entry.map(|e| e.probe.to_string())
        .unwrap_or_else(|| if transport == "udp" { "generic-udp".into() } else { "generic-banner".into() });
    let fp = fingerprint_banner(banner.unwrap_or(""), Some(port));
    let identified = format!("{:?}", fp.service).to_ascii_lowercase();
    let identified = if identified == "unknown" {
        registry_service.clone()
    } else {
        identified
    };
    ServiceIdentification {
        port,
        transport: transport.into(),
        registry_service,
        probe_kind,
        identified_service: identified,
        product: fp.product,
        version: fp.version,
        confidence: fp.confidence,
        evidence: fp.evidence,
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct OsSignals {
    pub ttl: Option<u8>,
    pub tcp_window: Option<u16>,
    pub mss: Option<u16>,
    pub tcp_options: Vec<String>,
    pub df_bit: Option<bool>,
    pub banner_hints: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OsGuess {
    pub os_family: String,
    pub confidence: f64,
    pub evidence: Vec<String>,
    /// Always true: this is a heuristic, never a certainty.
    pub heuristic: bool,
}

/// OS fingerprint from TTL/window/options/banner signals
/// (nmap -O behaviour pattern, own heuristic table, labelled).
pub fn os_fingerprint(signals: &OsSignals) -> Vec<OsGuess> {
    let mut scores: Vec<(String, f64, Vec<String>)> = Vec::new();
    let mut add = |family: &str, points: f64, evidence: String| {
        if let Some(row) = scores.iter_mut().find(|(f, _, _)| f == family) {
            row.1 += points;
            row.2.push(evidence);
        } else {
            scores.push((family.into(), points, vec![evidence]));
        }
    };
    if let Some(ttl) = signals.ttl {
        // Infer the initial TTL: smallest standard initial >= observed.
        let (initial, family) = if ttl <= 64 {
            (64, "Linux/Unix-like")
        } else if ttl <= 128 {
            (128, "Windows-like")
        } else {
            (255, "network-device/Unix-like")
        };
        add(family, 0.45, format!("TTL {ttl} implies initial {initial} (~{} hops)", initial - ttl));
    }
    if let Some(window) = signals.tcp_window {
        match window {
            64240 | 65535 | 8192 | 16384 => add("Windows-like", 0.25, format!("TCP window {window}")),
            29200 | 14600 | 28960 | 14480 => add("Linux/Unix-like", 0.25, format!("TCP window {window}")),
            4128 | 8760 => add("network-device/Unix-like", 0.2, format!("TCP window {window}")),
            _ => {}
        }
    }
    let opts: Vec<String> = signals.tcp_options.iter().map(|o| o.to_ascii_lowercase()).collect();
    if opts.iter().any(|o| o.contains("sack")) && opts.iter().any(|o| o.contains("timestamp")) {
        add("Linux/Unix-like", 0.15, "SACK+timestamp options".into());
    }
    if opts.iter().any(|o| o.contains("wscale")) && !opts.iter().any(|o| o.contains("timestamp")) {
        add("Windows-like", 0.15, "window-scale without timestamp".into());
    }
    for hint in &signals.banner_hints {
        let lower = hint.to_ascii_lowercase();
        for (needle, family) in [
            ("ubuntu", "Linux (Ubuntu)"), ("debian", "Linux (Debian)"),
            ("centos", "Linux (CentOS)"), ("red hat", "Linux (RHEL)"),
            ("microsoft", "Windows-like"), ("windows", "Windows-like"),
            ("freebsd", "FreeBSD"), ("openbsd", "OpenBSD"),
            ("cisco", "network-device (Cisco-like)"), ("mikrotik", "network-device (MikroTik-like)"),
        ] {
            if lower.contains(needle) {
                add(family, 0.4, format!("banner hint: {}", hint.chars().take(80).collect::<String>()));
            }
        }
    }
    let mut guesses: Vec<OsGuess> = scores
        .into_iter()
        .map(|(os_family, score, evidence)| OsGuess {
            os_family,
            confidence: (score.min(0.95) * 100.0).round() / 100.0,
            evidence,
            heuristic: true,
        })
        .collect();
    guesses.sort_by(|a, b| b.confidence.partial_cmp(&a.confidence).unwrap_or(std::cmp::Ordering::Equal));
    if guesses.is_empty() {
        guesses.push(OsGuess {
            os_family: "unknown".into(),
            confidence: 0.0,
            evidence: vec!["no TTL/window/options signals available (raw packet capture is permission-required); banner gave no OS hint".into()],
            heuristic: true,
        });
    }
    guesses
}

// ---------------------------------------------------------------------------
// HTTP probing (httpx behaviour pattern)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct RedirectHop {
    pub url: String,
    pub status: u16,
    pub location: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HttpProbeResult {
    pub url: String,
    pub final_url: String,
    pub status: Option<u16>,
    pub title: Option<String>,
    pub server: Option<String>,
    pub technologies: Vec<String>,
    pub headers: Vec<(String, String)>,
    pub redirect_chain: Vec<RedirectHop>,
    pub body_bytes: usize,
    pub body_sha256: Option<String>,
    pub favicon_hash: Option<i32>,
    pub tls: Option<TlsInspection>,
    pub tls_version: Option<String>,
    pub jarm: Option<JarmReport>,
    pub latency_ms: u128,
    pub error: Option<String>,
}

pub struct ParsedHttp {
    pub status: Option<u16>,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

pub fn parse_http_response(raw: &[u8]) -> ParsedHttp {
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n");
    let (head, body) = match split {
        Some(i) => (&raw[..i], &raw[i + 4..]),
        None => (raw, &[][..]),
    };
    let head_text = String::from_utf8_lossy(head);
    let mut lines = head_text.lines();
    let status = lines.next().and_then(|first| {
        let mut parts = first.split_whitespace();
        let _ = parts.next();
        parts.next().and_then(|s| s.parse::<u16>().ok())
    });
    let mut headers = Vec::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            let name = name.trim().to_ascii_lowercase();
            // Never retain credential-bearing header values.
            let value = if matches!(name.as_str(), "set-cookie" | "authorization" | "cookie") {
                "[redacted]".to_string()
            } else {
                value.trim().chars().take(512).collect()
            };
            if !name.is_empty() {
                headers.push((name, value));
            }
        }
    }
    let chunked = headers.iter().any(|(n, v)| {
        n == "transfer-encoding" && v.to_ascii_lowercase().contains("chunked")
    });
    let body = if chunked { dechunk(body) } else { body.to_vec() };
    ParsedHttp { status, headers, body }
}

fn dechunk(payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = payload;
    loop {
        let Some(nl) = rest.windows(2).position(|w| w == b"\r\n") else { break };
        let size_text = String::from_utf8_lossy(&rest[..nl]).into_owned();
        let Ok(size) = usize::from_str_radix(size_text.trim().split(';').next().unwrap_or(""), 16)
        else { break };
        if size == 0 || nl + 2 + size > rest.len() {
            if size > 0 && nl + 2 < rest.len() {
                out.extend_from_slice(&rest[nl + 2..]);
            }
            break;
        }
        out.extend_from_slice(&rest[nl + 2..nl + 2 + size]);
        let next = nl + 2 + size + 2;
        if next >= rest.len() { break; }
        rest = &rest[next..];
    }
    out
}

pub fn extract_title(body: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(body);
    let lower = text.to_ascii_lowercase();
    let start = lower.find("<title")?;
    let open_end = text[start..].find('>')? + start + 1;
    let close = lower[open_end..].find("</title>")? + open_end;
    let title: String = text[open_end..close]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(200)
        .collect();
    (!title.is_empty()).then_some(title)
}

/// Technology detection from headers + body markers (own rules).
pub fn detect_technologies(headers: &[(String, String)], body: &[u8]) -> Vec<String> {
    let mut tech: BTreeSet<String> = BTreeSet::new();
    let get = |name: &str| headers.iter().find(|(n, _)| n == name).map(|(_, v)| v.to_ascii_lowercase());
    if let Some(server) = get("server") {
        for (needle, label) in [
            ("nginx", "nginx"), ("apache", "Apache"), ("cloudflare", "Cloudflare"),
            ("microsoft-iis", "Microsoft IIS"), ("openresty", "OpenResty"),
            ("litespeed", "LiteSpeed"), ("caddy", "Caddy"), ("gunicorn", "Gunicorn"),
            ("uvicorn", "Uvicorn"), ("express", "Express"), ("kestrel", "Kestrel"),
            ("tomcat", "Tomcat"), ("jetty", "Jetty"), ("lighttpd", "lighttpd"),
        ] {
            if server.contains(needle) {
                tech.insert(label.into());
            }
        }
    }
    if let Some(powered) = get("x-powered-by") {
        for (needle, label) in [
            ("php", "PHP"), ("asp.net", "ASP.NET"), ("express", "Express"),
            ("next.js", "Next.js"), ("nuxt", "Nuxt"),
        ] {
            if powered.contains(needle) {
                tech.insert(label.into());
            }
        }
    }
    let fingerprint = fingerprint_headers(None, headers);
    for tag in fingerprint.cdn_waf_tags {
        tech.insert(tag);
    }
    if fingerprint.alt_svc_h3 {
        tech.insert("HTTP/3 advertised".into());
    }
    let body_text = String::from_utf8_lossy(&body[..body.len().min(65_536)]).to_ascii_lowercase();
    for (needle, label) in [
        ("wp-content", "WordPress"), ("wp-includes", "WordPress"),
        ("/sites/default/files", "Drupal"), ("joomla", "Joomla"),
        ("__next_data__", "Next.js"), ("data-reactroot", "React"),
        ("ng-version", "Angular"), ("vue.js", "Vue.js"), ("jquery", "jQuery"),
        ("bootstrap", "Bootstrap"), ("tailwind", "Tailwind CSS"),
        ("shopify", "Shopify"), ("laravel", "Laravel"), ("django", "Django"),
        ("rails", "Ruby on Rails"), ("generator\" content=\"wordpress", "WordPress"),
        ("generator\" content=\"hugo", "Hugo"), ("generator\" content=\"jekyll", "Jekyll"),
    ] {
        if body_text.contains(needle) {
            tech.insert(label.into());
        }
    }
    tech.into_iter().collect()
}

fn http_get_raw(host: &str, port: u16, path: &str, timeout: Duration, cap: usize) -> Result<Vec<u8>, String> {
    let addrs: Vec<std::net::SocketAddr> = (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("dns {host}: {e}"))?
        .collect();
    let mut last_err = String::new();
    for addr in &addrs {
        match unified_core::net::connect_timeout(addr, timeout) {
            Ok(mut stream) => {
                let _ = stream.set_read_timeout(Some(timeout));
                let _ = stream.set_write_timeout(Some(timeout));
                let request = format!(
                    "GET {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: unified-scanner/0.1\r\nAccept: */*\r\nConnection: close\r\n\r\n"
                );
                stream.write_all(request.as_bytes()).map_err(|e| format!("http write: {e}"))?;
                let mut raw = Vec::new();
                let mut buf = [0u8; 8192];
                loop {
                    match stream.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            raw.extend_from_slice(&buf[..n]);
                            if raw.len() >= cap {
                                raw.truncate(cap);
                                break;
                            }
                        }
                        Err(_) if !raw.is_empty() => break,
                        Err(e) => return Err(format!("http read: {e}")),
                    }
                }
                return Ok(raw);
            }
            Err(e) => last_err = format!("connect {addr}: {e}"),
        }
    }
    Err(last_err)
}

fn split_url(url: &str) -> Option<(String, String, u16, String)> {
    let (scheme, rest) = url.split_once("://")?;
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], rest[i..].to_string()),
        None => (rest, "/".to_string()),
    };
    let (host, port) = if let Some(stripped) = authority.strip_prefix('[') {
        let (h, p) = stripped.split_once("]:")?;
        (h.to_string(), p.parse().ok()?)
    } else if let Some((h, p)) = authority.rsplit_once(':') {
        (h.to_string(), p.parse().ok()?)
    } else {
        (authority.to_string(), if scheme == "https" { 443 } else { 80 })
    };
    if host.is_empty() {
        return None;
    }
    Some((scheme.into(), host, port, path))
}

fn resolve_location(base: &str, location: &str) -> String {
    if location.starts_with("http://") || location.starts_with("https://") {
        return location.to_string();
    }
    if let Some((scheme, host, port, _)) = split_url(base) {
        let default = if scheme == "https" { 443 } else { 80 };
        let authority = if port == default { host } else { format!("{host}:{port}") };
        if let Some(path) = location.strip_prefix('/') {
            return format!("{scheme}://{authority}/{path}");
        }
        return format!("{scheme}://{authority}/{location}");
    }
    location.to_string()
}

/// httpx-style probe of one URL: status, title, tech, headers,
/// redirect chain (followed, max 5, each hop recorded), body hash,
/// favicon hash, TLS certificate + optional JARM-equivalent.
pub fn http_probe(url: &str, policy: TargetPolicy, timeout: Duration, do_jarm: bool) -> HttpProbeResult {
    let started = Instant::now();
    let mut result = HttpProbeResult {
        url: url.into(),
        final_url: url.into(),
        status: None,
        title: None,
        server: None,
        technologies: Vec::new(),
        headers: Vec::new(),
        redirect_chain: Vec::new(),
        body_bytes: 0,
        body_sha256: None,
        favicon_hash: None,
        tls: None,
        tls_version: None,
        jarm: None,
        latency_ms: 0,
        error: None,
    };
    let mut current = url.to_string();
    for hop in 0..=5 {
        let Some((scheme, host, port, path)) = split_url(&current) else {
            result.error = Some(format!("invalid URL {current:?} (http/https only)"));
            break;
        };
        if let Err(e) = validate_target(&host, policy) {
            result.error = Some(e);
            break;
        }
        let fetched = if scheme == "https" {
            https_get_raw(&host, port, &path, policy, timeout, 262_144)
                .map(|(raw, version, _alpn)| {
                    result.tls_version = version;
                    raw
                })
        } else {
            http_get_raw(&host, port, &path, timeout, 262_144)
        };
        let raw = match fetched {
            Ok(raw) => raw,
            Err(e) => {
                result.error = Some(e);
                break;
            }
        };
        let parsed = parse_http_response(&raw);
        result.status = parsed.status;
        result.final_url = current.clone();
        let location = parsed.headers.iter()
            .find(|(n, _)| n == "location")
            .map(|(_, v)| v.clone());
        if matches!(parsed.status, Some(301 | 302 | 303 | 307 | 308)) {
            result.redirect_chain.push(RedirectHop {
                url: current.clone(),
                status: parsed.status.unwrap_or(0),
                location: location.clone(),
            });
            if hop < 5 {
                if let Some(location) = location {
                    current = resolve_location(&current, &location);
                    continue;
                }
            }
        }
        result.server = parsed.headers.iter()
            .find(|(n, _)| n == "server")
            .map(|(_, v)| v.clone());
        result.title = extract_title(&parsed.body);
        result.technologies = detect_technologies(&parsed.headers, &parsed.body);
        result.headers = parsed.headers;
        result.body_bytes = parsed.body.len();
        result.body_sha256 = Some(sha256_hex(&parsed.body));
        // Favicon hash (httpx -favicon behaviour): one extra GET.
        let favicon_url = resolve_location(&current, "/favicon.ico");
        if let Some((fscheme, fhost, fport, fpath)) = split_url(&favicon_url) {
            if validate_target(&fhost, policy).is_ok() {
                let fav = if fscheme == "https" {
                    https_get_raw(&fhost, fport, &fpath, policy, timeout, 65_536)
                        .map(|(raw, _, _)| raw)
                } else {
                    http_get_raw(&fhost, fport, &fpath, timeout, 65_536)
                };
                if let Ok(raw) = fav {
                    let parsed_fav = parse_http_response(&raw);
                    if parsed_fav.status == Some(200) && !parsed_fav.body.is_empty() {
                        result.favicon_hash = Some(favicon_hash(&parsed_fav.body));
                    }
                }
            }
        }
        if scheme == "https" {
            result.tls = Some(inspect_tls(&host, port, timeout));
            if do_jarm {
                result.jarm = jarm_equivalent(&host, port, policy, timeout).ok();
            }
        }
        break;
    }
    result.latency_ms = started.elapsed().as_millis();
    result
}

// ---------------------------------------------------------------------------
// DNS suite (dnsx behaviour pattern) + wildcard + subdomains
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct DnsRecordSet {
    pub record_type: String,
    pub values: Vec<String>,
    pub resolver: String,
    pub rtt_ms: u128,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DnsSuiteReport {
    pub host: String,
    pub resolver: String,
    pub records: Vec<DnsRecordSet>,
    pub wildcard: bool,
    pub wildcard_probe: String,
    pub wildcard_values: Vec<String>,
}

pub const DNS_SUITE_TYPES: &[RecordType] = &[
    RecordType::A, RecordType::Aaaa, RecordType::Cname, RecordType::Mx,
    RecordType::Txt, RecordType::Ns, RecordType::Soa, RecordType::Srv,
    RecordType::Caa,
];

/// All dnsx-style record types for one host from one resolver,
/// plus a wildcard probe (random label must not resolve).
pub fn dns_suite(host: &str, resolver: &str, timeout: Duration) -> DnsSuiteReport {
    let mut records = Vec::new();
    for record in DNS_SUITE_TYPES {
        // SRV needs a service label; query the common SIP one and
        // label it, rather than pretending a bare SRV query exists.
        let query_host = if *record == RecordType::Srv {
            format!("_sip._tcp.{host}")
        } else {
            host.to_string()
        };
        let answer = udp_query(&query_host, resolver, *record, timeout);
        records.push(DnsRecordSet {
            record_type: if *record == RecordType::Srv {
                "SRV (_sip._tcp)".into()
            } else {
                record.label().into()
            },
            values: answer.addresses,
            resolver: answer.resolver_id,
            rtt_ms: answer.rtt_ms,
            error: answer.error,
        });
    }
    let wildcard_probe = format!("unified-scanner-wildcard-probe-{}.{}", crate::dns::query_id(), host);
    let wild = udp_query(&wildcard_probe, resolver, RecordType::A, timeout);
    DnsSuiteReport {
        host: host.into(),
        resolver: resolver.into(),
        records,
        wildcard: !wild.addresses.is_empty(),
        wildcard_probe,
        wildcard_values: wild.addresses,
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SubdomainFinding {
    pub name: String,
    pub addresses: Vec<String>,
    pub source: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PassiveSource {
    pub name: &'static str,
    pub kind: &'static str,
    pub needs_key: bool,
    pub note: &'static str,
}

/// Passive-source patterns (subfinder behaviour): certificate
/// transparency is queried live when asked; key-gated sources are
/// listed honestly and never faked.
pub fn passive_sources() -> Vec<PassiveSource> {
    vec![
        PassiveSource { name: "crt.sh certificate transparency", kind: "ct-log", needs_key: false, note: "queried live over HTTPS when passive enumeration is requested" },
        PassiveSource { name: "DNS wordlist (active)", kind: "wordlist-dns", needs_key: false, note: "authorized targets only, wildcard-filtered, capped" },
        PassiveSource { name: "key-gated passive APIs", kind: "api", needs_key: true, note: "not queried without the owner's API keys; listed, never faked" },
    ]
}

/// Parse a crt.sh JSON response into subdomain names for `domain`.
pub fn parse_crtsh_names(json_text: &str, domain: &str) -> Vec<String> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(json_text) else {
        return Vec::new();
    };
    let mut names = BTreeSet::new();
    if let Some(rows) = value.as_array() {
        for row in rows {
            if let Some(name_value) = row.get("name_value").and_then(|v| v.as_str()) {
                for name in name_value.split('\n') {
                    let name = name.trim().trim_start_matches("*.").to_ascii_lowercase();
                    if name == domain || name.ends_with(&format!(".{domain}")) {
                        names.insert(name);
                    }
                }
            }
        }
    }
    names.into_iter().collect()
}

/// Wordlist subdomain enumeration against an authorized target:
/// capped, wildcard-filtered (wildcard answers are dropped and
/// reported through the wildcard flag by the caller).
pub fn subdomain_wordlist(
    domain: &str,
    words: &[String],
    resolver: &str,
    timeout: Duration,
    wildcard_values: &[String],
) -> Vec<SubdomainFinding> {
    let mut findings = Vec::new();
    for word in words.iter().take(256) {
        let word = word.trim().to_ascii_lowercase();
        if word.is_empty() || !word.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            continue;
        }
        let name = format!("{word}.{domain}");
        let answer = udp_query(&name, resolver, RecordType::A, timeout);
        if answer.addresses.is_empty() {
            continue;
        }
        if !wildcard_values.is_empty()
            && answer.addresses.iter().all(|a| wildcard_values.contains(a))
        {
            continue; // wildcard answer, not a real subdomain
        }
        findings.push(SubdomainFinding {
            name,
            addresses: answer.addresses,
            source: "wordlist-dns".into(),
        });
    }
    findings
}

// ---------------------------------------------------------------------------
// Safe template checks (nuclei behaviour pattern, own templates)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct TemplateMatcher {
    /// status | word | header-contains | header-missing | size-gt
    pub kind: &'static str,
    pub value: String,
    pub negative: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct TemplateExtractor {
    /// header | body-between | status
    pub kind: &'static str,
    pub name: String,
    pub start: String,
    pub end: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SafeTemplate {
    pub id: &'static str,
    pub name: &'static str,
    pub severity: &'static str,
    pub method: &'static str,
    pub path: &'static str,
    pub matchers: Vec<TemplateMatcher>,
    pub extractors: Vec<TemplateExtractor>,
    pub description: &'static str,
}

fn matcher(kind: &'static str, value: &str) -> TemplateMatcher {
    TemplateMatcher { kind, value: value.into(), negative: false }
}

/// Built-in safe templates: GET-only exposure/configuration checks.
/// No exploit, injection, brute-force, or bypass payloads, ever.
pub fn builtin_templates() -> Vec<SafeTemplate> {
    vec![
        SafeTemplate {
            id: "exposure.git-head", name: "Exposed .git/HEAD", severity: "high",
            method: "GET", path: "/.git/HEAD",
            matchers: vec![matcher("status", "200"), matcher("word", "ref:")],
            extractors: vec![TemplateExtractor { kind: "body-between", name: "ref".into(), start: "ref:".into(), end: "\n".into() }],
            description: "Git repository metadata readable over HTTP",
        },
        SafeTemplate {
            id: "exposure.env-file", name: "Exposed .env file", severity: "critical",
            method: "GET", path: "/.env",
            matchers: vec![matcher("status", "200"), matcher("word", "=")],
            extractors: vec![],
            description: "Environment file readable over HTTP (contents never extracted)",
        },
        SafeTemplate {
            id: "exposure.ds-store", name: "Exposed .DS_Store", severity: "low",
            method: "GET", path: "/.DS_Store",
            matchers: vec![matcher("status", "200"), matcher("word", "Bud1")],
            extractors: vec![],
            description: "macOS directory metadata readable over HTTP",
        },
        SafeTemplate {
            id: "config.security-headers", name: "Missing security headers", severity: "medium",
            method: "GET", path: "/",
            matchers: vec![matcher("header-missing", "strict-transport-security")],
            extractors: vec![TemplateExtractor { kind: "header", name: "server".into(), start: String::new(), end: String::new() }],
            description: "No HSTS header on the root response",
        },
        SafeTemplate {
            id: "config.server-disclosure", name: "Server version disclosure", severity: "info",
            method: "GET", path: "/",
            matchers: vec![matcher("header-contains", "server:/")],
            extractors: vec![TemplateExtractor { kind: "header", name: "server".into(), start: String::new(), end: String::new() }],
            description: "Server header discloses product/version",
        },
        SafeTemplate {
            id: "exposure.robots", name: "robots.txt present", severity: "info",
            method: "GET", path: "/robots.txt",
            matchers: vec![matcher("status", "200"), matcher("word", "User-agent")],
            extractors: vec![],
            description: "robots.txt readable (may list sensitive paths)",
        },
        SafeTemplate {
            id: "exposure.backup-file", name: "Exposed backup archive name", severity: "high",
            method: "GET", path: "/backup.zip",
            matchers: vec![matcher("status", "200"), matcher("word", "PK")],
            extractors: vec![],
            description: "backup.zip downloadable over HTTP",
        },
        SafeTemplate {
            id: "config.directory-listing", name: "Directory listing enabled", severity: "medium",
            method: "GET", path: "/",
            matchers: vec![matcher("word", "Index of /")],
            extractors: vec![],
            description: "Root response is an auto-generated directory index",
        },
    ]
}

/// Validate a template before it may run: GET only, plain path, no
/// injection/traversal/template-expression payloads.
pub fn validate_template(template: &SafeTemplate) -> Result<(), String> {
    if template.method != "GET" {
        return Err(format!("template {}: only GET is allowed", template.id));
    }
    let path = template.path;
    if !path.starts_with('/')
        || path.contains("..")
        || path.contains("{{")
        || path.contains('\'')
        || path.contains('"')
        || path.contains('<')
        || path.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(format!("template {}: unsafe path {path:?}", template.id));
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct TemplateFinding {
    pub template_id: String,
    pub name: String,
    pub severity: String,
    pub url: String,
    pub matched: bool,
    pub status: Option<u16>,
    pub extracted: Vec<(String, String)>,
    pub evidence: String,
}

pub fn evaluate_template(
    template: &SafeTemplate,
    url: &str,
    parsed: &ParsedHttp,
) -> TemplateFinding {
    let body_text = String::from_utf8_lossy(&parsed.body).into_owned();
    let mut matched = true;
    let mut evidence = Vec::new();
    for m in &template.matchers {
        let hit = match m.kind {
            "status" => parsed.status.map(|s| s.to_string()) == Some(m.value.clone()),
            "word" => body_text.contains(&m.value),
            "header-contains" => {
                let (name, needle) = m.value.split_once(':').unwrap_or((&m.value, ""));
                parsed.headers.iter().any(|(n, v)| {
                    n == name && v.to_ascii_lowercase().contains(&needle.to_ascii_lowercase())
                })
            }
            "header-missing" => !parsed.headers.iter().any(|(n, _)| n == &m.value),
            "size-gt" => parsed.body.len() > m.value.parse::<usize>().unwrap_or(usize::MAX),
            _ => false,
        };
        let ok = hit != m.negative;
        evidence.push(format!("{}:{}={}", m.kind, m.value, ok));
        matched &= ok;
    }
    let mut extracted = Vec::new();
    if matched {
        for extractor in &template.extractors {
            let value = match extractor.kind {
                "header" => parsed.headers.iter()
                    .find(|(n, _)| n == &extractor.name)
                    .map(|(_, v)| v.clone()),
                "status" => parsed.status.map(|s| s.to_string()),
                "body-between" => body_text.find(&extractor.start).and_then(|at| {
                    let rest = &body_text[at + extractor.start.len()..];
                    let end = if extractor.end.is_empty() {
                        rest.len()
                    } else {
                        rest.find(&extractor.end).unwrap_or(rest.len())
                    };
                    Some(rest[..end].trim().chars().take(120).collect())
                }),
                _ => None,
            };
            if let Some(value) = value {
                extracted.push((extractor.name.clone(), value));
            }
        }
    }
    TemplateFinding {
        template_id: template.id.into(),
        name: template.name.into(),
        severity: template.severity.into(),
        url: url.into(),
        matched,
        status: parsed.status,
        extracted,
        evidence: evidence.join(", "),
    }
}

/// Run safe templates against a base URL (authorized targets only;
/// the caller asserts authorization, paths are validated GETs).
pub fn run_templates(
    base_url: &str,
    templates: &[SafeTemplate],
    policy: TargetPolicy,
    timeout: Duration,
) -> Result<Vec<TemplateFinding>, String> {
    let (scheme, host, port, _) = split_url(base_url)
        .ok_or_else(|| format!("invalid base URL {base_url:?}"))?;
    validate_target(&host, policy)?;
    let mut cache: std::collections::HashMap<String, ParsedHttp> = std::collections::HashMap::new();
    let mut findings = Vec::new();
    for template in templates {
        validate_template(template)?;
        if !cache.contains_key(template.path) {
            let raw = if scheme == "https" {
                https_get_raw(&host, port, template.path, policy, timeout, 131_072)
                    .map(|(raw, _, _)| raw)
                    .unwrap_or_default()
            } else {
                http_get_raw(&host, port, template.path, timeout, 131_072).unwrap_or_default()
            };
            cache.insert(template.path.to_string(), parse_http_response(&raw));
        }
        let parsed = &cache[template.path];
        let url = resolve_location(base_url, template.path);
        findings.push(evaluate_template(template, &url, parsed));
    }
    Ok(findings)
}

// ---------------------------------------------------------------------------
// Options inventory + specialist-agent tool-access scenarios (JSON)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct OptionSpec {
    pub name: &'static str,
    pub cli_flag: &'static str,
    pub type_: &'static str,
    pub default: &'static str,
    pub range: &'static str,
    pub description: &'static str,
    pub authorization: &'static str,
}

/// Every suite option, for CLI help, MCP schema, web UI, and agents.
pub fn options_inventory() -> Vec<OptionSpec> {
    vec![
        OptionSpec { name: "host", cli_flag: "<host>", type_: "string", default: "required", range: "one hostname or IP", description: "Single explicitly named target; no ranges/CIDR sweeps in suite mode", authorization: "named-target" },
        OptionSpec { name: "ports", cli_flag: "--ports=80,443", type_: "port-list", default: "top common TCP ports", range: "1..=65535, max 1024", description: "TCP connect scan ports (naabu/masscan-style bounded concurrency)", authorization: "named-target" },
        OptionSpec { name: "udp_ports", cli_flag: "--udp-ports=53,123,161", type_: "port-list", default: "53,123,161,500,514,1900,5060,5683", range: "1..=65535, max 256", description: "UDP probe ports with protocol payloads", authorization: "named-target" },
        OptionSpec { name: "timing", cli_flag: "--timing=3", type_: "integer", default: "3", range: "0..=5", description: "Timing template paranoid..insane: concurrency/timeout/rate/retries", authorization: "named-target" },
        OptionSpec { name: "rate_per_sec", cli_flag: "--rate=N", type_: "integer", default: "from timing", range: "1..=2000", description: "Max connection starts per second", authorization: "named-target" },
        OptionSpec { name: "concurrency", cli_flag: "--concurrency=N", type_: "integer", default: "from timing", range: "1..=32", description: "Parallel probe threads (hard cap 32)", authorization: "named-target" },
        OptionSpec { name: "timeout_ms", cli_flag: "--timeout-ms=N", type_: "integer", default: "from timing", range: "100..=10000", description: "Per-probe timeout; adaptive RTT refines UDP retries", authorization: "named-target" },
        OptionSpec { name: "discovery", cli_flag: "--no-discovery", type_: "boolean", default: "true", range: "on/off", description: "TCP-ping host discovery; ICMP/SYN labelled permission-required", authorization: "named-target" },
        OptionSpec { name: "service_detection", cli_flag: "--no-service", type_: "boolean", default: "true", range: "on/off", description: "Banner grab + registry service/version identification", authorization: "named-target" },
        OptionSpec { name: "os_detection", cli_flag: "--no-os", type_: "boolean", default: "true", range: "on/off", description: "Heuristic OS guess from TTL/window/options/banner, labelled heuristic", authorization: "named-target" },
        OptionSpec { name: "http_probe", cli_flag: "--no-http", type_: "boolean", default: "true", range: "on/off", description: "httpx-style probe: status/title/tech/headers/redirects/body+favicon hash", authorization: "named-target" },
        OptionSpec { name: "http_url", cli_flag: "--url=https://host/", type_: "url", default: "https://host/ then http://host/", range: "http/https", description: "Explicit HTTP probe URL", authorization: "named-target" },
        OptionSpec { name: "jarm", cli_flag: "--jarm", type_: "boolean", default: "false", range: "on/off", description: "10-probe JARM-equivalent TLS fingerprint (extra handshakes)", authorization: "named-target" },
        OptionSpec { name: "dns_suite", cli_flag: "--no-dns", type_: "boolean", default: "true", range: "on/off", description: "dnsx-style A/AAAA/CNAME/MX/TXT/NS/SOA/SRV/CAA + wildcard", authorization: "named-target" },
        OptionSpec { name: "resolver", cli_flag: "--resolver=1.1.1.1", type_: "ip", default: "1.1.1.1", range: "IP literal", description: "Explicit DNS resolver (never itself resolved)", authorization: "named-target" },
        OptionSpec { name: "subdomains", cli_flag: "--subdomains=www,api", type_: "word-list", default: "off", range: "max 256 words", description: "Wordlist subdomain DNS, wildcard-filtered", authorization: "authorized-only (--authorized)" },
        OptionSpec { name: "passive_subdomains", cli_flag: "--passive-subdomains", type_: "boolean", default: "false", range: "on/off", description: "crt.sh certificate-transparency names for the domain", authorization: "authorized-only (--authorized)" },
        OptionSpec { name: "templates", cli_flag: "--templates", type_: "boolean", default: "false", range: "on/off", description: "nuclei-style safe GET template checks (matchers/extractors)", authorization: "authorized-only (--authorized)" },
        OptionSpec { name: "authorized", cli_flag: "--authorized", type_: "boolean", default: "false", range: "on/off", description: "Caller asserts permission to scan this target; required for subdomain/template modes", authorization: "assertion" },
        OptionSpec { name: "policy", cli_flag: "--policy=named-host", type_: "enum", default: "named-host (CLI) / loopback-only (library default)", range: "loopback-only|private-network|named-host", description: "Target policy gate checked before any traffic", authorization: "named-target" },
        OptionSpec { name: "registry", cli_flag: "scanner registry", type_: "command", default: "-", range: "-", description: "IANA IP-protocol + service registry coverage JSON, no traffic", authorization: "none (offline)" },
        OptionSpec { name: "options", cli_flag: "scanner options", type_: "command", default: "-", range: "-", description: "This options inventory + agent scenarios JSON, no traffic", authorization: "none (offline)" },
    ]
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentScenario {
    pub id: &'static str,
    pub actor: &'static str,
    pub goal: &'static str,
    pub tool_access: Vec<&'static str>,
    pub steps: Vec<&'static str>,
    pub authorization_gate: &'static str,
    pub output: &'static str,
    pub forbidden: Vec<&'static str>,
}

/// How a specialist security agent accesses the scanner: surfaces,
/// scenarios, gates. JSON-serializable for MCP/web/agent prompts.
pub fn agent_tool_scenarios() -> Vec<AgentScenario> {
    vec![
        AgentScenario {
            id: "own-server-audit",
            actor: "specialist security agent",
            goal: "Audit Ali's own server end to end",
            tool_access: vec!["CLI: unified scanner suite <host> --authorized --templates --jarm", "MCP: scanner_scan {host, suite:true, authorized:true}", "Web: GET /api/v1/scanner/checks + suite report JSON"],
            steps: vec!["discovery", "tcp+udp port scan", "service/version + OS heuristic", "HTTP probe + TLS/JARM", "DNS suite + wildcard", "safe templates", "JSON report + monitor timeline"],
            authorization_gate: "--authorized assertion by the owner; policy named-host",
            output: "single JSON schema (SuiteReport)",
            forbidden: vec!["exploit payloads", "brute force", "injection", "scanning third parties"],
        },
        AgentScenario {
            id: "localhost-proof",
            actor: "specialist security agent",
            goal: "Prove scanner behaviour without touching the internet",
            tool_access: vec!["CLI: unified scanner suite 127.0.0.1 --policy=loopback-only", "example: wave19_suite_loopback"],
            steps: vec!["bind local multi-protocol services", "suite scan loopback only", "assert JSON fields"],
            authorization_gate: "loopback-only policy refuses public targets before traffic",
            output: "JSON proof with all_ok flag",
            forbidden: vec!["public targets under loopback policy"],
        },
        AgentScenario {
            id: "gentle-public-check",
            actor: "specialist security agent",
            goal: "One gentle check of a public example host",
            tool_access: vec!["CLI: unified scanner suite example.com --timing=2 --ports=80,443 --udp-ports=53"],
            steps: vec!["discovery", "two TCP ports", "HTTP probe", "DNS suite"],
            authorization_gate: "named host only, polite timing, no templates/subdomains without authorization",
            output: "JSON report",
            forbidden: vec!["template checks", "subdomain enumeration", "aggressive timing"],
        },
        AgentScenario {
            id: "registry-question",
            actor: "specialist security agent",
            goal: "Answer how many protocols/ports exist and what is scannable",
            tool_access: vec!["CLI: unified scanner registry", "CLI: unified scanner options"],
            steps: vec!["read IANA coverage JSON", "quote assigned/unassigned/reserved + probe percent"],
            authorization_gate: "none (offline data)",
            output: "JSON registry coverage",
            forbidden: vec!["claiming raw-protocol scans ran without privilege"],
        },
        AgentScenario {
            id: "subdomain-inventory",
            actor: "specialist security agent",
            goal: "Inventory subdomains of Ali's own domain",
            tool_access: vec!["CLI: unified scanner suite <domain> --authorized --passive-subdomains --subdomains=www,api,mail"],
            steps: vec!["wildcard probe", "crt.sh passive names", "wordlist DNS filtered by wildcard"],
            authorization_gate: "--authorized required; refused without it",
            output: "JSON subdomain findings with source labels",
            forbidden: vec!["enumerating domains without authorization", "key-gated source faking"],
        },
    ]
}

// ---------------------------------------------------------------------------
// Suite orchestration: one JSON schema + monitor timeline
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct TimelineEvent {
    pub seq: usize,
    pub phase: String,
    pub event: String,
    pub elapsed_ms: u128,
    pub detail: String,
}

#[derive(Debug, Clone)]
pub struct SuiteOptions {
    pub policy: TargetPolicy,
    pub timing_level: u8,
    pub ports: Vec<u16>,
    pub udp_ports: Vec<u16>,
    pub do_discovery: bool,
    pub do_http: bool,
    pub http_url: Option<String>,
    pub do_jarm: bool,
    pub do_dns: bool,
    pub resolver: String,
    pub subdomain_words: Vec<String>,
    pub passive_subdomains: bool,
    pub do_templates: bool,
    /// Caller asserts permission; required for subdomain/template modes.
    pub authorized: bool,
}

impl Default for SuiteOptions {
    fn default() -> Self {
        SuiteOptions {
            policy: TargetPolicy::LoopbackOnly,
            timing_level: 3,
            ports: vec![21, 22, 23, 25, 53, 80, 110, 143, 443, 445, 993, 995, 1723, 3306, 3389, 5432, 5900, 6379, 8080, 8443],
            udp_ports: vec![53, 123, 161, 500, 514, 1900, 5060, 5683],
            do_discovery: true,
            do_http: true,
            http_url: None,
            do_jarm: false,
            do_dns: true,
            resolver: "1.1.1.1".into(),
            subdomain_words: Vec::new(),
            passive_subdomains: false,
            do_templates: false,
            authorized: false,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SuiteReport {
    pub schema: &'static str,
    pub host: String,
    pub resolved: Vec<String>,
    pub timing: TimingTemplate,
    pub adaptive_rtt: AdaptiveRtt,
    pub discovery: Option<DiscoveryReport>,
    pub syn_scan: DiscoveryProbe,
    pub tcp: Option<PortScanReport>,
    pub udp: Vec<UdpProbeResult>,
    pub services: Vec<ServiceIdentification>,
    pub os_guesses: Vec<OsGuess>,
    pub http: Option<HttpProbeResult>,
    pub dns: Option<DnsSuiteReport>,
    pub passive_sources: Vec<PassiveSource>,
    pub subdomains: Vec<SubdomainFinding>,
    pub templates: Vec<TemplateFinding>,
    pub registry_coverage: RegistryCoverage,
    pub timeline: Vec<TimelineEvent>,
    pub elapsed_ms: u128,
    pub notes: Vec<String>,
}

impl SuiteReport {
    /// The single output format: JSON.
    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string_pretty(self).map_err(|e| e.to_string())
    }
}

/// Run the full suite against one named target.
pub fn run_suite(host: &str, options: &SuiteOptions) -> Result<SuiteReport, String> {
    validate_target(host, options.policy)?;
    if (!options.subdomain_words.is_empty() || options.passive_subdomains || options.do_templates)
        && !options.authorized
    {
        return Err(
            "subdomain enumeration and template checks require explicit authorization (--authorized) for this target"
                .into(),
        );
    }
    let started = Instant::now();
    let timing = timing_template(options.timing_level);
    let timeout = Duration::from_millis(timing.timeout_ms);
    let mut timeline: Vec<TimelineEvent> = Vec::new();
    let log = |phase: &str, event: &str, detail: String, timeline: &mut Vec<TimelineEvent>| {
        timeline.push(TimelineEvent {
            seq: timeline.len() + 1,
            phase: phase.into(),
            event: event.into(),
            elapsed_ms: started.elapsed().as_millis(),
            detail,
        });
    };
    log("start", "suite-start", format!("host={host} timing=T{} {}", timing.level, timing.name), &mut timeline);

    let discovery = if options.do_discovery {
        let report = discover_host(host, options.policy, timeout)?;
        log("discovery", "host-discovery",
            format!("up={} probes={}", report.up, report.probes.len()), &mut timeline);
        Some(report)
    } else {
        None
    };
    let resolved = match &discovery {
        Some(report) => report.resolved.clone(),
        None => crate::resolve_inner(host)?,
    };
    let ip = resolved.first().cloned().unwrap_or_default();
    let mut rtt = AdaptiveRtt::new(timing.timeout_ms as f64 / 2.0);
    if let Some(report) = &discovery {
        for probe in &report.probes {
            if probe.latency_ms > 0 {
                rtt.observe(probe.latency_ms as f64);
            }
        }
    }

    let tcp = if options.ports.is_empty() {
        None
    } else {
        let report = scan_ports(host, &options.ports, &PortScanOptions {
            concurrency: timing.concurrency,
            timeout,
            rate_limit_per_sec: timing.rate_per_sec,
            grab_banner: true,
        })?;
        for port in &report.ports {
            if port.latency_ms > 0 {
                rtt.observe(port.latency_ms as f64);
            }
        }
        log("tcp", "tcp-connect-scan",
            format!("{} ports, {} open", report.ports.len(), report.open_ports.len()), &mut timeline);
        Some(report)
    };

    let udp = if options.udp_ports.is_empty() {
        Vec::new()
    } else {
        let results = udp_scan(host, &ip, &options.udp_ports, rtt.timeout().min(timeout), timing.retries);
        log("udp", "udp-probe",
            format!("{} ports, {} open", results.len(),
                results.iter().filter(|r| r.state == "open").count()), &mut timeline);
        results
    };

    let mut services = Vec::new();
    let mut banner_hints = Vec::new();
    if let Some(report) = &tcp {
        for port in &report.ports {
            if port.open {
                if let Some(banner) = &port.banner {
                    banner_hints.push(banner.clone());
                }
                services.push(identify_service(port.port, "tcp", port.banner.as_deref()));
            }
        }
    }
    for result in &udp {
        if result.state == "open" {
            services.push(identify_service(result.port, "udp", result.response_preview.as_deref()));
        }
    }
    let os_guesses = os_fingerprint(&OsSignals {
        banner_hints,
        ..Default::default()
    });
    log("fingerprint", "service+os",
        format!("{} services, os={}", services.len(),
            os_guesses.first().map(|g| g.os_family.as_str()).unwrap_or("unknown")), &mut timeline);

    let http = if options.do_http {
        let url = options.http_url.clone().unwrap_or_else(|| {
            if host.parse::<std::net::IpAddr>().is_ok() {
                format!("http://{host}/")
            } else {
                format!("https://{host}/")
            }
        });
        let probe = http_probe(&url, options.policy, timeout, options.do_jarm);
        log("http", "http-probe",
            format!("{} status={:?} title={:?}", probe.final_url, probe.status, probe.title), &mut timeline);
        Some(probe)
    } else {
        None
    };

    // Merge HTTP-probe identification into services (banner grab
    // cannot identify HTTP on a non-standard silent port).
    if let Some(probe) = &http {
        if probe.status.is_some() {
            if let Some((scheme, _host, port, _path)) = split_url(&probe.final_url) {
                let entry = ServiceIdentification {
                    port,
                    transport: "tcp".into(),
                    registry_service: service_label(port, "tcp"),
                    probe_kind: if scheme == "https" { "tls-http".into() } else { "http".into() },
                    identified_service: scheme,
                    product: probe.server.clone(),
                    version: None,
                    confidence: 0.95,
                    evidence: format!("HTTP probe status {:?}", probe.status),
                };
                if let Some(existing) = services.iter_mut().find(|s| s.port == port && s.transport == "tcp") {
                    *existing = entry;
                } else {
                    services.push(entry);
                }
            }
        }
    }

    let dns = if options.do_dns && host.parse::<std::net::IpAddr>().is_err() {
        let report = dns_suite(host, &options.resolver, timeout);
        log("dns", "dns-suite",
            format!("{} record types, wildcard={}", report.records.len(), report.wildcard), &mut timeline);
        Some(report)
    } else {
        None
    };

    let mut subdomains = Vec::new();
    if options.passive_subdomains && host.parse::<std::net::IpAddr>().is_err() {
        // crt.sh CT log query (public passive source).
        let path = format!("/?q=%25.{}&output=json", host);
        match https_get_raw("crt.sh", 443, &path, TargetPolicy::NamedHost, Duration::from_secs(10), 1_048_576) {
            Ok((raw, _, _)) => {
                let parsed = parse_http_response(&raw);
                let names = parse_crtsh_names(&String::from_utf8_lossy(&parsed.body), host);
                log("subdomains", "passive-crtsh", format!("{} names", names.len()), &mut timeline);
                for name in names.into_iter().take(256) {
                    subdomains.push(SubdomainFinding {
                        name,
                        addresses: Vec::new(),
                        source: "crt.sh-ct-log".into(),
                    });
                }
            }
            Err(e) => log("subdomains", "passive-crtsh-error", e, &mut timeline),
        }
    }
    if !options.subdomain_words.is_empty() && host.parse::<std::net::IpAddr>().is_err() {
        let wildcard_values = dns.as_ref().map(|d| d.wildcard_values.clone()).unwrap_or_default();
        let found = subdomain_wordlist(host, &options.subdomain_words, &options.resolver, timeout, &wildcard_values);
        log("subdomains", "wordlist-dns", format!("{} found", found.len()), &mut timeline);
        subdomains.extend(found);
    }

    let templates = if options.do_templates {
        let base = http.as_ref().map(|h| h.final_url.clone())
            .or_else(|| options.http_url.clone())
            .unwrap_or_else(|| format!("http://{host}/"));
        let findings = run_templates(&base, &builtin_templates(), options.policy, timeout)?;
        log("templates", "safe-template-checks",
            format!("{} run, {} matched", findings.len(),
                findings.iter().filter(|f| f.matched).count()), &mut timeline);
        findings
    } else {
        Vec::new()
    };

    log("done", "suite-done", format!("elapsed {}ms", started.elapsed().as_millis()), &mut timeline);
    Ok(SuiteReport {
        schema: "unified-scanner-suite/1",
        host: host.into(),
        resolved,
        timing,
        adaptive_rtt: rtt,
        discovery,
        syn_scan: syn_scan_status(),
        tcp,
        udp,
        services,
        os_guesses,
        http,
        dns,
        passive_sources: passive_sources(),
        subdomains,
        templates,
        registry_coverage: registry_coverage(),
        timeline,
        elapsed_ms: started.elapsed().as_millis(),
        notes: vec![
            "JSON is the single output schema".into(),
            "SYN/ICMP/SCTP/DCCP raw scans are permission-required and fail closed".into(),
            "OS guesses are heuristic".into(),
            "Template checks are GET-only safe exposure checks".into(),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timing_and_adaptive_rtt() {
        assert_eq!(timing_template(0).name, "paranoid");
        assert_eq!(timing_template(5).name, "insane");
        assert_eq!(timing_template(99).level, 3);
        let mut rtt = AdaptiveRtt::new(500.0);
        for _ in 0..10 {
            rtt.observe(50.0);
        }
        assert!(rtt.timeout() < Duration::from_millis(500));
        assert!(rtt.timeout() >= Duration::from_millis(100));
    }

    #[test]
    fn os_heuristic_labels() {
        let guesses = os_fingerprint(&OsSignals {
            ttl: Some(117),
            tcp_window: Some(64240),
            banner_hints: vec!["SSH-2.0-OpenSSH_9.6 Ubuntu".into()],
            ..Default::default()
        });
        assert!(guesses.iter().all(|g| g.heuristic));
        assert!(guesses.iter().any(|g| g.os_family.contains("Windows")));
        assert!(guesses.iter().any(|g| g.os_family.contains("Ubuntu")));
        let unknown = os_fingerprint(&OsSignals::default());
        assert_eq!(unknown[0].os_family, "unknown");
    }

    #[test]
    fn http_parse_title_tech() {
        let raw = b"HTTP/1.1 200 OK\r\nServer: nginx/1.25.4\r\nSet-Cookie: secret=1\r\n\r\n<html><head><title> Example  Site </title></head><body>wp-content</body></html>";
        let parsed = parse_http_response(raw);
        assert_eq!(parsed.status, Some(200));
        assert_eq!(extract_title(&parsed.body).as_deref(), Some("Example Site"));
        let tech = detect_technologies(&parsed.headers, &parsed.body);
        assert!(tech.contains(&"nginx".to_string()));
        assert!(tech.contains(&"WordPress".to_string()));
        // Cookie values never retained.
        assert!(parsed.headers.iter().any(|(n, v)| n == "set-cookie" && v == "[redacted]"));
    }

    #[test]
    fn templates_safe_and_match() {
        for template in builtin_templates() {
            validate_template(&template).unwrap();
        }
        let git = &builtin_templates()[0];
        let parsed = parse_http_response(b"HTTP/1.1 200 OK\r\n\r\nref: refs/heads/main\n");
        let finding = evaluate_template(git, "http://x/.git/HEAD", &parsed);
        assert!(finding.matched);
        assert_eq!(finding.extracted[0].1, "refs/heads/main");
        let bad = SafeTemplate {
            id: "bad", name: "bad", severity: "low", method: "POST", path: "/x",
            matchers: vec![], extractors: vec![], description: "",
        };
        assert!(validate_template(&bad).is_err());
    }

    #[test]
    fn crtsh_parse_and_options_inventory() {
        let json = r#"[{"name_value":"www.example.com\n*.api.example.com\nother.org"}]"#;
        assert_eq!(
            parse_crtsh_names(json, "example.com"),
            vec!["api.example.com".to_string(), "www.example.com".to_string()]
        );
        assert_eq!(options_inventory().len(), 22);
        assert!(agent_tool_scenarios().len() >= 5);
        // Inventory is JSON-serializable for agents.
        assert!(serde_json::to_string(&options_inventory()).is_ok());
        assert!(serde_json::to_string(&agent_tool_scenarios()).is_ok());
    }

    #[test]
    fn udp_open_closed_and_suite_loopback_json() {
        // Local UDP echo + TCP HTTP + TCP SSH-banner services.
        let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
        let udp_port = udp.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let mut buf = [0u8; 512];
            // Connected reply: some sandboxes block send_to replies.
            if let Ok((n, from)) = udp.recv_from(&mut buf) {
                let _ = udp.connect(from);
                let _ = udp.send(&buf[..n]);
                for _ in 0..8 {
                    match udp.recv(&mut buf) {
                        Ok(n) => { let _ = udp.send(&buf[..n]); }
                        Err(_) => break,
                    }
                }
            }
        });
        let http_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let http_port = http_listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for _ in 0..16 {
                let Ok((mut stream, _)) = http_listener.accept() else { break };
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf);
                let request = String::from_utf8_lossy(&buf).into_owned();
                let body = if request.contains("/favicon.ico") {
                    "ICON".to_string()
                } else if request.contains("/robots.txt") {
                    "User-agent: *\n".to_string()
                } else {
                    "<html><head><title>Local Suite</title></head><body>hello</body></html>".to_string()
                };
                let _ = stream.write_all(format!(
                    "HTTP/1.1 200 OK\r\nServer: nginx/1.25.4\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(), body
                ).as_bytes());
            }
        });
        let options = SuiteOptions {
            policy: TargetPolicy::LoopbackOnly,
            ports: vec![http_port],
            udp_ports: vec![udp_port],
            http_url: Some(format!("http://127.0.0.1:{http_port}/")),
            do_dns: false,
            do_templates: true,
            authorized: true,
            ..Default::default()
        };
        let report = run_suite("127.0.0.1", &options).unwrap();
        assert!(report.discovery.as_ref().unwrap().up);
        assert_eq!(report.tcp.as_ref().unwrap().open_ports, vec![http_port]);
        assert_eq!(report.udp[0].state, "open");
        let http = report.http.as_ref().unwrap();
        assert_eq!(http.status, Some(200));
        assert_eq!(http.title.as_deref(), Some("Local Suite"));
        assert!(http.technologies.contains(&"nginx".to_string()));
        assert!(http.favicon_hash.is_some());
        assert!(http.body_sha256.is_some());
        assert!(report.templates.iter().any(|t| t.template_id == "exposure.robots" && t.matched));
        let closed_udp = UdpSocket::bind("127.0.0.1:0").unwrap()
            .local_addr().unwrap().port();
        let closed_results = udp_scan("127.0.0.1", "127.0.0.1", &[closed_udp],
            Duration::from_millis(900), 0);
        assert_eq!(closed_results[0].state, "closed");
        assert_eq!(report.syn_scan.result, "permission-required");
        assert!(!report.timeline.is_empty());
        let json = report.to_json().unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["schema"], "unified-scanner-suite/1");
        // Unauthorized template mode is refused before traffic.
        let refused = run_suite("127.0.0.1", &SuiteOptions {
            do_templates: true,
            authorized: false,
            ..options.clone()
        });
        assert!(refused.is_err());
    }
}
