//! Telegram Bot API client: lawful Bot-API-only access to groups and
//! channels where the owner's bot is an administrator.
//!
//! - Transport is a trait: [`HttpTransport`] talks HTTPS to
//!   `api.telegram.org` (rustls + web roots, same stack as the news
//!   crate); [`MockTransport`] scripts responses for tests. Plain HTTP
//!   is accepted only for loopback, so tests can live-prove the real
//!   HTTP path against a local mock server while production can never
//!   send the token in clear text.
//! - The token lives only in the request path. Errors are redacted
//!   before they can reach logs or the monitor.
//! - Destructive calls (restrict/ban/unban) require a
//!   [`HumanConfirmation`] bound to that exact action.
//! - Deliberately absent, by policy: spam, forced member adding,
//!   mass/fake reporting, artificial views/reactions, user-session
//!   scraping, unban/limit bypass. There is no code path for them.

use crate::model::{
    host_is_nonpublic, redact_token_like, BotToken, Chat, ChatMember, HumanConfirmation,
    Message, ModerationAction, Update, User,
};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Mutex;
use std::time::Duration;

/// Typed Bot API failure. `description` is Telegram's text, redacted.
#[derive(Debug, Clone, PartialEq)]
pub enum ApiError {
    /// Telegram answered `ok:false`.
    Telegram { error_code: i64, description: String, retry_after: Option<i64> },
    /// Network / TLS / HTTP-layer failure (message redacted).
    Transport(String),
    /// Response was not the documented envelope.
    Malformed(String),
    /// A destructive action was attempted without matching human
    /// confirmation. Nothing was sent.
    NotConfirmed,
    /// Rejected locally before any request (empty/oversized text,
    /// invalid invite bounds): nothing was sent, never retry as-is.
    InvalidRequest(String),
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::Telegram { error_code, description, retry_after } => {
                write!(f, "Telegram error {error_code}: {description}")?;
                if let Some(s) = retry_after {
                    write!(f, " (retry after {s}s)")?;
                }
                Ok(())
            }
            ApiError::Transport(m) => write!(f, "transport error: {m}"),
            ApiError::Malformed(m) => write!(f, "malformed Bot API response: {m}"),
            ApiError::NotConfirmed => {
                write!(f, "destructive action blocked: no matching human confirmation")
            }
            ApiError::InvalidRequest(m) => write!(f, "invalid request (not sent): {m}"),
        }
    }
}
impl std::error::Error for ApiError {}

impl ApiError {
    /// Stable monitor cause code (no free text, no secrets).
    pub fn cause_code(&self) -> String {
        match self {
            ApiError::Telegram { error_code, .. } => format!("TELEGRAM_API_{error_code}"),
            ApiError::Transport(_) => "TELEGRAM_TRANSPORT_FAILED".to_string(),
            ApiError::Malformed(_) => "TELEGRAM_RESPONSE_MALFORMED".to_string(),
            ApiError::NotConfirmed => "TELEGRAM_ACTION_NOT_CONFIRMED".to_string(),
            ApiError::InvalidRequest(_) => "TELEGRAM_REQUEST_INVALID".to_string(),
        }
    }
    pub fn retryable(&self) -> bool {
        matches!(self, ApiError::Transport(_))
            || matches!(self, ApiError::Telegram { error_code: 429 | 500..=599, .. })
    }
    /// Telegram error code, when Telegram answered at all.
    pub fn error_code(&self) -> Option<i64> {
        match self {
            ApiError::Telegram { error_code, .. } => Some(*error_code),
            _ => None,
        }
    }
    /// True for HTTP 429 flood control. A 429 means Telegram rejected
    /// the request *before* executing it, so retrying after the wait
    /// cannot duplicate a send/moderation effect (unlike a transport
    /// failure, where the outcome is unknown).
    pub fn is_rate_limited(&self) -> bool {
        self.error_code() == Some(429)
    }
    /// True for HTTP 409: a webhook is registered or another
    /// `getUpdates` poller is active. Retrying polling cannot fix
    /// this; the operator must pick one delivery mode.
    pub fn is_conflict(&self) -> bool {
        self.error_code() == Some(409)
    }
    /// Flood-control wait Telegram asked for, in seconds (>= 0).
    pub fn retry_after_secs(&self) -> Option<i64> {
        match self {
            ApiError::Telegram { retry_after, .. } => retry_after.map(|s| s.max(0)),
            _ => None,
        }
    }
}

/// Bounded exponential backoff for retryable Bot API failures, with
/// Telegram's flood-control `retry_after` honoured exactly.
///
/// Rules (wave 12 hardening):
/// - 429 with `retry_after`: wait at least that long (never the old
///   300 s clamp that could retry *before* Telegram's stated wait
///   expired), bounded only by `max_retry_after` so a pathological
///   value cannot park the poller forever; if the cap is hit the next
///   attempt simply earns a fresh 429 with a fresh wait.
/// - Other retryable failures: `base * 2^(failures-1)` capped at
///   `cap`, plus up to +25% jitter so several bots/processes do not
///   retry in lockstep. Jitter only ever *lengthens* the wait.
/// - Non-retryable failures (401, 409, ...) get no delay: callers must
///   stop and surface them, never hammer Telegram.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackoffPolicy {
    pub base: Duration,
    pub cap: Duration,
    pub max_retry_after: Duration,
}

impl Default for BackoffPolicy {
    fn default() -> Self {
        BackoffPolicy {
            base: Duration::from_secs(1),
            cap: Duration::from_secs(60),
            max_retry_after: Duration::from_secs(3_600),
        }
    }
}

impl BackoffPolicy {
    /// Delay before the next attempt, or `None` when the error must
    /// not be retried. `consecutive_failures` is 1 for the first
    /// failure. `jitter_unit` is a caller-supplied value in `0.0..1.0`
    /// (injected so tests are deterministic and the binary owns its
    /// randomness source).
    pub fn delay_for(
        &self,
        error: &ApiError,
        consecutive_failures: u32,
        jitter_unit: f64,
    ) -> Option<Duration> {
        if !error.retryable() {
            return None;
        }
        if let Some(secs) = error.retry_after_secs() {
            let asked = Duration::from_secs(secs.max(1) as u64);
            return Some(asked.min(self.max_retry_after.max(Duration::from_secs(1))));
        }
        let shift = consecutive_failures.saturating_sub(1).min(16);
        // The cap is a cap: a base above it, or jitter on top of it,
        // must not produce a delay beyond the configured maximum.
        let grown = self
            .base
            .checked_mul(1u32.checked_shl(shift).unwrap_or(u32::MAX))
            .unwrap_or(self.cap)
            .min(self.cap);
        let jitter = if jitter_unit.is_finite() {
            jitter_unit.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let extra = grown.mul_f64(0.25 * jitter);
        Some((grown + extra).min(self.cap.max(grown)))
    }
}

/// One Bot API call: POST JSON to `bot<token>/<method>`, return the
/// envelope's `result`. Implementations must redact the token from
/// every error they produce.
pub trait Transport: Send + Sync {
    fn call(&self, token: &BotToken, method: &str, params: &Value) -> Result<Value, ApiError>;

    /// Multipart upload call (wave-18 media send): text `fields` plus
    /// one file part. Default: unsupported, nothing sent. The real
    /// HTTP transport and the mock override it. Implementations must
    /// never log the token, the file bytes or the caption.
    fn call_multipart(
        &self,
        _token: &BotToken,
        method: &str,
        _fields: &[(String, String)],
        _file_field: &str,
        _filename: &str,
        _content_type: &str,
        _bytes: &[u8],
    ) -> Result<Value, ApiError> {
        Err(ApiError::InvalidRequest(format!(
            "transport does not support multipart upload for {method}"
        )))
    }
}

/// Build a `multipart/form-data` body. Field names/values and the
/// filename must already be validated (no quotes/CRLF) by the caller;
/// this is re-checked here so a future caller cannot inject headers.
pub(crate) fn multipart_body(
    boundary: &str,
    fields: &[(String, String)],
    file_field: &str,
    filename: &str,
    content_type: &str,
    bytes: &[u8],
) -> Result<Vec<u8>, ApiError> {
    let clean = |v: &str| !v.chars().any(|c| c == '"' || c == '\r' || c == '\n');
    // Field *values* (e.g. a caption) must not be able to forge extra
    // form fields: no boundary delimiter anywhere in a value.
    let delimiter = format!("--{boundary}");
    if boundary.is_empty()
        || !clean(boundary) || !clean(file_field) || !clean(filename) || !clean(content_type)
        || fields.iter().any(|(k, v)| !clean(k) || v.contains(&delimiter))
        || content_type.contains(';')
    {
        return Err(ApiError::InvalidRequest(
            "multipart field/filename contains a quote or line break".into(),
        ));
    }
    let mut out = Vec::with_capacity(bytes.len() + 1024);
    for (name, value) in fields {
        out.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            )
            .as_bytes(),
        );
    }
    out.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{file_field}\"; \
             filename=\"{filename}\"\r\nContent-Type: {content_type}\r\n\r\n"
        )
        .as_bytes(),
    );
    out.extend_from_slice(bytes);
    out.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    Ok(out)
}

/// Parse the standard `{"ok":bool,"result":...}` envelope.
fn parse_envelope(body: &str, token: &BotToken) -> Result<Value, ApiError> {
    let value: Value = serde_json::from_str(body)
        .map_err(|e| ApiError::Malformed(token.redact(&redact_token_like(&e.to_string()))))?;
    if value.get("ok").and_then(Value::as_bool) == Some(true) {
        return Ok(value.get("result").cloned().unwrap_or(Value::Null));
    }
    let description = value
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("unknown Telegram error");
    Err(ApiError::Telegram {
        error_code: value.get("error_code").and_then(Value::as_i64).unwrap_or(0),
        description: token.redact(&redact_token_like(description)),
        // Documented source is parameters.retry_after; some flood
        // responses carry the wait only in the description text
        // ("Too Many Requests: retry after 12"), so fall back to it
        // rather than retrying blind and earning a longer flood ban.
        retry_after: value
            .get("parameters")
            .and_then(|p| p.get("retry_after"))
            .and_then(Value::as_i64)
            .or_else(|| parse_retry_after_description(description)),
    })
}

