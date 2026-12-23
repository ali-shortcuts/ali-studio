//! Structured gateway errors in both wire shapes (NexaRoute parity).
//!
//! OpenAI:    `{"error":{"message":..,"type":..,"param":..,"code":..}}`
//! Anthropic: `{"type":"error","error":{"type":..,"message":..}}`
//!
//! One internal [`GatewayError`] renders to either shape with the HTTP
//! status both APIs use for that failure class:
//!
//! | class          | status | OpenAI type            | Anthropic type       |
//! |----------------|--------|------------------------|----------------------|
//! | invalid request| 400    | invalid_request_error  | invalid_request_error|
//! | authentication | 401    | authentication_error   | authentication_error |
//! | permission     | 403    | permission_error       | permission_error     |
//! | model not found| 404    | invalid_request_error* | not_found_error      |
//! | too large      | 413    | invalid_request_error  | request_too_large    |
//! | rate limited   | 429    | rate_limit_error       | rate_limit_error     |
//! | upstream / api | 502    | api_error              | api_error            |
//! | overloaded     | 503/529| api_error              | overloaded_error     |
//!
//! *OpenAI reports unknown models as 404 `invalid_request_error` with
//! `code: "model_not_found"`. Anthropic uses 529 for overloaded; we emit
//! 529 on the Anthropic shape and 503 on the OpenAI shape.

use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    InvalidRequest,
    Authentication,
    Permission,
    ModelNotFound,
    TooLarge,
    RateLimited,
    Upstream,
    Overloaded,
    /// Hard quota/budget exhausted (not a transient rate limit):
    /// retrying immediately cannot succeed, so it is not retryable
    /// until the quota window resets.
    QuotaExceeded,
    /// Input exceeds the model's context window (400, distinct code so
    /// clients can trim history instead of retrying verbatim).
    ContextTooLong,
    /// Upstream/gateway deadline exceeded (504).
    Timeout,
    /// State conflict, e.g. duplicate/conflicting request (409).
    Conflict,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GatewayError {
    pub kind: ErrorKind,
    pub message: String,
    /// Offending request field, e.g. `messages[0].role` (OpenAI `param`).
    pub param: Option<String>,
    /// Machine code, e.g. `model_not_found`, `rate_limit_exceeded`.
    pub code: Option<String>,
    /// Seconds to wait before retrying (429/overloaded); rendered as the
    /// `Retry-After` header by the HTTP layer, never inside the body.
    pub retry_after_secs: Option<u64>,
}

