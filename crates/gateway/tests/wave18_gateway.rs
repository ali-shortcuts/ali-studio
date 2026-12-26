//! Wave 18: proxy / session affinity / HA / metrics / media
//! passthrough / presets / discovery / probe / Responses +
//! OpenCode upstreams — live mock fault proof on real sockets.
//! No real provider, key or external network is used (L1 only).

use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use unified_core::{Config, ProviderConfig};
use unified_gateway::Gateway;

#[derive(Clone, Debug)]
struct Captured {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Captured {
    fn header(&self, name: &str) -> Option<String> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
    }
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(json!(null))
    }
}

/// Scripted HTTP upstream: handler maps each captured request to
/// (status, content-type, body bytes).
fn spawn_upstream<F>(handler: F) -> (u16, Arc<Mutex<Vec<Captured>>>)
where
    F: Fn(&Captured, usize) -> (u16, &'static str, Vec<u8>) + Send + Sync + 'static,
{
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let captured = Arc::new(Mutex::new(Vec::new()));
    let captured2 = captured.clone();
    let handler = Arc::new(handler);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut sock) = stream else { break };
            let captured = captured2.clone();
            let handler = handler.clone();
            std::thread::spawn(move || {
                let Some(req) = read_request(&mut sock) else { return };
                let index = {
                    let mut rows = captured.lock().unwrap();
                    rows.push(req.clone());
                    rows.len() - 1
                };
                let (status, ct, body) = handler(&req, index);
                let reason = match status {
                    200 => "OK",
                    429 => "Too Many Requests",
                    500 => "Internal Server Error",
                    _ => "Status",
                };
                let head = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = sock.write_all(head.as_bytes());
                let _ = sock.write_all(&body);
                let _ = sock.flush();
            });
        }
    });
    (port, captured)
}

fn read_request(sock: &mut TcpStream) -> Option<Captured> {
    let mut buf: Vec<u8> = Vec::new();
    let mut tmp = [0u8; 8192];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        match sock.read(&mut tmp) {
            Ok(0) => return None,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
            Err(_) => return None,
        }
        if buf.len() > 1 << 20 {
            return None;
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = head.lines();
    let first = lines.next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    let mut headers = Vec::new();
    let mut content_len = 0usize;
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            let name = name.trim().to_string();
            let value = value.trim().to_string();
            if name.eq_ignore_ascii_case("content-length") {
                content_len = value.parse().unwrap_or(0);
            }
            headers.push((name, value));
        }
    }
    let mut body = buf[header_end..].to_vec();
    while body.len() < content_len {
        match sock.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => body.extend_from_slice(&tmp[..n]),
            Err(_) => break,
        }
    }
    body.truncate(content_len);
    Some(Captured { method, path, headers, body })
}

