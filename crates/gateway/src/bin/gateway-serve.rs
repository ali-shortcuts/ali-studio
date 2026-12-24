//! Standalone gateway HTTP server (proof / local use).
//!
//! Dispatches through `Gateway::handle` (buffered) and, for
//! `stream: true`, `Gateway::handle_streaming` with head/frame sinks
//! that write+flush each SSE frame as produced (no Content-Length),
//! so incremental streaming, tool calls, structured errors,
//! `Retry-After`, and per-key rate limits are all exercised exactly
//! as the `unified` binary's server wires them.
//!
//! Env:
//! * `UNIFIED_CONFIG`      config file (providers, `tls.ca_cert_path`,
//!                         `virtual_keys` section) via `Config::load`;
//!                         without it the built-in echo provider serves
//! * `GATEWAY_PORT`        listen port on 127.0.0.1 (default 18787)
//! * `GATEWAY_RATE_BURST`  per-key + per-provider burst (default: crate default)
//! * `GATEWAY_RATE_PER_SEC` refill tokens/sec (default: crate default)
//! * `GATEWAY_QUOTA_REQUESTS` / `GATEWAY_QUOTA_TOKENS`
//!                         per-key + per-provider hourly quota caps
//!                         (0/absent = no cap on that dimension)
//! * `UNIFIED_GATEWAY_HEDGE=1` (+ optional
//!   `UNIFIED_GATEWAY_HEDGE_DELAY_MS` /
//!   `UNIFIED_GATEWAY_HEDGE_MAX_ATTEMPTS`, or a `"hedging"` section
//!   in the config file) enables hedged execution on the buffered
//!   and streaming paths (default off; see the gateway crate docs)
//!
//! Routes: everything `Gateway::handle_http` serves (health/healthz/
//! readyz/metrics, models + retrieve, chat, messages, count_tokens,
//! responses, embeddings, Gemini generateContent, virtual-key and
//! preset/snapshot admin). API key from `Authorization: Bearer ..` or
//! `x-api-key: ..`. Request bodies over the gateway limit get 413.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use unified_core::Config;
use unified_gateway::ratelimit::{BucketConfig, Quota};
use unified_gateway::Gateway;

fn main() {
    let port: u16 = std::env::var("GATEWAY_PORT").ok().and_then(|v| v.parse().ok()).unwrap_or(18787);
    // Container/systemd health probe (deployment bundle): GET
    // /healthz on loopback, exit 0 only on HTTP 200.
    if std::env::args().any(|a| a == "--healthcheck") {
        std::process::exit(if healthcheck(port) { 0 } else { 1 });
    }
    // Real config when UNIFIED_CONFIG names one (providers, outbound
    // CA, virtual-keys file); built-in echo defaults otherwise.
    let mut gw = Gateway::new(Config::load(None));
    if let (Ok(burst), Ok(refill)) = (
        std::env::var("GATEWAY_RATE_BURST"),
        std::env::var("GATEWAY_RATE_PER_SEC"),
    ) {
        if let (Ok(burst), Ok(refill)) = (burst.parse::<u32>(), refill.parse::<f64>()) {
            let cfg = BucketConfig::new(burst, refill);
            gw = gw.with_rate_limits(cfg, cfg);
            println!("rate limits: burst={burst} refill={refill}/s (per key and per provider)");
        }
    }
    let quota_requests: u64 = std::env::var("GATEWAY_QUOTA_REQUESTS")
        .ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    let quota_tokens: u64 = std::env::var("GATEWAY_QUOTA_TOKENS")
        .ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    if quota_requests > 0 || quota_tokens > 0 {
        gw = gw.with_quota(
            Quota {
                max_requests: quota_requests,
                max_tokens: quota_tokens,
                warn_at_percent: 80,
            },
            3_600_000,
        );
        println!("quota: requests={quota_requests} tokens={quota_tokens} per hour");
    }
    let hedge = gw.hedge_policy();
    if hedge.enabled {
        println!(
            "hedging: enabled delay_ms={} max_concurrent_attempts={}",
            hedge.delay_ms, hedge.max_attempts
        );
    }
    let gw = Arc::new(gw);
    if gw.start_otlp_pusher() {
        println!("otlp push exporter: enabled");
    }
    // Loopback by default; containers/Helm set GATEWAY_BIND=0.0.0.0
    // (deployment bundle) so published ports reach the process.
    let bind = std::env::var("GATEWAY_BIND")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "127.0.0.1".into());
    let listener = TcpListener::bind((bind.as_str(), port)).expect("bind gateway port");
    println!("gateway-serve listening on http://{bind}:{port}");
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        let gw = Arc::clone(&gw);
        std::thread::spawn(move || handle_conn(&mut stream, &gw));
    }
}