/// Extract `retry after <seconds>` from a Telegram error description.
fn parse_retry_after_description(description: &str) -> Option<i64> {
    let lower = description.to_ascii_lowercase();
    let rest = lower.split("retry after").nth(1)?;
    let digits: String = rest
        .trim_start()
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse::<i64>().ok().filter(|s| *s >= 0)
}

// ---------------------------------------------------------------------------
// Real HTTP(S) transport
// ---------------------------------------------------------------------------

/// HTTPS transport to the Bot API. `base` defaults to
/// `https://api.telegram.org`; an `http://` base is accepted only for
/// loopback hosts (local mock servers in tests).
#[derive(Debug, Clone)]
pub struct HttpTransport {
    base: String,
    timeout: Duration,
}

impl Default for HttpTransport {
    fn default() -> Self {
        HttpTransport { base: "https://api.telegram.org".to_string(), timeout: Duration::from_secs(35) }
    }
}

impl HttpTransport {
    pub fn with_base(base: impl Into<String>) -> Result<HttpTransport, String> {
        let base = base.into();
        let trimmed = base.trim_end_matches('/').to_string();
        // The token rides in the request path built from this base,
        // so the base itself must be a plain origin (+ optional path
        // prefix): no credentials, query, fragment, whitespace or
        // control characters that could reshape the request line.
        if trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
            || trimmed.contains(['?', '#', '\\'])
        {
            return Err("Bot API base must be a plain https origin".to_string());
        }
        let (scheme, rest) = trimmed
            .split_once("://")
            .ok_or_else(|| "Bot API base must be https:// (http:// only for loopback)".to_string())?;
        if scheme != "https" && scheme != "http" {
            return Err("Bot API base must be https:// (http:// only for loopback)".to_string());
        }
        let authority = rest.split('/').next().unwrap_or("");
        if authority.is_empty() || authority.contains('@') {
            return Err("Bot API base must have a plain host without credentials".to_string());
        }
        let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
            match v6.split_once(']') {
                Some((h, "")) => (h, None),
                Some((h, p)) => match p.strip_prefix(':') {
                    Some(port) => (h, Some(port)),
                    None => return Err("Bot API base host is malformed".to_string()),
                },
                None => return Err("Bot API base host is malformed".to_string()),
            }
        } else {
            match authority.rsplit_once(':') {
                Some((h, p)) => (h, Some(p)),
                None => (authority, None),
            }
        };
        if host.is_empty() {
            return Err("Bot API base host is malformed".to_string());
        }
        if let Some(port) = port {
            match port.parse::<u32>() {
                Ok(1..=65535) => {}
                _ => return Err("Bot API base port must be 1..=65535".to_string()),
            }
        }
        if scheme == "http" && !matches!(host, "127.0.0.1" | "localhost" | "::1") {
            return Err("plain HTTP Bot API base is only allowed for loopback".to_string());
        }
        Ok(HttpTransport { base: trimmed, timeout: Duration::from_secs(35) })
    }

    /// Returns `(http_status, retry_after_header_secs, body)`. The
    /// status matters (wave 12): a proxy/edge 429 or 5xx may carry no
    /// JSON envelope at all, and treating that as a non-retryable
    /// malformed response used to stop polling outright.
    fn round_trip(
        &self,
        token: &BotToken,
        method: &str,
        params: &Value,
    ) -> Result<(u16, Option<i64>, String), ApiError> {
        let body = serde_json::to_string(params).unwrap_or_else(|_| "{}".to_string());
        self.round_trip_raw(token, method, "application/json", body.as_bytes())
    }

    fn round_trip_raw(
        &self,
        token: &BotToken,
        method: &str,
        content_type: &str,
        body_bytes: &[u8],
    ) -> Result<(u16, Option<i64>, String), ApiError> {
        let (scheme, rest) = self.base.split_once("://").unwrap();
        let (authority, prefix) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, ""),
        };
        let host = authority.rsplit('@').next().unwrap_or(authority);
        let (hostname, port) = match host.rsplit_once(':') {
            Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) => {
                (h.trim_matches(['[', ']']).to_string(), p.parse::<u16>().unwrap_or(443))
            }
            _ => (host.trim_matches(['[', ']']).to_string(), if scheme == "https" { 443 } else { 80 }),
        };
        // The token appears only in this request line, sent over TLS
        // (or loopback in tests); it is never stored or logged.
        let request = format!(
            "POST {prefix}/bot{}/{method} HTTP/1.1\r\nHost: {authority}\r\n\
             Content-Type: {content_type}\r\nContent-Length: {}\r\n\
             Connection: close\r\n\r\n",
            token.expose(),
            body_bytes.len()
        );
        let addr = (hostname.as_str(), port)
            .to_socket_addrs()
            .map_err(|e| ApiError::Transport(token.redact(&format!("DNS lookup failed: {e}"))))?
            .next()
            .ok_or_else(|| ApiError::Transport("DNS lookup returned no address".to_string()))?;
        let tcp = TcpStream::connect_timeout(&addr, self.timeout)
            .map_err(|e| ApiError::Transport(token.redact(&format!("connect failed: {e}"))))?;
        tcp.set_read_timeout(Some(self.timeout)).ok();
        tcp.set_write_timeout(Some(self.timeout)).ok();

        let mut stream: Box<dyn ReadWrite> = if scheme == "https" {
            let mut roots = rustls::RootCertStore::empty();
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            let config = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .map_err(|e| ApiError::Transport(format!("TLS config failed: {e}")))?
            .with_root_certificates(roots)
            .with_no_client_auth();
            let server_name = rustls::pki_types::ServerName::try_from(hostname.clone())
                .map_err(|_| ApiError::Transport("invalid TLS server name".to_string()))?;
            let conn = rustls::ClientConnection::new(std::sync::Arc::new(config), server_name)
                .map_err(|e| ApiError::Transport(format!("TLS setup failed: {e}")))?;
            Box::new(rustls::StreamOwned::new(conn, tcp))
        } else {
            Box::new(tcp)
        };
        stream
            .write_all(request.as_bytes())
            .map_err(|e| ApiError::Transport(token.redact(&format!("write failed: {e}"))))?;
        stream
            .write_all(body_bytes)
            .map_err(|e| ApiError::Transport(token.redact(&format!("write failed: {e}"))))?;
        // Bounded read: a getUpdates batch is far below this cap; an
        // unbounded read would let a broken/hostile endpoint exhaust
        // memory. Truncation surfaces as Malformed/5xx handling below,
        // never as a silently accepted partial envelope.
        const MAX_RESPONSE_BYTES: u64 = 16 * 1024 * 1024;
        let mut raw = Vec::new();
        stream
            .take(MAX_RESPONSE_BYTES + 1)
            .read_to_end(&mut raw)
            .map_err(|e| ApiError::Transport(token.redact(&format!("read failed: {e}"))))?;
        if raw.len() as u64 > MAX_RESPONSE_BYTES {
            return Err(ApiError::Malformed(
                "Bot API response exceeds the 16 MiB safety cap".to_string(),
            ));
        }
        // Split head/body on bytes: chunk sizes count bytes, so
        // decoding first would corrupt any chunk that splits a
        // multi-byte character (Persian text in updates).
        let split = raw
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .ok_or_else(|| ApiError::Malformed("no HTTP header terminator".to_string()))?;
        let head = String::from_utf8_lossy(&raw[..split]).into_owned();
        let payload = &raw[split + 4..];
        let status = head
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|code| code.parse::<u16>().ok())
            .unwrap_or(0);
        let retry_after_header = head.lines().skip(1).find_map(|line| {
            let (name, value) = line.split_once(':')?;
            if name.trim().eq_ignore_ascii_case("retry-after") {
                value.trim().parse::<i64>().ok().filter(|s| *s >= 0)
            } else {
                None
            }
        });
        let body = if head.to_ascii_lowercase().contains("transfer-encoding: chunked") {
            let decoded = dechunk(payload).ok_or_else(|| {
                ApiError::Malformed("chunked Bot API response is truncated or invalid".to_string())
            })?;
            String::from_utf8_lossy(&decoded).into_owned()
        } else {
            String::from_utf8_lossy(payload).into_owned()
        };
        Ok((status, retry_after_header, body))
    }
}

trait ReadWrite: Read + Write {}
impl ReadWrite for TcpStream {}
impl ReadWrite for rustls::StreamOwned<rustls::ClientConnection, TcpStream> {}

fn dechunk(payload: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut rest = payload;
    loop {
        let nl = rest.windows(2).position(|w| w == b"\r\n")?;
        // Chunk extensions ("a; name=value") are legal and ignored.
        let size_text = String::from_utf8_lossy(&rest[..nl]);
        let size_field = size_text.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_field, 16).ok()?;
        if size == 0 {
            return Some(out);
        }
        let start = nl + 2;
        // Checked: a hostile chunk size near usize::MAX must be a
        // malformed response, not an overflow panic / silent truncate.
        let end = start.checked_add(size)?;
        if end > rest.len() {
            return None;
        }
        out.extend_from_slice(&rest[start..end]);
        let next = end.checked_add(2)?;
        if next > rest.len() || &rest[end..next] != b"\r\n" {
            return None;
        }
        rest = &rest[next..];
    }
}