fn chat_reply(text: &str) -> Vec<u8> {
    json!({
        "id": "chatcmpl-mock", "object": "chat.completion", "model": "m-1",
        "choices": [{"index": 0, "message": {"role": "assistant", "content": text},
                     "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 3, "completion_tokens": 2, "total_tokens": 5},
    })
    .to_string()
    .into_bytes()
}

fn provider(id: &str, kind: &str, base: String, model: &str, priority: i32) -> ProviderConfig {
    ProviderConfig {
        id: id.into(),
        kind: kind.into(),
        base_url: base,
        api_key_env: None,
        models: vec![model.into()],
        priority,
        enabled: true,
    }
}

fn gateway_with(providers: Vec<ProviderConfig>) -> Gateway {
    let mut cfg = Config::default();
    cfg.providers = providers;
    Gateway::new(cfg)
}

fn chat(gw: &Gateway, model: &str, session: Option<&str>) -> unified_gateway::GatewayResponse {
    let headers: Vec<(String, String)> = session
        .map(|s| vec![("x-session-id".to_string(), s.to_string())])
        .unwrap_or_default();
    gw.handle_http(
        "POST",
        "/v1/chat/completions",
        &headers,
        &json!({"model": model, "messages": [{"role": "user", "content": "hi"}]}),
    )
}

fn provider_of(resp: &unified_gateway::GatewayResponse) -> String {
    resp.headers
        .iter()
        .find(|(n, _)| n == "x-provider")
        .map(|(_, v)| v.clone())
        .unwrap_or_default()
}

fn body_json(resp: &unified_gateway::GatewayResponse) -> Value {
    serde_json::from_str(&resp.body).unwrap_or(json!(null))
}

fn admin_headers() -> Vec<(String, String)> {
    vec![("x-unified-token".to_string(), "test-admin".to_string())]
}

/// Relay both directions until either side closes.
fn relay(mut a: TcpStream, mut b: TcpStream) {
    let mut a2 = a.try_clone().unwrap();
    let mut b2 = b.try_clone().unwrap();
    let t = std::thread::spawn(move || {
        let _ = std::io::copy(&mut a2, &mut b2);
        let _ = b2.shutdown(std::net::Shutdown::Both);
    });
    let _ = std::io::copy(&mut b, &mut a);
    let _ = a.shutdown(std::net::Shutdown::Both);
    let _ = t.join();
}

/// HTTP proxy mock: absolute-URI forwarding + CONNECT tunnel.
fn spawn_http_proxy() -> (u16, Arc<Mutex<Vec<Captured>>>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let captured = Arc::new(Mutex::new(Vec::new()));
    let captured2 = captured.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut sock) = stream else { break };
            let captured = captured2.clone();
            std::thread::spawn(move || {
                // Peek the request line without eating tunnel bytes
                // beyond the head: read byte-wise to head end.
                let mut head: Vec<u8> = Vec::new();
                let mut byte = [0u8; 1];
                loop {
                    match sock.read(&mut byte) {
                        Ok(0) => return,
                        Ok(_) => {
                            head.push(byte[0]);
                            if head.ends_with(b"\r\n\r\n") {
                                break;
                            }
                        }
                        Err(_) => return,
                    }
                }
                let head_text = String::from_utf8_lossy(&head).to_string();
                let first = head_text.lines().next().unwrap_or("").to_string();
                let mut parts = first.split_whitespace();
                let method = parts.next().unwrap_or("").to_string();
                let target = parts.next().unwrap_or("").to_string();
                if method == "CONNECT" {
                    captured.lock().unwrap().push(Captured {
                        method,
                        path: target.clone(),
                        headers: Vec::new(),
                        body: Vec::new(),
                    });
                    let Ok(upstream) = TcpStream::connect(&target) else {
                        let _ = sock.write_all(
                            b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n");
                        return;
                    };
                    let _ = sock.write_all(
                        b"HTTP/1.1 200 Connection Established\r\n\r\n");
                    let _ = sock.flush();
                    relay(sock, upstream);
                    return;
                }
                // Absolute-URI form: http://host:port/path
                let rest = target.strip_prefix("http://").unwrap_or(&target);
                let (authority, path) = match rest.find('/') {
                    Some(i) => (&rest[..i], &rest[i..]),
                    None => (rest, "/"),
                };
                let Ok(mut upstream) = TcpStream::connect(authority) else {
                    let _ = sock.write_all(
                        b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n");
                    return;
                };
                // Rebuild head in origin form, keep body bytes that
                // arrive after; content-length from the head.
                let mut content_len = 0usize;
                let mut out_head = format!("{method} {path} HTTP/1.1\r\n");
                for line in head_text.lines().skip(1) {
                    if let Some((name, value)) = line.split_once(':') {
                        if name.trim().eq_ignore_ascii_case("proxy-authorization")
                            || name.trim().eq_ignore_ascii_case("proxy-connection")
                        {
                            captured.lock().unwrap().push(Captured {
                                method: "PROXY-HEADER".into(),
                                path: name.trim().to_string(),
                                headers: vec![(name.trim().into(), value.trim().into())],
                                body: Vec::new(),
                            });
                            continue;
                        }
                        if name.trim().eq_ignore_ascii_case("content-length") {
                            content_len = value.trim().parse().unwrap_or(0);
                        }
                    }
                    out_head.push_str(line);
                    out_head.push_str("\r\n");
                }
                out_head.push_str("\r\n");
                captured.lock().unwrap().push(Captured {
                    method,
                    path: target.clone(),
                    headers: Vec::new(),
                    body: Vec::new(),
                });
                let _ = upstream.write_all(out_head.as_bytes());
                let mut remaining = content_len;
                let mut tmp = [0u8; 8192];
                while remaining > 0 {
                    match sock.read(&mut tmp[..remaining.min(8192)]) {
                        Ok(0) => break,
                        Ok(n) => {
                            remaining -= n;
                            let _ = upstream.write_all(&tmp[..n]);
                        }
                        Err(_) => break,
                    }
                }
                let _ = upstream.flush();
                relay(sock, upstream);
            });
        }
    });
    (port, captured)
}

