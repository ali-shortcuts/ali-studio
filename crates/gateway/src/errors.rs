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
// `from_upstream_status` classifies by status alone. The parsers
// below read every real provider shape (wave 20 live no-key
// probes), keep the useful fields (sanitized), and classify
// semantically first — a credential fault is a gateway 502 +
// rotation whatever status carried it — falling back to status.
// ---------------------------------------------------------------------------

/// Structured fields lifted from any real provider error shape
/// (wave 20, live no-key probes + documented shapes). Providers do
/// not share one shape: OpenAI/Azure/OpenRouter nest under `error`
/// (code may be numeric), Anthropic/OpenCode-Go wrap
/// `{type:"error",error:{type,message}}`, Google adds
/// `error.status` + `error.details[].reason`, Ollama/xAI/Baseten use
/// a string `error`, Cerebras/Novita/Bedrock answer top-level
/// `message`/`Message`/`__type`/`reason`, and Mistral/AI21/Jina/
/// Replicate answer FastAPI/RFC-9457 `detail` (+`title`/`code`).
/// Extracting only the OpenAI nest buried the rest in a raw JSON
/// blob and, worse, status-only classification blamed the caller
/// for gateway credential faults that arrive as HTTP 400
/// (Gemini `API_KEY_INVALID`, AI21 missing-auth) or masked quota /
/// context / server faults behind generic 400/429.
#[derive(Default)]
struct UpstreamFields {
    message: Option<String>,
    param: Option<String>,
    /// String machine code (`error.code`, top-level `code`/`reason`).
    code: Option<String>,
    /// `error.type` / top-level `type` / Bedrock `__type` tail.
    err_type: Option<String>,
    /// Google canonical status (`error.status`).
    google_status: Option<String>,
    /// Google `details[].reason` values / Bedrock exception name.
    reasons: Vec<String>,
    /// Google `details[]` RetryInfo `retryDelay` seconds.
    retry_delay_secs: Option<u64>,
}

fn str_field(v: &Value, key: &str) -> Option<String> {
    v[key].as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

/// Bedrock `__type` / `x-amzn-errortype` values look like
/// `com.amazonaws...#AccessDeniedException` or
/// `AccessDeniedException:http://internal.amazon.com/...`.
fn exception_tail(raw: &str) -> String {
    let tail = raw.rsplit('#').next().unwrap_or(raw);
    tail.split(':').next().unwrap_or(tail).trim().to_string()
}

fn extract_fields(v: &Value) -> UpstreamFields {
    let mut f = UpstreamFields::default();
    let err = &v["error"];
    if err.is_object() {
        f.message = str_field(err, "message");
        f.param = str_field(err, "param");
        f.code = str_field(err, "code");
        f.err_type = str_field(err, "type");
        f.google_status = str_field(err, "status");
        if let Some(details) = err["details"].as_array() {
            for d in details {
                if let Some(r) = str_field(d, "reason") {
                    f.reasons.push(r);
                }
                if let Some(delay) = str_field(d, "retryDelay") {
                    // Google duration form: "30s" / "1.5s".
                    // "0s" is a real instruction (retry now),
                    // not a missing value; an unparseable delay
                    // is ignored rather than fabricated as 0.
                    if let Ok(secs) = delay.trim_end_matches('s').parse::<f64>() {
                        if secs >= 0.0 && secs.is_finite() {
                            f.retry_delay_secs = Some(secs.ceil() as u64);
                        }
                    }
                }
            }
        }
    } else if err.is_string() {
        f.message = str_field(v, "error");
    }
    // Top-level shapes (Cerebras, Novita, Bedrock, xAI, Jina).
    if f.message.is_none() {
        f.message = str_field(v, "message").or_else(|| str_field(v, "Message"));
    }
    if f.param.is_none() {
        f.param = str_field(v, "param");
    }
    if f.code.is_none() {
        f.code = str_field(v, "code").or_else(|| str_field(v, "reason"));
    }
    if f.err_type.is_none() {
        f.err_type = str_field(v, "type").filter(|t| t != "error");
    }
    if let Some(t) = str_field(v, "__type") {
        let tail = exception_tail(&t);
        f.reasons.push(tail.clone());
        if f.err_type.is_none() {
            f.err_type = Some(tail);
        }
    }
    // FastAPI / RFC 9457 `detail` (Mistral, AI21, Jina, Replicate,
    // DeepInfra 404). `detail` may be a string or a list of
    // validation rows with `msg`.
    if f.message.is_none() {
        f.message = str_field(v, "detail").or_else(|| {
            v["detail"].as_array().and_then(|rows| {
                rows.iter().find_map(|r| str_field(r, "msg").or_else(|| str_field(r, "message")))
            })
        });
    }
    if f.message.is_none() {
        f.message = str_field(v, "title");
    }
    f
}

/// Semantic class from structured signals, independent of the HTTP
/// status the provider chose to carry it on. `None` = fall back to
/// status classification.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Semantic {
    Auth,
    Quota,
    RateLimited,
    Overloaded,
    Server,
    ContextTooLong,
    ModelNotFound,
    ContentPolicy,
    Timeout,
    Conflict,
    Invalid,
}

