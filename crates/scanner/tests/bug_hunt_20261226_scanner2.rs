//! Regression tests for the 2026-12-26 scanner bug-hunt cycle
//! (dns.rs / http.rs / portscan.rs only).

use std::io::{Read, Write};
use std::net::{TcpListener, UdpSocket};
use std::time::{Duration, Instant};

use unified_scanner::dns::{
    analyze_consistency, analyze_email_auth, build_query, parse_answers,
    spf_broad_sender_mechanism, udp_query, validate_hostname, RecordType,
    ResolverAnswer,
};
use unified_scanner::http::{audit_cookies, audit_http, audit_http_response};
use unified_scanner::portscan::{scan_ports, PortScanOptions};

/// One-answer response echoing the question, answer name = pointer.
fn response(rtype: u16, class: u16, rdata: &[u8], tail: &[u8]) -> Vec<u8> {
    let mut pkt = Vec::new();
    pkt.extend_from_slice(&7u16.to_be_bytes());
    pkt.extend_from_slice(&0x8180u16.to_be_bytes());
    pkt.extend_from_slice(&1u16.to_be_bytes()); // qd
    pkt.extend_from_slice(&1u16.to_be_bytes()); // an
    pkt.extend_from_slice(&[0, 0, 0, 0]);
    pkt.extend_from_slice(&[7]);
    pkt.extend_from_slice(b"example");
    pkt.extend_from_slice(&[4]);
    pkt.extend_from_slice(b"test");
    pkt.push(0);
    pkt.extend_from_slice(&rtype.to_be_bytes());
    pkt.extend_from_slice(&1u16.to_be_bytes());
    pkt.extend_from_slice(&[0xC0, 0x0C]);
    pkt.extend_from_slice(&rtype.to_be_bytes());
    pkt.extend_from_slice(&class.to_be_bytes());
    pkt.extend_from_slice(&300u32.to_be_bytes());
    pkt.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
    pkt.extend_from_slice(rdata);
    pkt.extend_from_slice(tail);
    pkt
}

#[test]
fn dns_malformed_rdata_is_error_not_empty_answer() {
    // A record with rdlen 3 is malformed, not "no addresses".
    assert!(parse_answers(&response(1, 1, &[192, 0, 2], &[]), 7, RecordType::A).is_err());
    // AAAA with rdlen 4 likewise.
    assert!(parse_answers(&response(28, 1, &[0, 0, 0, 1], &[]), 7, RecordType::Aaaa).is_err());
    // MX without a name, SRV too short, CAA with an empty tag.
    assert!(parse_answers(&response(15, 1, &[0, 10], &[]), 7, RecordType::Mx).is_err());
    assert!(parse_answers(&response(33, 1, &[0, 1, 0], &[]), 7, RecordType::Srv).is_err());
    assert!(parse_answers(&response(257, 1, &[0, 0, b'x'], &[]), 7, RecordType::Caa).is_err());
    // Non-IN class answer must not be collected as an IN address.
    let (addrs, _) = parse_answers(&response(1, 3, &[192, 0, 2, 1], &[]), 7, RecordType::A)
        .expect("non-IN answer is skipped, not fatal");
    assert!(addrs.is_empty(), "CH-class A record collected: {addrs:?}");
}

#[test]
fn dns_rdata_names_and_numbers_must_stay_inside_rdlen() {
    // CNAME rdata declares 2 bytes (label length 5 + 'a') but the
    // remaining label bytes sit AFTER the rdata, in what would be
    // the next record. Reading them invents a target.
    let pkt = response(5, 1, &[5, b'a'], b"lias\0");
    assert!(parse_answers(&pkt, 7, RecordType::Cname).is_err());
    // SOA rdata holds only mname+rname (two root labels); the five
    // numbers live after the rdata and must not be read.
    let pkt = response(6, 1, &[0, 0], &[0u8; 20]);
    assert!(parse_answers(&pkt, 7, RecordType::Soa).is_err());
    // A label containing '.' or a newline must not decode into a
    // string indistinguishable from extra labels / log lines.
    let mut rdata = vec![3];
    rdata.extend_from_slice(b"a.b");
    rdata.extend_from_slice(&[0xC0, 0x0C]);
    let (vals, _) = parse_answers(&response(5, 1, &rdata, &[]), 7, RecordType::Cname).unwrap();
    assert_ne!(vals, vec!["a.b.example.test".to_string()]);
    let mut rdata = vec![3];
    rdata.extend_from_slice(b"a\nb");
    rdata.extend_from_slice(&[0xC0, 0x0C]);
    let (vals, _) = parse_answers(&response(5, 1, &rdata, &[]), 7, RecordType::Cname).unwrap();
    assert!(!vals[0].contains('\n'), "raw newline in decoded name: {:?}", vals[0]);
}

