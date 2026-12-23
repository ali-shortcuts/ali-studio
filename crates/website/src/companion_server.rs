//! Companion endpoint HTTP server (wave 6, lane E).
//!
//! Serves the two routes the extension uses, on loopback only, with
//! [`CompanionAuth`] required on every request:
//!   GET  /api/companion/poll    -> 204, or one queued CompanionCommand
//!   POST /api/companion/report  -> 200 {"ok":true}
//! Anything else is 404; unauthenticated companion requests are
//! 401/403/429 with a stable machine code and no token echo.
//!
//! Reports are kept in memory only (never written to disk, logs, or
//! bugs.jsonl), tab URLs are stripped of query/fragment, and tabs
//! outside the 8 known sites are dropped before storage.
//!
//! This is the companion-endpoint code the unified binary embeds;
//! `companion-endpoint` (bin) runs it standalone until the unified
//! `serve` command wires it in.

use crate::companion_auth::CompanionAuth;
use crate::one_browser::{sanitize_url, tab_matches_site, CompanionCommand, CompanionReport};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const MAX_REQUEST_BYTES: usize = 256 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(10);

pub struct CompanionState {
    pub auth: CompanionAuth,
    queue: VecDeque<CompanionCommand>,
    last_report: Option<CompanionReport>,
}

impl CompanionState {
    pub fn new(auth: CompanionAuth) -> Self {
        Self { auth, queue: VecDeque::new(), last_report: None }
    }

    /// Queue a command for the extension's next poll. Only the
    /// allowlisted site commands exist (`open_site` validates the
    /// site id), so a queued command can never carry an arbitrary URL.
    pub fn queue_command(&mut self, cmd: CompanionCommand) {
        // Bounded: stale commands for a browser that never polls
        // must not accumulate without limit; oldest drops first.
        if self.queue.len() >= 64 {
            self.queue.pop_front();
        }
        self.queue.push_back(cmd);
    }

    pub fn last_report(&self) -> Option<&CompanionReport> {
        self.last_report.as_ref()
    }
}

pub type SharedState = Arc<Mutex<CompanionState>>;

/// Bind loopback only and serve until the listener errors. `port`
/// 0 picks an ephemeral port (tests); returns the bound port via
/// `on_bound` before serving.
pub fn serve(
    state: SharedState,
    port: u16,
    on_bound: impl FnOnce(u16),
) -> Result<(), String> {
    let listener = TcpListener::bind(("127.0.0.1", port))
        .map_err(|e| format!("companion endpoint: cannot bind 127.0.0.1:{port}: {e}"))?;
    let bound_port = listener
        .local_addr()
        .map_err(|e| format!("companion endpoint: {e}"))?
        .port();
    on_bound(bound_port);
    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                let state = Arc::clone(&state);
                std::thread::spawn(move || handle_conn(stream, state, bound_port));
            }
            Err(_) => break,
        }
    }
    Ok(())
}

