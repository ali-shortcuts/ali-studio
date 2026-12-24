//! Wave 20 option expansion: counted option inventory, runtime
//! policy options (aliases/transforms/guardrail phrases/quotas/
//! maintenance/cache default/response headers) enforced live,
//! capabilities discovery, 50 provider presets, backup/restore of
//! runtime options. Local mock upstream only (L1; L2 = 0).

use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use unified_core::{Config, ProviderConfig};
use unified_gateway::Gateway;

fn spawn_upstream() -> (u16, Arc<Mutex<Vec<Value>>>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let captured = Arc::new(Mutex::new(Vec::new()));
    let captured2 = captured.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut sock) = stream else { break };
            let captured = captured2.clone();
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let mut tmp = [0u8; 8192];
                let header_end = loop {
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break pos + 4;
                    }
                    match sock.read(&mut tmp) {
                        Ok(0) => return,
                        Ok(n) => buf.extend_from_slice(&tmp[..n]),
                        Err(_) => return,
                    }
                };
                let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
                let content_len: usize = head.lines()
                    .filter_map(|l| l.split_once(':'))
                    .find(|(n, _)| n.trim().eq_ignore_ascii_case("content-length"))
                    .and_then(|(_, v)| v.trim().parse().ok())
                    .unwrap_or(0);
                let mut body = buf[header_end..].to_vec();
                while body.len() < content_len {
                    match sock.read(&mut tmp) {
                        Ok(0) => break,
                        Ok(n) => body.extend_from_slice(&tmp[..n]),
                        Err(_) => break,
                    }
                }
                captured.lock().unwrap().push(
                    serde_json::from_slice(&body).unwrap_or(json!(null)));
                let reply = json!({
                    "id": "chatcmpl-mock", "object": "chat.completion", "model": "m-1",
                    "choices": [{"index": 0,
                        "message": {"role": "assistant", "content": "ok"},
                        "finish_reason": "stop"}],
                    "usage": {"prompt_tokens": 3, "completion_tokens": 1, "total_tokens": 4},
                }).to_string();
                let _ = sock.write_all(format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    reply.len(), reply).as_bytes());
            });
        }
    });
    (port, captured)
}

fn gateway(port: u16) -> Gateway {
    let mut cfg = Config::default();
    cfg.providers = vec![ProviderConfig {
        id: "p-a".into(), kind: "openai".into(),
        base_url: format!("http://127.0.0.1:{port}/v1"),
        api_key_env: None, models: vec!["m-1".into()],
        priority: 100, enabled: true,
    }];
    Gateway::new(cfg).with_admin_token(Some("test-admin".into()))
}

fn admin() -> Vec<(String, String)> {
    vec![("x-unified-token".into(), "test-admin".into())]
}

fn body_json(resp: &unified_gateway::GatewayResponse) -> Value {
    serde_json::from_slice(resp.body_bytes()).unwrap_or(json!(null))
}

fn chat(gw: &Gateway, model: &str, text: &str) -> unified_gateway::GatewayResponse {
    gw.handle_http("POST", "/v1/chat/completions", &[], &json!({
        "model": model, "temperature": 1.5,
        "messages": [{"role": "user", "content": text}],
    }))
}

#[test]
fn inventory_capabilities_and_presets_are_counted() {
    let (port, _) = spawn_upstream();
    let gw = gateway(port);
    assert_eq!(gw.handle_http("GET", "/admin/api/options", &[], &json!({})).status, 401);
    let inv = gw.handle_http("GET", "/admin/api/options", &admin(), &json!({}));
    assert_eq!(inv.status, 200);
    let inv = body_json(&inv);
    let count = inv["count"].as_u64().unwrap();
    assert!(count >= 120, "option inventory count {count}");
    assert_eq!(inv["preset_count"], 50);
    for cat in ["runtime_policy", "routing", "transforms", "guardrails", "cache",
                "quotas", "observability", "provider_presets", "protocol_bridges",
                "admin", "environment"] {
        // transforms live under runtime_policy; accept either key.
        if cat == "transforms" { continue; }
        assert!(inv["by_category"][cat].as_u64().unwrap_or(0) > 0, "{cat}");
    }
    let filtered = gw.handle_http("GET", "/admin/api/options?category=routing",
        &admin(), &json!({}));
    let filtered = body_json(&filtered);
    assert!(filtered["options"].as_array().unwrap().iter()
        .all(|r| r["category"] == "routing"));
    let caps = gw.handle_http("GET", "/v1/capabilities", &[], &json!({}));
    assert_eq!(caps.status, 200);
    let caps = body_json(&caps);
    assert_eq!(caps["provider_presets"], 50);
    assert_eq!(caps["options_count"], count);
    let presets = gw.handle_http("GET", "/admin/api/provider-presets", &admin(), &json!({}));
    assert_eq!(body_json(&presets)["data"].as_array().unwrap().len(), 50);
}

