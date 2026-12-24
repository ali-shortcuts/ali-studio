//! Wave-19 scanner real-host loopback proof: a local HTTP server
//! disclosing CDN headers is audited through the production paths
//! (guarded host audit, HTTP audit, port probe) and CDN-edge
//! mapped from the collected facts. Loopback only — the guarded
//! audit refuses any non-loopback target before traffic.
//!
//! Run: cargo run -j2 -p unified-scanner --example wave19_loopback

use std::io::{Read, Write};
use std::time::Duration;
use unified_scanner::audit::AuditOptions;
use unified_scanner::depth::{audit_host_guarded, TargetPolicy};
use unified_scanner::http::audit_http;
use unified_scanner::plugins::{cdn_edge_mapping, fingerprint_headers};

fn main() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    // Serve several accepts: port scan probe + HTTP audits.
    std::thread::spawn(move || {
        for _ in 0..8 {
            let Ok((mut stream, _)) = listener.accept() else { break };
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\nServer: cloudflare\r\nCf-Ray: 8abc123-KBL\r\n\
                  Content-Encoding: br\r\nAlt-Svc: h3=\":443\"; ma=86400\r\n\
                  Strict-Transport-Security: max-age=31536000\r\n\
                  Content-Length: 2\r\nConnection: close\r\n\r\nok",
            );
        }
    });

    // Guarded audit refuses a public target before any traffic.
    let refused = audit_host_guarded(
        "example.com",
        &AuditOptions::default(),
        TargetPolicy::LoopbackOnly,
    )
    .is_err();

    let options = AuditOptions {
        ports: vec![port],
        do_dns: false,
        do_tls: false,
        do_http: true,
        http_port: port,
        ..Default::default()
    };
    let audit = audit_host_guarded("127.0.0.1", &options, TargetPolicy::LoopbackOnly)
        .expect("loopback audit must run");
    let http = audit_http("127.0.0.1", port, Duration::from_secs(3));
    let fingerprint = fingerprint_headers(None, &http.headers);
    let mapping = cdn_edge_mapping("127.0.0.1", &[], &["127.0.0.1".to_string()], &http.headers);
    // CNAME-side mapping (fixture chain, no DNS traffic).
    let cname_mapping = cdn_edge_mapping(
        "www.example.com",
        &["d111111abcdef8.cloudfront.net".to_string()],
        &["203.0.113.10".to_string(), "203.0.113.11".to_string()],
        &[("x-amz-cf-id".to_string(), "xyz".to_string())],
    );

    let all_ok = refused
        && audit.http.as_ref().map(|h| h.status) == Some(Some(200))
        && http.status == Some(200)
        && fingerprint.cdn_waf_tags == vec!["cloudflare".to_string()]
        && fingerprint.alt_svc_h3
        && mapping.providers == vec!["cloudflare".to_string()]
        && mapping.disclosed_pop.as_deref() == Some("KBL")
        && cname_mapping.providers == vec!["cloudfront".to_string()]
        && cname_mapping.confidence == "high";
    println!(
        "{}",
        serde_json::json!({
            "loopbackPort": port,
            "publicTargetRefused": refused,
            "auditHttpStatus": audit.http.as_ref().and_then(|h| h.status),
            "auditSummaries": audit.summaries,
            "fingerprint": fingerprint,
            "cdnEdge": mapping,
            "cdnEdgeCname": cname_mapping,
            "all_ok": all_ok,
        })
    );
    if !all_ok {
        std::process::exit(1);
    }
}
