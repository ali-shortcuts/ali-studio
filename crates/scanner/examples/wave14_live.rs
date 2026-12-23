//! Wave 14 live scanner scenario (local only, v0.1).
//!
//! Spins up two localhost HTTP targets in-process — one deliberately
//! insecure, one hardened — and runs the production audit
//! (`audit::audit_host` -> port scan + HTTP header/cookie audit ->
//! catalog findings -> risk score -> JSON/CSV/export report)
//! against each. No third-party host is contacted; DNS/TLS sections
//! are off because the target is loopback plain HTTP (stated in the
//! output, not hidden).
//!
//! Run: cargo run -j1 -p unified-scanner --example wave14_live
//! Exit code 0 only if every assertion holds. Prints one JSON object.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::Duration;
use unified_scanner::audit::{audit_host, AuditOptions};
use unified_scanner::catalog::{
    counts_by_category, counts_by_severity, findings_csv, findings_from_audit,
    findings_json, risk_score, summary_en, CATALOG,
};
use unified_scanner::export::RedactionLevel;

const BAD: &str = "HTTP/1.1 200 OK\r\n\
    Server: Apache/2.4.49 (Unix)\r\n\
    X-Powered-By: PHP/7.4.3\r\n\
    Access-Control-Allow-Origin: *\r\n\
    Access-Control-Allow-Credentials: true\r\n\
    Set-Cookie: session=abc123; Path=/\r\n\
    Content-Type: text/html\r\n\
    Content-Length: 2\r\n\
    Connection: close\r\n\r\nok";

const GOOD: &str = "HTTP/1.1 200 OK\r\n\
    Server: nginx\r\n\
    Strict-Transport-Security: max-age=31536000; includeSubDomains\r\n\
    Content-Security-Policy: default-src 'self'; frame-ancestors 'none'\r\n\
    X-Content-Type-Options: nosniff\r\n\
    X-Frame-Options: DENY\r\n\
    Referrer-Policy: strict-origin-when-cross-origin\r\n\
    Permissions-Policy: camera=(), microphone=(), geolocation=()\r\n\
    Cross-Origin-Opener-Policy: same-origin\r\n\
    Cross-Origin-Embedder-Policy: require-corp\r\n\
    Cross-Origin-Resource-Policy: same-origin\r\n\
    Cache-Control: no-store\r\n\
    Set-Cookie: session=abc123; Path=/; Secure; HttpOnly; SameSite=Lax\r\n\
    Content-Type: text/html\r\n\
    Content-Length: 2\r\n\
    Connection: close\r\n\r\nok";

