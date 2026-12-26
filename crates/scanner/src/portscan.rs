//! Bounded TCP port scan of one explicitly named host.
//!
//! Safety bounds are structural, not advisory: the port list is capped
//! ([`MAX_PORTS_PER_SCAN`]), the resolved addresses probed per port
//! are capped ([`MAX_ADDRESSES_PER_SCAN`]), concurrency is capped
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
/// Maximum resolved addresses probed per port. Every resolved
/// address up to this bound is probed (a dual-stack host whose
/// first answer is ::1 must not hide a service listening only on
/// 127.0.0.1, or the reverse); the bound keeps a many-address DNS
/// answer from multiplying the port cap without limit. The full
/// resolved list is still reported in `resolved`.
pub const MAX_ADDRESSES_PER_SCAN: usize = 16;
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
    /// Passively read a short banner (and HEAD / on silent web
    /// ports) for fingerprinting. Adds up to ~600ms per open port,
    /// bounded by concurrency.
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
    /// Connect latency, rounded up to whole ms (never 0 for a
    /// probe that ran); `latency_us` is exact. Banner-grab waiting
    /// time is not counted as latency.
    pub latency_ms: u128,
    #[serde(default)]
    pub latency_us: u128,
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
    #[serde(default)]
    pub elapsed_us: u128,
}

/// Shared connection-start pacer: each probe reserves the next
/// start slot, so the rate limit holds for individual starts, not
/// just for chunk starts (a full chunk used to burst at once).
type Pacer = std::sync::Mutex<Instant>;

fn probe_one(
    ip: &str,
    port: u16,
    options: &PortScanOptions,
    pacer: Option<(&Pacer, Duration)>,
) -> PortScanResult {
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
                latency_ms: 1,
                latency_us: 1,
                error: Some(format!("bad address {ip}:{port}: {e}")),
            }
        }
    };
    if let Some((pacer, interval)) = pacer {
        let slot = {
            let mut next = pacer.lock().unwrap();
            let slot = (*next).max(Instant::now());
            *next = slot + interval;
            slot
        };
        if let Some(wait) = slot.checked_duration_since(Instant::now()) {
            std::thread::sleep(wait);
        }
    }
    // Latency counts from the actual connect start, after pacing.
    let started = Instant::now();
    match unified_core::net::connect_timeout(&addr, timeout) {
        Ok(mut stream) => {
            let (latency_ms, latency_us) = crate::latency_pair(started);
            let banner = if options.grab_banner {
                grab_banner(&mut stream, port, Duration::from_millis(600))
            } else {
                None
            };
            let fingerprint = Some(fingerprint_banner(banner.as_deref().unwrap_or(""), Some(port)));
            PortScanResult {
                port,
                state: PortState::Open,
                open: true,
                banner,
                fingerprint,
                latency_ms,
                latency_us,
                error: None,
            }
        }
        Err(e) => {
            let state = if unified_core::net::classify_io_error(&e)
                == unified_core::net::NetErrorClass::Refused
            {
                PortState::Closed
            } else {
                PortState::FilteredOrTimeout
            };
            let (latency_ms, latency_us) = crate::latency_pair(started);
            PortScanResult {
                port,
                state,
                open: false,
                banner: None,
                fingerprint: None,
                latency_ms,
                latency_us,
                error: Some(e.to_string()),
            }
        }
    }
}

/// Merge per-address results for one port into the single
/// schema row for that port (one row per port, unchanged JSON):
///
/// * OPEN if any address is open; banner/fingerprint/latency come
///   from the first open address in resolved order.
/// * Else FILTERED_OR_TIMEOUT if any address filtered/timed out
///   (that path may still hide a listener, so CLOSED would
///   overclaim), with each address's error named.
/// * Else CLOSED, likewise naming each address's error when more
///   than one address was probed. A single-address result is
///   returned exactly as probed.
fn merge_address_results(results: Vec<(String, PortScanResult)>) -> PortScanResult {
    debug_assert!(!results.is_empty());
    if results.len() == 1 {
        return results.into_iter().next().unwrap().1;
    }
    if let Some((_, open)) = results.iter().find(|(_, r)| r.open) {
        return open.clone();
    }
    let filtered = results
        .iter()
        .any(|(_, r)| r.state == PortState::FilteredOrTimeout);
    let mut merged = results
        .iter()
        .find(|(_, r)| {
            if filtered {
                r.state == PortState::FilteredOrTimeout
            } else {
                r.state == PortState::Closed
            }
        })
        .map(|(_, r)| r.clone())
        .unwrap_or_else(|| results[0].1.clone());
    merged.error = Some(
        results
            .iter()
            .map(|(addr, r)| {
                format!("{addr}: {}", r.error.as_deref().unwrap_or("no error recorded"))
            })
            .collect::<Vec<_>>()
            .join("; "),
    );
    merged
}

