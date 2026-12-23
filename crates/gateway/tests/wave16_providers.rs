//! Wave 16: connectable provider/protocol surfaces, live fault
//! injection against scripted local mock upstreams.
//!
//! Covers native Ollama (`/api/chat`, NDJSON), Gemini
//! (`generateContent` / `streamGenerateContent?alt=sse`) and Azure
//! OpenAI (deployment path + `api-key`) providers — buffered and
//! streaming, tool calls exactly once, credential-pool rotation,
//! failover, hedged streaming across kinds, malformed/truncated
//! streams, safety refusals — plus base-URL tolerance root fixes,
//! Gemini embeddings, and the Responses / count_tokens /
//! model-retrieve ingress surfaces. Monitor output is asserted to
//! contain no key material.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use unified_core::{BugMonitor, Config, ProviderConfig};
use unified_gateway::embeddings::{EmbeddingModel, UpstreamKind};
use unified_gateway::routing::HedgePolicy;
use unified_gateway::Gateway;

struct Mock {
    base: String,
    hits: Arc<AtomicUsize>,
    requests: Arc<Mutex<Vec<String>>>,
}

fn mock<F>(handler: F) -> Mock
where
    F: Fn(&mut TcpStream, usize) + Send + Sync + 'static,
{
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let requests = Arc::new(Mutex::new(Vec::new()));
    let handler = Arc::new(handler);
    let hits_thread = Arc::clone(&hits);
    let requests_thread = Arc::clone(&requests);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut sock) = stream else { break };
            let handler = Arc::clone(&handler);
            let hits = Arc::clone(&hits_thread);
            let requests = Arc::clone(&requests_thread);
            std::thread::spawn(move || {
                let _ = sock.set_read_timeout(Some(Duration::from_secs(10)));
                let mut raw = Vec::new();
                let mut buf = [0u8; 8192];
                loop {
                    match sock.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            raw.extend_from_slice(&buf[..n]);
                            let text = String::from_utf8_lossy(&raw);
                            if let Some(split) = text.find("\r\n\r\n") {
                                let want: usize = text[..split]
                                    .lines()
                                    .find_map(|l| {
                                        l.to_ascii_lowercase()
                                            .strip_prefix("content-length:")
                                            .and_then(|v| v.trim().parse().ok())
                                    })
                                    .unwrap_or(0);
                                if text.len() - (split + 4) >= want {
                                    break;
                                }
                            }
                        }
                        Err(_) => break,
                    }
                }
                let hit = hits.fetch_add(1, Ordering::SeqCst);
                requests
                    .lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&raw).to_string());
                handler(&mut sock, hit);
            });
        }
    });
    Mock {
        base: format!("http://127.0.0.1:{port}"),
        hits,
        requests,
    }
}

fn reply(sock: &mut TcpStream, status: u16, content_type: &str, body: &str) {
    let resp = format!(
        "HTTP/1.1 {status} Status\r\nContent-Type: {content_type}\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = sock.write_all(resp.as_bytes());
    let _ = sock.flush();
}

fn reply_stream(sock: &mut TcpStream, content_type: &str, pieces: &[&str]) {
    let _ = sock.write_all(
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nConnection: close\r\n\r\n"
        )
        .as_bytes(),
    );
    let _ = sock.flush();
    for piece in pieces {
        // Split writes at awkward boundaries on purpose.
        for part in piece.as_bytes().chunks(7) {
            let _ = sock.write_all(part);
            let _ = sock.flush();
        }
    }
}

fn provider(id: &str, kind: &str, base: &str, priority: i32) -> ProviderConfig {
    ProviderConfig {
        id: id.into(),
        kind: kind.into(),
        base_url: base.into(),
        api_key_env: None,
        models: vec!["m1".into()],
        priority,
        enabled: true,
    }
}

fn gateway(providers: Vec<ProviderConfig>) -> Gateway {
    let mut cfg = Config::default();
    cfg.providers = providers;
    Gateway::new(cfg).with_upstream_timeout(Duration::from_secs(10))
}

fn chat_body() -> Value {
    json!({
        "model": "m1",
        "messages": [{"role": "user", "content": "hello"}]
    })
}

fn request_line(mock: &Mock, hit: usize) -> String {
    mock.requests.lock().unwrap()[hit]
        .lines()
        .next()
        .unwrap_or("")
        .to_string()
}

