//! Bug-monitor wiring for the scanner section: every real check
//! failure (DNS resolve/UDP query, TCP probe, DoH/DoT transport check,
//! port scan timeouts, HTTP audit, TLS inspection incl. certificate
//! hostname mismatch / expiry, host audit, CIDR/catalog validation)
//! records one particle event into the ONE unified bug file
//! (`unified_core::bug_monitor`), with a stable cause code, category,
//! retryable flag, and an English next step.
//!
//! What is deliberately NOT recorded: a closed port in a port scan /
//! host scan is a normal scan result, not a failure — recording every
//! closed port would flood the file. Port scans record one aggregated
//! timeout particle (counts + example port) when ports filtered/timed
//! out, plus scan-level errors (DNS, caps). A single explicit probe
//! (`probe_port`, DoH/DoT check, HTTP/TLS check of a named host) does
//! record its refused/timeout cause exactly. Banners, cookie values,
//! and response bodies are never recorded; only host, port, counts,
//! and structured certificate facts (SAN count, CN, days remaining).
//!
//! Entry-point convention (mirrored in the news crate): plain public
//! functions record into the process-wide `global()` monitor; each has
//! a `*_with_monitor` twin taking an explicit [`BugMonitor`]. Under
//! this crate's own `cfg(test)` the plain functions do not record, so
//! unit tests never append to a `.unified/bugs.jsonl` in the repo; the
//! `*_with_monitor` twins always record and are what the
//! fault-injection tests prove. Pure functions (header audit,
//! fingerprinting, confidence, catalog lookup, export encoding) stay
//! pure: the real check that acts on their input records the event.

use unified_core::bug_monitor::{
    global, BugEvent, BugMonitor, Cause, CauseCategory, EventKind, NextStep, Outcome, Phase,
    Section,
};

/// The monitor plain entry points record into, or `None` in this
/// crate's own unit tests (see module docs).
pub(crate) fn default_monitor() -> Option<BugMonitor> {
    if cfg!(test) {
        None
    } else {
        Some(global())
    }
}

/// One classified scanner failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannerFailure {
    pub code: String,
    pub category: CauseCategory,
    pub retryable: bool,
    pub outcome: Outcome,
    /// Safe detail text (never a banner/body/secret); core redacts again.
    pub detail: Option<String>,
    pub next_step: NextStep,
}

fn step(en: &str) -> NextStep {
    NextStep::english(en)
}

pub(crate) fn failure(
    code: impl Into<String>,
    category: CauseCategory,
    retryable: bool,
    outcome: Outcome,
    detail: Option<String>,
    next_step: NextStep,
) -> ScannerFailure {
    ScannerFailure { code: code.into(), category, retryable, outcome, detail, next_step }
}

/// English next step per cause family. Kept in one place so every
/// particle with the same code tells Ali the same next action.
fn next_step_for_code(code: &str) -> NextStep {
    if code.contains("CONNECTION_REFUSED") {
        step(
            "The port is closed — nothing is listening; if a service was expected, check that it is running and the port number is right.",
        )
    } else if code.contains("TIMEOUT") {
        step(
            "The connect/check timed out (filtered port or unresponsive host); check the connection/firewall path and retry with a longer timeout.",
        )
    } else if code.contains("HOSTNAME_MISMATCH") {
        step(
            "The TLS certificate does not cover this hostname (not in the SANs); install a certificate for this name or scan the correct hostname.",
        )
    } else if code.contains("CERT_EXPIRED") || code.contains("NOT_YET_VALID") {
        step(
            "The TLS certificate is expired or not yet valid; renew it and check the system clock.",
        )
    } else if code.contains("DNS") {
        step(
            "DNS resolution/query failed; check the hostname spelling, the connection, and whether the resolver answers.",
        )
    } else if code.contains("TLS") || code.contains("CERT") {
        step(
            "The TLS check failed; make sure this port really speaks TLS and presents a valid certificate, then retry.",
        )
    } else if code.contains("INVALID") || code.contains("CONFIG") {
        step(
            "The check input was invalid; fix the hostname/port/range and run again.",
        )
    } else if code.contains("PARSE") || code.contains("MALFORMED") {
        step(
            "The server's reply could not be parsed; if it repeats, send this bug file back whole for exact diagnosis.",
        )
    } else {
        step(
            "Check reachability of the target host and retry; if it repeats, send this bug file back.",
        )
    }
}

fn classified(
    code: &str,
    category: CauseCategory,
    retryable: bool,
    outcome: Outcome,
    detail: Option<String>,
) -> ScannerFailure {
    failure(code, category, retryable, outcome, detail, next_step_for_code(code))
}

