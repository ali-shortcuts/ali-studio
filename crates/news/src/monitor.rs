//! Bug-monitor wiring for the news section: every real failure path
//! (feed fetch incl. the SSRF guard, in-run retry, circuit breaker,
//! domain rate limit, pipeline ingest, public API handlers) records one
//! particle event into the ONE unified bug file
//! (`unified_core::bug_monitor`), with a stable cause code, category,
//! retryable flag, HTTP status when known, and an English next step.
//!
//! Privacy: a feed URL is never recorded whole (its query can carry a
//! token) — only the host (`site`), a length+hash fingerprint of the
//! URL, and structured numbers. Error text passes through the core
//! redactor, and the few error strings that embed the raw URL
//! (invalid-URL parse errors) are replaced with a generic detail here.
//! Push device tokens never reach this module.
//!
//! Entry-point convention (mirrored in the scanner crate): the plain
//! public functions record into the process-wide `global()` monitor;
//! each has a `*_with_monitor` twin taking an explicit
//! [`BugMonitor`] (tests, embedding, a caller-owned file). Under this
//! crate's own `cfg(test)` the plain functions do not record, so unit
//! tests never append to a `.unified/bugs.jsonl` in the repo; the
//! `*_with_monitor` twins always record and are what the fault-injection
//! tests prove. Pure validators (`check_url`, `check_ip`,
//! `CircuitBreaker::allow`, `FeedState::record_failure`, …) stay pure:
//! the real path that acts on their verdict records the event.

use unified_core::bug_monitor::{
    global, BugEvent, BugMonitor, Cause, CauseCategory, EventKind, NextStep, Outcome, Phase,
    Section,
};

/// The monitor plain entry points record into, or `None` in this
/// crate's own unit tests (see module docs).
pub(crate) fn default_monitor() -> Option<BugMonitor> {
    if cfg!(test) {
        None
    } else {
        Some(global())
    }
}

/// One classified news failure: stable code + the fields the monitor
/// event needs. `operation` is the particle that failed
/// (`ssrf_guard`, `feed_fetch`, `circuit_breaker`, …).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewsFailure {
    pub operation: &'static str,
    pub code: String,
    pub category: CauseCategory,
    pub retryable: bool,
    pub outcome: Outcome,
    pub http_status: Option<u16>,
    /// Safe detail text (never a raw URL / secret); core redacts again.
    pub detail: Option<String>,
    pub next_step: NextStep,
}

fn failure(
    operation: &'static str,
    code: impl Into<String>,
    category: CauseCategory,
    retryable: bool,
    outcome: Outcome,
    detail: Option<String>,
    next_step: NextStep,
) -> NewsFailure {
    NewsFailure {
        operation,
        code: code.into(),
        category,
        retryable,
        outcome,
        http_status: None,
        detail,
        next_step,
    }
}

fn step(en: &str) -> NextStep {
    NextStep::english(en)
}

