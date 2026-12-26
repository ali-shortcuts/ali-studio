//! One-host desktop audit orchestrator: DNS consistency + bounded port
//! scan + TLS inspection + HTTP header/cookie audit, folded into the
//! mr-scanner confidence model and the v1 export schema.
//!
//! Only the single explicitly named host is contacted. Signal classes
//! follow the Kotlin plugins: DNS consistency is STRONG support on
//! divergence / MODERATE refute on agreement, SAN coverage is DEFINITIVE
//! either way (`plugin.host.snisan`); everything else abstains and only
//! contributes a summary line, exactly like the Kotlin plugins that report
//! facts without voting. Detection/audit only — no bypass, fragmentation,
//! SNI-spoofing or payload plugins are ported, by design.

use serde::Serialize;
use std::time::Duration;

use crate::confidence::{compute, ConfidenceReport, EvidenceClass, Signal, SignalPolarity};
use crate::dns::{audit_email_auth, dns_consistency_monitored, DnsConsistency, EmailAuthAudit, DEFAULT_RESOLVERS};
use crate::export::{HostExport, ScanExport};
use crate::http::{audit_http_monitored, HttpAudit};
use crate::portscan::{scan_ports_monitored, PortScanOptions, PortScanReport};
use crate::timeutil::{now_unix, unix_to_iso8601};
use unified_core::bug_monitor::Outcome;
use crate::tls::{inspect_tls_at_monitored, CertValidity, TlsInspection};

#[derive(Debug, Clone)]
pub struct AuditOptions {
    /// The authoritative probe list (wave 21). When non-empty, NO
    /// section probes a port outside this list: the HTTP/TLS
    /// sections run on `http_port`/`tls_port` only if that port is
    /// listed (and open), otherwise on a suitable open listed port
    /// (plain-HTTP fingerprint / known TLS port), otherwise they
    /// are skipped with a summary saying so. The old behaviour —
    /// `--ports=<custom>` still probing default 80/443 — is gone.
    /// When empty, `http_port`/`tls_port` are probed directly
    /// (section-only audit).
    pub ports: Vec<u16>,
    pub resolvers: Vec<String>,
    pub timeout: Duration,
    pub port_scan: PortScanOptions,
    pub do_dns: bool,
    pub do_tls: bool,
    pub tls_port: u16,
    pub do_http: bool,
    pub http_port: u16,
    /// SPF/DMARC TXT audit. Opt-in (default false): it queries the
    /// _dmarc subdomain too, so it is never a silent extra lookup.
    pub do_email_auth: bool,
}

impl Default for AuditOptions {
    fn default() -> Self {
        AuditOptions {
            ports: vec![80, 443],
            resolvers: DEFAULT_RESOLVERS.iter().map(|s| s.to_string()).collect(),
            timeout: Duration::from_secs(3),
            // Safe default: pace connection starts (20/s) unless the
            // caller explicitly chooses otherwise.
            port_scan: PortScanOptions { rate_limit_per_sec: Some(20), ..Default::default() },
            do_dns: true,
            do_tls: true,
            tls_port: 443,
            do_http: true,
            http_port: 80,
            do_email_auth: false,
        }
    }
}

/// What this desktop audit honestly cannot prove, attached to every report.
pub const UNPROVEN: &[&str] = &[
    "cellular / zero-rating behaviour (Android-only in mr-scanner; needs the Android client on a SIM)",
    "TLS signatures/root trust (chain structure is validated locally; signatures and root store are not verified)",
    "live HTTPS response headers (no TLS client stack in scanner crate; raw-response audit only)",
    "DoH answer content (DoH/DoT checks are TCP reachability only, protocol_verified=false)",
];

#[derive(Debug, Clone, Serialize)]
pub struct HostAudit {
    pub host: String,
    pub resolved: Vec<String>,
    pub dns: Option<DnsConsistency>,
    pub ports: Option<PortScanReport>,
    pub tls: Option<TlsInspection>,
    pub http: Option<HttpAudit>,
    pub email_auth: Option<EmailAuthAudit>,
    pub confidence: ConfidenceReport,
    pub summaries: Vec<String>,
    pub started_at: String,
    pub finished_at: String,
    pub unproven: Vec<String>,
}

