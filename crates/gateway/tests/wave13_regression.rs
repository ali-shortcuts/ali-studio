//! Wave 13 adversarial regression tests (gateway). Written against
//! correct behaviour before the fixes; see
//! docs/gateway-orchestration-wave13.md.

use unified_gateway::errors::{sanitize_message, GatewayError};
use unified_gateway::routing::{backoff_ms, CircuitBreaker, ScopeBreaker};
use unified_gateway::tls::{parse_http_url, parse_https_url};

#[test]
fn sanitize_redacts_full_secret_charset_and_assignments() {
    // Bearer tokens are base64-ish: stopping at +/= leaked the tail.
    let out = sanitize_message("Authorization: Bearer abcDEF123+/xyzSECRETtail==");
    assert!(!out.contains("xyzSECRETtail"), "{out}");
    assert!(!out.contains("abcDEF123"), "{out}");
    // Basic auth and common assignments were not redacted at all.
    for sample in [
        "Authorization: Basic dXNlcjpzdXBlcnNlY3JldA==",
        "password=hunter2secretvalue",
        "client_secret: abcdef123456secret",
        "\"api_key\": \"plainsecretvalue123\"",
        "aws_secret_access_key = wJalrXUtnFEMIsecret",
    ] {
        let out = sanitize_message(sample);
        for leak in ["dXNlcj", "hunter2", "abcdef123456", "plainsecret", "wJalr"] {
            assert!(!out.contains(leak), "sample {sample:?} -> {out}");
        }
    }
}

#[test]
fn upstream_param_code_and_model_are_bounded_and_sanitized() {
    let body = serde_json::json!({"error": {
        "message": "boom",
        "param": format!("messages\r\nX-Injected: 1 {}", "p".repeat(5000)),
        "code": "sk-liveSECRETvalue1234567890",
    }});
    let e = GatewayError::from_openai_json(400, &body);
    let param = e.param.clone().unwrap_or_default();
    assert!(!param.contains('\r') && !param.contains('\n'), "{param:?}");
    assert!(param.chars().count() <= 128, "param unbounded: {}", param.len());
    let code = e.code.clone().unwrap_or_default();
    assert!(!code.contains("liveSECRET"), "{code}");
    assert!(code.chars().count() <= 128, "code unbounded: {}", code.len());

    // Model names come from the caller: control chars / secrets /
    // unbounded length must not reach clients or logs verbatim.
    let e = GatewayError::model_not_found(&format!(
        "m\r\nFAKE LOG LINE sk-secretvalue123456 {}",
        "x".repeat(5000)
    ));
    assert!(!e.message.contains('\r') && !e.message.contains('\n'), "{:?}", e.message);
    assert!(!e.message.contains("secretvalue"), "{}", e.message);
    assert!(e.message.chars().count() <= 600, "{}", e.message.len());
}

#[test]
fn url_parsing_rejects_injection_and_never_echoes_secrets() {
    // CRLF / spaces in host or path are request-splitting material
    // once build_request renders them into the request line/Host.
    for bad in [
        "https://example.com\r\nX-Injected: 1/v1",
        "https://exa mple.com/v1",
        "https://example.com/v1 HTTP/1.1\r\nX-Injected: 1",
        "https://example.com:0/v1",
        "https:///v1",
        "https://example.com:99999/v1",
    ] {
        assert!(parse_https_url(bad).is_err(), "accepted {bad:?}");
    }
    // Query-only URL: authority must not swallow the query as host.
    let (host, port, path) = parse_https_url("https://example.com?x=1").unwrap();
    assert_eq!((host.as_str(), port, path.as_str()), ("example.com", 443, "/?x=1"));
    // Fragments are client-side only; never sent upstream.
    let (_, _, path) = parse_http_url("http://example.com:8080/v1#frag").unwrap();
    assert_eq!(path, "/v1");
    // Error messages must not echo a URL carrying a secret query.
    let err = parse_https_url("ftp://example.com/?api_key=supersecretvalue").unwrap_err();
    assert!(!err.contains("supersecretvalue"), "{err}");
    let err = parse_https_url("https://user:supersecretvalue@example.com/").unwrap_err();
    assert!(!err.contains("supersecretvalue"), "{err}");
}

#[test]
fn backoff_never_exceeds_cap() {
    for attempt in 0..12 {
        assert!(backoff_ms(attempt, 1000, 100, "seed") <= 100, "attempt {attempt}");
        assert_eq!(backoff_ms(attempt, 1000, 0, "seed"), 0);
    }
}

#[test]
fn scope_breaker_state_is_bounded_under_scope_churn() {
    let mut b = ScopeBreaker::default();
    b.threshold = 1;
    b.cooldown_ms = 60_000;
    for i in 0..20_000 {
        b.record_failure_at(&format!("scope-{i}"), 1000);
    }
    // The oldest scope must have been evicted (bounded map), the
    // newest is still cooling.
    assert!(b.ready_at("scope-0", 1000), "scope map grew without bound");
    assert!(!b.ready_at("scope-19999", 1000));
}

#[test]
fn explicit_cooldown_never_shortens_an_active_one() {
    let mut b = CircuitBreaker::new();
    b.enter_cooldown_at(600_000, Some("rate_limited"), 0);
    // A later, shorter explicit cooldown (e.g. a second provider
    // signal) must not re-admit traffic early.
    b.enter_cooldown_at(1_000, Some("rate_limited"), 0);
    let snap = b.snapshot_at(0);
    assert_eq!(snap.cooldown_until_ms, Some(600_000));
    // Extending still works.
    b.enter_cooldown_at(900_000, Some("rate_limited"), 0);
    assert_eq!(b.snapshot_at(0).cooldown_until_ms, Some(900_000));
}