/// Classify a fetch/pipeline error string (the exact strings
/// [`crate::fetch`] and [`crate::pipeline`] produce) into a stable
/// monitor cause. Order matters: SSRF and breaker/rate gates first,
/// then HTTP status, then transport shapes.
pub fn classify_fetch_error(err: &str) -> NewsFailure {
    let lower = err.to_ascii_lowercase();
    let detail = Some(err.chars().take(300).collect::<String>());
    if lower.contains("ssrf") || lower.contains("target blocked") {
        return failure(
            "ssrf_guard",
            "NEWS_SSRF_TARGET_BLOCKED",
            CauseCategory::SiteRefused,
            false,
            Outcome::Refused,
            detail,
            step(
                "The SSRF guard blocked this feed target (private/local address or disallowed port); fix the feed URL to a public one — retrying the same target cannot succeed.",
            ),
        );
    }
    if lower.contains("circuit open") {
        return failure(
            "circuit_breaker",
            "NEWS_BREAKER_OPEN_BUSY",
            CauseCategory::Busy,
            true,
            Outcome::Busy,
            detail,
            step(
                "The per-domain circuit breaker is open after repeated failures; wait for the cooldown to end and the feed will be tried again.",
            ),
        );
    }
    if lower.contains("domain rate limit") {
        return failure(
            "domain_rate_limit",
            "NEWS_DOMAIN_RATE_LIMITED",
            CauseCategory::RateLimited,
            true,
            Outcome::Busy,
            detail,
            step(
                "This domain's per-minute request budget is full; the feed is deferred to the next poll automatically.",
            ),
        );
    }
    if let Some(status) = crate::fetch::error_status(err) {
        let retryable = crate::fetch::is_retryable_error(err);
        let (category, outcome, next_step) = match status {
            401 | 403 => (
                CauseCategory::Auth,
                Outcome::Refused,
                step(
                    "The publisher refused access (401/403); check the feed URL and whether it needs credentials this fetcher does not send.",
                ),
            ),
            404 | 410 => (
                CauseCategory::Mapping,
                Outcome::Refused,
                step(
                    "The feed no longer exists at this URL (404/410); get the publisher's current feed URL and replace it.",
                ),
            ),
            408 => (
                CauseCategory::Timeout,
                Outcome::Timeout,
                step(
                    "The publisher timed out (408); check the connection — the next poll retries automatically.",
                ),
            ),
            429 => (
                CauseCategory::RateLimited,
                Outcome::Refused,
                step(
                    "The publisher rate-limited us (429); the feed poll is already backed off — wait for it to resume.",
                ),
            ),
            500..=599 => (
                CauseCategory::Network,
                Outcome::Failed,
                step(
                    "The publisher returned a server error (5xx); usually transient — the next poll retries automatically.",
                ),
            ),
            _ => (
                CauseCategory::SiteRefused,
                Outcome::Refused,
                step(
                    "The publisher refused this feed request; open the feed URL in a browser to see what it serves now.",
                ),
            ),
        };
        let mut f = failure(
            "feed_fetch",
            format!("NEWS_FEED_HTTP_{status}"),
            category,
            retryable,
            outcome,
            detail,
            next_step,
        );
        f.http_status = Some(status);
        return f;
    }
    // Core classifier, not phrase matching: the Windows
    // WSAETIMEDOUT (os error 10060) sentence contains neither
    // "timed out" nor "timeout".
    if unified_core::net::is_timeout_error_text(err) {
        return failure(
            "feed_fetch",
            "NEWS_FEED_TIMEOUT",
            CauseCategory::Timeout,
            true,
            Outcome::Timeout,
            detail,
            step(
                "Fetching the feed timed out; check the internet connection and whether the publisher site is reachable.",
            ),
        );
    }
    if lower.contains("too large") {
        return failure(
            "feed_fetch",
            "NEWS_RESPONSE_TOO_LARGE_INVALID",
            CauseCategory::Config,
            false,
            Outcome::Failed,
            detail,
            step(
                "The feed response exceeded the size cap and was not ingested; if this feed is legitimate, the size cap needs raising.",
            ),
        );
    }
    if lower.contains("unexpected content type") {
        return failure(
            "feed_fetch",
            "NEWS_UNEXPECTED_CONTENT_PARSE",
            CauseCategory::Parse,
            false,
            Outcome::Failed,
            detail,
            step(
                "This URL served an HTML page instead of a feed; find the publisher's real RSS/Atom URL and replace it.",
            ),
        );
    }
    if lower.contains("too many redirects") {
        return failure(
            "feed_fetch",
            "NEWS_REDIRECT_LOOP_INVALID",
            CauseCategory::Config,
            false,
            Outcome::Failed,
            detail,
            step(
                "The feed redirected too many times (likely a loop); enter the feed's final URL directly.",
            ),
        );
    }
    if lower.contains("malformed http") {
        return failure(
            "feed_fetch",
            "NEWS_HTTP_RESPONSE_MALFORMED_PARSE",
            CauseCategory::Parse,
            false,
            Outcome::Failed,
            detail,
            step(
                "The publisher's reply was not well-formed HTTP; if it repeats, send this bug file back.",
            ),
        );
    }
    if lower.contains("tls") || lower.contains("certificate") || lower.contains("alert") {
        return failure(
            "feed_fetch",
            "NEWS_FEED_TLS_NETWORK_ERROR",
            CauseCategory::Network,
            false,
            Outcome::Failed,
            detail,
            step(
                "The TLS connection to the publisher failed; check the publisher's certificate and the system clock.",
            ),
        );
    }
    if lower.starts_with("dns:") || lower.contains("dns:") {
        return failure(
            "feed_fetch",
            "NEWS_FEED_DNS_FAILED",
            CauseCategory::Network,
            true,
            Outcome::Failed,
            detail,
            step(
                "The publisher's hostname did not resolve (DNS); check the connection and the feed's domain spelling.",
            ),
        );
    }
    if lower.starts_with("connect ") {
        return failure(
            "feed_fetch",
            "NEWS_FEED_CONNECT_FAILED",
            CauseCategory::Network,
            true,
            Outcome::Failed,
            detail,
            step(
                "Could not connect to the publisher's server; check whether the site is up and the connection works.",
            ),
        );
    }
    if lower.starts_with("read:") || lower.starts_with("write:") {
        return failure(
            "feed_fetch",
            "NEWS_FEED_TRANSPORT_NETWORK_ERROR",
            CauseCategory::Network,
            true,
            Outcome::Failed,
            detail,
            step(
                "The connection broke mid-fetch; usually transient — the next poll retries automatically.",
            ),
        );
    }
    // Invalid URL and anything else: the raw error can embed the whole
    // URL (query included), so the detail stays generic on purpose.
    failure(
        "feed_fetch",
        "NEWS_FEED_URL_INVALID",
        CauseCategory::Config,
        false,
        Outcome::Failed,
        Some("feed URL could not be parsed or is not http(s)".to_string()),
        step(
            "The feed URL could not be parsed or is not http(s); enter the complete, correct feed URL.",
        ),
    )
}