impl Transport for HttpTransport {
    fn call(&self, token: &BotToken, method: &str, params: &Value) -> Result<Value, ApiError> {
        let (status, retry_after_header, body) = self.round_trip(token, method, params)?;
        match parse_envelope(&body, token) {
            Ok(value) => Ok(value),
            Err(err @ ApiError::Telegram { .. }) => {
                // Envelope wins; only fill a missing flood wait from
                // the HTTP Retry-After header.
                if err.retry_after_secs().is_none() && retry_after_header.is_some() {
                    if let ApiError::Telegram {
                        error_code,
                        description,
                        ..
                    } = err
                    {
                        return Err(ApiError::Telegram {
                            error_code,
                            description,
                            retry_after: retry_after_header,
                        });
                    }
                    unreachable!()
                }
                Err(err)
            }
            Err(malformed) => {
                // No usable envelope: let the HTTP status classify
                // retryability so a bare 429/5xx backs off instead of
                // stopping the poller as "malformed".
                if status == 429 || (500..=599).contains(&status) {
                    Err(ApiError::Telegram {
                        error_code: i64::from(status),
                        description: if status == 429 {
                            "Too Many Requests (HTTP 429 without a Bot API envelope)"
                                .to_string()
                        } else {
                            format!("Telegram server error (HTTP {status} without a Bot API envelope)")
                        },
                        retry_after: retry_after_header
                            .or_else(|| parse_retry_after_description(&body)),
                    })
                } else {
                    Err(malformed)
                }
            }
        }
    }

    fn call_multipart(
        &self,
        token: &BotToken,
        method: &str,
        fields: &[(String, String)],
        file_field: &str,
        filename: &str,
        content_type: &str,
        bytes: &[u8],
    ) -> Result<Value, ApiError> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let boundary = format!("----unified-telegram-{:x}-{:x}", nanos, bytes.len());
        let body = multipart_body(&boundary, fields, file_field, filename, content_type, bytes)?;
        let (status, retry_after_header, text) = self.round_trip_raw(
            token,
            method,
            &format!("multipart/form-data; boundary={boundary}"),
            &body,
        )?;
        // Same bare-status classification as the JSON path: a proxy
        // 429/5xx without an envelope is retryable flood/server
        // trouble, not a malformed response.
        match parse_envelope(&text, token) {
            Err(ApiError::Malformed(_)) if status == 429 || (500..=599).contains(&status) => {
                Err(ApiError::Telegram {
                    error_code: i64::from(status),
                    description: if status == 429 {
                        "Too Many Requests (HTTP 429 without a Bot API envelope)".to_string()
                    } else {
                        format!("Telegram server error (HTTP {status} without a Bot API envelope)")
                    },
                    retry_after: retry_after_header
                        .or_else(|| parse_retry_after_description(&text)),
                })
            }
            other => other,
        }
    }
}

// ---------------------------------------------------------------------------
// Mock transport (tests / offline proof)
// ---------------------------------------------------------------------------

/// Scripted transport: queue `(method, result-or-error)` responses and
/// inspect every call afterwards. Records method + params only — the
/// token is never recorded.
/// One recorded mock multipart call: shape only, never file bytes
/// or caption text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultipartCall {
    pub method: String,
    pub field_names: Vec<String>,
    pub file_field: String,
    pub filename: String,
    pub content_type: String,
    pub byte_len: usize,
}

#[derive(Default)]
pub struct MockTransport {
    script: Mutex<VecDeque<(String, Result<Value, ApiError>)>>,
    pub calls: Mutex<Vec<(String, Value)>>,
    pub multipart_calls: Mutex<Vec<MultipartCall>>,
}

impl MockTransport {
    pub fn new() -> MockTransport {
        MockTransport::default()
    }
    pub fn expect_ok(&self, method: &str, result: Value) {
        self.script.lock().unwrap().push_back((method.to_string(), Ok(result)));
    }
    pub fn expect_err(&self, method: &str, error: ApiError) {
        self.script.lock().unwrap().push_back((method.to_string(), Err(error)));
    }
    /// Script one flood-control rejection (HTTP 429 + `retry_after`).
    pub fn expect_rate_limited(&self, method: &str, retry_after_secs: i64) {
        self.expect_err(
            method,
            ApiError::Telegram {
                error_code: 429,
                description: format!("Too Many Requests: retry after {retry_after_secs}"),
                retry_after: Some(retry_after_secs),
            },
        );
    }
    pub fn call_count(&self) -> usize {
        self.calls.lock().unwrap().len()
    }
}

impl Transport for MockTransport {
    fn call(&self, _token: &BotToken, method: &str, params: &Value) -> Result<Value, ApiError> {
        self.calls.lock().unwrap().push((method.to_string(), params.clone()));
        let (expected, result) = self
            .script
            .lock()
            .unwrap()
            .pop_front()
            .ok_or_else(|| ApiError::Transport(format!("mock: no scripted response for {method}")))?;
        if expected != method {
            return Err(ApiError::Transport(format!(
                "mock: expected {expected}, got {method}"
            )));
        }
        result
    }

    fn call_multipart(
        &self,
        _token: &BotToken,
        method: &str,
        fields: &[(String, String)],
        file_field: &str,
        filename: &str,
        content_type: &str,
        bytes: &[u8],
    ) -> Result<Value, ApiError> {
        self.multipart_calls.lock().unwrap().push(MultipartCall {
            method: method.to_string(),
            field_names: fields.iter().map(|(k, _)| k.clone()).collect(),
            file_field: file_field.to_string(),
            filename: filename.to_string(),
            content_type: content_type.to_string(),
            byte_len: bytes.len(),
        });
        let (expected, result) = self
            .script
            .lock()
            .unwrap()
            .pop_front()
            .ok_or_else(|| ApiError::Transport(format!("mock: no scripted response for {method}")))?;
        if expected != method {
            return Err(ApiError::Transport(format!(
                "mock: expected {expected}, got {method}"
            )));
        }
        result
    }
}

// ---------------------------------------------------------------------------
// Client
// ---------------------------------------------------------------------------

/// Sanitized `getWebhookInfo` result for readiness/doctor surfaces.
/// The webhook URL itself is deliberately *not* carried: operators
/// sometimes embed a secret path segment in it, and no readiness
/// output, log or monitor event may echo it. Only presence, backlog
/// and the (redacted) last delivery error are exposed.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WebhookInfo {
    pub webhook_active: bool,
    pub pending_update_count: i64,
    pub last_error_date: Option<i64>,
    pub last_error_message: Option<String>,
    pub max_connections: Option<i64>,
    pub allowed_updates: Vec<String>,
    /// Wave 20: a custom certificate was uploaded with setWebhook.
    #[serde(default)]
    pub has_custom_certificate: bool,
    /// Wave 20: last failed `getUpdates` synchronization (polling
    /// side), when Telegram reports one.
    #[serde(default)]
    pub last_synchronization_error_date: Option<i64>,
    /// Wave 20: whether Telegram resolved an IP for the webhook
    /// host. Presence only — the address itself is not carried.
    #[serde(default)]
    pub ip_address_present: bool,
}

/// Wave-20 derived webhook health for dashboard/readiness surfaces:
/// counts and English only, never the URL or secret.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WebhookHealth {
    pub active: bool,
    /// Polling (`getUpdates`) will earn 409 while this is true.
    pub polling_conflict: bool,
    pub pending_update_count: i64,
    /// `none` / `small` (<=10) / `backlog` (<=100) / `severe`.
    pub backlog_level: String,
    pub last_error_age_secs: Option<i64>,
    pub summary_en: String,
}

impl WebhookInfo {
    pub fn health(&self, now_unix: i64) -> WebhookHealth {
        let backlog_level = match self.pending_update_count {
            i64::MIN..=0 => "none",
            1..=10 => "small",
            11..=100 => "backlog",
            _ => "severe",
        }
        .to_string();
        let last_error_age_secs = self
            .last_error_date
            .map(|d| (now_unix - d).max(0));
        let summary_en = if !self.webhook_active {
            "No webhook registered: polling can run.".to_string()
        } else if self.pending_update_count > 100 {
            format!(
                "Webhook active with a severe backlog of {} pending updates; \
                 check the receiver is reachable and answering 200.",
                self.pending_update_count
            )
        } else if self.last_error_message.is_some() {
            format!(
                "Webhook active, {} pending update(s), last delivery error recorded; \
                 polling is refused with 409 while the webhook is registered.",
                self.pending_update_count
            )
        } else {
            format!(
                "Webhook active and healthy, {} pending update(s); \
                 polling is refused with 409 while the webhook is registered.",
                self.pending_update_count
            )
        };
        WebhookHealth {
            active: self.webhook_active,
            polling_conflict: self.webhook_active,
            pending_update_count: self.pending_update_count,
            backlog_level,
            last_error_age_secs,
            summary_en,
        }
    }
}

/// Wave-20 `setWebhook` options. Defaults match the historical
/// `set_webhook(url, secret)` call exactly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetWebhookOptions {
    /// 1..=100 (Telegram default 40 when omitted).
    pub max_connections: Option<i64>,
    /// Drop updates queued before registration (default false:
    /// never silently lose the owner's pending updates).
    pub drop_pending_updates: bool,
    /// Subset of [`ALLOWED_UPDATES`]; `None` = the full list.
    pub allowed_updates: Option<Vec<String>>,
}

impl Default for SetWebhookOptions {
    fn default() -> Self {
        SetWebhookOptions {
            max_connections: None,
            drop_pending_updates: false,
            allowed_updates: None,
        }
    }
}

