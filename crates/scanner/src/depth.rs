//! Depth layer: safe target policy, audit coverage accounting and
//! complete English reporting over the catalog findings.
//!
//! Safe defaults: [`TargetPolicy::LoopbackOnly`] is the default policy —
//! a guarded audit refuses anything that is not literally loopback
//! (127.0.0.0/8, ::1, `localhost`) *before* any network traffic, so
//! proofs and fixtures can never touch a real host by accident. Scanning
//! a named public/own host requires explicitly choosing
//! [`TargetPolicy::NamedHost`]. Hostnames other than `localhost` are
//! refused under LoopbackOnly even if they might resolve locally: DNS
//! answers are not trusted to prove locality (rebinding).
//!
//! Coverage is honest and per-check, not per-category: a catalog check
//! counts as covered only when the audit section that can emit it
//! actually ran with usable input (headers/cookies need a parseable HTTP
//! response; certificate checks need a parsed certificate; SPF/DMARC
//! need answered TXT queries; the DoH/DoT transport check is not part of
//! a host audit and is never claimed). The full report names every
//! check that was NOT covered instead of implying completeness.

use serde::Serialize;
use std::net::IpAddr;

use crate::audit::{audit_host, AuditOptions, HostAudit};
use crate::catalog::{
    confidence_band, confidence_median, confidence_stats, counts_by_category,
    counts_by_severity, findings_from_audit, findings_from_watch, fix_first, risk_score,
    Category, Finding, CATALOG,
};
use crate::checks::Severity;
use crate::watch::WatchAlert;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum TargetPolicy {
    /// Default: literal loopback targets only (fixtures/proofs).
    LoopbackOnly,
    /// Loopback + RFC1918/ULA private addresses (own LAN).
    PrivateNetwork,
    /// Any single explicitly named host (the classic audit behaviour).
    NamedHost,
}

impl Default for TargetPolicy {
    fn default() -> Self {
        TargetPolicy::LoopbackOnly
    }
}

fn is_loopback_host(host: &str) -> bool {
    let h = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if h == "localhost" {
        return true;
    }
    match h.parse::<IpAddr>() {
        Ok(IpAddr::V4(v4)) => v4.is_loopback(),
        Ok(IpAddr::V6(v6)) => v6.is_loopback(),
        Err(_) => false,
    }
}

fn is_private_host(host: &str) -> bool {
    match host.trim().parse::<IpAddr>() {
        Ok(IpAddr::V4(v4)) => v4.is_private() || v4.is_loopback() || v4.is_link_local(),
        Ok(IpAddr::V6(v6)) => v6.is_unique_local() || v6.is_loopback(),
        Err(_) => false,
    }
}

/// Validate a target against the policy. No DNS is performed: under the
/// restrictive policies only literals (and `localhost`) can pass.
pub fn validate_target(host: &str, policy: TargetPolicy) -> Result<(), String> {
    let host = host.trim();
    if host.is_empty() {
        return Err("target host is empty".into());
    }
    // Wave 21: 256.256.256.256 is an invalid IP literal under every
    // policy — never a hostname for DNS to fail on (or, on some
    // resolvers, numeric shorthand for a different address).
    if crate::is_invalid_ip_literal(host) {
        return Err(format!(
            "invalid IP literal {host:?}: dotted numeric address is not a valid IPv4 address (each part must be 0..=255); not treated as a hostname"
        ));
    }
    match policy {
        TargetPolicy::LoopbackOnly if !is_loopback_host(host) => Err(format!(
            "policy loopback-only refuses non-loopback target {host:?}; \
             choose NamedHost explicitly to audit a named host"
        )),
        TargetPolicy::PrivateNetwork if !is_loopback_host(host) && !is_private_host(host) => {
            Err(format!(
                "policy private-network refuses public target {host:?}; \
                 choose NamedHost explicitly to audit a named host"
            ))
        }
        _ => Ok(()),
    }
}

/// Audit under an explicit target policy (default loopback-only).
/// Refusal happens before any network traffic.
pub fn audit_host_guarded(
    host: &str,
    options: &AuditOptions,
    policy: TargetPolicy,
) -> Result<HostAudit, String> {
    validate_target(host, policy)?;
    Ok(audit_host(host, options))
}