impl GatewayError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self { kind, message: message.into(), param: None, code: None, retry_after_secs: None }
    }
    pub fn invalid(param: &str, message: impl Into<String>) -> Self {
        let mut e = Self::new(ErrorKind::InvalidRequest, message);
        e.param = Some(param.to_string());
        e
    }
    pub fn model_not_found(model: &str) -> Self {
        let mut e = Self::new(
            ErrorKind::ModelNotFound,
            format!("model_not_found: {} (no enabled provider serves it)", sanitize_message(model)),
        );
        e.param = Some("model".into());
        e.code = Some("model_not_found".into());
        e
    }
    pub fn rate_limited(scope: &str, retry_after_secs: u64) -> Self {
        let mut e = Self::new(
            ErrorKind::RateLimited,
            format!("rate limit exceeded for {scope}; retry after {retry_after_secs}s"),
        );
        e.code = Some("rate_limit_exceeded".into());
        e.retry_after_secs = Some(retry_after_secs.max(1));
        e
    }
    pub fn upstream(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Upstream, message)
    }
    pub fn overloaded(message: impl Into<String>, retry_after_secs: u64) -> Self {
        let mut e = Self::new(ErrorKind::Overloaded, message);
        e.code = Some("overloaded".into());
        e.retry_after_secs = Some(retry_after_secs.max(1));
        e
    }
    pub fn too_large(param: &str, message: impl Into<String>) -> Self {
        let mut e = Self::new(ErrorKind::TooLarge, message);
        e.param = Some(param.to_string());
        e.code = Some("request_too_large".into());
        e
    }

    pub fn authentication(message: impl Into<String>) -> Self {
        let mut e = Self::new(ErrorKind::Authentication, message);
        e.code = Some("invalid_api_key".into());
        e
    }
    pub fn permission(message: impl Into<String>) -> Self {
        let mut e = Self::new(ErrorKind::Permission, message);
        e.code = Some("permission_denied".into());
        e
    }
    pub fn quota_exceeded(scope: &str, retry_after_secs: Option<u64>) -> Self {
        let mut e = Self::new(
            ErrorKind::QuotaExceeded,
            format!("quota exceeded for {scope}; usage window must reset before retrying"),
        );
        e.code = Some("insufficient_quota".into());
        e.retry_after_secs = retry_after_secs.map(|s| s.max(1));
        e
    }
    pub fn context_too_long(param: &str, message: impl Into<String>) -> Self {
        let mut e = Self::new(ErrorKind::ContextTooLong, message);
        e.param = Some(param.to_string());
        e.code = Some("context_length_exceeded".into());
        e
    }
    pub fn timeout(message: impl Into<String>) -> Self {
        let mut e = Self::new(ErrorKind::Timeout, sanitize_message(&message.into()));
        e.code = Some("upstream_timeout".into());
        e
    }
    pub fn conflict(message: impl Into<String>) -> Self {
        let mut e = Self::new(ErrorKind::Conflict, message);
        e.code = Some("conflict".into());
        e
    }
    pub fn with_param(mut self, param: &str) -> Self { self.param = Some(param.into()); self }
    pub fn with_code(mut self, code: &str) -> Self { self.code = Some(code.into()); self }
    pub fn with_retry_after(mut self, secs: u64) -> Self {
        self.retry_after_secs = Some(secs.max(1)); self
    }

    /// Stable machine-readable category for logs / bug-monitor records.
    /// Never rename a value once shipped; monitors key off these.
    pub fn category(&self) -> &'static str {
        match self.kind {
            ErrorKind::InvalidRequest => "invalid_request",
            ErrorKind::Authentication => "authentication",
            ErrorKind::Permission => "permission",
            ErrorKind::ModelNotFound => "model_not_found",
            ErrorKind::TooLarge => "request_too_large",
            ErrorKind::RateLimited => "rate_limited",
            ErrorKind::Upstream => "upstream",
            ErrorKind::Overloaded => "overloaded",
            ErrorKind::QuotaExceeded => "quota_exceeded",
            ErrorKind::ContextTooLong => "context_too_long",
            ErrorKind::Timeout => "timeout",
            ErrorKind::Conflict => "conflict",
        }
    }
    /// Whether retrying the *same* request later can plausibly succeed.
    pub fn is_retryable(&self) -> bool {
        matches!(self.kind,
            ErrorKind::RateLimited | ErrorKind::Upstream
            | ErrorKind::Overloaded | ErrorKind::Timeout)
    }
    /// Whether the caller caused the failure (4xx class, incl. quota).
    pub fn is_client_error(&self) -> bool {
        !matches!(self.kind,
            ErrorKind::Upstream | ErrorKind::Overloaded | ErrorKind::Timeout)
    }
    /// Default machine code for the kind when none was set explicitly.
    pub fn effective_code(&self) -> &str {
        self.code.as_deref().unwrap_or(match self.kind {
            ErrorKind::InvalidRequest => "invalid_request",
            ErrorKind::Authentication => "invalid_api_key",
            ErrorKind::Permission => "permission_denied",
            ErrorKind::ModelNotFound => "model_not_found",
            ErrorKind::TooLarge => "request_too_large",
            ErrorKind::RateLimited => "rate_limit_exceeded",
            ErrorKind::Upstream => "upstream_error",
            ErrorKind::Overloaded => "overloaded",
            ErrorKind::QuotaExceeded => "insufficient_quota",
            ErrorKind::ContextTooLong => "context_length_exceeded",
            ErrorKind::Timeout => "upstream_timeout",
            ErrorKind::Conflict => "conflict",
        })
    }

    /// Classify an upstream HTTP failure. Client-caused upstream errors
    /// keep their class (so a bad request is not masked as a gateway
    /// fault); upstream auth/permission failures are the gateway's
    /// configuration problem, reported as 502 rather than blaming the
    /// caller's credentials. Upstream 429 stays 429 so clients back off.
    pub fn from_upstream_status(status: u16, detail: &str) -> Self {
        let msg = format!("upstream {status}: {}", sanitize_message(detail));
        match status {
            400 | 422 => Self::new(ErrorKind::InvalidRequest, msg),
            404 => {
                let mut e = Self::new(ErrorKind::ModelNotFound, msg);
                e.code = Some("model_not_found".into());
                e
            }
            402 => Self::quota_exceeded("upstream provider", None),
            408 | 504 => Self::timeout(msg),
            409 => Self::conflict(msg),
            413 => Self::new(ErrorKind::TooLarge, msg),
            429 => Self::rate_limited("upstream provider", 5),
            503 | 529 => Self::overloaded(msg, 5),
            // Upstream 401/403: gateway credential/config fault, kept
            // 502 (see doc comment) but coded so monitors can tell it
            // apart from a generic upstream crash.
            401 | 403 => Self::upstream(msg).with_code("upstream_auth"),
            501 => Self::upstream(msg).with_code("upstream_not_implemented"),
            _ => Self::upstream(msg),
        }
    }

    pub fn openai_status(&self) -> u16 {
        match self.kind {
            ErrorKind::InvalidRequest => 400,
            ErrorKind::Authentication => 401,
            ErrorKind::Permission => 403,
            ErrorKind::ModelNotFound => 404,
            ErrorKind::TooLarge => 413,
            ErrorKind::RateLimited => 429,
            ErrorKind::Upstream => 502,
            ErrorKind::Overloaded => 503,
            ErrorKind::QuotaExceeded => 429,
            ErrorKind::ContextTooLong => 400,
            ErrorKind::Timeout => 504,
            ErrorKind::Conflict => 409,
        }
    }
    pub fn anthropic_status(&self) -> u16 {
        match self.kind {
            ErrorKind::Overloaded => 529,
            _ => self.openai_status(),
        }
    }
    fn openai_type(&self) -> &'static str {
        match self.kind {
            ErrorKind::InvalidRequest | ErrorKind::ModelNotFound | ErrorKind::TooLarge => {
                "invalid_request_error"
            }
            ErrorKind::Authentication => "authentication_error",
            ErrorKind::Permission => "permission_error",
            ErrorKind::RateLimited | ErrorKind::QuotaExceeded => "rate_limit_error",
            ErrorKind::ContextTooLong => "invalid_request_error",
            ErrorKind::Upstream | ErrorKind::Overloaded | ErrorKind::Timeout => "api_error",
            ErrorKind::Conflict => "invalid_request_error",
        }
    }
    fn anthropic_type(&self) -> &'static str {
        match self.kind {
            ErrorKind::InvalidRequest => "invalid_request_error",
            ErrorKind::Authentication => "authentication_error",
            ErrorKind::Permission => "permission_error",
            ErrorKind::ModelNotFound => "not_found_error",
            ErrorKind::TooLarge => "request_too_large",
            ErrorKind::RateLimited | ErrorKind::QuotaExceeded => "rate_limit_error",
            ErrorKind::ContextTooLong => "invalid_request_error",
            ErrorKind::Upstream | ErrorKind::Timeout => "api_error",
            ErrorKind::Overloaded => "overloaded_error",
            ErrorKind::Conflict => "invalid_request_error",
        }
    }

    pub fn to_openai_json(&self) -> Value {
        json!({"error": {
            "message": self.message,
            "type": self.openai_type(),
            "param": self.param,
            "code": self.code,
        }})
    }
    pub fn to_anthropic_json(&self) -> Value {
        json!({"type": "error", "error": {
            "type": self.anthropic_type(),
            "message": self.message,
        }})
    }
    /// `(status, body)` for the named protocol (`"openai"`/`"anthropic"`).
    pub fn render(&self, protocol: &str) -> (u16, Value) {
        if protocol == "anthropic" {
            (self.anthropic_status(), self.to_anthropic_json())
        } else {
            (self.openai_status(), self.to_openai_json())
        }
    }
}

