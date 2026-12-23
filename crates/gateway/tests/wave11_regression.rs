//! Wave 11 adversarial regression tests (gateway parity + bug hunt).
//! Each test was written against the *correct* protocol/accounting
//! behaviour first and failed on the wave-10 code; see
//! docs/gateway-wave11.md for the bug list.

use serde_json::{json, Value};
use unified_gateway::ratelimit::{BucketConfig, Quota, RateLimiter};
use unified_gateway::stream_translate::{AnthropicToOpenAi, OpenAiToAnthropic};
use unified_gateway::streaming::Usage;
use unified_gateway::tools::NormalizedRequest;
use unified_gateway::validate::{validate_anthropic, validate_openai, Limits};

fn oa_body(extra: Value) -> Value {
    let mut b = json!({
        "model": "m1",
        "messages": [{"role": "user", "content": "hi"}],
    });
    if let (Some(dst), Some(src)) = (b.as_object_mut(), extra.as_object()) {
        for (k, v) in src {
            dst.insert(k.clone(), v.clone());
        }
    }
    b
}

// --- Usage semantics: prompt_tokens is the TOTAL prompt (cache is a
// subset) in both dialects, so quota/TPM/billing never under- or
// double-count cached tokens. ---

#[test]
fn anthropic_cache_tokens_count_toward_prompt_total() {
    let u = Usage::from_anthropic_json(&json!({
        "input_tokens": 20, "output_tokens": 9,
        "cache_read_input_tokens": 12, "cache_creation_input_tokens": 3
    }))
    .unwrap();
    assert_eq!(u.prompt_tokens, 35, "20 uncached + 12 read + 3 write");
    assert_eq!(u.total_tokens(), 44);
    let oa = u.to_openai_json();
    assert_eq!(oa["prompt_tokens"], 35);
    assert_eq!(oa["total_tokens"], 44);
    assert_eq!(oa["prompt_tokens_details"]["cached_tokens"], 12);
    // Round-trip back to Anthropic restores the uncached input count.
    let an = u.to_anthropic_json();
    assert_eq!(an["input_tokens"], 20);
    assert_eq!(an["cache_read_input_tokens"], 12);
    assert_eq!(an["cache_creation_input_tokens"], 3);
    assert_eq!(Usage::from_anthropic_json(&an).unwrap(), u);
}

#[test]
fn openai_cached_tokens_are_not_double_counted_for_anthropic() {
    let u = Usage::from_openai_json(&json!({
        "prompt_tokens": 15, "completion_tokens": 6, "total_tokens": 21,
        "prompt_tokens_details": {"cached_tokens": 5}
    }))
    .unwrap();
    assert_eq!(u.prompt_tokens, 15);
    let an = u.to_anthropic_json();
    assert_eq!(an["input_tokens"], 10, "15 total - 5 cached");
    assert_eq!(an["cache_read_input_tokens"], 5);
    assert_eq!(Usage::from_anthropic_json(&an).unwrap(), u);
}

// --- Silent field loss: validated sampling/metadata fields must
// reach the upstream render (same protocol) and map or fail closed
// (cross protocol), never vanish. ---

#[test]
fn openai_sampling_fields_survive_render() {
    let body = oa_body(json!({
        "frequency_penalty": 0.5, "presence_penalty": -0.25,
        "logit_bias": {"123": -5}, "user": "user-42",
        "metadata": {"trace": "abc"}, "service_tier": "flex"
    }));
    validate_openai(&body, &Limits::default()).unwrap();
    let (out, _) = NormalizedRequest::parse_openai(&body).unwrap().render_openai();
    assert_eq!(out["frequency_penalty"], 0.5);
    assert_eq!(out["presence_penalty"], -0.25);
    assert_eq!(out["logit_bias"], json!({"123": -5}));
    assert_eq!(out["user"], "user-42");
    assert_eq!(out["metadata"], json!({"trace": "abc"}));
    assert_eq!(out["service_tier"], "flex");
}

