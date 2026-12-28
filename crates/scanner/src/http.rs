//! Live HTTP audit of one explicitly named host (mr-scanner Http/Header/
//! Server/Redirect/Compression/SecurityHeader/Cookie plugins, desktop
//! subset). One plain-HTTP `GET /` with a bounded read; redirects are
//! recorded, never followed. The security-header audit itself lives in
//! [`crate::checks::audit_http_headers`] and works on any raw response.
//!
//! Honest limit: this crate has no TLS client stack (see [`crate::tls`]),
//! so live HTTPS header fetching is not possible here. For HTTPS targets,
//! audit a raw response captured elsewhere with `audit_http_headers`, and
//! use `inspect_tls` for the certificate/protocol side. That gap is
//! labelled in every result's `method`, never papered over.

use serde::Serialize;
use std::io::{Read, Write};
use std::time::{Duration, Instant};

use crate::checks::{audit_http_headers, HeaderAudit};

pub const HTTP_METHOD: &str = "plain HTTP GET / (bounded read, redirects recorded not followed); \
live HTTPS fetch unavailable in scanner crate (no TLS client stack) — audit raw HTTPS responses with audit_http_headers";

/// Hard cap on response bytes read for the audit.
pub const MAX_HTTP_RESPONSE_BYTES: usize = 65_536;

#[derive(Debug, Clone, Serialize)]
pub struct CookieFinding {
    pub name: String,
    pub secure: bool,
    pub http_only: bool,
    pub same_site: Option<String>,
    /// `Path=` attribute value, when present (needed for __Host- rules).
    pub path: Option<String>,
    /// Whether a `Domain=` attribute was present (value not retained).
    pub domain_present: bool,
    /// Effective lifetime seconds: `Max-Age=` when present, else
    /// `Expires=` minus now when parseable (wave 12 — a far-future
    /// Expires was previously invisible to the long-lived check).
    pub max_age_secs: Option<i64>,
    /// Whether an `Expires=` attribute was present.
    pub expires_present: bool,
    /// Whether the `Partitioned` attribute was present (CHIPS;
    /// browsers reject it without Secure).
    #[serde(default)]
    pub partitioned: bool,
    pub issues: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HttpAudit {
    pub host: String,
    pub port: u16,
    pub status: Option<u16>,
    pub server: Option<String>,
    pub redirect_location: Option<String>,
    pub content_encoding: Option<String>,
    pub header_audit: HeaderAudit,
    pub cookies: Vec<CookieFinding>,
    /// Sanitized response header pairs (lowercased names, values capped;
    /// Set-Cookie/Authorization values never retained) so catalog extra
    /// checks (CORS, COEP/CORP, duplicates, CSP report-only) run on the
    /// live audit too, not only on raw fixtures.
    pub headers: Vec<(String, String)>,
    pub latency_ms: u128,
    #[serde(default)]
    pub latency_us: u128,
    pub error: Option<String>,
    pub method: &'static str,
}


/// Header lines of the FINAL response in a raw capture: interim
/// 1xx blocks (100/103) are skipped, a status line is dropped,
/// and a bare header block keeps its first header (wave 12 —
/// sanitized_headers previously dropped it unconditionally).
pub(crate) fn final_header_lines(raw: &str) -> Vec<&str> {
    let mut rest = raw;
    loop {
        let mut lines = rest.lines();
        let Some(first) = lines.next() else { return Vec::new() };
        if first.trim().to_ascii_lowercase().starts_with("http/") {
            let status = crate::checks::parse_status_line(first);
            if matches!(status, Some(100..=199)) && status != Some(101) {
                let mut offset = 0usize;
                let mut seen_first = false;
                let mut skipped = false;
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
                    return Vec::new();
                }
                rest = &rest[offset..];
                continue;
            }
            return lines.take_while(|l| !l.trim().is_empty()).collect();
        }
        return rest.lines().take_while(|l| !l.trim().is_empty()).collect();
    }
}