fn request_body(mock: &Mock, hit: usize) -> Value {
    let raw = mock.requests.lock().unwrap()[hit].clone();
    let body = raw.split("\r\n\r\n").nth(1).unwrap_or("");
    serde_json::from_str(body).unwrap_or(Value::Null)
}

/// True incremental streaming through handle_streaming; returns
/// (status, joined frames).
fn run_stream(gw: &Gateway, protocol: &str, body: &Value) -> (u16, String) {
    let frames: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let sink_frames = Arc::clone(&frames);
    let mut head_sink = |_status: u16, _ct: &str, _h: &[(String, String)]| Ok(());
    let mut frame_sink = move |frame: &str| {
        sink_frames.lock().unwrap().push(frame.to_string());
        Ok(())
    };
    let resp = gw.handle_streaming(protocol, body, None, &mut head_sink, &mut frame_sink);
    let joined = frames.lock().unwrap().concat();
    let body = if joined.is_empty() {
        resp.body.clone().unwrap_or_default()
    } else {
        joined
    };
    (resp.status, body)
}

fn monitor_gateway(gw: &mut Gateway, name: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!(
        "wave16-{name}-{}-{}.jsonl",
        std::process::id(),
        name.len()
    ));
    let _ = std::fs::remove_file(&path);
    gw.bugs = BugMonitor::with_path(path.clone());
    path
}

#[test]
fn ollama_buffered_tool_call_usage_and_base_tolerance() {
    let upstream = mock(|sock, _| {
        reply(
            sock,
            200,
            "application/json",
            &json!({
                "model": "m1",
                "message": {
                    "role": "assistant",
                    "content": "",
                    "thinking": "planning",
                    "tool_calls": [{
                        "function": {"name": "get_weather", "arguments": {"city": "Kabul"}}
                    }]
                },
                "done": true,
                "done_reason": "stop",
                "prompt_eval_count": 11,
                "eval_count": 7
            })
            .to_string(),
        );
    });
    // Operator pasted the documented base with /api already on it.
    let gw = gateway(vec![provider(
        "local",
        "ollama",
        &format!("{}/api", upstream.base),
        1,
    )]);
    let resp = gw.handle(
        "openai",
        &json!({
            "model": "m1",
            "messages": [
                {"role": "system", "content": "be brief"},
                {"role": "user", "content": "weather?"}
            ],
            "temperature": 0.2,
            "max_tokens": 64,
            "tools": [{
                "type": "function",
                "function": {
                    "name": "get_weather",
                    "description": "weather lookup",
                    "parameters": {"type": "object", "properties": {"city": {"type": "string"}}}
                }
            }]
        }),
        None,
    );
    assert_eq!(resp.status, 200, "{}", resp.body);
    assert_eq!(request_line(&upstream, 0), "POST /api/chat HTTP/1.1");
    let sent = request_body(&upstream, 0);
    assert_eq!(sent["stream"], false);
    assert_eq!(sent["options"]["temperature"], 0.2);
    assert_eq!(sent["options"]["num_predict"], 64);
    assert_eq!(sent["messages"][0]["role"], "system");
    assert_eq!(sent["tools"][0]["function"]["name"], "get_weather");
    // Keyless local server: no empty Authorization header.
    assert!(
        !upstream.requests.lock().unwrap()[0]
            .to_ascii_lowercase()
            .contains("authorization:"),
        "empty key must not send an auth header"
    );
    let body: Value = serde_json::from_str(&resp.body).unwrap();
    let call = &body["choices"][0]["message"]["tool_calls"][0];
    assert_eq!(call["function"]["name"], "get_weather");
    assert_eq!(call["function"]["arguments"], "{\"city\":\"Kabul\"}");
    assert_eq!(body["choices"][0]["finish_reason"], "tool_calls");
    assert_eq!(body["usage"]["prompt_tokens"], 11);
    assert_eq!(body["usage"]["completion_tokens"], 7);
}

