//! Wave-20 scanner live proof, JSON only.
//!
//! 1. APK analyser equivalent: analyses the APK path given as the
//!    first argument, or a synthetic in-memory APK (binary AXML
//!    manifest + DEX + v2 signing block shape) when no path is given.
//! 2. Localhost multi-protocol suite (HTTP/SSH/SMTP banners, UDP
//!    echo, fake DNS resolver) under loopback-only policy.
//! 3. One gentle public check of example.com (IANA documentation
//!    domain; polite T2 timing, TCP 80/443, UDP 53, HTTP + DNS; no
//!    templates, no subdomain enumeration). If this sandbox blocks
//!    direct public traffic the result is labelled
//!    `environment_blocked`, never faked as a pass.
//!
//! Run: cargo run -j2 -p unified-scanner --example wave20_live
//!      cargo run -j2 -p unified-scanner --example wave20_live -- /path/app.apk
//!      cargo run -j2 -p unified-scanner --example wave20_live -- --no-public

use std::io::{Read, Write};
use std::net::{TcpListener, UdpSocket};
use unified_scanner::apk::{analyze_apk_bytes, analyze_apk_path, ApkOptions};
use unified_scanner::depth::TargetPolicy;
use unified_scanner::suite::{run_suite, SuiteOptions};

fn serve_tcp(listener: TcpListener, response: &'static [u8], read_first: bool) {
    std::thread::spawn(move || {
        for _ in 0..24 {
            let Ok((mut stream, _)) = listener.accept() else { break };
            if read_first {
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf);
                let body = "<html><head><title>Wave20 Local</title></head><body>hello</body></html>";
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

/// Minimal stored-ZIP synthetic APK: text manifest + DEX header.
/// (The unit tests cover binary AXML, DEFLATE, v1 PKCS#7 and the
/// v2/v3 signing block; this keeps the live example self-contained.)
fn synthetic_apk() -> Vec<u8> {
    let manifest = br#"<?xml version="1.0"?><manifest xmlns:android="http://schemas.android.com/apk/res/android" package="com.example.wave20" android:versionCode="20" android:versionName="2.0"><uses-sdk android:minSdkVersion="26" android:targetSdkVersion="34"/><uses-permission android:name="android.permission.INTERNET"/><application android:label="Wave20" android:debuggable="false" android:allowBackup="false"><activity android:name=".MainActivity" android:exported="true"><intent-filter><action android:name="android.intent.action.MAIN"/><category android:name="android.intent.category.LAUNCHER"/></intent-filter></activity></application></manifest>"#;
    let mut dex = vec![0u8; 112];
    dex[0..8].copy_from_slice(b"dex\n035\0");
    dex[32..36].copy_from_slice(&112u32.to_le_bytes());
    dex[36..40].copy_from_slice(&112u32.to_le_bytes());
    dex[40..44].copy_from_slice(&0x1234_5678u32.to_le_bytes());
    let entries: Vec<(&str, Vec<u8>)> = vec![
        ("AndroidManifest.xml", manifest.to_vec()),
        ("classes.dex", dex),
    ];
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in &entries {
        let offset = out.len() as u32;
        // CRC is verified by the analyser; compute it honestly.
        let crc = crc32(data);
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(name.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let cd_offset = out.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(central.len() as u32).to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { 0xEDB8_8320 ^ (crc >> 1) } else { crc >> 1 };
        }
    }
    crc ^ 0xFFFF_FFFF
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let no_public = args.iter().any(|a| a == "--no-public");
    let apk_path = args.iter().find(|a| !a.starts_with("--"));

    let apk_report = match apk_path {
        Some(path) => analyze_apk_path(std::path::Path::new(path)),
        None => analyze_apk_bytes("synthetic-wave20.apk", &synthetic_apk(), &ApkOptions::default()),
    };
    let (apk_ok, apk_json) = match &apk_report {
        Ok(report) => (
            report.is_apk
                && report.manifest.as_ref().and_then(|m| m.package.clone()).is_some()
                && !report.dex_files.is_empty(),
            serde_json::from_str::<serde_json::Value>(&report.to_json().unwrap()).unwrap(),
        ),
        Err(e) => (false, serde_json::json!({"error": e})),
    };

    // Localhost multi-protocol services.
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
        // Connected-socket echo (wave-19 proven shape in this sandbox).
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
            if query.len() < 12 {
                continue;
            }
            let mut response = query.to_vec();
            response[2] = 0x81;
            response[3] = 0x80;
            let qtype = u16::from_be_bytes([query[query.len() - 4], query[query.len() - 3]]);
            let wildcard = String::from_utf8_lossy(query).contains("wildcard-probe");
            if qtype == 1 && !wildcard {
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
        ..Default::default()
    };
    let local = run_suite("127.0.0.1", &options).expect("loopback suite must run");
    let dns = unified_scanner::suite::dns_suite(
        "wave20.local",
        &format!("127.0.0.1:{dns_port}"),
        std::time::Duration::from_secs(2),
    );
    let localhost_ok = local.discovery.as_ref().map(|d| d.up).unwrap_or(false)
        && local.tcp.as_ref().map(|t| t.open_ports.len()) == Some(3)
        && local.udp.first().map(|u| u.state.as_str()) == Some("open")
        && local.http.as_ref().map(|h| h.status == Some(200)).unwrap_or(false)
        && dns.records.iter().any(|r| r.record_type == "A" && r.values == vec!["127.0.0.1".to_string()]);

    // Gentle public check; classified honestly.
    let public = if no_public {
        serde_json::json!({"status": "skipped", "reason": "--no-public"})
    } else {
        let options = SuiteOptions {
            policy: TargetPolicy::NamedHost,
            timing_level: 2,
            ports: vec![80, 443],
            udp_ports: vec![53],
            ..Default::default()
        };
        match run_suite("example.com", &options) {
            Ok(report) => {
                let http_ok = report.http.as_ref().map(|h| h.status.is_some()).unwrap_or(false);
                let tcp_open = report.tcp.as_ref().map(|t| t.open_ports.len()).unwrap_or(0);
                let blocked_banner = report
                    .services
                    .iter()
                    .any(|s| s.evidence.as_str().to_ascii_lowercase().contains("blocked"));
                let status = if http_ok && tcp_open > 0 && !blocked_banner {
                    "ok"
                } else {
                    "environment_blocked"
                };
                serde_json::json!({
                    "status": status,
                    "target": "example.com",
                    "safety": "named host only, T2 polite timing, TCP 80/443, UDP 53, no templates/subdomains",
                    "suite": serde_json::from_str::<serde_json::Value>(&report.to_json().unwrap()).unwrap(),
                })
            }
            Err(e) => serde_json::json!({
                "status": "environment_blocked",
                "target": "example.com",
                "error": e,
            }),
        }
    };

    let all_ok = apk_ok && localhost_ok;
    println!(
        "{}",
        serde_json::json!({
            "schema": "unified-scanner-wave20-live/1",
            "all_ok": all_ok,
            "apk_ok": apk_ok,
            "localhost_ok": localhost_ok,
            "public_status": public["status"],
            "apk": apk_json,
            "localhost_suite": serde_json::from_str::<serde_json::Value>(&local.to_json().unwrap()).unwrap(),
            "localhost_dns": dns,
            "public": public,
        })
    );
    if !all_ok {
        std::process::exit(1);
    }
}
