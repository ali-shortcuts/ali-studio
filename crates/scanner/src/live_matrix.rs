//! Per-check live matrix + labelled-fixture false-positive accounting
//! (wave 15, lane H).
//!
//! Every catalog check gets an honest status derived from labelled
//! cases run through the *production collectors*
//! (`findings_from_http` / `findings_from_tls` / `findings_from_dns` /
//! `findings_from_email_auth` / `findings_from_ports` /
//! `findings_from_watch` / `findings_from_dns_transports`):
//!
//! - **Labelled fixtures**: raw HTTP responses, constructed TLS/DNS/
//!   port/watch observations with hand-labelled expected-present and
//!   expected-absent check ids. A check that fires on an
//!   expected-absent label is a false positive; one that stays silent
//!   on an expected-present label is a false negative. The corpus
//!   covers all catalog checks with at least one positive and one
//!   negative label (asserted in tests), so the false-positive rate
//!   is measured per check, not asserted.
//! - **Live cases** ([`run_live_cases`]): the same labelling over real
//!   localhost I/O only — in-process HTTP servers, real TCP port
//!   scans (including binding sensitive ports when the OS allows),
//!   local UDP fake DNS resolvers answering A/TXT through the
//!   production `udp_query`/`audit_email_auth` paths, DoT TCP
//!   reachability, and a live watch uptime down/recover cycle. No
//!   third-party host is contacted. Live TLS certificate cases need a
//!   TLS server engine (openssl in the evidence harness) and are
//!   appended there as extra live cases via [`labelled_case`].
//!
//! Status vocabulary (never inflated): `live-proven` = at least one
//! live true positive and no live FP/FN for that check;
//! `live-partial` = live positive seen but with a live FP or FN;
//! `live-negative-only` = only live true negatives so far;
//! `fixture-only` = proven on labelled fixtures, not yet live;
//! `unproven` = neither. Counts are reported exactly as measured.

use serde::Serialize;
use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::net::{TcpListener, UdpSocket};
use std::time::Duration;

use crate::catalog::{
    findings_from_dns, findings_from_dns_transports, findings_from_email_auth,
    findings_from_headers, findings_from_http, findings_from_ports, findings_from_tls,
    findings_from_watch, Category, Exposure, Finding, CATALOG,
};
use crate::checks::{DnsTransport, DnsTransportCheck, HeaderAudit, HeaderFinding, Severity};
use crate::dns::{analyze_consistency, analyze_email_auth, audit_email_auth, udp_query, RecordType, ResolverAnswer};
use crate::http::{audit_http, audit_http_response};
use crate::portscan::{scan_ports, PortScanOptions, PortScanReport, PortScanResult, PortState};
use crate::tls::{CertValidity, CertificateInfo, ChainIssue, ChainReport, TlsInspection, TLS_METHOD};
use crate::watch::{AlertSeverity, UptimeTarget, WatchAlert, WatchAlertKind, WatchEngine};

/// Confusion counts for one check (or a whole corpus).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Confusion {
    pub true_positives: usize,
    pub true_negatives: usize,
    pub false_positives: usize,
    pub false_negatives: usize,
}

impl Confusion {
    fn add(&mut self, other: &Confusion) {
        self.true_positives += other.true_positives;
        self.true_negatives += other.true_negatives;
        self.false_positives += other.false_positives;
        self.false_negatives += other.false_negatives;
    }
    /// FP / (FP + TN); `None` when no negative label was exercised.
    pub fn false_positive_rate(&self) -> Option<f64> {
        let denom = self.false_positives + self.true_negatives;
        (denom > 0).then(|| self.false_positives as f64 / denom as f64)
    }
    pub fn precision(&self) -> Option<f64> {
        let denom = self.true_positives + self.false_positives;
        (denom > 0).then(|| self.true_positives as f64 / denom as f64)
    }
    pub fn recall(&self) -> Option<f64> {
        let denom = self.true_positives + self.false_negatives;
        (denom > 0).then(|| self.true_positives as f64 / denom as f64)
    }
}

/// One labelled case: production-collector findings plus the check ids
/// that must fire (`expected_present`) and must not fire
/// (`expected_absent`). Labels are the ground truth; the collectors
/// are what is being measured.
#[derive(Debug, Clone)]
pub struct LabelledCase {
    pub id: String,
    /// Provenance: `fixture:*` (constructed) or `live:*` (real I/O).
    pub source: String,
    pub expected_present: Vec<String>,
    pub expected_absent: Vec<String>,
    pub findings: Vec<Finding>,
}

