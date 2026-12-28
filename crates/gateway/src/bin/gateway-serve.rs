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
//! Hardening (wave 21): bounded connection threads
//! (`GATEWAY_MAX_CONNECTIONS`, default 128; excess gets 503 +
//! `Retry-After`), per-socket read/write idle timeouts
//! (`GATEWAY_READ_TIMEOUT_SECS` 30 / `GATEWAY_WRITE_TIMEOUT_SECS`
//! 60), Host validation (loopback binds only accept loopback
//! Hosts — DNS-rebinding defence; override with
//! `GATEWAY_ALLOWED_HOSTS=host[,host:port...]` or `*`), Origin /
//! `Sec-Fetch-Site` checks on cross-origin browser requests
//! (allow-list via `GATEWAY_ALLOWED_ORIGINS=origin[,...]`), and
//! `/metrics` restricted to loopback peers unless admin auth is
//! configured (then the admin token/session is required by the
//! library on every peer).
//!
//! Routes: everything `Gateway::handle_http` serves (health/healthz/
//! readyz/metrics, models + retrieve, chat, messages, count_tokens,
//! responses, embeddings, Gemini generateContent, virtual-key and
//! preset/snapshot admin). API key from `Authorization: Bearer ..` or
//! `x-api-key: ..`. Request bodies over the gateway limit get 413.

use std::io::{Read, Write};
use std::net::{IpAddr, TcpListener};
use std::sync::atomic::{AtomicUsize, Ordering};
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
    let cfg = Arc::new(ServeConfig::from_env(&bind));
    let active = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        // Thread cap: a connection flood must not spawn unbounded
        // threads (slowloris / fd exhaustion). Excess connections
        // get an immediate 503 + Retry-After, never a hang.
        if active.fetch_add(1, Ordering::SeqCst) >= cfg.max_connections {
            active.fetch_sub(1, Ordering::SeqCst);
            let _ = stream.set_write_timeout(Some(cfg.write_timeout));
            let err = unified_gateway::errors::GatewayError::overloaded(
                "gateway connection limit reached; retry shortly", 1);
            let (status, v) = err.render("openai");
            write_buffered(&mut stream, status, "application/json",
                           &err.headers(), &v.to_string());
            continue;
        }
        let _ = stream.set_read_timeout(Some(cfg.read_timeout));
        let _ = stream.set_write_timeout(Some(cfg.write_timeout));
        let peer_loopback = stream
            .peer_addr()
            .map(|a| ip_is_loopback(a.ip()))
            .unwrap_or(false);
        let gw = Arc::clone(&gw);
        let cfg = Arc::clone(&cfg);
        let active = Arc::clone(&active);
        std::thread::spawn(move || {
            let _guard = ConnGuard(active);
            handle_conn(&mut stream, &gw, &cfg, peer_loopback)
        });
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

