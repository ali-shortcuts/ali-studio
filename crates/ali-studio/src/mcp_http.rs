//! MCP over HTTP on localhost (plugin/MCP round, 2026-12-15).
//!
//! Same JSON-RPC 2.0 dispatch as the stdio server (`mcp::handle_message`,
//! all tools), carried over plain HTTP/1.1 with a std-only
//! `TcpListener` — no new crates, no async runtime in the listener
//! (one thread per connection; each request `block_on`s the shared
//! handler on a small current-thread tokio runtime).
//!
//! Security model, labelled honestly:
//! * Binds **127.0.0.1 only** — never a routable interface. There is
//!   deliberately no `--host` flag.
//! * Every request needs `Authorization: Bearer <token>`. The token
//!   is generated per run (32 hex chars) unless the owner supplies
//!   one; it is printed once by the CLI for the owner to paste into
//!   their MCP client. Treat it like a password: anyone holding it
//!   can call every tool, including ones that write files.
//! * Plain HTTP (no TLS) — acceptable only because it never leaves
//!   loopback. Do not port-forward it.
//! * Header cap 64 KiB, body cap 16 MiB, 30 s read timeout,
//!   `Connection: close` (no keep-alive, no SSE stream: `GET`
//!   returns 405 — server-initiated messages are not offered).
//!
//! Sessions follow the streamable-HTTP shape: `initialize` returns
//! an `Mcp-Session-Id` response header; later requests must send
//! that header back (each session has its own initialized flag).
//! `ping` works without a session. JSON-RPC batches (array body)
//! are answered with an array; notifications get HTTP 202.

use crate::mcp::handle_message;
use crate::FfmpegEngine;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_BODY_BYTES: usize = 16 * 1024 * 1024;

/// Generate a fresh bearer token (32 hex chars). OS randomness:
/// `/dev/urandom` on Unix, `BCryptGenRandom` on Windows
/// (hardening round — the old time/pid xorshift fallback was
/// predictable on the primary Windows platform). The xorshift
/// remains only for other platforms, labelled weaker.
pub fn generate_token() -> String {
    let mut buf = [0u8; 16];
    let filled = fill_os_random(&mut buf);
    if !filled {
        let mut state = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9e37_79b9_7f4a_7c15)
            ^ ((std::process::id() as u64) << 32)
            ^ 0xa11ce5_7a11ce5_u64;
        for b in buf.iter_mut() {
            // xorshift64*
            state ^= state >> 12;
            state ^= state << 25;
            state ^= state >> 27;
            *b = (state.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 56) as u8;
        }
    }
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

fn fill_os_random(buf: &mut [u8]) -> bool {
    #[cfg(windows)]
    {
        // BCryptGenRandom(NULL, buf, len, BCRYPT_USE_SYSTEM_PREFERRED_RNG=2)
        #[link(name = "bcrypt")]
        extern "system" {
            fn BCryptGenRandom(
                alg: *mut std::ffi::c_void,
                buf: *mut u8,
                len: u32,
                flags: u32,
            ) -> i32;
        }
        let status = unsafe {
            BCryptGenRandom(
                std::ptr::null_mut(),
                buf.as_mut_ptr(),
                buf.len() as u32,
                2,
            )
        };
        return status == 0;
    }
    #[cfg(not(windows))]
    {
        std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(buf))
            .is_ok()
    }
}

fn token_matches(given: &str, expected: &str) -> bool {
    // Constant-time-ish compare (lengths are not secret).
    if given.len() != expected.len() {
        return false;
    }
    given
        .bytes()
        .zip(expected.bytes())
        .fold(0u8, |acc, (a, b)| acc | (a ^ b))
        == 0
}

struct Server {
    engine: FfmpegEngine,
    token: String,
    sessions: Mutex<HashMap<String, bool>>,
}