/// Cap + scrub an untrusted upstream detail string before it reaches a
/// client or a log: strips control characters, redacts obvious bearer /
/// `sk-`-style secrets, and truncates to 500 chars so a hostile or
/// broken upstream cannot flood responses or leak credentials it echoed.
pub fn sanitize_message(raw: &str) -> String {
    // Labels whose following value is a secret. The separator between
    // label and value (`=`, `:`, quotes, spaces) is preserved; the
    // value token is redacted whole, including base64 `+/=` and
    // symbol characters (stopping at those leaked the tail).
    const LABELS: &[&str] = &[
        "aws_secret_access_key", "client_secret", "access_token", "auth_token",
        "refresh_token", "api_key", "apikey", "api-key", "x-api-key",
        "password", "passwd", "secret", "bearer", "basic", "token",
    ];
    // Only the first chars can survive the 500-char output cap; do not
    // scan an unbounded hostile payload.
    let chars: Vec<char> = raw.chars().take(8192).collect();
    let lower: Vec<char> = chars.iter().map(|c| c.to_ascii_lowercase()).collect();
    let mut out = String::with_capacity(512);
    let mut i = 0usize;
    while i < chars.len() {
        if out.chars().count() >= 500 {
            out.push('\u{2026}');
            break;
        }
        // `sk-`-style prefixed keys anywhere in the text.
        if lower[i..].starts_with(&['s', 'k', '-']) && i + 3 < chars.len()
            && chars[i + 3].is_alphanumeric()
        {
            out.push_str("sk-[redacted]");
            i += 3;
            while i < chars.len() && is_secret_char(chars[i]) {
                i += 1;
            }
            continue;
        }
        let label = LABELS.iter().find(|label| {
            let l: Vec<char> = label.chars().collect();
            lower[i..].starts_with(&l)
                && (i == 0 || !(chars[i - 1].is_alphanumeric() || chars[i - 1] == '_'))
        });
        if let Some(label) = label {
            let after = i + label.chars().count();
            // Separator run: spaces, `=`/`:` and an opening quote.
            let mut j = after;
            let mut saw_sep = false;
            while j < chars.len() && j - after <= 6
                && matches!(chars[j], ' ' | '\t' | '=' | ':' | '"' | '\'')
            {
                if matches!(chars[j], '=' | ':') {
                    saw_sep = true;
                }
                j += 1;
            }
            // `bearer <token>` / `basic <token>` use a space separator.
            let space_sep = matches!(*label, "bearer" | "basic")
                && after < chars.len() && chars[after] == ' ';
            if (saw_sep || space_sep) && j < chars.len() && is_secret_char(chars[j]) {
                for c in &chars[i..j] {
                    out.push(if c.is_control() { ' ' } else { *c });
                }
                while j < chars.len() && is_secret_char(chars[j]) {
                    j += 1;
                }
                out.push_str("[redacted]");
                i = j;
                continue;
            }
        }
        let c = chars[i];
        out.push(if c.is_control() && c != '\t' { ' ' } else { c });
        i += 1;
    }
    out.trim().to_string()
}