fn semantic_class(status: u16, f: &UpstreamFields) -> Option<Semantic> {
    let mut tokens: Vec<String> = Vec::new();
    for t in [&f.code, &f.err_type, &f.google_status] {
        if let Some(t) = t {
            tokens.push(t.to_ascii_lowercase());
        }
    }
    for r in &f.reasons {
        tokens.push(r.to_ascii_lowercase());
    }
    let has = |names: &[&str]| tokens.iter().any(|t| names.contains(&t.as_str()));
    let msg = f.message.as_deref().unwrap_or("").to_ascii_lowercase();

    // Quota before rate: OpenAI carries insufficient_quota on 429,
    // but retrying the same credential cannot succeed.
    if has(&["insufficient_quota", "quota_exceeded", "billing_hard_limit_reached",
             "insufficient_balance", "payment_required"]) {
        return Some(Semantic::Quota);
    }
    if has(&["context_length_exceeded", "context_window_exceeded",
             "max_context_length_exceeded", "prompt_too_long",
             "input_too_long", "request_too_large_for_model"])
        || msg.contains("prompt is too long")
        || msg.contains("maximum context length")
        || msg.contains("context length exceeded")
    {
        return Some(Semantic::ContextTooLong);
    }
    if has(&["content_filter", "content_policy_violation", "content_policy",
             "moderation_blocked", "safety_blocked", "responsibleaipolicyviolation"]) {
        return Some(Semantic::ContentPolicy);
    }
    // Credential/config faults are the gateway's problem (502 +
    // rotate), whatever status carried them — Gemini reports a bad
    // key as 400 API_KEY_INVALID, AI21 missing auth as 400 detail,
    // Novita invalid key as 403 INVALID_API_KEY, Bedrock missing
    // SigV4 as 403 AccessDeniedException.
    if has(&["invalid_api_key", "incorrect_api_key_error", "authentication_error",
             "unauthenticated", "api_key_invalid", "access_denied",
             "credentials_missing", "auth_missing_api_key", "wrong_api_key",
             "missing_api_key", "unauthorized", "accessdeniedexception",
             "unrecognizedclientexception", "invalidclienttokenid",
             "signaturedoesnotmatch", "authfailure", "invalidsignatureexception",
             "expiredtokenexception", "permission_denied", "permissiondenied"])
        || tokens.iter().any(|t| t.starts_with("unauthenticated:"))
        || msg.contains("api key not valid")
        || msg.contains("bad or missing authentication")
        || msg.contains("authorization header is missing")
    {
        // A 403 PERMISSION_DENIED on a *valid* credential can also be
        // model entitlement; rotating first is still safe (the
        // entitlement path is detected separately in the failover
        // loop) and never blames the caller.
        return Some(Semantic::Auth);
    }
    if has(&["model_not_found", "deploymentnotfound", "modelnotfound",
             "resourcenotfoundexception", "not_found", "notfound"])
        && (status == 404 || status == 400)
    {
        return Some(Semantic::ModelNotFound);
    }
    if has(&["rate_limit_error", "rate_limit_exceeded", "resource_exhausted",
             "throttlingexception", "toomanyrequestsexception",
             "too_many_requests", "rate_limited"]) {
        return Some(Semantic::RateLimited);
    }
    if has(&["overloaded_error", "overloaded", "unavailable",
             "serviceunavailableexception", "modelstreamerrorexception"]) {
        return Some(Semantic::Overloaded);
    }
    if has(&["server_error", "api_error", "internal", "internalserverexception",
             "internal_error", "upstream_error"])
        && status < 500
    {
        // e.g. OpenCode Console: HTTP 400 {type:"server_error",
        // "Model is unavailable"} — a provider fault, not the
        // caller's malformed request; fail over, do not return 400.
        return Some(Semantic::Server);
    }
    if has(&["deadline_exceeded", "timeout", "requesttimeoutexception"]) {
        return Some(Semantic::Timeout);
    }
    if has(&["already_exists", "conflict", "conflictexception"]) {
        return Some(Semantic::Conflict);
    }
    if has(&["validationexception", "invalid_argument", "invalid_request_error",
             "invalid_request", "failed_precondition", "missingsessionid"]) {
        // Only trust an invalid-request token on 400/422: OpenAI
        // carries a missing-key 401 as type invalid_request_error,
        // and on 5xx the status is the stronger signal.
        if matches!(status, 400 | 422) {
            return Some(Semantic::Invalid);
        }
    }
    None
}

