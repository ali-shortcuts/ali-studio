//! `/v1/embeddings` endpoint core (observability-runtime research §3.6,
//! ranked item 4): OpenAI-compatible embeddings routed through gateway
//! providers, including local servers (Ollama native `/api/embed`,
//! llama-server / LM Studio via their OpenAI-compatible
//! `/v1/embeddings`).
//!
//! Design rules, per project invariants:
//! * **Fail closed on capability.** A model serves embeddings only when
//!   it is explicitly registered in [`CapabilityRegistry`] as an
//!   embedding model. Models known only from chat providers are
//!   rejected with `embedding_not_supported` and the request is never
//!   sent upstream — an embedding request must never land on a
//!   chat-only (e.g. website) model. Unknown models are
//!   `model_not_found` (404), matching the chat path.
//! * **Translation, not blind passthrough.** The client request is
//!   parsed and validated once, rendered per upstream kind
//!   ([`EmbeddingRequest::render_openai_upstream`] /
//!   [`EmbeddingRequest::render_ollama_upstream`]), and the upstream
//!   reply is validated (count, consistent dimension, finite values,
//!   index permutation) before rendering the client shape. Upstreams
//!   are always asked for float vectors; `encoding_format: "base64"`
//!   is rendered locally (little-endian `f32`, the OpenAI wire form),
//!   so Ollama clients get base64 too. An upstream that nevertheless
//!   answers base64 strings is decoded.
//! * **`dimensions` is never silently honoured.** It is accepted only
//!   for models registered as truncation-capable (Matryoshka); the
//!   vector is truncated and re-normalised locally. Otherwise the
//!   request is rejected (400, `param: "dimensions"`).
//! * **Usage accounting shape.** [`EmbeddingUsage`] renders the OpenAI
//!   `{prompt_tokens, total_tokens}` object and converts to
//!   [`crate::streaming::Usage`] (completion = 0) so the existing
//!   rate-limiter / ledger recording can be reused unchanged. When an
//!   upstream reports no token count (Ollama without
//!   `prompt_eval_count`), usage is estimated from input length and
//!   flagged `estimated` on the outcome — never presented as reported.
//! * No input text is retained on the outcome or in errors beyond
//!   lengths; nothing here logs. Monitor wiring (kind `embedding`,
//!   input as length + fingerprint only) belongs to the HTTP layer.
//!
//! This module is transport-agnostic: [`dispatch`] takes a transport
//! closure that performs one upstream POST and returns status + JSON.
//! The HTTP layer supplies it from the existing provider machinery
//! (credential pool, breaker, `tls::http_or_https_request_with_headers`);
//! tests supply a real socket mock upstream.
//!
//! # Integration note (for the lane wiring HTTP routes)
//! 1. Build the registry once from config:
//!    `CapabilityRegistry::from_providers(&config.providers)` marks every
//!    configured provider model chat-capable; then
//!    `register_embedding(EmbeddingModel::ollama("ollama-local", "nomic-embed-text"))`
//!    (or `::openai(..)` for remote/llama-server) for each embedding
//!    model — this explicit step is the capability flag; until core
//!    config grows one, registration is the operator's declaration.
//!    [`UpstreamKind::detect`] can guess the kind from a base URL, but
//!    registration itself must stay explicit (fail closed).
//! 2. `GET /v1/models`: return `registry.models_json()` instead of the
//!    current `Gateway::models()` body — same rows plus a
//!    `capabilities: ["chat"|"embedding", …]` field (and
//!    `embedding_dimensions` when known).
//! 3. `POST /v1/embeddings`: parse JSON body, call
//!    [`handle_openai`] with a transport that POSTs `call.body` to
//!    `provider.base_url + call.path` with the pooled credential, and
//!    return `(status, json)`. Charge the per-key rate-limit bucket at
//!    ingress like chat; on success record
//!    `outcome.usage.to_streaming_usage()` via
//!    `RateLimiter::record_served` exactly once. Failover across
//!    providers serving the same embedding model is already handled
//!    inside [`dispatch`] (400/422 return immediately; 401/403/429/5xx
//!    and transport errors fail over) — if the HTTP layer also applies
//!    breaker/credential rotation, do it inside the transport closure
//!    per call so a provider is not double-charged.
//! 4. Monitor: record kind `embedding` with model, provider, batch
//!    size, input lengths/fingerprints and usage — never input text.

use crate::errors::{ErrorKind, GatewayError};
use crate::streaming::Usage;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use unified_core::ProviderConfig;

/// Default batch cap (inputs per request), research §3.6 local value.
pub const MAX_BATCH: usize = 256;
/// Per-input length cap in characters. Generous vs. common embedding
/// context windows (512–8192 tokens); the upstream still enforces its
/// own token limit and its error is surfaced/failover-classified.
pub const MAX_INPUT_CHARS: usize = 65_536;
/// Whole-request input cap in characters (bounds memory before routing).
pub const MAX_TOTAL_INPUT_CHARS: usize = 1_048_576;

// ---------------------------------------------------------------------
// Capability registry
// ---------------------------------------------------------------------

/// How an upstream serves embeddings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpstreamKind {
    /// OpenAI-compatible `POST /v1/embeddings` (remote providers,
    /// llama-server, LM Studio, Ollama's compat layer).
    OpenAi,
    /// Ollama native `POST /api/embed`.
    OllamaNative,
    /// Gemini native `POST /v1beta/models/{model}:batchEmbedContents`
    /// (wave 16; the model rides in the URL, so `path()` is only a
    /// marker and the transport builds the real endpoint).
    Gemini,
}

impl UpstreamKind {
    pub fn path(&self) -> &'static str {
        match self {
            UpstreamKind::OpenAi => "/v1/embeddings",
            UpstreamKind::OllamaNative => "/api/embed",
            UpstreamKind::Gemini => "/v1beta/models/{model}:batchEmbedContents",
        }
    }

    /// Best-effort kind guess from a provider base URL, for operator
    /// convenience when registering. Never used to grant capability:
    /// a model is embedding-capable only after explicit registration.
    pub fn detect(base_url: &str) -> UpstreamKind {
        let u = base_url.to_ascii_lowercase();
        if u.contains("ollama") || u.contains(":11434") {
            UpstreamKind::OllamaNative
        } else {
            UpstreamKind::OpenAi
        }
    }
}

/// One registered embedding model on one provider.
#[derive(Debug, Clone, PartialEq)]
pub struct EmbeddingModel {
    pub provider_id: String,
    pub model: String,
    pub kind: UpstreamKind,
    /// Native vector dimension when known; validated against upstream
    /// replies when set.
    pub dimensions: Option<usize>,
    /// True only for Matryoshka-style models where a shorter
    /// `dimensions` request may be served by truncation +
    /// re-normalisation. Default false: reject, never silently cut.
    pub supports_dimensions: bool,
    /// Per-provider batch cap (≤ [`MAX_BATCH`] unless raised here).
    pub max_batch: usize,
    /// Lower wins, mirroring provider priority ordering.
    pub priority: i32,
}