#[test]
fn anthropic_top_k_metadata_service_tier_survive_render() {
    let body = json!({
        "model": "m1", "max_tokens": 100, "top_k": 40,
        "metadata": {"user_id": "user-42"}, "service_tier": "standard_only",
        "messages": [{"role": "user", "content": "hi"}]
    });
    validate_anthropic(&body, &Limits::default()).unwrap();
    let req = NormalizedRequest::parse_anthropic(&body).unwrap();
    let (out, _) = req.render_anthropic().unwrap();
    assert_eq!(out["top_k"], 40);
    assert_eq!(out["metadata"], json!({"user_id": "user-42"}));
    assert_eq!(out["service_tier"], "standard_only");
    // Cross to OpenAI: user_id maps to `user`.
    let (oa, _) = req.render_openai();
    assert_eq!(oa["user"], "user-42");
}

#[test]
fn openai_user_maps_to_anthropic_metadata_user_id() {
    let body = oa_body(json!({"user": "user-42", "metadata": {"trace": "abc"}}));
    let req = NormalizedRequest::parse_openai(&body).unwrap();
    let (out, _) = req.render_anthropic().unwrap();
    assert_eq!(out["metadata"]["user_id"], "user-42");
}

#[test]
fn unsupported_sampling_fields_fail_closed_to_anthropic() {
    // Anthropic has no frequency/presence penalty or logit_bias twin;
    // silently dropping them changes sampling without telling anyone.
    for extra in [
        json!({"frequency_penalty": 1.0}),
        json!({"presence_penalty": 1.0}),
        json!({"logit_bias": {"1": 5}}),
    ] {
        let req = NormalizedRequest::parse_openai(&oa_body(extra)).unwrap();
        assert!(req.render_anthropic().is_err(), "must fail closed");
    }
    // Zero penalties are the provider default: no error.
    let req = NormalizedRequest::parse_openai(&oa_body(json!({
        "frequency_penalty": 0.0, "presence_penalty": 0.0
    })))
    .unwrap();
    assert!(req.render_anthropic().is_ok());
}

// --- Structured outputs cross-translate instead of failing/dropping.

#[test]
fn json_schema_response_format_cross_translates() {
    let schema = json!({"type": "object", "properties": {"city": {"type": "string"}},
                        "required": ["city"], "additionalProperties": false});
    let body = oa_body(json!({
        "response_format": {"type": "json_schema",
            "json_schema": {"name": "weather", "strict": true, "schema": schema}}
    }));
    let req = NormalizedRequest::parse_openai(&body).unwrap();
    let (out, _) = req.render_anthropic().unwrap();
    assert_eq!(out["output_config"]["format"]["type"], "json_schema");
    assert_eq!(out["output_config"]["format"]["schema"], schema);

    let body = json!({
        "model": "m1", "max_tokens": 100,
        "output_config": {"format": {"type": "json_schema", "schema": schema}},
        "messages": [{"role": "user", "content": "hi"}]
    });
    validate_anthropic(&body, &Limits::default()).unwrap();
    let req = NormalizedRequest::parse_anthropic(&body).unwrap();
    let (oa, _) = req.render_openai();
    assert_eq!(oa["response_format"]["type"], "json_schema");
    assert_eq!(oa["response_format"]["json_schema"]["schema"], schema);
    let (an, _) = req.render_anthropic().unwrap();
    assert_eq!(an["output_config"]["format"]["schema"], schema);
}

// --- Validate/parse consistency: shapes the translator supports
// must not be rejected by validation (and vice versa). ---

#[test]
fn allowed_tools_and_adaptive_thinking_pass_validation() {
    let body = oa_body(json!({
        "tools": [{"type": "function", "function": {"name": "f",
            "parameters": {"type": "object"}}}],
        "tool_choice": {"type": "allowed_tools", "mode": "required",
            "tools": [{"type": "function", "function": {"name": "f"}}]}
    }));
    validate_openai(&body, &Limits::default()).unwrap();
    NormalizedRequest::parse_openai(&body).unwrap();

    let body = json!({
        "model": "m1", "max_tokens": 4096,
        "thinking": {"type": "adaptive"},
        "messages": [{"role": "user", "content": "hi"}]
    });
    validate_anthropic(&body, &Limits::default()).unwrap();
    NormalizedRequest::parse_anthropic(&body).unwrap();
}

