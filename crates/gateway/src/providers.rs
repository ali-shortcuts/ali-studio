//! Connectable upstream provider kinds (wave 16).
//!
//! Beyond the original OpenAI/Anthropic HTTP kinds, a provider row in
//! `unified.json` may now name:
//!
//! * `"ollama"` — Ollama native `POST /api/chat` (NDJSON streaming),
//!   the usual local-model server; no key needed, a configured key is
//!   sent as `Authorization: Bearer …` (Ollama Cloud / proxies).
//! * `"gemini"` (alias `"google"`) — Google Gemini native
//!   `POST /v1beta/models/{model}:generateContent`
//!   (`:streamGenerateContent?alt=sse` when streaming), key in the
//!   `x-goog-api-key` header, never in the URL query (URLs reach logs).
//! * `"azure"` / `"azure-openai"` — Azure OpenAI deployments:
//!   `POST {base}/openai/deployments/{model}/chat/completions`
//!   `?api-version=…` with the `api-key` header; the configured model
//!   name is the deployment name. A base already ending in
//!   `/openai/v1` uses Azure's v1 surface without `api-version`.
//! * `"openai"` / `"anthropic"` keep their wire shapes, but endpoint
//!   construction is now base-URL tolerant (below) and an empty key
//!   sends **no** auth header instead of `Bearer ` / empty `x-api-key`
//!   (keyless local OpenAI-compatible servers reject the empty form).
//!
//! Base-URL tolerance (root fix): operators routinely paste the
//! vendor-documented base, which already carries the version segment
//! (`https://api.openai.com/v1`, `http://localhost:11434/api`,
//! `https://generativelanguage.googleapis.com/v1beta`). The old code
//! appended `/v1/chat/completions` unconditionally, producing
//! `/v1/v1/chat/completions` and a dead provider. [`endpoint`] now
//! recognises a base that already ends in the version segment or the
//! full operation path and appends only what is missing.
//!
//! Translation rules mirror the Anthropic render's honesty: a request
//! feature with no twin on the target provider fails closed with a
//! structured invalid-request error (so failover may still serve it
//! from another provider) instead of being silently dropped —
//! `logit_bias`, forced tool choice on Ollama (no such control),
//! image URLs on Ollama (it needs base64; the gateway never fetches
//! client-supplied URLs), document/file references Gemini/Ollama
//! cannot carry, and so on. Caller `metadata`/`user` are observability
//! data with no twin and are dropped, as on the Anthropic render.
//!
//! Streaming: Ollama NDJSON and Gemini SSE are translated chunk by
//! chunk into OpenAI `chat.completion.chunk` SSE by
//! [`TranslatedStreamReader`], which the existing pump then carries to
//! either client dialect — so monitor lifecycle, backpressure,
//! client-disconnect cancellation, usage accounting and the
//! exactly-once terminal event are the wave-15 machinery, unchanged.
//! Tool calls are emitted exactly once with a stable index and full
//! arguments (neither provider streams argument fragments); a
//! malformed/oversized chunk, an upstream error object, or EOF before
//! the terminal marker becomes one terminal error event, never a
//! fabricated clean finish, and bytes after the terminal marker are
//! ignored.
//!
//! Secrets: keys travel only in auth headers built here; nothing in
//! this module logs, and error messages never echo the key or base URL
//! credentials (userinfo URLs are rejected by the transport).

use serde_json::{json, Value};
use std::io::{self, Read};

use crate::errors::GatewayError;
use crate::streaming::{StopReason, Usage};
use crate::tools::{
    NameMap, NormMessage, NormalizedRequest, NormalizedResponse, ToolCall, ToolChoice,
};

/// Canonical upstream provider kind, parsed from the config `kind`
/// string (case/whitespace tolerant, with the aliases operators use).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderKind {
    OpenAi,
    Anthropic,
    Ollama,
    Gemini,
    AzureOpenAi,
    Echo,
    Website,
    Unknown,
}

impl ProviderKind {
    pub fn parse(kind: &str) -> Self {
        match kind.trim().to_ascii_lowercase().as_str() {
            "openai" | "openai-compatible" | "openai_compatible" => Self::OpenAi,
            "anthropic" | "anthropic-compatible" | "anthropic_compatible" => {
                Self::Anthropic
            }
            "ollama" | "ollama-native" | "ollama_native" => Self::Ollama,
            "gemini" | "google" | "google-gemini" | "google_gemini" => Self::Gemini,
            "azure" | "azure-openai" | "azure_openai" | "azureopenai" => {
                Self::AzureOpenAi
            }
            "echo" => Self::Echo,
            "website" => Self::Website,
            _ => Self::Unknown,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
            Self::Anthropic => "anthropic",
            Self::Ollama => "ollama",
            Self::Gemini => "gemini",
            Self::AzureOpenAi => "azure-openai",
            Self::Echo => "echo",
            Self::Website => "website",
            Self::Unknown => "unknown",
        }
    }

    /// Served over HTTP by this crate (everything except the built-in
    /// echo, the website section's providers, and unknown kinds).
    pub fn is_http(&self) -> bool {
        matches!(
            self,
            Self::OpenAi | Self::Anthropic | Self::Ollama | Self::Gemini | Self::AzureOpenAi
        )
    }

    /// Credential pools / rotation apply (all HTTP kinds; a keyless
    /// Ollama simply never discovers pool credentials).
    pub fn is_pooled(&self) -> bool {
        self.is_http()
    }
}

/// Default Azure OpenAI `api-version` when neither the base URL nor
/// `UNIFIED_AZURE_API_VERSION` names one.
pub const AZURE_DEFAULT_API_VERSION: &str = "2024-10-21";

fn trim_base(base_url: &str) -> &str {
    base_url.trim().trim_end_matches('/')
}