impl Server {
    fn new_session(&self) -> String {
        let id = generate_token();
        let mut sessions = self.sessions.lock().unwrap();
        // Cap: initialize-spam must not grow the map without bound.
        // At the cap the oldest sessions are dropped wholesale
        // (clients simply re-initialize); labelled behaviour.
        if sessions.len() >= 64 {
            sessions.clear();
        }
        sessions.insert(id.clone(), false);
        id
    }
}

/// Start the HTTP MCP server on `127.0.0.1:port` (0 = ephemeral).
/// Returns the bound address and the accept-loop thread handle.
/// The server runs until the process exits (no shutdown API in
/// v0.1 — Ctrl-C / kill the CLI).
pub fn start_http_server(
    engine: FfmpegEngine,
    port: u16,
    token: String,
) -> std::io::Result<(SocketAddr, std::thread::JoinHandle<()>)> {
    // Empty/short token would silently disable auth (missing
    // header compares "" == "") — refuse to start.
    if token.trim().len() < 16 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "MCP HTTP token must be at least 16 characters (empty token disables auth)",
        ));
    }
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    let addr = listener.local_addr()?;
    let server = Arc::new(Server {
        engine,
        token,
        sessions: Mutex::new(HashMap::new()),
    });
    let handle = std::thread::spawn(move || {
        for stream in listener.incoming() {
            match stream {
                Ok(s) => {
                    let server = Arc::clone(&server);
                    std::thread::spawn(move || handle_connection(s, &server));
                }
                Err(_) => break,
            }
        }
    });
    Ok((addr, handle))
}

fn respond(stream: &mut TcpStream, status: u16, reason: &str, extra: &[(&str, &str)], body: &str) {
    let mut head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (k, v) in extra {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body.as_bytes());
    let _ = stream.flush();
}

fn error_body(code: i64, message: &str) -> String {
    json!({ "jsonrpc": "2.0", "id": null, "error": { "code": code, "message": message } })
        .to_string()
}