impl HostAudit {
    pub fn to_export(&self, scan_id: &str, profile: &str, config_canonical: &str) -> ScanExport {
        let mut host = HostExport::from_report(
            &self.host,
            self.resolved.clone(),
            &self.confidence,
            self.summaries.clone(),
        );
        host.dns = self.dns.as_ref().and_then(|v| serde_json::to_value(v).ok());
        host.ports = self.ports.as_ref().and_then(|v| serde_json::to_value(v).ok());
        host.tls = self.tls.as_ref().and_then(|v| serde_json::to_value(v).ok());
        host.http = self.http.as_ref().and_then(|v| serde_json::to_value(v).ok());
        if let Some(auth) = &self.email_auth {
            host.plugin_summaries.push(format!(
                "emailauth: spf={:?} all={:?} dmarc_policy={:?} answered={}",
                auth.spf_record.is_some(), auth.spf_all, auth.dmarc_policy, auth.queries_answered));
        }
        ScanExport::new(
            scan_id,
            profile,
            config_canonical,
            &self.started_at,
            &self.finished_at,
            vec![host],
        )
    }
}

/// Audit one explicitly named host. Individual section failures are
/// recorded in summaries/signals rather than aborting the whole audit.
pub fn audit_host(host: &str, options: &AuditOptions) -> HostAudit {
    audit_host_monitored(host, options, crate::monitor::default_monitor().as_ref())
}

/// [`audit_host`] recording into an explicit monitor: one
/// `host_audit` operation (start/finish) with every sub-check
/// failure particle (DNS, port-scan timeout, TLS, HTTP) linked
/// under it. The audit itself completes even when sections fail, so
/// the finish outcome is `observed` when any section errored.
pub fn audit_host_with_monitor(
    host: &str,
    options: &AuditOptions,
    monitor: &unified_core::bug_monitor::BugMonitor,
) -> HostAudit {
    audit_host_monitored(host, options, Some(monitor))
}

