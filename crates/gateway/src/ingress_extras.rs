//! Wave 17 traceability gap fills (native, no new dependencies):
//! Gemini `generateContent` ingress translation, Prometheus text
//! metrics from the redacted routing snapshot, and the provider
//! preset catalog mirroring the original NexaRoute preset list.
//! Everything here is a pure translation over values the gateway
//! already owns; routing/failover/auth/accounting stay on the one
//! existing request path. No secret material is ever rendered:
//! presets carry public base URLs only, metrics carry provider ids,
//! kinds and counters only.

use serde_json::{json, Map, Value};

use crate::errors::GatewayError;

// ---------------------------------------------------------------------
// Provider presets (original: internal/providers/presets.go, 32 rows)
// ---------------------------------------------------------------------

/// One preset row. `kind` is the unified gateway provider kind to put
/// in config; `status` is honest: `supported` (native adapter),
/// `partial` (reachable via a compatible kind, some original
/// semantics missing), `unsupported` (no native adapter yet).
pub fn provider_presets() -> Value {
    // (id, name, category, kind, base_url, auth_mode, local, status)
    const ROWS: &[(&str, &str, &str, &str, &str, &str, bool, &str)] = &[
        ("custom", "Custom Provider", "Custom", "openai", "", "bearer", false, "supported"),
        ("anthropic", "Anthropic", "Direct", "anthropic", "https://api.anthropic.com", "x-api-key", false, "supported"),
        ("openai", "OpenAI", "Direct", "openai", "https://api.openai.com/v1", "bearer", false, "supported"),
        ("openai-responses", "OpenAI Responses", "Direct", "openai-responses", "https://api.openai.com/v1", "bearer", false, "supported"),
        ("amazon-bedrock", "Amazon Bedrock", "Direct", "bedrock", "https://bedrock-runtime.us-east-1.amazonaws.com", "sigv4", false, "supported"),
        ("azure-openai", "Azure OpenAI", "Cloud", "azure-openai", "https://YOUR-RESOURCE.openai.azure.com", "api-key", false, "supported"),
        ("google-vertex", "Google Vertex AI", "Cloud", "vertex", "https://us-central1-aiplatform.googleapis.com/v1/projects/YOUR-PROJECT/locations/us-central1", "oauth2", false, "supported"),
        ("google-gemini", "Google Gemini", "Direct", "gemini", "https://generativelanguage.googleapis.com", "x-goog-api-key", false, "supported"),
        ("openrouter", "OpenRouter", "Gateway", "openai", "https://openrouter.ai/api/v1", "bearer", false, "supported"),
        ("deepseek", "DeepSeek", "Direct", "openai", "https://api.deepseek.com/v1", "bearer", false, "supported"),
        ("groq", "Groq", "Fast inference", "openai", "https://api.groq.com/openai/v1", "bearer", false, "supported"),
        ("together", "Together AI", "Inference", "openai", "https://api.together.xyz/v1", "bearer", false, "supported"),
        ("mistral", "Mistral AI", "Direct", "openai", "https://api.mistral.ai/v1", "bearer", false, "supported"),
        ("xai", "xAI", "Direct", "openai", "https://api.x.ai/v1", "bearer", false, "supported"),
        ("fireworks", "Fireworks AI", "Inference", "openai", "https://api.fireworks.ai/inference/v1", "bearer", false, "supported"),
        ("cerebras", "Cerebras", "Fast inference", "openai", "https://api.cerebras.ai/v1", "bearer", false, "supported"),
        ("nvidia-nim", "NVIDIA NIM", "Inference", "openai", "https://integrate.api.nvidia.com/v1", "bearer", false, "supported"),
        ("sambanova", "SambaNova Cloud", "Fast inference", "openai", "https://api.sambanova.ai/v1", "bearer", false, "supported"),
        ("siliconflow", "SiliconFlow", "Inference", "openai", "https://api.siliconflow.com/v1", "bearer", false, "supported"),
        ("siliconflow-cn", "SiliconFlow China", "Inference", "openai", "https://api.siliconflow.cn/v1", "bearer", false, "supported"),
        ("moonshot", "Moonshot AI", "Direct", "openai", "https://api.moonshot.ai/v1", "bearer", false, "supported"),
        ("minimax", "MiniMax", "Direct", "openai", "https://api.minimax.io/v1", "bearer", false, "supported"),
        ("qwen-intl", "Qwen / Model Studio International", "Direct", "openai", "https://dashscope-intl.aliyuncs.com/compatible-mode/v1", "bearer", false, "supported"),
        ("qwen-us", "Qwen / Model Studio US", "Direct", "openai", "https://dashscope-us.aliyuncs.com/compatible-mode/v1", "bearer", false, "supported"),
        ("perplexity", "Perplexity", "Search", "openai", "https://api.perplexity.ai/chat/completions", "bearer", false, "supported"),
        ("huggingface", "Hugging Face Inference Providers", "Gateway", "openai", "https://router.huggingface.co/v1", "bearer", false, "supported"),
        ("github-models", "GitHub Models", "Gateway", "openai", "https://models.github.ai/inference/chat/completions", "bearer", false, "partial"),
        ("chat2api", "Chat2API", "Local bridge", "openai", "http://127.0.0.1:5000/v1", "bearer", true, "supported"),
        ("ollama", "Ollama", "Local", "ollama", "http://127.0.0.1:11434", "none", true, "supported"),
        ("lmstudio", "LM Studio", "Local", "openai", "http://127.0.0.1:1234/v1", "none", true, "supported"),
        ("vllm", "vLLM", "Local", "openai", "http://127.0.0.1:8000/v1", "none", true, "supported"),
        ("opencode-console", "OpenCode Console", "Gateway", "opencode-console", "https://opencode.ai/inference", "bearer", false, "supported"),
        ("opencode-go", "OpenCode Go", "Gateway", "opencode-go", "https://opencode.ai/inference/go", "bearer", false, "supported"),
        // Wave 20 expansion presets (original 33 above + 17).
        ("deepinfra", "DeepInfra", "Gateway", "openai", "https://api.deepinfra.com/v1/openai", "bearer", false, "supported"),
        ("novita", "Novita AI", "Gateway", "openai", "https://api.novita.ai/v3/openai", "bearer", false, "supported"),
        ("hyperbolic", "Hyperbolic", "Gateway", "openai", "https://api.hyperbolic.xyz/v1", "bearer", false, "supported"),
        ("nebius", "Nebius AI Studio", "Cloud", "openai", "https://api.studio.nebius.com/v1", "bearer", false, "supported"),
        ("lambda", "Lambda Inference", "Cloud", "openai", "https://api.lambdalabs.com/v1", "bearer", false, "supported"),
        ("baseten", "Baseten", "Cloud", "openai", "https://inference.baseten.co/v1", "bearer", false, "supported"),
        ("cohere", "Cohere", "Direct", "openai", "https://api.cohere.com/compatibility/v1", "bearer", false, "supported"),
        ("friendli", "FriendliAI", "Gateway", "openai", "https://api.friendli.ai/serverless/v1", "bearer", false, "supported"),
        ("featherless", "Featherless AI", "Gateway", "openai", "https://api.featherless.ai/v1", "bearer", false, "supported"),
        ("cloudflare-workers-ai", "Cloudflare Workers AI", "Cloud", "openai", "https://api.cloudflare.com/client/v4/accounts/YOUR-ACCOUNT/ai/v1", "bearer", false, "partial"),
        ("databricks", "Databricks Model Serving", "Cloud", "openai", "https://YOUR-WORKSPACE.cloud.databricks.com/serving-endpoints/chat/completions", "bearer", false, "partial"),
        ("ai21", "AI21 Labs", "Direct", "openai", "https://api.ai21.com/studio/v1", "bearer", false, "partial"),
        ("voyage-ai", "Voyage AI", "Direct", "openai", "https://api.voyageai.com/v1", "bearer", false, "partial"),
        ("jina", "Jina AI", "Direct", "openai", "https://api.jina.ai/v1", "bearer", false, "partial"),
        ("replicate", "Replicate", "Gateway", "openai", "https://api.replicate.com/v1", "bearer", false, "partial"),
        ("scaleway", "Scaleway Generative APIs", "Cloud", "openai", "https://api.scaleway.ai/v1", "bearer", false, "partial"),
        ("ovhcloud", "OVHcloud AI Endpoints", "Cloud", "openai", "https://oai.endpoints.kepler.ai.cloud.ovh.net/v1", "bearer", false, "partial"),
    ];
    let data: Vec<Value> = ROWS
        .iter()
        .map(|(id, name, cat, kind, base, auth, local, status)| {
            // Wave 20 dropped-by-design: Voyage/Jina have no chat
            // surface; claiming them as chat providers was
            // meaningless/harmful (every chat call would fail).
            // The preset is retained only as an embeddings base —
            // the compatible stronger equivalent — and says so.
            let surface = match *id {
                "voyage-ai" | "jina" => "embeddings",
                _ => "chat",
            };
            json!({
                "id": id, "name": name, "category": cat, "kind": kind,
                "base_url": base, "auth_mode": auth, "local": local,
                "status": status, "surface": surface,
            })
        })
        .collect();
    json!({ "data": data })
}