/// Characters a secret value may contain. Whitespace, quotes and
/// sentence/structure punctuation terminate the token.
fn is_secret_char(c: char) -> bool {
    !c.is_whitespace()
        && !c.is_control()
        && !matches!(c, '"' | '\'' | ',' | ';' | '}' | ']' | ')' | '>' | '<')
}

impl std::fmt::Display for GatewayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}
impl std::error::Error for GatewayError {}

// ---------------------------------------------------------------------------
// Upstream error-body parsing + cross-shape translation
//
// `from_upstream_status` classifies by status alone and the HTTP layer
// passed it a truncated raw payload, so an upstream's structured
// message/param/code were buried in a JSON blob. These parsers read
// either wire shape, keep the useful fields (sanitized), and still
// classify by status — an upstream 401 stays a gateway 502, etc.
// ---------------------------------------------------------------------------

impl GatewayError {
    /// Parse an OpenAI error body (`{"error":{message,type,param,code}}`).
    pub fn from_openai_json(status: u16, v: &Value) -> Self {
        let err = &v["error"];
        let mut e = Self::from_upstream_status(
            status, err["message"].as_str().unwrap_or("upstream error"));
        // Structured message is already client-shaped: keep it verbatim
        // (sanitized), without the "upstream <status>:" prefix.
        if let Some(m) = err["message"].as_str().filter(|m| !m.is_empty()) {
            e.message = sanitize_message(m);
        }
        if let Some(p) = err["param"].as_str().filter(|s| !s.is_empty()) {
            // Upstream-controlled: scrub + bound before it reaches a
            // client, a log line, or the monitor (CRLF / secret echo).
            let p: String = sanitize_message(p).chars().take(128).collect();
            if !p.is_empty() {
                e.param = Some(p);
            }
        }
        // Preserve the upstream code unless classification overrode it
        // for gateway semantics (upstream_auth etc.).
        if e.code.is_none() {
            if let Some(c) = err["code"].as_str().filter(|s| !s.is_empty()) {
                // Codes are machine tokens: anything outside the safe
                // charset (or that sanitizing had to redact) is dropped
                // so the classified default code stands instead of an
                // upstream-echoed secret or log-injection payload.
                let safe = c.len() <= 128
                    && c.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.'))
                    && sanitize_message(c) == c;
                if safe {
                    e.code = Some(c.to_string());
                }
            }
        }
        e
    }