/// Local `setWebhook` validation (wave 20): Telegram requires an
/// HTTPS URL on port 443/80/88/8443 and a 1-256 char
/// `A-Za-z0-9_-` secret. Refusing locally sends nothing and never
/// echoes the URL path (it may carry a secret segment).
pub fn validate_webhook_registration(
    url: &str,
    secret_token: &str,
    options: &SetWebhookOptions,
) -> Result<(), ApiError> {
    let invalid = |m: &str| ApiError::InvalidRequest(m.into());
    if redact_token_like(url) != url {
        return Err(invalid("webhook url must not contain a bot token"));
    }
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| invalid("webhook url must be https:// (Telegram requirement)"))?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    // Parse host/port for both name and IPv6-literal authorities:
    // an IPv6 webhook previously skipped port validation entirely,
    // and private/loopback hosts were accepted for Telegram to fetch.
    let mut authority_ok = true;
    let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
        match v6.split_once(']') {
            Some((h, "")) => (h, None),
            Some((h, p)) => match p.strip_prefix(':') {
                Some(port) => (h, Some(port)),
                None => { authority_ok = false; (h, None) }
            },
            None => { authority_ok = false; ("", None) }
        }
    } else {
        match authority.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        }
    };
    if !authority_ok
        || authority.is_empty()
        || authority.contains('@')
        || host_is_nonpublic(host)
        || url.len() > 2048
        || url.contains('\\')
        || url.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(invalid(
            "webhook url must have a plain public host without credentials",
        ));
    }
    if let Some(port) = port {
        if port.is_empty()
            || !port.chars().all(|c| c.is_ascii_digit())
            || !matches!(port.parse::<u32>(), Ok(443 | 80 | 88 | 8443))
        {
            return Err(invalid(
                "webhook url port must be one of 443, 80, 88, 8443 (Telegram requirement)",
            ));
        }
    }
    if secret_token.is_empty()
        || secret_token.chars().count() > 256
        || !secret_token
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(invalid(
            "webhook secret must be 1-256 chars of A-Za-z0-9_-",
        ));
    }
    if let Some(max) = options.max_connections {
        if !(1..=100).contains(&max) {
            return Err(invalid("webhook max_connections must be 1..=100"));
        }
    }
    if let Some(allowed) = &options.allowed_updates {
        if allowed.is_empty()
            || allowed.iter().any(|a| !ALLOWED_UPDATES.contains(&a.as_str()))
        {
            return Err(invalid(
                "webhook allowed_updates must be a non-empty subset of the supported update kinds",
            ));
        }
    }
    Ok(())
}

/// Update kinds this section processes (wave 13 adds edited channel
/// posts, reactions, callback queries and polls). `message_reaction`
/// is delivered only when the bot is a chat administrator and the kind
/// is explicitly listed here; `poll_answer` only for non-anonymous
/// polls the bot sent. Unknown future kinds still classify as `Other`.
pub const ALLOWED_UPDATES: &[&str] = &[
    "message",
    "edited_message",
    "channel_post",
    "edited_channel_post",
    "message_reaction",
    "message_reaction_count",
    "callback_query",
    "poll",
    "poll_answer",
    "chat_member",
    "my_chat_member",
    "chat_join_request",
];

/// One structurally malformed element inside a `getUpdates` batch.
/// The batch as a whole must never stall on it (wave 13): valid
/// elements still process, this one is counted and confirmed away.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct InvalidUpdateElement {
    /// Extracted when present and positive, so the offset can be
    /// confirmed past it; `None` when not even the id is readable.
    pub update_id: Option<i64>,
    /// Stable reason code (no payload text, no secrets).
    pub reason_code: String,
}

/// Result of a tolerant `getUpdates` round.
#[derive(Debug, Clone, PartialEq)]
pub struct UpdatesBatch {
    pub updates: Vec<Update>,
    pub invalid: Vec<InvalidUpdateElement>,
}

/// Proactive flood guard for sends (wave 13), complementing reactive
/// 429 handling: Telegram allows roughly 30 messages/second overall,
/// 20/minute to one group and about 1/second to the same chat.
/// Exceeding them earns 429s and can restrict the bot, so scheduled /
/// announcement sends check here first and *defer* instead of firing.
/// Time is injected (milliseconds) for deterministic tests. This only
/// ever slows the owner's own bot down; it is not a limit bypass.
#[derive(Debug, Clone)]
pub struct SendRateLimiter {
    pub per_chat_min_interval_ms: i64,
    pub per_chat_per_minute: usize,
    pub global_per_second: usize,
    per_chat: std::collections::HashMap<i64, Vec<i64>>,
    global: Vec<i64>,
}

impl Default for SendRateLimiter {
    fn default() -> Self {
        SendRateLimiter {
            per_chat_min_interval_ms: 1_000,
            per_chat_per_minute: 20,
            global_per_second: 30,
            per_chat: Default::default(),
            global: Vec::new(),
        }
    }
}

impl SendRateLimiter {
    pub fn new() -> SendRateLimiter {
        SendRateLimiter::default()
    }
    /// `Ok(())` when a send to `chat_id` may proceed at `now_ms`;
    /// otherwise `Err(wait_ms)` — defer, do not drop or burst.
    pub fn check(&self, chat_id: i64, now_ms: i64) -> Result<(), i64> {
        let mut wait = 0i64;
        if let Some(times) = self.per_chat.get(&chat_id) {
            if let Some(last) = times.iter().max() {
                wait = wait.max(last.saturating_add(self.per_chat_min_interval_ms).saturating_sub(now_ms));
            }
            let in_minute: Vec<i64> =
                times.iter().copied().filter(|t| *t > now_ms.saturating_sub(60_000)).collect();
            if in_minute.len() >= self.per_chat_per_minute.max(1) {
                if let Some(oldest) = in_minute.iter().min() {
                    wait = wait.max(oldest.saturating_add(60_000).saturating_sub(now_ms));
                }
            }
        }
        let in_second: Vec<i64> =
            self.global.iter().copied().filter(|t| *t > now_ms.saturating_sub(1_000)).collect();
        if in_second.len() >= self.global_per_second.max(1) {
            if let Some(oldest) = in_second.iter().min() {
                wait = wait.max(oldest.saturating_add(1_000).saturating_sub(now_ms));
            }
        }
        if wait > 0 { Err(wait) } else { Ok(()) }
    }
    /// Record a send that actually happened (call only after success,
    /// or after a 429 the caller will retry — either way Telegram saw
    /// the attempt).
    pub fn record(&mut self, chat_id: i64, now_ms: i64) {
        // Hard caps as well as time pruning: distinct chats (or a
        // caller recording in a tight loop) inside one window must
        // not grow these maps without bound. Evicting the oldest
        // entry only ever makes the limiter stricter for that
        // chat, never looser overall.
        const MAX_TRACKED_CHATS: usize = 4_096;
        const MAX_TIMESTAMPS: usize = 10_000;
        let cutoff = now_ms.saturating_sub(60_000);
        self.global.retain(|t| *t > cutoff);
        self.global.push(now_ms);
        if self.global.len() > MAX_TIMESTAMPS {
            self.global.drain(..self.global.len() - MAX_TIMESTAMPS);
        }
        if self.per_chat.len() > MAX_TRACKED_CHATS {
            // Prune stale timestamps in *every* chat, not just the
            // current one, or distinct-chat entries grow unbounded.
            self.per_chat.retain(|_, t| {
                t.retain(|x| *x > cutoff);
                !t.is_empty()
            });
        }
        if !self.per_chat.contains_key(&chat_id)
            && self.per_chat.len() >= MAX_TRACKED_CHATS
        {
            if let Some(victim) = self
                .per_chat
                .iter()
                .min_by_key(|(_, t)| t.iter().max().copied().unwrap_or(i64::MIN))
                .map(|(id, _)| *id)
            {
                self.per_chat.remove(&victim);
            }
        }
        let times = self.per_chat.entry(chat_id).or_default();
        times.retain(|t| *t > cutoff);
        times.push(now_ms);
        if times.len() > MAX_TIMESTAMPS {
            times.drain(..times.len() - MAX_TIMESTAMPS);
        }
    }
}

/// Local guards shared by every outgoing-text path (send + edit):
/// non-empty, within the Bot API 4096-character limit, and never
/// containing a bot token (wave 14 — a token must never be posted
/// into a chat, where every member could read it).
fn validate_outgoing_text(text: &str) -> Result<(), ApiError> {
    if text.trim().is_empty() {
        return Err(ApiError::InvalidRequest("message text is empty".into()));
    }
    if text.chars().count() > 4096 {
        return Err(ApiError::InvalidRequest(
            "message text exceeds the Bot API 4096-character limit".into(),
        ));
    }
    if redact_token_like(text) != text {
        return Err(ApiError::InvalidRequest(
            "message text must not contain a bot token".into(),
        ));
    }
    Ok(())
}

/// Bot API client over any [`Transport`].
pub struct BotApi<T: Transport> {
    token: BotToken,
    transport: T,
}

impl<T: Transport> BotApi<T> {
    pub fn new(token: BotToken, transport: T) -> BotApi<T> {
        BotApi { token, transport }
    }
    pub fn transport(&self) -> &T {
        &self.transport
    }

    fn call<R: serde::de::DeserializeOwned>(&self, method: &str, params: Value) -> Result<R, ApiError> {
        let result = self.transport.call(&self.token, method, &params)?;
        serde_json::from_value(result)
            .map_err(|e| ApiError::Malformed(self.token.redact(&format!("{method}: {e}"))))
    }

    pub(crate) fn call_json<R: serde::de::DeserializeOwned>(
        &self,
        method: &str,
        params: Value,
    ) -> Result<R, ApiError> {
        self.call(method, params)
    }

    pub(crate) fn call_upload<R: serde::de::DeserializeOwned>(
        &self,
        method: &str,
        fields: &[(String, String)],
        file_field: &str,
        filename: &str,
        content_type: &str,
        bytes: &[u8],
    ) -> Result<R, ApiError> {
        let result = self.transport.call_multipart(
            &self.token, method, fields, file_field, filename, content_type, bytes,
        )?;
        serde_json::from_value(result)
            .map_err(|e| ApiError::Malformed(self.token.redact(&format!("{method}: {e}"))))
    }

    /// Validate the token and identify the bot.
    pub fn get_me(&self) -> Result<User, ApiError> {
        self.call("getMe", json!({}))
    }