/// Probe one port on every address in `addrs` (already bounded by
/// the caller), in resolved order. All addresses are probed even
/// after an open one is found; only the first open address gets a
/// banner grab, later opens are connect-only.
fn probe_port_all_addresses(
    addrs: &[String],
    port: u16,
    options: &PortScanOptions,
    pacer: Option<(&Pacer, Duration)>,
) -> PortScanResult {
    let mut found_open = false;
    let mut results = Vec::with_capacity(addrs.len());
    for addr in addrs {
        let mut opts = options.clone();
        if found_open {
            opts.grab_banner = false;
        }
        let result = probe_one(addr, port, &opts, pacer);
        found_open |= result.open;
        results.push((addr.clone(), result));
    }
    merge_address_results(results)
}

/// Grab a service banner without losing it to TCP segmentation or a
/// reset. Two failure modes shaped this:
///
/// * A single `read` returns whatever segment arrived first, so a
///   banner split across segments (or a CRLF split between `\r` and
///   `\n`) was truncated and fingerprinting missed it. Accumulate
///   until the first newline, EOF, the byte cap, or the deadline;
///   bytes already read survive a later timeout/reset.
/// * On web ports the old code sent `HEAD /` immediately. A non-HTTP
///   service greeting on 8080 (SSH, say) writes its banner and may
///   close with our probe still unread in its receive buffer, which
///   makes the kernel answer RST and can discard the banner before
///   we read it (observed on Windows CI: `ports.banner-mismatch`
///   never fired). So listen passively first, like nmap: greeting
///   services identify themselves; only a silent web port gets the
///   HEAD probe, then we read its response the same way.
pub(crate) fn grab_banner(stream: &mut TcpStream, port: u16, budget: Duration) -> Option<String> {
    const MAX_BANNER_BYTES: usize = 512;
    let deadline = Instant::now() + budget;
    // Greeting services speak first, usually at once; give them a
    // generous slice of the budget before probing a web port.
    let passive_until = Instant::now() + budget.min(Duration::from_millis(250));
    let mut buf: Vec<u8> = Vec::new();

    fn read_until_line(
        stream: &mut TcpStream,
        buf: &mut Vec<u8>,
        until: Instant,
        cap: usize,
    ) {
        let mut chunk = [0u8; 256];
        while buf.len() < cap && !buf.contains(&b'\n') {
            let Some(left) = until.checked_duration_since(Instant::now()) else {
                break;
            };
            if left.is_zero() || stream.set_read_timeout(Some(left)).is_err() {
                break;
            }
            match stream.read(&mut chunk) {
                Ok(0) => break, // EOF: keep whatever arrived
                Ok(n) => {
                    let take = n.min(cap - buf.len());
                    buf.extend_from_slice(&chunk[..take]);
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                // Timeout (WouldBlock/TimedOut, platform-dependent),
                // reset, or any other error: preserve partial bytes.
                Err(_) => break,
            }
        }
    }

    read_until_line(stream, &mut buf, passive_until, MAX_BANNER_BYTES);
    // Wave 21: plain HTTP on a non-standard port (the common
    // localhost/dev-server shape) was never fingerprinted, because
    // only 80/8000/8080/8888 got the HEAD probe and an HTTP server
    // says nothing until spoken to. Probe any silent port that is
    // not a known non-HTTP service port; a greeting service has
    // already identified itself passively by this point.
    let known_non_http = matches!(
        crate::checks::port_hint(port),
        Some(kind) if kind != crate::checks::ServiceKind::Http
    );
    if buf.is_empty() && !known_non_http {
        // Silent possibly-web port: probe, then read the response.
        let _ = stream.set_write_timeout(Some(Duration::from_millis(300)));
        if stream
            .write_all(b"HEAD / HTTP/1.0\r\nHost: scan\r\n\r\n")
            .is_ok()
        {
            read_until_line(stream, &mut buf, deadline, MAX_BANNER_BYTES);
        }
    } else if !buf.contains(&b'\n') {
        // Partial greeting still trickling in: use the rest of the
        // budget rather than fingerprinting a fragment.
        read_until_line(stream, &mut buf, deadline, MAX_BANNER_BYTES);
    }

    // Wave 21: an HTTP status line alone fingerprints as "Http,
    // product unknown" — the Server header that names the product
    // is on the next line, which the old first-line-only grab
    // discarded. Keep reading the (capped) header block so
    // fingerprint_banner can extract product/version.
    if buf.starts_with(b"HTTP/") && !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        let mut chunk = [0u8; 256];
        while buf.len() < MAX_BANNER_BYTES {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            if left.is_zero() || stream.set_read_timeout(Some(left)).is_err() {
                break;
            }
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    let take = n.min(MAX_BANNER_BYTES - buf.len());
                    buf.extend_from_slice(&chunk[..take]);
                    if buf.windows(4).any(|w| w == b"\r\n\r\n")
                        || buf.windows(2).any(|w| w == b"\n\n")
                    {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    }
    let text = String::from_utf8_lossy(&buf);
    let banner: String = text
        .lines()
        .take(16)
        .map(|l| l.trim().chars().filter(|c| !c.is_control()).collect::<String>())
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
        .chars()
        .take(512)
        .collect();
    (!banner.is_empty()).then_some(banner)
}

/// Scan `ports` on the single explicitly named `host`. Ports are sorted and
/// deduplicated; more than [`MAX_PORTS_PER_SCAN`] distinct ports is an
/// error, never a silent truncation. Each port is probed on every
/// resolved address (up to [`MAX_ADDRESSES_PER_SCAN`]) and reported
/// as one row: OPEN if open on any address (first open address's
/// banner/fingerprint), else FILTERED_OR_TIMEOUT if any address
/// filtered, else CLOSED.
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
    if ports.contains(&0) {
        return Err("portscan: port 0 is not a valid target port".into());
    }
    if ports.len() > MAX_PORTS_PER_SCAN {
        return Err(format!(
            "portscan: {} ports exceeds cap of {MAX_PORTS_PER_SCAN}",
            ports.len()
        ));
    }
    // "[::1]" resolves as the bare IPv6 literal it denotes.
    let host = host.trim();
    let host = match host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        Some(inner) if inner.parse::<std::net::Ipv6Addr>().is_ok() => inner,
        _ => host,
    };
    let host = crate::validate_host(host)?;
    let mut resolved: Vec<String> = Vec::new();
    for addr in (host, 80)
        .to_socket_addrs()
        .map_err(|e| format!("dns {host}: {e}"))?
    {
        let ip = addr.ip().to_string();
        if !resolved.contains(&ip) {
            resolved.push(ip);
        }
    }
    if resolved.is_empty() {
        return Err(format!("dns {host}: no addresses"));
    }
    // Probe every resolved address (bounded), not only the first:
    // on a dual-stack name the first answer is often ::1 while the
    // service listens only on IPv4 (or the reverse), and probing
    // one address reported such open ports CLOSED.
    let probed: Vec<String> = resolved
        .iter()
        .take(MAX_ADDRESSES_PER_SCAN)
        .cloned()
        .collect();

    let concurrency = options.concurrency.clamp(1, MAX_SCAN_CONCURRENCY);
    let rate = options.rate_limit_per_sec.map(|r| r.max(1));
    let pacer = rate.map(|r| {
        (Pacer::new(Instant::now()), Duration::from_secs_f64(1.0 / r as f64))
    });

    let mut results = Vec::with_capacity(ports.len());
    for chunk in ports.chunks(concurrency) {
        let chunk_results: Vec<PortScanResult> = std::thread::scope(|s| {
            let handles: Vec<_> = chunk
                .iter()
                .map(|p| {
                    s.spawn(|| {
                        probe_port_all_addresses(&probed, *p, options,
                            pacer.as_ref().map(|(m, i)| (m, *i)))
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        results.extend(chunk_results);
    }
    let open_ports = results.iter().filter(|r| r.open).map(|r| r.port).collect();
    Ok(PortScanReport {
        host: host.to_string(),
        resolved,
        ports: results,
        open_ports,
        concurrency,
        rate_limit_per_sec: rate,
        elapsed_ms: {
            let us = started.elapsed().as_micros();
            (us + 999) / 1000
        },
        elapsed_us: started.elapsed().as_micros(),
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

    /// Connect a client stream to a one-shot server running `serve`.
    fn banner_pair<F>(serve: F) -> TcpStream
    where
        F: FnOnce(TcpStream) + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((s, _)) = listener.accept() {
                serve(s);
            }
        });
        TcpStream::connect(("127.0.0.1", port)).unwrap()
    }

    #[test]
    fn banner_split_across_segments_and_crlf_is_reassembled() {
        let mut stream = banner_pair(|mut s| {
            for part in [&b"SSH-2.0-Open"[..], b"SSH_9.6\r", b"\n"] {
                let _ = s.write_all(part);
                let _ = s.flush();
                std::thread::sleep(Duration::from_millis(30));
            }
        });
        // Port 8080: a greeting service on a web port must be heard
        // passively, in full, despite segmentation.
        let banner = grab_banner(&mut stream, 8080, Duration::from_millis(600));
        assert_eq!(banner.as_deref(), Some("SSH-2.0-OpenSSH_9.6"));
    }

    #[test]
    fn banner_greeting_then_immediate_close_survives() {
        // The Windows CI failure shape: server greets and drops the
        // socket at once. No probe may be sent before the greeting,
        // or the unread probe turns the close into a reset that can
        // discard the banner.
        let mut stream = banner_pair(|mut s| {
            let _ = s.write_all(b"SSH-2.0-OpenSSH_9.6\r\n");
        });
        let banner = grab_banner(&mut stream, 8080, Duration::from_millis(600));
        assert_eq!(banner.as_deref(), Some("SSH-2.0-OpenSSH_9.6"));
    }

    #[test]
    fn banner_silent_web_port_gets_head_probe() {
        let mut stream = banner_pair(|mut s| {
            let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
            let mut req = [0u8; 128];
            let n = s.read(&mut req).unwrap_or(0);
            assert!(
                String::from_utf8_lossy(&req[..n]).starts_with("HEAD /"),
                "silent web port must be probed"
            );
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nServer: test\r\n\r\n");
        });
        let banner = grab_banner(&mut stream, 8080, Duration::from_millis(900));
        assert_eq!(banner.as_deref(), Some("HTTP/1.1 200 OK\nServer: test"));
    }

    #[test]
    fn banner_partial_line_at_eof_is_kept() {
        let mut stream = banner_pair(|mut s| {
            let _ = s.write_all(b"220 mail ready");
        });
        let banner = grab_banner(&mut stream, 25, Duration::from_millis(600));
        assert_eq!(banner.as_deref(), Some("220 mail ready"));
    }

    #[test]
    fn wave21_plain_http_on_ephemeral_port_fingerprinted() {
        // Silent-until-spoken-to HTTP server on a non-standard port:
        // must be probed (HEAD) and fingerprinted with product +
        // version from the Server header, not "unknown".
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                let mut buf = [0u8; 512];
                let _ = s.read(&mut buf);
                assert!(String::from_utf8_lossy(&buf).starts_with("HEAD /"));
                let _ = s.write_all(
                    b"HTTP/1.1 200 OK\r\nServer: nginx/1.25.4\r\nContent-Length: 0\r\n\r\n",
                );
            }
        });
        let report = scan_ports(
            "127.0.0.1",
            &[port],
            &PortScanOptions { timeout: Duration::from_secs(2), ..Default::default() },
        )
        .unwrap();
        let row = &report.ports[0];
        assert!(row.open, "{row:?}");
        let fp = row.fingerprint.as_ref().unwrap();
        assert_eq!(fp.service, crate::checks::ServiceKind::Http, "{fp:?}");
        assert_eq!(fp.product.as_deref(), Some("nginx"), "{fp:?}");
        assert_eq!(fp.version.as_deref(), Some("1.25.4"), "{fp:?}");
        assert!(fp.confidence >= 0.9, "{fp:?}");
        // Latency measured in µs, ms rounded up — never a bare 0.
        assert!(row.latency_us > 0 && row.latency_ms >= 1, "{row:?}");
        assert!(report.elapsed_us > 0);
    }

    #[test]
    fn scan_probes_every_resolved_address_not_only_first() {
        // Listener only on IPv4 loopback. Where "localhost" also
        // resolves to ::1 (often first), probing only the first
        // resolved address reported this open port CLOSED.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for _ in 0..4 {
                match listener.accept() {
                    Ok((mut s, _)) => {
                        let _ = s.write_all(b"SSH-2.0-OpenSSH_9.6\r\n");
                    }
                    Err(_) => break,
                }
            }
        });
        let report = scan_ports(
            "localhost",
            &[port],
            &PortScanOptions { timeout: Duration::from_secs(1), ..Default::default() },
        )
        .unwrap();
        if report.resolved.iter().any(|a| a == "127.0.0.1") {
            assert_eq!(report.open_ports, vec![port], "{report:?}");
            assert_eq!(report.ports.len(), 1, "one row per port, schema unchanged");
            assert_eq!(report.ports[0].state, PortState::Open);
        }
    }

    fn result(state: PortState, error: Option<&str>) -> PortScanResult {
        PortScanResult {
            port: 443,
            state,
            open: state == PortState::Open,
            banner: (state == PortState::Open).then(|| "banner".to_string()),
            fingerprint: None,
            latency_ms: 1,
            latency_us: 1,
            error: error.map(str::to_string),
        }
    }

    #[test]
    fn merge_address_results_first_open_filtered_dominates_closed() {
        // Open on the second address wins over closed on the first.
        let merged = merge_address_results(vec![
            ("::1".into(), result(PortState::Closed, Some("refused"))),
            ("127.0.0.1".into(), result(PortState::Open, None)),
        ]);
        assert!(merged.open && merged.state == PortState::Open);
        assert_eq!(merged.banner.as_deref(), Some("banner"));
        assert!(merged.error.is_none());
        // No open: a filtered address dominates closed (that path
        // may hide a listener), and every address is named.
        let merged = merge_address_results(vec![
            ("127.0.0.1".into(), result(PortState::Closed, Some("refused"))),
            ("::1".into(), result(PortState::FilteredOrTimeout, Some("timed out"))),
        ]);
        assert_eq!(merged.state, PortState::FilteredOrTimeout);
        let error = merged.error.unwrap();
        assert!(error.contains("127.0.0.1: refused"), "{error}");
        assert!(error.contains("::1: timed out"), "{error}");
        // All closed stays closed, still naming each address.
        let merged = merge_address_results(vec![
            ("127.0.0.1".into(), result(PortState::Closed, Some("refused"))),
            ("::1".into(), result(PortState::Closed, Some("refused"))),
        ]);
        assert_eq!(merged.state, PortState::Closed);
        assert!(merged.error.unwrap().contains("::1: refused"));
        // Single address is returned exactly as probed.
        let merged = merge_address_results(vec![
            ("127.0.0.1".into(), result(PortState::Closed, Some("refused"))),
        ]);
        assert_eq!(merged.error.as_deref(), Some("refused"));
    }

    #[test]
    fn probe_all_addresses_open_only_on_second() {
        // Deterministic form of the localhost case: nothing on
        // ::1, listener on 127.0.0.1, probed in that order.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                let _ = s.write_all(b"SSH-2.0-OpenSSH_9.6\r\n");
            }
        });
        let addrs = vec!["::1".to_string(), "127.0.0.1".to_string()];
        let merged = probe_port_all_addresses(
            &addrs,
            port,
            &PortScanOptions { timeout: Duration::from_secs(1), ..Default::default() },
            None,
        );
        assert!(merged.open, "{merged:?}");
        assert_eq!(
            merged.fingerprint.as_ref().unwrap().service,
            crate::checks::ServiceKind::Ssh
        );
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