    /// Parse an Anthropic error body (`{"type":"error","error":{...}}`).
    pub fn from_anthropic_json(status: u16, v: &Value) -> Self {
        let err = &v["error"];
        let mut e = Self::from_upstream_status(
            status, err["message"].as_str().unwrap_or("upstream error"));
        if let Some(m) = err["message"].as_str().filter(|m| !m.is_empty()) {
            e.message = sanitize_message(m);
        }
        // Anthropic overloaded is 529 even if a proxy flattened it to 503.
        if err["type"].as_str() == Some("overloaded_error") && e.kind != ErrorKind::Overloaded {
            e = Self::overloaded(e.message.clone(), e.retry_after_secs.unwrap_or(5));
        }
        e
    }

    /// Parse an upstream error payload of either shape (or plain text),
    /// honouring a `Retry-After` value when the transport captured one.
    pub fn from_upstream_body(status: u16, body: &str, retry_after_secs: Option<u64>) -> Self {
        let mut e = match serde_json::from_str::<Value>(body) {
            Ok(v) if v["type"].as_str() == Some("error") && v["error"].is_object() => {
                Self::from_anthropic_json(status, &v)
            }
            Ok(v) if v["error"].is_object() => Self::from_openai_json(status, &v),
            Ok(v) if v["error"].is_string() => {
                Self::from_upstream_status(status, v["error"].as_str().unwrap_or("upstream error"))
            }
            _ => Self::from_upstream_status(status, body),
        };
        if let Some(secs) = retry_after_secs.filter(|s| *s > 0) {
            if matches!(e.kind, ErrorKind::RateLimited | ErrorKind::Overloaded | ErrorKind::QuotaExceeded) {
                e.retry_after_secs = Some(secs);
            }
        }
        e
    }

    /// SSE-framed error for a stream that already started (status is
    /// already 200 on the wire; the shape still matches the client).
    pub fn render_sse(&self, protocol: &str) -> String {
        if protocol == "anthropic" {
            format!("event: error\ndata: {}\n\n", self.to_anthropic_json())
        } else {
            format!("data: {}\n\n", self.to_openai_json())
        }
    }

    /// Response headers the HTTP layer must attach (Retry-After).
    pub fn headers(&self) -> Vec<(String, String)> {
        match self.retry_after_secs {
            Some(secs) => vec![("Retry-After".to_string(), secs.to_string())],
            None => Vec::new(),
        }
    }
}