fn handle_connection(mut stream: TcpStream, server: &Server) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    // Read headers up to the blank line, capped.
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8192];
    let header_end = loop {
        if let Some(pos) = find(&buf, b"\r\n\r\n") {
            break pos + 4;
        }
        if buf.len() > MAX_HEADER_BYTES {
            respond(&mut stream, 431, "Request Header Fields Too Large", &[],
                &error_body(-32600, "headers too large"));
            return;
        }
        match stream.read(&mut chunk) {
            Ok(0) => return,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(_) => return,
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = head.lines();
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    let mut content_length: usize = 0;
    let mut authorization = String::new();
    let mut session_id = String::new();
    let mut origin = String::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            match k.trim().to_ascii_lowercase().as_str() {
                "content-length" => content_length = v.trim().parse().unwrap_or(0),
                "authorization" => authorization = v.trim().to_string(),
                "mcp-session-id" => session_id = v.trim().to_string(),
                "origin" => origin = v.trim().to_string(),
                _ => {}
            }
        }
    }

    // DNS-rebinding / browser CSRF defence: a web page must never
    // drive this server. Browsers always send Origin on POST;
    // native MCP clients do not. Loopback origins (local web UI
    // the owner runs deliberately) stay allowed.
    let origin_ok = origin.is_empty() || {
        // Exact host compare (prefix match is bypassable via
        // http://127.0.0.1.evil.com).
        let hostport = origin
            .strip_prefix("http://")
            .or_else(|| origin.strip_prefix("https://"))
            .unwrap_or("");
        let host = hostport
            .split(['/', ':'])
            .next()
            .unwrap_or("")
            .trim_matches(['[', ']']);
        matches!(host, "127.0.0.1" | "::1" | "localhost")
            && !hostport.contains('@')
    };
    if !origin_ok {
        respond(&mut stream, 403, "Forbidden", &[],
            &error_body(-32600, "cross-origin browser requests are refused"));
        return;
    }
    if path != "/mcp" && path != "/" {
        respond(&mut stream, 404, "Not Found", &[],
            &error_body(-32600, "not found: POST JSON-RPC to /mcp"));
        return;
    }
    // Bearer auth on everything (health included: no free oracle).
    let given = authorization.strip_prefix("Bearer ").unwrap_or("");
    if !token_matches(given, &server.token) {
        respond(&mut stream, 401, "Unauthorized",
            &[("WWW-Authenticate", "Bearer")],
            &error_body(-32001, "unauthorized: send Authorization: Bearer <token> (printed by ali-studio mcp-http)"));
        return;
    }
    if method == "GET" {
        respond(&mut stream, 405, "Method Not Allowed", &[("Allow", "POST")],
            &error_body(-32600, "GET/SSE stream not offered: POST JSON-RPC to /mcp"));
        return;
    }
    if method != "POST" {
        respond(&mut stream, 405, "Method Not Allowed", &[("Allow", "POST")],
            &error_body(-32600, "only POST is supported"));
        return;
    }
    if content_length > MAX_BODY_BYTES {
        respond(&mut stream, 413, "Payload Too Large", &[],
            &error_body(-32600, "body too large (16 MiB cap)"));
        return;
    }
    let mut body: Vec<u8> = buf[header_end..].to_vec();
    while body.len() < content_length {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => body.extend_from_slice(&chunk[..n]),
            Err(_) => break,
        }
    }
    body.truncate(content_length);
    let text = String::from_utf8_lossy(&body).into_owned();
    let parsed: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => {
            respond(&mut stream, 400, "Bad Request", &[],
                &error_body(-32700, &format!("parse error: {e}")));
            return;
        }
    };

    // Session resolution: initialize mints a session; anything else
    // (except ping) must present a known one.
    let messages: Vec<Value> = match &parsed {
        Value::Array(a) => a.clone(),
        _ => vec![parsed.clone()],
    };
    if messages.len() > 64 {
        respond(&mut stream, 400, "Bad Request", &[],
            &error_body(-32600, "JSON-RPC batch over 64 messages refused"));
        return;
    }
    let is_initialize = messages.iter().any(|m| {
        m.get("method").and_then(|v| v.as_str()) == Some("initialize") && m.get("id").is_some()
    });
    let mut new_session: Option<String> = None;
    let session = if is_initialize {
        let id = server.new_session();
        new_session = Some(id.clone());
        id
    } else {
        session_id.clone()
    };
    let known = !session.is_empty()
        && server.sessions.lock().unwrap().contains_key(&session);
    let all_ping_or_notification = messages.iter().all(|m| {
        m.get("id").is_none()
            || m.get("method").and_then(|v| v.as_str()) == Some("ping")
    });
    if !is_initialize && !known && !all_ping_or_notification {
        respond(&mut stream, 400, "Bad Request", &[],
            &error_body(-32002, "no session: send initialize first, then the Mcp-Session-Id header it returns"));
        return;
    }

    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(e) => {
            respond(&mut stream, 500, "Internal Server Error", &[],
                &error_body(-32603, &format!("runtime: {e}")));
            return;
        }
    };
    let mut responses: Vec<Value> = Vec::new();
    for msg in &messages {
        let mut initialized = server
            .sessions
            .lock()
            .unwrap()
            .get(&session)
            .copied()
            .unwrap_or(false);
        let resp = runtime.block_on(handle_message(&server.engine, msg, &mut initialized));
        if known || is_initialize {
            server
                .sessions
                .lock()
                .unwrap()
                .insert(session.clone(), initialized);
        }
        if let Some(r) = resp {
            responses.push(r);
        }
    }
    let extra: Vec<(&str, &str)> = match &new_session {
        Some(id) => vec![("Mcp-Session-Id", id.as_str())],
        None => Vec::new(),
    };
    if responses.is_empty() {
        // Notification(s) only.
        respond(&mut stream, 202, "Accepted", &extra, "");
    } else if matches!(parsed, Value::Array(_)) {
        respond(&mut stream, 200, "OK", &extra,
            &Value::Array(responses).to_string());
    } else {
        respond(&mut stream, 200, "OK", &extra, &responses[0].to_string());
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn http(addr: SocketAddr, request: &str) -> String {
        let mut s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        s.write_all(request.as_bytes()).unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    }

    fn post(addr: SocketAddr, token: Option<&str>, session: Option<&str>, body: &str) -> String {
        let mut req = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        );
        if let Some(t) = token {
            req.push_str(&format!("Authorization: Bearer {t}\r\n"));
        }
        if let Some(s) = session {
            req.push_str(&format!("Mcp-Session-Id: {s}\r\n"));
        }
        req.push_str("\r\n");
        req.push_str(body);
        http(addr, &req)
    }

    fn session_from(resp: &str) -> String {
        resp.lines()
            .find_map(|l| l.strip_prefix("Mcp-Session-Id: "))
            .expect("session header")
            .trim()
            .to_string()
    }

    #[test]
    fn http_mcp_auth_session_and_tools() {
        let token = "test-token-0123456789abcdef".to_string();
        let (addr, _h) = start_http_server(FfmpegEngine, 0, token.clone()).unwrap();
        assert!(addr.ip().is_loopback());

        // No token -> 401.
        let r = post(addr, None, None,
            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#);
        assert!(r.starts_with("HTTP/1.1 401"), "{r}");
        // Wrong token -> 401.
        let r = post(addr, Some("nope"), None,
            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#);
        assert!(r.starts_with("HTTP/1.1 401"), "{r}");

        // tools/list before initialize -> 400 no session.
        let r = post(addr, Some(&token), None,
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#);
        assert!(r.starts_with("HTTP/1.1 400"), "{r}");

        // Initialize mints a session.
        let r = post(addr, Some(&token), None,
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}"#);
        assert!(r.starts_with("HTTP/1.1 200"), "{r}");
        assert!(r.contains("ali-studio"), "{r}");
        let session = session_from(&r);

        // Notification -> 202, no body.
        let r = post(addr, Some(&token), Some(&session),
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
        assert!(r.starts_with("HTTP/1.1 202"), "{r}");

        // tools/list with session: all tools present.
        let r = post(addr, Some(&token), Some(&session),
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#);
        assert!(r.starts_with("HTTP/1.1 200"), "{r}");
        assert!(r.contains("ali-studio/plugins"), "{r}");
        assert!(r.contains("ali-studio/review"), "{r}");

        // Real tool call over HTTP: settings path.
        let r = post(addr, Some(&token), Some(&session),
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"ali-studio/settings","arguments":{"action":"path"}}}"#);
        assert!(r.contains("\"isError\":false"), "{r}");

        // Batch: ping + tools/list.
        let r = post(addr, Some(&token), Some(&session),
            r#"[{"jsonrpc":"2.0","id":4,"method":"ping"},{"jsonrpc":"2.0","id":5,"method":"tools/list"}]"#);
        assert!(r.contains("\"id\":4") && r.contains("\"id\":5"), "{r}");

        // GET -> 405 (no SSE), unknown path -> 404, bad JSON -> 400.
        let r = http(addr, &format!(
            "GET /mcp HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {token}\r\n\r\n"));
        assert!(r.starts_with("HTTP/1.1 405"), "{r}");
        let r = http(addr, &format!(
            "POST /nope HTTP/1.1\r\nHost: x\r\nContent-Length: 2\r\nAuthorization: Bearer {token}\r\n\r\n{{}}"));
        assert!(r.starts_with("HTTP/1.1 404"), "{r}");
        let r = post(addr, Some(&token), Some(&session), "{broken");
        assert!(r.starts_with("HTTP/1.1 400"), "{r}");
        assert!(r.contains("-32700"), "{r}");
    }

    #[test]
    fn generated_token_shape() {
        let t = generate_token();
        assert_eq!(t.len(), 32);
        assert!(t.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(t, generate_token());
        assert!(token_matches(&t, &t));
        assert!(!token_matches(&t, "x"));
    }
}