// ---------------------------------------------------------------------
// Prometheus metrics (original: GET /metrics)
// ---------------------------------------------------------------------

fn label_escape(raw: &str) -> String {
    raw.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n")
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap_or(0.0)
}

/// Render the redacted routing snapshot as Prometheus text exposition.
/// Only ids/kinds/states/counters — the snapshot holds no secrets.
pub fn prometheus_metrics(snapshot: &Value) -> String {
    let mut out = String::from(
        "# HELP unified_gateway_up Gateway process is serving.\n\
         # TYPE unified_gateway_up gauge\nunified_gateway_up 1\n",
    );
    let providers = snapshot["providers"].as_array().cloned().unwrap_or_default();
    out.push_str("# HELP unified_gateway_providers Configured providers.\n# TYPE unified_gateway_providers gauge\n");
    out.push_str(&format!("unified_gateway_providers {}\n", providers.len()));
    for (metric, help, pick) in [
        ("unified_gateway_provider_requests_total", "Served requests per provider.", "requests"),
        ("unified_gateway_provider_errors_total", "Failed requests per provider.", "errors"),
        ("unified_gateway_provider_rejected_total", "Rejected requests per provider.", "rejected"),
        ("unified_gateway_provider_prompt_tokens_total", "Prompt tokens per provider.", "prompt_tokens"),
        ("unified_gateway_provider_completion_tokens_total", "Completion tokens per provider.", "completion_tokens"),
    ] {
        out.push_str(&format!("# HELP {metric} {help}\n# TYPE {metric} counter\n"));
        for p in &providers {
            let labels = format!(
                "provider=\"{}\",kind=\"{}\"",
                label_escape(p["provider"].as_str().unwrap_or("")),
                label_escape(p["kind"].as_str().unwrap_or(""))
            );
            out.push_str(&format!("{metric}{{{labels}}} {}\n", num(&p["usage"][pick])));
        }
    }
    out.push_str("# HELP unified_gateway_provider_health_score Provider health score 0..1.\n# TYPE unified_gateway_provider_health_score gauge\n");
    out.push_str("# HELP unified_gateway_circuit_breaker_open Circuit breaker is open (1) or not (0).\n# TYPE unified_gateway_circuit_breaker_open gauge\n");
    out.push_str("# HELP unified_gateway_circuit_breaker_opens_total Circuit breaker openings per provider.\n# TYPE unified_gateway_circuit_breaker_opens_total counter\n");
    for p in &providers {
        let labels = format!(
            "provider=\"{}\",kind=\"{}\"",
            label_escape(p["provider"].as_str().unwrap_or("")),
            label_escape(p["kind"].as_str().unwrap_or(""))
        );
        if !p["health"].is_null() {
            out.push_str(&format!(
                "unified_gateway_provider_health_score{{{labels}}} {}\n",
                num(&p["health"]["health_score"])
            ));
        }
        if !p["breaker"].is_null() {
            let open = if p["breaker"]["state"].as_str() == Some("open") { 1 } else { 0 };
            out.push_str(&format!("unified_gateway_circuit_breaker_open{{{labels}}} {open}\n"));
            out.push_str(&format!(
                "unified_gateway_circuit_breaker_opens_total{{{labels}}} {}\n",
                num(&p["breaker"]["opens"])
            ));
        }
    }
    out
}