/// Translate an upstream error body into the client's shape:
/// `(status, body)` for `to_protocol`, classified by upstream status.
pub fn translate_error_body(
    status: u16, body: &str, retry_after_secs: Option<u64>, to_protocol: &str,
) -> (u16, Value) {
    GatewayError::from_upstream_body(status, body, retry_after_secs).render(to_protocol)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_request_shapes() {
        let e = GatewayError::invalid("messages[0].role", "unknown role");
        assert_eq!(e.openai_status(), 400);
        let v = e.to_openai_json();
        assert_eq!(v["error"]["type"], "invalid_request_error");
        assert_eq!(v["error"]["param"], "messages[0].role");
        assert_eq!(v["error"]["code"], Value::Null);
        let v = e.to_anthropic_json();
        assert_eq!(v["type"], "error");
        assert_eq!(v["error"]["type"], "invalid_request_error");
        assert_eq!(v["error"]["message"], "unknown role");
    }

    #[test]
    fn model_not_found_is_404_both() {
        let e = GatewayError::model_not_found("nope-9");
        assert_eq!(e.render("openai").0, 404);
        assert_eq!(e.render("anthropic").0, 404);
        assert_eq!(e.to_openai_json()["error"]["code"], "model_not_found");
        assert_eq!(e.to_openai_json()["error"]["param"], "model");
        assert_eq!(e.to_anthropic_json()["error"]["type"], "not_found_error");
        assert!(e.message.contains("nope-9"));
    }

    #[test]
    fn rate_limited_429_with_retry_after() {
        let e = GatewayError::rate_limited("api key", 0);
        assert_eq!(e.openai_status(), 429);
        assert_eq!(e.anthropic_status(), 429);
        assert_eq!(e.retry_after_secs, Some(1)); // never 0
        assert_eq!(e.to_openai_json()["error"]["type"], "rate_limit_error");
        assert_eq!(e.to_anthropic_json()["error"]["type"], "rate_limit_error");
    }

    #[test]
    fn overloaded_503_openai_529_anthropic() {
        let e = GatewayError::overloaded("all circuits open", 30);
        assert_eq!(e.openai_status(), 503);
        assert_eq!(e.anthropic_status(), 529);
        assert_eq!(e.to_anthropic_json()["error"]["type"], "overloaded_error");
        assert_eq!(e.retry_after_secs, Some(30));
    }

    #[test]
    fn auth_permission_too_large_statuses() {
        assert_eq!(GatewayError::new(ErrorKind::Authentication, "x").openai_status(), 401);
        assert_eq!(GatewayError::new(ErrorKind::Permission, "x").anthropic_status(), 403);
        let e = GatewayError::too_large("messages", "too much");
        assert_eq!(e.openai_status(), 413);
        assert_eq!(e.to_anthropic_json()["error"]["type"], "request_too_large");
    }

    #[test]
    fn upstream_status_classification() {
        assert_eq!(GatewayError::from_upstream_status(400, "bad").kind, ErrorKind::InvalidRequest);
        assert_eq!(GatewayError::from_upstream_status(404, "gone").openai_status(), 404);
        assert_eq!(GatewayError::from_upstream_status(429, "slow").openai_status(), 429);
        assert_eq!(GatewayError::from_upstream_status(529, "busy").anthropic_status(), 529);
        // Upstream credential problems are gateway config faults: 502,
        // not the caller's 401.
        assert_eq!(GatewayError::from_upstream_status(401, "bad key").openai_status(), 502);
        assert_eq!(GatewayError::from_upstream_status(500, "boom").openai_status(), 502);
        assert!(GatewayError::from_upstream_status(500, "boom").message.contains("boom"));
    }
    #[test]
    fn quota_context_timeout_conflict_taxonomy() {
        let q = GatewayError::quota_exceeded("api key", Some(3600));
        assert_eq!(q.openai_status(), 429);
        assert_eq!(q.to_openai_json()["error"]["code"], "insufficient_quota");
        assert_eq!(q.category(), "quota_exceeded");
        assert!(!q.is_retryable() && q.is_client_error());
        assert_eq!(q.retry_after_secs, Some(3600));
        let c = GatewayError::context_too_long("messages", "too long");
        assert_eq!(c.openai_status(), 400);
        assert_eq!(c.effective_code(), "context_length_exceeded");
        assert_eq!(c.param.as_deref(), Some("messages"));
        let t = GatewayError::timeout("deadline");
        assert_eq!(t.openai_status(), 504);
        assert!(t.is_retryable() && !t.is_client_error());
        assert_eq!(GatewayError::conflict("dup").openai_status(), 409);
        assert_eq!(GatewayError::authentication("bad").effective_code(), "invalid_api_key");
        assert_eq!(GatewayError::permission("no").openai_status(), 403);
        // Every kind has a distinct stable category.
        let kinds = [ErrorKind::InvalidRequest, ErrorKind::Authentication,
            ErrorKind::Permission, ErrorKind::ModelNotFound, ErrorKind::TooLarge,
            ErrorKind::RateLimited, ErrorKind::Upstream, ErrorKind::Overloaded,
            ErrorKind::QuotaExceeded, ErrorKind::ContextTooLong,
            ErrorKind::Timeout, ErrorKind::Conflict];
        let mut cats: Vec<_> = kinds.iter()
            .map(|k| GatewayError::new(*k, "x").category()).collect();
        cats.sort(); cats.dedup();
        assert_eq!(cats.len(), kinds.len());
    }

    #[test]
    fn upstream_deep_classification_and_sanitizing() {
        assert_eq!(GatewayError::from_upstream_status(402, "pay").kind, ErrorKind::QuotaExceeded);
        assert_eq!(GatewayError::from_upstream_status(504, "slow").kind, ErrorKind::Timeout);
        assert_eq!(GatewayError::from_upstream_status(409, "dup").openai_status(), 409);
        let e = GatewayError::from_upstream_status(401, "bad key sk-secret123456");
        assert_eq!(e.openai_status(), 502);
        assert_eq!(e.effective_code(), "upstream_auth");
        assert!(!e.message.contains("secret123456"), "{}", e.message);
        let e = GatewayError::from_upstream_status(500, "Authorization: Bearer abc.def-123 boom");
        assert!(!e.message.contains("abc.def-123"), "{}", e.message);
        assert!(e.message.contains("boom"));
        let long = "x".repeat(5000);
        assert!(sanitize_message(&long).chars().count() <= 501);
        assert_eq!(sanitize_message("a\u{7}b\nc"), "a b c");
    }
}