/// Classify a scanner error string (the exact strings this crate
/// produces) into a stable monitor cause. Structured call sites that
/// know the `io::ErrorKind` use [`classify_connect_kind`] instead —
/// string matching is only for errors that already lost their kind.
pub fn classify_scanner_error(err: &str) -> ScannerFailure {
    let lower = err.to_ascii_lowercase();
    // The not-HTTP detail embeds raw response bytes: never record it.
    let detail = if lower.contains("response is not http") {
        Some("response is not HTTP".to_string())
    } else {
        Some(err.chars().take(300).collect())
    };
    use CauseCategory as C;
    // Wave 21: validation failures are config particles, never
    // retryable network/DNS failures. An invalid IP literal
    // (256.256.256.256) used to read as "DNS failed, retry".
    if lower.contains("invalid ip literal") || lower.contains("bad address")
        || lower.contains("not an ip literal")
    {
        return classified("SCANNER_BAD_ADDRESS_INVALID", C::Config, false, Outcome::Failed, detail);
    }
    if lower.contains("invalid host") || lower.contains("invalid tls server name")
        || lower.contains("invalid url") || lower.contains("host is required")
    {
        return classified("SCANNER_HOSTNAME_INVALID", C::Config, false, Outcome::Failed, detail);
    }
    // Verified-TLS failures (self-signed / unknown issuer / expired
    // chain at the rustls layer): the certificate is the cause,
    // not the network, and retrying unchanged cannot help.
    if lower.contains("invalid peer certificate") || lower.contains("unknownissuer")
        || lower.contains("unknown issuer") || lower.contains("certificate verify failed")
        || lower.contains("self-signed") || lower.contains("self signed")
    {
        return classified(
            "SCANNER_TLS_CERT_UNVERIFIED_INVALID", C::Config, false, Outcome::Refused, detail,
        );
    }
    if lower.contains("no addresses") {
        return classified("SCANNER_DNS_NO_ADDRESSES", C::Mapping, false, Outcome::Refused, detail);
    }
    // Exact transport cause first, by raw OS code / both platforms'
    // phrasings via the shared core classifier — before the DNS
    // prefix branch, so a DNS UDP deadline on Windows
    // ("recv … did not properly respond … (os error 10060)",
    // WSAETIMEDOUT, which contains neither "timed out" nor
    // "timeout") is a timeout particle, never generic network.
    // DNS parse/rcode/config strings carry no transport code or
    // phrase, so they still reach the DNS branch below.
    {
        use unified_core::net::NetErrorClass as N;
        match unified_core::net::classify_error_text(err) {
            Some(N::Refused) => {
                return classified("SCANNER_CONNECTION_REFUSED", C::Network, false, Outcome::Refused, detail);
            }
            Some(N::Timeout) | Some(N::WouldBlock) => {
                // TLS no-response within the deadline is a timeout
                // particle, not a generic TLS failure.
                let code = if lower.contains("tls:") { "SCANNER_TLS_TIMEOUT" } else { "SCANNER_CONNECT_TIMEOUT" };
                return classified(code, C::Timeout, true, Outcome::Timeout, detail);
            }
            Some(N::Reset)
            | Some(N::Aborted)
            | Some(N::Unreachable)
            | Some(N::BrokenPipe)
            | Some(N::NotConnected)
            | Some(N::AddrInUse)
            | Some(N::AddrNotAvailable)
            | Some(N::PermissionDenied) => {
                return classified("SCANNER_CONNECT_NETWORK_ERROR", C::Network, true, Outcome::Failed, detail);
            }
            Some(N::Other) | None => {}
        }
    }
    if lower.starts_with("dns") || lower.contains("dns:") || lower.contains("failed to lookup") {
        if lower.contains("invalid hostname") || lower.contains("ip literal, not a hostname") {
            return classified("SCANNER_HOSTNAME_INVALID", C::Config, false, Outcome::Failed, detail);
        }
        if lower.contains("rcode") {
            return classified("SCANNER_DNS_RCODE_ERROR", C::Mapping, false, Outcome::Refused, detail);
        }
        if lower.contains("response truncated") {
            return classified("SCANNER_DNS_TRUNCATED_RESPONSE_PARSE", C::Parse, true, Outcome::Observed, detail);
        }
        if lower.contains("truncated") || lower.contains("mismatch")
            || lower.contains("not a response") || lower.contains("invalid label")
            || lower.contains("overruns")
        {
            return classified("SCANNER_DNS_RESPONSE_MALFORMED_PARSE", C::Parse, false, Outcome::Failed, detail);
        }
        if lower.contains("exceeds cap") {
            return classified("SCANNER_DNS_RESOLVERS_INVALID_CONFIG", C::Config, false, Outcome::Failed, detail);
        }
        return classified("SCANNER_DNS_FAILED", C::Network, true, Outcome::Failed, detail);
    }
    if lower.contains("timed out") || lower.contains("timeout")
        || lower.contains("resource temporarily unavailable")
        || lower.contains("would block")
    {
        // TLS no-response within the deadline is a timeout particle,
        // not a generic TLS failure.
        let code = if lower.contains("tls:") { "SCANNER_TLS_TIMEOUT" } else { "SCANNER_CONNECT_TIMEOUT" };
        return classified(code, C::Timeout, true, Outcome::Timeout, detail);
    }
    if lower.contains("alert") {
        return classified("SCANNER_TLS_HANDSHAKE_ALERT", C::SiteRefused, false, Outcome::Refused, detail);
    }
    if lower.contains("not a tls server") || lower.contains("unexpected record type")
        || lower.contains("implausible")
    {
        return classified("SCANNER_TLS_UNEXPECTED_RESPONSE_PARSE", C::Parse, false, Outcome::Failed, detail);
    }
    if lower.contains("truncated record") || lower.contains("short serverhello")
        || lower.contains("short certificate") || lower.contains("overruns message")
        || lower.contains("exceeds 256 kib")
    {
        return classified("SCANNER_TLS_TRUNCATED_PARSE", C::Parse, false, Outcome::Failed, detail);
    }
    if lower.contains("tls: no response") || lower.contains("send clienthello") {
        return classified("SCANNER_TLS_NO_RESPONSE_NETWORK_ERROR", C::Network, true, Outcome::Failed, detail);
    }
    if lower.contains("empty response") {
        return classified("SCANNER_HTTP_EMPTY_RESPONSE_NETWORK_ERROR", C::Network, true, Outcome::Failed, detail);
    }
    if lower.contains("response is not http") {
        return classified("SCANNER_HTTP_NOT_HTTP_PARSE", C::Parse, false, Outcome::Failed, detail);
    }
    if lower.starts_with("connect ") || lower.contains("network is unreachable")
        || lower.contains("no route to host") || lower.contains("connection reset")
        || lower.contains("connection aborted") || lower.contains("broken pipe")
    {
        return classified("SCANNER_CONNECT_NETWORK_ERROR", C::Network, true, Outcome::Failed, detail);
    }
    if lower.starts_with("read response") || lower.starts_with("send request")
        || lower.starts_with("recv ") || lower.starts_with("send ")
    {
        return classified("SCANNER_TRANSPORT_NETWORK_ERROR", C::Network, true, Outcome::Failed, detail);
    }
    if lower.contains("bad address") || lower.contains("not an ip literal") {
        return classified("SCANNER_BAD_ADDRESS_INVALID", C::Config, false, Outcome::Failed, detail);
    }
    if lower.contains("cidr") {
        return classified("SCANNER_CIDR_INVALID_CONFIG", C::Config, false, Outcome::Failed, detail);
    }
    if lower.contains("portscan:") {
        return classified("SCANNER_PORTSCAN_INVALID_CONFIG", C::Config, false, Outcome::Failed, detail);
    }
    classified("SCANNER_CHECK_NETWORK_ERROR", C::Network, true, Outcome::Failed, detail)
}