fn safe_code(raw: &str) -> Option<String> {
    // Machine tokens only: anything outside the safe charset (or
    // that sanitizing had to redact) is dropped so an
    // upstream-echoed secret / log-injection payload cannot ride
    // the code field. `:` is allowed (xAI `unauthenticated:…`).
    let ok = raw.len() <= 128
        && raw.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':'))
        && sanitize_message(raw) == raw;
    ok.then(|| raw.to_string())
}

impl GatewayError {
    /// Parse an OpenAI error body (`{"error":{message,type,param,code}}`).
    pub fn from_openai_json(status: u16, v: &Value) -> Self {
        Self::from_upstream_value(status, v, None, None)
    }

    /// Parse an Anthropic error body (`{"type":"error","error":{...}}`).
    pub fn from_anthropic_json(status: u16, v: &Value) -> Self {
        Self::from_upstream_value(status, v, None, None)
    }

    fn from_upstream_value(
        status: u16,
        v: &Value,
        retry_after_secs: Option<u64>,
        errortype_header: Option<&str>,
    ) -> Self {
        let mut f = extract_fields(v);
        if let Some(h) = errortype_header {
            let tail = exception_tail(h);
            if !tail.is_empty() && !f.reasons.contains(&tail) {
                f.reasons.push(tail);
            }
        }
        let message = f.message.clone().unwrap_or_else(|| "upstream error".into());
        let mut e = match semantic_class(status, &f) {
            Some(Semantic::Auth) => {
                Self::upstream(sanitize_message(&message)).with_code("upstream_auth")
            }
            Some(Semantic::Quota) => {
                let mut e = Self::quota_exceeded("upstream provider", retry_after_secs);
                e.message = sanitize_message(&message);
                e
            }
            Some(Semantic::RateLimited) => {
                let mut e = Self::rate_limited(
                    "upstream provider",
                    retry_after_secs.or(f.retry_delay_secs).unwrap_or(5),
                );
                e.message = sanitize_message(&message);
                e
            }
            Some(Semantic::Overloaded) => {
                Self::overloaded(sanitize_message(&message),
                                 retry_after_secs.or(f.retry_delay_secs).unwrap_or(5))
            }
            Some(Semantic::Server) => {
                Self::upstream(sanitize_message(&message)).with_code("upstream_server_error")
            }
            Some(Semantic::ContextTooLong) => {
                Self::context_too_long("messages", sanitize_message(&message))
            }
            Some(Semantic::ModelNotFound) => {
                let mut e = Self::new(ErrorKind::ModelNotFound, sanitize_message(&message));
                e.code = Some("model_not_found".into());
                e.param = Some("model".into());
                e
            }
            Some(Semantic::ContentPolicy) => {
                let mut e = Self::new(ErrorKind::InvalidRequest, sanitize_message(&message));
                e.code = Some("content_filter".into());
                e
            }
            Some(Semantic::Timeout) => Self::timeout(sanitize_message(&message)),
            Some(Semantic::Conflict) => Self::conflict(sanitize_message(&message)),
            Some(Semantic::Invalid) => {
                Self::new(ErrorKind::InvalidRequest, sanitize_message(&message))
            }
            None => {
                let mut e = Self::from_upstream_status(status, &message);
                // Structured message is already client-shaped: keep
                // it without the "upstream <status>:" prefix.
                if f.message.is_some() {
                    e.message = sanitize_message(&message);
                }
                e
            }
        };
        if let Some(p) = &f.param {
            let p: String = sanitize_message(p).chars().take(128).collect();
            if !p.is_empty() {
                e.param = Some(p);
            }
        }
        // Preserve the upstream code unless gateway semantics already
        // assigned one (upstream_auth, insufficient_quota, …).
        if e.code.is_none() {
            if let Some(c) = f.code.as_deref().and_then(safe_code) {
                e.code = Some(c);
            }
        }
        if let Some(secs) = retry_after_secs {
            if matches!(e.kind, ErrorKind::RateLimited | ErrorKind::Overloaded
                        | ErrorKind::QuotaExceeded) {
                e.retry_after_secs = Some(secs);
            }
        }
        e
    }

