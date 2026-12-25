//! Wave 20 lane C: real-provider paths without a key.
//!
//! Live no-key probes (2026-12-24, see
//! `docs/gateway-wave20-real-providers.md`) captured the real error
//! shape each public endpoint answers with no credential; those
//! shapes are replayed here against local mocks for every native
//! provider kind plus the OpenAI-compatible preset families, and
//! the gateway must classify them semantically (auth/quota/context/
//! server/model) instead of by raw status alone.
//!
//! Honest label: this is L1 mock proof + live *unauthenticated*
//! error-shape proof. A real-key success path for every provider
//! remains **unproven (L2, Ali-manual)** — no real key, account or
//! subscription was used.

use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use unified_core::{Config, ProviderConfig};
use unified_gateway::errors::{ErrorKind, GatewayError};
use unified_gateway::providers::{chat_endpoint, models_endpoint, ProviderKind};
use unified_gateway::Gateway;

fn classify(status: u16, body: &str) -> GatewayError {
    GatewayError::from_upstream_body(status, body, None)
}

#[test]
fn live_no_key_shapes_classify_semantically() {
    // (name, upstream status, live-captured body, kind, client status, code)
    let rows: &[(&str, u16, &str, ErrorKind, u16, &str)] = &[
        ("openai-chat", 401,
         r#"{"error":{"message":"You didn't provide an API key.","type":"invalid_request_error","param":null,"code":null}}"#,
         ErrorKind::Upstream, 502, "upstream_auth"),
        ("openai-responses", 401,
         r#"{"error":{"code":null,"message":"Missing bearer or basic authentication in header","param":null,"type":"invalid_request_error"}}"#,
         ErrorKind::Upstream, 502, "upstream_auth"),
        ("anthropic", 401,
         r#"{"type":"error","error":{"type":"authentication_error","message":"x-api-key header is required"},"request_id":"req_x"}"#,
         ErrorKind::Upstream, 502, "upstream_auth"),
        ("gemini", 403,
         r#"{"error":{"code":403,"message":"Permission denied on the service.","status":"PERMISSION_DENIED","details":[{"@type":"type.googleapis.com/google.rpc.ErrorInfo","reason":"ACCESS_DENIED","domain":"googleapis.com"}]}}"#,
         ErrorKind::Upstream, 502, "upstream_auth"),
        ("vertex", 401,
         r#"{"error":{"code":401,"message":"Request is missing required authentication credential.","status":"UNAUTHENTICATED","details":[{"reason":"CREDENTIALS_MISSING"}]}}"#,
         ErrorKind::Upstream, 502, "upstream_auth"),
        ("ollama-cloud", 401, r#"{"error":"Unauthorized"}"#,
         ErrorKind::Upstream, 502, "upstream_auth"),
        ("bedrock", 403, r#"{"Message":"Authorization header is missing"}"#,
         ErrorKind::Upstream, 502, "upstream_auth"),
        ("opencode-console-server-error", 400,
         r#"{"error":{"type":"server_error","message":"Upstream request failed: Model is unavailable."}}"#,
         ErrorKind::Upstream, 502, "upstream_server_error"),
        ("opencode-go-missing-session", 400,
         r#"{"type":"error","error":{"type":"MissingSessionID","message":"Request is missing x-opencode-session"}}"#,
         ErrorKind::InvalidRequest, 400, "invalid_request"),
        ("openrouter", 401,
         r#"{"error":{"message":"No cookie auth credentials found","code":401}}"#,
         ErrorKind::Upstream, 502, "upstream_auth"),
        ("deepseek", 401,
         r#"{"error":{"message":"Authentication Fails (governor)","type":"authentication_error","param":null,"code":"authentication_error"}}"#,
         ErrorKind::Upstream, 502, "upstream_auth"),
        ("groq", 401,
         r#"{"error":{"message":"Invalid API Key","type":"invalid_request_error","code":"invalid_api_key"}}"#,
         ErrorKind::Upstream, 502, "upstream_auth"),
        ("mistral-detail", 401, r#"{"detail":"Missing or unsupported credentials"}"#,
         ErrorKind::Upstream, 502, "upstream_auth"),
        ("xai", 401,
         r#"{"code":"unauthenticated:no-credentials","error":"No credentials presented."}"#,
         ErrorKind::Upstream, 502, "upstream_auth"),
        ("together", 401,
         r#"{"error":{"message":"Missing API key.","type":"invalid_request_error","code":"missing_api_key","param":null}}"#,
         ErrorKind::Upstream, 502, "upstream_auth"),
        ("fireworks-model", 404,
         r#"{"error":{"message":"Model not found, inaccessible, and/or not deployed","param":"model","code":"NOT_FOUND","type":"error"}}"#,
         ErrorKind::ModelNotFound, 404, "model_not_found"),
        ("cerebras-toplevel", 401,
         r#"{"message":"Wrong API Key","type":"invalid_request_error","param":"api_key","code":"wrong_api_key"}"#,
         ErrorKind::Upstream, 502, "upstream_auth"),
        ("perplexity", 401,
         r#"{"error":{"message":"Invalid API key provided.","type":"invalid_api_key","code":401}}"#,
         ErrorKind::Upstream, 502, "upstream_auth"),
        ("cohere-compat", 401,
         r#"{"error":{"message":"no api key supplied","type":"Unauthorized","param":null,"code":401},"id":"x"}"#,
         ErrorKind::Upstream, 502, "upstream_auth"),
        ("nvidia-text-404", 404, "404 page not found\n",
         ErrorKind::ModelNotFound, 404, "model_not_found"),
        ("sambanova-model", 404,
         r#"{"error":{"code":"model_not_found","message":"The model `probe-model` does not exist","param":"model","type":"invalid_request_error"}}"#,
         ErrorKind::ModelNotFound, 404, "model_not_found"),
        ("moonshot", 401,
         r#"{"error":{"message":"Incorrect API key provided","type":"incorrect_api_key_error"}}"#,
         ErrorKind::Upstream, 502, "upstream_auth"),
        ("dashscope", 401,
         r#"{"error":{"message":"No API-key provided.","type":"invalid_request_error"}}"#,
         ErrorKind::Upstream, 502, "upstream_auth"),
        ("baseten-string", 401, r#"{"error":"Authentication required."}"#,
         ErrorKind::Upstream, 502, "upstream_auth"),
        ("ai21-detail-400-auth", 400,
         r#"{"detail":"Bad request: bad or missing authentication."}"#,
         ErrorKind::Upstream, 502, "upstream_auth"),
        ("jina-detail", 401,
         r#"{"detail":"Authentication required.","code":"AUTH_MISSING_API_KEY"}"#,
         ErrorKind::Upstream, 502, "upstream_auth"),
        ("replicate-problem-json", 401,
         r#"{"title":"Unauthenticated","detail":"You did not pass an authentication token","status":401}"#,
         ErrorKind::Upstream, 502, "upstream_auth"),
        ("novita-toplevel", 403,
         r#"{"code":403,"reason":"INVALID_API_KEY","message":"invalid API key","metadata":{}}"#,
         ErrorKind::Upstream, 502, "upstream_auth"),
        ("deepinfra", 401,
         r#"{"error":{"message":"missing API key","type":"invalid_request_error","param":null,"code":"invalid_api_key"}}"#,
         ErrorKind::Upstream, 502, "upstream_auth"),
        ("deepinfra-wrong-path-404", 404, r#"{"detail":"Not Found"}"#,
         ErrorKind::ModelNotFound, 404, "model_not_found"),
    ];
    for (name, status, body, kind, client, code) in rows {
        let e = classify(*status, body);
        assert_eq!(e.kind, *kind, "{name}: {e:?}");
        assert_eq!(e.openai_status(), *client, "{name}");
        assert_eq!(e.effective_code(), *code, "{name}");
        // Clean message, never a raw JSON blob.
        assert!(!e.message.starts_with('{'), "{name}: {}", e.message);
        assert!(!e.message.contains("\"error\""), "{name}: {}", e.message);
    }
    // HTML error page (Hugging Face router 401 live): no markup flood.
    let e = classify(401, "<!DOCTYPE html>\n<html><head><title>HF</title>");
    assert_eq!(e.effective_code(), "upstream_auth");
    assert_eq!(e.message, "upstream 401: non-JSON error body");
    // Empty body (Perplexity wrong-path 404 live).
    let e = classify(404, "");
    assert_eq!(e.kind, ErrorKind::ModelNotFound);
}