    pub fn get_chat(&self, chat_id: i64) -> Result<Chat, ApiError> {
        if chat_id == 0 {
            return Err(ApiError::InvalidRequest("chat_id must not be 0".into()));
        }
        self.call("getChat", json!({ "chat_id": chat_id }))
    }

    /// Resolve a **public** chat by `@username` (TMA registration
    /// parity: register by id or @username). Private chats have no
    /// username and must be registered by numeric id. The name is
    /// validated locally (5–32 chars, starts with a letter, then
    /// letters/digits/underscore) so a malformed or token-shaped
    /// value is never sent; nothing is sent on a validation error.
    pub fn get_chat_by_username(&self, username: &str) -> Result<Chat, ApiError> {
        let name = username.trim().strip_prefix('@').unwrap_or(username.trim());
        let valid = (5..=32).contains(&name.chars().count())
            && name.chars().next().map(|c| c.is_ascii_alphabetic()).unwrap_or(false)
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !valid {
            return Err(ApiError::InvalidRequest(
                "public chat username must be 5-32 letters/digits/underscore, starting with a letter"
                    .into(),
            ));
        }
        self.call("getChat", json!({ "chat_id": format!("@{name}") }))
    }

    pub fn get_chat_member_count(&self, chat_id: i64) -> Result<i64, ApiError> {
        if chat_id == 0 {
            return Err(ApiError::InvalidRequest("chat_id must not be 0".into()));
        }
        self.call("getChatMemberCount", json!({ "chat_id": chat_id }))
    }

    pub fn get_chat_administrators(&self, chat_id: i64) -> Result<Vec<ChatMember>, ApiError> {
        if chat_id == 0 {
            return Err(ApiError::InvalidRequest("chat_id must not be 0".into()));
        }
        self.call("getChatAdministrators", json!({ "chat_id": chat_id }))
    }

    pub fn get_chat_member(&self, chat_id: i64, user_id: i64) -> Result<ChatMember, ApiError> {
        if chat_id == 0 || user_id <= 0 {
            return Err(ApiError::InvalidRequest(
                "getChatMember needs a chat and a positive user_id".into(),
            ));
        }
        self.call("getChatMember", json!({ "chat_id": chat_id, "user_id": user_id }))
    }

    /// Send a message to a chat the bot belongs to. This is for the
    /// owner's own groups (announcements, warnings) — there is no
    /// bulk/unsolicited sending path in this crate.
    pub fn send_message(&self, chat_id: i64, text: &str) -> Result<Message, ApiError> {
        if chat_id == 0 {
            return Err(ApiError::InvalidRequest("chat_id must not be 0".into()));
        }
        validate_outgoing_text(text)?;
        self.call("sendMessage", json!({ "chat_id": chat_id, "text": text }))
    }

    /// Edit a message the bot itself sent in the owner's own chat
    /// (announcement correction). Same local guards as
    /// [`BotApi::send_message`]: empty/overlong/token-bearing text
    /// is refused and nothing is sent.
    pub fn edit_message_text(
        &self,
        chat_id: i64,
        message_id: i64,
        text: &str,
    ) -> Result<Message, ApiError> {
        if chat_id == 0 || message_id <= 0 {
            return Err(ApiError::InvalidRequest(
                "edit needs a chat and a positive message_id".into(),
            ));
        }
        validate_outgoing_text(text)?;
        self.call(
            "editMessageText",
            json!({ "chat_id": chat_id, "message_id": message_id, "text": text }),
        )
    }

    /// Pin a message in the owner's own chat (scheduled-announcement
    /// path; still human-approved per occurrence, see `schedule`).
    pub fn pin_chat_message(
        &self,
        chat_id: i64,
        message_id: i64,
        disable_notification: bool,
    ) -> Result<bool, ApiError> {
        if chat_id == 0 || message_id <= 0 {
            return Err(ApiError::InvalidRequest("pin needs a chat and a positive message_id".into()));
        }
        self.call(
            "pinChatMessage",
            json!({ "chat_id": chat_id, "message_id": message_id,
                    "disable_notification": disable_notification }),
        )
    }

    pub fn unpin_chat_message(&self, chat_id: i64, message_id: i64) -> Result<bool, ApiError> {
        if chat_id == 0 || message_id <= 0 {
            return Err(ApiError::InvalidRequest("unpin needs a chat and a positive message_id".into()));
        }
        self.call(
            "unpinChatMessage",
            json!({ "chat_id": chat_id, "message_id": message_id }),
        )
    }

    /// Acknowledge an inline-button press (human-review buttons).
    /// Text is capped at Telegram's 200 characters; answering never
    /// executes the underlying decision by itself.
    pub fn answer_callback_query(
        &self,
        callback_query_id: &str,
        text: Option<&str>,
    ) -> Result<bool, ApiError> {
        if callback_query_id.trim().is_empty()
            || callback_query_id.chars().count() > 256
            || callback_query_id.chars().any(|c| c.is_control())
            || redact_token_like(callback_query_id) != callback_query_id
        {
            return Err(ApiError::InvalidRequest(
                "callback_query_id is empty, too long, or unsafe".into(),
            ));
        }
        if text.map(|t| redact_token_like(t) != t).unwrap_or(false) {
            return Err(ApiError::InvalidRequest(
                "callback answer must not contain a bot token".into(),
            ));
        }
        if text.map(|t| t.chars().count() > 200).unwrap_or(false) {
            return Err(ApiError::InvalidRequest(
                "callback answer exceeds 200 characters".into(),
            ));
        }
        let mut params = json!({ "callback_query_id": callback_query_id });
        if let Some(text) = text {
            params["text"] = json!(text);
        }
        self.call("answerCallbackQuery", params)
    }

    pub fn delete_message(&self, chat_id: i64, message_id: i64) -> Result<bool, ApiError> {
        if chat_id == 0 || message_id <= 0 {
            return Err(ApiError::InvalidRequest(
                "delete needs a chat and a positive message_id".into(),
            ));
        }
        self.call("deleteMessage", json!({ "chat_id": chat_id, "message_id": message_id }))
    }

    /// Wave-19: set the title of the owner's own chat (bot must be
    /// administrator with the change-info right; Telegram enforces
    /// it). Local guards: 1..=128 characters, no bot token, nothing
    /// sent on refusal.
    pub fn set_chat_title(&self, chat_id: i64, title: &str) -> Result<bool, ApiError> {
        let title = title.trim();
        if chat_id == 0 || title.is_empty() || title.chars().count() > 128 {
            return Err(ApiError::InvalidRequest(
                "chat title must be 1-128 characters for a named chat".into(),
            ));
        }
        if redact_token_like(title) != title {
            return Err(ApiError::InvalidRequest(
                "chat title must not contain a bot token".into(),
            ));
        }
        self.call("setChatTitle", json!({ "chat_id": chat_id, "title": title }))
    }

    /// Wave-19: set (or clear, with `None`/empty) the description
    /// of the owner's own chat. Bot API cap is 255 characters.
    pub fn set_chat_description(
        &self,
        chat_id: i64,
        description: Option<&str>,
    ) -> Result<bool, ApiError> {
        let description = description.map(str::trim).filter(|d| !d.is_empty());
        if chat_id == 0 {
            return Err(ApiError::InvalidRequest("chat_id must not be 0".into()));
        }
        if let Some(text) = description {
            if text.chars().count() > 255 {
                return Err(ApiError::InvalidRequest(
                    "chat description exceeds the Bot API 255-character limit".into(),
                ));
            }
            if redact_token_like(text) != text {
                return Err(ApiError::InvalidRequest(
                    "chat description must not contain a bot token".into(),
                ));
            }
        }
        let mut params = json!({ "chat_id": chat_id });
        if let Some(text) = description {
            params["description"] = json!(text);
        }
        self.call("setChatDescription", params)
    }

    /// Wave-19: forward one message between the owner's own chats
    /// (announcement mirroring). One call, one message; there is
    /// no bulk-forward path.
    pub fn forward_message(
        &self,
        to_chat_id: i64,
        from_chat_id: i64,
        message_id: i64,
    ) -> Result<Message, ApiError> {
        if to_chat_id == 0 || from_chat_id == 0 || message_id <= 0 {
            return Err(ApiError::InvalidRequest(
                "forward needs both chats and a positive message_id".into(),
            ));
        }
        self.call(
            "forwardMessage",
            json!({ "chat_id": to_chat_id, "from_chat_id": from_chat_id,
                    "message_id": message_id }),
        )
    }

    /// Wave-19: copy one message to another of the owner's chats
    /// (no forward attribution), with an optional replacement
    /// caption under the same guards as media captions.
    pub fn copy_message(
        &self,
        to_chat_id: i64,
        from_chat_id: i64,
        message_id: i64,
        caption: Option<&str>,
    ) -> Result<i64, ApiError> {
        if to_chat_id == 0 || from_chat_id == 0 || message_id <= 0 {
            return Err(ApiError::InvalidRequest(
                "copy needs both chats and a positive message_id".into(),
            ));
        }
        if let Some(caption) = caption {
            if caption.chars().count() > 1024 || redact_token_like(caption) != caption {
                return Err(ApiError::InvalidRequest(
                    "caption must be at most 1024 characters and contain no bot token".into(),
                ));
            }
        }
        let mut params = json!({ "chat_id": to_chat_id, "from_chat_id": from_chat_id,
                                 "message_id": message_id });
        if let Some(caption) = caption {
            params["caption"] = json!(caption);
        }
        // copyMessage returns MessageId only, not a full Message.
        let result: Value = self.call("copyMessage", params)?;
        result["message_id"]
            .as_i64()
            .ok_or_else(|| ApiError::Malformed("copyMessage: missing message_id".into()))
    }

