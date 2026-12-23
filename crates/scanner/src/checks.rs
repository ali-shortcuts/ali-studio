//! Deeper scanner checks, native Rust (mr-scanner core role).
//!
//! - DNS-over-HTTPS (DoH) / DNS-over-TLS (DoT) reachability as plain TCP
//!   probes. A TCP connect proves only that the port is reachable: it does
//!   NOT prove a TLS handshake succeeds or that the endpoint answers DNS
//!   queries. Every result therefore carries `protocol_verified: false`.
//! - HTTP security-header audit from a raw response string (no I/O, so it
//!   can audit a banner/response captured elsewhere).
//! - CIDR range expansion with hard caps, so a stray `/0` can never turn
//!   into an unbounded allocation or scan list.
//! - Service fingerprinting from a banner string, with the probed port as
//!   a low-confidence hint only when the banner says nothing.

use serde::Serialize;
use std::net::IpAddr;
use std::time::Duration;

use crate::monitor;
use crate::{probe_port_detailed, resolve_monitored};

// ---------------------------------------------------------------------------
// DNS-over-HTTPS / DNS-over-TLS port checks (TCP probes)
// ---------------------------------------------------------------------------

/// Standard DoT port (RFC 7858).
pub const DOT_PORT: u16 = 853;
/// Standard DoH port: DoH runs over HTTPS (RFC 8484).
pub const DOH_PORT: u16 = 443;