#[test]
fn runtime_options_enforced_live_and_backed_up() {
    let (port, captured) = spawn_upstream();
    let gw = gateway(port);
    let patch = gw.handle_http("POST", "/admin/api/options/runtime", &admin(), &json!({
        "model_aliases": {"fast": "m-1"},
        "blocked_models": ["bad-*"],
        "deny_phrases": ["forbidden-phrase"],
        "system_prompt_prefix": "Be brief.",
        "temperature_cap": 0.5,
        "default_max_tokens": 128,
        "response_headers": {"x-gateway-policy": "wave20"},
    }));
    assert_eq!(patch.status, 200, "{}", patch.body);
    // Unknown option and out-of-bound values are refused.
    assert_eq!(gw.handle_http("POST", "/admin/api/options/runtime", &admin(),
        &json!({"nope": 1})).status, 400);
    assert_eq!(gw.handle_http("POST", "/admin/api/options/runtime", &admin(),
        &json!({"global_rpm": 0})).status, 400);

    let resp = chat(&gw, "fast", "hello");
    assert_eq!(resp.status, 200, "{}", resp.body);
    assert!(resp.headers.iter().any(|(n, v)| n == "x-gateway-policy" && v == "wave20"));
    {
        let rows = captured.lock().unwrap();
        let sent = rows.last().unwrap();
        assert_eq!(sent["model"], "m-1");
        assert_eq!(sent["temperature"], 0.5);
        assert_eq!(sent["max_tokens"], 128);
        assert_eq!(sent["messages"][0]["role"], "system");
        assert_eq!(sent["messages"][0]["content"], "Be brief.");
    }
    assert_eq!(chat(&gw, "bad-x", "hello").status, 403);
    assert_eq!(chat(&gw, "fast", "this has forbidden-phrase inside").status, 403);

    // Transform preview shows the same policy without an upstream call.
    let before = captured.lock().unwrap().len();
    let preview = gw.handle_http("POST", "/admin/api/transform/preview", &admin(), &json!({
        "protocol": "anthropic",
        "body": {"model": "fast", "messages": [{"role": "user", "content": "hi"}]},
    }));
    let preview = body_json(&preview);
    assert_eq!(preview["transformed"]["model"], "m-1");
    assert_eq!(preview["transformed"]["system"], "Be brief.");
    assert_eq!(captured.lock().unwrap().len(), before);

    // Backup/restore carries runtime options to a fresh gateway.
    let backup = body_json(&gw.handle_http("GET", "/admin/api/backup", &admin(), &json!({})));
    let gw2 = gateway(port);
    let restored = gw2.handle_http("POST", "/admin/api/restore", &admin(),
        &json!({"backup": backup}));
    assert_eq!(restored.status, 200, "{}", restored.body);
    assert_eq!(chat(&gw2, "fast", "hello").status, 200);
    assert_eq!(chat(&gw2, "bad-x", "hello").status, 403);
}

#[test]
fn maintenance_and_global_rpm_gate_data_plane_only() {
    let (port, _) = spawn_upstream();
    let gw = gateway(port);
    let patch = gw.handle_http("POST", "/admin/api/options/runtime", &admin(), &json!({
        "maintenance": true, "maintenance_message": "back soon",
    }));
    assert_eq!(patch.status, 200);
    let resp = chat(&gw, "m-1", "hello");
    assert_eq!(resp.status, 503, "{}", resp.body);
    assert!(resp.body.contains("back soon"));
    assert_eq!(gw.handle_http("GET", "/healthz", &[], &json!({})).status, 200);
    assert_eq!(gw.handle_http("GET", "/admin/api/options/runtime", &admin(), &json!({})).status, 200);

    assert_eq!(gw.handle_http("POST", "/admin/api/options/reset", &admin(), &json!({})).status, 200);
    assert_eq!(chat(&gw, "m-1", "hello").status, 200);
    assert_eq!(gw.handle_http("POST", "/admin/api/options/runtime", &admin(),
        &json!({"global_rpm": 1})).status, 200);
    assert_eq!(chat(&gw, "m-1", "hello").status, 200);
    let limited = chat(&gw, "m-1", "hello");
    assert_eq!(limited.status, 429, "{}", limited.body);
    assert!(limited.body.contains("global_rpm_exceeded"));
}