// ---------------------------------------------------------------------
// Gemini generateContent ingress (original: /v1beta/models/{m}:...)
// ---------------------------------------------------------------------

fn parts_text(parts: &[Value]) -> String {
    parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("")
}

/// Translate a Gemini `generateContent` request body into an OpenAI
/// chat body for `model`, so the existing ingress path serves it.
/// Unsupported part kinds fail closed instead of being dropped.
pub fn gemini_to_chat(model: &str, body: &Value) -> Result<Value, GatewayError> {
    let contents = body["contents"].as_array().ok_or_else(|| {
        GatewayError::invalid("contents", "Gemini request needs a contents array")
    })?;
    if contents.is_empty() {
        return Err(GatewayError::invalid("contents", "contents must not be empty"));
    }
    let mut messages: Vec<Value> = Vec::new();
    if let Some(sys) = body.get("systemInstruction") {
        let text = sys["parts"].as_array().map(|p| parts_text(p)).unwrap_or_default();
        if !text.is_empty() {
            messages.push(json!({"role": "system", "content": text}));
        }
    }
    let mut call_seq = 0usize;
    for turn in contents {
        let role = turn["role"].as_str().unwrap_or("user");
        let parts = turn["parts"].as_array().cloned().unwrap_or_default();
        let mut text = String::new();
        let mut images: Vec<Value> = Vec::new();
        let mut tool_calls: Vec<Value> = Vec::new();
        let mut tool_results: Vec<Value> = Vec::new();
        for part in &parts {
            if let Some(t) = part["text"].as_str() {
                text.push_str(t);
            } else if let Some(call) = part.get("functionCall") {
                call_seq += 1;
                let name = call["name"].as_str().unwrap_or("");
                tool_calls.push(json!({
                    "id": format!("call_{call_seq}"), "type": "function",
                    "function": {"name": name,
                        "arguments": call.get("args").cloned().unwrap_or(json!({})).to_string()}
                }));
            } else if let Some(resp) = part.get("functionResponse") {
                let name = resp["name"].as_str().unwrap_or("");
                tool_results.push(json!({
                    "role": "tool", "tool_call_id": name, "name": name,
                    "content": resp.get("response").cloned().unwrap_or(json!({})).to_string()
                }));
            } else if let Some(inline) = part.get("inlineData") {
                let mime = inline["mimeType"].as_str().unwrap_or("image/png");
                let data = inline["data"].as_str().unwrap_or("");
                if mime.starts_with("image/") && !data.is_empty() {
                    images.push(json!({"type": "image_url",
                        "image_url": {"url": format!("data:{mime};base64,{data}")}}));
                } else {
                    return Err(GatewayError::invalid(
                        "contents",
                        format!("inlineData mime type {mime} is not supported on this ingress"),
                    ));
                }
            } else if let Some(file) = part.get("fileData") {
                let uri = file["fileUri"].as_str().unwrap_or("");
                let mime = file["mimeType"].as_str().unwrap_or("");
                if mime.starts_with("image/") && !uri.is_empty() {
                    images.push(json!({"type": "image_url", "image_url": {"url": uri}}));
                } else {
                    return Err(GatewayError::invalid(
                        "contents",
                        "fileData is only supported for images on this ingress",
                    ));
                }
            } else {
                return Err(GatewayError::invalid(
                    "contents",
                    "unsupported Gemini part kind on this ingress",
                ));
            }
        }
        if !tool_results.is_empty() {
            messages.extend(tool_results);
            continue;
        }
        let out_role = if role == "model" { "assistant" } else { "user" };
        let mut msg = Map::new();
        msg.insert("role".into(), json!(out_role));
        if images.is_empty() {
            msg.insert("content".into(), json!(text));
        } else {
            let mut content = vec![json!({"type": "text", "text": text})];
            content.extend(images);
            msg.insert("content".into(), Value::Array(content));
        }
        if !tool_calls.is_empty() {
            msg.insert("tool_calls".into(), Value::Array(tool_calls));
        }
        messages.push(Value::Object(msg));
    }
    let mut chat = Map::new();
    chat.insert("model".into(), json!(model));
    chat.insert("messages".into(), Value::Array(messages));
    let gen = &body["generationConfig"];
    for (from, to) in [
        ("temperature", "temperature"),
        ("topP", "top_p"),
        ("topK", "top_k"),
        ("maxOutputTokens", "max_tokens"),
        ("seed", "seed"),
        ("presencePenalty", "presence_penalty"),
        ("frequencyPenalty", "frequency_penalty"),
        ("stopSequences", "stop"),
    ] {
        if !gen[from].is_null() {
            chat.insert(to.into(), gen[from].clone());
        }
    }
    if gen["responseMimeType"].as_str() == Some("application/json") {
        chat.insert(
            "response_format".into(),
            if gen["responseSchema"].is_null() {
                json!({"type": "json_object"})
            } else {
                json!({"type": "json_schema",
                    "json_schema": {"name": "response", "schema": gen["responseSchema"]}})
            },
        );
    }
    let mut tools: Vec<Value> = Vec::new();
    if let Some(groups) = body["tools"].as_array() {
        for group in groups {
            if let Some(decls) = group["functionDeclarations"].as_array() {
                for decl in decls {
                    tools.push(json!({"type": "function", "function": {
                        "name": decl["name"],
                        "description": decl.get("description").cloned().unwrap_or(json!("")),
                        "parameters": decl.get("parameters").cloned()
                            .unwrap_or(json!({"type": "object", "properties": {}})),
                    }}));
                }
            } else {
                return Err(GatewayError::invalid(
                    "tools",
                    "only functionDeclarations tools are supported on this ingress",
                ));
            }
        }
    }
    if !tools.is_empty() {
        chat.insert("tools".into(), Value::Array(tools));
    }
    let mode = body["toolConfig"]["functionCallingConfig"]["mode"].as_str().unwrap_or("");
    match mode {
        "" | "AUTO" => {}
        "NONE" => {
            chat.insert("tool_choice".into(), json!("none"));
        }
        "ANY" => {
            let allowed = &body["toolConfig"]["functionCallingConfig"]["allowedFunctionNames"];
            if let Some(first) = allowed.as_array().and_then(|a| a.first()).and_then(Value::as_str) {
                chat.insert(
                    "tool_choice".into(),
                    json!({"type": "function", "function": {"name": first}}),
                );
            } else {
                chat.insert("tool_choice".into(), json!("required"));
            }
        }
        other => {
            return Err(GatewayError::invalid(
                "toolConfig",
                format!("functionCallingConfig mode {other} is not supported"),
            ))
        }
    }
    Ok(Value::Object(chat))
}