/// Audit `Set-Cookie` values from a raw response header block.
pub fn audit_cookies(raw_response: &str) -> Vec<CookieFinding> {
    let mut cookies = Vec::new();
    for line in final_header_lines(raw_response) {
        // Folded continuations belong to the previous header; they
        // are never a Set-Cookie of their own.
        if line.starts_with([' ', '\t']) { continue; }
        let Some((name, value)) = line.split_once(':') else { continue };
        if !name.trim().eq_ignore_ascii_case("set-cookie") {
            continue;
        }
        let mut parts = value.split(';').map(str::trim);
        let first = parts.next().unwrap_or("");
        let cookie_name = first.split('=').next().unwrap_or("").trim().to_string();
        let (mut secure, mut http_only, mut same_site) = (false, false, None);
        let (mut path, mut domain_present, mut max_age_secs, mut expires_present) =
            (None, false, None, false);
        let mut partitioned = false;
        let mut same_site_invalid = false;
        let mut expires_lifetime: Option<i64> = None;
        for attr in parts {
            // Attribute name/value with optional spaces around '='
            // and optional quoting: "SameSite = Strict",
            // "Secure=true", 'SameSite="Lax"' are all real shapes
            // browsers accept (wave 12; before, they read as
            // missing attributes).
            let (attr_name, attr_value) = match attr.split_once('=') {
                Some((k, v)) => (
                    k.trim().to_ascii_lowercase(),
                    Some(v.trim().trim_matches('"').to_string()),
                ),
                None => (attr.trim().to_ascii_lowercase(), None),
            };
            match attr_name.as_str() {
                "secure" => secure = true,
                "httponly" => http_only = true,
                "partitioned" => partitioned = true,
                "samesite" => {
                    // Only Lax/Strict/None mean anything; an invalid
                    // value is ignored by browsers and must not
                    // erase a valid earlier attribute.
                    match attr_value.map(|v| v.to_ascii_lowercase()) {
                        Some(v) if matches!(v.as_str(), "lax" | "strict" | "none") => {
                            same_site = Some(v);
                            same_site_invalid = false;
                        }
                        // Keep the invalid value visible (the
                        // catalog flags it as samesite-invalid),
                        // unless a valid value already stands.
                        Some(v) if same_site.is_none() || same_site_invalid => {
                            same_site = Some(v);
                            same_site_invalid = true;
                        }
                        _ => {}
                    }
                }
                "path" => path = attr_value,
                "domain" => domain_present = true,
                "max-age" => {
                    if let Some(v) = attr_value {
                        // Saturate instead of failing: a huge
                        // Max-Age is long-lived, not unparseable.
                        // An unparseable duplicate is ignored, it
                        // does not erase a valid earlier Max-Age.
                        if let Some(parsed) = v.parse::<i64>().ok()
                            .or_else(|| v.parse::<i128>().ok()
                                .map(|n| n.clamp(i64::MIN as i128, i64::MAX as i128) as i64))
                            .or_else(|| {
                                let digits = v.trim_start_matches(['+', '-']);
                                (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
                                    .then_some(if v.starts_with('-') { i64::MIN } else { i64::MAX })
                            })
                        {
                            max_age_secs = Some(parsed);
                        }
                    }
                }
                "expires" => {
                    expires_present = true;
                    if let Some(v) = attr_value {
                        expires_lifetime = parse_cookie_expires_lifetime(&v);
                    }
                }
                _ => {}
            }
        }
        if max_age_secs.is_none() {
            max_age_secs = expires_lifetime;
        }
        let mut issues = Vec::new();
        if !secure {
            issues.push("missing Secure (cookie can travel over plain HTTP)".into());
        }
        if !http_only {
            issues.push("missing HttpOnly (readable from JavaScript)".into());
        }
        match same_site.as_deref() {
            Some(_) if same_site_invalid => {
                issues.push("invalid SameSite value (browsers ignore it)".into())
            }
            None => issues.push("missing SameSite".into()),
            Some("none") if !secure => {
                issues.push("SameSite=None without Secure is rejected by browsers".into())
            }
            _ => {}
        }
        cookies.push(CookieFinding {
            name: cookie_name,
            secure,
            http_only,
            same_site,
            path,
            domain_present,
            max_age_secs,
            expires_present,
            partitioned,
            issues,
        });
    }
    cookies
}

/// Lifetime seconds implied by a cookie `Expires=` date
/// (RFC 1123 `Wed, 21 Oct 2099 07:28:00 GMT`, RFC 850 and
/// asctime shapes tolerated), relative to now. `None` when the
/// date does not parse — never a guessed lifetime.
fn parse_cookie_expires_lifetime(value: &str) -> Option<i64> {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct",
        "nov", "dec",
    ];
    let cleaned = value.replace(['-', ','], " ");
    let tokens: Vec<&str> = cleaned.split_whitespace().collect();
    let month = tokens.iter().position(|t| {
        MONTHS.contains(&t.to_ascii_lowercase().get(..3).unwrap_or(""))
    })?;
    let month_num = MONTHS
        .iter()
        .position(|m| *m == tokens[month].to_ascii_lowercase().get(..3).unwrap_or(""))?
        as i64
        + 1;
    // Day and year are the numeric tokens around the month
    // (either order covers RFC 1123 and asctime).
    let numbers: Vec<i64> = tokens
        .iter()
        .filter(|t| !t.contains(':'))
        .filter_map(|t| t.parse::<i64>().ok())
        .collect();
    let day = *numbers.iter().find(|n| (1..=31).contains(*n))?;
    let year = *numbers.iter().find(|n| **n > 31)?;
    let year = if year < 100 {
        if year < 70 { year + 2000 } else { year + 1900 }
    } else {
        year
    };
    // Cookie dates carry a four-digit year; an absurd year must be
    // rejected, not overflow the unix-time multiplication below.
    if !(1601..=9999).contains(&year) {
        return None;
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days_in_month = match month_num {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if leap => 29,
        _ => 28,
    };
    if day > days_in_month {
        return None;
    }
    let (hh, mm, ss) = tokens
        .iter()
        .find(|t| t.contains(':'))
        .and_then(|t| {
            let mut parts = t.split(':');
            Some((
                parts.next()?.parse::<i64>().ok()?,
                parts.next()?.parse::<i64>().ok()?,
                parts.next().unwrap_or("0").parse::<i64>().ok()?,
            ))
        })
        .unwrap_or((0, 0, 0));
    if !(0..=23).contains(&hh) || !(0..=59).contains(&mm) || !(0..=60).contains(&ss) {
        return None;
    }
    // Days from civil (Howard Hinnant's algorithm).
    let y = if month_num <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month_num + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let expires_unix = days.checked_mul(86_400)?
        .checked_add(hh * 3600 + mm * 60 + ss)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    Some(expires_unix - now)
}

fn header_value(raw: &str, wanted: &str) -> Option<String> {
    for line in final_header_lines(raw) {
        if line.starts_with([' ', '\t']) { continue; }
        if let Some((name, value)) = line.split_once(':') {
            if name.trim().eq_ignore_ascii_case(wanted) {
                return Some(value.trim().to_string());
            }
        }
    }
    None
}

/// Sanitized header pairs from a raw response: header block only, at
/// most 64 pairs, values capped at 512 chars, credential-bearing values
/// (Set-Cookie, Authorization, Cookie) replaced by `<present>`.
pub fn sanitized_headers(raw: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in final_header_lines(raw) {
        if out.len() >= 64 { break; }
        // Folded lines are continuations, never new headers.
        if line.starts_with([' ', '\t']) { continue; }
        let Some((name, value)) = line.split_once(':') else { continue };
        let name = name.trim().to_ascii_lowercase();
        if name.is_empty()
            || !name.bytes().all(|b| b.is_ascii_alphanumeric()
                || matches!(b, b'!' | b'#' | b'$' | b'%' | b'&' | b'\'' | b'*'
                    | b'+' | b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~'))
        {
            continue;
        }
        let value = if matches!(name.as_str(), "set-cookie" | "authorization" | "cookie") {
            "<present>".to_string()
        } else {
            value.trim().chars().take(512).collect()
        };
        out.push((name, value));
    }
    out
}

/// Build an [`HttpAudit`] from a raw response (no I/O).
pub fn audit_http_response(host: &str, port: u16, raw: &str, latency_ms: u128) -> HttpAudit {
    let header_audit = audit_http_headers(raw);
    let status = header_audit.status;
    // Interim-only capture (lone 103 Early Hints and friends): no
    // final response was received, so this is an error with no
    // status and no grade -- never the interim status graded F.
    let error = crate::checks::skip_interim_blocks_str(raw)
        .1
        .map(|code| {
            format!("only interim HTTP {code} response received; no final response to audit")
        });
    HttpAudit {
        host: host.to_string(),
        port,
        status,
        server: header_value(raw, "server"),
        redirect_location: if matches!(status, Some(300 | 301 | 302 | 303 | 307 | 308)) {
            header_value(raw, "location")
        } else {
            None
        },
        content_encoding: header_value(raw, "content-encoding"),
        cookies: audit_cookies(raw),
        headers: sanitized_headers(raw),
        header_audit,
        latency_ms,
        latency_us: latency_ms.saturating_mul(1000),
        error,
        method: HTTP_METHOD,
    }
}

/// One bounded plain-HTTP `GET /` to the explicitly named host:port.
/// A failure (DNS, refused, timeout, empty/non-HTTP reply) records
/// one `http_audit` particle with the exact cause in the bug monitor.
pub fn audit_http(host: &str, port: u16, timeout: Duration) -> HttpAudit {
    audit_http_monitored(host, port, timeout, crate::monitor::default_monitor().as_ref(), None)
}

/// [`audit_http`] recording into an explicit monitor.
pub fn audit_http_with_monitor(
    host: &str,
    port: u16,
    timeout: Duration,
    monitor: &unified_core::bug_monitor::BugMonitor,
) -> HttpAudit {
    audit_http_monitored(host, port, timeout, Some(monitor), None)
}

/// True when `buf` holds a complete FINAL response header block
/// (interim 1xx blocks, except 101, do not count).
fn final_headers_complete(buf: &[u8]) -> bool {
    crate::checks::final_header_block_complete(buf)
}

pub(crate) fn audit_http_monitored(
    host: &str,
    port: u16,
    timeout: Duration,
    monitor: Option<&unified_core::bug_monitor::BugMonitor>,
    parent_correlation_id: Option<&str>,
) -> HttpAudit {
    let started = Instant::now();
    let timeout = timeout.clamp(Duration::from_millis(100), Duration::from_secs(15));
    let fail = |error: String| {
        crate::monitor::record_error(
            monitor, parent_correlation_id, "http_audit", Some(host), &error,
            |ev| {
                let (latency_ms, latency_us) = crate::latency_pair(started);
                ev.detail_int("port", port as i64)
                    .detail_int("timeout_ms", timeout.as_millis() as i64)
                    .detail_int("latency_ms", latency_ms as i64)
                    .detail_int("latency_us", latency_us as i64)
            },
        );
        let (latency_ms, latency_us) = crate::latency_pair(started);
        HttpAudit {
        host: host.to_string(),
        port,
        status: None,
        server: None,
        redirect_location: None,
        content_encoding: None,
        // Wave 21: no response is NOT a grade-F header audit.
        // Score 0 / grade '-' = not graded; missing/findings stay
        // empty so nothing downstream can invent header findings
        // for a port where nothing answered.
        header_audit: HeaderAudit {
            status: None,
            present: Vec::new(),
            missing: Vec::new(),
            findings: Vec::new(),
            score: 0,
            grade: '-',
        },
        cookies: Vec::new(),
        headers: Vec::new(),
        latency_ms,
        latency_us,
        error: Some(error),
        method: HTTP_METHOD,
        }
    };

    // Wave 12: one overall deadline (a slow-drip server cannot
    // reset a per-read timeout forever), connect fallback across
    // every resolved address (an unreachable IPv6 first answer no
    // longer reads as "down" when IPv4 works), and a Host header
    // that is valid for IPv6 literals. Hosts with controls/spaces
    // never reach the request line.
    if crate::is_invalid_ip_literal(host) {
        return fail(format!(
            "invalid IP literal {host:?}: dotted numeric address is not a valid IPv4 address"
        ));
    }
    if port == 0 {
        return fail("invalid port 0: not a connectable port".into());
    }
    if host.is_empty()
        || host.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return fail(format!("invalid host {host:?}"));
    }
    // "[::1]" is the URL form of an IPv6 literal: resolve the bare
    // address (the resolver rejects the bracketed form). A colon in
    // any other host is not a hostname either.
    let resolve_host: &str = if let Some(inner) =
        host.strip_prefix('[').and_then(|h| h.strip_suffix(']'))
    {
        if inner.parse::<std::net::Ipv6Addr>().is_err() {
            return fail(format!("invalid host {host:?}"));
        }
        inner
    } else if host.contains(':') && host.parse::<std::net::Ipv6Addr>().is_err() {
        return fail(format!("invalid host {host:?}"));
    } else if host.contains(['[', ']']) {
        return fail(format!("invalid host {host:?}"));
    } else {
        host
    };
    let deadline = started + timeout;
    let remaining = |deadline: Instant| {
        deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
    };
    let addrs: Vec<std::net::SocketAddr> =
        match std::net::ToSocketAddrs::to_socket_addrs(&(resolve_host, port)) {
            Ok(addrs) => addrs.collect(),
            Err(e) => return fail(format!("dns {host}: {e}")),
        };
    if addrs.is_empty() {
        return fail(format!("dns {host}: no addresses"));
    }
    let mut stream = None;
    let mut last_err = String::new();
    for addr in &addrs {
        let Some(left) = remaining(deadline) else { break };
        match unified_core::net::connect_timeout(addr, left) {
            Ok(s) => {
                stream = Some(s);
                break;
            }
            Err(e) => last_err = format!("connect {addr}: {e}"),
        }
    }
    let Some(mut stream) = stream else {
        return fail(if last_err.is_empty() {
            "connect: deadline exceeded".to_string()
        } else {
            last_err
        });
    };
    let host_header = {
        let bare = host.trim_start_matches('[').trim_end_matches(']');
        let shown = if bare.contains(':') {
            format!("[{bare}]")
        } else {
            bare.to_string()
        };
        if port == 80 { shown } else { format!("{shown}:{port}") }
    };
    let request = format!(
        "GET / HTTP/1.1\r\nHost: {host_header}\r\nUser-Agent: unified-scanner/0.1\r\nAccept: */*\r\nConnection: close\r\n\r\n"
    );
    if let Some(left) = remaining(deadline) {
        let _ = stream.set_write_timeout(Some(left));
    }
    if let Err(e) = stream.write_all(request.as_bytes()) {
        return fail(format!("send request: {e}"));
    }
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        // Complete final header block is enough; interim 1xx
        // blocks are skipped over, not graded. Before wave 12 a
        // small complete response waited out the full timeout on
        // keep-alive servers, and a 103 was graded as final.
        if final_headers_complete(&buf) {
            break;
        }
        let Some(left) = remaining(deadline) else { break };
        let _ = stream.set_read_timeout(Some(left));
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() >= MAX_HTTP_RESPONSE_BYTES {
                    buf.truncate(MAX_HTTP_RESPONSE_BYTES);
                    break;
                }
            }
            Err(e) if buf.is_empty() => return fail(format!("read response: {e}")),
            Err(_) => break,
        }
    }
    if buf.is_empty() {
        return fail("empty response".into());
    }
    let raw = String::from_utf8_lossy(&buf).into_owned();
    if !raw.to_ascii_lowercase().starts_with("http/") {
        return fail(format!(
            "response is not HTTP (starts {:?})",
            raw.chars().take(32).collect::<String>()
        ));
    }
    // The read loop above keeps waiting past interim 1xx blocks
    // for the final response; reaching here with only interim
    // block(s) means the peer closed / timed out / hit the read
    // cap before any final response. That is an error, not a
    // graded 103.
    if let Some(code) = crate::checks::skip_interim_blocks_str(&raw).1 {
        return fail(format!(
            "only interim HTTP {code} response received; no final response to audit"
        ));
    }
    let (latency_ms, latency_us) = crate::latency_pair(started);
    let mut audit = audit_http_response(host, port, &raw, latency_ms);
    audit.latency_us = latency_us;
    audit
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    const RAW: &str = "HTTP/1.1 302 Found\r\n\
        Server: nginx/1.25.4\r\n\
        Location: https://example.test/\r\n\
        Content-Encoding: gzip\r\n\
        Strict-Transport-Security: max-age=31536000; includeSubDomains\r\n\
        Set-Cookie: session=abc; Path=/\r\n\
        Set-Cookie: prefs=dark; Secure; HttpOnly; SameSite=Lax\r\n\
        \r\n\
        body";

    #[test]
    fn audit_raw_response() {
        let audit = audit_http_response("example.test", 80, RAW, 5);
        assert_eq!(audit.status, Some(302));
        assert_eq!(audit.server.as_deref(), Some("nginx/1.25.4"));
        assert_eq!(audit.redirect_location.as_deref(), Some("https://example.test/"));
        assert_eq!(audit.content_encoding.as_deref(), Some("gzip"));
        assert_eq!(audit.cookies.len(), 2);
        assert_eq!(audit.cookies[0].name, "session");
        assert_eq!(audit.cookies[0].issues.len(), 3);
        assert!(audit.cookies[1].issues.is_empty());
        assert!(audit.cookies[1].secure && audit.cookies[1].http_only);
    }

    #[test]
    fn audit_against_local_server() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf);
                assert!(String::from_utf8_lossy(&buf).starts_with("GET / HTTP/1.1"));
                let _ = s.write_all(RAW.as_bytes());
            }
        });
        let audit = audit_http("127.0.0.1", port, Duration::from_secs(2));
        assert_eq!(audit.status, Some(302), "error: {:?}", audit.error);
        assert!(audit.error.is_none());
    }

    #[test]
    fn audit_closed_port_is_honest_error() {
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let audit = audit_http("127.0.0.1", port, Duration::from_millis(500));
        assert!(audit.error.is_some());
        assert_eq!(audit.status, None);
        // Wave 21: refused is not-graded, not grade F with a full
        // missing-header list; latency is measured, not 0.
        assert_eq!(audit.header_audit.grade, '-');
        assert!(audit.header_audit.missing.is_empty());
        assert!(audit.header_audit.findings.is_empty());
        assert!(audit.latency_us > 0 && audit.latency_ms >= 1);
        // Invalid IP literal fails validation, not DNS.
        let bad = audit_http("256.256.256.256", 80, Duration::from_millis(500));
        assert!(bad.error.as_deref().unwrap().contains("invalid IP literal"), "{:?}", bad.error);
    }

    #[test]
    fn monitor_records_closed_port_exactly() {
        use crate::monitor::test_support::{find, read_events, temp_monitor};
        let (monitor, path) = temp_monitor("http-closed");
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let audit = audit_http_with_monitor("127.0.0.1", port, Duration::from_millis(500), &monitor);
        assert!(audit.error.is_some());
        let events = read_events(&path);
        let e = find(&events, "http_audit");
        assert_eq!(e["section"], "scanner");
        assert_eq!(e["phase"], "error");
        assert_eq!(e["outcome"], "refused");
        assert_eq!(e["site"], "127.0.0.1");
        assert_eq!(e["cause"]["code"], "SCANNER_CONNECTION_REFUSED");
        assert_eq!(e["cause"]["retryable"], false);
        assert_eq!(e["details"]["port"], port);
        assert!(e["next_step"]["fa"].is_null() || e["next_step"]["fa"] == e["next_step"]["en"], "next step must be English-only");
        assert!(!e["next_step"]["en"].as_str().unwrap().is_empty());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn wave11_silent_and_malformed_servers_bounded() {
        // Silent server: accepts, never replies. Audit must time out
        // inside its bound with an honest error.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((s, _)) = listener.accept() {
                std::thread::sleep(Duration::from_secs(3));
                drop(s);
            }
        });
        let started = std::time::Instant::now();
        let audit = audit_http("127.0.0.1", port, Duration::from_millis(300));
        assert!(audit.error.is_some(), "{audit:?}");
        assert!(started.elapsed() < Duration::from_secs(2),
            "silent server held audit for {:?}", started.elapsed());
        // Malformed banner: not HTTP at all.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf);
                let _ = s.write_all(b"\x00\x01\x02garbage-not-http\r\n\r\n");
            }
        });
        let audit = audit_http("127.0.0.1", port, Duration::from_secs(2));
        assert!(audit.error.is_some() && audit.status.is_none());
        // Huge header block: bounded read, audit still returns.
        let mut raw = String::from("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n");
        for i in 0..500 {
            raw.push_str(&format!("X-Fixture-{i}: {}\r\n", "y".repeat(200)));
        }
        raw.push_str("\r\nok");
        let audit = audit_http_response("127.0.0.1", 80, &raw, 1);
        assert_eq!(audit.status, Some(200));
        assert!(audit.headers.len() <= 64, "sanitized headers capped");
    }

    #[test]
    fn wave12_cookie_attribute_shapes_and_expires_lifetime() {
        let raw = "HTTP/1.1 200 OK\r\n\
            Set-Cookie: session=abc; Secure=true; HttpOnly=1; SameSite = Strict; Path=/\r\n\
            Set-Cookie: prefs=xyz; Secure; HttpOnly; SameSite=\"Lax\"\r\n\
            Set-Cookie: forever=1; Secure; HttpOnly; SameSite=Lax; Expires=Wed, 21 Oct 2099 07:28:00 GMT\r\n\
            \r\n";
        let cookies = audit_cookies(raw);
        assert_eq!(cookies.len(), 3);
        assert!(cookies[0].secure && cookies[0].http_only);
        assert_eq!(cookies[0].same_site.as_deref(), Some("strict"));
        assert_eq!(cookies[1].same_site.as_deref(), Some("lax"));
        // Far-future Expires is a long lifetime, not invisible.
        assert!(cookies[2].max_age_secs.unwrap() > 400 * 86_400);
        // Interim block cookies are not the final response's.
        let raw = "HTTP/1.1 103 Early Hints\r\nSet-Cookie: early=1\r\n\r\n\
            HTTP/1.1 200 OK\r\nSet-Cookie: final=1; Secure; HttpOnly; SameSite=Lax\r\n\r\n";
        let cookies = audit_cookies(raw);
        assert_eq!(cookies.len(), 1);
        assert_eq!(cookies[0].name, "final");
        // Bare header block keeps its first header.
        let headers = sanitized_headers("Access-Control-Allow-Origin: *\r\nX-A: b\r\n\r\n");
        assert_eq!(headers[0].0, "access-control-allow-origin");
    }

    #[test]
    fn wave12_live_audit_small_response_and_interim() {
        // Small complete response on a keep-alive server: audit
        // returns promptly instead of waiting out the timeout.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf);
                let _ = s.write_all(b"HTTP/1.1 103 Early Hints\r\nLink: </a.css>; rel=preload\r\n\r\nHTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Security-Policy: default-src 'self'\r\n\r\n");
                std::thread::sleep(Duration::from_secs(3));
            }
        });
        let started = std::time::Instant::now();
        let audit = audit_http("127.0.0.1", port, Duration::from_secs(5));
        assert_eq!(audit.status, Some(200), "error: {:?}", audit.error);
        assert!(started.elapsed() < Duration::from_secs(2),
            "small final response held audit for {:?}", started.elapsed());
        assert!(audit.headers.iter().any(|(n, _)| n == "content-security-policy"));
    }

    #[test]
    fn interim_only_live_audit_is_not_graded_as_final() {
        // Server sends only 103 Early Hints, then closes: there is
        // no final response, so this must be an honest error with
        // no status and no header grade -- never status 103 / F.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf);
                let _ = s.write_all(
                    b"HTTP/1.1 103 Early Hints\r\nLink: </a.css>; rel=preload\r\nContent-Security-Policy: default-src 'none'\r\n\r\n",
                );
            }
        });
        let audit = audit_http("127.0.0.1", port, Duration::from_secs(2));
        assert_eq!(audit.status, None, "{audit:?}");
        assert!(
            audit.error.as_deref().is_some_and(|e| e.contains("interim") && e.contains("103")),
            "{audit:?}"
        );
        assert_eq!(audit.header_audit.grade, '-');
        assert_eq!(audit.header_audit.score, 0);
        assert!(audit.header_audit.missing.is_empty(), "{audit:?}");
        assert!(audit.headers.is_empty() && audit.cookies.is_empty());
        // Raw form of the same capture is likewise not graded.
        let raw = audit_http_response(
            "127.0.0.1",
            port,
            "HTTP/1.1 103 Early Hints\r\nLink: </a.css>; rel=preload\r\n\r\n",
            1,
        );
        assert_eq!(raw.status, None, "{raw:?}");
        assert_eq!(raw.header_audit.grade, '-');
        assert!(raw.error.is_some(), "{raw:?}");
        // 101 Switching Protocols IS final and stays graded.
        let upgraded = audit_http_response(
            "127.0.0.1",
            port,
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\r\n",
            1,
        );
        assert_eq!(upgraded.status, Some(101));
        assert!(upgraded.error.is_none(), "{upgraded:?}");
    }

    #[test]
    fn interim_then_delayed_final_live_audit_grades_final() {
        // 103 in one segment, final 200 later: the read loop must
        // keep waiting for the final response, not stop at 103.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf);
                let _ = s.write_all(b"HTTP/1.1 103 Early Hints\r\nLink: </a.css>; rel=preload\r\n\r\n");
                let _ = s.flush();
                std::thread::sleep(Duration::from_millis(200));
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Security-Policy: default-src 'self'\r\n\r\n");
                std::thread::sleep(Duration::from_secs(2));
            }
        });
        let started = std::time::Instant::now();
        let audit = audit_http("127.0.0.1", port, Duration::from_secs(5));
        assert_eq!(audit.status, Some(200), "{audit:?}");
        assert!(audit.error.is_none(), "{audit:?}");
        assert!(audit.headers.iter().any(|(n, _)| n == "content-security-policy"));
        assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    }
}