/// Percent-encode one URL path segment (model/deployment names may
/// carry `:` tags, spaces, or worse from config; never let a name
/// break out of its segment).
pub fn encode_segment(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for b in segment.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Encode a possibly multi-segment model name (`tunedModels/x`,
/// `models/gemini-…` after prefix stripping) segment by segment.
fn encode_model_path(model: &str) -> String {
    model
        .split('/')
        .map(encode_segment)
        .collect::<Vec<_>>()
        .join("/")
}

/// The chat operation URL for `kind` given the operator's base URL.
/// See the module docs for the base-URL tolerance rules. `stream`
/// only changes the Gemini operation (`streamGenerateContent`).
/// `azure_api_version` overrides the default Azure `api-version`.
pub fn chat_endpoint(
    kind: ProviderKind,
    base_url: &str,
    model: &str,
    stream: bool,
    azure_api_version: Option<&str>,
) -> Result<String, GatewayError> {
    let base = trim_base(base_url);
    if base.is_empty() {
        return Err(GatewayError::upstream(format!(
            "provider kind {} has no base_url configured",
            kind.as_str()
        )));
    }
    // A query string on the base (Azure api-version, proxy tokens in
    // the path are the operator's choice) is split off so path
    // joining stays correct, then re-attached.
    let (base, query) = match base.split_once('?') {
        Some((b, q)) => (b.trim_end_matches('/'), Some(q.to_string())),
        None => (base, None),
    };
    let url = match kind {
        ProviderKind::OpenAi => {
            if base.ends_with("/v1/chat/completions") || base.ends_with("/chat/completions") {
                base.to_string()
            } else if base.ends_with("/v1") {
                format!("{base}/chat/completions")
            } else {
                format!("{base}/v1/chat/completions")
            }
        }
        ProviderKind::Anthropic => {
            if base.ends_with("/v1/messages") || base.ends_with("/messages") {
                base.to_string()
            } else if base.ends_with("/v1") {
                format!("{base}/messages")
            } else {
                format!("{base}/v1/messages")
            }
        }
        ProviderKind::Ollama => {
            let root = base
                .strip_suffix("/api/chat")
                .or_else(|| base.strip_suffix("/api"))
                .or_else(|| base.strip_suffix("/v1"))
                .unwrap_or(base);
            format!("{root}/api/chat")
        }
        ProviderKind::Gemini => {
            let root = base.strip_suffix("/v1beta").unwrap_or(base);
            let model = model.strip_prefix("models/").unwrap_or(model);
            let op = if stream {
                "streamGenerateContent"
            } else {
                "generateContent"
            };
            format!("{root}/v1beta/models/{}:{op}", encode_model_path(model))
        }
        ProviderKind::AzureOpenAi => {
            if base.contains("/openai/deployments/") && base.ends_with("/chat/completions") {
                base.to_string()
            } else if base.ends_with("/openai/v1") {
                format!("{base}/chat/completions")
            } else if base.ends_with("/openai") {
                format!(
                    "{base}/deployments/{}/chat/completions",
                    encode_segment(model)
                )
            } else {
                format!(
                    "{base}/openai/deployments/{}/chat/completions",
                    encode_segment(model)
                )
            }
        }
        _ => {
            return Err(GatewayError::upstream(format!(
                "provider kind {} has no HTTP chat endpoint",
                kind.as_str()
            )))
        }
    };
    // Query handling: Gemini streaming needs alt=sse; Azure needs
    // api-version on the deployment surface. An operator-supplied
    // query wins and is preserved verbatim.
    let mut params: Vec<String> = Vec::new();
    if let Some(q) = &query {
        if !q.is_empty() {
            params.push(q.clone());
        }
    }
    let has_param = |params: &[String], name: &str| {
        params
            .iter()
            .any(|p| p.split('&').any(|kv| kv.split('=').next() == Some(name)))
    };
    if kind == ProviderKind::Gemini && stream && !has_param(&params, "alt") {
        params.push("alt=sse".to_string());
    }
    if kind == ProviderKind::AzureOpenAi
        && url.contains("/openai/deployments/")
        && !has_param(&params, "api-version")
    {
        let version = azure_api_version
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or(AZURE_DEFAULT_API_VERSION);
        params.push(format!("api-version={version}"));
    }
    if params.is_empty() {
        Ok(url)
    } else {
        Ok(format!("{url}?{}", params.join("&")))
    }
}

/// Embeddings operation URL for `kind` (Azure deployment / Gemini
/// batch / Ollama native / OpenAI-compatible), same base tolerance.
pub fn embeddings_endpoint(
    kind: ProviderKind,
    base_url: &str,
    model: &str,
    azure_api_version: Option<&str>,
) -> Result<String, GatewayError> {
    let base = trim_base(base_url);
    if base.is_empty() {
        return Err(GatewayError::upstream(format!(
            "provider kind {} has no base_url configured",
            kind.as_str()
        )));
    }
    let (base, query) = match base.split_once('?') {
        Some((b, q)) => (b.trim_end_matches('/'), Some(q.to_string())),
        None => (base, None),
    };
    let url = match kind {
        ProviderKind::Ollama => {
            let root = base
                .strip_suffix("/api/embed")
                .or_else(|| base.strip_suffix("/api"))
                .or_else(|| base.strip_suffix("/v1"))
                .unwrap_or(base);
            format!("{root}/api/embed")
        }
        ProviderKind::Gemini => {
            let root = base.strip_suffix("/v1beta").unwrap_or(base);
            let model = model.strip_prefix("models/").unwrap_or(model);
            format!(
                "{root}/v1beta/models/{}:batchEmbedContents",
                encode_model_path(model)
            )
        }
        ProviderKind::AzureOpenAi => {
            if base.contains("/openai/deployments/") && base.ends_with("/embeddings") {
                base.to_string()
            } else if base.ends_with("/openai/v1") {
                format!("{base}/embeddings")
            } else if base.ends_with("/openai") {
                format!("{base}/deployments/{}/embeddings", encode_segment(model))
            } else {
                format!(
                    "{base}/openai/deployments/{}/embeddings",
                    encode_segment(model)
                )
            }
        }
        _ => {
            if base.ends_with("/v1/embeddings") || base.ends_with("/embeddings") {
                base.to_string()
            } else if base.ends_with("/v1") {
                format!("{base}/embeddings")
            } else {
                format!("{base}/v1/embeddings")
            }
        }
    };
    let mut params: Vec<String> = Vec::new();
    if let Some(q) = &query {
        if !q.is_empty() {
            params.push(q.clone());
        }
    }
    if kind == ProviderKind::AzureOpenAi
        && url.contains("/openai/deployments/")
        && !params
            .iter()
            .any(|p| p.split('&').any(|kv| kv.split('=').next() == Some("api-version")))
    {
        let version = azure_api_version
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or(AZURE_DEFAULT_API_VERSION);
        params.push(format!("api-version={version}"));
    }
    if params.is_empty() {
        Ok(url)
    } else {
        Ok(format!("{url}?{}", params.join("&")))
    }
}

/// Auth + content headers for an upstream call. An empty key sends no
/// auth header at all (keyless local servers); the key itself only
/// ever appears in the header value, never in errors or the monitor.
pub fn auth_headers(kind: ProviderKind, key: &str) -> Vec<(String, String)> {
    let mut headers = vec![("Content-Type".to_string(), "application/json".to_string())];
    if !key.is_empty() {
        match kind {
            ProviderKind::Anthropic => {
                headers.push(("x-api-key".into(), key.to_string()));
            }
            ProviderKind::Gemini => {
                headers.push(("x-goog-api-key".into(), key.to_string()));
            }
            ProviderKind::AzureOpenAi => {
                headers.push(("api-key".into(), key.to_string()));
            }
            _ => {
                headers.push(("Authorization".into(), format!("Bearer {key}")));
            }
        }
    }
    if kind == ProviderKind::Anthropic {
        headers.push(("anthropic-version".into(), "2023-06-01".into()));
    }
    headers
}

// ---------------------------------------------------------------------
// Shared render helpers
// ---------------------------------------------------------------------

fn invalid(param: &str, message: String) -> GatewayError {
    GatewayError::invalid(param, message)
}

/// Features neither Ollama nor Gemini can carry; fail closed so
/// failover can still serve the request elsewhere.
fn check_common_unsupported(req: &NormalizedRequest, kind: ProviderKind) -> Result<(), GatewayError> {
    if req.logit_bias.is_some() {
        return Err(invalid(
            "logit_bias",
            format!("logit_bias has no {} equivalent; remove it or route to an OpenAI provider", kind.as_str()),
        ));
    }
    if let Some(tier) = req.service_tier.as_deref() {
        if !matches!(tier, "auto" | "default" | "standard_only") {
            return Err(invalid(
                "service_tier",
                format!("service_tier {tier:?} has no {} equivalent", kind.as_str()),
            ));
        }
    }
    if req.tool_choice.parallel_tool_calls == Some(false) && !req.tools.is_empty() {
        return Err(invalid(
            "parallel_tool_calls",
            format!(
                "parallel_tool_calls=false has no {} equivalent; remove it or route to an OpenAI/Anthropic provider",
                kind.as_str()
            ),
        ));
    }
    Ok(())
}

/// Tool definitions/messages/choice renamed to upstream-safe names
/// (64-char budget, same as OpenAI/Gemini function names).
fn renamed(req: &NormalizedRequest) -> (Vec<crate::tools::ToolDef>, Vec<NormMessage>, Option<ToolChoice>, NameMap) {
    let names: Vec<String> = req.tools.iter().map(|t| t.name.clone()).collect();
    let map = NameMap::for_openai(&names);
    let tools = req
        .tools
        .iter()
        .map(|t| crate::tools::ToolDef { name: map.forward(&t.name), ..t.clone() })
        .collect();
    let messages = req
        .messages
        .iter()
        .map(|m| {
            let mut m = m.clone();
            m.tool_calls = map.rename_calls(&m.tool_calls);
            if let Some(n) = &m.name {
                m.name = Some(map.forward(n));
            }
            m
        })
        .collect();
    let choice = req.tool_choice.choice.as_ref().map(|c| match c {
        ToolChoice::Specific(n) => ToolChoice::Specific(map.forward(n)),
        ToolChoice::AllowedTools { required, names } => ToolChoice::AllowedTools {
            required: *required,
            names: names.iter().map(|n| map.forward(n)).collect(),
        },
        other => other.clone(),
    });
    (tools, messages, choice, map)
}

/// The tool name a tool-result message answers: its own `name`, else
/// the assistant call with the matching id in history.
fn tool_result_name(messages: &[NormMessage], msg: &NormMessage) -> Option<String> {
    if let Some(n) = &msg.name {
        if !n.is_empty() {
            return Some(n.clone());
        }
    }
    let id = msg.tool_call_id.as_deref()?;
    messages
        .iter()
        .flat_map(|m| m.tool_calls.iter())
        .find(|c| c.id == id)
        .map(|c| c.name.clone())
}

/// Structured-output request in either render: `(mime_json, schema)`.
fn response_format_parts(req: &NormalizedRequest) -> Result<Option<Option<Value>>, GatewayError> {
    match &req.response_format {
        None => Ok(None),
        Some(rf) => match rf["type"].as_str() {
            Some("text") | None => Ok(None),
            Some("json_object") => Ok(Some(None)),
            Some("json_schema") => {
                let schema = rf["json_schema"]
                    .get("schema")
                    .filter(|v| v.is_object())
                    .ok_or_else(|| {
                        invalid(
                            "response_format.json_schema.schema",
                            "json_schema response format requires a schema object".into(),
                        )
                    })?;
                Ok(Some(Some(schema.clone())))
            }
            Some(other) => Err(invalid(
                "response_format",
                format!("response_format type {other:?} is not supported by this provider"),
            )),
        },
    }
}

// ---------------------------------------------------------------------
// Ollama native render
// ---------------------------------------------------------------------

/// Render the Ollama `/api/chat` body. `stream` is the wire flag the
/// caller wants upstream (buffered callers pass `false`).
pub fn render_ollama(
    req: &NormalizedRequest,
    stream: bool,
) -> Result<(Value, NameMap), GatewayError> {
    check_common_unsupported(req, ProviderKind::Ollama)?;
    for (field, value) in [
        ("frequency_penalty", req.frequency_penalty),
        ("presence_penalty", req.presence_penalty),
    ] {
        if value.is_some_and(|v| v != 0.0) {
            return Err(invalid(
                field,
                format!("{field} has no Ollama equivalent; remove it or route to an OpenAI/Gemini provider"),
            ));
        }
    }
    let (tools, messages, choice, map) = renamed(req);
    // Ollama has no tool_choice control: a forced choice cannot be
    // honoured, and silently sending tools as auto would break the
    // exactly-once tool contract the client asked for.
    let tools_enabled = match &choice {
        None | Some(ToolChoice::Auto) => !tools.is_empty(),
        Some(ToolChoice::None) => false,
        Some(ToolChoice::AllowedTools { required: false, .. }) => !tools.is_empty(),
        Some(_) => {
            return Err(invalid(
                "tool_choice",
                "forced tool_choice has no Ollama equivalent; route to an OpenAI/Anthropic/Gemini provider".into(),
            ))
        }
    };
    let mut out_messages: Vec<Value> = Vec::new();
    if let Some(system) = &req.system {
        if !system.is_empty() {
            out_messages.push(json!({"role": "system", "content": system}));
        }
    }
    for msg in &messages {
        let mut content = msg.text.clone();
        if let Some(refusal) = &msg.refusal {
            if content.is_empty() {
                content = refusal.clone();
            }
        }
        let mut images: Vec<String> = Vec::new();
        for image in &msg.images {
            match &image.data {
                Some(data) => images.push(data.clone()),
                None => {
                    return Err(invalid(
                        "messages.images",
                        "Ollama needs base64 image data; image URLs are not fetched by the gateway".into(),
                    ))
                }
            }
        }
        for doc in &msg.documents {
            match &doc.text {
                Some(text) => {
                    if !content.is_empty() {
                        content.push('\n');
                    }
                    content.push_str(text);
                }
                None => {
                    return Err(invalid(
                        "messages.documents",
                        "Ollama cannot carry document/file blocks; send plain text".into(),
                    ))
                }
            }
        }
        let role = match msg.role.as_str() {
            "system" | "user" | "assistant" | "tool" => msg.role.as_str(),
            other => {
                return Err(invalid(
                    "messages.role",
                    format!("role {other:?} has no Ollama equivalent"),
                ))
            }
        };
        let mut row = json!({"role": role, "content": content});
        if !images.is_empty() {
            row["images"] = json!(images);
        }
        if role == "assistant" && !msg.tool_calls.is_empty() {
            row["tool_calls"] = Value::Array(
                msg.tool_calls
                    .iter()
                    .map(|c| {
                        json!({"function": {"name": c.name, "arguments": c.arguments}})
                    })
                    .collect(),
            );
        }
        if role == "assistant" {
            if let Some(reasoning) = &msg.reasoning {
                if !reasoning.is_empty() {
                    row["thinking"] = json!(reasoning);
                }
            }
        }
        if role == "tool" {
            if let Some(name) = tool_result_name(&messages, msg) {
                row["tool_name"] = json!(name);
            }
        }
        out_messages.push(row);
    }
    let mut body = json!({
        "model": req.model,
        "messages": out_messages,
        "stream": stream,
    });
    if tools_enabled {
        body["tools"] = Value::Array(
            tools
                .iter()
                .map(|t| {
                    let mut f = json!({"name": t.name, "parameters": t.parameters});
                    if let Some(d) = &t.description {
                        f["description"] = json!(d);
                    }
                    json!({"type": "function", "function": f})
                })
                .collect(),
        );
    }
    let mut options = serde_json::Map::new();
    if let Some(t) = req.temperature {
        options.insert("temperature".into(), json!(t));
    }
    if let Some(p) = req.top_p {
        options.insert("top_p".into(), json!(p));
    }
    if let Some(k) = req.top_k {
        options.insert("top_k".into(), json!(k));
    }
    if let Some(seed) = req.seed {
        options.insert("seed".into(), json!(seed));
    }
    if let Some(n) = req.max_tokens {
        options.insert("num_predict".into(), json!(n));
    }
    if !req.stop.is_empty() {
        options.insert("stop".into(), json!(req.stop));
    }
    if !options.is_empty() {
        body["options"] = Value::Object(options);
    }
    if req.thinking_budget.is_some() || req.reasoning_effort.is_some() {
        // Newer Ollama accepts a level string; `true` is the
        // portable form across versions.
        body["think"] = json!(true);
    }
    if let Some(schema) = response_format_parts(req)? {
        body["format"] = match schema {
            Some(schema) => schema,
            None => json!("json"),
        };
    }
    Ok((body, map))
}

// ---------------------------------------------------------------------
// Gemini native render
// ---------------------------------------------------------------------

/// Strip JSON-Schema keys Gemini's function-declaration / response
/// schema validator rejects, and translate `type: ["string","null"]`
/// into `type` + `nullable`. Unknown keys are dropped only from the
/// known-rejected set; everything else passes through.
pub fn sanitize_gemini_schema(schema: &Value) -> Value {
    const REJECTED: &[&str] = &[
        "additionalProperties",
        "$schema",
        "$id",
        "$defs",
        "definitions",
        "exclusiveMinimum",
        "exclusiveMaximum",
        "default",
        "examples",
        "readOnly",
        "writeOnly",
        "deprecated",
        "contentEncoding",
        "contentMediaType",
    ];
    match schema {
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, v) in map {
                if REJECTED.contains(&k.as_str()) {
                    continue;
                }
                if k == "type" {
                    if let Some(types) = v.as_array() {
                        let non_null: Vec<&Value> =
                            types.iter().filter(|t| t.as_str() != Some("null")).collect();
                        if non_null.len() == 1 {
                            out.insert("type".into(), non_null[0].clone());
                            if types.len() > 1 {
                                out.insert("nullable".into(), json!(true));
                            }
                            continue;
                        }
                    }
                }
                out.insert(k.clone(), sanitize_gemini_schema(v));
            }
            // A schema with properties but no type confuses Gemini.
            if out.contains_key("properties") && !out.contains_key("type") {
                out.insert("type".into(), json!("object"));
            }
            Value::Object(out)
        }
        Value::Array(items) => {
            Value::Array(items.iter().map(sanitize_gemini_schema).collect())
        }
        other => other.clone(),
    }
}