/// SOCKS5 proxy mock (no-auth + user/pass), relays to target.
fn spawn_socks5() -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut sock) = stream else { break };
            std::thread::spawn(move || {
                let mut greet = [0u8; 2];
                if sock.read_exact(&mut greet).is_err() {
                    return;
                }
                let mut methods = vec![0u8; greet[1] as usize];
                if sock.read_exact(&mut methods).is_err() {
                    return;
                }
                if methods.contains(&2) {
                    let _ = sock.write_all(&[5, 2]);
                    let mut auth_head = [0u8; 2];
                    if sock.read_exact(&mut auth_head).is_err() {
                        return;
                    }
                    let mut user = vec![0u8; auth_head[1] as usize];
                    let _ = sock.read_exact(&mut user);
                    let mut plen = [0u8; 1];
                    let _ = sock.read_exact(&mut plen);
                    let mut pass = vec![0u8; plen[0] as usize];
                    let _ = sock.read_exact(&mut pass);
                    let _ = sock.write_all(&[1, 0]);
                } else {
                    let _ = sock.write_all(&[5, 0]);
                }
                let mut head = [0u8; 4];
                if sock.read_exact(&mut head).is_err() {
                    return;
                }
                let host = match head[3] {
                    1 => {
                        let mut ip = [0u8; 4];
                        let _ = sock.read_exact(&mut ip);
                        format!("{}.{}.{}.{}", ip[0], ip[1], ip[2], ip[3])
                    }
                    3 => {
                        let mut len = [0u8; 1];
                        let _ = sock.read_exact(&mut len);
                        let mut name = vec![0u8; len[0] as usize];
                        let _ = sock.read_exact(&mut name);
                        String::from_utf8_lossy(&name).to_string()
                    }
                    _ => return,
                };
                let mut port_bytes = [0u8; 2];
                let _ = sock.read_exact(&mut port_bytes);
                let target_port = u16::from_be_bytes(port_bytes);
                match TcpStream::connect((host.as_str(), target_port)) {
                    Ok(upstream) => {
                        let _ = sock.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0]);
                        let _ = sock.flush();
                        relay(sock, upstream);
                    }
                    Err(_) => {
                        let _ = sock.write_all(&[5, 5, 0, 1, 0, 0, 0, 0, 0, 0]);
                    }
                }
            });
        }
    });
    port
}

#[test]
fn http_proxy_absolute_uri_and_socks5_tunnel() {
    let (upstream_port, captured) =
        spawn_upstream(|_, _| (200, "application/json", chat_reply("via proxy")));
    let (proxy_port, proxy_seen) = spawn_http_proxy();
    let gw = gateway_with(vec![provider(
        "p-a", "openai", format!("http://127.0.0.1:{upstream_port}/v1"), "m-1", 1,
    )]);
    gw.set_provider_proxy(
        "p-a",
        Some(&format!("http://user:s3cret@127.0.0.1:{proxy_port}")),
    )
    .unwrap();
    // NO_PROXY must not bypass this upstream.
    gw.set_no_proxy("example.com");
    let resp = chat(&gw, "m-1", None);
    assert_eq!(resp.status, 200, "{}", resp.body);
    assert!(resp.body.contains("via proxy"));
    assert_eq!(captured.lock().unwrap().len(), 1);
    let seen = proxy_seen.lock().unwrap();
    assert!(
        seen.iter().any(|r| r.path.starts_with("http://127.0.0.1:")),
        "proxy must see absolute-URI form: {seen:?}"
    );
    assert!(
        seen.iter().any(|r| r.path.eq_ignore_ascii_case("proxy-authorization")),
        "proxy auth header must be sent: {seen:?}"
    );
    // State snapshot redacts the password.
    let state = gw.wave18_state_json().to_string();
    assert!(!state.contains("s3cret"), "{state}");
    drop(seen);

    // SOCKS5 tunnel to the same upstream.
    let socks_port = spawn_socks5();
    let gw2 = gateway_with(vec![provider(
        "p-a", "openai", format!("http://127.0.0.1:{upstream_port}/v1"), "m-1", 1,
    )]);
    gw2.set_no_proxy("");
    gw2.set_provider_proxy(
        "p-a",
        Some(&format!("socks5://user:s3cret@127.0.0.1:{socks_port}")),
    )
    .unwrap();
    let resp = chat(&gw2, "m-1", None);
    assert_eq!(resp.status, 200, "{}", resp.body);
    assert!(resp.body.contains("via proxy"));

    // Streaming through the HTTP proxy as well.
    let (stream_port, _) = spawn_upstream(|_, _| {
        let sse = "data: {\"id\":\"x\",\"object\":\"chat.completion.chunk\",\"model\":\"m-1\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"streamed\"},\"finish_reason\":null}]}\n\ndata: {\"id\":\"x\",\"object\":\"chat.completion.chunk\",\"model\":\"m-1\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":1,\"total_tokens\":2}}\n\ndata: [DONE]\n\n";
        (200, "text/event-stream", sse.as_bytes().to_vec())
    });
    let gw3 = gateway_with(vec![provider(
        "p-a", "openai", format!("http://127.0.0.1:{stream_port}/v1"), "m-1", 1,
    )]);
    gw3.set_no_proxy("");
    gw3.set_provider_proxy("p-a", Some(&format!("http://127.0.0.1:{proxy_port}")))
        .unwrap();
    let resp = gw3.handle_http(
        "POST",
        "/v1/chat/completions",
        &[],
        &json!({"model": "m-1", "stream": true,
                "messages": [{"role": "user", "content": "hi"}]}),
    );
    assert_eq!(resp.status, 200, "{}", resp.body);
    assert!(resp.body.contains("streamed"), "{}", resp.body);
}