#[test]
fn ollama_streaming_ndjson_to_anthropic_client_exactly_once() {
    let upstream = mock(|sock, _| {
        reply_stream(
            sock,
            "application/x-ndjson",
            &[
                "{\"model\":\"m1\",\"message\":{\"role\":\"assistant\",\"content\":\"Hel\"},\"done\":false}\n",
                "{\"model\":\"m1\",\"message\":{\"role\":\"assistant\",\"content\":\"lo\",\"tool_calls\":[{\"function\":{\"name\":\"ping\",\"arguments\":{\"n\":1}}}]},\"done\":false}\n",
                "{\"model\":\"m1\",\"message\":{\"role\":\"assistant\",\"content\":\"\"},\"done\":true,\"done_reason\":\"stop\",\"prompt_eval_count\":5,\"eval_count\":4}\n",
                // After the terminal marker: must be ignored.
                "{\"model\":\"m1\",\"message\":{\"role\":\"assistant\",\"content\":\"EXTRA\"},\"done\":true}\n",
            ],
        );
    });
    let gw = gateway(vec![provider("local", "ollama", &upstream.base, 1)]);
    let (status, body) = run_stream(
        &gw,
        "anthropic",
        &json!({
            "model": "m1",
            "max_tokens": 128,
            "stream": true,
            "messages": [{"role": "user", "content": "hi"}],
            "tools": [{"name": "ping", "input_schema": {"type": "object"}}]
        }),
    );
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("Hel") && body.contains("lo"), "{body}");
    assert!(!body.contains("EXTRA"), "{body}");
    assert_eq!(body.matches("event: message_stop").count(), 1, "{body}");
    assert_eq!(body.matches("\"ping\"").count(), 1, "{body}");
    assert_eq!(request_body(&upstream, 0)["stream"], true);
}

#[test]
fn ollama_mid_stream_malformed_and_truncated_are_terminal_errors() {
    let malformed = mock(|sock, _| {
        reply_stream(
            sock,
            "application/x-ndjson",
            &[
                "{\"message\":{\"content\":\"part\"},\"done\":false}\n",
                "this is not json\n",
                "{\"message\":{\"content\":\"never\"},\"done\":true}\n",
            ],
        );
    });
    let gw = gateway(vec![provider("local", "ollama", &malformed.base, 1)]);
    let mut body = chat_body();
    body["stream"] = json!(true);
    let (status, resp_body) = run_stream(&gw, "openai", &body);
    assert_eq!(status, 200);
    assert!(resp_body.contains("part"), "{resp_body}");
    assert!(!resp_body.contains("never"), "{resp_body}");
    assert_eq!(resp_body.matches("\"error\"").count(), 1, "{resp_body}");
    assert_eq!(resp_body.matches("[DONE]").count(), 1, "{resp_body}");
    assert!(
        !resp_body.contains("\"finish_reason\":\"stop\""),
        "no fabricated clean finish: {resp_body}"
    );

    let truncated = mock(|sock, _| {
        reply_stream(
            sock,
            "application/x-ndjson",
            &["{\"message\":{\"content\":\"part\"},\"done\":false}\n"],
        );
    });
    let gw = gateway(vec![provider("local", "ollama", &truncated.base, 1)]);
    let (_status, resp_body) = run_stream(&gw, "openai", &body);
    assert!(resp_body.contains("\"error\""), "{resp_body}");
    assert_eq!(resp_body.matches("[DONE]").count(), 1, "{resp_body}");
}

#[test]
fn ollama_forced_tool_choice_fails_closed_and_fails_over() {
    let ollama = mock(|sock, _| {
        reply(sock, 200, "application/json", "{\"message\":{\"content\":\"wrong\"},\"done\":true}");
    });
    let openai = mock(|sock, _| {
        reply(
            sock,
            200,
            "application/json",
            &json!({
                "choices": [{
                    "message": {
                        "role": "assistant", "content": "",
                        "tool_calls": [{
                            "id": "call_1", "type": "function",
                            "function": {"name": "ping", "arguments": "{}"}
                        }]
                    },
                    "finish_reason": "tool_calls"
                }],
                "usage": {"prompt_tokens": 3, "completion_tokens": 2}
            })
            .to_string(),
        );
    });
    let gw = gateway(vec![
        provider("local", "ollama", &ollama.base, 1),
        provider("remote", "openai", &openai.base, 2),
    ]);
    let resp = gw.handle(
        "openai",
        &json!({
            "model": "m1",
            "messages": [{"role": "user", "content": "ping it"}],
            "tool_choice": "required",
            "tools": [{"type": "function", "function": {"name": "ping", "parameters": {"type": "object"}}}]
        }),
        None,
    );
    assert_eq!(resp.status, 200, "{}", resp.body);
    assert_eq!(ollama.hits.load(Ordering::SeqCst), 0, "forced choice must not reach Ollama");
    assert_eq!(openai.hits.load(Ordering::SeqCst), 1);
}

