//! Scanner section (mr-scanner core role), native Rust.
//! DNS resolution, TCP connect probing, HTTP banner grab, confidence
//! scoring (log-odds, in the spirit of ConfidenceEngineV3). The Android
//! app stays a separate client; cellular/zero-rating probes are
//! Android-only and honestly out of scope for the desktop core.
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
pub mod portscan;
mod timeutil;
pub mod tls;
pub mod watch;

use serde::Serialize;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Serialize)]
pub struct PortResult {
    pub port: u16,
    pub open: bool,
    pub banner: Option<String>,
    pub latency_ms: u128,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScanReport {
    pub host: String,
    pub resolved: Vec<String>,
    pub ports: Vec<PortResult>,
    /// 0..1 confidence the host is a live reachable service
    pub confidence: f64,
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
pub(crate) fn validate_host(host: &str) -> Result<&str, String> {
    let host = host.trim();
    if host.is_empty() {
        return Err("dns: host is required".into());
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
    let started = Instant::now();
    // IpAddr parse (not "ip:port") so IPv6 literals probe correctly.
    let Ok(sock) = ip.parse::<std::net::IpAddr>().map(|a| std::net::SocketAddr::new(a, port)) else {
        let f = monitor::classify_scanner_error(&format!("bad address {ip}:{port}"));
        return (PortResult { port, open: false, banner: None, latency_ms: 0 }, Some(f));
    };
    match unified_core::net::connect_timeout(&sock, timeout) {
        Ok(mut stream) => {
            let _ = stream.set_read_timeout(Some(Duration::from_millis(600)));
            // HTTP probe for web ports; passive banner read otherwise.
            if port == 80 || port == 8080 {
                let _ = stream.write_all(b"HEAD / HTTP/1.0\r\n\r\n");
            }
            let mut buf = [0u8; 256];
            let banner = stream.read(&mut buf).ok()
                .filter(|n| *n > 0)
                .map(|n| String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or("").to_string());
            (PortResult { port, open: true, banner, latency_ms: started.elapsed().as_millis() }, None)
        }
        Err(e) => {
            let f = monitor::classify_connect_error(&e, format!("connect {ip}:{port}: {e}"));
            (
                PortResult { port, open: false, banner: None, latency_ms: started.elapsed().as_millis() },
                Some(f),
            )
        }
    }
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
    let ip = resolved[0].clone();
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
                    .map(|p| s.spawn(|| probe_port_detailed(&ip, *p, Duration::from_secs(2))))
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
        let f = monitor::classify_scanner_error(&format!("bad address {ip}"));
        monitor::record_failure(monitor, parent_correlation_id, "tcp_scan", Some(host), &f, |ev| {
            ev.detail_int("bad_address_ports", bad_address_ports.len() as i64)
                .detail_int("example_port", bad_address_ports[0] as i64)
        });
    }
    let conf = confidence(&results);
    Ok(ScanReport { host: host.into(), resolved, ports: results, confidence: conf })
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
    fn confidence_math() {
        let open = vec![PortResult { port: 80, open: true, banner: Some("HTTP".into()), latency_ms: 1 }];
        assert!(confidence(&open) > 0.9);
        let closed = vec![PortResult { port: 80, open: false, banner: None, latency_ms: 1 }];
        assert!(confidence(&closed) < 0.5);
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