#[test]
fn https_connect_tunnel_verified_tls() {
    use unified_gateway::tls;
    let bundle = tls::generate_ca_and_leaf(&["127.0.0.1".into()]).unwrap();
    let dir = std::env::temp_dir().join(format!(
        "unified-gw-wave18-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let ca_path = dir.join("ca.pem");
    std::fs::write(&ca_path, &bundle.ca_cert_pem).unwrap();
    let server_cfg =
        tls::server_config_from_pem(&bundle.cert_pem, &bundle.key_pem).unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let upstream_port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(sock) = stream else { break };
            let cfg = server_cfg.clone();
            std::thread::spawn(move || {
                if let Ok(mut stream) = tls::accept_tls(sock, cfg) {
                    let mut buf = [0u8; 8192];
                    let _ = stream.read(&mut buf);
                    let body = chat_reply("via connect");
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(&body);
                    let _ = stream.flush();
                    stream.conn.send_close_notify();
                    let _ = stream.conn.complete_io(&mut stream.sock);
                }
            });
        }
    });
    let (proxy_port, proxy_seen) = spawn_http_proxy();
    let mut cfg = Config::default();
    cfg.tls.ca_cert_path = Some(ca_path.to_string_lossy().into());
    cfg.providers = vec![provider(
        "p-tls", "openai",
        format!("https://127.0.0.1:{upstream_port}/v1"), "m-1", 1,
    )];
    let gw = Gateway::new(cfg);
    gw.set_no_proxy("");
    gw.set_provider_proxy("p-tls", Some(&format!("http://127.0.0.1:{proxy_port}")))
        .unwrap();
    let resp = chat(&gw, "m-1", None);
    assert_eq!(resp.status, 200, "{}", resp.body);
    assert!(resp.body.contains("via connect"));
    assert!(
        proxy_seen.lock().unwrap().iter().any(|r| r.method == "CONNECT"),
        "HTTPS must CONNECT-tunnel"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn proxy_fault_fails_over_and_no_proxy_bypasses() {
    let (upstream_port, _) =
        spawn_upstream(|_, _| (200, "application/json", chat_reply("direct ok")));
    // Dead proxy port: bind then drop.
    let dead = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let dead_port = dead.local_addr().unwrap().port();
    drop(dead);
    let gw = gateway_with(vec![
        provider("p-proxied", "openai",
                 format!("http://127.0.0.1:{upstream_port}/v1"), "m-1", 1),
        provider("p-direct", "openai",
                 format!("http://127.0.0.1:{upstream_port}/v1"), "m-1", 2),
    ]);
    gw.set_no_proxy("");
    gw.set_global_proxy(Some(&format!("http://127.0.0.1:{dead_port}"))).unwrap();
    gw.set_provider_proxy("p-direct", None).unwrap();
    let resp = chat(&gw, "m-1", None);
    assert_eq!(resp.status, 200, "{}", resp.body);
    assert_eq!(provider_of(&resp), "p-direct");
    let metrics = gw.handle_http("GET", "/metrics", &[], &json!({}));
    assert!(metrics.body.contains("unified_gateway_proxy_errors_total 1"), "{}", metrics.body);
    assert!(metrics.body.contains("unified_gateway_failovers_total 1"));

    // NO_PROXY bypass: global dead proxy, upstream host listed.
    let gw2 = gateway_with(vec![provider(
        "p-a", "openai", format!("http://127.0.0.1:{upstream_port}/v1"), "m-1", 1,
    )]);
    gw2.set_global_proxy(Some(&format!("http://127.0.0.1:{dead_port}"))).unwrap();
    gw2.set_no_proxy("127.0.0.1");
    let resp = chat(&gw2, "m-1", None);
    assert_eq!(resp.status, 200, "{}", resp.body);
}

#[test]
fn session_affinity_bind_failover_rebind() {
    let b_down = Arc::new(AtomicBool::new(false));
    let b_down2 = b_down.clone();
    let (b_port, b_seen) = spawn_upstream(move |_, _| {
        if b_down2.load(Ordering::SeqCst) {
            (500, "application/json", b"{\"error\":\"down\"}".to_vec())
        } else {
            (200, "application/json", chat_reply("from B"))
        }
    });
    let (a_port, a_seen) =
        spawn_upstream(|_, _| (200, "application/json", chat_reply("from A")));
    let gw = gateway_with(vec![
        provider("p-b", "openai", format!("http://127.0.0.1:{b_port}/v1"), "m-1", 1),
        provider("p-a", "openai", format!("http://127.0.0.1:{a_port}/v1"), "m-1", 2),
    ]);
    // First turn: priority winner B, session binds to B.
    let r1 = chat(&gw, "m-1", Some("sess-1"));
    assert_eq!(provider_of(&r1), "p-b");
    // B faults: failover to A, session rebinds to A.
    b_down.store(true, Ordering::SeqCst);
    let r2 = chat(&gw, "m-1", Some("sess-1"));
    assert_eq!(provider_of(&r2), "p-a", "{}", r2.body);
    // B recovers, but the session sticks to A (affinity beats priority).
    b_down.store(false, Ordering::SeqCst);
    let b_hits = b_seen.lock().unwrap().len();
    let r3 = chat(&gw, "m-1", Some("sess-1"));
    assert_eq!(provider_of(&r3), "p-a");
    assert_eq!(b_seen.lock().unwrap().len(), b_hits, "B must not be tried first");
    // A different session still gets priority winner B.
    let r4 = chat(&gw, "m-1", Some("sess-2"));
    assert_eq!(provider_of(&r4), "p-b");
    assert!(a_seen.lock().unwrap().len() >= 2);
    let state = gw.wave18_state_json();
    assert!(state["affinity"]["hits"].as_u64().unwrap() >= 1);
    assert!(state["affinity"]["rebinds"].as_u64().unwrap() >= 1);
    // Route preview explains the binding without an upstream call.
    let preview = gw.route_preview("m-1", Some("sess-1"));
    assert_eq!(preview["candidates"][0]["provider"], "p-a");
    assert_eq!(preview["candidates"][0]["affinity_bound"], true);
}

#[test]
fn ha_drain_export_import_and_metrics() {
    let gw = Gateway::new(Config::default())
        .with_admin_token(Some("test-admin".into()));
    let ok = chat(&gw, "echo-1", Some("sess-ha"));
    assert_eq!(ok.status, 200, "{}", ok.body);
    // Drain: data plane 503, healthz 200, readyz 503.
    gw.set_draining(true, Some("deploy"));
    let drained = chat(&gw, "echo-1", None);
    assert_eq!(drained.status, 503, "{}", drained.body);
    assert!(drained.body.contains("draining"), "{}", drained.body);
    assert_eq!(gw.handle_http("GET", "/healthz", &[], &json!({})).status, 200);
    let ready = gw.handle_http("GET", "/readyz", &[], &json!({}));
    assert_eq!(ready.status, 503);
    assert_eq!(body_json(&ready)["draining"], true);
    gw.set_draining(false, None);
    assert_eq!(chat(&gw, "echo-1", None).status, 200);

    // HA export -> import into a peer: affinity + counters merge.
    let exported = gw.ha_export();
    assert_eq!(exported["version"], 1);
    assert!(!exported.to_string().contains("sess-ha"), "raw session must not export");
    let peer = Gateway::new(Config::default());
    peer.set_instance_id("peer-1");
    let merged = peer.ha_import(&exported).unwrap();
    assert!(merged["affinity_merged"].as_u64().unwrap() >= 1);
    assert!(merged["counters_merged"].as_u64().unwrap() >= 1);
    let preview = peer.route_preview("echo-1", Some("sess-ha"));
    assert_eq!(preview["affinity_bound_provider"], "builtin-echo");
    // Re-import is idempotent for counters (max merge).
    let again = peer.ha_import(&exported).unwrap();
    assert_eq!(again["counters_merged"], 0);

    // Metrics: histogram + route counters + drain counter.
    // Wave 21: admin auth configured => metrics requires it.
    assert_eq!(gw.handle_http("GET", "/metrics", &[], &json!({})).status, 401);
    let metrics = gw.handle_http("GET", "/metrics", &admin_headers(), &json!({}));
    assert!(metrics.body.contains("unified_gateway_request_duration_seconds_bucket"));
    assert!(metrics.body.contains("route=\"chat\""), "{}", metrics.body);
    assert!(metrics.body.contains("unified_gateway_drain_rejections_total 1"));
    assert!(metrics.body.contains("unified_gateway_in_flight_requests 1"), "{}", metrics.body);
    // Admin observability surfaces are gated.
    assert_eq!(gw.handle_http("GET", "/admin/api/otlp/metrics", &[], &json!({})).status, 401);
    let otlp = gw.handle_http("GET", "/admin/api/otlp/metrics", &admin_headers(), &json!({}));
    assert_eq!(otlp.status, 200);
    assert!(body_json(&otlp)["resourceMetrics"].is_array());
    let dash = gw.handle_http("GET", "/admin/api/grafana-dashboard", &admin_headers(), &json!({}));
    assert_eq!(body_json(&dash)["title"], "Unified Gateway");
    let alerts = gw.handle_http("GET", "/admin/api/prometheus-alerts", &admin_headers(), &json!({}));
    assert!(alerts.body.contains("UnifiedGatewayDown"));
    let events = gw.handle_http("GET", "/admin/api/events", &admin_headers(), &json!({}));
    assert!(body_json(&events)["data"].as_array().unwrap()
        .iter().any(|e| e["kind"] == "route_decision"));
}

#[test]
fn media_multipart_binary_and_failover() {
    let hits = Arc::new(AtomicUsize::new(0));
    let hits2 = hits.clone();
    let (port, captured) = spawn_upstream(move |req, _| {
        let hit = hits2.fetch_add(1, Ordering::SeqCst);
        if req.path.contains("transcriptions") {
            if hit == 0 {
                return (500, "application/json", b"{\"error\":\"boom\"}".to_vec());
            }
            return (200, "application/json",
                    b"{\"text\":\"transcribed\"}".to_vec());
        }
        // Speech: binary audio bytes, not valid UTF-8.
        (200, "audio/mpeg", vec![0xff, 0xfb, 0x00, 0x01, 0xfe, 0x42])
    });
    let gw = gateway_with(vec![
        provider("p-a", "openai", format!("http://127.0.0.1:{port}/v1"), "whisper-1", 1),
        provider("p-b", "openai", format!("http://127.0.0.1:{port}/v1"), "whisper-1", 2),
    ]);
    let boundary = "----wave18boundary";
    let mut multipart: Vec<u8> = Vec::new();
    multipart.extend_from_slice(format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\nwhisper-1\r\n"
    ).as_bytes());
    multipart.extend_from_slice(format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.wav\"\r\nContent-Type: audio/wav\r\n\r\n"
    ).as_bytes());
    multipart.extend_from_slice(&[0x52, 0x49, 0x46, 0x46, 0xff, 0x00, 0xfe]);
    multipart.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let resp = gw.handle_http_raw(
        "POST",
        "/v1/audio/transcriptions",
        &[],
        Some(&format!("multipart/form-data; boundary={boundary}")),
        &multipart,
    );
    assert_eq!(resp.status, 200, "{}", resp.body);
    assert!(resp.body.contains("transcribed"));
    assert_eq!(provider_of(&resp), "p-b", "500 must fail over");
    let rows = captured.lock().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows[0].path.ends_with("/audio/transcriptions"), "{}", rows[0].path);
    assert!(rows[0].header("content-type").unwrap().contains("multipart/form-data"));
    assert!(rows[0].body.windows(4).any(|w| w == [0x52, 0x49, 0x46, 0x46]));
    drop(rows);

    // Binary speech reply survives byte-verbatim.
    let gw2 = gateway_with(vec![provider(
        "p-a", "openai", format!("http://127.0.0.1:{port}/v1"), "tts-1", 1,
    )]);
    let resp = gw2.handle_http(
        "POST", "/v1/audio/speech", &[],
        &json!({"model": "tts-1", "input": "hello", "voice": "alloy"}),
    );
    assert_eq!(resp.status, 200);
    assert_eq!(resp.content_type, "audio/mpeg");
    assert_eq!(resp.body_bytes(), &[0xff, 0xfb, 0x00, 0x01, 0xfe, 0x42]);

    // Multipart without boundary fails closed.
    let bad = gw.handle_http_raw(
        "POST", "/v1/audio/transcriptions", &[],
        Some("multipart/form-data"), b"junk",
    );
    assert_eq!(bad.status, 400);
}