#[test]
fn gemini_buffered_function_call_schema_and_key_header() {
    std::env::set_var("WAVE16_GEMINI_KEY", "gemini-secret-value-16");
    let upstream = mock(|sock, _| {
        reply(
            sock,
            200,
            "application/json",
            &json!({
                "candidates": [{
                    "content": {"role": "model", "parts": [
                        {"text": "thinking", "thought": true},
                        {"functionCall": {"name": "get_weather", "args": {"city": "Herat"}}}
                    ]},
                    "finishReason": "STOP"
                }],
                "usageMetadata": {
                    "promptTokenCount": 20,
                    "candidatesTokenCount": 6,
                    "thoughtsTokenCount": 4,
                    "cachedContentTokenCount": 5
                },
                "modelVersion": "m1"
            })
            .to_string(),
        );
    });
    let mut p = provider(
        "google",
        "gemini",
        &format!("{}/v1beta", upstream.base),
        1,
    );
    p.api_key_env = Some("WAVE16_GEMINI_KEY".into());
    let gw = gateway(vec![p]);
    let resp = gw.handle(
        "openai",
        &json!({
            "model": "m1",
            "messages": [
                {"role": "system", "content": "be brief"},
                {"role": "user", "content": "weather?"}
            ],
            "tool_choice": {"type": "function", "function": {"name": "get_weather"}},
            "tools": [{
                "type": "function",
                "function": {
                    "name": "get_weather",
                    "parameters": {
                        "type": "object",
                        "additionalProperties": false,
                        "properties": {"city": {"type": ["string", "null"]}}
                    }
                }
            }]
        }),
        None,
    );
    assert_eq!(resp.status, 200, "{}", resp.body);
    assert_eq!(
        request_line(&upstream, 0),
        "POST /v1beta/models/m1:generateContent HTTP/1.1"
    );
    let raw = upstream.requests.lock().unwrap()[0].clone();
    assert!(raw.contains("x-goog-api-key: gemini-secret-value-16"), "{raw}");
    assert!(
        !request_line(&upstream, 0).contains("gemini-secret-value-16"),
        "key must never ride in the URL"
    );
    let sent = request_body(&upstream, 0);
    assert_eq!(sent["systemInstruction"]["parts"][0]["text"], "be brief");
    assert_eq!(sent["contents"][0]["role"], "user");
    let decl = &sent["tools"][0]["functionDeclarations"][0];
    assert!(decl["parameters"].get("additionalProperties").is_none());
    assert_eq!(decl["parameters"]["properties"]["city"]["type"], "string");
    assert_eq!(decl["parameters"]["properties"]["city"]["nullable"], true);
    assert_eq!(
        sent["toolConfig"]["functionCallingConfig"]["mode"],
        "ANY"
    );
    let body: Value = serde_json::from_str(&resp.body).unwrap();
    assert_eq!(
        body["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"],
        "{\"city\":\"Herat\"}"
    );
    assert_eq!(body["usage"]["prompt_tokens"], 20);
    assert_eq!(body["usage"]["completion_tokens"], 10);
}

#[test]
fn gemini_streaming_exactly_once_and_trailing_content_ignored() {
    std::env::set_var("WAVE16_GEMINI_KEY2", "gemini-secret-value-17");
    let upstream = mock(|sock, _| {
        reply_stream(
            sock,
            "text/event-stream",
            &[
                "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Hel\"}]}}]}\n\n",
                "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"lo\"},{\"functionCall\":{\"name\":\"ping\",\"args\":{\"n\":2}}}]},\"finishReason\":\"STOP\"}],\"usageMetadata\":{\"promptTokenCount\":9,\"candidatesTokenCount\":3}}\n\n",
                // After finish: content ignored, usage still counts.
                "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"EXTRA\"}]}}],\"usageMetadata\":{\"promptTokenCount\":9,\"candidatesTokenCount\":3}}\n\n",
            ],
        );
    });
    let mut p = provider("google", "gemini", &upstream.base, 1);
    p.api_key_env = Some("WAVE16_GEMINI_KEY2".into());
    let gw = gateway(vec![p]);
    let mut body = chat_body();
    body["stream"] = json!(true);
    body["tools"] = json!([{"type": "function", "function": {"name": "ping", "parameters": {"type": "object"}}}]);
    let (status, resp_body) = run_stream(&gw, "openai", &body);
    assert_eq!(status, 200, "{resp_body}");
    assert!(
        request_line(&upstream, 0).contains(":streamGenerateContent?alt=sse"),
        "{}",
        request_line(&upstream, 0)
    );
    assert!(resp_body.contains("Hel") && resp_body.contains("lo"), "{resp_body}");
    assert!(!resp_body.contains("EXTRA"), "{resp_body}");
    assert_eq!(resp_body.matches("[DONE]").count(), 1, "{resp_body}");
    assert_eq!(resp_body.matches("\"ping\"").count(), 1, "{resp_body}");
    assert_eq!(
        resp_body.matches("\"finish_reason\":\"tool_calls\"").count(),
        1,
        "{resp_body}"
    );
}

