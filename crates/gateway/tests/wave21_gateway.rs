//! Wave 21 gateway fix lane: cross-protocol all-429 status +
//! Retry-After preservation, invalid JSON / model errors,
//! fabricated usage, metrics auth, and egress mapped-IPv6.
//! Local mocks only (L1); no real provider or key.

use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use unified_core::{Config, ProviderConfig};
use unified_gateway::embeddings::{
    dispatch, CapabilityRegistry, EmbeddingModel, UpstreamReply,
};
use unified_gateway::errors::GatewayError;
use unified_gateway::streaming::Usage;
use unified_gateway::wave18::EgressPolicy;
use unified_gateway::{Gateway, GatewayResponse};

/// Scripted upstream returning (status, extra headers, body).
fn spawn_upstream<F>(handler: F) -> u16
where
    F: Fn(usize, &str) -> (u16, Vec<(String, String)>, String) + Send + Sync + 'static,
{
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let handler = Arc::new(handler);
    let hits = Arc::new(Mutex::new(0usize));
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut sock) = stream else { break };
            let handler = handler.clone();
            let hits = hits.clone();
            std::thread::spawn(move || {
                let Some(req) = read_request(&mut sock) else { return };
                let index = {
                    let mut n = hits.lock().unwrap();
                    let i = *n;
                    *n += 1;
                    i
                };
                let (status, headers, body) = handler(index, &req);
                let mut head = format!(
                    "HTTP/1.1 {status} Status\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
                    body.len()
                );
                for (k, v) in headers {
                    head.push_str(&format!("{k}: {v}\r\n"));
                }
                head.push_str("\r\n");
                let _ = sock.write_all(head.as_bytes());
                let _ = sock.write_all(body.as_bytes());
                let _ = sock.flush();
            });
        }
    });
    port
}

fn read_request(sock: &mut TcpStream) -> Option<String> {
    let mut buf: Vec<u8> = Vec::new();
    let mut tmp = [0u8; 8192];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        match sock.read(&mut tmp) {
            Ok(0) => return None,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
            Err(_) => return None,
        }
        if buf.len() > 1 << 20 {
            return None;
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let content_len = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.trim()
                .eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().unwrap_or(0))
        })
        .unwrap_or(0);
    while buf.len() < header_end + content_len {
        match sock.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
            Err(_) => break,
        }
    }
    Some(String::from_utf8_lossy(&buf).to_string())
}

fn provider(id: &str, kind: &str, base: String, model: &str, priority: i32) -> ProviderConfig {
    ProviderConfig {
        id: id.into(),
        kind: kind.into(),
        base_url: base,
        api_key_env: None,
        models: vec![model.into()],
        priority,
        enabled: true,
    }
}

fn gateway_with(providers: Vec<ProviderConfig>) -> Gateway {
    let mut cfg = Config::default();
    cfg.providers = providers;
    Gateway::new(cfg)
}

fn header(resp: &GatewayResponse, name: &str) -> Option<String> {
    resp.headers
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.clone())
}

fn body_json(resp: &GatewayResponse) -> Value {
    serde_json::from_str(&resp.body).unwrap_or(json!(null))
}