impl EmbeddingModel {
    pub fn openai(provider_id: impl Into<String>, model: impl Into<String>) -> Self {
        Self::new(provider_id, model, UpstreamKind::OpenAi)
    }
    pub fn ollama(provider_id: impl Into<String>, model: impl Into<String>) -> Self {
        Self::new(provider_id, model, UpstreamKind::OllamaNative)
    }
    pub fn gemini(provider_id: impl Into<String>, model: impl Into<String>) -> Self {
        Self::new(provider_id, model, UpstreamKind::Gemini)
    }
    pub fn new(
        provider_id: impl Into<String>,
        model: impl Into<String>,
        kind: UpstreamKind,
    ) -> Self {
        Self {
            provider_id: provider_id.into(),
            model: model.into(),
            kind,
            dimensions: None,
            supports_dimensions: false,
            max_batch: MAX_BATCH,
            priority: 100,
        }
    }
    pub fn with_dimensions(mut self, dimensions: usize, truncatable: bool) -> Self {
        self.dimensions = Some(dimensions);
        self.supports_dimensions = truncatable;
        self
    }
    pub fn with_priority(mut self, priority: i32) -> Self {
        self.priority = priority;
        self
    }
    pub fn with_max_batch(mut self, max_batch: usize) -> Self {
        self.max_batch = max_batch.max(1);
        self
    }
}

/// What a model can do, as advertised in `/v1/models`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ModelCapabilities {
    pub chat: bool,
    pub embedding: bool,
}

impl ModelCapabilities {
    pub fn as_list(&self) -> Vec<&'static str> {
        let mut v = Vec::new();
        if self.chat {
            v.push("chat");
        }
        if self.embedding {
            v.push("embedding");
        }
        v
    }
}

/// Model capability registry: chat models discovered from provider
/// config, embedding models only by explicit registration.
#[derive(Debug, Clone, Default)]
pub struct CapabilityRegistry {
    /// model -> provider ids serving it for chat (enabled providers).
    chat: BTreeMap<String, Vec<String>>,
    embedding: Vec<EmbeddingModel>,
}

impl CapabilityRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Every enabled provider's configured models are chat-capable.
    /// Nothing becomes embedding-capable here — fail closed.
    pub fn from_providers(providers: &[ProviderConfig]) -> Self {
        let mut reg = Self::new();
        for p in providers {
            if !p.enabled {
                continue;
            }
            for m in &p.models {
                reg.register_chat(&p.id, m);
            }
        }
        reg
    }

    pub fn register_chat(&mut self, provider_id: &str, model: &str) {
        let providers = self.chat.entry(model.to_string()).or_default();
        if !providers.iter().any(|p| p == provider_id) {
            providers.push(provider_id.to_string());
        }
    }

    /// Declare `entry.model` embedding-capable on its provider.
    /// Re-registering the same (provider, model) replaces the entry.
    pub fn register_embedding(&mut self, entry: EmbeddingModel) {
        self.embedding
            .retain(|e| !(e.provider_id == entry.provider_id && e.model == entry.model));
        self.embedding.push(entry);
    }

    pub fn capabilities(&self, model: &str) -> Option<ModelCapabilities> {
        let caps = ModelCapabilities {
            chat: self.chat.contains_key(model),
            embedding: self.embedding.iter().any(|e| e.model == model),
        };
        if caps.chat || caps.embedding {
            Some(caps)
        } else {
            None
        }
    }

    /// Embedding candidates for `model`, priority order (stable for
    /// equal priorities: registration order).
    pub fn embedding_candidates(&self, model: &str) -> Vec<&EmbeddingModel> {
        let mut v: Vec<&EmbeddingModel> =
            self.embedding.iter().filter(|e| e.model == model).collect();
        v.sort_by_key(|e| e.priority);
        v
    }

    /// `GET /v1/models` body: one row per (model, provider) like the
    /// existing gateway list, plus `capabilities` (and
    /// `embedding_dimensions` when registered). A model served for
    /// both chat and embedding by one provider is a single row with
    /// both capabilities. Rows are sorted by id, then provider.
    pub fn models_json(&self) -> Value {
        // (model, provider) -> (caps, dimensions)
        let mut rows: BTreeMap<(String, String), (ModelCapabilities, Option<usize>)> =
            BTreeMap::new();
        for (model, providers) in &self.chat {
            for p in providers {
                rows.entry((model.clone(), p.clone()))
                    .or_default()
                    .0
                    .chat = true;
            }
        }
        for e in &self.embedding {
            let row = rows
                .entry((e.model.clone(), e.provider_id.clone()))
                .or_default();
            row.0.embedding = true;
            if e.dimensions.is_some() {
                row.1 = e.dimensions;
            }
        }
        let data: Vec<Value> = rows
            .into_iter()
            .map(|((model, provider), (caps, dims))| {
                let mut row = json!({
                    "id": model,
                    "object": "model",
                    "owned_by": provider,
                    "capabilities": caps.as_list(),
                });
                if let Some(d) = dims {
                    row["embedding_dimensions"] = json!(d);
                }
                row
            })
            .collect();
        json!({ "object": "list", "data": data })
    }
}

// ---------------------------------------------------------------------
// Request
// ---------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EncodingFormat {
    #[default]
    Float,
    Base64,
}

/// Validated OpenAI-shaped embeddings request.
#[derive(Debug, Clone, PartialEq)]
pub struct EmbeddingRequest {
    pub model: String,
    pub inputs: Vec<String>,
    pub encoding_format: EncodingFormat,
    pub dimensions: Option<usize>,
    pub user: Option<String>,
}