struct Request {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

fn read_request(stream: &mut TcpStream) -> Option<Request> {
    // Wave 12: one overall deadline for the whole request, not a
    // per-read timeout a slow-drip client can reset forever.
    let deadline = std::time::Instant::now() + IO_TIMEOUT;
    let arm_timeout = |stream: &TcpStream| -> Option<()> {
        let left = deadline.checked_duration_since(std::time::Instant::now())?;
        if left.is_zero() {
            return None;
        }
        let _ = stream.set_read_timeout(Some(left));
        let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
        Some(())
    };
    arm_timeout(stream)?;
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8192];
    let header_end = loop {
        if let Some(pos) = find(&buf, b"\r\n\r\n") {
            break pos + 4;
        }
        if buf.len() > MAX_REQUEST_BYTES {
            return None;
        }
        arm_timeout(stream)?;
        match stream.read(&mut chunk) {
            Ok(0) => return None,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(_) => return None,
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = head.lines();
    let request_line = lines.next()?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?.to_string();
    let path = parts.next()?.split('?').next()?.to_string();
    // Exactly `METHOD path HTTP/1.x`; anything else is not the
    // extension and is refused rather than guessed at.
    let version = parts.next()?;
    if parts.next().is_some() || !matches!(version, "HTTP/1.0" | "HTTP/1.1") {
        return None;
    }
    let mut headers = Vec::new();
    let mut content_length = 0usize;
    let mut seen_content_length = false;
    for line in lines {
        if line.is_empty() {
            continue;
        }
        // Folded (obs-fold) lines and lines without a colon are
        // header-smuggling shapes; the real extension never sends
        // them. Duplicate security headers are ambiguous (auth
        // reads the first, another layer might read the last), so
        // they refuse closed too.
        if line.starts_with([' ', '\t']) {
            return None;
        }
        let (name, value) = line.split_once(':')?;
        let name = name.trim().to_ascii_lowercase();
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return None;
        }
        let value = value.trim().to_string();
        if matches!(
            name.as_str(),
            "host"
                | "origin"
                | "sec-fetch-site"
                | "content-length"
                | "transfer-encoding"
                | crate::companion_auth::TOKEN_HEADER
        ) && headers.iter().any(|(n, _): &(String, String)| *n == name)
        {
            return None;
        }
        if name == "transfer-encoding" {
            // Chunked bodies are not implemented; refuse instead of
            // reading an empty body and misjudging the request.
            return None;
        }
        if name == "content-length" {
            seen_content_length = true;
            content_length = value.parse().ok()?;
            if content_length > MAX_REQUEST_BYTES {
                return None;
            }
        }
        headers.push((name, value));
        if headers.len() > 64 {
            return None;
        }
    }
    let _ = seen_content_length;
    let mut body = buf[header_end..].to_vec();
    while body.len() < content_length {
        arm_timeout(stream)?;
        match stream.read(&mut chunk) {
            Ok(0) => return None,
            Ok(n) => body.extend_from_slice(&chunk[..n]),
            Err(_) => return None,
        }
    }
    body.truncate(content_length);
    Some(Request { method, path, headers, body })
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn respond(stream: &mut TcpStream, status: u16, body: &str) {
    let reason = match status {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        429 => "Too Many Requests",
        _ => "Error",
    };
    let payload = if status == 204 { "" } else { body };
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
    let _ = stream.write_all(response.as_bytes());
}

/// Drop non-site tabs and strip query/fragment from every URL before
/// a report is stored or shown anywhere.
fn sanitize_report(mut report: CompanionReport) -> CompanionReport {
    report.tabs.retain(|tab| {
        crate::sites().iter().any(|site| tab_matches_site(&tab.url, site.id))
    });
    // Bounded storage: at most a few tabs per known site, titles
    // capped (a report body is 256 KiB of attacker-shaped text).
    report.tabs.truncate(64);
    for tab in &mut report.tabs {
        tab.url = sanitize_url(&tab.url);
        if tab.title.chars().count() > 200 {
            tab.title = tab.title.chars().take(200).collect();
        }
    }
    // Wave 12: signals for a page that is not one of the 8 sites
    // (a bank tab, say) are dropped whole — previously its URL and
    // visible text were stored. Signals must also belong to the
    // reported site when one is named.
    let signals_ok = report.signals.as_ref().is_some_and(|signals| {
        crate::sites().iter().any(|site| {
            tab_matches_site(&signals.url, site.id)
                && report
                    .site_id
                    .as_deref()
                    .is_none_or(|named| named == site.id)
        })
    });
    if !signals_ok {
        report.signals = None;
    }
    if let Some(signals) = &mut report.signals {
        signals.url = sanitize_url(&signals.url);
        if signals.title.chars().count() > 200 {
            signals.title = signals.title.chars().take(200).collect();
        }
        if signals.visible_text.len() > 6000 {
            let mut cut = 6000;
            while cut > 0 && !signals.visible_text.is_char_boundary(cut) {
                cut -= 1;
            }
            signals.visible_text.truncate(cut);
        }
        if let Some(error) = &mut signals.error_text {
            if error.len() > 1000 {
                let mut cut = 1000;
                while cut > 0 && !error.is_char_boundary(cut) {
                    cut -= 1;
                }
                error.truncate(cut);
            }
        }
    }
    report
}

fn handle_conn(mut stream: TcpStream, state: SharedState, bound_port: u16) {
    let Some(req) = read_request(&mut stream) else {
        respond(&mut stream, 400, "{\"ok\":false,\"error\":\"bad_request\"}");
        return;
    };
    let is_poll = req.method == "GET" && req.path == "/api/companion/poll";
    let is_report = req.method == "POST" && req.path == "/api/companion/report";
    if !is_poll && !is_report {
        respond(&mut stream, 404, "{\"ok\":false,\"error\":\"not_found\"}");
        return;
    }
    let mut guard = match state.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    if let Err(rejection) = guard.auth.verify(&req.headers, bound_port) {
        let body = format!(
            "{{\"ok\":false,\"error\":\"{}\"}}",
            rejection.code
        );
        respond(&mut stream, rejection.status, &body);
        return;
    }
    if is_poll {
        match guard.queue.pop_front() {
            Some(cmd) => {
                let body = serde_json::to_string(&cmd)
                    .unwrap_or_else(|_| "{\"action\":\"list\"}".to_string());
                respond(&mut stream, 200, &body);
            }
            None => respond(&mut stream, 204, ""),
        }
    } else {
        match serde_json::from_slice::<CompanionReport>(&req.body) {
            Ok(report) => {
                guard.last_report = Some(sanitize_report(report));
                respond(&mut stream, 200, "{\"ok\":true}");
            }
            Err(_) => respond(
                &mut stream,
                400,
                "{\"ok\":false,\"error\":\"bad_report\"}",
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::companion_auth::CompanionAuth;
    use std::io::{Read, Write};

    fn start(tag: &str) -> (u16, String, SharedState, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "unified-companion-server-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (auth, code) = CompanionAuth::load_or_create(&dir).unwrap();
        let state: SharedState = Arc::new(Mutex::new(CompanionState::new(auth)));
        let (tx, rx) = std::sync::mpsc::channel();
        let server_state = Arc::clone(&state);
        std::thread::spawn(move || {
            let _ = serve(server_state, 0, |port| {
                let _ = tx.send(port);
            });
        });
        (rx.recv().unwrap(), code.unwrap(), state, dir)
    }

    fn http(port: u16, raw: &str) -> (u16, String) {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream.write_all(raw.as_bytes()).unwrap();
        let mut out = String::new();
        let _ = stream.read_to_string(&mut out);
        let status: u16 = out
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        (status, out)
    }

    #[test]
    fn endpoint_rejects_unauthenticated_and_accepts_paired() {
        let (port, code, state, dir) = start("auth");
        let poll = |extra: &str| {
            format!(
                "GET /api/companion/poll HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{extra}\r\n"
            )
        };
        // No token / wrong token: 401, and the response never echoes it.
        assert_eq!(http(port, &poll("")).0, 401);
        let (status, body) = http(port, &poll("X-Companion-Token: WRONG-CODE\r\n"));
        assert_eq!(status, 401);
        assert!(!body.contains("WRONG-CODE"));
        // Web origin with the right token: 403.
        let (status, _) = http(
            port,
            &poll(&format!(
                "X-Companion-Token: {code}\r\nOrigin: https://evil.example\r\n"
            )),
        );
        assert_eq!(status, 403);
        // Paired token: 204 (nothing queued), then the queued command.
        assert_eq!(
            http(port, &poll(&format!("X-Companion-Token: {code}\r\n"))).0,
            204
        );
        state
            .lock()
            .unwrap()
            .queue_command(CompanionCommand::open_site("arena").unwrap());
        let (status, body) =
            http(port, &poll(&format!("X-Companion-Token: {code}\r\n")));
        assert_eq!(status, 200);
        assert!(body.contains("\"action\":\"open\""));
        assert!(body.contains("https://arena.ai/"));

        // Report: unauthenticated rejected, paired accepted + sanitized.
        let report = "{\"tabs\":[{\"id\":1,\"url\":\"https://arena.ai/chat?token=secret\",\"title\":\"Arena\",\"active\":true},{\"id\":2,\"url\":\"https://bank.example/\",\"title\":\"Bank\",\"active\":false}]}";
        let post = |extra: &str| {
            format!(
                "POST /api/companion/report HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\
                 Content-Type: application/json\r\nContent-Length: {}\r\n{extra}\r\n{report}",
                report.len()
            )
        };
        assert_eq!(http(port, &post("")).0, 401);
        assert_eq!(
            http(port, &post(&format!("X-Companion-Token: {code}\r\n"))).0,
            200
        );
        let guard = state.lock().unwrap();
        let stored = guard.last_report().unwrap();
        assert_eq!(stored.tabs.len(), 1, "non-site tab dropped");
        assert_eq!(stored.tabs[0].url, "https://arena.ai/chat");
        drop(guard);

        // Unknown route and revocation.
        assert_eq!(
            http(
                port,
                &format!("GET /admin HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n")
            )
            .0,
            404
        );
        state.lock().unwrap().auth.revoke().unwrap();
        assert_eq!(
            http(port, &poll(&format!("X-Companion-Token: {code}\r\n"))).0,
            401
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wave12_duplicate_folded_headers_and_non_site_signals() {
        let (port, code, state, dir) = start("wave12");
        // Duplicate token header: ambiguous, refused as bad request
        // even though the first value is correct.
        let dup = format!(
            "GET /api/companion/poll HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\
             X-Companion-Token: {code}\r\nX-Companion-Token: WRONG\r\n\r\n"
        );
        assert_eq!(http(port, &dup).0, 400);
        // Obs-fold line smuggling a second token: refused.
        let folded = format!(
            "GET /api/companion/poll HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\
             X-Companion-Token: {code}\r\n X-Companion-Token: WRONG\r\n\r\n"
        );
        assert_eq!(http(port, &folded).0, 400);
        // Signals from a non-site page are dropped whole.
        let report = "{\"tabs\":[],\"site_id\":\"arena\",\"signals\":{\"url\":\"https://bank.example/account\",\"title\":\"Bank\",\"visible_text\":\"balance secret\"}}";
        let post = format!(
            "POST /api/companion/report HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\n\
             X-Companion-Token: {code}\r\n\r\n{report}",
            report.len()
        );
        assert_eq!(http(port, &post).0, 200);
        let guard = state.lock().unwrap();
        assert!(guard.last_report().unwrap().signals.is_none());
        drop(guard);
        // Userinfo credentials never survive URL sanitization.
        assert_eq!(
            sanitize_url("https://user:pass@arena.ai/chat?x=1"),
            "https://arena.ai/chat"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