fn audit_host_monitored(
    host: &str,
    options: &AuditOptions,
    monitor: Option<&unified_core::bug_monitor::BugMonitor>,
) -> HostAudit {
    let started_at = unix_to_iso8601(now_unix());
    let host = host.trim().trim_end_matches('.').to_string();
    let op = crate::monitor::begin_operation(monitor, "host_audit", Some(&host));
    let parent = op.as_ref().map(|g| g.correlation_id().to_string());
    let parent = parent.as_deref();
    let mut signals: Vec<Signal> = Vec::new();
    let mut summaries: Vec<String> = Vec::new();
    let mut resolved: Vec<String> = Vec::new();
    let audit_started = std::time::Instant::now();

    // Wave 21: an invalid IP literal (256.256.256.256) is a
    // validation error with zero network traffic, represented in
    // summaries + confidence + monitor — not a DNS failure after
    // probing default ports.
    if crate::is_invalid_ip_literal(&host) {
        let error = format!(
            "invalid IP literal {host:?}: dotted numeric address is not a valid IPv4 address (each part must be 0..=255); not treated as a hostname, no ports probed"
        );
        summaries.push(format!("audit: {error}"));
        signals.push(Signal::abstain(
            "plugin.host.dnsconsistency",
            EvidenceClass::Strong,
            error.clone(),
        ));
        crate::monitor::record_error(monitor, parent, "host_audit", Some(&host), &error, |ev| {
            ev.detail_int("ports_requested", options.ports.len() as i64)
        });
        let confidence = compute(&signals);
        if let Some(op) = op {
            op.finish_with(Outcome::Observed, |ev| {
                ev.detail_bool("invalid_ip_literal", true)
                    .detail_int("ports_requested", options.ports.len() as i64)
                    .detail_int("latency_us", audit_started.elapsed().as_micros() as i64)
            });
        }
        return HostAudit {
            host,
            resolved,
            dns: None,
            ports: None,
            tls: None,
            http: None,
            email_auth: None,
            confidence,
            summaries,
            started_at,
            finished_at: unix_to_iso8601(now_unix()),
            unproven: UNPROVEN.iter().map(|s| s.to_string()).collect(),
        };
    }

    // DNS consistency (hostnames only; IP literals have nothing to compare).
    let dns = if options.do_dns && host.parse::<std::net::IpAddr>().is_err() {
        let resolvers: Vec<&str> = options.resolvers.iter().map(String::as_str).collect();
        match dns_consistency_monitored(&host, &resolvers, options.timeout, monitor, parent) {
            Ok(consistency) => {
                resolved = consistency.union.clone();
                summaries.push(format!(
                    "dnsconsistency: resolvers={} divergent={} consistent={}",
                    consistency.answering_resolvers,
                    consistency.divergent.len(),
                    consistency.consistent
                ));
                signals.push(consistency.signal.clone());
                Some(consistency)
            }
            Err(e) => {
                summaries.push(format!("dnsconsistency: error {e}"));
                signals.push(Signal::abstain(
                    "plugin.host.dnsconsistency",
                    EvidenceClass::Strong,
                    e,
                ));
                None
            }
        }
    } else {
        if let Ok(ip) = host.parse::<std::net::IpAddr>() {
            resolved = vec![ip.to_string()];
        }
        None
    };
    if resolved.is_empty() {
        if let Ok(addrs) = crate::resolve_inner(&host) {
            resolved = addrs;
        }
    }

    // Bounded port scan.
    let ports = if options.ports.is_empty() {
        None
    } else {
        match scan_ports_monitored(&host, &options.ports, &options.port_scan, monitor, parent) {
            Ok(report) => {
                summaries.push(format!(
                    "portscan: open={:?} of {} probed (concurrency {}, rate {:?}/s)",
                    report.open_ports,
                    report.ports.len(),
                    report.concurrency,
                    report.rate_limit_per_sec
                ));
                Some(report)
            }
            Err(e) => {
                summaries.push(format!("portscan: error {e}"));
                None
            }
        }
    };

    // TLS inspection + SAN signal (mr-scanner plugin.host.snisan classes).
    // Wave 21 port selection: see AuditOptions::ports.
    let tls_port_choice: Option<u16> = if !options.do_tls {
        None
    } else if options.ports.is_empty() {
        Some(options.tls_port)
    } else if options.ports.contains(&options.tls_port)
        && ports
            .as_ref()
            .map(|r| r.open_ports.contains(&options.tls_port))
            .unwrap_or(true)
    {
        // Listed and open (re-probing a known-closed port only
        // manufactures a refused particle + false findings; a
        // listed-but-closed 443 falls through to derivation below).
        Some(options.tls_port)
    } else {
        // Default 443 (or any unlisted tls_port) is never probed.
        // A known TLS port that is listed AND open is used instead.
        const TLS_PORTS: &[u16] = &[443, 8443, 9443, 993, 995, 465, 636, 853];
        let derived = ports.as_ref().and_then(|report| {
            TLS_PORTS.iter().copied().find(|p| report.open_ports.contains(p))
        });
        match derived {
            Some(p) => {
                summaries.push(format!(
                    "tls: probing open listed port {p} (default {} not in --ports, not probed)",
                    options.tls_port
                ));
                Some(p)
            }
            None => {
                summaries.push(format!(
                    "tls: skipped (no open TLS port in --ports {:?}; port {} not probed)",
                    options.ports, options.tls_port
                ));
                None
            }
        }
    };
    let tls = if let Some(tls_port) = tls_port_choice {
        let inspection = inspect_tls_at_monitored(
            &host, tls_port, options.timeout, now_unix(), monitor, parent,
        );
        match (&inspection.certificate, inspection.hostname_matches) {
            (Some(cert), Some(true)) => {
                signals.push(Signal::new(
                    "plugin.host.snisan",
                    SignalPolarity::Refutes,
                    EvidenceClass::Definitive,
                    "SAN covers host",
                ));
                summaries.push(format!(
                    "tls: {} cipher={} cn={} sans={} validity={:?} days_remaining={:?} tls13={:?}",
                    inspection.protocol_version.as_deref().unwrap_or("?"),
                    inspection.cipher_suite.as_deref().unwrap_or("?"),
                    cert.subject_cn.as_deref().unwrap_or("?"),
                    cert.san_dns.len(),
                    inspection.validity,
                    inspection.days_remaining,
                    inspection.tls13_supported
                ));
            }
            (Some(cert), Some(false)) => {
                signals.push(Signal::new(
                    "plugin.host.snisan",
                    SignalPolarity::Supports,
                    EvidenceClass::Definitive,
                    "SAN mismatch — certificate does not cover this host",
                ));
                summaries.push(format!(
                    "tls: SAN mismatch cn={} sans={:?}",
                    cert.subject_cn.as_deref().unwrap_or("?"),
                    cert.san_dns
                ));
            }
            _ => {
                signals.push(Signal::abstain(
                    "plugin.host.snisan",
                    EvidenceClass::Definitive,
                    inspection
                        .error
                        .clone()
                        .unwrap_or_else(|| "no certificate".to_string()),
                ));
                summaries.push(format!(
                    "tls: no certificate ({})",
                    inspection.error.as_deref().unwrap_or("unknown")
                ));
            }
        }
        if inspection.validity == Some(CertValidity::Expired) {
            summaries.push("tls: certificate EXPIRED".to_string());
        }
        Some(inspection)
    } else {
        None
    };

    // Plain-HTTP audit (abstains, like the Kotlin header plugins).
    // Wave 21 port selection mirrors TLS, with one addition: a
    // plain-HTTP service on a custom listed port is found via the
    // port-scan fingerprint (or as the single unknown open port),
    // so `--ports=<dev-server-port>` audits that service instead
    // of default 80.
    let http_port_choice: Option<u16> = if !options.do_http {
        None
    } else if options.ports.is_empty() {
        Some(options.http_port)
    } else if options.ports.contains(&options.http_port)
        && ports
            .as_ref()
            .map(|r| r.open_ports.contains(&options.http_port))
            .unwrap_or(true)
    {
        Some(options.http_port)
    } else {
        const HTTP_PORTS: &[u16] = &[80, 8000, 8080, 8008, 8888, 3000, 5000, 9000];
        let derived = ports.as_ref().and_then(|report| {
            let open: Vec<&crate::portscan::PortScanResult> =
                report.ports.iter().filter(|r| r.open).collect();
            // 1. Fingerprinted plain HTTP, any port.
            open.iter()
                .find(|r| {
                    r.fingerprint.as_ref().map(|f| f.service)
                        == Some(crate::checks::ServiceKind::Http)
                })
                .map(|r| r.port)
                // 2. Known plain-HTTP port, open.
                .or_else(|| HTTP_PORTS.iter().copied().find(|p| report.open_ports.contains(p)))
                // 3. A single unknown open port: try plain HTTP
                //    there (the custom-port dev server shape).
                //    Identified non-HTTP services are never sent
                //    an HTTP request by this fallback.
                .or_else(|| {
                    let unknown: Vec<u16> = open
                        .iter()
                        .filter(|r| {
                            r.fingerprint.as_ref().map(|f| f.service)
                                == Some(crate::checks::ServiceKind::Unknown)
                        })
                        .map(|r| r.port)
                        .collect();
                    if unknown.len() == 1 { Some(unknown[0]) } else { None }
                })
        });
        match derived {
            Some(p) => {
                summaries.push(format!(
                    "http: probing open listed port {p} (default {} not in --ports, not probed)",
                    options.http_port
                ));
                Some(p)
            }
            None => {
                summaries.push(format!(
                    "http: skipped (no open plain-HTTP port in --ports {:?}; port {} not probed)",
                    options.ports, options.http_port
                ));
                None
            }
        }
    };
    let http = if let Some(http_port) = http_port_choice {
        let audit = audit_http_monitored(&host, http_port, options.timeout, monitor, parent);
        match audit.status {
            Some(status) => summaries.push(format!(
                "http: status={} server={} security-headers score={} grade={} cookies={}",
                status,
                audit.server.as_deref().unwrap_or("?"),
                audit.header_audit.score,
                audit.header_audit.grade,
                audit.cookies.len()
            )),
            None => summaries.push(format!(
                "http: no response ({})",
                audit.error.as_deref().unwrap_or("unknown")
            )),
        }
        signals.push(Signal::abstain(
            "securityheader",
            EvidenceClass::Weak,
            match audit.status {
                Some(status) => format!(
                    "HTTP {status} on port {}: header score {} grade {}",
                    audit.port, audit.header_audit.score, audit.header_audit.grade
                ),
                None => format!(
                    "no HTTP response on port {} ({})",
                    audit.port,
                    audit.error.as_deref().unwrap_or("unknown")
                ),
            },
        ));
        Some(audit)
    } else {
        None
    };

    // SPF/DMARC (opt-in; hostnames only, one explicit resolver).
    let email_auth = if options.do_email_auth && host.parse::<std::net::IpAddr>().is_err() {
        let resolver = options.resolvers.first().map(String::as_str).unwrap_or("1.1.1.1");
        let auth = audit_email_auth(&host, resolver, options.timeout);
        summaries.push(format!(
            "emailauth: spf={} all={:?} dmarc={} policy={:?} answered={}",
            auth.spf_record.is_some(), auth.spf_all,
            auth.dmarc_record.is_some(), auth.dmarc_policy, auth.queries_answered));
        Some(auth)
    } else {
        None
    };

    let confidence = compute(&signals);
    if let Some(op) = op {
        let section_error = dns.is_none() && options.do_dns
            && host.parse::<std::net::IpAddr>().is_err()
            || ports.is_none() && !options.ports.is_empty()
            || tls.as_ref().map(|t| t.error.is_some() || t.hostname_matches == Some(false)).unwrap_or(false)
            || http.as_ref().map(|h| h.error.is_some()).unwrap_or(false);
        let outcome = if section_error { Outcome::Observed } else { Outcome::Ok };
        let open_ports = ports.as_ref().map(|r| r.open_ports.len()).unwrap_or(0);
        let http_status = http.as_ref().and_then(|h| h.status).unwrap_or(0);
        // Wave 21 monitor representation: which ports were
        // requested vs actually section-probed (or skipped because
        // outside --ports / closed), exact latency, and the
        // confidence verdict — the bug file alone must show that
        // default 80/443 were not touched.
        let ports_requested = options.ports.len();
        let tls_probed_port = tls.as_ref().map(|t| t.port as i64).unwrap_or(-1);
        let http_probed_port = http.as_ref().map(|h| h.port as i64).unwrap_or(-1);
        let latency_us = audit_started.elapsed().as_micros() as i64;
        let verdict = confidence.verdict.label().to_string();
        op.finish_with(outcome, |ev| {
            ev.detail_bool("dns_done", dns.is_some())
                .detail_bool("ports_done", ports.is_some())
                .detail_int("ports_requested", ports_requested as i64)
                .detail_int("open_ports", open_ports as i64)
                .detail_bool("tls_done", tls.is_some())
                .detail_int("tls_probed_port", tls_probed_port)
                .detail_bool("http_done", http.is_some())
                .detail_int("http_probed_port", http_probed_port)
                .detail_int("http_status", http_status as i64)
                .detail_int("latency_us", latency_us)
                .detail_text("confidence_verdict", &verdict)
        });
    }
    HostAudit {
        host,
        resolved,
        dns,
        ports,
        tls,
        http,
        email_auth,
        confidence,
        summaries,
        started_at,
        finished_at: unix_to_iso8601(now_unix()),
        unproven: UNPROVEN.iter().map(|s| s.to_string()).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::{encode_json, RedactionLevel};
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn audit_localhost_http_only() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let http_port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            // Port-scan banner probe (HEAD) + audit GET.
            for _ in 0..2 {
                let Ok((mut s, _)) = listener.accept() else { return };
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf);
                let _ = s.write_all(
                    b"HTTP/1.1 200 OK\r\nServer: fixture\r\nX-Content-Type-Options: nosniff\r\nContent-Length: 2\r\n\r\nok",
                );
            }
        });
        let closed_tls = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let audit = audit_host(
            "127.0.0.1",
            &AuditOptions {
                ports: vec![http_port],
                do_dns: false,
                tls_port: closed_tls,
                http_port,
                timeout: Duration::from_secs(2),
                ..Default::default()
            },
        );
        assert_eq!(audit.resolved, vec!["127.0.0.1"]);
        assert_eq!(audit.ports.as_ref().unwrap().open_ports, vec![http_port]);
        assert_eq!(audit.http.as_ref().unwrap().status, Some(200));
        // Wave 21: tls_port is outside --ports, so TLS is skipped
        // entirely — the closed default is never probed.
        assert!(audit.tls.is_none(), "{:?}", audit.summaries);
        assert!(audit.summaries.iter().any(|s| s.contains("tls: skipped")), "{:?}", audit.summaries);
        // No decisive signal locally: SAN abstained, HTTP abstains.
        assert_eq!(audit.confidence.verdict, crate::confidence::Verdict::WeakSignalOnly);
        assert!(!audit.unproven.is_empty());

        let export = audit.to_export("scan-test", "desktop-audit", "ports=local");
        let json = encode_json(&export, RedactionLevel::Standard).unwrap();
        assert!(json.contains("\"ports\""), "{json}");
        assert!(json.contains("x.x.x.x"), "private IP must be masked: {json}");
    }

    #[test]
    fn monitor_links_audit_subcheck_particles() {
        use crate::monitor::test_support::{find, read_events, temp_monitor};
        let (monitor, path) = temp_monitor("audit");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let http_port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for _ in 0..2 {
                let Ok((mut s, _)) = listener.accept() else { return };
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf);
                let _ = s.write_all(
                    b"HTTP/1.1 200 OK\r\nServer: fixture\r\nContent-Length: 2\r\n\r\nok",
                );
            }
        });
        let closed_tls = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let audit = audit_host_with_monitor(
            "127.0.0.1",
            &AuditOptions {
                ports: vec![http_port],
                do_dns: false,
                tls_port: closed_tls,
                http_port,
                timeout: Duration::from_secs(2),
                ..Default::default()
            },
            &monitor,
        );
        assert_eq!(audit.http.as_ref().unwrap().status, Some(200));
        let events = read_events(&path);
        let start = events.iter()
            .find(|e| e["operation"] == "host_audit" && e["phase"] == "start").unwrap();
        let finish = events.iter()
            .find(|e| e["operation"] == "host_audit" && e["phase"] == "finish").unwrap();
        assert_eq!(start["correlation_id"], finish["correlation_id"]);
        // Wave 21 monitor representation: TLS outside --ports is
        // skipped (no refused tls_inspect particle), and the finish
        // event names requested vs probed ports + exact latency.
        assert_eq!(finish["outcome"], "ok", "{events:?}");
        assert!(events.iter().all(|e| e["operation"] != "tls_inspect"), "{events:?}");
        assert_eq!(finish["details"]["ports_requested"], 1);
        assert_eq!(finish["details"]["tls_probed_port"], -1);
        assert_eq!(finish["details"]["http_probed_port"], http_port);
        assert!(finish["details"]["latency_us"].as_i64().unwrap() > 0);
        assert_eq!(finish["details"]["confidence_verdict"], "WEAK_SIGNAL_ONLY");
        let _ = find(&events, "host_audit");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn wave21_audit_honors_ports_and_rejects_invalid_ip() {
        // Only a custom plain-HTTP port is listed; defaults for
        // http_port/tls_port (80/443) stay in the options exactly
        // as the CLI passes them. The audit must HTTP-probe the
        // custom port and never touch 80/443.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for _ in 0..4 {
                let Ok((mut s, _)) = listener.accept() else { return };
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf);
                let _ = s.write_all(
                    b"HTTP/1.1 200 OK\r\nServer: devserver/3.1\r\nContent-Length: 2\r\n\r\nok",
                );
            }
        });
        let audit = audit_host(
            "127.0.0.1",
            &AuditOptions {
                ports: vec![port],
                do_dns: false,
                timeout: Duration::from_secs(2),
                ..Default::default() // http_port=80, tls_port=443
            },
        );
        assert_eq!(audit.http.as_ref().map(|h| h.port), Some(port), "{:?}", audit.summaries);
        assert_eq!(audit.http.as_ref().unwrap().status, Some(200));
        assert!(audit.tls.is_none(), "{:?}", audit.summaries);
        assert!(audit.summaries.iter().any(|s| s.contains("not probed")), "{:?}", audit.summaries);
        // Fingerprint found the plain-HTTP product on the custom port.
        let fp = audit.ports.as_ref().unwrap().ports[0].fingerprint.as_ref().unwrap();
        assert_eq!(fp.service, crate::checks::ServiceKind::Http, "{fp:?}");
        assert_eq!(fp.product.as_deref(), Some("devserver"), "{fp:?}");
        // No false TLS/header findings from unprobed defaults.
        let findings = crate::catalog::findings_from_audit(&audit);
        assert!(findings.iter().all(|f| !f.check_id.starts_with("tls.")), "{findings:?}");

        // Listed port closed: sections skipped, zero findings.
        let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let audit = audit_host(
            "127.0.0.1",
            &AuditOptions {
                ports: vec![closed],
                do_dns: false,
                timeout: Duration::from_millis(500),
                ..Default::default()
            },
        );
        assert!(audit.http.is_none() && audit.tls.is_none(), "{:?}", audit.summaries);
        assert!(crate::catalog::findings_from_audit(&audit).is_empty(),
            "closed listed port produced findings");
        assert!(audit.confidence.explanation.contains("Abstained")
            || audit.confidence.explanation.contains("No check cast a vote"),
            "{}", audit.confidence.explanation);

        // Invalid IP: validation error, nothing probed.
        let audit = audit_host("256.256.256.256", &AuditOptions::default());
        assert!(audit.ports.is_none() && audit.http.is_none() && audit.tls.is_none());
        assert!(audit.summaries[0].contains("invalid IP literal"), "{:?}", audit.summaries);
        assert!(audit.confidence.explanation.contains("invalid IP literal"),
            "{}", audit.confidence.explanation);
    }
}