/// Render the Gemini `generateContent` body.
pub fn render_gemini(req: &NormalizedRequest) -> Result<(Value, NameMap), GatewayError> {
    check_common_unsupported(req, ProviderKind::Gemini)?;
    if req.stop.len() > 5 {
        return Err(invalid(
            "stop",
            "Gemini accepts at most 5 stop sequences".into(),
        ));
    }
    let (tools, messages, choice, map) = renamed(req);
    let mut contents: Vec<Value> = Vec::new();
    let push_content = |role: &str, parts: Vec<Value>, contents: &mut Vec<Value>| {
        if parts.is_empty() {
            return;
        }
        // Gemini wants alternating roles; merge adjacent same-role
        // turns (parallel tool results, split user turns).
        if let Some(last) = contents.last_mut() {
            if last["role"].as_str() == Some(role) {
                if let Some(existing) = last["parts"].as_array_mut() {
                    existing.extend(parts);
                    return;
                }
            }
        }
        contents.push(json!({"role": role, "parts": parts}));
    };
    for msg in &messages {
        match msg.role.as_str() {
            "tool" => {
                let name = tool_result_name(&messages, msg).ok_or_else(|| {
                    invalid(
                        "messages.tool",
                        "Gemini functionResponse needs the tool name; the result does not name a known call".into(),
                    )
                })?;
                let response = if msg.is_error {
                    json!({"error": msg.text})
                } else {
                    match serde_json::from_str::<Value>(&msg.text) {
                        Ok(v @ Value::Object(_)) => v,
                        _ => json!({"result": msg.text}),
                    }
                };
                push_content(
                    "user",
                    vec![json!({"functionResponse": {"name": name, "response": response}})],
                    &mut contents,
                );
            }
            "user" | "assistant" | "system" => {
                let role = if msg.role == "assistant" { "model" } else { "user" };
                let mut parts: Vec<Value> = Vec::new();
                let mut text = msg.text.clone();
                if text.is_empty() {
                    if let Some(refusal) = &msg.refusal {
                        text = refusal.clone();
                    }
                }
                if !text.is_empty() {
                    parts.push(json!({"text": text}));
                }
                for image in &msg.images {
                    if let Some(data) = &image.data {
                        parts.push(json!({"inlineData": {
                            "mimeType": image.media_type.as_deref().unwrap_or("image/png"),
                            "data": data,
                        }}));
                    } else if let Some(url) = &image.url {
                        parts.push(json!({"fileData": {
                            "mimeType": image.media_type.as_deref().unwrap_or("image/png"),
                            "fileUri": url,
                        }}));
                    } else {
                        return Err(invalid(
                            "messages.images",
                            "image block has neither data nor URL".into(),
                        ));
                    }
                }
                for doc in &msg.documents {
                    if let Some(text) = &doc.text {
                        parts.push(json!({"text": text}));
                    } else if let Some(data) = &doc.data {
                        parts.push(json!({"inlineData": {
                            "mimeType": doc.media_type.as_deref().unwrap_or("application/pdf"),
                            "data": data,
                        }}));
                    } else if let Some(url) = &doc.url {
                        parts.push(json!({"fileData": {
                            "mimeType": doc.media_type.as_deref().unwrap_or("application/pdf"),
                            "fileUri": url,
                        }}));
                    } else {
                        return Err(invalid(
                            "messages.documents",
                            "file_id references have no Gemini equivalent; send file data or a file URI".into(),
                        ));
                    }
                }
                for call in &msg.tool_calls {
                    parts.push(json!({"functionCall": {
                        "name": call.name,
                        "args": call.arguments,
                    }}));
                }
                if parts.is_empty() && role == "user" {
                    // An empty user turn still has to exist for role
                    // alternation; Gemini rejects empty parts arrays.
                    parts.push(json!({"text": ""}));
                }
                push_content(role, parts, &mut contents);
            }
            other => {
                return Err(invalid(
                    "messages.role",
                    format!("role {other:?} has no Gemini equivalent"),
                ))
            }
        }
    }
    if contents.is_empty() {
        return Err(invalid("messages", "no messages to send to Gemini".into()));
    }
    let mut body = json!({"contents": contents});
    if let Some(system) = &req.system {
        if !system.is_empty() {
            body["systemInstruction"] = json!({"parts": [{"text": system}]});
        }
    }
    let mut generation = serde_json::Map::new();
    if let Some(t) = req.temperature {
        generation.insert("temperature".into(), json!(t));
    }
    if let Some(p) = req.top_p {
        generation.insert("topP".into(), json!(p));
    }
    if let Some(k) = req.top_k {
        generation.insert("topK".into(), json!(k));
    }
    if let Some(n) = req.max_tokens {
        generation.insert("maxOutputTokens".into(), json!(n));
    }
    if !req.stop.is_empty() {
        generation.insert("stopSequences".into(), json!(req.stop));
    }
    if let Some(seed) = req.seed {
        generation.insert("seed".into(), json!(seed));
    }
    if let Some(v) = req.frequency_penalty {
        generation.insert("frequencyPenalty".into(), json!(v));
    }
    if let Some(v) = req.presence_penalty {
        generation.insert("presencePenalty".into(), json!(v));
    }
    let thinking_budget = req.thinking_budget.or_else(|| {
        req.reasoning_effort.as_deref().map(|effort| match effort {
            "minimal" => 128,
            "low" => 1024,
            "high" => 24576,
            _ => 8192,
        })
    });
    if let Some(budget) = thinking_budget {
        generation.insert(
            "thinkingConfig".into(),
            json!({"thinkingBudget": budget, "includeThoughts": true}),
        );
    }
    if let Some(schema) = response_format_parts(req)? {
        generation.insert("responseMimeType".into(), json!("application/json"));
        if let Some(schema) = schema {
            generation.insert("responseSchema".into(), sanitize_gemini_schema(&schema));
        }
    }
    if !generation.is_empty() {
        body["generationConfig"] = Value::Object(generation);
    }
    let tools_enabled = !matches!(choice, Some(ToolChoice::None)) && !tools.is_empty();
    if tools_enabled {
        body["tools"] = json!([{
            "functionDeclarations": tools.iter().map(|t| {
                let mut decl = json!({
                    "name": t.name,
                    "parameters": sanitize_gemini_schema(&t.parameters),
                });
                if let Some(d) = &t.description {
                    decl["description"] = json!(d);
                }
                decl
            }).collect::<Vec<_>>()
        }]);
        let config = match &choice {
            Some(ToolChoice::Required) => {
                json!({"functionCallingConfig": {"mode": "ANY"}})
            }
            Some(ToolChoice::Specific(name)) => json!({
                "functionCallingConfig": {"mode": "ANY", "allowedFunctionNames": [name]}
            }),
            Some(ToolChoice::AllowedTools { required, names }) => json!({
                "functionCallingConfig": {
                    "mode": if *required { "ANY" } else { "AUTO" },
                    "allowedFunctionNames": names,
                }
            }),
            _ => json!({"functionCallingConfig": {"mode": "AUTO"}}),
        };
        body["toolConfig"] = config;
    } else if matches!(choice, Some(ToolChoice::None)) {
        body["toolConfig"] = json!({"functionCallingConfig": {"mode": "NONE"}});
    }
    Ok((body, map))
}