/// Exact cause from a connect `io::ErrorKind` (closed vs filtered/
/// timeout vs unreachable are different particles, never merged).
pub fn classify_connect_kind(kind: std::io::ErrorKind, detail: String) -> ScannerFailure {
    use std::io::ErrorKind as K;
    match kind {
        K::ConnectionRefused => classified(
            "SCANNER_CONNECTION_REFUSED", CauseCategory::Network, false,
            Outcome::Refused, Some(detail),
        ),
        K::TimedOut | K::WouldBlock => classified(
            "SCANNER_CONNECT_TIMEOUT", CauseCategory::Timeout, true,
            Outcome::Timeout, Some(detail),
        ),
        _ => classified(
            "SCANNER_CONNECT_NETWORK_ERROR", CauseCategory::Network, true,
            Outcome::Failed, Some(detail),
        ),
    }
}

/// Exact cause from a connect `io::Error`, classified by raw OS
/// code first (Winsock 10061 is refused even when `ErrorKind`
/// wording differs) via `unified_core::net`.
pub fn classify_connect_error(err: &std::io::Error, detail: String) -> ScannerFailure {
    use unified_core::net::NetErrorClass as N;
    match unified_core::net::classify_io_error(err) {
        N::Refused => classified(
            "SCANNER_CONNECTION_REFUSED", CauseCategory::Network, false,
            Outcome::Refused, Some(detail),
        ),
        N::Timeout | N::WouldBlock => classified(
            "SCANNER_CONNECT_TIMEOUT", CauseCategory::Timeout, true,
            Outcome::Timeout, Some(detail),
        ),
        _ => classified(
            "SCANNER_CONNECT_NETWORK_ERROR", CauseCategory::Network, true,
            Outcome::Failed, Some(detail),
        ),
    }
}

