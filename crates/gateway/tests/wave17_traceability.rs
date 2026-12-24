//! Wave 17: traceability gap fills — Gemini generateContent ingress,
//! /healthz + /readyz + Prometheus /metrics, admin provider presets
//! and snapshot, all through the one `handle_http` dispatcher on the
//! built-in echo provider (no network, no secrets).

use serde_json::{json, Value};
use unified_core::Config;
use unified_gateway::Gateway;

fn body(resp: &unified_gateway::GatewayResponse) -> Value {
    serde_json::from_str(&resp.body).unwrap_or(json!(null))
}

#[test]
fn healthz_readyz_metrics() {
    let gw = Gateway::new(Config::default());
    let h = gw.handle_http("GET", "/healthz", &[], &json!({}));
    assert_eq!(h.status, 200);
    let r = gw.handle_http("GET", "/readyz", &[], &json!({}));
    assert_eq!(r.status, 200);
    assert_eq!(body(&r)["ready"], true);
    let m = gw.handle_http("GET", "/metrics", &[], &json!({}));
    assert_eq!(m.status, 200);
    assert!(m.content_type.starts_with("text/plain"));
    assert!(m.body.contains("unified_gateway_up 1"));
    assert!(m.body.contains("builtin-echo"));
}

#[test]
fn gemini_ingress_round_trip_and_stream() {
    let gw = Gateway::new(Config::default());
    let req = json!({"contents": [{"role": "user", "parts": [{"text": "hello gemini"}]}]});
    let resp = gw.handle_http(
        "POST",
        "/v1beta/models/echo-1:generateContent",
        &[],
        &req,
    );
    assert_eq!(resp.status, 200, "{}", resp.body);
    let v = body(&resp);
    assert_eq!(v["candidates"][0]["content"]["role"], "model");
    assert!(v["candidates"][0]["content"]["parts"][0]["text"]
        .as_str()
        .unwrap()
        .contains("hello gemini"));
    assert_eq!(v["modelVersion"], "echo-1");

    let stream = gw.handle_http(
        "POST",
        "/v1beta/models/echo-1:streamGenerateContent",
        &[],
        &req,
    );
    assert_eq!(stream.status, 200);
    assert_eq!(stream.content_type, "text/event-stream");
    assert!(stream.body.starts_with("data: {"));

    let models = gw.handle_http("GET", "/v1beta/models", &[], &json!({}));
    assert_eq!(models.status, 200);
    assert!(body(&models)["models"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["name"] == "models/echo-1"));

    // Unknown model: Gemini-shaped error, not OpenAI shape.
    let missing = gw.handle_http(
        "POST",
        "/v1beta/models/nope-9:generateContent",
        &[],
        &req,
    );
    assert_eq!(missing.status, 404);
    assert_eq!(body(&missing)["error"]["status"], "NOT_FOUND");
}

#[test]
fn admin_presets_and_snapshot_are_gated() {
    let gw = Gateway::new(Config::default()).with_admin_token(Some("test-admin".into()));
    let denied = gw.handle_http("GET", "/admin/api/provider-presets", &[], &json!({}));
    assert_eq!(denied.status, 401);
    let headers = vec![("x-unified-token".to_string(), "test-admin".to_string())];
    let presets = gw.handle_http("GET", "/admin/api/provider-presets", &headers, &json!({}));
    assert_eq!(presets.status, 200);
    let rows = body(&presets)["data"].as_array().unwrap().clone();
    assert!(rows.iter().any(|r| r["id"] == "google-gemini" && r["status"] == "supported"));
    assert!(rows.iter().any(|r| r["id"] == "amazon-bedrock" && r["status"] == "supported" && r["kind"] == "bedrock"));
    let snap = gw.handle_http("GET", "/admin/api/snapshot", &headers, &json!({}));
    assert_eq!(snap.status, 200);
    assert!(body(&snap)["providers"].is_array());
    // No admin token configured: fail closed, never open.
    let open = Gateway::new(Config::default());
    assert_eq!(
        open.handle_http("GET", "/admin/api/snapshot", &headers, &json!({})).status,
        503
    );
}

#[test]
fn media_passthrough_rerank_failover() {
    use std::io::{Read, Write};
    // Mock upstream: first provider 500s, second serves rerank.
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hits2 = hits.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut sock) = stream else { break };
            let hit = hits2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf);
            let (status, body) = if hit == 0 {
                ("500 Internal Server Error", "{\"error\":\"boom\"}")
            } else {
                ("200 OK", "{\"results\":[{\"index\":0,\"relevance_score\":0.9}]}")
            };
            let _ = write!(sock, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    let mut cfg = Config::default();
    cfg.providers = vec![
        unified_core::ProviderConfig {
            id: "bad".into(), kind: "openai".into(),
            base_url: format!("http://127.0.0.1:{port}/v1"),
            api_key_env: None, models: vec!["rerank-1".into()],
            priority: 1, enabled: true,
        },
        unified_core::ProviderConfig {
            id: "good".into(), kind: "openai".into(),
            base_url: format!("http://127.0.0.1:{port}/v1"),
            api_key_env: None, models: vec!["rerank-1".into()],
            priority: 2, enabled: true,
        },
    ];
    let gw = Gateway::new(cfg);
    let resp = gw.handle_http("POST", "/v1/rerank", &[],
        &json!({"model": "rerank-1", "query": "q", "documents": ["a"]}));
    assert_eq!(resp.status, 200, "{}", resp.body);
    assert!(resp.body.contains("relevance_score"));
    assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 2);
}
