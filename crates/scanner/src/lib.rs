//! Scanner section (mr-scanner core role), native Rust.
//! DNS resolution, TCP connect probing, HTTP banner grab, confidence
//! scoring (log-odds, in the spirit of ConfidenceEngineV3), and the
//! APK static analyser equivalent ([`apk`], wave 20). The Android
//! app stays a separate client; cellular/zero-rating probes are
//! Android-only and honestly out of scope for the desktop core.
pub mod apk;
pub mod audit;
pub mod catalog;
pub mod checks;
pub mod depth;
pub mod confidence;
pub mod dns;
pub mod export;
pub mod http;
pub mod live_matrix;
pub mod monitor;
pub mod plugins;
pub mod portscan;
pub mod registry;
pub mod suite;
mod timeutil;
pub mod tls;
pub mod tls_depth;
pub mod watch;

use serde::Serialize;
#[cfg(test)]
use std::io::Write;
use std::net::ToSocketAddrs;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Serialize)]
pub struct PortResult {
    pub port: u16,
    pub open: bool,
    pub banner: Option<String>,
    /// Whole milliseconds, rounded up (a sub-ms loopback probe is
    /// 1, never a misleading 0). `latency_us` is the exact value.
    pub latency_ms: u128,
    #[serde(default)]
    pub latency_us: u128,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScanReport {
    pub host: String,
    pub resolved: Vec<String>,
    pub ports: Vec<PortResult>,
    /// 0..1 confidence the host is a live reachable service
    pub confidence: f64,
    /// Plain-English account of how `confidence` was reached
    /// (wave 21: a bare number is not an explanation).
    #[serde(default)]
    pub confidence_explanation: String,
}

/// Exact elapsed microseconds + the rounded-up millisecond view.
pub(crate) fn latency_pair(started: Instant) -> (u128, u128) {
    let us = started.elapsed().as_micros();
    (us.div_ceil(1000).max(1), us.max(1))
}

pub fn resolve(host: &str) -> Result<Vec<String>, String> {
    resolve_monitored(host, monitor::default_monitor().as_ref(), None, "dns_resolve")
}

/// [`resolve`] recording a DNS failure particle into an explicit monitor.
pub fn resolve_with_monitor(
    host: &str,
    monitor: &unified_core::bug_monitor::BugMonitor,
) -> Result<Vec<String>, String> {
    resolve_monitored(host, Some(monitor), None, "dns_resolve")
}

pub(crate) fn resolve_monitored(
    host: &str,
    monitor: Option<&unified_core::bug_monitor::BugMonitor>,
    parent_correlation_id: Option<&str>,
    operation: &str,
) -> Result<Vec<String>, String> {
    let result = resolve_inner(host);
    if let Err(e) = &result {
        monitor::record_error(monitor, parent_correlation_id, operation, Some(host), e, |ev| ev);
    }
    result
}

/// Reject an empty/whitespace host before resolution: on Windows
/// `("", 80).to_socket_addrs()` resolves to localhost, which would
/// silently scan the local machine instead of failing validation
/// (Linux errors, so this also keeps platforms consistent).
/// True for a dotted all-numeric string that is *not* a valid IPv4
/// literal (`256.256.256.256`, `1.2.3`, `999.1.1.1`, `01.2.3.4`).
/// Wave 21: such input was handed to DNS as a hostname, so an
/// invalid IP produced a retryable "DNS failed" instead of an
/// immediate validation error — and on some resolvers numeric
/// shorthand forms can even resolve to a different address than
/// the user typed. Numeric-dotted input is an IP attempt or it is
/// invalid; it is never a hostname here.
pub fn is_invalid_ip_literal(host: &str) -> bool {
    let host = host.trim().trim_end_matches('.');
    if host.parse::<std::net::IpAddr>().is_ok() {
        return false;
    }
    !host.is_empty()
        && host.contains('.')
        && host.bytes().all(|b| b.is_ascii_digit() || b == b'.')
}

pub(crate) fn validate_host(host: &str) -> Result<&str, String> {
    let host = host.trim();
    if host.is_empty() {
        return Err("dns: host is required".into());
    }
    if is_invalid_ip_literal(host) {
        return Err(format!(
            "invalid IP literal {host:?}: dotted numeric address is not a valid IPv4 address (each part must be 0..=255); not treated as a hostname"
        ));
    }
    Ok(host)
}

/// Resolve without recording (callers that record their own particle,
/// e.g. the host audit fallback, use this to avoid double events).
pub(crate) fn resolve_inner(host: &str) -> Result<Vec<String>, String> {
    let host = validate_host(host)?;
    let addrs: Vec<String> = (host, 80).to_socket_addrs()
        .map_err(|e| format!("dns {host}: {e}"))?
        .map(|a| a.ip().to_string()).collect();
    if addrs.is_empty() {
        return Err(format!("dns {host}: no addresses"));
    }
    Ok(addrs)
}

/// Bound a resolved-address list for probing: deduplicated, in
/// resolved order, at most [`portscan::MAX_ADDRESSES_PER_SCAN`]
/// entries. Every connect site that resolves a hostname probes
/// this whole bounded list, never only the first address (a
/// dual-stack host whose first answer is ::1 must not hide a
/// service listening only on 127.0.0.1, or the reverse).
pub(crate) fn bounded_addresses<T: PartialEq + Clone>(addrs: &[T]) -> Vec<T> {
    let mut bounded: Vec<T> = Vec::new();
    for addr in addrs {
        if bounded.len() >= portscan::MAX_ADDRESSES_PER_SCAN {
            break;
        }
        if !bounded.contains(addr) {
            bounded.push(addr.clone());
        }
    }
    bounded
}

/// Probe one port. An explicit single probe records its exact
/// failure particle (refused vs timeout vs unreachable) in the bug
/// monitor; bulk scans use the unrecorded inner form and aggregate.
pub fn probe_port(ip: &str, port: u16, timeout: Duration) -> PortResult {
    probe_port_monitored(ip, port, timeout, monitor::default_monitor().as_ref(), None, "tcp_probe")
}

/// [`probe_port`] recording into an explicit monitor.
pub fn probe_port_with_monitor(
    ip: &str,
    port: u16,
    timeout: Duration,
    monitor: &unified_core::bug_monitor::BugMonitor,
) -> PortResult {
    probe_port_monitored(ip, port, timeout, Some(monitor), None, "tcp_probe")
}

pub(crate) fn probe_port_monitored(
    ip: &str,
    port: u16,
    timeout: Duration,
    monitor: Option<&unified_core::bug_monitor::BugMonitor>,
    parent_correlation_id: Option<&str>,
    operation: &str,
) -> PortResult {
    let (result, failure) = probe_port_detailed(ip, port, timeout);
    if let Some(f) = &failure {
        monitor::record_failure(monitor, parent_correlation_id, operation, Some(ip), f, |ev| {
            ev.detail_int("port", port as i64)
                .detail_int("timeout_ms", timeout.as_millis() as i64)
                .detail_int("latency_ms", result.latency_ms as i64)
                .detail_int("latency_us", result.latency_us as i64)
        });
    }
    result
}

/// Probe without recording; also returns the exact classified failure
/// (connect kind preserved) for callers that aggregate or record
/// under their own operation name.
pub(crate) fn probe_port_detailed(
    ip: &str,
    port: u16,
    timeout: Duration,
) -> (PortResult, Option<monitor::ScannerFailure>) {
    probe_port_detailed_banner(ip, port, timeout, true)
}

fn probe_port_detailed_banner(
    ip: &str,
    port: u16,
    timeout: Duration,
    grab_banner: bool,
) -> (PortResult, Option<monitor::ScannerFailure>) {
    let started = Instant::now();
    // IpAddr parse (not "ip:port") so IPv6 literals probe correctly.
    let Ok(sock) = ip.parse::<std::net::IpAddr>().map(|a| std::net::SocketAddr::new(a, port)) else {
        let f = monitor::classify_scanner_error(&format!("bad address {ip}:{port}"));
        return (PortResult { port, open: false, banner: None, latency_ms: 0, latency_us: 0 }, Some(f));
    };
    match unified_core::net::connect_timeout(&sock, timeout) {
        Ok(mut stream) => {
            // Connect latency is measured before the banner grab:
            // banner waiting time is not network latency.
            let (latency_ms, latency_us) = latency_pair(started);
            // Passive-first banner grab (HEAD only on a silent web
            // port), reassembled across segments; see portscan.
            let banner = if grab_banner {
                portscan::grab_banner(&mut stream, port, Duration::from_millis(600))
            } else {
                None
            };
            (PortResult { port, open: true, banner, latency_ms, latency_us }, None)
        }
        Err(e) => {
            let f = monitor::classify_connect_error(&e, format!("connect {ip}:{port}: {e}"));
            let (latency_ms, latency_us) = latency_pair(started);
            (
                PortResult { port, open: false, banner: None, latency_ms, latency_us },
                Some(f),
            )
        }
    }
}

/// Probe one port on every address (bounded by the caller), in
/// resolved order, merging into the single schema row for the
/// port: open if open on any address (first open address's
/// banner/latency; later opens are connect-only), else the
/// timeout failure if any address timed out, else a bad-address
/// failure only when every address was bad, else the first
/// failure. Probing only the first resolved address reported a
/// service listening only on a later address (e.g. 127.0.0.1
/// behind ::1 for "localhost") as closed.
fn probe_port_all_addresses_detailed(
    addrs: &[String],
    port: u16,
    timeout: Duration,
) -> (PortResult, Option<monitor::ScannerFailure>) {
    let mut found_open = false;
    let mut results = Vec::with_capacity(addrs.len());
    for addr in addrs {
        let (result, failure) =
            probe_port_detailed_banner(addr, port, timeout, !found_open);
        found_open |= result.open;
        results.push((result, failure));
    }
    if let Some((open, _)) = results.iter().find(|(r, _)| r.open) {
        return (open.clone(), None);
    }
    let failure = results
        .iter()
        .filter_map(|(_, f)| f.clone())
        .find(|f| f.code == "SCANNER_CONNECT_TIMEOUT")
        // A bad-address failure only surfaces when every address
        // was bad (a refused answer from a real address is the
        // port's normal closed result, recorded nowhere); other
        // failures keep the first.
        .or_else(|| {
            let failures: Vec<_> = results.iter().filter_map(|(_, f)| f.clone()).collect();
            if failures.iter().all(|f| f.code == "SCANNER_BAD_ADDRESS_INVALID") {
                failures.into_iter().next()
            } else {
                failures
                    .into_iter()
                    .find(|f| f.code != "SCANNER_BAD_ADDRESS_INVALID")
            }
        });
    (results[0].0.clone(), failure)
}

/// Log-odds confidence: each open port supports, each closed refutes mildly.
pub fn confidence(ports: &[PortResult]) -> f64 {
    let mut log_odds = 0.0f64;
    for p in ports {
        if p.open {
            log_odds += 1.6;
            if p.banner.is_some() { log_odds += 0.9; }
        } else {
            log_odds -= 0.25;
        }
    }
    1.0 / (1.0 + (-log_odds).exp())
}

/// Plain-English account of [`confidence`] (wave 21): which ports
/// voted which way and by how much, so the number can be checked
/// against the port list instead of trusted blindly.
pub fn confidence_explanation(ports: &[PortResult]) -> String {
    if ports.is_empty() {
        return "confidence 0.50: no ports were probed, so there is no evidence either way (neutral prior)".into();
    }
    let mut log_odds = 0.0f64;
    let mut parts: Vec<String> = Vec::new();
    for p in ports {
        if p.open {
            log_odds += 1.6;
            if p.banner.is_some() {
                log_odds += 0.9;
                parts.push(format!("port {} open with banner (+2.50)", p.port));
            } else {
                parts.push(format!("port {} open, no banner (+1.60)", p.port));
            }
        } else {
            log_odds -= 0.25;
            parts.push(format!("port {} closed/filtered (-0.25)", p.port));
        }
    }
    format!(
        "confidence {:.2} that the host is a live reachable service: log-odds {:+.2} from {}; \
         each open port adds +1.60, a banner adds +0.90 more, each closed port subtracts 0.25; \
         the sum is squashed through a logistic curve (0 = certainly not, 1 = certainly yes, 0.50 = no evidence)",
        confidence(ports),
        log_odds,
        parts.join(", ")
    )
}

pub fn scan(host: &str, ports: &[u16]) -> Result<ScanReport, String> {
    scan_monitored(host, ports, monitor::default_monitor().as_ref(), None)
}

/// [`scan`] recording into an explicit monitor.
pub fn scan_with_monitor(
    host: &str,
    ports: &[u16],
    monitor: &unified_core::bug_monitor::BugMonitor,
) -> Result<ScanReport, String> {
    scan_monitored(host, ports, Some(monitor), None)
}

pub(crate) fn scan_monitored(
    host: &str,
    ports: &[u16],
    monitor: Option<&unified_core::bug_monitor::BugMonitor>,
    parent_correlation_id: Option<&str>,
) -> Result<ScanReport, String> {
    let resolved = resolve_monitored(host, monitor, parent_correlation_id, "dns_resolve")?;
    // Probe every resolved address (bounded, deduplicated), not
    // only the first -- see probe_port_all_addresses_detailed.
    let mut probed: Vec<String> = Vec::new();
    for addr in &resolved {
        if probed.len() >= portscan::MAX_ADDRESSES_PER_SCAN {
            break;
        }
        if !probed.contains(addr) {
            probed.push(addr.clone());
        }
    }
    // Bounded parallelism: at most 8 probe threads. Closed ports are
    // normal results (not recorded); filtered/timeout ports aggregate
    // into one particle so a firewalled host cannot flood the file.
    let mut results = Vec::new();
    let mut timeout_ports: Vec<u16> = Vec::new();
    let mut bad_address_ports: Vec<u16> = Vec::new();
    for chunk in ports.chunks(8) {
        let chunk_results: Vec<(PortResult, Option<monitor::ScannerFailure>)> =
            std::thread::scope(|s| {
                let handles: Vec<_> = chunk.iter()
                    .map(|p| {
                        s.spawn(|| {
                            probe_port_all_addresses_detailed(
                                &probed,
                                *p,
                                Duration::from_secs(2),
                            )
                        })
                    })
                    .collect();
                handles.into_iter().map(|h| h.join().unwrap()).collect()
            });
        for (result, failure) in chunk_results {
            if let Some(f) = &failure {
                if f.code == "SCANNER_CONNECT_TIMEOUT" {
                    timeout_ports.push(result.port);
                } else if f.code == "SCANNER_BAD_ADDRESS_INVALID" {
                    bad_address_ports.push(result.port);
                }
            }
            results.push(result);
        }
    }
    if !timeout_ports.is_empty() {
        let f = monitor::classify_connect_kind(
            std::io::ErrorKind::TimedOut,
            format!("{} of {} ports timed out (filtered or host down)", timeout_ports.len(), ports.len()),
        );
        monitor::record_failure(monitor, parent_correlation_id, "tcp_scan_timeout", Some(host), &f, |ev| {
            ev.detail_int("timeout_ports", timeout_ports.len() as i64)
                .detail_int("ports_probed", ports.len() as i64)
                .detail_int("example_port", timeout_ports[0] as i64)
                .detail_int("timeout_ms", 2000)
        });
    }
    if !bad_address_ports.is_empty() {
        let f = monitor::classify_scanner_error(&format!("bad address {}", probed.join(", ")));
        monitor::record_failure(monitor, parent_correlation_id, "tcp_scan", Some(host), &f, |ev| {
            ev.detail_int("bad_address_ports", bad_address_ports.len() as i64)
                .detail_int("example_port", bad_address_ports[0] as i64)
        });
    }
    let conf = confidence(&results);
    let explanation = confidence_explanation(&results);
    Ok(ScanReport {
        host: host.into(),
        resolved,
        ports: results,
        confidence: conf,
        confidence_explanation: explanation,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn empty_host_never_resolves_to_localhost() {
        // Windows resolves "" to localhost; validation must reject
        // empty/whitespace hosts on every platform (admin /admin/scan
        // with an empty body must stay 422, never scan localhost).
        for host in ["", " ", "\t\n"] {
            assert!(resolve_inner(host).is_err(), "{host:?}");
            assert!(scan(host, &[80]).is_err(), "{host:?}");
        }
    }
    #[test]
    fn bounded_addresses_dedups_and_caps_at_sixteen() {
        let many: Vec<String> = (0..20).map(|i| format!("192.0.2.{i}")).collect();
        let bounded = bounded_addresses(&many);
        assert_eq!(bounded.len(), portscan::MAX_ADDRESSES_PER_SCAN);
        assert_eq!(bounded[0], "192.0.2.0");
        assert_eq!(bounded[15], "192.0.2.15");
        let dup = vec!["::1".to_string(), "127.0.0.1".into(), "::1".into()];
        assert_eq!(bounded_addresses(&dup), vec!["::1".to_string(), "127.0.0.1".into()]);
    }

    #[test]
    fn confidence_math() {
        let open = vec![PortResult { port: 80, open: true, banner: Some("HTTP".into()), latency_ms: 1, latency_us: 900 }];
        assert!(confidence(&open) > 0.9);
        let closed = vec![PortResult { port: 80, open: false, banner: None, latency_ms: 1, latency_us: 900 }];
        assert!(confidence(&closed) < 0.5);
        // Wave 21: the number always ships with its account.
        let why = confidence_explanation(&open);
        assert!(why.contains("port 80 open with banner (+2.50)"), "{why}");
        assert!(why.contains("log-odds +2.50"), "{why}");
        assert!(confidence_explanation(&[]).contains("no ports were probed"));
    }

    #[test]
    fn wave21_invalid_ip_literal_rejected_not_dns() {
        for bad in ["256.256.256.256", "256.1.1.1", "1.2.3.999", "1.2.3", "01.2.3.4"] {
            assert!(is_invalid_ip_literal(bad), "{bad}");
            let err = resolve_inner(bad).unwrap_err();
            assert!(err.contains("invalid IP literal"), "{bad}: {err}");
            assert!(scan(bad, &[80]).is_err(), "{bad}");
        }
        for ok in ["127.0.0.1", "8.8.8.8", "example.com", "localhost", "::1"] {
            assert!(!is_invalid_ip_literal(ok), "{ok}");
        }
    }
    #[test]
    fn scan_localhost_listener() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                let _ = s.write_all(b"HELLO unified-scanner\r\n");
            }
        });
        let report = scan("127.0.0.1", &[port]).unwrap();
        assert!(report.ports[0].open);
        assert!(report.confidence > 0.8);
        // Wave 21: loopback latency is measured, never a bare 0.
        assert!(report.ports[0].latency_us > 0, "{:?}", report.ports[0]);
        assert!(report.ports[0].latency_ms >= 1);
        assert!(report.confidence_explanation.contains("open"), "{}", report.confidence_explanation);
    }

    #[test]
    fn scan_probes_every_resolved_address_not_only_first() {
        // Listener only on IPv4 loopback; "localhost" commonly
        // resolves ::1 first. First-address-only probing reported
        // this open port closed.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for _ in 0..4 {
                match listener.accept() {
                    Ok((mut s, _)) => {
                        let _ = s.write_all(b"HELLO unified-scanner\r\n");
                    }
                    Err(_) => break,
                }
            }
        });
        let report = scan("localhost", &[port]).unwrap();
        if report.resolved.iter().any(|a| a == "127.0.0.1") {
            assert_eq!(report.ports.len(), 1, "one row per port");
            assert!(report.ports[0].open, "{report:?}");
        }
    }

    #[test]
    fn monitor_records_probe_closed_but_not_scan_closed() {
        use crate::monitor::test_support::{find, read_events, temp_monitor};
        let (monitor, path) = temp_monitor("probe-closed");
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap()
            .local_addr().unwrap().port();
        // Explicit single probe: exact refused particle.
        let result = probe_port_with_monitor("127.0.0.1", closed, Duration::from_millis(500), &monitor);
        assert!(!result.open);
        let events = read_events(&path);
        let e = find(&events, "tcp_probe");
        assert_eq!(e["cause"]["code"], "SCANNER_CONNECTION_REFUSED");
        assert_eq!(e["details"]["port"], closed);
        // Bulk scan of the same closed port: normal result, no new event.
        let report = scan_with_monitor("127.0.0.1", &[closed], &monitor).unwrap();
        assert!(!report.ports[0].open);
        assert_eq!(read_events(&path).len(), events.len());
        let _ = std::fs::remove_file(&path);
    }
}