// ---------------------------------------------------------------------
// Response parsing (buffered)
// ---------------------------------------------------------------------

fn arguments_value(raw: &Value) -> Result<Value, GatewayError> {
    match raw {
        Value::Object(_) => Ok(raw.clone()),
        Value::Null => Ok(json!({})),
        Value::String(s) => {
            let s = s.trim();
            if s.is_empty() {
                return Ok(json!({}));
            }
            match serde_json::from_str::<Value>(s) {
                Ok(v @ Value::Object(_)) => Ok(v),
                _ => Err(GatewayError::upstream(
                    "upstream tool-call arguments are not a JSON object",
                )),
            }
        }
        _ => Err(GatewayError::upstream(
            "upstream tool-call arguments are not a JSON object",
        )),
    }
}

fn tool_calls_from_ollama(message: &Value, start_index: usize) -> Result<Vec<ToolCall>, GatewayError> {
    let mut calls = Vec::new();
    if let Some(items) = message["tool_calls"].as_array() {
        for (i, item) in items.iter().enumerate() {
            let f = item.get("function").unwrap_or(item);
            let name = f["name"].as_str().unwrap_or("").trim().to_string();
            if name.is_empty() {
                return Err(GatewayError::upstream(
                    "upstream tool call has no function name",
                ));
            }
            let id = item["id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("call_{}", start_index + i));
            calls.push(ToolCall {
                id,
                name,
                arguments: arguments_value(&f["arguments"])?,
            });
        }
    }
    Ok(calls)
}

/// Parse one Ollama `/api/chat` reply object.
pub fn parse_ollama_response(v: &Value) -> Result<NormalizedResponse, GatewayError> {
    if let Some(error) = v["error"].as_str() {
        return Err(GatewayError::upstream(crate::errors::sanitize_message(error)));
    }
    let message = &v["message"];
    let tool_calls = tool_calls_from_ollama(message, 0)?;
    let stop = if !tool_calls.is_empty() {
        StopReason::ToolUse
    } else {
        match v["done_reason"].as_str() {
            Some("length") => StopReason::MaxTokens,
            Some("stop") | None => StopReason::EndTurn,
            Some(other) => StopReason::Unknown(other.to_string()),
        }
    };
    let usage = match (
        v["prompt_eval_count"].as_u64(),
        v["eval_count"].as_u64(),
    ) {
        (Some(prompt), Some(completion)) => {
            Some(Usage::new(prompt as usize, completion as usize))
        }
        _ => None,
    };
    Ok(NormalizedResponse {
        id: String::new(),
        model: v["model"].as_str().unwrap_or("").to_string(),
        text: message["content"].as_str().unwrap_or("").to_string(),
        refusal: None,
        reasoning: message["thinking"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        thinking: Vec::new(),
        tool_calls,
        stop,
        usage,
    })
}

/// Accumulate an Ollama NDJSON stream body (buffered path: an
/// upstream that streamed despite `stream: false`, or a reassembled
/// capture). A malformed line or an error object fails the attempt;
/// a stream with no `done` marker is a truncation, not a reply.
pub fn reassemble_ollama_stream(payload: &str) -> Result<NormalizedResponse, GatewayError> {
    let mut text = String::new();
    let mut reasoning = String::new();
    let mut tool_calls: Vec<ToolCall> = Vec::new();
    let mut usage = None;
    let mut stop = StopReason::EndTurn;
    let mut model = String::new();
    let mut done = false;
    for line in payload.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if done {
            break; // exactly-once: ignore anything after terminal
        }
        let v: Value = serde_json::from_str(line).map_err(|e| {
            GatewayError::upstream(format!("upstream NDJSON chunk is not valid JSON: {e}"))
        })?;
        if let Some(error) = v["error"].as_str() {
            return Err(GatewayError::upstream(crate::errors::sanitize_message(error)));
        }
        if model.is_empty() {
            model = v["model"].as_str().unwrap_or("").to_string();
        }
        let message = &v["message"];
        text.push_str(message["content"].as_str().unwrap_or(""));
        reasoning.push_str(message["thinking"].as_str().unwrap_or(""));
        tool_calls.extend(tool_calls_from_ollama(message, tool_calls.len())?);
        if v["done"].as_bool() == Some(true) {
            done = true;
            stop = match v["done_reason"].as_str() {
                Some("length") => StopReason::MaxTokens,
                _ => StopReason::EndTurn,
            };
            if let (Some(prompt), Some(completion)) = (
                v["prompt_eval_count"].as_u64(),
                v["eval_count"].as_u64(),
            ) {
                usage = Some(Usage::new(prompt as usize, completion as usize));
            }
        }
    }
    if !done {
        return Err(GatewayError::upstream(
            "upstream Ollama stream ended before its done marker",
        ));
    }
    if !tool_calls.is_empty() && stop == StopReason::EndTurn {
        stop = StopReason::ToolUse;
    }
    Ok(NormalizedResponse {
        id: String::new(),
        model,
        text,
        refusal: None,
        reasoning: (!reasoning.is_empty()).then_some(reasoning),
        thinking: Vec::new(),
        tool_calls,
        stop,
        usage,
    })
}

fn gemini_usage(v: &Value) -> Option<Usage> {
    let meta = &v["usageMetadata"];
    let prompt = meta["promptTokenCount"].as_u64()?;
    let completion = meta["candidatesTokenCount"].as_u64().unwrap_or(0)
        + meta["thoughtsTokenCount"].as_u64().unwrap_or(0);
    let cached = meta["cachedContentTokenCount"].as_u64().unwrap_or(0) as usize;
    Some(Usage::new(prompt as usize, completion as usize).with_cache(cached, 0))
}

fn gemini_stop(finish: Option<&str>, has_tools: bool) -> StopReason {
    match finish {
        Some("MAX_TOKENS") => StopReason::MaxTokens,
        Some("SAFETY")
        | Some("RECITATION")
        | Some("BLOCKLIST")
        | Some("PROHIBITED_CONTENT")
        | Some("SPII")
        | Some("IMAGE_SAFETY") => StopReason::Refusal,
        Some("STOP") | None if has_tools => StopReason::ToolUse,
        Some("STOP") | None => StopReason::EndTurn,
        Some(other) => StopReason::Unknown(other.to_string()),
    }
}

/// Parse one Gemini `generateContent` reply object (also one
/// streaming chunk; chunks accumulate in the stream reader).
pub fn parse_gemini_response(v: &Value) -> Result<NormalizedResponse, GatewayError> {
    if v["error"].is_object() {
        let message = v["error"]["message"].as_str().unwrap_or("upstream error");
        return Err(GatewayError::upstream(crate::errors::sanitize_message(message)));
    }
    let candidate = &v["candidates"][0];
    let mut text = String::new();
    let mut reasoning = String::new();
    let mut tool_calls: Vec<ToolCall> = Vec::new();
    if let Some(parts) = candidate["content"]["parts"].as_array() {
        for part in parts {
            if let Some(call) = part.get("functionCall") {
                let name = call["name"].as_str().unwrap_or("").trim().to_string();
                if name.is_empty() {
                    return Err(GatewayError::upstream(
                        "upstream tool call has no function name",
                    ));
                }
                let id = call["id"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("call_{}", tool_calls.len()));
                tool_calls.push(ToolCall {
                    id,
                    name,
                    arguments: arguments_value(&call["args"])?,
                });
            } else if let Some(part_text) = part["text"].as_str() {
                if part["thought"].as_bool() == Some(true) {
                    reasoning.push_str(part_text);
                } else {
                    text.push_str(part_text);
                }
            }
            // inlineData/fileData parts (generated media) have no
            // chat-text twin and are not fabricated into text.
        }
    }
    let finish = candidate["finishReason"].as_str();
    let mut stop = gemini_stop(finish, !tool_calls.is_empty());
    let mut refusal = None;
    if let Some(block) = v["promptFeedback"]["blockReason"].as_str() {
        if text.is_empty() && tool_calls.is_empty() {
            stop = StopReason::Refusal;
            refusal = Some(format!("request blocked by provider safety filter ({block})"));
        }
    }
    if stop == StopReason::Refusal && refusal.is_none() && tool_calls.is_empty() {
        refusal = Some(if text.is_empty() {
            "response blocked by provider safety filter".to_string()
        } else {
            text.clone()
        });
    }
    Ok(NormalizedResponse {
        id: v["responseId"].as_str().unwrap_or("").to_string(),
        model: v["modelVersion"].as_str().unwrap_or("").to_string(),
        text,
        refusal,
        reasoning: (!reasoning.is_empty()).then_some(reasoning),
        thinking: Vec::new(),
        tool_calls,
        stop,
        usage: gemini_usage(v),
    })
}

/// Accumulate a Gemini SSE stream body (buffered path).
pub fn reassemble_gemini_stream(payload: &str) -> Result<NormalizedResponse, GatewayError> {
    let mut text = String::new();
    let mut reasoning = String::new();
    let mut tool_calls: Vec<ToolCall> = Vec::new();
    let mut usage = None;
    let mut stop = StopReason::EndTurn;
    let mut refusal = None;
    let mut saw_finish = false;
    let mut saw_any = false;
    for data in sse_data_payloads(payload) {
        if data.trim() == "[DONE]" {
            break;
        }
        let v: Value = serde_json::from_str(&data).map_err(|e| {
            GatewayError::upstream(format!("upstream stream chunk is not valid JSON: {e}"))
        })?;
        saw_any = true;
        let chunk = parse_gemini_response(&v)?;
        if saw_finish {
            // Exactly-once terminal: content after the finish
            // reason is ignored; only a trailing usage report counts.
            if chunk.usage.is_some() {
                usage = chunk.usage;
            }
            continue;
        }
        text.push_str(&chunk.text);
        if let Some(r) = chunk.reasoning {
            reasoning.push_str(&r);
        }
        for mut call in chunk.tool_calls {
            if call.id.starts_with("call_") {
                call.id = format!("call_{}", tool_calls.len());
            }
            tool_calls.push(call);
        }
        if chunk.usage.is_some() {
            usage = chunk.usage;
        }
        if v["candidates"][0]["finishReason"].is_string() {
            saw_finish = true;
            stop = chunk.stop;
            refusal = chunk.refusal;
        }
    }
    if !saw_any || !saw_finish {
        return Err(GatewayError::upstream(
            "upstream Gemini stream ended before a finish reason",
        ));
    }
    if !tool_calls.is_empty() && stop == StopReason::EndTurn {
        stop = StopReason::ToolUse;
    }
    Ok(NormalizedResponse {
        id: String::new(),
        model: String::new(),
        text,
        refusal,
        reasoning: (!reasoning.is_empty()).then_some(reasoning),
        thinking: Vec::new(),
        tool_calls,
        stop,
        usage,
    })
}

/// `data:` payloads of an SSE body (multi-line data joined).
fn sse_data_payloads(payload: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current: Vec<String> = Vec::new();
    for line in payload.lines() {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.is_empty() {
            if !current.is_empty() {
                out.push(current.join("\n"));
                current.clear();
            }
        } else if let Some(data) = line.strip_prefix("data:") {
            current.push(data.strip_prefix(' ').unwrap_or(data).to_string());
        } else if line.starts_with('{') {
            // NDJSON-shaped chunk from a compat proxy.
            out.push(line.to_string());
        }
    }
    if !current.is_empty() {
        out.push(current.join("\n"));
    }
    out
}

// ---------------------------------------------------------------------
// Streaming translation: Ollama NDJSON / Gemini SSE -> OpenAI SSE
// ---------------------------------------------------------------------

/// Cap on one buffered upstream line/event in the stream reader.
pub const STREAM_LINE_CAP: usize = 1 << 20;

fn openai_chunk(id: &str, model: &str, created: u64, delta: Value, finish: Option<&str>) -> String {
    let chunk = json!({
        "id": id,
        "object": "chat.completion.chunk",
        "created": created,
        "model": model,
        "choices": [{
            "index": 0,
            "delta": delta,
            "finish_reason": finish,
        }],
    });
    format!("data: {chunk}\n\n")
}

fn openai_usage_chunk(id: &str, model: &str, created: u64, usage: Usage) -> String {
    let chunk = json!({
        "id": id,
        "object": "chat.completion.chunk",
        "created": created,
        "model": model,
        "choices": [],
        "usage": {
            "prompt_tokens": usage.prompt_tokens,
            "completion_tokens": usage.completion_tokens,
            "total_tokens": usage.total_tokens(),
            "prompt_tokens_details": {"cached_tokens": usage.cache_read_tokens},
        },
    });
    format!("data: {chunk}\n\n")
}

fn openai_error_chunk(message: &str) -> String {
    let chunk = json!({"error": {
        "message": crate::errors::sanitize_message(message),
        "type": "api_error",
        "param": null,
        "code": null,
    }});
    format!("data: {chunk}\n\ndata: [DONE]\n\n")
}

/// Incremental translator reader: wraps the upstream body and yields
/// OpenAI SSE bytes. Feed it to `streaming::pump_stream` with
/// upstream dialect OpenAI; the pump owns monitor/backpressure/
/// cancellation/terminal accounting for either client dialect.
///
/// Exactly-once invariants: one role chunk, tool calls emitted once
/// with stable indices and complete arguments, one finish chunk, one
/// usage chunk (when reported), one `[DONE]`; anything upstream
/// sends after the terminal marker is ignored, and EOF/malformed
/// input before the terminal marker yields one error event instead
/// of a fabricated finish.
pub struct TranslatedStreamReader<R: Read> {
    inner: R,
    kind: ProviderKind,
    id: String,
    model: String,
    created: u64,
    /// Raw upstream bytes not yet split into a complete line.
    pending: Vec<u8>,
    /// Translated SSE bytes not yet handed to the reader.
    out: Vec<u8>,
    out_pos: usize,
    started: bool,
    finished: bool,
    saw_finish: bool,
    eof: bool,
    tool_index: usize,
    usage: Option<Usage>,
    /// Gemini multi-line SSE `data:` accumulation.
    sse_data: Vec<String>,
    /// Gemini stop reason held until EOF so a trailing usage-only
    /// chunk is still accounted before the finish chunk.
    pending_stop_value: Option<StopReason>,
}

impl<R: Read> TranslatedStreamReader<R> {
    pub fn new(inner: R, kind: ProviderKind, id: String, model: String, created: u64) -> Self {
        Self {
            inner,
            kind,
            id,
            model,
            created,
            pending: Vec::new(),
            out: Vec::new(),
            out_pos: 0,
            started: false,
            finished: false,
            saw_finish: false,
            eof: false,
            tool_index: 0,
            usage: None,
            sse_data: Vec::new(),
            pending_stop_value: None,
        }
    }

    fn emit(&mut self, frame: String) {
        self.out.extend_from_slice(frame.as_bytes());
    }

    fn ensure_started(&mut self) {
        if !self.started {
            self.started = true;
            let frame = openai_chunk(
                &self.id.clone(),
                &self.model.clone(),
                self.created,
                json!({"role": "assistant", "content": ""}),
                None,
            );
            self.emit(frame);
        }
    }

    fn fail(&mut self, message: &str) {
        if self.finished {
            return;
        }
        self.ensure_started();
        self.finished = true;
        let frame = openai_error_chunk(message);
        self.emit(frame);
    }

    fn finish_clean(&mut self, stop: &StopReason) {
        if self.finished {
            return;
        }
        self.ensure_started();
        self.finished = true;
        let finish = stop.to_openai();
        let frame = openai_chunk(
            &self.id.clone(),
            &self.model.clone(),
            self.created,
            json!({}),
            Some(finish),
        );
        self.emit(frame);
        if let Some(usage) = self.usage {
            let frame = openai_usage_chunk(&self.id.clone(), &self.model.clone(), self.created, usage);
            self.emit(frame);
        }
        self.emit("data: [DONE]\n\n".to_string());
    }

    fn emit_delta(&mut self, text: &str, reasoning: Option<&str>, calls: Vec<ToolCall>) {
        if !text.is_empty() || reasoning.is_some_and(|r| !r.is_empty()) || !calls.is_empty() {
            self.ensure_started();
        }
        if let Some(reasoning) = reasoning.filter(|r| !r.is_empty()) {
            let frame = openai_chunk(
                &self.id.clone(),
                &self.model.clone(),
                self.created,
                json!({"reasoning_content": reasoning}),
                None,
            );
            self.emit(frame);
        }
        if !text.is_empty() {
            let frame = openai_chunk(
                &self.id.clone(),
                &self.model.clone(),
                self.created,
                json!({"content": text}),
                None,
            );
            self.emit(frame);
        }
        for call in calls {
            let index = self.tool_index;
            self.tool_index += 1;
            let frame = openai_chunk(
                &self.id.clone(),
                &self.model.clone(),
                self.created,
                json!({"tool_calls": [{
                    "index": index,
                    "id": call.id,
                    "type": "function",
                    "function": {
                        "name": call.name,
                        "arguments": call.arguments.to_string(),
                    },
                }]}),
                None,
            );
            self.emit(frame);
        }
    }

    fn handle_ollama_line(&mut self, line: &str) {
        if self.finished {
            return;
        }
        let v: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => return self.fail(&format!("upstream NDJSON chunk is not valid JSON: {e}")),
        };
        if let Some(error) = v["error"].as_str() {
            let message = error.to_string();
            return self.fail(&message);
        }
        let message = &v["message"];
        let calls = match tool_calls_from_ollama(message, self.tool_index) {
            Ok(calls) => calls,
            Err(e) => return self.fail(&e.message),
        };
        let text = message["content"].as_str().unwrap_or("").to_string();
        let reasoning = message["thinking"].as_str().map(str::to_string);
        self.emit_delta(&text, reasoning.as_deref(), calls);
        if v["done"].as_bool() == Some(true) {
            if let (Some(prompt), Some(completion)) = (
                v["prompt_eval_count"].as_u64(),
                v["eval_count"].as_u64(),
            ) {
                self.usage = Some(Usage::new(prompt as usize, completion as usize));
            }
            let stop = if self.tool_index > 0 {
                StopReason::ToolUse
            } else if v["done_reason"].as_str() == Some("length") {
                StopReason::MaxTokens
            } else {
                StopReason::EndTurn
            };
            self.saw_finish = true;
            self.finish_clean(&stop);
        }
    }

    fn handle_gemini_payload(&mut self, data: &str) {
        if self.finished {
            return;
        }
        if data.trim() == "[DONE]" {
            // A proxy-supplied terminator: clean only after a finish
            // reason, otherwise it is a truncation.
            if self.saw_finish {
                self.finish_clean(&self.pending_stop());
            } else {
                self.fail("upstream Gemini stream ended before a finish reason");
            }
            return;
        }
        let v: Value = match serde_json::from_str(data) {
            Ok(v) => v,
            Err(e) => {
                return self.fail(&format!("upstream stream chunk is not valid JSON: {e}"))
            }
        };
        let chunk = match parse_gemini_response(&v) {
            Ok(chunk) => chunk,
            Err(e) => return self.fail(&e.message),
        };
        if chunk.usage.is_some() {
            self.usage = chunk.usage;
        }
        if self.saw_finish {
            // Exactly-once terminal: ignore content after the
            // finish reason; only trailing usage (above) counts.
            return;
        }
        let mut calls = chunk.tool_calls;
        for (offset, call) in calls.iter_mut().enumerate() {
            if call.id.starts_with("call_") {
                call.id = format!("call_{}", self.tool_index + offset);
            }
        }
        let refusal = chunk.refusal.clone();
        self.emit_delta(&chunk.text, chunk.reasoning.as_deref(), calls);
        if v["candidates"][0]["finishReason"].is_string()
            || v["promptFeedback"]["blockReason"].is_string()
        {
            self.saw_finish = true;
            if chunk.stop == StopReason::Refusal {
                if let Some(refusal) = refusal.filter(|r| !r.is_empty()) {
                    // Refusal text rides as a refusal delta so both
                    // client dialects render it as a refusal, once.
                    if chunk.text.is_empty() {
                        self.ensure_started();
                        let frame = openai_chunk(
                            &self.id.clone(),
                            &self.model.clone(),
                            self.created,
                            json!({"refusal": refusal}),
                            None,
                        );
                        self.emit(frame);
                    }
                }
            }
            // Do not finish yet: a trailing usage-only chunk may
            // still arrive. EOF (or [DONE]) closes the stream.
            self.pending_stop_value = Some(chunk.stop);
        }
    }

    fn pending_stop(&self) -> StopReason {
        self.pending_stop_value.clone().unwrap_or(StopReason::EndTurn)
    }

    fn handle_line(&mut self, line: &str) {
        let line = line.strip_suffix('\r').unwrap_or(line);
        match self.kind {
            ProviderKind::Ollama => {
                let line = line.trim();
                if !line.is_empty() {
                    self.handle_ollama_line(line);
                }
            }
            _ => {
                // Gemini SSE, with NDJSON tolerance for proxies.
                if line.is_empty() {
                    if !self.sse_data.is_empty() {
                        let data = self.sse_data.join("\n");
                        self.sse_data.clear();
                        self.handle_gemini_payload(&data);
                    }
                } else if let Some(data) = line.strip_prefix("data:") {
                    self.sse_data
                        .push(data.strip_prefix(' ').unwrap_or(data).to_string());
                } else if line.starts_with('{') {
                    self.handle_gemini_payload(line);
                }
                // event:/id:/retry:/comment lines carry no payload.
            }
        }
    }

    fn handle_eof(&mut self) {
        if self.finished {
            return;
        }
        // Flush a final unterminated line / SSE event.
        if !self.pending.is_empty() {
            let line = String::from_utf8_lossy(&self.pending).into_owned();
            self.pending.clear();
            if !line.trim().is_empty() {
                self.handle_line(&line);
            }
        }
        if !self.sse_data.is_empty() && !self.finished {
            let data = self.sse_data.join("\n");
            self.sse_data.clear();
            self.handle_gemini_payload(&data);
        }
        if self.finished {
            return;
        }
        if self.saw_finish {
            let stop = self.pending_stop();
            self.finish_clean(&stop);
        } else {
            self.fail(match self.kind {
                ProviderKind::Ollama => {
                    "upstream Ollama stream ended before its done marker"
                }
                _ => "upstream Gemini stream ended before a finish reason",
            });
        }
    }
}