#[test]
fn all_429_cross_protocol_preserves_status_and_earliest_retry_after() {
    // OpenAI client -> two Anthropic upstreams, both 429.
    let port_a = spawn_upstream(|_, _| {
        (
            429,
            vec![("Retry-After".into(), "42".into())],
            json!({"type":"error","error":{"type":"rate_limit_error","message":"slow a"}})
                .to_string(),
        )
    });
    let port_b = spawn_upstream(|_, _| {
        (
            429,
            vec![("retry-after-ms".into(), "7000".into())],
            json!({"type":"error","error":{"type":"rate_limit_error","message":"slow b"}})
                .to_string(),
        )
    });
    let gw = gateway_with(vec![
        provider("a", "anthropic", format!("http://127.0.0.1:{port_a}"), "m-1", 1),
        provider("b", "anthropic", format!("http://127.0.0.1:{port_b}"), "m-1", 2),
    ]);
    let resp = gw.handle_http(
        "POST",
        "/v1/chat/completions",
        &[],
        &json!({"model":"m-1","messages":[{"role":"user","content":"hi"}]}),
    );
    assert_eq!(resp.status, 429, "{}", resp.body);
    assert_eq!(header(&resp, "retry-after").as_deref(), Some("7"));
    assert_eq!(body_json(&resp)["error"]["type"], "rate_limit_error");

    // Anthropic client -> two OpenAI upstreams, both 429; the
    // earliest Retry-After wins even though it came first.
    let port_c = spawn_upstream(|_, _| {
        (
            429,
            vec![("Retry-After".into(), "9".into())],
            json!({"error":{"message":"slow c","type":"rate_limit_error","code":"rate_limit_exceeded"}})
                .to_string(),
        )
    });
    let port_d = spawn_upstream(|_, _| {
        (
            429,
            vec![("Retry-After".into(), "30".into())],
            json!({"error":{"message":"slow d","type":"rate_limit_error"}}).to_string(),
        )
    });
    let gw = gateway_with(vec![
        provider("c", "openai", format!("http://127.0.0.1:{port_c}/v1"), "m-1", 1),
        provider("d", "openai", format!("http://127.0.0.1:{port_d}/v1"), "m-1", 2),
    ]);
    let resp = gw.handle_http(
        "POST",
        "/v1/messages",
        &[],
        &json!({"model":"m-1","max_tokens":16,"messages":[{"role":"user","content":"hi"}]}),
    );
    assert_eq!(resp.status, 429, "{}", resp.body);
    assert_eq!(
        header(&resp, "retry-after").as_deref(),
        Some("9"),
        "headers={:?} body={}",
        resp.headers,
        resp.body
    );
    let v = body_json(&resp);
    assert_eq!(v["type"], "error");
    assert_eq!(v["error"]["type"], "rate_limit_error");

    // Gemini client -> same OpenAI upstreams: status + header
    // survive the Gemini error shape too.
    let resp = gw.handle_http(
        "POST",
        "/v1beta/models/m-1:generateContent",
        &[],
        &json!({"contents":[{"role":"user","parts":[{"text":"hi"}]}]}),
    );
    assert_eq!(resp.status, 429, "{}", resp.body);
    assert_eq!(header(&resp, "retry-after").as_deref(), Some("9"));
    assert_eq!(body_json(&resp)["error"]["status"], "RESOURCE_EXHAUSTED");

    // Retry-After: 0 is preserved, not replaced by a default.
    let e = GatewayError::from_upstream_body(
        429,
        r#"{"error":{"message":"now","type":"rate_limit_error"}}"#,
        Some(0),
    );
    assert_eq!(e.retry_after_secs, Some(0));
    assert_eq!(e.headers(), vec![("Retry-After".to_string(), "0".to_string())]);
}

#[test]
fn embeddings_all_429_preserves_earliest_retry_after() {
    let mut reg = CapabilityRegistry::new();
    reg.register_embedding(EmbeddingModel::openai("p-a", "embed-1").with_priority(1));
    reg.register_embedding(EmbeddingModel::openai("p-b", "embed-1").with_priority(2));
    let mut transport = |call: &unified_gateway::embeddings::UpstreamCall| {
        let retry = if call.provider_id == "p-a" { 42 } else { 7 };
        Ok(UpstreamReply {
            status: 429,
            retry_after_secs: Some(retry),
            body: json!({"error":{"message":"slow","type":"rate_limit_error"}}),
        })
    };
    let err = dispatch(
        &reg,
        &json!({"model":"embed-1","input":"x"}),
        &mut transport,
    )
    .unwrap_err();
    assert_eq!(err.openai_status(), 429);
    assert_eq!(err.retry_after_secs, Some(7));
}

#[test]
fn invalid_json_and_model_errors_are_protocol_shaped() {
    let gw = Gateway::new(Config::default());
    // Anthropic route: anthropic envelope, not OpenAI.
    let resp = gw.handle_http_raw("POST", "/v1/messages", &[], Some("application/json"), b"{nope");
    assert_eq!(resp.status, 400);
    let v = body_json(&resp);
    assert_eq!(v["type"], "error", "{v}");
    assert_eq!(v["error"]["type"], "invalid_request_error");
    // Gemini route: Google envelope.
    let resp = gw.handle_http_raw(
        "POST",
        "/v1beta/models/echo-1:generateContent",
        &[],
        Some("application/json"),
        b"[1,2",
    );
    assert_eq!(resp.status, 400);
    assert_eq!(body_json(&resp)["error"]["status"], "INVALID_ARGUMENT");
    // Non-object and empty data-plane bodies are 400 body errors.
    for raw in [&b"[1,2]"[..], b"\"text\"", b"42", b"", b"  "] {
        let resp = gw.handle_http_raw(
            "POST",
            "/v1/chat/completions",
            &[],
            Some("application/json"),
            raw,
        );
        assert_eq!(resp.status, 400, "{raw:?} {}", resp.body);
        assert_eq!(body_json(&resp)["error"]["param"], "body", "{}", resp.body);
    }
    // Unknown media model is a 404, never rerouted to echo/any
    // provider.
    let resp = gw.handle_http(
        "POST",
        "/v1/images/generations",
        &[],
        &json!({"model":"no-such-model","prompt":"x"}),
    );
    assert_eq!(resp.status, 404, "{}", resp.body);
    assert_eq!(body_json(&resp)["error"]["code"], "model_not_found");
}