#[test]
fn gemini_safety_block_is_a_refusal() {
    let upstream = mock(|sock, _| {
        reply(
            sock,
            200,
            "application/json",
            &json!({
                "promptFeedback": {"blockReason": "SAFETY"},
                "usageMetadata": {"promptTokenCount": 4, "candidatesTokenCount": 0}
            })
            .to_string(),
        );
    });
    let gw = gateway(vec![provider("google", "google", &upstream.base, 1)]);
    let resp = gw.handle("openai", &chat_body(), None);
    assert_eq!(resp.status, 200, "{}", resp.body);
    let body: Value = serde_json::from_str(&resp.body).unwrap();
    assert_eq!(body["choices"][0]["finish_reason"], "content_filter");
    assert!(
        body["choices"][0]["message"]["refusal"]
            .as_str()
            .unwrap_or("")
            .contains("SAFETY"),
        "{}",
        resp.body
    );
}

#[test]
fn gemini_429_fails_over_and_monitor_has_no_secret() {
    std::env::set_var("WAVE16_GEMINI_KEY3", "gemini-secret-value-18");
    let gemini = mock(|sock, _| {
        reply(
            sock,
            429,
            "application/json",
            &json!({"error": {
                "code": 429,
                "message": "quota exhausted",
                "status": "RESOURCE_EXHAUSTED"
            }})
            .to_string(),
        );
    });
    let ollama = mock(|sock, _| {
        reply(
            sock,
            200,
            "application/json",
            "{\"message\":{\"content\":\"served locally\"},\"done\":true,\"prompt_eval_count\":2,\"eval_count\":2}",
        );
    });
    let mut p = provider("google", "gemini", &gemini.base, 1);
    p.api_key_env = Some("WAVE16_GEMINI_KEY3".into());
    let mut gw = gateway(vec![p, provider("local", "ollama", &ollama.base, 2)]);
    let monitor = monitor_gateway(&mut gw, "failover");
    let resp = gw.handle("openai", &chat_body(), None);
    assert_eq!(resp.status, 200, "{}", resp.body);
    assert!(resp.body.contains("served locally"), "{}", resp.body);
    let _ = gw.bugs.flush();
    let raw = std::fs::read_to_string(&monitor).unwrap_or_default();
    assert!(
        !raw.contains("gemini-secret-value-18"),
        "monitor must never contain key material"
    );
    let _ = std::fs::remove_file(&monitor);
}

#[test]
fn gemini_credential_pool_rotates_on_401() {
    std::env::set_var("WAVE16_POOL_KEY", "pool-key-bad-16");
    std::env::set_var("WAVE16_POOL_KEY_2", "pool-key-good-16");
    let upstream = mock(|sock, hit| {
        if hit == 0 {
            reply(
                sock,
                401,
                "application/json",
                &json!({"error": {"code": 401, "message": "bad key", "status": "UNAUTHENTICATED"}})
                    .to_string(),
            );
        } else {
            reply(
                sock,
                200,
                "application/json",
                &json!({
                    "candidates": [{
                        "content": {"parts": [{"text": "rotated"}]},
                        "finishReason": "STOP"
                    }],
                    "usageMetadata": {"promptTokenCount": 2, "candidatesTokenCount": 1}
                })
                .to_string(),
            );
        }
    });
    let mut p = provider("google", "gemini", &upstream.base, 1);
    p.api_key_env = Some("WAVE16_POOL_KEY".into());
    let mut gw = gateway(vec![p]);
    let monitor = monitor_gateway(&mut gw, "pool");
    let resp = gw.handle("openai", &chat_body(), None);
    assert_eq!(resp.status, 200, "{}", resp.body);
    assert!(resp.body.contains("rotated"), "{}", resp.body);
    assert_eq!(upstream.hits.load(Ordering::SeqCst), 2);
    let requests = upstream.requests.lock().unwrap();
    assert!(requests[0].contains("pool-key-bad-16"));
    assert!(requests[1].contains("pool-key-good-16"));
    drop(requests);
    let _ = gw.bugs.flush();
    let raw = std::fs::read_to_string(&monitor).unwrap_or_default();
    assert!(!raw.contains("pool-key-bad-16") && !raw.contains("pool-key-good-16"));
    let _ = std::fs::remove_file(&monitor);
}

