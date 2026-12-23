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
    let tls = if options.do_tls {
        let inspection = inspect_tls_at_monitored(
            &host, options.tls_port, options.timeout, now_unix(), monitor, parent,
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
    let http = if options.do_http {
        let audit = audit_http_monitored(&host, options.http_port, options.timeout, monitor, parent);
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
            format!("header score {}", audit.header_audit.score),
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
        op.finish_with(outcome, |ev| {
            ev.detail_bool("dns_done", dns.is_some())
                .detail_bool("ports_done", ports.is_some())
                .detail_int("open_ports", open_ports as i64)
                .detail_bool("tls_done", tls.is_some())
                .detail_bool("http_done", http.is_some())
                .detail_int("http_status", http_status as i64)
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
        assert!(audit.tls.as_ref().unwrap().certificate.is_none());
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
        // TLS section failed (closed port) but the audit completed.
        assert_eq!(finish["outcome"], "observed");
        let tls = find(&events, "tls_inspect");
        assert_eq!(tls["cause"]["code"], "SCANNER_CONNECTION_REFUSED");
        assert_eq!(tls["parent_correlation_id"], start["correlation_id"]);
        let _ = std::fs::remove_file(&path);
    }
}