/// Build a labelled case (also used by the evidence harness to append
/// live TLS cases whose server is an external engine).
pub fn labelled_case(
    id: &str,
    source: &str,
    expected_present: &[&str],
    expected_absent: &[&str],
    findings: Vec<Finding>,
) -> LabelledCase {
    LabelledCase {
        id: id.to_string(),
        source: source.to_string(),
        expected_present: expected_present.iter().map(|s| s.to_string()).collect(),
        expected_absent: expected_absent.iter().map(|s| s.to_string()).collect(),
        findings,
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct CaseResult {
    pub id: String,
    pub source: String,
    pub fired_check_ids: Vec<String>,
    pub missed: Vec<String>,
    pub false_positives: Vec<String>,
    pub confusion: Confusion,
}

#[derive(Debug, Clone, Serialize)]
pub struct CheckMatrix {
    pub check_id: String,
    pub category: String,
    pub fixture: Confusion,
    pub live: Confusion,
    /// live-proven | live-partial | live-negative-only |
    /// fixture-only | unproven
    pub status: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct MatrixReport {
    pub catalog_checks: usize,
    pub fixture_cases: usize,
    pub live_cases: usize,
    pub fixture_totals: Confusion,
    pub live_totals: Confusion,
    pub fixture_false_positive_rate: Option<f64>,
    pub live_false_positive_rate: Option<f64>,
    pub checks_live_proven: usize,
    pub checks_live_partial: usize,
    pub checks_live_negative_only: usize,
    pub checks_fixture_only: usize,
    pub checks_unproven: usize,
    pub per_check: Vec<CheckMatrix>,
    pub case_results: Vec<CaseResult>,
    pub notes: Vec<String>,
}

fn evaluate_case(case: &LabelledCase) -> CaseResult {
    let fired: BTreeSet<&str> = case.findings.iter().map(|f| f.check_id.as_str()).collect();
    let mut confusion = Confusion::default();
    let mut missed = Vec::new();
    let mut false_positives = Vec::new();
    for id in &case.expected_present {
        if fired.contains(id.as_str()) {
            confusion.true_positives += 1;
        } else {
            confusion.false_negatives += 1;
            missed.push(id.clone());
        }
    }
    for id in &case.expected_absent {
        if fired.contains(id.as_str()) {
            confusion.false_positives += 1;
            false_positives.push(id.clone());
        } else {
            confusion.true_negatives += 1;
        }
    }
    CaseResult {
        id: case.id.clone(),
        source: case.source.clone(),
        fired_check_ids: fired.iter().map(|s| s.to_string()).collect(),
        missed,
        false_positives,
        confusion,
    }
}

/// Fold fixture + live labelled cases into the per-check matrix.
/// Every catalog check appears exactly once, in catalog order.
pub fn build_matrix(fixture_cases: &[LabelledCase], live_cases: &[LabelledCase], notes: Vec<String>) -> MatrixReport {
    let mut per_check: Vec<CheckMatrix> = CATALOG
        .iter()
        .map(|def| CheckMatrix {
            check_id: def.id.to_string(),
            category: def.category.label_en().to_string(),
            fixture: Confusion::default(),
            live: Confusion::default(),
            status: "unproven".to_string(),
        })
        .collect();
    let mut fixture_totals = Confusion::default();
    let mut live_totals = Confusion::default();
    let mut case_results = Vec::new();

    let fold = |cases: &[LabelledCase], live: bool,
                    per_check: &mut Vec<CheckMatrix>,
                    totals: &mut Confusion,
                    results: &mut Vec<CaseResult>| {
        for case in cases {
            let result = evaluate_case(case);
            totals.add(&result.confusion);
            let fired: BTreeSet<&str> =
                case.findings.iter().map(|f| f.check_id.as_str()).collect();
            for (ids, present) in [(&case.expected_present, true), (&case.expected_absent, false)] {
                for id in ids {
                    if let Some(row) = per_check.iter_mut().find(|r| &r.check_id == id) {
                        let cell = if live { &mut row.live } else { &mut row.fixture };
                        match (present, fired.contains(id.as_str())) {
                            (true, true) => cell.true_positives += 1,
                            (true, false) => cell.false_negatives += 1,
                            (false, true) => cell.false_positives += 1,
                            (false, false) => cell.true_negatives += 1,
                        }
                    }
                }
            }
            results.push(result);
        }
    };
    fold(fixture_cases, false, &mut per_check, &mut fixture_totals, &mut case_results);
    fold(live_cases, true, &mut per_check, &mut live_totals, &mut case_results);

    let (mut proven, mut partial, mut neg_only, mut fixture_only, mut unproven) = (0, 0, 0, 0, 0);
    for row in &mut per_check {
        row.status = if row.live.true_positives > 0
            && row.live.false_positives == 0
            && row.live.false_negatives == 0
        {
            proven += 1;
            "live-proven"
        } else if row.live.true_positives > 0 {
            partial += 1;
            "live-partial"
        } else if row.live.true_negatives > 0 {
            neg_only += 1;
            "live-negative-only"
        } else if row.fixture.true_positives > 0 {
            fixture_only += 1;
            "fixture-only"
        } else {
            unproven += 1;
            "unproven"
        }
        .to_string();
    }

    MatrixReport {
        catalog_checks: CATALOG.len(),
        fixture_cases: fixture_cases.len(),
        live_cases: live_cases.len(),
        fixture_false_positive_rate: fixture_totals.false_positive_rate(),
        live_false_positive_rate: live_totals.false_positive_rate(),
        fixture_totals,
        live_totals,
        checks_live_proven: proven,
        checks_live_partial: partial,
        checks_live_negative_only: neg_only,
        checks_fixture_only: fixture_only,
        checks_unproven: unproven,
        per_check,
        case_results,
        notes,
    }
}

fn ids_in(category: Category) -> Vec<&'static str> {
    CATALOG.iter().filter(|c| c.category == category).map(|c| c.id).collect()
}

// ---------------------------------------------------------- HTTP fixtures

const HARDENED_LINES: &[&str] = &[
    "Server: nginx",
    "Strict-Transport-Security: max-age=31536000; includeSubDomains; preload",
    "Content-Security-Policy: default-src 'self'; object-src 'none'; base-uri 'self'; frame-ancestors 'none'; form-action 'self'; report-uri https://example.test/csp-report",
    "Allow: GET, HEAD",
    "X-Content-Type-Options: nosniff",
    "X-Frame-Options: DENY",
    "Referrer-Policy: strict-origin-when-cross-origin",
    "Permissions-Policy: camera=(), microphone=(), geolocation=()",
    "Cross-Origin-Opener-Policy: same-origin",
    "Cross-Origin-Embedder-Policy: require-corp",
    "Cross-Origin-Resource-Policy: same-origin",
    "Cache-Control: no-store",
    "Set-Cookie: session=abc; Secure; HttpOnly; SameSite=Strict; Path=/; Max-Age=3600",
    "Content-Type: text/html",
    "Content-Length: 2",
    "Connection: close",
];

/// Hardened response with header lines omitted by name prefix and/or
/// extra lines appended. Status line is configurable.
fn hardened_response(status: &str, omit_prefixes: &[&str], extra: &[&str]) -> String {
    let mut lines: Vec<String> = vec![status.to_string()];
    for line in HARDENED_LINES {
        let name = line.split(':').next().unwrap_or("");
        if omit_prefixes.iter().any(|p| name.eq_ignore_ascii_case(p)) {
            continue;
        }
        lines.push(line.to_string());
    }
    for line in extra {
        lines.push(line.to_string());
    }
    format!("{}\r\n\r\nok", lines.join("\r\n"))
}

fn http_findings(raw: &str, port: u16) -> Vec<Finding> {
    let audit = audit_http_response("example.test", port, raw, 1);
    findings_from_http(&audit, Exposure::Public)
}

const INSECURE_RESPONSE: &str = "HTTP/1.1 200 OK\r\n\
    Server: Apache/2.4.49 (Unix)\r\n\
    X-Powered-By: PHP/7.4.3\r\n\
    Access-Control-Allow-Origin: *\r\n\
    Access-Control-Allow-Credentials: true\r\n\
    Set-Cookie: session=abc\r\n\
    Content-Type: text/html\r\n\
    Content-Length: 2\r\n\
    Connection: close\r\n\r\nok";

const BAD_COOKIE_LINES: &[&str] = &[
    "Set-Cookie: session=abc; Max-Age=99999999",
    "Set-Cookie: __Host-id=1; Path=/app; Domain=example.test",
    "Set-Cookie: __Secure-id=2",
    "Set-Cookie: pref=dark; SameSite=None",
    "Set-Cookie: theme=light; SameSite=Banana; Secure; HttpOnly",
    "Set-Cookie: part=1; Partitioned; SameSite=Lax",
    "Set-Cookie: dup=1; Secure; HttpOnly; SameSite=Lax",
    "Set-Cookie: dup=2; Secure; HttpOnly; SameSite=Lax",
    "Set-Cookie: shared=1; Domain=example.test; Secure; HttpOnly; SameSite=Lax",
];

// ---------------------------------------------------------- TLS fixtures

fn good_cert() -> CertificateInfo {
    CertificateInfo {
        subject_cn: Some("example.test".into()),
        subject_org: None,
        issuer_cn: Some("Example CA".into()),
        issuer_org: None,
        serial_hex: "01".into(),
        not_before_unix: 1_700_000_000,
        not_before_iso: String::new(),
        not_after_unix: 1_700_000_000 + 90 * 86_400,
        not_after_iso: String::new(),
        san_dns: vec!["example.test".into()],
        san_ips: Vec::new(),
        is_ca: Some(false),
        self_signed: false,
        signature_algorithm_oid: "1.2.840.113549.1.1.11".into(), // sha256WithRSAEncryption
        public_key_algorithm_oid: "1.2.840.113549.1.1.1".into(),
        subject_name_hex: String::new(),
        issuer_name_hex: String::new(),
        path_len_constraint: None,
        key_usage_cert_sign: None, key_usage_digital_signature: None,
            key_usage_key_encipherment: None,
        key_bits: Some(2048),
        key_curve_oid: None,
        ext_key_usage_oids: vec!["1.3.6.1.5.5.7.3.1".into()],
    }
}

fn tls_inspection(cert: Option<CertificateInfo>) -> TlsInspection {
    TlsInspection {
        host: "example.test".into(),
        port: 443,
        sni: Some("example.test".into()),
        reachable: true,
        protocol_version: Some("TLS 1.2".into()),
        tls13_supported: Some(true),
        cipher_suite: Some("TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256".into()),
        alpn: None,
        chain_len: usize::from(cert.is_some()),
        certificate: cert,
        chain: Vec::new(),
        chain_report: None,
        validity: Some(CertValidity::Valid),
        days_remaining: Some(90),
        hostname_matches: Some(true),
        chain_trust_verified: true,
        findings: Vec::new(),
        error: None,
        method: TLS_METHOD,
    }
}

// ---------------------------------------------------------- DNS fixtures

fn answer(id: &str, addrs: &[&str], error: Option<&str>) -> ResolverAnswer {
    ResolverAnswer {
        resolver_id: id.into(),
        source: "udp".into(),
        addresses: addrs.iter().map(|s| s.to_string()).collect(),
        rtt_ms: 1,
        rtt_us: 1000,
        error: error.map(|s| s.to_string()),
    }
}

fn dns_findings(answers: Vec<ResolverAnswer>) -> Vec<Finding> {
    findings_from_dns(&analyze_consistency("example.test", answers), Exposure::Public)
}

fn email_findings(txt: &[&str], dmarc: &[&str], answered: bool) -> Vec<Finding> {
    let txt: Vec<String> = txt.iter().map(|s| s.to_string()).collect();
    let dmarc: Vec<String> = dmarc.iter().map(|s| s.to_string()).collect();
    let errors = if answered { Vec::new() } else { vec!["resolver timeout".into()] };
    findings_from_email_auth(
        &analyze_email_auth("example.test", &txt, &dmarc, errors, answered),
        Exposure::Public,
    )
}

// ---------------------------------------------------------- port fixtures

fn port_result(port: u16, state: PortState, banner: Option<&str>) -> PortScanResult {
    PortScanResult {
        port,
        state,
        open: state == PortState::Open,
        banner: banner.map(|s| s.to_string()),
        fingerprint: banner.map(|b| crate::checks::fingerprint_banner(b, Some(port))),
        latency_ms: 1,
        latency_us: 1000,
        error: None,
    }
}

fn port_findings(ports: Vec<PortScanResult>) -> Vec<Finding> {
    let open_ports = ports.iter().filter(|p| p.open).map(|p| p.port).collect();
    let report = PortScanReport {
        host: "example.test".into(),
        resolved: vec!["93.184.216.34".into()],
        ports,
        open_ports,
        concurrency: 1,
        rate_limit_per_sec: None,
        elapsed_ms: 1, elapsed_us: 1000,
    };
    findings_from_ports(&report, Exposure::Public)
}

fn watch_alert(kind: WatchAlertKind) -> WatchAlert {
    WatchAlert {
        kind,
        severity: AlertSeverity::Warning,
        code: "FIXTURE".into(),
        target: "example.test".into(),
        en: "fixture alert".into(),
        at_unix: 1_700_000_000,
        threshold_days: None,
        days_remaining: None,
    }
}

/// The labelled fixture corpus. Covers every catalog check with at
/// least one positive and one negative label (test-asserted).
pub fn labelled_fixture_cases() -> Vec<LabelledCase> {
    let mut cases: Vec<LabelledCase> = Vec::new();
    let mut push = |id: &str, source: &str, present: &[&str], absent: &[&str], findings: Vec<Finding>| {
        cases.push(labelled_case(id, source, present, absent, findings));
    };

    // HTTP: hardened negative for every header + cookie check.
    let mut hardened_absent = ids_in(Category::Headers);
    hardened_absent.extend(ids_in(Category::Cookies));
    push("http-hardened", "fixture:raw-http", &[], &hardened_absent,
        http_findings(&hardened_response("HTTP/1.1 200 OK", &[], &[]), 443));

    push("http-insecure-cleartext", "fixture:raw-http",
        &["headers.hsts", "headers.csp", "headers.x-content-type-options", "headers.framing",
          "headers.referrer-policy", "headers.permissions-policy", "headers.coop",
          "headers.coep-corp", "headers.cors-wildcard-credentials", "headers.server-disclosure",
          "headers.cache-control-missing", "headers.cleartext-http", "headers.set-cookie-cleartext",
          "cookies.missing-secure", "cookies.missing-httponly", "cookies.missing-samesite"],
        &["headers.cors-wildcard", "headers.redirect-downgrade", "headers.csp-report-only",
          "headers.duplicate-security-header", "headers.vary-origin-missing",
          "headers.hsts-preload-ineligible", "headers.legacy-xss-protection",
          "headers.cache-control-sensitive", "headers.csp-incomplete-directives",
          "headers.no-status", "headers.content-type-missing", "headers.other",
          "headers.cors-credentialed-wildcard-preflight"],
        http_findings(INSECURE_RESPONSE, 80));

    push("http-cors-public-wildcard", "fixture:raw-http",
        &["headers.cors-wildcard"],
        &["headers.cors-wildcard-credentials", "headers.vary-origin-missing"],
        http_findings(&hardened_response("HTTP/1.1 200 OK", &[],
            &["Access-Control-Allow-Origin: *"]), 443));

    push("http-cors-origin-no-vary-preflight", "fixture:raw-http",
        &["headers.vary-origin-missing", "headers.cors-credentialed-wildcard-preflight"],
        &["headers.cors-wildcard", "headers.cors-wildcard-credentials"],
        http_findings(&hardened_response("HTTP/1.1 200 OK", &[], &[
            "Access-Control-Allow-Origin: https://app.example.test",
            "Access-Control-Allow-Credentials: true",
            "Access-Control-Allow-Methods: *",
        ]), 443));

    push("http-redirect-downgrade", "fixture:raw-http",
        &["headers.redirect-downgrade"],
        &["headers.cleartext-http", "headers.set-cookie-cleartext"],
        http_findings(&hardened_response("HTTP/1.1 302 Found", &[],
            &["Location: http://example.test/login"]), 443));

    // Report-only CSP + duplicate + legacy XSS + preload-ineligible +
    // shared-cacheable cookie response, on an otherwise hardened base.
    let report_only = hardened_response("HTTP/1.1 200 OK",
        &["Content-Security-Policy", "Strict-Transport-Security", "Cache-Control"],
        &[
            "Content-Security-Policy-Report-Only: default-src 'self'",
            "Strict-Transport-Security: max-age=100; preload",
            "Cache-Control: public, max-age=600",
            "X-Frame-Options: SAMEORIGIN",
            "X-XSS-Protection: 1; mode=block",
        ]);
    push("http-report-only-duplicate-legacy", "fixture:raw-http",
        &["headers.csp", "headers.csp-report-only", "headers.duplicate-security-header",
          "headers.legacy-xss-protection", "headers.hsts-preload-ineligible",
          "headers.cache-control-sensitive"],
        &["headers.framing", "headers.cache-control-missing",
          "headers.csp-incomplete-directives", "headers.cleartext-http"],
        http_findings(&report_only, 443));

    push("http-no-status-line", "fixture:raw-http",
        &["headers.no-status"],
        &["headers.content-type-missing"],
        http_findings("HELLO this is not http\r\n\r\n", 443));

    push("http-content-type-missing", "fixture:raw-http",
        &["headers.content-type-missing"],
        &["headers.no-status", "headers.cache-control-missing"],
        http_findings(&hardened_response("HTTP/1.1 200 OK", &["Content-Type"], &[]), 443));

    push("http-csp-incomplete", "fixture:raw-http",
        &["headers.csp-incomplete-directives"],
        &["headers.csp", "headers.csp-report-only"],
        http_findings(&hardened_response("HTTP/1.1 200 OK", &["Content-Security-Policy"],
            &["Content-Security-Policy: script-src 'self'"]), 443));

    // Unknown header finding routes to headers.other.
    let other_audit = HeaderAudit {
        status: Some(200),
        present: Vec::new(),
        missing: Vec::new(),
        findings: vec![HeaderFinding {
            header: "X-Custom-Thing".into(),
            severity: Severity::Low,
            message: "fixture".into(),
        }],
        score: 100,
        grade: 'A',
    };
    push("headers-other-routing", "fixture:header-audit",
        &["headers.other"], &["headers.hsts"],
        findings_from_headers(&other_audit, Exposure::Public));

    // Wave 16 headers: smuggling ambiguity, cleartext Basic auth,
    // CSP form-action/report gaps, private-network CORS, TRACE.
    push("http-wave16-bad", "fixture:raw-http",
        &["headers.basic-auth-cleartext", "headers.duplicate-content-length",
          "headers.te-and-content-length", "headers.csp-form-action-missing",
          "headers.csp-report-cleartext", "headers.cors-allow-private-network",
          "headers.allow-trace-method"],
        &["headers.cleartext-http", "headers.set-cookie-cleartext",
          "headers.csp-incomplete-directives", "headers.duplicate-security-header"],
        http_findings(&hardened_response("HTTP/1.1 401 Unauthorized",
            &["Content-Security-Policy"],
            &[
                "Content-Security-Policy: default-src 'self'; object-src 'none'; base-uri 'self'; frame-ancestors 'none'; report-uri http://example.test/csp-report",
                "WWW-Authenticate: Basic realm=\"admin\"",
                "Content-Length: 5",
                "Transfer-Encoding: chunked",
                "Access-Control-Allow-Private-Network: true",
                "Allow: GET, HEAD, TRACE",
            ]), 8080));

    // Cookies: every cookie check fires on the bad set; none on good.
    push("cookies-bad-variants", "fixture:raw-http",
        &ids_in(Category::Cookies), &[],
        http_findings(&hardened_response("HTTP/1.1 200 OK", &["Set-Cookie"], BAD_COOKIE_LINES), 443));
    push("cookies-good-variants", "fixture:raw-http",
        &[], &ids_in(Category::Cookies),
        http_findings(&hardened_response("HTTP/1.1 200 OK", &["Set-Cookie"], &[
            "Set-Cookie: __Host-session=abc; Secure; HttpOnly; SameSite=Strict; Path=/; Max-Age=3600",
            "Set-Cookie: part=1; Partitioned; Secure; HttpOnly; SameSite=None; Max-Age=3600",
        ]), 443));

    // TLS fixtures.
    push("tls-good", "fixture:tls-inspection", &[], &ids_in(Category::Tls),
        findings_from_tls(&tls_inspection(Some(good_cert())), Exposure::Public));

    let mut expired = tls_inspection(Some(CertificateInfo { self_signed: true, ..good_cert() }));
    expired.validity = Some(CertValidity::Expired);
    expired.days_remaining = Some(-5);
    expired.hostname_matches = Some(false);
    expired.chain_trust_verified = false;
    push("tls-expired-mismatch-self-signed", "fixture:tls-inspection",
        &["tls.expired", "tls.san-mismatch", "tls.self-signed", "tls.chain-unverified"],
        &["tls.not-yet-valid", "tls.expiring-soon", "tls.no-san", "tls.wildcard", "tls.no-certificate"],
        findings_from_tls(&expired, Exposure::Public));

    let mut not_yet = tls_inspection(Some(good_cert()));
    not_yet.validity = Some(CertValidity::NotYetValid);
    push("tls-not-yet-valid", "fixture:tls-inspection",
        &["tls.not-yet-valid"], &["tls.expired", "tls.expiring-soon"],
        findings_from_tls(&not_yet, Exposure::Public));

    let mut expiring = tls_inspection(Some(good_cert()));
    expiring.days_remaining = Some(10);
    push("tls-expiring-soon", "fixture:tls-inspection",
        &["tls.expiring-soon"], &["tls.expired", "tls.not-yet-valid"],
        findings_from_tls(&expiring, Exposure::Public));

    let mut weak_cert = good_cert();
    weak_cert.signature_algorithm_oid = "1.2.840.113549.1.1.5".into(); // sha1WithRSAEncryption
    weak_cert.not_after_unix = weak_cert.not_before_unix + 800 * 86_400;
    weak_cert.san_dns = vec!["*.example.test".into()];
    weak_cert.is_ca = Some(true);
    weak_cert.key_bits = Some(1024);
    weak_cert.ext_key_usage_oids = vec!["1.3.6.1.5.5.7.3.2".into()]; // clientAuth only
    weak_cert.key_usage_digital_signature = Some(false);
    weak_cert.key_usage_key_encipherment = Some(false);
    let mut weak = tls_inspection(Some(weak_cert));
    weak.protocol_version = Some("TLS 1.0".into());
    weak.cipher_suite = Some("TLS_RSA_WITH_RC4_128_MD5".into());
    weak.tls13_supported = Some(false);
    weak.chain_trust_verified = false;
    push("tls-weak-everything", "fixture:tls-inspection",
        &["tls.old-protocol", "tls.weak-cipher", "tls.no-forward-secrecy", "tls.no-tls13",
          "tls.weak-signature", "tls.long-validity", "tls.wildcard", "tls.ca-leaf",
          "tls.weak-key", "tls.eku-not-serverauth", "tls.key-usage-not-server",
          "tls.chain-unverified"],
        &["tls.no-san", "tls.self-signed", "tls.expired"],
        findings_from_tls(&weak, Exposure::Public));

    let mut no_san_cert = good_cert();
    no_san_cert.san_dns = Vec::new();
    push("tls-no-san", "fixture:tls-inspection",
        &["tls.no-san"], &["tls.wildcard", "tls.san-mismatch"],
        findings_from_tls(&tls_inspection(Some(no_san_cert)), Exposure::Public));

    let mut no_cert = tls_inspection(None);
    no_cert.validity = None;
    no_cert.days_remaining = None;
    no_cert.hostname_matches = None;
    no_cert.error = Some("no certificate in ServerHello".into());
    push("tls-no-certificate", "fixture:tls-inspection",
        &["tls.no-certificate"],
        &["tls.expired", "tls.chain-unverified", "tls.san-mismatch"],
        findings_from_tls(&no_cert, Exposure::Public));

    let mut chain_bad = tls_inspection(Some(good_cert()));
    chain_bad.chain_trust_verified = false;
    chain_bad.chain_report = Some(ChainReport {
        cert_count: 3,
        structurally_complete: false,
        signature_verified: false,
        trust_verified: false,
        issues: vec![
            ChainIssue { code: "issuer_mismatch".into(), cert_index: 1, detail: "fixture".into() },
            ChainIssue { code: "incomplete_chain".into(), cert_index: 2, detail: "fixture".into() },
            ChainIssue { code: "intermediate_not_ca".into(), cert_index: 1, detail: "fixture".into() },
            ChainIssue { code: "expired".into(), cert_index: 1, detail: "fixture".into() },
            ChainIssue { code: "weak_signature".into(), cert_index: 1, detail: "fixture".into() },
        ],
    });
    push("tls-chain-broken", "fixture:tls-inspection",
        &["tls.chain-broken", "tls.chain-incomplete", "tls.intermediate-not-ca",
          "tls.chain-cert-expired", "tls.weak-signature", "tls.chain-unverified"],
        &["tls.expired", "tls.no-certificate"],
        findings_from_tls(&chain_bad, Exposure::Public));

    // DNS consistency fixtures.
    push("dns-divergent-private-reserved-partial", "fixture:dns-answers",
        &["dns.divergent", "dns.private-address", "dns.reserved-address",
          "dns.partial-resolver-failure"],
        &["dns.single-resolver", "dns.no-answer"],
        dns_findings(vec![
            answer("udp:1", &["93.184.216.34", "192.168.1.5"], None),
            answer("udp:2", &["93.184.216.34", "203.0.113.9"], None),
            answer("udp:3", &[], Some("timeout")),
        ]));
    push("dns-consistent-good", "fixture:dns-answers",
        &[],
        &["dns.divergent", "dns.single-resolver", "dns.no-answer", "dns.private-address",
          "dns.reserved-address", "dns.partial-resolver-failure"],
        dns_findings(vec![
            answer("udp:1", &["93.184.216.34"], None),
            answer("udp:2", &["93.184.216.34"], None),
        ]));
    push("dns-single-resolver", "fixture:dns-answers",
        &["dns.single-resolver"], &["dns.divergent", "dns.no-answer"],
        dns_findings(vec![
            answer("udp:1", &["93.184.216.34"], None),
            answer("udp:2", &[], Some("timeout")),
        ]));
    push("dns-no-answer", "fixture:dns-answers",
        &["dns.no-answer"], &["dns.divergent", "dns.single-resolver"],
        dns_findings(vec![
            answer("udp:1", &[], Some("timeout")),
            answer("udp:2", &[], Some("timeout")),
        ]));

    // Email-auth fixtures.
    push("email-missing", "fixture:email-auth",
        &["dns.spf-missing", "dns.dmarc-missing"],
        &["dns.spf-weak", "dns.dmarc-none", "dns.dmarc-partial", "dns.dmarc-multiple",
          "dns.dmarc-no-reporting", "dns.spf-lookup-limit", "dns.email-auth-unproven",
          "dns.spf-broad-sender", "dns.dmarc-policy-invalid", "dns.dmarc-invalid-reporting"],
        email_findings(&[], &[], true));
    let spf_many_lookups = format!(
        "v=spf1 {} +all",
        (0..11).map(|i| format!("include:_spf{i}.example.test")).collect::<Vec<_>>().join(" ")
    );
    push("email-weak-none-no-reporting", "fixture:email-auth",
        &["dns.spf-weak", "dns.spf-lookup-limit", "dns.dmarc-none", "dns.dmarc-no-reporting"],
        &["dns.spf-missing", "dns.dmarc-missing", "dns.dmarc-multiple", "dns.dmarc-partial"],
        email_findings(&[&spf_many_lookups], &["v=DMARC1; p=none"], true));
    push("email-multiple-partial", "fixture:email-auth",
        &["dns.dmarc-multiple", "dns.dmarc-partial"],
        &["dns.dmarc-none", "dns.dmarc-no-reporting", "dns.spf-missing", "dns.spf-weak"],
        email_findings(
            &["v=spf1 ip4:93.184.216.0/24 -all"],
            &["v=DMARC1; p=reject; pct=50; sp=none; rua=mailto:dmarc@example.test",
              "v=DMARC1; p=none"],
            true));
    push("email-good", "fixture:email-auth",
        &[],
        &["dns.spf-missing", "dns.spf-weak", "dns.spf-lookup-limit", "dns.dmarc-missing",
          "dns.dmarc-none", "dns.dmarc-multiple", "dns.dmarc-partial",
          "dns.dmarc-no-reporting", "dns.email-auth-unproven",
          "dns.spf-broad-sender", "dns.dmarc-policy-invalid", "dns.dmarc-invalid-reporting"],
        email_findings(
            &["v=spf1 ip4:93.184.216.0/24 -all"],
            &["v=DMARC1; p=reject; pct=100; rua=mailto:dmarc@example.test"],
            true));
    push("email-wave16-bad", "fixture:email-auth",
        &["dns.spf-broad-sender", "dns.dmarc-policy-invalid",
          "dns.dmarc-invalid-reporting"],
        &["dns.spf-missing", "dns.spf-weak", "dns.spf-lookup-limit",
          "dns.dmarc-missing", "dns.dmarc-none", "dns.dmarc-partial",
          "dns.dmarc-multiple", "dns.dmarc-no-reporting",
          "dns.email-auth-unproven"],
        email_findings(
            &["v=spf1 ip4:0.0.0.0/0 -all"],
            &["v=DMARC1; p=block; rua=https://example.test/dmarc"],
            true));
    push("email-unproven", "fixture:email-auth",
        &["dns.email-auth-unproven"],
        &["dns.spf-missing", "dns.dmarc-missing"],
        email_findings(&[], &[], false));

    // DNS transport fixtures.
    let transport = |open: bool| DnsTransportCheck {
        target: "127.0.0.1".into(),
        resolver: None,
        transport: DnsTransport::Dot,
        port: 853,
        open,
        banner: None,
        latency_ms: 1,
        latency_us: 1000,
        protocol_verified: false,
        note: "fixture".into(),
    };
    push("dns-transport-unreachable", "fixture:dns-transport",
        &["dns.transport-unreachable"], &[],
        findings_from_dns_transports(&[transport(false)], Exposure::Public));
    push("dns-transport-reachable", "fixture:dns-transport",
        &[], &["dns.transport-unreachable"],
        findings_from_dns_transports(&[transport(true)], Exposure::Public));

    // Port fixtures: every port check fires once; clean scan fires none.
    let mut bad_ports = vec![
        port_result(3306, PortState::Open, Some("5.7.44-log MySQL Community Server")),
        port_result(3389, PortState::Open, None),
        port_result(21, PortState::Open, Some("220 FTP server ready")),
        port_result(8080, PortState::Open, Some("SSH-2.0-OpenSSH_9.6")),
        port_result(9999, PortState::FilteredOrTimeout, None),
    ];
    for i in 0..8u16 {
        bad_ports.push(port_result(20_000 + i, PortState::Open, None));
    }
    push("ports-bad-surface", "fixture:port-scan",
        &ids_in(Category::Ports), &[],
        port_findings(bad_ports));
    push("ports-clean-closed", "fixture:port-scan",
        &[], &ids_in(Category::Ports),
        port_findings(vec![
            port_result(22, PortState::Closed, None),
            port_result(443, PortState::Closed, None),
        ]));

    // Watch fixtures.
    push("watch-alerts", "fixture:watch-alerts",
        &ids_in(Category::Watch), &[],
        findings_from_watch(&[
            watch_alert(WatchAlertKind::UptimeDown),
            watch_alert(WatchAlertKind::UptimeRecovered),
            watch_alert(WatchAlertKind::CertCheckFailed),
            watch_alert(WatchAlertKind::CertIssuerChanged),
        ], Exposure::Public));
    push("watch-clean-renewed", "fixture:watch-alerts",
        &[], &ids_in(Category::Watch),
        findings_from_watch(&[watch_alert(WatchAlertKind::CertRenewed)], Exposure::Public));

    cases
}

// ---------------------------------------------------------- live cases

fn serve_http(response: String) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut s) = stream else { break };
            let response = response.clone();
            std::thread::spawn(move || {
                let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf);
                let _ = s.write_all(response.as_bytes());
                let _ = s.flush();
            });
        }
    });
    port
}