/// Classify a public-API error. The message is safe to record (ids,
/// category names) except push registration, whose message mentions
/// the device token — there the detail is generic by construction.
pub fn classify_api_error(operation: &str, status: u16, code: &str, message: &str) -> NewsFailure {
    let (category, outcome, next_step) = match status {
        404 => (
            CauseCategory::Mapping,
            Outcome::Refused,
            step(
                "The requested item is not in the news store; check the id or fetch a fresh list.",
            ),
        ),
        _ => (
            CauseCategory::Config,
            Outcome::Failed,
            step(
                "The API request was invalid; fix the request parameters to match the contract.",
            ),
        ),
    };
    let detail = if operation == "api_push_register" {
        Some("push registration rejected (missing/short device token or unsupported platform)".to_string())
    } else {
        Some(message.chars().take(300).collect())
    };
    // Short code on purpose: the core identifier sanitizer redacts
    // >=32-char alphanumeric codes containing a digit as secret-like,
    // which would erase NEWS_API_INVALID_ARGUMENT_HTTP_400 (32 chars).
    let short_code = match code {
        "INVALID_ARGUMENT" => "INVALID",
        other => other,
    };
    let mut f = failure(
        // Operation is caller-supplied; leak is avoided by mapping to a
        // static particle name in `record_api_failure` instead.
        "api_request",
        format!("NEWS_API_{short_code}_HTTP_{status}"),
        category,
        false,
        outcome,
        detail,
        next_step,
    );
    f.http_status = Some(status);
    f
}

pub(crate) fn cause_of(f: &NewsFailure) -> Cause {
    let mut cause = Cause::new(f.code.clone())
        .category(f.category)
        .retryable(f.retryable);
    if let Some(status) = f.http_status {
        cause = cause.with_http_status(status);
    }
    if let Some(detail) = &f.detail {
        cause = cause.with_detail(detail.clone());
    }
    cause
}

/// Host of a feed URL for the event `site` field; never the full URL.
pub(crate) fn feed_host(url: &str) -> Option<String> {
    crate::fetch::parse_url(url).ok().map(|p| p.host)
}

/// Record one classified failure as a particle point event. `extra`
/// adds structured details (attempt, delay_ms, counts, …) and must
/// never attach secrets or message text.
pub(crate) fn record_failure(
    monitor: Option<&BugMonitor>,
    parent_correlation_id: Option<&str>,
    operation: &str,
    site: Option<&str>,
    f: &NewsFailure,
    extra: impl FnOnce(BugEvent) -> BugEvent,
) -> u64 {
    let Some(monitor) = monitor else { return 0 };
    let mut event = BugEvent::new(Section::News, EventKind::News, operation, Phase::Error)
        .outcome(f.outcome)
        .cause(cause_of(f))
        .next_step(f.next_step.clone());
    if let Some(site) = site {
        event = event.site(site.to_string());
    }
    if let Some(parent) = parent_correlation_id {
        event = event.parent_correlation(parent.to_string());
    }
    monitor.record_event_lossy(extra(event))
}

/// Record a fetch/pipeline error string, classified, with the feed
/// host as `site` and the URL as a fingerprint only.
pub(crate) fn record_fetch_error(
    monitor: Option<&BugMonitor>,
    parent_correlation_id: Option<&str>,
    url: &str,
    err: &str,
    attempt: Option<u32>,
    extra: impl FnOnce(BugEvent) -> BugEvent,
) -> u64 {
    let f = classify_fetch_error(err);
    let host = feed_host(url);
    record_failure(
        monitor,
        parent_correlation_id,
        f.operation,
        host.as_deref(),
        &f,
        |mut event| {
            event = event.detail_fingerprint("feed_url", url);
            if let Ok(parts) = crate::fetch::parse_url(url) {
                event = event
                    .detail_text("scheme", &parts.scheme)
                    .detail_int("port", parts.port as i64);
            }
            if let Some(attempt) = attempt {
                event = event.attempt(attempt);
            }
            if let Some(after) = crate::fetch::error_retry_after(err) {
                event = event.detail_int("retry_after_ms", after.as_millis() as i64);
            }
            extra(event)
        },
    )
}

