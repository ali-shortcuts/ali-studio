//! Bounded TCP port scan of one explicitly named host.
//!
//! Safety bounds are structural, not advisory: the port list is capped
//! ([`MAX_PORTS_PER_SCAN`]), concurrency is capped
//! ([`MAX_SCAN_CONCURRENCY`]), every connect has a clamped timeout, and an
//! optional rate limit paces connection starts. Only the single host the
//! caller named is probed — there is no range/CIDR sweep here (CIDR
//! expansion in [`crate::checks`] only produces a capped list; scanning it
//! would be a separate explicit decision per host). Banner grabbing is
//! passive/short and only identifies the service; no exploit or bypass
//! payloads are ever sent. The one active probe is a plain HTTP `HEAD /`
//! on well-known web ports, same as the original `probe_port`.

use serde::Serialize;
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use crate::checks::{fingerprint_banner, ServiceFingerprint};

pub const MAX_PORTS_PER_SCAN: usize = 1024;
pub const MAX_SCAN_CONCURRENCY: usize = 32;
pub const DEFAULT_CONCURRENCY: usize = 8;

#[derive(Debug, Clone)]
pub struct PortScanOptions {
    /// 1..=MAX_SCAN_CONCURRENCY (clamped).
    pub concurrency: usize,
    /// Per-connect timeout, clamped to 50ms..=10s.
    pub timeout: Duration,
    /// Maximum connection starts per second across the whole scan.
    /// `None` = bounded only by concurrency. Values are clamped to >= 1.
    pub rate_limit_per_sec: Option<u32>,
    /// Passively read a short banner (and HEAD / on web ports) for
    /// fingerprinting. Adds up to ~300ms per open port.
    pub grab_banner: bool,
}