/// Which catalog checks an audit actually exercised (per-check
/// accounting; `checked`/`not_checked` are the category roll-up).
#[derive(Debug, Clone, Serialize)]
pub struct Coverage {
    pub checked: Vec<String>,
    pub not_checked: Vec<String>,
    /// Catalog checks actually exercised / whole catalog.
    pub catalog_checks_covered: usize,
    pub catalog_checks_total: usize,
    pub checked_check_ids: Vec<String>,
    pub not_checked_check_ids: Vec<String>,
    /// Covered share of the catalog, 0..=100 (one decimal in reports).
    pub coverage_percent: f64,
    /// Per-category (covered, catalog total), keyed by category label.
    pub by_category: std::collections::BTreeMap<String, (usize, usize)>,
}

fn ids_in_category(cat: Category) -> Vec<&'static str> {
    CATALOG.iter().filter(|c| c.category == cat).map(|c| c.id).collect()
}

/// Coverage of a host audit alone (no watch cycle folded in).
pub fn coverage(audit: &HostAudit) -> Coverage {
    coverage_with_watch(audit, false)
}

/// Coverage including a watch cycle when `watch_ran` (uptime/cert watch
/// actually executed; an empty alert list alone does not prove that).
pub fn coverage_with_watch(audit: &HostAudit, watch_ran: bool) -> Coverage {
    let mut covered: Vec<&'static str> = Vec::new();
    let mut add = |ids: &[&'static str]| {
        for id in ids {
            if !covered.contains(id) {
                covered.push(id);
            }
        }
    };
    if audit.dns.is_some() {
        // Consistency checks only: dns.transport-unreachable comes from
        // the separate DoH/DoT transport probe, not a host audit.
        add(&["dns.divergent", "dns.single-resolver", "dns.no-answer",
              "dns.private-address", "dns.partial-resolver-failure",
              "dns.reserved-address"]);
    }
    if let Some(auth) = &audit.email_auth {
        if auth.queries_answered {
            add(&["dns.spf-missing", "dns.spf-weak", "dns.dmarc-missing", "dns.dmarc-none",
                  "dns.spf-lookup-limit", "dns.dmarc-multiple", "dns.dmarc-partial",
                  "dns.dmarc-no-reporting"]);
        } else {
            add(&["dns.email-auth-unproven"]);
        }
    }
    if let Some(tls) = &audit.tls {
        if tls.certificate.is_some() {
            add(&["tls.expired", "tls.not-yet-valid", "tls.expiring-soon",
                  "tls.san-mismatch", "tls.self-signed", "tls.weak-signature",
                  "tls.long-validity", "tls.wildcard", "tls.ca-leaf",
                  "tls.chain-unverified", "tls.no-san", "tls.weak-key",
                  "tls.eku-not-serverauth"]);
            // Chain-structure checks are only exercised when a chain
            // report was actually produced (wave-11 precision: a
            // hand-built certificate alone no longer claims them).
            if tls.chain_report.is_some() {
                add(&["tls.chain-broken", "tls.chain-incomplete",
                      "tls.intermediate-not-ca", "tls.chain-cert-expired"]);
            }
        } else if tls.reachable && tls.protocol_version.is_some() {
            // Only a TLS answer without a certificate exercises
            // this check; a refused probe covers nothing (wave 21).
            add(&["tls.no-certificate"]);
            if tls.chain_report.is_some() {
                add(&["tls.chain-broken", "tls.chain-incomplete",
                      "tls.intermediate-not-ca", "tls.chain-cert-expired"]);
            }
        }
        if tls.protocol_version.is_some() {
            add(&["tls.old-protocol"]);
        }
        if tls.cipher_suite.is_some() {
            add(&["tls.weak-cipher", "tls.no-forward-secrecy"]);
        }
        if tls.tls13_supported.is_some() {
            add(&["tls.no-tls13"]);
        }
    }
    if audit.ports.as_ref().map(|r| !r.ports.is_empty()).unwrap_or(false) {
        add(&ids_in_category(Category::Ports));
    }
    // Headers/cookies only count when a real HTTP response was parsed;
    // a failed fetch must not claim header coverage.
    if audit.http.as_ref().map(|h| h.status.is_some()).unwrap_or(false) {
        add(&ids_in_category(Category::Headers));
        add(&ids_in_category(Category::Cookies));
    }
    if watch_ran {
        add(&ids_in_category(Category::Watch));
    }
    // Stable catalog order for both lists.
    let checked_check_ids: Vec<String> = CATALOG.iter()
        .filter(|c| covered.contains(&c.id)).map(|c| c.id.to_string()).collect();
    let not_checked_check_ids: Vec<String> = CATALOG.iter()
        .filter(|c| !covered.contains(&c.id)).map(|c| c.id.to_string()).collect();
    let checked_cats: Vec<Category> = Category::ALL.iter().copied()
        .filter(|cat| CATALOG.iter().any(|c| c.category == *cat && covered.contains(&c.id)))
        .collect();
    let by_category = Category::ALL.iter().map(|cat| {
        let total = CATALOG.iter().filter(|c| c.category == *cat).count();
        let covered_n = CATALOG.iter()
            .filter(|c| c.category == *cat && covered.contains(&c.id)).count();
        (cat.label_en().to_string(), (covered_n, total))
    }).collect();
    Coverage {
        checked: checked_cats.iter().map(|c| c.label_en().to_string()).collect(),
        not_checked: Category::ALL.iter()
            .filter(|c| !checked_cats.contains(c))
            .map(|c| c.label_en().to_string()).collect(),
        coverage_percent: if CATALOG.is_empty() {
            0.0
        } else {
            checked_check_ids.len() as f64 * 100.0 / CATALOG.len() as f64
        },
        by_category,
        catalog_checks_covered: checked_check_ids.len(),
        catalog_checks_total: CATALOG.len(),
        checked_check_ids,
        not_checked_check_ids,
    }
}