impl<R: Read> Read for TranslatedStreamReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            if self.out_pos < self.out.len() {
                let n = (self.out.len() - self.out_pos).min(buf.len());
                buf[..n].copy_from_slice(&self.out[self.out_pos..self.out_pos + n]);
                self.out_pos += n;
                if self.out_pos == self.out.len() {
                    self.out.clear();
                    self.out_pos = 0;
                }
                return Ok(n);
            }
            if self.finished {
                return Ok(0);
            }
            if self.eof {
                self.handle_eof();
                continue;
            }
            // Split any complete lines already buffered first, so a
            // slow upstream still streams chunk by chunk.
            if let Some(pos) = self.pending.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = self.pending.drain(..=pos).collect();
                let line = String::from_utf8_lossy(&line[..line.len() - 1]).into_owned();
                self.handle_line(&line);
                continue;
            }
            if self.pending.len() > STREAM_LINE_CAP {
                self.pending.clear();
                self.fail("upstream stream chunk exceeds the size cap");
                continue;
            }
            let mut tmp = [0u8; 8192];
            match self.inner.read(&mut tmp) {
                Ok(0) => self.eof = true,
                Ok(n) => self.pending.extend_from_slice(&tmp[..n]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    // Transport failure mid-stream: one terminal
                    // error event (the pump classifies it), not a
                    // raw io error the pump would re-wrap.
                    if self.saw_finish {
                        let stop = self.pending_stop();
                        self.finish_clean(&stop);
                    } else {
                        self.fail(&format!("upstream stream read failed: {e}"));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::NormalizedRequest;

    fn req(body: Value) -> NormalizedRequest {
        NormalizedRequest::parse_openai(&body).unwrap()
    }

    #[test]
    fn endpoint_matrix_is_base_tolerant() {
        let cases = [
            (ProviderKind::OpenAi, "https://api.openai.com", "m", "https://api.openai.com/v1/chat/completions"),
            (ProviderKind::OpenAi, "https://api.openai.com/v1/", "m", "https://api.openai.com/v1/chat/completions"),
            (ProviderKind::OpenAi, "https://openrouter.ai/api/v1", "m", "https://openrouter.ai/api/v1/chat/completions"),
            (ProviderKind::Anthropic, "https://api.anthropic.com/v1", "m", "https://api.anthropic.com/v1/messages"),
            (ProviderKind::Ollama, "http://localhost:11434", "m", "http://localhost:11434/api/chat"),
            (ProviderKind::Ollama, "http://localhost:11434/api", "m", "http://localhost:11434/api/chat"),
            (ProviderKind::Ollama, "http://localhost:11434/v1", "m", "http://localhost:11434/api/chat"),
            (ProviderKind::Gemini, "https://generativelanguage.googleapis.com", "gemini-x", "https://generativelanguage.googleapis.com/v1beta/models/gemini-x:generateContent"),
            (ProviderKind::Gemini, "https://generativelanguage.googleapis.com/v1beta", "models/gemini-x", "https://generativelanguage.googleapis.com/v1beta/models/gemini-x:generateContent"),
            (ProviderKind::AzureOpenAi, "https://res.openai.azure.com", "dep", "https://res.openai.azure.com/openai/deployments/dep/chat/completions?api-version=2024-10-21"),
            (ProviderKind::AzureOpenAi, "https://res.openai.azure.com/openai/v1", "dep", "https://res.openai.azure.com/openai/v1/chat/completions"),
        ];
        for (kind, base, model, want) in cases {
            assert_eq!(
                chat_endpoint(kind, base, model, false, None).unwrap(),
                want,
                "{kind:?} {base}"
            );
        }
        assert!(chat_endpoint(ProviderKind::Ollama, "  ", "m", false, None).is_err());
        // Model names cannot break out of their path segment.
        let url = chat_endpoint(
            ProviderKind::Gemini,
            "http://h",
            "a/b?key=evil",
            true,
            None,
        )
        .unwrap();
        assert_eq!(url, "http://h/v1beta/models/a/b%3Fkey%3Devil:streamGenerateContent?alt=sse");
    }

    #[test]
    fn kind_aliases_and_empty_key_headers() {
        assert_eq!(ProviderKind::parse(" Google "), ProviderKind::Gemini);
        assert_eq!(ProviderKind::parse("azure_openai"), ProviderKind::AzureOpenAi);
        assert_eq!(ProviderKind::parse("openai-compatible"), ProviderKind::OpenAi);
        assert_eq!(ProviderKind::parse("nope"), ProviderKind::Unknown);
        for kind in [
            ProviderKind::OpenAi,
            ProviderKind::Anthropic,
            ProviderKind::Ollama,
            ProviderKind::Gemini,
            ProviderKind::AzureOpenAi,
        ] {
            let headers = auth_headers(kind, "");
            assert!(
                headers.iter().all(|(k, _)| k == "Content-Type" || k == "anthropic-version"),
                "{kind:?} empty key sent auth: {headers:?}"
            );
        }
    }

    #[test]
    fn render_fail_closed_cases() {
        // Image URL to Ollama (would need a fetch: SSRF surface).
        let r = req(json!({
            "model": "m",
            "messages": [{"role": "user", "content": [
                {"type": "image_url", "image_url": {"url": "http://169.254.169.254/x.png"}}
            ]}]
        }));
        assert!(render_ollama(&r, false).is_err());
        // logit_bias has no Gemini/Ollama twin.
        let r = req(json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "logit_bias": {"1": 5}
        }));
        assert!(render_gemini(&r).is_err());
        assert!(render_ollama(&r, false).is_err());
        // More than 5 stop sequences to Gemini.
        let r = req(json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "stop": ["a", "b", "c", "d", "e", "f"]
        }));
        assert!(render_gemini(&r).is_err());
    }

    #[test]
    fn gemini_tool_result_history_and_role_merging() {
        let r = req(json!({
            "model": "m",
            "messages": [
                {"role": "user", "content": "weather?"},
                {"role": "assistant", "content": "", "tool_calls": [{
                    "id": "call_1", "type": "function",
                    "function": {"name": "get_weather", "arguments": "{\"city\":\"Kabul\"}"}
                }]},
                {"role": "tool", "tool_call_id": "call_1", "content": "{\"temp\": 20}"},
                {"role": "user", "content": "thanks"}
            ],
            "tools": [{"type": "function", "function": {
                "name": "get_weather", "parameters": {"type": "object"}
            }}]
        }));
        let (body, _) = render_gemini(&r).unwrap();
        let contents = body["contents"].as_array().unwrap();
        assert_eq!(contents.len(), 3, "{body}");
        assert_eq!(contents[1]["role"], "model");
        assert_eq!(contents[1]["parts"][0]["functionCall"]["name"], "get_weather");
        // Tool result + following user turn merge into one user turn.
        assert_eq!(contents[2]["role"], "user");
        assert_eq!(
            contents[2]["parts"][0]["functionResponse"]["response"]["temp"],
            20
        );
        assert_eq!(contents[2]["parts"][1]["text"], "thanks");
    }

    #[test]
    fn stream_reader_split_utf8_and_exactly_once() {
        // Byte-at-a-time reader: splits lines and UTF-8 sequences.
        struct Drip(std::io::Cursor<Vec<u8>>);
        impl Read for Drip {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                let n = 1.min(buf.len());
                self.0.read(&mut buf[..n])
            }
        }
        let payload = "{\"message\":{\"content\":\"salam \\u00e9\"},\"done\":false}\n\
                       {\"message\":{\"content\":\"\"},\"done\":true,\"prompt_eval_count\":1,\"eval_count\":1}\n\
                       {\"message\":{\"content\":\"EXTRA\"},\"done\":true}\n";
        let mut reader = TranslatedStreamReader::new(
            Drip(std::io::Cursor::new(payload.as_bytes().to_vec())),
            ProviderKind::Ollama,
            "chatcmpl-x".into(),
            "m".into(),
            1,
        );
        let mut out = String::new();
        reader.read_to_string(&mut out).unwrap();
        assert!(out.contains("salam"), "{out}");
        assert!(!out.contains("EXTRA"), "{out}");
        assert_eq!(out.matches("[DONE]").count(), 1, "{out}");
        assert_eq!(out.matches("\"finish_reason\":\"stop\"").count(), 1, "{out}");
    }

    #[test]
    fn reassemble_requires_terminal_marker() {
        assert!(reassemble_ollama_stream(
            "{\"message\":{\"content\":\"x\"},\"done\":false}\n"
        )
        .is_err());
        assert!(reassemble_gemini_stream(
            "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"x\"}]}}]}\n\n"
        )
        .is_err());
        let ok = reassemble_gemini_stream(
            "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"x\"}]},\"finishReason\":\"STOP\"}]}\n\n",
        )
        .unwrap();
        assert_eq!(ok.text, "x");
    }
}