    /// Wave-19: edit the caption of a media message the bot sent.
    pub fn edit_message_caption(
        &self,
        chat_id: i64,
        message_id: i64,
        caption: Option<&str>,
    ) -> Result<Message, ApiError> {
        if chat_id == 0 || message_id <= 0 {
            return Err(ApiError::InvalidRequest(
                "edit caption needs a chat and a positive message_id".into(),
            ));
        }
        if let Some(caption) = caption {
            if caption.chars().count() > 1024 || redact_token_like(caption) != caption {
                return Err(ApiError::InvalidRequest(
                    "caption must be at most 1024 characters and contain no bot token".into(),
                ));
            }
        }
        let mut params = json!({ "chat_id": chat_id, "message_id": message_id });
        if let Some(caption) = caption {
            params["caption"] = json!(caption);
        }
        self.call("editMessageCaption", params)
    }

    /// Wave-19: chat action indicator (`typing`, `upload_photo`,
    /// …) for the owner's own chat. Allow-listed actions only.
    pub fn send_chat_action(&self, chat_id: i64, action: &str) -> Result<bool, ApiError> {
        const ACTIONS: &[&str] = &[
            "typing", "upload_photo", "record_video", "upload_video", "record_voice",
            "upload_voice", "upload_document", "choose_sticker", "find_location",
            "record_video_note", "upload_video_note",
        ];
        if chat_id == 0 || !ACTIONS.contains(&action) {
            return Err(ApiError::InvalidRequest(format!(
                "chat action must be one of: {}",
                ACTIONS.join(", ")
            )));
        }
        self.call("sendChatAction", json!({ "chat_id": chat_id, "action": action }))
    }

    /// Execute a destructive moderation action. Refuses (sending
    /// nothing) unless `confirmation` authorizes this exact action.
    pub fn moderate(
        &self,
        action: ModerationAction,
        confirmation: &HumanConfirmation,
    ) -> Result<bool, ApiError> {
        if !confirmation.authorizes(action) {
            return Err(ApiError::NotConfirmed);
        }
        let until_date = match action {
            ModerationAction::Restrict { until_date, .. }
            | ModerationAction::Ban { until_date, .. } => until_date,
            ModerationAction::Unban { .. } => 0,
        };
        if action.chat_id() == 0 || action.user_id() <= 0 || until_date < 0 {
            return Err(ApiError::InvalidRequest(
                "moderation needs a real chat, a positive user_id and a non-negative until_date"
                    .into(),
            ));
        }
        match action {
            ModerationAction::Restrict { chat_id, user_id, until_date } => self.call(
                "restrictChatMember",
                json!({
                    "chat_id": chat_id, "user_id": user_id, "until_date": until_date,
                    "permissions": { "can_send_messages": false }
                }),
            ),
            ModerationAction::Ban { chat_id, user_id, until_date } => self.call(
                "banChatMember",
                json!({ "chat_id": chat_id, "user_id": user_id, "until_date": until_date }),
            ),
            ModerationAction::Unban { chat_id, user_id } => self.call(
                "unbanChatMember",
                json!({ "chat_id": chat_id, "user_id": user_id, "only_if_banned": true }),
            ),
        }
    }

    /// Long polling. `allowed_updates` is restricted to the kinds this
    /// section processes; pass `offset = last_update_id + 1` to confirm.
    pub fn get_updates(&self, offset: i64, timeout_secs: i64) -> Result<Vec<Update>, ApiError> {
        let batch = self.get_updates_batch(offset, timeout_secs)?;
        if batch.invalid.is_empty() {
            Ok(batch.updates)
        } else {
            Err(ApiError::Malformed(format!(
                "getUpdates: {} malformed element(s) in batch",
                batch.invalid.len()
            )))
        }
    }

    /// Tolerant `getUpdates` (wave 13): parse element by element so
    /// one structurally malformed update (missing chat, wrong types,
    /// a future shape) can never stall the whole stream or lose the
    /// valid updates around it. Malformed elements are reported with
    /// their `update_id` when readable so the caller can confirm the
    /// offset past them; payload text is never copied into errors.
    pub fn get_updates_batch(
        &self,
        offset: i64,
        timeout_secs: i64,
    ) -> Result<UpdatesBatch, ApiError> {
        if offset < 0 {
            // A negative offset tells Telegram to confirm/discard all
            // but the last updates: never send one by accident.
            return Err(ApiError::InvalidRequest(
                "getUpdates offset must not be negative".into(),
            ));
        }
        let result: Value = self.call(
            "getUpdates",
            json!({
                "offset": offset,
                // Explicit Bot API maximum batch; the ingestor's
                // batch normalization assumes a bounded round.
                "limit": 100,
                // Clamped below the HTTP transport's 35s read
                // timeout: a 50s long poll would otherwise die as a
                // transport error whenever no update arrives.
                "timeout": timeout_secs.clamp(0, 30),
                "allowed_updates": ALLOWED_UPDATES
            }),
        )?;
        let Some(items) = result.as_array() else {
            return Err(ApiError::Malformed("getUpdates: result is not an array".into()));
        };
        let mut updates = Vec::with_capacity(items.len());
        let mut invalid = Vec::new();
        for item in items {
            match serde_json::from_value::<Update>(item.clone()) {
                Ok(update) if update.update_id > 0 => updates.push(update),
                Ok(update) => invalid.push(InvalidUpdateElement {
                    update_id: None,
                    reason_code: format!("non_positive_update_id:{}", update.update_id),
                }),
                Err(_) => invalid.push(InvalidUpdateElement {
                    update_id: item
                        .get("update_id")
                        .and_then(Value::as_i64)
                        .filter(|id| *id > 0),
                    reason_code: "malformed_update_element".to_string(),
                }),
            }
        }
        Ok(UpdatesBatch { updates, invalid })
    }

    /// Register a webhook with a secret token; Telegram echoes it in the
    /// `X-Telegram-Bot-Api-Secret-Token` header, verified by
    /// [`verify_webhook_secret`] before any update is trusted.
    pub fn set_webhook(&self, url: &str, secret_token: &str) -> Result<bool, ApiError> {
        self.set_webhook_with_options(url, secret_token, &SetWebhookOptions::default())
    }

    /// Wave 20: full `setWebhook` with local validation
    /// ([`validate_webhook_registration`]) before anything is sent.
    pub fn set_webhook_with_options(
        &self,
        url: &str,
        secret_token: &str,
        options: &SetWebhookOptions,
    ) -> Result<bool, ApiError> {
        validate_webhook_registration(url, secret_token, options)?;
        let allowed: Vec<&str> = match &options.allowed_updates {
            // Dedup, preserving caller order.
            Some(list) => {
                let mut seen: Vec<&str> = Vec::new();
                for item in list {
                    if !seen.contains(&item.as_str()) {
                        seen.push(item.as_str());
                    }
                }
                seen
            }
            None => ALLOWED_UPDATES.to_vec(),
        };
        let mut params = json!({
            "url": url,
            "secret_token": secret_token,
            "allowed_updates": allowed,
            "drop_pending_updates": options.drop_pending_updates
        });
        if let Some(max) = options.max_connections {
            params["max_connections"] = json!(max);
        }
        self.call("setWebhook", params)
    }