impl EmbeddingRequest {
    /// Parse `{model, input: string|string[], encoding_format?,
    /// dimensions?, user?}`. Token-array inputs (OpenAI's
    /// `int[]`/`int[][]` forms) are rejected explicitly: they cannot
    /// be translated to Ollama and silently re-tokenising would lie.
    pub fn parse(body: &Value) -> Result<Self, GatewayError> {
        let model = body["model"]
            .as_str()
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .ok_or_else(|| GatewayError::invalid("model", "model is required"))?
            .to_string();

        let inputs: Vec<String> = match &body["input"] {
            Value::String(s) => vec![s.clone()],
            Value::Array(items) => {
                let mut out = Vec::with_capacity(items.len());
                for (i, item) in items.iter().enumerate() {
                    match item.as_str() {
                        Some(s) => out.push(s.to_string()),
                        None => {
                            return Err(GatewayError::invalid(
                                &format!("input[{i}]"),
                                "input entries must be strings; token-array inputs are not supported",
                            ))
                        }
                    }
                }
                out
            }
            _ => {
                return Err(GatewayError::invalid(
                    "input",
                    "input is required and must be a string or array of strings",
                ))
            }
        };
        if inputs.is_empty() {
            return Err(GatewayError::invalid("input", "input must not be empty"));
        }
        if inputs.len() > MAX_BATCH {
            return Err(GatewayError::too_large(
                "input",
                format!("batch of {} exceeds the {MAX_BATCH}-input limit", inputs.len()),
            ));
        }
        let mut total_chars = 0usize;
        for (i, s) in inputs.iter().enumerate() {
            let chars = s.chars().count();
            if chars == 0 {
                return Err(GatewayError::invalid(
                    &format!("input[{i}]"),
                    "input entries must not be empty",
                ));
            }
            if chars > MAX_INPUT_CHARS {
                return Err(GatewayError::too_large(
                    &format!("input[{i}]"),
                    format!("input entry of {chars} characters exceeds the {MAX_INPUT_CHARS}-character limit"),
                ));
            }
            total_chars += chars;
        }
        if total_chars > MAX_TOTAL_INPUT_CHARS {
            return Err(GatewayError::too_large(
                "input",
                format!("total input of {total_chars} characters exceeds the {MAX_TOTAL_INPUT_CHARS}-character limit"),
            ));
        }

        let encoding_format = match body.get("encoding_format") {
            None | Some(Value::Null) => EncodingFormat::Float,
            Some(Value::String(s)) if s == "float" => EncodingFormat::Float,
            Some(Value::String(s)) if s == "base64" => EncodingFormat::Base64,
            _ => {
                return Err(GatewayError::invalid(
                    "encoding_format",
                    "encoding_format must be \"float\" or \"base64\"",
                ))
            }
        };

        let dimensions = match body.get("dimensions") {
            None | Some(Value::Null) => None,
            Some(v) => match v.as_u64() {
                Some(d) if d >= 1 && d <= 65_536 => Some(d as usize),
                _ => {
                    return Err(GatewayError::invalid(
                        "dimensions",
                        "dimensions must be a positive integer",
                    ))
                }
            },
        };

        let user = match body.get("user") {
            None | Some(Value::Null) => None,
            Some(Value::String(u)) => Some(u.clone()),
            Some(_) => {
                return Err(GatewayError::invalid("user", "user must be a string"))
            }
        };
        Ok(Self { model, inputs, encoding_format, dimensions, user })
    }

    /// OpenAI-compatible upstream body. Always float upstream (base64
    /// is rendered locally); `dimensions` is forwarded only when the
    /// registered model is truncation-capable — the caller checks
    /// that before dispatch, and local truncation still applies if
    /// the upstream returns full-length vectors.
    pub fn render_openai_upstream(&self) -> Value {
        let mut v = json!({
            "model": self.model,
            "input": self.inputs,
            "encoding_format": "float",
        });
        if let Some(d) = self.dimensions {
            v["dimensions"] = json!(d);
        }
        if let Some(u) = &self.user {
            v["user"] = json!(u);
        }
        v
    }

    /// Ollama native `/api/embed` body. `truncate: false` so an
    /// over-long input errors instead of being silently cut.
    /// `dimensions` is not forwarded (support varies by Ollama
    /// version); truncation happens locally after validation.
    pub fn render_ollama_upstream(&self) -> Value {
        json!({
            "model": self.model,
            "input": self.inputs,
            "truncate": false,
        })
    }

    /// Gemini `batchEmbedContents` body. `outputDimensionality` is
    /// forwarded only when the caller asked for `dimensions` (the
    /// registry already gated that on truncation support; Gemini
    /// truncates natively, local re-normalisation still applies).
    pub fn render_gemini_upstream(&self) -> Value {
        let model = self.model.strip_prefix("models/").unwrap_or(&self.model);
        let requests: Vec<Value> = self
            .inputs
            .iter()
            .map(|input| {
                let mut row = json!({
                    "model": format!("models/{model}"),
                    "content": {"parts": [{"text": input}]},
                });
                if let Some(d) = self.dimensions {
                    row["outputDimensionality"] = json!(d);
                }
                row
            })
            .collect();
        json!({"requests": requests})
    }

    pub fn render_upstream(&self, kind: UpstreamKind) -> Value {
        match kind {
            UpstreamKind::OpenAi => self.render_openai_upstream(),
            UpstreamKind::OllamaNative => self.render_ollama_upstream(),
            UpstreamKind::Gemini => self.render_gemini_upstream(),
        }
    }

    /// Rough token estimate for usage when the upstream reports none:
    /// ~4 chars/token, at least 1 per input. Flagged as estimated.
    pub fn estimated_prompt_tokens(&self) -> usize {
        self.inputs
            .iter()
            .map(|s| (s.chars().count().div_ceil(4)).max(1))
            .sum()
    }
}

// ---------------------------------------------------------------------
// Usage + outcome
// ---------------------------------------------------------------------

/// Embeddings usage accounting shape (OpenAI wire form plus an
/// honesty flag for locally estimated counts).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmbeddingUsage {
    pub prompt_tokens: usize,
    pub total_tokens: usize,
    /// True when `prompt_tokens` was estimated locally because the
    /// upstream reported no count. Not part of the wire shape.
    pub estimated: bool,
}

impl EmbeddingUsage {
    pub fn reported(prompt_tokens: usize) -> Self {
        Self { prompt_tokens, total_tokens: prompt_tokens, estimated: false }
    }
    pub fn estimated(prompt_tokens: usize) -> Self {
        Self { prompt_tokens, total_tokens: prompt_tokens, estimated: true }
    }
    pub fn to_json(&self) -> Value {
        json!({
            "prompt_tokens": self.prompt_tokens,
            "total_tokens": self.total_tokens,
        })
    }
    /// Reuse the chat accounting path: prompt tokens only.
    pub fn to_streaming_usage(&self) -> Usage {
        Usage::new(self.prompt_tokens, 0)
    }
}

/// One served embeddings request.
#[derive(Debug, Clone, PartialEq)]
pub struct EmbeddingOutcome {
    pub model: String,
    pub provider_id: String,
    pub vectors: Vec<Vec<f32>>,
    pub usage: EmbeddingUsage,
}

impl EmbeddingOutcome {
    pub fn dimensions(&self) -> usize {
        self.vectors.first().map_or(0, Vec::len)
    }