fn handle_conn(
    stream: &mut std::net::TcpStream,
    gw: &Gateway,
    cfg: &ServeConfig,
    peer_loopback: bool,
) {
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
                if header_end.is_none() && buf.len() > 65_536 {
                    bad_framing = Some("request headers too large");
                    break;
                }
                if content_len > 32 * 1024 * 1024 {
                    break; // answered 413 below without reading it all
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
    let version = it.next().unwrap_or("").to_string();
    if method.is_empty()
        || !method.bytes().all(|b| b.is_ascii_uppercase() || b == b'-')
        || !target.starts_with('/')
        || !matches!(version.as_str(), "HTTP/1.0" | "HTTP/1.1")
    {
        let err = unified_gateway::errors::GatewayError::invalid(
            "request_line", "malformed HTTP request line");
        let (status, v) = err.render("openai");
        write_buffered(stream, status, "application/json", &[], &v.to_string());
        return;
    }
    let path = target.split('?').next().unwrap_or("").to_string();
    let api_key = extract_api_key(&head);
    let headers: Vec<(String, String)> = head.lines().skip(1).filter_map(|line| {
        let (n, v) = line.split_once(':')?;
        Some((n.trim().to_ascii_lowercase(), v.trim().to_string()))
    }).collect();

    // Host / Origin / metrics-peer gate before any dispatch:
    // DNS-rebinding and cross-origin browser abuse are refused
    // here, where bind + peer facts exist.
    if let Err((status, message)) = validate_request(
        cfg, &method, &path, &headers, peer_loopback,
    ) {
        let err = if status == 401 {
            unified_gateway::errors::GatewayError::authentication(message)
        } else if status == 403 {
            unified_gateway::errors::GatewayError::permission(message)
        } else {
            unified_gateway::errors::GatewayError::invalid("host", message)
        };
        let protocol = if path.ends_with("/messages")
            || path.ends_with("/messages/count_tokens") {
            "anthropic"
        } else {
            "openai"
        };
        let (status, v) = err.render(protocol);
        write_buffered(stream, status, "application/json", &[], &v.to_string());
        return;
    }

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


/// Standalone-server hardening configuration (wave 21).
struct ServeConfig {
    bind_loopback: bool,
    max_connections: usize,
    read_timeout: std::time::Duration,
    write_timeout: std::time::Duration,
    allowed_hosts: Vec<String>,
    allowed_origins: Vec<String>,
    /// Admin auth configured in this process (token or OIDC):
    /// remote `/metrics` may then present credentials for the
    /// library to verify; without it remote metrics are refused
    /// outright (a presented header alone proves nothing).
    admin_configured: bool,
}

impl ServeConfig {
    fn from_env(bind: &str) -> Self {
        let env_list = |name: &str| -> Vec<String> {
            std::env::var(name)
                .unwrap_or_default()
                .split(',')
                .map(|v| v.trim().to_ascii_lowercase())
                .filter(|v| !v.is_empty())
                .collect()
        };
        let env_usize = |name: &str, default: usize| -> usize {
            std::env::var(name)
                .ok()
                .and_then(|v| v.trim().parse::<usize>().ok())
                .filter(|v| *v > 0)
                .unwrap_or(default)
        };
        Self {
            bind_loopback: bind.trim().eq_ignore_ascii_case("localhost")
                || bind
                    .trim()
                    .trim_matches(['[', ']'])
                    .parse::<IpAddr>()
                    .map(ip_is_loopback)
                    .unwrap_or(false),
            max_connections: env_usize("GATEWAY_MAX_CONNECTIONS", 128),
            read_timeout: std::time::Duration::from_secs(
                env_usize("GATEWAY_READ_TIMEOUT_SECS", 30) as u64,
            ),
            write_timeout: std::time::Duration::from_secs(
                env_usize("GATEWAY_WRITE_TIMEOUT_SECS", 60) as u64,
            ),
            allowed_hosts: env_list("GATEWAY_ALLOWED_HOSTS"),
            allowed_origins: env_list("GATEWAY_ALLOWED_ORIGINS"),
            admin_configured: ["UNIFIED_GATEWAY_ADMIN_TOKEN", "UNIFIED_ADMIN_TOKEN"]
                .iter()
                .any(|name| {
                    std::env::var(name).is_ok_and(|v| !v.trim().is_empty())
                })
                || std::env::var("UNIFIED_GATEWAY_OIDC_ISSUER")
                    .is_ok_and(|v| !v.trim().is_empty()),
        }
    }
}

/// Decrements the active-connection count when a handler thread
/// ends, however it ends.
struct ConnGuard(Arc<AtomicUsize>);

impl Drop for ConnGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Loopback including IPv4-mapped IPv6 (`::ffff:127.0.0.1`).
fn ip_is_loopback(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => v4.is_loopback(),
            None => v6.is_loopback(),
        },
        IpAddr::V4(v4) => v4.is_loopback(),
    }
}