    /// Consent-based growth: an invite link (optionally expiring /
    /// member-limited) the owner publishes; people join by choice.
    /// There is deliberately no forced-adding path.
    pub fn create_invite_link(
        &self,
        chat_id: i64,
        name: &str,
        expire_date: i64,
        member_limit: i64,
        creates_join_request: bool,
    ) -> Result<String, ApiError> {
        if redact_token_like(name) != name || name.chars().count() > 32 {
            return Err(ApiError::InvalidRequest(
                "invite link name must be at most 32 characters and contain no bot token".into(),
            ));
        }
        if chat_id == 0 || expire_date < 0 || !(0..=99_999).contains(&member_limit) {
            return Err(ApiError::InvalidRequest(
                "invite link bounds invalid (chat, expire_date >= 0, member_limit 0..=99999)".into(),
            ));
        }
        let result: Value = self.call(
            "createChatInviteLink",
            json!({
                "chat_id": chat_id, "name": name, "expire_date": expire_date,
                "member_limit": member_limit,
                "creates_join_request": creates_join_request
            }),
        )?;
        result
            .get("invite_link")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| ApiError::Malformed("createChatInviteLink: no invite_link".into()))
    }

    pub fn approve_join_request(&self, chat_id: i64, user_id: i64) -> Result<bool, ApiError> {
        if chat_id == 0 || user_id <= 0 {
            return Err(ApiError::InvalidRequest(
                "join request needs a chat and a positive user_id".into(),
            ));
        }
        self.call("approveChatJoinRequest", json!({ "chat_id": chat_id, "user_id": user_id }))
    }

    pub fn decline_join_request(&self, chat_id: i64, user_id: i64) -> Result<bool, ApiError> {
        if chat_id == 0 || user_id <= 0 {
            return Err(ApiError::InvalidRequest(
                "join request needs a chat and a positive user_id".into(),
            ));
        }
        self.call("declineChatJoinRequest", json!({ "chat_id": chat_id, "user_id": user_id }))
    }

    /// Verify membership of the owner's own chat (transparent join
    /// check for the owner's bot/community; never a gate bypass).
    pub fn is_member(&self, chat_id: i64, user_id: i64) -> Result<bool, ApiError> {
        let member = self.get_chat_member(chat_id, user_id)?;
        Ok(member.is_in_chat())
    }

    pub fn delete_webhook(&self) -> Result<bool, ApiError> {
        self.delete_webhook_with(false)
    }

    /// Wave 20: `deleteWebhook` with an explicit drop choice. The
    /// default path keeps pending updates; dropping is a deliberate
    /// owner decision, never a side effect.
    pub fn delete_webhook_with(&self, drop_pending_updates: bool) -> Result<bool, ApiError> {
        self.call(
            "deleteWebhook",
            json!({ "drop_pending_updates": drop_pending_updates }),
        )
    }

    /// Delivery-mode readiness: is a webhook registered (polling
    /// would earn 409), how large is the pending backlog, and what
    /// was the last delivery error. URL is never exposed (see
    /// [`WebhookInfo`]).
    pub fn get_webhook_info(&self) -> Result<WebhookInfo, ApiError> {
        let result: Value = self.call("getWebhookInfo", json!({}))?;
        Ok(WebhookInfo {
            webhook_active: result
                .get("url")
                .and_then(Value::as_str)
                .map(|u| !u.is_empty())
                .unwrap_or(false),
            pending_update_count: result
                .get("pending_update_count")
                .and_then(Value::as_i64)
                .unwrap_or(0)
                .max(0),
            last_error_date: result.get("last_error_date").and_then(Value::as_i64),
            last_error_message: result
                .get("last_error_message")
                .and_then(Value::as_str)
                .map(|m| {
                    self.token
                        .redact(&redact_token_like(m))
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(500)
                        .collect()
                }),
            max_connections: result
                .get("max_connections")
                .and_then(Value::as_i64)
                .filter(|n| (1..=100).contains(n)),
            allowed_updates: result
                .get("allowed_updates")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .filter(|a| ALLOWED_UPDATES.contains(a))
                        .take(ALLOWED_UPDATES.len())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default(),
            has_custom_certificate: result
                .get("has_custom_certificate")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            last_synchronization_error_date: result
                .get("last_synchronization_error_date")
                .and_then(Value::as_i64),
            ip_address_present: result
                .get("ip_address")
                .and_then(Value::as_str)
                .map(|ip| !ip.is_empty())
                .unwrap_or(false),
        })
    }

    /// Run one Bot API operation, retrying *only* explicit flood
    /// control (429). A 429 means Telegram rejected the request
    /// before executing it, so the retry cannot duplicate a message
    /// or moderation effect. Transport/5xx failures are returned
    /// immediately: their outcome is unknown and blind retry could
    /// double-send. Waits honour `retry_after` via `policy`; `sleep`
    /// is injected so the binary owns scheduling and tests never
    /// really sleep. `max_attempts` includes the first attempt and
    /// is clamped to `1..=10` so no caller can loop forever against
    /// a flooded bot.
    pub fn with_rate_limit_retry<R>(
        &self,
        max_attempts: u32,
        policy: &BackoffPolicy,
        sleep: &mut dyn FnMut(Duration),
        mut op: impl FnMut(&Self) -> Result<R, ApiError>,
    ) -> Result<R, ApiError> {
        let attempts = max_attempts.clamp(1, 10);
        let mut failure = 0u32;
        loop {
            match op(self) {
                Ok(value) => return Ok(value),
                Err(e) => {
                    failure += 1;
                    if !e.is_rate_limited() || failure >= attempts {
                        return Err(e);
                    }
                    let delay = policy
                        .delay_for(&e, failure, 0.0)
                        .unwrap_or(Duration::from_secs(1));
                    sleep(delay);
                }
            }
        }
    }
}