/// Complete English report: risk, per-check coverage, per-category
/// counts, confidence accounting, every actionable finding with
/// evidence and remediation, and the honest unproven list.
/// `extra_alerts` folds watch alerts into the same finding list; watch
/// coverage is claimed only when alerts were actually folded in (use
/// [`full_report_with_watch`] when a clean watch cycle ran).
pub fn full_report(audit: &HostAudit, extra_alerts: &[WatchAlert]) -> String {
    full_report_with_watch(audit, extra_alerts, !extra_alerts.is_empty())
}

pub fn full_report_with_watch(
    audit: &HostAudit,
    extra_alerts: &[WatchAlert],
    watch_ran: bool,
) -> String {
    let mut findings = findings_from_audit(audit);
    if !extra_alerts.is_empty() {
        let exposure = crate::catalog::Exposure::of_host(&audit.host);
        findings.extend(findings_from_watch(extra_alerts, exposure));
        findings = crate::catalog::finalize(findings);
    }
    full_report_from_findings(&audit.host, &findings, Some(&coverage_with_watch(audit, watch_ran)))
}

pub fn full_report_from_findings(
    host: &str,
    findings: &[Finding],
    coverage: Option<&Coverage>,
) -> String {
    let sev = counts_by_severity(findings);
    let cats = counts_by_category(findings);
    let (mean, min, low) = confidence_stats(findings);
    let mut out = String::new();
    out.push_str(&format!(
        "Full scan report for {host}\nRisk: {}/100 — {} findings (high {}, medium {}, low {}, info {})\n",
        risk_score(findings), findings.len(), sev["high"], sev["medium"], sev["low"], sev["info"]));
    out.push_str(&format!(
        "Confidence: {} (mean {:.2}, median {:.2}, min {:.2}), {} low-confidence (downgraded) finding(s)\n",
        confidence_band(mean), mean, confidence_median(findings), min, low));
    if let Some(cov) = coverage {
        out.push_str(&format!(
            "Coverage: {} of {} catalog checks ({:.1}%); checked categories: {}; not checked: {}\n",
            cov.catalog_checks_covered, cov.catalog_checks_total, cov.coverage_percent,
            if cov.checked.is_empty() { "-".into() } else { cov.checked.join(", ") },
            if cov.not_checked.is_empty() { "-".into() } else { cov.not_checked.join(", ") }));
        let per_cat: Vec<String> = Category::ALL.iter().map(|cat| {
            let (covered_n, total) = cov.by_category[cat.label_en()];
            format!("{} {}/{}", cat.label_en(), covered_n, total)
        }).collect();
        out.push_str(&format!("Coverage by category: {}\n", per_cat.join(", ")));
        // Positive accounting: covered checks that produced no finding
        // are evidence of absence, distinct from checks never run.
        let finding_ids: std::collections::BTreeSet<&str> =
            findings.iter().map(|f| f.check_id.as_str()).collect();
        let clean = cov.checked_check_ids.iter()
            .filter(|id| !finding_ids.contains(id.as_str())).count();
        out.push_str(&format!(
            "Covered checks with no finding: {clean} of {}\n", cov.catalog_checks_covered));
        if !cov.not_checked_check_ids.is_empty() {
            out.push_str(&format!(
                "Checks not covered: {}\n", cov.not_checked_check_ids.join(", ")));
        }
    }
    let fixes = fix_first(findings, 5);
    if !fixes.is_empty() {
        out.push_str("Fix first:\n");
        for fix in &fixes {
            out.push_str(&format!("- {fix}\n"));
        }
    }
    out.push_str("Categories:");
    for cat in Category::ALL {
        out.push_str(&format!(" {}={}", cat.label_en(), cats[cat.label_en()]));
    }
    out.push('\n');
    let actionable: Vec<&Finding> =
        findings.iter().filter(|f| f.severity.rank() >= Severity::Low.rank()).collect();
    if actionable.is_empty() {
        out.push_str("No actionable findings.\n");
    } else {
        out.push_str("Findings:\n");
        for f in actionable {
            out.push_str(&format!(
                "- [{}|conf {:.2}] {} — evidence: {} — fix: {}\n",
                f.severity.label_en(), f.confidence, f.title_en, f.evidence, f.remediation_en));
        }
    }
    out.push_str("Unproven: TLS chain of trust (signatures/roots), live HTTPS headers, cellular/zero-rating (Android-only), DoH answer content.\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::Duration;

    #[test]
    fn policy_defaults_loopback_only() {
        assert_eq!(TargetPolicy::default(), TargetPolicy::LoopbackOnly);
        for ok in ["127.0.0.1", "127.5.0.9", "::1", "localhost", "LOCALHOST."] {
            assert!(validate_target(ok, TargetPolicy::LoopbackOnly).is_ok(), "{ok}");
        }
        for bad in ["example.com", "8.8.8.8", "192.168.1.1", "10.0.0.5", "", "evil-localhost.com"] {
            assert!(validate_target(bad, TargetPolicy::LoopbackOnly).is_err(), "{bad}");
        }
        assert!(validate_target("192.168.1.1", TargetPolicy::PrivateNetwork).is_ok());
        assert!(validate_target("8.8.8.8", TargetPolicy::PrivateNetwork).is_err());
        assert!(validate_target("example.com", TargetPolicy::PrivateNetwork).is_err());
        assert!(validate_target("example.com", TargetPolicy::NamedHost).is_ok());
        // Wave 21: invalid IP literal refused under every policy.
        for policy in [TargetPolicy::LoopbackOnly, TargetPolicy::PrivateNetwork, TargetPolicy::NamedHost] {
            let err = validate_target("256.256.256.256", policy).unwrap_err();
            assert!(err.contains("invalid IP literal"), "{err}");
        }
        // Guarded audit refuses before any network traffic.
        let err = audit_host_guarded("example.com", &AuditOptions::default(), TargetPolicy::default())
            .unwrap_err();
        assert!(err.contains("loopback-only"), "{err}");
    }

    #[test]
    fn localhost_mock_full_report_and_coverage() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for _ in 0..3 {
                let Ok((mut s, _)) = listener.accept() else { return };
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf);
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nServer: fixture/9.9\r\n\
                    Access-Control-Allow-Origin: *\r\nAccess-Control-Allow-Credentials: true\r\n\
                    Content-Security-Policy-Report-Only: default-src 'self'\r\n\
                    Set-Cookie: session_id=abc; Max-Age=99999999; Path=/app\r\n\r\nok");
            }
        });
        let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let audit = audit_host_guarded("127.0.0.1", &AuditOptions {
            ports: vec![port], do_dns: false, tls_port: closed, http_port: port,
            timeout: Duration::from_secs(2), ..Default::default()
        }, TargetPolicy::default()).unwrap();
        let findings = findings_from_audit(&audit);
        let ids: Vec<&str> = findings.iter().map(|f| f.check_id.as_str()).collect();
        // CORS extra checks now wired through the live audit (wave 9 fix).
        for want in ["headers.cors-wildcard-credentials", "headers.csp-report-only",
                     "cookies.long-lived", "headers.server-disclosure"] {
            assert!(ids.contains(&want), "missing {want} in {ids:?}");
        }
        let cov = coverage(&audit);
        assert!(cov.checked.contains(&"headers".to_string()), "{cov:?}");
        assert!(cov.not_checked.contains(&"dns".to_string()), "{cov:?}");
        assert!(cov.catalog_checks_covered < cov.catalog_checks_total);
        // Per-check accounting: DNS was off, so no dns.* check is claimed,
        // and the DoH/DoT transport check is never claimed by a host audit.
        assert!(!cov.checked_check_ids.iter().any(|id| id.starts_with("dns.")), "{cov:?}");
        assert!(cov.not_checked_check_ids.contains(&"dns.transport-unreachable".to_string()));
        assert!(cov.not_checked_check_ids.contains(&"watch.uptime-down".to_string()));
        // Every emitted finding id is inside the claimed coverage.
        for id in &ids {
            assert!(cov.checked_check_ids.contains(&id.to_string()),
                "finding {id} outside coverage {cov:?}");
        }
        assert_eq!(cov.checked_check_ids.len() + cov.not_checked_check_ids.len(),
                   cov.catalog_checks_total);
        let en = full_report(&audit, &[]);
        for needle in ["Full scan report", "Coverage:", "Confidence:", "Unproven:",
                       "Checks not covered:"] {
            assert!(en.contains(needle), "en missing {needle}:\n{en}");
        }
        // English-only product surface.
        assert!(!en.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c)), "{en}");
        // Cookie value never leaks into the report.
        assert!(!en.contains("session_id=abc"));
    }

    #[test]
    fn wave11_coverage_precision_and_report_accounting() {
        // Hand-built audit: certificate present but no chain report, so
        // chain-structure checks must NOT be claimed as covered.
        let cert = crate::tls::CertificateInfo {
            subject_cn: Some("example.test".into()), subject_org: None,
            issuer_cn: Some("CA".into()), issuer_org: None, serial_hex: "01".into(),
            not_before_unix: 0, not_before_iso: String::new(),
            not_after_unix: 300 * 86_400, not_after_iso: String::new(),
            san_dns: vec!["example.test".into()], san_ips: vec![],
            is_ca: Some(false), self_signed: false,
            signature_algorithm_oid: "1.2.840.113549.1.1.11".into(),
            public_key_algorithm_oid: "1.2.840.113549.1.1.1".into(),
            subject_name_hex: String::new(), issuer_name_hex: String::new(),
            path_len_constraint: None, key_usage_cert_sign: None, key_usage_digital_signature: None,
            key_usage_key_encipherment: None,
            key_bits: Some(2048), key_curve_oid: None,
            ext_key_usage_oids: vec!["1.3.6.1.5.5.7.3.1".into()],
        };
        let audit = HostAudit {
            host: "example.test".into(), resolved: vec![], dns: None, ports: None,
            tls: Some(crate::tls::TlsInspection {
                host: "example.test".into(), port: 443, sni: None, reachable: true,
                protocol_version: Some("TLS 1.2".into()), tls13_supported: Some(true),
                cipher_suite: None, alpn: None, certificate: Some(cert),
                chain: vec![], chain_report: None, chain_len: 1,
                validity: Some(crate::tls::CertValidity::Valid),
                days_remaining: Some(200), hostname_matches: Some(true),
                chain_trust_verified: false, findings: vec![], error: None,
                method: "test",
            }),
            http: None, email_auth: None,
            confidence: crate::confidence::compute(&[]),
            summaries: vec![], started_at: String::new(), finished_at: String::new(),
            unproven: vec![],
        };
        let cov = coverage(&audit);
        assert!(cov.checked_check_ids.contains(&"tls.weak-key".to_string()));
        assert!(cov.checked_check_ids.contains(&"tls.old-protocol".to_string()));
        // No cipher observed -> cipher checks unclaimed; no chain
        // report -> chain checks unclaimed.
        for unclaimed in ["tls.weak-cipher", "tls.no-forward-secrecy",
                          "tls.chain-broken", "tls.chain-cert-expired",
                          "dns.reserved-address", "ports.database-open"] {
            assert!(cov.not_checked_check_ids.contains(&unclaimed.to_string()),
                "{unclaimed} wrongly claimed: {cov:?}");
        }
        assert_eq!(cov.catalog_checks_total, 99);
        assert!(cov.coverage_percent > 0.0 && cov.coverage_percent < 100.0);
        let (tls_covered, tls_total) = cov.by_category["tls"];
        assert_eq!(tls_total, 23);
        assert_eq!(tls_covered, cov.checked_check_ids.iter()
            .filter(|id| id.starts_with("tls.")).count());
        let report = full_report(&audit, &[]);
        for needle in ["Coverage:", "Coverage by category:",
                       "Covered checks with no finding:", "Checks not covered:",
                       "Confidence:", "Unproven:"] {
            assert!(report.contains(needle), "report missing {needle}:\n{report}");
        }
        assert!(!report.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c)), "English-only report:\n{report}");
    }

}