#[test]
fn azure_deployment_path_api_key_and_version() {
    std::env::set_var("WAVE16_AZURE_KEY", "azure-secret-value-16");
    let upstream = mock(|sock, _| {
        reply(
            sock,
            200,
            "application/json",
            &json!({
                "choices": [{
                    "message": {"role": "assistant", "content": "azure ok"},
                    "finish_reason": "stop"
                }],
                "usage": {"prompt_tokens": 3, "completion_tokens": 2}
            })
            .to_string(),
        );
    });
    let mut p = provider("azure", "azure-openai", &upstream.base, 1);
    p.api_key_env = Some("WAVE16_AZURE_KEY".into());
    let gw = gateway(vec![p]);
    let resp = gw.handle("openai", &chat_body(), None);
    assert_eq!(resp.status, 200, "{}", resp.body);
    assert_eq!(
        request_line(&upstream, 0),
        "POST /openai/deployments/m1/chat/completions?api-version=2024-10-21 HTTP/1.1"
    );
    let raw = upstream.requests.lock().unwrap()[0].clone();
    assert!(raw.contains("api-key: azure-secret-value-16"), "{raw}");
    assert!(!raw.to_ascii_lowercase().contains("authorization:"), "{raw}");
}

#[test]
fn openai_and_anthropic_base_urls_are_not_doubled() {
    let openai = mock(|sock, _| {
        reply(
            sock,
            200,
            "application/json",
            &json!({
                "choices": [{"message": {"role": "assistant", "content": "ok"}, "finish_reason": "stop"}],
                "usage": {"prompt_tokens": 1, "completion_tokens": 1}
            })
            .to_string(),
        );
    });
    let gw = gateway(vec![provider(
        "remote",
        "openai",
        &format!("{}/v1", openai.base),
        1,
    )]);
    let resp = gw.handle("openai", &chat_body(), None);
    assert_eq!(resp.status, 200, "{}", resp.body);
    assert_eq!(
        request_line(&openai, 0),
        "POST /v1/chat/completions HTTP/1.1"
    );
    assert!(
        !openai.requests.lock().unwrap()[0]
            .to_ascii_lowercase()
            .contains("authorization:"),
        "keyless OpenAI-compatible server must get no empty Bearer"
    );

    let anthropic = mock(|sock, _| {
        reply(
            sock,
            200,
            "application/json",
            &json!({
                "id": "msg_1", "type": "message", "role": "assistant", "model": "m1",
                "content": [{"type": "text", "text": "ok"}],
                "stop_reason": "end_turn",
                "usage": {"input_tokens": 2, "output_tokens": 1}
            })
            .to_string(),
        );
    });
    let gw = gateway(vec![provider(
        "claude",
        "anthropic",
        &format!("{}/v1/messages", anthropic.base),
        1,
    )]);
    let resp = gw.handle("openai", &chat_body(), None);
    assert_eq!(resp.status, 200, "{}", resp.body);
    assert_eq!(request_line(&anthropic, 0), "POST /v1/messages HTTP/1.1");
    assert!(
        !anthropic.requests.lock().unwrap()[0]
            .to_ascii_lowercase()
            .contains("x-api-key:"),
        "empty Anthropic key must be omitted"
    );
}

#[test]
fn hedged_streaming_ollama_slow_gemini_fast_one_stream() {
    let ollama = mock(|sock, _| {
        std::thread::sleep(Duration::from_millis(900));
        reply_stream(
            sock,
            "application/x-ndjson",
            &["{\"message\":{\"content\":\"slow\"},\"done\":true,\"prompt_eval_count\":1,\"eval_count\":1}\n"],
        );
    });
    let gemini = mock(|sock, _| {
        reply_stream(
            sock,
            "text/event-stream",
            &["data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"fast\"}]},\"finishReason\":\"STOP\"}],\"usageMetadata\":{\"promptTokenCount\":2,\"candidatesTokenCount\":1}}\n\n"],
        );
    });
    let mut cfg = Config::default();
    cfg.providers = vec![
        provider("local", "ollama", &ollama.base, 1),
        provider("google", "gemini", &gemini.base, 2),
    ];
    let gw = Gateway::new(cfg)
        .with_hedge_policy(HedgePolicy::enabled(50, 2))
        .with_upstream_timeout(Duration::from_secs(10));
    let mut body = chat_body();
    body["stream"] = json!(true);
    let (status, resp_body) = run_stream(&gw, "openai", &body);
    assert_eq!(status, 200, "{resp_body}");
    assert!(resp_body.contains("fast"), "{resp_body}");
    assert!(!resp_body.contains("slow"), "{resp_body}");
    assert_eq!(resp_body.matches("[DONE]").count(), 1, "{resp_body}");
}