#[test]
fn partial_or_empty_usage_is_not_fabricated_zero() {
    // Empty / partial usage objects are unknown, not 0/0.
    assert!(Usage::from_openai_json(&json!({})).is_none());
    assert!(Usage::from_openai_json(&json!({"prompt_tokens": 10})).is_none());
    assert!(Usage::from_anthropic_json(&json!({})).is_none());
    assert!(Usage::from_anthropic_json(&json!({"input_tokens": 10})).is_none());
    // Derivable from a reported total.
    let u = Usage::from_openai_json(&json!({"prompt_tokens": 10, "total_tokens": 14})).unwrap();
    assert_eq!((u.prompt_tokens, u.completion_tokens), (10, 4));

    // Upstream reporting usage {0,0} beside real text: the client
    // usage and accounting are estimated, never billed as zero.
    let port = spawn_upstream(|_, _| {
        (
            200,
            Vec::new(),
            json!({
                "id":"chatcmpl-x","object":"chat.completion","model":"m-1",
                "choices":[{"index":0,"message":{"role":"assistant","content":"hello world"},
                            "finish_reason":"stop"}],
                "usage":{"prompt_tokens":0,"completion_tokens":0,"total_tokens":0}
            })
            .to_string(),
        )
    });
    let gw = gateway_with(vec![provider(
        "p",
        "openai",
        format!("http://127.0.0.1:{port}/v1"),
        "m-1",
        1,
    )]);
    let resp = gw.handle_http(
        "POST",
        "/v1/chat/completions",
        &[],
        &json!({"model":"m-1","messages":[{"role":"user","content":"hi there friend"}]}),
    );
    assert_eq!(resp.status, 200, "{}", resp.body);
    let usage = &body_json(&resp)["usage"];
    assert!(usage["prompt_tokens"].as_u64().unwrap() > 0, "{usage}");
    assert!(usage["completion_tokens"].as_u64().unwrap() > 0, "{usage}");
}

#[test]
fn metrics_requires_admin_auth_when_configured() {
    let gw = Gateway::new(Config::default())
        .with_admin_token(Some("test-admin".into()));
    let resp = gw.handle_http("GET", "/metrics", &[], &json!({}));
    assert_eq!(resp.status, 401, "{}", resp.body);
    let resp = gw.handle_http(
        "GET",
        "/metrics",
        &[("x-unified-token".into(), "wrong".into())],
        &json!({}),
    );
    assert_eq!(resp.status, 401);
    let resp = gw.handle_http(
        "GET",
        "/metrics",
        &[("x-unified-token".into(), "test-admin".into())],
        &json!({}),
    );
    assert_eq!(resp.status, 200);
    assert!(resp.body.contains("unified_gateway_up 1"));
}

#[test]
fn egress_mapped_ipv6_and_respellings_are_classified() {
    let deny_loopback = EgressPolicy {
        deny_loopback: true,
        ..Default::default()
    };
    for host in [
        "[::ffff:127.0.0.1]",
        "[::127.0.0.1]",
        "[::1]",
        "127.1",
        "0x7f000001",
        "2130706433",
        "0177.0.0.1",
        "localhost.",
        "api.localhost.",
        "[2002:7f00:0001::]",
        // Wave 21 integration: core egress also unwraps Teredo
        // and local-use NAT64 (gateway-local copy missed both).
        "[2001:0:7f00:0001::]",
        "[64:ff9b:1::7f00:1]",
    ] {
        assert!(
            deny_loopback.check_host(host).is_err(),
            "loopback respelling allowed: {host}"
        );
    }
    let deny_private = EgressPolicy {
        deny_private_ips: true,
        ..Default::default()
    };
    for host in [
        "[::ffff:10.0.0.5]",
        "[::ffff:169.254.169.254]",
        "[64:ff9b::a9fe:a9fe]",
        "[fd00::1]",
        "[fe80::1%25eth0]",
        "[2002:0a00:0005::]",
        "[2001:0:0a00:0005::]",
        "[64:ff9b:1::a00:5]",
        "[ff02::1]",
        "[2001:db8::1]",
        "10.1",
        "0xa000005",
    ] {
        assert!(
            deny_private.check_host(host).is_err(),
            "private respelling allowed: {host}"
        );
    }
    // Public targets still pass; mapped public matches its IPv4
    // allow-list entry.
    assert!(deny_private.check_host("[::ffff:8.8.8.8]").is_ok());
    assert!(deny_loopback.check_host("api.example.com").is_ok());
    let allow = EgressPolicy {
        allow_host_suffixes: vec!["8.8.8.8".into()],
        deny_private_ips: true,
        deny_loopback: true,
    };
    assert!(allow.check_url("https://[::ffff:8.8.8.8]/v1").is_ok());
    assert!(allow.check_url("https://[::ffff:127.0.0.1]/v1").is_err());
}