fn healthcheck(port: u16) -> bool {
    use std::io::{Read as _, Write as _};
    let Ok(mut sock) = std::net::TcpStream::connect(("127.0.0.1", port)) else {
        return false;
    };
    let _ = sock.set_read_timeout(Some(std::time::Duration::from_secs(2)));
    if sock
        .write_all(b"GET /healthz HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
        .is_err()
    {
        return false;
    }
    let mut buf = [0u8; 64];
    match sock.read(&mut buf) {
        Ok(n) => String::from_utf8_lossy(&buf[..n]).contains(" 200 "),
        Err(_) => false,
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        529 => "Overloaded",
        _ => "Error",
    }
}

fn handle_conn(stream: &mut std::net::TcpStream, gw: &Gateway) {
    let max_body = gw.limits.max_body_bytes;
    let mut buf = Vec::new();
    let mut tmp = [0u8; 8192];
    let mut header_end = None;
    let mut content_len = 0usize;
    // Malformed framing (differing duplicate Content-Length,
    // unparseable Content-Length, any Transfer-Encoding) is a 400,
    // never a guess: guessing is how request smuggling starts.
    let mut bad_framing: Option<&'static str> = None;
    loop {
        match stream.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&tmp[..n]);
                if header_end.is_none() {
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        header_end = Some(pos + 4);
                        let head = String::from_utf8_lossy(&buf[..pos]).to_string();
                        let mut seen_len: Option<usize> = None;
                        for line in head.lines().skip(1) {
                            let Some((name, value)) = line.split_once(':') else {
                                continue;
                            };
                            let name = name.trim();
                            if name.eq_ignore_ascii_case("content-length") {
                                match value.trim().parse::<usize>() {
                                    Ok(len) => match seen_len {
                                        None => {
                                            seen_len = Some(len);
                                            content_len = len;
                                        }
                                        Some(prev) if prev != len => {
                                            bad_framing = Some(
                                                "conflicting Content-Length headers");
                                        }
                                        _ => {}
                                    },
                                    Err(_) => {
                                        bad_framing =
                                            Some("invalid Content-Length header");
                                    }
                                }
                            } else if name.eq_ignore_ascii_case("transfer-encoding") {
                                bad_framing = Some(
                                    "Transfer-Encoding is not supported; send Content-Length");
                            }
                        }
                    }
                }
                if buf.len() > 32 * 1024 * 1024 + 65_536 {
                    break; // hard cap; answered 413 below
                }
                if let Some(he) = header_end {
                    if buf.len() >= he + content_len {
                        break;
                    }
                }
            }
            Err(_) => break,
        }
    }
    if buf.is_empty() {
        return;
    }
    if let Some(message) = bad_framing {
        let err = unified_gateway::errors::GatewayError::invalid("body", message);
        let (status, v) = err.render("openai");
        write_buffered(stream, status, "application/json", &[], &v.to_string());
        return;
    }
    let text = String::from_utf8_lossy(&buf).to_string();
    let mut parts = text.splitn(2, "\r\n\r\n");
    let head = parts.next().unwrap_or("").to_string();
    // Exactly Content-Length bytes of body; anything beyond is not
    // part of this request.
    let body_text = match header_end {
        Some(he) => String::from_utf8_lossy(
            &buf[he..buf.len().min(he + content_len)]).to_string(),
        None => String::new(),
    };
    let mut it = head.split_whitespace();
    let method = it.next().unwrap_or("").to_string();
    let target = it.next().unwrap_or("").to_string();
    let path = target.split('?').next().unwrap_or("").to_string();
    let api_key = extract_api_key(&head);
    let headers: Vec<(String, String)> = head.lines().skip(1).filter_map(|line| {
        let (n, v) = line.split_once(':')?;
        Some((n.trim().to_ascii_lowercase(), v.trim().to_string()))
    }).collect();

    // Incremental streaming: stream:true chat is pumped through
    // handle_streaming; head + frames write+flush as produced, no
    // Content-Length. Pre-stream errors come back buffered.
    if content_len <= max_body
        && method == "POST"
        && matches!(path.as_str(), "/v1/chat/completions" | "/chat/completions"
            | "/v1/messages" | "/messages")
    {
        if let Ok(body) = serde_json::from_str::<serde_json::Value>(&body_text) {
            if body["stream"].as_bool() == Some(true) {
                let protocol = if path.ends_with("/messages") { "anthropic" } else { "openai" };
                let resp = {
                    let cell = std::cell::RefCell::new(&mut *stream);
                    let mut head_sink = |code: u16, content_type: &str,
                                         headers: &[(String, String)]|
                        -> std::io::Result<()> {
                        let mut head = format!(
                            "HTTP/1.1 {code} {}\r\nContent-Type: {content_type}\r\nConnection: close\r\n",
                            reason(code)
                        );
                        for (k, v) in headers {
                            if k.eq_ignore_ascii_case("content-length")
                                || k.eq_ignore_ascii_case("transfer-encoding")
                                || !safe_header(k, v) {
                                continue;
                            }
                            head.push_str(&format!("{k}: {v}\r\n"));
                        }
                        head.push_str("\r\n");
                        let mut s = cell.borrow_mut();
                        s.write_all(head.as_bytes())?;
                        s.flush()
                    };
                    let mut frame_sink = |frame: &str| -> std::io::Result<()> {
                        let mut s = cell.borrow_mut();
                        s.write_all(frame.as_bytes())?;
                        s.flush()
                    };
                    gw.handle_streaming_with_headers(
                        protocol, &body, api_key.as_deref(), &headers,
                        &mut head_sink, &mut frame_sink)
                };
                if !resp.streamed {
                    write_buffered(stream, resp.status, &resp.content_type,
                                   &resp.headers, resp.body.as_deref().unwrap_or(""));
                }
                return;
            }
        }
    }

    // Wave 18: media paths accept multipart/binary bodies verbatim
    // (transcription/image uploads) and may return binary audio;
    // dispatch raw and write exact bytes.
    let is_media = method == "POST" && matches!(path.as_str(),
        "/v1/rerank" | "/v1/images/generations" | "/v1/images/edits"
        | "/v1/images/variations" | "/v1/audio/speech"
        | "/v1/audio/transcriptions" | "/v1/audio/translations"
        | "/v1/moderations" | "/v1/completions");
    if is_media {
        if content_len > 32 * 1024 * 1024 {
            let err = unified_gateway::errors::GatewayError::too_large(
                "body", format!("media body too large: {content_len} bytes"));
            let (status, v) = err.render("openai");
            write_buffered(stream, status, "application/json", &[], &v.to_string());
            return;
        }
        let raw_body: Vec<u8> = match header_end {
            Some(he) => buf[he..buf.len().min(he + content_len)].to_vec(),
            None => Vec::new(),
        };
        let content_type = headers.iter()
            .find(|(n, _)| n.eq_ignore_ascii_case("content-type"))
            .map(|(_, v)| v.clone());
        let resp = gw.handle_http_raw(
            &method, &target, &headers, content_type.as_deref(), &raw_body);
        write_buffered_bytes(
            stream, resp.status, &resp.content_type, &resp.headers,
            resp.body_bytes());
        return;
    }

    let (status, content_type, headers, body) = if content_len > max_body {
        let protocol = if path == "/v1/messages" { "anthropic" } else { "openai" };
        let err = unified_gateway::errors::GatewayError::too_large(
            "body",
            format!("request body too large: {content_len} bytes > {max_body}"),
        );
        let (s, v) = err.render(protocol);
        (s, "application/json".to_string(), Vec::new(), v.to_string())
    } else {
        // Wave 17: every buffered route delegates to the one HTTP
        // dispatcher, so gateway-serve can never drift behind the
        // library again (it previously 404ed /v1/responses,
        // count_tokens, model retrieve, aliases, /healthz, /metrics
        // and the Gemini ingress that handle_http already served).
        // Malformed JSON on a body route is a 400, not an empty body.
        let raw_body: Vec<u8> = match header_end {
            Some(he) => buf[he..buf.len().min(he + content_len)].to_vec(),
            None => Vec::new(),
        };
        let content_type = headers.iter()
            .find(|(n, _)| n.eq_ignore_ascii_case("content-type"))
            .map(|(_, v)| v.clone());
        let resp = gw.handle_http_raw(
            &method, &target, &headers, content_type.as_deref(), &raw_body);
        write_buffered_bytes(
            stream, resp.status, &resp.content_type, &resp.headers,
            resp.body_bytes());
        return;
    };

    write_buffered(stream, status, &content_type, &headers, &body);
}