#[test]
fn dns_hostname_rejects_double_trailing_dot_and_numeric_shorthand() {
    assert!(validate_hostname("example.com..").is_err());
    assert!(validate_hostname("12345").is_err());
    assert_eq!(validate_hostname("example.com.").unwrap(), "example.com");
}

fn answer(id: &str, addrs: &[&str]) -> ResolverAnswer {
    ResolverAnswer {
        resolver_id: id.into(),
        source: "udp".into(),
        addresses: addrs.iter().map(|s| s.to_string()).collect(),
        rtt_ms: 1,
        rtt_us: 1000,
        error: None,
    }
}

#[test]
fn dns_duplicate_resolver_does_not_prove_consistency() {
    let c = analyze_consistency(
        "example.test",
        vec![
            answer("udp:1.1.1.1", &["192.0.2.1"]),
            answer("udp:1.1.1.1", &["192.0.2.1"]),
        ],
    );
    assert_eq!(c.answering_resolvers, 1);
    assert!(!c.consistent);
}

#[test]
fn dns_dmarc_policy_spaces_and_spf_family_mismatch() {
    let auth = analyze_email_auth(
        "example.test",
        &["v=spf1 -all".into()],
        &["v=DMARC1; p = reject ; pct=50".into()],
        vec![],
        true,
    );
    assert_eq!(auth.dmarc_policy.as_deref(), Some("reject"));
    // Address family must match the mechanism name.
    assert!(spf_broad_sender_mechanism("v=spf1 ip4:::/0 -all").is_none());
    assert!(spf_broad_sender_mechanism("v=spf1 ip6:0.0.0.0/0 -all").is_none());
    assert!(spf_broad_sender_mechanism("v=spf1 ip6:::/0 -all").is_some());
}

#[test]
fn dns_udp_ignores_stray_wrong_id_packet() {
    let probe = UdpSocket::bind("127.0.0.1:0").unwrap();
    if probe.send_to(b"probe", "127.0.0.1:9").is_err() {
        eprintln!("skipping: UDP send unavailable in this sandbox");
        return;
    }
    let server = UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = server.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        let mut buf = [0u8; 512];
        if let Ok((n, peer)) = server.recv_from(&mut buf) {
            let query = &buf[..n];
            let build = |id_delta: u16| {
                let mut resp = Vec::new();
                let id = u16::from_be_bytes([query[0], query[1]]).wrapping_add(id_delta);
                resp.extend_from_slice(&id.to_be_bytes());
                resp.extend_from_slice(&0x8180u16.to_be_bytes());
                resp.extend_from_slice(&1u16.to_be_bytes());
                resp.extend_from_slice(&1u16.to_be_bytes());
                resp.extend_from_slice(&[0; 4]);
                resp.extend_from_slice(&query[12..]);
                resp.extend_from_slice(&[0xC0, 0x0C]);
                resp.extend_from_slice(&1u16.to_be_bytes());
                resp.extend_from_slice(&1u16.to_be_bytes());
                resp.extend_from_slice(&300u32.to_be_bytes());
                resp.extend_from_slice(&4u16.to_be_bytes());
                resp.extend_from_slice(&[203, 0, 113, 7]);
                resp
            };
            // Stray packet with a wrong id first, then the real one.
            let _ = server.send_to(&build(1), peer);
            std::thread::sleep(Duration::from_millis(80));
            let _ = server.send_to(&build(0), peer);
        }
    });
    let ans = udp_query("example.test", &addr, RecordType::A, Duration::from_secs(2));
    assert_eq!(ans.addresses, vec!["203.0.113.7"], "error: {:?}", ans.error);
    let _ = build_query("example.test", RecordType::A, 1).unwrap();
}