    /// OpenAI client shape, order preserved by `index`.
    pub fn render_client(&self, format: EncodingFormat) -> Value {
        let data: Vec<Value> = self
            .vectors
            .iter()
            .enumerate()
            .map(|(index, v)| {
                let embedding = match format {
                    EncodingFormat::Float => {
                        Value::Array(v.iter().map(|x| json!(x)).collect())
                    }
                    EncodingFormat::Base64 => Value::String(encode_base64_f32(v)),
                };
                json!({ "object": "embedding", "index": index, "embedding": embedding })
            })
            .collect();
        json!({
            "object": "list",
            "data": data,
            "model": self.model,
            "usage": self.usage.to_json(),
        })
    }

    /// Ledger/monitor fields: counts and shapes only, never input text.
    pub fn accounting_json(&self) -> Value {
        json!({
            "kind": "embedding",
            "model": self.model,
            "provider": self.provider_id,
            "batch": self.vectors.len(),
            "dimensions": self.dimensions(),
            "prompt_tokens": self.usage.prompt_tokens,
            "total_tokens": self.usage.total_tokens,
            "usage_estimated": self.usage.estimated,
        })
    }
}

// ---------------------------------------------------------------------
// Upstream response parsing
// ---------------------------------------------------------------------

fn upstream_err(message: impl Into<String>) -> GatewayError {
    GatewayError::upstream(message)
}

fn parse_vector(v: &Value) -> Result<Vec<f32>, GatewayError> {
    match v {
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let x = item.as_f64().ok_or_else(|| {
                    upstream_err("upstream embedding contains a non-numeric value")
                })?;
                // Finite in f64 is not enough: 1e300 becomes inf as
                // f32 and would render as JSON null downstream.
                if !x.is_finite() || !(x as f32).is_finite() {
                    return Err(upstream_err("upstream embedding contains a non-finite value"));
                }
                out.push(x as f32);
            }
            Ok(out)
        }
        // Some OpenAI-compatible servers answer base64 despite a float
        // request; decode rather than fail.
        Value::String(s) => decode_base64_f32(s)
            .filter(|v| v.iter().all(|x| x.is_finite()))
            .ok_or_else(|| {
                upstream_err("upstream embedding is not valid finite base64 f32 data")
            }),
        _ => Err(upstream_err("upstream embedding has an unexpected shape")),
    }
}

/// Validate count / consistent non-empty dimension / registered
/// dimension, then apply a requested truncation (re-normalised).
fn finish_vectors(
    mut vectors: Vec<Vec<f32>>,
    expected: usize,
    entry: &EmbeddingModel,
    requested_dimensions: Option<usize>,
) -> Result<Vec<Vec<f32>>, GatewayError> {
    if vectors.len() != expected {
        return Err(upstream_err(format!(
            "upstream returned {} embeddings for {expected} inputs",
            vectors.len()
        )));
    }
    let dim = vectors.first().map_or(0, Vec::len);
    if dim == 0 {
        return Err(upstream_err("upstream returned an empty embedding vector"));
    }
    if vectors.iter().any(|v| v.len() != dim) {
        return Err(upstream_err("upstream returned embeddings with inconsistent dimensions"));
    }
    // A registered native dimension bounds every answer: without a
    // truncation request the answer must be exactly native; with one
    // it may be native (truncated locally) or exactly the requested
    // shorter length (truncated upstream) — never longer than
    // native, which would mean a different model answered.
    if let Some(native) = entry.dimensions {
        let ok = match requested_dimensions {
            None => dim == native,
            Some(want) => want <= native && (dim == native || dim == want),
        };
        if !ok {
            return Err(upstream_err(format!(
                "upstream returned {dim}-dimension embeddings; model {} is registered as {native}",
                entry.model
            )));
        }
    }
    if let Some(want) = requested_dimensions {
        if dim < want {
            return Err(upstream_err(format!(
                "upstream returned {dim}-dimension embeddings, shorter than the requested {want}"
            )));
        }
        if dim > want {
            for v in &mut vectors {
                v.truncate(want);
                // f64 norm: f32 squares overflow to inf for large
                // components and the division silently zeroed the
                // whole vector.
                let norm = v
                    .iter()
                    .map(|x| (*x as f64) * (*x as f64))
                    .sum::<f64>()
                    .sqrt();
                if norm == 0.0 || !norm.is_finite() {
                    return Err(upstream_err(
                        "truncated embedding has zero norm and cannot be re-normalised",
                    ));
                }
                for x in v.iter_mut() {
                    *x = (*x as f64 / norm) as f32;
                }
            }
        }
    }
    Ok(vectors)
}

/// Parse an OpenAI-compatible `/v1/embeddings` reply. `data` entries
/// are reordered by `index`; indices must be a permutation of
/// `0..inputs`.
pub fn parse_openai_response(
    body: &Value,
    req: &EmbeddingRequest,
    entry: &EmbeddingModel,
) -> Result<EmbeddingOutcome, GatewayError> {
    let data = body["data"]
        .as_array()
        .ok_or_else(|| upstream_err("upstream embeddings reply has no data array"))?;
    let mut slots: Vec<Option<Vec<f32>>> = (0..req.inputs.len()).map(|_| None).collect();
    for item in data {
        let index = item["index"].as_u64().ok_or_else(|| {
            upstream_err("upstream embedding entry has no index")
        })? as usize;
        if index >= slots.len() || slots[index].is_some() {
            return Err(upstream_err("upstream embedding indices are not a permutation of the inputs"));
        }
        slots[index] = Some(parse_vector(&item["embedding"])?);
    }
    let vectors: Vec<Vec<f32>> = slots
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| upstream_err("upstream embeddings reply is missing entries"))?;
    let vectors = finish_vectors(vectors, req.inputs.len(), entry, req.dimensions)?;
    let usage = match body["usage"]["prompt_tokens"].as_u64() {
        Some(n) => EmbeddingUsage::reported(n as usize),
        None => EmbeddingUsage::estimated(req.estimated_prompt_tokens()),
    };
    Ok(EmbeddingOutcome {
        model: req.model.clone(),
        provider_id: entry.provider_id.clone(),
        vectors,
        usage,
    })
}

/// Parse an Ollama native `/api/embed` reply:
/// `{model, embeddings: [[…], …], prompt_eval_count?, …}` in input
/// order. Older single-vector `/api/embeddings` shape
/// (`{embedding: […]}`) is also accepted for a one-input batch.
pub fn parse_ollama_response(
    body: &Value,
    req: &EmbeddingRequest,
    entry: &EmbeddingModel,
) -> Result<EmbeddingOutcome, GatewayError> {
    let vectors: Vec<Vec<f32>> = if let Some(items) = body["embeddings"].as_array() {
        items.iter().map(parse_vector).collect::<Result<_, _>>()?
    } else if req.inputs.len() == 1 && !body["embedding"].is_null() {
        vec![parse_vector(&body["embedding"])?]
    } else {
        return Err(upstream_err("Ollama embeddings reply has no embeddings array"));
    };
    let vectors = finish_vectors(vectors, req.inputs.len(), entry, req.dimensions)?;
    let usage = match body["prompt_eval_count"].as_u64() {
        Some(n) => EmbeddingUsage::reported(n as usize),
        None => EmbeddingUsage::estimated(req.estimated_prompt_tokens()),
    };
    Ok(EmbeddingOutcome {
        model: req.model.clone(),
        provider_id: entry.provider_id.clone(),
        vectors,
        usage,
    })
}

