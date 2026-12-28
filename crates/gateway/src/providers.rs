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
    /// Native OpenAI Responses wire upstream (`POST /v1/responses`),
    /// wave 18: request/response translation in this module.
    OpenAiResponses,
    /// OpenCode Console (pay-as-you-go): prefixed
    /// `/openai/v1/chat/completions` path, no derived session header.
    OpenCodeConsole,
    /// OpenCode Go (subscription): same prefixed paths plus a
    /// derived `x-opencode-session` header (wave 18).
    OpenCodeGo,
    Anthropic,
    Ollama,
    Gemini,
    AzureOpenAi,
    /// AWS Bedrock Converse (SigV4), wave 19 native kind.
    Bedrock,
    /// Google Vertex AI generateContent (ADC OAuth2), wave 19.
    Vertex,
    Echo,
    Website,
    Unknown,
}

impl ProviderKind {
    pub fn parse(kind: &str) -> Self {
        match kind.trim().to_ascii_lowercase().as_str() {
            "openai" | "openai-compatible" | "openai_compatible" => Self::OpenAi,
            "openai-responses" | "openai_responses" | "responses" => {
                Self::OpenAiResponses
            }
            "opencode-console" | "opencode_console" | "opencode" => {
                Self::OpenCodeConsole
            }
            "opencode-go" | "opencode_go" => Self::OpenCodeGo,
            "anthropic" | "anthropic-compatible" | "anthropic_compatible" => {
                Self::Anthropic
            }
            "ollama" | "ollama-native" | "ollama_native" => Self::Ollama,
            "gemini" | "google" | "google-gemini" | "google_gemini" => Self::Gemini,
            "azure" | "azure-openai" | "azure_openai" | "azureopenai" => {
                Self::AzureOpenAi
            }
            "bedrock" | "aws-bedrock" | "amazon-bedrock" | "bedrock-converse" => {
                Self::Bedrock
            }
            "vertex" | "vertex-ai" | "google-vertex" | "vertexai" => Self::Vertex,
            "echo" => Self::Echo,
            "website" => Self::Website,
            _ => Self::Unknown,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
            Self::OpenAiResponses => "openai-responses",
            Self::OpenCodeConsole => "opencode-console",
            Self::OpenCodeGo => "opencode-go",
            Self::Anthropic => "anthropic",
            Self::Ollama => "ollama",
            Self::Gemini => "gemini",
            Self::AzureOpenAi => "azure-openai",
            Self::Bedrock => "bedrock",
            Self::Vertex => "vertex",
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
            Self::OpenAi
                | Self::OpenAiResponses
                | Self::OpenCodeConsole
                | Self::OpenCodeGo
                | Self::Anthropic
                | Self::Ollama
                | Self::Gemini
                | Self::AzureOpenAi
                | Self::Bedrock
                | Self::Vertex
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
    let owned_base;
    let base = if trim_base(base_url).is_empty() {
        // Wave 19 cloud kinds derive their endpoint from the
        // environment (region / project / location) when the row
        // carries no base_url.
        owned_base = match kind {
            ProviderKind::Bedrock => {
                let region = std::env::var("UNIFIED_BEDROCK_REGION")
                    .or_else(|_| std::env::var("AWS_REGION"))
                    .ok()
                    .map(|v| v.trim().to_string())
                    .filter(|v| !v.is_empty())
                    .unwrap_or_else(|| "us-east-1".into());
                crate::cloud::bedrock_default_base(&region)
            }
            ProviderKind::Vertex => {
                let (project, location) = crate::cloud::vertex_project_location();
                let project = project.ok_or_else(|| {
                    GatewayError::upstream(
                        "vertex provider needs base_url or UNIFIED_VERTEX_PROJECT",
                    )
                })?;
                format!(
                    "https://{location}-aiplatform.googleapis.com/v1/projects/{}/locations/{location}",
                    encode_segment(&project)
                )
            }
            _ => {
                return Err(GatewayError::upstream(format!(
                    "provider kind {} has no base_url configured",
                    kind.as_str()
                )))
            }
        };
        owned_base.as_str()
    } else {
        trim_base(base_url)
    };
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
            } else if base.ends_with("/v1") || base.ends_with("/openai") {
                // `/openai` roots are already versioned compat
                // surfaces (DeepInfra /v1/openai, Novita /v3/openai):
                // appending /v1 produced /v1/openai/v1/chat/completions
                // (live no-key probe: 404 detail Not Found, wave 20).
                format!("{base}/chat/completions")
            } else {
                format!("{base}/v1/chat/completions")
            }
        }
        ProviderKind::OpenAiResponses => {
            if base.ends_with("/v1/responses") || base.ends_with("/responses") {
                base.to_string()
            } else if base.ends_with("/v1") {
                format!("{base}/responses")
            } else {
                format!("{base}/v1/responses")
            }
        }
        ProviderKind::OpenCodeConsole | ProviderKind::OpenCodeGo => {
            // Prefixed OpenCode paths: the base already carries
            // /inference or /inference/go; append the documented
            // OpenAI-prefixed chat path exactly once.
            if base.ends_with("/openai/v1/chat/completions") {
                base.to_string()
            } else if base.ends_with("/openai/v1") {
                format!("{base}/chat/completions")
            } else if base.ends_with("/openai") {
                format!("{base}/v1/chat/completions")
            } else {
                format!("{base}/openai/v1/chat/completions")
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
        ProviderKind::Bedrock => {
            // Converse: POST {base}/model/{modelId}/converse[-stream].
            // Model ids carry `:` version suffixes; encode the
            // segment so they cannot break out of the path.
            let op = if stream { "converse-stream" } else { "converse" };
            if base.ends_with("/converse") || base.ends_with("/converse-stream") {
                base.to_string()
            } else if base.contains("/model/") {
                format!("{base}/{op}")
            } else {
                format!("{base}/model/{}/{op}", encode_segment(model))
            }
        }
        ProviderKind::Vertex => {
            // Vertex generateContent: {base}/publishers/google/
            // models/{model}:generateContent, where base already
            // carries /v1/projects/{p}/locations/{l} (or is a bare
            // host/mock root). A full resource-name model
            // (projects/…/models/…) is appended as-is.
            let op = if stream {
                "streamGenerateContent"
            } else {
                "generateContent"
            };
            if base.ends_with(":generateContent")
                || base.ends_with(":streamGenerateContent")
            {
                base.to_string()
            } else {
                format!("{base}/{}:{op}", crate::cloud::vertex_model_path(model))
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
    if matches!(kind, ProviderKind::Gemini | ProviderKind::Vertex) && stream && !has_param(&params, "alt") {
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
            // A preset base may carry the full chat operation
            // (Perplexity/GitHub Models have no /v1 segment); the
            // embeddings sibling replaces it, never appends after it.
            let root = base.strip_suffix("/chat/completions").unwrap_or(base);
            if root.ends_with("/v1/embeddings") || root.ends_with("/embeddings") {
                root.to_string()
            } else if root.ends_with("/v1") || root.ends_with("/openai") {
                format!("{root}/embeddings")
            } else {
                format!("{root}/v1/embeddings")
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


/// Models-listing URL for discovery/probe (wave 18), same
/// base-URL tolerance as chat. `None` for kinds with no listing
/// surface the gateway can call generically (echo/website).
pub fn models_endpoint(kind: ProviderKind, base_url: &str) -> Option<String> {
    let owned;
    let base = if trim_base(base_url).is_empty() {
        owned = match kind {
            ProviderKind::Bedrock => {
                let region = std::env::var("UNIFIED_BEDROCK_REGION")
                    .or_else(|_| std::env::var("AWS_REGION"))
                    .ok()
                    .filter(|v| !v.trim().is_empty())
                    .unwrap_or_else(|| "us-east-1".into());
                crate::cloud::bedrock_default_base(region.trim())
            }
            ProviderKind::Vertex => {
                let (project, location) = crate::cloud::vertex_project_location();
                format!(
                    "https://{location}-aiplatform.googleapis.com/v1/projects/{}/locations/{location}",
                    encode_segment(&project?)
                )
            }
            _ => return None,
        };
        owned.as_str()
    } else {
        trim_base(base_url)
    };
    let base = base.split('?').next().unwrap_or(base).trim_end_matches('/');
    let url = match kind {
        ProviderKind::Ollama => {
            let root = base
                .strip_suffix("/api/chat")
                .or_else(|| base.strip_suffix("/api"))
                .or_else(|| base.strip_suffix("/v1"))
                .unwrap_or(base);
            format!("{root}/api/tags")
        }
        ProviderKind::Gemini => {
            let root = base.strip_suffix("/v1beta").unwrap_or(base);
            format!("{root}/v1beta/models")
        }
        ProviderKind::OpenCodeConsole | ProviderKind::OpenCodeGo => {
            if base.ends_with("/openai/v1") {
                format!("{base}/models")
            } else if base.ends_with("/openai") {
                format!("{base}/v1/models")
            } else {
                format!("{base}/openai/v1/models")
            }
        }
        ProviderKind::AzureOpenAi => {
            if base.ends_with("/openai/v1") {
                format!("{base}/models")
            } else {
                format!("{base}/openai/models?api-version={AZURE_DEFAULT_API_VERSION}")
            }
        }
        ProviderKind::Bedrock => {
            // Control-plane listing lives on bedrock.{region}…
            // (runtime host swaps bedrock-runtime -> bedrock).
            let root = base.replacen("bedrock-runtime.", "bedrock.", 1);
            let root = root
                .split("/model/")
                .next()
                .unwrap_or(&root)
                .trim_end_matches('/');
            format!("{root}/foundation-models")
        }
        ProviderKind::Vertex => {
            if base.contains("/publishers/") {
                base.split("/publishers/")
                    .next()
                    .map(|root| format!("{root}/publishers/google/models"))
                    .unwrap_or_else(|| format!("{base}/publishers/google/models"))
            } else {
                format!("{base}/publishers/google/models")
            }
        }
        ProviderKind::OpenAi
        | ProviderKind::OpenAiResponses
        | ProviderKind::Anthropic => {
            // Full-operation preset bases (Perplexity/GitHub
            // .../chat/completions): models is the sibling.
            let stripped = base
                .strip_suffix("/chat/completions")
                .or_else(|| base.strip_suffix("/responses"))
                .or_else(|| base.strip_suffix("/messages"));
            let root = stripped.unwrap_or(base);
            if root.ends_with("/v1/models") || root.ends_with("/models") {
                root.to_string()
            } else if stripped.is_some()
                || root.ends_with("/v1") || root.ends_with("/openai")
            {
                // Sibling of the full operation, or of the
                // versioned root: no second /v1 segment.
                format!("{root}/models")
            } else {
                format!("{root}/v1/models")
            }
        }
        _ => return None,
    };
    Some(url)
}

/// Render a normalized request as an OpenAI Responses upstream
/// body (wave 18). Features with no Responses twin fail closed so
/// failover can serve them elsewhere: stop sequences, penalties,
/// logit_bias, top_k, seed.
pub fn render_responses(req: &NormalizedRequest) -> Result<(Value, NameMap), GatewayError> {
    for (present, name) in [
        (!req.stop.is_empty(), "stop"),
        (req.frequency_penalty.is_some_and(|v| v != 0.0), "frequency_penalty"),
        (req.presence_penalty.is_some_and(|v| v != 0.0), "presence_penalty"),
        (req.logit_bias.is_some(), "logit_bias"),
        (req.top_k.is_some(), "top_k"),
        (req.seed.is_some(), "seed"),
    ] {
        if present {
            return Err(invalid(
                name,
                format!("{name} has no OpenAI Responses equivalent; remove it or route to a chat provider"),
            ));
        }
    }
    let mut tool_names: Vec<String> = req.tools.iter().map(|t| t.name.clone()).collect();
    for message in &req.messages {
        for call in &message.tool_calls {
            tool_names.push(call.name.clone());
        }
    }
    let name_map = NameMap::for_openai(&tool_names);
    let mut input: Vec<Value> = Vec::new();
    for message in &req.messages {
        match message.role.as_str() {
            "tool" => {
                input.push(json!({
                    "type": "function_call_output",
                    "call_id": message.tool_call_id.clone().unwrap_or_default(),
                    "output": message.text,
                }));
            }
            "assistant" => {
                if !message.text.is_empty() || message.tool_calls.is_empty() {
                    input.push(json!({
                        "role": "assistant",
                        "content": [{"type": "output_text", "text": message.text}],
                    }));
                }
                for call in &message.tool_calls {
                    input.push(json!({
                        "type": "function_call",
                        "call_id": call.id,
                        "name": name_map.forward(&call.name),
                        "arguments": call.arguments_string(),
                    }));
                }
            }
            role => {
                let mut content: Vec<Value> = Vec::new();
                if !message.text.is_empty() || message.images.is_empty() {
                    content.push(json!({"type": "input_text", "text": message.text}));
                }
                for image in &message.images {
                    let url = match (&image.url, &image.data) {
                        (Some(url), _) => url.clone(),
                        (None, Some(data)) => format!(
                            "data:{};base64,{}",
                            image.media_type.as_deref().unwrap_or("image/png"),
                            data
                        ),
                        _ => {
                            return Err(invalid(
                                "messages",
                                "image without URL or data cannot reach a Responses upstream".into(),
                            ))
                        }
                    };
                    content.push(json!({"type": "input_image", "image_url": url}));
                }
                if !message.documents.is_empty() {
                    return Err(invalid(
                        "messages",
                        "documents have no Responses input equivalent in this gateway".into(),
                    ));
                }
                input.push(json!({"role": role, "content": content}));
            }
        }
    }
    let mut body = serde_json::Map::new();
    body.insert("model".into(), json!(req.model));
    body.insert("input".into(), Value::Array(input));
    if let Some(system) = &req.system {
        body.insert("instructions".into(), json!(system));
    }
    if req.stream {
        body.insert("stream".into(), json!(true));
    }
    if let Some(max) = req.max_tokens {
        body.insert("max_output_tokens".into(), json!(max));
    }
    if let Some(t) = req.temperature {
        body.insert("temperature".into(), json!(t));
    }
    if let Some(p) = req.top_p {
        body.insert("top_p".into(), json!(p));
    }
    if let Some(effort) = &req.reasoning_effort {
        body.insert("reasoning".into(), json!({"effort": effort}));
    }
    if let Some(format) = &req.response_format {
        // Chat response_format -> Responses text.format (same inner
        // json_schema shape; json_object passes through).
        body.insert("text".into(), json!({"format": format}));
    }
    if !req.tools.is_empty() {
        let tools: Vec<Value> = req
            .tools
            .iter()
            .map(|tool| {
                json!({
                    "type": "function",
                    "name": name_map.forward(&tool.name),
                    "description": tool.description,
                    "parameters": tool.parameters,
                    "strict": tool.strict.unwrap_or(false),
                })
            })
            .collect();
        body.insert("tools".into(), Value::Array(tools));
    }
    match &req.tool_choice.choice {
        None | Some(crate::tools::ToolChoice::Auto) => {}
        Some(crate::tools::ToolChoice::None) => {
            body.insert("tool_choice".into(), json!("none"));
        }
        Some(crate::tools::ToolChoice::Required) => {
            body.insert("tool_choice".into(), json!("required"));
        }
        Some(crate::tools::ToolChoice::Specific(name)) => {
            body.insert(
                "tool_choice".into(),
                json!({"type": "function", "name": name_map.forward(name)}),
            );
        }
        Some(crate::tools::ToolChoice::AllowedTools { required, names }) => {
            body.insert(
                "tool_choice".into(),
                json!({
                    "type": "allowed_tools",
                    "mode": if *required { "required" } else { "auto" },
                    "tools": names.iter()
                        .map(|n| json!({"type": "function", "name": name_map.forward(n)}))
                        .collect::<Vec<_>>(),
                }),
            );
        }
    }
    if let Some(parallel) = req.tool_choice.parallel_tool_calls {
        body.insert("parallel_tool_calls".into(), json!(parallel));
    }
    if let Some(metadata) = &req.metadata {
        body.insert("metadata".into(), metadata.clone());
    }
    if let Some(user) = &req.user {
        body.insert("user".into(), json!(user));
    }
    if let Some(tier) = &req.service_tier {
        body.insert("service_tier".into(), json!(tier));
    }
    Ok((Value::Object(body), name_map))
}

/// Parse an OpenAI Responses upstream reply object.
pub fn parse_responses_response(v: &Value) -> Result<NormalizedResponse, GatewayError> {
    if let Some(error) = v.get("error").filter(|e| !e.is_null()) {
        let message = error["message"].as_str().unwrap_or("responses upstream error");
        return Err(GatewayError::upstream(
            crate::errors::sanitize_message(message),
        ));
    }
    let mut text = String::new();
    let mut refusal: Option<String> = None;
    let mut reasoning: Option<String> = None;
    let mut tool_calls: Vec<ToolCall> = Vec::new();
    if let Some(output) = v["output"].as_array() {
        for item in output {
            match item["type"].as_str().unwrap_or("") {
                "message" => {
                    if let Some(parts) = item["content"].as_array() {
                        for part in parts {
                            match part["type"].as_str().unwrap_or("") {
                                "output_text" => {
                                    text.push_str(part["text"].as_str().unwrap_or(""))
                                }
                                "refusal" => {
                                    refusal = Some(
                                        part["refusal"].as_str().unwrap_or("").to_string(),
                                    )
                                }
                                _ => {}
                            }
                        }
                    }
                }
                "function_call" => {
                    let arguments: Value = item["arguments"]
                        .as_str()
                        .and_then(|a| serde_json::from_str(a).ok())
                        .unwrap_or_else(|| json!({}));
                    tool_calls.push(ToolCall {
                        id: item["call_id"]
                            .as_str()
                            .or_else(|| item["id"].as_str())
                            .unwrap_or("")
                            .to_string(),
                        name: item["name"].as_str().unwrap_or("").to_string(),
                        arguments,
                    });
                }
                "reasoning" => {
                    if let Some(parts) = item["summary"].as_array() {
                        let joined: String = parts
                            .iter()
                            .filter_map(|p| p["text"].as_str())
                            .collect::<Vec<_>>()
                            .join("");
                        if !joined.is_empty() {
                            reasoning = Some(joined);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    if text.is_empty() {
        if let Some(flat) = v["output_text"].as_str() {
            text = flat.to_string();
        }
    }
    let stop = if !tool_calls.is_empty() {
        StopReason::ToolUse
    } else if v["status"].as_str() == Some("incomplete")
        && v["incomplete_details"]["reason"].as_str() == Some("max_output_tokens")
    {
        StopReason::MaxTokens
    } else if refusal.is_some() {
        StopReason::Refusal
    } else {
        StopReason::EndTurn
    };
    // Both sides must be reported (or derivable from total):
    // an empty/partial usage object is unknown, not 0/0.
    let usage = v.get("usage").filter(|u| !u.is_null()).and_then(|u| {
        let total = u["total_tokens"].as_u64().map(|n| n as usize);
        let input = match (u["input_tokens"].as_u64(), total, u["output_tokens"].as_u64()) {
            (Some(i), _, _) => i as usize,
            (None, Some(t), Some(o)) => t.saturating_sub(o as usize),
            _ => return None,
        };
        let output = match (u["output_tokens"].as_u64(), total) {
            (Some(o), _) => o as usize,
            (None, Some(t)) => t.saturating_sub(input),
            _ => return None,
        };
        Some(
            Usage::new(input, output).with_cache(
                u["input_tokens_details"]["cached_tokens"].as_u64().unwrap_or(0) as usize,
                0,
            ),
        )
    });
    Ok(NormalizedResponse {
        id: v["id"].as_str().unwrap_or("").to_string(),
        model: v["model"].as_str().unwrap_or("").to_string(),
        text,
        refusal,
        reasoning,
        thinking: Vec::new(),
        tool_calls,
        stop,
        usage,
    })
}

/// Reassemble a Responses SSE stream (buffered path when a
/// Responses upstream streams despite `stream: false`, and the
/// streaming path's pre-commit JSON fallback). The terminal
/// `response.completed` object wins; deltas are the fallback.
pub fn reassemble_responses_stream(payload: &str) -> Result<NormalizedResponse, GatewayError> {
    let mut text = String::new();
    let mut completed: Option<Value> = None;
    for line in payload.lines() {
        let Some(data) = line.trim().strip_prefix("data:") else { continue };
        let data = data.trim();
        if data.is_empty() || data == "[DONE]" {
            continue;
        }
        let Ok(event) = serde_json::from_str::<Value>(data) else { continue };
        match event["type"].as_str().unwrap_or("") {
            "response.output_text.delta" => {
                text.push_str(event["delta"].as_str().unwrap_or(""));
            }
            "response.completed" | "response.incomplete" => {
                completed = Some(event["response"].clone());
            }
            "response.failed" | "error" => {
                let message = event["response"]["error"]["message"]
                    .as_str()
                    .or_else(|| event["message"].as_str())
                    .unwrap_or("responses upstream stream failed");
                return Err(GatewayError::upstream(
                    crate::errors::sanitize_message(message),
                ));
            }
            _ => {}
        }
    }
    if let Some(response) = completed {
        let mut parsed = parse_responses_response(&response)?;
        if parsed.text.is_empty() && !text.is_empty() {
            parsed.text = text;
        }
        return Ok(parsed);
    }
    if text.is_empty() {
        return Err(GatewayError::upstream(
            "responses upstream stream carried no output",
        ));
    }
    Ok(NormalizedResponse {
        id: String::new(),
        model: String::new(),
        text,
        refusal: None,
        reasoning: None,
        thinking: Vec::new(),
        tool_calls: Vec::new(),
        stop: StopReason::EndTurn,
        usage: None,
    })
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
            ProviderKind::Bedrock => {
                // SigV4 Authorization is computed per-request over
                // method/URL/body in lib.rs; the secret itself is
                // never sent as a header.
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
pub(crate) fn renamed(req: &NormalizedRequest) -> (Vec<crate::tools::ToolDef>, Vec<NormMessage>, Option<ToolChoice>, NameMap) {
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
    let prompt = meta["promptTokenCount"].as_u64()? as usize;
    // Completion must be reported or derivable from the total;
    // prompt-only metadata is partial, not completion=0.
    let completion = match (
        meta["candidatesTokenCount"].as_u64(),
        meta["thoughtsTokenCount"].as_u64(),
        meta["totalTokenCount"].as_u64(),
    ) {
        (Some(c), thoughts, _) => c as usize + thoughts.unwrap_or(0) as usize,
        (None, Some(t), _) => t as usize,
        (None, None, Some(total)) => (total as usize).saturating_sub(prompt),
        _ => return None,
    };
    let cached = meta["cachedContentTokenCount"].as_u64().unwrap_or(0) as usize;
    Some(Usage::new(prompt, completion).with_cache(cached, 0))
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
    /// Bedrock ConverseStream tool blocks in flight:
    /// contentBlockIndex -> (toolUseId, name, input fragments).
    bedrock_tools: std::collections::HashMap<usize, (String, String, String)>,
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
            bedrock_tools: std::collections::HashMap::new(),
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

    /// Responses upstream SSE -> OpenAI chunks (wave 18): text
    /// deltas stream incrementally, function calls emit once on
    /// their done event with complete arguments, the terminal
    /// completed/incomplete event supplies usage + stop exactly
    /// once, failed/error is one terminal error event.
    fn handle_responses_payload(&mut self, data: &str) {
        if self.finished {
            return;
        }
        if data.trim() == "[DONE]" {
            if self.saw_finish {
                let stop = self.pending_stop();
                self.finish_clean(&stop);
            } else {
                self.fail("upstream Responses stream ended before completion");
            }
            return;
        }
        let v: Value = match serde_json::from_str(data) {
            Ok(v) => v,
            Err(e) => {
                return self.fail(&format!("upstream stream chunk is not valid JSON: {e}"))
            }
        };
        match v["type"].as_str().unwrap_or("") {
            "response.output_text.delta" => {
                let delta = v["delta"].as_str().unwrap_or("").to_string();
                self.emit_delta(&delta, None, Vec::new());
            }
            "response.refusal.delta" => {
                let delta = v["delta"].as_str().unwrap_or("").to_string();
                if !delta.is_empty() {
                    self.ensure_started();
                    let frame = openai_chunk(
                        &self.id.clone(),
                        &self.model.clone(),
                        self.created,
                        json!({"refusal": delta}),
                        None,
                    );
                    self.emit(frame);
                }
            }
            "response.output_item.done" => {
                let item = &v["item"];
                if item["type"].as_str() == Some("function_call") {
                    let arguments: Value = item["arguments"]
                        .as_str()
                        .and_then(|a| serde_json::from_str(a).ok())
                        .unwrap_or_else(|| json!({}));
                    self.emit_delta("", None, vec![ToolCall {
                        id: item["call_id"]
                            .as_str()
                            .or_else(|| item["id"].as_str())
                            .unwrap_or("")
                            .to_string(),
                        name: item["name"].as_str().unwrap_or("").to_string(),
                        arguments,
                    }]);
                }
            }
            "response.completed" | "response.incomplete" => {
                match parse_responses_response(&v["response"]) {
                    Ok(parsed) => {
                        if parsed.usage.is_some() {
                            self.usage = parsed.usage;
                        }
                        self.saw_finish = true;
                        let stop = if self.tool_index > 0
                            && parsed.stop == StopReason::EndTurn
                        {
                            StopReason::ToolUse
                        } else {
                            parsed.stop
                        };
                        self.finish_clean(&stop);
                    }
                    Err(e) => self.fail(&e.message),
                }
            }
            "response.failed" | "error" => {
                let message = v["response"]["error"]["message"]
                    .as_str()
                    .or_else(|| v["message"].as_str())
                    .unwrap_or("responses upstream stream failed")
                    .to_string();
                self.fail(&message);
            }
            _ => {}
        }
    }

    /// Bedrock ConverseStream event -> OpenAI chunks (wave 19):
    /// text/reasoning deltas stream incrementally, tool calls emit
    /// once on contentBlockStop with complete input, messageStop
    /// is the terminal marker, metadata carries usage.
    fn handle_bedrock_frame(&mut self, frame: &crate::cloud::EventStreamFrame) {
        if self.finished {
            return;
        }
        if frame.message_type == "exception" || frame.event_type.contains("Exception") {
            let message = frame.payload["message"]
                .as_str()
                .unwrap_or("bedrock stream exception")
                .to_string();
            return self.fail(&message);
        }
        match frame.event_type.as_str() {
            "contentBlockStart" => {
                let index =
                    frame.payload["contentBlockIndex"].as_u64().unwrap_or(0) as usize;
                if let Some(tool_use) = frame.payload["start"].get("toolUse") {
                    self.bedrock_tools.insert(
                        index,
                        (
                            tool_use["toolUseId"].as_str().unwrap_or("").to_string(),
                            tool_use["name"].as_str().unwrap_or("").to_string(),
                            String::new(),
                        ),
                    );
                }
            }
            "contentBlockDelta" => {
                let delta = &frame.payload["delta"];
                let text = delta["text"].as_str().unwrap_or("").to_string();
                let reasoning = delta["reasoningContent"]["text"]
                    .as_str()
                    .map(str::to_string);
                if let Some(fragment) = delta["toolUse"]["input"].as_str() {
                    let index =
                        frame.payload["contentBlockIndex"].as_u64().unwrap_or(0) as usize;
                    if let Some(entry) = self.bedrock_tools.get_mut(&index) {
                        entry.2.push_str(fragment);
                    }
                }
                self.emit_delta(&text, reasoning.as_deref(), Vec::new());
            }
            "contentBlockStop" => {
                let index =
                    frame.payload["contentBlockIndex"].as_u64().unwrap_or(0) as usize;
                if let Some((id, name, input)) = self.bedrock_tools.remove(&index) {
                    let arguments: Value = serde_json::from_str(&input)
                        .ok()
                        .filter(|v: &Value| v.is_object())
                        .unwrap_or_else(|| json!({}));
                    self.emit_delta("", None, vec![ToolCall {
                        id: if id.is_empty() {
                            format!("call_{}", self.tool_index)
                        } else {
                            id
                        },
                        name,
                        arguments,
                    }]);
                }
            }
            "messageStop" => {
                self.saw_finish = true;
                let stop = match frame.payload["stopReason"].as_str().unwrap_or("end_turn") {
                    "max_tokens" => StopReason::MaxTokens,
                    "tool_use" => StopReason::ToolUse,
                    "content_filtered" | "guardrail_intervened" => StopReason::Refusal,
                    _ if self.tool_index > 0 => StopReason::ToolUse,
                    _ => StopReason::EndTurn,
                };
                // Usage arrives in the trailing metadata event;
                // hold the finish until EOF like Gemini.
                self.pending_stop_value = Some(stop);
            }
            "metadata" => {
                let u = &frame.payload["usage"];
                if let (Some(input), Some(output)) =
                    (u["inputTokens"].as_u64(), u["outputTokens"].as_u64())
                {
                    self.usage = Some(Usage::new(input as usize, output as usize));
                }
            }
            _ => {}
        }
    }

    fn pending_stop(&self) -> StopReason {
        self.pending_stop_value.clone().unwrap_or(StopReason::EndTurn)
    }

    fn handle_sse_payload(&mut self, data: &str) {
        match self.kind {
            ProviderKind::OpenAiResponses => self.handle_responses_payload(data),
            _ => self.handle_gemini_payload(data),
        }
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
                        self.handle_sse_payload(&data);
                    }
                } else if let Some(data) = line.strip_prefix("data:") {
                    self.sse_data
                        .push(data.strip_prefix(' ').unwrap_or(data).to_string());
                } else if line.starts_with('{') {
                    self.handle_sse_payload(line);
                }
                // event:/id:/retry:/comment lines carry no payload.
            }
        }
    }

    fn handle_eof(&mut self) {
        if self.finished {
            return;
        }
        if self.kind == ProviderKind::Bedrock {
            // Drain any complete frames still buffered at EOF.
            loop {
                if self.pending.is_empty() || self.finished {
                    break;
                }
                match crate::cloud::decode_event_stream_frame(&self.pending.clone()) {
                    Ok(Some((frame, consumed))) => {
                        self.pending.drain(..consumed);
                        self.handle_bedrock_frame(&frame);
                    }
                    Ok(None) => {
                        self.pending.clear();
                        if !self.saw_finish {
                            self.fail("truncated Bedrock event-stream frame");
                        }
                        break;
                    }
                    Err(e) => {
                        self.pending.clear();
                        self.fail(&e);
                        break;
                    }
                }
            }
            if self.finished {
                return;
            }
            if self.saw_finish {
                let stop = self.pending_stop();
                self.finish_clean(&stop);
            } else {
                self.fail("upstream Bedrock stream ended before messageStop");
            }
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
            self.handle_sse_payload(&data);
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
                ProviderKind::OpenAiResponses => {
                    "upstream Responses stream ended before completion"
                }
                ProviderKind::Bedrock => {
                    "upstream Bedrock stream ended before messageStop"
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
            // Bedrock ConverseStream is binary-framed, not lines.
            if self.kind == ProviderKind::Bedrock && !self.pending.is_empty() {
                match crate::cloud::decode_event_stream_frame(&self.pending.clone()) {
                    Ok(Some((frame, consumed))) => {
                        self.pending.drain(..consumed);
                        self.handle_bedrock_frame(&frame);
                        continue;
                    }
                    Ok(None) => {
                        if self.eof {
                            self.pending.clear();
                            self.fail("truncated Bedrock event-stream frame");
                            continue;
                        }
                    }
                    Err(e) => {
                        self.pending.clear();
                        self.fail(&e);
                        continue;
                    }
                }
            }
            // Split any complete lines already buffered first, so a
            // slow upstream still streams chunk by chunk.
            if self.kind != ProviderKind::Bedrock {
                if let Some(pos) = self.pending.iter().position(|b| *b == b'\n') {
                    let line: Vec<u8> = self.pending.drain(..=pos).collect();
                    let line = String::from_utf8_lossy(&line[..line.len() - 1]).into_owned();
                    self.handle_line(&line);
                    continue;
                }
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