/// Well-known public resolvers offering both DoH and DoT. These are the
/// three providers mr-scanner's multi-resolver DNS already uses.
pub const KNOWN_RESOLVERS: &[(&str, &str)] = &[
    ("Cloudflare", "1.1.1.1"),
    ("Google", "8.8.8.8"),
    ("Quad9", "9.9.9.9"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum DnsTransport {
    /// DNS-over-HTTPS, TCP 443.
    Doh,
    /// DNS-over-TLS, TCP 853.
    Dot,
}

impl DnsTransport {
    pub fn port(self) -> u16 {
        match self {
            DnsTransport::Doh => DOH_PORT,
            DnsTransport::Dot => DOT_PORT,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            DnsTransport::Doh => "DoH",
            DnsTransport::Dot => "DoT",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct DnsTransportCheck {
    /// IP literal that was probed.
    pub target: String,
    /// Provider name when the target came from [`KNOWN_RESOLVERS`].
    pub resolver: Option<String>,
    pub transport: DnsTransport,
    pub port: u16,
    /// TCP connect succeeded.
    pub open: bool,
    pub banner: Option<String>,
    pub latency_ms: u128,
    /// Always `false` here: a TCP probe cannot verify TLS or DNS answers.
    /// Kept as an explicit field so callers never over-claim a result.
    pub protocol_verified: bool,
    pub note: String,
}

fn transport_check(
    ip: &str,
    resolver: Option<&str>,
    transport: DnsTransport,
    timeout: Duration,
) -> DnsTransportCheck {
    transport_check_monitored(ip, resolver, transport, timeout, monitor::default_monitor().as_ref(), None)
}

fn transport_check_monitored(
    ip: &str,
    resolver: Option<&str>,
    transport: DnsTransport,
    timeout: Duration,
    monitor: Option<&unified_core::bug_monitor::BugMonitor>,
    parent_correlation_id: Option<&str>,
) -> DnsTransportCheck {
    let (result, failure) = probe_port_detailed(ip, transport.port(), timeout);
    if let Some(f) = &failure {
        // An unreachable DoH/DoT endpoint is a check failure with an
        // exact cause (refused vs timeout), recorded once here.
        let resolver_name = resolver.unwrap_or("").to_string();
        monitor::record_failure(
            monitor, parent_correlation_id, "dns_transport_check", Some(ip), f,
            |ev| {
                let ev = ev
                    .detail_text("transport", transport.label())
                    .detail_int("port", transport.port() as i64)
                    .detail_int("timeout_ms", timeout.as_millis() as i64)
                    .detail_bool("protocol_verified", false);
                if resolver_name.is_empty() { ev } else { ev.detail_text("resolver", &resolver_name) }
            },
        );
    }
    let note = if result.open {
        format!(
            "{} TCP port {} reachable; TLS handshake and DNS answer not verified",
            transport.label(),
            transport.port()
        )
    } else {
        format!(
            "{} TCP port {} not reachable",
            transport.label(),
            transport.port()
        )
    };
    DnsTransportCheck {
        target: ip.to_string(),
        resolver: resolver.map(str::to_string),
        transport,
        port: transport.port(),
        open: result.open,
        banner: result.banner,
        latency_ms: result.latency_ms,
        protocol_verified: false,
        note,
    }
}

/// Probe the DoT port (853) of an IP literal.
pub fn check_dot(ip: &str, timeout: Duration) -> DnsTransportCheck {
    transport_check(ip, None, DnsTransport::Dot, timeout)
}

/// Probe the DoH port (443) of an IP literal. Note this is just HTTPS
/// reachability; any web server on 443 would also pass this probe.
pub fn check_doh(ip: &str, timeout: Duration) -> DnsTransportCheck {
    transport_check(ip, None, DnsTransport::Doh, timeout)
}

/// Probe both DoH and DoT ports of an IP literal, DoH first.
pub fn check_dns_transports(ip: &str, timeout: Duration) -> Vec<DnsTransportCheck> {
    vec![check_doh(ip, timeout), check_dot(ip, timeout)]
}

/// Resolve a hostname, then probe both DoH and DoT ports of its first
/// address. The probed IP is recorded in each result's `target`.
pub fn check_dns_transports_for_host(
    host: &str,
    timeout: Duration,
) -> Result<Vec<DnsTransportCheck>, String> {
    let resolved = resolve_monitored(host, monitor::default_monitor().as_ref(), None, "dns_resolve")?;
    Ok(check_dns_transports(&resolved[0], timeout))
}

/// Probe DoH and DoT ports of every resolver in [`KNOWN_RESOLVERS`],
/// sequentially (6 probes; `timeout` applies per probe).
pub fn check_known_resolvers(timeout: Duration) -> Vec<DnsTransportCheck> {
    check_known_resolvers_monitored(timeout, monitor::default_monitor().as_ref(), None)
}

/// [`check_dot`] recording into an explicit monitor.
pub fn check_dot_with_monitor(
    ip: &str,
    timeout: Duration,
    monitor: &unified_core::bug_monitor::BugMonitor,
) -> DnsTransportCheck {
    transport_check_monitored(ip, None, DnsTransport::Dot, timeout, Some(monitor), None)
}

/// [`check_doh`] recording into an explicit monitor.
pub fn check_doh_with_monitor(
    ip: &str,
    timeout: Duration,
    monitor: &unified_core::bug_monitor::BugMonitor,
) -> DnsTransportCheck {
    transport_check_monitored(ip, None, DnsTransport::Doh, timeout, Some(monitor), None)
}

/// [`check_dns_transports`] recording into an explicit monitor.
pub fn check_dns_transports_with_monitor(
    ip: &str,
    timeout: Duration,
    monitor: &unified_core::bug_monitor::BugMonitor,
) -> Vec<DnsTransportCheck> {
    vec![
        transport_check_monitored(ip, None, DnsTransport::Doh, timeout, Some(monitor), None),
        transport_check_monitored(ip, None, DnsTransport::Dot, timeout, Some(monitor), None),
    ]
}

/// [`check_dns_transports_for_host`] recording into an explicit monitor.
pub fn check_dns_transports_for_host_with_monitor(
    host: &str,
    timeout: Duration,
    monitor: &unified_core::bug_monitor::BugMonitor,
) -> Result<Vec<DnsTransportCheck>, String> {
    let resolved = resolve_monitored(host, Some(monitor), None, "dns_resolve")?;
    Ok(check_dns_transports_with_monitor(&resolved[0], timeout, monitor))
}

/// [`check_known_resolvers`] recording into an explicit monitor.
pub fn check_known_resolvers_with_monitor(
    timeout: Duration,
    monitor: &unified_core::bug_monitor::BugMonitor,
) -> Vec<DnsTransportCheck> {
    check_known_resolvers_monitored(timeout, Some(monitor), None)
}

pub(crate) fn check_known_resolvers_monitored(
    timeout: Duration,
    monitor: Option<&unified_core::bug_monitor::BugMonitor>,
    parent_correlation_id: Option<&str>,
) -> Vec<DnsTransportCheck> {
    let mut checks = Vec::with_capacity(KNOWN_RESOLVERS.len() * 2);
    for (name, ip) in KNOWN_RESOLVERS {
        for transport in [DnsTransport::Doh, DnsTransport::Dot] {
            checks.push(transport_check_monitored(
                ip, Some(name), transport, timeout, monitor, parent_correlation_id,
            ));
        }
    }
    checks
}

// ---------------------------------------------------------------------------
// HTTP security-header audit (raw response string, no I/O)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Severity {
    Info,
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, Serialize)]
pub struct HeaderFinding {
    pub header: String,
    pub severity: Severity,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct HeaderAudit {
    /// HTTP status code from the status line, if one could be parsed.
    pub status: Option<u16>,
    /// Security headers (or equivalents) that are present, checklist order.
    pub present: Vec<String>,
    /// Security headers (or equivalents) that are missing, checklist order.
    pub missing: Vec<String>,
    pub findings: Vec<HeaderFinding>,
    /// 0..=100, deductions per finding as documented in `audit_http_headers`.
    pub score: u8,
    /// A (>=90), B (>=75), C (>=60), D (>=40), otherwise F.
    pub grade: char,
}

/// Parse a raw HTTP response into (status, headers). Header names are
/// lowercased; values are trimmed. Parsing stops at the blank line, so a
/// body that happens to contain `Name: value` lines is never audited.
/// Folded continuation lines (starting with space/tab) are appended to the
/// previous header value.
/// Status code from an `HTTP/x.y NNN ...` line: exactly three
/// digits, 100..=599. `HTTP/1.1 2000` is not a status (wave 12).
pub(crate) fn parse_status_line(line: &str) -> Option<u16> {
    let line = line.trim();
    if !line.to_ascii_lowercase().starts_with("http/") {
        return None;
    }
    let code = line.split_whitespace().nth(1)?;
    if code.len() != 3 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    code.parse::<u16>().ok().filter(|c| (100..=599).contains(c))
}

fn parse_http_response(raw: &str) -> (Option<u16>, Vec<(String, String)>) {
    // Wave 12: interim 1xx blocks (100 Continue, 103 Early Hints)
    // precede the real response; grading the interim block missed
    // the final response's headers entirely. Skip 1xx blocks
    // (except 101 Switching Protocols, which is final) and audit
    // the first final response. Bare header blocks still work.
    let mut rest = raw;
    loop {
        let mut lines = rest.lines();
        let Some(first) = lines.next() else {
            return (None, Vec::new());
        };
        let first_trimmed = first.trim();
        if first_trimmed.to_ascii_lowercase().starts_with("http/") {
            let status = parse_status_line(first_trimmed);
            if matches!(status, Some(100..=199)) && status != Some(101) {
                // Skip to just past this block's blank line.
                let mut offset = 0usize;
                let mut skipped = false;
                let mut seen_first = false;
                for chunk in rest.split_inclusive('\n') {
                    offset += chunk.len();
                    if !seen_first {
                        seen_first = true;
                        continue;
                    }
                    if chunk.trim().is_empty() {
                        skipped = true;
                        break;
                    }
                }
                if !skipped || offset >= rest.len() {
                    return (status, Vec::new());
                }
                rest = &rest[offset..];
                continue;
            }
            let mut headers: Vec<(String, String)> = Vec::new();
            for line in lines {
                if line.trim().is_empty() {
                    break;
                }
                if line.starts_with(' ') || line.starts_with('\t') {
                    if let Some((_, value)) = headers.last_mut() {
                        value.push(' ');
                        value.push_str(line.trim());
                    }
                    continue;
                }
                if let Some((name, value)) = line.split_once(':') {
                    headers.push((
                        name.trim().to_ascii_lowercase(),
                        value.trim().to_string(),
                    ));
                }
            }
            return (status, headers);
        }
        // Bare header block with no status line.
        let mut headers: Vec<(String, String)> = Vec::new();
        if let Some((name, value)) = first.split_once(':') {
            headers.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
        }
        for line in lines {
            if line.trim().is_empty() {
                break;
            }
            if line.starts_with(' ') || line.starts_with('\t') {
                if let Some((_, value)) = headers.last_mut() {
                    value.push(' ');
                    value.push_str(line.trim());
                }
                continue;
            }
            if let Some((name, value)) = line.split_once(':') {
                headers.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
            }
        }
        return (None, headers);
    }
}

fn header_value<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_str())
}

/// Audit the security headers of a raw HTTP response string.
///
/// Checklist: Strict-Transport-Security, Content-Security-Policy,
/// X-Content-Type-Options, framing protection (X-Frame-Options or CSP
/// `frame-ancestors`), Referrer-Policy, Permissions-Policy and
/// Cross-Origin-Opener-Policy. `Server` / `X-Powered-By` disclosure is
/// flagged. Score starts at 100 and loses points for missing or weak
/// values (missing HSTS/CSP cost the most); it is a triage signal, not a
/// compliance verdict.
pub fn audit_http_headers(raw: &str) -> HeaderAudit {
    let (status, headers) = parse_http_response(raw);
    let mut present: Vec<String> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    let mut findings: Vec<HeaderFinding> = Vec::new();
    let mut score: i32 = 100;

    let mut finding = |header: &str, severity: Severity, message: &str, deduction: i32| {
        findings.push(HeaderFinding {
            header: header.to_string(),
            severity,
            message: message.to_string(),
        });
        score -= deduction;
    };

    if status.is_none() {
        finding(
            "Status-Line",
            Severity::Medium,
            "no parseable HTTP status line; input may not be a raw HTTP response",
            10,
        );
    }

    // Strict-Transport-Security
    match header_value(&headers, "strict-transport-security") {
        None => {
            missing.push("Strict-Transport-Security".into());
            finding(
                "Strict-Transport-Security",
                Severity::High,
                "missing; browsers may fall back to plain HTTP",
                20,
            );
        }
        Some(value) => {
            present.push("Strict-Transport-Security".into());
            let lower = value.to_ascii_lowercase();
            let max_age = lower.split(';').find_map(|part| {
                part.trim()
                    .strip_prefix("max-age=")
                    .and_then(|n| n.trim().parse::<u64>().ok())
            });
            match max_age {
                None | Some(0) => finding(
                    "Strict-Transport-Security",
                    Severity::High,
                    "max-age missing or 0; HSTS is effectively disabled",
                    10,
                ),
                Some(age) if age < 15_552_000 => finding(
                    "Strict-Transport-Security",
                    Severity::Medium,
                    "max-age under 180 days; consider at least 31536000",
                    5,
                ),
                _ => {}
            }
            if !lower
                .split(';')
                .any(|part| part.trim() == "includesubdomains")
            {
                finding(
                    "Strict-Transport-Security",
                    Severity::Info,
                    "includeSubDomains not set; subdomains are not covered",
                    0,
                );
            }
        }
    }

    // Content-Security-Policy
    let csp = header_value(&headers, "content-security-policy");
    match csp {
        None => {
            missing.push("Content-Security-Policy".into());
            finding(
                "Content-Security-Policy",
                Severity::High,
                "missing; no browser-side restriction on script/resource origins",
                20,
            );
        }
        Some(value) => {
            present.push("Content-Security-Policy".into());
            // Directive-aware (wave 12): 'unsafe-inline' in a
            // report-uri path or a style directive is not script
            // XSS, and browsers ignore 'unsafe-inline' for scripts
            // when a nonce/hash source is present in the directive.
            let lower = value.to_ascii_lowercase();
            let directives: Vec<Vec<&str>> = lower
                .split(';')
                .map(|d| d.split_whitespace().collect())
                .filter(|d: &Vec<&str>| !d.is_empty())
                .collect();
            let script_directive = |name: &str| {
                matches!(
                    name,
                    "default-src" | "script-src" | "script-src-elem" | "script-src-attr"
                )
            };
            let unsafe_inline = directives.iter().any(|d| {
                script_directive(d[0])
                    && d.contains(&"'unsafe-inline'")
                    && !d.iter().any(|t| {
                        t.starts_with("'nonce-")
                            || t.starts_with("'sha256-")
                            || t.starts_with("'sha384-")
                            || t.starts_with("'sha512-")
                    })
            });
            if unsafe_inline {
                finding(
                    "Content-Security-Policy",
                    Severity::Medium,
                    "'unsafe-inline' allows inline scripts, weakening XSS protection",
                    10,
                );
            }
            let unsafe_eval = directives.iter().any(|d| {
                script_directive(d[0]) && d.contains(&"'unsafe-eval'")
            });
            if unsafe_eval {
                finding(
                    "Content-Security-Policy",
                    Severity::Medium,
                    "'unsafe-eval' allows eval()-style code execution",
                    10,
                );
            }
            let wildcard = directives.iter().any(|d| {
                script_directive(d[0])
                    && d[1..]
                        .iter()
                        .any(|t| matches!(*t, "*" | "https:" | "http:" | "data:" | "blob:"))
            });
            if wildcard {
                finding(
                    "Content-Security-Policy",
                    Severity::Medium,
                    "wildcard/scheme-wide source in script directives allows scripts from any origin",
                    10,
                );
            }
        }
    }

    // X-Content-Type-Options
    match header_value(&headers, "x-content-type-options") {
        None => {
            missing.push("X-Content-Type-Options".into());
            finding(
                "X-Content-Type-Options",
                Severity::Medium,
                "missing; browsers may MIME-sniff responses",
                10,
            );
        }
        Some(value) if value.trim().eq_ignore_ascii_case("nosniff") => {
            present.push("X-Content-Type-Options".into());
        }
        Some(_) => {
            present.push("X-Content-Type-Options".into());
            finding(
                "X-Content-Type-Options",
                Severity::Medium,
                "present but not 'nosniff', so it has no effect",
                10,
            );
        }
    }

    // Framing protection: X-Frame-Options, or CSP frame-ancestors.
    // Wave 12: parse the directive — "frame-ancestors *" allows
    // every site to frame the page (not protection), and the word
    // inside a report-uri path is not a directive at all.
    let framing_label = "X-Frame-Options / CSP frame-ancestors";
    let frame_ancestors: Option<Vec<String>> = csp.and_then(|v| {
        v.to_ascii_lowercase().split(';').find_map(|d| {
            let mut tokens = d.split_whitespace();
            if tokens.next() == Some("frame-ancestors") {
                Some(tokens.map(str::to_string).collect())
            } else {
                None
            }
        })
    });
    let csp_frames = frame_ancestors
        .as_ref()
        .is_some_and(|sources| {
            !sources.is_empty()
                && !sources
                    .iter()
                    .any(|t| matches!(t.as_str(), "*" | "https:" | "http:"))
        });
    if frame_ancestors.is_some() && !csp_frames {
        finding(
            "X-Frame-Options",
            Severity::Medium,
            "CSP frame-ancestors allows any origin to frame this page (clickjacking)",
            10,
        );
    }
    match header_value(&headers, "x-frame-options") {
        Some(value) => {
            present.push(framing_label.into());
            let v = value.trim().to_ascii_uppercase();
            if v != "DENY" && v != "SAMEORIGIN" && !csp_frames {
                finding(
                    "X-Frame-Options",
                    Severity::Low,
                    "value is neither DENY nor SAMEORIGIN; prefer CSP frame-ancestors",
                    5,
                );
            }
        }
        None if csp_frames => present.push(framing_label.into()),
        // Weak frame-ancestors already produced its finding above;
        // do not double-count it as missing.
        None if frame_ancestors.is_some() => present.push(framing_label.into()),
        None => {
            missing.push(framing_label.into());
            finding(
                "X-Frame-Options",
                Severity::Medium,
                "no X-Frame-Options and no CSP frame-ancestors; page can be framed (clickjacking)",
                10,
            );
        }
    }

    // Referrer-Policy. Browsers use the LAST recognized token in
    // a comma list (fallback syntax), so "unsafe-url, strict-origin"
    // is strict, and an unrecognized value is no policy at all.
    match header_value(&headers, "referrer-policy") {
        None => {
            missing.push("Referrer-Policy".into());
            finding(
                "Referrer-Policy",
                Severity::Low,
                "missing; full URLs may leak to third parties via Referer",
                5,
            );
        }
        Some(value) => {
            const KNOWN: &[&str] = &[
                "no-referrer", "no-referrer-when-downgrade", "origin",
                "origin-when-cross-origin", "same-origin", "strict-origin",
                "strict-origin-when-cross-origin", "unsafe-url",
            ];
            let effective = value
                .to_ascii_lowercase()
                .split(',')
                .map(|t| t.trim().to_string())
                .filter(|t| KNOWN.contains(&t.as_str()))
                .last();
            match effective.as_deref() {
                None => {
                    missing.push("Referrer-Policy".into());
                    finding(
                        "Referrer-Policy",
                        Severity::Low,
                        "value is not a recognized policy; browsers ignore it",
                        5,
                    );
                }
                Some("unsafe-url") => {
                    present.push("Referrer-Policy".into());
                    finding(
                        "Referrer-Policy",
                        Severity::Medium,
                        "'unsafe-url' sends the full URL even to insecure origins",
                        10,
                    );
                }
                Some(_) => present.push("Referrer-Policy".into()),
            }
        }
    }

    // Permissions-Policy: present-but-wildcard for sensitive
    // features grants them to every embedded origin.
    match header_value(&headers, "permissions-policy") {
        Some(value) => {
            present.push("Permissions-Policy".into());
            let lower = value.to_ascii_lowercase();
            // Wave 16: tolerate spaces and allowlist forms
            // ("camera = *", "camera=(self *)"); a bare "*" token in
            // the feature's allowlist grants every origin. Quoted
            // origins never equal the bare token, so they stay clean.
            let wildcard_sensitive = [
                "camera", "microphone", "geolocation", "payment",
                "usb", "serial", "bluetooth",
            ]
            .iter()
            .any(|feature| {
                lower.split(',').any(|directive| {
                    let Some((name, allowlist)) = directive.split_once('=') else {
                        return false;
                    };
                    name.trim() == *feature
                        && allowlist
                            .trim()
                            .trim_start_matches('(')
                            .trim_end_matches(')')
                            .split_whitespace()
                            .any(|token| token == "*")
                })
            });
            if wildcard_sensitive {
                finding(
                    "Permissions-Policy",
                    Severity::Medium,
                    "sensitive feature (camera/microphone/geolocation/payment) allowed for all origins (*)",
                    5,
                );
            }
        }
        None => {
            missing.push("Permissions-Policy".into());
            finding(
                "Permissions-Policy",
                Severity::Low,
                "missing; camera/microphone/geolocation etc. are not restricted by policy",
                5,
            );
        }
    }

    // Cross-Origin-Opener-Policy: unsafe-none is the default and
    // provides no isolation; an unknown value is ignored.
    match header_value(&headers, "cross-origin-opener-policy") {
        Some(value)
            if matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "same-origin" | "same-origin-allow-popups" | "noopener-allow-popups"
            ) =>
        {
            present.push("Cross-Origin-Opener-Policy".into());
        }
        Some(_) => {
            present.push("Cross-Origin-Opener-Policy".into());
            finding(
                "Cross-Origin-Opener-Policy",
                Severity::Low,
                "value provides no opener isolation (unsafe-none or unrecognized)",
                5,
            );
        }
        None => {
            missing.push("Cross-Origin-Opener-Policy".into());
            finding(
                "Cross-Origin-Opener-Policy",
                Severity::Low,
                "missing; cross-origin windows can retain a reference to this page",
                5,
            );
        }
    }

    // Information disclosure.
    if let Some(server) = header_value(&headers, "server") {
        if server.chars().any(|c| c.is_ascii_digit()) {
            finding(
                "Server",
                Severity::Low,
                "Server header appears to disclose a version number",
                5,
            );
        }
    }
    if header_value(&headers, "x-powered-by").is_some() {
        finding(
            "X-Powered-By",
            Severity::Low,
            "X-Powered-By discloses the application stack; remove it",
            5,
        );
    }

    let score = score.clamp(0, 100) as u8;
    let grade = match score {
        90..=100 => 'A',
        75..=89 => 'B',
        60..=74 => 'C',
        40..=59 => 'D',
        _ => 'F',
    };

    HeaderAudit {
        status,
        present,
        missing,
        findings,
        score,
        grade,
    }
}

// ---------------------------------------------------------------------------
// CIDR range expansion with caps
// ---------------------------------------------------------------------------

/// Default maximum number of addresses [`expand_cidr`] will return
/// (a /22 IPv4 range). Larger ranges must ask for a bigger cap explicitly.
pub const MAX_CIDR_HOSTS: usize = 1024;
/// Absolute ceiling no caller-supplied cap can exceed, so expansion can
/// never allocate an unbounded list.
pub const HARD_MAX_CIDR_HOSTS: usize = 65_536;

fn parse_cidr(cidr: &str) -> Result<(IpAddr, u32), String> {
    let (addr, prefix) = cidr
        .trim()
        .split_once('/')
        .ok_or_else(|| format!("cidr {cidr}: expected address/prefix"))?;
    let ip: IpAddr = addr
        .trim()
        .parse()
        .map_err(|_| format!("cidr {cidr}: invalid IP address"))?;
    let prefix: u32 = prefix
        .trim()
        .parse()
        .map_err(|_| format!("cidr {cidr}: invalid prefix length"))?;
    let bits = if ip.is_ipv4() { 32 } else { 128 };
    if prefix > bits {
        return Err(format!(
            "cidr {cidr}: prefix /{prefix} exceeds {bits} bits"
        ));
    }
    Ok((ip, prefix))
}

/// Number of addresses in a CIDR range, without expanding it. Errors for
/// an IPv6 `/0`, whose count (2^128) does not fit in a `u128`.
pub fn cidr_address_count(cidr: &str) -> Result<u128, String> {
    let (ip, prefix) = parse_cidr(cidr)?;
    let bits = if ip.is_ipv4() { 32 } else { 128 };
    let host_bits = bits - prefix;
    if host_bits >= 128 {
        return Err(format!("cidr {cidr}: address count exceeds u128"));
    }
    Ok(1u128 << host_bits)
}

/// Expand a CIDR range into every address it contains, network and
/// broadcast addresses included (a scanner wants to probe those too).
/// Host bits in the input are masked off, so `192.168.1.5/30` expands the
/// `192.168.1.4/30` range. Fails, without allocating the list, when the
/// range holds more than `cap` addresses; `cap` itself is clamped to
/// [`HARD_MAX_CIDR_HOSTS`].
pub fn expand_cidr_capped(cidr: &str, cap: usize) -> Result<Vec<String>, String> {
    expand_cidr_capped_monitored(cidr, cap, monitor::default_monitor().as_ref())
}

/// [`expand_cidr_capped`] recording a validation failure particle
/// into an explicit monitor.
pub fn expand_cidr_capped_with_monitor(
    cidr: &str,
    cap: usize,
    monitor: &unified_core::bug_monitor::BugMonitor,
) -> Result<Vec<String>, String> {
    expand_cidr_capped_monitored(cidr, cap, Some(monitor))
}

fn expand_cidr_capped_monitored(
    cidr: &str,
    cap: usize,
    monitor: Option<&unified_core::bug_monitor::BugMonitor>,
) -> Result<Vec<String>, String> {
    let result = expand_cidr_capped_inner(cidr, cap);
    if let Err(e) = &result {
        monitor::record_error(monitor, None, "cidr_expand", None, e, |ev| {
            ev.detail_text("cidr", cidr).detail_int("cap", cap as i64)
        });
    }
    result
}

fn expand_cidr_capped_inner(cidr: &str, cap: usize) -> Result<Vec<String>, String> {
    let (ip, prefix) = parse_cidr(cidr)?;
    let cap = cap.min(HARD_MAX_CIDR_HOSTS);
    if cap == 0 {
        return Err(format!("cidr {cidr}: cap must be at least 1"));
    }
    let count = cidr_address_count(cidr)?;
    if count > cap as u128 {
        return Err(format!(
            "cidr {cidr}: {count} addresses exceeds cap of {cap}"
        ));
    }

    let mut addresses = Vec::with_capacity(count as usize);
    match ip {
        IpAddr::V4(v4) => {
            let mask = if prefix == 0 {
                0
            } else {
                u32::MAX << (32 - prefix)
            };
            let network = u32::from(v4) & mask;
            for i in 0..count as u32 {
                addresses.push(std::net::Ipv4Addr::from(network + i).to_string());
            }
        }
        IpAddr::V6(v6) => {
            let mask = if prefix == 0 {
                0
            } else {
                u128::MAX << (128 - prefix)
            };
            let network = u128::from(v6) & mask;
            for i in 0..count {
                addresses.push(std::net::Ipv6Addr::from(network + i).to_string());
            }
        }
    }
    Ok(addresses)
}

/// Expand a CIDR range with the default [`MAX_CIDR_HOSTS`] cap.
pub fn expand_cidr(cidr: &str) -> Result<Vec<String>, String> {
    expand_cidr_capped(cidr, MAX_CIDR_HOSTS)
}

/// [`expand_cidr`] recording into an explicit monitor.
pub fn expand_cidr_with_monitor(
    cidr: &str,
    monitor: &unified_core::bug_monitor::BugMonitor,
) -> Result<Vec<String>, String> {
    expand_cidr_capped_with_monitor(cidr, MAX_CIDR_HOSTS, monitor)
}

// ---------------------------------------------------------------------------
// Service fingerprint from banner
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ServiceKind {
    Http,
    Https,
    Ssh,
    Smtp,
    Ftp,
    Pop3,
    Imap,
    Telnet,
    Dns,
    Dot,
    Tls,
    Mysql,
    Postgres,
    Redis,
    Vnc,
    Rdp,
    Unknown,
}

#[derive(Debug, Clone, Serialize)]
pub struct ServiceFingerprint {
    pub service: ServiceKind,
    pub product: Option<String>,
    pub version: Option<String>,
    /// 0..1. An explicit protocol greeting scores ~0.95, a keyword match
    /// ~0.8, and a bare port-number guess only 0.35.
    pub confidence: f64,
    /// First banner line (truncated), or the port hint that was used.
    pub evidence: String,
}

/// First dotted version number (`9.6`, `2.4.58`) in `text`, if any.
fn find_version(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            let candidate = text[start..i].trim_end_matches('.');
            if candidate.contains('.')
                && candidate
                    .split('.')
                    .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
            {
                return Some(candidate.to_string());
            }
        } else {
            i += 1;
        }
    }
    None
}