#[test]
fn discovery_probe_and_admin_settings() {
    let (port, _) = spawn_upstream(|req, _| {
        if req.path.ends_with("/models") {
            (200, "application/json",
             br#"{"data":[{"id":"m-1"},{"id":"m-2"}]}"#.to_vec())
        } else {
            (200, "application/json", chat_reply("ok"))
        }
    });
    let gw = gateway_with(vec![provider(
        "p-a", "openai", format!("http://127.0.0.1:{port}/v1"), "m-1", 1,
    )])
    .with_admin_token(Some("test-admin".into()));
    let discover = gw.handle_http(
        "POST", "/admin/api/providers/p-a/discover", &admin_headers(), &json!({}));
    assert_eq!(discover.status, 200, "{}", discover.body);
    let v = body_json(&discover);
    assert_eq!(v["ok"], true);
    assert_eq!(v["new_models"], json!(["m-2"]));
    assert_eq!(v["missing_models"], json!([]));
    let probe = gw.handle_http(
        "POST", "/admin/api/providers/p-a/probe", &admin_headers(), &json!({}));
    let v = body_json(&probe);
    assert_eq!(v["ok"], true);
    assert_eq!(v["models_count"], 2);
    // Unknown provider is a clean admin error, not a panic.
    let missing = gw.handle_http(
        "POST", "/admin/api/providers/nope/probe", &admin_headers(), &json!({}));
    assert!(missing.status >= 400);

    // Fault: upstream 500 on models -> probe reports ok:false.
    let (bad_port, _) = spawn_upstream(|_, _| {
        (500, "application/json", b"{\"error\":\"down\"}".to_vec())
    });
    let gw_bad = gateway_with(vec![provider(
        "p-bad", "openai", format!("http://127.0.0.1:{bad_port}/v1"), "m-1", 1,
    )])
    .with_admin_token(Some("test-admin".into()));
    let probe = gw_bad.handle_http(
        "POST", "/admin/api/providers/p-bad/probe", &admin_headers(), &json!({}));
    assert_eq!(body_json(&probe)["ok"], false);
    assert_eq!(body_json(&probe)["status"], 500);

    // Settings validate/dry-run/diff/apply + history.
    let patch = json!({"no_proxy": "localhost", "providers": {
        "p-a": {"proxy_url": "socks5://127.0.0.1:1080",
                "headers": {"x-tenant": "acme"}}}});
    let dry = gw.handle_http(
        "POST", "/admin/api/config/dry-run", &admin_headers(), &patch);
    assert_eq!(body_json(&dry)["valid"], true);
    let bad_patch = json!({"providers": {"p-a": {"proxy_url": "ftp://x"}}});
    let dry_bad = gw.handle_http(
        "POST", "/admin/api/config/validate", &admin_headers(), &bad_patch);
    assert_eq!(body_json(&dry_bad)["valid"], false);
    let applied = gw.handle_http(
        "POST", "/admin/api/settings", &admin_headers(), &patch);
    assert_eq!(applied.status, 200, "{}", applied.body);
    let providers = gw.handle_http(
        "GET", "/admin/api/providers", &admin_headers(), &json!({}));
    let v = body_json(&providers);
    assert_eq!(v["data"][0]["override"]["proxy"], "socks5://127.0.0.1:1080");
    assert_eq!(v["data"][0]["discovered_models"], json!(["m-1", "m-2"]));
    let history = gw.handle_http(
        "GET", "/admin/api/config-history", &admin_headers(), &json!({}));
    assert!(!body_json(&history)["data"].as_array().unwrap().is_empty());
    // Reserved custom header refused.
    let reserved = gw.handle_http(
        "POST", "/admin/api/providers/p-a/headers", &admin_headers(),
        &json!({"headers": {"Authorization": "Bearer stolen"}}));
    assert!(reserved.status >= 400);
}

#[test]
fn responses_and_opencode_upstreams() {
    // Native Responses upstream.
    let (port, captured) = spawn_upstream(|req, _| {
        assert!(req.path.ends_with("/responses"), "{}", req.path);
        (200, "application/json", json!({
            "id": "resp_1", "object": "response", "model": "m-1",
            "status": "completed",
            "output": [
                {"type": "message", "content": [
                    {"type": "output_text", "text": "responses hello"}]},
                {"type": "function_call", "call_id": "call_9",
                 "name": "wx", "arguments": "{\"city\":\"Kabul\"}"},
            ],
            "usage": {"input_tokens": 7, "output_tokens": 3,
                      "input_tokens_details": {"cached_tokens": 2}},
        }).to_string().into_bytes())
    });
    let gw = gateway_with(vec![provider(
        "p-resp", "openai-responses",
        format!("http://127.0.0.1:{port}/v1"), "m-1", 1,
    )]);
    let resp = gw.handle_http(
        "POST", "/v1/chat/completions", &[],
        &json!({"model": "m-1",
                "messages": [{"role": "system", "content": "be terse"},
                             {"role": "user", "content": "weather?"}],
                "tools": [{"type": "function", "function": {
                    "name": "wx", "parameters": {"type": "object"}}}]}),
    );
    assert_eq!(resp.status, 200, "{}", resp.body);
    let v = body_json(&resp);
    assert_eq!(v["choices"][0]["message"]["content"], "responses hello");
    assert_eq!(
        v["choices"][0]["message"]["tool_calls"][0]["function"]["name"], "wx");
    assert_eq!(v["usage"]["prompt_tokens"], 7);
    let sent = captured.lock().unwrap()[0].json();
    assert_eq!(sent["instructions"], "be terse");
    assert_eq!(sent["input"][0]["content"][0]["type"], "input_text");
    assert_eq!(sent["tools"][0]["name"], "wx");

    // Responses upstream streaming (SSE events -> chat SSE).
    let (sport, _) = spawn_upstream(|_, _| {
        let sse = concat!(
            "event: response.output_text.delta\n",
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"stream \"}\n\n",
            "event: response.output_text.delta\n",
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"reply\"}\n\n",
            "event: response.completed\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_2\",\"model\":\"m-1\",\"status\":\"completed\",\"output\":[{\"type\":\"message\",\"content\":[{\"type\":\"output_text\",\"text\":\"stream reply\"}]}],\"usage\":{\"input_tokens\":2,\"output_tokens\":2}}}\n\n",
        );
        (200, "text/event-stream", sse.as_bytes().to_vec())
    });
    let gw = gateway_with(vec![provider(
        "p-resp", "openai-responses",
        format!("http://127.0.0.1:{sport}/v1"), "m-1", 1,
    )]);
    let resp = gw.handle_http(
        "POST", "/v1/chat/completions", &[],
        &json!({"model": "m-1", "stream": true,
                "messages": [{"role": "user", "content": "hi"}]}),
    );
    assert_eq!(resp.status, 200, "{}", resp.body);
    assert!(resp.body.contains("stream "), "{}", resp.body);
    assert!(resp.body.contains("[DONE]"), "{}", resp.body);

    // OpenCode Go: prefixed path + derived session header, stable
    // per session; Console: prefixed path, no derived header.
    let (oport, ocaptured) =
        spawn_upstream(|_, _| (200, "application/json", chat_reply("opencode ok")));
    let gw = gateway_with(vec![provider(
        "p-go", "opencode-go",
        format!("http://127.0.0.1:{oport}/inference/go"), "m-1", 1,
    )]);
    assert_eq!(chat(&gw, "m-1", Some("sess-go")).status, 200);
    assert_eq!(chat(&gw, "m-1", Some("sess-go")).status, 200);
    assert_eq!(chat(&gw, "m-1", Some("sess-other")).status, 200);
    let rows = ocaptured.lock().unwrap();
    assert_eq!(rows[0].path, "/inference/go/openai/v1/chat/completions");
    let s1 = rows[0].header("x-opencode-session").unwrap();
    let s2 = rows[1].header("x-opencode-session").unwrap();
    let s3 = rows[2].header("x-opencode-session").unwrap();
    assert!(s1.starts_with("ses_") && s1.len() == 36, "{s1}");
    assert_eq!(s1, s2, "same session must derive the same header");
    assert_ne!(s1, s3);
    assert!(!s1.contains("sess-go"));
    drop(rows);
    let gw = gateway_with(vec![provider(
        "p-console", "opencode-console",
        format!("http://127.0.0.1:{oport}/inference"), "m-1", 1,
    )]);
    assert_eq!(chat(&gw, "m-1", Some("sess-go")).status, 200);
    let rows = ocaptured.lock().unwrap();
    let last = rows.last().unwrap();
    assert_eq!(last.path, "/inference/openai/v1/chat/completions");
    assert!(last.header("x-opencode-session").is_none());

    // Presets now claim these as supported with native kinds.
    let gw = Gateway::new(Config::default())
        .with_admin_token(Some("test-admin".into()));
    let presets = gw.handle_http(
        "GET", "/admin/api/provider-presets", &admin_headers(), &json!({}));
    let rows = body_json(&presets)["data"].as_array().unwrap().clone();
    for (id, kind) in [
        ("openai-responses", "openai-responses"),
        ("opencode-console", "opencode-console"),
        ("opencode-go", "opencode-go"),
    ] {
        let row = rows.iter().find(|r| r["id"] == id).unwrap();
        assert_eq!(row["kind"], kind, "{id}");
        assert_eq!(row["status"], "supported", "{id}");
    }
}

#[test]
fn custom_headers_prefix_egress_and_backup_restore() {
    std::env::set_var("WAVE18_TEST_HEADER", "env-secret-value");
    let (port, captured) =
        spawn_upstream(|_, _| (200, "application/json", chat_reply("ok")));
    let gw = gateway_with(vec![provider(
        "p-a", "openai", format!("http://127.0.0.1:{port}/v1"), "m-1", 1,
    )]);
    gw.set_provider_headers("p-a", vec![("x-tenant".into(), "acme".into())]).unwrap();
    gw.set_provider_header_env("p-a", "x-api-version-tag", "WAVE18_TEST_HEADER").unwrap();
    gw.set_provider_path_prefix("p-a", Some("/tenant-a"));
    assert!(gw.set_provider_headers(
        "p-a", vec![("Authorization".into(), "Bearer x".into())]).is_err());
    // Re-apply the good headers (failed call must not clobber).
    gw.set_provider_headers("p-a", vec![("x-tenant".into(), "acme".into())]).unwrap();
    let resp = chat(&gw, "m-1", None);
    assert_eq!(resp.status, 200, "{}", resp.body);
    let rows = captured.lock().unwrap();
    assert_eq!(rows[0].path, "/tenant-a/v1/chat/completions");
    assert_eq!(rows[0].header("x-tenant").as_deref(), Some("acme"));
    assert_eq!(rows[0].header("x-api-version-tag").as_deref(),
               Some("env-secret-value"));
    drop(rows);

    // Egress allow-list denies this upstream host.
    let gw2 = gateway_with(vec![provider(
        "p-a", "openai", format!("http://127.0.0.1:{port}/v1"), "m-1", 1,
    )]);
    gw2.set_egress_policy(unified_gateway::wave18::EgressPolicy {
        allow_host_suffixes: vec!["example.com".into()],
        deny_private_ips: false,
        deny_loopback: false,
    });
    let denied = chat(&gw2, "m-1", None);
    assert!(denied.status >= 500, "{} {}", denied.status, denied.body);
    assert!(denied.body.contains("egress"), "{}", denied.body);

    // Backup/restore round-trip with secret redaction + checksum.
    gw.set_provider_proxy("p-a", Some("http://user:s3cret@127.0.0.1:3128")).unwrap();
    gw.set_no_proxy("localhost");
    let backup = gw.backup_json();
    let text = backup.to_string();
    assert!(!text.contains("s3cret"), "{text}");
    assert!(!text.contains("env-secret-value"), "{text}");
    let peer = gateway_with(vec![provider(
        "p-a", "openai", format!("http://127.0.0.1:{port}/v1"), "m-1", 1,
    )]);
    let restored = peer.restore_json(&backup).unwrap();
    assert!(restored["applied"].as_array().unwrap()
        .iter().any(|v| v == "no_proxy"));
    assert!(restored["skipped"].as_array().unwrap()
        .iter().any(|v| v.as_str().unwrap().contains("proxy")));
    let mut tampered = backup.clone();
    tampered["state"]["no_proxy"] = json!("evil.example");
    assert!(peer.restore_json(&tampered).is_err(), "checksum must catch tampering");
    std::env::remove_var("WAVE18_TEST_HEADER");
}
