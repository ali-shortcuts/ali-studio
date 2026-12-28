//! Gateway section (NexaRoute role), native Rust.
//! OpenAI + Anthropic compatible ingress, provider routing by priority,
//! failover across providers serving the same model, SSE streaming,
//! tool-call translation between the two protocols, structured errors,
//! and request validation limits.
//!
//! The wave-4 routing depth ([`routing`]) is wired into the real
//! request path ([`Gateway::handle`] -> `chat_full_keyed`):
//! * **Credential pools** — per-provider rotation with status-driven
//!   cooldowns (401/402/403/429 cool the credential and rotate to the
//!   next key on the same provider; 5xx/timeout stain it and cool it
//!   after a failure threshold). Pools are registered explicitly with
//!   [`Gateway::with_credential_pool`], or auto-discovered from
//!   `api_key_env`: `BASE`, `BASE_2` .. `BASE_9`, each optionally a
//!   comma-separated key list. Only credential *labels* and env-var
//!   names are stored; secrets are resolved from the environment at
//!   call time and never logged, snapshotted, or put in the monitor.
//! * **Circuit breakers** — one [`routing::CircuitBreaker`] per
//!   provider: closed/degraded/open/half-open with bounded probes.
//!   Open providers are skipped (failover), half-open admits probe
//!   traffic, probe success closes, probe failure re-opens escalated.
//! * **Failover** — credential rotation first (same provider), then
//!   the next provider by priority; malformed-request 400s return
//!   immediately, entitlement 403s fail over without cooling the key.
//! * **Usage / quota accounting** — every served request records
//!   tokens against the caller's key and the serving provider
//!   ([`ratelimit::RateLimiter::record_served`], exactly once), the
//!   provider's
//!   routing quota, and the credential's quota; failures/rejections
//!   are counted too. A configured quota ([`Gateway::with_quota`],
//!   [`Gateway::with_provider_quota`]) is enforced pre-flight:
//!   key-quota exhaustion is a 429 `insufficient_quota`, provider
//!   quota exhaustion skips to the next provider. Wave 11 adds
//!   in-flight quota reservations (concurrent bursts cannot all pass
//!   pre-flight against the same unspent quota) and a per-request
//!   failover attempt budget (default 16 upstream attempts across
//!   providers and credential rotations; see
//!   `docs/gateway-wave11.md`).
//! * **Rate limits** — per-key bucket at ingress, per-provider bucket
//!   charged once per provider attempt (credential rotation within a
//!   provider is not re-charged); a limited provider fails over.
//!
//! The translation depth (`tools`/`streaming`/`errors`/`ratelimit`)
//! is wired into the same path, not just available as library calls:
//! * ingress parses once with `tools::NormalizedRequest::parse` and
//!   carries it in [`ChatRequestFull`], so stop sequences,
//!   `parallel_tool_calls`, thinking/`reasoning_effort`, cache control,
//!   images/documents, `top_p`/`seed`/`response_format`, `top_k`,
//!   sampling penalties/`logit_bias`, `metadata`/`user` and
//!   `service_tier` survive to the
//!   provider render (`render_openai`/`render_anthropic`, with
//!   `NameMap` sanitization restored on response tool calls);
//! * provider replies parse with `tools::NormalizedResponse::parse_*`,
//!   preserving refusal, reasoning, signed thinking blocks and
//!   cache-aware usage into [`ChatOutcome`] and both client renders;
//! * upstream errors parse with `GatewayError::from_upstream_body`
//!   and the transport ([`tls::http_or_https_request_with_headers`])
//!   returns response headers, so an upstream `Retry-After` reaches
//!   the client, the credential cooldown and provider pressure;
//! * an upstream that answers `text/event-stream` (SSE-only provider)
//!   is reassembled with the `streaming` accumulators instead of
//!   failing JSON parsing on the buffered path. When the client asks
//!   for `stream: true`, [`Gateway::handle_streaming`] instead asks
//!   the upstream to stream and pumps each chunk to the client as it
//!   arrives (bounded-channel backpressure, client disconnect cancels
//!   the upstream request, mid-stream errors end with a terminal SSE
//!   error event in the client's shape, usage — partial on
//!   disconnect/error — is recorded at stream end). Failover and
//!   credential rotation happen only before the first byte is
//!   committed to the client; the non-streaming path is unchanged;
//! * admission is `ratelimit::RateLimiter::admit` at ingress
//!   (per-provider quota/bucket remain failover-skip gates in the
//!   routing loop, since `admit` with a provider would reject
//!   instead of failing over and would double-charge the key bucket
//!   on every candidate). The key-quota pre-flight runs only when a
//!   request actually executes upstream (see below), so a cache hit
//!   is never quota-rejected or quota-charged.
//!
//! The wave-8 cache + guardrails depth ([`cache`], [`guardrails`])
//! is wired into the same path:
//! * **Guardrails** — on by default with the safe lane defaults
//!   (PII/secrets masked, injection heuristics log-only, operator
//!   deny-phrases blocking; [`Gateway::with_guardrails`] /
//!   [`Gateway::without_guardrails`], or
//!   `UNIFIED_GATEWAY_GUARDRAILS=off` /
//!   `UNIFIED_GATEWAY_GUARDRAILS_JSON={...}`). `check_pre` runs
//!   after ingress admission and before cache lookup / routing /
//!   upstream over the system prompt and every message text
//!   (tool-role text via `check_tool_output`), so the *masked* text
//!   is what is cached, logged and sent upstream. `check_post`
//!   runs on every buffered provider reply (text/refusal/reasoning)
//!   before it is recorded, cached or returned. A block at either
//!   stage is a 400 `guardrail_blocked` with a English reason (kinds
//!   only, never raw text). Honest caps: true incremental streaming
//!   replies are pre-checked only (no incremental post-scan);
//!   signed thinking blocks, tool-call arguments, tool definitions
//!   and image/document payloads other than plain-text documents
//!   are not scanned.
//! * **Exact cache + singleflight** — **opt-in, default off**
//!   ([`Gateway::with_cache`], or `UNIFIED_GATEWAY_CACHE=1` with
//!   optional `UNIFIED_GATEWAY_CACHE_TTL_SECS`). Only deterministic
//!   requests are eligible (temperature exactly 0, non-streaming,
//!   no tools, single choice — see [`cache::eligibility`]). The
//!   provider is pinned first (first routing candidate), the key is
//!   built from the guardrail-masked request plus provider/model/
//!   provider-kind and a hashed auth scope (never the API-key
//!   value; anonymous traffic shares the anonymous scope), and
//!   [`cache::ResponseCache::get_or_execute`] wraps the whole
//!   routing call: concurrent identical requests coalesce onto one
//!   leader, followers and hits never reach upstream, never record
//!   served usage against key/provider/credential quota, and carry
//!   `x-unified-cache: HIT|COALESCED|MISS|BYPASS` headers (plus a
//!   truncated key fingerprint, and `Age`/`Cache-Control: private`
//!   on hits). Rate-limit admission still runs before the cache, so
//!   hits count against the caller's bucket. Per-request control
//!   via [`Gateway::handle_with_headers`] (`x-unified-cache-control:
//!   bypass|refresh`, standard `Cache-Control: no-store|no-cache`).
//!   Honest cap: the entry is stored under the pinned provider even
//!   when the leader failed over to a later candidate, so a hit can
//!   replay a failover provider's answer while the pinned provider
//!   is healthy again (bounded by the TTL); the serving provider is
//!   still reported truthfully in `x-provider`.
//!
//! Entry points:
//! * [`Gateway::handle`] — full HTTP-shaped API: `(protocol, body,
//!   api_key) -> GatewayResponse { status, content_type, headers, body }`,
//!   honouring `stream: true` (buffered SSE), `Retry-After`, and both
//!   error shapes.
//! * [`Gateway::handle_streaming`] — same ingress, but a `stream: true`
//!   reply is written incrementally through head/frame sink callbacks
//!   as upstream chunks arrive. The HTTP server in the `unified`
//!   binary should dispatch here so clients see tokens live and a
//!   disconnect cancels the upstream request.
//! * [`Gateway::openai_chat`] / [`Gateway::anthropic_messages`] —
//!   non-streaming compatibility wrappers returning `(status, JSON)`.
//! * [`Gateway::chat`] — plain-text compatibility wrapper.
//! * [`Gateway::handle_http`] — method/path dispatch for the HTTP
//!   servers: chat, `POST /v1/embeddings`, `GET /v1/models`, and the
//!   admin virtual-key endpoints (below).
//!
//! The wave-9 gateway wiring ([`virtual_keys`], [`embeddings`],
//! routing strategies) is live in the same ingress:
//! * **Virtual keys** — when a store is configured
//!   ([`Gateway::with_virtual_keys`], or
//!   `UNIFIED_GATEWAY_VIRTUAL_KEYS_FILE=<keys.json>` /
//!   `"virtual_keys": {"file": …, "required": …}` in the config
//!   file named by `UNIFIED_CONFIG`), a presented `sk-…` credential
//!   (Authorization Bearer or `x-api-key`, extracted by the server
//!   into the `api_key` argument) is authorized before routing:
//!   revocation/disabled/expired/model-allowlist/RPM/TPM/$-budget
//!   (key and team) are enforced with a reservation, settled with
//!   actual usage + ledger-priced cost after serving, released on a
//!   pre-serve failure. With `required` on
//!   (`UNIFIED_GATEWAY_REQUIRE_VIRTUAL_KEY=1`) anonymous and non-`sk-`
//!   credentials are rejected 401; otherwise they keep the legacy
//!   path. Denials render structured (`key_revoked`,
//!   `quota_exceeded`, `rate_limit_exceeded`, …) with `Retry-After`.
//!   Budget headers (`x-unified-budget-remaining`/`-warning`) ride
//!   the response. Cost comes from the ledger price map
//!   ([`Gateway::with_price_map`]; default `prices.json` beside the
//!   usage file / `$UNIFIED_PRICES_FILE`); an unpriced model with a
//!   $ budget fails closed unless the key allows unpriced use.
//! * **Admin key endpoints** — `POST /admin/virtual-keys` (create,
//!   raw key returned once), `GET /admin/virtual-keys` (summaries,
//!   never hashes/raw keys), `POST /admin/virtual-keys/revoke`
//!   `{id}`, `POST /admin/virtual-keys/teams` + `GET …/teams`.
//!   Behind the admin token when one is configured
//!   ([`Gateway::with_admin_token`] / `UNIFIED_GATEWAY_ADMIN_TOKEN`
//!   / `UNIFIED_ADMIN_TOKEN`, presented as `x-unified-token`,
//!   `x-admin-token`, or Bearer); with no token configured they fail
//!   closed (503 `admin_token_not_configured`) — key CRUD is never
//!   unauthenticated.
//! * **Embeddings** — `POST /v1/embeddings` (also
//!   [`Gateway::embeddings`]) goes through the same virtual-key
//!   authorization + per-key rate admission, then
//!   [`embeddings::dispatch`] with a real upstream transport
//!   (provider base URL + pooled/single credential, OpenAI or
//!   Ollama-native translation, failover). A model is
//!   embedding-capable only when explicitly registered
//!   ([`Gateway::register_embedding_model`] /
//!   `UNIFIED_GATEWAY_EMBEDDING_MODELS=provider:model[:ollama],…` /
//!   `"embedding_models"` in the config file, or a dedicated
//!   upstream via `UNIFIED_GATEWAY_EMBEDDING_UPSTREAM=<base_url>` +
//!   `UNIFIED_GATEWAY_EMBEDDING_MODEL=<model>`); chat-only models
//!   fail closed. `GET /v1/models` rows carry `capabilities`.
//! * **Routing strategy** — selection from config:
//!   [`Gateway::with_routing_strategy`] /
//!   [`Gateway::with_declarative_routing`],
//!   `UNIFIED_GATEWAY_ROUTING_STRATEGY=weighted|p2c_peak_ewma|
//!   least_busy|cost_aware|strict_priority`,
//!   `UNIFIED_GATEWAY_ROUTING_JSON={…}`, or `"routing": {…}` in the
//!   config file. Default strict priority is byte-for-byte the
//!   historical order (same-priority rotation still honoured);
//!   other strategies order candidates via
//!   [`routing::HealthRegistry::order_strategy`] with a per-request
//!   seed. Provider weight/cost are not in core config yet, so
//!   weighted uses equal weights and cost-aware falls back to
//!   priority among unknown costs (honest cap, routing.rs rules).
//! * **Hedged execution** (waves 14-15) — opt-in tail-latency
//!   hedging wired into the buffered and streaming request paths
//!   ([`Gateway::with_hedge_policy`], `UNIFIED_GATEWAY_HEDGE=1` with
//!   optional `UNIFIED_GATEWAY_HEDGE_DELAY_MS` /
//!   `UNIFIED_GATEWAY_HEDGE_MAX_ATTEMPTS`, or a `"hedging": {…}`
//!   config-file section; **disabled by default**). When the first
//!   candidate has not answered within the delay, the next
//!   candidate starts concurrently (at most `max_attempts` at once;
//!   a fast failure fails over immediately, and sequential failover
//!   to further candidates continues after failures, bounded by the
//!   failover attempt budget). First success wins exactly once:
//!   usage/quota/health/credential success and the ledger record
//!   only the winner; losers are cancelled by socket shutdown
//!   ([`tls::RequestCancel`]) and their late results discarded,
//!   with `hedge_*` monitor events naming every attempt, the
//!   winner, and each discarded loser (including whether its
//!   request was fully sent upstream, since a sent loser may still
//!   be processed/billed by its provider). Exactly-once guard:
//!   requests carrying tool definitions or a forced tool choice are
//!   never hedged. True streams hedge to the commit point only
//!   (wave 15): attempts run against private head/frame sinks, the
//!   first commit-ready attempt wins and only its head/frames reach
//!   the client (each frame acked after the real client write),
//!   losers are cancelled by socket shutdown before any client
//!   byte and record no usage/health/stream lifecycle; after
//!   commit there is no failover and no second stream — a
//!   mid-stream upstream failure ends the winner's stream with its
//!   terminal error event (`hedge_committed` then `hedge_won` with
//!   `terminal=...` in the monitor), and a client disconnect
//!   cancels the winner's upstream socket. Hedged attempts use one
//!   credential per
//!   provider (no credential rotation inside a hedge; a
//!   credential-blaming status cools that key and fails over to
//!   the next provider). Winner latency includes the losers'
//!   abort, which socket shutdown makes prompt in the
//!   connect/handshake/read phases; DNS resolution is not
//!   interruptible. Served hedged replies carry `x-hedged` /
//!   `x-hedge-attempts` headers.
//!
//! Wave 10 (lane 1): outbound provider HTTPS negotiates ALPN
//! `h2, http/1.1` for buffered chat, streaming chat and embeddings
//! (real HTTP/2 when the provider offers it, clean HTTP/1.1
//! fallback, one safe pre-request retry after a broken h2
//! handshake; the protocol that carried a chat call rides back as
//! `x-upstream-protocol` — see [`tls`]). Virtual-key revocation
//! propagates across gateway processes sharing one keys file:
//! every auth decision reloads the file when another process
//! changed it (bound
//! [`virtual_keys::CROSS_PROCESS_REVOKE_BOUND_MS`]), and mutations
//! serialise on a lock file so settling usage can never resurrect
//! a revoked key (see [`virtual_keys`]). Settled usage and the
//! usage ledger are group-committed (250 ms coalesced fsync
//! outside the request locks, background tail flush) instead of
//! one fsync per request (see [`virtual_keys`] / [`ledger`]).
//!
//! Wave 16 (lane C): connectable provider/protocol surfaces
//! ([`providers`], [`responses`]). Provider kinds `ollama`
//! (native `/api/chat`, NDJSON streaming), `gemini`/`google`
//! (native `generateContent`, `x-goog-api-key` header, never a
//! URL key) and `azure`/`azure-openai` (deployment path,
//! `api-key` header, `api-version`) join OpenAI/Anthropic in the
//! same routing/failover/pool/hedge/accounting path, buffered and
//! streaming (translated to OpenAI chunks for the existing pump,
//! exactly-once tools/terminal). Endpoint construction is
//! base-URL tolerant for every kind (a base already ending in
//! `/v1`, `/api`, `/v1beta` or the full operation path no longer
//! doubles the segment) and an empty key sends no auth header.
//! Gemini embeddings (`batchEmbedContents`) and Azure/Ollama
//! embedding endpoints are wired the same way. Ingress gains
//! `POST /v1/responses` (Responses API translated onto the chat
//! path), `POST /v1/messages/count_tokens`, `GET /v1/models/{id}`,
//! trailing-slash tolerance and no-`/v1` aliases. See
//! `docs/gateway-wave16.md`.

pub mod cache;
pub mod cloud;
pub mod embeddings;
pub mod errors;
pub mod guardrails;
pub mod ingress_extras;
pub mod ledger;
pub mod providers;
pub mod responses;
pub mod ratelimit;
pub mod routing;
pub mod stream_translate;
pub mod streaming;
pub mod tls;
pub mod tools;
pub mod validate;
pub mod virtual_keys;
pub mod wave18;
pub mod options;
pub mod wave19;

use errors::{ErrorKind, GatewayError};
use ratelimit::{BucketConfig, Quota, RateLimiter};
use routing::{
    classify_upstream_status, BreakerConfig, BreakerPermit, CandidateInput, CircuitBreaker,
    CredentialEntry, CredentialPool, CredentialPoolConfig, DeclarativeRoutingConfig,
    FailoverAction, HealthRegistry, HedgePolicy, PressureFlags, QuotaState, RoutingStrategy,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use streaming::{StopReason, Usage};
use tools::{
    NormMessage, NormalizedRequest, NormalizedResponse, ToolCall, ToolChoice,
    ToolChoiceOptions, ToolDef,
};
use unified_core::{BugMonitor, Config, ProviderConfig};
use validate::Limits;

/// One credential in a provider pool, named by label + env var. The
/// secret itself is never stored on the gateway: it is read from
/// `env_var` at call time, so snapshots/monitor records can carry the
/// label safely.
#[derive(Debug, Clone)]
pub struct CredentialSpec {
    /// Operator label, e.g. `key-2`. Safe to log.
    pub id: String,
    /// Environment variable holding the secret.
    pub env_var: String,
    /// Minimum tier wins (see [`routing::CredentialEntry`]).
    pub priority: i32,
    pub weight: f64,
}

impl CredentialSpec {
    pub fn new(id: impl Into<String>, env_var: impl Into<String>) -> Self {
        Self { id: id.into(), env_var: env_var.into(), priority: 0, weight: 1.0 }
    }
    pub fn with_priority(mut self, priority: i32) -> Self {
        self.priority = priority;
        self
    }
    pub fn with_weight(mut self, weight: f64) -> Self {
        self.weight = weight;
        self
    }
}

/// How to resolve one pooled credential's secret at call time.
#[derive(Debug, Clone)]
struct CredRef {
    id: String,
    env_var: String,
    /// `Some(n)` when auto-discovered from a comma-separated env
    /// value: take the n-th entry. `None` = whole value is the secret.
    split_index: Option<usize>,
}

impl CredRef {
    fn resolve(&self) -> String {
        let raw = std::env::var(&self.env_var).unwrap_or_default();
        match self.split_index {
            Some(n) => raw.split(',').nth(n).map(|v| v.trim().to_string()).unwrap_or_default(),
            None => raw,
        }
    }
}

/// Auto-discover a provider's credentials from `api_key_env`: `BASE`
/// plus `BASE_2`..=`BASE_9` when present and non-empty, each value
/// optionally a comma-separated key list. Returns `(specs, refs)`
/// with matching order; empty when no key env is configured/present.
/// (Interim convention until core config grows an explicit key list.)
fn discover_credentials(p: &ProviderConfig) -> (Vec<CredentialSpec>, Vec<CredRef>) {
    let mut specs = Vec::new();
    let mut refs = Vec::new();
    let Some(base) = &p.api_key_env else { return (specs, refs) };
    let mut names = vec![base.clone()];
    for n in 2..=9 {
        names.push(format!("{base}_{n}"));
    }
    for name in names {
        let Ok(raw) = std::env::var(&name) else { continue };
        let parts: Vec<&str> = raw.split(',').map(str::trim).filter(|v| !v.is_empty()).collect();
        if parts.is_empty() {
            continue;
        }
        if parts.len() == 1 {
            specs.push(CredentialSpec::new(name.clone(), name.clone()));
            refs.push(CredRef { id: name.clone(), env_var: name, split_index: None });
        } else {
            for (i, _) in parts.iter().enumerate() {
                let id = format!("{name}#{}", i + 1);
                specs.push(CredentialSpec::new(id.clone(), name.clone()));
                refs.push(CredRef { id, env_var: name.clone(), split_index: Some(i) });
            }
        }
    }
    (specs, refs)
}

fn now_ms() -> u64 {
    unified_core::now_ms() as u64
}

/// Rough token estimate for quota reservations: prompt estimate
/// plus the requested output cap (256 when unbounded). Deliberately
/// conservative — reservations only gate concurrency, actual usage
/// is recorded exactly once on completion.
fn estimated_request_tokens(req: &ChatRequestFull) -> u64 {
    let mut text = String::new();
    if let Some(system) = &req.system {
        text.push_str(system);
    }
    for message in &req.messages {
        text.push_str(&message.text);
        for call in &message.tool_calls {
            text.push_str(&call.name);
            text.push_str(&call.arguments_string());
        }
    }
    let prompt = streaming::estimate_tokens(&text) as u64;
    prompt.saturating_add(req.max_tokens.unwrap_or(256))
}

/// Per-request failover attempt budget (wave 11): caps total
/// upstream attempts across all providers and credential rotations,
/// so a large provider pool cannot turn one request into an
/// unbounded failover storm (N providers x M keys x 60s timeout).
#[derive(Debug)]
pub struct AttemptBudget {
    remaining: std::cell::Cell<usize>,
    limit: usize,
}

impl AttemptBudget {
    fn new(limit: usize) -> Self {
        Self { remaining: std::cell::Cell::new(limit.max(1)), limit: limit.max(1) }
    }
    /// Claim one upstream attempt; false when the budget is spent.
    fn claim(&self) -> bool {
        let remaining = self.remaining.get();
        if remaining == 0 {
            return false;
        }
        self.remaining.set(remaining - 1);
        true
    }
    fn exhausted(&self) -> bool {
        self.remaining.get() == 0
    }
    fn used(&self) -> usize {
        self.limit - self.remaining.get()
    }
}

/// Per-provider runtime override (wave 18): proxy, custom
/// upstream headers, path prefix and OpenCode session salt.
/// Gateway-local because core config schema is owned elsewhere;
/// configured via builders or `UNIFIED_GATEWAY_*` env (see
/// [`Gateway::new`]). Header values and proxy passwords are held
/// only for the transport call and redacted in every snapshot,
/// backup and metric.
#[derive(Debug, Clone, Default)]
pub struct ProviderOverride {
    pub proxy: Option<wave18::ProxyConfig>,
    /// Explicitly no proxy for this provider (beats the global).
    pub proxy_disabled: bool,
    pub headers: Vec<(String, String)>,
    /// (header name, env var holding the value at call time).
    pub header_env: Vec<(String, String)>,
    /// Extra path prefix inserted before the operation path
    /// (e.g. `/tenant-a` for prefixed gateways).
    pub path_prefix: Option<String>,
    pub session_salt: Option<String>,
}

pub struct Gateway {
    pub config: Config,
    /// Health + quota + credential pools + circuit breakers, one
    /// registry for all providers (wave-4 routing depth).
    routing: Mutex<HealthRegistry>,
    /// provider id -> credential secret resolvers, index-aligned with
    /// that provider's pool in `routing`.
    credential_refs: Mutex<HashMap<String, Vec<CredRef>>>,
    breaker_config: BreakerConfig,
    pool_config: CredentialPoolConfig,
    upstream_timeout: Duration,
    /// Max upstream attempts per request (default 16).
    max_failover_attempts: usize,
    /// Hedged execution policy (wave 14); disabled by default.
    hedge_policy: HedgePolicy,
    pub bugs: BugMonitor,
    pub limiter: RateLimiter,
    pub limits: Limits,
    /// Guardrails pipeline; `None` = explicitly disabled. Default:
    /// enabled with [`guardrails::GuardrailConfig::default`].
    guardrails: Option<guardrails::Guardrails>,
    /// Exact response cache + singleflight. Default: disabled
    /// (opt-in; see [`Gateway::with_cache`]).
    cache: cache::ResponseCache<ChatOutcome, GatewayError>,
    /// Virtual-key store (wave 9); `None` = legacy auth path only.
    virtual_keys: Option<Arc<virtual_keys::VirtualKeyStore>>,
    /// When true, every ingress request must present a valid
    /// virtual key (anonymous / non-`sk-` credentials get 401).
    virtual_keys_required: bool,
    /// Admin token gating `/admin/virtual-keys*`; `None` = those
    /// endpoints fail closed (503), never unauthenticated.
    admin_token: Option<String>,
    /// Explicitly registered embedding models (capability flag).
    embedding_models: Mutex<Vec<embeddings::EmbeddingModel>>,
    /// Dedicated embedding-only providers (not chat candidates).
    embedding_providers: Mutex<Vec<ProviderConfig>>,
    /// Ledger price map for virtual-key budget estimate/settle.
    prices: ledger::PriceMap,
    /// Per-request seed source for routing-strategy draws.
    routing_seed: AtomicU64,
    // ---- Wave 18 runtime state (see wave18.rs) ----
    provider_overrides: Mutex<HashMap<String, ProviderOverride>>,
    global_proxy: Mutex<Option<wave18::ProxyConfig>>,
    no_proxy: Mutex<String>,
    egress: Mutex<wave18::EgressPolicy>,
    affinity: Mutex<wave18::SessionAffinity>,
    metrics: Mutex<wave18::MetricsRegistry>,
    events: Mutex<wave18::EventRing>,
    ha: Mutex<wave18::HaState>,
    config_history: Mutex<std::collections::VecDeque<Value>>,
    discovered_models: Mutex<HashMap<String, Vec<String>>>,
    // ---- Wave 19 runtime state (see wave19.rs / cloud.rs) ----
    /// Runtime provider-row overlay: created/updated rows shadow
    /// core config rows; tombstones delete core rows. Core config
    /// schema is untouched; rows persist via backup/restore.
    provider_rows: Mutex<ProviderRowOverlay>,
    oidc: Mutex<Option<wave19::OidcConfig>>,
    oidc_endpoints: Mutex<Option<OidcEndpoints>>,
    pending_logins: Mutex<wave19::PendingLogins>,
    sessions: Mutex<wave19::SessionStore>,
    audit: Mutex<wave19::AuditChain>,
    inspector: Mutex<wave19::InspectorRing>,
    spans: Mutex<wave19::SpanRing>,
    otlp_push: Mutex<Option<wave19::OtlpPushConfig>>,
    otlp_stats: Mutex<Value>,
    otlp_stop: std::sync::atomic::AtomicBool,
    vertex_tokens: cloud::VertexTokenCache,
    dns_cache: Mutex<HashMap<(String, u16), (Vec<std::net::SocketAddr>, u64)>>,
    dns_pin_enabled: bool,
    // ---- Wave 20 runtime policy options (see options.rs) ----
    runtime_options: Mutex<options::RuntimeOptions>,
    global_quota_window: Mutex<(u64, u64)>,
}

/// Wave-19 provider-row overlay (see `Gateway::effective_providers`).
#[derive(Debug, Default)]
struct ProviderRowOverlay {
    added: Vec<ProviderConfig>,
    tombstones: std::collections::HashSet<String>,
}

/// Discovered OIDC endpoints + JWKS (cached; refreshed on login
/// when older than an hour or when a kid is unknown).
#[derive(Debug, Clone)]
struct OidcEndpoints {
    authorization_endpoint: String,
    token_endpoint: String,
    jwks_uri: String,
    jwks: Option<Value>,
    fetched_at_ms: u64,
}

/// Who passed the admin gate (wave 19): admin token, or an OIDC
/// session with a role. Carried into the admin dispatch for
/// CSRF/role checks and audit attribution.
#[derive(Debug, Clone)]
pub struct AdminIdentity {
    pub actor: String,
    pub role: wave19::AdminRole,
    pub via: &'static str,
}

/// Plain-text request (compatibility shape; see [`ChatRequestFull`]).
pub struct ChatRequest {
    pub model: String,
    pub messages: Vec<(String, String)>, // (role, text)
    pub system: Option<String>,
}

/// Normalized request carrying tools and generation options.
///
/// `normalized` is the full-fidelity parse of the client's request
/// (`tools::NormalizedRequest::parse` in [`Gateway::handle`]) and is
/// authoritative for provider rendering when present; the flat fields
/// mirror it for the echo provider, usage estimation and direct
/// callers. Direct callers may leave `normalized: None` and set only
/// the flat fields — the provider path then synthesizes a
/// `NormalizedRequest` from them, so rendering (including tool-name
/// sanitization) is identical either way.
#[derive(Debug, Clone, Default)]
pub struct ChatRequestFull {
    pub model: String,
    pub messages: Vec<NormMessage>,
    pub system: Option<String>,
    pub tools: Vec<ToolDef>,
    pub tool_choice: Option<ToolChoice>,
    pub max_tokens: Option<u64>,
    pub temperature: Option<f64>,
    pub normalized: Option<NormalizedRequest>,
    /// Per-request exact-cache control (from the
    /// `x-unified-cache-control` / `Cache-Control` request headers;
    /// see [`cache::CacheControl::from_headers`]).
    pub cache_control: cache::CacheControl,
    /// Client session key (wave 18 affinity + OpenCode Go header),
    /// from session headers / body metadata. Never logged; only
    /// its scoped hash is stored. `None` = no affinity pin.
    pub session_key: Option<String>,
    /// Non-secret caller scope hash for session derivation
    /// (hash of the caller key, never the key itself).
    pub session_scope: Option<String>,
    /// W3C trace context for this request (wave 19): parsed from
    /// the client's `traceparent` or minted at ingress; a child
    /// span is propagated to the upstream provider.
    pub traceparent: Option<String>,
}

impl ChatRequestFull {
    /// Build from a full-fidelity parse, mirroring the flat fields.
    pub fn from_normalized(normalized: NormalizedRequest) -> Self {
        Self {
            model: normalized.model.clone(),
            messages: normalized.messages.clone(),
            system: normalized.system.clone(),
            tools: normalized.tools.clone(),
            tool_choice: normalized.tool_choice.choice.clone(),
            max_tokens: normalized.max_tokens,
            temperature: normalized.temperature,
            normalized: Some(normalized),
            cache_control: cache::CacheControl::Normal,
            session_key: None,
            session_scope: None,
            traceparent: None,
        }
    }

    /// The request to render for a provider: the carried parse when
    /// present, else one synthesized from the flat fields.
    pub fn normalized_request(&self) -> NormalizedRequest {
        if let Some(n) = &self.normalized {
            return n.clone();
        }
        NormalizedRequest {
            model: self.model.clone(),
            messages: self.messages.clone(),
            system: self.system.clone(),
            tools: self.tools.clone(),
            tool_choice: ToolChoiceOptions {
                choice: self.tool_choice.clone(),
                parallel_tool_calls: None,
            },
            max_tokens: self.max_tokens,
            temperature: self.temperature,
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone)]
pub struct ChatOutcome {
    pub text: String,
    pub provider: String,
    pub tool_calls: Vec<ToolCall>,
    /// Assistant refusal text, when the provider refused (OpenAI
    /// `refusal`; an Anthropic refusal stop surfaces here too).
    pub refusal: Option<String>,
    /// Unsigned reasoning text (OpenAI `reasoning_content`; Anthropic
    /// thinking text). Rendered to OpenAI clients as
    /// `reasoning_content`, never fabricated into a signed Anthropic
    /// thinking block.
    pub reasoning: Option<String>,
    /// Signed Anthropic `thinking`/`redacted_thinking` blocks,
    /// verbatim, for Anthropic clients (tool-use continuations must
    /// replay them unchanged).
    pub thinking: Vec<Value>,
    /// Normalized stop reason (preserves Anthropic-only forms such as
    /// `stop_sequence` + matched sequence and `pause_turn`).
    pub stop: StopReason,
    /// OpenAI form: stop | length | tool_calls | content_filter.
    pub finish_reason: String,
    pub usage: Usage,
    /// Label of the credential that served the request, when the
    /// provider has a pool. Label only — never key material.
    pub credential_id: Option<String>,
    /// Wire protocol that carried the upstream call (`h2` /
    /// `http/1.1`, wave 10), surfaced as `x-upstream-protocol`.
    /// `None` for the echo provider / cache hits.
    pub upstream_protocol: Option<String>,
    /// Quota warnings (`scope:dimension:percent`) this request's
    /// usage recording triggered; empty without a configured quota.
    pub quota_warnings: Vec<String>,
    /// How a streamed reply ended; `None` on the buffered path.
    pub stream_terminal: Option<streaming::StreamTerminal>,
    /// Exact-cache outcome for this reply; `None` when the cache is
    /// disabled (the default) or on the true-streaming path.
    pub cache_source: Option<cache::CacheSource>,
    /// Cache response headers to attach (`x-unified-cache`, …);
    /// empty when the cache is disabled.
    pub cache_headers: Vec<(String, String)>,
    /// True when more than one upstream attempt was started for
    /// this request under hedged execution (wave 14) and this
    /// outcome is the single winner. False on every sequential
    /// path, including a hedged-policy request whose first attempt
    /// answered before the hedge delay.
    pub hedged: bool,
    /// Upstream attempts started under hedged execution; 0 when
    /// the sequential path served the request.
    pub hedge_attempts: usize,
}

/// HTTP-shaped gateway response. `body` is JSON or an SSE stream
/// according to `content_type`; `headers` includes `Retry-After` on
/// 429/overloaded and `x-provider` on success.
#[derive(Debug, Clone)]
pub struct GatewayResponse {
    pub status: u16,
    pub content_type: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
    /// Exact body bytes when they are not valid UTF-8 text
    /// (wave 18 media passthrough audio/image replies). Servers
    /// must write these bytes when present; `body` then holds a
    /// lossy rendering for text-only callers.
    pub body_bytes: Option<Vec<u8>>,
}

impl GatewayResponse {
    fn json(status: u16, value: &Value) -> Self {
        Self {
            status,
            content_type: "application/json".into(),
            headers: Vec::new(),
            body: value.to_string(),
            body_bytes: None,
        }
    }
    /// Exact bytes to write to the client.
    pub fn body_bytes(&self) -> &[u8] {
        self.body_bytes.as_deref().unwrap_or_else(|| self.body.as_bytes())
    }
    fn error(protocol: &str, err: &GatewayError) -> Self {
        let (status, value) = err.render(protocol);
        let mut resp = Self::json(status, &value);
        resp.headers.extend(err.headers());
        resp
    }
}

/// Result of [`Gateway::handle_streaming`]. When `streamed` is true
/// the head and SSE frames were already written through the sinks and
/// `body` is `None`; otherwise nothing was written and `body` holds
/// the complete (error or non-streaming) response for the caller to
/// send. `usage`/`provider`/`stream_terminal` describe the served
/// stream for monitor accounting (usage is partial on disconnect or
/// mid-stream error, and already recorded exactly once).
#[derive(Debug, Clone)]
pub struct StreamingGatewayResponse {
    pub status: u16,
    pub content_type: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
    pub streamed: bool,
    pub provider: Option<String>,
    pub usage: Option<Usage>,
    pub stream_terminal: Option<streaming::StreamTerminal>,
}

/// One provider attempt's success: the outcome plus, on the streaming
/// path, how the stream ended (already committed to the client, so a
/// mid-stream error/disconnect is recorded, never failed over).
struct AttemptSuccess {
    outcome: ChatOutcome,
    stream_terminal: Option<streaming::StreamTerminal>,
}

impl AttemptSuccess {
    fn buffered(outcome: ChatOutcome) -> Self {
        Self { outcome, stream_terminal: None }
    }
}

/// Writes the response head (status, content type, headers) and
/// flushes. An error means the client is already gone.
pub type HeadSink<'a> =
    dyn FnMut(u16, &str, &[(String, String)]) -> std::io::Result<()> + 'a;
/// Writes one SSE frame and flushes. An error means the client
/// disconnected; the upstream request is then cancelled promptly.
pub type FrameSink<'a> = dyn FnMut(&str) -> std::io::Result<()> + 'a;

fn spec_to_entry(spec: &CredentialSpec) -> CredentialEntry {
    CredentialEntry::new(spec.id.clone())
        .with_priority(spec.priority)
        .with_weight(spec.weight)
}

/// One upstream attempt's failure, carrying what the failover loop
/// needs beyond the client-facing error: the raw upstream status
/// (for credential cooldown / classification), whether it was a
/// model-entitlement denial, and attempt latency.
struct AttemptError {
    error: GatewayError,
    upstream_status: Option<u16>,
    /// Upstream `Retry-After` in ms, from the response headers the
    /// transport now returns; drives the credential cooldown (the
    /// pool caps it). `None` = upstream sent none, pool default.
    retry_after_ms: Option<u64>,
    entitlement_denied: bool,
    latency_ms: f64,
}

impl AttemptError {
    fn local(error: GatewayError) -> Self {
        Self { error, upstream_status: None, retry_after_ms: None,
               entitlement_denied: false, latency_ms: 0.0 }
    }
    fn action(&self) -> FailoverAction {
        // Entitlement denial beats semantic auth: the key is fine,
        // the model is restricted — never rotate/cool credentials.
        if self.entitlement_denied && self.upstream_status == Some(403) {
            return FailoverAction::EntitlementDenied;
        }
        // Wave 20: semantic class beats raw status. Providers carry
        // credential faults on 400 (Gemini API_KEY_INVALID, AI21
        // missing auth) and server faults on 400 (OpenCode
        // server_error); status-only classification returned those
        // to the caller immediately, never rotating/failing over.
        match self.error.effective_code() {
            "upstream_auth" | "insufficient_quota" => {
                return FailoverAction::RotateCredential;
            }
            "upstream_server_error" | "model_not_found" => {
                return FailoverAction::NextProvider;
            }
            "context_length_exceeded" | "content_filter" => {
                return FailoverAction::ReturnImmediately;
            }
            _ => {}
        }
        match self.upstream_status {
            // Another provider may serve this model: routing
            // failover, not a malformed request.
            Some(404) => FailoverAction::NextProvider,
            Some(status) => classify_upstream_status(status, self.entitlement_denied),
            // Transport failure / timeout / local config: next provider.
            None => FailoverAction::NextProvider,
        }
    }
}

/// Why a provider was skipped before any upstream attempt, for
/// error precedence (last attempted error, then quota, then
/// circuit-open, then rate-limited) shared by the sequential and
/// hedged candidate loops.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SkipKind {
    Quota,
    RateLimited,
    Overloaded,
    /// Failover attempt budget spent; no further attempt may start.
    BudgetExhausted,
}

/// Keep the 429-class error with the earliest `Retry-After`:
/// when every provider is rate-limited, retrying at the earliest
/// provider's reset can succeed, so a later provider's longer
/// wait must not overwrite it.
fn keep_earliest_retry(slot: &mut Option<GatewayError>, err: GatewayError) {
    let keep = match slot {
        None => true,
        Some(prev) => {
            err.retry_after_secs.unwrap_or(u64::MAX)
                < prev.retry_after_secs.unwrap_or(u64::MAX)
        }
    };
    if keep {
        *slot = Some(err);
    }
}

/// Final failover error selection, shared by the sequential and
/// hedged loops. Mixed failures keep the documented precedence
/// (last attempted, then quota, then circuit-open, then
/// rate-limited), but an all-429 outcome stays 429 with the
/// earliest `Retry-After`: a circuit-open skip or a spent
/// failover budget must not flatten it to 503/502 and drop the
/// backoff the providers asked for.
fn select_failover_error(
    last_err: Option<GatewayError>,
    quota_err: Option<GatewayError>,
    overloaded_err: Option<GatewayError>,
    limited_err: Option<GatewayError>,
) -> GatewayError {
    let mut earliest_429: Option<GatewayError> = None;
    if let Some(e) = quota_err.clone() {
        keep_earliest_retry(&mut earliest_429, e);
    }
    if let Some(e) = limited_err.clone() {
        keep_earliest_retry(&mut earliest_429, e);
    }
    match &last_err {
        None => {
            if let Some(e) = earliest_429 {
                return e;
            }
        }
        Some(e) if e.effective_code() == "failover_budget_exhausted" => {
            if let Some(e429) = earliest_429 {
                return e429;
            }
        }
        _ => {}
    }
    if let Some(e) = last_err {
        return e;
    }
    if let Some(e) = quota_err {
        return e;
    }
    if let Some(e) = overloaded_err {
        return e;
    }
    if let Some(e) = limited_err {
        return e;
    }
    GatewayError::upstream("all_providers_failed")
}

/// One prepared hedged attempt (wave 14): gates passed, credential
/// leased, bucket charged, budget claimed. Owned by the attempt
/// thread while it calls upstream, returned to the coordinator
/// for exactly-once recording (winner/failure) or discard (loser).
struct PreparedHedgeAttempt {
    provider: ProviderConfig,
    permit: BreakerPermit,
    reservation: ratelimit::QuotaReservation,
    lease: Option<routing::CredentialLease>,
    secret: Option<String>,
    cancel: tls::RequestCancel,
}

/// Verdict for one hedged streaming attempt (wave 15), set by the
/// coordinator before it answers the attempt's private head sink.
/// The attempt thread reads it when its head sink fails to tell a
/// hedge loser (discard silently: no client bytes, no stream
/// monitor lifecycle, no usage) from a real client disconnect at
/// commit (partial usage + disconnect lifecycle, recorded once).
#[derive(Debug, Default)]
struct StreamHedgeGate {
    verdict: std::sync::atomic::AtomicU8,
}

impl StreamHedgeGate {
    // 0 = pending (the default verdict).
    const WON: u8 = 1;
    const LOST: u8 = 2;
    const CLIENT_GONE: u8 = 3;

    fn set(&self, verdict: u8) {
        self.verdict
            .store(verdict, std::sync::atomic::Ordering::SeqCst);
    }
    fn get(&self) -> u8 {
        self.verdict.load(std::sync::atomic::Ordering::SeqCst)
    }
    fn lost(&self) -> bool {
        self.get() == Self::LOST
    }
}

/// One hedged streaming attempt's coordinator channel events
/// (wave 15). Head and frame events carry an ack sender: the
/// attempt thread blocks until the coordinator has decided the
/// winner (head) or actually written the frame to the client
/// (frame), so monitor frame counts and exactly-once delivery
/// describe the real client, never a private buffer.
enum StreamHedgeEvent {
    Head {
        attempt: usize,
        status: u16,
        content_type: String,
        headers: Vec<(String, String)>,
        ack: std::sync::mpsc::Sender<u8>,
    },
    Frame {
        attempt: usize,
        frame: String,
        ack: std::sync::mpsc::Sender<bool>,
    },
    Done {
        attempt: usize,
        prepared: PreparedHedgeAttempt,
        result: Result<AttemptSuccess, AttemptError>,
        latency_ms: f64,
        panicked: bool,
    },
}

/// Outcome of attempting one provider in the failover loop.
enum ProviderResult {
    Served(ChatOutcome),
    /// Malformed-request class: return to the caller at once.
    ReturnImmediately(GatewayError),
    /// Provider skipped before any attempt (bucket empty).
    SkippedRateLimited(GatewayError),
    /// Provider skipped before any attempt (quota/pool exhausted).
    SkippedQuota(GatewayError),
    /// Provider attempted and failed; fail over.
    Failed(GatewayError),
}

/// Exact-cache config from the environment (opt-in; interim until
/// core config grows cache/guardrail sections, same convention as
/// credential discovery): `UNIFIED_GATEWAY_CACHE=1|true|on|yes`
/// enables with defaults, optional
/// `UNIFIED_GATEWAY_CACHE_TTL_SECS=<n>` overrides the TTL. Anything
/// else (including unset) leaves the cache disabled. Pure over the
/// `get` closure so it is unit-testable without touching the
/// process environment.
fn cache_config_from_env(get: impl Fn(&str) -> Option<String>) -> cache::CacheConfig {
    let enabled = get("UNIFIED_GATEWAY_CACHE")
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(),
                          "1" | "true" | "on" | "yes"))
        .unwrap_or(false);
    if !enabled {
        return cache::CacheConfig::default();
    }
    let mut config = cache::CacheConfig::enabled();
    if let Some(ttl) = get("UNIFIED_GATEWAY_CACHE_TTL_SECS")
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|secs| *secs > 0)
    {
        config.ttl = Duration::from_secs(ttl);
    }
    config
}

/// Guardrails from the environment: enabled with the safe defaults
/// unless `UNIFIED_GATEWAY_GUARDRAILS=off|0|false|no`;
/// `UNIFIED_GATEWAY_GUARDRAILS_JSON` carries a
/// [`guardrails::GuardrailConfig`] JSON object. A malformed JSON
/// config never silently disables protection: the defaults stay on
/// and the error is returned for the monitor. Pure over `get`.
fn guardrails_from_env(
    get: impl Fn(&str) -> Option<String>,
) -> (Option<guardrails::Guardrails>, Option<String>) {
    let disabled = get("UNIFIED_GATEWAY_GUARDRAILS")
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(),
                          "off" | "0" | "false" | "no"))
        .unwrap_or(false);
    if disabled {
        return (None, None);
    }
    match get("UNIFIED_GATEWAY_GUARDRAILS_JSON") {
        Some(text) if !text.trim().is_empty() => {
            match guardrails::GuardrailConfig::from_json(&text) {
                Ok(config) => (Some(guardrails::Guardrails::new(config)), None),
                Err(e) => (Some(guardrails::Guardrails::default()), Some(e)),
            }
        }
        _ => (Some(guardrails::Guardrails::default()), None),
    }
}

/// Wave-9 declarative config sections read from the config file
/// named by `UNIFIED_CONFIG` (core `Config` has no fields for them
/// yet — same interim convention as credential discovery and the
/// cache/guardrail env knobs): `"routing": {…}`,
/// `"virtual_keys": {"file": …, "required": bool}`,
/// `"embedding_models": [{"provider","model","kind"?}]`,
/// `"embedding_upstream": {"base_url","model","provider"?,"kind"?}`.
/// Env vars override the file. Returns the parsed JSON object (or
/// `None`); malformed sections are reported by the callers through
/// the bug monitor, never silently honoured.
fn declarative_config_file(get: impl Fn(&str) -> Option<String>) -> Option<Value> {
    let path = get("UNIFIED_CONFIG")?;
    let text = std::fs::read_to_string(path.trim()).ok()?;
    serde_json::from_str::<Value>(&text).ok().filter(Value::is_object)
}

fn env_flag(get: &impl Fn(&str) -> Option<String>, name: &str) -> Option<bool> {
    get(name).map(|v| matches!(v.trim().to_ascii_lowercase().as_str(),
                                "1" | "true" | "on" | "yes"))
}

/// Routing strategy from env/config-file. `Err` = a configured but
/// invalid value (caller records it and keeps strict priority —
/// loudly in the monitor, never a silent behaviour change).
fn routing_config_from(
    get: impl Fn(&str) -> Option<String>,
    file: Option<&Value>,
) -> Result<Option<DeclarativeRoutingConfig>, String> {
    if let Some(text) = get("UNIFIED_GATEWAY_ROUTING_JSON")
        .filter(|v| !v.trim().is_empty())
    {
        return serde_json::from_str::<DeclarativeRoutingConfig>(&text)
            .map(Some)
            .map_err(|e| format!("UNIFIED_GATEWAY_ROUTING_JSON invalid: {e}"));
    }
    if let Some(name) = get("UNIFIED_GATEWAY_ROUTING_STRATEGY")
        .filter(|v| !v.trim().is_empty())
    {
        let strategy = RoutingStrategy::parse(&name).ok_or_else(|| {
            format!("unknown routing strategy in UNIFIED_GATEWAY_ROUTING_STRATEGY: {}",
                    name.trim())
        })?;
        return Ok(Some(DeclarativeRoutingConfig { strategy, ..Default::default() }));
    }
    if let Some(section) = file.and_then(|f| f.get("routing")) {
        return serde_json::from_value::<DeclarativeRoutingConfig>(section.clone())
            .map(Some)
            .map_err(|e| format!("config \"routing\" section invalid: {e}"));
    }
    Ok(None)
}

/// One hedged-execution monitor event (wave 14). Structured
/// gateway-kind event with the true outcome (observed / ok /
/// skipped / failed / refused) and machine-readable details —
/// never the legacy error record, which classified informational
/// hedge events as failures with an unrelated browser next step
/// (found by comparing monitor output against live reality).
/// Details are ids, counts, statuses and reasons only; never
/// payloads, model output, or key material. Failure events carry
/// a cause plus an exact English next step.
fn hedge_monitor_event(
    bugs: &BugMonitor,
    code: &str,
    outcome: unified_core::bug_monitor::Outcome,
    details: &[(&str, String)],
) {
    use unified_core::bug_monitor::{BugEvent, Cause, EventKind, NextStep, Outcome, Phase, Section};
    let phase = match outcome {
        Outcome::Failed | Outcome::Refused | Outcome::Timeout => Phase::Error,
        _ => Phase::Finish,
    };
    let mut event =
        BugEvent::new(Section::Gateway, EventKind::Gateway, code, phase)
            .outcome(outcome);
    // A multi-word error string (config invalid) rides as the
    // cause detail, not a structured detail: detail_text would
    // hash-redact it as possible message text and lose the exact
    // cause. Our config errors are static strings, never echoes
    // of user input.
    let cause_detail = details
        .iter()
        .find(|(key, _)| *key == "error")
        .map(|(_, value)| value.clone());
    for (key, value) in details {
        if *key != "error" {
            event = event.detail_text(key, value);
        }
    }
    if phase == Phase::Error {
        let mut cause = Cause::new(code);
        if let Some(detail) = cause_detail {
            cause = cause.with_detail(detail);
        }
        event = event.cause(cause).next_step(NextStep::english(
            "Check the provider_failed event for the upstream status and provider, then check that provider.",
        ));
    }
    let _ = bugs.record_event_lossy(event);
}

/// Hedged-execution policy from env/config-file (wave 14).
/// Env wins over the file: `UNIFIED_GATEWAY_HEDGE=1|true|on|yes`
/// enables (defaults: 250 ms delay, 2 concurrent attempts),
/// `UNIFIED_GATEWAY_HEDGE_DELAY_MS` / `UNIFIED_GATEWAY_HEDGE_MAX_ATTEMPTS`
/// tune it, `=0|false|off|no` disables even when the file enables
/// it. The file form is `"hedging": {"enabled": bool,
/// "delay_ms": n, "max_attempts": n}`. Anything configured but
/// invalid is an `Err` (caller records it and keeps hedging
/// disabled — duplicated upstream work is never enabled by a
/// typo). Pure over `get` for unit tests.
fn hedge_config_from(
    get: impl Fn(&str) -> Option<String>,
    file: Option<&Value>,
) -> Result<HedgePolicy, String> {
    let mut policy = match file.and_then(|f| f.get("hedging")) {
        Some(section) => serde_json::from_value::<HedgePolicy>(section.clone())
            .map_err(|e| format!("config \"hedging\" section invalid: {e}"))?,
        None => HedgePolicy::default(),
    };
    if let Some(raw) = get("UNIFIED_GATEWAY_HEDGE").filter(|v| !v.trim().is_empty()) {
        policy.enabled = match raw.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "on" | "yes" => true,
            "0" | "false" | "off" | "no" => false,
            _ => {
                return Err(
                    "UNIFIED_GATEWAY_HEDGE must be 1/true/on/yes or 0/false/off/no"
                        .to_string(),
                )
            }
        };
    }
    if let Some(raw) = get("UNIFIED_GATEWAY_HEDGE_DELAY_MS")
        .filter(|v| !v.trim().is_empty())
    {
        policy.delay_ms = raw.trim().parse::<u64>().map_err(|_| {
            "UNIFIED_GATEWAY_HEDGE_DELAY_MS must be a non-negative integer".to_string()
        })?;
    }
    if let Some(raw) = get("UNIFIED_GATEWAY_HEDGE_MAX_ATTEMPTS")
        .filter(|v| !v.trim().is_empty())
    {
        policy.max_attempts = raw.trim().parse::<usize>().map_err(|_| {
            "UNIFIED_GATEWAY_HEDGE_MAX_ATTEMPTS must be a positive integer".to_string()
        })?;
        if policy.max_attempts == 0 {
            return Err(
                "UNIFIED_GATEWAY_HEDGE_MAX_ATTEMPTS must be a positive integer"
                    .to_string(),
            );
        }
    }
    Ok(policy.sanitized())
}

/// `(keys_file, required)` from env/config-file.
fn virtual_keys_config_from(
    get: impl Fn(&str) -> Option<String>,
    file: Option<&Value>,
) -> (Option<String>, bool) {
    let section = file.and_then(|f| f.get("virtual_keys"));
    let file_path = get("UNIFIED_GATEWAY_VIRTUAL_KEYS_FILE")
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .or_else(|| section
            .and_then(|v| v.get("file"))
            .and_then(Value::as_str)
            .map(str::to_string));
    let required = env_flag(&get, "UNIFIED_GATEWAY_REQUIRE_VIRTUAL_KEY")
        .or_else(|| section
            .and_then(|v| v.get("required"))
            .and_then(Value::as_bool))
        .unwrap_or(false);
    (file_path, required)
}

/// Embedding registrations from env/config-file:
/// `(models, dedicated_providers)`.
fn embedding_config_from(
    get: impl Fn(&str) -> Option<String>,
    file: Option<&Value>,
) -> (Vec<embeddings::EmbeddingModel>, Vec<ProviderConfig>) {
    let mut models = Vec::new();
    let mut providers = Vec::new();
    let kind_of = |name: Option<&str>| match name {
        Some("ollama") | Some("ollama_native") => embeddings::UpstreamKind::OllamaNative,
        Some("gemini") | Some("google") => embeddings::UpstreamKind::Gemini,
        _ => embeddings::UpstreamKind::OpenAi,
    };
    if let Some(list) = file
        .and_then(|f| f.get("embedding_models"))
        .and_then(Value::as_array)
    {
        for row in list {
            if let (Some(provider), Some(model)) = (
                row.get("provider").and_then(Value::as_str),
                row.get("model").and_then(Value::as_str),
            ) {
                models.push(embeddings::EmbeddingModel::new(
                    provider, model, kind_of(row.get("kind").and_then(Value::as_str))));
            }
        }
    }
    // UNIFIED_GATEWAY_EMBEDDING_MODELS=provider:model[:ollama],…
    if let Some(spec) = get("UNIFIED_GATEWAY_EMBEDDING_MODELS") {
        for entry in spec.split(',').map(str::trim).filter(|v| !v.is_empty()) {
            let parts: Vec<&str> = entry.split(':').collect();
            if parts.len() >= 2 && !parts[0].is_empty() && !parts[1].is_empty() {
                models.push(embeddings::EmbeddingModel::new(
                    parts[0], parts[1], kind_of(parts.get(2).copied())));
            }
        }
    }
    // Dedicated upstream (env wins over the file section): a
    // provider that serves embeddings only, never chat candidates.
    let upstream = match (
        get("UNIFIED_GATEWAY_EMBEDDING_UPSTREAM").filter(|v| !v.trim().is_empty()),
        get("UNIFIED_GATEWAY_EMBEDDING_MODEL").filter(|v| !v.trim().is_empty()),
    ) {
        (Some(base), Some(model)) => Some((
            "embedding-upstream".to_string(),
            base.trim().to_string(),
            model.trim().to_string(),
            kind_of(get("UNIFIED_GATEWAY_EMBEDDING_KIND").as_deref()),
            get("UNIFIED_GATEWAY_EMBEDDING_API_KEY_ENV"),
        )),
        _ => file.and_then(|f| f.get("embedding_upstream")).and_then(|u| {
            Some((
                u.get("provider").and_then(Value::as_str)
                    .unwrap_or("embedding-upstream").to_string(),
                u.get("base_url").and_then(Value::as_str)?.to_string(),
                u.get("model").and_then(Value::as_str)?.to_string(),
                kind_of(u.get("kind").and_then(Value::as_str)),
                u.get("api_key_env").and_then(Value::as_str).map(str::to_string),
            ))
        }),
    };
    if let Some((provider_id, base_url, model, kind, api_key_env)) = upstream {
        providers.push(ProviderConfig {
            id: provider_id.clone(),
            // The dedicated provider's kind must match its embedding
            // wire shape, or auth/endpoint construction (wave 16)
            // would send an Ollama/Gemini upstream an OpenAI call.
            kind: match kind {
                embeddings::UpstreamKind::OllamaNative => "ollama".into(),
                embeddings::UpstreamKind::Gemini => "gemini".into(),
                embeddings::UpstreamKind::OpenAi => "openai".into(),
            },
            base_url,
            api_key_env,
            models: vec![model.clone()],
            priority: 100,
            enabled: true,
        });
        models.push(embeddings::EmbeddingModel::new(provider_id, model, kind));
    }
    (models, providers)
}

/// Map a virtual-key denial onto the structured gateway error
/// shape, preserving the denial's machine code and retry hint.
fn denial_error(denial: &virtual_keys::Denial) -> GatewayError {
    let kind = match denial.status {
        401 => ErrorKind::Authentication,
        403 => ErrorKind::Permission,
        429 if denial.code == "quota_exceeded" => ErrorKind::QuotaExceeded,
        429 => ErrorKind::RateLimited,
        400 => ErrorKind::InvalidRequest,
        _ => ErrorKind::Upstream,
    };
    let mut e = GatewayError::new(kind, denial.message.clone());
    e.code = Some(denial.code.to_string());
    if let Some(scope) = denial.scope {
        e.param = Some(match scope {
            virtual_keys::Scope::Key => "virtual_key",
            virtual_keys::Scope::Team => "team",
        }.into());
    }
    e.retry_after_secs = denial.retry_after_secs.map(|s| s.max(1));
    e
}

/// Extract the caller's credential from request headers:
/// `Authorization: Bearer …` first, then `x-api-key`. Header names
/// are case-insensitive; the value is returned verbatim (never
/// logged by this crate).
pub fn api_key_from_headers(headers: &[(String, String)]) -> Option<String> {
    let mut x_api_key = None;
    for (name, value) in headers {
        if name.eq_ignore_ascii_case("authorization") {
            let v = value.trim();
            if let Some(token) = v.strip_prefix("Bearer ")
                .or_else(|| v.strip_prefix("bearer "))
            {
                let token = token.trim();
                if !token.is_empty() {
                    return Some(token.to_string());
                }
            }
        } else if name.eq_ignore_ascii_case("x-api-key")
            || name.eq_ignore_ascii_case("x-goog-api-key")
        {
            let v = value.trim();
            if !v.is_empty() {
                x_api_key = Some(v.to_string());
            }
        }
    }
    x_api_key
}

/// Constant-time-ish equality for the admin token (lengths are not
/// secret; content comparison does not short-circuit).
fn token_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..a.len() {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

impl Gateway {
    pub fn new(config: Config) -> Self {
        let breaker_config = BreakerConfig::default();
        let pool_config = CredentialPoolConfig::default();
        let mut registry = HealthRegistry::new();
        // Config pass-through: opt-in same-priority rotation
        // (`"same_priority_rotation": true` in unified.json; default
        // off = strict priority). Logic lives in routing.rs.
        registry.set_same_priority_rotation(config.same_priority_rotation);
        let mut credential_refs: HashMap<String, Vec<CredRef>> = HashMap::new();
        for provider in &config.providers {
            registry.register_breaker(
                &provider.id,
                CircuitBreaker::with_config(breaker_config.clone()),
            );
            if providers::ProviderKind::parse(&provider.kind).is_pooled() {
                let (specs, refs) = discover_credentials(provider);
                if !specs.is_empty() {
                    registry.register_pool(
                        &provider.id,
                        CredentialPool::with_config(
                            specs.iter().map(spec_to_entry).collect(),
                            pool_config.clone(),
                        ),
                    );
                    credential_refs.insert(provider.id.clone(), refs);
                }
            }
        }
        let bugs = BugMonitor::new();
        let (guardrails, guardrail_config_error) =
            guardrails_from_env(|name| std::env::var(name).ok());
        if let Some(error) = guardrail_config_error {
            // The error string never echoes the config input.
            bugs.record("gateway", "guardrail_config_invalid", &error);
        }
        // Wave-9 wiring from env / declarative config sections.
        let get_env = |name: &str| std::env::var(name).ok();
        let file_config = declarative_config_file(get_env);
        match routing_config_from(get_env, file_config.as_ref()) {
            Ok(Some(declarative)) => {
                registry.apply_declarative_config(&declarative);
            }
            Ok(None) => {}
            Err(error) => bugs.record("gateway", "routing_config_invalid", &error),
        }
        let hedge_policy = match hedge_config_from(get_env, file_config.as_ref()) {
            Ok(policy) => policy,
            Err(error) => {
                // Fail safe: an invalid hedge config never enables
                // duplicated upstream work; it stays disabled and
                // says so in the monitor.
                hedge_monitor_event(
                    &bugs,
                    "hedge_config_invalid",
                    unified_core::bug_monitor::Outcome::Failed,
                    &[("error", error.clone())],
                );
                HedgePolicy::default()
            }
        };
        let (keys_file, mut virtual_keys_required) =
            virtual_keys_config_from(get_env, file_config.as_ref());
        let virtual_keys = match &keys_file {
            Some(path) => match virtual_keys::VirtualKeyStore::load(
                std::path::Path::new(path),
            ) {
                Ok(store) => Some(Arc::new(store)),
                Err(error) => {
                    // Fail closed: an unreadable keys file must not
                    // silently open the gateway. An empty store
                    // rejects every virtual key; `required` (forced
                    // on here) rejects everything else too.
                    bugs.record("gateway", "virtual_keys_load_failed", &error);
                    virtual_keys_required = true;
                    Some(Arc::new(virtual_keys::VirtualKeyStore::in_memory()))
                }
            },
            None if virtual_keys_required => {
                Some(Arc::new(virtual_keys::VirtualKeyStore::in_memory()))
            }
            None => None,
        };
        let admin_token = get_env("UNIFIED_GATEWAY_ADMIN_TOKEN")
            .or_else(|| get_env("UNIFIED_ADMIN_TOKEN"))
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let (embedding_models, embedding_providers) =
            embedding_config_from(get_env, file_config.as_ref());
        let prices = ledger::default_usage_path()
            .map(|usage| ledger::PriceMap::load(&ledger::default_prices_path(&usage)))
            .unwrap_or_default();
        // Wave 18 env configuration (gateway-local; core schema
        // untouched). Invalid values are recorded secret-free in
        // the monitor and ignored, never silently half-applied.
        let wave18_started = now_ms();
        let mut provider_overrides: HashMap<String, ProviderOverride> = HashMap::new();
        let mut global_proxy: Option<wave18::ProxyConfig> = None;
        if let Some(raw) = get_env("UNIFIED_GATEWAY_PROXY").filter(|v| !v.trim().is_empty()) {
            match wave18::ProxyConfig::parse(&raw) {
                Ok(proxy) => global_proxy = Some(proxy),
                Err(e) => bugs.record("gateway", "proxy_config_invalid", &e),
            }
        }
        for provider in &config.providers {
            let env_name = format!(
                "UNIFIED_GATEWAY_PROXY_{}",
                provider.id.to_ascii_uppercase().replace(|c: char| !c.is_ascii_alphanumeric(), "_")
            );
            if let Some(raw) = get_env(&env_name).filter(|v| !v.trim().is_empty()) {
                if raw.trim().eq_ignore_ascii_case("none")
                    || raw.trim().eq_ignore_ascii_case("direct")
                {
                    provider_overrides.entry(provider.id.clone()).or_default().proxy_disabled = true;
                } else {
                    match wave18::ProxyConfig::parse(&raw) {
                        Ok(proxy) => {
                            provider_overrides.entry(provider.id.clone()).or_default().proxy =
                                Some(proxy);
                        }
                        Err(e) => bugs.record("gateway", "proxy_config_invalid", &e),
                    }
                }
            }
            let salt_env = format!(
                "UNIFIED_GATEWAY_SESSION_SALT_{}",
                provider.id.to_ascii_uppercase().replace(|c: char| !c.is_ascii_alphanumeric(), "_")
            );
            if let Some(salt) = get_env(&salt_env).filter(|v| !v.trim().is_empty()) {
                provider_overrides.entry(provider.id.clone()).or_default().session_salt =
                    Some(salt);
            }
        }
        if let Some(raw) = get_env("UNIFIED_GATEWAY_PROVIDER_HEADERS_JSON") {
            match serde_json::from_str::<Value>(&raw) {
                Ok(Value::Object(by_provider)) => {
                    for (provider_id, headers) in by_provider {
                        if let Value::Object(headers) = headers {
                            for (name, value) in headers {
                                if let Some(value) = value.as_str() {
                                    match wave18::validate_custom_header(&name, value) {
                                        Ok(()) => provider_overrides
                                            .entry(provider_id.clone())
                                            .or_default()
                                            .headers
                                            .push((name, value.to_string())),
                                        Err(e) => bugs.record(
                                            "gateway", "provider_header_invalid", &e),
                                    }
                                }
                            }
                        }
                    }
                }
                _ => bugs.record(
                    "gateway", "provider_headers_invalid",
                    "UNIFIED_GATEWAY_PROVIDER_HEADERS_JSON is not a JSON object"),
            }
        }
        if let Some(raw) = get_env("UNIFIED_GATEWAY_PROVIDER_HEADER_ENV_JSON") {
            match serde_json::from_str::<Value>(&raw) {
                Ok(Value::Object(by_provider)) => {
                    for (provider_id, headers) in by_provider {
                        if let Value::Object(headers) = headers {
                            for (name, env_var) in headers {
                                if let Some(env_var) = env_var.as_str() {
                                    match wave18::validate_custom_header(&name, "x") {
                                        Ok(()) => provider_overrides
                                            .entry(provider_id.clone())
                                            .or_default()
                                            .header_env
                                            .push((name, env_var.to_string())),
                                        Err(e) => bugs.record(
                                            "gateway", "provider_header_invalid", &e),
                                    }
                                }
                            }
                        }
                    }
                }
                _ => bugs.record(
                    "gateway", "provider_headers_invalid",
                    "UNIFIED_GATEWAY_PROVIDER_HEADER_ENV_JSON is not a JSON object"),
            }
        }
        let no_proxy = get_env("UNIFIED_GATEWAY_NO_PROXY")
            .or_else(|| get_env("NO_PROXY"))
            .or_else(|| get_env("no_proxy"))
            .unwrap_or_default();
        let egress = wave18::EgressPolicy {
            allow_host_suffixes: get_env("UNIFIED_GATEWAY_EGRESS_ALLOW_HOSTS")
                .map(|v| {
                    v.split(',').map(|h| h.trim().to_string())
                        .filter(|h| !h.is_empty()).collect()
                })
                .unwrap_or_default(),
            deny_private_ips: matches!(
                get_env("UNIFIED_GATEWAY_EGRESS_DENY_PRIVATE").as_deref(),
                Some("1") | Some("true")),
            deny_loopback: matches!(
                get_env("UNIFIED_GATEWAY_EGRESS_DENY_LOOPBACK").as_deref(),
                Some("1") | Some("true")),
        };
        let affinity_ttl = get_env("UNIFIED_GATEWAY_SESSION_AFFINITY_TTL_MS")
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(3_600_000);
        let instance_id = get_env("UNIFIED_GATEWAY_INSTANCE_ID")
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| {
                format!("gw-{:016x}", routing::session_hash(&format!(
                    "{}-{}",
                    std::process::id(),
                    wave18_started
                )))
            });
        Self {
            config,
            routing: Mutex::new(registry),
            credential_refs: Mutex::new(credential_refs),
            breaker_config,
            pool_config,
            upstream_timeout: Duration::from_secs(60),
            max_failover_attempts: 16,
            hedge_policy,
            bugs,
            limiter: RateLimiter::default(),
            limits: Limits::default(),
            guardrails,
            cache: cache::ResponseCache::new(
                cache_config_from_env(|name| std::env::var(name).ok())),
            virtual_keys,
            virtual_keys_required,
            admin_token,
            embedding_models: Mutex::new(embedding_models),
            embedding_providers: Mutex::new(embedding_providers),
            prices,
            routing_seed: AtomicU64::new(
                unified_core::now_ms() as u64 ^ 0x9e37_79b9_7f4a_7c15),
            provider_overrides: Mutex::new(provider_overrides),
            global_proxy: Mutex::new(global_proxy),
            no_proxy: Mutex::new(no_proxy),
            egress: Mutex::new(egress),
            affinity: Mutex::new(wave18::SessionAffinity::new(affinity_ttl, 4096)),
            metrics: Mutex::new(wave18::MetricsRegistry::new(wave18_started)),
            events: Mutex::new(wave18::EventRing::default()),
            ha: Mutex::new(wave18::HaState::new(instance_id, wave18_started)),
            config_history: Mutex::new(std::collections::VecDeque::new()),
            discovered_models: Mutex::new(HashMap::new()),
            provider_rows: Mutex::new(ProviderRowOverlay::default()),
            oidc: Mutex::new(wave19::OidcConfig::from_env(|name| {
                std::env::var(name).ok()
            })),
            oidc_endpoints: Mutex::new(None),
            pending_logins: Mutex::new(wave19::PendingLogins::default()),
            sessions: Mutex::new(wave19::SessionStore::default()),
            audit: Mutex::new(wave19::AuditChain::default()),
            inspector: Mutex::new(wave19::InspectorRing::default()),
            spans: Mutex::new(wave19::SpanRing::default()),
            otlp_push: Mutex::new(wave19::OtlpPushConfig::from_env(|name| {
                std::env::var(name).ok()
            })),
            otlp_stats: Mutex::new(json!({"pushes": 0, "failures": 0})),
            otlp_stop: std::sync::atomic::AtomicBool::new(false),
            vertex_tokens: cloud::VertexTokenCache::new(),
            dns_cache: Mutex::new(HashMap::new()),
            dns_pin_enabled: matches!(
                get_env("UNIFIED_GATEWAY_DNS_PIN").as_deref(),
                Some("1") | Some("true")),
            runtime_options: Mutex::new(options::RuntimeOptions::default()),
            global_quota_window: Mutex::new((0, 0)),
        }
    }

    /// Enable/configure the exact response cache + singleflight
    /// (opt-in; **disabled by default**). Builder-time only: any
    /// already-cached entries are dropped. Deterministic requests
    /// only — see the module docs and [`cache::eligibility`].
    pub fn with_cache(mut self, config: cache::CacheConfig) -> Self {
        self.cache = cache::ResponseCache::new(config);
        self
    }
    /// The active cache configuration (`enabled: false` by default).
    pub fn cache_config(&self) -> &cache::CacheConfig {
        self.cache.config()
    }
    /// Cache counters (hits/misses/coalesced/stores/…).
    pub fn cache_stats(&self) -> cache::CacheStats {
        self.cache.stats()
    }
    /// Drop every cached entry (in-flight leaders still complete
    /// and may store their result).
    pub fn clear_cache(&self) {
        self.cache.clear();
    }

    /// Configure the guardrails pipeline (enabled with the safe
    /// defaults unless [`Gateway::without_guardrails`] is used).
    pub fn with_guardrails(mut self, config: guardrails::GuardrailConfig) -> Self {
        self.guardrails = Some(guardrails::Guardrails::new(config));
        self
    }
    /// Disable guardrails entirely: prompts and replies pass
    /// through unmasked and unblocked.
    pub fn without_guardrails(mut self) -> Self {
        self.guardrails = None;
        self
    }
    /// The active guardrail configuration; `None` when disabled.
    pub fn guardrails_config(&self) -> Option<&guardrails::GuardrailConfig> {
        self.guardrails.as_ref().map(|g| &g.config)
    }

    /// Configure virtual keys (wave 9). `required` rejects
    /// anonymous / non-`sk-` credentials at ingress; otherwise only
    /// presented `sk-…` keys are authorized and other credentials
    /// keep the legacy path.
    pub fn with_virtual_keys(
        mut self,
        store: Arc<virtual_keys::VirtualKeyStore>,
        required: bool,
    ) -> Self {
        self.virtual_keys = Some(store);
        self.virtual_keys_required = required;
        self
    }
    /// The configured virtual-key store, if any (admin CRUD and
    /// diagnostics go through it; summaries never carry secrets).
    pub fn virtual_key_store(&self) -> Option<Arc<virtual_keys::VirtualKeyStore>> {
        self.virtual_keys.clone()
    }
    pub fn virtual_keys_required(&self) -> bool {
        self.virtual_keys_required
    }
    /// Set/clear the admin token gating `/admin/virtual-keys*`.
    /// `None`/empty = endpoints fail closed (503).
    pub fn with_admin_token(mut self, token: Option<String>) -> Self {
        self.admin_token = token
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        self
    }
    /// Price map for virtual-key budget estimate/settle (default:
    /// `prices.json` beside the usage file / `$UNIFIED_PRICES_FILE`).
    pub fn with_price_map(mut self, prices: ledger::PriceMap) -> Self {
        self.prices = prices;
        self
    }
    /// Select the routing strategy (config selection; default
    /// strict priority). See module docs for the honest caps.
    pub fn with_routing_strategy(self, strategy: RoutingStrategy) -> Self {
        self.routing.lock().unwrap().set_strategy(strategy);
        self
    }
    /// Apply a full declarative routing config (strategy + fallback
    /// policy + strategy tunables).
    pub fn with_declarative_routing(self, config: &DeclarativeRoutingConfig) -> Self {
        self.routing.lock().unwrap().apply_declarative_config(config);
        self
    }
    pub fn routing_strategy(&self) -> RoutingStrategy {
        self.routing.lock().unwrap().strategy()
    }
    /// Explicitly declare an embedding model on an existing
    /// provider (the capability flag; fail-closed otherwise).
    pub fn register_embedding_model(&self, entry: embeddings::EmbeddingModel) {
        let mut models = self.embedding_models.lock().unwrap();
        models.retain(|e| !(e.provider_id == entry.provider_id && e.model == entry.model));
        models.push(entry);
    }
    /// Register a dedicated embedding-only provider + model. The
    /// provider never becomes a chat candidate.
    pub fn with_embedding_provider(
        self,
        provider: ProviderConfig,
        entry: embeddings::EmbeddingModel,
    ) -> Self {
        self.embedding_providers.lock().unwrap().push(provider);
        self.register_embedding_model(entry);
        self
    }
    /// Capability registry snapshot: chat models from provider
    /// config, embedding models only from explicit registration.
    pub fn capability_registry(&self) -> embeddings::CapabilityRegistry {
        let effective = self.effective_providers();
        let mut registry = embeddings::CapabilityRegistry::from_providers(
            &effective);
        for entry in self.embedding_models.lock().unwrap().iter() {
            registry.register_embedding(entry.clone());
        }
        registry
    }

    /// Override rate limits (per API key, per provider). Any quota
    /// already configured with [`Gateway::with_quota`] is preserved.
    pub fn with_rate_limits(mut self, per_key: BucketConfig, per_provider: BucketConfig) -> Self {
        let quota = self.limiter.quota;
        let window = self.limiter.quota_window_ms;
        self.limiter = RateLimiter::new(per_key, per_provider);
        if let Some(q) = quota {
            self.limiter = self.limiter.with_quota(q, window);
        }
        self
    }
    pub fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    /// Per-key / per-provider usage quota over `window_ms`, enforced
    /// pre-flight in the request path (see module docs).
    pub fn with_quota(mut self, quota: Quota, window_ms: u64) -> Self {
        // Builder-time only, before traffic (limiter owns buckets).
        let per_key = self.limiter.per_key;
        let per_provider = self.limiter.per_provider;
        self.limiter = RateLimiter::new(per_key, per_provider).with_quota(quota, window_ms);
        self
    }

    /// Token/cost quota for one provider (routing pressure): when
    /// exhausted the provider is skipped for the next candidate.
    pub fn with_provider_quota(self, provider_id: &str, quota: QuotaState) -> Self {
        self.routing.lock().unwrap().set_quota(provider_id, quota);
        self
    }

    /// Register (or replace) a provider's credential pool. Replaces
    /// any auto-discovered pool for that provider.
    pub fn with_credential_pool(self, provider_id: &str, specs: Vec<CredentialSpec>) -> Self {
        self.register_credential_pool(provider_id, specs);
        self
    }
    pub fn register_credential_pool(&self, provider_id: &str, specs: Vec<CredentialSpec>) {
        let refs: Vec<CredRef> = specs
            .iter()
            .map(|sp| CredRef { id: sp.id.clone(), env_var: sp.env_var.clone(), split_index: None })
            .collect();
        let pool = CredentialPool::with_config(
            specs.iter().map(spec_to_entry).collect(),
            self.pool_config.clone(),
        );
        self.routing.lock().unwrap().register_pool(provider_id, pool);
        self.credential_refs.lock().unwrap().insert(provider_id.to_string(), refs);
    }

    /// Builder-time breaker tunables for every provider (resets
    /// breaker state; call before traffic).
    pub fn with_breaker_config(mut self, config: BreakerConfig) -> Self {
        self.breaker_config = config;
        let mut registry = self.routing.lock().unwrap();
        for provider in &self.config.providers {
            registry.register_breaker(
                &provider.id,
                CircuitBreaker::with_config(self.breaker_config.clone()),
            );
        }
        drop(registry);
        self
    }

    /// Builder-time credential-pool tunables (cooldowns etc.).
    /// Rebuilds pools from their registered specs, preserving labels
    /// and env refs; per-credential quota state resets.
    pub fn with_pool_config(mut self, config: CredentialPoolConfig) -> Self {
        self.pool_config = config;
        let refs_map = self.credential_refs.lock().unwrap().clone();
        let mut registry = self.routing.lock().unwrap();
        for (provider_id, refs) in &refs_map {
            // Preserve tier/weight from the existing pool snapshot.
            let snapshot = registry.pool(provider_id).map(|pool| pool.snapshot_at(now_ms()));
            let entries: Vec<CredentialEntry> = refs
                .iter()
                .enumerate()
                .map(|(i, r)| {
                    let mut e = CredentialEntry::new(r.id.clone());
                    if let Some(snap) = snapshot.as_ref().and_then(|v| v.get(i)) {
                        e = e.with_priority(snap.priority).with_weight(snap.weight);
                        if !snap.enabled {
                            e = e.disabled();
                        }
                    }
                    e
                })
                .collect();
            registry.register_pool(
                provider_id,
                CredentialPool::with_config(entries, self.pool_config.clone()),
            );
        }
        drop(registry);
        self
    }

    /// Per-attempt upstream deadline (default 60s). A timed-out
    /// attempt fails over like a 5xx and is reported as `timeout`.
    pub fn with_upstream_timeout(mut self, timeout: Duration) -> Self {
        self.upstream_timeout = timeout.max(Duration::from_millis(1));
        self
    }

    /// Cap total upstream attempts per request across providers and
    /// credential rotations (default 16, minimum 1). When the
    /// budget is spent the request stops failing over and returns
    /// the best error so far, with a `failover_budget_exhausted`
    /// monitor record.
    pub fn with_max_failover_attempts(mut self, attempts: usize) -> Self {
        self.max_failover_attempts = attempts.max(1);
        self
    }

    /// Configure hedged execution (wave 14; disabled by default,
    /// see module docs). The policy is sanitized: delay capped at
    /// 60 s, concurrent attempts clamped to 1..=4.
    pub fn with_hedge_policy(mut self, policy: HedgePolicy) -> Self {
        self.hedge_policy = policy.sanitized();
        self
    }
    /// The active hedge policy (`enabled: false` by default).
    pub fn hedge_policy(&self) -> HedgePolicy {
        self.hedge_policy
    }

    // -----------------------------------------------------------------
    // Wave 18: proxy / custom headers / egress / affinity / HA / metrics
    // -----------------------------------------------------------------

    fn record_event(&self, kind: &str, fields: Value) {
        self.events.lock().unwrap().push(now_ms(), kind, fields);
    }

    fn record_history(&self, action: &str, summary: &str) {
        let state = self.wave18_state_json();
        let entry = wave18::history_entry(now_ms(), action, summary, &state);
        let mut history = self.config_history.lock().unwrap();
        history.push_back(entry);
        while history.len() > 64 {
            history.pop_front();
        }
    }

    /// Set/replace one provider's proxy at runtime. `None` or
    /// `"none"`/`"direct"` disables proxying for that provider
    /// (beating the global proxy); a URL sets it. Recorded in
    /// config history with the password redacted.
    pub fn set_provider_proxy(
        &self,
        provider_id: &str,
        proxy_url: Option<&str>,
    ) -> Result<(), String> {
        let mut overrides = self.provider_overrides.lock().unwrap();
        let entry = overrides.entry(provider_id.to_string()).or_default();
        match proxy_url.map(str::trim).filter(|v| !v.is_empty()) {
            None => {
                entry.proxy = None;
                entry.proxy_disabled = true;
            }
            Some(raw) if raw.eq_ignore_ascii_case("none") || raw.eq_ignore_ascii_case("direct") => {
                entry.proxy = None;
                entry.proxy_disabled = true;
            }
            Some(raw) => {
                entry.proxy = Some(wave18::ProxyConfig::parse(raw)?);
                entry.proxy_disabled = false;
            }
        }
        drop(overrides);
        self.record_history("provider_proxy", &format!("provider={provider_id}"));
        self.record_event("config_change", json!({"action": "provider_proxy",
            "provider": provider_id}));
        Ok(())
    }

    /// Builder form of [`Gateway::set_provider_proxy`].
    pub fn try_with_provider_proxy(
        self,
        provider_id: &str,
        proxy_url: Option<&str>,
    ) -> Result<Self, String> {
        self.set_provider_proxy(provider_id, proxy_url)?;
        Ok(self)
    }

    /// Global proxy for every provider without its own override
    /// (subject to NO_PROXY). `None` clears it.
    pub fn set_global_proxy(&self, proxy_url: Option<&str>) -> Result<(), String> {
        let parsed = match proxy_url.map(str::trim).filter(|v| !v.is_empty()) {
            None => None,
            Some(raw) => Some(wave18::ProxyConfig::parse(raw)?),
        };
        *self.global_proxy.lock().unwrap() = parsed;
        self.record_history("global_proxy", "global proxy updated");
        Ok(())
    }

    pub fn try_with_global_proxy(self, proxy_url: Option<&str>) -> Result<Self, String> {
        self.set_global_proxy(proxy_url)?;
        Ok(self)
    }

    pub fn set_no_proxy(&self, list: &str) {
        *self.no_proxy.lock().unwrap() = list.to_string();
    }

    /// Replace one provider's custom upstream headers (validated:
    /// auth/framing headers are gateway-owned and refused).
    pub fn set_provider_headers(
        &self,
        provider_id: &str,
        headers: Vec<(String, String)>,
    ) -> Result<(), String> {
        for (name, value) in &headers {
            wave18::validate_custom_header(name, value)?;
        }
        self.provider_overrides
            .lock().unwrap()
            .entry(provider_id.to_string())
            .or_default()
            .headers = headers;
        self.record_history("provider_headers", &format!("provider={provider_id}"));
        Ok(())
    }

    pub fn try_with_provider_headers(
        self,
        provider_id: &str,
        headers: Vec<(String, String)>,
    ) -> Result<Self, String> {
        self.set_provider_headers(provider_id, headers)?;
        Ok(self)
    }

    /// Custom header whose value is read from `env_var` at call
    /// time (secret custody stays in the environment).
    pub fn set_provider_header_env(
        &self,
        provider_id: &str,
        name: &str,
        env_var: &str,
    ) -> Result<(), String> {
        wave18::validate_custom_header(name, "x")?;
        let mut overrides = self.provider_overrides.lock().unwrap();
        let entry = overrides.entry(provider_id.to_string()).or_default();
        entry.header_env.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
        entry.header_env.push((name.to_string(), env_var.to_string()));
        drop(overrides);
        self.record_history("provider_header_env", &format!("provider={provider_id}"));
        Ok(())
    }

    /// Extra path prefix for one provider (prefixed gateways).
    pub fn set_provider_path_prefix(&self, provider_id: &str, prefix: Option<&str>) {
        let cleaned = prefix
            .map(|p| format!("/{}", p.trim().trim_matches('/')))
            .filter(|p| p.len() > 1);
        self.provider_overrides
            .lock().unwrap()
            .entry(provider_id.to_string())
            .or_default()
            .path_prefix = cleaned;
        self.record_history("provider_path_prefix", &format!("provider={provider_id}"));
    }

    pub fn set_egress_policy(&self, policy: wave18::EgressPolicy) {
        *self.egress.lock().unwrap() = policy;
        self.record_history("egress_policy", "egress policy updated");
    }

    pub fn with_egress_policy(self, policy: wave18::EgressPolicy) -> Self {
        self.set_egress_policy(policy);
        self
    }

    pub fn egress_policy(&self) -> wave18::EgressPolicy {
        self.egress.lock().unwrap().clone()
    }

    /// Session-affinity TTL/bound (`ttl_ms = 0` disables pinning).
    pub fn set_session_affinity(&self, ttl_ms: u64, max_entries: usize) {
        *self.affinity.lock().unwrap() =
            wave18::SessionAffinity::new(ttl_ms, max_entries);
        self.record_history("session_affinity", "affinity settings updated");
    }

    pub fn with_session_affinity(self, ttl_ms: u64, max_entries: usize) -> Self {
        self.set_session_affinity(ttl_ms, max_entries);
        self
    }

    pub fn set_instance_id(&self, instance_id: &str) {
        self.ha.lock().unwrap().instance_id = instance_id.to_string();
    }

    /// Drain mode (HA): data-plane requests get 503 +
    /// `Retry-After`, `/healthz` stays 200, `/readyz` goes 503,
    /// in-flight requests finish. Undrain resumes serving.
    pub fn set_draining(&self, draining: bool, reason: Option<&str>) {
        {
            let mut ha = self.ha.lock().unwrap();
            ha.draining = draining;
            ha.drain_reason = if draining {
                reason.map(str::to_string)
            } else {
                None
            };
            ha.heartbeat_at_ms = now_ms();
        }
        self.record_event(
            if draining { "drain_started" } else { "drain_ended" },
            json!({"reason": reason}),
        );
        self.record_history(
            if draining { "drain" } else { "undrain" },
            reason.unwrap_or(""),
        );
    }

    pub fn is_draining(&self) -> bool {
        self.ha.lock().unwrap().draining
    }

    // -----------------------------------------------------------------
    // Wave 19: provider rows, OIDC, inspector/traces, OTLP, deployment
    // -----------------------------------------------------------------

    /// Effective provider rows: core config rows minus tombstones,
    /// shadowed by runtime rows with the same id, plus runtime-only
    /// rows. Every routing/admin surface reads through here, so a
    /// created row serves traffic immediately and a deleted row
    /// stops serving immediately.
    pub fn effective_providers(&self) -> Vec<ProviderConfig> {
        let overlay = self.provider_rows.lock().unwrap();
        let mut out: Vec<ProviderConfig> = Vec::new();
        for provider in &self.config.providers {
            if overlay.tombstones.contains(&provider.id) {
                continue;
            }
            match overlay.added.iter().find(|p| p.id == provider.id) {
                Some(shadow) => out.push(shadow.clone()),
                None => out.push(provider.clone()),
            }
        }
        for provider in &overlay.added {
            if !self.config.providers.iter().any(|p| p.id == provider.id)
                && !overlay.tombstones.contains(&provider.id)
            {
                out.push(provider.clone());
            }
        }
        out
    }

    fn provider_row_source(&self, id: &str) -> &'static str {
        let overlay = self.provider_rows.lock().unwrap();
        if overlay.added.iter().any(|p| p.id == id) {
            "runtime"
        } else {
            "config"
        }
    }

    fn register_provider_runtime(&self, provider: &ProviderConfig) {
        self.routing.lock().unwrap().register_breaker(
            &provider.id,
            CircuitBreaker::with_config(self.breaker_config.clone()),
        );
        if providers::ProviderKind::parse(&provider.kind).is_pooled() {
            let (specs, refs) = discover_credentials(provider);
            if !specs.is_empty() {
                self.routing.lock().unwrap().register_pool(
                    &provider.id,
                    CredentialPool::with_config(
                        specs.iter().map(spec_to_entry).collect(),
                        self.pool_config.clone(),
                    ),
                );
                self.credential_refs
                    .lock()
                    .unwrap()
                    .insert(provider.id.clone(), refs);
            }
        }
    }

    /// Create one provider row at runtime (admin API). Fails when
    /// the id already exists effectively; raw secrets are refused
    /// by validation (only `api_key_env` names are accepted).
    pub fn create_provider_row(&self, body: &Value) -> Result<Value, String> {
        let row = wave19::provider_row_from_json(body)?;
        if self.provider_by_id(&row.id).is_some() {
            return Err(format!("provider id {} already exists", row.id));
        }
        {
            let mut overlay = self.provider_rows.lock().unwrap();
            overlay.tombstones.remove(&row.id);
            overlay.added.retain(|p| p.id != row.id);
            overlay.added.push(row.clone());
        }
        self.register_provider_runtime(&row);
        self.record_history("provider_create", &format!("provider={}", row.id));
        self.record_event("provider_created", json!({
            "provider": row.id, "kind": row.kind, "models": row.models.len(),
        }));
        Ok(wave19::provider_row_json(&row, "runtime"))
    }

    /// Replace one provider row (runtime shadow for config rows).
    pub fn update_provider_row(&self, id: &str, body: &Value) -> Result<Value, String> {
        if self.provider_by_id(id).is_none() {
            return Err(format!("unknown provider id {id}"));
        }
        let mut merged = body.clone();
        if merged.get("id").is_none() {
            merged["id"] = json!(id);
        }
        if merged["id"].as_str() != Some(id) {
            return Err("provider id in body does not match the path".into());
        }
        let row = wave19::provider_row_from_json(&merged)?;
        {
            let mut overlay = self.provider_rows.lock().unwrap();
            overlay.tombstones.remove(&row.id);
            overlay.added.retain(|p| p.id != row.id);
            overlay.added.push(row.clone());
        }
        self.register_provider_runtime(&row);
        self.record_history("provider_update", &format!("provider={}", row.id));
        self.record_event("provider_updated", json!({
            "provider": row.id, "kind": row.kind, "models": row.models.len(),
        }));
        Ok(wave19::provider_row_json(&row, "runtime"))
    }

    /// Delete one provider row: runtime rows are removed, config
    /// rows are tombstoned (the config file itself is untouched;
    /// restore/backup carries the tombstone). Overrides, discovered
    /// models and credential refs for the id are dropped.
    pub fn delete_provider_row(&self, id: &str) -> Result<Value, String> {
        if self.provider_by_id(id).is_none() {
            return Err(format!("unknown provider id {id}"));
        }
        let is_config = self.config.providers.iter().any(|p| p.id == id);
        {
            let mut overlay = self.provider_rows.lock().unwrap();
            overlay.added.retain(|p| p.id != id);
            if is_config {
                overlay.tombstones.insert(id.to_string());
            }
        }
        self.provider_overrides.lock().unwrap().remove(id);
        self.discovered_models.lock().unwrap().remove(id);
        self.credential_refs.lock().unwrap().remove(id);
        self.record_history("provider_delete", &format!("provider={id}"));
        self.record_event("provider_deleted", json!({"provider": id}));
        Ok(json!({"id": id, "deleted": true, "source": if is_config { "config" } else { "runtime" }}))
    }

    /// Builder: configure OIDC SSO (env config is read in `new`).
    pub fn with_oidc_config(self, config: Option<wave19::OidcConfig>) -> Self {
        *self.oidc.lock().unwrap() = config;
        *self.oidc_endpoints.lock().unwrap() = None;
        self
    }

    pub fn set_oidc_config(&self, config: Option<wave19::OidcConfig>) {
        *self.oidc.lock().unwrap() = config;
        *self.oidc_endpoints.lock().unwrap() = None;
    }

    pub fn oidc_config(&self) -> Option<wave19::OidcConfig> {
        self.oidc.lock().unwrap().clone()
    }

    /// Builder: configure the OTLP push exporter.
    pub fn with_otlp_push(self, config: Option<wave19::OtlpPushConfig>) -> Self {
        *self.otlp_push.lock().unwrap() = config;
        self
    }

    fn audit(&self, actor: &str, action: &str, detail: &str) {
        self.audit
            .lock()
            .unwrap()
            .append(now_ms(), actor, action, detail);
    }

    /// Redacted wave-19 runtime state for snapshots/settings.
    pub fn wave19_state_json(&self) -> Value {
        // Compute counts before building JSON: holding the overlay
        // lock across effective_providers() would self-deadlock.
        let (runtime_rows, tombstones) = {
            let overlay = self.provider_rows.lock().unwrap();
            (overlay.added.len(), overlay.tombstones.len())
        };
        let effective = self.effective_providers().len();
        let (audit_entries, audit_chain_valid) = {
            let audit = self.audit.lock().unwrap();
            (audit.list(512).len(), audit.verify())
        };
        json!({
            "provider_rows": {
                "runtime": runtime_rows,
                "tombstones": tombstones,
                "effective": effective,
            },
            "oidc": self.oidc.lock().unwrap().as_ref()
                .map(|c| c.snapshot())
                .unwrap_or_else(|| json!({"configured": false})),
            "sessions": self.sessions.lock().unwrap().len(),
            "otlp_push": self.otlp_push.lock().unwrap().as_ref()
                .map(|c| c.snapshot())
                .unwrap_or_else(|| json!({"configured": false})),
            "otlp_stats": *self.otlp_stats.lock().unwrap(),
            "dns_pinning": {
                "enabled": self.dns_pin_enabled
                    || self.egress.lock().unwrap().is_active(),
                "cached_hosts": self.dns_cache.lock().unwrap().len(),
            },
            "audit_entries": audit_entries,
            "audit_chain_valid": audit_chain_valid,
        })
    }

    /// Push metrics + traces to the configured OTLP/HTTP collector
    /// (`POST {endpoint}/v1/metrics`, `POST {endpoint}/v1/traces`).
    /// Header values come from the environment at push time and are
    /// never rendered in the result or stats.
    pub fn push_otlp(&self) -> Result<Value, String> {
        let config = self
            .otlp_push
            .lock()
            .unwrap()
            .clone()
            .ok_or("OTLP push is not configured (set UNIFIED_GATEWAY_OTLP_ENDPOINT)")?;
        let instance = self.ha.lock().unwrap().instance_id.clone();
        let metrics = self.metrics.lock().unwrap().otlp_json(now_ms(), &instance);
        let traces = self.spans.lock().unwrap().otlp_traces_json(&instance, 512);
        let headers = config.headers();
        let ca = self.outbound_ca_pem().map_err(|e| e.error.message)?;
        let mut results = serde_json::Map::new();
        let mut first_error: Option<String> = None;
        for (name, path, payload) in [
            ("metrics", "/v1/metrics", &metrics),
            ("traces", "/v1/traces", &traces),
        ] {
            let url = format!("{}{path}", config.endpoint);
            if let Err(e) = self.pin_url_for_egress(&url) {
                results.insert(name.into(), json!({"ok": false, "error": e}));
                first_error.get_or_insert_with(|| format!("{name}: egress denied"));
                continue;
            }
            match tls::http_or_https_request_with_headers(
                "POST",
                &url,
                &headers,
                Some(&payload.to_string()),
                config.timeout,
                ca.as_deref(),
            ) {
                Ok(resp) if resp.status < 300 => {
                    results.insert(name.into(), json!({"ok": true, "status": resp.status}));
                }
                Ok(resp) => {
                    results.insert(
                        name.into(),
                        json!({"ok": false, "status": resp.status}),
                    );
                    first_error
                        .get_or_insert_with(|| format!("{name}: collector HTTP {}", resp.status));
                }
                Err(e) => {
                    let bounded = wave19::bounded_label(&e, 200);
                    results.insert(name.into(), json!({"ok": false, "error": bounded}));
                    first_error.get_or_insert_with(|| format!("{name}: transport failed"));
                }
            }
        }
        {
            let mut stats = self.otlp_stats.lock().unwrap();
            let pushes = stats["pushes"].as_u64().unwrap_or(0) + 1;
            let failures = stats["failures"].as_u64().unwrap_or(0)
                + u64::from(first_error.is_some());
            *stats = json!({
                "pushes": pushes,
                "failures": failures,
                "last_push_ms": now_ms(),
                "last_ok": first_error.is_none(),
                "last_error": first_error,
            });
        }
        self.record_event("otlp_push", json!({
            "ok": first_error.is_none(),
            "endpoint": config.endpoint,
        }));
        match first_error {
            None => Ok(json!({"ok": true, "results": results})),
            Some(error) => Err(format!("OTLP push failed: {error}")),
        }
    }

    /// Start the background OTLP pusher thread (interval from the
    /// config). Returns false when push is not configured. The
    /// thread stops via [`Gateway::stop_otlp_pusher`].
    pub fn start_otlp_pusher(self: &Arc<Self>) -> bool {
        let Some(config) = self.otlp_push.lock().unwrap().clone() else {
            return false;
        };
        self.otlp_stop
            .store(false, std::sync::atomic::Ordering::Relaxed);
        let gateway = Arc::clone(self);
        std::thread::spawn(move || {
            loop {
                // Sleep in slices so stop is prompt.
                let mut waited = 0u64;
                while waited < config.interval_ms {
                    if gateway
                        .otlp_stop
                        .load(std::sync::atomic::Ordering::Relaxed)
                    {
                        return;
                    }
                    let slice = (config.interval_ms - waited).min(250);
                    std::thread::sleep(Duration::from_millis(slice));
                    waited += slice;
                }
                if gateway
                    .otlp_stop
                    .load(std::sync::atomic::Ordering::Relaxed)
                {
                    return;
                }
                let _ = gateway.push_otlp();
            }
        });
        true
    }

    pub fn stop_otlp_pusher(&self) {
        self.otlp_stop
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Resolve + validate + pin the host of one operator-configured
    /// URL (IdP, OTLP collector) when the egress policy is active
    /// or DNS pinning is enabled. No-op otherwise.
    fn pin_url_for_egress(&self, url: &str) -> Result<(), String> {
        let policy = self.egress.lock().unwrap().clone();
        if !policy.is_active() && !self.dns_pin_enabled {
            return Ok(());
        }
        let (host, port) = if url.starts_with("https://") {
            tls::parse_https_url(url).map(|(h, p, _)| (h, p))?
        } else {
            tls::parse_http_url(url).map(|(h, p, _)| (h, p))?
        };
        let addrs = self.resolve_pinned(&host, port, &policy)?;
        tls::register_dns_pins(&host, port, addrs, Duration::from_secs(60));
        Ok(())
    }

    /// Cached DNS resolution with egress validation of every
    /// answer (wave 19 pinning). Cache TTL 60 s.
    fn resolve_pinned(
        &self,
        host: &str,
        port: u16,
        policy: &wave18::EgressPolicy,
    ) -> Result<Vec<std::net::SocketAddr>, String> {
        let key = (host.to_ascii_lowercase(), port);
        if let Some((addrs, expires_at)) = self.dns_cache.lock().unwrap().get(&key) {
            if *expires_at > now_ms() {
                return Ok(addrs.clone());
            }
        }
        let addrs = wave19::resolve_and_validate(host, port, policy)?;
        let mut cache = self.dns_cache.lock().unwrap();
        if cache.len() > 512 {
            cache.clear();
        }
        cache.insert(key, (addrs.clone(), now_ms() + 60_000));
        Ok(addrs)
    }

    /// Per-request cloud auth (wave 19): Bedrock SigV4 signing over
    /// method/URL/body, Vertex OAuth2 bearer replacement. Other
    /// kinds pass through unchanged. `key` is the pooled/row secret
    /// (Bedrock secret access key / Vertex pre-minted token).
    fn apply_cloud_auth(
        &self,
        provider: &ProviderConfig,
        kind: providers::ProviderKind,
        key: &str,
        method: &str,
        url: &str,
        body: &[u8],
        headers: Vec<(String, String)>,
    ) -> Result<Vec<(String, String)>, AttemptError> {
        match kind {
            providers::ProviderKind::Bedrock => {
                let creds = cloud::bedrock_credentials(key, &provider.base_url)
                    .map_err(|e| AttemptError::local(GatewayError::upstream(e)))?;
                let content_type = headers
                    .iter()
                    .find(|(n, _)| n.eq_ignore_ascii_case("content-type"))
                    .map(|(_, v)| v.clone())
                    .unwrap_or_else(|| "application/json".into());
                let signed = cloud::sigv4_sign(
                    &creds,
                    method,
                    url,
                    &content_type,
                    body,
                    now_ms() / 1000,
                )
                .map_err(|e| AttemptError::local(GatewayError::upstream(e)))?;
                let mut out = headers;
                for (name, value) in signed {
                    out.retain(|(n, _)| !n.eq_ignore_ascii_case(&name));
                    out.push((name, value));
                }
                Ok(out)
            }
            providers::ProviderKind::Vertex => {
                let ca = self.outbound_ca_pem()?;
                let token = self
                    .vertex_tokens
                    .access_token(key, self.upstream_timeout.min(Duration::from_secs(30)), ca.as_deref())
                    .map_err(|e| AttemptError::local(GatewayError::upstream(e)))?;
                let mut out = headers;
                out.retain(|(n, _)| !n.eq_ignore_ascii_case("authorization"));
                out.push(("Authorization".into(), format!("Bearer {token}")));
                Ok(out)
            }
            _ => Ok(headers),
        }
    }

    /// Redacted wave-18 runtime state (proxy passwords and header
    /// values never rendered; header names + env names only).
    pub fn wave18_state_json(&self) -> Value {
        let overrides = self.provider_overrides.lock().unwrap();
        let mut providers = serde_json::Map::new();
        for (id, o) in overrides.iter() {
            providers.insert(id.clone(), json!({
                "proxy": o.proxy.as_ref().map(|p| p.redacted()),
                "proxy_disabled": o.proxy_disabled,
                "header_names": o.headers.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>(),
                "header_env": o.header_env.iter()
                    .map(|(n, e)| json!({"name": n, "env": e})).collect::<Vec<_>>(),
                "path_prefix": o.path_prefix,
                "session_salt_set": o.session_salt.is_some(),
            }));
        }
        json!({
            "global_proxy": self.global_proxy.lock().unwrap()
                .as_ref().map(|p| p.redacted()),
            "no_proxy": *self.no_proxy.lock().unwrap(),
            "egress": self.egress.lock().unwrap().snapshot(),
            "affinity": self.affinity.lock().unwrap().snapshot(now_ms()),
            "providers": providers,
            "ha": ({
                let in_flight = self.metrics.lock().unwrap().in_flight;
                self.ha.lock().unwrap().snapshot(now_ms(), in_flight)
            }),
        })
    }

    /// Resolve the proxy for one upstream URL: provider override
    /// beats global; disabled beats both; NO_PROXY bypasses.
    fn resolve_proxy(
        &self,
        provider_id: &str,
        url: &str,
    ) -> Option<wave18::ProxyConfig> {
        let (host, port) = if url.starts_with("https://") {
            tls::parse_https_url(url).ok().map(|(h, p, _)| (h, p))
        } else {
            tls::parse_http_url(url).ok().map(|(h, p, _)| (h, p))
        }?;
        let no_proxy = self.no_proxy.lock().unwrap().clone();
        if !no_proxy.is_empty() && wave18::no_proxy_match(&no_proxy, &host, port) {
            return None;
        }
        let overrides = self.provider_overrides.lock().unwrap();
        if let Some(o) = overrides.get(provider_id) {
            if o.proxy_disabled {
                return None;
            }
            if let Some(proxy) = &o.proxy {
                return Some(proxy.clone());
            }
        }
        drop(overrides);
        self.global_proxy.lock().unwrap().clone()
    }

    /// Egress gate for one upstream call (URL + proxy host).
    /// Wave 19: when the policy is active (or DNS pinning is
    /// enabled) the upstream host is resolved once, **every**
    /// answer is validated against the policy, and the validated
    /// addresses are pinned for the transport dial — a second
    /// resolution at connect time cannot rebind the name to a
    /// denied address. Through a proxy the target is resolved
    /// remotely, so a deny-private/deny-loopback policy fails
    /// closed instead of trusting remote resolution; the proxy
    /// host itself is still resolved, validated and pinned.
    fn check_egress(
        &self,
        url: &str,
        proxy: Option<&wave18::ProxyConfig>,
    ) -> Result<(), AttemptError> {
        let policy = self.egress.lock().unwrap().clone();
        policy.check_url(url).map_err(|e| {
            AttemptError::local(GatewayError::upstream(e).with_code("egress_denied"))
        })?;
        if let Some(proxy) = proxy {
            policy.check_host(&proxy.host).map_err(|e| {
                AttemptError::local(
                    GatewayError::upstream(e).with_code("egress_denied"))
            })?;
        }
        if !policy.is_active() && !self.dns_pin_enabled {
            return Ok(());
        }
        if proxy.is_some() && (policy.deny_private_ips || policy.deny_loopback) {
            return Err(AttemptError::local(
                GatewayError::upstream(
                    "egress policy denies private/loopback targets, but the                      target would be resolved by the proxy (remote DNS cannot                      be pinned or validated); disable the proxy for this                      provider or relax the egress policy",
                )
                .with_code("egress_denied"),
            ));
        }
        let (host, port) = if url.starts_with("https://") {
            tls::parse_https_url(url).map(|(h, p, _)| (h, p))
        } else {
            tls::parse_http_url(url).map(|(h, p, _)| (h, p))
        }
        .map_err(|e| AttemptError::local(GatewayError::upstream(e)))?;
        if proxy.is_none() {
            let addrs = self.resolve_pinned(&host, port, &policy).map_err(|e| {
                AttemptError::local(
                    GatewayError::upstream(e).with_code("egress_denied"))
            })?;
            tls::register_dns_pins(&host, port, addrs, Duration::from_secs(60));
        }
        if let Some(proxy) = proxy {
            let addrs = self
                .resolve_pinned(&proxy.host, proxy.port, &policy)
                .map_err(|e| {
                    AttemptError::local(
                        GatewayError::upstream(e).with_code("egress_denied"))
                })?;
            tls::register_dns_pins(&proxy.host, proxy.port, addrs, Duration::from_secs(60));
        }
        Ok(())
    }

    /// Apply a provider path-prefix override to an operation URL.
    fn apply_path_prefix(&self, provider_id: &str, url: String) -> String {
        let prefix = self
            .provider_overrides
            .lock().unwrap()
            .get(provider_id)
            .and_then(|o| o.path_prefix.clone());
        let Some(prefix) = prefix else { return url };
        let Some(scheme_end) = url.find("://") else { return url };
        let rest = &url[scheme_end + 3..];
        match rest.find('/') {
            Some(slash) => {
                let (authority, path) = rest.split_at(slash);
                if path == prefix || path.starts_with(&format!("{prefix}/")) {
                    url
                } else {
                    format!("{}://{}{}{}", &url[..scheme_end], authority, prefix, path)
                }
            }
            None => format!("{url}{prefix}"),
        }
    }

    /// Auth + custom + OpenCode-Go session headers for one attempt.
    fn upstream_headers(
        &self,
        provider: &ProviderConfig,
        kind: providers::ProviderKind,
        key: &str,
        req: Option<&ChatRequestFull>,
    ) -> Vec<(String, String)> {
        let mut headers = providers::auth_headers(kind, key);
        let overrides = self.provider_overrides.lock().unwrap();
        let entry = overrides.get(&provider.id);
        if let Some(entry) = entry {
            for (name, value) in &entry.headers {
                headers.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
                headers.push((name.clone(), value.clone()));
            }
            for (name, env_var) in &entry.header_env {
                if let Ok(value) = std::env::var(env_var) {
                    if !value.is_empty() {
                        headers.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
                        headers.push((name.clone(), value));
                    }
                }
            }
        }
        // Wave 19: propagate a child trace context upstream. A
        // custom header of the same name (operator override) wins.
        if !headers
            .iter()
            .any(|(n, _)| n.eq_ignore_ascii_case("traceparent"))
        {
            if let Some(parent) = req
                .and_then(|r| r.traceparent.as_deref())
                .and_then(wave19::TraceContext::parse)
            {
                headers.push(("traceparent".into(), parent.child().header()));
            }
        }
        // OpenCode Go requires x-opencode-session; a client/custom
        // supplied value wins, otherwise derive a stable hashed
        // value (raw session key never leaves the gateway).
        // Console never receives a derived header.
        if kind == providers::ProviderKind::OpenCodeGo
            && !headers.iter().any(|(n, _)| n.eq_ignore_ascii_case("x-opencode-session"))
        {
            let salt = entry.and_then(|e| e.session_salt.as_deref());
            let (scope, session_key, model) = match req {
                Some(req) => (
                    req.session_scope.as_deref().unwrap_or(""),
                    req.session_key.as_deref(),
                    req.model.as_str(),
                ),
                None => ("", None, ""),
            };
            headers.push((
                "x-opencode-session".into(),
                wave18::opencode_session_value(
                    &provider.id, scope, session_key, model, salt),
            ));
        }
        headers
    }

    /// Count one proxied attempt / proxy failure for metrics.
    fn note_proxy_attempt(&self, proxy: Option<&wave18::ProxyConfig>, error: Option<&str>) {
        if proxy.is_some() {
            let mut metrics = self.metrics.lock().unwrap();
            metrics.inc("proxy_attempts_total");
            if error.is_some_and(|e| e.to_ascii_lowercase().contains("proxy")) {
                metrics.inc("proxy_errors_total");
            }
        }
    }


    /// Redacted routing snapshot for diagnostics/monitor/UI: health,
    /// breaker state, credential-pool state (labels only), quota
    /// pressure, and lifetime usage per provider. No secrets, no
    /// raw API keys (usage is keyed by fingerprint inside the
    /// limiter and only provider rows are exposed here).
    pub fn routing_snapshot(&self) -> Value {
        let now = now_ms();
        let registry = self.routing.lock().unwrap();
        let mut providers = Vec::new();
        let effective = self.effective_providers();
        for provider in &effective {
            let health = registry.snapshot_at(&provider.id, now);
            let breaker = registry.breaker(&provider.id).map(|b| b.snapshot_at(now));
            let pool: Vec<Value> = registry
                .pool(&provider.id)
                .map(|pool| {
                    pool.snapshot_at(now)
                        .iter()
                        .map(|c| {
                            json!({
                                "id": c.id, "priority": c.priority, "enabled": c.enabled,
                                "active": c.active, "failures": c.failures,
                                "requests": c.requests, "health_score": c.health_score,
                                "last_status": c.last_status, "cooling": c.cooling,
                                "cooldown_until_ms": c.cooldown_until_ms,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            let usage = self.limiter.provider_usage(&provider.id);
            providers.push(json!({
                "provider": provider.id,
                "kind": provider.kind,
                "health": health.as_ref().map(|h| json!({
                    "requests": h.requests, "successes": h.successes,
                    "failures": h.failures,
                    "consecutive_failures": h.consecutive_failures,
                    "failure_rate": h.failure_rate,
                    "health_score": h.health_score,
                    "latency_ema_ms": h.latency_ema_ms,
                    "pressure": h.pressure,
                    "quota_utilization": h.quota_utilization,
                })),
                "breaker": breaker.as_ref().map(|b| json!({
                    "state": b.state.as_str(),
                    "consecutive_failures": b.consecutive_failures,
                    "successes": b.successes, "failures": b.failures,
                    "opens": b.opens, "probes_in_flight": b.probes_in_flight,
                    "cooldown_until_ms": b.cooldown_until_ms,
                    "last_error_code": b.last_error_code,
                })),
                "credentials": pool,
                "usage": usage.map(|u| json!({
                    "requests": u.requests, "prompt_tokens": u.prompt_tokens,
                    "completion_tokens": u.completion_tokens,
                    "rejected": u.rejected, "errors": u.errors,
                })),
            }));
        }
        json!({
            "providers": providers,
            "wave18": self.wave18_state_json(),
            "metrics": self.metrics.lock().unwrap().snapshot(now_ms()),
        })
    }

    pub fn models(&self) -> Value {
        // Capability rows: same (model, provider) rows as before,
        // plus `capabilities: ["chat"|"embedding", …]` (and
        // `embedding_dimensions` when registered).
        self.capability_registry().models_json()
    }

    #[allow(dead_code)]
    fn candidates(&self, model: &str) -> Vec<ProviderConfig> {
        self.candidates_for(model, None)
    }

    /// Candidate order for one request: routing strategy first,
    /// then session affinity (wave 18) moves the session's bound
    /// provider to the front when it still serves the model; the
    /// rest keep strategy order as the failover chain. A bound
    /// provider that is down still fails over and the session
    /// rebinds to whoever serves (see `route_with_ledger`).
    fn candidates_for(
        &self,
        model: &str,
        req: Option<&ChatRequestFull>,
    ) -> Vec<ProviderConfig> {
        let v: Vec<_> = self.effective_providers().into_iter()
            .filter(|p| p.enabled && p.models.iter().any(|m| m == model))
            .collect();
        // Strategy ordering (routing.rs owns the logic): strict
        // priority (default) reproduces the historical order,
        // including same-priority rotation when enabled; weighted /
        // P2C / least-busy / cost-aware spread the first pick among
        // the lowest healthy tier and keep the rest as failover
        // order. Called once per request, so rotation cursors and
        // the seed advance exactly once per request.
        let seed = self.routing_seed.fetch_add(0x9e37_79b9_7f4a_7c15, Ordering::Relaxed);
        let inputs: Vec<CandidateInput> =
            v.into_iter().map(CandidateInput::new).collect();
        let mut ordered: Vec<ProviderConfig> = self.routing.lock().unwrap()
            .order_strategy(&inputs, seed)
            .into_iter()
            .map(|scored| scored.provider)
            .collect();
        if ordered.len() > 1 {
            if let Some(req) = req {
                if let Some(session_key) = req.session_key.as_deref() {
                    let hash = wave18::session_hash(
                        req.session_scope.as_deref().unwrap_or(""),
                        session_key,
                        model,
                    );
                    let bound = self.affinity.lock().unwrap().lookup(&hash, now_ms());
                    match bound {
                        Some(provider_id) => {
                            self.metrics.lock().unwrap().inc("affinity_hits_total");
                            if let Some(pos) =
                                ordered.iter().position(|p| p.id == provider_id)
                            {
                                if pos > 0 {
                                    let bound_provider = ordered.remove(pos);
                                    ordered.insert(0, bound_provider);
                                    self.record_event("affinity_hit", json!({
                                        "provider": provider_id,
                                        "model": Self::monitor_model(model),
                                    }));
                                }
                            }
                        }
                        None => {
                            self.metrics.lock().unwrap().inc("affinity_misses_total");
                        }
                    }
                }
            }
        }
        ordered
    }

    /// Bind/rebind a session to the provider that served it.
    fn bind_session(&self, req: &ChatRequestFull, provider_id: &str) {
        if let Some(session_key) = req.session_key.as_deref() {
            let hash = wave18::session_hash(
                req.session_scope.as_deref().unwrap_or(""),
                session_key,
                &req.model,
            );
            self.affinity.lock().unwrap().bind(&hash, provider_id, now_ms());
        }
    }

    /// Attach session affinity context from ingress headers/body.
    fn attach_session(
        req: &mut ChatRequestFull,
        headers: &[(String, String)],
        body: &Value,
        api_key: Option<&str>,
    ) {
        req.session_key = wave18::session_key_from(headers, Some(body));
        req.session_scope = api_key
            .filter(|k| !k.is_empty())
            .map(|k| {
                let hash = unified_core::bug_monitor::sha256_hex(k.as_bytes());
                hash[..16].to_string()
            });
        // Wave 19 tracing: continue the client's trace when a valid
        // traceparent arrived, otherwise mint a root context. A
        // child span is propagated upstream (upstream_headers).
        let incoming = headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case("traceparent"))
            .and_then(|(_, v)| wave19::TraceContext::parse(v));
        req.traceparent = Some(
            incoming
                .unwrap_or_else(wave19::TraceContext::new_root)
                .header(),
        );
    }

    /// Route with failover; returns assistant text or an honest error.
    pub fn chat(&self, req: &ChatRequest) -> Result<(String, String), String> {
        let full = ChatRequestFull {
            model: req.model.clone(),
            messages: req.messages.iter().map(|(r, t)| NormMessage::text(r, t.clone())).collect(),
            system: req.system.clone(),
            ..Default::default()
        };
        self.chat_full(&full)
            .map(|o| (o.text, o.provider))
            .map_err(|e| e.message)
    }

    /// Route with failover (no caller key; usage is accounted under
    /// the anonymous key). See [`Gateway::chat_full_keyed`].
    pub fn chat_full(&self, req: &ChatRequestFull) -> Result<ChatOutcome, GatewayError> {
        self.chat_full_keyed(req, None)
    }

    /// The real request path. Candidates are tried in priority
    /// order; per provider, in order:
    /// 1. routing quota / upstream-rate-limit pressure — blocking
    ///    pressure skips the provider;
    /// 2. limiter provider quota — exhausted skips the provider;
    /// 3. circuit breaker permit — open/retired (or a half-open
    ///    probe slot already taken) skips the provider;
    /// 4. credential reserve from the pool (cooling/exhausted pool
    ///    skips the provider);
    /// 5. per-provider rate-limit bucket, charged once per provider
    ///    per request — empty skips the provider.
    ///
    /// Then the upstream attempt runs. Credential-blaming statuses
    /// (401/402/403/429) cool that credential and rotate to the next
    /// key on the same provider before failing over; 5xx/408/409/
    /// timeout/network fail over to the next provider and count
    /// toward the breaker (and the credential's generic-failure
    /// cooldown); malformed-request statuses return immediately
    /// without staining breaker/health. Success records health,
    /// closes/resolves the breaker, rehabilitates the credential,
    /// and records usage against key + provider + credential.
    ///
    /// Error precedence when nothing serves: last attempted upstream
    /// error, then quota, then circuit-open (503/529), then
    /// rate-limited (429).
    pub fn chat_full_keyed(
        &self,
        req: &ChatRequestFull,
        api_key: Option<&str>,
    ) -> Result<ChatOutcome, GatewayError> {
        // Guardrails first: the masked request is the only form
        // that reaches the cache key, the ledger, the monitor and
        // the upstream. A block is a 400 before any of those.
        let req = self.apply_guardrails_pre(req)?;
        if self.cache.config().enabled {
            // Pin the provider before lookup: the first routing
            // candidate names the cache entry. The same candidate
            // list is handed to routing on a miss, so the
            // same-priority rotation cursor still advances exactly
            // once per request.
            let cands = self.candidates_for(&req.model, Some(&req));
            if let Some(pin) = cands.first().cloned() {
                let scope = Self::cache_auth_scope(api_key);
                let body = Self::cache_key_body(&req);
                match cache::prepare_key(
                    &pin.id, &req.model, &pin.kind, &scope, &body,
                    self.cache.config(), req.cache_control,
                ) {
                    Ok(key) => {
                        let refresh =
                            req.cache_control == cache::CacheControl::Refresh;
                        let started = Instant::now();
                        let leader_cands = cands.clone();
                        // Singleflight around the whole routing call:
                        // the leader routes (and records usage/quota
                        // exactly once, inside try_provider);
                        // followers and hits never execute, so they
                        // are never quota-charged. The key-quota
                        // pre-flight lives inside the leader closure
                        // for the same reason.
                        let execution = self.cache.get_or_execute(
                            &key,
                            refresh,
                            || {
                                self.key_quota_preflight(api_key)?;
                                self.route_buffered(&req, api_key, Some(leader_cands))
                            },
                            cache::outcome_cacheable,
                            cache::outcome_size,
                        );
                        match execution {
                            Ok(execution) => {
                                let source = execution.source;
                                let mut outcome = execution.value;
                                outcome.cache_source = Some(source);
                                outcome.cache_headers = cache::cache_headers(
                                    source, Some(&key),
                                    execution.age, execution.ttl_remaining);
                                if matches!(source, cache::CacheSource::Hit
                                                     | cache::CacheSource::Coalesced) {
                                    // Served without upstream: the
                                    // leader's quota warnings and
                                    // credential label do not describe
                                    // this request.
                                    outcome.quota_warnings.clear();
                                    outcome.credential_id = None;
                                    // The leader may have hedged;
                                    // this request did not execute
                                    // upstream at all.
                                    outcome.hedged = false;
                                    outcome.hedge_attempts = 0;
                                    self.bugs.record(
                                        "gateway",
                                        if source == cache::CacheSource::Hit {
                                            "cache_hit"
                                        } else {
                                            "cache_coalesced"
                                        },
                                        &format!("provider={} model={} key={}",
                                                 outcome.provider, Self::monitor_model(&req.model),
                                                 key.fingerprint()),
                                    );
                                    // One ledger record per request,
                                    // with zero tokens: a hit costs no
                                    // upstream usage (the ledger has no
                                    // cached flag yet).
                                    let mut ledger_outcome = outcome.clone();
                                    ledger_outcome.usage = Usage::default();
                                    ledger::record_request(
                                        &self.config, &req,
                                        &Ok(ledger_outcome),
                                        std::slice::from_ref(&pin.id),
                                        started.elapsed());
                                    self.bind_session(&req, &outcome.provider);
                                }
                                return Ok(outcome);
                            }
                            Err(cache::FlightError::Upstream(e)) => return Err(e),
                            Err(flight) => {
                                // Leader panicked or the follower wait
                                // timed out: retry uncached, honestly
                                // labelled BYPASS.
                                self.bugs.record(
                                    "gateway", "cache_flight_retry",
                                    &format!("model={} key={} reason={}",
                                             Self::monitor_model(&req.model), key.fingerprint(),
                                             match flight {
                                                 cache::FlightError::LeaderPanicked =>
                                                     "leader_panicked",
                                                 cache::FlightError::WaitTimeout =>
                                                     "wait_timeout",
                                                 cache::FlightError::Upstream(_) =>
                                                     "upstream",
                                             }));
                                self.key_quota_preflight(api_key)?;
                                let mut outcome =
                                    self.route_buffered(&req, api_key, Some(cands))?;
                                outcome.cache_source = Some(cache::CacheSource::Bypass);
                                outcome.cache_headers = cache::cache_headers(
                                    cache::CacheSource::Bypass, Some(&key), None, None);
                                return Ok(outcome);
                            }
                        }
                    }
                    Err(reason) => {
                        // Enabled but ineligible (streaming, tools,
                        // temperature != 0/absent, client bypass, …):
                        // route normally, say so in the headers.
                        self.key_quota_preflight(api_key)?;
                        let mut outcome =
                            self.route_buffered(&req, api_key, Some(cands))?;
                        outcome.cache_source = Some(cache::CacheSource::Bypass);
                        outcome.cache_headers = cache::cache_headers(
                            cache::CacheSource::Bypass, None, None, None);
                        outcome.cache_headers.push((
                            "x-unified-cache-bypass-reason".into(),
                            reason.as_str().into()));
                        return Ok(outcome);
                    }
                }
            }
            // No candidate serves the model: fall through so routing
            // produces the structured model_not_found.
        }
        self.key_quota_preflight(api_key)?;
        self.route_buffered(&req, api_key, None)
    }

    /// Buffered routing with failover (the candidate loop plus one
    /// ledger record). `cands` is the already-pinned candidate list
    /// from the cache path; `None` computes it here. With hedged
    /// execution enabled and an eligible request (see
    /// [`Gateway::hedge_skip_reason`]) and at least two candidates,
    /// the hedged coordinator runs instead of the sequential loop;
    /// every other case keeps the exact sequential semantics.
    fn route_buffered(
        &self,
        req: &ChatRequestFull,
        api_key: Option<&str>,
        cands: Option<Vec<ProviderConfig>>,
    ) -> Result<ChatOutcome, GatewayError> {
        if self.hedge_policy.enabled {
            match self.hedge_skip_reason(req) {
                Some(reason) => {
                    hedge_monitor_event(
                        &self.bugs,
                        "hedge_skipped",
                        unified_core::bug_monitor::Outcome::Skipped,
                        &[
                            ("reason", reason.to_string()),
                            ("model", Self::monitor_model(&req.model)),
                        ],
                    );
                }
                None => {
                    let cands =
                        cands.unwrap_or_else(|| self.candidates_for(&req.model, Some(req)));
                    if cands.len() >= 2 {
                        return self.route_hedged(req, api_key, cands);
                    }
                    // Single candidate: nothing to hedge against;
                    // sequential with the pinned list (rotation
                    // cursor already advanced exactly once).
                    return self.route_candidates(
                        req, api_key, Some(cands),
                        &mut |gw, p, session, permit, budget| {
                            gw.try_provider(
                                p, req, api_key, session, permit, budget,
                                &mut |gw, p, req, secret, _cred| {
                                    gw.call_provider(p, req, secret)
                                        .map(AttemptSuccess::buffered)
                                },
                            )
                        },
                    );
                }
            }
        }
        self.route_candidates(req, api_key, cands, &mut |gw, p, session, permit, budget| {
            gw.try_provider(p, req, api_key, session, permit, budget,
                &mut |gw, p, req, secret, _cred| {
                gw.call_provider(p, req, secret).map(AttemptSuccess::buffered)
            })
        })
    }

    /// Why this request must not be hedged, when hedging
    /// is enabled. Tool-carrying requests are exactly-once: a
    /// duplicated upstream call could elicit two tool-call replies
    /// for one client turn, so any tool definition (flat or
    /// normalized) or forced tool choice refuses hedging. Plain
    /// text/tool-result history without tool definitions cannot
    /// elicit a tool call and stays eligible.
    fn hedge_skip_reason(&self, req: &ChatRequestFull) -> Option<&'static str> {
        let normalized_tools = req
            .normalized
            .as_ref()
            .is_some_and(|n| !n.tools.is_empty());
        if !req.tools.is_empty() || normalized_tools {
            return Some("tools");
        }
        let forced = matches!(
            req.tool_choice,
            Some(ToolChoice::Required)
                | Some(ToolChoice::Specific(_))
                | Some(ToolChoice::AllowedTools { required: true, .. })
        ) || req.normalized.as_ref().is_some_and(|n| {
            matches!(
                n.tool_choice.choice,
                Some(ToolChoice::Required)
                    | Some(ToolChoice::Specific(_))
                    | Some(ToolChoice::AllowedTools { required: true, .. })
            )
        });
        if forced {
            return Some("tool_choice");
        }
        None
    }

    /// Key-quota pre-flight: an exhausted key quota is a 429
    /// `insufficient_quota` before upstream, and the rejection is
    /// recorded exactly once. Runs only on paths that actually
    /// execute upstream (cache leader / bypass / streaming), never
    /// on a cache hit or coalesced follower.
    fn key_quota_preflight(&self, api_key: Option<&str>) -> Result<(), GatewayError> {
        if self.limiter.quota.is_none() {
            return Ok(());
        }
        let warnings = self.limiter.quota_status_at(
            api_key, "", ratelimit::now_ms_monotonic());
        if let Some(w) = warnings.iter()
            .find(|w| w.exceeded && w.scope == "api key")
        {
            self.limiter.record_rejection_at(
                api_key, None, ratelimit::now_ms_monotonic());
            let retry = (self.limiter.quota_window_ms / 1000).max(1);
            return Err(w
                .exceeded_error(Some(retry))
                .unwrap_or_else(|| GatewayError::quota_exceeded("api key", None)));
        }
        Ok(())
    }

    /// Non-secret cache auth scope: anonymous traffic shares one
    /// scope; an authenticated caller is scoped by a truncated
    /// SHA-256 of its key, so entries are never shared across keys
    /// and the key value never enters the cache key material.
    /// Model names are caller-controlled: never write one raw into
    /// the bug monitor (CRLF log injection / echoed secrets).
    fn monitor_model(model: &str) -> String {
        errors::sanitize_message(model).chars().take(64).collect()
    }

    fn cache_auth_scope(api_key: Option<&str>) -> cache::AuthScope {
        match api_key.filter(|k| !k.is_empty()) {
            None => cache::AuthScope::Anonymous,
            Some(key) => {
                let hash = unified_core::bug_monitor::sha256_hex(key.as_bytes());
                cache::AuthScope::Scoped(format!("key-{}", &hash[..16]))
            }
        }
    }

    /// Canonical cache-key body built from the guardrail-masked
    /// normalized request: every field that can change the upstream
    /// reply is present (so distinct requests never collide), in
    /// the shape [`cache::eligibility`] inspects (`temperature`,
    /// `stream`, `tools`).
    fn cache_key_body(req: &ChatRequestFull) -> Value {
        let n = req.normalized_request();
        let messages: Vec<Value> = n.messages.iter().map(|m| json!({
            "role": m.role,
            "text": m.text,
            "tool_calls": m.tool_calls.iter().map(|c| json!({
                "id": c.id, "name": c.name, "arguments": c.arguments,
            })).collect::<Vec<_>>(),
            "tool_call_id": m.tool_call_id,
            "is_error": m.is_error,
            "images": m.images.iter().map(|i| json!({
                "media_type": i.media_type, "data": i.data,
                "url": i.url, "detail": i.detail,
            })).collect::<Vec<_>>(),
            "documents": m.documents.iter().map(|d| json!({
                "media_type": d.media_type, "data": d.data, "url": d.url,
                "text": d.text, "title": d.title, "file_id": d.file_id,
            })).collect::<Vec<_>>(),
            "refusal": m.refusal,
            "thinking": m.thinking,
            "reasoning": m.reasoning,
            "name": m.name,
            "cache_control": m.cache_control,
        })).collect();
        let tools: Vec<Value> = n.tools.iter().map(|t| json!({
            "name": t.name, "description": t.description,
            "parameters": t.parameters, "strict": t.strict,
            "cache_control": t.cache_control,
        })).collect();
        let choice = match &n.tool_choice.choice {
            None => Value::Null,
            Some(ToolChoice::Auto) => json!("auto"),
            Some(ToolChoice::None) => json!("none"),
            Some(ToolChoice::Required) => json!("required"),
            Some(ToolChoice::Specific(name)) => json!({"specific": name}),
            Some(ToolChoice::AllowedTools { required, names }) =>
                json!({"allowed_tools": {"required": required, "names": names}}),
        };
        json!({
            "model": n.model,
            "system": n.system,
            "system_cache_control": n.system_cache_control,
            "messages": messages,
            "tools": tools,
            "tool_choice": choice,
            "parallel_tool_calls": n.tool_choice.parallel_tool_calls,
            "stop": n.stop,
            "max_tokens": n.max_tokens,
            "temperature": n.temperature,
            "top_p": n.top_p,
            "stream": n.stream,
            "include_usage": n.include_usage,
            "thinking_budget": n.thinking_budget,
            "reasoning_effort": n.reasoning_effort,
            "seed": n.seed,
            "response_format": n.response_format,
            "top_k": n.top_k,
            "frequency_penalty": n.frequency_penalty,
            "presence_penalty": n.presence_penalty,
            "logit_bias": n.logit_bias,
            "metadata": n.metadata,
            "user": n.user,
            "service_tier": n.service_tier,
        })
    }

    /// The 400 for a guardrail block: English reason carrying finding
    /// kinds only (never raw text), stable machine code.
    fn guardrail_blocked_error(
        outcome: &guardrails::GuardrailOutcome,
        param: &str,
    ) -> GatewayError {
        GatewayError::invalid(
            param,
            outcome.block_reason.clone().unwrap_or_else(|| {
                "blocked by guardrail".into()
            }),
        )
        .with_code("guardrail_blocked")
    }

    /// One guardrail check with monitor recording (findings only;
    /// the summary is secret-free by construction). Returns the
    /// text to pass on, or the block error.
    fn guardrail_check(
        &self,
        g: &guardrails::Guardrails,
        stage: guardrails::Stage,
        text: &str,
        param: &str,
    ) -> Result<String, GatewayError> {
        let outcome = g.check(stage, text);
        // Record truncated scans too: an unscanned tail with no
        // findings was invisible in the monitor (wave 12).
        if !outcome.findings.is_empty() || outcome.truncated {
            self.bugs.record("gateway", "guardrail", &outcome.log_summary());
        }
        if outcome.blocked {
            return Err(Self::guardrail_blocked_error(&outcome, param));
        }
        Ok(outcome.text.unwrap_or_else(|| text.to_string()))
    }

    /// Pre-call guardrails over the whole request: system prompt
    /// and every message text (tool-role text is tool output —
    /// data, never instructions — and goes through
    /// `check_tool_output`), plus refusal/reasoning history and
    /// plain-text document bodies/titles. Signed thinking blocks,
    /// tool-call arguments and tool definitions are not scanned
    /// (see module docs). The returned request is the masked form
    /// every later stage (cache, ledger, upstream) sees.
    fn apply_guardrails_pre(
        &self,
        req: &ChatRequestFull,
    ) -> Result<ChatRequestFull, GatewayError> {
        let Some(g) = &self.guardrails else { return Ok(req.clone()) };
        let mut masked = req.clone();
        if let Some(n) = &mut masked.normalized {
            if let Some(system) = &n.system {
                n.system = Some(self.guardrail_check(
                    g, guardrails::Stage::PreCall, system, "system")?);
            }
            for message in &mut n.messages {
                self.guardrail_mask_message(g, message)?;
            }
            // Keep the flat mirrors in sync with the masked parse.
            masked.messages = n.messages.clone();
            masked.system = n.system.clone();
        } else {
            if let Some(system) = &masked.system.clone() {
                masked.system = Some(self.guardrail_check(
                    g, guardrails::Stage::PreCall, system, "system")?);
            }
            for message in &mut masked.messages {
                self.guardrail_mask_message(g, message)?;
            }
        }
        Ok(masked)
    }

    fn guardrail_mask_message(
        &self,
        g: &guardrails::Guardrails,
        message: &mut NormMessage,
    ) -> Result<(), GatewayError> {
        let stage = if message.role == "tool" {
            guardrails::Stage::ToolOutput
        } else {
            guardrails::Stage::PreCall
        };
        message.text = self.guardrail_check(g, stage, &message.text, "messages")?;
        if let Some(refusal) = &message.refusal.clone() {
            message.refusal = Some(self.guardrail_check(
                g, guardrails::Stage::PreCall, refusal, "messages")?);
        }
        if let Some(reasoning) = &message.reasoning.clone() {
            message.reasoning = Some(self.guardrail_check(
                g, guardrails::Stage::PreCall, reasoning, "messages")?);
        }
        for document in &mut message.documents {
            if let Some(text) = &document.text.clone() {
                document.text = Some(self.guardrail_check(
                    g, guardrails::Stage::PreCall, text, "messages")?);
            }
            if let Some(title) = &document.title.clone() {
                document.title = Some(self.guardrail_check(
                    g, guardrails::Stage::PreCall, title, "messages")?);
            }
        }
        Ok(())
    }

    /// Post-call guardrails on a buffered provider reply
    /// (text/refusal/reasoning), applied inside the attempt so a
    /// masked reply is what usage recording, the cache and the
    /// client see, and a block returns immediately as a 400
    /// without failover, usage recording or caching. Tool-call
    /// arguments and signed thinking blocks are not scanned.
    fn apply_guardrails_post(
        &self,
        mut outcome: ChatOutcome,
    ) -> Result<ChatOutcome, AttemptError> {
        let Some(g) = &self.guardrails else { return Ok(outcome) };
        let check = |text: &str| -> Result<String, AttemptError> {
            self.guardrail_check(g, guardrails::Stage::PostCall, text, "response")
                .map_err(|error| AttemptError {
                    error,
                    // 400-class: ReturnImmediately, no failover to
                    // another provider for the same blocked reply.
                    upstream_status: Some(400),
                    retry_after_ms: None,
                    entitlement_denied: false,
                    latency_ms: 0.0,
                })
        };
        outcome.text = check(&outcome.text.clone())?;
        if let Some(refusal) = &outcome.refusal.clone() {
            outcome.refusal = Some(check(refusal)?);
        }
        if let Some(reasoning) = &outcome.reasoning.clone() {
            outcome.reasoning = Some(check(reasoning)?);
        }
        Ok(outcome)
    }

    /// Routing entry shared by the buffered and streaming paths.
    /// Exactly one [`ledger`] record per routed request is written
    /// here (success, error, and committed-stream outcomes alike);
    /// the candidate loop itself is [`Gateway::route_candidates_inner`].
    fn route_candidates(
        &self,
        req: &ChatRequestFull,
        api_key: Option<&str>,
        cands: Option<Vec<ProviderConfig>>,
        try_one: &mut dyn FnMut(
            &Gateway, &ProviderConfig, Option<&str>, BreakerPermit, &AttemptBudget,
        ) -> ProviderResult,
    ) -> Result<ChatOutcome, GatewayError> {
        self.route_with_ledger(req, api_key, |budget, fallback_chain| {
            self.route_candidates_inner(
                req, api_key, cands, try_one, budget, fallback_chain)
        })
    }

    /// Shared routing wrapper: key-quota reservation, failover
    /// attempt budget, exactly one ledger record, and the
    /// budget-exhausted monitor record. Both the sequential
    /// candidate loop and the hedged coordinator run inside it, so
    /// accounting cannot drift between the two paths.
    fn route_with_ledger(
        &self,
        req: &ChatRequestFull,
        api_key: Option<&str>,
        inner: impl FnOnce(&AttemptBudget, &mut Vec<String>)
            -> Result<ChatOutcome, GatewayError>,
    ) -> Result<ChatOutcome, GatewayError> {
        let started = Instant::now();
        // Quota reservation (wave 11): in-flight requests count
        // against the key quota, closing the check-then-record race
        // where a concurrent burst all passed pre-flight. Cache
        // hits never reach here, so they stay uncharged.
        let reservation = match self.limiter.try_reserve_quota(
            api_key, None, estimated_request_tokens(req),
            ratelimit::now_ms_monotonic(),
        ) {
            Ok(reservation) => reservation,
            Err(warning) => {
                self.limiter.record_rejection_at(
                    api_key, None, ratelimit::now_ms_monotonic());
                let error = GatewayError::quota_exceeded("api key", None);
                let result: Result<ChatOutcome, GatewayError> = Err(error);
                ledger::record_request(
                    &self.config, req, &result, &[], started.elapsed());
                let _ = warning;
                return result;
            }
        };
        let budget = AttemptBudget::new(self.max_failover_attempts);
        let mut fallback_chain: Vec<String> = Vec::new();
        let result = inner(&budget, &mut fallback_chain);
        self.limiter.release_quota_reservation(&reservation);
        // Wave 18: session (re)bind + failover accounting + route
        // event. The chain names providers only.
        match &result {
            Ok(outcome) => {
                self.bind_session(req, &outcome.provider);
                if fallback_chain.len() > 1 {
                    self.metrics.lock().unwrap().inc("failovers_total");
                }
                self.record_event("route_decision", json!({
                    "model": Self::monitor_model(&req.model),
                    "provider": outcome.provider,
                    "chain": fallback_chain,
                    "attempts": budget.used(),
                    "outcome": "served",
                }));
            }
            Err(e) => {
                self.record_event("route_decision", json!({
                    "model": Self::monitor_model(&req.model),
                    "chain": fallback_chain,
                    "attempts": budget.used(),
                    "outcome": "failed",
                    "code": e.effective_code(),
                }));
            }
        }
        if budget.exhausted() && result.is_err() {
            self.bugs.record(
                "gateway",
                "failover_budget_exhausted",
                &format!("attempts={} limit={}", budget.used(), budget.limit),
            );
        }
        ledger::record_request(&self.config, req, &result, &fallback_chain, started.elapsed());
        result
    }

    /// Per-provider pre-attempt gates 1-3, shared by the
    /// sequential loop and the hedged coordinator so they cannot
    /// drift: routing quota / upstream-rate-limit pressure, then
    /// the limiter provider-quota reservation, then the circuit
    /// breaker permit. On success the caller owns the permit and
    /// the reservation (release the reservation after the attempt;
    /// resolve the permit through the attempt recording). On skip,
    /// the rejection is already recorded and nothing is held.
    fn provider_gate(
        &self,
        p: &ProviderConfig,
        req: &ChatRequestFull,
        api_key: Option<&str>,
    ) -> Result<(BreakerPermit, ratelimit::QuotaReservation), (SkipKind, GatewayError)>
    {
        let now = now_ms();
        // 1+2. Quota pressure (routing quota, then limiter quota).
        {
            let registry = self.routing.lock().unwrap();
            let pressure = registry.pressure_at(&p.id, now);
            if pressure.is_blocking() {
                // Preserve the upstream Retry-After that armed
                // this pressure: the remaining wait, not a
                // fabricated 5s default.
                let retry_secs = registry
                    .quota(&p.id)
                    .and_then(|q| q.rate_limited_until_ms)
                    .map(|until| until.saturating_sub(now).div_ceil(1000).max(1))
                    .unwrap_or(5);
                drop(registry);
                self.limiter.record_rejection_at(
                    api_key, Some(&p.id), ratelimit::now_ms_monotonic());
                return Err(if pressure.contains(PressureFlags::RATE_LIMITED) {
                    (
                        SkipKind::RateLimited,
                        GatewayError::rate_limited(
                            &format!("provider {}", p.id), retry_secs),
                    )
                } else {
                    (
                        SkipKind::Quota,
                        GatewayError::quota_exceeded(
                            &format!("provider {}", p.id), None),
                    )
                });
            }
        }
        // Provider-scope quota reservation: concurrent requests
        // see each other's in-flight usage (the key scope is
        // reserved once in route_with_ledger).
        let provider_reservation = match self.limiter.try_reserve_provider_quota(
            &p.id, estimated_request_tokens(req), ratelimit::now_ms_monotonic(),
        ) {
            Ok(reservation) => reservation,
            Err(_) => {
                self.limiter.record_rejection_at(
                    api_key, Some(&p.id), ratelimit::now_ms_monotonic());
                return Err((
                    SkipKind::Quota,
                    GatewayError::quota_exceeded(
                        &format!("provider {}", p.id), None),
                ));
            }
        };
        // 3. Circuit breaker permit.
        let permit = {
            let mut registry = self.routing.lock().unwrap();
            match registry.breaker_mut(&p.id) {
                Some(breaker) => match breaker.try_acquire_at(now) {
                    Ok(permit) => permit,
                    Err(rejection) => {
                        let retry = rejection
                            .retry_after_ms
                            .map(|ms| ms.div_ceil(1000).max(1))
                            .unwrap_or(5);
                        drop(registry);
                        self.limiter.release_quota_reservation(
                            &provider_reservation);
                        self.limiter.record_rejection_at(
                            api_key, Some(&p.id), ratelimit::now_ms_monotonic());
                        return Err((
                            SkipKind::Overloaded,
                            GatewayError::overloaded(
                                format!(
                                    "circuit_{}: {}",
                                    rejection.state.as_str(), p.id),
                                retry,
                            ),
                        ));
                    }
                },
                None => BreakerPermit::Normal,
            }
        };
        Ok((permit, provider_reservation))
    }

    /// Candidate loop shared by the buffered and streaming paths:
    /// quota/pressure/breaker gates per provider, then `try_one`
    /// (credential reserve/rotation + attempt + recording inside
    /// [`Gateway::try_provider`]). On the streaming path `try_one`
    /// may commit bytes to the client; it then always returns
    /// `Served` (mid-stream outcomes are recorded, not failed over).
    /// Providers considered are appended to `fallback_chain` in
    /// order for the ledger record.
    fn route_candidates_inner(
        &self,
        req: &ChatRequestFull,
        api_key: Option<&str>,
        cands: Option<Vec<ProviderConfig>>,
        try_one: &mut dyn FnMut(
            &Gateway, &ProviderConfig, Option<&str>, BreakerPermit, &AttemptBudget,
        ) -> ProviderResult,
        budget: &AttemptBudget,
        fallback_chain: &mut Vec<String>,
    ) -> Result<ChatOutcome, GatewayError> {
        let cands = cands.unwrap_or_else(|| self.candidates_for(&req.model, Some(req)));
        if cands.is_empty() {
            return Err(GatewayError::model_not_found(&req.model));
        }
        // Session affinity key for credential pins: a hash of the
        // caller key, never the raw key. Anonymous traffic gets no
        // pin (it would pin everyone to one credential).
        let session = api_key
            .filter(|k| !k.is_empty())
            .map(|k| format!("s{:016x}", routing::session_hash(k)));
        let mut last_err: Option<GatewayError> = None;
        let mut quota_err: Option<GatewayError> = None;
        let mut overloaded_err: Option<GatewayError> = None;
        let mut limited_err: Option<GatewayError> = None;

        for p in cands {
            if budget.exhausted() {
                break;
            }
            fallback_chain.push(p.id.clone());
            let (permit, provider_reservation) =
                match self.provider_gate(&p, req, api_key) {
                    Ok(gate) => gate,
                    Err((kind, error)) => {
                        match kind {
                            SkipKind::Quota => keep_earliest_retry(&mut quota_err, error),
                            SkipKind::RateLimited => keep_earliest_retry(&mut limited_err, error),
                            SkipKind::Overloaded => overloaded_err = Some(error),
                            SkipKind::BudgetExhausted => last_err = Some(error),
                        }
                        continue;
                    }
                };
            // 4+5 and the attempt loop (credential rotation inside).
            let provider_result = try_one(self, &p, session.as_deref(), permit, budget);
            self.limiter.release_quota_reservation(&provider_reservation);
            match provider_result {
                ProviderResult::Served(outcome) => return Ok(outcome),
                ProviderResult::ReturnImmediately(e) => return Err(e),
                ProviderResult::SkippedRateLimited(e) => keep_earliest_retry(&mut limited_err, e),
                ProviderResult::SkippedQuota(e) => keep_earliest_retry(&mut quota_err, e),
                ProviderResult::Failed(e) => {
                    if e.kind == ErrorKind::RateLimited {
                        keep_earliest_retry(&mut limited_err, e);
                    } else if e.kind == ErrorKind::QuotaExceeded {
                        keep_earliest_retry(&mut quota_err, e);
                    } else {
                        last_err = Some(e);
                    }
                }
            }
        }
        Err(select_failover_error(
            last_err,
            quota_err,
            overloaded_err,
            limited_err,
        ))
    }

    /// Hedged buffered routing (wave 14): same wrapper accounting
    /// as the sequential loop (key-quota reservation, attempt
    /// budget, one ledger record) around the hedged coordinator.
    fn route_hedged(
        &self,
        req: &ChatRequestFull,
        api_key: Option<&str>,
        cands: Vec<ProviderConfig>,
    ) -> Result<ChatOutcome, GatewayError> {
        self.route_with_ledger(req, api_key, |budget, fallback_chain| {
            self.route_hedged_inner(req, api_key, cands, budget, fallback_chain)
        })
    }

    /// Prepare one hedged attempt: gates 1-3 via
    /// [`Gateway::provider_gate`], then credential reserve (one
    /// credential per provider; no rotation inside a hedge),
    /// per-provider bucket, and the failover attempt budget — the
    /// same order and cleanup as [`Gateway::try_provider`]. On
    /// skip nothing is held and the rejection is recorded.
    fn prepare_hedged_attempt(
        &self,
        p: &ProviderConfig,
        req: &ChatRequestFull,
        api_key: Option<&str>,
        session: Option<&str>,
        budget: &AttemptBudget,
    ) -> Result<PreparedHedgeAttempt, (SkipKind, GatewayError)> {
        let (permit, reservation) = self.provider_gate(p, req, api_key)?;
        let pooled = providers::ProviderKind::parse(&p.kind).is_pooled()
            && self.routing.lock().unwrap().pool(&p.id).is_some();
        let now = now_ms();
        let lease = if pooled {
            let mut registry = self.routing.lock().unwrap();
            match registry
                .pool_mut(&p.id)
                .and_then(|pool| pool.reserve_at(&[], session, now))
            {
                Some(lease) => Some(lease),
                None => {
                    let exhaustion = registry
                        .pool(&p.id)
                        .map(|pool| pool.exhaustion_at(now));
                    drop(registry);
                    self.cancel_permit(&p.id, permit);
                    self.limiter.release_quota_reservation(&reservation);
                    self.limiter.record_rejection_at(
                        api_key, Some(&p.id), ratelimit::now_ms_monotonic());
                    let retry_ms = exhaustion.as_ref().and_then(|e| {
                        e.retry_after_ms.or_else(|| {
                            e.next_available_ms.map(|t| t.saturating_sub(now))
                        })
                    });
                    return Err(match retry_ms {
                        Some(ms) => (
                            SkipKind::RateLimited,
                            GatewayError::rate_limited(
                                &format!("provider {} credentials", p.id),
                                ms.div_ceil(1000).max(1),
                            ),
                        ),
                        None => (
                            SkipKind::Quota,
                            GatewayError::quota_exceeded(
                                &format!("provider {} credentials", p.id),
                                None,
                            ),
                        ),
                    });
                }
            }
        } else {
            None
        };
        if let Err(rl) = self.limiter.check_provider(&p.id) {
            if let Some(lease) = &lease {
                self.release_credential(&p.id, lease.index);
            }
            self.cancel_permit(&p.id, permit);
            self.limiter.release_quota_reservation(&reservation);
            self.limiter.record_rejection_at(
                api_key, Some(&p.id), ratelimit::now_ms_monotonic());
            return Err((
                SkipKind::RateLimited,
                GatewayError::rate_limited(&rl.scope, rl.retry_after_secs),
            ));
        }
        if !budget.claim() {
            if let Some(lease) = &lease {
                self.release_credential(&p.id, lease.index);
            }
            self.cancel_permit(&p.id, permit);
            self.limiter.release_quota_reservation(&reservation);
            let mut error =
                GatewayError::upstream("failover attempt budget exhausted");
            error.code = Some("failover_budget_exhausted".into());
            return Err((SkipKind::BudgetExhausted, error));
        }
        let secret = lease.as_ref().map(|lease| {
            self.credential_refs
                .lock()
                .unwrap()
                .get(&p.id)
                .and_then(|refs| refs.get(lease.index))
                .map(|r| r.resolve())
                .unwrap_or_default()
        });
        Ok(PreparedHedgeAttempt {
            provider: p.clone(),
            permit,
            reservation,
            lease,
            secret,
            cancel: tls::RequestCancel::new(),
        })
    }

    /// Discard one losing hedged attempt after the winner (or a
    /// return-immediately error) is decided: release its
    /// credential lease, breaker probe and quota reservation, and
    /// record exactly what happened to it. Losers record no
    /// usage, health, or credential success/failure — the winner
    /// is the only accounted attempt — but the monitor detail
    /// carries the loser's outcome, upstream status, and whether
    /// its request was fully sent (a sent loser may still be
    /// processed/billed by its provider).
    fn discard_hedge_loser(
        &self,
        attempt_index: usize,
        prepared: PreparedHedgeAttempt,
        result: &Result<ChatOutcome, AttemptError>,
        panicked: bool,
        elapsed_ms: u64,
    ) {
        if let Some(lease) = &prepared.lease {
            self.release_credential(&prepared.provider.id, lease.index);
        }
        self.cancel_permit(&prepared.provider.id, prepared.permit);
        self.limiter.release_quota_reservation(&prepared.reservation);
        let (outcome, status) = match result {
            Ok(_) => ("discarded_success", "none".to_string()),
            Err(_) if panicked => ("panicked", "none".to_string()),
            Err(attempt) if prepared.cancel.is_cancelled() => (
                "cancelled",
                attempt
                    .upstream_status
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| "none".into()),
            ),
            Err(attempt) => (
                "discarded_failure",
                attempt
                    .upstream_status
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| "none".into()),
            ),
        };
        hedge_monitor_event(
            &self.bugs,
            "hedge_loser_discarded",
            unified_core::bug_monitor::Outcome::Skipped,
            &[
                ("attempt", attempt_index.to_string()),
                ("provider", prepared.provider.id.clone()),
                ("outcome", outcome.to_string()),
                ("status", status),
                (
                    "request_fully_sent",
                    prepared.cancel.request_fully_sent().to_string(),
                ),
                ("elapsed_ms", elapsed_ms.to_string()),
            ],
        );
    }

    /// The hedged coordinator. Attempts run on scoped threads
    /// (only the upstream call; all gate/recording state stays on
    /// this thread), so a winner is recorded exactly once and
    /// losers are cancelled by socket shutdown and drained before
    /// returning — accounting and monitor events are complete when
    /// the response is, at the cost of the losers' abort latency
    /// (prompt in the connect/handshake/read phases; DNS is not
    /// interruptible). A failure starts the next candidate at once
    /// (failover); the hedge delay starts the next candidate while
    /// earlier attempts still run, up to `max_attempts`
    /// concurrent. Error precedence matches the sequential loop:
    /// last attempted error, then quota, then circuit-open, then
    /// rate-limited.
    fn route_hedged_inner(
        &self,
        req: &ChatRequestFull,
        api_key: Option<&str>,
        cands: Vec<ProviderConfig>,
        budget: &AttemptBudget,
        fallback_chain: &mut Vec<String>,
    ) -> Result<ChatOutcome, GatewayError> {
        let policy = self.hedge_policy.sanitized();
        let max_concurrent = policy.max_attempts.max(1);
        let delay = Duration::from_millis(policy.delay_ms);
        let session = api_key
            .filter(|k| !k.is_empty())
            .map(|k| format!("s{:016x}", routing::session_hash(k)));
        let started = Instant::now();
        let elapsed_ms = || started.elapsed().as_millis() as u64;
        let mut last_err: Option<GatewayError> = None;
        let mut quota_err: Option<GatewayError> = None;
        let mut overloaded_err: Option<GatewayError> = None;
        let mut limited_err: Option<GatewayError> = None;
        let mut attempts_started = 0usize;
        let mut overlapped = false;
        let mut next_idx = 0usize;
        let mut budget_spent = false;

        std::thread::scope(|scope| {
            let (tx, rx) = std::sync::mpsc::channel::<(
                usize,
                PreparedHedgeAttempt,
                Result<ChatOutcome, AttemptError>,
                f64,
                bool,
            )>();
            // attempt_index -> cancel token for running attempts.
            let mut running: std::collections::HashMap<usize, tls::RequestCancel> =
                std::collections::HashMap::new();
            let mut last_spawn: Option<Instant> = None;
            let mut want_start = true;
            let mut start_reason = "first";

            loop {
                // Start phase: one attempt per want_start, scanning
                // past gate-skipped candidates without consuming a
                // concurrency slot.
                if std::mem::take(&mut want_start) {
                    while running.len() < max_concurrent
                        && next_idx < cands.len()
                        && !budget_spent
                    {
                        let p = cands[next_idx].clone();
                        next_idx += 1;
                        fallback_chain.push(p.id.clone());
                        match self.prepare_hedged_attempt(
                            &p, req, api_key, session.as_deref(), budget,
                        ) {
                            Ok(prepared) => {
                                let attempt_index = attempts_started;
                                attempts_started += 1;
                                if !running.is_empty() {
                                    overlapped = true;
                                }
                                hedge_monitor_event(
                                    &self.bugs,
                                    "hedge_attempt_started",
                                    unified_core::bug_monitor::Outcome::Observed,
                                    &[
                                        ("attempt", attempt_index.to_string()),
                                        ("provider", p.id.clone()),
                                        ("reason", start_reason.to_string()),
                                        ("delay_ms", policy.delay_ms.to_string()),
                                        (
                                            "concurrent",
                                            (running.len() + 1).to_string(),
                                        ),
                                        (
                                            "model",
                                            Self::monitor_model(&req.model),
                                        ),
                                    ],
                                );
                                running.insert(
                                    attempt_index, prepared.cancel.clone());
                                last_spawn = Some(Instant::now());
                                let tx = tx.clone();
                                scope.spawn(move || {
                                    let attempt_started = Instant::now();
                                    let result = std::panic::catch_unwind(
                                        std::panic::AssertUnwindSafe(|| {
                                            self.call_provider_cancellable(
                                                &prepared.provider,
                                                req,
                                                prepared.secret.as_deref(),
                                                Some(&prepared.cancel),
                                            )
                                        }),
                                    );
                                    let (result, panicked) = match result {
                                        Ok(result) => (result, false),
                                        Err(_) => (
                                            Err(AttemptError::local(
                                                GatewayError::upstream(
                                                    "provider attempt panicked",
                                                ),
                                            )),
                                            true,
                                        ),
                                    };
                                    let latency_ms = attempt_started
                                        .elapsed()
                                        .as_secs_f64()
                                        * 1000.0;
                                    let _ = tx.send((
                                        attempt_index,
                                        prepared,
                                        result,
                                        latency_ms,
                                        panicked,
                                    ));
                                });
                                break;
                            }
                            Err((kind, error)) => match kind {
                                SkipKind::Quota => keep_earliest_retry(&mut quota_err, error),
                                SkipKind::RateLimited => {
                                    keep_earliest_retry(&mut limited_err, error)
                                }
                                SkipKind::Overloaded => {
                                    overloaded_err = Some(error)
                                }
                                SkipKind::BudgetExhausted => {
                                    budget_spent = true;
                                    last_err = Some(error);
                                }
                            },
                        }
                    }
                }

                if running.is_empty() {
                    break;
                }

                // Wait phase: hedge timer only while another
                // attempt may still start.
                let can_start_more = running.len() < max_concurrent
                    && next_idx < cands.len()
                    && !budget_spent;
                let received = if can_start_more {
                    let wait = last_spawn
                        .map(|t| delay.saturating_sub(t.elapsed()))
                        .unwrap_or(delay);
                    match rx.recv_timeout(wait) {
                        Ok(value) => Some(value),
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                            want_start = true;
                            start_reason = "hedge_delay";
                            continue;
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                            break;
                        }
                    }
                } else {
                    match rx.recv() {
                        Ok(value) => Some(value),
                        Err(_) => break,
                    }
                };
                let Some((attempt_index, prepared, result, latency_ms, panicked)) =
                    received
                else {
                    break;
                };
                running.remove(&attempt_index);

                match result {
                    Ok(outcome) => {
                        // First success wins exactly once. Cancel
                        // losers before recording so their abort
                        // overlaps the winner's accounting, then
                        // drain and discard each one.
                        for cancel in running.values() {
                            cancel.cancel();
                        }
                        let provider_id = prepared.provider.id.clone();
                        let mut outcome = self.record_attempt_success(
                            &prepared.provider,
                            api_key,
                            prepared.lease.as_ref(),
                            prepared.permit,
                            AttemptSuccess::buffered(outcome),
                            latency_ms,
                        );
                        self.limiter
                            .release_quota_reservation(&prepared.reservation);
                        let losers = running.len();
                        for _ in 0..losers {
                            if let Ok((loser_index, loser, loser_result, _, loser_panicked)) =
                                rx.recv()
                            {
                                self.discard_hedge_loser(
                                    loser_index,
                                    loser,
                                    &loser_result,
                                    loser_panicked,
                                    elapsed_ms(),
                                );
                            }
                        }
                        outcome.hedged = overlapped;
                        outcome.hedge_attempts = attempts_started;
                        hedge_monitor_event(
                            &self.bugs,
                            "hedge_won",
                            unified_core::bug_monitor::Outcome::Ok,
                            &[
                                ("provider", provider_id),
                                ("winner_attempt", attempt_index.to_string()),
                                ("attempts", attempts_started.to_string()),
                                ("hedged", overlapped.to_string()),
                                ("elapsed_ms", elapsed_ms().to_string()),
                            ],
                        );
                        return Ok(outcome);
                    }
                    Err(attempt) => {
                        let action = self.record_attempt_failure(
                            &prepared.provider,
                            api_key,
                            prepared.lease.as_ref(),
                            &attempt,
                        );
                        self.limiter
                            .release_quota_reservation(&prepared.reservation);
                        hedge_monitor_event(
                            &self.bugs,
                            "hedge_attempt_failed",
                            unified_core::bug_monitor::Outcome::Failed,
                            &[
                                ("attempt", attempt_index.to_string()),
                                ("provider", prepared.provider.id.clone()),
                                (
                                    "status",
                                    attempt
                                        .upstream_status
                                        .map(|s| s.to_string())
                                        .unwrap_or_else(|| "none".into()),
                                ),
                                (
                                    "category",
                                    attempt.error.category().to_string(),
                                ),
                                ("panicked", panicked.to_string()),
                                ("elapsed_ms", elapsed_ms().to_string()),
                            ],
                        );
                        if action == FailoverAction::ReturnImmediately {
                            // Malformed-request / guardrail-block
                            // class: return at once, never let a
                            // concurrent attempt answer instead.
                            for cancel in running.values() {
                                cancel.cancel();
                            }
                            self.cancel_permit(
                                &prepared.provider.id, prepared.permit);
                            let losers = running.len();
                            for _ in 0..losers {
                                if let Ok((loser_index, loser, loser_result, _, loser_panicked)) =
                                    rx.recv()
                                {
                                    self.discard_hedge_loser(
                                        loser_index,
                                        loser,
                                        &loser_result,
                                        loser_panicked,
                                        elapsed_ms(),
                                    );
                                }
                            }
                            hedge_monitor_event(
                                &self.bugs,
                                "hedge_return_immediately",
                                unified_core::bug_monitor::Outcome::Refused,
                                &[
                                    ("provider", prepared.provider.id.clone()),
                                    ("attempt", attempt_index.to_string()),
                                    ("attempts", attempts_started.to_string()),
                                    ("elapsed_ms", elapsed_ms().to_string()),
                                ],
                            );
                            return Err(attempt.error);
                        }
                        // RotateCredential included: the credential
                        // is already cooled by record_attempt_failure;
                        // hedging fails over to the next provider
                        // instead of rotating keys on this one.
                        self.record_provider_failure(
                            &prepared.provider, &attempt);
                        if attempt.error.kind == ErrorKind::RateLimited {
                            keep_earliest_retry(&mut limited_err, attempt.error);
                        } else if attempt.error.kind == ErrorKind::QuotaExceeded {
                            keep_earliest_retry(&mut quota_err, attempt.error);
                        } else {
                            last_err = Some(attempt.error);
                        }
                        want_start = true;
                        start_reason = "failover";
                    }
                }
            }

            hedge_monitor_event(
                &self.bugs,
                "hedge_all_failed",
                unified_core::bug_monitor::Outcome::Failed,
                &[
                    ("attempts", attempts_started.to_string()),
                    ("elapsed_ms", elapsed_ms().to_string()),
                    ("model", Self::monitor_model(&req.model)),
                ],
            );
            Err(select_failover_error(
                last_err,
                quota_err,
                overloaded_err,
                limited_err,
            ))
        })
    }

/// Hedged streaming routing (wave 15): same wrapper accounting
    /// as the sequential loop (key-quota reservation, attempt
    /// budget, one ledger record) around the streaming hedge
    /// coordinator. Only eligible requests reach here (hedging
    /// enabled, no tool definitions / forced tool choice, at least
    /// two candidates); everything else keeps sequential failover.
    #[allow(clippy::too_many_arguments)]
    fn route_streaming_hedged(
        &self,
        req: &ChatRequestFull,
        api_key: Option<&str>,
        cands: Vec<ProviderConfig>,
        protocol: &str,
        model: &str,
        include_usage: bool,
        head_sink: &mut HeadSink<'_>,
        frame_sink: &mut FrameSink<'_>,
    ) -> Result<ChatOutcome, GatewayError> {
        self.route_with_ledger(req, api_key, |budget, fallback_chain| {
            self.route_streaming_hedged_inner(
                req, api_key, cands, protocol, model, include_usage,
                head_sink, frame_sink, budget, fallback_chain,
            )
        })
    }

    /// The streaming hedge coordinator. Attempts run on scoped
    /// threads with *private* head/frame sinks; nothing reaches
    /// the client until the first attempt is commit-ready (its
    /// head sink fires: upstream head parsed and first body bytes
    /// peeked, or a complete buffered reply rendered). That
    /// attempt wins exactly once: the coordinator writes its head
    /// to the real client, cancels every loser by socket shutdown
    /// (their private sinks are answered `LOST`, so they record
    /// no usage, health, or stream monitor lifecycle), then
    /// forwards the winner's frames one by one, acking each only
    /// after the real client write succeeds. After commit there
    /// is no failover and no second stream: a mid-stream upstream
    /// failure ends the winner's stream with its terminal error
    /// event, and a client disconnect cancels the winner's
    /// upstream socket. Pre-commit failures fail over immediately
    /// and the hedge delay starts the next candidate while earlier
    /// attempts still run, exactly like the buffered coordinator;
    /// error precedence matches the sequential loop.
    #[allow(clippy::too_many_arguments)]
    fn route_streaming_hedged_inner(
        &self,
        req: &ChatRequestFull,
        api_key: Option<&str>,
        cands: Vec<ProviderConfig>,
        protocol: &str,
        model: &str,
        include_usage: bool,
        head_sink: &mut HeadSink<'_>,
        frame_sink: &mut FrameSink<'_>,
        budget: &AttemptBudget,
        fallback_chain: &mut Vec<String>,
    ) -> Result<ChatOutcome, GatewayError> {
        let policy = self.hedge_policy.sanitized();
        let max_concurrent = policy.max_attempts.max(1);
        let delay = Duration::from_millis(policy.delay_ms);
        let session = api_key
            .filter(|k| !k.is_empty())
            .map(|k| format!("s{:016x}", routing::session_hash(k)));
        let started = Instant::now();
        let elapsed_ms = || started.elapsed().as_millis() as u64;
        let mut last_err: Option<GatewayError> = None;
        let mut quota_err: Option<GatewayError> = None;
        let mut overloaded_err: Option<GatewayError> = None;
        let mut limited_err: Option<GatewayError> = None;
        let mut attempts_started = 0usize;
        let mut overlapped = false;
        let mut next_idx = 0usize;
        let mut budget_spent = false;
        let mut winner: Option<usize> = None;
        let mut client_gone = false;
        let mut frames_forwarded = 0usize;
        // Decided result awaiting loser drain, plus the hedge_won
        // monitor payload (provider, attempt, terminal, panicked)
        // emitted after the drain, mirroring the buffered path.
        let mut pending_return: Option<Result<ChatOutcome, GatewayError>> = None;
        let mut won_event: Option<(String, usize, &'static str, bool)> = None;

        std::thread::scope(|scope| {
            let (tx, rx) = std::sync::mpsc::channel::<StreamHedgeEvent>();
            // attempt_index -> (cancel token, verdict gate, provider)
            let mut running: std::collections::HashMap<
                usize,
                (tls::RequestCancel, Arc<StreamHedgeGate>, String),
            > = std::collections::HashMap::new();
            let mut last_spawn: Option<Instant> = None;
            let mut want_start = true;
            let mut start_reason = "first";

            loop {
                // Start phase: one attempt per want_start, scanning
                // past gate-skipped candidates without consuming a
                // concurrency slot. Never after commit/decision.
                if winner.is_none() && pending_return.is_none()
                    && std::mem::take(&mut want_start)
                {
                    while running.len() < max_concurrent
                        && next_idx < cands.len()
                        && !budget_spent
                    {
                        let p = cands[next_idx].clone();
                        next_idx += 1;
                        fallback_chain.push(p.id.clone());
                        match self.prepare_hedged_attempt(
                            &p, req, api_key, session.as_deref(), budget,
                        ) {
                            Ok(prepared) => {
                                let attempt_index = attempts_started;
                                attempts_started += 1;
                                if !running.is_empty() {
                                    overlapped = true;
                                }
                                hedge_monitor_event(
                                    &self.bugs,
                                    "hedge_attempt_started",
                                    unified_core::bug_monitor::Outcome::Observed,
                                    &[
                                        ("attempt", attempt_index.to_string()),
                                        ("provider", p.id.clone()),
                                        ("reason", start_reason.to_string()),
                                        ("delay_ms", policy.delay_ms.to_string()),
                                        (
                                            "concurrent",
                                            (running.len() + 1).to_string(),
                                        ),
                                        ("streaming", "true".to_string()),
                                        (
                                            "model",
                                            Self::monitor_model(&req.model),
                                        ),
                                    ],
                                );
                                let gate = Arc::new(StreamHedgeGate::default());
                                running.insert(
                                    attempt_index,
                                    (
                                        prepared.cancel.clone(),
                                        Arc::clone(&gate),
                                        p.id.clone(),
                                    ),
                                );
                                last_spawn = Some(Instant::now());
                                let tx = tx.clone();
                                scope.spawn(move || {
                                    let attempt_started = Instant::now();
                                    let head_tx = tx.clone();
                                    let mut private_head = move |
                                        status: u16,
                                        content_type: &str,
                                        headers: &[(String, String)],
                                    | -> std::io::Result<()> {
                                        let (ack_tx, ack_rx) =
                                            std::sync::mpsc::channel::<u8>();
                                        if head_tx
                                            .send(StreamHedgeEvent::Head {
                                                attempt: attempt_index,
                                                status,
                                                content_type:
                                                    content_type.to_string(),
                                                headers: headers.to_vec(),
                                                ack: ack_tx,
                                            })
                                            .is_err()
                                        {
                                            return Err(std::io::Error::new(
                                                std::io::ErrorKind::BrokenPipe,
                                                "hedge coordinator gone",
                                            ));
                                        }
                                        match ack_rx.recv() {
                                            Ok(StreamHedgeGate::WON) => Ok(()),
                                            _ => Err(std::io::Error::new(
                                                std::io::ErrorKind::BrokenPipe,
                                                "hedge verdict: not the winner",
                                            )),
                                        }
                                    };
                                    let frame_tx = tx.clone();
                                    let frame_gate = Arc::clone(&gate);
                                    let mut private_frame = move |frame: &str|
                                        -> std::io::Result<()> {
                                        if frame_gate.get()
                                            != StreamHedgeGate::WON
                                        {
                                            return Err(std::io::Error::new(
                                                std::io::ErrorKind::BrokenPipe,
                                                "hedge verdict: not the winner",
                                            ));
                                        }
                                        let (ack_tx, ack_rx) =
                                            std::sync::mpsc::channel::<bool>();
                                        if frame_tx
                                            .send(StreamHedgeEvent::Frame {
                                                attempt: attempt_index,
                                                frame: frame.to_string(),
                                                ack: ack_tx,
                                            })
                                            .is_err()
                                        {
                                            return Err(std::io::Error::new(
                                                std::io::ErrorKind::BrokenPipe,
                                                "hedge coordinator gone",
                                            ));
                                        }
                                        match ack_rx.recv() {
                                            Ok(true) => Ok(()),
                                            _ => Err(std::io::Error::new(
                                                std::io::ErrorKind::BrokenPipe,
                                                "client disconnected",
                                            )),
                                        }
                                    };
                                    let credential_id = prepared
                                        .lease
                                        .as_ref()
                                        .map(|lease| lease.id.clone());
                                    let result = std::panic::catch_unwind(
                                        std::panic::AssertUnwindSafe(|| {
                                            self.call_provider_streaming(
                                                &prepared.provider,
                                                req,
                                                prepared.secret.as_deref(),
                                                credential_id.as_deref(),
                                                protocol,
                                                model,
                                                include_usage,
                                                &mut private_head,
                                                &mut private_frame,
                                                Some((
                                                    &prepared.cancel,
                                                    &gate,
                                                )),
                                            )
                                        }),
                                    );
                                    let (result, panicked) = match result {
                                        Ok(result) => (result, false),
                                        Err(_) => (
                                            Err(AttemptError::local(
                                                GatewayError::upstream(
                                                    "provider attempt panicked",
                                                ),
                                            )),
                                            true,
                                        ),
                                    };
                                    let latency_ms = attempt_started
                                        .elapsed()
                                        .as_secs_f64()
                                        * 1000.0;
                                    let _ = tx.send(StreamHedgeEvent::Done {
                                        attempt: attempt_index,
                                        prepared,
                                        result,
                                        latency_ms,
                                        panicked,
                                    });
                                });
                                break;
                            }
                            Err((kind, error)) => match kind {
                                SkipKind::Quota => keep_earliest_retry(&mut quota_err, error),
                                SkipKind::RateLimited => {
                                    keep_earliest_retry(&mut limited_err, error)
                                }
                                SkipKind::Overloaded => {
                                    overloaded_err = Some(error)
                                }
                                SkipKind::BudgetExhausted => {
                                    budget_spent = true;
                                    last_err = Some(error);
                                }
                            },
                        }
                    }
                }

                if running.is_empty() {
                    break;
                }

                // Wait phase: hedge timer only while another
                // attempt may still start (pre-commit, undecided).
                let can_start_more = winner.is_none()
                    && pending_return.is_none()
                    && running.len() < max_concurrent
                    && next_idx < cands.len()
                    && !budget_spent;
                let received = if can_start_more {
                    let wait = last_spawn
                        .map(|t| delay.saturating_sub(t.elapsed()))
                        .unwrap_or(delay);
                    match rx.recv_timeout(wait) {
                        Ok(value) => Some(value),
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                            want_start = true;
                            start_reason = "hedge_delay";
                            continue;
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                            break;
                        }
                    }
                } else {
                    match rx.recv() {
                        Ok(value) => Some(value),
                        Err(_) => break,
                    }
                };
                let Some(event) = received else { break };

                match event {
                    StreamHedgeEvent::Head {
                        attempt,
                        status,
                        content_type,
                        mut headers,
                        ack,
                    } => {
                        if winner.is_some() || pending_return.is_some() {
                            // Loser reaching the commit gate after
                            // the decision: answer LOST, it records
                            // nothing and writes nothing.
                            if let Some((_, gate, _)) = running.get(&attempt) {
                                gate.set(StreamHedgeGate::LOST);
                            }
                            let _ = ack.send(StreamHedgeGate::LOST);
                            continue;
                        }
                        // First commit-ready attempt wins exactly
                        // once. Cancel losers by socket shutdown
                        // before writing the winner's head, so
                        // their abort overlaps the commit.
                        winner = Some(attempt);
                        let winner_provider = running
                            .get(&attempt)
                            .map(|(_, _, provider)| provider.clone())
                            .unwrap_or_default();
                        for (index, (cancel, gate, _)) in running.iter() {
                            if *index != attempt {
                                gate.set(StreamHedgeGate::LOST);
                                cancel.cancel();
                            }
                        }
                        headers.push((
                            "x-hedge-attempts".into(),
                            attempts_started.to_string(),
                        ));
                        if overlapped {
                            headers.push(("x-hedged".into(), "true".into()));
                        }
                        let gate = running
                            .get(&attempt)
                            .map(|(_, gate, _)| Arc::clone(gate));
                        match head_sink(status, &content_type, &headers) {
                            Ok(()) => {
                                if let Some(gate) = &gate {
                                    gate.set(StreamHedgeGate::WON);
                                }
                                let _ = ack.send(StreamHedgeGate::WON);
                                hedge_monitor_event(
                                    &self.bugs,
                                    "hedge_committed",
                                    unified_core::bug_monitor::Outcome::Observed,
                                    &[
                                        ("provider", winner_provider),
                                        (
                                            "winner_attempt",
                                            attempt.to_string(),
                                        ),
                                        (
                                            "attempts",
                                            attempts_started.to_string(),
                                        ),
                                        ("hedged", overlapped.to_string()),
                                        ("streaming", "true".to_string()),
                                        (
                                            "elapsed_ms",
                                            elapsed_ms().to_string(),
                                        ),
                                    ],
                                );
                            }
                            Err(_) => {
                                // Client gone at commit: the winner
                                // attempt returns its disconnect
                                // outcome (partial usage, monitor
                                // lifecycle) and is recorded once.
                                client_gone = true;
                                if let Some(gate) = &gate {
                                    gate.set(StreamHedgeGate::CLIENT_GONE);
                                }
                                let _ =
                                    ack.send(StreamHedgeGate::CLIENT_GONE);
                            }
                        }
                    }
                    StreamHedgeEvent::Frame { attempt, frame, ack } => {
                        if winner == Some(attempt)
                            && !client_gone
                            && pending_return.is_none()
                        {
                            match frame_sink(&frame) {
                                Ok(()) => {
                                    frames_forwarded += 1;
                                    let _ = ack.send(true);
                                }
                                Err(_) => {
                                    // Client disconnected mid-stream:
                                    // cancel the winner's upstream
                                    // socket promptly; no failover,
                                    // no second stream.
                                    client_gone = true;
                                    if let Some((cancel, gate, _)) =
                                        running.get(&attempt)
                                    {
                                        gate.set(
                                            StreamHedgeGate::CLIENT_GONE,
                                        );
                                        cancel.cancel();
                                    }
                                    let _ = ack.send(false);
                                }
                            }
                        } else {
                            let _ = ack.send(false);
                        }
                    }
                    StreamHedgeEvent::Done {
                        attempt,
                        prepared,
                        result,
                        latency_ms,
                        panicked,
                    } => {
                        running.remove(&attempt);
                        if winner == Some(attempt) {
                            // The committed winner finished. Its
                            // terminal (completed / client
                            // disconnect / mid-stream upstream
                            // error) is recorded exactly once;
                            // losers drain as discards below.
                            let provider_id = prepared.provider.id.clone();
                            match result {
                                Ok(success) => {
                                    let terminal = match success
                                        .stream_terminal
                                    {
                                        Some(
                                            streaming::StreamTerminal::Completed,
                                        ) => "completed",
                                        Some(
                                            streaming::StreamTerminal::ClientDisconnected,
                                        ) => "client_disconnected",
                                        Some(
                                            streaming::StreamTerminal::UpstreamError,
                                        ) => "upstream_error",
                                        None => "completed",
                                    };
                                    let mut outcome = self
                                        .record_attempt_success(
                                            &prepared.provider,
                                            api_key,
                                            prepared.lease.as_ref(),
                                            prepared.permit,
                                            success,
                                            latency_ms,
                                        );
                                    self.limiter
                                        .release_quota_reservation(
                                            &prepared.reservation,
                                        );
                                    outcome.hedged = overlapped;
                                    outcome.hedge_attempts =
                                        attempts_started;
                                    won_event = Some((
                                        provider_id,
                                        attempt,
                                        terminal,
                                        panicked,
                                    ));
                                    pending_return = Some(Ok(outcome));
                                }
                                Err(attempt_error) => {
                                    // Committed, then failed (panic):
                                    // bytes already reached the
                                    // client, so this cannot become
                                    // a buffered error or a failover.
                                    // Record the failure once and
                                    // surface a streamed upstream-
                                    // error outcome.
                                    let _ = self.record_attempt_failure(
                                        &prepared.provider,
                                        api_key,
                                        prepared.lease.as_ref(),
                                        &attempt_error,
                                    );
                                    self.record_provider_failure(
                                        &prepared.provider,
                                        &attempt_error,
                                    );
                                    self.cancel_permit(
                                        &prepared.provider.id,
                                        prepared.permit,
                                    );
                                    self.limiter
                                        .release_quota_reservation(
                                            &prepared.reservation,
                                        );
                                    won_event = Some((
                                        provider_id.clone(),
                                        attempt,
                                        "upstream_error",
                                        panicked,
                                    ));
                                    pending_return = Some(Ok(ChatOutcome {
                                        text: String::new(),
                                        provider: provider_id,
                                        tool_calls: Vec::new(),
                                        refusal: None,
                                        reasoning: None,
                                        thinking: Vec::new(),
                                        stop: StopReason::default(),
                                        finish_reason: "stop".into(),
                                        usage: Usage::new(0, 0),
                                        credential_id: None,
                                        upstream_protocol: None,
                                        quota_warnings: Vec::new(),
                                        stream_terminal: Some(
                                            streaming::StreamTerminal::UpstreamError,
                                        ),
                                        cache_source: None,
                                        cache_headers: Vec::new(),
                                        hedged: overlapped,
                                        hedge_attempts: attempts_started,
                                    }));
                                }
                            }
                            continue;
                        }
                        if winner.is_some() || pending_return.is_some() {
                            // Loser finishing after the decision:
                            // discard, recording nothing but the
                            // monitor discard event.
                            let mapped = result.map(|success| success.outcome);
                            self.discard_hedge_loser(
                                attempt,
                                prepared,
                                &mapped,
                                panicked,
                                elapsed_ms(),
                            );
                            continue;
                        }
                        // Pre-commit completion: a failure (a
                        // success implies a head verdict, handled
                        // above; the Ok arm is defensive only).
                        match result {
                            Ok(success) => {
                                let provider_id =
                                    prepared.provider.id.clone();
                                let mut outcome = self
                                    .record_attempt_success(
                                        &prepared.provider,
                                        api_key,
                                        prepared.lease.as_ref(),
                                        prepared.permit,
                                        success,
                                        latency_ms,
                                    );
                                self.limiter.release_quota_reservation(
                                    &prepared.reservation,
                                );
                                outcome.hedged = overlapped;
                                outcome.hedge_attempts = attempts_started;
                                won_event = Some((
                                    provider_id,
                                    attempt,
                                    "completed",
                                    panicked,
                                ));
                                pending_return = Some(Ok(outcome));
                            }
                            Err(attempt_error) => {
                                let action = self.record_attempt_failure(
                                    &prepared.provider,
                                    api_key,
                                    prepared.lease.as_ref(),
                                    &attempt_error,
                                );
                                self.limiter.release_quota_reservation(
                                    &prepared.reservation,
                                );
                                hedge_monitor_event(
                                    &self.bugs,
                                    "hedge_attempt_failed",
                                    unified_core::bug_monitor::Outcome::Failed,
                                    &[
                                        ("attempt", attempt.to_string()),
                                        (
                                            "provider",
                                            prepared.provider.id.clone(),
                                        ),
                                        (
                                            "status",
                                            attempt_error
                                                .upstream_status
                                                .map(|s| s.to_string())
                                                .unwrap_or_else(|| {
                                                    "none".into()
                                                }),
                                        ),
                                        (
                                            "category",
                                            attempt_error
                                                .error
                                                .category()
                                                .to_string(),
                                        ),
                                        ("streaming", "true".to_string()),
                                        ("panicked", panicked.to_string()),
                                        (
                                            "elapsed_ms",
                                            elapsed_ms().to_string(),
                                        ),
                                    ],
                                );
                                if action
                                    == FailoverAction::ReturnImmediately
                                {
                                    // Malformed-request class: return
                                    // at once, cancel concurrent
                                    // attempts, never let one answer
                                    // instead. Nothing was committed.
                                    for (cancel, gate, _) in
                                        running.values()
                                    {
                                        gate.set(StreamHedgeGate::LOST);
                                        cancel.cancel();
                                    }
                                    self.cancel_permit(
                                        &prepared.provider.id,
                                        prepared.permit,
                                    );
                                    hedge_monitor_event(
                                        &self.bugs,
                                        "hedge_return_immediately",
                                        unified_core::bug_monitor::Outcome::Refused,
                                        &[
                                            (
                                                "provider",
                                                prepared.provider.id.clone(),
                                            ),
                                            (
                                                "attempt",
                                                attempt.to_string(),
                                            ),
                                            (
                                                "attempts",
                                                attempts_started.to_string(),
                                            ),
                                            ("streaming", "true".to_string()),
                                            (
                                                "elapsed_ms",
                                                elapsed_ms().to_string(),
                                            ),
                                        ],
                                    );
                                    pending_return =
                                        Some(Err(attempt_error.error));
                                    continue;
                                }
                                self.record_provider_failure(
                                    &prepared.provider,
                                    &attempt_error,
                                );
                                if attempt_error.error.kind
                                    == ErrorKind::RateLimited
                                {
                                    keep_earliest_retry(
                                        &mut limited_err,
                                        attempt_error.error,
                                    );
                                } else if attempt_error.error.kind
                                    == ErrorKind::QuotaExceeded
                                {
                                    keep_earliest_retry(
                                        &mut quota_err,
                                        attempt_error.error,
                                    );
                                } else {
                                    last_err = Some(attempt_error.error);
                                }
                                want_start = true;
                                start_reason = "failover";
                            }
                        }
                    }
                }
            }

            if let Some((provider, attempt, terminal, panicked)) = won_event {
                hedge_monitor_event(
                    &self.bugs,
                    "hedge_won",
                    unified_core::bug_monitor::Outcome::Ok,
                    &[
                        ("provider", provider),
                        ("winner_attempt", attempt.to_string()),
                        ("attempts", attempts_started.to_string()),
                        ("hedged", overlapped.to_string()),
                        ("streaming", "true".to_string()),
                        ("terminal", terminal.to_string()),
                        (
                            "frames_forwarded",
                            frames_forwarded.to_string(),
                        ),
                        ("panicked", panicked.to_string()),
                        ("elapsed_ms", elapsed_ms().to_string()),
                    ],
                );
            }
            if let Some(result) = pending_return {
                return result;
            }
            hedge_monitor_event(
                &self.bugs,
                "hedge_all_failed",
                unified_core::bug_monitor::Outcome::Failed,
                &[
                    ("attempts", attempts_started.to_string()),
                    ("streaming", "true".to_string()),
                    ("elapsed_ms", elapsed_ms().to_string()),
                    ("model", Self::monitor_model(&req.model)),
                ],
            );
            Err(select_failover_error(
                last_err,
                quota_err,
                overloaded_err,
                limited_err,
            ))
        })
    }

    /// Attempt one provider (with credential rotation). The breaker
    /// permit is resolved exactly once on every path: success,
    /// failure, or cancel when the attempt never reached upstream.
    fn try_provider(
        &self,
        p: &ProviderConfig,
        req: &ChatRequestFull,
        api_key: Option<&str>,
        session: Option<&str>,
        permit: BreakerPermit,
        budget: &AttemptBudget,
        call: &mut dyn FnMut(
            &Gateway,
            &ProviderConfig,
            &ChatRequestFull,
            Option<&str>,
            Option<&str>,
        ) -> Result<AttemptSuccess, AttemptError>,
    ) -> ProviderResult {
        let pooled = providers::ProviderKind::parse(&p.kind).is_pooled()
            && self.routing.lock().unwrap().pool(&p.id).is_some();
        let mut tried: Vec<usize> = Vec::new();
        let mut bucket_charged = false;
        let mut provider_error: Option<AttemptError> = None;

        loop {
            let now = now_ms();
            // Reserve a credential (pooled providers only).
            let lease = if pooled {
                let mut registry = self.routing.lock().unwrap();
                match registry.pool_mut(&p.id).and_then(|pool| {
                    pool.reserve_at(&tried, session, now)
                }) {
                    Some(lease) => Some(lease),
                    None => {
                        let exhaustion = registry
                            .pool(&p.id)
                            .map(|pool| pool.exhaustion_at(now));
                        drop(registry);
                        self.cancel_permit(&p.id, permit);
                        self.limiter.record_rejection_at(
                            api_key, Some(&p.id), ratelimit::now_ms_monotonic());
                        // If we already attempted and rotated through
                        // every key, that upstream error is the story;
                        // a pool that was exhausted before any attempt
                        // is a quota/rate-limit skip.
                        if let Some(prev) = provider_error.take() {
                            self.record_provider_failure(p, &prev);
                            return ProviderResult::Failed(prev.error);
                        }
                        let retry_ms = exhaustion
                            .as_ref()
                            .and_then(|e| e.retry_after_ms.or_else(|| {
                                e.next_available_ms.map(|t| t.saturating_sub(now))
                            }));
                        let retry_secs = retry_ms.map(|ms| ms.div_ceil(1000).max(1));
                        return match retry_secs {
                            Some(secs) => ProviderResult::SkippedRateLimited(
                                GatewayError::rate_limited(
                                    &format!("provider {} credentials", p.id), secs)),
                            None => ProviderResult::SkippedQuota(
                                GatewayError::quota_exceeded(
                                    &format!("provider {} credentials", p.id), None)),
                        };
                    }
                }
            } else {
                None
            };

            // Per-provider bucket, once per provider per request.
            if !bucket_charged {
                bucket_charged = true;
                if let Err(rl) = self.limiter.check_provider(&p.id) {
                    if let Some(lease) = &lease {
                        self.release_credential(&p.id, lease.index);
                    }
                    self.cancel_permit(&p.id, permit);
                    self.limiter.record_rejection_at(
                        api_key, Some(&p.id), ratelimit::now_ms_monotonic());
                    return ProviderResult::SkippedRateLimited(
                        GatewayError::rate_limited(&rl.scope, rl.retry_after_secs));
                }
            }

            // Failover attempt budget: claim before spending an
            // upstream attempt (credential rotation included).
            if !budget.claim() {
                if let Some(lease) = &lease {
                    self.release_credential(&p.id, lease.index);
                }
                self.cancel_permit(&p.id, permit);
                if let Some(prev) = provider_error.take() {
                    self.record_provider_failure(p, &prev);
                    return ProviderResult::Failed(prev.error);
                }
                let mut error = GatewayError::upstream(
                    "failover attempt budget exhausted");
                error.code = Some("failover_budget_exhausted".into());
                return ProviderResult::Failed(error);
            }

            let secret = lease.as_ref().map(|lease| {
                self.credential_refs
                    .lock()
                    .unwrap()
                    .get(&p.id)
                    .and_then(|refs| refs.get(lease.index))
                    .map(|r| r.resolve())
                    .unwrap_or_default()
            });
            let started = Instant::now();
            let result = call(
                self,
                p,
                req,
                secret.as_deref(),
                lease.as_ref().map(|l| l.id.as_str()),
            );
            let latency_ms = started.elapsed().as_secs_f64() * 1000.0;

            match result {
                Ok(success) => {
                    let outcome = self.record_attempt_success(
                        p, api_key, lease.as_ref(), permit, success, latency_ms);
                    return ProviderResult::Served(outcome);
                }
                Err(attempt) => {
                    if let Some(lease) = &lease {
                        tried.push(lease.index);
                    }
                    let action = self.record_attempt_failure(
                        p, api_key, lease.as_ref(), &attempt);
                    match action {
                        FailoverAction::ReturnImmediately => {
                            // Caller's request is at fault: do not
                            // stain breaker/health, release the probe.
                            self.cancel_permit(&p.id, permit);
                            return ProviderResult::ReturnImmediately(attempt.error);
                        }
                        FailoverAction::RotateCredential if pooled => {
                            // Try the next key on this provider; the
                            // loop head reserves it or reports pool
                            // exhaustion with this error.
                            provider_error = Some(attempt);
                            continue;
                        }
                        _ => {
                            self.record_provider_failure(p, &attempt);
                            return ProviderResult::Failed(attempt.error);
                        }
                    }
                }
            }
        }
    }


    /// Record one served attempt exactly once: credential
    /// success/release/usage, provider health + routing usage,
    /// and the single limiter served-usage record (key + provider)
    /// with quota warnings. Shared by the sequential loop and the
    /// hedged winner so accounting cannot drift; hedge losers
    /// never reach here. Streamed attempts are already committed
    /// to the client: completed = full success; disconnect =
    /// partial usage, no health stain, probe released unresolved;
    /// mid-stream upstream error = partial usage + provider
    /// failure.
    fn record_attempt_success(
        &self,
        p: &ProviderConfig,
        api_key: Option<&str>,
        lease: Option<&routing::CredentialLease>,
        permit: BreakerPermit,
        success: AttemptSuccess,
        latency_ms: f64,
    ) -> ChatOutcome {
        let now = now_ms();
        let mut outcome = success.outcome;
        outcome.stream_terminal = success.stream_terminal;
        // Streamed attempts are already committed to the
        // client: record the outcome honestly instead of
        // failing over. Completed = full success;
        // disconnect = partial usage, no health stain,
        // probe released unresolved; mid-stream upstream
        // error = partial usage + provider failure.
        let terminal = success.stream_terminal;
        let completed = matches!(
            terminal,
            None | Some(streaming::StreamTerminal::Completed)
        );
        if let Some(lease) = &lease {
            let mut registry = self.routing.lock().unwrap();
            if let Some(pool) = registry.pool_mut(&p.id) {
                match terminal {
                    Some(streaming::StreamTerminal::UpstreamError) => {
                        pool.mark_failure_at(lease.index, now);
                    }
                    Some(streaming::StreamTerminal::ClientDisconnected) => {}
                    _ => pool.mark_success_at(lease.index, latency_ms, now),
                }
                pool.release(lease.index);
                pool.record_usage(
                    lease.index,
                    (outcome.usage.prompt_tokens
                        + outcome.usage.completion_tokens) as u64,
                    0,
                );
            }
            outcome.credential_id = Some(lease.id.clone());
        }
        if completed {
            self.routing.lock().unwrap()
                .record_success_at(&p.id, latency_ms, now);
        }
        self.routing.lock().unwrap().record_usage(
            &p.id,
            (outcome.usage.prompt_tokens + outcome.usage.completion_tokens) as u64,
            0,
        );
        // The one usage record for this served request
        // (key + provider, cache included; partial on
        // stream disconnect/error). Nothing else in the
        // path records served usage, so admit /
        // record_served cannot double-count.
        let warnings = self.limiter.record_served(
            api_key, &p.id, &outcome.usage);
        outcome.quota_warnings = warnings
            .iter()
            .map(|w| format!("{}:{}:{}%", w.scope, w.dimension, w.percent))
            .collect();
        for w in &warnings {
            self.bugs.record(
                "gateway",
                "quota_warning",
                &format!("scope={} dimension={} percent={} exceeded={}",
                         w.scope, w.dimension, w.percent, w.exceeded),
            );
        }
        match terminal {
            Some(streaming::StreamTerminal::ClientDisconnected) => {
                self.cancel_permit(&p.id, permit);
                self.bugs.record(
                    "gateway",
                    "stream_client_disconnect",
                    &format!(
                        "provider={} prompt_tokens={} completion_tokens={}",
                        p.id,
                        outcome.usage.prompt_tokens,
                        outcome.usage.completion_tokens,
                    ),
                );
            }
            Some(streaming::StreamTerminal::UpstreamError) => {
                self.limiter.record_error_at(
                    api_key, Some(&p.id), ratelimit::now_ms_monotonic());
                self.bugs.record(
                    "gateway",
                    "stream_upstream_error",
                    &format!(
                        "provider={} prompt_tokens={} completion_tokens={}",
                        p.id,
                        outcome.usage.prompt_tokens,
                        outcome.usage.completion_tokens,
                    ),
                );
                let mut attempt = AttemptError::local(
                    GatewayError::upstream("mid-stream upstream error"));
                attempt.latency_ms = latency_ms;
                self.record_provider_failure(p, &attempt);
            }
            _ => {}
        }
        outcome
    }


    /// Record one failed attempt's per-attempt signals: limiter
    /// error count, the `provider_failed` monitor record (ids and
    /// codes only, never upstream body text or key material), and
    /// credential marking/release by failover action. Returns the
    /// action; the caller decides rotation vs provider-level
    /// failure vs immediate return. Shared by the sequential loop
    /// and hedged attempt failures; discarded hedge losers never
    /// reach here (their outcome is in the `hedge_loser_discarded`
    /// monitor record instead, and they stain nothing).
    fn record_attempt_failure(
        &self,
        p: &ProviderConfig,
        api_key: Option<&str>,
        lease: Option<&routing::CredentialLease>,
        attempt: &AttemptError,
    ) -> FailoverAction {
        let now = now_ms();
        self.limiter.record_error_at(
            api_key, Some(&p.id), ratelimit::now_ms_monotonic());
        // Monitor detail: ids/codes only, never upstream
        // body text or key material.
        self.bugs.record(
            "gateway",
            "provider_failed",
            &format!(
                "provider={} category={} status={} credential={}",
                p.id,
                attempt.error.category(),
                attempt.upstream_status
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| "none".into()),
                lease.as_ref().map(|l| l.id.as_str()).unwrap_or("none"),
            ),
        );
        let action = attempt.action();
        if let Some(lease) = &lease {
            let mut registry = self.routing.lock().unwrap();
            if let Some(pool) = registry.pool_mut(&p.id) {
                match (action, attempt.upstream_status) {
                    (FailoverAction::EntitlementDenied, Some(status)) => {
                        pool.note_status_only(lease.index, status);
                    }
                    (FailoverAction::RotateCredential, Some(status)) => {
                        pool.mark_status_at(
                            lease.index, status, attempt.retry_after_ms, now);
                    }
                    (FailoverAction::NextProvider, Some(status))
                        if status < 500 =>
                    {
                        pool.mark_status_at(
                            lease.index, status, attempt.retry_after_ms, now);
                    }
                    // 5xx / timeout / network: generic
                    // failure — cools the credential only
                    // after the configured threshold.
                    (FailoverAction::NextProvider, _) => {
                        pool.mark_failure_at(lease.index, now);
                    }
                    (FailoverAction::ReturnImmediately, Some(status)) => {
                        pool.note_status_only(lease.index, status);
                    }
                    _ => {}
                }
                pool.release(lease.index);
            }
        }
        action
    }

    /// Count one provider-level failure (health + breaker) for a
    /// request that exhausted this provider. Credential rotations
    /// that eventually succeed never reach here. An upstream 429
    /// also arms the provider rate-limit pressure until the pool's
    /// earliest credential returns (or the error's Retry-After).
    fn record_provider_failure(&self, p: &ProviderConfig, attempt: &AttemptError) {
        let now = now_ms();
        let code = match attempt.upstream_status {
            Some(status) => format!("upstream_{status}"),
            None if attempt.error.kind == ErrorKind::Timeout => "timeout".to_string(),
            None => "transport".to_string(),
        };
        let mut registry = self.routing.lock().unwrap();
        registry.record_failure_code_at(&p.id, Some(attempt.latency_ms), Some(&code), now);
        if attempt.upstream_status == Some(429) {
            let until = registry
                .pool(&p.id)
                .and_then(|pool| pool.exhaustion_at(now).next_available_ms)
                .unwrap_or_else(|| {
                    now + attempt.error.retry_after_secs.unwrap_or(5) * 1000
                });
            if until > now {
                registry.set_rate_limited_until(&p.id, Some(until));
            }
        }
    }

    fn release_credential(&self, provider_id: &str, index: usize) {
        if let Some(pool) = self.routing.lock().unwrap().pool_mut(provider_id) {
            pool.release(index);
        }
    }

    /// Release a breaker permit without an outcome (attempt never
    /// reached upstream). Normal permits need no release.
    fn cancel_permit(&self, provider_id: &str, permit: BreakerPermit) {
        if permit == BreakerPermit::Probe {
            if let Some(breaker) = self.routing.lock().unwrap().breaker_mut(provider_id) {
                breaker.cancel_probe_at(now_ms());
            }
        }
    }

    /// Extra CA PEM for outbound provider HTTPS (private/self-signed
    /// upstream), read from `tls.ca_cert_path` when configured. Public
    /// https:// providers verify against the web roots without it.
    fn outbound_ca_pem(&self) -> Result<Option<String>, AttemptError> {
        match &self.config.tls.ca_cert_path {
            Some(path) => std::fs::read_to_string(path)
                .map(Some)
                .map_err(|e| AttemptError::local(
                    GatewayError::upstream(format!("tls.ca_cert_path {path}: {e}")))),
            None => Ok(None),
        }
    }

    fn estimate_usage(&self, req: &ChatRequestFull, resp: &NormalizedResponse) -> Usage {
        let pairs: Vec<(String, String)> =
            req.messages.iter().map(|m| (m.role.clone(), m.text.clone())).collect();
        let prompt = streaming::estimate_chat_tokens(&pairs, req.system.as_deref());
        let mut completion = streaming::estimate_tokens(&resp.text)
            + resp.refusal.as_deref().map(streaming::estimate_tokens).unwrap_or(0)
            + resp.reasoning.as_deref().map(streaming::estimate_tokens).unwrap_or(0);
        for c in &resp.tool_calls {
            completion += streaming::estimate_tokens(&c.arguments_string()) + 4;
        }
        Usage::new(prompt, completion)
    }

    /// Turn a normalized provider reply into a [`ChatOutcome`]:
    /// refusal/reasoning/thinking/stop/cache usage ride through,
    /// usage is estimated only when the provider reported none, and
    /// a reply with tool calls reports `tool_calls` unless it was
    /// truncated/filtered.
    fn finish_outcome(
        &self,
        req: &ChatRequestFull,
        provider: &str,
        resp: NormalizedResponse,
    ) -> ChatOutcome {
        let mut stop = resp.stop.clone();
        if !resp.tool_calls.is_empty()
            && !matches!(stop, StopReason::MaxTokens | StopReason::Refusal
                | StopReason::ContextWindowExceeded)
        {
            stop = StopReason::ToolUse;
        }
        let finish_reason = stop.to_openai().to_string();
        // Reported usage wins per side; a zero side beside real
        // input/output is a missing count, not a free request —
        // estimate only that side instead of billing 0 or
        // discarding the reported side.
        let usage = match resp.usage {
            Some(mut usage) => {
                let has_output = !resp.text.is_empty()
                    || !resp.tool_calls.is_empty()
                    || resp.refusal.as_deref().is_some_and(|r| !r.is_empty())
                    || resp.reasoning.as_deref().is_some_and(|r| !r.is_empty());
                if usage.prompt_tokens == 0 || (usage.completion_tokens == 0 && has_output) {
                    let estimated = self.estimate_usage(req, &resp);
                    if usage.prompt_tokens == 0 {
                        usage.prompt_tokens = estimated.prompt_tokens;
                    }
                    if usage.completion_tokens == 0 && has_output {
                        usage.completion_tokens = estimated.completion_tokens;
                    }
                }
                usage
            }
            None => self.estimate_usage(req, &resp),
        };
        ChatOutcome {
            text: resp.text,
            provider: provider.to_string(),
            tool_calls: resp.tool_calls,
            refusal: resp.refusal,
            reasoning: resp.reasoning,
            thinking: resp.thinking,
            stop,
            finish_reason,
            usage,
            credential_id: None,
            upstream_protocol: None,
            quota_warnings: Vec::new(),
            stream_terminal: None,
            cache_source: None,
            cache_headers: Vec::new(),
            hedged: false,
            hedge_attempts: 0,
        }
    }

    /// One upstream attempt. `secret` is the pooled credential's
    /// resolved key when the provider has a pool; otherwise the
    /// provider's single `api_key_env` value is used.
    fn call_provider(
        &self,
        p: &ProviderConfig,
        req: &ChatRequestFull,
        secret: Option<&str>,
    ) -> Result<ChatOutcome, AttemptError> {
        self.call_provider_cancellable(p, req, secret, None)
    }

    /// [`Gateway::call_provider`] with a hedge cancellation token:
    /// a cancelled attempt aborts its upstream socket promptly and
    /// never submits a request it has not sent yet.
    fn call_provider_cancellable(
        &self,
        p: &ProviderConfig,
        req: &ChatRequestFull,
        secret: Option<&str>,
        cancel: Option<&tls::RequestCancel>,
    ) -> Result<ChatOutcome, AttemptError> {
        let started = Instant::now();
        // Post-call guardrails inside the attempt: the masked reply
        // is what usage recording, the exact cache and the client
        // see; a block is a 400 that returns immediately (no
        // failover, no usage record, never cached).
        let mut result = self.call_provider_inner(p, req, secret, cancel)
            .and_then(|outcome| self.apply_guardrails_post(outcome));
        if let Err(e) = &mut result {
            e.latency_ms = started.elapsed().as_secs_f64() * 1000.0;
            // A transport failure that consumed the whole deadline
            // is a timeout even when the OS error string does not
            // say so (Linux read-timeout is EAGAIN).
            if e.upstream_status.is_none()
                && e.error.kind == ErrorKind::Upstream
                && !cancel.is_some_and(|c| c.is_cancelled())
                && started.elapsed() >= self.upstream_timeout.mul_f64(0.95)
            {
                e.error = GatewayError::timeout(format!(
                    "upstream timeout after {}ms: {}",
                    self.upstream_timeout.as_millis(),
                    e.error.message,
                ));
            }
        }
        result
    }

    fn call_provider_inner(
        &self,
        p: &ProviderConfig,
        req: &ChatRequestFull,
        secret: Option<&str>,
        cancel: Option<&tls::RequestCancel>,
    ) -> Result<ChatOutcome, AttemptError> {
        if cancel.is_some_and(|c| c.is_cancelled()) {
            return Err(AttemptError::local(GatewayError::upstream(
                tls::REQUEST_CANCELLED,
            )));
        }
        match providers::ProviderKind::parse(&p.kind) {
            providers::ProviderKind::Echo => Ok(self.echo_provider(p, req)),
            kind if kind.is_http() => {
                self.call_http_provider(p, req, secret, cancel)
            }
            providers::ProviderKind::Website => Err(AttemptError::local(GatewayError::upstream(
                "website provider is served by the website section; register it there",
            ))),
            _ => Err(AttemptError::local(
                GatewayError::upstream(format!("unknown provider kind: {}", p.kind)))),
        }
    }

    /// HTTP provider attempt (OpenAI/Anthropic/Ollama/Gemini/Azure,
    /// wave 16). The carried
    /// `NormalizedRequest` renders the complete upstream body
    /// (images, tools, thinking, stop, cache control, …) with
    /// tool names sanitized for that provider; response tool-call
    /// names are restored to the client's originals. A JSON reply
    /// parses via `NormalizedResponse::parse_*`; an SSE reply
    /// (SSE-only provider) is reassembled via the streaming
    /// accumulators. Either way refusal/reasoning/thinking/cache
    /// usage are preserved.
    fn call_http_provider(
        &self,
        p: &ProviderConfig,
        req: &ChatRequestFull,
        secret: Option<&str>,
        cancel: Option<&tls::RequestCancel>,
    ) -> Result<ChatOutcome, AttemptError> {
        let kind = providers::ProviderKind::parse(&p.kind);
        let key = secret.map(str::to_string).unwrap_or_else(|| {
            p.api_key_env.as_ref()
                .and_then(|e| std::env::var(e).ok()).unwrap_or_default()
        });
        let mut normalized = req.normalized_request();
        // Always ask upstream for the buffered form (see module
        // docs); an SSE/NDJSON answer is still consumed below.
        normalized.stream = false;
        normalized.include_usage = false;
        // Fails closed on features with no twin on this provider
        // (e.g. a non-text response_format on Anthropic, forced
        // tool choice on Ollama); failover may still serve it from
        // another provider.
        let (body, name_map) = match kind {
            providers::ProviderKind::Anthropic => {
                normalized.render_anthropic().map_err(AttemptError::local)?
            }
            providers::ProviderKind::Ollama => {
                providers::render_ollama(&normalized, false).map_err(AttemptError::local)?
            }
            providers::ProviderKind::Gemini => {
                providers::render_gemini(&normalized).map_err(AttemptError::local)?
            }
            providers::ProviderKind::OpenAiResponses => {
                providers::render_responses(&normalized).map_err(AttemptError::local)?
            }
            providers::ProviderKind::Bedrock => {
                cloud::render_bedrock(&normalized).map_err(AttemptError::local)?
            }
            providers::ProviderKind::Vertex => {
                providers::render_gemini(&normalized).map_err(AttemptError::local)?
            }
            _ => normalized.render_openai(),
        };
        let azure_version = std::env::var("UNIFIED_AZURE_API_VERSION").ok();
        let url = providers::chat_endpoint(
            kind, &p.base_url, &normalized.model, false, azure_version.as_deref(),
        )
        .map_err(AttemptError::local)?;
        let url = self.apply_path_prefix(&p.id, url);
        let headers = self.upstream_headers(p, kind, &key, Some(req));
        let headers = self.apply_cloud_auth(
            p, kind, &key, "POST", &url, body.to_string().as_bytes(), headers)?;
        let proxy = self.resolve_proxy(&p.id, &url);
        self.check_egress(&url, proxy.as_ref())?;
        let ca = self.outbound_ca_pem()?;
        let transport = tls::http_or_https_request_negotiated_cancellable_proxied(
            "POST", &url, &headers,
            Some(&body.to_string()), self.upstream_timeout, ca.as_deref(),
            cancel, proxy.as_ref(),
        );
        self.note_proxy_attempt(
            proxy.as_ref(),
            transport.as_ref().err().map(String::as_str));
        let (resp, upstream_protocol) =
            transport.map_err(|e| self.transport_error(e))?;
        if resp.status >= 400 {
            return Err(self.status_error(
                resp.status, &resp.body, resp.retry_after_ms(),
                resp.header("x-amzn-errortype")));
        }
        let mut normalized_resp = self.parse_upstream_reply(kind, &resp)?;
        normalized_resp.tool_calls = name_map.restore_calls(&normalized_resp.tool_calls);
        if normalized_resp.text.is_empty()
            && normalized_resp.tool_calls.is_empty()
            && normalized_resp.refusal.as_deref().unwrap_or("").is_empty()
        {
            return Err(AttemptError::local(GatewayError::upstream(
                "upstream: no content")));
        }
        let mut outcome = self.finish_outcome(req, &p.id, normalized_resp);
        outcome.upstream_protocol =
            Some(upstream_protocol.as_str().to_string());
        Ok(outcome)
    }

    // -----------------------------------------------------------------------
    // Incremental streaming attempt (client asked for `stream: true`)
    //
    // Failover/credential rotation are possible only until the first
    // byte is committed to the client (head sink). After commit, a
    // mid-stream upstream error ends the stream with a terminal SSE
    // error event in the client's shape and a client disconnect
    // cancels the upstream request; both return `Ok` with the
    // terminal kind so `try_provider` records partial usage exactly
    // once instead of failing over a half-sent reply.
    // -----------------------------------------------------------------------

    fn stream_head_headers(
        provider: &str,
        credential_id: Option<&str>,
        upstream_protocol: Option<&str>,
    ) -> Vec<(String, String)> {
        let mut headers = vec![
            ("x-provider".to_string(), provider.to_string()),
            ("Cache-Control".to_string(), "no-cache".to_string()),
            ("X-Accel-Buffering".to_string(), "no".to_string()),
        ];
        if let Some(cred) = credential_id {
            headers.push(("x-credential".to_string(), cred.to_string()));
        }
        if let Some(proto) = upstream_protocol {
            headers.push(("x-upstream-protocol".to_string(), proto.to_string()));
        }
        headers
    }

    /// SSE frames rendering a complete outcome (echo provider, or an
    /// upstream that answered JSON despite `stream: true`).
    fn outcome_stream_frames(
        &self,
        protocol: &str,
        model: &str,
        outcome: &ChatOutcome,
        include_usage: bool,
    ) -> Vec<String> {
        let now_ms = unified_core::now_ms();
        let normalized = NormalizedResponse {
            id: if protocol == "anthropic" {
                format!("msg_{now_ms}")
            } else {
                format!("chatcmpl-{now_ms}")
            },
            model: model.to_string(),
            text: outcome.text.clone(),
            refusal: outcome.refusal.clone(),
            reasoning: outcome.reasoning.clone(),
            thinking: outcome.thinking.clone(),
            tool_calls: outcome.tool_calls.clone(),
            stop: outcome.stop.clone(),
            usage: Some(outcome.usage),
        };
        let body = if protocol == "anthropic" {
            anthropic_outcome_stream(&normalized)
        } else {
            openai_outcome_stream(&normalized, (now_ms / 1000) as u64, include_usage)
        };
        body.split_inclusive("\n\n").map(str::to_string).collect()
    }

    /// Write a complete outcome as SSE frames through the sinks.
    /// A sink failure is a client disconnect: partial usage scales
    /// with the frames actually written. The reply is complete
    /// (buffered) here, so post-call guardrails run before the
    /// first byte is committed; a block is a pre-commit 400.
    #[allow(clippy::too_many_arguments)]
    fn write_buffered_stream(
        &self,
        protocol: &str,
        model: &str,
        include_usage: bool,
        credential_id: Option<&str>,
        outcome: ChatOutcome,
        head_sink: &mut HeadSink<'_>,
        frame_sink: &mut FrameSink<'_>,
        hedge_gate: Option<&StreamHedgeGate>,
    ) -> Result<AttemptSuccess, AttemptError> {
        let mut outcome = self.apply_guardrails_post(outcome)?;
        let frames = self.outcome_stream_frames(protocol, model, &outcome, include_usage);
        let total = frames.len().max(1);
        let mut written = 0usize;
        // One monitor StreamGuard per streamed response, even when
        // the reply was buffered upstream (echo / JSON answer):
        // open now, first-chunk/progress as frames are written,
        // exactly one terminal below. Counts only, never text.
        // Hedged attempts (wave 15) open the guard only after the
        // head verdict: a loser never reached the client, so it
        // must not open a stream lifecycle in the monitor; the
        // winner's guard opens at commit and the client-gone-at-
        // commit case opens+finishes it below, exactly once.
        let mut guard = if hedge_gate.is_some() {
            streaming::StreamGuardTap::new(None, None, model)
        } else {
            streaming::StreamGuardTap::new(
                Some(&self.bugs),
                Some(&outcome.provider),
                model,
            )
        };
        let head_failed = head_sink(
            200,
            "text/event-stream",
            &Self::stream_head_headers(
                &outcome.provider, credential_id,
                outcome.upstream_protocol.as_deref()),
        )
        .is_err();
        if head_failed && hedge_gate.is_some_and(|gate| gate.lost()) {
            // Hedge loser at the commit gate: nothing was written
            // to the client and nothing is recorded for it.
            return Err(AttemptError::local(GatewayError::upstream(
                tls::REQUEST_CANCELLED,
            )));
        }
        if hedge_gate.is_some() {
            guard = streaming::StreamGuardTap::new(
                Some(&self.bugs),
                Some(&outcome.provider),
                model,
            );
        }
        let mut disconnected = head_failed;
        if !disconnected {
            for frame in &frames {
                if frame_sink(frame).is_err() {
                    disconnected = true;
                    break;
                }
                guard.frame_written(frame.len());
                written += 1;
            }
        }
        guard.finish(
            if disconnected {
                streaming::StreamTerminal::ClientDisconnected
            } else {
                streaming::StreamTerminal::Completed
            },
            None,
        );
        if disconnected {
            outcome.usage.completion_tokens =
                outcome.usage.completion_tokens * written / total;
            let keep = outcome.text.chars().count() * written / total;
            outcome.text = outcome.text.chars().take(keep).collect();
            Ok(AttemptSuccess {
                outcome,
                stream_terminal: Some(streaming::StreamTerminal::ClientDisconnected),
            })
        } else {
            Ok(AttemptSuccess {
                outcome,
                stream_terminal: Some(streaming::StreamTerminal::Completed),
            })
        }
    }

    /// One streaming provider attempt. Errors are pre-commit only
    /// (nothing written to the sinks yet), so the caller may rotate
    /// credentials / fail over exactly like the buffered path.
    #[allow(clippy::too_many_arguments)]
    fn call_provider_streaming(
        &self,
        p: &ProviderConfig,
        req: &ChatRequestFull,
        secret: Option<&str>,
        credential_id: Option<&str>,
        protocol: &str,
        model: &str,
        include_usage: bool,
        head_sink: &mut HeadSink<'_>,
        frame_sink: &mut FrameSink<'_>,
        hedge: Option<(&tls::RequestCancel, &StreamHedgeGate)>,
    ) -> Result<AttemptSuccess, AttemptError> {
        let started = Instant::now();
        if hedge.is_some_and(|(cancel, _)| cancel.is_cancelled()) {
            return Err(AttemptError::local(GatewayError::upstream(
                tls::REQUEST_CANCELLED,
            )));
        }
        let mut result = match providers::ProviderKind::parse(&p.kind) {
            providers::ProviderKind::Echo => {
                let outcome = self.echo_provider(p, req);
                self.write_buffered_stream(
                    protocol, model, include_usage, credential_id, outcome,
                    head_sink, frame_sink, hedge.map(|(_, gate)| gate),
                )
            }
            kind if kind.is_http() => self.call_http_provider_streaming(
                p, req, secret, credential_id, protocol, model, include_usage,
                head_sink, frame_sink, hedge,
            ),
            providers::ProviderKind::Website => Err(AttemptError::local(GatewayError::upstream(
                "website provider is served by the website section; register it there",
            ))),
            _ => Err(AttemptError::local(
                GatewayError::upstream(format!("unknown provider kind: {}", p.kind)))),
        };
        if let Err(e) = &mut result {
            e.latency_ms = started.elapsed().as_secs_f64() * 1000.0;
            if e.upstream_status.is_none()
                && e.error.kind == ErrorKind::Upstream
                && !hedge.is_some_and(|(cancel, _)| cancel.is_cancelled())
                && started.elapsed() >= self.upstream_timeout.mul_f64(0.95)
            {
                e.error = GatewayError::timeout(format!(
                    "upstream timeout after {}ms: {}",
                    self.upstream_timeout.as_millis(),
                    e.error.message,
                ));
            }
        }
        result
    }

    /// Streaming HTTP attempt: ask the upstream to stream, commit to
    /// the client once the head (and first body bytes) are in, then
    /// pump chunk by chunk. An upstream that answers JSON instead is
    /// rendered as a buffered SSE stream; an error status is read
    /// (bounded) and returned pre-commit for rotation/failover.
    #[allow(clippy::too_many_arguments)]
    fn call_http_provider_streaming(
        &self,
        p: &ProviderConfig,
        req: &ChatRequestFull,
        secret: Option<&str>,
        credential_id: Option<&str>,
        protocol: &str,
        model: &str,
        include_usage: bool,
        head_sink: &mut HeadSink<'_>,
        frame_sink: &mut FrameSink<'_>,
        hedge: Option<(&tls::RequestCancel, &StreamHedgeGate)>,
    ) -> Result<AttemptSuccess, AttemptError> {
        use std::io::Read as _;
        let kind = providers::ProviderKind::parse(&p.kind);
        let anthropic = kind == providers::ProviderKind::Anthropic;
        let key = secret.map(str::to_string).unwrap_or_else(|| {
            p.api_key_env.as_ref()
                .and_then(|e| std::env::var(e).ok()).unwrap_or_default()
        });
        let mut normalized = req.normalized_request();
        normalized.stream = true;
        // Always request usage from an OpenAI upstream (accounting +
        // Anthropic message_delta); the pump strips the usage chunk
        // again for OpenAI clients that did not ask for it.
        normalized.include_usage = true;
        let tool_names: Vec<String> =
            normalized.tools.iter().map(|t| t.name.clone()).collect();
        let (body, name_map) = match kind {
            providers::ProviderKind::Anthropic => {
                normalized.render_anthropic().map_err(AttemptError::local)?
            }
            providers::ProviderKind::Ollama => {
                providers::render_ollama(&normalized, true).map_err(AttemptError::local)?
            }
            providers::ProviderKind::Gemini => {
                providers::render_gemini(&normalized).map_err(AttemptError::local)?
            }
            providers::ProviderKind::OpenAiResponses => {
                providers::render_responses(&normalized).map_err(AttemptError::local)?
            }
            providers::ProviderKind::Bedrock => {
                cloud::render_bedrock(&normalized).map_err(AttemptError::local)?
            }
            providers::ProviderKind::Vertex => {
                providers::render_gemini(&normalized).map_err(AttemptError::local)?
            }
            _ => normalized.render_openai(),
        };
        let azure_version = std::env::var("UNIFIED_AZURE_API_VERSION").ok();
        let url = providers::chat_endpoint(
            kind, &p.base_url, &normalized.model, true, azure_version.as_deref(),
        )
        .map_err(AttemptError::local)?;
        let url = self.apply_path_prefix(&p.id, url);
        let headers = self.upstream_headers(p, kind, &key, Some(req));
        let headers = self.apply_cloud_auth(
            p, kind, &key, "POST", &url, body.to_string().as_bytes(), headers)?;
        let proxy = self.resolve_proxy(&p.id, &url);
        self.check_egress(&url, proxy.as_ref())?;
        let ca = self.outbound_ca_pem()?;
        // `upstream_timeout` bounds connect/head/idle reads here, not
        // the total generation time (see `open_upstream_stream`).
        // Hedged attempts pass their cancel token in (wave 15), so a
        // loser blocked in connect/handshake/head-read aborts by
        // socket shutdown instead of running to the timeout.
        let mut head = streaming::open_upstream_stream_proxied(
            "POST", &url, &headers,
            Some(&body.to_string()), self.upstream_timeout, ca.as_deref(),
            hedge.map(|(cancel, _)| cancel), proxy.as_ref(),
        )
        .map_err(|e| {
            self.note_proxy_attempt(proxy.as_ref(), Some(&e));
            if hedge.is_some_and(|(cancel, _)| cancel.is_cancelled()) {
                AttemptError::local(GatewayError::upstream(
                    tls::REQUEST_CANCELLED,
                ))
            } else {
                self.transport_error(e)
            }
        })?;
        self.note_proxy_attempt(proxy.as_ref(), None);
        if head.status >= 400 {
            let mut payload = Vec::new();
            let _ = head.body.by_ref().take(256 * 1024).read_to_end(&mut payload);
            return Err(self.status_error(
                head.status,
                &String::from_utf8_lossy(&payload),
                head.retry_after_ms(),
                head.header("x-amzn-errortype"),
            ));
        }
        // Peek the first body bytes before committing: this decides
        // SSE vs JSON, detects the dialect of a compat provider, and
        // keeps failover possible when the upstream dies before
        // sending anything.
        let mut peek: Vec<u8> = Vec::new();
        loop {
            if peek.iter().any(|b| !b.is_ascii_whitespace()) || peek.len() >= 8192 {
                break;
            }
            let mut tmp = [0u8; 8192];
            match head.body.read(&mut tmp) {
                Ok(0) => break,
                Ok(n) => peek.extend_from_slice(&tmp[..n]),
                Err(e) => {
                    if hedge.is_some_and(|(cancel, _)| cancel.is_cancelled()) {
                        return Err(AttemptError::local(
                            GatewayError::upstream(tls::REQUEST_CANCELLED),
                        ));
                    }
                    if peek.is_empty() {
                        return Err(self.transport_error(e.to_string()));
                    }
                    break; // pump surfaces it as a terminal error event
                }
            }
        }
        if peek.iter().all(|b| b.is_ascii_whitespace()) {
            return Err(AttemptError::local(GatewayError::upstream(
                "upstream: no content")));
        }
        let first = peek.iter().find(|b| !b.is_ascii_whitespace()).copied();
        let translated = matches!(
            kind,
            providers::ProviderKind::Ollama
                | providers::ProviderKind::Gemini
                | providers::ProviderKind::OpenAiResponses
                | providers::ProviderKind::Bedrock
                | providers::ProviderKind::Vertex
        );
        if translated {
            // A translated upstream that answers 200 with an error
            // object as its first chunk (Ollama {"error": …}, Gemini
            // {"error": {…}}) is a pre-commit failure: fail over /
            // rotate instead of committing a 200 error stream.
            let peek_text = String::from_utf8_lossy(&peek);
            let first_payload = peek_text
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .map(|line| line.strip_prefix("data:").map(str::trim).unwrap_or(line));
            if let Some(payload) = first_payload {
                if let Ok(v) = serde_json::from_str::<Value>(payload) {
                    let message = v["error"]
                        .as_str()
                        .map(str::to_string)
                        .or_else(|| {
                            v["error"]["message"].as_str().map(str::to_string)
                        });
                    if let Some(message) = message {
                        head.cancel.cancel();
                        return Err(AttemptError::local(GatewayError::upstream(
                            errors::sanitize_message(&message),
                        )));
                    }
                }
            }
        }
        if !translated && !head.is_sse() && first == Some(b'{') {
            // JSON despite stream:true — read it (bounded), render
            // as SSE frames. Still pre-commit until the head sink.
            let mut payload = peek;
            head.body
                .by_ref()
                .take(4 * 1024 * 1024)
                .read_to_end(&mut payload)
                .map_err(|e| self.transport_error(e.to_string()))?;
            let resp = tls::HttpResponse {
                status: head.status,
                headers: head.headers.clone(),
                body: String::from_utf8_lossy(&payload).into_owned(),
                body_bytes: payload,
            };
            let mut normalized_resp = self.parse_upstream_reply(kind, &resp)?;
            normalized_resp.tool_calls = name_map.restore_calls(&normalized_resp.tool_calls);
            if normalized_resp.text.is_empty()
                && normalized_resp.tool_calls.is_empty()
                && normalized_resp.refusal.as_deref().unwrap_or("").is_empty()
            {
                return Err(AttemptError::local(GatewayError::upstream(
                    "upstream: no content")));
            }
            let mut outcome = self.finish_outcome(req, &p.id, normalized_resp);
            outcome.upstream_protocol =
                Some(head.protocol.as_str().to_string());
            return self.write_buffered_stream(
                protocol, model, include_usage, credential_id, outcome,
                head_sink, frame_sink, hedge.map(|(_, gate)| gate),
            );
        }
        // SSE: dialect from unmistakable markers when present (compat
        // provider registered under the wrong kind), else provider kind.
        let peek_text = String::from_utf8_lossy(&peek);
        let anthropic_markers = peek_text.contains("\"message_start\"")
            || peek_text.contains("\"content_block_start\"")
            || peek_text.contains("event: message_");
        let openai_markers = peek_text.contains("\"chat.completion.chunk\"")
            || peek_text.contains("\"choices\"");
        let upstream_dialect = if translated {
            streaming::StreamDialect::OpenAi
        } else if anthropic_markers && !openai_markers {
            streaming::StreamDialect::Anthropic
        } else if openai_markers && !anthropic_markers {
            streaming::StreamDialect::OpenAi
        } else if anthropic {
            streaming::StreamDialect::Anthropic
        } else {
            streaming::StreamDialect::OpenAi
        };
        let client_dialect = if protocol == "anthropic" {
            streaming::StreamDialect::Anthropic
        } else {
            streaming::StreamDialect::OpenAi
        };
        let pairs: Vec<(String, String)> =
            req.messages.iter().map(|m| (m.role.clone(), m.text.clone())).collect();
        let prompt_estimate =
            streaming::estimate_chat_tokens(&pairs, req.system.as_deref());
        let now_ms = unified_core::now_ms();
        let mut cfg = streaming::StreamPumpConfig::new(
            upstream_dialect,
            client_dialect,
            &if protocol == "anthropic" {
                format!("msg_{now_ms}")
            } else {
                format!("chatcmpl-{now_ms}")
            },
            model,
        );
        cfg.created = (now_ms / 1000) as u64;
        cfg.include_usage = include_usage;
        cfg.prompt_tokens_estimate = prompt_estimate;
        // Monitor guard for this streamed response (site = provider);
        // stall observations at half the upstream idle timeout.
        cfg.monitor = Some(self.bugs.clone());
        cfg.monitor_site = Some(p.id.clone());
        cfg.stall_threshold = (self.upstream_timeout / 2)
            .clamp(Duration::from_secs(1), streaming::STREAM_STALL_THRESHOLD);
        cfg.name_restore = tool_names
            .iter()
            .filter_map(|original| {
                let sanitized = name_map.forward(original);
                (sanitized != *original).then(|| (sanitized, original.clone()))
            })
            .collect();
        // Commit point: after the head sink succeeds there is no
        // failover — the pump owns the stream to its terminal event.
        if head_sink(
            200,
            "text/event-stream",
            &Self::stream_head_headers(
                &p.id, credential_id,
                Some(head.protocol.as_str())),
        )
        .is_err()
        {
            head.cancel.cancel();
            if hedge.is_some_and(|(_, gate)| gate.lost()) {
                // Hedge loser at the commit gate: the winner owns
                // the client; this attempt wrote nothing, opens no
                // stream monitor lifecycle, and records no usage.
                return Err(AttemptError::local(GatewayError::upstream(
                    tls::REQUEST_CANCELLED,
                )));
            }
            // The client left at commit: the streamed response still
            // gets its monitor lifecycle (open -> client-disconnect
            // terminal, no first chunk).
            streaming::StreamGuardTap::new(Some(&self.bugs), Some(&p.id), model)
                .finish(streaming::StreamTerminal::ClientDisconnected, None);
            let outcome = ChatOutcome {
                text: String::new(),
                provider: p.id.clone(),
                tool_calls: Vec::new(),
                refusal: None,
                reasoning: None,
                thinking: Vec::new(),
                stop: StopReason::default(),
                finish_reason: "stop".into(),
                usage: Usage::new(prompt_estimate, 0),
                credential_id: None,
                upstream_protocol: Some(head.protocol.as_str().to_string()),
                quota_warnings: Vec::new(),
                stream_terminal: Some(streaming::StreamTerminal::ClientDisconnected),
                cache_source: None,
                cache_headers: Vec::new(),
            hedged: false,
            hedge_attempts: 0,
            };
            return Ok(AttemptSuccess {
                outcome,
                stream_terminal: Some(streaming::StreamTerminal::ClientDisconnected),
            });
        }
        let upstream_protocol = head.protocol;
        let raw_reader = std::io::Cursor::new(peek).chain(head.body);
        // Ollama NDJSON / Gemini SSE are translated to OpenAI chunks
        // incrementally (wave 16); the pump then owns monitor,
        // backpressure, cancellation and the exactly-once terminal
        // for either client dialect, unchanged.
        let pumped = if translated {
            let reader = providers::TranslatedStreamReader::new(
                raw_reader,
                kind,
                cfg.id.clone(),
                model.to_string(),
                cfg.created,
            );
            streaming::pump_stream(reader, cfg, &head.cancel, frame_sink)
        } else {
            streaming::pump_stream(raw_reader, cfg, &head.cancel, frame_sink)
        };
        // A completed-but-empty stream is an upstream failure for
        // accounting/breaker purposes (the client already received
        // the empty terminal sequence; it cannot be failed over).
        let terminal = if pumped.terminal == streaming::StreamTerminal::Completed
            && !pumped.saw_content
        {
            streaming::StreamTerminal::UpstreamError
        } else {
            pumped.terminal
        };
        let stop = pumped.stop.clone().unwrap_or_default();
        let outcome = ChatOutcome {
            text: pumped.text.clone(),
            provider: p.id.clone(),
            // Tool calls were streamed to the client; they are not
            // reassembled into the outcome (monitor use only).
            tool_calls: Vec::new(),
            refusal: None,
            reasoning: None,
            thinking: Vec::new(),
            finish_reason: stop.to_openai().to_string(),
            stop,
            usage: pumped.usage,
            credential_id: None,
            upstream_protocol: Some(upstream_protocol.as_str().to_string()),
            quota_warnings: Vec::new(),
            stream_terminal: Some(terminal),
            cache_source: None,
            cache_headers: Vec::new(),
            hedged: false,
            hedge_attempts: 0,
        };
        Ok(AttemptSuccess { outcome, stream_terminal: Some(terminal) })
    }

    /// Parse a successful upstream reply by provider kind (wave 16):
    /// SSE/NDJSON when the content type says so (or the body is
    /// plainly a stream despite a JSON/missing content type), JSON
    /// otherwise. Ollama NDJSON and Gemini SSE reassemble through
    /// the providers module; OpenAI/Anthropic/Azure keep the wave-7
    /// accumulators with dialect-marker override.
    fn parse_upstream_reply(
        &self,
        kind: providers::ProviderKind,
        resp: &tls::HttpResponse,
    ) -> Result<NormalizedResponse, AttemptError> {
        if kind == providers::ProviderKind::Bedrock {
            // ConverseStream answers are binary event-stream frames;
            // Converse answers are JSON. The content type decides,
            // with a frame-shape fallback.
            let event_stream = resp
                .content_type()
                .is_some_and(|ct| ct.contains("event-stream"))
                || cloud::decode_event_stream_frame(&resp.body_bytes)
                    .is_ok_and(|f| f.is_some());
            if event_stream {
                return cloud::reassemble_bedrock_stream(&resp.body_bytes)
                    .map_err(AttemptError::local);
            }
            let v: Value = serde_json::from_str(&resp.body).map_err(|e| {
                AttemptError::local(GatewayError::upstream(format!(
                    "upstream bad JSON: {e}"
                )))
            })?;
            return cloud::parse_bedrock_response(&v).map_err(AttemptError::local);
        }
        let trimmed = resp.body.trim_start();
        let looks_sse = trimmed.starts_with("data:")
            || trimmed.starts_with("event:")
            || trimmed.starts_with(':');
        // Ollama streams NDJSON (one JSON object per line) even on
        // the buffered path when a proxy ignores stream:false; a
        // multi-line body whose first line is a complete object
        // with a message field is that stream, not one JSON reply.
        let looks_ndjson = kind == providers::ProviderKind::Ollama
            && trimmed.lines().count() > 1
            && trimmed.lines().next().is_some_and(|first| {
                serde_json::from_str::<Value>(first.trim())
                    .is_ok_and(|v| v.get("message").is_some() || v.get("error").is_some())
            });
        if resp.is_sse() || looks_sse || looks_ndjson {
            return self.reassemble_sse_reply(kind, &resp.body);
        }
        let v: Value = serde_json::from_str(&resp.body).map_err(|e| {
            AttemptError::local(GatewayError::upstream(format!("upstream bad JSON: {e}")))
        })?;
        match kind {
            providers::ProviderKind::Anthropic => {
                Ok(NormalizedResponse::parse_anthropic(&v))
            }
            providers::ProviderKind::Ollama => {
                providers::parse_ollama_response(&v).map_err(AttemptError::local)
            }
            providers::ProviderKind::Gemini | providers::ProviderKind::Vertex => {
                providers::parse_gemini_response(&v).map_err(AttemptError::local)
            }
            providers::ProviderKind::OpenAiResponses => {
                providers::parse_responses_response(&v).map_err(AttemptError::local)
            }
            _ => Ok(NormalizedResponse::parse_openai(&v)),
        }
    }

    /// Reassemble a streaming provider's body into a normalized
    /// reply. The provider kind picks the dialect; unmistakable
    /// markers of the other OpenAI/Anthropic dialect (a compat
    /// provider registered under the wrong kind) override it.
    /// Anthropic thinking arrives as reasoning text here — the
    /// accumulator does not carry the signature, so no signed block
    /// is fabricated.
    fn reassemble_sse_reply(
        &self,
        kind: providers::ProviderKind,
        payload: &str,
    ) -> Result<NormalizedResponse, AttemptError> {
        match kind {
            providers::ProviderKind::Ollama => {
                return providers::reassemble_ollama_stream(payload)
                    .map_err(AttemptError::local);
            }
            providers::ProviderKind::Gemini | providers::ProviderKind::Vertex => {
                return providers::reassemble_gemini_stream(payload)
                    .map_err(AttemptError::local);
            }
            providers::ProviderKind::OpenAiResponses => {
                return providers::reassemble_responses_stream(payload)
                    .map_err(AttemptError::local);
            }
            _ => {}
        }
        let anthropic_markers = payload.contains("\"message_start\"")
            || payload.contains("\"content_block_start\"")
            || payload.contains("event: message_");
        let openai_markers = payload.contains("\"chat.completion.chunk\"")
            || payload.contains("\"choices\"");
        let use_anthropic = if anthropic_markers && !openai_markers {
            true
        } else if openai_markers && !anthropic_markers {
            false
        } else {
            kind == providers::ProviderKind::Anthropic
        };
        let reply = if use_anthropic {
            streaming::reassemble_anthropic_stream(payload)
        } else {
            streaming::reassemble_openai_stream(payload)
        }
        .map_err(|e| AttemptError::local(GatewayError::upstream(
            errors::sanitize_message(&e.to_string()))))?;
        Ok(NormalizedResponse {
            id: String::new(),
            model: String::new(),
            text: reply.text,
            refusal: reply.refusal,
            reasoning: reply.reasoning,
            thinking: Vec::new(),
            tool_calls: reply.tool_calls,
            stop: reply.stop.unwrap_or_default(),
            usage: reply.usage,
        })
    }

    /// Classify a transport failure: deadline exceeded is a
    /// `timeout` (504, retryable, fails over); anything else is a
    /// generic upstream error. The message is sanitized by
    /// `GatewayError::timeout` / kept short for upstream.
    fn transport_error(&self, message: String) -> AttemptError {
        // Core classifier, not phrase matching: the Windows
        // WSAETIMEDOUT (os error 10060) sentence contains neither
        // "timed out" nor "timeout".
        let timed_out = unified_core::net::is_timeout_error_text(&message)
            || message.to_ascii_lowercase().contains("deadline");
        let error = if timed_out {
            GatewayError::timeout(format!("upstream timeout: {message}"))
        } else {
            GatewayError::upstream(errors::sanitize_message(&message))
        };
        AttemptError::local(error)
    }

    /// Build the attempt error for an upstream HTTP status: the
    /// structured upstream body (either shape) is parsed and the
    /// upstream `Retry-After` honoured, and the model-entitlement
    /// 403 is detected (key is fine, model is restricted — must
    /// not rotate/cool credentials).
    fn status_error(
        &self,
        status: u16,
        payload: &str,
        retry_after_ms: Option<u64>,
        errortype_header: Option<&str>,
    ) -> AttemptError {
        let lower = payload.to_ascii_lowercase();
        let entitlement_denied = status == 403
            && (lower.contains("entitlement") || lower.contains("not entitled"));
        AttemptError {
            error: GatewayError::from_upstream_body_with_errortype(
                status,
                payload,
                retry_after_ms.map(|ms| ms.div_ceil(1000)),
                errortype_header,
            ),
            upstream_status: Some(status),
            retry_after_ms,
            entitlement_denied,
            latency_ms: 0.0,
        }
    }

    /// Built-in echo provider. With a forced tool choice
    /// (`required`/`any`/specific) it emits a real tool call — arguments
    /// taken from the last user message when that is a JSON object, else
    /// `{}` — so the full tool round-trip is provable offline. A tool
    /// result turn is answered with text. Otherwise it echoes.
    fn echo_provider(&self, p: &ProviderConfig, req: &ChatRequestFull) -> ChatOutcome {
        if let Some(last) = req.messages.last() {
            if last.role == "tool" {
                let text = format!("[echo via {}] tool result received: {}", p.id, last.text);
                return self.finish_outcome(req, &p.id, NormalizedResponse {
                    text, ..Default::default()
                });
            }
        }
        let forced = match &req.tool_choice {
            Some(ToolChoice::Specific(name)) => {
                req.tools.iter().find(|t| &t.name == name).or_else(|| req.tools.first())
            }
            Some(ToolChoice::Required) => req.tools.first(),
            Some(ToolChoice::AllowedTools { required: true, names }) => names
                .iter()
                .find_map(|n| req.tools.iter().find(|t| &t.name == n))
                .or_else(|| req.tools.first()),
            _ => None,
        };
        if let Some(tool) = forced {
            let last_user = req.messages.iter().rev().find(|m| m.role == "user");
            let arguments = last_user
                .and_then(|m| serde_json::from_str::<Value>(m.text.trim()).ok())
                .filter(|v| v.is_object())
                .unwrap_or_else(|| json!({}));
            let call = ToolCall {
                id: format!("call_{}", unified_core::now_ms()),
                name: tool.name.clone(),
                arguments,
            };
            return self.finish_outcome(req, &p.id, NormalizedResponse {
                tool_calls: vec![call], stop: StopReason::ToolUse,
                ..Default::default()
            });
        }
        let last = req.messages.last().map(|m| m.text.clone()).unwrap_or_default();
        let text = format!("[echo via {}] {last}", p.id);
        self.finish_outcome(req, &p.id, NormalizedResponse {
            text, ..Default::default()
        })
    }

    // -----------------------------------------------------------------------
    // Ingress
    // -----------------------------------------------------------------------

    /// Full ingress: validate → per-key rate limit → route → render in
    /// the caller's protocol, streaming (SSE) when `stream: true`.
    /// Errors before streaming starts are JSON with the proper status
    /// in both protocols (matching OpenAI/Anthropic behaviour).
    pub fn handle(&self, protocol: &str, body: &Value, api_key: Option<&str>) -> GatewayResponse {
        self.handle_with_headers(protocol, body, api_key, &[])
    }

    /// [`Gateway::handle`] with the client's request headers, so
    /// per-request exact-cache control reaches the cache:
    /// `x-unified-cache-control: bypass|refresh` and the standard
    /// `Cache-Control: no-store|no-cache` (see
    /// [`cache::CacheControl::from_headers`]). Other headers are
    /// ignored here (auth stays the caller's `api_key` argument).
    pub fn handle_with_headers(
        &self,
        protocol: &str,
        body: &Value,
        api_key: Option<&str>,
        headers: &[(String, String)],
    ) -> GatewayResponse {
        let control = cache::CacheControl::from_headers(headers);
        // No key-quota pre-flight here: chat_full_keyed runs it only
        // when the request actually executes upstream, so a cache
        // hit is neither quota-rejected nor quota-charged.
        let (validated, mut req, authorized) =
            match self.prepare_ingress(protocol, body, api_key, control, false) {
                Ok(pair) => pair,
                Err(e) => return GatewayResponse::error(protocol, &e),
            };
        Self::attach_session(&mut req, headers, body, api_key);
        match self.chat_full_keyed(&req, api_key) {
            Ok(outcome) => {
                let charge = !matches!(outcome.cache_source,
                    Some(cache::CacheSource::Hit | cache::CacheSource::Coalesced));
                let headers = self.settle_virtual_key(
                    authorized, &validated.model, Some(&outcome.provider),
                    outcome.usage, charge);
                let mut resp = self.render_success(protocol, &validated, &outcome);
                resp.headers.extend(headers);
                resp
            }
            Err(e) => {
                self.release_virtual_key(authorized);
                GatewayResponse::error(protocol, &e)
            }
        }
    }

    /// Streaming ingress: identical validation/admission/routing to
    /// [`Gateway::handle`], but a `stream: true` reply is pumped to
    /// the client chunk by chunk as the upstream produces it.
    ///
    /// `head_sink` is called once with `(200, "text/event-stream",
    /// headers)` when the first provider commits, then `frame_sink`
    /// receives each SSE frame; both must write *and flush*. A sink
    /// error means the client disconnected: the upstream request is
    /// cancelled promptly and partial usage is recorded. When
    /// nothing was written (pre-stream error, or a non-streaming
    /// request) the returned [`StreamingGatewayResponse`] carries
    /// the whole body for the caller to send as usual. Errors before
    /// streaming starts are JSON with the proper status in both
    /// protocols; a mid-stream upstream error ends the SSE stream
    /// with a terminal error event in the client's shape. With
    /// hedged execution enabled (wave 15, off by default) eligible
    /// streams race to the commit point and only the winner's
    /// head/frames reach the sinks; see the crate docs.
    pub fn handle_streaming(
        &self,
        protocol: &str,
        body: &Value,
        api_key: Option<&str>,
        head_sink: &mut HeadSink<'_>,
        frame_sink: &mut FrameSink<'_>,
    ) -> StreamingGatewayResponse {
        self.handle_streaming_with_headers(
            protocol, body, api_key, &[], head_sink, frame_sink)
    }

    /// [`Gateway::handle_streaming`] with the client's request
    /// headers (per-request cache control for the non-streaming
    /// branch; a true stream always bypasses the exact cache).
    #[allow(clippy::too_many_arguments)]
    pub fn handle_streaming_with_headers(
        &self,
        protocol: &str,
        body: &Value,
        api_key: Option<&str>,
        headers: &[(String, String)],
        head_sink: &mut HeadSink<'_>,
        frame_sink: &mut FrameSink<'_>,
    ) -> StreamingGatewayResponse {
        let buffered = |resp: GatewayResponse| StreamingGatewayResponse {
            status: resp.status,
            content_type: resp.content_type,
            headers: resp.headers,
            body: Some(resp.body),
            streamed: false,
            provider: None,
            usage: None,
            stream_terminal: None,
        };
        // Key-quota pre-flight at ingress only for a true stream
        // (it always executes upstream); the buffered branch defers
        // to chat_full_keyed so cache hits stay quota-free. The
        // stream flag is read from the body the same way validation
        // reads it; a malformed body fails validation either way.
        // Wave 20 runtime policy on the streaming path too.
        let runtime_path = if protocol == "anthropic" {
            "/v1/messages"
        } else {
            "/v1/chat/completions"
        };
        let (headers_owned, body_owned) =
            match self.prepare_runtime("POST", runtime_path, headers, body) {
                Ok(pair) => pair,
                Err(resp) => return buffered(resp),
            };
        let headers = &headers_owned;
        let body = &body_owned;
        let control = cache::CacheControl::from_headers(headers);
        let wants_stream = body.get("stream").and_then(Value::as_bool) == Some(true);
        let (validated, mut req, authorized) = match self.prepare_ingress(
            protocol, body, api_key, control, wants_stream)
        {
            Ok(pair) => pair,
            Err(e) => return buffered(GatewayResponse::error(protocol, &e)),
        };
        Self::attach_session(&mut req, headers, body, api_key);
        if !validated.stream {
            return buffered(match self.chat_full_keyed(&req, api_key) {
                Ok(outcome) => {
                    let charge = !matches!(outcome.cache_source,
                        Some(cache::CacheSource::Hit | cache::CacheSource::Coalesced));
                    let headers = self.settle_virtual_key(
                        authorized, &validated.model, Some(&outcome.provider),
                        outcome.usage, charge);
                    let mut resp =
                        self.render_success(protocol, &validated, &outcome);
                    resp.headers.extend(headers);
                    resp
                }
                Err(e) => {
                    self.release_virtual_key(authorized);
                    GatewayResponse::error(protocol, &e)
                }
            });
        }
        // Pre-call guardrails before routing/upstream, exactly as
        // on the buffered path (chat_full_keyed does it there).
        // Post-call checks are buffered-only: a true stream is not
        // scanned incrementally (honest cap, see module docs).
        let req = match self.apply_guardrails_pre(&req) {
            Ok(req) => req,
            Err(e) => {
                self.release_virtual_key(authorized);
                return buffered(GatewayResponse::error(protocol, &e));
            }
        };
        let model = validated.model.clone();
        let include_usage = validated.include_usage;
        // Hedged streaming (wave 15): when hedging is enabled and
        // the request is eligible (no tool definitions / forced
        // tool choice — exactly-once) and at least two candidates
        // serve the model, attempts race to the commit point and
        // only the winner's stream reaches the client. Disabled
        // (the default), ineligible, and single-candidate requests
        // keep the exact sequential semantics below.
        let mut pinned_cands: Option<Vec<ProviderConfig>> = None;
        if self.hedge_policy.enabled {
            match self.hedge_skip_reason(&req) {
                Some(reason) => {
                    hedge_monitor_event(
                        &self.bugs,
                        "hedge_skipped",
                        unified_core::bug_monitor::Outcome::Skipped,
                        &[
                            ("reason", reason.to_string()),
                            ("streaming", "true".to_string()),
                            ("model", Self::monitor_model(&validated.model)),
                        ],
                    );
                }
                None => {
                    let cands = self.candidates_for(&req.model, Some(&req));
                    if cands.len() >= 2 {
                        let result = self.route_streaming_hedged(
                            &req, api_key, cands, protocol, &model,
                            include_usage, head_sink, frame_sink,
                        );
                        return self.finish_streaming_result(
                            protocol, &model, authorized, result);
                    }
                    // Single candidate: nothing to hedge against;
                    // sequential with the pinned list (rotation
                    // cursor already advanced exactly once).
                    pinned_cands = Some(cands);
                }
            }
        }
        let result = self.route_candidates(
            &req, api_key, pinned_cands, &mut |gw, p, session, permit, budget| {
            gw.try_provider(
                p, &req, api_key, session, permit, budget,
                &mut |gw, p, req, secret, cred| {
                    gw.call_provider_streaming(
                        p, req, secret, cred, protocol, &model, include_usage,
                        &mut *head_sink, &mut *frame_sink, None,
                    )
                },
            )
        });
        self.finish_streaming_result(protocol, &model, authorized, result)
    }

    /// Shared tail of the streaming ingress (sequential and hedged
    /// paths): settle the virtual key with actual (possibly
    /// partial) usage on a served stream, release it on a
    /// pre-commit error (nothing was written to the sinks).
    fn finish_streaming_result(
        &self,
        protocol: &str,
        model: &str,
        authorized: Option<virtual_keys::Authorized>,
        result: Result<ChatOutcome, GatewayError>,
    ) -> StreamingGatewayResponse {
        match result {
            Ok(outcome) => {
                let _ = self.settle_virtual_key(
                    authorized, model, Some(&outcome.provider),
                    outcome.usage, true);
                let mut headers = Self::stream_head_headers(
                    &outcome.provider,
                    outcome.credential_id.as_deref(),
                    outcome.upstream_protocol.as_deref(),
                );
                if outcome.hedge_attempts > 0 {
                    headers.push((
                        "x-hedge-attempts".into(),
                        outcome.hedge_attempts.to_string(),
                    ));
                    if outcome.hedged {
                        headers.push(("x-hedged".into(), "true".into()));
                    }
                }
                StreamingGatewayResponse {
                    status: 200,
                    content_type: "text/event-stream".into(),
                    headers,
                    body: None,
                    streamed: true,
                    provider: Some(outcome.provider.clone()),
                    usage: Some(outcome.usage),
                    stream_terminal: outcome.stream_terminal,
                }
            }
            Err(e) => {
                self.release_virtual_key(authorized);
                let resp = GatewayResponse::error(protocol, &e);
                StreamingGatewayResponse {
                    status: resp.status,
                    content_type: resp.content_type,
                    headers: resp.headers,
                    body: Some(resp.body),
                    streamed: false,
                    provider: None,
                    usage: None,
                    stream_terminal: None,
                }
            }
        }
    }

    /// Validate -> full-fidelity parse -> admission, shared by
    /// both ingress paths. `quota_preflight` runs the key-quota
    /// check at ingress (true-streaming path only; buffered paths
    /// defer it to execution time so cache hits stay quota-free —
    /// see [`Gateway::key_quota_preflight`]).

    /// Virtual-key authorization at ingress (wave 9). `Ok(None)` =
    /// legacy path (no store configured, or a non-`sk-` credential
    /// while keys are not required). A presented `sk-…` key is
    /// always checked when a store exists — revocation, disabled,
    /// expiry, model allowlist, RPM/TPM and $ budget (key + team)
    /// reserve here and settle/release after serving.
    fn authorize_virtual_key(
        &self,
        api_key: Option<&str>,
        model: &str,
        est_prompt_tokens: u64,
        est_completion_tokens: u64,
    ) -> Result<Option<virtual_keys::Authorized>, GatewayError> {
        let presented = api_key.map(str::trim).filter(|k| !k.is_empty());
        let is_virtual = presented
            .is_some_and(|k| k.starts_with(virtual_keys::KEY_PREFIX));
        if !is_virtual {
            if self.virtual_keys_required {
                self.limiter.record_rejection_at(
                    api_key, None, ratelimit::now_ms_monotonic());
                let mut e = GatewayError::authentication(
                    "a valid virtual key is required (Authorization: Bearer sk-… or x-api-key)");
                e.code = Some("virtual_key_required".into());
                return Err(e);
            }
            return Ok(None);
        }
        let Some(store) = &self.virtual_keys else {
            // A sk- key with no store: legacy path unless required
            // (required always creates a store in `new`/builder).
            if self.virtual_keys_required {
                let mut e = GatewayError::authentication("invalid virtual key");
                e.code = Some("invalid_api_key".into());
                return Err(e);
            }
            return Ok(None);
        };
        let est_tokens = est_prompt_tokens.saturating_add(est_completion_tokens);
        let est_cost = self.priced_cost_micros(None, model, est_prompt_tokens,
                                             est_completion_tokens);
        let vk_now = virtual_keys::now_secs();
        let expired = store.expire_reservations(vk_now);
        if expired > 0 {
            self.bugs.record("gateway", "virtual_key_reservations_expired",
                &format!("count={expired}"));
        }
        match store.authorize(presented.unwrap(), model, est_cost, est_tokens,
                              vk_now) {
            Ok(authorized) => Ok(Some(authorized)),
            Err(denial) => {
                self.limiter.record_rejection_at(
                    api_key, None, ratelimit::now_ms_monotonic());
                self.bugs.record("gateway", "virtual_key_denied",
                    &format!("code={} status={} model={}",
                             denial.code, denial.status, Self::monitor_model(model)));
                Err(denial_error(&denial))
            }
        }
    }

    /// Ledger-priced cost in micros, `None` when the model has no
    /// price entry (never a silent 0).
    fn priced_cost_micros(
        &self,
        provider: Option<&str>,
        model: &str,
        prompt_tokens: u64,
        completion_tokens: u64,
    ) -> Option<u64> {
        let tokens = ledger::TokenCounts {
            in_uncached: prompt_tokens,
            cache_read: 0,
            cache_write: 0,
            in_total: prompt_tokens,
            out: completion_tokens,
        };
        self.prices.estimate(provider, model, &tokens)
            .map(|(micros, _)| micros.max(0) as u64)
    }

    /// Settle a reservation with actuals; returns budget headers.
    /// `charge=false` (exact-cache hit/coalesced) records the
    /// request at zero tokens/cost — RPM still counts, budget and
    /// TPM do not.
    fn settle_virtual_key(
        &self,
        authorized: Option<virtual_keys::Authorized>,
        model: &str,
        provider: Option<&str>,
        usage: Usage,
        charge: bool,
    ) -> Vec<(String, String)> {
        let (Some(store), Some(authorized)) = (&self.virtual_keys, authorized)
        else {
            return Vec::new();
        };
        let (cost, tokens) = if charge {
            (
                // Cache-aware: cache-read tokens price at the cache
                // rate, not the full input rate (and Anthropic cache
                // tokens are charged at all — wave 11).
                self.prices
                    .estimate(
                        provider,
                        model,
                        &ledger::normalize_tokens(&usage, ""),
                    )
                    .map(|(micros, _)| micros.max(0) as u64),
                usage.total_tokens() as u64,
            )
        } else {
            (Some(0), 0)
        };
        let mut headers = vec![
            ("x-unified-key-id".to_string(), authorized.key_id.clone()),
        ];
        match store.settle(&authorized.reservation_id, cost, tokens,
                           virtual_keys::now_secs()) {
            Ok(outcome) => {
                if let Some(remaining) = outcome.budget_remaining_micros {
                    headers.push(("x-unified-budget-remaining".into(),
                                  format!("{:.6}", remaining as f64 / 1e6)));
                }
                if !outcome.warnings.is_empty() {
                    headers.push(("x-unified-budget-warning".into(), "80%".into()));
                }
            }
            Err(error) => {
                // Already served: never fail the reply over
                // accounting, but record it loudly.
                self.bugs.record("gateway", "virtual_key_settle_failed", &error);
            }
        }
        headers
    }

    fn release_virtual_key(&self, authorized: Option<virtual_keys::Authorized>) {
        if let (Some(store), Some(authorized)) = (&self.virtual_keys, authorized) {
            store.release(&authorized.reservation_id);
        }
    }

    fn prepare_ingress(
        &self,
        protocol: &str,
        body: &Value,
        api_key: Option<&str>,
        cache_control: cache::CacheControl,
        quota_preflight: bool,
    ) -> Result<(validate::Validated, ChatRequestFull,
                 Option<virtual_keys::Authorized>), GatewayError> {
        if self.is_draining() {
            self.metrics.lock().unwrap().inc("drain_rejections_total");
            return Err(GatewayError::overloaded(
                "gateway is draining for maintenance; retry shortly", 5)
                .with_code("draining"));
        }
        let anthropic = protocol == "anthropic";
        let validated = if anthropic {
            validate::validate_anthropic(body, &self.limits)
        } else {
            validate::validate_openai(body, &self.limits)
        };
        let validated = match validated {
            Ok(v) => v,
            Err(e) => return Err(e),
        };
        // Full-fidelity parse, carried into the provider render:
        // images/documents, thinking, stop, parallel tool calls,
        // cache control, top_p/seed/response_format all survive
        // (the old piecemeal parse dropped them). Unknown
        // tool_choice names are rejected here too.
        let mut req = match NormalizedRequest::parse(protocol, body) {
            Ok(n) => ChatRequestFull::from_normalized(n),
            Err(e) => return Err(e),
        };
        req.cache_control = cache_control;
        // Virtual-key authorization before admission/routing: auth,
        // model allowlist, RPM/TPM and $ budget reserve here. The
        // estimate is prompt tokens + declared max_tokens (default
        // 256 completion tokens when undeclared); settle replaces
        // it with actuals. Any later pre-serve failure releases.
        let est_prompt = {
            let pairs: Vec<(String, String)> = req.messages.iter()
                .map(|m| (m.role.clone(), m.text.clone())).collect();
            streaming::estimate_chat_tokens(&pairs, req.system.as_deref()) as u64
        };
        let authorized = self.authorize_virtual_key(
            api_key, &validated.model, est_prompt,
            validated.max_tokens.unwrap_or(256))?;
        // Admission charges the key bucket (cache hits included:
        // admission runs before the cache) and records its own
        // rejection. Provider quota/bucket stay per-candidate
        // failover-skip gates in the routing loop: admitting against
        // one provider here would reject the request instead of
        // failing over, and re-admitting per candidate would charge
        // the key bucket once per candidate.
        // On the true-streaming path the quota check still runs
        // first, so a quota rejection does not burn a rate token.
        if quota_preflight {
            if let Err(e) = self.key_quota_preflight(api_key) {
                self.release_virtual_key(authorized);
                return Err(e);
            }
        }
        if let Err(e) = self.limiter.admit_without_quota(api_key, 1) {
            self.release_virtual_key(authorized);
            return Err(e);
        }
        Ok((validated, req, authorized))
    }

    fn render_success(
        &self,
        protocol: &str,
        validated: &validate::Validated,
        outcome: &ChatOutcome,
    ) -> GatewayResponse {
        let now_ms = unified_core::now_ms();
        let created = (now_ms / 1000) as u64;
        let model = &validated.model;
        // One normalized reply renders to either client shape,
        // preserving refusal, reasoning, signed thinking, stop
        // reason (+ matched sequence) and cache-aware usage.
        let normalized = NormalizedResponse {
            id: if protocol == "anthropic" {
                format!("msg_{now_ms}")
            } else {
                format!("chatcmpl-{now_ms}")
            },
            model: model.clone(),
            text: outcome.text.clone(),
            refusal: outcome.refusal.clone(),
            reasoning: outcome.reasoning.clone(),
            thinking: outcome.thinking.clone(),
            tool_calls: outcome.tool_calls.clone(),
            stop: outcome.stop.clone(),
            usage: Some(outcome.usage),
        };
        let mut resp = if validated.stream {
            GatewayResponse {
                status: 200,
                content_type: "text/event-stream".into(),
                headers: Vec::new(),
                body: if protocol == "anthropic" {
                    anthropic_outcome_stream(&normalized)
                } else {
                    openai_outcome_stream(
                        &normalized, created, validated.include_usage)
                },
                body_bytes: None,
            }
        } else {
            let mut value = if protocol == "anthropic" {
                normalized.to_anthropic_json()
            } else {
                normalized.to_openai_json(created)
            };
            value["x_provider"] = json!(outcome.provider);
            GatewayResponse::json(200, &value)
        };
        resp.headers.push(("x-provider".into(), outcome.provider.clone()));
        if let Some(proto) = &outcome.upstream_protocol {
            resp.headers.push(("x-upstream-protocol".into(), proto.clone()));
        }
        if let Some(cred) = &outcome.credential_id {
            resp.headers.push(("x-credential".into(), cred.clone()));
        }
        if !outcome.quota_warnings.is_empty() {
            resp.headers.push((
                "x-quota-warning".into(),
                outcome.quota_warnings.join(","),
            ));
        }
        // Exact-cache headers (HIT/MISS/COALESCED/BYPASS, key
        // fingerprint, Age on hits); empty when the cache is off.
        resp.headers.extend(outcome.cache_headers.iter().cloned());
        if outcome.hedge_attempts > 0 {
            resp.headers.push((
                "x-hedge-attempts".into(),
                outcome.hedge_attempts.to_string(),
            ));
            if outcome.hedged {
                resp.headers.push(("x-hedged".into(), "true".into()));
            }
        }
        if validated.stream {
            resp.headers.push(("Cache-Control".into(), "no-cache".into()));
        }
        resp
    }

    /// OpenAI Chat Completions ingress (non-streaming wrapper; use
    /// [`Gateway::handle`] for SSE streaming and headers).
    pub fn openai_chat(&self, body: &Value) -> (u16, Value) {
        self.openai_chat_keyed(body, None)
    }
    pub fn openai_chat_keyed(&self, body: &Value, api_key: Option<&str>) -> (u16, Value) {
        let mut body = body.clone();
        if let Some(obj) = body.as_object_mut() {
            obj.remove("stream");
        }
        let resp = self.handle("openai", &body, api_key);
        (resp.status, serde_json::from_str(&resp.body).unwrap_or_else(|_| json!({})))
    }

    /// Anthropic Messages ingress (non-streaming wrapper).
    pub fn anthropic_messages(&self, body: &Value) -> (u16, Value) {
        self.anthropic_messages_keyed(body, None)
    }
    pub fn anthropic_messages_keyed(&self, body: &Value, api_key: Option<&str>) -> (u16, Value) {
        let mut body = body.clone();
        if let Some(obj) = body.as_object_mut() {
            obj.remove("stream");
        }
        let resp = self.handle("anthropic", &body, api_key);
        (resp.status, serde_json::from_str(&resp.body).unwrap_or_else(|_| json!({})))
    }

    // -----------------------------------------------------------------------
    // Embeddings ingress (wave 9)
    // -----------------------------------------------------------------------

    /// `POST /v1/embeddings`: virtual-key authorization + per-key
    /// rate admission (same as chat), then capability-checked
    /// dispatch to a real upstream (OpenAI or Ollama-native
    /// translation, failover across registered providers). Usage is
    /// recorded exactly once on success; the reservation settles
    /// with actual tokens / ledger-priced cost, or releases on any
    /// failure. Chat-only and unknown models fail closed before any
    /// upstream call (see [`embeddings::dispatch`]).
    pub fn embeddings(&self, body: &Value, api_key: Option<&str>) -> GatewayResponse {
        if self.is_draining() {
            self.metrics.lock().unwrap().inc("drain_rejections_total");
            return GatewayResponse::error("openai", &GatewayError::overloaded(
                "gateway is draining for maintenance; retry shortly", 5)
                .with_code("draining"));
        }
        let parsed = match embeddings::EmbeddingRequest::parse(body) {
            Ok(parsed) => parsed,
            Err(e) => return GatewayResponse::error("openai", &e),
        };
        let authorized = match self.authorize_virtual_key(
            api_key, &parsed.model,
            parsed.estimated_prompt_tokens() as u64, 0,
        ) {
            Ok(authorized) => authorized,
            Err(e) => return GatewayResponse::error("openai", &e),
        };
        if let Err(e) = self.limiter.admit_without_quota(api_key, 1) {
            self.release_virtual_key(authorized);
            return GatewayResponse::error("openai", &e);
        }
        // In-flight quota reservation (same race fix as chat).
        let reservation = match self.limiter.try_reserve_quota(
            api_key, None, parsed.estimated_prompt_tokens() as u64,
            ratelimit::now_ms_monotonic(),
        ) {
            Ok(reservation) => reservation,
            Err(_) => {
                self.release_virtual_key(authorized);
                self.limiter.record_rejection_at(
                    api_key, None, ratelimit::now_ms_monotonic());
                return GatewayResponse::error(
                    "openai", &GatewayError::quota_exceeded("api key", None));
            }
        };
        let registry = self.capability_registry();
        let mut transport = |call: &embeddings::UpstreamCall| {
            self.call_embedding_upstream(call)
        };
        let dispatch_result = embeddings::dispatch(&registry, body, &mut transport);
        self.limiter.release_quota_reservation(&reservation);
        match dispatch_result {
            Ok(outcome) => {
                self.limiter.record_served(
                    api_key, &outcome.provider_id,
                    &outcome.usage.to_streaming_usage());
                self.bugs.record("gateway", "embedding_served",
                    &outcome.accounting_json().to_string());
                let headers = self.settle_virtual_key(
                    authorized, &outcome.model, Some(&outcome.provider_id),
                    outcome.usage.to_streaming_usage(), true);
                let mut resp = GatewayResponse::json(
                    200, &outcome.render_client(parsed.encoding_format));
                resp.headers.push(("x-provider".into(), outcome.provider_id.clone()));
                if outcome.usage.estimated {
                    // Estimated counts are labelled, never passed
                    // off as provider-reported usage.
                    resp.headers.push((
                        "x-unified-usage-estimated".into(),
                        "true".into(),
                    ));
                }
                resp.headers.extend(headers);
                resp
            }
            Err(e) => {
                self.release_virtual_key(authorized);
                // Monitor + accounting parity with chat failures:
                // codes/model only, never input text (wave 12).
                self.limiter.record_error_at(
                    api_key, None, ratelimit::now_ms_monotonic());
                self.bugs.record(
                    "gateway",
                    "embedding_failed",
                    &format!(
                        "code={} status={} model={}",
                        e.effective_code(),
                        e.openai_status(),
                        Self::monitor_model(&parsed.model)
                    ),
                );
                GatewayResponse::error("openai", &e)
            }
        }
    }

    /// One embeddings upstream POST: provider lookup (chat providers
    /// plus dedicated embedding providers), credential from the
    /// pool's first resolvable ref or the provider's `api_key_env`
    /// (rotation/breaker for embeddings is the honest cap — the
    /// dispatch failover across providers still applies), real
    /// HTTP(S) transport with the gateway timeout and outbound CA.
    fn call_embedding_upstream(
        &self,
        call: &embeddings::UpstreamCall,
    ) -> Result<embeddings::UpstreamReply, GatewayError> {
        let provider = self.effective_providers().into_iter()
            .find(|p| p.id == call.provider_id && p.enabled)
            .or_else(|| self.embedding_providers.lock().unwrap().iter()
                .find(|p| p.id == call.provider_id && p.enabled)
                .cloned())
            .ok_or_else(|| GatewayError::upstream(format!(
                "embedding provider {} is not configured", call.provider_id)))?;
        if provider.base_url.trim().is_empty() {
            return Err(GatewayError::upstream(format!(
                "embedding provider {} has no base_url", provider.id)));
        }
        let secret = self.credential_refs.lock().unwrap()
            .get(&provider.id)
            .and_then(|refs| refs.iter().map(|r| r.resolve())
                .find(|v| !v.is_empty()))
            .or_else(|| provider.api_key_env.as_ref()
                .and_then(|env| std::env::var(env).ok())
                .filter(|v| !v.is_empty()))
            .unwrap_or_default();
        // Effective wire kind (wave 16): an explicitly registered
        // Ollama/Gemini embedding shape wins; otherwise the
        // provider kind decides (Azure deployment path + api-key,
        // Anthropic x-api-key, OpenAI Bearer). Endpoint construction
        // is base-URL tolerant like chat, so a base ending in /v1,
        // /api or /v1beta no longer doubles the version segment.
        let effective = match call.kind {
            embeddings::UpstreamKind::OllamaNative => providers::ProviderKind::Ollama,
            embeddings::UpstreamKind::Gemini => providers::ProviderKind::Gemini,
            embeddings::UpstreamKind::OpenAi => {
                providers::ProviderKind::parse(&provider.kind)
            }
        };
        if matches!(
            effective,
            providers::ProviderKind::Bedrock | providers::ProviderKind::Vertex
        ) {
            // Native cloud kinds are chat-only in this wave; their
            // embedding shapes (Titan / Vertex text-embedding) are
            // not silently approximated with an OpenAI shape.
            return Err(GatewayError::upstream(format!(
                "embeddings are not supported for native {} providers;                  register an OpenAI-compatible embedding provider",
                effective.as_str()
            )));
        }
        let headers = self.upstream_headers(&provider, effective, &secret, None);
        let azure_version = std::env::var("UNIFIED_AZURE_API_VERSION").ok();
        let url = providers::embeddings_endpoint(
            effective, &provider.base_url, &call.model, azure_version.as_deref(),
        )?;
        let url = self.apply_path_prefix(&provider.id, url);
        let proxy = self.resolve_proxy(&provider.id, &url);
        self.check_egress(&url, proxy.as_ref()).map_err(|e| e.error)?;
        let ca = self.outbound_ca_pem().map_err(|e| e.error)?;
        let transport = tls::http_or_https_request_with_headers_proxied(
            "POST", &url, &headers,
            Some(&call.body.to_string()), self.upstream_timeout, ca.as_deref(),
            proxy.as_ref(),
        );
        self.note_proxy_attempt(
            proxy.as_ref(), transport.as_ref().err().map(String::as_str));
        let resp = transport.map_err(|e| self.transport_error(e).error)?;
        Ok(embeddings::UpstreamReply {
            status: resp.status,
            retry_after_secs: resp.retry_after_secs(),
            body: serde_json::from_str::<Value>(&resp.body)
                .unwrap_or_else(|_| json!({})),
        })
    }

    // -----------------------------------------------------------------------
    // Admin virtual-key endpoints + HTTP dispatch (wave 9)
    // -----------------------------------------------------------------------

    /// Admin gate (wave 19): a configured admin token
    /// (`x-unified-token`, `x-admin-token`, or Bearer) **or** an
    /// OIDC session cookie. Cookie-authenticated mutations require
    /// the double-submit CSRF header (`x-csrf-token`); viewer-role
    /// sessions are read-only. Neither configured = fail closed
    /// 503; wrong/absent credential = 401. Never unauthenticated.
    fn check_admin(
        &self,
        method: &str,
        headers: &[(String, String)],
    ) -> Result<AdminIdentity, GatewayResponse> {
        let mutating = !matches!(method, "GET" | "HEAD" | "OPTIONS");
        if let Some(expected) = &self.admin_token {
            let presented = headers
                .iter()
                .find(|(name, _)| {
                    name.eq_ignore_ascii_case("x-unified-token")
                        || name.eq_ignore_ascii_case("x-admin-token")
                })
                .map(|(_, v)| v.trim().to_string())
                .or_else(|| api_key_from_headers(headers));
            if let Some(token) = presented {
                if token_eq(&token, expected) {
                    return Ok(AdminIdentity {
                        actor: "admin-token".into(),
                        role: wave19::AdminRole::Admin,
                        via: "token",
                    });
                }
            }
        }
        if let Some(token) = wave19::cookie_value(headers, wave19::SESSION_COOKIE) {
            let session = { self.sessions.lock().unwrap().lookup(&token, now_ms()) };
            if let Some(session) = session {
                if mutating {
                    if session.role == wave19::AdminRole::Viewer {
                        let mut e = GatewayError::new(
                            ErrorKind::Permission,
                            "viewer role is read-only",
                        );
                        e.code = Some("viewer_read_only".into());
                        return Err(GatewayResponse::error("openai", &e));
                    }
                    let csrf = headers
                        .iter()
                        .find(|(n, _)| n.eq_ignore_ascii_case("x-csrf-token"))
                        .map(|(_, v)| v.trim().to_string())
                        .unwrap_or_default();
                    if !wave19::constant_time_eq(
                        csrf.as_bytes(),
                        session.csrf_token.as_bytes(),
                    ) {
                        let mut e = GatewayError::new(
                            ErrorKind::Permission,
                            "cookie-authenticated mutations require the \
                             x-csrf-token header (double-submit)",
                        );
                        e.code = Some("csrf_required".into());
                        return Err(GatewayResponse::error("openai", &e));
                    }
                }
                return Ok(AdminIdentity {
                    actor: session.identity,
                    role: session.role,
                    via: "oidc-session",
                });
            }
        }
        if self.admin_token.is_none() && self.oidc.lock().unwrap().is_none() {
            let mut e = GatewayError::new(
                ErrorKind::Overloaded,
                "admin endpoints are disabled: no admin token or OIDC SSO \
                 configured (set UNIFIED_GATEWAY_ADMIN_TOKEN or \
                 UNIFIED_GATEWAY_OIDC_ISSUER + UNIFIED_GATEWAY_OIDC_CLIENT_ID)",
            );
            e.code = Some("admin_token_not_configured".into());
            return Err(GatewayResponse::error("openai", &e));
        }
        let mut e = GatewayError::authentication(
            "a valid admin token or OIDC session is required \
             (x-unified-token header, or sign in at /auth/oidc/login)",
        );
        e.code = Some("admin_auth_required".into());
        Err(GatewayResponse::error("openai", &e))
    }

    /// Fetch (and cache) OIDC discovery endpoints + JWKS. Explicit
    /// endpoint overrides in the config skip discovery. Endpoint
    /// URLs must be https, except loopback http (local IdPs/tests).
    fn oidc_endpoints(
        &self,
        config: &wave19::OidcConfig,
        force_refresh: bool,
    ) -> Result<OidcEndpoints, String> {
        if let Some(cached) = self.oidc_endpoints.lock().unwrap().clone() {
            if !force_refresh && now_ms().saturating_sub(cached.fetched_at_ms) < 3_600_000 {
                return Ok(cached);
            }
        }
        let ca = self.outbound_ca_pem().map_err(|e| e.error.message)?;
        let fetch_json = |url: &str| -> Result<Value, String> {
            Self::require_secure_endpoint(url)?;
            self.pin_url_for_egress(url)?;
            let resp = tls::http_or_https_request_with_headers(
                "GET",
                url,
                &[("Accept".into(), "application/json".into())],
                None,
                Duration::from_secs(15),
                ca.as_deref(),
            )
            .map_err(|e| format!("OIDC fetch failed: {e}"))?;
            if resp.status >= 400 {
                return Err(format!("OIDC endpoint answered HTTP {}", resp.status));
            }
            serde_json::from_str(&resp.body)
                .map_err(|_| "OIDC endpoint reply is not JSON".to_string())
        };
        let (authorization_endpoint, token_endpoint, jwks_uri) =
            match (
                &config.authorization_endpoint,
                &config.token_endpoint,
                &config.jwks_uri,
            ) {
                (Some(a), Some(t), Some(j)) => (a.clone(), t.clone(), j.clone()),
                _ => {
                    let discovery_url = format!(
                        "{}/.well-known/openid-configuration",
                        config.issuer.trim_end_matches('/')
                    );
                    let doc = fetch_json(&discovery_url)?;
                    let issuer = doc["issuer"].as_str().unwrap_or("");
                    if issuer.trim_end_matches('/') != config.issuer.trim_end_matches('/') {
                        return Err("OIDC discovery issuer mismatch".into());
                    }
                    let pick = |name: &str, override_value: &Option<String>| {
                        override_value
                            .clone()
                            .or_else(|| doc[name].as_str().map(str::to_string))
                            .ok_or_else(|| format!("OIDC discovery has no {name}"))
                    };
                    (
                        pick("authorization_endpoint", &config.authorization_endpoint)?,
                        pick("token_endpoint", &config.token_endpoint)?,
                        pick("jwks_uri", &config.jwks_uri)?,
                    )
                }
            };
        for url in [&authorization_endpoint, &token_endpoint, &jwks_uri] {
            Self::require_secure_endpoint(url)?;
        }
        let jwks = fetch_json(&jwks_uri).ok();
        let endpoints = OidcEndpoints {
            authorization_endpoint,
            token_endpoint,
            jwks_uri,
            jwks,
            fetched_at_ms: now_ms(),
        };
        *self.oidc_endpoints.lock().unwrap() = Some(endpoints.clone());
        Ok(endpoints)
    }

    fn require_secure_endpoint(url: &str) -> Result<(), String> {
        if url.starts_with("https://") {
            return Ok(());
        }
        if let Some(rest) = url.strip_prefix("http://") {
            let host = rest
                .split(['/', ':', '?'])
                .next()
                .unwrap_or("")
                .trim_matches(['[', ']']);
            if host == "localhost"
                || host
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
            {
                return Ok(());
            }
        }
        Err("OIDC endpoints must be https (loopback http allowed for local IdPs)".into())
    }

    /// `GET /auth/oidc/login`: mint state/nonce/PKCE, remember the
    /// pending login (single-use, 10 min), 302 to the IdP.
    fn oidc_login(&self) -> GatewayResponse {
        let Some(config) = self.oidc_config() else {
            return Self::admin_error("OIDC SSO is not configured".into());
        };
        let endpoints = match self.oidc_endpoints(&config, false) {
            Ok(endpoints) => endpoints,
            Err(e) => {
                self.audit("anonymous", "oidc_login_failed", &e);
                return GatewayResponse::error(
                    "openai",
                    &GatewayError::upstream(e),
                );
            }
        };
        let state = wave19::random_token(24);
        let nonce = wave19::random_token(24);
        let verifier = wave19::random_token(32);
        self.pending_logins.lock().unwrap().insert(
            &state,
            wave19::PendingLogin {
                code_verifier: verifier.clone(),
                nonce: nonce.clone(),
                expires_at_ms: now_ms() + 600_000,
            },
            now_ms(),
        );
        let query = cloud::form_encode(&[
            ("response_type", "code"),
            ("client_id", &config.client_id),
            ("redirect_uri", &config.redirect_uri),
            ("scope", &config.scopes),
            ("state", &state),
            ("nonce", &nonce),
            ("code_challenge", &cloud::pkce_challenge(&verifier)),
            ("code_challenge_method", "S256"),
        ]);
        let separator = if endpoints.authorization_endpoint.contains('?') {
            "&"
        } else {
            "?"
        };
        let mut resp = GatewayResponse::json(
            302,
            &json!({"redirect": "oidc authorization endpoint"}),
        );
        resp.headers.push((
            "Location".into(),
            format!("{}{separator}{query}", endpoints.authorization_endpoint),
        ));
        resp
    }

    /// `GET /auth/oidc/callback?code&state`: redeem the code,
    /// verify the ID token (signature, issuer, audience, expiry,
    /// nonce, allow-list), create a server-side session and set
    /// the session + CSRF cookies. Codes/tokens are never logged.
    fn oidc_callback(&self, query: &str) -> GatewayResponse {
        let param = |name: &str| -> Option<String> {
            query
                .split('&')
                .filter_map(|pair| pair.split_once('='))
                .find(|(k, _)| *k == name)
                .map(|(_, v)| percent_decode(&v.replace('+', " ")))
        };
        let fail = |gateway: &Self, status: u16, message: &str| -> GatewayResponse {
            gateway.audit("anonymous", "oidc_login_failed", message);
            let mut e = GatewayError::authentication(message.to_string());
            e.code = Some("oidc_login_failed".into());
            let mut resp = GatewayResponse::error("openai", &e);
            resp.status = status;
            resp
        };
        let Some(config) = self.oidc_config() else {
            return fail(self, 503, "OIDC SSO is not configured");
        };
        if let Some(error) = param("error") {
            return fail(
                self,
                401,
                &format!("identity provider returned error: {}", wave19::bounded_label(&error, 64)),
            );
        }
        let (Some(code), Some(state)) = (param("code"), param("state")) else {
            return fail(self, 400, "callback needs code and state");
        };
        let Some(pending) = self
            .pending_logins
            .lock()
            .unwrap()
            .take(&state, now_ms())
        else {
            return fail(self, 400, "unknown or expired login state");
        };
        let endpoints = match self.oidc_endpoints(&config, false) {
            Ok(endpoints) => endpoints,
            Err(e) => return fail(self, 502, &e),
        };
        // Token exchange (authorization_code + PKCE).
        let secret = config.client_secret();
        let mut form_pairs: Vec<(&str, &str)> = vec![
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", &config.redirect_uri),
            ("code_verifier", &pending.code_verifier),
        ];
        let mut headers = vec![(
            "Content-Type".to_string(),
            "application/x-www-form-urlencoded".to_string(),
        )];
        match &secret {
            Some(secret) => {
                let basic = crate::wave18::base64_encode(
                    format!("{}:{}", config.client_id, secret).as_bytes(),
                );
                headers.push(("Authorization".into(), format!("Basic {basic}")));
            }
            None => form_pairs.push(("client_id", &config.client_id)),
        }
        let ca = match self.outbound_ca_pem() {
            Ok(ca) => ca,
            Err(e) => return fail(self, 502, &e.error.message),
        };
        if let Err(e) = self.pin_url_for_egress(&endpoints.token_endpoint) {
            return fail(self, 502, &e);
        }
        let token_resp = tls::http_or_https_request_with_headers(
            "POST",
            &endpoints.token_endpoint,
            &headers,
            Some(&cloud::form_encode(&form_pairs)),
            Duration::from_secs(15),
            ca.as_deref(),
        );
        let token_resp = match token_resp {
            Ok(resp) if resp.status < 400 => resp,
            Ok(resp) => {
                return fail(
                    self,
                    401,
                    &format!("token exchange refused with HTTP {}", resp.status),
                )
            }
            Err(e) => return fail(self, 502, &format!("token exchange failed: {e}")),
        };
        let token_json: Value = match serde_json::from_str(&token_resp.body) {
            Ok(v) => v,
            Err(_) => return fail(self, 502, "token reply is not JSON"),
        };
        let Some(id_token) = token_json["id_token"].as_str() else {
            return fail(self, 401, "token reply has no id_token");
        };
        // Verify; on unknown kid, refresh JWKS once (key rotation).
        let mut claims = wave19::jwt_verify(
            id_token,
            endpoints.jwks.as_ref(),
            secret.as_deref(),
        );
        if claims.is_err() {
            if let Ok(refreshed) = self.oidc_endpoints(&config, true) {
                claims = wave19::jwt_verify(
                    id_token,
                    refreshed.jwks.as_ref(),
                    secret.as_deref(),
                );
            }
        }
        let claims = match claims {
            Ok(claims) => claims,
            Err(e) => return fail(self, 401, &e),
        };
        if let Err(e) = wave19::validate_id_token_claims(
            &claims,
            &config.issuer,
            &config.client_id,
            Some(&pending.nonce),
            now_ms() / 1000,
        ) {
            return fail(self, 401, &e);
        }
        let (identity, role) = match config.admit(&claims) {
            Ok(admitted) => admitted,
            Err(e) => return fail(self, 403, &e),
        };
        let (token, csrf) = self.sessions.lock().unwrap().create(
            identity.clone(),
            role,
            config.session_ttl_ms,
            now_ms(),
        );
        self.audit(&identity, "oidc_login", role.as_str());
        self.record_event("oidc_login", json!({
            "identity": identity, "role": role.as_str(),
        }));
        let mut resp = GatewayResponse::json(302, &json!({
            "authenticated": true,
            "identity": identity,
            "role": role.as_str(),
            "csrf_token": csrf,
        }));
        resp.headers.push(("Location".into(), "/admin".into()));
        resp.headers.push((
            "Set-Cookie".into(),
            wave19::session_cookie_header(&token, config.session_ttl_ms, config.cookie_secure),
        ));
        resp.headers.push((
            "Set-Cookie".into(),
            wave19::csrf_cookie_header(&csrf, config.session_ttl_ms, config.cookie_secure),
        ));
        resp
    }

    /// `POST /auth/logout`: revoke the session (CSRF required for
    /// cookie sessions, same rule as admin mutations).
    fn oidc_logout(&self, headers: &[(String, String)]) -> GatewayResponse {
        let secure = self
            .oidc_config()
            .map(|c| c.cookie_secure)
            .unwrap_or(false);
        if let Some(token) = wave19::cookie_value(headers, wave19::SESSION_COOKIE) {
            let session = { self.sessions.lock().unwrap().lookup(&token, now_ms()) };
            if let Some(session) = session {
                let csrf = headers
                    .iter()
                    .find(|(n, _)| n.eq_ignore_ascii_case("x-csrf-token"))
                    .map(|(_, v)| v.trim().to_string())
                    .unwrap_or_default();
                if !wave19::constant_time_eq(
                    csrf.as_bytes(),
                    session.csrf_token.as_bytes(),
                ) {
                    let mut e = GatewayError::new(
                        ErrorKind::Permission,
                        "logout requires the x-csrf-token header",
                    );
                    e.code = Some("csrf_required".into());
                    return GatewayResponse::error("openai", &e);
                }
                self.sessions.lock().unwrap().revoke(&token);
                self.audit(&session.identity, "oidc_logout", "");
            }
        }
        let mut resp = GatewayResponse::json(200, &json!({"logged_out": true}));
        resp.headers.push((
            "Set-Cookie".into(),
            wave19::clear_cookie_header(wave19::SESSION_COOKIE, secure),
        ));
        resp.headers.push((
            "Set-Cookie".into(),
            wave19::clear_cookie_header(wave19::CSRF_COOKIE, secure),
        ));
        resp
    }

    fn admin_store(&self) -> Result<Arc<virtual_keys::VirtualKeyStore>, GatewayResponse> {
        self.virtual_keys.clone().ok_or_else(|| {
            let mut e = GatewayError::new(ErrorKind::Overloaded,
                "virtual keys are not configured (set \
                 UNIFIED_GATEWAY_VIRTUAL_KEYS_FILE or with_virtual_keys)");
            e.code = Some("virtual_keys_not_configured".into());
            GatewayResponse::error("openai", &e)
        })
    }

    /// Parse `{budget_micros|budget_usd, window_secs, rpm, tpm,
    /// allow_unpriced}` from the body or its nested `limits` object.
    fn parse_key_limits(body: &Value) -> virtual_keys::Limits {
        let src = body.get("limits").filter(|v| v.is_object()).unwrap_or(body);
        let budget_micros = src.get("budget_micros").and_then(Value::as_u64)
            .or_else(|| src.get("budget_usd").and_then(Value::as_f64)
                .filter(|v| v.is_finite() && *v >= 0.0)
                .map(|v| (v * 1e6).round() as u64));
        virtual_keys::Limits {
            budget_micros,
            window_secs: src.get("window_secs").and_then(Value::as_u64).unwrap_or(0),
            rpm: src.get("rpm").and_then(Value::as_u64)
                .map(|v| v.min(u32::MAX as u64) as u32),
            tpm: src.get("tpm").and_then(Value::as_u64),
            allow_unpriced: src.get("allow_unpriced")
                .and_then(Value::as_bool).unwrap_or(false),
        }
    }

    fn admin_error(message: String) -> GatewayResponse {
        // Store errors are operator-input errors unless they name a
        // missing record; never echo secrets (the store never puts
        // raw keys in errors).
        let kind = if message.contains("unknown key id")
            || message.contains("unknown team")
        {
            ErrorKind::ModelNotFound
        } else if message.contains("already exists") {
            ErrorKind::Conflict
        } else {
            ErrorKind::InvalidRequest
        };
        let mut e = GatewayError::new(kind, message);
        e.code = Some(match kind {
            ErrorKind::ModelNotFound => "not_found",
            ErrorKind::Conflict => "conflict",
            _ => "invalid_request",
        }.into());
        GatewayResponse::error("openai", &e)
    }

    /// Admin virtual-key dispatch (already admin-gated by
    /// [`Gateway::handle_http`]):
    /// * `POST /admin/virtual-keys` `{label, team?, models?,
    ///   budget_micros|budget_usd?, window_secs?, rpm?, tpm?,
    ///   allow_unpriced?, expires_at?|expires_in_secs?,
    ///   can_override?}` → 201 `{id, key, hint, …}` (raw key once).
    /// * `GET /admin/virtual-keys` → summaries + usage snapshots.
    /// * `POST /admin/virtual-keys/revoke` `{id}` → `{id, revoked}`.
    /// * `POST /admin/virtual-keys/rotate` `{id, grace_secs?}` → 201.
    /// * `POST /admin/virtual-keys/teams` `{id, label, …limits}`.
    /// * `GET /admin/virtual-keys/teams` → teams + usage snapshots.
    pub fn handle_admin_virtual_keys(
        &self,
        method: &str,
        path: &str,
        body: &Value,
    ) -> GatewayResponse {
        let store = match self.admin_store() {
            Ok(store) => store,
            Err(resp) => return resp,
        };
        let now = virtual_keys::now_secs();
        match (method, path) {
            ("POST", "/admin/virtual-keys") => {
                let expires_at = body.get("expires_at").and_then(Value::as_u64)
                    .or_else(|| body.get("expires_in_secs").and_then(Value::as_u64)
                        .map(|secs| now.saturating_add(secs)));
                let spec = virtual_keys::KeySpec {
                    label: body.get("label").and_then(Value::as_str)
                        .unwrap_or_default().to_string(),
                    team: body.get("team").and_then(Value::as_str)
                        .map(str::to_string),
                    models: body.get("models").and_then(Value::as_array)
                        .map(|list| list.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string).collect())
                        .unwrap_or_default(),
                    limits: Self::parse_key_limits(body),
                    expires_at,
                    can_override: body.get("can_override")
                        .and_then(Value::as_bool).unwrap_or(false),
                };
                match store.create_key(spec, now) {
                    Ok(created) => GatewayResponse::json(201, &json!({
                        "id": created.id,
                        // Shown exactly once, here; only its hash is stored.
                        "key": created.raw_key,
                        "hint": created.hint,
                        "team": created.team,
                        "expires_at": created.expires_at,
                    })),
                    Err(e) => Self::admin_error(e),
                }
            }
            ("GET", "/admin/virtual-keys") => {
                let data: Vec<Value> = store.list_keys().iter().map(|summary| {
                    let mut row = serde_json::to_value(summary)
                        .unwrap_or_else(|_| json!({}));
                    if let Some(usage) = store.usage_snapshot(
                        virtual_keys::Scope::Key, &summary.id, now)
                    {
                        row["usage"] = serde_json::to_value(usage)
                            .unwrap_or_else(|_| json!({}));
                    }
                    row
                }).collect();
                GatewayResponse::json(200, &json!({"object": "list", "data": data}))
            }
            ("POST", "/admin/virtual-keys/revoke") => {
                let Some(id) = body.get("id").and_then(Value::as_str) else {
                    return Self::admin_error(
                        "virtual keys: revoke requires {\"id\": …}".into());
                };
                match store.revoke_key(id, now) {
                    Ok(()) => GatewayResponse::json(
                        200, &json!({"id": id, "revoked": true})),
                    Err(e) => Self::admin_error(e),
                }
            }
            ("POST", "/admin/virtual-keys/rotate") => {
                let Some(id) = body.get("id").and_then(Value::as_str) else {
                    return Self::admin_error(
                        "virtual keys: rotate requires {\"id\": …}".into());
                };
                let grace = body.get("grace_secs").and_then(Value::as_u64)
                    .unwrap_or(0);
                match store.rotate_key(id, grace, now) {
                    Ok(created) => GatewayResponse::json(201, &json!({
                        "id": created.id,
                        "key": created.raw_key,
                        "hint": created.hint,
                        "team": created.team,
                        "expires_at": created.expires_at,
                        "rotated_from": id,
                    })),
                    Err(e) => Self::admin_error(e),
                }
            }
            ("POST", "/admin/virtual-keys/teams") => {
                let id = body.get("id").and_then(Value::as_str).unwrap_or_default();
                let label = body.get("label").and_then(Value::as_str)
                    .unwrap_or_default();
                match store.create_team(id, label, Self::parse_key_limits(body)) {
                    Ok(team) => GatewayResponse::json(201,
                        &serde_json::to_value(&team).unwrap_or_else(|_| json!({}))),
                    Err(e) => Self::admin_error(e),
                }
            }
            ("GET", "/admin/virtual-keys/teams") => {
                let data: Vec<Value> = store.list_teams().iter().map(|team| {
                    let mut row = serde_json::to_value(team)
                        .unwrap_or_else(|_| json!({}));
                    if let Some(usage) = store.usage_snapshot(
                        virtual_keys::Scope::Team, &team.id, now)
                    {
                        row["usage"] = serde_json::to_value(usage)
                            .unwrap_or_else(|_| json!({}));
                    }
                    row
                }).collect();
                GatewayResponse::json(200, &json!({"object": "list", "data": data}))
            }
            _ => {
                let mut e = GatewayError::new(ErrorKind::ModelNotFound,
                    format!("no route {method} {path}"));
                e.code = Some("not_found".into());
                GatewayResponse::error("openai", &e)
            }
        }
    }

    /// Models visible to this caller: when virtual keys are
    /// required (or a virtual key is presented) the caller must
    /// authenticate and the list is filtered to allowed models.
    fn models_visible(&self, api_key: Option<&str>) -> Result<Value, GatewayResponse> {
        self.models_visible_protocol(api_key, "openai")
    }

    fn models_visible_protocol(
        &self,
        api_key: Option<&str>,
        protocol: &str,
    ) -> Result<Value, GatewayResponse> {
        if self.virtual_keys_required
            || api_key
                .as_deref()
                .is_some_and(|k| k.starts_with(virtual_keys::KEY_PREFIX))
        {
            let Some(store) = &self.virtual_keys else {
                let mut e = GatewayError::authentication(
                    "a valid virtual key is required");
                e.code = Some("virtual_key_required".into());
                return Err(GatewayResponse::error(protocol, &e));
            };
            let identity = api_key
                .as_deref()
                .ok_or_else(|| virtual_keys::Denial {
                    status: 401,
                    code: "virtual_key_required",
                    scope: None,
                    retry_after_secs: None,
                    reset_at: None,
                    message: "a valid virtual key is required".into(),
                })
                .and_then(|key| store.authenticate(key, virtual_keys::now_secs()))
                .map_err(|denial| GatewayResponse::error(protocol, &denial_error(&denial)))?;
            let mut models = self.models();
            if let Some(data) = models["data"].as_array_mut() {
                data.retain(|row| {
                    row["id"]
                        .as_str()
                        .is_some_and(|model| virtual_keys::model_allowed(&identity.models, model))
                });
            }
            return Ok(models);
        }
        Ok(self.models())
    }

    /// `GET /v1/models/{id}` (OpenAI SDK `models.retrieve`, wave 16).
    /// A model the caller may not see is a 404, never a leak.
    pub fn model_retrieve(&self, model: &str, api_key: Option<&str>) -> GatewayResponse {
        let models = match self.models_visible(api_key) {
            Ok(models) => models,
            Err(resp) => return resp,
        };
        let row = models["data"]
            .as_array()
            .and_then(|data| data.iter().find(|row| row["id"].as_str() == Some(model)));
        match row {
            Some(row) => GatewayResponse::json(200, row),
            None => GatewayResponse::error("openai", &GatewayError::model_not_found(model)),
        }
    }

    /// `POST /v1/responses` (OpenAI Responses API, wave 16): the
    /// request is translated to the chat ingress so routing,
    /// failover, hedging guards, virtual keys, guardrails and
    /// accounting apply unchanged; the outcome renders back as a
    /// Responses object, or the Responses SSE event sequence when
    /// `stream: true` (buffered events — see `responses` docs).
    pub fn responses(
        &self,
        body: &Value,
        api_key: Option<&str>,
        headers: &[(String, String)],
    ) -> GatewayResponse {
        let chat_body = match responses::responses_to_chat(body) {
            Ok(chat_body) => chat_body,
            Err(e) => return GatewayResponse::error("openai", &e),
        };
        let stream = body["stream"].as_bool() == Some(true);
        let resp = self.handle_with_headers("openai", &chat_body, api_key, headers);
        if resp.status != 200 {
            return resp;
        }
        let chat: Value = match serde_json::from_str(&resp.body) {
            Ok(chat) => chat,
            Err(_) => {
                return GatewayResponse::error(
                    "openai",
                    &GatewayError::upstream("gateway produced an unreadable chat reply"),
                )
            }
        };
        let now_ms = unified_core::now_ms();
        let response = responses::chat_to_responses(
            &chat,
            body,
            &format!("resp_{now_ms}"),
            (now_ms / 1000) as u64,
        );
        let mut out = if stream {
            GatewayResponse {
                status: 200,
                content_type: "text/event-stream".into(),
                headers: Vec::new(),
                body: responses::render_stream(&response),
                body_bytes: None,
            }
        } else {
            GatewayResponse::json(200, &response)
        };
        out.headers = resp.headers;
        out
    }

    /// `POST /v1/messages/count_tokens` (Anthropic SDK, wave 16):
    /// a local estimate over the parsed request (message framing +
    /// text + tool definitions + a flat per-image allowance). No
    /// upstream call, no usage recorded, no budget reserved; the
    /// caller still authenticates under the models-list rules and
    /// an unknown/invisible model is a 404.
    pub fn count_tokens(&self, body: &Value, api_key: Option<&str>) -> GatewayResponse {
        let parsed = match NormalizedRequest::parse_anthropic(body) {
            Ok(parsed) => parsed,
            Err(e) => return GatewayResponse::error("anthropic", &e),
        };
        let models = match self.models_visible_protocol(api_key, "anthropic") {
            Ok(models) => models,
            Err(resp) => return resp,
        };
        let known = models["data"].as_array().is_some_and(|data| {
            data.iter().any(|row| {
                row["id"].as_str() == Some(parsed.model.as_str())
                    && row["capabilities"]
                        .as_array()
                        .is_some_and(|caps| caps.iter().any(|c| c == "chat"))
            })
        });
        if !known {
            return GatewayResponse::error(
                "anthropic",
                &GatewayError::model_not_found(&parsed.model),
            );
        }
        let pairs: Vec<(String, String)> = parsed
            .messages
            .iter()
            .map(|m| {
                let mut text = m.text.clone();
                for call in &m.tool_calls {
                    text.push_str(&call.name);
                    text.push_str(&call.arguments.to_string());
                }
                (m.role.clone(), text)
            })
            .collect();
        let mut total =
            streaming::estimate_chat_tokens(&pairs, parsed.system.as_deref());
        for tool in &parsed.tools {
            total += streaming::estimate_tokens(&tool.name)
                + tool
                    .description
                    .as_deref()
                    .map(streaming::estimate_tokens)
                    .unwrap_or(0)
                + streaming::estimate_tokens(&tool.parameters.to_string());
        }
        let images: usize = parsed.messages.iter().map(|m| m.images.len()).sum();
        total += images * 85;
        GatewayResponse::json(200, &json!({"input_tokens": total}))
    }

    /// `POST /v1beta/models/{model}:generateContent` /
    /// `:streamGenerateContent` (Gemini ingress, wave 17): translated
    /// onto the chat ingress so routing/failover/virtual keys/
    /// guardrails/accounting apply unchanged; the reply renders in
    /// Gemini shape (streaming is buffered SSE events, same honest
    /// cap as Responses). Errors render in Gemini error shape.
    pub fn gemini_generate(
        &self,
        model: &str,
        stream: bool,
        body: &Value,
        headers: &[(String, String)],
    ) -> GatewayResponse {
        let chat_body = match ingress_extras::gemini_to_chat(model, body) {
            Ok(chat_body) => chat_body,
            Err(e) => {
                let (status, v) = e.render("openai");
                let message = v["error"]["message"].as_str().unwrap_or("invalid request");
                return GatewayResponse::json(
                    status, &ingress_extras::gemini_error(status, message));
            }
        };
        let api_key = api_key_from_headers(headers);
        let resp = self.handle_with_headers("openai", &chat_body, api_key.as_deref(), headers);
        if resp.status != 200 {
            let message = serde_json::from_str::<Value>(&resp.body)
                .ok()
                .and_then(|v| v["error"]["message"].as_str().map(str::to_string))
                .unwrap_or_else(|| "gateway error".to_string());
            let mut out = GatewayResponse::json(
                resp.status, &ingress_extras::gemini_error(resp.status, &message));
            out.headers = resp.headers;
            return out;
        }
        let chat: Value = match serde_json::from_str(&resp.body) {
            Ok(chat) => chat,
            Err(_) => {
                return GatewayResponse::json(502, &ingress_extras::gemini_error(
                    502, "gateway produced an unreadable chat reply"));
            }
        };
        let gemini = ingress_extras::chat_to_gemini(&chat, model);
        let mut out = if stream {
            GatewayResponse {
                status: 200,
                content_type: "text/event-stream".into(),
                headers: Vec::new(),
                body: format!("data: {gemini}\n\n"),
                body_bytes: None,
            }
        } else {
            GatewayResponse::json(200, &gemini)
        };
        out.headers = resp.headers;
        out
    }

    /// Media passthrough (wave 17 JSON, wave 18 raw/multipart):
    /// `/v1/rerank`, `/v1/images/generations|edits|variations`,
    /// `/v1/audio/speech|transcriptions|translations`,
    /// `/v1/moderations`, `/v1/completions`. The body is forwarded
    /// verbatim (JSON or multipart bytes) to a provider serving
    /// `model` (session-affinity ordered when a session header is
    /// present), with the provider's pooled credential, custom
    /// headers, proxy and egress policy applied exactly like chat,
    /// failover on transport/429/5xx, and the upstream reply
    /// returned byte-verbatim (`body_bytes` for audio/images).
    /// Virtual-key auth and rate admission match embeddings.
    /// Honest cap: no token-usage settlement (media replies carry
    /// no token usage); the virtual-key reservation is released.
    pub fn media_passthrough(
        &self,
        path: &str,
        body: &Value,
        api_key: Option<&str>,
    ) -> GatewayResponse {
        self.media_passthrough_raw(
            path,
            Some("application/json"),
            body.to_string().as_bytes(),
            &[],
            api_key,
        )
    }

    /// Raw-body media passthrough (multipart transcription/image
    /// uploads). `headers` carries the client headers for session
    /// affinity and an optional `x-unified-model` hint when the
    /// multipart body has no `model` field.
    pub fn media_passthrough_raw(
        &self,
        path: &str,
        content_type: Option<&str>,
        raw: &[u8],
        headers: &[(String, String)],
        api_key: Option<&str>,
    ) -> GatewayResponse {
        const MAX_MEDIA_BODY: usize = 32 * 1024 * 1024;
        self.metrics.lock().unwrap().inc("media_requests_total");
        if self.is_draining() {
            self.metrics.lock().unwrap().inc("drain_rejections_total");
            return GatewayResponse::error("openai", &GatewayError::overloaded(
                "gateway is draining for maintenance; retry shortly", 5)
                .with_code("draining"));
        }
        if raw.len() > MAX_MEDIA_BODY {
            return GatewayResponse::error("openai", &GatewayError::too_large(
                "body",
                format!("media body too large: {} bytes > {MAX_MEDIA_BODY}", raw.len())));
        }
        let content_type = content_type.unwrap_or("application/json");
        if content_type.to_ascii_lowercase().starts_with("multipart/form-data")
            && !content_type.to_ascii_lowercase().contains("boundary=")
        {
            return GatewayResponse::error("openai", &GatewayError::invalid(
                "content-type",
                "multipart media upload needs a boundary parameter"));
        }
        let model = Self::media_model(content_type, raw, headers);
        let authorized = match self.authorize_virtual_key(api_key, &model, 0, 0) {
            Ok(authorized) => authorized,
            Err(e) => return GatewayResponse::error("openai", &e),
        };
        if let Err(e) = self.limiter.admit_without_quota(api_key, 1) {
            self.release_virtual_key(authorized);
            return GatewayResponse::error("openai", &e);
        }
        // Session-affinity ordering, same as chat.
        let mut affinity_req = ChatRequestFull {
            model: model.clone(),
            ..Default::default()
        };
        Self::attach_session(&mut affinity_req, headers, &json!({}), api_key);
        let mut candidates = if model.is_empty() {
            Vec::new()
        } else {
            self.candidates_for(&model, Some(&affinity_req))
        };
        if candidates.is_empty() && !model.is_empty() {
            // A named model no provider serves is a 404, never a
            // silent reroute to an arbitrary provider (which would
            // bill/serve the wrong model). Only a model-less media
            // request (e.g. moderations default) may fall back.
            self.release_virtual_key(authorized);
            return GatewayResponse::error(
                "openai",
                &GatewayError::model_not_found(&model),
            );
        }
        if candidates.is_empty() {
            candidates = self.effective_providers().into_iter()
                .filter(|p| p.enabled
                    && providers::ProviderKind::parse(&p.kind).is_http()
                    && !matches!(
                        providers::ProviderKind::parse(&p.kind),
                        providers::ProviderKind::Bedrock
                            | providers::ProviderKind::Vertex)
                    && !p.base_url.trim().is_empty())
                .collect();
        }
        if candidates.is_empty() {
            self.release_virtual_key(authorized);
            return GatewayResponse::error("openai", &GatewayError::upstream(
                "no HTTP provider configured for media passthrough"));
        }
        let ca = match self.outbound_ca_pem() {
            Ok(ca) => ca,
            Err(e) => {
                self.release_virtual_key(authorized);
                return GatewayResponse::error("openai", &e.error);
            }
        };
        let mut last: Option<GatewayResponse> = None;
        // All-429 media failover keeps 429 + earliest Retry-After
        // (see select_failover_error for the chat loops).
        let mut earliest_429: Option<(u64, GatewayResponse)> = None;
        let mut saw_non_429_failure = false;
        let mut attempts = 0usize;
        for provider in &candidates {
            let kind = providers::ProviderKind::parse(&provider.kind);
            if !kind.is_http()
                || matches!(
                    kind,
                    providers::ProviderKind::Bedrock | providers::ProviderKind::Vertex
                )
                || provider.base_url.trim().is_empty()
            {
                continue;
            }
            attempts += 1;
            // Pooled credential first (rotation pool's resolvable
            // ref), then the single env key — wave 17 used only
            // the single key and ignored pools here.
            let secret = self.credential_refs.lock().unwrap()
                .get(&provider.id)
                .and_then(|refs| refs.iter().map(|r| r.resolve())
                    .find(|v| !v.is_empty()))
                .or_else(|| provider.api_key_env.as_ref()
                    .and_then(|env| std::env::var(env).ok())
                    .filter(|v| !v.is_empty()))
                .unwrap_or_default();
            let mut req_headers =
                self.upstream_headers(provider, kind, &secret, Some(&affinity_req));
            req_headers.retain(|(n, _)| !n.eq_ignore_ascii_case("content-type"));
            req_headers.push(("content-type".into(), content_type.to_string()));
            // Root derivation mirrors chat_endpoint tolerance
            // (wave 20): full-operation bases (.../chat/completions,
            // Perplexity/GitHub) and versioned /openai roots
            // (DeepInfra/Novita) must not get the media path
            // appended after the operation or a doubled /v1.
            let base = provider.base_url.trim().trim_end_matches('/');
            let base = base.strip_suffix("/chat/completions").unwrap_or(base);
            let url = if matches!(kind, providers::ProviderKind::OpenCodeConsole
                    | providers::ProviderKind::OpenCodeGo)
                && !base.ends_with("/openai/v1") && !base.ends_with("/openai")
            {
                format!("{base}/openai{path}")
            } else if base.ends_with("/v1") || base.ends_with("/openai") {
                format!("{base}{}", path.strip_prefix("/v1").unwrap_or(path))
            } else {
                format!("{base}{path}")
            };
            let url = self.apply_path_prefix(&provider.id, url);
            let proxy = self.resolve_proxy(&provider.id, &url);
            if let Err(e) = self.check_egress(&url, proxy.as_ref()) {
                saw_non_429_failure = true;
                last = Some(GatewayResponse::error("openai", &e.error));
                continue;
            }
            let transport = tls::http_or_https_request_proxied_bytes(
                "POST", &url, &req_headers, raw,
                self.upstream_timeout, ca.as_deref(), proxy.as_ref(),
            );
            self.note_proxy_attempt(
                proxy.as_ref(), transport.as_ref().err().map(String::as_str));
            match transport {
                Ok(resp) => {
                    // Wave 20: credential/quota/server faults fail
                    // over too (a dead key on provider A must not
                    // mask provider B), including semantic faults
                    // carried on 400. Caller-caused 4xx still
                    // returns verbatim passthrough.
                    let classified = if resp.status >= 400 {
                        Some(GatewayError::from_upstream_body_with_errortype(
                            resp.status, &resp.body, resp.retry_after_secs(),
                            resp.header("x-amzn-errortype")))
                    } else { None };
                    let retryable = resp.status == 429 || resp.status >= 500
                        || matches!(resp.status, 401 | 402 | 403 | 404 | 408 | 409)
                        || classified.as_ref().is_some_and(|e| matches!(
                            e.effective_code(),
                            "upstream_auth" | "insufficient_quota"
                            | "upstream_server_error" | "model_not_found"));
                    let mut out_headers =
                        vec![("x-provider".into(), provider.id.clone())];
                    // Preserve Retry-After in every spelling the
                    // transport understands (delta, HTTP-date,
                    // retry-after-ms), normalized to seconds.
                    if let Some(secs) = resp.retry_after_secs() {
                        out_headers.push(("Retry-After".into(), secs.to_string()));
                    } else if let Some(retry) = resp.header("retry-after") {
                        out_headers.push(("Retry-After".into(), retry.to_string()));
                    }
                    let is_text = resp.content_type()
                        .map(|ct| ct.starts_with("application/json")
                            || ct.starts_with("text/"))
                        .unwrap_or(true);
                    let out = GatewayResponse {
                        status: resp.status,
                        content_type: resp.content_type()
                            .unwrap_or("application/json").to_string(),
                        headers: out_headers.clone(),
                        body: resp.body.clone(),
                        body_bytes: if is_text { None } else { Some(resp.body_bytes.clone()) },
                    };
                    if !retryable {
                        if attempts > 1 {
                            self.metrics.lock().unwrap().inc("failovers_total");
                        }
                        self.bind_session(&affinity_req, &provider.id);
                        self.record_event("media_served", json!({
                            "path": path, "provider": provider.id,
                            "status": resp.status, "attempts": attempts,
                            "model": Self::monitor_model(&model),
                        }));
                        self.release_virtual_key(authorized);
                        return out;
                    }
                    // If every provider fails, a credential/quota
                    // fault is reported as the gateway fault it is
                    // (502 upstream_auth / 429 insufficient_quota),
                    // never the provider's raw 401 blaming the
                    // caller; other statuses keep verbatim
                    // passthrough of the last provider reply.
                    let failure = match &classified {
                        Some(e) if matches!(e.effective_code(),
                            "upstream_auth" | "insufficient_quota"
                            | "upstream_server_error") => {
                            let mut r = GatewayResponse::error("openai", e);
                            // Merge, never overwrite: the classified
                            // error's Retry-After (e.g. from a
                            // Google retryDelay body) must survive
                            // alongside x-provider.
                            for h in out_headers {
                                if !r.headers.iter().any(|(n, _)| {
                                    n.eq_ignore_ascii_case(&h.0)
                                }) {
                                    r.headers.push(h);
                                }
                            }
                            r
                        }
                        _ => out,
                    };
                    if failure.status == 429 {
                        let retry = failure
                            .headers
                            .iter()
                            .find(|(n, _)| n.eq_ignore_ascii_case("retry-after"))
                            .and_then(|(_, v)| v.trim().parse::<u64>().ok())
                            .unwrap_or(u64::MAX);
                        if earliest_429
                            .as_ref()
                            .is_none_or(|(prev, _)| retry < *prev)
                        {
                            earliest_429 = Some((retry, failure.clone()));
                        }
                    } else {
                        saw_non_429_failure = true;
                    }
                    last = Some(failure);
                }
                Err(e) => {
                    saw_non_429_failure = true;
                    last = Some(GatewayResponse::error(
                        "openai", &self.transport_error(e).error));
                }
            }
        }
        self.release_virtual_key(authorized);
        if !saw_non_429_failure {
            if let Some((_, resp)) = earliest_429 {
                return resp;
            }
        }
        last.unwrap_or_else(|| GatewayResponse::error("openai",
            &GatewayError::upstream("media passthrough failed on every provider")))
    }

    /// Model name for a media body: JSON `model`, multipart
    /// `model` field, or the `x-unified-model` header hint.
    fn media_model(
        content_type: &str,
        raw: &[u8],
        headers: &[(String, String)],
    ) -> String {
        let lower = content_type.to_ascii_lowercase();
        if lower.contains("json") {
            if let Ok(v) = serde_json::from_slice::<Value>(raw) {
                if let Some(model) = v["model"].as_str() {
                    return model.to_string();
                }
            }
        }
        if lower.starts_with("multipart/") {
            // Scan form fields without copying the upload: find
            // name="model" then the blank line, value to CRLF.
            let text = String::from_utf8_lossy(raw);
            if let Some(pos) = text.find("name=\"model\"") {
                let rest = &text[pos..];
                if let Some(blank) = rest.find("\r\n\r\n") {
                    let value = &rest[blank + 4..];
                    let value = value.split("\r\n").next().unwrap_or("").trim();
                    if !value.is_empty() && value.len() <= 256 {
                        return value.to_string();
                    }
                }
            }
        }
        headers.iter()
            .find(|(n, _)| n.eq_ignore_ascii_case("x-unified-model"))
            .map(|(_, v)| v.trim().to_string())
            .unwrap_or_default()
    }

    // -----------------------------------------------------------------
    // Wave 18 admin/control plane: discovery, probe, route preview,
    // events, settings/provider runtime CRUD, HA sync, backup.
    // All behind the same admin-token gate as virtual keys.
    // -----------------------------------------------------------------

    fn provider_by_id(&self, id: &str) -> Option<ProviderConfig> {
        self.effective_providers().into_iter().find(|p| p.id == id)
            .or_else(|| self.embedding_providers.lock().unwrap().iter()
                .find(|p| p.id == id).cloned())
    }

    /// Base URL with userinfo/query stripped for admin display.
    fn redacted_base_url(raw: &str) -> String {
        let trimmed = raw.trim();
        let Some((scheme, rest)) = trimmed.split_once("://") else {
            return String::new();
        };
        let rest = rest.split(['?', '#']).next().unwrap_or("");
        let rest = rest.rsplit('@').next().unwrap_or(rest);
        format!("{scheme}://{rest}")
    }

    /// One models-listing call for discovery/probe. Returns
    /// (status, discovered model ids, latency ms).
    fn provider_models_call(
        &self,
        provider: &ProviderConfig,
    ) -> Result<(u16, Vec<String>, f64, &'static str, Option<String>), String> {
        let kind = providers::ProviderKind::parse(&provider.kind);
        if kind == providers::ProviderKind::Echo {
            return Ok((200, provider.models.clone(), 0.0, "ok", None));
        }
        let url = providers::models_endpoint(kind, &provider.base_url)
            .ok_or_else(|| format!(
                "provider {} kind {} has no models-listing endpoint",
                provider.id, provider.kind))?;
        let url = self.apply_path_prefix(&provider.id, url);
        let secret = self.credential_refs.lock().unwrap()
            .get(&provider.id)
            .and_then(|refs| refs.iter().map(|r| r.resolve()).find(|v| !v.is_empty()))
            .or_else(|| provider.api_key_env.as_ref()
                .and_then(|env| std::env::var(env).ok())
                .filter(|v| !v.is_empty()))
            .unwrap_or_default();
        let headers = self.upstream_headers(provider, kind, &secret, None);
        let headers = self
            .apply_cloud_auth(provider, kind, &secret, "GET", &url, b"", headers)
            .map_err(|e| e.error.message)?;
        let proxy = self.resolve_proxy(&provider.id, &url);
        self.check_egress(&url, proxy.as_ref()).map_err(|e| e.error.message)?;
        let ca = self.outbound_ca_pem().map_err(|e| e.error.message)?;
        let started = Instant::now();
        let transport = tls::http_or_https_request_with_headers_proxied(
            "GET", &url, &headers, None,
            self.upstream_timeout.min(Duration::from_secs(15)),
            ca.as_deref(), proxy.as_ref(),
        );
        self.note_proxy_attempt(
            proxy.as_ref(), transport.as_ref().err().map(String::as_str));
        let resp = transport?;
        let latency = started.elapsed().as_secs_f64() * 1000.0;
        // Wave 20 classification: a 2xx is not proof by itself —
        // GitHub Models answers `200 OK` text/plain for wrong
        // paths, which probe/discovery reported as ok with zero
        // models. `ok` now requires a real models-list shape;
        // error statuses carry the semantic classification
        // (auth/rate_limited/quota/…) and a clean message.
        let (models, classification, error) = if resp.status < 400 {
            match serde_json::from_str::<Value>(&resp.body) {
                Ok(v) if ["data", "models", "modelSummaries", "publisherModels"]
                    .iter().any(|k| v[*k].is_array()) =>
                {
                    (wave18::parse_discovered_models(&v), "ok", None)
                }
                _ => (Vec::new(), "invalid_response", Some(format!(
                    "models endpoint answered HTTP {} with a non-models body",
                    resp.status))),
            }
        } else {
            let e = GatewayError::from_upstream_body_with_errortype(
                resp.status, &resp.body, resp.retry_after_secs(),
                resp.header("x-amzn-errortype"));
            let class = if e.effective_code() == "upstream_auth" {
                "auth"
            } else {
                e.category()
            };
            (Vec::new(), class, Some(e.message.clone()))
        };
        Ok((resp.status, models, latency, classification, error))
    }

    /// Admin provider discovery: list upstream models, diff
    /// against configured models, remember the discovered set.
    pub fn discover_provider_models(&self, provider_id: &str) -> GatewayResponse {
        self.metrics.lock().unwrap().inc("discovery_requests_total");
        let Some(provider) = self.provider_by_id(provider_id) else {
            return Self::admin_error(format!("unknown provider id {provider_id}"));
        };
        match self.provider_models_call(&provider) {
            Ok((status, models, latency, classification, error)) => {
                let configured = provider.models.clone();
                let new_models: Vec<String> = models.iter()
                    .filter(|m| !configured.contains(m)).cloned().collect();
                let missing: Vec<String> = configured.iter()
                    .filter(|m| !models.contains(m)).cloned().collect();
                self.discovered_models.lock().unwrap()
                    .insert(provider_id.to_string(), models.clone());
                self.record_event("provider_discovery", json!({
                    "provider": provider_id, "status": status,
                    "models": models.len(),
                }));
                GatewayResponse::json(200, &json!({
                    "provider": provider_id,
                    "status": status,
                    "ok": classification == "ok",
                    "classification": classification,
                    "error": error,
                    "latency_ms": latency,
                    "models": models,
                    "configured_models": configured,
                    "new_models": new_models,
                    "missing_models": missing,
                }))
            }
            Err(e) => GatewayResponse::json(200, &json!({
                "provider": provider_id, "ok": false,
                "error": errors::sanitize_message(&e),
            })),
        }
    }

    /// Admin provider probe/connection test: models-listing call
    /// with timing; never sends a billable generation request.
    pub fn probe_provider(&self, provider_id: &str) -> GatewayResponse {
        self.metrics.lock().unwrap().inc("probe_requests_total");
        let Some(provider) = self.provider_by_id(provider_id) else {
            return Self::admin_error(format!("unknown provider id {provider_id}"));
        };
        let kind = providers::ProviderKind::parse(&provider.kind);
        let proxy = providers::models_endpoint(kind, &provider.base_url)
            .and_then(|url| self.resolve_proxy(provider_id, &url));
        match self.provider_models_call(&provider) {
            Ok((status, models, latency, classification, error)) => {
                self.record_event("provider_probe", json!({
                    "provider": provider_id, "status": status,
                    "ok": classification == "ok",
                    "classification": classification,
                }));
                GatewayResponse::json(200, &json!({
                    "provider": provider_id,
                    "kind": provider.kind,
                    "ok": classification == "ok",
                    "classification": classification,
                    "error": error,
                    "status": status,
                    "latency_ms": latency,
                    "models_count": models.len(),
                    "proxy": proxy.as_ref().map(|p| p.redacted()),
                }))
            }
            Err(e) => GatewayResponse::json(200, &json!({
                "provider": provider_id,
                "kind": provider.kind,
                "ok": false,
                "error": errors::sanitize_message(&e),
                "proxy": proxy.as_ref().map(|p| p.redacted()),
            })),
        }
    }

    /// Explainable routing preview: candidate order and why,
    /// without an upstream call, without advancing rotation, and
    /// without counting an affinity hit.
    pub fn route_preview(&self, model: &str, session_key: Option<&str>) -> Value {
        let mut candidates: Vec<ProviderConfig> = self.effective_providers().into_iter()
            .filter(|p| p.enabled && p.models.iter().any(|m| m == model))
            .collect();
        candidates.sort_by_key(|p| p.priority);
        let bound = session_key.and_then(|key| {
            let hash = wave18::session_hash("", key, model);
            self.affinity.lock().unwrap().peek(&hash, now_ms())
        });
        if let Some(bound_id) = &bound {
            if let Some(pos) = candidates.iter().position(|p| &p.id == bound_id) {
                if pos > 0 {
                    let provider = candidates.remove(pos);
                    candidates.insert(0, provider);
                }
            }
        }
        let snapshot = self.routing_snapshot();
        let rows: Vec<Value> = candidates.iter().enumerate().map(|(i, p)| {
            let snap = snapshot["providers"].as_array()
                .and_then(|rows| rows.iter().find(|r| r["provider"] == p.id));
            let url = providers::chat_endpoint(
                providers::ProviderKind::parse(&p.kind), &p.base_url, model,
                false, None).unwrap_or_default();
            json!({
                "rank": i + 1,
                "provider": p.id,
                "kind": p.kind,
                "priority": p.priority,
                "affinity_bound": bound.as_deref() == Some(p.id.as_str()),
                "breaker_state": snap.map(|r| r["breaker"]["state"].clone())
                    .unwrap_or(Value::Null),
                "health_score": snap.map(|r| r["health"]["health_score"].clone())
                    .unwrap_or(Value::Null),
                "proxy": self.resolve_proxy(&p.id, &url)
                    .map(|proxy| proxy.redacted()),
                "reason": if i == 0 && bound.as_deref() == Some(p.id.as_str()) {
                    "session affinity binding"
                } else if i == 0 {
                    "first by routing strategy/priority"
                } else {
                    "failover candidate"
                },
            })
        }).collect();
        json!({
            "model": model,
            "strategy": format!("{:?}", self.routing_strategy()),
            "affinity_bound_provider": bound,
            "candidates": rows,
        })
    }

    fn admin_providers_json(&self) -> Value {
        let snapshot = self.routing_snapshot();
        let state = self.wave18_state_json();
        let discovered = self.discovered_models.lock().unwrap().clone();
        let effective = self.effective_providers();
        let rows: Vec<Value> = effective.iter().map(|p| {
            let snap = snapshot["providers"].as_array()
                .and_then(|rows| rows.iter().find(|r| r["provider"] == p.id));
            json!({
                "id": p.id,
                "kind": p.kind,
                "base_url": Self::redacted_base_url(&p.base_url),
                "models": p.models,
                "discovered_models": discovered.get(&p.id),
                "priority": p.priority,
                "enabled": p.enabled,
                "api_key_env": p.api_key_env,
                "source": self.provider_row_source(&p.id),
                "override": state["providers"].get(&p.id).cloned()
                    .unwrap_or_else(|| json!({})),
                "health": snap.map(|r| r["health"].clone()).unwrap_or(Value::Null),
                "breaker": snap.map(|r| r["breaker"].clone()).unwrap_or(Value::Null),
                "usage": snap.map(|r| r["usage"].clone()).unwrap_or(Value::Null),
            })
        }).collect();
        json!({"data": rows})
    }

    fn admin_settings_json(&self) -> Value {
        json!({
            "wave18": self.wave18_state_json(),
            "wave19": self.wave19_state_json(),
            "runtime_options": self.runtime_options.lock().unwrap().snapshot(),
            "routing_strategy": format!("{:?}", self.routing_strategy()),
            "hedge": {
                "enabled": self.hedge_policy.enabled,
                "delay_ms": self.hedge_policy.delay_ms,
                "max_attempts": self.hedge_policy.max_attempts,
            },
            "cache_enabled": self.cache.config().enabled,
            "guardrails_enabled": self.guardrails.is_some(),
            "virtual_keys_required": self.virtual_keys_required,
            "upstream_timeout_ms": self.upstream_timeout.as_millis(),
            "max_failover_attempts": self.max_failover_attempts,
        })
    }

    /// Validate a settings patch without applying (dry-run) and
    /// list which fields would change.
    fn validate_settings_patch(&self, body: &Value) -> Result<Vec<String>, String> {
        let mut changed: Vec<String> = Vec::new();
        if let Some(proxy) = body.get("global_proxy") {
            match proxy.as_str() {
                Some(raw) if !raw.trim().is_empty() => {
                    wave18::ProxyConfig::parse(raw)?;
                }
                _ => {}
            }
            changed.push("global_proxy".into());
        }
        if body.get("no_proxy").is_some() {
            changed.push("no_proxy".into());
        }
        if let Some(egress) = body.get("egress") {
            if let Some(hosts) = egress["allow_host_suffixes"].as_array() {
                for host in hosts {
                    let host = host.as_str().unwrap_or("");
                    if host.is_empty() || host.chars().any(|c| c.is_control() || c == '/') {
                        return Err(format!("invalid egress allow host {host:?}"));
                    }
                }
            }
            changed.push("egress".into());
        }
        if body.get("session_affinity_ttl_ms").is_some() {
            changed.push("session_affinity_ttl_ms".into());
        }
        if body.get("draining").is_some() {
            changed.push("draining".into());
        }
        if body.get("instance_id").is_some() {
            changed.push("instance_id".into());
        }
        if let Some(providers) = body["providers"].as_object() {
            for (id, patch) in providers {
                if self.provider_by_id(id).is_none() {
                    return Err(format!("unknown provider id {id}"));
                }
                if let Some(raw) = patch["proxy_url"].as_str() {
                    if !raw.trim().is_empty()
                        && !raw.eq_ignore_ascii_case("none")
                        && !raw.eq_ignore_ascii_case("direct")
                    {
                        wave18::ProxyConfig::parse(raw)?;
                    }
                }
                if let Some(headers) = patch["headers"].as_object() {
                    for (name, value) in headers {
                        wave18::validate_custom_header(
                            name, value.as_str().unwrap_or(""))?;
                    }
                }
                changed.push(format!("providers.{id}"));
            }
        }
        Ok(changed)
    }

    fn apply_settings_patch(&self, body: &Value) -> Result<Vec<String>, String> {
        let changed = self.validate_settings_patch(body)?;
        if let Some(proxy) = body.get("global_proxy") {
            self.set_global_proxy(proxy.as_str())?;
        }
        if let Some(no_proxy) = body["no_proxy"].as_str() {
            self.set_no_proxy(no_proxy);
        }
        if let Some(egress) = body.get("egress") {
            self.set_egress_policy(wave18::EgressPolicy {
                allow_host_suffixes: egress["allow_host_suffixes"].as_array()
                    .map(|rows| rows.iter()
                        .filter_map(|v| v.as_str().map(str::to_string)).collect())
                    .unwrap_or_default(),
                deny_private_ips: egress["deny_private_ips"].as_bool().unwrap_or(false),
                deny_loopback: egress["deny_loopback"].as_bool().unwrap_or(false),
            });
        }
        if let Some(ttl) = body["session_affinity_ttl_ms"].as_u64() {
            self.set_session_affinity(ttl, 4096);
        }
        if let Some(instance_id) = body["instance_id"].as_str() {
            if !instance_id.trim().is_empty() {
                self.set_instance_id(instance_id.trim());
            }
        }
        if let Some(providers) = body["providers"].as_object() {
            for (id, patch) in providers {
                if patch.get("proxy_url").is_some() {
                    self.set_provider_proxy(id, patch["proxy_url"].as_str())?;
                }
                if let Some(headers) = patch["headers"].as_object() {
                    let headers: Vec<(String, String)> = headers.iter()
                        .filter_map(|(n, v)| v.as_str().map(|v| (n.clone(), v.to_string())))
                        .collect();
                    self.set_provider_headers(id, headers)?;
                }
                if patch.get("path_prefix").is_some() {
                    self.set_provider_path_prefix(id, patch["path_prefix"].as_str());
                }
            }
        }
        if let Some(draining) = body["draining"].as_bool() {
            self.set_draining(draining, body["drain_reason"].as_str());
        }
        self.record_history("settings_patch", &changed.join(","));
        Ok(changed)
    }

    /// HA state export for peer merge (affinity hashes, counters,
    /// breaker view, heartbeat). No secrets, no raw session keys.
    pub fn ha_export(&self) -> Value {
        let snapshot = self.routing_snapshot();
        let breakers: Vec<Value> = snapshot["providers"].as_array()
            .map(|rows| rows.iter().map(|r| json!({
                "provider": r["provider"],
                "state": r["breaker"]["state"],
                "opens": r["breaker"]["opens"],
            })).collect())
            .unwrap_or_default();
        let ha = self.ha.lock().unwrap();
        json!({
            "version": 1,
            "instance_id": ha.instance_id,
            "exported_at_ms": now_ms(),
            "draining": ha.draining,
            "affinity": self.affinity.lock().unwrap().export(now_ms()),
            "counters": self.metrics.lock().unwrap().snapshot(now_ms())["counters"],
            "breakers": breakers,
        })
    }

    /// Merge a peer HA export: affinity bindings (later expiry
    /// wins), counters (max), peer heartbeat. Peer breaker state
    /// is reported back as advisory; the local breaker stays
    /// authoritative so a peer cannot force local providers open.
    pub fn ha_import(&self, state: &Value) -> Result<Value, String> {
        if state["version"].as_u64() != Some(1) {
            return Err("unsupported HA state version".into());
        }
        let peer = state["instance_id"].as_str().unwrap_or("unknown").to_string();
        let affinity_merged = self.affinity.lock().unwrap()
            .import(&state["affinity"], now_ms());
        let counters_merged = self.metrics.lock().unwrap()
            .merge_counters(&state["counters"]);
        {
            let mut ha = self.ha.lock().unwrap();
            ha.peers.insert(peer.clone(), now_ms());
            ha.heartbeat_at_ms = now_ms();
        }
        self.record_event("ha_import", json!({
            "peer": peer, "affinity_merged": affinity_merged,
            "counters_merged": counters_merged,
        }));
        Ok(json!({
            "peer": peer,
            "affinity_merged": affinity_merged,
            "counters_merged": counters_merged,
            "peer_breakers_advisory": state["breakers"],
            "peer_draining": state["draining"],
        }))
    }

    /// Checksummed backup of gateway runtime settings. Proxy
    /// passwords and custom-header values are never exported;
    /// restore reports what it skipped for that reason.
    pub fn backup_json(&self) -> Value {
        let mut backup = json!({
            "version": 1,
            "exported_at_ms": now_ms(),
            "instance_id": self.ha.lock().unwrap().instance_id,
            "state": self.wave18_state_json(),
            "provider_rows": ({
                let overlay = self.provider_rows.lock().unwrap();
                json!({
                    "added": overlay.added.iter()
                        .map(|p| wave19::provider_row_json(p, "runtime"))
                        .collect::<Vec<_>>(),
                    "tombstones": overlay.tombstones.iter()
                        .cloned().collect::<Vec<_>>(),
                })
            }),
            "affinity": self.affinity.lock().unwrap().export(now_ms()),
            "runtime_options": self.runtime_options.lock().unwrap().export(),
        });
        let checksum = wave18::checksum_json(&backup);
        backup["checksum"] = json!(checksum);
        backup
    }

    pub fn restore_json(&self, backup: &Value) -> Result<Value, String> {
        if backup["version"].as_u64() != Some(1) {
            return Err("unsupported backup version".into());
        }
        let mut unsigned = backup.clone();
        let expected = unsigned.as_object_mut()
            .and_then(|o| o.remove("checksum"))
            .and_then(|v| v.as_str().map(str::to_string))
            .ok_or_else(|| "backup has no checksum".to_string())?;
        if wave18::checksum_json(&unsigned) != expected {
            return Err("backup checksum mismatch; refusing to restore".into());
        }
        let state = &backup["state"];
        let mut applied: Vec<String> = Vec::new();
        let mut skipped: Vec<String> = Vec::new();
        if let Some(no_proxy) = state["no_proxy"].as_str() {
            self.set_no_proxy(no_proxy);
            applied.push("no_proxy".into());
        }
        if state.get("egress").is_some() {
            let egress = &state["egress"];
            self.set_egress_policy(wave18::EgressPolicy {
                allow_host_suffixes: egress["allow_host_suffixes"].as_array()
                    .map(|rows| rows.iter()
                        .filter_map(|v| v.as_str().map(str::to_string)).collect())
                    .unwrap_or_default(),
                deny_private_ips: egress["deny_private_ips"].as_bool().unwrap_or(false),
                deny_loopback: egress["deny_loopback"].as_bool().unwrap_or(false),
            });
            applied.push("egress".into());
        }
        if let Some(ttl) = state["affinity"]["ttl_ms"].as_u64() {
            let max = state["affinity"]["max_entries"].as_u64().unwrap_or(4096) as usize;
            self.set_session_affinity(ttl, max);
            applied.push("session_affinity".into());
        }
        match state["global_proxy"].as_str() {
            Some(raw) if !raw.contains('@') => {
                self.set_global_proxy(Some(raw))?;
                applied.push("global_proxy".into());
            }
            Some(_) => skipped.push(
                "global_proxy (password not exported; set it again)".into()),
            None => {}
        }
        if let Some(providers) = state["providers"].as_object() {
            for (id, o) in providers {
                if self.provider_by_id(id).is_none() {
                    skipped.push(format!("providers.{id} (unknown provider)"));
                    continue;
                }
                if o["proxy_disabled"].as_bool() == Some(true) {
                    self.set_provider_proxy(id, None)?;
                    applied.push(format!("providers.{id}.proxy_disabled"));
                } else if let Some(raw) = o["proxy"].as_str() {
                    if raw.contains('@') {
                        skipped.push(format!(
                            "providers.{id}.proxy (password not exported)"));
                    } else {
                        self.set_provider_proxy(id, Some(raw))?;
                        applied.push(format!("providers.{id}.proxy"));
                    }
                }
                if let Some(rows) = o["header_env"].as_array() {
                    for row in rows {
                        if let (Some(name), Some(env)) =
                            (row["name"].as_str(), row["env"].as_str())
                        {
                            self.set_provider_header_env(id, name, env)?;
                        }
                    }
                    if !rows.is_empty() {
                        applied.push(format!("providers.{id}.header_env"));
                    }
                }
                if o["header_names"].as_array().is_some_and(|r| !r.is_empty()) {
                    skipped.push(format!(
                        "providers.{id}.headers (values not exported)"));
                }
                if o.get("path_prefix").is_some() {
                    self.set_provider_path_prefix(id, o["path_prefix"].as_str());
                    applied.push(format!("providers.{id}.path_prefix"));
                }
            }
        }
        if let Some(rows) = backup["provider_rows"]["added"].as_array() {
            let mut restored = 0usize;
            for row in rows {
                match wave19::provider_row_from_json(row) {
                    Ok(provider) => {
                        {
                            let mut overlay = self.provider_rows.lock().unwrap();
                            overlay.tombstones.remove(&provider.id);
                            overlay.added.retain(|p| p.id != provider.id);
                            overlay.added.push(provider.clone());
                        }
                        self.register_provider_runtime(&provider);
                        restored += 1;
                    }
                    Err(e) => skipped.push(format!("provider_rows.added ({e})")),
                }
            }
            if restored > 0 {
                applied.push(format!("provider_rows.added({restored})"));
            }
        }
        if let Some(rows) = backup["provider_rows"]["tombstones"].as_array() {
            let mut overlay = self.provider_rows.lock().unwrap();
            for row in rows.iter().filter_map(Value::as_str) {
                overlay.added.retain(|p| p.id != row);
                overlay.tombstones.insert(row.to_string());
            }
            if !rows.is_empty() {
                applied.push("provider_rows.tombstones".into());
            }
        }
        if backup.get("runtime_options").is_some() {
            let mut opts = options::RuntimeOptions::default();
            match opts.apply_patch(&backup["runtime_options"]) {
                Ok(_) => {
                    *self.runtime_options.lock().unwrap() = opts;
                    applied.push("runtime_options".into());
                }
                Err(e) => skipped.push(format!("runtime_options ({e})")),
            }
        }
        let affinity_merged = self.affinity.lock().unwrap()
            .import(&backup["affinity"], now_ms());
        self.record_history("restore", &applied.join(","));
        self.record_event("backup_restored", json!({
            "applied": applied.len(), "skipped": skipped.len(),
        }));
        Ok(json!({
            "applied": applied,
            "skipped": skipped,
            "affinity_merged": affinity_merged,
        }))
    }

    /// Admin API dispatch (already admin-gated by handle_http).
    fn handle_admin_api(
        &self,
        method: &str,
        path: &str,
        query: &str,
        body: &Value,
        identity: &AdminIdentity,
    ) -> GatewayResponse {
        let _ = identity;
        let query_param = |name: &str| -> Option<String> {
            query.split('&').filter_map(|pair| pair.split_once('='))
                .find(|(k, _)| *k == name)
                .map(|(_, v)| percent_decode(v))
        };
        if let Some(id) = path.strip_prefix("/admin/api/inspector/") {
            if method != "GET" {
                return Self::admin_error(format!("no route {method} {path}"));
            }
            return match self.inspector.lock().unwrap().get(&percent_decode(id)) {
                Some(row) => GatewayResponse::json(200, &row),
                None => Self::admin_error(format!("unknown inspector id {id}")),
            };
        }
        // /admin/api/providers/{id}/{action}
        if let Some(rest) = path.strip_prefix("/admin/api/providers/") {
            let mut parts = rest.splitn(2, '/');
            let provider_id = percent_decode(parts.next().unwrap_or(""));
            let action = parts.next().unwrap_or("");
            return match (method, action) {
                ("PUT" | "PATCH", "") => match self.update_provider_row(&provider_id, body) {
                    Ok(row) => GatewayResponse::json(200, &row),
                    Err(e) => Self::admin_error(e),
                },
                ("DELETE", "") => match self.delete_provider_row(&provider_id) {
                    Ok(row) => GatewayResponse::json(200, &row),
                    Err(e) => Self::admin_error(e),
                },
                ("GET", "") => match self.provider_by_id(&provider_id) {
                    Some(p) => GatewayResponse::json(
                        200,
                        &wave19::provider_row_json(&p, self.provider_row_source(&provider_id)),
                    ),
                    None => Self::admin_error(format!("unknown provider id {provider_id}")),
                },
                ("POST", "discover") => self.discover_provider_models(&provider_id),
                ("POST", "probe") => self.probe_provider(&provider_id),
                ("POST", "proxy") => {
                    match self.set_provider_proxy(
                        &provider_id, body["proxy_url"].as_str()) {
                        Ok(()) => GatewayResponse::json(200, &json!({
                            "provider": provider_id, "ok": true})),
                        Err(e) => Self::admin_error(e),
                    }
                }
                ("POST", "headers") => {
                    let headers: Vec<(String, String)> = body["headers"].as_object()
                        .map(|rows| rows.iter()
                            .filter_map(|(n, v)| v.as_str()
                                .map(|v| (n.clone(), v.to_string())))
                            .collect())
                        .unwrap_or_default();
                    match self.set_provider_headers(&provider_id, headers) {
                        Ok(()) => GatewayResponse::json(200, &json!({
                            "provider": provider_id, "ok": true})),
                        Err(e) => Self::admin_error(e),
                    }
                }
                ("POST", "header-env") => {
                    match self.set_provider_header_env(
                        &provider_id,
                        body["name"].as_str().unwrap_or(""),
                        body["env"].as_str().unwrap_or(""),
                    ) {
                        Ok(()) => GatewayResponse::json(200, &json!({
                            "provider": provider_id, "ok": true})),
                        Err(e) => Self::admin_error(e),
                    }
                }
                ("POST", "path-prefix") => {
                    self.set_provider_path_prefix(
                        &provider_id, body["prefix"].as_str());
                    GatewayResponse::json(200, &json!({
                        "provider": provider_id, "ok": true}))
                }
                _ => Self::admin_error(format!("no route {method} {path}")),
            };
        }
        match (method, path) {
            ("GET", "/admin/api/providers") => {
                GatewayResponse::json(200, &self.admin_providers_json())
            }
            ("POST", "/admin/api/providers") => {
                match self.create_provider_row(body) {
                    Ok(row) => GatewayResponse::json(201, &row),
                    Err(e) => Self::admin_error(e),
                }
            }
            ("GET", "/admin/api/events/stream") => {
                // Buffered SSE snapshot: every retained event after
                // `since` as an SSE frame (id/event/data), then a
                // heartbeat comment. Clients reconnect with
                // Last-Event-ID / ?since= for the next batch; the
                // gateway-serve socket layer writes this body as-is.
                let since = query_param("since")
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or(0);
                let limit = query_param("limit")
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(512)
                    .min(512);
                let mut body_text = String::new();
                for event in self.events.lock().unwrap().list(since, limit) {
                    body_text.push_str(&wave19::event_sse_frame(&event));
                }
                body_text.push_str(": heartbeat\n\n");
                GatewayResponse {
                    status: 200,
                    content_type: "text/event-stream; charset=utf-8".into(),
                    headers: vec![
                        ("Cache-Control".into(), "no-cache".into()),
                        ("X-Accel-Buffering".into(), "no".into()),
                    ],
                    body: body_text,
                    body_bytes: None,
                }
            }
            ("GET", "/admin/api/inspector") => {
                let limit = query_param("limit")
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(100)
                    .min(512);
                let status_min = query_param("status_min")
                    .and_then(|v| v.parse::<u16>().ok());
                GatewayResponse::json(200, &json!({
                    "data": self.inspector.lock().unwrap().list(limit, status_min),
                }))
            }
            ("GET", "/admin/api/traces") => {
                let limit = query_param("limit")
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(100)
                    .min(512);
                GatewayResponse::json(200, &json!({
                    "data": self.spans.lock().unwrap().list(limit),
                }))
            }
            ("GET", "/admin/api/audit") => {
                let limit = query_param("limit")
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(100)
                    .min(512);
                let audit = self.audit.lock().unwrap();
                GatewayResponse::json(200, &json!({
                    "data": audit.list(limit),
                    "chain_valid": audit.verify(),
                }))
            }
            ("GET", "/admin/api/deployment") => {
                let spec = wave19::DeploymentSpec {
                    image: query_param("image")
                        .filter(|v| !v.is_empty() && v.len() <= 256
                            && !v.chars().any(|c| c.is_control() || c.is_whitespace()))
                        .unwrap_or_else(|| "unified-gateway:latest".into()),
                    replicas: query_param("replicas")
                        .and_then(|v| v.parse::<u32>().ok())
                        .unwrap_or(2)
                        .clamp(1, 64),
                    port: query_param("port")
                        .and_then(|v| v.parse::<u16>().ok())
                        .unwrap_or(18787),
                    instance_id: self.ha.lock().unwrap().instance_id.clone(),
                };
                let bundle = wave19::deployment_bundle(&spec);
                match wave19::validate_deployment_bundle(&bundle) {
                    Ok(checks) => GatewayResponse::json(200, &json!({
                        "bundle": bundle, "checks": checks,
                    })),
                    Err(e) => Self::admin_error(e),
                }
            }
            ("POST", "/admin/api/deployment/validate") => {
                match wave19::validate_deployment_bundle(
                    body.get("bundle").unwrap_or(body),
                ) {
                    Ok(checks) => GatewayResponse::json(200, &json!({
                        "valid": true, "checks": checks,
                    })),
                    Err(e) => GatewayResponse::json(200, &json!({
                        "valid": false, "error": e,
                    })),
                }
            }
            ("GET", "/admin/api/otlp/traces") => {
                let instance = self.ha.lock().unwrap().instance_id.clone();
                GatewayResponse::json(200, &self.spans.lock().unwrap()
                    .otlp_traces_json(&instance, 512))
            }
            ("POST", "/admin/api/otlp/push") => {
                match self.push_otlp() {
                    Ok(result) => GatewayResponse::json(200, &result),
                    Err(e) => Self::admin_error(e),
                }
            }
            ("GET", "/admin/api/wave19") => {
                GatewayResponse::json(200, &self.wave19_state_json())
            }
            ("GET", "/admin/api/options") => {
                let preset_count = ingress_extras::provider_presets()["data"]
                    .as_array().map(|r| r.len()).unwrap_or(0);
                let mut inv = options::inventory(preset_count);
                if let Some(category) = query_param("category") {
                    if let Some(rows) = inv["options"].as_array() {
                        let filtered: Vec<Value> = rows.iter()
                            .filter(|r| r["category"] == category)
                            .cloned().collect();
                        inv["count"] = json!(filtered.len());
                        inv["options"] = json!(filtered);
                    }
                }
                inv["runtime_options"] =
                    self.runtime_options.lock().unwrap().snapshot();
                GatewayResponse::json(200, &inv)
            }
            ("GET", "/admin/api/options/runtime") => {
                GatewayResponse::json(200,
                    &self.runtime_options.lock().unwrap().snapshot())
            }
            ("POST", "/admin/api/options/runtime")
            | ("PUT", "/admin/api/options/runtime")
            | ("PATCH", "/admin/api/options/runtime") => {
                let result = self.runtime_options.lock().unwrap().apply_patch(body);
                match result {
                    Ok(changed) => {
                        self.record_event("options_updated",
                            json!({"changed": changed}));
                        GatewayResponse::json(200, &json!({
                            "changed": changed,
                            "runtime_options":
                                self.runtime_options.lock().unwrap().snapshot(),
                        }))
                    }
                    Err(e) => Self::admin_error(e),
                }
            }
            ("POST", "/admin/api/options/reset") => {
                *self.runtime_options.lock().unwrap() =
                    options::RuntimeOptions::default();
                self.record_event("options_reset", json!({}));
                GatewayResponse::json(200, &json!({"reset": true}))
            }
            ("POST", "/admin/api/transform/preview") => {
                let protocol = body["protocol"].as_str().unwrap_or("openai");
                let sample = body.get("body").cloned().unwrap_or_else(|| json!({}));
                match self.runtime_options.lock().unwrap()
                    .apply_body(protocol, &sample)
                {
                    Ok((transformed, applied)) => GatewayResponse::json(200, &json!({
                        "transformed": transformed, "applied": applied,
                    })),
                    Err(e) => Self::admin_error(e),
                }
            }
            ("GET", "/admin/api/settings") => {
                GatewayResponse::json(200, &self.admin_settings_json())
            }
            ("POST", "/admin/api/settings") => {
                match self.apply_settings_patch(body) {
                    Ok(changed) => GatewayResponse::json(200, &json!({
                        "ok": true, "changed": changed,
                        "settings": self.admin_settings_json()})),
                    Err(e) => Self::admin_error(e),
                }
            }
            ("POST", "/admin/api/config/validate")
            | ("POST", "/admin/api/config/dry-run") => {
                match self.validate_settings_patch(body) {
                    Ok(changed) => GatewayResponse::json(200, &json!({
                        "valid": true, "would_change": changed})),
                    Err(e) => GatewayResponse::json(200, &json!({
                        "valid": false, "error": e})),
                }
            }
            ("POST", "/admin/api/config/diff") => {
                match self.validate_settings_patch(body) {
                    Ok(changed) => GatewayResponse::json(200, &json!({
                        "changed_fields": changed,
                        "current": self.admin_settings_json(),
                        "proposed": body,
                    })),
                    Err(e) => Self::admin_error(e),
                }
            }
            ("GET", "/admin/api/config-history") => {
                let rows: Vec<Value> = self.config_history.lock().unwrap()
                    .iter().cloned().collect();
                GatewayResponse::json(200, &json!({"data": rows}))
            }
            ("GET", "/admin/api/events") | ("GET", "/admin/api/activity") => {
                let since = query_param("since")
                    .and_then(|v| v.parse::<u64>().ok())
                    .or_else(|| body["since"].as_u64())
                    .unwrap_or(0);
                let limit = query_param("limit")
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(100)
                    .min(512);
                let events = self.events.lock().unwrap().list(since, limit);
                GatewayResponse::json(200, &json!({
                    "data": events,
                    "in_flight": self.metrics.lock().unwrap().in_flight,
                    "draining": self.is_draining(),
                }))
            }
            ("POST", "/admin/api/route-preview") => {
                let model = body["model"].as_str().unwrap_or("");
                if model.is_empty() {
                    return Self::admin_error(
                        "route-preview requires {\"model\": …}".into());
                }
                GatewayResponse::json(200, &self.route_preview(
                    model, body["session_id"].as_str()))
            }
            ("GET", "/admin/api/metrics.json") => {
                GatewayResponse::json(200, &json!({
                    "metrics": self.metrics.lock().unwrap().snapshot(now_ms()),
                    "routing": self.routing_snapshot(),
                    "wave18": self.wave18_state_json(),
                    "wave19": self.wave19_state_json(),
                }))
            }
            ("GET", "/admin/api/otlp/metrics") => {
                let instance = self.ha.lock().unwrap().instance_id.clone();
                GatewayResponse::json(200, &self.metrics.lock().unwrap()
                    .otlp_json(now_ms(), &instance))
            }
            ("GET", "/admin/api/grafana-dashboard") => {
                GatewayResponse::json(200, &wave18::grafana_dashboard())
            }
            ("GET", "/admin/api/prometheus-alerts") => GatewayResponse {
                status: 200,
                content_type: "text/yaml; charset=utf-8".into(),
                headers: Vec::new(),
                body: wave18::prometheus_alerts(),
                body_bytes: None,
            },
            ("GET", "/admin/api/ha") => {
                let in_flight = self.metrics.lock().unwrap().in_flight;
                GatewayResponse::json(200, &self.ha.lock().unwrap()
                    .snapshot(now_ms(), in_flight))
            }
            ("POST", "/admin/api/drain") => {
                let draining = body["draining"].as_bool().unwrap_or(true);
                self.set_draining(draining, body["reason"].as_str());
                let in_flight = self.metrics.lock().unwrap().in_flight;
                GatewayResponse::json(200, &self.ha.lock().unwrap()
                    .snapshot(now_ms(), in_flight))
            }
            ("GET", "/admin/api/ha/export") => {
                GatewayResponse::json(200, &self.ha_export())
            }
            ("POST", "/admin/api/ha/import") => {
                match self.ha_import(body.get("state").unwrap_or(body)) {
                    Ok(result) => GatewayResponse::json(200, &result),
                    Err(e) => Self::admin_error(e),
                }
            }
            ("GET", "/admin/api/backup") => {
                GatewayResponse::json(200, &self.backup_json())
            }
            ("POST", "/admin/api/restore") => {
                match self.restore_json(body.get("backup").unwrap_or(body)) {
                    Ok(result) => GatewayResponse::json(200, &result),
                    Err(e) => Self::admin_error(e),
                }
            }
            ("GET", "/admin/api/usage-identities") => {
                let snapshot = self.routing_snapshot();
                GatewayResponse::json(200, &json!({
                    "providers": snapshot["providers"],
                    "virtual_keys_configured": self.virtual_keys.is_some(),
                }))
            }
            _ => Self::admin_error(format!("no route {method} {path}")),
        }
    }

    /// Method/path HTTP dispatch for the servers (`unified`,
    /// `gateway-serve`): one entry point so every route gets the
    /// same auth/admission. Buffered form — a `stream: true` chat
    /// reply is a complete SSE body; servers that pump frames live
    /// keep using [`Gateway::handle_streaming`] for chat and this
    /// for everything else. The credential comes from
    /// `Authorization: Bearer …` / `x-api-key` in `headers`.
    ///
    /// Wave 16 routes: `POST /v1/responses`,
    /// `POST /v1/messages/count_tokens`, `GET /v1/models/{id}`, plus
    /// trailing-slash tolerance and no-`/v1` aliases (`/models`,
    /// `/chat/completions`, `/messages`, `/embeddings`, `/responses`)
    /// for clients whose configured base URL already carries `/v1`
    /// or omits it — the two most common SDK misconfigurations.
    pub fn handle_http(
        &self,
        method: &str,
        path: &str,
        headers: &[(String, String)],
        body: &Value,
    ) -> GatewayResponse {
        // Wave 18 metrics wrapper: in-flight gauge, per-route
        // counters and latency histogram around the one dispatcher.
        let started = Instant::now();
        let started_ms = now_ms();
        self.metrics.lock().unwrap().in_flight += 1;
        self.ha.lock().unwrap().heartbeat_at_ms = started_ms;
        // Wave 20 runtime policy: maintenance / global RPM /
        // transforms / default cache control on data-plane routes.
        let mut resp = match self.prepare_runtime(method, path, headers, body) {
            Ok((headers2, body2)) => {
                self.handle_http_inner(method, path, &headers2, &body2)
            }
            Err(resp) => resp,
        };
        for (name, value) in self.runtime_options.lock().unwrap()
            .response_headers.clone()
        {
            if !resp.headers.iter().any(|(n, _)| n.eq_ignore_ascii_case(&name)) {
                resp.headers.push((name, value));
            }
        }
        let provider = resp.headers.iter()
            .find(|(n, _)| n.eq_ignore_ascii_case("x-provider"))
            .map(|(_, v)| v.clone());
        let latency_ms = started.elapsed().as_secs_f64() * 1000.0;
        {
            let mut metrics = self.metrics.lock().unwrap();
            metrics.in_flight -= 1;
            metrics.record_request(
                Self::route_label(path),
                resp.status,
                provider.as_deref(),
                latency_ms,
            );
        }
        // Wave 19 request inspector + trace span (bounded labels
        // only: route template, model name, provider id, status;
        // never bodies, prompts or keys) and traceparent echo.
        let trace = headers.iter()
            .find(|(n, _)| n.eq_ignore_ascii_case("traceparent"))
            .and_then(|(_, v)| wave19::TraceContext::parse(v))
            .unwrap_or_else(wave19::TraceContext::new_root);
        let request_id = {
            let mut inspector = self.inspector.lock().unwrap();
            let id = inspector.next_id();
            inspector.push(wave19::InspectorEntry {
                id: id.clone(),
                at_ms: started_ms,
                method: method.to_string(),
                route: Self::route_label(path).to_string(),
                path_template: Self::path_template(path),
                status: resp.status,
                latency_ms,
                provider: provider.clone(),
                model: body["model"].as_str()
                    .map(|m| wave19::bounded_label(m, 128)),
                trace_id: Some(trace.trace_id.clone()),
                request_id: id.clone(),
            });
            id
        };
        self.spans.lock().unwrap().push(wave19::SpanRecord {
            trace_id: trace.trace_id.clone(),
            span_id: trace.child().span_id,
            parent_span_id: Some(trace.span_id.clone()),
            name: format!("{} {}", method, Self::route_label(path)),
            start_ms: started_ms,
            end_ms: now_ms(),
            status: resp.status,
            attributes: json!({
                "http.route": Self::path_template(path),
                "http.status_code": resp.status as i64,
                "provider": provider,
                "request_id": request_id,
            }),
        });
        if !resp.headers.iter().any(|(n, _)| n.eq_ignore_ascii_case("traceparent")) {
            resp.headers.push(("traceparent".into(), trace.header()));
        }
        if !resp.headers.iter().any(|(n, _)| n.eq_ignore_ascii_case("x-request-id")) {
            resp.headers.push(("x-request-id".into(), request_id));
        }
        resp
    }

    /// Bounded path template for inspector/spans (ids collapsed).
    fn path_template(path: &str) -> String {
        let path = path.split('?').next().unwrap_or(path);
        for (prefix, template) in [
            ("/v1/models/", "/v1/models/{id}"),
            ("/models/", "/models/{id}"),
            ("/v1beta/models/", "/v1beta/models/{model}"),
            ("/admin/api/providers/", "/admin/api/providers/{id}"),
            ("/admin/api/inspector/", "/admin/api/inspector/{id}"),
            ("/admin/virtual-keys/", "/admin/virtual-keys/{id}"),
        ] {
            if path.starts_with(prefix) {
                return template.to_string();
            }
        }
        wave19::bounded_label(path, 128)
    }

    /// Wave 20 runtime policy gate/transform for data-plane
    /// routes. Non-data-plane routes pass through unchanged.
    fn prepare_runtime(
        &self,
        method: &str,
        path: &str,
        headers: &[(String, String)],
        body: &Value,
    ) -> Result<(Vec<(String, String)>, Value), GatewayResponse> {
        let clean = path.split('?').next().unwrap_or(path).trim_end_matches('/');
        let protocol = match (method, clean) {
            ("POST", "/v1/chat/completions") | ("POST", "/chat/completions") => "openai",
            ("POST", "/v1/messages") | ("POST", "/messages") => "anthropic",
            ("POST", "/v1/responses") | ("POST", "/responses") => "responses",
            ("POST", "/v1/embeddings") | ("POST", "/embeddings") => "embeddings",
            _ => return Ok((headers.to_vec(), body.clone())),
        };
        let opts = self.runtime_options.lock().unwrap().clone();
        if opts.maintenance {
            let mut e = GatewayError::new(
                ErrorKind::Overloaded,
                opts.maintenance_message.clone()
                    .unwrap_or_else(|| "gateway is in maintenance mode".into()),
            );
            e.code = Some("maintenance".into());
            let dialect = if protocol == "anthropic" { "anthropic" } else { "openai" };
            return Err(GatewayResponse::error(dialect, &e));
        }
        if let Some(rpm) = opts.global_rpm {
            let minute = now_ms() / 60_000;
            let mut window = self.global_quota_window.lock().unwrap();
            if window.0 != minute {
                *window = (minute, 0);
            }
            window.1 += 1;
            if window.1 > rpm {
                let mut e = GatewayError::new(
                    ErrorKind::RateLimited,
                    "global gateway requests-per-minute cap reached",
                );
                e.code = Some("global_rpm_exceeded".into());
                e.retry_after_secs = Some(60 - (now_ms() / 1000) % 60);
                let dialect = if protocol == "anthropic" { "anthropic" } else { "openai" };
                return Err(GatewayResponse::error(dialect, &e));
            }
        }
        let (transformed, _applied) = opts.apply_body(protocol, body).map_err(|msg| {
            let mut e = GatewayError::new(ErrorKind::Permission, msg);
            e.code = Some("gateway_policy".into());
            let dialect = if protocol == "anthropic" { "anthropic" } else { "openai" };
            GatewayResponse::error(dialect, &e)
        })?;
        let mut headers2 = headers.to_vec();
        if let Some(control) = &opts.default_cache_control {
            if !headers2.iter().any(|(n, _)| {
                n.eq_ignore_ascii_case("x-unified-cache-control")
                    || n.eq_ignore_ascii_case("cache-control")
            }) {
                headers2.push(("x-unified-cache-control".into(), control.clone()));
            }
        }
        Ok((headers2, transformed))
    }

    /// Bounded route label for metrics (fixed set, never raw path).
    fn route_label(path: &str) -> &'static str {
        let path = path.split('?').next().unwrap_or(path);
        match path {
            "/v1/chat/completions" | "/chat/completions" => "chat",
            "/v1/messages" | "/messages" => "messages",
            "/v1/responses" | "/responses" => "responses",
            "/v1/embeddings" | "/embeddings" => "embeddings",
            "/v1/models" | "/models" => "models",
            "/healthz" | "/readyz" | "/health" | "/v1/health" => "health",
            "/metrics" => "metrics",
            _ if path.starts_with("/v1beta/") => "gemini",
            _ if path.starts_with("/admin/") => "admin",
            _ if path.starts_with("/auth/") => "auth",
            _ if path.starts_with("/v1/images/")
                || path.starts_with("/v1/audio/")
                || path == "/v1/rerank"
                || path == "/v1/moderations"
                || path == "/v1/completions" => "media",
            _ if path.starts_with("/v1/models/") => "models",
            _ => "other",
        }
    }

    /// Raw-body HTTP dispatch for servers: media paths accept
    /// multipart/binary bodies verbatim; every other route parses
    /// JSON and delegates to [`Gateway::handle_http`]. Malformed
    /// JSON on a JSON route is a 400, never an empty body.
    pub fn handle_http_raw(
        &self,
        method: &str,
        path: &str,
        headers: &[(String, String)],
        content_type: Option<&str>,
        raw: &[u8],
    ) -> GatewayResponse {
        let clean = path.split('?').next().unwrap_or(path)
            .trim_end_matches('/');
        let is_media = method == "POST" && matches!(clean,
            "/v1/rerank" | "/v1/images/generations" | "/v1/images/edits"
            | "/v1/images/variations" | "/v1/audio/speech"
            | "/v1/audio/transcriptions" | "/v1/audio/translations"
            | "/v1/moderations" | "/v1/completions");
        if is_media {
            let started = Instant::now();
            self.metrics.lock().unwrap().in_flight += 1;
            let api_key = api_key_from_headers(headers);
            let resp = self.media_passthrough_raw(
                clean, content_type, raw, headers, api_key.as_deref());
            let provider = resp.headers.iter()
                .find(|(n, _)| n.eq_ignore_ascii_case("x-provider"))
                .map(|(_, v)| v.clone());
            let mut metrics = self.metrics.lock().unwrap();
            metrics.in_flight -= 1;
            metrics.record_request(
                "media", resp.status, provider.as_deref(),
                started.elapsed().as_secs_f64() * 1000.0);
            return resp;
        }
        // Invalid-JSON errors render in the route's own protocol
        // shape (Anthropic clients must not get an OpenAI error
        // envelope, Gemini clients a Google one), and a data-plane
        // POST with an empty or non-object body is a 400 here
        // rather than a downstream "model is required" guess.
        let data_plane_post = method == "POST"
            && matches!(clean,
                "/v1/chat/completions" | "/chat/completions"
                | "/v1/messages" | "/messages"
                | "/v1/messages/count_tokens" | "/messages/count_tokens"
                | "/v1/responses" | "/responses"
                | "/v1/embeddings" | "/embeddings")
            || (method == "POST" && clean.starts_with("/v1beta/models/"));
        let invalid_body = |message: String| -> GatewayResponse {
            let err = GatewayError::invalid("body", message);
            if clean.starts_with("/v1beta/") {
                GatewayResponse::json(
                    400,
                    &ingress_extras::gemini_error(400, &err.message),
                )
            } else if matches!(clean,
                "/v1/messages" | "/messages"
                | "/v1/messages/count_tokens" | "/messages/count_tokens")
            {
                GatewayResponse::error("anthropic", &err)
            } else {
                GatewayResponse::error("openai", &err)
            }
        };
        if raw.iter().all(|b| b.is_ascii_whitespace()) {
            if data_plane_post {
                return invalid_body(
                    "request body is empty; a JSON object is required".into(),
                );
            }
            return self.handle_http(method, path, headers, &json!({}));
        }
        match serde_json::from_slice::<Value>(raw) {
            Ok(body) => {
                if data_plane_post && !body.is_object() {
                    return invalid_body(
                        "request body must be a JSON object".into(),
                    );
                }
                self.handle_http(method, path, headers, &body)
            }
            Err(e) => invalid_body(format!("request body is not valid JSON: {e}")),
        }
    }

    fn handle_http_inner(
        &self,
        method: &str,
        path: &str,
        headers: &[(String, String)],
        body: &Value,
    ) -> GatewayResponse {
        let query = path.split_once('?').map(|(_, q)| q).unwrap_or("");
        let raw_path = path.split('?').next().unwrap_or(path);
        let path = if raw_path.len() > 1 {
            raw_path.trim_end_matches('/')
        } else {
            raw_path
        };
        let api_key = api_key_from_headers(headers);
        match (method, path) {
            ("GET", "/health") | ("GET", "/v1/health") => GatewayResponse::json(
                200, &json!({"ok": true, "tool": "unified-gateway"})),
            ("GET", "/v1/models") | ("GET", "/models") => {
                match self.models_visible(api_key.as_deref()) {
                    Ok(models) => GatewayResponse::json(200, &models),
                    Err(resp) => resp,
                }
            }
            ("POST", "/v1/chat/completions") | ("POST", "/chat/completions") => {
                self.handle_with_headers("openai", body, api_key.as_deref(), headers)
            }
            ("POST", "/v1/messages") | ("POST", "/messages") => {
                self.handle_with_headers("anthropic", body, api_key.as_deref(), headers)
            }
            ("POST", "/v1/messages/count_tokens")
            | ("POST", "/messages/count_tokens") => {
                self.count_tokens(body, api_key.as_deref())
            }
            ("POST", "/v1/responses") | ("POST", "/responses") => {
                self.responses(body, api_key.as_deref(), headers)
            }
            ("POST", "/v1/embeddings") | ("POST", "/embeddings") => {
                self.embeddings(body, api_key.as_deref())
            }
            ("POST", "/v1/rerank") | ("POST", "/v1/images/generations")
            | ("POST", "/v1/images/edits") | ("POST", "/v1/images/variations")
            | ("POST", "/v1/audio/speech") | ("POST", "/v1/audio/transcriptions")
            | ("POST", "/v1/audio/translations")
            | ("POST", "/v1/moderations") | ("POST", "/v1/completions") => {
                self.media_passthrough_raw(
                    path, Some("application/json"),
                    body.to_string().as_bytes(), headers, api_key.as_deref())
            }
            ("GET", _) if path.starts_with("/v1/models/") => {
                let model = percent_decode(&path["/v1/models/".len()..]);
                self.model_retrieve(&model, api_key.as_deref())
            }
            ("GET", _) if path.starts_with("/models/") => {
                let model = percent_decode(&path["/models/".len()..]);
                self.model_retrieve(&model, api_key.as_deref())
            }
            // Wave 17 traceability fills (original NexaRoute surfaces):
            ("GET", "/healthz") => GatewayResponse::json(
                200, &json!({"ok": true, "tool": "unified-gateway"})),
            ("GET", "/readyz") => {
                let enabled = self.effective_providers().iter().filter(|p| p.enabled).count();
                let draining = self.is_draining();
                let ready = enabled > 0 && !draining;
                GatewayResponse::json(
                    if ready { 200 } else { 503 },
                    &json!({"ready": ready, "providers_enabled": enabled,
                            "draining": draining,
                            "instance_id": self.ha.lock().unwrap().instance_id}),
                )
            }
            ("GET", "/metrics") => {
                // Metrics name providers/models/counters: when
                // admin auth is configured it is required here
                // too (a scraper presents the admin token). With
                // no admin auth configured the standalone server
                // restricts this route to loopback peers; library
                // embedders must do the same or configure a token.
                if self.admin_token.is_some()
                    || self.oidc.lock().unwrap().is_some()
                {
                    if let Err(resp) = self.check_admin(method, headers) {
                        return resp;
                    }
                }
                GatewayResponse {
                    status: 200,
                    content_type: "text/plain; version=0.0.4; charset=utf-8".into(),
                    headers: Vec::new(),
                    body: ingress_extras::prometheus_metrics(
                        &self.routing_snapshot())
                        + &self.metrics.lock().unwrap().prometheus(now_ms()),
                    body_bytes: None,
                }
            }
            ("GET", "/v1beta/models") => {
                match self.models_visible(api_key.as_deref()) {
                    Ok(models) => GatewayResponse::json(
                        200, &ingress_extras::gemini_models(&models)),
                    Err(resp) => {
                        let message = serde_json::from_str::<Value>(&resp.body)
                            .ok()
                            .and_then(|v| {
                                v["error"]["message"].as_str().map(str::to_string)
                            })
                            .unwrap_or_else(|| "gateway error".to_string());
                        let mut out = GatewayResponse::json(
                            resp.status,
                            &ingress_extras::gemini_error(resp.status, &message),
                        );
                        out.headers = resp.headers;
                        out
                    }
                }
            }
            ("POST", _) if path.starts_with("/v1beta/models/") => {
                let rest = percent_decode(&path["/v1beta/models/".len()..]);
                let (model, stream) = if let Some(m) = rest.strip_suffix(":streamGenerateContent") {
                    (m.to_string(), true)
                } else if let Some(m) = rest.strip_suffix(":generateContent") {
                    (m.to_string(), false)
                } else {
                    return GatewayResponse::json(404, &ingress_extras::gemini_error(
                        404, "expected /v1beta/models/{model}:generateContent"));
                };
                let model = model.strip_prefix("models/").unwrap_or(&model).to_string();
                self.gemini_generate(&model, stream, body, headers)
            }
            ("GET", "/v1/capabilities") | ("GET", "/capabilities") => {
                let preset_count = ingress_extras::provider_presets()["data"]
                    .as_array().map(|r| r.len()).unwrap_or(0);
                let inv = options::inventory(preset_count);
                GatewayResponse::json(200, &json!({
                    "object": "capabilities",
                    "protocols": ["openai_chat", "anthropic_messages",
                        "openai_responses", "gemini_generate", "embeddings",
                        "media_passthrough"],
                    "provider_kinds": ["openai", "openai-responses", "anthropic",
                        "gemini", "azure-openai", "ollama", "bedrock", "vertex",
                        "opencode-console", "opencode-go", "echo", "website"],
                    "routing_strategies": ["strict_priority", "weighted",
                        "p2c_peak_ewma", "least_busy", "cost_aware"],
                    "provider_presets": preset_count,
                    "options_count": inv["count"],
                    "options_by_category": inv["by_category"],
                    "providers_enabled": self.effective_providers().iter()
                        .filter(|p| p.enabled).count(),
                    "maintenance": self.runtime_options.lock().unwrap().maintenance,
                }))
            }
            ("GET", "/auth/oidc/login") => self.oidc_login(),
            ("GET", "/auth/oidc/callback") => self.oidc_callback(query),
            ("POST", "/auth/logout") | ("POST", "/auth/oidc/logout") => {
                self.oidc_logout(headers)
            }
            ("GET", "/auth/me") => {
                match self.check_admin(method, headers) {
                    Ok(identity) => GatewayResponse::json(200, &json!({
                        "actor": identity.actor,
                        "role": identity.role.as_str(),
                        "via": identity.via,
                    })),
                    Err(resp) => resp,
                }
            }
            ("GET", "/admin/api/provider-presets")
            | ("GET", "/admin/provider-presets") => {
                if let Err(resp) = self.check_admin(method, headers) {
                    return resp;
                }
                GatewayResponse::json(200, &ingress_extras::provider_presets())
            }
            ("GET", "/admin/api/snapshot") | ("GET", "/admin/api/health") => {
                if let Err(resp) = self.check_admin(method, headers) {
                    return resp;
                }
                GatewayResponse::json(200, &self.routing_snapshot())
            }
            _ if path.starts_with("/admin/api/") => {
                let identity = match self.check_admin(method, headers) {
                    Ok(identity) => identity,
                    Err(resp) => return resp,
                };
                let resp = self.handle_admin_api(method, path, query, body, &identity);
                if !matches!(method, "GET" | "HEAD" | "OPTIONS") {
                    self.audit(
                        &identity.actor,
                        &format!("admin {method} {}", Self::path_template(path)),
                        &format!("status={} via={}", resp.status, identity.via),
                    );
                }
                resp
            }
            _ if path.starts_with("/admin/virtual-keys") => {
                let identity = match self.check_admin(method, headers) {
                    Ok(identity) => identity,
                    Err(resp) => return resp,
                };
                let resp = self.handle_admin_virtual_keys(method, path, body);
                if !matches!(method, "GET" | "HEAD" | "OPTIONS") {
                    self.audit(
                        &identity.actor,
                        &format!("admin {method} {}", Self::path_template(path)),
                        &format!("status={} via={}", resp.status, identity.via),
                    );
                }
                resp
            }
            _ => {
                let mut e = GatewayError::new(ErrorKind::ModelNotFound,
                    format!("no route {method} {path}"));
                e.code = Some("not_found".into());
                GatewayResponse::error("openai", &e)
            }
        }
    }

}

/// Percent-decode a path remainder (model ids with `/` or `:`
/// arrive encoded from some SDKs); invalid sequences pass through.
fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && (bytes[i + 1] as char).is_ascii_hexdigit()
            && (bytes[i + 2] as char).is_ascii_hexdigit()
        {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("0");
            out.push(u8::from_str_radix(hex, 16).unwrap_or(b'%'));
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Render a normalized reply as an OpenAI SSE stream, including
/// `reasoning_content` and `refusal` deltas (which
/// `streaming::openai_stream_full` does not carry).
fn openai_outcome_stream(
    resp: &NormalizedResponse,
    created: u64,
    include_usage: bool,
) -> String {
    let (id, model) = (resp.id.as_str(), resp.model.as_str());
    let mut out = streaming::openai_sse_chunk(id, model, created, true, None, None);
    if let Some(reasoning) = resp.reasoning.as_deref().filter(|r| !r.is_empty()) {
        for piece in streaming::chunk_text(reasoning, 24) {
            out.push_str(&streaming::sse_event(
                None,
                &streaming::openai_reasoning_chunk(id, model, created, &piece),
            ));
        }
    }
    for piece in streaming::chunk_text(&resp.text, 24) {
        out.push_str(&streaming::openai_sse_chunk(
            id, model, created, false, Some(&piece), None));
    }
    if let Some(refusal) = resp.refusal.as_deref().filter(|r| !r.is_empty()) {
        for piece in streaming::chunk_text(refusal, 24) {
            out.push_str(&streaming::sse_event(None, &json!({
                "id": id, "object": "chat.completion.chunk",
                "created": created, "model": model,
                "choices": [{
                    "index": 0, "delta": {"refusal": piece},
                    "logprobs": null, "finish_reason": null,
                }],
            })));
        }
    }
    for (index, call) in resp.tool_calls.iter().enumerate() {
        out.push_str(&streaming::sse_event(
            None,
            &streaming::openai_tool_call_chunk(
                id, model, created, index, Some(&call.id), Some(&call.name), ""),
        ));
        for fragment in streaming::chunk_text(&call.arguments_string(), 24) {
            out.push_str(&streaming::sse_event(
                None,
                &streaming::openai_tool_call_chunk(
                    id, model, created, index, None, None, &fragment),
            ));
        }
    }
    out.push_str(&streaming::openai_sse_chunk(
        id, model, created, false, None, Some(resp.stop.to_openai())));
    if include_usage {
        if let Some(usage) = resp.usage {
            out.push_str(&streaming::sse_event(
                None, &streaming::openai_usage_chunk(id, model, created, usage)));
        }
    }
    out.push_str(streaming::sse_done());
    out
}

/// Render a normalized reply as an Anthropic SSE stream, including
/// signed thinking blocks verbatim (start + thinking/signature
/// deltas) and the matched stop sequence. Unsigned reasoning is
/// not fabricated into a thinking block; a refusal renders as
/// text with `stop_reason: "refusal"`.
fn anthropic_outcome_stream(resp: &NormalizedResponse) -> String {
    let usage = resp.usage.unwrap_or_default();
    let mut out = String::new();
    out.push_str(&streaming::sse_event(
        Some("message_start"),
        &streaming::anthropic_message_start(&resp.id, &resp.model, usage.uncached_prompt_tokens()),
    ));
    let mut index = 0usize;
    for block in &resp.thinking {
        let kind = block["type"].as_str().unwrap_or("thinking");
        let start_block = if kind == "redacted_thinking" {
            json!({"type": "redacted_thinking", "data": block["data"]})
        } else {
            json!({"type": "thinking", "thinking": ""})
        };
        out.push_str(&streaming::sse_event(Some("content_block_start"), &json!({
            "type": "content_block_start", "index": index,
            "content_block": start_block,
        })));
        if kind != "redacted_thinking" {
            if let Some(text) = block["thinking"].as_str().filter(|t| !t.is_empty()) {
                for piece in streaming::chunk_text(text, 24) {
                    out.push_str(&streaming::sse_event(
                        Some("content_block_delta"), &json!({
                            "type": "content_block_delta", "index": index,
                            "delta": {"type": "thinking_delta", "thinking": piece},
                        })));
                }
            }
            if let Some(sig) = block["signature"].as_str().filter(|s| !s.is_empty()) {
                out.push_str(&streaming::sse_event(
                    Some("content_block_delta"), &json!({
                        "type": "content_block_delta", "index": index,
                        "delta": {"type": "signature_delta", "signature": sig},
                    })));
            }
        }
        out.push_str(&streaming::sse_event(
            Some("content_block_stop"),
            &streaming::anthropic_content_block_stop(index),
        ));
        index += 1;
    }
    // Refusal has no Anthropic block: render as text, never drop it.
    let text = if resp.text.is_empty() {
        resp.refusal.clone().unwrap_or_default()
    } else {
        resp.text.clone()
    };
    if !text.is_empty() || resp.tool_calls.is_empty() {
        out.push_str(&streaming::sse_event(
            Some("content_block_start"),
            &streaming::anthropic_content_block_start(index),
        ));
        for piece in streaming::chunk_text(&text, 24) {
            out.push_str(&streaming::sse_event(
                Some("content_block_delta"),
                &streaming::anthropic_text_delta(index, &piece),
            ));
        }
        out.push_str(&streaming::sse_event(
            Some("content_block_stop"),
            &streaming::anthropic_content_block_stop(index),
        ));
        index += 1;
    }
    for call in &resp.tool_calls {
        out.push_str(&streaming::sse_event(
            Some("content_block_start"),
            &streaming::anthropic_tool_block_start(index, call),
        ));
        for fragment in streaming::chunk_text(&call.arguments_string(), 24) {
            out.push_str(&streaming::sse_event(
                Some("content_block_delta"),
                &streaming::anthropic_input_json_delta(index, &fragment),
            ));
        }
        out.push_str(&streaming::sse_event(
            Some("content_block_stop"),
            &streaming::anthropic_content_block_stop(index),
        ));
        index += 1;
    }
    out.push_str(&streaming::sse_event(
        Some("message_delta"),
        &streaming::anthropic_message_delta_full(&resp.stop, usage.completion_tokens),
    ));
    out.push_str(&streaming::sse_event(
        Some("message_stop"),
        &streaming::anthropic_message_stop(),
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn echo_body() -> Value {
        json!({"model":"echo-1","messages":[{"role":"user","content":"salam"}]})
    }

    #[test]
    fn echo_roundtrip_openai_and_anthropic() {
        let gw = Gateway::new(Config::default());
        let (s, v) = gw.openai_chat(&echo_body());
        assert_eq!(s, 200);
        assert!(v["choices"][0]["message"]["content"].as_str().unwrap().contains("salam"));
        assert_eq!(v["choices"][0]["finish_reason"], "stop");
        assert!(v["usage"]["total_tokens"].as_u64().unwrap() > 0);
        assert!(v["created"].as_u64().unwrap() > 0);
        let (s, v) = gw.anthropic_messages(
            &json!({"model":"echo-1","messages":[{"role":"user","content":"hi"}]}),
        );
        assert_eq!(s, 200);
        assert!(v["content"][0]["text"].as_str().unwrap().contains("hi"));
        assert_eq!(v["stop_reason"], "end_turn");
        assert_eq!(v["stop_sequence"], Value::Null);
        assert!(v["usage"]["output_tokens"].as_u64().unwrap() > 0);
    }

    #[test]
    fn unknown_model_is_structured_404() {
        let gw = Gateway::new(Config::default());
        let (s, v) = gw.openai_chat(&json!({"model":"nope","messages":[{"role":"user","content":"x"}]}));
        assert_eq!(s, 404);
        assert_eq!(v["error"]["code"], "model_not_found");
        assert_eq!(v["error"]["param"], "model");
        let (s, v) = gw.anthropic_messages(
            &json!({"model":"nope","messages":[{"role":"user","content":"x"}]}),
        );
        assert_eq!(s, 404);
        assert_eq!(v["type"], "error");
        assert_eq!(v["error"]["type"], "not_found_error");
    }

    #[test]
    fn validation_errors_are_400_with_param() {
        let gw = Gateway::new(Config::default());
        let (s, v) = gw.openai_chat(&json!({"messages":[]}));
        assert_eq!(s, 400);
        assert_eq!(v["error"]["param"], "model");
        let (s, v) = gw.openai_chat(&json!({"model":"echo-1","messages":[]}));
        assert_eq!(s, 400);
        assert_eq!(v["error"]["param"], "messages");
        let (s, v) = gw.anthropic_messages(
            &json!({"model":"echo-1","temperature":1.5,
                    "messages":[{"role":"user","content":"x"}]}),
        );
        assert_eq!(s, 400);
        assert_eq!(v["error"]["type"], "invalid_request_error");
    }

    #[test]
    fn openai_tool_call_roundtrip_via_echo() {
        let gw = Gateway::new(Config::default());
        let tools = json!([{"type":"function","function":{
            "name":"get_weather","description":"w",
            "parameters":{"type":"object","properties":{"city":{"type":"string"}}}}}]);
        let (s, v) = gw.openai_chat(&json!({
            "model":"echo-1","tools":tools,"tool_choice":"required",
            "messages":[{"role":"user","content":"{\"city\":\"Kabul\"}"}]
        }));
        assert_eq!(s, 200, "{v}");
        assert_eq!(v["choices"][0]["finish_reason"], "tool_calls");
        assert_eq!(v["choices"][0]["message"]["content"], Value::Null);
        let call = &v["choices"][0]["message"]["tool_calls"][0];
        assert_eq!(call["function"]["name"], "get_weather");
        assert_eq!(call["function"]["arguments"], "{\"city\":\"Kabul\"}");
        let call_id = call["id"].as_str().unwrap().to_string();
        // Client executes the tool and returns the result.
        let (s, v) = gw.openai_chat(&json!({
            "model":"echo-1","tools":tools,
            "messages":[
                {"role":"user","content":"weather?"},
                {"role":"assistant","content":null,"tool_calls":[call]},
                {"role":"tool","tool_call_id":call_id,"content":"sunny 20C"}]
        }));
        assert_eq!(s, 200, "{v}");
        assert_eq!(v["choices"][0]["finish_reason"], "stop");
        assert!(v["choices"][0]["message"]["content"].as_str().unwrap().contains("sunny 20C"));
    }

    #[test]
    fn anthropic_tool_use_roundtrip_via_echo() {
        let gw = Gateway::new(Config::default());
        let tools = json!([{"name":"get_weather","description":"w",
            "input_schema":{"type":"object","properties":{"city":{"type":"string"}}}}]);
        let (s, v) = gw.anthropic_messages(&json!({
            "model":"echo-1","max_tokens":100,"tools":tools,
            "tool_choice":{"type":"tool","name":"get_weather"},
            "messages":[{"role":"user","content":"{\"city\":\"Herat\"}"}]
        }));
        assert_eq!(s, 200, "{v}");
        assert_eq!(v["stop_reason"], "tool_use");
        assert_eq!(v["content"][0]["type"], "tool_use");
        assert_eq!(v["content"][0]["input"]["city"], "Herat");
        let id = v["content"][0]["id"].as_str().unwrap().to_string();
        let (s, v) = gw.anthropic_messages(&json!({
            "model":"echo-1","max_tokens":100,"tools":tools,
            "messages":[
                {"role":"user","content":"weather?"},
                {"role":"assistant","content":[
                    {"type":"tool_use","id":id,"name":"get_weather","input":{"city":"Herat"}}]},
                {"role":"user","content":[
                    {"type":"tool_result","tool_use_id":id,"content":"rain"}]}]
        }));
        assert_eq!(s, 200, "{v}");
        assert_eq!(v["stop_reason"], "end_turn");
        assert!(v["content"][0]["text"].as_str().unwrap().contains("rain"));
    }

    #[test]
    fn unknown_tool_choice_name_is_400() {
        let gw = Gateway::new(Config::default());
        let (s, v) = gw.openai_chat(&json!({
            "model":"echo-1",
            "tools":[{"type":"function","function":{"name":"a"}}],
            "tool_choice":{"type":"function","function":{"name":"b"}},
            "messages":[{"role":"user","content":"x"}]
        }));
        assert_eq!(s, 400);
        assert_eq!(v["error"]["param"], "tool_choice");
    }

    #[test]
    fn streaming_openai_via_handle() {
        let gw = Gateway::new(Config::default());
        let mut body = echo_body();
        body["stream"] = json!(true);
        let resp = gw.handle("openai", &body, None);
        assert_eq!(resp.status, 200);
        assert_eq!(resp.content_type, "text/event-stream");
        assert!(resp.body.contains("\"object\":\"chat.completion.chunk\""));
        assert!(resp.body.contains("\"finish_reason\":\"stop\""));
        assert!(resp.body.ends_with("data: [DONE]\n\n"));
        assert!(!resp.body.contains("\"usage\"")); // not requested
        body["stream_options"] = json!({"include_usage": true});
        let resp = gw.handle("openai", &body, None);
        assert!(resp.body.contains("\"usage\""));
        assert!(resp.body.contains("\"choices\":[]"));
    }

    #[test]
    fn streaming_anthropic_via_handle() {
        let gw = Gateway::new(Config::default());
        let resp = gw.handle(
            "anthropic",
            &json!({"model":"echo-1","max_tokens":50,"stream":true,
                    "messages":[{"role":"user","content":"salam"}]}),
            None,
        );
        assert_eq!(resp.status, 200);
        assert_eq!(resp.content_type, "text/event-stream");
        for event in ["message_start", "content_block_start", "content_block_delta",
                      "content_block_stop", "message_delta", "message_stop"] {
            assert!(resp.body.contains(&format!("event: {event}")), "missing {event}");
        }
        assert!(resp.body.contains("\"stop_reason\":\"end_turn\""));
    }

    #[test]
    fn streaming_error_is_json_not_sse() {
        let gw = Gateway::new(Config::default());
        let resp = gw.handle(
            "openai",
            &json!({"model":"nope","stream":true,
                    "messages":[{"role":"user","content":"x"}]}),
            None,
        );
        assert_eq!(resp.status, 404);
        assert_eq!(resp.content_type, "application/json");
        assert!(resp.body.contains("model_not_found"));
    }

    #[test]
    fn per_key_rate_limit_429_with_retry_after() {
        let gw = Gateway::new(Config::default())
            .with_rate_limits(BucketConfig::new(2, 0.01), BucketConfig::disabled());
        assert_eq!(gw.openai_chat_keyed(&echo_body(), Some("k1")).0, 200);
        assert_eq!(gw.openai_chat_keyed(&echo_body(), Some("k1")).0, 200);
        let resp = gw.handle("openai", &echo_body(), Some("k1"));
        assert_eq!(resp.status, 429);
        assert!(resp.body.contains("rate_limit_error"));
        assert!(resp.headers.iter().any(|(k, v)| k == "Retry-After" && v != "0"));
        // A different key is unaffected; Anthropic shape too.
        assert_eq!(gw.openai_chat_keyed(&echo_body(), Some("k2")).0, 200);
        let resp = gw.handle(
            "anthropic",
            &json!({"model":"echo-1","messages":[{"role":"user","content":"x"}]}),
            Some("k1"),
        );
        assert_eq!(resp.status, 429);
        assert!(resp.body.contains("\"type\":\"error\""));
    }

    #[test]
    fn per_provider_rate_limit_fails_over_then_429() {
        let mut cfg = Config::default();
        cfg.providers = vec![
            ProviderConfig {
                id: "echo-a".into(), kind: "echo".into(), base_url: String::new(),
                api_key_env: None, models: vec!["echo-1".into()], priority: 1, enabled: true,
            },
            ProviderConfig {
                id: "echo-b".into(), kind: "echo".into(), base_url: String::new(),
                api_key_env: None, models: vec!["echo-1".into()], priority: 2, enabled: true,
            },
        ];
        let gw = Gateway::new(cfg)
            .with_rate_limits(BucketConfig::disabled(), BucketConfig::new(1, 0.01));
        let (s, v) = gw.openai_chat(&echo_body());
        assert_eq!((s, v["x_provider"].as_str()), (200, Some("echo-a")));
        let (s, v) = gw.openai_chat(&echo_body());
        assert_eq!((s, v["x_provider"].as_str()), (200, Some("echo-b"))); // failover
        let resp = gw.handle("openai", &echo_body(), None);
        assert_eq!(resp.status, 429);
        assert!(resp.headers.iter().any(|(k, _)| k == "Retry-After"));
    }

    #[test]
    fn openai_ingress_translates_tools_to_anthropic_upstream() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        std::thread::spawn(move || {
            if let Ok((mut sock, _)) = listener.accept() {
                let mut buf = vec![0u8; 16384];
                let n = sock.read(&mut buf).unwrap_or(0);
                let _ = tx.send(String::from_utf8_lossy(&buf[..n]).to_string());
                let body = r#"{"id":"msg_1","type":"message","role":"assistant","model":"remote-1","content":[{"type":"tool_use","id":"toolu_9","name":"get_weather","input":{"city":"Kabul"}}],"stop_reason":"tool_use","usage":{"input_tokens":11,"output_tokens":7}}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes());
            }
        });
        let mut cfg = Config::default();
        cfg.providers = vec![ProviderConfig {
            id: "anthropic-upstream".into(), kind: "anthropic".into(),
            base_url: format!("http://127.0.0.1:{port}"), api_key_env: None,
            models: vec!["remote-1".into()], priority: 1, enabled: true,
        }];
        let gw = Gateway::new(cfg);
        let (s, v) = gw.openai_chat(&json!({
            "model":"remote-1",
            "tools":[{"type":"function","function":{"name":"get_weather",
                "parameters":{"type":"object","properties":{"city":{"type":"string"}}}}}],
            "tool_choice":"required",
            "messages":[
                {"role":"system","content":"be brief"},
                {"role":"user","content":"weather?"}]
        }));
        assert_eq!(s, 200, "{v}");
        // Anthropic tool_use came back as OpenAI tool_calls.
        assert_eq!(v["choices"][0]["finish_reason"], "tool_calls");
        assert_eq!(v["choices"][0]["message"]["tool_calls"][0]["id"], "toolu_9");
        assert_eq!(
            v["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"],
            "{\"city\":\"Kabul\"}"
        );
        assert_eq!(v["usage"]["prompt_tokens"], 11);
        assert_eq!(v["usage"]["completion_tokens"], 7);
        // The upstream saw Anthropic shapes: input_schema, tool_choice any,
        // top-level system, no system message.
        let captured = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(captured.contains("\"input_schema\""), "{captured}");
        assert!(captured.contains("\"type\":\"any\""), "{captured}");
        assert!(captured.contains("\"system\":\"be brief\""), "{captured}");
        assert!(captured.contains("anthropic-version"), "{captured}");
    }

    #[test]
    fn upstream_429_fails_over_to_echo() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut sock, _)) = listener.accept() {
                let mut buf = [0u8; 8192];
                let _ = sock.read(&mut buf);
                let body = r#"{"error":{"message":"slow down"}}"#;
                let resp = format!(
                    "HTTP/1.1 429 Too Many Requests\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes());
            }
        });
        let mut cfg = Config::default();
        cfg.providers.insert(0, ProviderConfig {
            id: "limited".into(), kind: "openai".into(),
            base_url: format!("http://127.0.0.1:{port}"), api_key_env: None,
            models: vec!["echo-1".into()], priority: 1, enabled: true,
        });
        let gw = Gateway::new(cfg);
        let (s, v) = gw.openai_chat(&echo_body());
        assert_eq!(s, 200, "{v}");
        assert_eq!(v["x_provider"], "builtin-echo");
    }

    #[test]
    fn https_upstream_provider_verified_with_local_ca() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        // Local CA + leaf for 127.0.0.1; upstream serves OpenAI JSON over TLS.
        let bundle = tls::generate_ca_and_leaf(&["127.0.0.1".into()]).unwrap();
        let dir = std::env::temp_dir().join(format!("unified-gw-https-{}-{}", std::process::id(), unified_core::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let ca_path = dir.join("ca.pem");
        std::fs::write(&ca_path, &bundle.ca_cert_pem).unwrap();
        let server_cfg = tls::server_config_from_pem(&bundle.cert_pem, &bundle.key_pem).unwrap();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((sock, _)) = listener.accept() {
                if let Ok(mut stream) = tls::accept_tls(sock, server_cfg) {
                    let mut buf = [0u8; 8192];
                    let _ = stream.read(&mut buf);
                    let body = r#"{"choices":[{"message":{"content":"salam az https"}}]}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.flush();
                    stream.conn.send_close_notify();
                    let _ = stream.conn.complete_io(&mut stream.sock);
                }
            }
        });
        let mut cfg = Config::default();
        cfg.tls.ca_cert_path = Some(ca_path.to_string_lossy().into());
        cfg.providers = vec![ProviderConfig {
            id: "https-upstream".into(), kind: "openai".into(),
            base_url: format!("https://127.0.0.1:{port}"), api_key_env: None,
            models: vec!["remote-1".into()], priority: 1, enabled: true,
        }];
        let gw = Gateway::new(cfg);
        let (s, v) = gw.openai_chat(&json!({"model":"remote-1","messages":[{"role":"user","content":"hi"}]}));
        assert_eq!(s, 200, "{v}");
        assert_eq!(v["choices"][0]["message"]["content"], "salam az https");
        assert_eq!(v["x_provider"], "https-upstream");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn failover_to_echo() {
        let mut cfg = Config::default();
        cfg.providers.insert(0, ProviderConfig {
            id: "dead".into(), kind: "openai".into(),
            base_url: "http://127.0.0.1:9".into(), api_key_env: None,
            models: vec!["echo-1".into()], priority: 1, enabled: true,
        });
        let gw = Gateway::new(cfg);
        let (s, v) = gw.openai_chat(&json!({"model":"echo-1","messages":[{"role":"user","content":"x"}]}));
        assert_eq!(s, 200);
        assert_eq!(v["x_provider"], "builtin-echo");
    }
    // ---------------------------------------------------------------
    // Wave-5 request-path wiring: scripted local upstream + failure
    // injection through the real Gateway::handle path.
    // ---------------------------------------------------------------
    use std::sync::Arc;

    /// Scripted HTTP upstream. `handler` receives the credential the
    /// gateway sent (Authorization bearer or x-api-key) and returns
    /// (status, JSON body, delay). Returns (base_url, credentials seen).
    fn scripted_upstream<F>(handler: F) -> (String, Arc<Mutex<Vec<String>>>)
    where
        F: Fn(&str) -> (u16, String, Duration) + Send + Sync + 'static,
    {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let seen_thread = seen.clone();
        let handler = Arc::new(handler);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut sock) = stream else { break };
                let seen = seen_thread.clone();
                let handler = handler.clone();
                std::thread::spawn(move || {
                    let _ = sock.set_read_timeout(Some(Duration::from_secs(5)));
                    let mut raw = Vec::new();
                    let mut buf = [0u8; 8192];
                    loop {
                        match sock.read(&mut buf) {
                            Ok(0) => break,
                            Ok(n) => {
                                raw.extend_from_slice(&buf[..n]);
                                let text = String::from_utf8_lossy(&raw);
                                if let Some(split) = text.find("\r\n\r\n") {
                                    let head = &text[..split];
                                    let want: usize = head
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
                    let text = String::from_utf8_lossy(&raw).to_string();
                    let cred = text
                        .lines()
                        .find_map(|l| {
                            let lower = l.to_ascii_lowercase();
                            if lower.starts_with("authorization:") {
                                Some(l.split_whitespace().last().unwrap_or("").to_string())
                            } else if lower.starts_with("x-api-key:") {
                                Some(l.split(':').nth(1).unwrap_or("").trim().to_string())
                            } else {
                                None
                            }
                        })
                        .unwrap_or_default();
                    seen.lock().unwrap().push(cred.clone());
                    let (status, body, delay) = handler(&cred);
                    if !delay.is_zero() {
                        std::thread::sleep(delay);
                    }
                    let reason = match status {
                        200 => "OK",
                        401 => "Unauthorized",
                        403 => "Forbidden",
                        429 => "Too Many Requests",
                        500 => "Internal Server Error",
                        _ => "Status",
                    };
                    let resp = format!(
                        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes());
                });
            }
        });
        (format!("http://127.0.0.1:{port}"), seen)
    }

    fn upstream_provider(id: &str, base_url: String, priority: i32) -> ProviderConfig {
        ProviderConfig {
            id: id.into(), kind: "openai".into(), base_url,
            api_key_env: None, models: vec!["m1".into()], priority, enabled: true,
        }
    }

    fn echo_fallback(priority: i32) -> ProviderConfig {
        ProviderConfig {
            id: "echo-b".into(), kind: "echo".into(), base_url: String::new(),
            api_key_env: None, models: vec!["m1".into()], priority, enabled: true,
        }
    }

    fn m1_body() -> Value {
        json!({"model":"m1","messages":[{"role":"user","content":"salam"}]})
    }

    fn ok_body(text: &str) -> String {
        json!({"choices":[{"message":{"content":text},"finish_reason":"stop"}],
               "usage":{"prompt_tokens":11,"completion_tokens":7}}).to_string()
    }

    fn provider_snapshot(gw: &Gateway, id: &str) -> Value {
        gw.routing_snapshot()["providers"]
            .as_array().unwrap().iter()
            .find(|p| p["provider"] == id).unwrap().clone()
    }

    fn two_key_gateway(base_url: String, pool_cfg: CredentialPoolConfig) -> Gateway {
        std::env::set_var("GW_TEST_KEY_A", "sk-test-alpha-1");
        std::env::set_var("GW_TEST_KEY_B", "sk-test-beta-2");
        let mut cfg = Config::default();
        cfg.providers = vec![upstream_provider("up-a", base_url, 1)];
        Gateway::new(cfg)
            .with_pool_config(pool_cfg)
            .with_credential_pool("up-a", vec![
                CredentialSpec::new("key-1", "GW_TEST_KEY_A"),
                CredentialSpec::new("key-2", "GW_TEST_KEY_B"),
            ])
    }

    #[test]
    fn credential_rotation_on_401_cooldown_then_expiry() {
        let (base, seen) = scripted_upstream(|cred| {
            if cred.contains("alpha") {
                (401, r#"{"error":{"message":"bad key"}}"#.into(), Duration::ZERO)
            } else {
                (200, ok_body("from key2"), Duration::ZERO)
            }
        });
        let gw = two_key_gateway(base, CredentialPoolConfig {
            auth_cooldown_ms: 400, ..Default::default()
        });
        let resp = gw.handle("openai", &m1_body(), Some("caller-1"));
        assert_eq!(resp.status, 200, "{}", resp.body);
        assert!(resp.body.contains("from key2"));
        assert!(resp.headers.iter().any(|(k, v)| k == "x-credential" && v == "key-2"));
        assert_eq!(*seen.lock().unwrap(), vec!["sk-test-alpha-1", "sk-test-beta-2"]);
        // key-1 cooling after 401; snapshot carries labels only.
        let snap = provider_snapshot(&gw, "up-a");
        assert_eq!(snap["credentials"][0]["cooling"], true);
        assert_eq!(snap["credentials"][0]["last_status"], 401);
        assert_eq!(snap["credentials"][1]["cooling"], false);
        let snap_text = snap.to_string();
        assert!(!snap_text.contains("sk-test"), "secret in snapshot: {snap_text}");
        assert!(!resp.body.contains("sk-test"));
        // Next request skips the cooling credential entirely.
        let resp = gw.handle("openai", &m1_body(), Some("caller-1"));
        assert_eq!(resp.status, 200);
        assert_eq!(seen.lock().unwrap().len(), 3);
        assert_eq!(seen.lock().unwrap()[2], "sk-test-beta-2");
        // Cooldown expires.
        std::thread::sleep(Duration::from_millis(450));
        let snap = provider_snapshot(&gw, "up-a");
        assert_eq!(snap["credentials"][0]["cooling"], false);
        // Usage recorded per real request: 2 served, 1 error attempt.
        let usage = gw.limiter.provider_usage("up-a").unwrap();
        assert_eq!((usage.requests, usage.prompt_tokens, usage.errors), (2, 22, 1));
        assert_eq!(gw.limiter.key_usage(Some("caller-1")).unwrap().requests, 2);
    }

    #[test]
    fn credential_rotation_on_429_cooldown_then_expiry() {
        let (base, seen) = scripted_upstream(|cred| {
            if cred.contains("alpha") {
                (429, r#"{"error":{"message":"slow down"}}"#.into(), Duration::ZERO)
            } else {
                (200, ok_body("rotated"), Duration::ZERO)
            }
        });
        let gw = two_key_gateway(base, CredentialPoolConfig {
            rate_limit_default_ms: 300, rate_limit_cap_ms: 300, ..Default::default()
        });
        let resp = gw.handle("openai", &m1_body(), None);
        assert_eq!(resp.status, 200, "{}", resp.body);
        assert_eq!(seen.lock().unwrap().len(), 2);
        let snap = provider_snapshot(&gw, "up-a");
        assert_eq!(snap["credentials"][0]["cooling"], true);
        assert_eq!(snap["credentials"][0]["last_status"], 429);
        // Immediate retry uses only key-2.
        assert_eq!(gw.handle("openai", &m1_body(), None).status, 200);
        assert_eq!(seen.lock().unwrap().len(), 3);
        std::thread::sleep(Duration::from_millis(350));
        assert_eq!(provider_snapshot(&gw, "up-a")["credentials"][0]["cooling"], false);
    }

    #[test]
    fn upstream_500_fails_over_and_cools_credential_after_threshold() {
        let (base, seen) = scripted_upstream(|_| {
            (500, r#"{"error":{"message":"boom"}}"#.into(), Duration::ZERO)
        });
        std::env::set_var("GW_TEST_KEY_A", "sk-test-alpha-1");
        let mut cfg = Config::default();
        cfg.providers = vec![
            upstream_provider("up-a", base, 1),
            echo_fallback(2),
        ];
        let gw = Gateway::new(cfg)
            // Isolate credential cooldown from the breaker.
            .with_breaker_config(BreakerConfig { failure_threshold: 100, ..Default::default() })
            .with_pool_config(CredentialPoolConfig {
                generic_failure_threshold: 2, generic_cooldown_ms: 60_000,
                ..Default::default()
            })
            .with_credential_pool("up-a", vec![CredentialSpec::new("key-1", "GW_TEST_KEY_A")]);
        for _ in 0..2 {
            let (s, v) = gw.openai_chat(&m1_body());
            assert_eq!((s, v["x_provider"].as_str()), (200, Some("echo-b")), "{v}");
        }
        assert_eq!(seen.lock().unwrap().len(), 2);
        // Credential now cooling: provider skipped before any attempt.
        let (s, v) = gw.openai_chat(&m1_body());
        assert_eq!((s, v["x_provider"].as_str()), (200, Some("echo-b")));
        assert_eq!(seen.lock().unwrap().len(), 2, "cooling credential was retried");
        let snap = provider_snapshot(&gw, "up-a");
        assert_eq!(snap["credentials"][0]["cooling"], true);
        assert_eq!(snap["usage"]["errors"], 2);
        assert!(snap["usage"]["rejected"].as_u64().unwrap() >= 1);
    }

    #[test]
    fn circuit_breaker_opens_skips_then_half_open_probe_closes() {
        let hits = Arc::new(Mutex::new(0u32));
        let hits2 = hits.clone();
        let (base, _seen) = scripted_upstream(move |_| {
            let mut n = hits2.lock().unwrap();
            *n += 1;
            if *n <= 2 {
                (500, r#"{"error":{"message":"down"}}"#.into(), Duration::ZERO)
            } else {
                (200, ok_body("recovered"), Duration::ZERO)
            }
        });
        let mut cfg = Config::default();
        cfg.providers = vec![upstream_provider("up-a", base, 1), echo_fallback(2)];
        let gw = Gateway::new(cfg).with_breaker_config(BreakerConfig {
            failure_threshold: 2, cooldown_ms: 300, ..Default::default()
        });
        for _ in 0..2 {
            assert_eq!(gw.openai_chat(&m1_body()).1["x_provider"], "echo-b");
        }
        assert_eq!(provider_snapshot(&gw, "up-a")["breaker"]["state"], "open");
        // Open breaker: upstream not touched, failover serves.
        assert_eq!(gw.openai_chat(&m1_body()).1["x_provider"], "echo-b");
        assert_eq!(*hits.lock().unwrap(), 2);
        // Half-open probe succeeds and closes the breaker.
        std::thread::sleep(Duration::from_millis(350));
        let (s, v) = gw.openai_chat(&m1_body());
        assert_eq!((s, v["x_provider"].as_str()), (200, Some("up-a")), "{v}");
        assert!(v["choices"][0]["message"]["content"].as_str().unwrap().contains("recovered"));
        assert_eq!(provider_snapshot(&gw, "up-a")["breaker"]["state"], "closed");
        assert_eq!(gw.openai_chat(&m1_body()).1["x_provider"], "up-a");
        assert_eq!(*hits.lock().unwrap(), 4);
    }

    #[test]
    fn circuit_breaker_probe_failure_reopens() {
        let (base, seen) = scripted_upstream(|_| {
            (500, r#"{"error":{"message":"still down"}}"#.into(), Duration::ZERO)
        });
        let mut cfg = Config::default();
        cfg.providers = vec![upstream_provider("up-a", base, 1), echo_fallback(2)];
        let gw = Gateway::new(cfg).with_breaker_config(BreakerConfig {
            failure_threshold: 1, cooldown_ms: 250, ..Default::default()
        });
        assert_eq!(gw.openai_chat(&m1_body()).1["x_provider"], "echo-b");
        assert_eq!(provider_snapshot(&gw, "up-a")["breaker"]["state"], "open");
        std::thread::sleep(Duration::from_millis(300));
        // Probe fails: re-open (escalated), failover still serves.
        assert_eq!(gw.openai_chat(&m1_body()).1["x_provider"], "echo-b");
        let snap = provider_snapshot(&gw, "up-a");
        assert_eq!(snap["breaker"]["state"], "open");
        assert_eq!(snap["breaker"]["opens"], 2);
        assert_eq!(seen.lock().unwrap().len(), 2);
        assert_eq!(gw.openai_chat(&m1_body()).1["x_provider"], "echo-b");
        assert_eq!(seen.lock().unwrap().len(), 2, "open breaker was probed early");
    }

    #[test]
    fn timeout_fails_over_and_records_error() {
        let (base, seen) = scripted_upstream(|_| {
            (200, ok_body("too late"), Duration::from_millis(500))
        });
        let mut cfg = Config::default();
        cfg.providers = vec![upstream_provider("up-a", base, 1), echo_fallback(2)];
        let gw = Gateway::new(cfg).with_upstream_timeout(Duration::from_millis(100));
        let started = Instant::now();
        let (s, v) = gw.openai_chat(&m1_body());
        assert_eq!((s, v["x_provider"].as_str()), (200, Some("echo-b")), "{v}");
        assert!(started.elapsed() < Duration::from_millis(450),
                "timeout not enforced: {:?}", started.elapsed());
        assert_eq!(seen.lock().unwrap().len(), 1);
        let snap = provider_snapshot(&gw, "up-a");
        assert_eq!(snap["usage"]["errors"], 1);
        assert_eq!(snap["breaker"]["consecutive_failures"], 1);
        assert_eq!(snap["breaker"]["last_error_code"], "timeout");
    }

    #[test]
    fn usage_recorded_and_key_quota_enforced_in_path() {
        let (base, seen) = scripted_upstream(|_| (200, ok_body("hi"), Duration::ZERO));
        let mut cfg = Config::default();
        cfg.providers = vec![upstream_provider("up-a", base, 1)];
        let gw = Gateway::new(cfg)
            .with_rate_limits(BucketConfig::disabled(), BucketConfig::disabled())
            .with_quota(Quota { max_requests: 2, max_tokens: 0, warn_at_percent: 50 },
                        3_600_000);
        let r1 = gw.handle("openai", &m1_body(), Some("caller-9"));
        assert_eq!(r1.status, 200, "{}", r1.body);
        let r2 = gw.handle("openai", &m1_body(), Some("caller-9"));
        assert_eq!(r2.status, 200);
        // 100% of request quota: warning header on the serving reply.
        assert!(r2.headers.iter().any(|(k, _)| k == "x-quota-warning"), "{:?}", r2.headers);
        let key = gw.limiter.key_usage(Some("caller-9")).unwrap();
        assert_eq!((key.requests, key.prompt_tokens, key.completion_tokens), (2, 22, 14));
        let prov = gw.limiter.provider_usage("up-a").unwrap();
        assert_eq!((prov.requests, prov.total_tokens()), (2, 36));
        // Third request: quota-exceeded 429 before upstream.
        let r3 = gw.handle("openai", &m1_body(), Some("caller-9"));
        assert_eq!(r3.status, 429, "{}", r3.body);
        assert!(r3.body.contains("insufficient_quota"), "{}", r3.body);
        assert_eq!(seen.lock().unwrap().len(), 2, "quota rejection reached upstream");
        assert_eq!(gw.limiter.key_usage(Some("caller-9")).unwrap().rejected, 1);
    }

    #[test]
    fn provider_quota_pressure_skips_to_next_provider() {
        let (base, seen) = scripted_upstream(|_| (200, ok_body("hi"), Duration::ZERO));
        let mut cfg = Config::default();
        cfg.providers = vec![upstream_provider("up-a", base, 1), echo_fallback(2)];
        // 10-token provider quota; one request uses 18.
        let gw = Gateway::new(cfg)
            .with_provider_quota("up-a", QuotaState::new(Some(10), None));
        assert_eq!(gw.openai_chat(&m1_body()).1["x_provider"], "up-a");
        let (s, v) = gw.openai_chat(&m1_body());
        assert_eq!((s, v["x_provider"].as_str()), (200, Some("echo-b")), "{v}");
        assert_eq!(seen.lock().unwrap().len(), 1);
        let snap = provider_snapshot(&gw, "up-a");
        assert!(snap["health"]["pressure"].as_array().unwrap()
            .iter().any(|p| p == "quota_exhausted"), "{snap}");
    }

    #[test]
    fn entitlement_403_fails_over_without_rotation_or_cooldown() {
        let (base, seen) = scripted_upstream(|_| {
            (403, r#"{"error":{"message":"model entitlement denied for this key"}}"#.into(),
             Duration::ZERO)
        });
        std::env::set_var("GW_TEST_KEY_A", "sk-test-alpha-1");
        std::env::set_var("GW_TEST_KEY_B", "sk-test-beta-2");
        let mut cfg = Config::default();
        cfg.providers = vec![upstream_provider("up-a", base, 1), echo_fallback(2)];
        let gw = Gateway::new(cfg).with_credential_pool("up-a", vec![
            CredentialSpec::new("key-1", "GW_TEST_KEY_A"),
            CredentialSpec::new("key-2", "GW_TEST_KEY_B"),
        ]);
        let (s, v) = gw.openai_chat(&m1_body());
        assert_eq!((s, v["x_provider"].as_str()), (200, Some("echo-b")), "{v}");
        assert_eq!(seen.lock().unwrap().len(), 1, "entitlement denial rotated keys");
        let snap = provider_snapshot(&gw, "up-a");
        assert_eq!(snap["credentials"][0]["cooling"], false);
        assert_eq!(snap["credentials"][1]["cooling"], false);
    }

    #[test]
    fn anthropic_upstream_401_rotates_credential() {
        let (base, seen) = scripted_upstream(|cred| {
            if cred.contains("alpha") {
                (401, r#"{"type":"error","error":{"type":"authentication_error","message":"bad"}}"#.into(),
                 Duration::ZERO)
            } else {
                (200, json!({"id":"msg_1","type":"message","role":"assistant","model":"m1",
                             "content":[{"type":"text","text":"salam"}],
                             "stop_reason":"end_turn",
                             "usage":{"input_tokens":5,"output_tokens":3}}).to_string(),
                 Duration::ZERO)
            }
        });
        std::env::set_var("GW_TEST_KEY_A", "sk-test-alpha-1");
        std::env::set_var("GW_TEST_KEY_B", "sk-test-beta-2");
        let mut cfg = Config::default();
        cfg.providers = vec![ProviderConfig {
            id: "anth-a".into(), kind: "anthropic".into(), base_url: base,
            api_key_env: None, models: vec!["m1".into()], priority: 1, enabled: true,
        }];
        let gw = Gateway::new(cfg).with_credential_pool("anth-a", vec![
            CredentialSpec::new("key-1", "GW_TEST_KEY_A"),
            CredentialSpec::new("key-2", "GW_TEST_KEY_B"),
        ]);
        let (s, v) = gw.openai_chat(&m1_body());
        assert_eq!(s, 200, "{v}");
        assert_eq!(*seen.lock().unwrap(), vec!["sk-test-alpha-1", "sk-test-beta-2"]);
        assert_eq!(gw.limiter.provider_usage("anth-a").unwrap().prompt_tokens, 5);
    }

    #[test]
    fn auto_discovered_numbered_env_pool_rotates() {
        std::env::set_var("GW_AUTO_KEY", "sk-auto-bad");
        std::env::set_var("GW_AUTO_KEY_2", "sk-auto-good");
        let (base, seen) = scripted_upstream(|cred| {
            if cred.contains("bad") {
                (401, r#"{"error":{"message":"bad key"}}"#.into(), Duration::ZERO)
            } else {
                (200, ok_body("auto"), Duration::ZERO)
            }
        });
        let mut cfg = Config::default();
        cfg.providers = vec![ProviderConfig {
            id: "up-a".into(), kind: "openai".into(), base_url: base,
            api_key_env: Some("GW_AUTO_KEY".into()), models: vec!["m1".into()],
            priority: 1, enabled: true,
        }];
        let gw = Gateway::new(cfg);
        let resp = gw.handle("openai", &m1_body(), None);
        assert_eq!(resp.status, 200, "{}", resp.body);
        assert_eq!(*seen.lock().unwrap(), vec!["sk-auto-bad", "sk-auto-good"]);
        assert!(resp.headers.iter()
            .any(|(k, v)| k == "x-credential" && v == "GW_AUTO_KEY_2"));
        assert!(!provider_snapshot(&gw, "up-a").to_string().contains("sk-auto"));
    }

    #[test]
    fn all_providers_fail_honest_error_and_error_accounting() {
        let (base_a, _a) = scripted_upstream(|_| {
            (500, r#"{"error":{"message":"boom"}}"#.into(), Duration::ZERO)
        });
        let (base_b, _b) = scripted_upstream(|_| {
            (429, r#"{"error":{"message":"slow"}}"#.into(), Duration::ZERO)
        });
        let mut cfg = Config::default();
        cfg.providers = vec![
            upstream_provider("up-a", base_a, 1),
            upstream_provider("up-b", base_b, 2),
        ];
        let gw = Gateway::new(cfg);
        let resp = gw.handle("openai", &m1_body(), Some("caller-2"));
        // Attempted upstream error beats the later 429 (documented
        // precedence); both attempts are accounted as errors.
        assert_eq!(resp.status, 502, "{}", resp.body);
        assert_eq!(gw.limiter.provider_usage("up-a").unwrap().errors, 1);
        assert_eq!(gw.limiter.provider_usage("up-b").unwrap().errors, 1);
        assert_eq!(gw.limiter.key_usage(Some("caller-2")).unwrap().errors, 2);
        // Upstream 429 armed provider rate-limit pressure on up-b.
        let snap = provider_snapshot(&gw, "up-b");
        assert!(snap["health"]["pressure"].as_array().unwrap()
            .iter().any(|p| p == "rate_limited"), "{snap}");
    }

    // ---------------------------------------------------------------
    // Lane-M wiring: NormalizedRequest/Response translation,
    // Retry-After propagation, SSE-only upstreams, admit/record_served.
    // ---------------------------------------------------------------

    /// Scripted upstream with full control: handler receives the raw
    /// request text and returns (status, extra headers, body).
    /// Returns (base_url, raw requests seen).
    fn scripted_upstream_full<F>(handler: F) -> (String, Arc<Mutex<Vec<String>>>)
    where
        F: Fn(&str) -> (u16, Vec<(String, String)>, String) + Send + Sync + 'static,
    {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let seen_thread = seen.clone();
        let handler = Arc::new(handler);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut sock) = stream else { break };
                let seen = seen_thread.clone();
                let handler = handler.clone();
                std::thread::spawn(move || {
                    let _ = sock.set_read_timeout(Some(Duration::from_secs(5)));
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
                    let text = String::from_utf8_lossy(&raw).to_string();
                    seen.lock().unwrap().push(text.clone());
                    let (status, headers, body) = handler(&text);
                    let mut resp = format!(
                        "HTTP/1.1 {status} Status\r\nContent-Length: {}\r\nConnection: close\r\n",
                        body.len()
                    );
                    for (k, v) in &headers {
                        resp.push_str(&format!("{k}: {v}\r\n"));
                    }
                    resp.push_str("\r\n");
                    resp.push_str(&body);
                    let _ = sock.write_all(resp.as_bytes());
                });
            }
        });
        (format!("http://127.0.0.1:{port}"), seen)
    }

    fn json_headers() -> Vec<(String, String)> {
        vec![("Content-Type".into(), "application/json".into())]
    }

    fn request_json(raw: &str) -> Value {
        let body = raw.split("\r\n\r\n").nth(1).unwrap_or("");
        serde_json::from_str(body).unwrap_or_else(|_| json!({}))
    }

    fn gateway_with(kind: &str, base_url: String) -> Gateway {
        let mut cfg = Config::default();
        cfg.providers = vec![ProviderConfig {
            id: "up-a".into(), kind: kind.into(), base_url,
            api_key_env: None, models: vec!["m1".into()], priority: 1, enabled: true,
        }];
        Gateway::new(cfg)
    }

    #[test]
    fn failover_attempt_budget_caps_storm_and_records_monitor() {
        // Six failing providers, budget 3: exactly three upstream
        // attempts, then the request stops instead of storming.
        let (base, seen) = scripted_upstream_full(|_| {
            (500, json_headers(), json!({"error": {"message": "boom"}}).to_string())
        });
        let mut cfg = Config::default();
        cfg.providers = (0..6).map(|i| ProviderConfig {
            id: format!("up-{i}"), kind: "openai".into(), base_url: base.clone(),
            api_key_env: None, models: vec!["m1".into()],
            priority: i, enabled: true,
        }).collect();
        let path = std::env::temp_dir().join(format!(
            "unified-gateway-budget-{}.jsonl", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut gw = Gateway::new(cfg).with_max_failover_attempts(3);
        gw.bugs = BugMonitor::with_path(path.clone());
        let (status, _v) = gw.openai_chat(&m1_body());
        assert!(status >= 500, "status {status}");
        assert_eq!(seen.lock().unwrap().len(), 3, "attempts must stop at budget");
        let raw = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(raw.contains("failover_budget_exhausted"), "{raw}");
        assert!(raw.contains("attempts=3"), "{raw}");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn wired_image_tool_thinking_openai_client_anthropic_upstream() {
        let (base, seen) = scripted_upstream_full(|_| {
            (200, json_headers(), json!({
                "id": "msg_1", "type": "message", "role": "assistant", "model": "m1",
                "content": [
                    {"type": "thinking", "thinking": "checking Kabul weather",
                     "signature": "sig-abc"},
                    {"type": "text", "text": "one moment"},
                    {"type": "tool_use", "id": "toolu_1", "name": "get_weather",
                     "input": {"city": "Kabul"}}
                ],
                "stop_reason": "tool_use",
                "usage": {"input_tokens": 20, "output_tokens": 9,
                          "cache_read_input_tokens": 12,
                          "cache_creation_input_tokens": 3}
            }).to_string())
        });
        let gw = gateway_with("anthropic", base);
        let resp = gw.handle("openai", &json!({
            "model": "m1", "max_tokens": 100, "temperature": 1.5,
            "reasoning_effort": "high", "stop": ["END"],
            "parallel_tool_calls": false, "tool_choice": "required",
            "tools": [{"type": "function", "function": {
                "name": "get_weather", "description": "w",
                "parameters": {"type": "object",
                               "properties": {"city": {"type": "string"}}}}}],
            "messages": [
                {"role": "system", "content": "be brief"},
                {"role": "user", "content": [
                    {"type": "text", "text": "weather in this photo?"},
                    {"type": "image_url", "image_url": {
                        "url": "data:image/png;base64,aGVsbG8=", "detail": "high"}}
                ]}
            ]
        }), Some("caller-img"));
        assert_eq!(resp.status, 200, "{}", resp.body);
        let v: Value = serde_json::from_str(&resp.body).unwrap();
        // Thinking -> reasoning_content, tool_use -> tool_calls,
        // cache usage -> prompt_tokens_details.
        assert_eq!(v["choices"][0]["message"]["reasoning_content"],
                   "checking Kabul weather");
        assert_eq!(v["choices"][0]["message"]["content"], "one moment");
        assert_eq!(v["choices"][0]["finish_reason"], "tool_calls");
        assert_eq!(v["choices"][0]["message"]["tool_calls"][0]["function"]["name"],
                   "get_weather");
        assert_eq!(v["usage"]["prompt_tokens_details"]["cached_tokens"], 12);
        // Cache tokens recorded exactly once via record_served.
        let usage = gw.limiter.provider_usage("up-a").unwrap();
        assert_eq!((usage.requests, usage.cache_read_tokens, usage.cache_write_tokens),
                   (1, 12, 3));
        // Upstream saw the full Anthropic render.
        let sent = request_json(&seen.lock().unwrap()[0]);
        assert_eq!(sent["system"], "be brief");
        assert_eq!(sent["thinking"], json!({"type": "enabled", "budget_tokens": 16384}));
        assert!(sent["max_tokens"].as_u64().unwrap() > 16384, "{sent}");
        assert_eq!(sent["stop_sequences"], json!(["END"]));
        assert_eq!(sent["temperature"], 1.0); // clamped to Anthropic range
        assert_eq!(sent["tool_choice"],
                   json!({"type": "any", "disable_parallel_tool_use": true}));
        assert!(sent["tools"][0]["input_schema"].is_object());
        let blocks = sent["messages"][0]["content"].as_array().unwrap();
        let image = blocks.iter().find(|b| b["type"] == "image").unwrap();
        assert_eq!(image["source"], json!({
            "type": "base64", "media_type": "image/png", "data": "aGVsbG8="}));
        assert!(sent.get("stream").is_none(), "stream must not go upstream: {sent}");

        // Same upstream, Anthropic client: signed thinking preserved
        // verbatim in JSON and in the SSE render.
        let resp = gw.handle("anthropic", &json!({
            "model": "m1", "max_tokens": 100,
            "messages": [{"role": "user", "content": "weather?"}]
        }), None);
        assert_eq!(resp.status, 200, "{}", resp.body);
        let v: Value = serde_json::from_str(&resp.body).unwrap();
        assert_eq!(v["content"][0]["type"], "thinking");
        assert_eq!(v["content"][0]["signature"], "sig-abc");
        assert_eq!(v["usage"]["cache_creation_input_tokens"], 3);
        let resp = gw.handle("anthropic", &json!({
            "model": "m1", "max_tokens": 100, "stream": true,
            "messages": [{"role": "user", "content": "weather?"}]
        }), None);
        assert_eq!(resp.status, 200, "{}", resp.body);
        assert!(resp.body.contains("\"type\":\"thinking_delta\""), "{}", resp.body);
        assert!(resp.body.contains("\"type\":\"signature_delta\""), "{}", resp.body);
        assert!(resp.body.contains("sig-abc"), "{}", resp.body);
        assert!(resp.body.contains("\"stop_reason\":\"tool_use\""), "{}", resp.body);
    }

    #[test]
    fn wired_anthropic_client_openai_upstream_restores_long_tool_name() {
        let long_name = format!("mcp_{}", "x".repeat(70)); // 74 chars > OpenAI's 64
        let (base, seen) = scripted_upstream_full(|raw| {
            // Echo back a call under whatever (sanitized) name arrived.
            let sent = request_json(raw);
            let name = sent["tools"][0]["function"]["name"].as_str()
                .unwrap_or("").to_string();
            (200, json_headers(), json!({
                "id": "chatcmpl-1", "object": "chat.completion", "model": "m1",
                "choices": [{"index": 0, "finish_reason": "tool_calls",
                    "message": {"role": "assistant", "content": null,
                        "reasoning_content": "thinking it over",
                        "tool_calls": [{"id": "call_1", "type": "function",
                            "function": {"name": name,
                                         "arguments": "{\"city\":\"Herat\"}"}}]}}],
                "usage": {"prompt_tokens": 15, "completion_tokens": 6,
                          "prompt_tokens_details": {"cached_tokens": 5}}
            }).to_string())
        });
        let gw = gateway_with("openai", base);
        let resp = gw.handle("anthropic", &json!({
            "model": "m1", "max_tokens": 8192,
            "thinking": {"type": "enabled", "budget_tokens": 4096},
            "stop_sequences": ["STOP"],
            "tools": [{"name": long_name, "description": "w",
                       "input_schema": {"type": "object",
                                        "properties": {"city": {"type": "string"}}}}],
            "tool_choice": {"type": "tool", "name": long_name},
            "messages": [{"role": "user", "content": [
                {"type": "text", "text": "weather?"},
                {"type": "image", "source": {"type": "base64",
                    "media_type": "image/jpeg", "data": "aGVsbG8="}}
            ]}]
        }), None);
        assert_eq!(resp.status, 200, "{}", resp.body);
        let v: Value = serde_json::from_str(&resp.body).unwrap();
        assert_eq!(v["stop_reason"], "tool_use");
        // Client-original (long) name restored on the response call.
        let tool_use = v["content"].as_array().unwrap().iter()
            .find(|b| b["type"] == "tool_use").unwrap();
        assert_eq!(tool_use["name"], long_name);
        assert_eq!(tool_use["input"]["city"], "Herat");
        // Unsigned reasoning is not fabricated into a thinking block.
        assert!(v["content"].as_array().unwrap().iter()
            .all(|b| b["type"] != "thinking"), "{v}");
        assert_eq!(v["usage"]["cache_read_input_tokens"], 5);
        // Upstream saw the sanitized name everywhere + translated fields.
        let sent = request_json(&seen.lock().unwrap()[0]);
        let sent_name = sent["tools"][0]["function"]["name"].as_str().unwrap();
        assert_eq!(sent_name.len(), 64);
        assert_ne!(sent_name, long_name);
        assert_eq!(sent["tool_choice"]["function"]["name"], sent_name);
        assert_eq!(sent["reasoning_effort"], "medium"); // budget 4096
        assert_eq!(sent["stop"], "STOP");
        let parts = sent["messages"][0]["content"].as_array().unwrap();
        let image = parts.iter().find(|p| p["type"] == "image_url").unwrap();
        assert_eq!(image["image_url"]["url"], "data:image/jpeg;base64,aGVsbG8=");
    }

    #[test]
    fn wired_refusal_preserved_both_client_shapes() {
        let (base, _seen) = scripted_upstream_full(|_| {
            (200, json_headers(), json!({
                "choices": [{"index": 0, "finish_reason": "content_filter",
                    "message": {"role": "assistant", "content": null,
                                "refusal": "I cannot help with that."}}],
                "usage": {"prompt_tokens": 4, "completion_tokens": 6}
            }).to_string())
        });
        let gw = gateway_with("openai", base);
        let (s, v) = gw.openai_chat(&m1_body());
        assert_eq!(s, 200, "{v}");
        assert_eq!(v["choices"][0]["finish_reason"], "content_filter");
        assert_eq!(v["choices"][0]["message"]["refusal"], "I cannot help with that.");
        let (s, v) = gw.anthropic_messages(&json!({
            "model": "m1", "max_tokens": 50,
            "messages": [{"role": "user", "content": "salam"}]
        }));
        assert_eq!(s, 200, "{v}");
        assert_eq!(v["stop_reason"], "refusal");
        assert_eq!(v["content"][0]["text"], "I cannot help with that.");
    }

    #[test]
    fn retry_after_propagates_to_client_and_credential_cooldown() {
        // Single provider: upstream Retry-After reaches the client
        // header, and the structured body is parsed (not a JSON blob).
        let (base, _seen) = scripted_upstream_full(|_| {
            (429,
             vec![("Content-Type".into(), "application/json".into()),
                  ("Retry-After".into(), "37".into())],
             r#"{"error":{"message":"slow down please","type":"rate_limit_error","code":"rate_limit_exceeded"}}"#.into())
        });
        let gw = gateway_with("openai", base);
        let resp = gw.handle("openai", &m1_body(), None);
        assert_eq!(resp.status, 429, "{}", resp.body);
        assert!(resp.headers.iter().any(|(k, v)| k == "Retry-After" && v == "37"),
                "{:?}", resp.headers);
        let v: Value = serde_json::from_str(&resp.body).unwrap();
        assert_eq!(v["error"]["message"], "slow down please");
        assert_eq!(v["error"]["code"], "rate_limit_exceeded");

        // Credential rotation: Retry-After: 1 cools key-1 for ~1s,
        // not the pool's 60s default.
        let (base, seen) = scripted_upstream_full(|raw| {
            if raw.contains("alpha") {
                (429,
                 vec![("Content-Type".into(), "application/json".into()),
                      ("Retry-After".into(), "1".into())],
                 r#"{"error":{"message":"slow down"}}"#.into())
            } else {
                (200, json_headers(), ok_body("rotated"))
            }
        });
        let gw = two_key_gateway(base, CredentialPoolConfig::default());
        let before = now_ms();
        let resp = gw.handle("openai", &m1_body(), None);
        assert_eq!(resp.status, 200, "{}", resp.body);
        assert_eq!(seen.lock().unwrap().len(), 2);
        let snap = provider_snapshot(&gw, "up-a");
        assert_eq!(snap["credentials"][0]["cooling"], true);
        let until = snap["credentials"][0]["cooldown_until_ms"].as_u64().unwrap();
        assert!(until > before && until - before <= 5_000,
                "cooldown {until} vs before {before}: Retry-After not honoured");
    }

    #[test]
    fn sse_only_openai_upstream_consumed_for_json_and_stream_clients() {
        let sse = concat!(
            "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"model\":\"m1\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"reasoning_content\":\"pondering \"},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"model\":\"m1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"salam \"},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"model\":\"m1\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_9\",\"type\":\"function\",\"function\":{\"name\":\"get_weather\",\"arguments\":\"{\\\"city\\\":\"}}]},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"model\":\"m1\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"Kabul\\\"}\"}}]},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"model\":\"m1\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"model\":\"m1\",\"choices\":[],\"usage\":{\"prompt_tokens\":11,\"completion_tokens\":7,\"prompt_tokens_details\":{\"cached_tokens\":4}}}\n\n",
            "data: [DONE]\n\n",
        );
        let (base, seen) = scripted_upstream_full(move |_| {
            (200, vec![("Content-Type".into(), "text/event-stream".into())],
             sse.to_string())
        });
        let gw = gateway_with("openai", base);
        let body = json!({
            "model": "m1",
            "tools": [{"type": "function", "function": {"name": "get_weather",
                "parameters": {"type": "object"}}}],
            "messages": [{"role": "user", "content": "weather?"}]
        });
        // Non-streaming client, SSE-only upstream: reassembled JSON.
        let resp = gw.handle("openai", &body, None);
        assert_eq!(resp.status, 200, "{}", resp.body);
        let v: Value = serde_json::from_str(&resp.body).unwrap();
        assert_eq!(v["choices"][0]["message"]["content"], "salam ");
        assert_eq!(v["choices"][0]["message"]["reasoning_content"], "pondering ");
        assert_eq!(v["choices"][0]["finish_reason"], "tool_calls");
        assert_eq!(v["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"],
                   "{\"city\":\"Kabul\"}");
        assert_eq!(v["usage"]["prompt_tokens"], 11);
        assert_eq!(v["usage"]["prompt_tokens_details"]["cached_tokens"], 4);
        // Streaming Anthropic client: translated SSE out.
        let stream_body = json!({
            "model": "m1", "max_tokens": 100, "stream": true,
            "tools": [{"name": "get_weather", "description": "w",
                       "input_schema": {"type": "object"}}],
            "messages": [{"role": "user", "content": "weather?"}]
        });
        let resp = gw.handle("anthropic", &stream_body, None);
        assert_eq!(resp.status, 200, "{}", resp.body);
        assert_eq!(resp.content_type, "text/event-stream");
        assert!(resp.body.contains("event: message_start"), "{}", resp.body);
        assert!(resp.body.contains("\"type\":\"tool_use\""), "{}", resp.body);
        assert!(resp.body.contains("get_weather"), "{}", resp.body);
        assert!(resp.body.contains("\"stop_reason\":\"tool_use\""), "{}", resp.body);
        // Upstream was asked for the buffered form both times.
        for raw in seen.lock().unwrap().iter() {
            assert!(request_json(raw).get("stream").is_none(), "{raw}");
        }
    }

    #[test]
    fn sse_only_anthropic_upstream_consumed_and_error_event_fails_over() {
        let sse = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m1\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":13,\"output_tokens\":0,\"cache_read_input_tokens\":6}}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"deep thought\"}}\n\n",
            "event: content_block_stop\n",
            "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"salam\"}}\n\n",
            "event: content_block_stop\n",
            "data: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
            "event: message_delta\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":5}}\n\n",
            "event: message_stop\n",
            "data: {\"type\":\"message_stop\"}\n\n",
        );
        let (base, _seen) = scripted_upstream_full(move |_| {
            (200, vec![("Content-Type".into(), "text/event-stream".into())],
             sse.to_string())
        });
        let gw = gateway_with("anthropic", base);
        let (s, v) = gw.openai_chat(&m1_body());
        assert_eq!(s, 200, "{v}");
        assert_eq!(v["choices"][0]["message"]["content"], "salam");
        assert_eq!(v["choices"][0]["message"]["reasoning_content"], "deep thought");
        assert_eq!(v["usage"]["prompt_tokens"], 19); // 13 uncached + 6 cache-read
        assert_eq!(v["usage"]["prompt_tokens_details"]["cached_tokens"], 6);

        // An SSE error event (HTTP 200) is a provider failure:
        // fail over to echo instead of serving garbage.
        let (base, _seen) = scripted_upstream_full(|_| {
            (200, vec![("Content-Type".into(), "text/event-stream".into())],
             "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"overloaded\"}}\n\n".into())
        });
        let mut cfg = Config::default();
        cfg.providers = vec![
            ProviderConfig {
                id: "up-a".into(), kind: "anthropic".into(), base_url: base,
                api_key_env: None, models: vec!["m1".into()], priority: 1,
                enabled: true,
            },
            echo_fallback(2),
        ];
        let gw = Gateway::new(cfg);
        let (s, v) = gw.openai_chat(&m1_body());
        assert_eq!((s, v["x_provider"].as_str()), (200, Some("echo-b")), "{v}");
        assert_eq!(gw.limiter.provider_usage("up-a").unwrap().errors, 1);
    }

    #[test]
    fn admit_and_record_served_count_exactly_once() {
        let (base, seen) = scripted_upstream_full(|_| {
            (200, json_headers(), ok_body("hi"))
        });
        let gw = gateway_with("openai", base)
            .with_rate_limits(BucketConfig::new(1, 0.01), BucketConfig::disabled())
            .with_quota(Quota { max_requests: 10, max_tokens: 0, warn_at_percent: 80 },
                        3_600_000);
        let r1 = gw.handle("openai", &m1_body(), Some("caller-once"));
        assert_eq!(r1.status, 200, "{}", r1.body);
        // Served once: one request record on each side, no double count.
        assert_eq!(gw.limiter.key_usage(Some("caller-once")).unwrap().requests, 1);
        assert_eq!(gw.limiter.provider_usage("up-a").unwrap().requests, 1);
        // Second request: admit() rejects on the key bucket and
        // records exactly one rejection; upstream untouched.
        let r2 = gw.handle("openai", &m1_body(), Some("caller-once"));
        assert_eq!(r2.status, 429, "{}", r2.body);
        assert!(r2.headers.iter().any(|(k, _)| k == "Retry-After"));
        assert_eq!(gw.limiter.key_usage(Some("caller-once")).unwrap().rejected, 1);
        assert_eq!(gw.limiter.key_usage(Some("caller-once")).unwrap().requests, 1);
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    // -------------------------------------------------------------------
    // Wave-6 lane A: true incremental upstream streaming.
    // -------------------------------------------------------------------

    /// Raw streaming upstream: `handler` owns the socket after the
    /// request is read; returns (base_url, requests seen).
    fn streaming_upstream<F>(handler: F) -> (String, Arc<Mutex<Vec<String>>>)
    where
        F: Fn(&mut std::net::TcpStream) + Send + Sync + 'static,
    {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let seen_thread = seen.clone();
        let handler = Arc::new(handler);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut sock) = stream else { break };
                let seen = seen_thread.clone();
                let handler = handler.clone();
                std::thread::spawn(move || {
                    let _ = sock.set_read_timeout(Some(Duration::from_secs(5)));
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
                    seen.lock().unwrap()
                        .push(String::from_utf8_lossy(&raw).to_string());
                    handler(&mut sock);
                    let _ = sock.flush();
                });
            }
        });
        (format!("http://127.0.0.1:{port}"), seen)
    }

    fn sse_head(sock: &mut std::net::TcpStream) {
        use std::io::Write;
        let _ = sock.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
        );
        let _ = sock.flush();
    }

    fn oa_delta(content: &str) -> String {
        format!(
            "data: {{\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":7,\"model\":\"m1\",\"choices\":[{{\"index\":0,\"delta\":{{\"content\":{}}},\"finish_reason\":null}}]}}\n\n",
            json!(content)
        )
    }

    #[test]
    fn streaming_first_chunk_arrives_before_upstream_finishes() {
        use std::io::Write;
        let (base, seen) = streaming_upstream(|sock| {
            sse_head(sock);
            let _ = sock.write_all(oa_delta("first ").as_bytes());
            let _ = sock.flush();
            std::thread::sleep(Duration::from_millis(500));
            let _ = sock.write_all(oa_delta("second").as_bytes());
            let _ = sock.write_all(
                b"data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":7,\"model\":\"m1\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            );
            let _ = sock.write_all(
                b"data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":7,\"model\":\"m1\",\"choices\":[],\"usage\":{\"prompt_tokens\":11,\"completion_tokens\":7,\"total_tokens\":18}}\n\n",
            );
            let _ = sock.write_all(b"data: [DONE]\n\n");
        });
        let gw = gateway_with("openai", base);
        let mut body = m1_body();
        body["stream"] = json!(true);
        let started = Instant::now();
        let mut first_at: Option<Duration> = None;
        let mut frames: Vec<String> = Vec::new();
        let resp = gw.handle_streaming(
            "openai", &body, Some("caller-stream"),
            &mut |status, ct, _headers| {
                assert_eq!((status, ct), (200, "text/event-stream"));
                Ok(())
            },
            &mut |frame| {
                if first_at.is_none() {
                    first_at = Some(started.elapsed());
                }
                frames.push(frame.to_string());
                Ok(())
            },
        );
        let total = started.elapsed();
        assert!(resp.streamed && resp.body.is_none());
        assert_eq!(resp.stream_terminal, Some(streaming::StreamTerminal::Completed));
        let first = first_at.expect("at least one frame");
        assert!(first < Duration::from_millis(250),
            "first chunk must arrive well before total: first={first:?} total={total:?}");
        assert!(total >= Duration::from_millis(500), "upstream really took 500ms: {total:?}");
        let joined = frames.concat();
        assert!(joined.contains("first ") && joined.contains("second"));
        assert!(joined.ends_with("data: [DONE]\n\n"));
        // Client did not ask for usage: stripped from the wire...
        assert!(!joined.contains("\"usage\""), "{joined}");
        // ...but recorded exactly once from the upstream counts.
        let usage = gw.limiter.provider_usage("up-a").unwrap();
        assert_eq!((usage.requests, usage.prompt_tokens, usage.completion_tokens), (1, 11, 7));
        assert_eq!(gw.limiter.key_usage(Some("caller-stream")).unwrap().requests, 1);
        // The upstream was asked to stream, with usage.
        let sent = request_json(&seen.lock().unwrap()[0]);
        assert_eq!(sent["stream"], json!(true));
        assert_eq!(sent["stream_options"]["include_usage"], json!(true));
    }

    #[test]
    fn streaming_client_disconnect_cancels_upstream_partial_usage() {
        use std::io::Write;
        let stopped = Arc::new(Mutex::new(None::<Instant>));
        let stopped_thread = stopped.clone();
        let (base, _seen) = streaming_upstream(move |sock| {
            sse_head(sock);
            // Generate until the gateway cancels (write fails).
            for i in 0..200 {
                if sock.write_all(oa_delta(&format!("chunk {i} ")).as_bytes()).is_err()
                    || sock.flush().is_err()
                {
                    break;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            *stopped_thread.lock().unwrap() = Some(Instant::now());
        });
        let gw = gateway_with("openai", base);
        let mut body = m1_body();
        body["stream"] = json!(true);
        let started = Instant::now();
        let mut frames = 0usize;
        let resp = gw.handle_streaming(
            "openai", &body, Some("caller-drop"),
            &mut |_, _, _| Ok(()),
            &mut |_frame| {
                frames += 1;
                if frames >= 2 {
                    Err(std::io::Error::new(
                        std::io::ErrorKind::BrokenPipe, "client gone"))
                } else {
                    Ok(())
                }
            },
        );
        let elapsed = started.elapsed();
        assert_eq!(resp.stream_terminal,
                   Some(streaming::StreamTerminal::ClientDisconnected));
        assert!(elapsed < Duration::from_secs(2),
            "disconnect must cancel promptly, took {elapsed:?}");
        // Upstream observed the cancellation (its writes started
        // failing) instead of generating all 200 chunks (~5s).
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if stopped.lock().unwrap().is_some() {
                break;
            }
            assert!(Instant::now() < deadline, "upstream never noticed cancellation");
            std::thread::sleep(Duration::from_millis(10));
        }
        // Partial usage recorded exactly once; no error counted
        // against the provider for a client disconnect.
        let usage = gw.limiter.provider_usage("up-a").unwrap();
        assert_eq!(usage.requests, 1);
        assert!(usage.prompt_tokens > 0 && usage.completion_tokens > 0,
            "partial usage: {usage:?}");
        assert_eq!(usage.errors, 0);
    }

    #[test]
    fn streaming_midstream_error_shapes_and_accounting() {
        use std::io::Write;
        // OpenAI upstream dies mid-stream; Anthropic client gets
        // `event: error`, no message_stop, partial usage + error.
        let (base, _seen) = streaming_upstream(|sock| {
            sse_head(sock);
            let _ = sock.write_all(oa_delta("partial answer").as_bytes());
            let _ = sock.write_all(
                b"data: {\"error\":{\"message\":\"provider exploded\",\"type\":\"api_error\"}}\n\n");
            let _ = sock.flush();
        });
        let gw = gateway_with("openai", base);
        let body = json!({"model":"m1","max_tokens":50,"stream":true,
            "messages":[{"role":"user","content":"salam"}]});
        let mut frames: Vec<String> = Vec::new();
        let resp = gw.handle_streaming(
            "anthropic", &body, Some("caller-err"),
            &mut |_, _, _| Ok(()),
            &mut |frame| { frames.push(frame.to_string()); Ok(()) },
        );
        assert_eq!(resp.stream_terminal, Some(streaming::StreamTerminal::UpstreamError));
        let joined = frames.concat();
        assert!(joined.contains("event: message_start"), "{joined}");
        assert!(joined.contains("partial answer"), "{joined}");
        assert!(joined.contains("event: error") && joined.contains("provider exploded"),
            "{joined}");
        assert!(!joined.contains("message_stop"), "{joined}");
        let usage = gw.limiter.provider_usage("up-a").unwrap();
        assert_eq!(usage.requests, 1);
        assert!(usage.completion_tokens > 0, "partial usage: {usage:?}");
        assert_eq!(usage.errors, 1);

        // Anthropic upstream error event; OpenAI client gets the
        // error object then [DONE].
        let (base, _seen) = streaming_upstream(|sock| {
            sse_head(sock);
            let _ = sock.write_all(
                b"event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m1\",\"content\":[],\"stop_reason\":null,\"stop_sequence\":null,\"usage\":{\"input_tokens\":9,\"output_tokens\":0}}}\n\n");
            let _ = sock.write_all(
                b"event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"busy\"}}\n\n");
            let _ = sock.flush();
        });
        let gw = gateway_with("anthropic", base);
        let mut body = m1_body();
        body["stream"] = json!(true);
        let mut frames: Vec<String> = Vec::new();
        let resp = gw.handle_streaming(
            "openai", &body, None,
            &mut |_, _, _| Ok(()),
            &mut |frame| { frames.push(frame.to_string()); Ok(()) },
        );
        assert_eq!(resp.stream_terminal, Some(streaming::StreamTerminal::UpstreamError));
        let joined = frames.concat();
        assert!(joined.contains("\"error\"") && joined.contains("busy"), "{joined}");
        assert!(joined.ends_with("data: [DONE]\n\n"), "{joined}");
        assert_eq!(gw.limiter.provider_usage("up-a").unwrap().prompt_tokens, 9);
    }

    #[test]
    fn streaming_failover_only_before_commit_and_json_upstream() {
        use std::io::Write;
        // First provider 500s pre-commit: fail over to the streamer.
        let (base_bad, _seen) = streaming_upstream(|sock| {
            let body = "{\"error\":{\"message\":\"down\",\"type\":\"api_error\"}}";
            let _ = sock.write_all(format!(
                "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()).as_bytes());
        });
        let (base_good, _seen) = streaming_upstream(|sock| {
            sse_head(sock);
            let _ = sock.write_all(oa_delta("from second").as_bytes());
            let _ = sock.write_all(
                b"data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n");
        });
        let mut cfg = Config::default();
        cfg.providers = vec![
            upstream_provider("up-a", base_bad, 1),
            upstream_provider("up-b", base_good, 2),
        ];
        let gw = Gateway::new(cfg);
        let mut body = m1_body();
        body["stream"] = json!(true);
        let mut frames: Vec<String> = Vec::new();
        let resp = gw.handle_streaming(
            "openai", &body, None,
            &mut |_, _, _| Ok(()),
            &mut |frame| { frames.push(frame.to_string()); Ok(()) },
        );
        assert_eq!(resp.provider.as_deref(), Some("up-b"));
        assert!(frames.concat().contains("from second"));
        assert_eq!(gw.limiter.provider_usage("up-a").unwrap().errors, 1);

        // Upstream answers JSON despite stream:true: rendered as SSE.
        let (base, _seen) = streaming_upstream(|sock| {
            let body = ok_body("json answer");
            let _ = sock.write_all(format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()).as_bytes());
        });
        let gw = gateway_with("openai", base);
        let mut frames: Vec<String> = Vec::new();
        let resp = gw.handle_streaming(
            "openai", &body, None,
            &mut |_, _, _| Ok(()),
            &mut |frame| { frames.push(frame.to_string()); Ok(()) },
        );
        assert_eq!(resp.stream_terminal, Some(streaming::StreamTerminal::Completed));
        assert!(frames.concat().contains("json answer"));
        assert!(frames.concat().ends_with("data: [DONE]\n\n"));

        // Pre-stream error (unknown model): nothing written, JSON body.
        let mut head_called = false;
        let resp = gw.handle_streaming(
            "openai",
            &json!({"model":"nope","stream":true,
                    "messages":[{"role":"user","content":"x"}]}),
            None,
            &mut |_, _, _| { head_called = true; Ok(()) },
            &mut |_| Ok(()),
        );
        assert!(!resp.streamed && !head_called);
        assert!(resp.body.unwrap().contains("error"));
    }

    #[test]
    fn streaming_monitor_guard_cross_protocol_and_buffered_echo() {
        use std::io::Write;
        // Cross-protocol live pump: OpenAI upstream, Anthropic
        // client. Exactly one monitor stream lifecycle, no text leak.
        let (base, _seen) = streaming_upstream(|sock| {
            sse_head(sock);
            let _ = sock.write_all(oa_delta("GUARD-SECRET-TEXT ").as_bytes());
            let _ = sock.write_all(
                b"data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            );
            let _ = sock.write_all(
                b"data: {\"choices\":[],\"usage\":{\"prompt_tokens\":11,\"completion_tokens\":7,\"total_tokens\":18}}\n\n",
            );
            let _ = sock.write_all(b"data: [DONE]\n\n");
            let _ = sock.flush();
        });
        let path = std::env::temp_dir().join(format!(
            "unified-gateway-guard-{}-cross.jsonl", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut gw = gateway_with("openai", base);
        gw.bugs = BugMonitor::with_path(path.clone());
        let body = json!({"model":"m1","max_tokens":50,"stream":true,
            "messages":[{"role":"user","content":"salam"}]});
        let mut frames: Vec<String> = Vec::new();
        let resp = gw.handle_streaming(
            "anthropic", &body, None,
            &mut |_, _, _| Ok(()),
            &mut |frame| { frames.push(frame.to_string()); Ok(()) },
        );
        assert_eq!(resp.stream_terminal, Some(streaming::StreamTerminal::Completed));
        let joined = frames.concat();
        assert!(joined.contains("event: message_start"), "{joined}");
        assert!(joined.contains("GUARD-SECRET-TEXT"), "{joined}");
        assert!(joined.contains("event: message_stop"), "{joined}");
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("GUARD-SECRET-TEXT"), "text leaked: {raw}");
        let events: Vec<Value> = raw.lines()
            .filter_map(|l| serde_json::from_str(l).ok()).collect();
        let stream_kinds: Vec<&str> = events.iter()
            .filter_map(|e| e["kind"].as_str())
            .filter(|k| k.starts_with("stream-"))
            .collect();
        assert_eq!(stream_kinds.first(), Some(&"stream-open"), "{stream_kinds:?}");
        assert_eq!(stream_kinds.last(), Some(&"stream-end"), "{stream_kinds:?}");
        assert_eq!(stream_kinds.iter().filter(|k| **k == "stream-open").count(), 1);
        assert_eq!(stream_kinds.iter().filter(|k| **k == "stream-first-chunk").count(), 1);
        assert_eq!(stream_kinds.iter().filter(|k| **k == "stream-end").count(), 1);
        let _ = std::fs::remove_file(&path);

        // Buffered echo stream: same guard lifecycle.
        let path = std::env::temp_dir().join(format!(
            "unified-gateway-guard-{}-echo.jsonl", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut gw = Gateway::new(Config::default());
        gw.bugs = BugMonitor::with_path(path.clone());
        let mut body = echo_body();
        body["stream"] = json!(true);
        let mut frames: Vec<String> = Vec::new();
        let resp = gw.handle_streaming(
            "openai", &body, None,
            &mut |_, _, _| Ok(()),
            &mut |frame| { frames.push(frame.to_string()); Ok(()) },
        );
        assert_eq!(resp.stream_terminal, Some(streaming::StreamTerminal::Completed));
        assert!(frames.concat().ends_with("data: [DONE]\n\n"));
        let raw = std::fs::read_to_string(&path).unwrap();
        let stream_kinds: Vec<String> = raw.lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter_map(|e| e["kind"].as_str().map(str::to_string))
            .filter(|k| k.starts_with("stream-"))
            .collect();
        assert_eq!(stream_kinds.first().map(String::as_str), Some("stream-open"),
                   "{stream_kinds:?}");
        assert_eq!(stream_kinds.last().map(String::as_str), Some("stream-end"),
                   "{stream_kinds:?}");
        assert_eq!(stream_kinds.iter().filter(|k| *k == "stream-end").count(), 1);
        let _ = std::fs::remove_file(&path);
    }

    // ---------------------------------------------------------------
    // Wave-8 lane B: cache + guardrails wiring, proven against a
    // real local mock upstream (scripted_upstream_full captures the
    // raw request the gateway actually sent).
    // ---------------------------------------------------------------

    fn header_value(resp: &GatewayResponse, name: &str) -> Option<String> {
        resp.headers.iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
    }

    fn temp0_body(content: &str) -> Value {
        json!({"model":"m1","temperature":0,
               "messages":[{"role":"user","content":content}]})
    }

    #[test]
    fn live_mock_second_temp0_request_is_hit_without_upstream_or_quota() {
        let (base, seen) = scripted_upstream_full(|_| {
            (200, json_headers(), ok_body("cached answer"))
        });
        let gw = gateway_with("openai", base)
            .with_rate_limits(BucketConfig::disabled(), BucketConfig::disabled())
            // One-request quota: after the miss the quota is
            // exhausted, so only a quota-free hit can still serve.
            .with_quota(Quota { max_requests: 1, max_tokens: 0, warn_at_percent: 80 },
                        3_600_000)
            .with_cache(cache::CacheConfig::enabled());
        let body = temp0_body("salam cache");
        let r1 = gw.handle("openai", &body, Some("caller-cache"));
        assert_eq!(r1.status, 200, "{}", r1.body);
        assert_eq!(header_value(&r1, "x-unified-cache").as_deref(), Some("MISS"));
        assert!(header_value(&r1, "x-unified-cache-key")
            .is_some_and(|v| v.starts_with("sha256:") && v.len() == 23));
        assert_eq!(seen.lock().unwrap().len(), 1);

        let r2 = gw.handle("openai", &body, Some("caller-cache"));
        assert_eq!(r2.status, 200, "{}", r2.body);
        assert!(r2.body.contains("cached answer"), "{}", r2.body);
        assert_eq!(header_value(&r2, "x-unified-cache").as_deref(), Some("HIT"));
        assert!(header_value(&r2, "Age").is_some(), "{:?}", r2.headers);
        assert!(header_value(&r2, "Cache-Control")
            .is_some_and(|v| v.contains("private")), "{:?}", r2.headers);
        assert!(header_value(&r2, "x-quota-warning").is_none(),
                "hit must not carry the leader's quota warnings: {:?}", r2.headers);
        // The upstream was not touched again, and no usage/quota was
        // recorded for the hit on either side.
        assert_eq!(seen.lock().unwrap().len(), 1, "HIT reached upstream");
        let key = gw.limiter.key_usage(Some("caller-cache")).unwrap();
        assert_eq!((key.requests, key.prompt_tokens, key.completion_tokens), (1, 11, 7));
        assert_eq!(gw.limiter.provider_usage("up-a").unwrap().requests, 1);
        let stats = gw.cache_stats();
        assert_eq!((stats.hits, stats.misses, stats.stores), (1, 1, 1), "{stats:?}");

        // A different request is a miss and the exhausted quota
        // rejects it before upstream.
        let r3 = gw.handle("openai", &temp0_body("different"), Some("caller-cache"));
        assert_eq!(r3.status, 429, "{}", r3.body);
        assert!(r3.body.contains("insufficient_quota"), "{}", r3.body);
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    #[test]
    fn cache_default_off_bypass_reasons_and_per_request_control() {
        let (base, seen) = scripted_upstream_full(|_| {
            (200, json_headers(), ok_body("answer"))
        });
        // Default: cache off, no cache headers, upstream every time.
        let gw = gateway_with("openai", base.clone());
        assert!(!gw.cache_config().enabled);
        for _ in 0..2 {
            let r = gw.handle("openai", &temp0_body("salam"), None);
            assert_eq!(r.status, 200);
            assert!(header_value(&r, "x-unified-cache").is_none(), "{:?}", r.headers);
        }
        assert_eq!(seen.lock().unwrap().len(), 2);

        let gw = gateway_with("openai", base)
            .with_cache(cache::CacheConfig::enabled());
        // Ineligible shapes bypass with a named reason.
        let no_temp = json!({"model":"m1",
            "messages":[{"role":"user","content":"salam"}]});
        let r = gw.handle("openai", &no_temp, None);
        assert_eq!(header_value(&r, "x-unified-cache").as_deref(), Some("BYPASS"));
        assert_eq!(header_value(&r, "x-unified-cache-bypass-reason").as_deref(),
                   Some("temperature_absent"));
        let mut hot = temp0_body("salam");
        hot["temperature"] = json!(0.7);
        let r = gw.handle("openai", &hot, None);
        assert_eq!(header_value(&r, "x-unified-cache-bypass-reason").as_deref(),
                   Some("temperature_not_zero"));
        let mut streamed = temp0_body("salam");
        streamed["stream"] = json!(true);
        let r = gw.handle("openai", &streamed, None);
        assert_eq!(r.content_type, "text/event-stream");
        assert_eq!(header_value(&r, "x-unified-cache-bypass-reason").as_deref(),
                   Some("streaming"));
        let mut with_tools = temp0_body("salam");
        with_tools["tools"] = json!([{"type":"function","function":{"name":"f"}}]);
        let r = gw.handle("openai", &with_tools, None);
        assert_eq!(header_value(&r, "x-unified-cache-bypass-reason").as_deref(),
                   Some("tools_present"));
        assert_eq!(seen.lock().unwrap().len(), 6, "a bypass was served from cache");

        // Per-request control: miss, bypass (upstream again, entry
        // kept), hit, refresh (upstream again), hit.
        let body = temp0_body("control");
        let r = gw.handle("openai", &body, None);
        assert_eq!(header_value(&r, "x-unified-cache").as_deref(), Some("MISS"));
        let bypass = vec![("x-unified-cache-control".into(), "bypass".into())];
        let r = gw.handle_with_headers("openai", &body, None, &bypass);
        assert_eq!(header_value(&r, "x-unified-cache").as_deref(), Some("BYPASS"));
        assert_eq!(header_value(&r, "x-unified-cache-bypass-reason").as_deref(),
                   Some("client_bypass"));
        let r = gw.handle("openai", &body, None);
        assert_eq!(header_value(&r, "x-unified-cache").as_deref(), Some("HIT"));
        let refresh = vec![("Cache-Control".into(), "no-cache".into())];
        let r = gw.handle_with_headers("openai", &body, None, &refresh);
        assert_eq!(header_value(&r, "x-unified-cache").as_deref(), Some("MISS"));
        let r = gw.handle("openai", &body, None);
        assert_eq!(header_value(&r, "x-unified-cache").as_deref(), Some("HIT"));
        assert_eq!(seen.lock().unwrap().len(), 9);

        // Auth scope: another key (and anonymous) never share the
        // entry; the same key hits.
        let r = gw.handle("openai", &body, Some("other-key"));
        assert_eq!(header_value(&r, "x-unified-cache").as_deref(), Some("MISS"));
        let r = gw.handle("openai", &body, Some("other-key"));
        assert_eq!(header_value(&r, "x-unified-cache").as_deref(), Some("HIT"));
        assert_eq!(seen.lock().unwrap().len(), 10);
    }

    #[test]
    fn cache_singleflight_coalesces_concurrent_identical_requests() {
        let (base, seen) = scripted_upstream_full(|_| {
            std::thread::sleep(Duration::from_millis(400));
            (200, json_headers(), ok_body("slow answer"))
        });
        let gw = Arc::new(gateway_with("openai", base)
            .with_rate_limits(BucketConfig::disabled(), BucketConfig::disabled())
            .with_cache(cache::CacheConfig::enabled()));
        let barrier = Arc::new(std::sync::Barrier::new(4));
        let mut joins = Vec::new();
        for _ in 0..4 {
            let gw = gw.clone();
            let barrier = barrier.clone();
            joins.push(std::thread::spawn(move || {
                barrier.wait();
                gw.handle("openai", &temp0_body("together"), Some("caller-flight"))
            }));
        }
        let mut sources = Vec::new();
        for join in joins {
            let resp = join.join().unwrap();
            assert_eq!(resp.status, 200, "{}", resp.body);
            assert!(resp.body.contains("slow answer"));
            sources.push(header_value(&resp, "x-unified-cache").unwrap_or_default());
        }
        // One leader reached upstream; the rest coalesced (or hit
        // the just-stored entry), and usage was recorded once.
        assert_eq!(seen.lock().unwrap().len(), 1, "singleflight leaked upstream");
        assert_eq!(sources.iter().filter(|s| *s == "MISS").count(), 1, "{sources:?}");
        assert!(sources.iter().any(|s| s == "COALESCED"), "{sources:?}");
        assert_eq!(gw.limiter.provider_usage("up-a").unwrap().requests, 1);
        assert_eq!(gw.limiter.key_usage(Some("caller-flight")).unwrap().requests, 1);
        let stats = gw.cache_stats();
        assert_eq!((stats.misses, stats.stores), (1, 1), "{stats:?}");
        assert!(stats.coalesced >= 1, "{stats:?}");
    }

    #[test]
    fn cache_errors_and_tool_calls_are_never_stored() {
        let calls = Arc::new(Mutex::new(0u32));
        let calls2 = calls.clone();
        let (base, seen) = scripted_upstream_full(move |_| {
            let mut n = calls2.lock().unwrap();
            *n += 1;
            match *n {
                1 => (500, json_headers(),
                      r#"{"error":{"message":"boom"}}"#.into()),
                2 => (200, json_headers(), ok_body("recovered")),
                _ => (200, json_headers(), json!({
                    "choices":[{"message":{"content":null,"tool_calls":[{
                        "id":"call_1","type":"function",
                        "function":{"name":"f","arguments":"{}"}}]},
                        "finish_reason":"tool_calls"}],
                    "usage":{"prompt_tokens":11,"completion_tokens":7}}).to_string()),
            }
        });
        let gw = gateway_with("openai", base)
            .with_breaker_config(BreakerConfig {
                failure_threshold: 100, ..Default::default() })
            .with_cache(cache::CacheConfig::enabled());
        let body = temp0_body("flaky");
        assert_eq!(gw.handle("openai", &body, None).status, 502);
        // The error was not stored: the retry reaches upstream.
        let r = gw.handle("openai", &body, None);
        assert_eq!(header_value(&r, "x-unified-cache").as_deref(), Some("MISS"));
        let r = gw.handle("openai", &body, None);
        assert_eq!(header_value(&r, "x-unified-cache").as_deref(), Some("HIT"));
        assert_eq!(seen.lock().unwrap().len(), 2);
        // A tool-call reply is never stored either.
        let tool_body = temp0_body("call a tool");
        for _ in 0..2 {
            let r = gw.handle("openai", &tool_body, None);
            assert_eq!(r.status, 200, "{}", r.body);
            assert_eq!(header_value(&r, "x-unified-cache").as_deref(), Some("MISS"));
        }
        assert_eq!(seen.lock().unwrap().len(), 4);
    }

    #[test]
    fn guardrails_pre_masks_pii_and_secret_before_upstream_and_cache() {
        let (base, seen) = scripted_upstream_full(|_| {
            (200, json_headers(), ok_body("masked ok"))
        });
        let path = std::env::temp_dir().join(format!(
            "unified-gateway-guardrails-{}-{}.jsonl",
            std::process::id(), unified_core::now_ms()));
        let _ = std::fs::remove_file(&path);
        let mut gw = gateway_with("openai", base)
            .with_cache(cache::CacheConfig::enabled());
        gw.bugs = BugMonitor::with_path(path.clone());
        let body = temp0_body(
            "mail ali.example@gmail.com, call +93 700 123 456, \
             api_key = \"s3cr3t-value-123456\" please");
        let r1 = gw.handle("openai", &body, None);
        assert_eq!(r1.status, 200, "{}", r1.body);
        assert_eq!(header_value(&r1, "x-unified-cache").as_deref(), Some("MISS"));
        // What the upstream actually received is the masked text.
        let raw = seen.lock().unwrap()[0].clone();
        for leaked in ["ali.example@gmail.com", "+93 700 123 456",
                       "s3cr3t-value-123456"] {
            assert!(!raw.contains(leaked), "upstream saw raw {leaked}: {raw}");
        }
        for placeholder in ["[PII:email:1]", "[PII:phone:1]",
                            "[SECRET:secret_assignment:1]"] {
            assert!(raw.contains(placeholder),
                    "upstream missing {placeholder}: {raw}");
        }
        // Identical request: hit, upstream untouched.
        let r2 = gw.handle("openai", &body, None);
        assert_eq!(header_value(&r2, "x-unified-cache").as_deref(), Some("HIT"));
        // A different raw email masks to the same text, so it hits
        // the same entry: the masked form is what was cached.
        let other = temp0_body(
            "mail someone.else@example.org, call +93 700 123 456, \
             api_key = \"s3cr3t-value-123456\" please");
        let r3 = gw.handle("openai", &other, None);
        assert_eq!(header_value(&r3, "x-unified-cache").as_deref(), Some("HIT"),
                   "{:?}", r3.headers);
        assert_eq!(seen.lock().unwrap().len(), 1);
        // The monitor recorded kinds only, never the raw values.
        let monitor = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(monitor.contains("guardrail"), "{monitor}");
        assert!(!monitor.contains("ali.example"), "{monitor}");
        assert!(!monitor.contains("s3cr3t"), "{monitor}");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn guardrails_blocked_pre_is_400_fa_en_without_upstream() {
        let (base, seen) = scripted_upstream_full(|_| {
            (200, json_headers(), ok_body("never"))
        });
        let gw = gateway_with("openai", base.clone()).with_guardrails(
            guardrails::GuardrailConfig {
                deny_phrases: vec!["internal codename".into()],
                ..Default::default()
            });
        let body = json!({"model":"m1","messages":[
            {"role":"user","content":"the Internal Codename leaks"}]});
        let r = gw.handle("openai", &body, None);
        assert_eq!(r.status, 400, "{}", r.body);
        assert!(r.body.contains("guardrail_blocked"), "{}", r.body);
        assert!(r.body.contains("blocked by guardrail"), "{}", r.body);
        assert!(r.body.contains("blocked by guardrail"), "{}", r.body);
        assert!(!r.body.contains("Codename"), "{}", r.body);
        // Anthropic shape too.
        let r = gw.handle("anthropic", &body, None);
        assert_eq!(r.status, 400, "{}", r.body);
        assert!(r.body.contains("\"type\":\"error\""), "{}", r.body);
        assert_eq!(seen.lock().unwrap().len(), 0, "blocked prompt reached upstream");

        // Operator-configured PII block instead of mask.
        let gw = gateway_with("openai", base).with_guardrails(
            guardrails::GuardrailConfig {
                pii_action: guardrails::Action::Block,
                ..Default::default()
            });
        let r = gw.handle("openai", &temp0_body("mail ali.example@gmail.com"), None);
        assert_eq!(r.status, 400, "{}", r.body);
        assert!(r.body.contains("guardrail_blocked"), "{}", r.body);
        assert!(!r.body.contains("ali.example"), "{}", r.body);
        assert_eq!(seen.lock().unwrap().len(), 0);
    }

    #[test]
    fn guardrails_post_masks_buffered_reply_and_block_never_fails_over() {
        // Masked post: the client (and the cache) see placeholders.
        let (base, seen) = scripted_upstream_full(|_| {
            (200, json_headers(), ok_body(
                "write to ali.example@gmail.com, password: hunter2hunter2"))
        });
        let gw = gateway_with("openai", base)
            .with_cache(cache::CacheConfig::enabled());
        let body = temp0_body("contact info?");
        let r1 = gw.handle("openai", &body, None);
        assert_eq!(r1.status, 200, "{}", r1.body);
        assert!(!r1.body.contains("ali.example"), "{}", r1.body);
        assert!(!r1.body.contains("hunter2"), "{}", r1.body);
        assert!(r1.body.contains("[PII:email:1]"), "{}", r1.body);
        assert!(r1.body.contains("[SECRET:secret_assignment:1]"), "{}", r1.body);
        let r2 = gw.handle("openai", &body, None);
        assert_eq!(header_value(&r2, "x-unified-cache").as_deref(), Some("HIT"));
        assert!(!r2.body.contains("ali.example"), "{}", r2.body);
        assert_eq!(seen.lock().unwrap().len(), 1);

        // Blocked post: 400, no failover to the echo fallback, and
        // the blocked reply is not cached (repeat reaches upstream).
        let (base, seen) = scripted_upstream_full(|_| {
            (200, json_headers(), ok_body("the internal codename is x"))
        });
        let mut cfg = Config::default();
        cfg.providers = vec![upstream_provider("up-a", base, 1), echo_fallback(2)];
        let gw = Gateway::new(cfg)
            .with_guardrails(guardrails::GuardrailConfig {
                deny_phrases: vec!["internal codename".into()],
                ..Default::default()
            })
            .with_cache(cache::CacheConfig::enabled());
        for _ in 0..2 {
            let r = gw.handle("openai", &temp0_body("tell me"), None);
            assert_eq!(r.status, 400, "{}", r.body);
            assert!(r.body.contains("guardrail_blocked"), "{}", r.body);
            assert!(r.body.contains("blocked by guardrail"), "{}", r.body);
        }
        assert_eq!(seen.lock().unwrap().len(), 2);
    }

    #[test]
    fn guardrails_default_on_opt_out_and_streaming_pre_check() {
        // Default on: the echo provider only ever sees masked text.
        let gw = Gateway::new(Config::default());
        assert!(gw.guardrails_config().is_some());
        let (s, v) = gw.openai_chat(&json!({"model":"echo-1","messages":[
            {"role":"user","content":"mail ali.example@gmail.com"}]}));
        assert_eq!(s, 200, "{v}");
        let content = v["choices"][0]["message"]["content"].as_str().unwrap();
        assert!(content.contains("[PII:email:1]"), "{content}");
        assert!(!content.contains("ali.example"), "{content}");
        // Explicit opt-out passes text through untouched.
        let gw = Gateway::new(Config::default()).without_guardrails();
        assert!(gw.guardrails_config().is_none());
        let (s, v) = gw.openai_chat(&json!({"model":"echo-1","messages":[
            {"role":"user","content":"mail ali.example@gmail.com"}]}));
        assert_eq!(s, 200, "{v}");
        assert!(v["choices"][0]["message"]["content"].as_str().unwrap()
            .contains("ali.example@gmail.com"));

        // Streaming ingress: pre-check masks before the echo stream,
        // and a block is a buffered 400 JSON, never an SSE stream.
        let gw = Gateway::new(Config::default()).with_guardrails(
            guardrails::GuardrailConfig {
                deny_phrases: vec!["internal codename".into()],
                ..Default::default()
            });
        let mut frames: Vec<String> = Vec::new();
        let resp = gw.handle_streaming(
            "openai",
            &json!({"model":"echo-1","stream":true,"messages":[
                {"role":"user","content":"mail ali.example@gmail.com"}]}),
            None,
            &mut |_, _, _| Ok(()),
            &mut |frame| { frames.push(frame.to_string()); Ok(()) },
        );
        assert_eq!(resp.status, 200);
        assert!(resp.streamed);
        let streamed = frames.concat();
        assert!(!streamed.contains("ali.example"), "{streamed}");
        assert!(streamed.contains("[PII:email:1]"), "{streamed}");
        let resp = gw.handle_streaming(
            "openai",
            &json!({"model":"echo-1","stream":true,"messages":[
                {"role":"user","content":"the internal codename"}]}),
            None,
            &mut |_, _, _| Ok(()),
            &mut |_| Ok(()),
        );
        assert_eq!(resp.status, 400);
        assert!(!resp.streamed);
        assert!(resp.body.as_deref().unwrap_or("").contains("guardrail_blocked"));
    }

    #[test]
    fn cache_and_guardrail_env_config_is_opt_in_and_fail_safe() {
        let env = |pairs: &[(&str, &str)]| {
            let map: HashMap<String, String> = pairs.iter()
                .map(|(k, v)| (k.to_string(), v.to_string())).collect();
            move |name: &str| map.get(name).cloned()
        };
        // Cache: off by default, explicit opt-in, TTL override.
        assert!(!cache_config_from_env(env(&[])).enabled);
        assert!(!cache_config_from_env(env(&[("UNIFIED_GATEWAY_CACHE", "0")])).enabled);
        let on = cache_config_from_env(env(&[
            ("UNIFIED_GATEWAY_CACHE", "1"),
            ("UNIFIED_GATEWAY_CACHE_TTL_SECS", "60"),
        ]));
        assert!(on.enabled);
        assert_eq!(on.ttl, Duration::from_secs(60));
        let bad_ttl = cache_config_from_env(env(&[
            ("UNIFIED_GATEWAY_CACHE", "true"),
            ("UNIFIED_GATEWAY_CACHE_TTL_SECS", "soon"),
        ]));
        assert!(bad_ttl.enabled);
        assert_eq!(bad_ttl.ttl, cache::CacheConfig::enabled().ttl);
        // Guardrails: on by default, explicit off, JSON config, and
        // malformed JSON keeps the defaults instead of disabling.
        let (g, err) = guardrails_from_env(env(&[]));
        assert!(g.is_some() && err.is_none());
        let (g, _) = guardrails_from_env(env(&[("UNIFIED_GATEWAY_GUARDRAILS", "off")]));
        assert!(g.is_none());
        let (g, err) = guardrails_from_env(env(&[
            ("UNIFIED_GATEWAY_GUARDRAILS_JSON",
             r#"{"pii_action":"block","deny_phrases":["x"]}"#),
        ]));
        assert!(err.is_none());
        let config = g.unwrap().config;
        assert_eq!(config.pii_action, guardrails::Action::Block);
        assert_eq!(config.deny_phrases, vec!["x".to_string()]);
        let (g, err) = guardrails_from_env(env(&[
            ("UNIFIED_GATEWAY_GUARDRAILS_JSON", "{broken"),
        ]));
        assert!(g.is_some(), "malformed config must not disable guardrails");
        assert!(err.is_some());
        // Hedging (wave 14): off by default, env opt-in with
        // tuning, config-file section, env wins over file, and
        // anything invalid is an error (caller keeps it disabled).
        assert!(!hedge_config_from(env(&[]), None).unwrap().enabled);
        let on = hedge_config_from(env(&[
            ("UNIFIED_GATEWAY_HEDGE", "1"),
            ("UNIFIED_GATEWAY_HEDGE_DELAY_MS", "80"),
            ("UNIFIED_GATEWAY_HEDGE_MAX_ATTEMPTS", "3"),
        ]), None).unwrap();
        assert!(on.enabled);
        assert_eq!((on.delay_ms, on.max_attempts), (80, 3));
        let file = json!({"hedging": {"enabled": true, "delay_ms": 40}});
        let from_file = hedge_config_from(env(&[]), Some(&file)).unwrap();
        assert!(from_file.enabled);
        assert_eq!((from_file.delay_ms, from_file.max_attempts), (40, 2));
        let env_off = hedge_config_from(
            env(&[("UNIFIED_GATEWAY_HEDGE", "off")]), Some(&file)).unwrap();
        assert!(!env_off.enabled);
        assert!(hedge_config_from(
            env(&[("UNIFIED_GATEWAY_HEDGE", "maybe")]), None).is_err());
        assert!(hedge_config_from(env(&[
            ("UNIFIED_GATEWAY_HEDGE", "1"),
            ("UNIFIED_GATEWAY_HEDGE_DELAY_MS", "soon"),
        ]), None).is_err());
        assert!(hedge_config_from(env(&[
            ("UNIFIED_GATEWAY_HEDGE", "1"),
            ("UNIFIED_GATEWAY_HEDGE_MAX_ATTEMPTS", "0"),
        ]), None).is_err());
        let bad_file = json!({"hedging": {"enabled": "yes"}});
        assert!(hedge_config_from(env(&[]), Some(&bad_file)).is_err());
        // Sanitized clamps: delay at most 60 s, attempts at most 4.
        let clamped = hedge_config_from(env(&[
            ("UNIFIED_GATEWAY_HEDGE", "true"),
            ("UNIFIED_GATEWAY_HEDGE_DELAY_MS", "999999"),
            ("UNIFIED_GATEWAY_HEDGE_MAX_ATTEMPTS", "99"),
        ]), None).unwrap();
        assert_eq!((clamped.delay_ms, clamped.max_attempts), (60_000, 4));
    }

    #[test]
    fn guardrails_post_checks_buffered_reply_on_streaming_ingress() {
        use std::io::Write as _;
        // Upstream answers JSON despite stream:true: the reply is
        // buffered, so post-call guardrails mask/block it before
        // any SSE byte is committed.
        let reply = |text: &'static str| {
            streaming_upstream(move |sock| {
                let body = ok_body(text);
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len());
                let _ = sock.write_all(resp.as_bytes());
            })
        };
        let body = json!({"model":"m1","stream":true,"messages":[
            {"role":"user","content":"contact?"}]});
        let (base, _seen) = reply("mail ali.example@gmail.com");
        let gw = gateway_with("openai", base);
        let mut frames: Vec<String> = Vec::new();
        let resp = gw.handle_streaming(
            "openai", &body, None,
            &mut |_, _, _| Ok(()),
            &mut |frame| { frames.push(frame.to_string()); Ok(()) },
        );
        assert_eq!(resp.status, 200);
        assert!(resp.streamed);
        let streamed = frames.concat();
        assert!(!streamed.contains("ali.example"), "{streamed}");
        assert!(streamed.contains("[PII:email:1]"), "{streamed}");

        let (base, _seen) = reply("the internal codename is x");
        let gw = gateway_with("openai", base).with_guardrails(
            guardrails::GuardrailConfig {
                deny_phrases: vec!["internal codename".into()],
                ..Default::default()
            });
        let resp = gw.handle_streaming(
            "openai", &body, None,
            &mut |_, _, _| Ok(()),
            &mut |_| Ok(()),
        );
        assert_eq!(resp.status, 400);
        assert!(!resp.streamed, "blocked reply must not commit SSE");
        assert!(resp.body.as_deref().unwrap_or("").contains("guardrail_blocked"));
    }

    // -- Wave 9: virtual keys / embeddings / routing strategy wiring --

    fn vk_gateway(required: bool) -> (Gateway, Arc<virtual_keys::VirtualKeyStore>) {
        let store = Arc::new(virtual_keys::VirtualKeyStore::in_memory());
        let gw = Gateway::new(Config::default())
            .with_virtual_keys(store.clone(), required)
            .with_admin_token(Some("admin-secret".into()));
        (gw, store)
    }

    fn make_key(
        store: &virtual_keys::VirtualKeyStore,
        limits: virtual_keys::Limits,
    ) -> virtual_keys::CreatedKey {
        store.create_key(virtual_keys::KeySpec {
            label: "agent".into(), limits, ..Default::default()
        }, virtual_keys::now_secs()).unwrap()
    }

    #[test]
    fn virtual_key_required_valid_revoked_admin_flow() {
        let (gw, _store) = vk_gateway(true);
        // Anonymous and non-virtual credentials are rejected.
        let resp = gw.handle("openai", &echo_body(), None);
        assert_eq!(resp.status, 401);
        assert!(resp.body.contains("virtual_key_required"), "{}", resp.body);
        assert_eq!(gw.handle("openai", &echo_body(), Some("plain-key")).status, 401);
        assert_eq!(gw.handle("openai", &echo_body(),
            Some("sk-000000000000000000000000000000000000000000000000")).status, 401);
        // Admin endpoints: no/wrong token rejected, right token creates.
        let create = json!({"label": "agent-1", "models": ["echo-1"]});
        assert_eq!(gw.handle_http("POST", "/admin/virtual-keys", &[], &create).status, 401);
        assert_eq!(gw.handle_http("POST", "/admin/virtual-keys",
            &[("x-unified-token".into(), "wrong".into())], &create).status, 401);
        let admin = [("x-unified-token".to_string(), "admin-secret".to_string())];
        let resp = gw.handle_http("POST", "/admin/virtual-keys", &admin, &create);
        assert_eq!(resp.status, 201, "{}", resp.body);
        let created: Value = serde_json::from_str(&resp.body).unwrap();
        let raw = created["key"].as_str().unwrap().to_string();
        let id = created["id"].as_str().unwrap().to_string();
        assert!(raw.starts_with("sk-"));
        // Valid key works via Bearer and x-api-key; key id header rides.
        let resp = gw.handle_http("POST", "/v1/chat/completions",
            &[("Authorization".into(), format!("Bearer {raw}"))], &echo_body());
        assert_eq!(resp.status, 200, "{}", resp.body);
        assert!(resp.headers.iter().any(|(k, v)| k == "x-unified-key-id" && v == &id));
        let resp = gw.handle_http("POST", "/v1/chat/completions",
            &[("x-api-key".into(), raw.clone())], &echo_body());
        assert_eq!(resp.status, 200, "{}", resp.body);
        // Model allowlist enforced.
        let resp = gw.handle("openai",
            &json!({"model":"other","messages":[{"role":"user","content":"x"}]}),
            Some(&raw));
        assert_eq!(resp.status, 403);
        assert!(resp.body.contains("model_not_allowed"), "{}", resp.body);
        // List never carries the raw key or its hash.
        let resp = gw.handle_http("GET", "/admin/virtual-keys", &admin, &json!({}));
        assert_eq!(resp.status, 200);
        assert!(!resp.body.contains(&raw), "{}", resp.body);
        assert!(!resp.body.contains("hash"), "{}", resp.body);
        // Revoke, then the key is dead with a structured code.
        let resp = gw.handle_http("POST", "/admin/virtual-keys/revoke",
            &admin, &json!({"id": id}));
        assert_eq!(resp.status, 200, "{}", resp.body);
        let resp = gw.handle("openai", &echo_body(), Some(&raw));
        assert_eq!(resp.status, 401);
        assert!(resp.body.contains("key_revoked"), "{}", resp.body);
        // No admin token configured: endpoints fail closed, never open.
        let gw2 = Gateway::new(Config::default())
            .with_virtual_keys(
                Arc::new(virtual_keys::VirtualKeyStore::in_memory()), true);
        let resp = gw2.handle_http("POST", "/admin/virtual-keys", &admin, &create);
        assert_eq!(resp.status, 503);
        assert!(resp.body.contains("admin_token_not_configured"), "{}", resp.body);
    }

    #[test]
    fn virtual_key_budget_rate_and_settle_accounting() {
        let (gw, store) = vk_gateway(true);
        let gw = gw.with_price_map(ledger::PriceMap::from_json(
            r#"{"models":{"echo-1":{"input_per_1m":1000.0,"output_per_1m":1000.0}}}"#,
        ).unwrap());
        // Tiny budget: the pre-call estimate already exceeds it.
        let poor = make_key(&store, virtual_keys::Limits {
            budget_micros: Some(1_000), ..Default::default()
        });
        let resp = gw.handle("openai", &echo_body(), Some(&poor.raw_key));
        assert_eq!(resp.status, 429, "{}", resp.body);
        assert!(resp.body.contains("quota_exceeded"), "{}", resp.body);
        // Generous budget: served, settled with actual priced cost.
        let rich = make_key(&store, virtual_keys::Limits {
            budget_micros: Some(10_000_000), ..Default::default()
        });
        let resp = gw.handle("openai", &echo_body(), Some(&rich.raw_key));
        assert_eq!(resp.status, 200, "{}", resp.body);
        assert!(resp.headers.iter()
            .any(|(k, _)| k == "x-unified-budget-remaining"));
        let usage = store.usage_snapshot(
            virtual_keys::Scope::Key, &rich.id, virtual_keys::now_secs()).unwrap();
        assert!(usage.spent_micros > 0, "{usage:?}");
        assert_eq!(usage.rpm_used, 1);
        // RPM limit: second request inside the minute is rejected.
        let limited = make_key(&store, virtual_keys::Limits {
            rpm: Some(1), ..Default::default()
        });
        assert_eq!(gw.handle("openai", &echo_body(), Some(&limited.raw_key)).status, 200);
        let resp = gw.handle("openai", &echo_body(), Some(&limited.raw_key));
        assert_eq!(resp.status, 429, "{}", resp.body);
        assert!(resp.body.contains("rate_limit_exceeded"), "{}", resp.body);
        assert!(resp.headers.iter().any(|(k, _)| k == "Retry-After"));
        // Unpriced model + $ budget fails closed (no price entry).
        let (gw2, store2) = vk_gateway(true);
        let unpriced = make_key(&store2, virtual_keys::Limits {
            budget_micros: Some(10_000_000), ..Default::default()
        });
        let resp = gw2.handle("openai", &echo_body(), Some(&unpriced.raw_key));
        assert_eq!(resp.status, 400, "{}", resp.body);
        assert!(resp.body.contains("cost_estimate_required"), "{}", resp.body);
    }

    #[test]
    fn embeddings_round_trip_mock_upstream_and_fail_closed() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        std::thread::spawn(move || {
            if let Ok((mut sock, _)) = listener.accept() {
                let mut buf = vec![0u8; 16384];
                let n = sock.read(&mut buf).unwrap_or(0);
                let _ = tx.send(String::from_utf8_lossy(&buf[..n]).to_string());
                let body = r#"{"object":"list","data":[{"object":"embedding","index":0,"embedding":[0.25,0.5,0.75]}],"model":"mock-embed","usage":{"prompt_tokens":3,"total_tokens":3}}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len());
                let _ = sock.write_all(resp.as_bytes());
            }
        });
        let mut cfg = Config::default();
        cfg.providers.push(ProviderConfig {
            id: "mock-embed-provider".into(), kind: "openai".into(),
            base_url: format!("http://127.0.0.1:{port}"), api_key_env: None,
            models: vec!["mock-embed".into()], priority: 1, enabled: true,
        });
        let store = Arc::new(virtual_keys::VirtualKeyStore::in_memory());
        let gw = Gateway::new(cfg).with_virtual_keys(store.clone(), true);
        gw.register_embedding_model(embeddings::EmbeddingModel::openai(
            "mock-embed-provider", "mock-embed"));
        let key = make_key(&store, virtual_keys::Limits::default());
        let body = json!({"model": "mock-embed", "input": "salam"});
        // No key: rejected before upstream.
        assert_eq!(gw.embeddings(&body, None).status, 401);
        // Chat-only and unknown models fail closed.
        let resp = gw.embeddings(
            &json!({"model": "echo-1", "input": "x"}), Some(&key.raw_key));
        assert_eq!(resp.status, 400, "{}", resp.body);
        assert!(resp.body.contains("embedding_not_supported"), "{}", resp.body);
        assert_eq!(gw.embeddings(
            &json!({"model": "nope", "input": "x"}), Some(&key.raw_key)).status, 404);
        // Round-trip through the mock upstream.
        let resp = gw.handle_http("POST", "/v1/embeddings",
            &[("Authorization".into(), format!("Bearer {}", key.raw_key))], &body);
        assert_eq!(resp.status, 200, "{}", resp.body);
        let v: Value = serde_json::from_str(&resp.body).unwrap();
        assert_eq!(v["data"][0]["embedding"], json!([0.25, 0.5, 0.75]));
        assert_eq!(v["usage"]["prompt_tokens"], 3);
        assert!(resp.headers.iter()
            .any(|(k, val)| k == "x-provider" && val == "mock-embed-provider"));
        let captured = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(captured.starts_with("POST /v1/embeddings"), "{captured}");
        // Models list carries capabilities.
        let models = gw.models();
        let rows = models["data"].as_array().unwrap();
        assert!(rows.iter().any(|r| r["id"] == "mock-embed"
            && r["capabilities"].as_array().unwrap()
                .iter().any(|c| c == "embedding")), "{models}");
        assert!(rows.iter().any(|r| r["id"] == "echo-1"
            && r["capabilities"].as_array().unwrap()
                .iter().any(|c| c == "chat")), "{models}");
    }

    #[test]
    fn routing_strategy_selection_from_config_and_spread() {
        // Config parsing: env name, env JSON, file section, invalid.
        let from_name = routing_config_from(
            |n| (n == "UNIFIED_GATEWAY_ROUTING_STRATEGY")
                .then(|| "least-busy".to_string()), None).unwrap().unwrap();
        assert_eq!(from_name.strategy, RoutingStrategy::LeastBusy);
        assert!(routing_config_from(
            |n| (n == "UNIFIED_GATEWAY_ROUTING_STRATEGY")
                .then(|| "bogus".to_string()), None).is_err());
        let file = json!({"routing": {"strategy": "weighted"}});
        let from_file = routing_config_from(|_| None, Some(&file)).unwrap().unwrap();
        assert_eq!(from_file.strategy, RoutingStrategy::Weighted);
        let (keys_file, required) = virtual_keys_config_from(
            |_| None,
            Some(&json!({"virtual_keys": {"file": "keys.json", "required": true}})));
        assert_eq!(keys_file.as_deref(), Some("keys.json"));
        assert!(required);
        let (models, providers) = embedding_config_from(
            |n| match n {
                "UNIFIED_GATEWAY_EMBEDDING_MODELS" =>
                    Some("p1:m1,p2:m2:ollama".to_string()),
                "UNIFIED_GATEWAY_EMBEDDING_UPSTREAM" =>
                    Some("http://127.0.0.1:9".to_string()),
                "UNIFIED_GATEWAY_EMBEDDING_MODEL" => Some("m3".to_string()),
                _ => None,
            }, None);
        assert_eq!(models.len(), 3);
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].id, "embedding-upstream");

        // Behaviour: strict priority always picks the first tier
        // member; weighted spreads across the same-priority tier.
        let two_echo = || {
            let mut cfg = Config::default();
            cfg.providers = vec![
                ProviderConfig {
                    id: "echo-a".into(), kind: "echo".into(),
                    base_url: String::new(), api_key_env: None,
                    models: vec!["echo-1".into()], priority: 1, enabled: true,
                },
                ProviderConfig {
                    id: "echo-b".into(), kind: "echo".into(),
                    base_url: String::new(), api_key_env: None,
                    models: vec!["echo-1".into()], priority: 1, enabled: true,
                },
            ];
            cfg
        };
        let gw = Gateway::new(two_echo());
        assert_eq!(gw.routing_strategy(), RoutingStrategy::StrictPriority);
        for _ in 0..5 {
            assert_eq!(gw.openai_chat(&echo_body()).1["x_provider"], "echo-a");
        }
        let gw = Gateway::new(two_echo())
            .with_routing_strategy(RoutingStrategy::Weighted);
        assert_eq!(gw.routing_strategy(), RoutingStrategy::Weighted);
        let mut seen = std::collections::HashSet::new();
        for _ in 0..40 {
            let (status, v) = gw.openai_chat(&echo_body());
            assert_eq!(status, 200);
            seen.insert(v["x_provider"].as_str().unwrap().to_string());
        }
        assert_eq!(seen.len(), 2, "weighted must spread: {seen:?}");
    }
}