/// Render an OpenAI chat completion as a Gemini `generateContent`
/// response.
pub fn chat_to_gemini(chat: &Value, model: &str) -> Value {
    let choice = &chat["choices"][0];
    let message = &choice["message"];
    let mut parts: Vec<Value> = Vec::new();
    if let Some(text) = message["content"].as_str() {
        if !text.is_empty() {
            parts.push(json!({"text": text}));
        }
    }
    if let Some(refusal) = message["refusal"].as_str() {
        if !refusal.is_empty() {
            parts.push(json!({"text": refusal}));
        }
    }
    if let Some(calls) = message["tool_calls"].as_array() {
        for call in calls {
            let args: Value = call["function"]["arguments"]
                .as_str()
                .and_then(|a| serde_json::from_str(a).ok())
                .unwrap_or(json!({}));
            parts.push(json!({"functionCall": {
                "name": call["function"]["name"], "args": args}}));
        }
    }
    if parts.is_empty() {
        parts.push(json!({"text": ""}));
    }
    let finish = match choice["finish_reason"].as_str().unwrap_or("stop") {
        "length" => "MAX_TOKENS",
        "content_filter" => "SAFETY",
        _ => "STOP",
    };
    let usage = &chat["usage"];
    let prompt = usage["prompt_tokens"].as_u64().unwrap_or(0);
    let completion = usage["completion_tokens"].as_u64().unwrap_or(0);
    json!({
        "candidates": [{
            "content": {"role": "model", "parts": parts},
            "finishReason": finish,
            "index": 0,
        }],
        "usageMetadata": {
            "promptTokenCount": prompt,
            "candidatesTokenCount": completion,
            "totalTokenCount": usage["total_tokens"].as_u64().unwrap_or(prompt + completion),
        },
        "modelVersion": model,
    })
}