#[test]
fn gemini_embeddings_batch_and_azure_embeddings_deployment() {
    std::env::set_var("WAVE16_EMBED_KEY", "embed-secret-value-16");
    let gemini = mock(|sock, _| {
        reply(
            sock,
            200,
            "application/json",
            &json!({"embeddings": [{"values": [0.1, 0.2]}, {"values": [0.3, 0.4]}]})
                .to_string(),
        );
    });
    let mut p = provider("google", "gemini", &gemini.base, 1);
    p.api_key_env = Some("WAVE16_EMBED_KEY".into());
    p.models = vec!["embed-1".into()];
    let gw = gateway(vec![p]);
    gw.register_embedding_model(EmbeddingModel::new(
        "google",
        "embed-1",
        UpstreamKind::Gemini,
    ));
    let resp = gw.handle_http(
        "POST",
        "/v1/embeddings",
        &[],
        &json!({"model": "embed-1", "input": ["a", "b"]}),
    );
    assert_eq!(resp.status, 200, "{}", resp.body);
    assert_eq!(
        request_line(&gemini, 0),
        "POST /v1beta/models/embed-1:batchEmbedContents HTTP/1.1"
    );
    let sent = request_body(&gemini, 0);
    assert_eq!(sent["requests"][0]["model"], "models/embed-1");
    assert_eq!(sent["requests"][1]["content"]["parts"][0]["text"], "b");
    let body: Value = serde_json::from_str(&resp.body).unwrap();
    assert!((body["data"][0]["embedding"][0].as_f64().unwrap() - 0.1).abs() < 1e-6);
    assert_eq!(body["data"][1]["index"], 1);

    let azure = mock(|sock, _| {
        reply(
            sock,
            200,
            "application/json",
            &json!({
                "data": [{"index": 0, "embedding": [1.0, 0.0]}],
                "usage": {"prompt_tokens": 2, "total_tokens": 2}
            })
            .to_string(),
        );
    });
    let mut p = provider("azure", "azure", &azure.base, 1);
    p.api_key_env = Some("WAVE16_EMBED_KEY".into());
    p.models = vec!["embed-1".into()];
    let gw = gateway(vec![p]);
    gw.register_embedding_model(EmbeddingModel::openai("azure", "embed-1"));
    let resp = gw.handle_http(
        "POST",
        "/v1/embeddings",
        &[],
        &json!({"model": "embed-1", "input": "a"}),
    );
    assert_eq!(resp.status, 200, "{}", resp.body);
    assert_eq!(
        request_line(&azure, 0),
        "POST /openai/deployments/embed-1/embeddings?api-version=2024-10-21 HTTP/1.1"
    );
    assert!(azure.requests.lock().unwrap()[0].contains("api-key: embed-secret-value-16"));
}