/// Certificate particles from structured inspection facts.
pub(crate) fn cert_failure(code: &str, detail: String) -> ScannerFailure {
    let category = if code.contains("PARSE") {
        CauseCategory::Parse
    } else if code.contains("BLOCKED") {
        CauseCategory::SiteRefused
    } else {
        CauseCategory::Config
    };
    classified(code, category, false, Outcome::Refused, Some(detail))
}

fn cause_of(f: &ScannerFailure) -> Cause {
    let mut cause = Cause::new(f.code.clone()).category(f.category).retryable(f.retryable);
    if let Some(detail) = &f.detail {
        cause = cause.with_detail(detail.clone());
    }
    cause
}

/// Record one classified failure as a particle point event. `extra`
/// adds structured details (port, counts, …) and must never attach
/// banners, bodies, or secrets.
pub(crate) fn record_failure(
    monitor: Option<&BugMonitor>,
    parent_correlation_id: Option<&str>,
    operation: &str,
    site: Option<&str>,
    f: &ScannerFailure,
    extra: impl FnOnce(BugEvent) -> BugEvent,
) -> u64 {
    let Some(monitor) = monitor else { return 0 };
    let mut event = BugEvent::new(Section::Scanner, EventKind::Scanner, operation, Phase::Error)
        .outcome(f.outcome)
        .cause(cause_of(f))
        .next_step(f.next_step.clone());
    if let Some(site) = site {
        event = event.site(site.to_string());
    }
    if let Some(parent) = parent_correlation_id {
        event = event.parent_correlation(parent.to_string());
    }
    monitor.record_event_lossy(extra(event))
}

/// Record an observed-but-degraded state (e.g. a truncated DNS
/// answer): finish phase, observed outcome, cause + next step still
/// attached so the particle is diagnosable without counting as a
/// hard failure.
pub(crate) fn record_observed(
    monitor: Option<&BugMonitor>,
    parent_correlation_id: Option<&str>,
    operation: &str,
    site: Option<&str>,
    f: &ScannerFailure,
    extra: impl FnOnce(BugEvent) -> BugEvent,
) -> u64 {
    let Some(monitor) = monitor else { return 0 };
    let mut event = BugEvent::new(Section::Scanner, EventKind::Scanner, operation, Phase::Finish)
        .outcome(Outcome::Observed)
        .cause(cause_of(f))
        .next_step(f.next_step.clone());
    if let Some(site) = site {
        event = event.site(site.to_string());
    }
    if let Some(parent) = parent_correlation_id {
        event = event.parent_correlation(parent.to_string());
    }
    monitor.record_event_lossy(extra(event))
}

/// Classify + record an error string in one call.
pub(crate) fn record_error(
    monitor: Option<&BugMonitor>,
    parent_correlation_id: Option<&str>,
    operation: &str,
    site: Option<&str>,
    err: &str,
    extra: impl FnOnce(BugEvent) -> BugEvent,
) -> u64 {
    let f = classify_scanner_error(err);
    record_failure(monitor, parent_correlation_id, operation, site, &f, extra)
}