/// Canonical product name if any of `known` (lowercase needle, display
/// name) appears in the ASCII-lowercased banner, plus a version taken from
/// the text right after the product name when one is present there.
fn known_product(
    banner: &str,
    lower: &str,
    known: &[(&str, &str)],
) -> Option<(String, Option<String>)> {
    for (needle, display) in known {
        if let Some(pos) = lower.find(needle) {
            // `lower` is ASCII-lowercased, so byte offsets match `banner`.
            let after = &banner[pos + needle.len()..];
            let window: String = after.chars().take(32).collect();
            return Some((display.to_string(), find_version(&window)));
        }
    }
    None
}

fn fingerprint(
    service: ServiceKind,
    product: Option<String>,
    version: Option<String>,
    confidence: f64,
    evidence: String,
) -> ServiceFingerprint {
    ServiceFingerprint {
        service,
        product,
        version,
        confidence,
        evidence,
    }
}

pub(crate) fn port_hint(port: u16) -> Option<ServiceKind> {
    Some(match port {
        21 => ServiceKind::Ftp,
        22 => ServiceKind::Ssh,
        23 => ServiceKind::Telnet,
        25 | 465 | 587 => ServiceKind::Smtp,
        53 => ServiceKind::Dns,
        80 | 8000 | 8080 | 8888 => ServiceKind::Http,
        110 | 995 => ServiceKind::Pop3,
        143 | 993 => ServiceKind::Imap,
        443 | 8443 => ServiceKind::Https,
        853 => ServiceKind::Dot,
        3306 => ServiceKind::Mysql,
        3389 => ServiceKind::Rdp,
        5432 => ServiceKind::Postgres,
        5900 => ServiceKind::Vnc,
        6379 => ServiceKind::Redis,
        _ => return None,
    })
}