impl Default for PortScanOptions {
    fn default() -> Self {
        PortScanOptions {
            concurrency: DEFAULT_CONCURRENCY,
            timeout: Duration::from_secs(2),
            rate_limit_per_sec: None,
            grab_banner: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum PortState {
    #[serde(rename = "OPEN")]
    Open,
    /// Connection actively refused: host reachable, nothing listening.
    #[serde(rename = "CLOSED")]
    Closed,
    /// Timed out / unreachable: cannot distinguish filtered from down.
    #[serde(rename = "FILTERED_OR_TIMEOUT")]
    FilteredOrTimeout,
}

#[derive(Debug, Clone, Serialize)]
pub struct PortScanResult {
    pub port: u16,
    pub state: PortState,
    pub open: bool,
    pub banner: Option<String>,
    pub fingerprint: Option<ServiceFingerprint>,
    pub latency_ms: u128,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PortScanReport {
    pub host: String,
    pub resolved: Vec<String>,
    pub ports: Vec<PortScanResult>,
    pub open_ports: Vec<u16>,
    pub concurrency: usize,
    pub rate_limit_per_sec: Option<u32>,
    pub elapsed_ms: u128,
}

fn probe_one(ip: &str, port: u16, options: &PortScanOptions) -> PortScanResult {
    let started = Instant::now();
    let timeout = options.timeout.clamp(Duration::from_millis(50), Duration::from_secs(10));
    // IpAddr parse (not "ip:port") so IPv6 literals scan correctly.
    let addr: std::net::SocketAddr = match ip
        .parse::<std::net::IpAddr>()
        .map(|a| std::net::SocketAddr::new(a, port))
    {
        Ok(a) => a,
        Err(e) => {
            return PortScanResult {
                port,
                state: PortState::FilteredOrTimeout,
                open: false,
                banner: None,
                fingerprint: None,
                latency_ms: 0,
                error: Some(format!("bad address {ip}:{port}: {e}")),
            }
        }
    };
    match unified_core::net::connect_timeout(&addr, timeout) {
        Ok(mut stream) => {
            let mut banner = None;
            if options.grab_banner {
                let _ = stream.set_read_timeout(Some(Duration::from_millis(300)));
                if matches!(port, 80 | 8000 | 8080 | 8888) {
                    let _ = stream.write_all(b"HEAD / HTTP/1.0\r\nHost: scan\r\n\r\n");
                }
                let mut buf = [0u8; 512];
                if let Ok(n) = stream.read(&mut buf) {
                    if n > 0 {
                        banner = Some(
                            String::from_utf8_lossy(&buf[..n])
                                .lines()
                                .next()
                                .unwrap_or("")
                                .trim()
                                .chars()
                                .take(200)
                                .collect(),
                        );
                    }
                }
            }
            let fingerprint = Some(fingerprint_banner(banner.as_deref().unwrap_or(""), Some(port)));
            PortScanResult {
                port,
                state: PortState::Open,
                open: true,
                banner,
                fingerprint,
                latency_ms: started.elapsed().as_millis(),
                error: None,
            }
        }
        Err(e) => {
            // Closed = actively refused (kind + raw OS code, so
            // Windows WSAECONNREFUSED counts); anything else is
            // filtered/timeout, never guessed closed.
            let state = if unified_core::net::classify_io_error(&e)
                == unified_core::net::NetErrorClass::Refused
            {
                PortState::Closed
            } else {
                PortState::FilteredOrTimeout
            };
            PortScanResult {
                port,
                state,
                open: false,
                banner: None,
                fingerprint: None,
                latency_ms: started.elapsed().as_millis(),
                error: Some(e.to_string()),
            }
        }
    }
}

/// Scan `ports` on the single explicitly named `host`. Ports are sorted and
/// deduplicated; more than [`MAX_PORTS_PER_SCAN`] distinct ports is an
/// error, never a silent truncation.
pub fn scan_ports(
    host: &str,
    ports: &[u16],
    options: &PortScanOptions,
) -> Result<PortScanReport, String> {
    scan_ports_monitored(host, ports, options, crate::monitor::default_monitor().as_ref(), None)
}

/// [`scan_ports`] recording into an explicit monitor. Closed ports
/// are normal results and are not recorded; filtered/timeout ports
/// aggregate into one `port_scan_timeout` particle (counts + example
/// port), and scan-level failures (no ports, cap, DNS) record their
/// exact cause.
pub fn scan_ports_with_monitor(
    host: &str,
    ports: &[u16],
    options: &PortScanOptions,
    monitor: &unified_core::bug_monitor::BugMonitor,
) -> Result<PortScanReport, String> {
    scan_ports_monitored(host, ports, options, Some(monitor), None)
}

pub(crate) fn scan_ports_monitored(
    host: &str,
    ports: &[u16],
    options: &PortScanOptions,
    monitor: Option<&unified_core::bug_monitor::BugMonitor>,
    parent_correlation_id: Option<&str>,
) -> Result<PortScanReport, String> {
    let result = scan_ports_inner(host, ports, options);
    match &result {
        Err(e) => {
            crate::monitor::record_error(
                monitor, parent_correlation_id, "port_scan", Some(host), e,
                |ev| ev.detail_int("ports_requested", ports.len() as i64),
            );
        }
        Ok(report) => {
            let bad_address_ports: Vec<u16> = report
                .ports
                .iter()
                .filter(|r| {
                    r.error.as_deref().map(|e| e.contains("bad address")).unwrap_or(false)
                })
                .map(|r| r.port)
                .collect();
            if !bad_address_ports.is_empty() {
                let f = crate::monitor::classify_scanner_error("bad address");
                crate::monitor::record_failure(
                    monitor, parent_correlation_id, "port_scan", Some(host), &f,
                    |ev| {
                        ev.detail_int("bad_address_ports", bad_address_ports.len() as i64)
                            .detail_int("example_port", bad_address_ports[0] as i64)
                    },
                );
            }
            let timeout_ports: Vec<u16> = report
                .ports
                .iter()
                .filter(|r| {
                    r.state == PortState::FilteredOrTimeout
                        && !bad_address_ports.contains(&r.port)
                })
                .map(|r| r.port)
                .collect();
            if !timeout_ports.is_empty() {
                let f = crate::monitor::classify_connect_kind(
                    ErrorKind::TimedOut,
                    format!(
                        "{} of {} ports filtered/timed out (cannot distinguish filtered from down)",
                        timeout_ports.len(),
                        report.ports.len()
                    ),
                );
                let closed = report.ports.iter().filter(|r| r.state == PortState::Closed).count();
                crate::monitor::record_failure(
                    monitor, parent_correlation_id, "port_scan_timeout", Some(host), &f,
                    |ev| {
                        ev.detail_int("timeout_ports", timeout_ports.len() as i64)
                            .detail_int("closed_ports", closed as i64)
                            .detail_int("open_ports", report.open_ports.len() as i64)
                            .detail_int("ports_probed", report.ports.len() as i64)
                            .detail_int("example_port", timeout_ports[0] as i64)
                            .detail_int(
                                "timeout_ms",
                                options.timeout.clamp(Duration::from_millis(50), Duration::from_secs(10))
                                    .as_millis() as i64,
                            )
                    },
                );
            }
        }
    }
    result
}

fn scan_ports_inner(
    host: &str,
    ports: &[u16],
    options: &PortScanOptions,
) -> Result<PortScanReport, String> {
    let started = Instant::now();
    let mut ports: Vec<u16> = ports.to_vec();
    ports.sort_unstable();
    ports.dedup();
    if ports.is_empty() {
        return Err("portscan: no ports given".into());
    }
    if ports.len() > MAX_PORTS_PER_SCAN {
        return Err(format!(
            "portscan: {} ports exceeds cap of {MAX_PORTS_PER_SCAN}",
            ports.len()
        ));
    }
    let host = crate::validate_host(host)?;
    let resolved: Vec<String> = (host, 80)
        .to_socket_addrs()
        .map_err(|e| format!("dns {host}: {e}"))?
        .map(|a| a.ip().to_string())
        .collect();
    let ip = resolved
        .first()
        .cloned()
        .ok_or_else(|| format!("dns {host}: no addresses"))?;

    let concurrency = options.concurrency.clamp(1, MAX_SCAN_CONCURRENCY);
    let rate = options.rate_limit_per_sec.map(|r| r.max(1));
    // Pace chunk starts so connection starts stay under the rate limit:
    // a chunk of `concurrency` starts needs concurrency/rate seconds.
    let chunk_interval = rate.map(|r| Duration::from_secs_f64(concurrency as f64 / r as f64));

    let mut results = Vec::with_capacity(ports.len());
    let mut next_chunk_at: Option<Instant> = None;
    for chunk in ports.chunks(concurrency) {
        if let (Some(interval), Some(at)) = (chunk_interval, next_chunk_at) {
            let now = Instant::now();
            if at > now {
                std::thread::sleep(at - now);
            }
            let _ = interval;
        }
        let chunk_start = Instant::now();
        let chunk_results: Vec<PortScanResult> = std::thread::scope(|s| {
            let handles: Vec<_> = chunk
                .iter()
                .map(|p| s.spawn(|| probe_one(&ip, *p, options)))
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        results.extend(chunk_results);
        if let Some(interval) = chunk_interval {
            next_chunk_at = Some(chunk_start + interval);
        }
    }
    let open_ports = results.iter().filter(|r| r.open).map(|r| r.port).collect();
    Ok(PortScanReport {
        host: host.to_string(),
        resolved,
        ports: results,
        open_ports,
        concurrency,
        rate_limit_per_sec: rate,
        elapsed_ms: started.elapsed().as_millis(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn listener_with_banner(banner: &'static str) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                let _ = s.write_all(banner.as_bytes());
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        port
    }

    #[test]
    fn open_closed_and_fingerprint() {
        let open = listener_with_banner("SSH-2.0-OpenSSH_9.6\r\n");
        let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let report = scan_ports(
            "127.0.0.1",
            &[closed, open, open], // duplicate must dedup
            &PortScanOptions { timeout: Duration::from_secs(1), ..Default::default() },
        )
        .unwrap();
        assert_eq!(report.ports.len(), 2);
        assert_eq!(report.open_ports, vec![open]);
        let open_result = report.ports.iter().find(|r| r.port == open).unwrap();
        assert_eq!(open_result.state, PortState::Open);
        assert_eq!(
            open_result.fingerprint.as_ref().unwrap().service,
            crate::checks::ServiceKind::Ssh
        );
        let closed_result = report.ports.iter().find(|r| r.port == closed).unwrap();
        assert_eq!(closed_result.state, PortState::Closed);
    }

    #[test]
    fn caps_are_enforced() {
        let too_many: Vec<u16> = (0..=(MAX_PORTS_PER_SCAN as u16)).collect();
        assert!(scan_ports("127.0.0.1", &too_many, &PortScanOptions::default()).is_err());
        assert!(scan_ports("127.0.0.1", &[], &PortScanOptions::default()).is_err());
        // Concurrency request above the cap is clamped, and reported.
        let report = scan_ports(
            "127.0.0.1",
            &[9],
            &PortScanOptions {
                concurrency: 10_000,
                timeout: Duration::from_millis(200),
                grab_banner: false,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(report.concurrency, MAX_SCAN_CONCURRENCY);
    }

    #[test]
    fn rate_limit_paces_scan() {
        // 4 closed ports, concurrency 1, 20/sec => starts at 0,50,100,150ms.
        let closed: Vec<u16> = (0..4)
            .map(|_| TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port())
            .collect();
        let started = Instant::now();
        let report = scan_ports(
            "127.0.0.1",
            &closed,
            &PortScanOptions {
                concurrency: 1,
                timeout: Duration::from_millis(200),
                rate_limit_per_sec: Some(20),
                grab_banner: false,
            },
        )
        .unwrap();
        assert_eq!(report.rate_limit_per_sec, Some(20));
        assert!(
            started.elapsed() >= Duration::from_millis(120),
            "rate limit not applied: {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn monitor_records_scan_level_errors_not_closed_ports() {
        use crate::monitor::test_support::{find, read_events, temp_monitor};
        let (monitor, path) = temp_monitor("portscan");
        assert!(scan_ports_with_monitor("127.0.0.1", &[], &PortScanOptions::default(), &monitor).is_err());
        let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let report = scan_ports_with_monitor(
            "127.0.0.1", &[closed],
            &PortScanOptions { timeout: Duration::from_millis(300), grab_banner: false, ..Default::default() },
            &monitor,
        ).unwrap();
        assert_eq!(report.ports[0].state, PortState::Closed);
        let events = read_events(&path);
        // Only the scan-level error; the closed port recorded nothing.
        assert_eq!(events.len(), 1, "{events:?}");
        let e = find(&events, "port_scan");
        assert_eq!(e["cause"]["code"], "SCANNER_PORTSCAN_INVALID_CONFIG");
        let _ = std::fs::remove_file(&path);
    }
}