fn serve(response: &'static str) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut s) = stream else { break };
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

fn audit(port: u16, closed: u16) -> (unified_scanner::audit::HostAudit, Vec<unified_scanner::catalog::Finding>) {
    let opts = AuditOptions {
        ports: vec![port, closed],
        timeout: Duration::from_secs(2),
        do_dns: false,
        do_tls: false,
        do_http: true,
        http_port: port,
        ..Default::default()
    };
    let audit = audit_host("127.0.0.1", &opts);
    let findings = findings_from_audit(&audit);
    (audit, findings)
}

fn main() {
    // A port that is closed: bind then drop.
    let closed = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let bad_port = serve(BAD);
    let good_port = serve(GOOD);
    std::thread::sleep(Duration::from_millis(100));

    let mut checks: Vec<(String, bool, String)> = Vec::new();
    let mut check = |name: &str, ok: bool, detail: String| {
        checks.push((name.to_string(), ok, detail));
    };

    let (bad_audit, bad) = audit(bad_port, closed);
    let bad_ids: Vec<&str> = bad.iter().map(|f| f.check_id.as_str()).collect();
    let expected_bad = [
        "headers.hsts", "headers.csp", "headers.x-content-type-options",
        "headers.framing", "headers.referrer-policy",
        "headers.permissions-policy", "headers.server-disclosure",
        "headers.cors-wildcard-credentials",
        "cookies.missing-secure", "cookies.missing-httponly",
        "ports.open",
    ];
    for id in expected_bad {
        check(&format!("bad_fires:{id}"), bad_ids.contains(&id),
            format!("findings={bad_ids:?}"));
    }
    // Port scan truth: target open, closed port not open.
    let ports = bad_audit.ports.as_ref().expect("port scan ran");
    let open: Vec<u16> = ports.open_ports.clone();
    check("bad_port_scan_truth", open == vec![bad_port],
        format!("open={open:?} bad_port={bad_port} closed={closed}"));
    check("bad_http_status", bad_audit.http.as_ref().map(|h| h.status) == Some(Some(200)),
        format!("http={:?}", bad_audit.http.as_ref().map(|h| h.status)));

    let (good_audit, good) = audit(good_port, closed);
    let good_ids: Vec<&str> = good.iter().map(|f| f.check_id.as_str()).collect();
    let forbidden_good = [
        "headers.hsts", "headers.csp", "headers.x-content-type-options",
        "headers.framing", "headers.referrer-policy",
        "headers.permissions-policy", "headers.coop",
        "headers.cors-wildcard", "headers.cors-wildcard-credentials",
        "headers.server-disclosure",
        "cookies.missing-secure", "cookies.missing-httponly",
    ];
    for id in forbidden_good {
        check(&format!("good_quiet:{id}"), !good_ids.contains(&id),
            format!("findings={good_ids:?}"));
    }

    let (bad_risk, good_risk) = (risk_score(&bad), risk_score(&good));
    check("risk_ordering", bad_risk > good_risk,
        format!("bad_risk={bad_risk} good_risk={good_risk}"));

    // Report generation: JSON + CSV + export schema, all parseable.
    let json = findings_json("127.0.0.1", &bad, RedactionLevel::Strict)
        .expect("findings json");
    let parsed: serde_json::Value = serde_json::from_str(&json).expect("json parses");
    let csv = findings_csv(&bad, RedactionLevel::Strict);
    let export = bad_audit.to_export("wave14-localhost", "wave14", "ports=loopback");
    let export_json = serde_json::to_value(&export).expect("export serializes");
    check("report_json_csv_export",
        parsed.is_object() && csv.lines().count() >= bad.len()
            && export_json["hosts"].as_array().map(|h| h.len()) == Some(1),
        format!("json_bytes={} csv_lines={} findings={}", json.len(), csv.lines().count(), bad.len()));
    // Cookie value must not leak into the strict-redacted report.
    check("report_redacts_cookie_value", !json.contains("abc123") && !csv.contains("abc123"),
        "session cookie value absent from JSON+CSV".into());
    check("catalog_size", CATALOG.len() == 86, format!("catalog={}", CATALOG.len()));

    let all_ok = checks.iter().all(|(_, ok, _)| *ok);
    let out = serde_json::json!({
        "scenario": "wave14 scanner live against in-process localhost targets (bad vs hardened)",
        "sections": {"dns": false, "tls": false, "http": true, "ports": true,
                     "note": "loopback plain-HTTP target; DNS/TLS off by design here"},
        "catalog_checks": CATALOG.len(),
        "bad_target": {"port": bad_port, "risk_score": bad_risk,
            "findings": bad.iter().map(|f| serde_json::json!({
                "id": f.check_id, "severity": f.severity.label_en(),
                "evidence": f.evidence})).collect::<Vec<_>>(),
            "by_category": counts_by_category(&bad),
            "by_severity": counts_by_severity(&bad),
            "summaries": bad_audit.summaries,
            "summary_en": summary_en("127.0.0.1", &bad)},
        "good_target": {"port": good_port, "risk_score": good_risk,
            "findings": good.iter().map(|f| serde_json::json!({
                "id": f.check_id, "severity": f.severity.label_en(),
                "evidence": f.evidence})).collect::<Vec<_>>(),
            "summaries": good_audit.summaries},
        "unproven_attached_to_report": bad_audit.unproven,
        "checks": checks.iter().map(|(n, ok, d)| serde_json::json!(
            {"name": n, "ok": ok, "detail": d})).collect::<Vec<_>>(),
        "all_ok": all_ok,
    });
    println!("{}", serde_json::to_string_pretty(&out).unwrap());
    std::process::exit(if all_ok { 0 } else { 1 });
}