/// Gemini-shaped error body.
pub fn gemini_error(status: u16, message: &str) -> Value {
    let name = match status {
        400 => "INVALID_ARGUMENT",
        401 => "UNAUTHENTICATED",
        403 => "PERMISSION_DENIED",
        404 => "NOT_FOUND",
        429 => "RESOURCE_EXHAUSTED",
        503 => "UNAVAILABLE",
        _ => "INTERNAL",
    };
    json!({"error": {"code": status, "message": message, "status": name}})
}

/// Gemini models list from the gateway models value.
pub fn gemini_models(models: &Value) -> Value {
    let data: Vec<Value> = models["data"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter_map(|row| row["id"].as_str())
                .map(|id| {
                    json!({
                        "name": format!("models/{id}"),
                        "displayName": id,
                        "supportedGenerationMethods": ["generateContent", "streamGenerateContent"],
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    json!({ "models": data })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_cover_original_list_with_honest_status() {
        let presets = provider_presets();
        let rows = presets["data"].as_array().unwrap();
        assert_eq!(rows.len(), 50);
        let status = |id: &str| {
            rows.iter().find(|r| r["id"] == id).map(|r| r["status"].as_str().unwrap().to_string())
        };
        assert_eq!(status("amazon-bedrock").as_deref(), Some("supported"));
        assert_eq!(status("google-vertex").as_deref(), Some("supported"));
        assert_eq!(status("google-gemini").as_deref(), Some("supported"));
        assert_eq!(status("ollama").as_deref(), Some("supported"));
    }

    #[test]
    fn metrics_escape_labels_and_carry_no_secrets() {
        let snap = json!({"providers": [{
            "provider": "p\"1", "kind": "openai",
            "health": {"health_score": 0.5},
            "breaker": {"state": "open", "opens": 2},
            "usage": {"requests": 3, "errors": 1, "rejected": 0,
                      "prompt_tokens": 10, "completion_tokens": 4},
        }]});
        let text = prometheus_metrics(&snap);
        assert!(text.contains("unified_gateway_up 1"));
        assert!(text.contains("provider=\"p\\\"1\""));
        assert!(text.contains("unified_gateway_circuit_breaker_open{provider=\"p\\\"1\",kind=\"openai\"} 1"));
    }

    #[test]
    fn gemini_round_trip_tools_and_config() {
        let body = json!({
            "systemInstruction": {"parts": [{"text": "be terse"}]},
            "contents": [
                {"role": "user", "parts": [{"text": "weather?"}]},
                {"role": "model", "parts": [{"functionCall": {"name": "wx", "args": {"city": "Kabul"}}}]},
                {"role": "user", "parts": [{"functionResponse": {"name": "wx", "response": {"c": 20}}}]},
            ],
            "generationConfig": {"temperature": 0.2, "maxOutputTokens": 64},
            "tools": [{"functionDeclarations": [{"name": "wx", "description": "weather",
                "parameters": {"type": "object"}}]}],
            "toolConfig": {"functionCallingConfig": {"mode": "ANY", "allowedFunctionNames": ["wx"]}},
        });
        let chat = gemini_to_chat("echo-1", &body).unwrap();
        assert_eq!(chat["messages"][0]["role"], "system");
        assert_eq!(chat["messages"][2]["tool_calls"][0]["function"]["name"], "wx");
        assert_eq!(chat["messages"][3]["role"], "tool");
        assert_eq!(chat["max_tokens"], 64);
        assert_eq!(chat["tool_choice"]["function"]["name"], "wx");
        let reply = chat_to_gemini(
            &json!({"choices": [{"message": {"content": "sunny"}, "finish_reason": "stop"}],
                    "usage": {"prompt_tokens": 5, "completion_tokens": 2, "total_tokens": 7}}),
            "echo-1",
        );
        assert_eq!(reply["candidates"][0]["content"]["parts"][0]["text"], "sunny");
        assert_eq!(reply["usageMetadata"]["totalTokenCount"], 7);
    }

    #[test]
    fn gemini_unsupported_part_fails_closed() {
        let body = json!({"contents": [{"role": "user",
            "parts": [{"inlineData": {"mimeType": "audio/wav", "data": "AA=="}}]}]});
        assert!(gemini_to_chat("m", &body).is_err());
    }
}