/// Begin a host-audit operation guard: start now, paired finish on
/// close, sub-check particles link back via `parent_correlation_id`.
pub(crate) fn begin_operation(
    monitor: Option<&BugMonitor>,
    operation: &str,
    site: Option<&str>,
) -> Option<unified_core::bug_monitor::OperationGuard> {
    monitor.map(|m| m.begin(Section::Scanner, site, EventKind::Scanner, operation))
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use unified_core::bug_monitor::BugMonitor;

    pub(crate) fn temp_monitor(tag: &str) -> (BugMonitor, PathBuf) {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "unified-scanner-monitor-test-{}-{tag}-{n}.jsonl",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        (BugMonitor::with_path(path.clone()), path)
    }

    pub(crate) fn read_events(path: &PathBuf) -> Vec<serde_json::Value> {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        text.lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).expect("monitor line is JSON"))
            .collect()
    }

    pub(crate) fn find<'a>(events: &'a [serde_json::Value], operation: &str) -> &'a serde_json::Value {
        events
            .iter()
            .find(|e| e["operation"] == operation)
            .unwrap_or_else(|| panic!("no {operation} event in {events:?}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_exact_causes() {
        let cases: &[(&str, &str, bool)] = &[
            ("dns example.af: failed to lookup address information", "SCANNER_DNS_FAILED", true),
            ("dns example.af: no addresses", "SCANNER_DNS_NO_ADDRESSES", false),
            ("connect 127.0.0.1:9: Connection refused", "SCANNER_CONNECTION_REFUSED", false),
            ("connect 203.0.113.7:443: Connection timed out", "SCANNER_CONNECT_TIMEOUT", true),
            // Windows DNS UDP recv deadline: WSAETIMEDOUT phrasing
            // contains neither "timed out" nor "timeout".
            ("recv 127.0.0.1:53: A connection attempt failed because the connected party \
              did not properly respond after a period of time, or established connection \
              failed because connected host has failed to respond. (os error 10060)",
             "SCANNER_CONNECT_TIMEOUT", true),
            ("dns example.af: A connection attempt failed because the connected party \
              did not properly respond after a period of time (os error 10060)",
             "SCANNER_CONNECT_TIMEOUT", true),
            ("recv 127.0.0.1:53: A non-blocking socket operation could not be completed \
              immediately. (os error 10035)",
             "SCANNER_CONNECT_TIMEOUT", true),
            ("connect 127.0.0.1:9: No connection could be made because the target \
              machine actively refused it. (os error 10061)",
             "SCANNER_CONNECTION_REFUSED", false),
            ("recv 127.0.0.1:53: An existing connection was forcibly closed by the \
              remote host. (os error 10054)",
             "SCANNER_CONNECT_NETWORK_ERROR", true),
            ("tls: no response (Resource temporarily unavailable (os error 11))",
             "SCANNER_TLS_TIMEOUT", true),
            ("server sent alert level 2 description 40 to TLS 1.2 ClientHello",
             "SCANNER_TLS_HANDSHAKE_ALERT", false),
            ("tls: unexpected record type 0x48; not a TLS server?",
             "SCANNER_TLS_UNEXPECTED_RESPONSE_PARSE", false),
            ("empty response", "SCANNER_HTTP_EMPTY_RESPONSE_NETWORK_ERROR", true),
            ("portscan: 2000 ports exceeds cap of 1024",
             "SCANNER_PORTSCAN_INVALID_CONFIG", false),
            ("cidr 10.0.0.0/8: expands to 16777216 addresses, cap is 1024",
             "SCANNER_CIDR_INVALID_CONFIG", false),
            // Wave 21: invalid IP is config, not retryable DNS.
            ("invalid IP literal \"256.256.256.256\": dotted numeric address is not a valid IPv4 address",
             "SCANNER_BAD_ADDRESS_INVALID", false),
            ("invalid host \"bad host\"", "SCANNER_HOSTNAME_INVALID", false),
            ("https read: invalid peer certificate: UnknownIssuer",
             "SCANNER_TLS_CERT_UNVERIFIED_INVALID", false),
        ];
        for (err, code, retryable) in cases {
            let f = classify_scanner_error(err);
            assert_eq!(f.code, *code, "{err}");
            assert_eq!(f.retryable, *retryable, "{err}");
            assert_eq!(f.next_step.fa, f.next_step.en, "next step English-only: {err}");
            assert!(!f.next_step.en.is_empty());
            assert_ne!(
                Cause::new(f.code.clone()).classification().confidence,
                unified_core::bug_monitor::ClassificationConfidence::Low,
                "{err} -> {}",
                f.code
            );
        }
        // The 10060 particle is Timeout category + outcome, not Network.
        let f = classify_scanner_error(
            "recv 127.0.0.1:53: A connection attempt failed because the connected party \
             did not properly respond after a period of time (os error 10060)",
        );
        assert_eq!(f.category, CauseCategory::Timeout);
        assert_eq!(f.outcome, Outcome::Timeout);
        // Raw response bytes in the not-HTTP error never reach the file.
        let f = classify_scanner_error("response is not HTTP (starts \"SSH-2.0-secretbanner\")");
        assert_eq!(f.code, "SCANNER_HTTP_NOT_HTTP_PARSE");
        assert!(!f.detail.unwrap().contains("secretbanner"));
        // Connect kinds stay distinct particles.
        assert_eq!(
            classify_connect_kind(std::io::ErrorKind::ConnectionRefused, "x".into()).code,
            "SCANNER_CONNECTION_REFUSED"
        );
        assert_eq!(
            classify_connect_kind(std::io::ErrorKind::TimedOut, "x".into()).code,
            "SCANNER_CONNECT_TIMEOUT"
        );
    }
}