/// Parse a Gemini `batchEmbedContents` reply:
/// `{embeddings: [{values: […]}, …]}` in input order. Gemini reports
/// no token usage here, so usage is honestly flagged estimated.
pub fn parse_gemini_response(
    body: &Value,
    req: &EmbeddingRequest,
    entry: &EmbeddingModel,
) -> Result<EmbeddingOutcome, GatewayError> {
    let items = body["embeddings"]
        .as_array()
        .ok_or_else(|| upstream_err("Gemini embeddings reply has no embeddings array"))?;
    let vectors: Vec<Vec<f32>> = items
        .iter()
        .map(|item| parse_vector(&item["values"]))
        .collect::<Result<_, _>>()?;
    let vectors = finish_vectors(vectors, req.inputs.len(), entry, req.dimensions)?;
    Ok(EmbeddingOutcome {
        model: req.model.clone(),
        provider_id: entry.provider_id.clone(),
        vectors,
        usage: EmbeddingUsage::estimated(req.estimated_prompt_tokens()),
    })
}

pub fn parse_upstream_response(
    body: &Value,
    req: &EmbeddingRequest,
    entry: &EmbeddingModel,
) -> Result<EmbeddingOutcome, GatewayError> {
    match entry.kind {
        UpstreamKind::OpenAi => parse_openai_response(body, req, entry),
        UpstreamKind::OllamaNative => parse_ollama_response(body, req, entry),
        UpstreamKind::Gemini => parse_gemini_response(body, req, entry),
    }
}

// ---------------------------------------------------------------------
// Dispatch (capability routing + failover over a transport closure)
// ---------------------------------------------------------------------

/// One upstream POST the transport must perform.
#[derive(Debug, Clone, PartialEq)]
pub struct UpstreamCall {
    pub provider_id: String,
    pub model: String,
    pub kind: UpstreamKind,
    /// Path appended to the provider base URL (`/v1/embeddings` or
    /// `/api/embed`).
    pub path: &'static str,
    pub body: Value,
}

/// Transport result: HTTP status + parsed JSON body (an empty object
/// when the upstream body was not JSON — status still classifies).
#[derive(Debug, Clone, PartialEq)]
pub struct UpstreamReply {
    pub status: u16,
    pub body: Value,
    /// Upstream `Retry-After` (seconds) when the transport
    /// captured one; preserved to the client on 429/overloaded
    /// instead of being dropped at this boundary.
    pub retry_after_secs: Option<u64>,
}

/// Route one embeddings request body through the registry.
///
/// Fail-closed order: parse/validate → unknown model 404 → known
/// chat-only model 400 `embedding_not_supported` (transport never
/// called) → candidate filtering (`dimensions` support, per-provider
/// batch cap) → attempts in priority order. 400/422 upstream replies
/// return immediately (malformed request; another provider would say
/// the same); 401/403/429/5xx, transport errors and malformed 200
/// replies fail over to the next candidate. The last error wins when
/// nothing serves, mirroring the chat path.
pub fn dispatch(
    registry: &CapabilityRegistry,
    body: &Value,
    transport: &mut dyn FnMut(&UpstreamCall) -> Result<UpstreamReply, GatewayError>,
) -> Result<EmbeddingOutcome, GatewayError> {
    let req = EmbeddingRequest::parse(body)?;
    let caps = registry
        .capabilities(&req.model)
        .ok_or_else(|| GatewayError::model_not_found(&req.model))?;
    if !caps.embedding {
        let mut e = GatewayError::new(
            ErrorKind::InvalidRequest,
            format!(
                "model {} does not support embeddings (chat-only); register an embedding model for it or choose an embedding-capable model",
                req.model
            ),
        );
        e.param = Some("model".into());
        e.code = Some("embedding_not_supported".into());
        return Err(e);
    }

    let candidates = registry.embedding_candidates(&req.model);
    let usable: Vec<&EmbeddingModel> = candidates
        .iter()
        .copied()
        .filter(|e| req.dimensions.is_none() || e.supports_dimensions)
        .filter(|e| req.inputs.len() <= e.max_batch)
        .collect();
    if usable.is_empty() {
        if req.dimensions.is_some()
            && candidates.iter().all(|e| !e.supports_dimensions)
        {
            return Err(GatewayError::invalid(
                "dimensions",
                format!(
                    "model {} does not support the dimensions parameter; omit it to get native-length embeddings",
                    req.model
                ),
            ));
        }
        let cap = candidates.iter().map(|e| e.max_batch).max().unwrap_or(0);
        return Err(GatewayError::too_large(
            "input",
            format!(
                "batch of {} exceeds the largest provider batch cap ({cap}) for model {}",
                req.inputs.len(),
                req.model
            ),
        ));
    }

    let mut last_err: Option<GatewayError> = None;
    // When every attempt is 429-class, the client gets 429 with
    // the earliest Retry-After any provider asked for (retrying
    // then can succeed via that provider), never a later
    // provider's longer wait or a flattened 502.
    let mut earliest_429: Option<GatewayError> = None;
    let mut saw_non_429_failure = false;
    for entry in usable {
        let call = UpstreamCall {
            provider_id: entry.provider_id.clone(),
            model: entry.model.clone(),
            kind: entry.kind,
            path: entry.kind.path(),
            body: req.render_upstream(entry.kind),
        };
        match transport(&call) {
            Ok(reply) if reply.status == 200 => {
                match parse_upstream_response(&reply.body, &req, entry) {
                    Ok(outcome) => return Ok(outcome),
                    Err(e) => {
                        saw_non_429_failure = true;
                        last_err = Some(e);
                    }
                }
            }
            Ok(reply) => {
                let err = GatewayError::from_upstream_body(
                    reply.status,
                    &reply.body.to_string(),
                    reply.retry_after_secs,
                );
                // Wave 20: only a genuinely caller-caused 400/422
                // returns immediately; semantic auth/quota/server
                // faults carried on 400 (Gemini API_KEY_INVALID)
                // fail over to the next embedding provider.
                if matches!(reply.status, 400 | 422)
                    && matches!(err.kind, crate::errors::ErrorKind::InvalidRequest
                                | crate::errors::ErrorKind::ContextTooLong)
                {
                    return Err(err);
                }
                if matches!(
                    err.kind,
                    crate::errors::ErrorKind::RateLimited
                        | crate::errors::ErrorKind::QuotaExceeded
                ) {
                    let keep = match &earliest_429 {
                        None => true,
                        Some(prev) => {
                            err.retry_after_secs.unwrap_or(u64::MAX)
                                < prev.retry_after_secs.unwrap_or(u64::MAX)
                        }
                    };
                    if keep {
                        earliest_429 = Some(err.clone());
                    }
                } else {
                    saw_non_429_failure = true;
                }
                last_err = Some(err);
            }
            Err(e) => {
                if matches!(
                    e.kind,
                    crate::errors::ErrorKind::RateLimited
                        | crate::errors::ErrorKind::QuotaExceeded
                ) {
                    let keep = match &earliest_429 {
                        None => true,
                        Some(prev) => {
                            e.retry_after_secs.unwrap_or(u64::MAX)
                                < prev.retry_after_secs.unwrap_or(u64::MAX)
                        }
                    };
                    if keep {
                        earliest_429 = Some(e.clone());
                    }
                } else {
                    saw_non_429_failure = true;
                }
                last_err = Some(e);
            }
        }
    }
    if !saw_non_429_failure {
        if let Some(e) = earliest_429 {
            return Err(e);
        }
    }
    Err(last_err.unwrap_or_else(|| {
        GatewayError::upstream("no embedding provider could serve the request")
    }))
}