#[test]
fn dotted_mcp_tool_names_pass_validation_and_sanitize() {
    // NameMap exists precisely for MCP-style names; validation must
    // not reject them before sanitization can run.
    let body = oa_body(json!({
        "tools": [{"type": "function", "function": {
            "name": "mcp.server/get_weather",
            "parameters": {"type": "object"}}}],
        "tool_choice": {"type": "function",
            "function": {"name": "mcp.server/get_weather"}}
    }));
    validate_openai(&body, &Limits::default()).unwrap();
    let req = NormalizedRequest::parse_openai(&body).unwrap();
    let (out, map) = req.render_openai();
    let sent = out["tools"][0]["function"]["name"].as_str().unwrap();
    assert_ne!(sent, "mcp.server/get_weather");
    assert_eq!(map.reverse(sent), "mcp.server/get_weather");
    assert_eq!(out["tool_choice"]["function"]["name"], sent);
}

#[test]
fn unknown_reasoning_effort_is_rejected_not_silently_mapped() {
    let body = oa_body(json!({"reasoning_effort": "ultra"}));
    assert!(validate_openai(&body, &Limits::default()).is_err());
    assert!(NormalizedRequest::parse_openai(&body).is_err());
    for ok in ["none", "minimal", "low", "medium", "high", "xhigh"] {
        let body = oa_body(json!({"reasoning_effort": ok}));
        validate_openai(&body, &Limits::default()).unwrap();
        NormalizedRequest::parse_openai(&body).unwrap();
    }
}

// --- Streaming: fragmented / late tool name + id (the buffered
// accumulator already handles this; the incremental translator
// must not emit a block with an empty/partial name). ---

#[test]
fn streaming_fragmented_tool_name_and_late_id() {
    let chunk = |delta: Value, finish: Option<&str>| {
        format!(
            "data: {}\n\n",
            json!({"id": "c1", "model": "m1", "choices": [
                {"index": 0, "delta": delta, "finish_reason": finish}]})
        )
    };
    let mut wire = String::new();
    // Name fragments first, id arrives with the arguments.
    wire.push_str(&chunk(json!({"tool_calls": [{"index": 0,
        "function": {"name": "get_"}}]}), None));
    wire.push_str(&chunk(json!({"tool_calls": [{"index": 0,
        "function": {"name": "weather"}}]}), None));
    wire.push_str(&chunk(json!({"tool_calls": [{"index": 0, "id": "call_9",
        "function": {"arguments": "{\"city\":\"Kabul\"}"}}]}), None));
    wire.push_str(&chunk(json!({}), Some("tool_calls")));
    wire.push_str("data: [DONE]\n\n");

    let mut t = OpenAiToAnthropic::new();
    let mut events = t.feed_str(&wire);
    events.extend(t.finish());
    let payloads: Vec<Value> = events
        .iter()
        .map(|e| serde_json::from_str(&e.data).unwrap())
        .collect();
    let start = payloads
        .iter()
        .find(|v| v["content_block"]["type"] == "tool_use")
        .expect("tool_use block start");
    assert_eq!(start["content_block"]["name"], "get_weather");
    assert_eq!(start["content_block"]["id"], "call_9");
    let args: String = payloads
        .iter()
        .filter(|v| v["delta"]["type"] == "input_json_delta")
        .map(|v| v["delta"]["partial_json"].as_str().unwrap())
        .collect();
    assert_eq!(args, "{\"city\":\"Kabul\"}");
}

// --- Quota race: concurrent in-flight requests must count against
// the quota before they complete, or N parallel requests all pass a
// quota of 1. ---