/// Identify a service from its banner. The banner always wins over the
/// port: SSH answering on 2222 (or HTTP on 22) is reported as what it
/// says it is. `port` is only a low-confidence fallback for an empty or
/// unrecognised banner.
pub fn fingerprint_banner(banner: &str, port: Option<u16>) -> ServiceFingerprint {
    let first_line = banner.lines().next().unwrap_or("").trim();
    let evidence: String = first_line.chars().take(120).collect();
    let lower = banner.to_ascii_lowercase();
    let lower_first = first_line.to_ascii_lowercase();

    // SSH greeting: SSH-<proto>-<software>[_<version>] ...
    if lower_first.starts_with("ssh-") {
        let software = first_line
            .splitn(3, '-')
            .nth(2)
            .unwrap_or("")
            .split_whitespace()
            .next()
            .unwrap_or("");
        let (product, version) = match software.split_once('_') {
            Some((name, rest)) => (
                Some(name.to_string()),
                find_version(rest).or_else(|| Some(rest.to_string())),
            ),
            None if !software.is_empty() => (Some(software.to_string()), find_version(software)),
            None => (None, None),
        };
        return fingerprint(ServiceKind::Ssh, product, version, 0.95, evidence);
    }

    // HTTP response, optionally with a Server header in the same capture.
    if lower_first.starts_with("http/") {
        let server = banner.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.trim()
                .eq_ignore_ascii_case("server")
                .then(|| value.trim().to_string())
        });
        let (product, version) = match server {
            Some(value) => match value.split_once('/') {
                Some((name, rest)) => (
                    Some(name.trim().to_string()),
                    find_version(rest),
                ),
                None => (
                    Some(value.split_whitespace().next().unwrap_or("").to_string()),
                    find_version(&value),
                ),
            },
            None => (None, None),
        };
        return fingerprint(ServiceKind::Http, product, version, 0.95, evidence);
    }

    // VNC (RFB protocol greeting).
    if lower_first.starts_with("rfb ") {
        return fingerprint(
            ServiceKind::Vnc,
            Some("RFB".into()),
            find_version(first_line),
            0.95,
            evidence,
        );
    }

    // Redis replies.
    if lower.contains("redis_version")
        || lower_first.starts_with("+pong")
        || lower_first.starts_with("-noauth")
        || lower_first.starts_with("-err unknown command")
    {
        let version = lower.find("redis_version").and_then(|pos| {
            find_version(&banner[pos + "redis_version".len()..])
        });
        return fingerprint(
            ServiceKind::Redis,
            Some("Redis".into()),
            version,
            0.9,
            evidence,
        );
    }

    // MySQL / MariaDB handshake banners (usually captured lossily).
    if lower.contains("mariadb") || lower.contains("mysql") {
        let product = if lower.contains("mariadb") {
            "MariaDB"
        } else {
            "MySQL"
        };
        return fingerprint(
            ServiceKind::Mysql,
            Some(product.into()),
            find_version(banner),
            0.85,
            evidence,
        );
    }

    if lower.contains("postgresql") || lower.contains("postgres") {
        return fingerprint(
            ServiceKind::Postgres,
            Some("PostgreSQL".into()),
            find_version(banner),
            0.8,
            evidence,
        );
    }

    // IMAP before POP3: Dovecot serves both, the greeting decides.
    if lower_first.starts_with("* ok") && (lower.contains("imap") || lower.contains("dovecot")) {
        let product = known_product(
            banner,
            &lower,
            &[("dovecot", "Dovecot"), ("courier", "Courier"), ("cyrus", "Cyrus")],
        );
        let (product, version) = match product {
            Some((p, v)) => (Some(p), v),
            None => (None, None),
        };
        return fingerprint(ServiceKind::Imap, product, version, 0.9, evidence);
    }
    if lower_first.starts_with("+ok") || lower.contains("pop3") {
        let product = known_product(
            banner,
            &lower,
            &[("dovecot", "Dovecot"), ("courier", "Courier")],
        );
        let (product, version) = match product {
            Some((p, v)) => (Some(p), v),
            None => (None, None),
        };
        return fingerprint(ServiceKind::Pop3, product, version, 0.85, evidence);
    }

    // 220 greetings are shared by FTP and SMTP; keywords decide, then port.
    if lower_first.starts_with("220") {
        let ftp = known_product(
            banner,
            &lower,
            &[
                ("vsftpd", "vsFTPd"),
                ("proftpd", "ProFTPD"),
                ("filezilla", "FileZilla"),
                ("pure-ftpd", "Pure-FTPd"),
            ],
        );
        if ftp.is_some() || lower.contains("ftp") {
            let (product, version) = match ftp {
                Some((p, v)) => (Some(p), v),
                None => (None, None),
            };
            return fingerprint(ServiceKind::Ftp, product, version, 0.9, evidence);
        }
        let smtp = known_product(
            banner,
            &lower,
            &[
                ("postfix", "Postfix"),
                ("exim", "Exim"),
                ("sendmail", "Sendmail"),
                ("microsoft esmtp", "Microsoft ESMTP"),
            ],
        );
        if smtp.is_some()
            || lower.contains("esmtp")
            || lower.contains("smtp")
            || lower.contains("mail")
        {
            let (product, version) = match smtp {
                Some((p, v)) => (Some(p), v),
                None => (None, None),
            };
            return fingerprint(ServiceKind::Smtp, product, version, 0.9, evidence);
        }
        match port {
            Some(21) => return fingerprint(ServiceKind::Ftp, None, None, 0.6, evidence),
            Some(25) | Some(465) | Some(587) => {
                return fingerprint(ServiceKind::Smtp, None, None, 0.6, evidence)
            }
            _ => return fingerprint(ServiceKind::Unknown, None, None, 0.4, evidence),
        }
    }

    if lower.contains("telnet") || (port == Some(23) && lower.contains("login:")) {
        return fingerprint(ServiceKind::Telnet, None, None, 0.75, evidence);
    }

    // A bare Server-style fragment with no status line.
    let web = known_product(
        banner,
        &lower,
        &[
            ("nginx", "nginx"),
            ("apache", "Apache"),
            ("microsoft-iis", "Microsoft-IIS"),
            ("cloudflare", "cloudflare"),
        ],
    );
    if let Some((product, version)) = web {
        return fingerprint(ServiceKind::Http, Some(product), version, 0.7, evidence);
    }

    // Nothing in the banner: fall back to the port, honestly low-confidence.
    if let Some(kind) = port.and_then(port_hint) {
        let evidence = if evidence.is_empty() {
            format!("no banner; port {} hint only", port.unwrap_or(0))
        } else {
            evidence
        };
        return fingerprint(kind, None, None, 0.35, evidence);
    }

    fingerprint(ServiceKind::Unknown, None, None, 0.1, evidence)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dns_transport_ports() {
        assert_eq!(DnsTransport::Dot.port(), 853);
        assert_eq!(DnsTransport::Doh.port(), 443);
        assert_eq!(DnsTransport::Dot.label(), "DoT");
        assert!(KNOWN_RESOLVERS.iter().any(|(name, _)| *name == "Quad9"));
    }

    #[test]
    fn dns_transport_probe_is_honest_about_verification() {
        // Localhost probes refuse fast; open/closed does not matter here,
        // only the shape and the honesty flag.
        let checks = check_dns_transports("127.0.0.1", Duration::from_millis(200));
        assert_eq!(checks.len(), 2);
        assert_eq!(checks[0].transport, DnsTransport::Doh);
        assert_eq!(checks[0].port, 443);
        assert_eq!(checks[1].transport, DnsTransport::Dot);
        assert_eq!(checks[1].port, 853);
        assert!(checks.iter().all(|c| !c.protocol_verified));
        assert!(checks.iter().all(|c| c.resolver.is_none()));
    }

    #[test]
    fn header_audit_strong_response_scores_a() {
        let raw = "HTTP/1.1 200 OK\r\n\
                   Strict-Transport-Security: max-age=31536000; includeSubDomains\r\n\
                   Content-Security-Policy: default-src 'self'; frame-ancestors 'none'\r\n\
                   X-Content-Type-Options: nosniff\r\n\
                   Referrer-Policy: strict-origin-when-cross-origin\r\n\
                   Permissions-Policy: camera=(), microphone=()\r\n\
                   Cross-Origin-Opener-Policy: same-origin\r\n\
                   Server: nginx\r\n\
                   \r\n\
                   X-Powered-By: should-not-be-audited-in-body\r\n";
        let audit = audit_http_headers(raw);
        assert_eq!(audit.status, Some(200));
        assert!(audit.missing.is_empty(), "missing: {:?}", audit.missing);
        assert_eq!(audit.score, 100);
        assert_eq!(audit.grade, 'A');
    }

    #[test]
    fn header_audit_weak_response_is_flagged() {
        let raw = "HTTP/1.0 200 OK\n\
                   Server: Apache/2.4.58 (Ubuntu)\n\
                   X-Powered-By: PHP/8.2\n\
                   Content-Security-Policy: default-src * 'unsafe-inline' 'unsafe-eval'\n\
                   Referrer-Policy: unsafe-url\n\
                   \n\
                   body\n";
        let audit = audit_http_headers(raw);
        assert_eq!(audit.status, Some(200));
        assert!(audit.missing.contains(&"Strict-Transport-Security".to_string()));
        assert!(audit.missing.contains(&"X-Content-Type-Options".to_string()));
        assert!(audit.score < 40, "score was {}", audit.score);
        assert_eq!(audit.grade, 'F');
        assert!(audit
            .findings
            .iter()
            .any(|f| f.header == "X-Powered-By" && f.severity == Severity::Low));
        assert!(audit
            .findings
            .iter()
            .any(|f| f.header == "Content-Security-Policy" && f.severity == Severity::Medium));
    }

    #[test]
    fn header_audit_case_insensitive_and_xfo() {
        let raw = "http/2 404 Not Found\nx-frame-options: DENY\nX-CONTENT-TYPE-OPTIONS: nosniff\n\n";
        let audit = audit_http_headers(raw);
        assert_eq!(audit.status, Some(404));
        assert!(audit
            .present
            .contains(&"X-Frame-Options / CSP frame-ancestors".to_string()));
        assert!(audit.present.contains(&"X-Content-Type-Options".to_string()));
    }

    #[test]
    fn header_audit_short_hsts_and_garbage_input() {
        let raw = "HTTP/1.1 200 OK\r\nStrict-Transport-Security: max-age=0\r\n\r\n";
        let audit = audit_http_headers(raw);
        assert!(audit.findings.iter().any(|f| {
            f.header == "Strict-Transport-Security" && f.severity == Severity::High
        }));

        let audit = audit_http_headers("not http at all");
        assert_eq!(audit.status, None);
        assert!(audit.score < 50);
    }

    #[test]
    fn cidr_ipv4_expansion_masks_host_bits() {
        let addrs = expand_cidr("192.168.1.5/30").unwrap();
        assert_eq!(
            addrs,
            vec!["192.168.1.4", "192.168.1.5", "192.168.1.6", "192.168.1.7"]
        );
        assert_eq!(expand_cidr("10.0.0.9/32").unwrap(), vec!["10.0.0.9"]);
        assert_eq!(cidr_address_count("10.0.0.0/24").unwrap(), 256);
    }

    #[test]
    fn cidr_caps_are_enforced() {
        // /24 = 256 addresses: fine by default, over a cap of 100.
        assert_eq!(expand_cidr("10.0.0.0/24").unwrap().len(), 256);
        assert!(expand_cidr_capped("10.0.0.0/24", 100).is_err());
        // /16 = 65536: over the default cap, allowed only at the hard cap.
        assert!(expand_cidr("10.0.0.0/16").is_err());
        assert_eq!(
            expand_cidr_capped("10.0.0.0/16", usize::MAX).unwrap().len(),
            HARD_MAX_CIDR_HOSTS
        );
        // /0 can never expand, whatever cap is asked for.
        assert!(expand_cidr_capped("0.0.0.0/0", usize::MAX).is_err());
        assert!(expand_cidr_capped("10.0.0.0/24", 0).is_err());
    }

    #[test]
    fn cidr_ipv6_and_invalid_input() {
        let addrs = expand_cidr("2001:db8::1/126").unwrap();
        assert_eq!(addrs.len(), 4);
        assert_eq!(addrs[0], "2001:db8::");
        assert_eq!(addrs[3], "2001:db8::3");

        assert!(expand_cidr("10.0.0.0/33").is_err());
        assert!(expand_cidr("2001:db8::/129").is_err());
        assert!(expand_cidr("not-an-ip/24").is_err());
        assert!(expand_cidr("10.0.0.0").is_err());
        assert!(expand_cidr("::/0").is_err());
    }

    #[test]
    fn fingerprint_ssh_and_http() {
        let fp = fingerprint_banner("SSH-2.0-OpenSSH_9.6p1 Ubuntu-3ubuntu13", Some(22));
        assert_eq!(fp.service, ServiceKind::Ssh);
        assert_eq!(fp.product.as_deref(), Some("OpenSSH"));
        assert_eq!(fp.version.as_deref(), Some("9.6"));
        assert!(fp.confidence > 0.9);

        let fp = fingerprint_banner(
            "HTTP/1.1 200 OK\r\nServer: nginx/1.25.4\r\nContent-Type: text/html",
            Some(8080),
        );
        assert_eq!(fp.service, ServiceKind::Http);
        assert_eq!(fp.product.as_deref(), Some("nginx"));
        assert_eq!(fp.version.as_deref(), Some("1.25.4"));
    }

    #[test]
    fn fingerprint_banner_beats_port() {
        // HTTP answering on the SSH port is still HTTP.
        let fp = fingerprint_banner("HTTP/1.1 301 Moved", Some(22));
        assert_eq!(fp.service, ServiceKind::Http);
        // SSH on a non-standard port is still SSH.
        let fp = fingerprint_banner("SSH-2.0-dropbear_2022.83", Some(2222));
        assert_eq!(fp.service, ServiceKind::Ssh);
        assert_eq!(fp.product.as_deref(), Some("dropbear"));
    }

    #[test]
    fn fingerprint_220_smtp_vs_ftp() {
        let fp = fingerprint_banner("220 mail.example ESMTP Postfix (Ubuntu)", Some(25));
        assert_eq!(fp.service, ServiceKind::Smtp);
        assert_eq!(fp.product.as_deref(), Some("Postfix"));

        let fp = fingerprint_banner("220 (vsFTPd 3.0.5)", Some(21));
        assert_eq!(fp.service, ServiceKind::Ftp);
        assert_eq!(fp.product.as_deref(), Some("vsFTPd"));
        assert_eq!(fp.version.as_deref(), Some("3.0.5"));

        // Bare 220 with no keywords falls back to the port, less confidently.
        let fp = fingerprint_banner("220 ready", Some(25));
        assert_eq!(fp.service, ServiceKind::Smtp);
        assert!(fp.confidence < 0.7);
    }

    #[test]
    fn fingerprint_databases_and_mail() {
        let fp = fingerprint_banner("-NOAUTH Authentication required.", Some(6379));
        assert_eq!(fp.service, ServiceKind::Redis);

        let fp = fingerprint_banner("5.7.42-log mysql_native_password", Some(3306));
        assert_eq!(fp.service, ServiceKind::Mysql);
        assert_eq!(fp.version.as_deref(), Some("5.7.42"));

        let fp = fingerprint_banner("* OK [CAPABILITY IMAP4rev1] Dovecot ready", Some(143));
        assert_eq!(fp.service, ServiceKind::Imap);

        let fp = fingerprint_banner("+OK Dovecot ready", Some(110));
        assert_eq!(fp.service, ServiceKind::Pop3);

        let fp = fingerprint_banner("RFB 003.008", Some(5900));
        assert_eq!(fp.service, ServiceKind::Vnc);
    }

    #[test]
    fn fingerprint_port_hint_and_unknown() {
        let fp = fingerprint_banner("", Some(853));
        assert_eq!(fp.service, ServiceKind::Dot);
        assert!(fp.confidence < 0.5);

        let fp = fingerprint_banner("", Some(443));
        assert_eq!(fp.service, ServiceKind::Https);

        let fp = fingerprint_banner("hello there", Some(12345));
        assert_eq!(fp.service, ServiceKind::Unknown);
        assert!(fp.confidence < 0.5);
    }

    #[test]
    fn monitor_records_cidr_validation_failure() {
        use crate::monitor::test_support::{find, read_events, temp_monitor};
        let (monitor, path) = temp_monitor("cidr");
        assert!(expand_cidr_with_monitor("10.0.0.0/8", &monitor).is_err());
        assert!(expand_cidr_capped_with_monitor("not-a-cidr", 16, &monitor).is_err());
        let events = read_events(&path);
        let e = find(&events, "cidr_expand");
        assert_eq!(e["cause"]["code"], "SCANNER_CIDR_INVALID_CONFIG");
        assert_eq!(e["details"]["cidr"], "10.0.0.0/8");
        assert_eq!(e["next_step"]["fa"], e["next_step"]["en"], "next step must be English-only");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn wave16_permissions_policy_wildcard_forms() {
        let flagged = |value: &str| {
            let raw = format!(
                "HTTP/1.1 200 OK\r\nPermissions-Policy: {value}\r\n\r\n");
            audit_http_headers(&raw).findings.iter().any(|f| {
                f.header == "Permissions-Policy" && f.message.contains("allowed for all origins")
            })
        };
        assert!(flagged("camera=*"));
        assert!(flagged("camera = *"));
        assert!(flagged("camera=(self *)"));
        assert!(flagged("geolocation=(*), camera=()"));
        assert!(!flagged("camera=(), microphone=(self)"));
        assert!(!flagged("camera=(self \"https://app.example.test\")"));
        // Non-sensitive feature wildcard is not this finding.
        assert!(!flagged("fullscreen=*"));
    }
}