#[test]
fn documented_real_shapes_beyond_no_key() {
    // Gemini bad key arrives as 400, not 401 (documented shape).
    let e = classify(400, r#"{"error":{"code":400,"message":"API key not valid. Please pass a valid API key.","status":"INVALID_ARGUMENT","details":[{"reason":"API_KEY_INVALID","domain":"googleapis.com"}]}}"#);
    assert_eq!(e.effective_code(), "upstream_auth");
    assert_eq!(e.openai_status(), 502);
    // Gemini quota/rate with RetryInfo delay honoured without header.
    let e = classify(429, r#"{"error":{"code":429,"message":"Resource exhausted.","status":"RESOURCE_EXHAUSTED","details":[{"@type":"type.googleapis.com/google.rpc.RetryInfo","retryDelay":"30s"}]}}"#);
    assert_eq!(e.kind, ErrorKind::RateLimited);
    assert_eq!(e.retry_after_secs, Some(30));
    // OpenAI quota on 429 is not a transient rate limit.
    let e = classify(429, r#"{"error":{"message":"You exceeded your current quota.","type":"insufficient_quota","code":"insufficient_quota"}}"#);
    assert_eq!(e.kind, ErrorKind::QuotaExceeded);
    assert!(!e.is_retryable());
    // Context overflow is its own class on every dialect.
    for (status, body) in [
        (400, r#"{"error":{"message":"maximum context length is 128000 tokens","type":"invalid_request_error","code":"context_length_exceeded","param":"messages"}}"#),
        (400, r#"{"type":"error","error":{"type":"invalid_request_error","message":"prompt is too long: 250000 tokens > 200000 maximum"}}"#),
        (400, r#"{"error":{"code":"context_length_exceeded","message":"This model's maximum context length is 128000 tokens."}}"#), // Azure
    ] {
        let e = classify(status, body);
        assert_eq!(e.kind, ErrorKind::ContextTooLong, "{body}");
        assert_eq!(e.openai_status(), 400);
    }
    // Azure deployment/auth/content-filter shapes.
    let e = classify(404, r#"{"error":{"code":"DeploymentNotFound","message":"The API deployment for this resource does not exist."}}"#);
    assert_eq!(e.kind, ErrorKind::ModelNotFound);
    let e = classify(401, r#"{"error":{"code":"401","message":"Access denied due to invalid subscription key or wrong API endpoint."}}"#);
    assert_eq!(e.effective_code(), "upstream_auth");
    let e = classify(400, r#"{"error":{"code":"content_filter","message":"The response was filtered.","param":"prompt"}}"#);
    assert_eq!(e.kind, ErrorKind::InvalidRequest);
    assert_eq!(e.effective_code(), "content_filter");
    // Bedrock exception shapes (+ errortype header as only signal).
    let e = classify(400, r#"{"__type":"com.amazonaws.bedrock#ValidationException","message":"Malformed input request."}"#);
    assert_eq!(e.kind, ErrorKind::InvalidRequest);
    assert_eq!(e.message, "Malformed input request.");
    let e = classify(429, r#"{"__type":"ThrottlingException","message":"Too many requests."}"#);
    assert_eq!(e.kind, ErrorKind::RateLimited);
    let e = GatewayError::from_upstream_body_with_errortype(
        403, r#"{"Message":"User is not authorized"}"#, None,
        Some("AccessDeniedException:http://internal.amazon.com/coral/"));
    assert_eq!(e.effective_code(), "upstream_auth");
    assert_eq!(e.message, "User is not authorized");
    // Anthropic overloaded flattened to 503 still renders 529.
    let e = classify(503, r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#);
    assert_eq!(e.kind, ErrorKind::Overloaded);
    assert_eq!(e.anthropic_status(), 529);
    // Ollama model-not-found string shape.
    let e = classify(404, r#"{"error":"model 'x' not found, try pulling it first"}"#);
    assert_eq!(e.kind, ErrorKind::ModelNotFound);
    assert!(e.message.contains("try pulling"));
    // Secret echoed by upstream is scrubbed in every shape.
    let e = classify(401, r#"{"detail":"bad key sk-secret123456"}"#);
    assert!(!e.message.contains("secret123456"), "{}", e.message);
}

#[test]
fn preset_endpoints_match_live_paths() {
    let chat = |base: &str| {
        chat_endpoint(ProviderKind::OpenAi, base, "m", false, None).unwrap()
    };
    // Live-proven wrong before wave 20 (404 / 200-OK health page).
    assert_eq!(chat("https://api.perplexity.ai/chat/completions"),
               "https://api.perplexity.ai/chat/completions");
    assert_eq!(chat("https://models.github.ai/inference/chat/completions"),
               "https://models.github.ai/inference/chat/completions");
    assert_eq!(chat("https://api.deepinfra.com/v1/openai"),
               "https://api.deepinfra.com/v1/openai/chat/completions");
    assert_eq!(chat("https://api.novita.ai/v3/openai"),
               "https://api.novita.ai/v3/openai/chat/completions");
    assert_eq!(chat("https://api.openai.com/v1"),
               "https://api.openai.com/v1/chat/completions");
    // Models sibling of a full-operation base, never appended after it.
    assert_eq!(
        models_endpoint(ProviderKind::OpenAi,
                        "https://models.github.ai/inference/chat/completions").unwrap(),
        "https://models.github.ai/inference/models");
    assert_eq!(
        models_endpoint(ProviderKind::OpenAi, "https://api.deepinfra.com/v1/openai").unwrap(),
        "https://api.deepinfra.com/v1/openai/models");
    // Preset catalog carries the corrected bases + dropped-by-design
    // embeddings-only surface labels (Voyage/Jina have no chat).
    let presets = unified_gateway::ingress_extras::provider_presets();
    let rows = presets["data"].as_array().unwrap();
    assert_eq!(rows.len(), 50);
    let get = |id: &str| rows.iter().find(|r| r["id"] == id).unwrap().clone();
    assert_eq!(get("perplexity")["base_url"],
               "https://api.perplexity.ai/chat/completions");
    assert_eq!(get("github-models")["base_url"],
               "https://models.github.ai/inference/chat/completions");
    assert_eq!(get("voyage-ai")["surface"], "embeddings");
    assert_eq!(get("jina")["surface"], "embeddings");
    assert_eq!(get("openai")["surface"], "chat");
}

// --- mock upstream failover proof -------------------------------------------

fn spawn(script: Vec<(u16, &'static str, String)>) -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let paths = Arc::new(Mutex::new(Vec::new()));
    let paths2 = paths.clone();
    let script = Arc::new(script);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut sock) = stream else { break };
            let paths = paths2.clone();
            let script = script.clone();
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let mut tmp = [0u8; 8192];
                let header_end = loop {
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break pos + 4;
                    }
                    match sock.read(&mut tmp) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => buf.extend_from_slice(&tmp[..n]),
                    }
                };
                let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
                let path = head.split_whitespace().nth(1).unwrap_or("").to_string();
                let content_len: usize = head.lines()
                    .filter_map(|l| l.split_once(':'))
                    .find(|(n, _)| n.trim().eq_ignore_ascii_case("content-length"))
                    .and_then(|(_, v)| v.trim().parse().ok())
                    .unwrap_or(0);
                let mut body = buf[header_end..].to_vec();
                while body.len() < content_len {
                    match sock.read(&mut tmp) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => body.extend_from_slice(&tmp[..n]),
                    }
                }
                let index = {
                    let mut rows = paths.lock().unwrap();
                    rows.push(path);
                    rows.len() - 1
                };
                let (status, ct, reply) = &script[index.min(script.len() - 1)];
                let _ = sock.write_all(format!(
                    "HTTP/1.1 {status} S\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    reply.len(), reply).as_bytes());
            });
        }
    });
    (port, paths)
}

fn provider(id: &str, kind: &str, port: u16, priority: i32) -> ProviderConfig {
    ProviderConfig {
        id: id.into(), kind: kind.into(),
        base_url: format!("http://127.0.0.1:{port}"),
        api_key_env: None, models: vec!["m-1".into()],
        priority, enabled: true,
    }
}

fn gateway(providers: Vec<ProviderConfig>) -> Gateway {
    let mut cfg = Config::default();
    cfg.providers = providers;
    Gateway::new(cfg)
}

fn chat(gw: &Gateway) -> unified_gateway::GatewayResponse {
    gw.handle_http("POST", "/v1/chat/completions", &[], &json!({
        "model": "m-1",
        "messages": [{"role": "user", "content": "hi"}],
    }))
}

fn echo_reply() -> String {
    json!({
        "id": "chatcmpl-mock", "object": "chat.completion", "model": "m-1",
        "choices": [{"index": 0, "message": {"role": "assistant", "content": "ok"},
                     "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 3, "completion_tokens": 1, "total_tokens": 4},
    }).to_string()
}

#[test]
fn semantic_400_auth_and_server_faults_fail_over() {
    // Gemini bad-key 400 on provider A must rotate/fail over to B,
    // not return 400 to the caller (pre-wave-20 behaviour).
    let (port, paths) = spawn(vec![
        (400, "application/json",
         r#"{"error":{"code":400,"message":"API key not valid.","status":"INVALID_ARGUMENT","details":[{"reason":"API_KEY_INVALID"}]}}"#.into()),
        (200, "application/json", echo_reply()),
    ]);
    let gw = gateway(vec![
        provider("gemini-a", "gemini", port, 1),
        provider("openai-b", "openai", port, 2),
    ]);
    let resp = chat(&gw);
    assert_eq!(resp.status, 200, "{}", resp.body);
    assert_eq!(paths.lock().unwrap().len(), 2);

    // OpenCode Console server_error on 400 fails over likewise.
    let (port, paths) = spawn(vec![
        (400, "application/json",
         r#"{"error":{"type":"server_error","message":"Model is unavailable."}}"#.into()),
        (200, "application/json", echo_reply()),
    ]);
    let gw = gateway(vec![
        provider("oc-a", "opencode-console", port, 1),
        provider("openai-b", "openai", port, 2),
    ]);
    let resp = chat(&gw);
    assert_eq!(resp.status, 200, "{}", resp.body);
    let rows = paths.lock().unwrap();
    assert!(rows[0].contains("/openai/v1/chat/completions"), "{rows:?}");

    // A genuinely caller-caused 400 still returns immediately.
    let (port, paths) = spawn(vec![
        (400, "application/json",
         r#"{"error":{"message":"unknown role","type":"invalid_request_error","param":"messages[0].role","code":"bad_role"}}"#.into()),
        (200, "application/json", echo_reply()),
    ]);
    let gw = gateway(vec![
        provider("a", "openai", port, 1),
        provider("b", "openai", port, 2),
    ]);
    let resp = chat(&gw);
    assert_eq!(resp.status, 400, "{}", resp.body);
    assert_eq!(paths.lock().unwrap().len(), 1);
}

#[test]
fn probe_classifies_auth_and_invalid_200() {
    // 200 text/plain "OK" (GitHub Models wrong-path live shape):
    // probe must not report ok.
    let (port, _) = spawn(vec![(200, "text/plain", "OK\r\n".into())]);
    let gw = gateway(vec![provider("gh", "openai", port, 1)])
        .with_admin_token(Some("test-admin".into()));
    let admin = vec![("x-unified-token".into(), "test-admin".into())];
    let resp = gw.handle_http("POST", "/admin/api/providers/gh/probe", &admin, &json!({}));
    let v: Value = serde_json::from_slice(resp.body_bytes()).unwrap();
    assert_eq!(v["ok"], false, "{v}");
    assert_eq!(v["classification"], "invalid_response", "{v}");

    // 401 auth shape: classification auth, clean message.
    let (port, _) = spawn(vec![(
        401, "application/json",
        r#"{"error":{"message":"Invalid API Key","code":"invalid_api_key"}}"#.into(),
    )]);
    let gw = gateway(vec![provider("a", "openai", port, 1)])
        .with_admin_token(Some("test-admin".into()));
    let resp = gw.handle_http("POST", "/admin/api/providers/a/probe", &admin, &json!({}));
    let v: Value = serde_json::from_slice(resp.body_bytes()).unwrap();
    assert_eq!(v["ok"], false, "{v}");
    assert_eq!(v["classification"], "auth", "{v}");
    assert_eq!(v["error"], "Invalid API Key", "{v}");

    // Bedrock modelSummaries listing discovers models.
    let (port, _) = spawn(vec![(
        200, "application/json",
        r#"{"modelSummaries":[{"modelId":"anthropic.claude-x"}]}"#.into(),
    )]);
    std::env::set_var("UNIFIED_BEDROCK_ACCESS_KEY_ID", "AKIDW20TEST");
    std::env::set_var("UNIFIED_BEDROCK_REGION", "us-east-1");
    std::env::set_var("W20_BEDROCK_SECRET", "bedrock-test-secret");
    let mut row = provider("br", "bedrock", port, 1);
    row.api_key_env = Some("W20_BEDROCK_SECRET".into());
    let gw = gateway(vec![row]).with_admin_token(Some("test-admin".into()));
    let resp = gw.handle_http(
        "POST", "/admin/api/providers/br/discover", &admin, &json!({}));
    let v: Value = serde_json::from_slice(resp.body_bytes()).unwrap();
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["models"], json!(["anthropic.claude-x"]), "{v}");
}