#[test]
fn responses_ingress_tool_roundtrip_stream_and_fail_closed() {
    let upstream = mock(|sock, hit| {
        if hit == 0 {
            reply(
                sock,
                200,
                "application/json",
                &json!({
                    "choices": [{
                        "message": {
                            "role": "assistant", "content": "",
                            "tool_calls": [{
                                "id": "call_9", "type": "function",
                                "function": {"name": "ping", "arguments": "{\"n\":1}"}
                            }]
                        },
                        "finish_reason": "tool_calls"
                    }],
                    "usage": {"prompt_tokens": 8, "completion_tokens": 3}
                })
                .to_string(),
            );
        } else {
            reply(
                sock,
                200,
                "application/json",
                &json!({
                    "choices": [{
                        "message": {"role": "assistant", "content": "pong"},
                        "finish_reason": "stop"
                    }],
                    "usage": {"prompt_tokens": 10, "completion_tokens": 1}
                })
                .to_string(),
            );
        }
    });
    let gw = gateway(vec![provider("remote", "openai", &upstream.base, 1)]);
    let resp = gw.handle_http(
        "POST",
        "/v1/responses",
        &[],
        &json!({
            "model": "m1",
            "instructions": "be brief",
            "input": "ping it",
            "tools": [{
                "type": "function", "name": "ping",
                "parameters": {"type": "object", "properties": {"n": {"type": "integer"}}}
            }],
            "tool_choice": "required"
        }),
    );
    assert_eq!(resp.status, 200, "{}", resp.body);
    let body: Value = serde_json::from_str(&resp.body).unwrap();
    assert_eq!(body["object"], "response");
    assert_eq!(body["status"], "completed");
    let call = &body["output"][0];
    assert_eq!(call["type"], "function_call");
    assert_eq!(call["call_id"], "call_9");
    assert_eq!(call["arguments"], "{\"n\":1}");
    assert_eq!(body["usage"]["input_tokens"], 8);
    // The upstream saw the chat translation with instructions as system.
    let sent = request_body(&upstream, 0);
    assert_eq!(sent["messages"][0]["role"], "system");
    assert_eq!(sent["tools"][0]["function"]["name"], "ping");

    // Tool-result turn + streaming event sequence.
    let resp = gw.handle_http(
        "POST",
        "/responses/",
        &[],
        &json!({
            "model": "m1",
            "stream": true,
            "input": [
                {"type": "message", "role": "user", "content": "ping it"},
                {"type": "function_call", "call_id": "call_9", "name": "ping", "arguments": "{\"n\":1}"},
                {"type": "function_call_output", "call_id": "call_9", "output": "pong-result"}
            ]
        }),
    );
    assert_eq!(resp.status, 200, "{}", resp.body);
    assert_eq!(resp.content_type, "text/event-stream");
    assert_eq!(resp.body.matches("event: response.completed").count(), 1, "{}", resp.body);
    assert!(resp.body.contains("response.output_text.delta"), "{}", resp.body);
    assert!(resp.body.contains("pong"), "{}", resp.body);
    let sent = request_body(&upstream, 1);
    assert_eq!(sent["messages"][2]["role"], "tool");
    assert_eq!(sent["messages"][2]["content"], "pong-result");

    // Fail closed: stateful continuation and hosted tools.
    let resp = gw.handle_http(
        "POST",
        "/v1/responses",
        &[],
        &json!({"model": "m1", "input": "hi", "previous_response_id": "resp_1"}),
    );
    assert_eq!(resp.status, 400, "{}", resp.body);
    let resp = gw.handle_http(
        "POST",
        "/v1/responses",
        &[],
        &json!({
            "model": "m1", "input": "hi",
            "tools": [{"type": "web_search"}]
        }),
    );
    assert_eq!(resp.status, 400, "{}", resp.body);
    assert_eq!(upstream.hits.load(Ordering::SeqCst), 2);
}

#[test]
fn model_retrieve_count_tokens_and_aliases() {
    let gw = gateway(vec![provider("local", "ollama", "http://127.0.0.1:9", 1)]);
    let resp = gw.handle_http("GET", "/v1/models/m1", &[], &json!({}));
    assert_eq!(resp.status, 200, "{}", resp.body);
    let body: Value = serde_json::from_str(&resp.body).unwrap();
    assert_eq!(body["id"], "m1");
    assert_eq!(body["owned_by"], "local");

    let resp = gw.handle_http("GET", "/models/nope", &[], &json!({}));
    assert_eq!(resp.status, 404, "{}", resp.body);

    let resp = gw.handle_http(
        "POST",
        "/v1/messages/count_tokens",
        &[],
        &json!({
            "model": "m1",
            "system": "be brief",
            "messages": [{"role": "user", "content": "hello there friend"}],
            "tools": [{"name": "ping", "input_schema": {"type": "object"}}]
        }),
    );
    assert_eq!(resp.status, 200, "{}", resp.body);
    let body: Value = serde_json::from_str(&resp.body).unwrap();
    assert!(body["input_tokens"].as_u64().unwrap_or(0) > 5, "{}", resp.body);

    let resp = gw.handle_http(
        "POST",
        "/v1/messages/count_tokens",
        &[],
        &json!({"model": "nope", "messages": [{"role": "user", "content": "hi"}]}),
    );
    assert_eq!(resp.status, 404, "{}", resp.body);
}
