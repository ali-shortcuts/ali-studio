//! Wave 16 lane G scanner evidence harness (local only, v0.1).
//! Usage: wave16_live_matrix <output_json>
//!
//! Builds the per-check live matrix: labelled fixture corpus +
//! localhost live cases (`live_matrix::run_live_cases`) + live TLS
//! cases against openssl `s_server` (engine-labelled; certificates
//! generated locally with openssl, no third-party host contacted)
//! + a real port-80 cleartext case + watch cert-failed/changed.
//! Exit 0 only if fixture and live false positives and false
//! negatives are all zero. Prints the summary counts.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use unified_scanner::catalog::{findings_from_http, findings_from_ports, findings_from_tls, findings_from_watch, Exposure};
use unified_scanner::http::audit_http;
use unified_scanner::live_matrix::{
    build_matrix, labelled_case, labelled_fixture_cases, run_live_cases, LabelledCase,
};
use unified_scanner::portscan::{scan_ports, PortScanOptions, PortState};
use unified_scanner::tls::{inspect_tls, inspect_tls_at};
use unified_scanner::watch::WatchEngine;

fn run(cmd: &mut Command, what: &str) {
    let out = cmd.output().unwrap_or_else(|e| panic!("{what}: cannot run: {e}"));
    assert!(
        out.status.success(),
        "{what} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn openssl(dir: &Path, args: &[&str], what: &str) {
    run(
        Command::new("openssl").args(args).current_dir(dir),
        what,
    );
}

/// Self-signed cert: name, subject CN, SAN ext (optional), days, key bits.
fn self_signed(dir: &Path, name: &str, cn: &str, san: Option<&str>, days: u32, bits: u32, extra_ext: &[&str]) {
    let key = format!("{name}-key.pem");
    let cert = format!("{name}.pem");
    let mut args: Vec<String> = vec![
        "req".into(), "-x509".into(), "-newkey".into(), format!("rsa:{bits}"),
        "-keyout".into(), key, "-out".into(), cert,
        "-days".into(), days.to_string(), "-nodes".into(),
        "-subj".into(), format!("/CN={cn}"),
    ];
    if let Some(san) = san {
        args.push("-addext".into());
        args.push(format!("subjectAltName={san}"));
    }
    for ext in extra_ext {
        args.push("-addext".into());
        args.push(ext.to_string());
    }
    let arg_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    openssl(dir, &arg_refs, &format!("self-signed {name}"));
}

/// CA + signed leaf. `leaf_ext` lines go into an extfile.
fn ca_signed(dir: &Path, ca: &str, leaf: &str, cn: &str, leaf_ext: &str, days: u32, digest: &str) {
    // CA (created once per name).
    if !dir.join(format!("{ca}.pem")).exists() {
        openssl(dir, &[
            "req", "-x509", "-newkey", "rsa:2048",
            "-keyout", &format!("{ca}-key.pem"), "-out", &format!("{ca}.pem"),
            "-days", "365", "-nodes", "-subj", &format!("/CN={ca}"),
            "-addext", "basicConstraints=critical,CA:true",
            "-addext", "keyUsage=critical,keyCertSign,cRLSign",
        ], "create CA");
    }
    openssl(dir, &[
        "req", "-newkey", "rsa:2048",
        "-keyout", &format!("{leaf}-key.pem"), "-out", &format!("{leaf}.csr"),
        "-nodes", "-subj", &format!("/CN={cn}"),
    ], "leaf csr");
    let ext_path = dir.join(format!("{leaf}.ext"));
    std::fs::write(&ext_path, leaf_ext).unwrap();
    openssl(dir, &[
        "x509", "-req", "-in", &format!("{leaf}.csr"),
        "-CA", &format!("{ca}.pem"), "-CAkey", &format!("{ca}-key.pem"),
        "-CAcreateserial", "-out", &format!("{leaf}.pem"),
        "-days", &days.to_string(), digest,
        "-extfile", &format!("{leaf}.ext"),
    ], "sign leaf");
}

struct Server {
    child: Child,
    port: u16,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Start openssl s_server on a free loopback port with extra args.
fn tls_server(dir: &Path, cert: &str, key: &str, extra: &[&str]) -> Server {
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let mut cmd = Command::new("openssl");
    cmd.args(["s_server", "-accept", &format!("127.0.0.1:{port}"),
              "-cert", cert, "-key", key, "-www"])
        .args(extra)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let child = cmd.spawn().expect("spawn openssl s_server");
    // Wait until the port accepts.
    for _ in 0..50 {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Server { child, port }
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

fn main() {
    let out_path = PathBuf::from(
        std::env::args().nth(1).expect("usage: wave16_live_matrix <output_json>"),
    );
    // Work dir beside the output (not /tmp: small tmpfs fills under
    // parallel lanes); removed at the end.
    let dir = out_path.parent().map(|p| p.join(".wave16-tls-work"))
        .unwrap_or_else(|| PathBuf::from(".wave16-tls-work"));
    std::fs::create_dir_all(&dir).unwrap();
    let timeout = Duration::from_secs(3);
    let mut notes: Vec<String> = Vec::new();
    let mut live: Vec<LabelledCase> = Vec::new();
    let mut push = |id: &str, present: &[&str], absent: &[&str], findings: Vec<unified_scanner::catalog::Finding>| {
        live.push(labelled_case(id, "live:tls-openssl-localhost", present, absent, findings));
    };

    // --- certificates (openssl engine, local only) ---
    self_signed(&dir, "mismatch", "other.example.test",
        Some("DNS:other.example.test"), 90, 2048, &[]);
    self_signed(&dir, "wildcard-weak", "wildcard.example.test",
        Some("DNS:*.example.test"), 800, 1024, &[]);
    self_signed(&dir, "nosan", "nosan.example.test", None, 90, 2048, &[]);
    ca_signed(&dir, "wave16-ca", "good-leaf", "127.0.0.1",
        "subjectAltName=IP:127.0.0.1\nextendedKeyUsage=serverAuth\nbasicConstraints=CA:false\n",
        90, "-sha256");
    ca_signed(&dir, "wave16-ca", "ca-leaf", "127.0.0.1",
        "subjectAltName=IP:127.0.0.1\nbasicConstraints=critical,CA:true\n",
        90, "-sha256");
    ca_signed(&dir, "wave16-ca", "eku-leaf", "127.0.0.1",
        "subjectAltName=IP:127.0.0.1\nextendedKeyUsage=clientAuth\n",
        90, "-sha256");
    ca_signed(&dir, "wave16-ca", "ku-leaf", "127.0.0.1",
        "subjectAltName=IP:127.0.0.1\nextendedKeyUsage=serverAuth\nkeyUsage=critical,keyCertSign,cRLSign\nbasicConstraints=CA:false\n",
        90, "-sha256");
    // SHA-1 signed leaf (weak signature); openssl may refuse at the
    // default security level, then the check stays fixture-only.
    let sha1_ok = {
        let ext = "subjectAltName=IP:127.0.0.1\n";
        std::fs::write(dir.join("sha1-leaf.ext"), ext).unwrap();
        let csr = Command::new("openssl")
            .args(["req", "-newkey", "rsa:2048", "-keyout", "sha1-leaf-key.pem",
                   "-out", "sha1-leaf.csr", "-nodes", "-subj", "/CN=127.0.0.1"])
            .current_dir(&dir).output().unwrap();
        csr.status.success() && Command::new("openssl")
            .args(["x509", "-req", "-in", "sha1-leaf.csr",
                   "-CA", "wave16-ca.pem", "-CAkey", "wave16-ca-key.pem",
                   "-CAcreateserial", "-out", "sha1-leaf.pem",
                   "-days", "90", "-sha1", "-extfile", "sha1-leaf.ext"])
            .current_dir(&dir).output().unwrap().status.success()
    };

    // 1. Self-signed SAN mismatch, TLS 1.2 only.
    {
        let server = tls_server(&dir, "mismatch.pem", "mismatch-key.pem", &["-tls1_2"]);
        let insp = inspect_tls("127.0.0.1", server.port, timeout);
        push("live-tls-self-signed-mismatch-no-tls13",
            &["tls.san-mismatch", "tls.self-signed", "tls.chain-unverified", "tls.no-tls13"],
            &["tls.expired", "tls.no-san", "tls.weak-key", "tls.long-validity",
              "tls.wildcard", "tls.no-certificate"],
            findings_from_tls(&insp, Exposure::Loopback));
        // Time-shifted inspections of the same live certificate:
        // expired / not-yet-valid / expiring-soon are validity
        // verdicts at a stated `now`, via the production API.
        let future = inspect_tls_at("127.0.0.1", server.port, timeout, now_unix() + 200 * 86_400);
        push("live-tls-expired-time-shifted",
            &["tls.expired"], &["tls.not-yet-valid", "tls.expiring-soon"],
            findings_from_tls(&future, Exposure::Loopback));
        let past = inspect_tls_at("127.0.0.1", server.port, timeout, now_unix() - 10 * 86_400);
        push("live-tls-not-yet-valid-time-shifted",
            &["tls.not-yet-valid"], &["tls.expired"],
            findings_from_tls(&past, Exposure::Loopback));
        let soon = inspect_tls_at("127.0.0.1", server.port, timeout, now_unix() + 85 * 86_400);
        push("live-tls-expiring-soon-time-shifted",
            &["tls.expiring-soon"], &["tls.expired", "tls.not-yet-valid"],
            findings_from_tls(&soon, Exposure::Loopback));
    }

    // 2. Wildcard + weak key + long validity.
    {
        let server = tls_server(&dir, "wildcard-weak.pem", "wildcard-weak-key.pem",
            &["-tls1_2", "-cipher", "DEFAULT:@SECLEVEL=0"]);
        let insp = inspect_tls("127.0.0.1", server.port, timeout);
        push("live-tls-wildcard-weak-key-long-validity",
            &["tls.wildcard", "tls.weak-key", "tls.long-validity", "tls.self-signed"],
            &["tls.no-san", "tls.expired"],
            findings_from_tls(&insp, Exposure::Loopback));
    }

    // 3. No SAN (CN only).
    {
        let server = tls_server(&dir, "nosan.pem", "nosan-key.pem", &[]);
        let insp = inspect_tls("127.0.0.1", server.port, timeout);
        push("live-tls-no-san",
            &["tls.no-san"], &["tls.wildcard"],
            findings_from_tls(&insp, Exposure::Loopback));
    }

    // 4. Good CA-signed leaf + full chain: negative for almost all.
    {
        let server = tls_server(&dir, "good-leaf.pem", "good-leaf-key.pem",
            &["-cert_chain", "wave16-ca.pem"]);
        let insp = inspect_tls("127.0.0.1", server.port, timeout);
        push("live-tls-good-chain",
            &["tls.chain-unverified"],
            &["tls.expired", "tls.not-yet-valid", "tls.expiring-soon", "tls.san-mismatch",
              "tls.self-signed", "tls.no-certificate", "tls.no-tls13", "tls.weak-cipher",
              "tls.chain-broken", "tls.chain-incomplete", "tls.intermediate-not-ca",
              "tls.old-protocol", "tls.no-forward-secrecy", "tls.weak-signature",
              "tls.long-validity", "tls.wildcard", "tls.ca-leaf", "tls.no-san",
              "tls.weak-key", "tls.eku-not-serverauth", "tls.chain-cert-expired",
              "tls.key-usage-not-server"],
            findings_from_tls(&insp, Exposure::Loopback));
        // Chain cert expired under time shift (leaf expires too).
        let future = inspect_tls_at("127.0.0.1", server.port, timeout, now_unix() + 400 * 86_400);
        push("live-tls-chain-cert-expired-time-shifted",
            &["tls.chain-cert-expired", "tls.expired"], &[],
            findings_from_tls(&future, Exposure::Loopback));
    }

    // 5. CA-flag leaf presented without its issuer: ca-leaf +
    //    incomplete chain.
    {
        let server = tls_server(&dir, "ca-leaf.pem", "ca-leaf-key.pem", &[]);
        let insp = inspect_tls("127.0.0.1", server.port, timeout);
        push("live-tls-ca-leaf-incomplete-chain",
            &["tls.ca-leaf", "tls.chain-incomplete"],
            &["tls.self-signed", "tls.san-mismatch"],
            findings_from_tls(&insp, Exposure::Loopback));
    }

    // 6. EKU without serverAuth.
    {
        let server = tls_server(&dir, "eku-leaf.pem", "eku-leaf-key.pem",
            &["-cert_chain", "wave16-ca.pem"]);
        let insp = inspect_tls("127.0.0.1", server.port, timeout);
        push("live-tls-eku-not-serverauth",
            &["tls.eku-not-serverauth"], &["tls.san-mismatch", "tls.self-signed"],
            findings_from_tls(&insp, Exposure::Loopback));
    }

    // 6b. Wave 16: KeyUsage without digitalSignature/keyEncipherment.
    {
        let server = tls_server(&dir, "ku-leaf.pem", "ku-leaf-key.pem",
            &["-cert_chain", "wave16-ca.pem"]);
        let insp = inspect_tls("127.0.0.1", server.port, timeout);
        push("live-tls-key-usage-not-server",
            &["tls.key-usage-not-server"],
            &["tls.san-mismatch", "tls.self-signed", "tls.eku-not-serverauth",
              "tls.no-san", "tls.weak-key"],
            findings_from_tls(&insp, Exposure::Loopback));
    }

    // 7. Broken chain: leaf + a non-CA leaf certificate as chain
    //    (openssl self-signed defaults are CA:TRUE, so use the
    //    explicit CA:false leaf).
    {
        let server = tls_server(&dir, "good-leaf.pem", "good-leaf-key.pem",
            &["-cert_chain", "good-leaf.pem"]);
        let insp = inspect_tls("127.0.0.1", server.port, timeout);
        push("live-tls-chain-broken-intermediate-not-ca",
            &["tls.chain-broken", "tls.intermediate-not-ca"],
            &["tls.san-mismatch"],
            findings_from_tls(&insp, Exposure::Loopback));
    }

    // 8. SHA-1 signature (when openssl allows creating it).
    if sha1_ok {
        let server = tls_server(&dir, "sha1-leaf.pem", "sha1-leaf-key.pem",
            &["-cert_chain", "wave16-ca.pem", "-tls1_2", "-cipher", "DEFAULT:@SECLEVEL=0"]);
        let insp = inspect_tls("127.0.0.1", server.port, timeout);
        push("live-tls-weak-signature-sha1",
            &["tls.weak-signature"], &["tls.san-mismatch"],
            findings_from_tls(&insp, Exposure::Loopback));
    } else {
        notes.push("openssl refused SHA-1 leaf at this security level; tls.weak-signature stays fixture-proven".into());
    }

    // 9. Old protocol + static-RSA cipher (no forward secrecy).
    {
        let server = tls_server(&dir, "good-leaf.pem", "good-leaf-key.pem",
            &["-tls1_1", "-cipher", "AES128-SHA:@SECLEVEL=0"]);
        let insp = inspect_tls("127.0.0.1", server.port, timeout);
        if insp.certificate.is_some() {
            push("live-tls-old-protocol-no-forward-secrecy",
                &["tls.old-protocol", "tls.no-forward-secrecy"],
                &["tls.weak-cipher"],
                findings_from_tls(&insp, Exposure::Loopback));
        } else {
            notes.push(format!(
                "TLS 1.1 static-RSA server not inspectable here (error={:?}); tls.old-protocol/no-forward-secrecy stay fixture-proven",
                insp.error
            ));
        }
    }
    notes.push("tls.weak-cipher: RC4/DES/NULL ciphers are compiled out of this openssl; stays fixture-proven".into());

    // 10. No certificate: plain TCP garbage instead of TLS.
    {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut s) = stream else { break };
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf);
                let _ = s.write_all(b"HELLO not tls\r\n");
            }
        });
        let insp = inspect_tls("127.0.0.1", port, timeout);
        push("live-tls-no-certificate",
            &["tls.no-certificate"], &["tls.expired", "tls.chain-unverified"],
            findings_from_tls(&insp, Exposure::Loopback));

        // Watch cert check against the same garbage port.
        let mut engine = WatchEngine::new();
        let (_insp, alerts) = engine.check_cert_live("127.0.0.1", port, timeout);
        live.push(labelled_case("live-watch-cert-check-failed", "live:watch-localhost",
            &["watch.cert-check-failed"], &["watch.uptime-down"],
            findings_from_watch(&alerts, Exposure::Loopback)));
    }

    // 11. Watch cert changed: same port, issuer swaps between checks.
    {
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let mut engine = WatchEngine::new();
        let start_on = |cert: &str, key: &str| -> Child {
            let child = Command::new("openssl")
                .args(["s_server", "-accept", &format!("127.0.0.1:{port}"),
                       "-cert", cert, "-key", key, "-www"])
                .current_dir(&dir)
                .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
                .spawn().expect("spawn s_server");
            for _ in 0..50 {
                if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            child
        };
        let mut first = start_on("mismatch.pem", "mismatch-key.pem");
        let (_i, alerts1) = engine.check_cert_live("127.0.0.1", port, timeout);
        let _ = first.kill();
        let _ = first.wait();
        std::thread::sleep(Duration::from_millis(300));
        let mut second = start_on("good-leaf.pem", "good-leaf-key.pem");
        let (_i, alerts2) = engine.check_cert_live("127.0.0.1", port, timeout);
        let _ = second.kill();
        let _ = second.wait();
        let mut alerts = alerts1;
        alerts.extend(alerts2);
        live.push(labelled_case("live-watch-cert-changed", "live:watch-localhost",
            &["watch.cert-changed"], &["watch.cert-check-failed"],
            findings_from_watch(&alerts, Exposure::Loopback)));
    }

    // 12. Real port 80 cleartext (binds only with privilege/free port).
    match TcpListener::bind(("127.0.0.1", 80)) {
        Ok(listener) => {
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut s) = stream else { break };
                    std::thread::spawn(move || {
                        let mut buf = [0u8; 4096];
                        let _ = s.read(&mut buf);
                        let _ = s.write_all(
                            b"HTTP/1.1 200 OK\r\nSet-Cookie: session=abc\r\nContent-Type: text/html\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                        );
                    });
                }
            });
            let audit = audit_http("127.0.0.1", 80, timeout);
            live.push(labelled_case("live-http-cleartext-port80", "live:http-localhost",
                &["headers.cleartext-http", "headers.set-cookie-cleartext"],
                &["headers.redirect-downgrade"],
                findings_from_http(&audit, Exposure::Loopback)));
        }
        Err(e) => notes.push(format!(
            "cannot bind 127.0.0.1:80 ({e}); cleartext checks stay fixture-proven"
        )),
    }

    // 13. Filtered/timeout port state from a real scan of a
    //     documentation address (no reply expected).
    {
        let opts = PortScanOptions {
            concurrency: 1,
            timeout: Duration::from_millis(600),
            rate_limit_per_sec: None,
            grab_banner: false,
        };
        match scan_ports("192.0.2.1", &[65000], &opts) {
            Ok(report) if report.ports[0].state == PortState::FilteredOrTimeout => {
                live.push(labelled_case("live-ports-filtered-ambiguous", "live:tcp-scan",
                    &["ports.filtered-ambiguous"], &["ports.open"],
                    findings_from_ports(&report, Exposure::Public)));
            }
            Ok(report) => notes.push(format!(
                "192.0.2.1:65000 scan state {:?}, not filtered; ports.filtered-ambiguous stays fixture-proven",
                report.ports[0].state
            )),
            Err(e) => notes.push(format!("filtered-port scan refused: {e}")),
        }
    }
    notes.push("headers.other has no live trigger (unknown-header routing); stays fixture-proven".into());

    // --- assemble matrix ---
    let (mut live_cases, live_notes) = run_live_cases();
    notes.extend(live_notes);
    live_cases.extend(live);
    let report = build_matrix(&labelled_fixture_cases(), &live_cases, notes);

    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(&out_path, serde_json::to_string_pretty(&report).unwrap()).unwrap();
    let _ = std::fs::remove_dir_all(&dir);

    println!(
        "catalog={} fixture_cases={} live_cases={}",
        report.catalog_checks, report.fixture_cases, report.live_cases
    );
    println!(
        "fixture TP={} TN={} FP={} FN={} FPR={:?}",
        report.fixture_totals.true_positives, report.fixture_totals.true_negatives,
        report.fixture_totals.false_positives, report.fixture_totals.false_negatives,
        report.fixture_false_positive_rate
    );
    println!(
        "live TP={} TN={} FP={} FN={} FPR={:?}",
        report.live_totals.true_positives, report.live_totals.true_negatives,
        report.live_totals.false_positives, report.live_totals.false_negatives,
        report.live_false_positive_rate
    );
    println!(
        "live-proven={} live-partial={} live-negative-only={} fixture-only={} unproven={}",
        report.checks_live_proven, report.checks_live_partial,
        report.checks_live_negative_only, report.checks_fixture_only,
        report.checks_unproven
    );
    for row in &report.per_check {
        if row.status != "live-proven" {
            println!("not-live-proven {} {} fixture={:?} live={:?}",
                row.check_id, row.status, row.fixture, row.live);
        }
    }
    for note in &report.notes {
        println!("note: {note}");
    }
    assert_eq!(report.fixture_totals.false_positives, 0, "fixture FP");
    assert_eq!(report.fixture_totals.false_negatives, 0, "fixture FN");
    assert_eq!(report.live_totals.false_positives, 0, "live FP: {:?}",
        report.case_results.iter().filter(|c| !c.false_positives.is_empty())
            .map(|c| (c.id.clone(), c.false_positives.clone())).collect::<Vec<_>>());
    assert_eq!(report.live_totals.false_negatives, 0, "live FN: {:?}",
        report.case_results.iter().filter(|c| !c.missed.is_empty())
            .map(|c| (c.id.clone(), c.missed.clone())).collect::<Vec<_>>());
    println!("WAVE16 SCANNER MATRIX PASS");
}