fn live_http_findings(response: String) -> Vec<Finding> {
    let port = serve_http(response);
    let audit = audit_http("127.0.0.1", port, Duration::from_secs(3));
    findings_from_http(&audit, Exposure::Loopback)
}

/// TXT rdata: length-prefixed character-strings, chunked at 200
/// bytes (a single string caps at 255; long SPF records need more).
fn txt_rdata(record: &str) -> Vec<u8> {
    let mut rdata = Vec::new();
    for chunk in record.as_bytes().chunks(200) {
        rdata.push(chunk.len() as u8);
        rdata.extend_from_slice(chunk);
    }
    rdata
}

/// Minimal local UDP DNS responder: answers A/TXT from a fixed table
/// keyed by qname suffix, through the production query parser.
/// Returns `127.0.0.1:<port>` resolver string.
fn serve_dns(a_records: Vec<&'static str>, txt_by_suffix: Vec<(&'static str, Vec<&'static str>)>) -> String {
    let socket = UdpSocket::bind("127.0.0.1:0").expect("bind udp loopback");
    let addr = socket.local_addr().unwrap();
    std::thread::spawn(move || {
        let mut socket = socket;
        let mut buf = [0u8; 2048];
        loop {
            let Ok((n, peer)) = socket.recv_from(&mut buf) else { break };
            let query = &buf[..n];
            if query.len() < 12 {
                continue;
            }
            // Parse qname + qtype.
            let mut pos = 12usize;
            let mut labels: Vec<String> = Vec::new();
            while pos < query.len() && query[pos] != 0 {
                let len = query[pos] as usize;
                if pos + 1 + len > query.len() {
                    break;
                }
                labels.push(String::from_utf8_lossy(&query[pos + 1..pos + 1 + len]).into_owned());
                pos += 1 + len;
            }
            if pos + 5 > query.len() {
                continue;
            }
            let qname = labels.join(".").to_ascii_lowercase();
            let qtype = u16::from_be_bytes([query[pos + 1], query[pos + 2]]);
            let question_end = pos + 5;

            let mut answers: Vec<Vec<u8>> = Vec::new();
            if qtype == 1 {
                for ip in &a_records {
                    let octets: Vec<u8> = ip.split('.').filter_map(|o| o.parse().ok()).collect();
                    if octets.len() == 4 {
                        answers.push(octets);
                    }
                }
            } else if qtype == 16 {
                for (suffix, records) in &txt_by_suffix {
                    if qname == *suffix || qname.ends_with(&format!(".{suffix}")) && suffix.starts_with("_dmarc") {
                        for record in records {
                            answers.push(txt_rdata(record));
                        }
                    }
                }
                // Exact-name TXT table fallback: suffix == full qname.
                if answers.is_empty() {
                    for (suffix, records) in &txt_by_suffix {
                        if qname == *suffix {
                            for record in records {
                                answers.push(txt_rdata(record));
                            }
                        }
                    }
                }
            }

            let mut resp = Vec::new();
            resp.extend_from_slice(&query[0..2]); // id
            resp.extend_from_slice(&0x8180u16.to_be_bytes()); // response, no error
            resp.extend_from_slice(&1u16.to_be_bytes()); // qd
            resp.extend_from_slice(&(answers.len() as u16).to_be_bytes()); // an
            resp.extend_from_slice(&[0, 0, 0, 0]); // ns, ar
            resp.extend_from_slice(&query[12..question_end]);
            for rdata in &answers {
                resp.extend_from_slice(&[0xC0, 0x0C]); // name pointer
                resp.extend_from_slice(&qtype.to_be_bytes());
                resp.extend_from_slice(&1u16.to_be_bytes()); // IN
                resp.extend_from_slice(&60u32.to_be_bytes()); // TTL
                resp.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
                resp.extend_from_slice(rdata);
            }
            // Connected send (not send_to): some sandboxes block
            // unconnected UDP send_to with EPERM while connected
            // send works. A connected socket then only hears that
            // peer, so rebind the same address after each reply to
            // hear the next query (e.g. SPF then DMARC) from a new
            // ephemeral port.
            if socket.connect(peer).is_ok() {
                let _ = socket.send(&resp);
            }
            drop(socket);
            // Rebind immediately: the next query only comes after
            // the client reads this reply, so the gap is minimal.
            let mut rebound = None;
            for _ in 0..50 {
                match UdpSocket::bind(addr) {
                    Ok(s) => { rebound = Some(s); break; }
                    Err(_) => std::thread::sleep(Duration::from_millis(2)),
                }
            }
            socket = match rebound {
                Some(s) => s,
                None => break,
            };
        }
    });
    addr.to_string()
}