#[test]
fn quota_reservation_blocks_concurrent_overshoot() {
    let rl = RateLimiter::new(BucketConfig::disabled(), BucketConfig::disabled())
        .with_quota(
            Quota { max_requests: 2, max_tokens: 100, warn_at_percent: 80 },
            3_600_000,
        );
    let r1 = rl.try_reserve_quota(Some("k"), None, 40, 0).unwrap();
    let _r2 = rl.try_reserve_quota(Some("k"), None, 40, 0).unwrap();
    // Third concurrent request: request quota (2) already reserved.
    assert!(rl.try_reserve_quota(Some("k"), None, 1, 0).is_err());
    // Releasing one reservation admits the next request.
    rl.release_quota_reservation(&r1);
    let _r3 = rl.try_reserve_quota(Some("k"), None, 40, 0).unwrap();
    // Token dimension: 40+40 reserved of 100; +40 would overshoot.
    assert!(rl.try_reserve_quota(Some("k"), None, 40, 0).is_err());
}

#[test]
fn quota_reservation_token_dimension() {
    let rl = RateLimiter::new(BucketConfig::disabled(), BucketConfig::disabled())
        .with_quota(
            Quota { max_requests: 0, max_tokens: 100, warn_at_percent: 80 },
            3_600_000,
        );
    let r1 = rl.try_reserve_quota(Some("k"), None, 60, 0).unwrap();
    // Second concurrent request still admitted (60 < 100 recorded+
    // in-flight), but now 120 is reserved: the third must wait.
    let _r2 = rl.try_reserve_quota(Some("k"), None, 60, 0).unwrap();
    let err = rl.try_reserve_quota(Some("k"), None, 1, 0).unwrap_err();
    assert_eq!(err.dimension, "tokens");
    rl.release_quota_reservation(&r1);
    assert!(rl.try_reserve_quota(Some("k"), None, 1, 0).is_ok());
}

#[test]
fn file_id_preserved_openai_and_fails_closed_anthropic() {
    let body = json!({"model": "m", "messages": [{"role": "user", "content": [
        {"type": "text", "text": "read this"},
        {"type": "file", "file": {"file_id": "file-AbC123", "filename": "report.pdf"}}
    ]}]});
    let req = NormalizedRequest::parse_openai(&body).unwrap();
    let openai = req.to_openai_body();
    assert_eq!(
        openai["messages"][0]["content"][1]["file"]["file_id"], "file-AbC123");
    // No bogus file: URL may reach an Anthropic upstream.
    assert!(req.to_anthropic_body().is_err());
}

#[test]
fn data_uri_with_parameters_and_uppercase_splits() {
    let body = json!({"model": "m", "messages": [{"role": "user", "content": [
        {"type": "image_url", "image_url": {
            "url": "DATA:image/png;charset=binary;BASE64,iVBORw0KGgo=",
            "detail": "original"}}
    ]}]});
    assert!(validate_openai(&body, &Limits::default()).is_ok());
    let req = NormalizedRequest::parse_openai(&body).unwrap();
    let anthropic = req.to_anthropic_body().unwrap();
    let source = &anthropic["messages"][0]["content"][0]["source"];
    assert_eq!(source["type"], "base64");
    assert_eq!(source["media_type"], "image/png");
    assert_eq!(source["data"], "iVBORw0KGgo=");
}

#[test]
fn server_tool_use_is_not_handed_to_client() {
    let wire = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"m\",\"model\":\"c\",\"usage\":{\"input_tokens\":3}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"server_tool_use\",\"id\":\"srv_1\",\"name\":\"web_search\",\"input\":{}}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"query\\\":\\\"kabul\\\"}\"}}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":2}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n",
    );
    let mut t = AnthropicToOpenAi::new();
    let events = t.feed(wire.as_bytes());
    let joined: String = events.iter().map(|e| e.data.clone()).collect();
    assert!(!joined.contains("web_search"), "{joined}");
    assert!(!joined.contains("tool_calls"), "{joined}");
    assert_eq!(t.dropped_server_tools(), 1);
}