fn write_buffered_bytes(
    stream: &mut std::net::TcpStream,
    status: u16,
    content_type: &str,
    headers: &[(String, String)],
    body: &[u8],
) {
    let mut resp = format!(
        "HTTP/1.1 {status} {}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n",
        reason(status),
        body.len()
    );
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("content-length")
            || k.eq_ignore_ascii_case("transfer-encoding")
            || !safe_header(k, v) {
            continue;
        }
        resp.push_str(&format!("{k}: {v}\r\n"));
    }
    resp.push_str("\r\n");
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

fn write_buffered(
    stream: &mut std::net::TcpStream,
    status: u16,
    content_type: &str,
    headers: &[(String, String)],
    body: &str,
) {
    let mut resp = format!(
        "HTTP/1.1 {status} {}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n",
        reason(status),
        body.len()
    );
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("content-length")
            || k.eq_ignore_ascii_case("transfer-encoding")
            || !safe_header(k, v) {
            continue;
        }
        resp.push_str(&format!("{k}: {v}\r\n"));
    }
    resp.push_str("\r\n");
    resp.push_str(body);
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

/// A response header is written only if it cannot split the
/// response: token name, no CR/LF/control in the value.
fn safe_header(name: &str, value: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|b| b.is_ascii_alphanumeric()
            || matches!(b, b'!' | b'#' | b'$' | b'%' | b'&' | b'\'' | b'*'
                | b'+' | b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~'))
        && !value.chars().any(|c| c.is_control())
}

/// API key from `Authorization: Bearer ..` or `x-api-key: ..`.
/// Header *names* and the Bearer scheme are case-insensitive; the
/// key itself is case-sensitive and must be preserved verbatim
/// (wave 11: lowercasing the whole line mangled virtual keys).
fn extract_api_key(head: &str) -> Option<String> {
    for line in head.lines().skip(1) {
        let Some((name, value)) = line.split_once(':') else { continue };
        let name = name.trim();
        let value = value.trim();
        if name.eq_ignore_ascii_case("authorization") {
            let (scheme, token) = value.split_once(char::is_whitespace)?;
            if scheme.eq_ignore_ascii_case("bearer") && !token.trim().is_empty() {
                return Some(token.trim().to_string());
            }
        } else if name.eq_ignore_ascii_case("x-api-key") && !value.is_empty() {
            return Some(value.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_key_case_is_preserved() {
        let head = "POST /v1/chat/completions HTTP/1.1\r\nAuthorization: Bearer Sk-AbC-123_XyZ";
        assert_eq!(extract_api_key(head).as_deref(), Some("Sk-AbC-123_XyZ"));
        let head = "POST /v1/messages HTTP/1.1\r\nX-Api-Key: Sk-MixedCASE";
        assert_eq!(extract_api_key(head).as_deref(), Some("Sk-MixedCASE"));
        let head = "POST / HTTP/1.1\r\nauthorization: BEARER TokEn";
        assert_eq!(extract_api_key(head).as_deref(), Some("TokEn"));
    }

    #[test]
    fn unsafe_headers_are_dropped() {
        assert!(safe_header("x-provider", "echo-1"));
        assert!(!safe_header("x-bad", "a\r\nInjected: 1"));
        assert!(!safe_header("x bad", "v"));
        assert!(!safe_header("", "v"));
    }
}
