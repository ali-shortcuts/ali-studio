//! Wave-10 live mock provider: an HTTPS OpenAI-shaped upstream that
//! can offer HTTP/2 (ALPN `h2`), HTTP/1.1 only, or a broken `h2`
//! (negotiates h2, then speaks garbage) so the gateway's outbound
//! negotiation + safe fallback can be proven end to end.
//!
//! Env:
//! * `MOCK_PORT`   listen port on 127.0.0.1 (required)
//! * `MOCK_MODE`   `h2` (default) | `http11` | `broken-h2`
//! * `MOCK_CA_OUT` path to write the generated CA PEM (gateway
//!                 trusts it via `tls.ca_cert_path`)
//! * `MOCK_LOG`    path to append one line per connection with the
//!                 negotiated protocol (`h2` / `http/1.1`), as seen
//!                 by the server — the server-side proof.
//!
//! Routes: POST /v1/chat/completions (buffered JSON, or SSE with
//! 200 ms between frames when `"stream": true`).

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use unified_gateway::tls;

fn log_protocol(path: &Option<String>, protocol: &str) {
    if let Some(path) = path {
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            let _ = writeln!(f, "{protocol}");
        }
    }
}

fn handler() -> Arc<tls::Http11Handler> {
    Arc::new(|stream: &mut dyn tls::ReadWrite| {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        let (head_end, content_len) = loop {
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&buf[..pos]).into_owned();
                let len = head
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .map(|v| v.trim().parse().unwrap_or(0))
                    })
                    .unwrap_or(0);
                if buf.len() >= pos + 4 + len {
                    break (pos + 4, len);
                }
            }
            match stream.read(&mut tmp) {
                Ok(0) | Err(_) => return,
                Ok(n) => buf.extend_from_slice(&tmp[..n]),
            }
        };
        let body = String::from_utf8_lossy(&buf[head_end..head_end + content_len])
            .into_owned();
        let parsed: serde_json::Value =
            serde_json::from_str(&body).unwrap_or(serde_json::json!({}));
        if parsed["stream"].as_bool() == Some(true) {
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\
                  Connection: close\r\n\r\n",
            );
            let _ = stream.flush();
            for piece in ["mock-", "stream", "-ok"] {
                let frame = serde_json::json!({
                    "id": "chatcmpl-mock",
                    "object": "chat.completion.chunk",
                    "created": 0,
                    "model": "mock-1",
                    "choices": [{
                        "index": 0,
                        "delta": {"role": "assistant", "content": piece},
                        "finish_reason": null
                    }]
                });
                let _ = stream.write_all(format!("data: {frame}\n\n").as_bytes());
                let _ = stream.flush();
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            let done = serde_json::json!({
                "id": "chatcmpl-mock",
                "object": "chat.completion.chunk",
                "created": 0,
                "model": "mock-1",
                "choices": [{
                    "index": 0,
                    "delta": {},
                    "finish_reason": "stop"
                }],
                "usage": {"prompt_tokens": 3, "completion_tokens": 3, "total_tokens": 6}
            });
            let _ = stream.write_all(format!("data: {done}\n\ndata: [DONE]\n\n").as_bytes());
            let _ = stream.flush();
        } else {
            let payload = serde_json::json!({
                "id": "chatcmpl-mock",
                "object": "chat.completion",
                "created": 0,
                "model": "mock-1",
                "choices": [{
                    "index": 0,
                    "message": {"role": "assistant", "content": "mock-ok"},
                    "finish_reason": "stop"
                }],
                "usage": {"prompt_tokens": 3, "completion_tokens": 2, "total_tokens": 5}
            })
            .to_string();
            let _ = stream.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                    payload.len()
                )
                .as_bytes(),
            );
            let _ = stream.flush();
        }
    })
}

fn main() {
    let port: u16 = std::env::var("MOCK_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .expect("MOCK_PORT");
    let mode = std::env::var("MOCK_MODE").unwrap_or_else(|_| "h2".into());
    let log_path = std::env::var("MOCK_LOG").ok();
    let hosts = vec!["localhost".to_string(), "127.0.0.1".to_string()];
    let bundle = tls::generate_ca_and_leaf(&hosts).expect("generate CA");
    if let Ok(ca_out) = std::env::var("MOCK_CA_OUT") {
        std::fs::write(&ca_out, &bundle.ca_cert_pem).expect("write CA");
    }
    let h2_config =
        tls::server_config_from_pem_h2(&bundle.cert_pem, &bundle.key_pem)
            .expect("h2 config");
    let legacy_config =
        tls::server_config_from_pem(&bundle.cert_pem, &bundle.key_pem)
            .expect("legacy config");
    let listener = TcpListener::bind(("127.0.0.1", port)).expect("bind mock");
    println!("mock-provider mode={mode} listening on https://127.0.0.1:{port}");
    let _ = std::io::stdout().flush();
    let handler = handler();
    let seen = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let n = seen.fetch_add(1, Ordering::SeqCst);
        let mode = mode.clone();
        let log_path = log_path.clone();
        let handler = Arc::clone(&handler);
        let h2_config = Arc::clone(&h2_config);
        let legacy_config = Arc::clone(&legacy_config);
        std::thread::spawn(move || {
            if mode == "broken-h2" && n == 0 {
                // Negotiate h2, then speak garbage: the gateway
                // must retry once offering only HTTP/1.1.
                if let Ok(mut tls_stream) = tls::accept_tls(stream, h2_config) {
                    let mut buf = [0u8; 1024];
                    let _ = tls_stream.read(&mut buf);
                    log_protocol(&log_path, "h2-broken");
                    let _ = tls_stream.write_all(b"not http2 at all\r\n\r\n");
                    let _ = tls_stream.flush();
                }
                return;
            }
            let config = if mode == "h2" { h2_config } else { legacy_config };
            match tls::serve_tls_connection(stream, config, handler) {
                Ok(protocol) => log_protocol(&log_path, protocol.as_str()),
                Err(e) => log_protocol(&log_path, &format!("error:{e}")),
            }
        });
    }
}