#[test]
fn http_cookie_expires_overflow_and_impossible_day() {
    let raw = "HTTP/1.1 200 OK\r\n\
        Set-Cookie: huge=1; Secure; HttpOnly; SameSite=Lax; Expires=Wed, 21 Oct 999999999999 07:28:00 GMT\r\n\
        Set-Cookie: feb31=1; Secure; HttpOnly; SameSite=Lax; Expires=Sun, 31 Feb 2099 07:28:00 GMT\r\n\
        \r\n";
    let cookies = audit_cookies(raw);
    assert_eq!(cookies.len(), 2);
    assert_eq!(cookies[0].max_age_secs, None, "absurd year must not wrap/panic");
    assert_eq!(cookies[1].max_age_secs, None, "31 Feb is not a date");
    assert!(cookies[0].expires_present && cookies[1].expires_present);
}

#[test]
fn http_folded_line_is_not_a_header_and_cookie_attr_edges() {
    // A folded continuation line is part of the previous header,
    // never a Set-Cookie/Server of its own.
    let raw = "HTTP/1.1 200 OK\r\nX-Note: hello\r\n Set-Cookie: evil=1\r\n\
               X-Other: a\r\n Server: evil\r\n\r\n";
    assert!(audit_cookies(raw).is_empty());
    let audit = audit_http_response("example.test", 80, raw, 1);
    assert_eq!(audit.server, None);
    // 304 is not a redirect; its Location is not a redirect target.
    let audit = audit_http_response(
        "example.test", 80,
        "HTTP/1.1 304 Not Modified\r\nLocation: https://example.test/x\r\n\r\n", 1);
    assert_eq!(audit.redirect_location, None);
    // Invalid SameSite value is an issue; an invalid later
    // duplicate attribute does not erase a valid earlier one.
    let raw = "HTTP/1.1 200 OK\r\n\
        Set-Cookie: a=1; Secure; HttpOnly; SameSite=Banana\r\n\
        Set-Cookie: b=1; Secure; HttpOnly; SameSite=Lax; Max-Age=3600; Max-Age=banana\r\n\
        \r\n";
    let cookies = audit_cookies(raw);
    assert!(
        cookies[0].issues.iter().any(|i| i.contains("SameSite")),
        "invalid SameSite not flagged: {:?}", cookies[0].issues
    );
    assert_eq!(cookies[1].max_age_secs, Some(3600));
}

#[test]
fn http_and_portscan_bracketed_ipv6_and_port_zero() {
    let listener = TcpListener::bind("[::1]:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        // Two accepts: one HTTP audit, one port scan probe.
        for _ in 0..2 {
            if let Ok((mut s, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = s.set_read_timeout(Some(Duration::from_millis(800)));
                let _ = s.read(&mut buf);
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nServer: v6\r\n\r\n");
            }
        }
    });
    let audit = audit_http("[::1]", port, Duration::from_secs(2));
    assert_eq!(audit.status, Some(200), "error: {:?}", audit.error);
    let report = scan_ports(
        "[::1]",
        &[port],
        &PortScanOptions { timeout: Duration::from_secs(2), ..Default::default() },
    )
    .expect("bracketed IPv6 scan");
    assert_eq!(report.open_ports, vec![port]);
    // Port 0 is not a scannable/auditable port.
    assert!(scan_ports("127.0.0.1", &[0], &PortScanOptions::default()).is_err());
    let audit = audit_http("127.0.0.1", 0, Duration::from_millis(500));
    assert!(
        audit.error.as_deref().unwrap_or("").contains("invalid port"),
        "port 0 error: {:?}", audit.error
    );
}

#[test]
fn portscan_rate_limit_paces_starts_not_just_chunks() {
    let closed: Vec<u16> = (0..4)
        .map(|_| TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port())
        .collect();
    let started = Instant::now();
    let report = scan_ports(
        "127.0.0.1",
        &closed,
        &PortScanOptions {
            concurrency: 4,
            timeout: Duration::from_millis(200),
            rate_limit_per_sec: Some(5),
            grab_banner: false,
        },
    )
    .unwrap();
    assert_eq!(report.ports.len(), 4);
    // 4 starts at 5/sec: last start at >= 600ms.
    assert!(
        started.elapsed() >= Duration::from_millis(550),
        "rate limit burst: all starts at once, elapsed {:?}",
        started.elapsed()
    );
}