/// Begin a pipeline operation guard (`ingest_feed` / `ingest_pack`):
/// start event now, paired finish/error on close, child particles
/// link back via `parent_correlation_id`. `None` when not recording.
pub(crate) fn begin_operation(
    monitor: Option<&BugMonitor>,
    parent_correlation_id: Option<&str>,
    operation: &str,
    site: Option<&str>,
) -> Option<unified_core::bug_monitor::OperationGuard> {
    let monitor = monitor?;
    Some(match parent_correlation_id {
        Some(parent) => monitor.begin_child(Section::News, site, EventKind::News, operation, parent),
        None => monitor.begin(Section::News, site, EventKind::News, operation),
    })
}

/// Record a public-API handler failure (`api_<handler>` particle).
pub(crate) fn record_api_failure(
    monitor: Option<&BugMonitor>,
    operation: &'static str,
    err: &crate::api::ApiError,
) -> u64 {
    let f = classify_api_error(operation, err.status, err.code, &err.message);
    record_failure(monitor, None, operation, None, &f, |event| event)
}

#[cfg(test)]
pub(crate) mod test_support {
    use unified_core::bug_monitor::BugMonitor;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// A monitor on a unique temp file plus a reader for its events.
    pub(crate) fn temp_monitor(tag: &str) -> (BugMonitor, PathBuf) {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "unified-news-monitor-test-{}-{tag}-{n}.jsonl",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        (BugMonitor::with_path(path.clone()), path)
    }

    pub(crate) fn read_events(path: &PathBuf) -> Vec<serde_json::Value> {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        text.lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).expect("monitor line is JSON"))
            .collect()
    }

    pub(crate) fn find<'a>(events: &'a [serde_json::Value], operation: &str) -> &'a serde_json::Value {
        events
            .iter()
            .find(|e| e["operation"] == operation)
            .unwrap_or_else(|| panic!("no {operation} event in {events:?}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_exact_causes() {
        let cases: &[(&str, &str, &str, bool)] = &[
            ("fetcher: target blocked: ssrf: address 127.0.0.1 is not permitted",
             "ssrf_guard", "NEWS_SSRF_TARGET_BLOCKED", false),
            ("fetcher: circuit open for example.af (cooldown 5000ms)",
             "circuit_breaker", "NEWS_BREAKER_OPEN_BUSY", true),
            ("fetcher: domain rate limit, retry in 1000ms",
             "domain_rate_limit", "NEWS_DOMAIN_RATE_LIMITED", true),
            ("fetcher: http status 503", "feed_fetch", "NEWS_FEED_HTTP_503", true),
            ("fetcher: http status 404", "feed_fetch", "NEWS_FEED_HTTP_404", false),
            ("fetcher: http status 429 retry-after=60", "feed_fetch", "NEWS_FEED_HTTP_429", true),
            ("fetcher: timeout", "feed_fetch", "NEWS_FEED_TIMEOUT", true),
            ("read: A connection attempt failed because the connected party did not \
              properly respond after a period of time (os error 10060)",
             "feed_fetch", "NEWS_FEED_TIMEOUT", true),
            ("fetcher: response too large", "feed_fetch", "NEWS_RESPONSE_TOO_LARGE_INVALID", false),
            ("fetcher: unexpected content type \"text/html\" (HTML, not a feed)",
             "feed_fetch", "NEWS_UNEXPECTED_CONTENT_PARSE", false),
            ("fetcher: too many redirects", "feed_fetch", "NEWS_REDIRECT_LOOP_INVALID", false),
            ("connect 203.0.113.7:443: Connection refused",
             "feed_fetch", "NEWS_FEED_CONNECT_FAILED", true),
            ("dns: example.af: failed to lookup address information",
             "feed_fetch", "NEWS_FEED_DNS_FAILED", true),
        ];
        for (err, operation, code, retryable) in cases {
            let f = classify_fetch_error(err);
            assert_eq!(f.operation, *operation, "{err}");
            assert_eq!(f.code, *code, "{err}");
            assert_eq!(f.retryable, *retryable, "{err}");
            assert_eq!(f.next_step.fa, f.next_step.en, "next step English-only: {err}");
            assert!(!f.next_step.en.is_empty());
            // No low-confidence root causes in the bug file.
            assert_ne!(
                Cause::new(f.code.clone()).classification().confidence,
                unified_core::bug_monitor::ClassificationConfidence::Low,
                "{err} -> {}",
                f.code
            );
        }
        // Invalid URL: detail must not echo the raw URL/query.
        let f = classify_fetch_error("missing scheme: feed.example.af/rss?token=sekret");
        assert_eq!(f.code, "NEWS_FEED_URL_INVALID");
        assert!(!f.detail.unwrap().contains("sekret"));
    }
}