    /// Parse an upstream error payload of any real provider shape
    /// (or plain text), honouring a `Retry-After` value when the
    /// transport captured one.
    pub fn from_upstream_body(status: u16, body: &str, retry_after_secs: Option<u64>) -> Self {
        Self::from_upstream_body_with_errortype(status, body, retry_after_secs, None)
    }

    /// [`Self::from_upstream_body`] plus the AWS
    /// `x-amzn-errortype` response header, whose exception name is
    /// sometimes the only structured signal Bedrock sends
    /// (`{"Message":"Authorization header is missing"}`).
    pub fn from_upstream_body_with_errortype(
        status: u16,
        body: &str,
        retry_after_secs: Option<u64>,
        errortype_header: Option<&str>,
    ) -> Self {
        let mut e = match serde_json::from_str::<Value>(body) {
            Ok(v) if v.is_object() => {
                Self::from_upstream_value(status, &v, retry_after_secs, errortype_header)
            }
            _ => {
                let trimmed = body.trim_start();
                if trimmed.starts_with('<') {
                    // HTML error pages (Hugging Face router 401,
                    // CDN/proxy faults) must not flood the client
                    // with markup; status still classifies.
                    let mut e = Self::from_upstream_status(status, "non-JSON error body");
                    e.message = format!("upstream {status}: non-JSON error body");
                    e
                } else if trimmed.is_empty() {
                    Self::from_upstream_status(status, "empty error body")
                } else {
                    Self::from_upstream_status(status, body)
                }
            }
        };
        if let Some(secs) = retry_after_secs {
            if matches!(e.kind, ErrorKind::RateLimited | ErrorKind::Overloaded
                        | ErrorKind::QuotaExceeded) {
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