/// Route-ready handler: `(status, OpenAI-shaped JSON)` for
/// `POST /v1/embeddings`.
pub fn handle_openai(
    registry: &CapabilityRegistry,
    body: &Value,
    transport: &mut dyn FnMut(&UpstreamCall) -> Result<UpstreamReply, GatewayError>,
) -> (u16, Value) {
    // encoding_format is needed for rendering; parse errors are
    // reproduced by dispatch, so a failed pre-parse just defaults.
    let format = EmbeddingRequest::parse(body)
        .map(|r| r.encoding_format)
        .unwrap_or_default();
    match dispatch(registry, body, transport) {
        Ok(outcome) => (200, outcome.render_client(format)),
        Err(e) => e.render("openai"),
    }
}

// ---------------------------------------------------------------------
// base64 (hand-rolled; no new dependency for one wire format)
// ---------------------------------------------------------------------

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn encode_base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { B64[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { B64[n as usize & 63] as char } else { '=' });
    }
    out
}

fn decode_base64(s: &str) -> Option<Vec<u8>> {
    let bytes: Vec<u8> = s.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if bytes.len() % 4 != 0 {
        return None;
    }
    let val = |b: u8| -> Option<u32> {
        match b {
            b'A'..=b'Z' => Some((b - b'A') as u32),
            b'a'..=b'z' => Some((b - b'a' + 26) as u32),
            b'0'..=b'9' => Some((b - b'0' + 52) as u32),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for (i, chunk) in bytes.chunks(4).enumerate() {
        let last = (i + 1) * 4 == bytes.len();
        let pad = chunk.iter().filter(|&&b| b == b'=').count();
        if pad > 0 && (!last || pad > 2) {
            return None;
        }
        let mut n: u32 = 0;
        for &b in chunk {
            n = (n << 6) | if b == b'=' { 0 } else { val(b)? };
        }
        out.push((n >> 16) as u8);
        if pad < 2 {
            out.push((n >> 8) as u8);
        }
        if pad < 1 {
            out.push(n as u8);
        }
    }
    Some(out)
}

/// OpenAI base64 embedding form: little-endian `f32` bytes.
pub fn encode_base64_f32(vector: &[f32]) -> String {
    let mut bytes = Vec::with_capacity(vector.len() * 4);
    for x in vector {
        bytes.extend_from_slice(&x.to_le_bytes());
    }
    encode_base64(&bytes)
}

pub fn decode_base64_f32(s: &str) -> Option<Vec<f32>> {
    let bytes = decode_base64(s)?;
    if bytes.is_empty() || bytes.len() % 4 != 0 {
        return None;
    }
    Some(
        bytes
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::mpsc;

    fn provider(id: &str, models: &[&str]) -> ProviderConfig {
        ProviderConfig {
            id: id.into(),
            kind: "openai".into(),
            base_url: "http://127.0.0.1:9".into(),
            api_key_env: None,
            models: models.iter().map(|m| m.to_string()).collect(),
            priority: 100,
            enabled: true,
        }
    }

    fn registry() -> CapabilityRegistry {
        let mut reg = CapabilityRegistry::from_providers(&[
            provider("remote", &["gpt-chat", "text-embed-3"]),
            provider("ollama-local", &["llama-chat"]),
        ]);
        reg.register_embedding(
            EmbeddingModel::openai("remote", "text-embed-3")
                .with_dimensions(3, true)
                .with_priority(10),
        );
        reg.register_embedding(
            EmbeddingModel::ollama("ollama-local", "nomic-embed-text")
                .with_dimensions(3, false)
                .with_priority(20),
        );
        reg
    }

    #[test]
    fn parse_single_batch_and_rejections() {
        let r = EmbeddingRequest::parse(&json!({"model":"m","input":"salam"})).unwrap();
        assert_eq!(r.inputs, vec!["salam"]);
        let r = EmbeddingRequest::parse(
            &json!({"model":"m","input":["a","b"],"encoding_format":"base64","dimensions":2}),
        )
        .unwrap();
        assert_eq!(r.inputs.len(), 2);
        assert_eq!(r.encoding_format, EncodingFormat::Base64);
        assert_eq!(r.dimensions, Some(2));

        for (body, param) in [
            (json!({"input":"x"}), "model"),
            (json!({"model":"m"}), "input"),
            (json!({"model":"m","input":[]}), "input"),
            (json!({"model":"m","input":["ok",""]}), "input[1]"),
            (json!({"model":"m","input":[[1,2,3]]}), "input[0]"),
            (json!({"model":"m","input":"x","encoding_format":"hex"}), "encoding_format"),
            (json!({"model":"m","input":"x","dimensions":0}), "dimensions"),
        ] {
            let e = EmbeddingRequest::parse(&body).unwrap_err();
            assert_eq!(e.param.as_deref(), Some(param), "{body}");
            assert_eq!(e.openai_status(), 400);
        }
        let big: Vec<String> = (0..=MAX_BATCH).map(|i| i.to_string()).collect();
        let e = EmbeddingRequest::parse(&json!({"model":"m","input":big})).unwrap_err();
        assert_eq!(e.openai_status(), 413);
    }

    #[test]
    fn upstream_renders_openai_and_ollama() {
        let r = EmbeddingRequest::parse(
            &json!({"model":"m","input":["a","b"],"encoding_format":"base64","user":"u1"}),
        )
        .unwrap();
        // Always float upstream; base64 rendered locally.
        assert_eq!(
            r.render_openai_upstream(),
            json!({"model":"m","input":["a","b"],"encoding_format":"float","user":"u1"})
        );
        assert_eq!(
            r.render_ollama_upstream(),
            json!({"model":"m","input":["a","b"],"truncate":false})
        );
        assert_eq!(UpstreamKind::detect("http://localhost:11434"), UpstreamKind::OllamaNative);
        assert_eq!(UpstreamKind::detect("http://localhost:8080/v1"), UpstreamKind::OpenAi);
    }

    #[test]
    fn models_json_advertises_capabilities() {
        let v = registry().models_json();
        let rows = v["data"].as_array().unwrap();
        let find = |id: &str| rows.iter().find(|r| r["id"] == id).unwrap().clone();
        assert_eq!(find("gpt-chat")["capabilities"], json!(["chat"]));
        assert_eq!(find("text-embed-3")["capabilities"], json!(["chat", "embedding"]));
        assert_eq!(find("text-embed-3")["embedding_dimensions"], json!(3));
        assert_eq!(find("nomic-embed-text")["capabilities"], json!(["embedding"]));
        assert_eq!(find("nomic-embed-text")["owned_by"], json!("ollama-local"));
    }

    #[test]
    fn chat_only_and_unknown_models_fail_closed_without_upstream_call() {
        let reg = registry();
        let mut calls = 0;
        let mut transport = |_: &UpstreamCall| {
            calls += 1;
            Ok(UpstreamReply { status: 200, body: json!({}), retry_after_secs: None })
        };
        let e = dispatch(&reg, &json!({"model":"gpt-chat","input":"x"}), &mut transport)
            .unwrap_err();
        assert_eq!(e.code.as_deref(), Some("embedding_not_supported"));
        assert_eq!(e.openai_status(), 400);
        let e = dispatch(&reg, &json!({"model":"nope","input":"x"}), &mut transport)
            .unwrap_err();
        assert_eq!(e.code.as_deref(), Some("model_not_found"));
        assert_eq!(e.openai_status(), 404);
        assert_eq!(calls, 0, "fail-closed: transport must never be called");
    }

    #[test]
    fn dimensions_rejected_when_model_not_truncatable() {
        let reg = registry();
        let mut transport = |_: &UpstreamCall| {
            panic!("must not call upstream for unsupported dimensions")
        };
        let e = dispatch(
            &reg,
            &json!({"model":"nomic-embed-text","input":"x","dimensions":2}),
            &mut transport,
        )
        .unwrap_err();
        assert_eq!(e.param.as_deref(), Some("dimensions"));
    }

    #[test]
    fn openai_reply_reordered_by_index_and_usage_accounted() {
        let reg = registry();
        let mut transport = |call: &UpstreamCall| {
            assert_eq!(call.path, "/v1/embeddings");
            assert_eq!(call.provider_id, "remote");
            Ok(UpstreamReply {
                status: 200,
                retry_after_secs: None,
                body: json!({
                    "object":"list","model":"text-embed-3",
                    "data":[
                        {"object":"embedding","index":1,"embedding":[0.0,1.0,0.0]},
                        {"object":"embedding","index":0,"embedding":[1.0,0.0,0.0]}
                    ],
                    "usage":{"prompt_tokens":7,"total_tokens":7}
                }),
            })
        };
        let out = dispatch(
            &reg,
            &json!({"model":"text-embed-3","input":["first","second"]}),
            &mut transport,
        )
        .unwrap();
        assert_eq!(out.vectors[0], vec![1.0, 0.0, 0.0]);
        assert_eq!(out.vectors[1], vec![0.0, 1.0, 0.0]);
        assert_eq!(out.usage, EmbeddingUsage::reported(7));
        assert_eq!(out.usage.to_json(), json!({"prompt_tokens":7,"total_tokens":7}));
        assert_eq!(out.usage.to_streaming_usage().prompt_tokens, 7);
        assert_eq!(out.usage.to_streaming_usage().completion_tokens, 0);
        assert_eq!(out.accounting_json()["batch"], json!(2));
        let client = out.render_client(EncodingFormat::Float);
        assert_eq!(client["data"][0]["index"], json!(0));
        assert_eq!(client["usage"]["total_tokens"], json!(7));
    }

    #[test]
    fn ollama_reply_translated_with_estimated_usage_and_base64_client() {
        let reg = registry();
        let mut seen_path = String::new();
        let mut seen_body = Value::Null;
        let (status, client) = {
            let mut transport = |call: &UpstreamCall| {
                seen_path = call.path.to_string();
                seen_body = call.body.clone();
                Ok(UpstreamReply {
                    status: 200,
                    retry_after_secs: None,
                    body: json!({"model":"nomic-embed-text",
                                 "embeddings":[[0.6,0.8,0.0]]}),
                })
            };
            handle_openai(
                &reg,
                &json!({"model":"nomic-embed-text","input":"salam donya",
                        "encoding_format":"base64"}),
                &mut transport,
            )
        };
        assert_eq!(status, 200);
        assert_eq!(seen_path, "/api/embed");
        assert_eq!(seen_body["truncate"], json!(false));
        let encoded = client["data"][0]["embedding"].as_str().unwrap();
        assert_eq!(decode_base64_f32(encoded).unwrap(), vec![0.6, 0.8, 0.0]);
        // No prompt_eval_count upstream -> estimated, still wire-shaped.
        assert!(client["usage"]["prompt_tokens"].as_u64().unwrap() >= 1);
    }

    #[test]
    fn dimensions_truncation_renormalises() {
        let reg = registry();
        let mut transport = |_: &UpstreamCall| {
            Ok(UpstreamReply {
                status: 200,
                retry_after_secs: None,
                body: json!({"data":[{"index":0,"embedding":[3.0,4.0,99.0]}],
                             "usage":{"prompt_tokens":1,"total_tokens":1}}),
            })
        };
        let out = dispatch(
            &reg,
            &json!({"model":"text-embed-3","input":"x","dimensions":2}),
            &mut transport,
        )
        .unwrap();
        assert_eq!(out.vectors[0], vec![0.6, 0.8]);
    }

    #[test]
    fn malformed_upstream_replies_are_errors_not_panics() {
        let reg = registry();
        for body in [
            json!({"data":[{"index":0,"embedding":[1.0,0.0]}]}), // wrong dim vs registered 3
            json!({"data":[{"index":5,"embedding":[1.0,0.0,0.0]}]}), // bad index
            json!({"data":[]}),                                   // missing entry
            json!({"nope":true}),                                 // no data
        ] {
            let mut transport = |_: &UpstreamCall| {
                Ok(UpstreamReply { status: 200, body: body.clone(), retry_after_secs: None })
            };
            let e = dispatch(
                &reg,
                &json!({"model":"text-embed-3","input":"x"}),
                &mut transport,
            )
            .unwrap_err();
            assert_eq!(e.kind, ErrorKind::Upstream, "{body}");
        }
    }

    #[test]
    fn failover_on_5xx_but_not_on_400() {
        let mut reg = registry();
        // Same model also on Ollama, lower priority: failover target.
        reg.register_embedding(
            EmbeddingModel::ollama("ollama-local", "text-embed-3")
                .with_dimensions(3, true)
                .with_priority(30),
        );
        let mut order: Vec<String> = Vec::new();
        let out = {
            let mut transport = |call: &UpstreamCall| {
                order.push(call.provider_id.clone());
                if call.provider_id == "remote" {
                    Ok(UpstreamReply {
                        status: 503,
                        retry_after_secs: None,
                        body: json!({"error":{"message":"down","type":"api_error"}}),
                    })
                } else {
                    Ok(UpstreamReply {
                        status: 200,
                        retry_after_secs: None,
                        body: json!({"embeddings":[[1.0,0.0,0.0]],
                                     "prompt_eval_count":4}),
                    })
                }
            };
            dispatch(&reg, &json!({"model":"text-embed-3","input":"x"}), &mut transport)
                .unwrap()
        };
        assert_eq!(order, vec!["remote", "ollama-local"]);
        assert_eq!(out.provider_id, "ollama-local");
        assert_eq!(out.usage, EmbeddingUsage::reported(4));

        let mut calls = 0;
        let mut transport = |_: &UpstreamCall| {
            calls += 1;
            Ok(UpstreamReply {
                status: 400,
                retry_after_secs: None,
                body: json!({"error":{"message":"bad input","type":"invalid_request_error"}}),
            })
        };
        let e = dispatch(&reg, &json!({"model":"text-embed-3","input":"x"}), &mut transport)
            .unwrap_err();
        assert_eq!(calls, 1, "400 must return immediately, no failover");
        assert_eq!(e.openai_status(), 400);
    }

    #[test]
    fn base64_f32_roundtrip() {
        let v = vec![1.0f32, -0.5, 0.25, 123.375];
        assert_eq!(decode_base64_f32(&encode_base64_f32(&v)).unwrap(), v);
        assert_eq!(decode_base64_f32("!!!"), None);
        assert_eq!(decode_base64_f32(""), None);
    }

    /// Live mock upstream: a real TCP HTTP server speaking both the
    /// OpenAI shape (`/v1/embeddings`, llama-server style) and the
    /// Ollama native shape (`/api/embed`); the transport performs a
    /// real socket POST, so request line, headers and body bytes are
    /// exercised end to end.
    #[test]
    fn mock_upstream_live_over_real_socket() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = mpsc::channel::<(String, Value)>();
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                // Read headers, then exactly Content-Length body bytes.
                let mut header_end = None;
                while header_end.is_none() {
                    let n = stream.read(&mut chunk).unwrap();
                    assert!(n > 0);
                    buf.extend_from_slice(&chunk[..n]);
                    header_end = buf.windows(4).position(|w| w == b"\r\n\r\n");
                }
                let header_end = header_end.unwrap() + 4;
                let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
                let path = head.split_whitespace().nth(1).unwrap().to_string();
                let len: usize = head
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .map(|v| v.trim().parse().unwrap())
                    })
                    .unwrap();
                while buf.len() < header_end + len {
                    let n = stream.read(&mut chunk).unwrap();
                    assert!(n > 0);
                    buf.extend_from_slice(&chunk[..n]);
                }
                let req_body: Value =
                    serde_json::from_slice(&buf[header_end..header_end + len]).unwrap();
                tx.send((path.clone(), req_body)).unwrap();
                let reply = if path == "/api/embed" {
                    json!({"model":"nomic-embed-text",
                           "embeddings":[[0.0,0.6,0.8],[1.0,0.0,0.0]],
                           "prompt_eval_count":9})
                } else {
                    json!({"object":"list","model":"text-embed-3",
                           "data":[{"object":"embedding","index":0,
                                    "embedding":[0.6,0.8,0.0]}],
                           "usage":{"prompt_tokens":3,"total_tokens":3}})
                };
                let text = reply.to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    text.len(),
                    text
                );
                stream.write_all(resp.as_bytes()).unwrap();
            }
        });

        let reg = registry();
        let mut transport = |call: &UpstreamCall| -> Result<UpstreamReply, GatewayError> {
            let body = call.body.to_string();
            let mut stream = TcpStream::connect(addr)
                .map_err(|e| GatewayError::upstream(format!("connect: {e}")))?;
            let req = format!(
                "POST {} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                call.path,
                body.len(),
                body
            );
            stream
                .write_all(req.as_bytes())
                .map_err(|e| GatewayError::upstream(format!("write: {e}")))?;
            let mut raw = String::new();
            stream
                .read_to_string(&mut raw)
                .map_err(|e| GatewayError::upstream(format!("read: {e}")))?;
            let status: u16 = raw
                .split_whitespace()
                .nth(1)
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            let json_text = raw.split("\r\n\r\n").nth(1).unwrap_or("{}");
            Ok(UpstreamReply {
                status,
                retry_after_secs: None,
                body: serde_json::from_str(json_text).unwrap_or_else(|_| json!({})),
            })
        };

        // OpenAI-compatible upstream (llama-server / remote shape).
        let (status, client) = handle_openai(
            &reg,
            &json!({"model":"text-embed-3","input":"salam"}),
            &mut transport,
        );
        assert_eq!(status, 200, "{client}");
        assert_eq!(client["data"][0]["embedding"], json!([0.6f32, 0.8f32, 0.0f32]));
        assert_eq!(client["usage"], json!({"prompt_tokens":3,"total_tokens":3}));

        // Ollama native upstream, batch of two.
        let (status, client) = handle_openai(
            &reg,
            &json!({"model":"nomic-embed-text","input":["yek","do"]}),
            &mut transport,
        );
        assert_eq!(status, 200, "{client}");
        assert_eq!(client["data"][1]["embedding"], json!([1.0, 0.0, 0.0]));
        assert_eq!(client["usage"]["prompt_tokens"], json!(9));

        server.join().unwrap();
        let seen: Vec<(String, Value)> = rx.try_iter().collect();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[0].0, "/v1/embeddings");
        assert_eq!(seen[0].1["input"], json!(["salam"]));
        assert_eq!(seen[1].0, "/api/embed");
        assert_eq!(seen[1].1["input"], json!(["yek", "do"]));
        assert_eq!(seen[1].1["truncate"], json!(false));
    }
}