#[cfg(test)]
mod lane_b_tests {
    use super::*;

    #[test]
    fn upstream_error_bodies_translate_between_shapes() {
        // OpenAI upstream 400 -> Anthropic client, param/code preserved.
        let body = r#"{"error":{"message":"unknown role","type":"invalid_request_error","param":"messages[0].role","code":"bad_role"}}"#;
        let (status, v) = translate_error_body(400, body, None, "anthropic");
        assert_eq!(status, 400);
        assert_eq!(v["type"], "error");
        assert_eq!(v["error"]["message"], "unknown role");
        let e = GatewayError::from_upstream_body(400, body, None);
        assert_eq!(e.param.as_deref(), Some("messages[0].role"));
        assert_eq!(e.code.as_deref(), Some("bad_role"));

        // Anthropic upstream 429 -> OpenAI client, Retry-After honoured.
        let body = r#"{"type":"error","error":{"type":"rate_limit_error","message":"slow down"}}"#;
        let e = GatewayError::from_upstream_body(429, body, Some(42));
        assert_eq!(e.kind, ErrorKind::RateLimited);
        assert_eq!(e.retry_after_secs, Some(42));
        assert_eq!(e.headers(), vec![("Retry-After".to_string(), "42".to_string())]);
        let (status, v) = translate_error_body(429, body, Some(42), "openai");
        assert_eq!(status, 429);
        assert_eq!(v["error"]["type"], "rate_limit_error");

        // Anthropic overloaded flattened to 503 by a proxy -> 529 back.
        let body = r#"{"type":"error","error":{"type":"overloaded_error","message":"busy"}}"#;
        assert_eq!(translate_error_body(503, body, None, "anthropic").0, 529);
        assert_eq!(translate_error_body(503, body, None, "openai").0, 503);

        // Upstream auth failure is a gateway 502, secret scrubbed.
        let body = r#"{"error":{"message":"bad key sk-secret123456","type":"authentication_error"}}"#;
        let (status, v) = translate_error_body(401, body, None, "openai");
        assert_eq!(status, 502);
        assert!(!v.to_string().contains("secret123456"));

        // Plain-text / malformed bodies still classify by status.
        assert_eq!(GatewayError::from_upstream_body(504, "gateway timeout", None).kind,
                   ErrorKind::Timeout);
        assert_eq!(sanitize_message("x-api-key: abc123456 rejected"),
                   "x-api-key: [redacted] rejected");
    }

    #[test]
    fn render_sse_matches_client_shape() {
        let e = GatewayError::overloaded("busy", 5);
        let s = e.render_sse("anthropic");
        assert!(s.starts_with("event: error\ndata: {") && s.contains("\"type\":\"error\""), "{s}");
        let s = e.render_sse("openai");
        assert!(s.starts_with("data: {\"error\""), "{s}");
        assert!(s.ends_with("\n\n"));
    }
}