/// Split an authority (`host`, `host:port`, `[v6]`, `[v6]:port`)
/// into (hostname lowercase without brackets, valid?). Userinfo,
/// whitespace, controls and non-numeric ports are invalid.
fn authority_host(authority: &str) -> Option<String> {
    let authority = authority.trim();
    if authority.is_empty()
        || authority.chars().any(|c| c.is_whitespace() || c.is_control())
        || authority.contains('@')
        || authority.contains('/')
    {
        return None;
    }
    if let Some(rest) = authority.strip_prefix('[') {
        let (host, tail) = rest.split_once(']')?;
        if !tail.is_empty() {
            let port = tail.strip_prefix(':')?;
            port.parse::<u16>().ok()?;
        }
        let ip: IpAddr = host.parse().ok()?;
        return Some(match ip {
            IpAddr::V6(v6) => v6
                .to_ipv4_mapped()
                .map(|v4| v4.to_string())
                .unwrap_or_else(|| v6.to_string()),
            IpAddr::V4(v4) => v4.to_string(),
        });
    }
    let host = match authority.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') => {
            port.parse::<u16>().ok()?;
            host
        }
        _ => authority,
    };
    if host.is_empty()
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_'))
    {
        return None;
    }
    Some(host.trim_end_matches('.').to_ascii_lowercase())
}

fn host_is_loopback_name(host: &str) -> bool {
    host == "localhost"
        || host.ends_with(".localhost")
        || host
            .parse::<IpAddr>()
            .map(ip_is_loopback)
            .unwrap_or(false)
}