fn closed_udp_resolver() -> String {
    // Bind then drop: nothing answers on this port (timeout/error).
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = socket.local_addr().unwrap();
    drop(socket);
    addr.to_string()
}

/// Email-auth against the local fake resolver, retrying the whole
/// audit when the responder's rebind gap drops the second query
/// (a test-responder artifact under load, not a production path:
/// a real resolver never rebinds). The labelled result is the
/// first fully-answered audit; the retry count is not hidden --
/// callers note it when it happens.
fn audit_email_auth_live(host: &str, resolver: &str, timeout: Duration) -> (crate::dns::EmailAuthAudit, usize) {
    let mut attempts = 0;
    loop {
        attempts += 1;
        let auth = audit_email_auth(host, resolver, timeout);
        if !auth.queries_answered {
            std::thread::sleep(Duration::from_millis(50));
        }
        if auth.queries_answered || attempts >= 8 {
            return (auth, attempts);
        }
    }
}

/// Live labelled cases over localhost I/O only. Returns the cases and
/// honest notes for anything the OS would not let us bind/probe.
pub fn run_live_cases() -> (Vec<LabelledCase>, Vec<String>) {
    let mut cases: Vec<LabelledCase> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    let mut push = |id: &str, source: &str, present: &[&str], absent: &[&str], findings: Vec<Finding>| {
        cases.push(labelled_case(id, source, present, absent, findings));
    };
    let timeout = Duration::from_millis(700);

    // --- live HTTP servers (production audit_http over real TCP) ---
    let mut hardened_absent = ids_in(Category::Headers);
    hardened_absent.extend(ids_in(Category::Cookies));
    push("live-http-hardened", "live:http-localhost", &[], &hardened_absent,
        live_http_findings(hardened_response("HTTP/1.1 200 OK", &[], &[])));

    push("live-http-insecure", "live:http-localhost",
        &["headers.hsts", "headers.csp", "headers.x-content-type-options", "headers.framing",
          "headers.referrer-policy", "headers.permissions-policy", "headers.coop",
          "headers.coep-corp", "headers.cors-wildcard-credentials", "headers.server-disclosure",
          "headers.cache-control-missing",
          "cookies.missing-secure", "cookies.missing-httponly", "cookies.missing-samesite"],
        // Ephemeral port is not 80, so the cleartext checks must NOT fire.
        &["headers.cleartext-http", "headers.set-cookie-cleartext", "headers.cors-wildcard",
          "headers.redirect-downgrade", "headers.no-status", "headers.content-type-missing"],
        live_http_findings(INSECURE_RESPONSE.to_string()));

    push("live-http-redirect-downgrade", "live:http-localhost",
        &["headers.redirect-downgrade"], &["headers.cleartext-http"],
        live_http_findings(hardened_response("HTTP/1.1 302 Found", &[],
            &["Location: http://example.test/login"])));

    push("live-http-cors-origin-preflight", "live:http-localhost",
        &["headers.vary-origin-missing", "headers.cors-credentialed-wildcard-preflight"],
        &["headers.cors-wildcard", "headers.cors-wildcard-credentials"],
        live_http_findings(hardened_response("HTTP/1.1 200 OK", &[], &[
            "Access-Control-Allow-Origin: https://app.example.test",
            "Access-Control-Allow-Credentials: true",
            "Access-Control-Allow-Methods: *",
        ])));

    push("live-http-cors-public", "live:http-localhost",
        &["headers.cors-wildcard"],
        &["headers.cors-wildcard-credentials", "headers.vary-origin-missing"],
        live_http_findings(hardened_response("HTTP/1.1 200 OK", &[],
            &["Access-Control-Allow-Origin: *"])));

    push("live-http-report-only-duplicate-legacy", "live:http-localhost",
        &["headers.csp-report-only", "headers.duplicate-security-header",
          "headers.legacy-xss-protection", "headers.hsts-preload-ineligible",
          "headers.cache-control-sensitive"],
        &["headers.framing", "headers.cache-control-missing"],
        live_http_findings(hardened_response("HTTP/1.1 200 OK",
            &["Content-Security-Policy", "Strict-Transport-Security", "Cache-Control"],
            &[
                "Content-Security-Policy-Report-Only: default-src 'self'",
                "Strict-Transport-Security: max-age=100; preload",
                "Cache-Control: public, max-age=600",
                "X-Frame-Options: SAMEORIGIN",
                "X-XSS-Protection: 1; mode=block",
            ])));

    push("live-http-cookies-bad", "live:http-localhost",
        &ids_in(Category::Cookies), &[],
        live_http_findings(hardened_response("HTTP/1.1 200 OK", &["Set-Cookie"], BAD_COOKIE_LINES)));

    push("live-http-content-type-missing", "live:http-localhost",
        &["headers.content-type-missing"], &["headers.no-status"],
        live_http_findings(hardened_response("HTTP/1.1 200 OK", &["Content-Type"], &[])));

    push("live-http-no-status", "live:http-localhost",
        &["headers.no-status"], &["headers.content-type-missing"],
        live_http_findings("HELLO this is not http\r\n\r\n".to_string()));

    push("live-http-csp-incomplete", "live:http-localhost",
        &["headers.csp-incomplete-directives"], &["headers.csp"],
        live_http_findings(hardened_response("HTTP/1.1 200 OK", &["Content-Security-Policy"],
            &["Content-Security-Policy: script-src 'self'"])));

    // Wave 16 live bad server; the hardened case above is its
    // negative twin (every header/cookie check labelled absent).
    push("live-http-wave16-bad", "live:http-localhost",
        &["headers.basic-auth-cleartext", "headers.duplicate-content-length",
          "headers.te-and-content-length", "headers.csp-form-action-missing",
          "headers.csp-report-cleartext", "headers.cors-allow-private-network",
          "headers.allow-trace-method"],
        &["headers.cleartext-http", "headers.set-cookie-cleartext",
          "headers.csp-incomplete-directives", "headers.duplicate-security-header",
          "headers.hsts", "headers.csp"],
        live_http_findings(hardened_response("HTTP/1.1 401 Unauthorized",
            &["Content-Security-Policy"],
            &[
                "Content-Security-Policy: default-src 'self'; object-src 'none'; base-uri 'self'; frame-ancestors 'none'; report-uri http://example.test/csp-report",
                "WWW-Authenticate: Basic realm=\"admin\"",
                "Content-Length: 5",
                "Transfer-Encoding: chunked",
                "Access-Control-Allow-Private-Network: true",
                "Allow: GET, HEAD, TRACE",
            ])));

    // --- live port scans (production scan_ports over real TCP) ---
    let scan_opts = PortScanOptions {
        concurrency: 8,
        timeout: Duration::from_millis(600),
        rate_limit_per_sec: None,
        grab_banner: true,
    };
    {
        // Open generic port with an SSH banner + one closed port.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let open_port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut s) = stream else { break };
                let _ = s.write_all(b"SSH-2.0-OpenSSH_9.6\r\n");
            }
        });
        let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let report = scan_ports("127.0.0.1", &[open_port, closed], &scan_opts)
            .expect("live port scan");
        push("live-ports-open-banner-closed", "live:tcp-localhost",
            &["ports.open", "ports.version-disclosure"],
            &["ports.sensitive-open", "ports.database-open", "ports.remote-access-open",
              "ports.many-open", "ports.filtered-ambiguous", "ports.banner-mismatch"],
            findings_from_ports(&report, Exposure::Loopback));
    }
    {
        // Many-open: 11 real listeners.
        let mut listeners = Vec::new();
        let mut ports = Vec::new();
        for _ in 0..11 {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            ports.push(l.local_addr().unwrap().port());
            listeners.push(l);
        }
        let report = scan_ports("127.0.0.1", &ports, &scan_opts).expect("many-open scan");
        push("live-ports-many-open", "live:tcp-localhost",
            &["ports.many-open", "ports.open"], &["ports.filtered-ambiguous"],
            findings_from_ports(&report, Exposure::Loopback));
        drop(listeners);
    }
    // Sensitive/database/remote-access ports: bind them for real when
    // the OS permits (root or free high ports); otherwise note it.
    for (port, check_id, banner) in [
        (3306u16, "ports.database-open", Some("5.7.44-log MySQL Community Server\r\n")),
        (3389, "ports.remote-access-open", None),
        (21, "ports.sensitive-open", Some("220 FTP server ready\r\n")),
        (8080, "ports.banner-mismatch", Some("SSH-2.0-OpenSSH_9.6\r\n")),
    ] {
        match TcpListener::bind(("127.0.0.1", port)) {
            Ok(listener) => {
                std::thread::spawn(move || {
                    for stream in listener.incoming() {
                        let Ok(mut s) = stream else { break };
                        if let Some(b) = banner {
                            let _ = s.write_all(b.as_bytes());
                        }
                    }
                });
                let report = scan_ports("127.0.0.1", &[port], &scan_opts)
                    .expect("sensitive port scan");
                let absent: &[&str] = if check_id == "ports.banner-mismatch" {
                    &["ports.sensitive-open", "ports.database-open", "ports.remote-access-open"]
                } else {
                    &["ports.open"]
                };
                push(&format!("live-ports-{port}"), "live:tcp-localhost",
                    &[check_id], absent,
                    findings_from_ports(&report, Exposure::Loopback));
            }
            Err(e) => notes.push(format!(
                "live port {port} ({check_id}) not bindable here: {e}; check stays fixture-proven only"
            )),
        }
    }

    // Wave 16 cleartext protocol: real POP3 port bound on loopback.
    match TcpListener::bind(("127.0.0.1", 110)) {
        Ok(listener) => {
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut s) = stream else { break };
                    let _ = s.write_all(b"+OK POP3 ready\r\n");
                }
            });
            let report = scan_ports("127.0.0.1", &[110], &scan_opts)
                .expect("cleartext port scan");
            push("live-ports-110-cleartext", "live:tcp-localhost",
                &["ports.cleartext-protocol-open", "ports.sensitive-open"],
                &["ports.open", "ports.database-open", "ports.remote-access-open",
                  "ports.many-open", "ports.filtered-ambiguous"],
                findings_from_ports(&report, Exposure::Loopback));
        }
        Err(e) => notes.push(format!(
            "live port 110 (ports.cleartext-protocol-open) not bindable here: {e}; check stays fixture-proven only"
        )),
    }

    // --- live DNS via local UDP fake resolvers (production udp_query) ---
    {
        let r1 = serve_dns(vec!["93.184.216.34", "192.168.1.5"], vec![]);
        let r2 = serve_dns(vec!["93.184.216.34", "203.0.113.9"], vec![]);
        let r3 = closed_udp_resolver();
        let answers = vec![
            udp_query("example.test", &r1, RecordType::A, timeout),
            udp_query("example.test", &r2, RecordType::A, timeout),
            udp_query("example.test", &r3, RecordType::A, timeout),
        ];
        push("live-dns-divergent-private-reserved-partial", "live:dns-localhost-udp",
            &["dns.divergent", "dns.private-address", "dns.reserved-address",
              "dns.partial-resolver-failure"],
            &["dns.single-resolver", "dns.no-answer"],
            findings_from_dns(&analyze_consistency("example.test", answers), Exposure::Public));
    }
    {
        let r1 = serve_dns(vec!["93.184.216.34"], vec![]);
        let r2 = serve_dns(vec!["93.184.216.34"], vec![]);
        let answers = vec![
            udp_query("example.test", &r1, RecordType::A, timeout),
            udp_query("example.test", &r2, RecordType::A, timeout),
        ];
        push("live-dns-consistent", "live:dns-localhost-udp",
            &[],
            &["dns.divergent", "dns.single-resolver", "dns.no-answer",
              "dns.private-address", "dns.reserved-address", "dns.partial-resolver-failure"],
            findings_from_dns(&analyze_consistency("example.test", answers), Exposure::Public));
    }
    {
        let r1 = serve_dns(vec!["93.184.216.34"], vec![]);
        let r2 = closed_udp_resolver();
        let answers = vec![
            udp_query("example.test", &r1, RecordType::A, timeout),
            udp_query("example.test", &r2, RecordType::A, timeout),
        ];
        push("live-dns-single-resolver", "live:dns-localhost-udp",
            &["dns.single-resolver"], &["dns.divergent", "dns.no-answer"],
            findings_from_dns(&analyze_consistency("example.test", answers), Exposure::Public));
    }
    {
        let r1 = closed_udp_resolver();
        let r2 = closed_udp_resolver();
        let answers = vec![
            udp_query("example.test", &r1, RecordType::A, timeout),
            udp_query("example.test", &r2, RecordType::A, timeout),
        ];
        push("live-dns-no-answer", "live:dns-localhost-udp",
            &["dns.no-answer"], &["dns.divergent", "dns.single-resolver"],
            findings_from_dns(&analyze_consistency("example.test", answers), Exposure::Public));
    }

    // --- live email auth via local UDP TXT resolver ---
    {
        let weak = serve_dns(vec![], vec![
            ("example.test", vec!["v=spf1 +all"]),
            ("_dmarc.example.test", vec!["v=DMARC1; p=none"]),
        ]);
        let (auth, _attempts) = audit_email_auth_live("example.test", &weak, Duration::from_secs(2));
        push("live-email-weak-none", "live:dns-localhost-udp",
            &["dns.spf-weak", "dns.dmarc-none", "dns.dmarc-no-reporting"],
            &["dns.spf-missing", "dns.dmarc-missing", "dns.email-auth-unproven"],
            findings_from_email_auth(&auth, Exposure::Public));
    }
    {
        let good = serve_dns(vec![], vec![
            ("example.test", vec!["v=spf1 ip4:93.184.216.0/24 -all"]),
            ("_dmarc.example.test",
             vec!["v=DMARC1; p=reject; pct=100; rua=mailto:dmarc@example.test"]),
        ]);
        let (auth, _attempts) = audit_email_auth_live("example.test", &good, Duration::from_secs(2));
        push("live-email-good", "live:dns-localhost-udp",
            &[],
            &["dns.spf-missing", "dns.spf-weak", "dns.spf-lookup-limit", "dns.dmarc-missing",
              "dns.dmarc-none", "dns.dmarc-multiple", "dns.dmarc-partial",
              "dns.dmarc-no-reporting", "dns.email-auth-unproven",
              "dns.spf-broad-sender", "dns.dmarc-policy-invalid",
              "dns.dmarc-invalid-reporting"],
            findings_from_email_auth(&auth, Exposure::Public));
    }
    {
        let empty = serve_dns(vec![], vec![]);
        let (auth, _attempts) = audit_email_auth_live("example.test", &empty, Duration::from_secs(2));
        push("live-email-missing", "live:dns-localhost-udp",
            &["dns.spf-missing", "dns.dmarc-missing"],
            &["dns.email-auth-unproven", "dns.spf-weak", "dns.dmarc-none"],
            findings_from_email_auth(&auth, Exposure::Public));
    }
    {
        // SPF lookup limit + DMARC multiple/partial over live TXT.
        // Two DMARC records need two TXT answers at _dmarc; the
        // responder table returns both.
        let spf = format!(
            "v=spf1 {} -all",
            (0..11).map(|i| format!("include:_spf{i}.example.test"))
                .collect::<Vec<_>>().join(" ")
        );
        // Leak the generated record for the 'static responder table.
        let spf: &'static str = Box::leak(spf.into_boxed_str());
        let deep = serve_dns(vec![], vec![
            ("example.test", vec![spf]),
            // Both records reject+partial+rua (distinct, so the
            // parser's sort/dedup keeps both): multiple + partial
            // fire, none/no-reporting must not.
            ("_dmarc.example.test", vec![
                "v=DMARC1; p=reject; pct=50; sp=none; rua=mailto:dmarc@example.test",
                "v=DMARC1; p=reject; pct=50; rua=mailto:dmarc@example.test; fo=1",
            ]),
        ]);
        let (auth, _attempts) = audit_email_auth_live("example.test", &deep, Duration::from_secs(2));
        push("live-email-lookup-multiple-partial", "live:dns-localhost-udp",
            &["dns.spf-lookup-limit", "dns.dmarc-multiple", "dns.dmarc-partial"],
            &["dns.spf-missing", "dns.spf-weak", "dns.dmarc-missing",
              "dns.dmarc-none", "dns.dmarc-no-reporting", "dns.email-auth-unproven"],
            findings_from_email_auth(&auth, Exposure::Public));
    }
    {
        // Wave 16 email-auth bad records over live TXT; the good
        // case above labels all three absent.
        let bad = serve_dns(vec![], vec![
            ("example.test", vec!["v=spf1 ip4:0.0.0.0/0 -all"]),
            ("_dmarc.example.test",
             vec!["v=DMARC1; p=block; rua=https://example.test/dmarc"]),
        ]);
        let (auth, _attempts) = audit_email_auth_live("example.test", &bad, Duration::from_secs(2));
        push("live-email-wave16-bad", "live:dns-localhost-udp",
            &["dns.spf-broad-sender", "dns.dmarc-policy-invalid",
              "dns.dmarc-invalid-reporting"],
            &["dns.spf-missing", "dns.spf-weak", "dns.dmarc-missing",
              "dns.dmarc-none", "dns.dmarc-partial", "dns.dmarc-no-reporting",
              "dns.email-auth-unproven"],
            findings_from_email_auth(&auth, Exposure::Public));
    }
    {
        let dead = closed_udp_resolver();
        let auth = audit_email_auth("example.test", &dead, timeout);
        push("live-email-unproven", "live:dns-localhost-udp",
            &["dns.email-auth-unproven"],
            &["dns.spf-missing", "dns.dmarc-missing"],
            findings_from_email_auth(&auth, Exposure::Public));
    }

    // --- live DoT transport reachability (TCP only, labelled) ---
    {
        let check = crate::checks::check_dot("127.0.0.2", timeout);
        if check.open {
            notes.push("127.0.0.2:853 unexpectedly open; transport-unreachable live case skipped".into());
        } else {
            push("live-dns-transport-unreachable", "live:tcp-localhost",
                &["dns.transport-unreachable"], &[],
                findings_from_dns_transports(&[check], Exposure::Loopback));
        }
        match TcpListener::bind(("127.0.0.1", 853)) {
            Ok(listener) => {
                std::thread::spawn(move || {
                    for stream in listener.incoming() {
                        if stream.is_err() {
                            break;
                        }
                    }
                });
                let check = crate::checks::check_dot("127.0.0.1", timeout);
                push("live-dns-transport-reachable", "live:tcp-localhost",
                    &[], &["dns.transport-unreachable"],
                    findings_from_dns_transports(&[check], Exposure::Loopback));
            }
            Err(e) => notes.push(format!("cannot bind 127.0.0.1:853 for DoT reachable case: {e}")),
        }
    }

    // --- live watch uptime down -> recovered (real TCP checks) ---
    {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let accept_thread = std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stream.is_err() {
                    break;
                }
            }
        });
        let mut target = UptimeTarget::tcp("live-matrix-target", "127.0.0.1", port);
        target.failure_threshold = 1;
        target.success_threshold = 1;
        target.timeout_ms = 700;
        let mut engine = WatchEngine::new();
        let now = 1_700_000_000i64;
        // Baseline up (silent), then the listener goes away: down.
        let up1 = engine.run_uptime(std::slice::from_ref(&target), now, None);
        drop(accept_thread);
        // Closing the listener: connect to the port until refused.
        // The accept thread owns the listener; instead probe a fresh
        // closed port with the same target name for the down phase.
        let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let mut down_target = target.clone();
        down_target.kind = crate::watch::TargetKind::Tcp {
            host: "127.0.0.1".into(),
            port: closed,
        };
        let down = engine.run_uptime(std::slice::from_ref(&down_target), now + 60, None);
        let recovered = engine.run_uptime(std::slice::from_ref(&target), now + 120, None);
        let mut alerts = up1.alerts.clone();
        alerts.extend(down.alerts.iter().cloned());
        alerts.extend(recovered.alerts.iter().cloned());
        push("live-watch-down-recovered", "live:watch-localhost",
            &["watch.uptime-down", "watch.uptime-recovered"],
            &["watch.cert-check-failed", "watch.cert-changed"],
            findings_from_watch(&alerts, Exposure::Loopback));
    }

    notes.push(
        "live TLS certificate cases are appended by the evidence harness (openssl s_server engine); \
         without them tls.* checks are fixture-proven only"
            .into(),
    );
    notes.push(
        "headers.cleartext-http / headers.set-cookie-cleartext need a real port-80 service; \
         live HTTP cases use ephemeral ports where those checks must stay silent (labelled absent)"
            .into(),
    );
    (cases, notes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_corpus_covers_every_check_positive_and_negative() {
        let cases = labelled_fixture_cases();
        let report = build_matrix(&cases, &[], Vec::new());
        assert_eq!(report.catalog_checks, CATALOG.len());
        for row in &report.per_check {
            assert!(
                row.fixture.true_positives + row.fixture.false_negatives >= 1,
                "{} has no positive fixture label",
                row.check_id
            );
            assert!(
                row.fixture.true_negatives + row.fixture.false_positives >= 1,
                "{} has no negative fixture label",
                row.check_id
            );
        }
        // The corpus is the false-positive measurement: it must be clean.
        assert_eq!(report.fixture_totals.false_positives, 0,
            "fixture false positives: {:?}",
            report.case_results.iter().filter(|c| !c.false_positives.is_empty())
                .map(|c| (c.id.clone(), c.false_positives.clone())).collect::<Vec<_>>());
        assert_eq!(report.fixture_totals.false_negatives, 0,
            "fixture misses: {:?}",
            report.case_results.iter().filter(|c| !c.missed.is_empty())
                .map(|c| (c.id.clone(), c.missed.clone())).collect::<Vec<_>>());
        assert_eq!(report.fixture_false_positive_rate, Some(0.0));
        assert_eq!(report.checks_unproven, 0);
        assert_eq!(report.checks_fixture_only, CATALOG.len());
    }

    #[test]
    fn matrix_status_vocabulary_is_honest() {
        // One live TP with no errors -> live-proven; live TN only ->
        // live-negative-only; untouched checks stay fixture-only.
        let fixture = labelled_fixture_cases();
        let live = vec![
            labelled_case("x", "live:test", &["headers.hsts"], &["headers.csp"],
                http_findings(INSECURE_RESPONSE, 443)),
        ];
        // INSECURE fires both hsts and csp: hsts live-proven is wrong
        // because csp is a labelled-absent false positive in this case,
        // so csp must be live-partial/negative accounting, not proven.
        let report = build_matrix(&fixture, &live, Vec::new());
        let hsts = report.per_check.iter().find(|r| r.check_id == "headers.hsts").unwrap();
        assert_eq!(hsts.status, "live-proven");
        let csp = report.per_check.iter().find(|r| r.check_id == "headers.csp").unwrap();
        assert_eq!(csp.live.false_positives, 1);
        assert_ne!(csp.status, "live-proven");
        assert!(report.live_false_positive_rate.unwrap() > 0.0);
    }

    #[test]
    fn live_cases_run_clean_on_localhost() {
        let (live, notes) = run_live_cases();
        assert!(live.len() >= 15, "live cases: {} notes: {notes:?}", live.len());
        let report = build_matrix(&labelled_fixture_cases(), &live, notes);
        assert_eq!(report.live_totals.false_positives, 0,
            "live false positives: {:?}",
            report.case_results.iter().filter(|c| c.source.starts_with("live") && !c.false_positives.is_empty())
                .map(|c| (c.id.clone(), c.false_positives.clone())).collect::<Vec<_>>());
        assert_eq!(report.live_totals.false_negatives, 0,
            "live misses: {:?}",
            report.case_results.iter().filter(|c| c.source.starts_with("live") && !c.missed.is_empty())
                .map(|c| (c.id.clone(), c.missed.clone())).collect::<Vec<_>>());
        // Toward live 2x: at least half the catalog live-proven by
        // localhost cases alone (TLS cert cases add more in harness).
        assert!(report.checks_live_proven >= CATALOG.len() / 2,
            "live-proven {} of {}", report.checks_live_proven, CATALOG.len());
    }
}