/// Constant-time webhook secret check.
pub fn verify_webhook_secret(expected: &str, presented: Option<&str>) -> bool {
    let Some(presented) = presented else { return false };
    if expected.is_empty() || expected.len() != presented.len() {
        return false;
    }
    expected.bytes().zip(presented.bytes()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    fn token() -> BotToken {
        BotToken::new("123456789:AAEexampleTokenValue_1234567890abc").unwrap()
    }

    #[test]
    fn mock_client_round_trip_and_admin_check() {
        let mock = MockTransport::new();
        mock.expect_ok("getMe", json!({"id": 777, "is_bot": true, "first_name": "Guard", "username": "guard_bot"}));
        mock.expect_ok("getChat", json!({"id": -1001, "type": "supergroup", "title": "Test"}));
        mock.expect_ok("getChatMemberCount", json!(128));
        mock.expect_ok("getChatAdministrators", json!([
            {"user": {"id": 777, "is_bot": true, "first_name": "Guard"},
             "status": "administrator", "can_delete_messages": true, "can_restrict_members": true}
        ]));
        let api = BotApi::new(token(), mock);
        assert_eq!(api.get_me().unwrap().username.as_deref(), Some("guard_bot"));
        assert_eq!(api.get_chat(-1001).unwrap().title.as_deref(), Some("Test"));
        assert_eq!(api.get_chat_member_count(-1001).unwrap(), 128);
        let admins = api.get_chat_administrators(-1001).unwrap();
        assert!(admins[0].is_admin() && admins[0].permissions().can_restrict_members);
    }

    #[test]
    fn destructive_action_without_matching_confirmation_sends_nothing() {
        let mock = MockTransport::new();
        let api = BotApi::new(token(), mock);
        let ban = ModerationAction::Ban { chat_id: -1001, user_id: 42, until_date: 0 };
        let wrong = HumanConfirmation::confirm(
            ModerationAction::Ban { chat_id: -1001, user_id: 43, until_date: 0 },
            "owner",
            1,
        );
        assert_eq!(api.moderate(ban, &wrong), Err(ApiError::NotConfirmed));
        assert_eq!(api.transport().call_count(), 0, "nothing may be sent");
    }

    #[test]
    fn telegram_error_is_typed_and_redacted() {
        let mock = MockTransport::new();
        // Scripted through the envelope parser path instead: simulate a
        // transport that returns Telegram's error text containing a token.
        mock.expect_err("getMe", ApiError::Telegram {
            error_code: 401,
            description: "Unauthorized".to_string(),
            retry_after: None,
        });
        let api = BotApi::new(token(), mock);
        let err = api.get_me().unwrap_err();
        assert_eq!(err.cause_code(), "TELEGRAM_API_401");
        assert!(!err.retryable());

        let body = r#"{"ok":false,"error_code":429,"description":"Too Many Requests: retry after 5, token 123456789:AAEexampleTokenValue_1234567890abc","parameters":{"retry_after":5}}"#;
        let err = parse_envelope(body, &token()).unwrap_err();
        let shown = err.to_string();
        assert!(!shown.contains("AAEexample"), "{shown}");
        assert!(err.retryable());
    }

    #[test]
    fn plain_http_base_rejected_except_loopback() {
        assert!(HttpTransport::with_base("http://api.telegram.org").is_err());
        assert!(HttpTransport::with_base("http://127.0.0.1:8080").is_ok());
        assert!(HttpTransport::with_base("https://api.telegram.org").is_ok());
        assert!(verify_webhook_secret("s3cret", Some("s3cret")));
        assert!(!verify_webhook_secret("s3cret", Some("s3creX")));
        assert!(!verify_webhook_secret("s3cret", None));
        // IPv6 loopback works; credentials, query/fragment, bad ports
        // and whitespace in the base are refused (the token rides in
        // the request path built from this base).
        assert!(HttpTransport::with_base("http://[::1]:8080").is_ok());
        for bad in ["https://user:pass@api.telegram.org",
                    "https://api.telegram.org?x=1",
                    "https://api.telegram.org:99999",
                    "https://api.telegram.org:abc",
                    "https://api.telegram.org/\r\nInjected: 1"] {
            assert!(HttpTransport::with_base(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn id_guards_and_poll_timeout_clamp() {
        let api = BotApi::new(token(), MockTransport::new());
        assert!(api.delete_message(0, 1).is_err());
        assert!(api.delete_message(-1, 0).is_err());
        assert!(api.get_chat(0).is_err());
        assert!(api.get_chat_member(-1, 0).is_err());
        assert!(api.approve_join_request(-1, -5).is_err());
        assert_eq!(api.transport().call_count(), 0, "nothing sent");
        // Long-poll timeout is clamped below the transport read
        // timeout, so a 50s poll cannot die at 35s with no updates.
        api.transport().expect_ok("getUpdates", json!([]));
        api.get_updates_batch(0, 50).unwrap();
        let calls = api.transport().calls.lock().unwrap();
        assert_eq!(calls[0].1["timeout"], json!(30));
    }

    /// Live proof of the real HTTP transport against a local mock Bot
    /// API server: request shape, envelope parsing, error mapping, and
    /// no token in any error surface.
    #[test]
    fn http_transport_against_local_mock_server() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for _ in 0..2 {
                let (stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut request_line = String::new();
                reader.read_line(&mut request_line).unwrap();
                let mut content_length = 0usize;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" || line.is_empty() {
                        break;
                    }
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        content_length = v.trim().parse().unwrap_or(0);
                    }
                }
                let mut body = vec![0u8; content_length];
                reader.read_exact(&mut body).unwrap();
                seen.push((request_line.trim().to_string(), String::from_utf8_lossy(&body).into_owned()));
                let payload = if seen.len() == 1 {
                    r#"{"ok":true,"result":{"id":777,"is_bot":true,"first_name":"Guard","username":"guard_bot"}}"#
                } else {
                    r#"{"ok":false,"error_code":400,"description":"Bad Request: chat not found"}"#
                };
                let mut stream = stream;
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    payload.len(),
                    payload
                )
                .unwrap();
            }
            seen
        });

        let transport = HttpTransport::with_base(format!("http://127.0.0.1:{port}")).unwrap();
        let api = BotApi::new(token(), transport);
        let me = api.get_me().unwrap();
        assert_eq!(me.id, 777);
        let err = api.get_chat(-999).unwrap_err();
        assert_eq!(err.cause_code(), "TELEGRAM_API_400");
        assert!(!err.to_string().contains("AAEexample"));

        let seen = server.join().unwrap();
        assert!(seen[0].0.starts_with("POST /bot"), "{}", seen[0].0);
        assert!(seen[0].0.ends_with("/getMe HTTP/1.1"), "{}", seen[0].0);
        assert!(seen[1].1.contains("\"chat_id\":-999"), "{}", seen[1].1);
    }

    #[test]
    fn backoff_honours_retry_after_and_bounds_exponential() {
        let policy = BackoffPolicy::default();
        let flooded = ApiError::Telegram {
            error_code: 429,
            description: "Too Many Requests".to_string(),
            retry_after: Some(900),
        };
        // Never retry before Telegram's stated wait (old 300 s clamp).
        assert_eq!(policy.delay_for(&flooded, 1, 0.0), Some(Duration::from_secs(900)));
        let huge = ApiError::Telegram {
            error_code: 429,
            description: "Too Many Requests".to_string(),
            retry_after: Some(999_999),
        };
        assert_eq!(
            policy.delay_for(&huge, 1, 0.0),
            Some(Duration::from_secs(3_600)),
            "pathological waits are bounded, then a fresh 429 re-arms"
        );
        let transport = ApiError::Transport("connect failed".to_string());
        assert_eq!(policy.delay_for(&transport, 1, 0.0), Some(Duration::from_secs(1)));
        assert_eq!(policy.delay_for(&transport, 3, 0.0), Some(Duration::from_secs(4)));
        let capped = policy.delay_for(&transport, 30, 1.0).unwrap();
        assert!(capped >= Duration::from_secs(60) && capped <= Duration::from_secs(75));
        let jittered = policy.delay_for(&transport, 1, 1.0).unwrap();
        assert!(jittered > Duration::from_secs(1), "jitter only lengthens");
        for code in [401, 403, 409] {
            let err = ApiError::Telegram {
                error_code: code,
                description: "no".to_string(),
                retry_after: None,
            };
            assert_eq!(policy.delay_for(&err, 1, 0.0), None, "{code} must stop");
        }
    }

    #[test]
    fn retry_after_falls_back_to_description_text() {
        let body = r#"{"ok":false,"error_code":429,"description":"Too Many Requests: retry after 42"}"#;
        let err = parse_envelope(body, &token()).unwrap_err();
        assert!(err.is_rate_limited());
        assert_eq!(err.retry_after_secs(), Some(42));
    }

    #[test]
    fn rate_limit_retry_only_retries_explicit_429() {
        let mock = MockTransport::new();
        mock.expect_rate_limited("sendMessage", 3);
        mock.expect_rate_limited("sendMessage", 5);
        mock.expect_ok(
            "sendMessage",
            json!({"message_id": 9, "date": 1, "chat": {"id": -1001, "type": "supergroup"}, "text": "hi"}),
        );
        let api = BotApi::new(token(), mock);
        let mut sleeps = Vec::new();
        let sent = api
            .with_rate_limit_retry(3, &BackoffPolicy::default(), &mut |d| sleeps.push(d), |a| {
                a.send_message(-1001, "hi")
            })
            .unwrap();
        assert_eq!(sent.message_id, 9);
        assert_eq!(sleeps, vec![Duration::from_secs(3), Duration::from_secs(5)]);

        // Transport failure: outcome unknown, never blind-retry a send.
        let mock = MockTransport::new();
        mock.expect_err("sendMessage", ApiError::Transport("connection reset".to_string()));
        let api = BotApi::new(token(), mock);
        let err = api
            .with_rate_limit_retry(5, &BackoffPolicy::default(), &mut |_| {
                panic!("must not sleep/retry transport failures")
            }, |a| a.send_message(-1001, "hi"))
            .unwrap_err();
        assert!(matches!(err, ApiError::Transport(_)));
        assert_eq!(api.transport().call_count(), 1);

        // Attempts are bounded even under persistent flood control.
        let mock = MockTransport::new();
        for _ in 0..3 {
            mock.expect_rate_limited("getMe", 1);
        }
        let api = BotApi::new(token(), mock);
        let mut sleeps = Vec::new();
        let err = api
            .with_rate_limit_retry(3, &BackoffPolicy::default(), &mut |d| sleeps.push(d), |a| {
                a.get_me()
            })
            .unwrap_err();
        assert!(err.is_rate_limited());
        assert_eq!(sleeps.len(), 2);
        assert_eq!(api.transport().call_count(), 3);
    }

    #[test]
    fn webhook_info_never_exposes_url() {
        let mock = MockTransport::new();
        mock.expect_ok(
            "getWebhookInfo",
            json!({
                "url": "https://example.invalid/hook/secret-path-segment",
                "pending_update_count": 4,
                "last_error_date": 123,
                "last_error_message": "Wrong response from the webhook: 502",
                "max_connections": 40,
                "allowed_updates": ["message"]
            }),
        );
        let api = BotApi::new(token(), mock);
        let info = api.get_webhook_info().unwrap();
        assert!(info.webhook_active);
        assert_eq!(info.pending_update_count, 4);
        let rendered = format!("{info:?} {}", serde_json::to_string(&info).unwrap());
        assert!(!rendered.contains("secret-path-segment"), "{rendered}");
        assert!(!rendered.contains("example.invalid"), "{rendered}");
    }

    /// A bare HTTP 429 (no JSON envelope, Retry-After header only)
    /// must classify as retryable flood control, not malformed.
    #[test]
    fn http_bare_429_with_retry_after_header_is_retryable() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut content_length = 0usize;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    content_length = v.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0u8; content_length];
            reader.read_exact(&mut body).unwrap();
            let mut stream = stream;
            write!(
                stream,
                "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 17\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
        });
        let transport = HttpTransport::with_base(format!("http://127.0.0.1:{port}")).unwrap();
        let api = BotApi::new(token(), transport);
        let err = api.get_updates(0, 0).unwrap_err();
        assert!(err.is_rate_limited() && err.retryable(), "{err}");
        assert_eq!(err.retry_after_secs(), Some(17));
        server.join().unwrap();
    }
    #[test]
    fn wave13_rate_limiter_defers_not_bursts() {
        let mut limiter = SendRateLimiter::new();
        assert!(limiter.check(-1001, 0).is_ok());
        limiter.record(-1001, 0);
        // Same chat within 1s: wait the remainder.
        assert_eq!(limiter.check(-1001, 400), Err(600));
        assert!(limiter.check(-1001, 1_000).is_ok());
        // Other chat unaffected by per-chat rule.
        assert!(limiter.check(-1002, 400).is_ok());
        // Group minute cap: 20 sends in a minute blocks the 21st.
        let mut limiter = SendRateLimiter::new();
        for i in 0..20 {
            limiter.record(-1001, i * 1_000);
        }
        assert!(limiter.check(-1001, 20_000).is_err());
        assert!(limiter.check(-1001, 60_001).is_ok());
        // Global second cap across chats.
        let mut limiter = SendRateLimiter::new();
        for i in 0..30 {
            limiter.record(-2000 - i, 5_000);
        }
        assert!(limiter.check(-9999, 5_500).is_err());
        assert!(limiter.check(-9999, 6_001).is_ok());
    }

    #[test]
    fn wave13_local_validation_sends_nothing() {
        let mock = MockTransport::new();
        let api = BotApi::new(token(), mock);
        assert!(matches!(
            api.send_message(-1001, "   "),
            Err(ApiError::InvalidRequest(_))
        ));
        assert!(matches!(
            api.send_message(-1001, &"x".repeat(4097)),
            Err(ApiError::InvalidRequest(_))
        ));
        assert!(matches!(
            api.pin_chat_message(-1001, 0, true),
            Err(ApiError::InvalidRequest(_))
        ));
        assert!(matches!(
            api.answer_callback_query("q", Some(&"x".repeat(201))),
            Err(ApiError::InvalidRequest(_))
        ));
        assert!(matches!(
            api.create_invite_link(-1001, "n", 0, 100_000, false),
            Err(ApiError::InvalidRequest(_))
        ));
        assert_eq!(api.transport().call_count(), 0, "nothing may be sent");
        assert!(!ApiError::InvalidRequest("x".into()).retryable());
        // Allowed updates cover the wave-13 kinds.
        for kind in ["edited_channel_post", "message_reaction", "callback_query",
                     "poll", "poll_answer"] {
            assert!(ALLOWED_UPDATES.contains(&kind), "{kind}");
        }
    }

    #[test]
    fn wave17_username_resolution_and_edit_guards() {
        let mock = MockTransport::new();
        mock.expect_ok(
            "getChat",
            json!({"id": -1001, "type": "channel", "title": "News", "username": "ali_news"}),
        );
        mock.expect_ok(
            "editMessageText",
            json!({"message_id": 9, "date": 1, "chat": {"id": -1001, "type": "channel"},
                   "text": "corrected"}),
        );
        let api = BotApi::new(token(), mock);
        let chat = api.get_chat_by_username("@ali_news").unwrap();
        assert_eq!(chat.id, -1001);
        // The username, not a token, is what was sent.
        let calls = api.transport().calls.lock().unwrap().clone();
        assert_eq!(calls[0].1["chat_id"], "@ali_news");
        let edited = api.edit_message_text(-1001, 9, "corrected").unwrap();
        assert_eq!(edited.text.as_deref(), Some("corrected"));
        // Local validation sends nothing: bad usernames, token text,
        // empty/overlong edits, bad ids.
        let before = api.transport().call_count();
        for bad in ["@ab", "@1abcde", "@has space", "@has-dash", ""] {
            assert!(
                matches!(api.get_chat_by_username(bad), Err(ApiError::InvalidRequest(_))),
                "{bad}"
            );
        }
        assert!(matches!(
            api.edit_message_text(-1001, 9, "leak 123456789:AAEexampleTokenValue_1234567890abc"),
            Err(ApiError::InvalidRequest(_))
        ));
        assert!(matches!(
            api.edit_message_text(-1001, 0, "x"),
            Err(ApiError::InvalidRequest(_))
        ));
        assert!(matches!(
            api.edit_message_text(-1001, 9, &"x".repeat(4097)),
            Err(ApiError::InvalidRequest(_))
        ));
        assert_eq!(api.transport().call_count(), before, "nothing may be sent");
    }
}