/// Host / Origin / metrics-peer validation. Returns
/// `(status, message)` on refusal.
fn validate_request(
    cfg: &ServeConfig,
    method: &str,
    path: &str,
    headers: &[(String, String)],
    peer_loopback: bool,
) -> Result<(), (u16, &'static str)> {
    let values = |name: &str| -> Vec<&str> {
        headers
            .iter()
            .filter(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.trim())
            .collect()
    };
    // Exactly one well-formed Host (HTTP/1.1 requires it; a
    // duplicate is a smuggling/rebinding shape).
    let hosts = values("host");
    if hosts.len() != 1 {
        return Err((400, "exactly one Host header is required"));
    }
    let authority = hosts[0].to_ascii_lowercase();
    let host = authority_host(&authority)
        .ok_or((400, "invalid Host header"))?;
    if cfg.allowed_hosts.iter().any(|h| h == "*") {
        // Operator explicitly disabled the Host allow-list.
    } else if !cfg.allowed_hosts.is_empty() {
        let allowed = cfg
            .allowed_hosts
            .iter()
            .any(|entry| entry == &authority || entry == &host);
        if !allowed {
            return Err((403, "Host header is not in GATEWAY_ALLOWED_HOSTS"));
        }
    } else if cfg.bind_loopback && !host_is_loopback_name(&host) {
        // A loopback bind reached under a public name is the
        // DNS-rebinding shape: the browser thinks it is talking
        // to the attacker's origin.
        return Err((
            403,
            "Host header does not name this loopback gateway; \
             set GATEWAY_ALLOWED_HOSTS if this name is intended",
        ));
    }
    // Origin: same-origin, loopback-to-loopback, or allow-listed.
    let origins = values("origin");
    if origins.len() > 1 {
        return Err((400, "duplicate Origin headers"));
    }
    let mut origin_allowed = false;
    if let Some(origin) = origins.first() {
        let origin_l = origin.to_ascii_lowercase();
        if cfg
            .allowed_origins
            .iter()
            .any(|o| o == "*" || o == &origin_l)
        {
            origin_allowed = true;
        } else if *origin == "null" {
            return Err((403, "Origin: null is not accepted"));
        } else {
            let origin_authority = origin_l
                .strip_prefix("http://")
                .or_else(|| origin_l.strip_prefix("https://"))
                .filter(|rest| !rest.contains('/'))
                .ok_or((400, "invalid Origin header"))?;
            let origin_host = authority_host(origin_authority)
                .ok_or((400, "invalid Origin header"))?;
            origin_allowed = origin_authority == authority
                || (cfg.bind_loopback && host_is_loopback_name(&origin_host));
            if !origin_allowed {
                return Err((
                    403,
                    "cross-origin browser requests are not accepted; \
                     set GATEWAY_ALLOWED_ORIGINS if this origin is intended",
                ));
            }
        }
    }
    // Browser form posts may carry no Origin on some paths but
    // always carry Sec-Fetch-Site in modern browsers.
    let mutating = !matches!(method, "GET" | "HEAD" | "OPTIONS");
    if mutating
        && !origin_allowed
        && values("sec-fetch-site")
            .iter()
            .any(|v| v.eq_ignore_ascii_case("cross-site"))
    {
        return Err((403, "cross-site browser requests are not accepted"));
    }
    // Metrics: loopback peers, or remote peers only when admin
    // auth is configured for the library to verify.
    if path == "/metrics" && !peer_loopback && !cfg.admin_configured {
        return Err((
            401,
            "metrics require a loopback peer or configured admin auth",
        ));
    }
    Ok(())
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

    fn test_cfg(bind_loopback: bool) -> ServeConfig {
        ServeConfig {
            bind_loopback,
            max_connections: 2,
            read_timeout: std::time::Duration::from_secs(1),
            write_timeout: std::time::Duration::from_secs(1),
            allowed_hosts: Vec::new(),
            allowed_origins: Vec::new(),
            admin_configured: false,
        }
    }

    fn hdrs(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(n, v)| (n.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn host_origin_and_metrics_gate() {
        let cfg = test_cfg(true);
        // Loopback bind: loopback Host ok, public Host (rebinding)
        // refused, missing/duplicate Host refused.
        assert!(validate_request(
            &cfg, "GET", "/healthz", &hdrs(&[("host", "127.0.0.1:18787")]), true,
        )
        .is_ok());
        assert!(validate_request(
            &cfg, "GET", "/healthz", &hdrs(&[("host", "[::ffff:127.0.0.1]:18787")]), true,
        )
        .is_ok());
        assert_eq!(
            validate_request(
                &cfg, "POST", "/v1/chat/completions",
                &hdrs(&[("host", "evil.example")]), true,
            )
            .unwrap_err()
            .0,
            403
        );
        assert_eq!(
            validate_request(&cfg, "GET", "/healthz", &hdrs(&[]), true)
                .unwrap_err()
                .0,
            400
        );
        assert_eq!(
            validate_request(
                &cfg, "GET", "/healthz",
                &hdrs(&[("host", "127.0.0.1"), ("host", "127.0.0.1")]), true,
            )
            .unwrap_err()
            .0,
            400
        );
        // Cross-origin browser POST refused; same-origin and
        // loopback origins accepted; allow-list overrides.
        assert_eq!(
            validate_request(
                &cfg, "POST", "/v1/chat/completions",
                &hdrs(&[
                    ("host", "127.0.0.1:18787"),
                    ("origin", "https://evil.example"),
                ]),
                true,
            )
            .unwrap_err()
            .0,
            403
        );
        assert!(validate_request(
            &cfg, "POST", "/v1/chat/completions",
            &hdrs(&[
                ("host", "127.0.0.1:18787"),
                ("origin", "http://localhost:3000"),
            ]),
            true,
        )
        .is_ok());
        assert_eq!(
            validate_request(
                &cfg, "POST", "/admin/api/x",
                &hdrs(&[
                    ("host", "127.0.0.1"),
                    ("sec-fetch-site", "cross-site"),
                ]),
                true,
            )
            .unwrap_err()
            .0,
            403
        );
        // Metrics: remote peer refused without admin auth,
        // loopback peer accepted.
        assert_eq!(
            validate_request(
                &cfg, "GET", "/metrics", &hdrs(&[("host", "127.0.0.1")]), false,
            )
            .unwrap_err()
            .0,
            401
        );
        assert!(validate_request(
            &cfg, "GET", "/metrics", &hdrs(&[("host", "127.0.0.1")]), true,
        )
        .is_ok());
        // Public bind accepts public Hosts; allow-list narrows.
        let mut public = test_cfg(false);
        assert!(validate_request(
            &public, "GET", "/healthz", &hdrs(&[("host", "gw.example:443")]), false,
        )
        .is_ok());
        public.allowed_hosts = vec!["gw.example".into()];
        assert_eq!(
            validate_request(
                &public, "GET", "/healthz", &hdrs(&[("host", "other.example")]), false,
            )
            .unwrap_err()
            .0,
            403
        );
    }
}
