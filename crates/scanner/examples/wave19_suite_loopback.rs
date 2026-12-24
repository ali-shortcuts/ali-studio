//! Wave-19 scanner suite live proof, JSON only.
//!
//! Default: localhost multi-protocol services (HTTP, SSH banner,
//! SMTP banner, UDP echo, fake DNS resolver) scanned through the
//! production suite under loopback-only policy.
//!
//! With `--public`: one gentle check of example.com (polite timing,
//! ports 80/443, UDP 53, HTTP probe, DNS suite; no templates or
//! subdomain enumeration).
//!
//! Run: cargo run -j2 -p unified-scanner --example wave19_suite_loopback
//!      cargo run -j2 -p unified-scanner --example wave19_suite_loopback -- --public

use std::io::{Read, Write};
use std::net::{TcpListener, UdpSocket};
use unified_scanner::depth::TargetPolicy;
use unified_scanner::suite::{run_suite, SuiteOptions};

fn serve_tcp(listener: TcpListener, response: &'static [u8], read_first: bool) {
    std::thread::spawn(move || {
        for _ in 0..24 {
            let Ok((mut stream, _)) = listener.accept() else { break };
            if read_first {
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf);
                let request = String::from_utf8_lossy(&buf).into_owned();
                let body = if request.contains("/favicon.ico") {
                    "ICON".to_string()
                } else if request.contains("/robots.txt") {
                    "User-agent: *\nDisallow: /private\n".to_string()
                } else if request.contains("/.git/HEAD") {
                    "ref: refs/heads/main\n".to_string()
                } else {
                    "<html><head><title>Suite Local</title></head><body>hello</body></html>"
                        .to_string()
                };
                let _ = stream.write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nServer: nginx/1.25.4\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )
                    .as_bytes(),
                );
            } else {
                let _ = stream.write_all(response);
            }
        }
    });
}

fn main() {
    if std::env::args().any(|a| a == "--public") {
        let options = SuiteOptions {
            policy: TargetPolicy::NamedHost,
            timing_level: 2,
            ports: vec![80, 443],
            udp_ports: vec![53],
            ..Default::default()
        };
        match run_suite("example.com", &options) {
            Ok(report) => println!("{}", report.to_json().unwrap()),
            Err(e) => {
                println!("{}", serde_json::json!({"public_error": e, "all_ok": false}));
                std::process::exit(1);
            }
        }
        return;
    }

    let http = TcpListener::bind("127.0.0.1:0").unwrap();
    let http_port = http.local_addr().unwrap().port();
    serve_tcp(http, b"", true);
    let ssh = TcpListener::bind("127.0.0.1:0").unwrap();
    let ssh_port = ssh.local_addr().unwrap().port();
    serve_tcp(ssh, b"SSH-2.0-OpenSSH_9.6p1 Ubuntu-3ubuntu13\r\n", false);
    let smtp = TcpListener::bind("127.0.0.1:0").unwrap();
    let smtp_port = smtp.local_addr().unwrap().port();
    serve_tcp(smtp, b"220 mail.local ESMTP Postfix (Ubuntu)\r\n", false);

    let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
    let udp_port = udp.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let mut buf = [0u8; 512];
        if let Ok((n, from)) = udp.recv_from(&mut buf) {
            let _ = udp.connect(from);
            let _ = udp.send(&buf[..n]);
            for _ in 0..8 {
                match udp.recv(&mut buf) {
                    Ok(n) => { let _ = udp.send(&buf[..n]); }
                    Err(_) => break,
                }
            }
        }
    });

    let dns_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let dns_port = dns_socket.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let mut socket = dns_socket;
        let addr = socket.local_addr().unwrap();
        let mut buf = [0u8; 2048];
        loop {
            let Ok((n, from)) = socket.recv_from(&mut buf) else { break };
            let query = &buf[..n];
            if query.len() < 12 { continue; }
            let mut response = query.to_vec();
            response[2] = 0x81;
            response[3] = 0x80;
            let qtype = u16::from_be_bytes([query[query.len() - 4], query[query.len() - 3]]);
            let is_wildcard = String::from_utf8_lossy(query).contains("wildcard-probe");
            if qtype == 1 && !is_wildcard {
                response[6] = 0;
                response[7] = 1;
                response.extend_from_slice(&[0xC0, 0x0C, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 127, 0, 0, 1]);
            } else {
                response[6] = 0;
                response[7] = 0;
            }
            if socket.connect(from).is_ok() {
                let _ = socket.send(&response);
            }
            drop(socket);
            let mut rebound = None;
            for _ in 0..50 {
                match UdpSocket::bind(addr) {
                    Ok(s) => { rebound = Some(s); break; }
                    Err(_) => std::thread::sleep(std::time::Duration::from_millis(2)),
                }
            }
            match rebound {
                Some(s) => socket = s,
                None => break,
            }
        }
    });

    let options = SuiteOptions {
        policy: TargetPolicy::LoopbackOnly,
        ports: vec![http_port, ssh_port, smtp_port],
        udp_ports: vec![udp_port],
        http_url: Some(format!("http://127.0.0.1:{http_port}/")),
        resolver: format!("127.0.0.1:{dns_port}"),
        do_dns: false,
        do_templates: true,
        authorized: true,
        ..Default::default()
    };
    let report = run_suite("127.0.0.1", &options).expect("loopback suite must run");
    let dns = unified_scanner::suite::dns_suite(
        "suite.local",
        &format!("127.0.0.1:{dns_port}"),
        std::time::Duration::from_secs(2),
    );
    let http_ok = report
        .http
        .as_ref()
        .map(|h| h.status == Some(200) && h.title.as_deref() == Some("Suite Local"))
        .unwrap_or(false);
    let services: Vec<String> = report
        .services
        .iter()
        .map(|s| format!("{}:{}", s.port, s.identified_service))
        .collect();
    let all_ok = report.discovery.as_ref().map(|d| d.up).unwrap_or(false)
        && report.tcp.as_ref().map(|t| t.open_ports.len()) == Some(3)
        && report.udp.first().map(|u| u.state.as_str()) == Some("open")
        && http_ok
        && report
            .templates
            .iter()
            .any(|t| t.template_id == "exposure.git-head" && t.matched)
        && dns
            .records
            .iter()
            .any(|r| r.record_type == "A" && r.values == vec!["127.0.0.1".to_string()])
        && !dns.wildcard;
    println!(
        "{}",
        serde_json::json!({
            "all_ok": all_ok,
            "services": services,
            "dns_suite_local": dns,
            "suite": serde_json::from_str::<serde_json::Value>(&report.to_json().unwrap()).unwrap(),
        })
    );
    if !all_ok {
        std::process::exit(1);
    }
}

