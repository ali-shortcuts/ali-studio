//! MCP hygiene pack (wave 7, lane I) — pure protocol-surface logic for
//! the `unified mcp` stdio server. No I/O, no dispatch, no state: every
//! function here builds or validates JSON values so lane A (owner of
//! `main.rs`) can wire it into the existing loop without this module
//! ever touching a socket, a file, or a provider.
//!
//! Baseline: MCP `2025-06-18` (structured tool output, elicitation,
//! resource links), with negotiation down to `2025-03-26` (tool
//! annotations) and `2024-11-05` (the version the server shipped on).
//! Sampling and roots are deliberately **not** implemented: both are
//! deprecated upstream (2026-07-28 revision), so client offers of them
//! are recorded in [`ClientCapabilities`] and otherwise ignored —
//! provider calls go through the gateway, directories through explicit
//! tool parameters / config, exactly as the research note prescribes
//! (`docs/research/mcp-browser-patterns.md` §2, proposal #12: never).
//!
//! What this fixes versus the shipped surface: hard-coded
//! `2024-11-05` with no negotiation, no `ping`, 13 core tools with
//! empty `inputSchema`s, all 192 tools (13 core + 179 `ali-studio/*`)
//! listed up front, and text-only results with stringified JSON.
//!
//! # Integration note for lane A (`main.rs`)
//!
//! 1. Declare `mod mcp_hygiene;` and parse the profile once at MCP
//!    start: `let profile = mcp_hygiene::ToolProfile::from_args(args)`
//!    (on `Err`, print the message and exit non-zero; absent flag =
//!    [`ToolProfile::All`], which lists 16 tools and keeps every tool
//!    reachable, media via search — the old 192-tool list is gone).
//! 2. `initialize` → [`initialize_result_with_profile`]`(params,
//!    profile)`; keep [`client_capabilities`]`(params)` for the
//!    session (elicitation gate). Answer `ping` with [`ping_result`].
//!    Notifications (`notifications/initialized`, …) still get no reply.
//! 3. `tools/list` → [`tools_list`]`(profile)` (deterministic order,
//!    media catalogue never listed wholesale).
//! 4. `tools/call`: first try [`handle_meta_tool`]`(name, arguments,
//!    &catalogue, profile)` where `catalogue =
//!    mcp_hygiene::catalogue(media_tools_array)`. `Some(Ok(Result(v)))`
//!    is the reply; `Some(Ok(Dispatch(r)))` means dispatch `r.name`
//!    with `r.arguments` through the existing match; `Some(Err(e))`
//!    is a tool error reply ([`tool_result_error`]). For direct calls
//!    use [`resolve_tool_call`] to enforce the profile before dispatch.
//!    Optionally gate core tools with [`validate_core_arguments`]
//!    (opt-in: it rejects unknown arguments, which older hosts may
//!    still send — enable only when ready to be strict).
//! 5. Wrap dispatch outcomes with [`tool_result_ok`]`(name, value)`
//!    (adds `structuredContent`, keeps the JSON text block for older
//!    clients) and failures with [`tool_result_error`].
//! 6. `resources/list` → [`resources_list`], `resources/templates/list`
//!    → [`resource_templates_list`], `resources/read` →
//!    [`parse_resource_uri`] then build the payload from live state
//!    (`status()`, `unified_website::sites()`, monitor tail, …) and
//!    reply [`resource_contents`]; unknown URI → JSON-RPC error
//!    [`resource_not_found_error`]. `prompts/list` → [`prompts_list`],
//!    `prompts/get` → [`prompt_get`].
//! 7. Elicitation builders produce server→client `elicitation/create`
//!    requests. The current stdio loop is synchronous request/reply,
//!    so actually sending one needs pending-request correlation in
//!    lane A's loop, and only when
//!    [`elicitation_supported`]`(&caps)` is true; decline/cancel must
//!    fail closed. Never elicit passwords or tokens — sign-in happens
//!    in the site's own browser tab ([`elicit_sign_in_handoff`]).
//!
//! Honesty caps: this module does not implement Streamable HTTP,
//! tasks, URL-mode elicitation (2025-11-25), icons, or downstream MCP
//! client/gateway behaviour; media tool definitions pass through from
//! the Ali Studio catalogue unchanged (no invented schemas or
//! annotations for them).

use serde_json::{json, Value};
use std::collections::HashMap;

/// Newest MCP revision this server implements.
pub const PROTOCOL_LATEST: &str = "2025-06-18";
/// Revisions accepted during negotiation, newest first. Anything else
/// is answered with [`PROTOCOL_LATEST`] and the client decides whether
/// to continue (per spec lifecycle rules).
pub const SUPPORTED_PROTOCOL_VERSIONS: [&str; 3] =
    ["2025-06-18", "2025-03-26", "2024-11-05"];
pub const SERVER_NAME: &str = "unified";
/// Two-number version, per project rule (never `0.1.0` user-visible).
pub const SERVER_VERSION: &str = "0.1";

/// Bound a caller-controlled string (tool name, unknown argument key,
/// method, URI, profile) before echoing it in an MCP error message:
/// at most 64 chars, control characters neutralised (no log/terminal
/// injection), secret-shaped values (`token=...`, `Bearer ...`, ...)
/// redacted whole. Short ordinary names pass through unchanged, so
/// existing error text for real typos is identical.
pub(crate) fn bounded_echo(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    if ["token=", "token:", "password=", "password:", "passwd=",
        "secret=", "secret:", "api_key=", "api_key:", "api-key=",
        "api-key:", "authorization:", "cookie:", "bearer "]
        .iter().any(|m| lower.contains(m))
    {
        return "***redacted***".to_string();
    }
    let mut out: String = text.chars().take(64)
        .map(|c| if c.is_control() { '?' } else { c })
        .collect();
    if text.chars().count() > 64 {
        out.push_str("...");
    }
    out
}

pub const ERR_METHOD_NOT_FOUND: i64 = -32601;
pub const ERR_INVALID_PARAMS: i64 = -32602;
pub const ERR_INTERNAL: i64 = -32603;
/// MCP-specific: resource not found (`resources/read`).
pub const ERR_RESOURCE_NOT_FOUND: i64 = -32002;

/// The 19 unified core tools, in deterministic listing order. The
/// last five (wave 15) wire the skills registry, native brain, agent
/// training pack and engine detection into MCP; before that they
/// were CLI/web-only surfaces an MCP host could not reach.
pub const CORE_TOOL_NAMES: [&str; 19] = [
    "unified_status",
    "gateway_models",
    "gateway_chat",
    "website_sites",
    "website_chat",
    "orchestration_verify",
    "memory_remember",
    "memory_recall",
    "news_parse",
    "news_fetch",
    "scanner_scan",
    "scanner_apk",
    "media_doctor",
    "media_tools",
    "skills_search",
    "brain_predict",
    "agent_summary",
    "agent_prompt",
    "engines_status",
];

/// Meta-tools that keep the 179-tool media catalogue out of the
/// model's context until searched for (no `tools/search` exists in
/// the MCP spec; this is the aggregator pattern turned inward).
pub const META_TOOL_NAMES: [&str; 3] = [
    "unified_tool_search",
    "unified_tool_describe",
    "unified_tool_call",
];

/// Website-model site ids accepted by `website_chat` (mirrors
/// `unified_website::sites()`; update both together).
pub const WEBSITE_SITE_IDS: [&str; 8] = [
    "duckai", "gemma", "deepseek", "g4f", "askai", "t3-chat", "infinall", "arena",
];

// ---------------------------------------------------------------------------
// Version negotiation, capabilities, initialize, ping
// ---------------------------------------------------------------------------

/// Echo the client's requested version when supported; otherwise
/// answer with our latest. Never echoes an unknown version back.
pub fn negotiate_protocol_version(requested: Option<&str>) -> &'static str {
    match requested {
        Some(v) => SUPPORTED_PROTOCOL_VERSIONS
            .iter()
            .find(|s| **s == v)
            .copied()
            .unwrap_or(PROTOCOL_LATEST),
        None => PROTOCOL_LATEST,
    }
}

/// What the client offered in `initialize` params. `sampling_offered`
/// and `roots_offered` are recorded only so lane A can log them; both
/// features are deprecated upstream and are never used.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClientCapabilities {
    pub elicitation: bool,
    pub sampling_offered: bool,
    pub roots_offered: bool,
}

pub fn client_capabilities(initialize_params: &Value) -> ClientCapabilities {
    let caps = &initialize_params["capabilities"];
    // A capability is offered only as an object (possibly empty);
    // null/false/string values are not a declaration and must never
    // enable elicitation.
    let offered = |key: &str| caps.get(key).map(Value::is_object).unwrap_or(false);
    ClientCapabilities {
        elicitation: offered("elicitation"),
        sampling_offered: offered("sampling"),
        roots_offered: offered("roots"),
    }
}

/// Only ever send an elicitation request when this is true.
pub fn elicitation_supported(caps: &ClientCapabilities) -> bool {
    caps.elicitation
}

/// Server capabilities, declared honestly: listChanged is false
/// everywhere (the catalogue is static per process), resources do not
/// support subscriptions, and no logging/sampling/roots are offered.
pub fn server_capabilities() -> Value {
    json!({
        "tools": { "listChanged": false },
        "resources": { "subscribe": false, "listChanged": false },
        "prompts": { "listChanged": false }
    })
}

pub fn initialize_result(initialize_params: &Value) -> Value {
    initialize_result_with_profile(initialize_params, ToolProfile::default())
}

pub fn initialize_result_with_profile(
    initialize_params: &Value,
    profile: ToolProfile,
) -> Value {
    initialize_result_with_count(
        initialize_params, profile, profile.listed_tool_names().len())
}

/// Initialize result with the caller's true listed-tool count.
/// The binary registers extra tools (telegram/probe/behavior/code/
/// ext/snapshot) on top of this module's core list; wave 21 verify
/// found instructions claiming the core count (22) while
/// tools/list returned 67. The count is dynamic, never hardcoded.
pub fn initialize_result_with_count(
    initialize_params: &Value,
    profile: ToolProfile,
    listed_tools: usize,
) -> Value {
    let requested = initialize_params["protocolVersion"].as_str();
    json!({
        "protocolVersion": negotiate_protocol_version(requested),
        "capabilities": server_capabilities(),
        "serverInfo": {
            "name": SERVER_NAME,
            "title": "Unified (native Rust)",
            "version": SERVER_VERSION
        },
        "instructions": format!(
            "Unified native tool: gateway, website models, orchestration, \
             media, news, scanner. Tool profile '{}' lists {} tools; the \
             Ali Studio media catalogue is deferred — use \
             unified_tool_search, then unified_tool_describe, then \
             unified_tool_call instead of expecting every media tool to \
             be listed. Website chat fails closed on unmapped sites; \
             never guess selectors. Status is also readable as MCP \
             resources (unified://status, unified://sites, \
             unified://browser/session, unified://monitor/recent).",
            profile.as_str(),
            listed_tools
        )
    })
}

/// `ping` result: an empty object, per spec.
pub fn ping_result() -> Value {
    json!({})
}

/// A JSON-RPC message with a method and no id is a notification and
/// must not be answered (e.g. `notifications/initialized`).
pub fn is_notification(msg: &Value) -> bool {
    msg.get("method").and_then(Value::as_str).is_some() && msg.get("id").is_none()
}

/// JSON-RPC error object (the `error` member of a response).
pub fn rpc_error(code: i64, message: impl Into<String>) -> Value {
    json!({ "code": code, "message": message.into() })
}

pub fn method_not_found_error(method: &str) -> Value {
    rpc_error(ERR_METHOD_NOT_FOUND,
        format!("method not found: {}", bounded_echo(method)))
}

pub fn invalid_params_error(message: impl Into<String>) -> Value {
    rpc_error(ERR_INVALID_PARAMS, message)
}

// ---------------------------------------------------------------------------
// Tool profiles
// ---------------------------------------------------------------------------

/// Which tools are listed (and reachable) for one MCP session.
/// `All` means *everything reachable*, not everything listed: the
/// media catalogue stays behind the meta-tools in every profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ToolProfile {
    /// 15 core tools (no website, no media).
    Core,
    /// Core + website tools (17 listed).
    Website,
    /// Core + media doctor/catalogue + meta-tools (20 listed).
    Media,
    /// All 19 core tools + meta-tools (22 listed). Default: preserves
    /// reachability of the old 192-tool surface at a fraction of the
    /// context cost.
    #[default]
    All,
}

impl ToolProfile {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "core" => Some(Self::Core),
            "website" => Some(Self::Website),
            "media" => Some(Self::Media),
            "all" => Some(Self::All),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Core => "core",
            Self::Website => "website",
            Self::Media => "media",
            Self::All => "all",
        }
    }

    /// Read `--profile=<name>` or `--profile <name>` from CLI args.
    /// Absent flag = default (`all`); unknown value is an error, never
    /// a silent fallback.
    pub fn from_args(args: &[String]) -> Result<Self, String> {
        let mut found: Option<Self> = None;
        let mut i = 0;
        while i < args.len() {
            let a = &args[i];
            let value = if let Some(v) = a.strip_prefix("--profile=") {
                Some(v.to_string())
            } else if a == "--profile" {
                i += 1;
                Some(
                    args.get(i)
                        .cloned()
                        .ok_or_else(|| "--profile needs a value".to_string())?,
                )
            } else {
                None
            };
            if let Some(v) = value {
                if found.is_some() {
                    return Err("--profile given more than once".to_string());
                }
                found = Some(Self::parse(&v).ok_or_else(|| {
                    format!(
                        "unknown tool profile '{}' (expected core|website|media|all)",
                        bounded_echo(&v)
                    )
                })?);
            }
            i += 1;
        }
        Ok(found.unwrap_or_default())
    }

    pub fn includes_core_tool(&self, name: &str) -> bool {
        match name {
            "website_sites" | "website_chat" => {
                matches!(self, Self::Website | Self::All)
            }
            "media_doctor" | "media_tools" => {
                matches!(self, Self::Media | Self::All)
            }
            other => CORE_TOOL_NAMES.contains(&other),
        }
    }

    /// `ali-studio/*` tools are reachable (via meta-tools) only in the
    /// media and all profiles.
    pub fn allows_media_tools(&self) -> bool {
        matches!(self, Self::Media | Self::All)
    }

    pub fn meta_tools_enabled(&self) -> bool {
        self.allows_media_tools()
    }

    /// Deterministic listing order: core tools in declared order,
    /// then meta-tools. Stable across runs so prompt caches stay warm.
    pub fn listed_tool_names(&self) -> Vec<&'static str> {
        let mut names: Vec<&'static str> = CORE_TOOL_NAMES
            .iter()
            .copied()
            .filter(|n| self.includes_core_tool(n))
            .collect();
        if self.meta_tools_enabled() {
            names.extend(META_TOOL_NAMES);
        }
        names
    }
}

/// `tools/list` result for a profile. The 179 media tools are never
/// listed here; they are found through `unified_tool_search`.
pub fn tools_list(profile: ToolProfile) -> Value {
    let mut tools: Vec<Value> = core_tool_definitions()
        .into_iter()
        .filter(|t| {
            t["name"]
                .as_str()
                .map(|n| profile.includes_core_tool(n))
                .unwrap_or(false)
        })
        .collect();
    if profile.meta_tools_enabled() {
        tools.extend(meta_tool_definitions());
    }
    json!({ "tools": tools })
}

// ---------------------------------------------------------------------------
// Core tool definitions: real schemas + annotations (2025-03-26/06-18)
// ---------------------------------------------------------------------------

fn annotations(read_only: bool, destructive: bool, idempotent: bool, open_world: bool) -> Value {
    json!({
        "readOnlyHint": read_only,
        "destructiveHint": destructive,
        "idempotentHint": idempotent,
        "openWorldHint": open_world
    })
}

fn tool_def(
    name: &str,
    title: &str,
    description: &str,
    input_schema: Value,
    output_schema: Value,
    ann: Value,
) -> Value {
    json!({
        "name": name,
        "title": title,
        "description": description,
        "inputSchema": input_schema,
        "outputSchema": output_schema,
        "annotations": ann
    })
}

fn obj_schema(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false
    })
}

fn no_args_schema() -> Value {
    obj_schema(json!({}), &[])
}

fn str_prop(description: &str) -> Value {
    json!({ "type": "string", "description": description })
}

/// Full definitions for the 19 core tools. Input schemas name every
/// argument the dispatcher actually reads (with defaults and bounds);
/// output schemas describe the `structuredContent` produced by
/// [`tool_result_ok`] for that tool (array results are wrapped under a
/// named key — see [`normalize_structured`]).
pub fn core_tool_definitions() -> Vec<Value> {
    vec![
        tool_def(
            "unified_status",
            "Unified status",
            "Status of all sections (gateway, orchestration, website, media, news, scanner) plus recorded bug count. Read-only.",
            no_args_schema(),
            obj_schema(json!({
                "tool": str_prop("Always 'unified'."),
                "version": str_prop("Two-number version, e.g. '0.1'."),
                "native": str_prop("Implementation, 'rust'."),
                "sections": { "type": "object", "description": "Per-section role and counters." },
                "bugs_recorded": { "type": "integer", "description": "Monitor events recorded so far." }
            }), &["tool", "sections"]),
            annotations(true, false, true, false),
        ),
        tool_def(
            "gateway_models",
            "Gateway models",
            "List models served by enabled gateway providers. Read-only.",
            no_args_schema(),
            obj_schema(json!({
                "object": str_prop("Always 'list'."),
                "data": { "type": "array", "items": obj_schema(json!({
                    "id": str_prop("Model id to pass as 'model' to gateway_chat."),
                    "object": str_prop("Always 'model'."),
                    "owned_by": str_prop("Provider id serving this model.")
                }), &["id"]) }
            }), &["data"]),
            annotations(true, false, true, false),
        ),
        tool_def(
            "gateway_chat",
            "Gateway chat",
            "Chat through the gateway (provider routing with failover). Calls an external provider unless the model is the local echo model.",
            obj_schema(json!({
                "model": str_prop("Model id from gateway_models. Default 'echo-1' (local echo, no network)."),
                "prompt": { "type": "string", "minLength": 1, "description": "User prompt." }
            }), &["prompt"]),
            obj_schema(json!({
                "text": str_prop("Assistant reply text."),
                "provider": str_prop("Provider that answered.")
            }), &["text"]),
            annotations(false, false, false, true),
        ),
        tool_def(
            "website_sites",
            "Website-model sites",
            "List website-model sites and whether each has a reviewed selector map. Unmapped sites fail closed. Read-only.",
            no_args_schema(),
            obj_schema(json!({
                "sites": { "type": "array", "items": obj_schema(json!({
                    "id": str_prop("Site id to pass as 'site' to website_chat."),
                    "url": str_prop("Site URL."),
                    "mapped": { "type": "boolean", "description": "True only with a reviewed selector map." },
                    "note": str_prop("Mapping / sign-in note, e.g. BROWSER_MAPPING_REQUIRED.")
                }), &["id", "mapped"]) }
            }), &["sites"]),
            annotations(true, false, true, false),
        ),
        tool_def(
            "website_chat",
            "Website-model chat",
            "Chat via a website model in the one persistent browser (one tab per site). Fails closed if the site is unmapped, signed out, or showing a security check — never guesses selectors, never bypasses verification.",
            obj_schema(json!({
                "site": { "type": "string", "enum": WEBSITE_SITE_IDS,
                          "description": "Site id from website_sites." },
                "prompt": { "type": "string", "minLength": 1, "description": "Prompt to send." },
                "debug_port": { "type": "integer", "minimum": 1, "maximum": 65535,
                                "default": 9222,
                                "description": "CDP debug port of the one browser. Default: configured website.cdp_port (9222 unless configured)." }
            }), &["site", "prompt"]),
            obj_schema(json!({
                "text": str_prop("Assistant reply text from the site.")
            }), &["text"]),
            annotations(false, false, false, true),
        ),
        tool_def(
            "orchestration_verify",
            "Verify result",
            "Verify a result text against criteria; returns ok plus the list of failed criteria. Pure check, no side effects.",
            obj_schema(json!({
                "result": str_prop("Result text to verify."),
                "criteria": { "type": "array", "minItems": 1,
                              "items": { "type": "string" },
                              "description": "Criteria the result must satisfy." }
            }), &["result", "criteria"]),
            obj_schema(json!({
                "ok": { "type": "boolean", "description": "True when every criterion passed." },
                "failures": { "type": "array", "items": { "type": "string" },
                              "description": "Criteria that failed (empty when ok)." }
            }), &["ok", "failures"]),
            annotations(true, false, true, false),
        ),
        tool_def(
            "memory_remember",
            "Remember",
            "Store a memory record in the local data dir. Appends; remembering the same text twice stores it twice.",
            obj_schema(json!({
                "text": { "type": "string", "minLength": 1, "description": "Memory text." },
                "category": str_prop("Category label. Default 'general'."),
                "source": str_prop("Source label. Default 'mcp'.")
            }), &["text"]),
            obj_schema(json!({
                "stored": { "type": "boolean", "description": "True when the record was written." }
            }), &["stored"]),
            annotations(false, false, false, false),
        ),
        tool_def(
            "memory_recall",
            "Recall memories",
            "Recall stored memories containing a needle (case-insensitive). Empty needle returns all records. Read-only.",
            obj_schema(json!({
                "needle": str_prop("Substring to search for. Default '' (all records).")
            }), &[]),
            obj_schema(json!({
                "memories": { "type": "array",
                              "items": { "type": "object", "additionalProperties": true },
                              "description": "Matching records {ts_ms, category, text, source}." }
            }), &["memories"]),
            annotations(true, false, true, false),
        ),
        tool_def(
            "news_parse",
            "Parse news feed XML",
            "Parse RSS 2.0 / Atom / RDF XML text into news items. Pure parsing, no network.",
            obj_schema(json!({
                "xml": { "type": "string", "minLength": 1, "description": "Feed XML document." },
                "source": str_prop("Source label attached to items. Default 'mcp'.")
            }), &["xml"]),
            news_items_output_schema(),
            annotations(true, false, true, false),
        ),
        tool_def(
            "news_fetch",
            "Fetch news feed",
            "Fetch a feed URL over the network and parse it into news items.",
            obj_schema(json!({
                "url": { "type": "string", "minLength": 1,
                         "description": "Feed URL (http or https)." }
            }), &["url"]),
            news_items_output_schema(),
            annotations(true, false, false, true),
        ),
        tool_def(
            "scanner_scan",
            "Scan host ports",
            "Resolve a host and probe TCP ports (banner grab + confidence). Active network probing of the named host — only scan hosts you are allowed to scan.",
            obj_schema(json!({
                "host": { "type": "string", "minLength": 1,
                          "description": "Hostname or IP to scan." },
                "ports": { "type": "array", "maxItems": 1024,
                           "items": { "type": "integer", "minimum": 1, "maximum": 65535 },
                           "description": "Ports to probe. Default [80, 443]." },
                "suite": { "type": "boolean",
                           "description": "Full wave-19 suite (discovery/TCP/UDP/service/OS/HTTP/DNS/templates) as one JSON schema." },
                "authorized": { "type": "boolean",
                           "description": "Caller asserts permission; required for suite templates/subdomains." },
                "templates": { "type": "boolean",
                           "description": "Safe GET template checks (suite mode, needs authorized)." },
                "timing": { "type": "integer", "minimum": 0, "maximum": 5,
                           "description": "Timing template 0..5 (suite mode)." },
                "udp_ports": { "type": "array", "maxItems": 256,
                           "items": { "type": "integer", "minimum": 1, "maximum": 65535 },
                           "description": "UDP ports to probe (suite mode)." }
            }), &["host"]),
            obj_schema(json!({
                "host": str_prop("Host as requested."),
                "resolved": { "type": "array", "items": { "type": "string" },
                              "description": "Resolved IP addresses." },
                "ports": { "type": "array", "items": obj_schema(json!({
                    "port": { "type": "integer" },
                    "open": { "type": "boolean" },
                    "banner": { "type": ["string", "null"] },
                    "latency_ms": { "type": "integer" }
                }), &["port", "open"]) },
                "confidence": { "type": "number",
                                "description": "0..1 confidence the host is a live service." }
            }), &["host", "ports"]),
            // Not readOnlyHint: active probing, hosts should confirm.
            annotations(false, false, false, true),
        ),
        tool_def(
            "scanner_apk",
            "Analyse APK file",
            "Static APK analysis (wave 20): manifest package/version/SDK, permissions, components and exported guards, DEX counts, v1/v2/v3 signing structure and certificates, ABIs, redacted string indicators and severity findings. JSON schema unified-scanner-apk/1. Offline and read-only: never executes, installs or extracts; certificate signatures are parsed, not cryptographically verified (signature_verified is false).",
            obj_schema(json!({
                "path": { "type": "string", "minLength": 1,
                          "description": "Path to the .apk file on this machine." }
            }), &["path"]),
            obj_schema(json!({
                "schema": str_prop("Always unified-scanner-apk/1."),
                "is_apk": { "type": "boolean" },
                "manifest": { "type": "object", "additionalProperties": true },
                "findings": { "type": "array", "items": { "type": "object", "additionalProperties": true } }
            }), &["schema", "is_apk"]),
            annotations(true, false, true, false),
        ),
        tool_def(
            "media_doctor",
            "Media doctor",
            "Ali Studio native doctor lines (ffmpeg etc.) plus tool counts. Read-only.",
            no_args_schema(),
            obj_schema(json!({
                "section": str_prop("Always 'media'."),
                "engine": str_prop("Engine description."),
                "tool_count": { "type": "integer" },
                "dispatchable_count": { "type": "integer" },
                "doctor": { "type": "array", "description": "Doctor check lines." },
                "dispatch_note": str_prop("Honesty note on native dispatch.")
            }), &["section", "tool_count"]),
            annotations(true, false, true, false),
        ),
        tool_def(
            "media_tools",
            "Media tool catalogue",
            "Ali Studio media tool catalogue (179 tools), optionally paged with limit (1..500) and offset. Large unpaged — prefer unified_tool_search + unified_tool_describe. Read-only.",
            obj_schema(json!({
                "limit": { "type": "integer", "minimum": 1, "maximum": 500,
                           "description": "Max tools returned; omit for the whole catalogue." },
                "offset": { "type": "integer", "minimum": 0, "maximum": 100000,
                            "default": 0 }
            }), &[]),
            obj_schema(json!({
                "tools": { "type": "array",
                           "items": { "type": "object", "additionalProperties": true },
                           "description": "Catalogue entries {name, description, inputSchema}." }
            }), &["tools"]),
            annotations(true, false, true, false),
        ),
        tool_def(
            "skills_search",
            "Search native skills",
            "Search the native skill registry (same registry as `unified skills search` and GET /admin/skills). Returns matching skill descriptors plus the measurable registry counts (total/native/engine-driven/executable/descriptor-only/tested). Empty query lists skills up to limit. Read-only.",
            obj_schema(json!({
                "query": { "type": "string",
                           "description": "Keywords matched over skill id/name/category/tags/description. Default empty (list)." },
                "limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 50,
                           "description": "Max skills returned (1..200, default 50); 'total' reports all matches." },
                "offset": { "type": "integer", "minimum": 0, "maximum": 100000, "default": 0,
                           "description": "Page offset into the matches (registry search_page)." }
            }), &[]),
            obj_schema(json!({
                "query": { "type": "string" },
                "total": { "type": "integer" },
                "has_more": { "type": "boolean" },
                "returned": { "type": "integer" },
                "skills": { "type": "array",
                            "items": { "type": "object", "additionalProperties": true } },
                "counts": { "type": "object", "additionalProperties": true,
                            "description": "Registry count report measured from the registry itself." }
            }), &["total", "skills", "counts"]),
            annotations(true, false, true, false),
        ),
        tool_def(
            "brain_predict",
            "Native brain routing prediction",
            "Route a request with the agent's own native parameter-trained brain (same as `unified brain predict`): predicted section, tool/skill probabilities, plan and ask-first flag. No external model is embedded. First call in a fresh data dir trains via load_or_train_fast (budgeted curriculum, progress on stderr) and persists the weights (hard timeout with an honest retryable error instead of a hang); later calls use the in-process cache.",
            obj_schema(json!({
                "request": { "type": "string", "minLength": 1,
                             "description": "The user request to route, e.g. 'make a video about the city'." }
            }), &["request"]),
            obj_schema(json!({
                "section": str_prop("Predicted section."),
                "confidence": { "type": "number" },
                "tools": { "type": "array", "items": { "type": "object", "additionalProperties": true } },
                "skills": { "type": "array", "items": { "type": "object", "additionalProperties": true } },
                "plan": { "type": "array", "items": { "type": "string" } },
                "ask_first": { "type": "boolean" },
                "parameters": { "type": "integer",
                                "description": "Native learnable parameter count." }
            }), &["section", "confidence", "parameters"]),
            annotations(false, false, true, false),
        ),
        tool_def(
            "agent_summary",
            "Agent training pack summary",
            "Summary of the native agent training pack (same as `unified agent summary`): sections, known tools and pack counts. Read-only.",
            no_args_schema(),
            json!({ "type": "object", "additionalProperties": true,
                    "description": "Training pack summary object." }),
            annotations(true, false, true, false),
        ),
        tool_def(
            "agent_prompt",
            "Agent system prompt for a request",
            "Build the agent system prompt for one request from the native training pack (same as `unified agent prompt`). Read-only.",
            obj_schema(json!({
                "request": { "type": "string", "minLength": 1,
                             "description": "The user request the prompt is built for." }
            }), &["request"]),
            obj_schema(json!({
                "result": str_prop("The system prompt text.")
            }), &["result"]),
            annotations(true, false, true, false),
        ),
        tool_def(
            "engines_status",
            "Engine detection status",
            "Blender/FFmpeg detection plus the capability table with honest native vs engine-driven labels (same as `unified engines` and GET /admin/engines). Read-only.",
            no_args_schema(),
            obj_schema(json!({
                "summary": { "type": "array", "items": { "type": "string" } },
                "ffmpeg_present": { "type": "boolean" },
                "blender_present": { "type": "boolean" },
                "capabilities": { "type": "array",
                                  "items": { "type": "object", "additionalProperties": true } }
            }), &["summary", "capabilities"]),
            annotations(true, false, true, false),
        ),
    ]
}

fn news_items_output_schema() -> Value {
    obj_schema(json!({
        "items": { "type": "array", "items": obj_schema(json!({
            "title": { "type": "string" },
            "link": { "type": "string" },
            "summary": { "type": "string" },
            "source": { "type": "string" },
            "category": { "type": "string" },
            "fetched_ms": { "type": "integer" },
            "guid": { "type": "string" },
            "published_ms": { "type": "integer" },
            "author": { "type": "string" }
        }), &["title", "link"]) }
    }), &["items"])
}

pub fn core_tool_definition(name: &str) -> Option<Value> {
    core_tool_definitions()
        .into_iter()
        .find(|t| t["name"].as_str() == Some(name))
}

pub fn is_core_tool(name: &str) -> bool {
    CORE_TOOL_NAMES.contains(&name)
}

pub fn is_meta_tool(name: &str) -> bool {
    META_TOOL_NAMES.contains(&name)
}

pub fn is_media_tool(name: &str) -> bool {
    // One safe segment after the prefix: no path separators, traversal,
    // whitespace/control characters, or dot segments can be advertised
    // in the catalogue or dispatched.
    let Some(segment) = name.strip_prefix("ali-studio/") else {
        return false;
    };
    !segment.is_empty()
        && segment.len() <= 128
        && !segment.starts_with('.')
        && !segment.ends_with('.')
        && !segment.contains("..")
        && segment
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// Definitions for the three meta-tools. `unified_tool_call` carries
/// worst-case annotations (it can dispatch destructive media tools),
/// so hosts confirm before running it.
pub fn meta_tool_definitions() -> Vec<Value> {
    vec![
        tool_def(
            "unified_tool_search",
            "Search tools",
            "Search the full tool catalogue (core + 179 ali-studio media tools) by keywords. Returns short summaries only; call unified_tool_describe for a tool's full schema, then unified_tool_call to run it.",
            obj_schema(json!({
                "query": { "type": "string", "minLength": 1,
                           "description": "Keywords, e.g. 'trim video' or 'subtitle'." },
                "limit": { "type": "integer", "minimum": 1, "maximum": 20, "default": 5,
                           "description": "Max results (1..20, default 5)." }
            }), &["query"]),
            obj_schema(json!({
                "query": { "type": "string" },
                "total_matches": { "type": "integer" },
                "results": { "type": "array", "items": obj_schema(json!({
                    "name": { "type": "string" },
                    "description": { "type": "string" },
                    "score": { "type": "number" },
                    "required_args": { "type": "array", "items": { "type": "string" } },
                    "arg_names": { "type": "array", "items": { "type": "string" } }
                }), &["name", "score"]) }
            }), &["query", "results"]),
            annotations(true, false, true, false),
        ),
        tool_def(
            "unified_tool_describe",
            "Describe tool",
            "Full definition (input schema, output schema, annotations) of one catalogue tool by exact name, e.g. 'ali-studio/probe'.",
            obj_schema(json!({
                "name": { "type": "string", "minLength": 1,
                          "description": "Exact tool name from unified_tool_search." }
            }), &["name"]),
            obj_schema(json!({
                "tool": { "type": "object", "additionalProperties": true,
                          "description": "The tool definition as in tools/list." }
            }), &["tool"]),
            annotations(true, false, true, false),
        ),
        tool_def(
            "unified_tool_call",
            "Call catalogue tool",
            "Dispatch one catalogue tool by exact name with its arguments (see unified_tool_describe for the schema). May run media tools that write files — check the described annotations first.",
            obj_schema(json!({
                "name": { "type": "string", "minLength": 1,
                          "description": "Exact tool name; meta-tools cannot be nested." },
                "arguments": { "type": "object", "additionalProperties": true,
                               "description": "Arguments object for that tool. Default {}." }
            }), &["name"]),
            // Inner tool's structuredContent passes through unchanged.
            json!({ "type": "object", "additionalProperties": true,
                    "description": "structuredContent of the dispatched tool." }),
            annotations(false, true, false, true),
        ),
    ]
}

// ---------------------------------------------------------------------------
// Catalogue, lexical tool search, describe, call resolution
// ---------------------------------------------------------------------------

/// Searchable catalogue: the 19 core definitions plus the media
/// catalogue entries exactly as Ali Studio publishes them
/// (`{name, description, inputSchema}` — passed through, never
/// rewritten). Meta-tools are excluded so search cannot recurse.
/// Duplicate names keep the first occurrence; order is deterministic
/// (core in declared order, media sorted by name).
pub fn catalogue(media_tools: &[Value]) -> Vec<Value> {
    let mut out = core_tool_definitions();
    let mut seen: Vec<String> = CORE_TOOL_NAMES.iter().map(|s| s.to_string()).collect();
    let mut media: Vec<Value> = media_tools
        .iter()
        .filter(|t| t["name"].as_str().map(is_media_tool).unwrap_or(false))
        .cloned()
        .collect();
    media.sort_by(|a, b| {
        a["name"].as_str().unwrap_or("").cmp(b["name"].as_str().unwrap_or(""))
    });
    for t in media {
        let name = t["name"].as_str().unwrap_or("").to_string();
        if !seen.contains(&name) {
            seen.push(name);
            out.push(t);
        }
    }
    out
}

fn tokenize(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| t.len() >= 2)
        .map(|t| t.to_string())
        .collect()
}

/// Weighted term frequencies for one catalogue entry: name tokens ×3,
/// argument names ×2, description + argument descriptions ×1.
fn doc_terms(tool: &Value) -> HashMap<String, f64> {
    let mut terms: HashMap<String, f64> = HashMap::new();
    let add = |text: &str, weight: f64, terms: &mut HashMap<String, f64>| {
        for tok in tokenize(text) {
            *terms.entry(tok).or_insert(0.0) += weight;
        }
    };
    if let Some(name) = tool["name"].as_str() {
        // 'ali-studio/probe' should also match 'probe' and 'ali studio'.
        add(name, 3.0, &mut terms);
    }
    if let Some(desc) = tool["description"].as_str() {
        add(desc, 1.0, &mut terms);
    }
    if let Some(props) = tool["inputSchema"]["properties"].as_object() {
        for (arg, schema) in props {
            add(arg, 2.0, &mut terms);
            if let Some(d) = schema["description"].as_str() {
                add(d, 1.0, &mut terms);
            }
        }
    }
    terms
}

fn required_args(tool: &Value) -> Vec<String> {
    tool["inputSchema"]["required"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

fn arg_names(tool: &Value) -> Vec<String> {
    let mut names: Vec<String> = tool["inputSchema"]["properties"]
        .as_object()
        .map(|p| p.keys().cloned().collect())
        .unwrap_or_default();
    names.sort();
    names
}

/// Lexical BM25 search over the catalogue (name/description/argument
/// text; no embeddings, no new dependencies). Returns summaries only
/// — full schemas come from [`tool_describe`]. Deterministic: score
/// descending, name ascending on ties. `limit` clamps to 1..=20
/// (default 5).
pub fn tool_search(
    catalogue: &[Value],
    query: &str,
    limit: Option<u64>,
) -> Result<Value, String> {
    // Repeated query terms must not inflate BM25 scores.
    let mut query_tokens: Vec<String> = Vec::new();
    for tok in tokenize(query) {
        if !query_tokens.contains(&tok) {
            query_tokens.push(tok);
        }
    }
    if query_tokens.is_empty() {
        return Err("query must contain at least one keyword".to_string());
    }
    let limit = limit.unwrap_or(5).clamp(1, 20) as usize;
    let docs: Vec<HashMap<String, f64>> = catalogue.iter().map(doc_terms).collect();
    let n = docs.len() as f64;
    if n == 0.0 {
        return Ok(json!({ "query": query, "total_matches": 0, "results": [] }));
    }
    let avg_len = docs
        .iter()
        .map(|d| d.values().sum::<f64>())
        .sum::<f64>()
        / n;
    let mut df: HashMap<&str, usize> = HashMap::new();
    for tok in &query_tokens {
        df.insert(
            tok.as_str(),
            docs.iter().filter(|d| d.contains_key(tok.as_str())).count(),
        );
    }
    let phrase = query.trim().to_lowercase();
    let phrase_underscored = phrase.replace([' ', '-'], "_");
    let (k1, b) = (1.2_f64, 0.75_f64);
    let mut scored: Vec<(f64, &Value)> = Vec::new();
    for (tool, terms) in catalogue.iter().zip(docs.iter()) {
        let doc_len: f64 = terms.values().sum();
        let mut score = 0.0;
        for tok in &query_tokens {
            let tf = terms.get(tok.as_str()).copied().unwrap_or(0.0);
            if tf == 0.0 {
                continue;
            }
            let df_tok = *df.get(tok.as_str()).unwrap_or(&0) as f64;
            let idf = (1.0 + (n - df_tok + 0.5) / (df_tok + 0.5)).ln();
            score += idf * (tf * (k1 + 1.0))
                / (tf + k1 * (1.0 - b + b * doc_len / avg_len.max(1.0)));
        }
        if let Some(name) = tool["name"].as_str() {
            let lname = name.to_lowercase();
            if !phrase.is_empty()
                && (lname.contains(&phrase) || lname.contains(&phrase_underscored))
            {
                score += 5.0;
            }
        }
        if score > 0.0 {
            scored.push((score, tool));
        }
    }
    scored.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                a.1["name"].as_str().unwrap_or("").cmp(b.1["name"].as_str().unwrap_or(""))
            })
    });
    let total = scored.len();
    let results: Vec<Value> = scored
        .into_iter()
        .take(limit)
        .map(|(score, tool)| {
            json!({
                "name": tool["name"],
                "description": tool["description"].as_str().unwrap_or(""),
                "score": (score * 10000.0).round() / 10000.0,
                "required_args": required_args(tool),
                "arg_names": arg_names(tool)
            })
        })
        .collect();
    Ok(json!({
        "query": query,
        "total_matches": total,
        "results": results
    }))
}

/// Full definition of one catalogue tool by exact name. Meta-tools
/// are rejected (they are already listed with full schemas).
pub fn tool_describe(catalogue: &[Value], name: &str) -> Result<Value, String> {
    if is_meta_tool(name) {
        return Err(format!(
            "{} is a meta-tool; its schema is already in tools/list",
            bounded_echo(name)
        ));
    }
    catalogue
        .iter()
        .find(|t| t["name"].as_str() == Some(name))
        .map(|t| json!({ "tool": t }))
        .ok_or_else(|| {
            format!("unknown tool: {} (use unified_tool_search to find exact names)",
                bounded_echo(name))
        })
}

/// A call lane A should dispatch through its existing match.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedCall {
    pub name: String,
    pub arguments: Value,
}

fn check_callable(name: &str, profile: ToolProfile) -> Result<(), String> {
    if is_meta_tool(name) {
        return Err(format!(
            "{} is a meta-tool and cannot be dispatched directly",
            bounded_echo(name)));
    }
    if is_core_tool(name) {
        if profile.includes_core_tool(name) {
            return Ok(());
        }
        return Err(format!(
            "tool {} is not in profile '{}' (restart with --profile=all to enable it)",
            bounded_echo(name),
            profile.as_str()
        ));
    }
    if is_media_tool(name) {
        if profile.allows_media_tools() {
            return Ok(());
        }
        return Err(format!(
            "media tool {} is not in profile '{}' (use --profile=media or --profile=all)",
            bounded_echo(name),
            profile.as_str()
        ));
    }
    Err(format!("unknown tool: {}", bounded_echo(name)))
}

/// Resolve a `tools/call` name+arguments to the real tool to
/// dispatch, enforcing the profile. Handles `unified_tool_call`
/// unwrapping (one level; nesting meta-tools is rejected) and direct
/// calls alike. Search/describe are *not* dispatchable — lane A
/// answers those via [`handle_meta_tool`].
pub fn resolve_tool_call(
    name: &str,
    arguments: &Value,
    profile: ToolProfile,
) -> Result<ResolvedCall, String> {
    if name == "unified_tool_call" {
        if let Some(obj) = arguments.as_object() {
            for key in obj.keys() {
                if !matches!(key.as_str(), "name" | "arguments") {
                    return Err(format!(
                        "invalid arguments for unified_tool_call: unknown argument '{}'",
                        bounded_echo(key)));
                }
            }
        }
        let inner = arguments["name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "unified_tool_call needs a non-empty 'name'".to_string())?;
        let inner_args = match arguments.get("arguments") {
            None | Some(Value::Null) => json!({}),
            Some(v @ Value::Object(_)) => v.clone(),
            Some(_) => {
                return Err("unified_tool_call 'arguments' must be an object".to_string())
            }
        };
        check_callable(inner, profile)?;
        return Ok(ResolvedCall {
            name: inner.to_string(),
            arguments: inner_args,
        });
    }
    if name == "unified_tool_search" || name == "unified_tool_describe" {
        return Err(format!(
            "{} is answered by handle_meta_tool, not dispatched",
            bounded_echo(name)
        ));
    }
    check_callable(name, profile)?;
    let args = match arguments {
        Value::Null => json!({}),
        v @ Value::Object(_) => v.clone(),
        _ => return Err(format!(
            "arguments for {} must be an object", bounded_echo(name))),
    };
    Ok(ResolvedCall {
        name: name.to_string(),
        arguments: args,
    })
}

/// Outcome of a meta-tool call for lane A.
#[derive(Debug, Clone, PartialEq)]
pub enum MetaOutcome {
    /// Ready-made `tools/call` result value to reply with.
    Result(Value),
    /// Dispatch this through the existing tool match, then wrap the
    /// outcome with [`tool_result_ok`]`(&call.name, value)`.
    Dispatch(ResolvedCall),
}

fn meta_args<'a>(
    name: &str,
    arguments: &'a Value,
    allowed: &[&str],
) -> Result<&'a serde_json::Map<String, Value>, String> {
    let obj = arguments.as_object().ok_or_else(|| {
        format!("invalid arguments for {}: arguments must be an object",
            bounded_echo(name))
    })?;
    for key in obj.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!(
                "invalid arguments for {}: unknown argument '{}'",
                bounded_echo(name), bounded_echo(key)));
        }
    }
    Ok(obj)
}

fn meta_search(arguments: &Value, catalogue: &[Value]) -> Result<Value, String> {
    let obj = meta_args("unified_tool_search", arguments, &["query", "limit"])?;
    let query = obj.get("query").and_then(Value::as_str).ok_or_else(|| {
        "invalid arguments for unified_tool_search: 'query' must be a string"
            .to_string()
    })?;
    // Wrong-typed limits are errors, never a silent default; null is absent.
    let limit = match obj.get("limit") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_u64().ok_or_else(|| {
            "invalid arguments for unified_tool_search: 'limit' must be an integer"
                .to_string()
        })?),
    };
    tool_search(catalogue, query, limit)
}

fn meta_describe(arguments: &Value, catalogue: &[Value]) -> Result<Value, String> {
    let obj = meta_args("unified_tool_describe", arguments, &["name"])?;
    let target = obj.get("name").and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            "unified_tool_describe needs a non-empty 'name'".to_string()
        })?;
    tool_describe(catalogue, target)
}

/// Answer a meta-tool call. Returns `None` when `name` is not a
/// meta-tool (lane A then treats it as a direct call), `Some(Err)`
/// with a message lane A wraps via [`tool_result_error`].
pub fn handle_meta_tool(
    name: &str,
    arguments: &Value,
    catalogue: &[Value],
    profile: ToolProfile,
) -> Option<Result<MetaOutcome, String>> {
    if !is_meta_tool(name) {
        return None;
    }
    if !profile.meta_tools_enabled() {
        return Some(Err(format!(
            "meta-tools are not enabled in profile '{}' (use --profile=media or --profile=all)",
            profile.as_str()
        )));
    }
    let out = match name {
        "unified_tool_search" => meta_search(arguments, catalogue)
            .map(|v| MetaOutcome::Result(tool_result_ok(name, v))),
        "unified_tool_describe" => meta_describe(arguments, catalogue)
            .map(|v| MetaOutcome::Result(tool_result_ok(name, v))),
        _ => resolve_tool_call(name, arguments, profile).map(MetaOutcome::Dispatch),
    };
    Some(out)
}

// ---------------------------------------------------------------------------
// Argument validation against core schemas (opt-in, strict)
// ---------------------------------------------------------------------------

/// Validate arguments against a core tool's input schema: required
/// fields, primitive/array/object types, enums, numeric bounds
/// (`minimum`/`maximum`/`exclusiveMinimum`/`exclusiveMaximum`),
/// `minLength`/`maxLength`/`minItems`/`maxItems`, and no unknown
/// arguments.
/// Media and meta tools are not validated here (media schemas belong
/// to Ali Studio; meta arguments are checked in [`handle_meta_tool`]).
/// Opt-in for lane A: strict unknown-argument rejection can break
/// older hosts that send extra fields.
pub fn validate_core_arguments(name: &str, arguments: &Value) -> Result<(), String> {
    let Some(def) = core_tool_definition(name) else {
        return Ok(());
    };
    let schema = &def["inputSchema"];
    let empty = json!({});
    let args = match arguments {
        Value::Null => &empty,
        v @ Value::Object(_) => v,
        _ => return Err(format!(
            "arguments for {} must be an object", bounded_echo(name))),
    };
    let obj = args.as_object().expect("object checked above");
    let props = schema["properties"].as_object().cloned().unwrap_or_default();
    let mut problems: Vec<String> = Vec::new();
    for req in required_args(&def) {
        match obj.get(&req) {
            None | Some(Value::Null) => problems.push(format!("missing required '{req}'")),
            _ => {}
        }
    }
    for (key, value) in obj {
        let Some(prop) = props.get(key) else {
            problems.push(format!("unknown argument '{}'", bounded_echo(key)));
            continue;
        };
        if let Some(p) = check_value(key, value, prop) {
            problems.push(p);
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        // Bound the whole message too: thousands of unknown keys must
        // not produce a thousands-of-lines error echo.
        if problems.len() > 8 {
            let extra = problems.len() - 8;
            problems.truncate(8);
            problems.push(format!("and {extra} more problem(s)"));
        }
        Err(format!("invalid arguments for {name}: {}", problems.join("; ")))
    }
}

/// Numeric bounds from a schema: `minimum`/`maximum` plus
/// `exclusiveMinimum`/`exclusiveMaximum` in both forms (a number,
/// JSON Schema draft 6+, or `true` modifying minimum/maximum,
/// draft 4). Applied to integer and number values alike.
fn check_numeric_bounds(key: &str, value: f64, schema: &Value) -> Option<String> {
    if let Some(min) = schema["minimum"].as_f64() {
        if schema["exclusiveMinimum"].as_bool() == Some(true) {
            if value <= min {
                return Some(format!("'{key}' must be > {min}"));
            }
        } else if value < min {
            return Some(format!("'{key}' must be >= {min}"));
        }
    }
    if let Some(min) = schema["exclusiveMinimum"].as_f64() {
        if value <= min {
            return Some(format!("'{key}' must be > {min}"));
        }
    }
    if let Some(max) = schema["maximum"].as_f64() {
        if schema["exclusiveMaximum"].as_bool() == Some(true) {
            if value >= max {
                return Some(format!("'{key}' must be < {max}"));
            }
        } else if value > max {
            return Some(format!("'{key}' must be <= {max}"));
        }
    }
    if let Some(max) = schema["exclusiveMaximum"].as_f64() {
        if value >= max {
            return Some(format!("'{key}' must be < {max}"));
        }
    }
    None
}

/// String length bounds (`minLength`/`maxLength`, counted in chars
/// per JSON Schema).
fn check_string_bounds(key: &str, text: &str, schema: &Value) -> Option<String> {
    let len = text.chars().count() as u64;
    if let Some(min) = schema["minLength"].as_u64() {
        if len < min {
            return Some(if min == 1 {
                format!("'{key}' must not be empty")
            } else {
                format!("'{key}' must be at least {min} characters")
            });
        }
    }
    if let Some(max) = schema["maxLength"].as_u64() {
        if len > max {
            return Some(format!("'{key}' must be at most {max} characters"));
        }
    }
    None
}

fn check_value(key: &str, value: &Value, schema: &Value) -> Option<String> {
    if let Some(allowed) = schema["enum"].as_array() {
        if !allowed.contains(value) {
            let list: Vec<String> = allowed
                .iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect();
            return Some(format!("'{key}' must be one of: {}", list.join(", ")));
        }
    }
    match schema["type"].as_str() {
        Some("string") => {
            let Some(text) = value.as_str() else {
                return Some(format!("'{key}' must be a string"));
            };
            if let Some(p) = check_string_bounds(key, text, schema) {
                return Some(p);
            }
        }
        Some("integer") => {
            // u64 values above i64::MAX are integers too; the bounds
            // check below rejects them against any declared maximum
            // instead of misreporting the type.
            if !(value.is_i64() || value.is_u64()) {
                return Some(format!("'{key}' must be an integer"));
            }
            if let Some(p) =
                check_numeric_bounds(key, value.as_f64().unwrap_or(f64::MAX), schema)
            {
                return Some(p);
            }
        }
        Some("number") => {
            let Some(n) = value.as_f64() else {
                return Some(format!("'{key}' must be a number"));
            };
            if let Some(p) = check_numeric_bounds(key, n, schema) {
                return Some(p);
            }
        }
        Some("boolean") => {
            if !value.is_boolean() {
                return Some(format!("'{key}' must be a boolean"));
            }
        }
        Some("array") => {
            let Some(arr) = value.as_array() else {
                return Some(format!("'{key}' must be an array"));
            };
            if let Some(min) = schema["minItems"].as_u64() {
                if (arr.len() as u64) < min {
                    return Some(format!("'{key}' needs at least {min} item(s)"));
                }
            }
            if let Some(max) = schema["maxItems"].as_u64() {
                if (arr.len() as u64) > max {
                    return Some(format!("'{key}' allows at most {max} items"));
                }
            }
            if let Some(item_schema) = schema.get("items") {
                for (i, item) in arr.iter().enumerate() {
                    if let Some(p) = check_value(&format!("{key}[{i}]"), item, item_schema) {
                        return Some(p);
                    }
                }
            }
        }
        Some("object") => {
            if !value.is_object() {
                return Some(format!("'{key}' must be an object"));
            }
        }
        _ => {
            // No declared type: still enforce any bounds the schema
            // declares for the value's actual kind.
            if let Some(text) = value.as_str() {
                if let Some(p) = check_string_bounds(key, text, schema) {
                    return Some(p);
                }
            } else if let Some(n) = value.as_f64() {
                if let Some(p) = check_numeric_bounds(key, n, schema) {
                    return Some(p);
                }
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Structured tool results (2025-06-18)
// ---------------------------------------------------------------------------

/// Normalise a dispatch value into a `structuredContent` object
/// matching the tool's `outputSchema`. Objects pass through; arrays
/// are wrapped under the key the schema declares (`sites`,
/// `memories`, `items`); anything else wraps as `{"result": …}`.
pub fn normalize_structured(tool_name: &str, value: Value) -> Value {
    match value {
        Value::Object(_) => value,
        Value::Array(_) => {
            let key = match tool_name {
                "website_sites" => "sites",
                "memory_recall" => "memories",
                "news_parse" | "news_fetch" => "items",
                _ => "result",
            };
            json!({ key: value })
        }
        other => json!({ "result": other }),
    }
}

/// Declared `outputSchema` for a core/meta tool, if any. Media tools
/// have none here (Ali Studio owns their schemas; none are invented).
pub fn output_schema_for(tool_name: &str) -> Option<Value> {
    core_tool_definition(tool_name)
        .or_else(|| {
            meta_tool_definitions()
                .into_iter()
                .find(|t| t["name"].as_str() == Some(tool_name))
        })
        .map(|t| t["outputSchema"].clone())
}

/// Successful `tools/call` result: `structuredContent` for
/// 2025-06-18 clients plus the same JSON as a text block, so older
/// clients that only read text keep working unchanged.
pub fn tool_result_ok(tool_name: &str, value: Value) -> Value {
    tool_result_ok_with_links(tool_name, value, &[])
}

/// As [`tool_result_ok`], plus `resource_link` content blocks (e.g. a
/// trace or screenshot resource instead of inlined base64).
pub fn tool_result_ok_with_links(tool_name: &str, value: Value, links: &[Value]) -> Value {
    let structured = normalize_structured(tool_name, value);
    let mut content = vec![json!({
        "type": "text",
        "text": structured.to_string()
    })];
    content.extend(links.iter().cloned());
    json!({
        "content": content,
        "structuredContent": structured,
        "isError": false
    })
}

/// Failed `tools/call` result. Tool-level failures stay results with
/// `isError: true` (not JSON-RPC errors) so the model can react.
pub fn tool_result_error(kind: &str, message: &str) -> Value {
    json!({
        "content": [{ "type": "text", "text": message }],
        "structuredContent": {
            "error": { "kind": kind, "message": message }
        },
        "isError": true
    })
}

/// A `resource_link` content block pointing at an MCP resource.
pub fn resource_link_block(
    uri: &str,
    name: &str,
    mime_type: Option<&str>,
    description: Option<&str>,
) -> Value {
    let mut block = json!({
        "type": "resource_link",
        "uri": uri,
        "name": name
    });
    if let Some(m) = mime_type {
        block["mimeType"] = json!(m);
    }
    if let Some(d) = description {
        block["description"] = json!(d);
    }
    block
}

// ---------------------------------------------------------------------------
// Resources: site / session / monitor status
// ---------------------------------------------------------------------------

fn resource_def(uri: &str, name: &str, title: &str, description: &str) -> Value {
    json!({
        "uri": uri,
        "name": name,
        "title": title,
        "description": description,
        "mimeType": "application/json"
    })
}

/// `resources/list` result. Payloads are built by lane A from live
/// state at `resources/read` time; nothing here caches stale status.
pub fn resources_list() -> Value {
    json!({ "resources": [
        resource_def("unified://status", "status", "Unified status",
            "Section status (same payload as unified_status)."),
        resource_def("unified://sites", "sites", "Website-model sites",
            "Site registry with mapping state; unmapped sites fail closed."),
        resource_def("unified://browser/session", "browser-session",
            "Browser session",
            "One-browser session: profile dir, CDP port, per-site tab/state. Never contains cookies or credentials."),
        resource_def("unified://monitor/recent", "monitor-recent",
            "Recent monitor events",
            "Most recent bug-monitor particles (capped)."),
        resource_def("unified://media/catalog", "media-catalog",
            "Media catalogue summary",
            "Media tool count and names; full schemas via unified_tool_search/describe."),
    ]})
}

/// `resources/templates/list` result.
pub fn resource_templates_list() -> Value {
    json!({ "resourceTemplates": [
        {
            "uriTemplate": "unified://site/{id}/state",
            "name": "site-state",
            "title": "Site state",
            "description": "State of one website-model site (mapped, tab present, last known state).",
            "mimeType": "application/json"
        },
        {
            "uriTemplate": "unified://trace/{id}",
            "name": "trace",
            "title": "Action trace",
            "description": "Recorded browser action trace by id (resource_link target from tool results).",
            "mimeType": "application/json"
        }
    ]})
}

/// A parsed, validated resource URI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResourceRef {
    Status,
    Sites,
    BrowserSession,
    MonitorRecent,
    MediaCatalog,
    SiteState(String),
    Trace(String),
}

fn valid_resource_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && !id.starts_with('.')
        && !id.contains("..")
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// Parse a `resources/read` URI. Unknown shapes and unsafe ids
/// (slashes, `..`, oversized) return `None` — lane A replies with
/// [`resource_not_found_error`].
pub fn parse_resource_uri(uri: &str) -> Option<ResourceRef> {
    match uri {
        "unified://status" => return Some(ResourceRef::Status),
        "unified://sites" => return Some(ResourceRef::Sites),
        "unified://browser/session" => return Some(ResourceRef::BrowserSession),
        "unified://monitor/recent" => return Some(ResourceRef::MonitorRecent),
        "unified://media/catalog" => return Some(ResourceRef::MediaCatalog),
        _ => {}
    }
    if let Some(rest) = uri.strip_prefix("unified://site/") {
        if let Some(id) = rest.strip_suffix("/state") {
            if valid_resource_id(id) {
                return Some(ResourceRef::SiteState(id.to_string()));
            }
        }
        return None;
    }
    if let Some(id) = uri.strip_prefix("unified://trace/") {
        if valid_resource_id(id) {
            return Some(ResourceRef::Trace(id.to_string()));
        }
    }
    None
}

/// `resources/read` result wrapping a JSON payload.
pub fn resource_contents(uri: &str, payload: &Value) -> Value {
    json!({ "contents": [{
        "uri": uri,
        "mimeType": "application/json",
        "text": serde_json::to_string_pretty(payload)
            .unwrap_or_else(|_| payload.to_string())
    }]})
}

pub fn resource_not_found_error(uri: &str) -> Value {
    rpc_error(ERR_RESOURCE_NOT_FOUND,
        format!("resource not found: {}", bounded_echo(uri)))
}

/// Payload for `unified://monitor/recent`: newest events last,
/// capped (default 50, max 200) with an honest `truncated` flag.
pub fn monitor_recent_payload(events: &[Value], limit: Option<u64>) -> Value {
    let limit = limit.unwrap_or(50).clamp(1, 200) as usize;
    let total = events.len();
    let start = total.saturating_sub(limit);
    json!({
        "events": events[start..],
        "count": total - start,
        "total": total,
        "truncated": start > 0
    })
}

/// Payload for `unified://browser/session`. `sites` is lane A's
/// per-site tab/state array. The profile path is local-machine info
/// for the local MCP client only; cookies/credentials are never
/// included — the profile itself is the credential store.
pub fn browser_session_payload(
    profile_dir: Option<&str>,
    cdp_port: Option<u16>,
    sites: &Value,
) -> Value {
    json!({
        "one_browser": true,
        "profile_dir": profile_dir,
        "cdp_port": cdp_port,
        "sites": sites,
        "note": "single persistent browser, one tab per site; sign-in happens in the site tab itself; no cookies or credentials are exposed"
    })
}

/// Payload for `unified://media/catalog`: names only, so reading the
/// resource does not dump 179 schemas into context.
pub fn media_catalog_payload(tool_names: &[String]) -> Value {
    let mut names: Vec<&String> = tool_names.iter().collect();
    names.sort();
    json!({
        "tool_count": names.len(),
        "tools": names,
        "note": "use unified_tool_search and unified_tool_describe for schemas"
    })
}

// ---------------------------------------------------------------------------
// Prompts
// ---------------------------------------------------------------------------

/// `prompts/list` result.
pub fn prompts_list() -> Value {
    json!({ "prompts": [
        {
            "name": "map_new_site",
            "title": "Map a new website-model site",
            "description": "Reviewed, fail-closed workflow for mapping an unmapped site.",
            "arguments": [{
                "name": "site", "description": "Site id, e.g. 'arena'.", "required": true
            }]
        },
        {
            "name": "diagnose_site",
            "title": "Diagnose a website-model site",
            "description": "Check mapping, browser session and monitor state for one site.",
            "arguments": [{
                "name": "site", "description": "Site id, e.g. 'gemma'.", "required": true
            }]
        },
        {
            "name": "media_recipe",
            "title": "Media recipe",
            "description": "Find and run the right Ali Studio media tools for a goal.",
            "arguments": [{
                "name": "goal", "description": "What to produce, e.g. 'trim intro and add subtitles'.",
                "required": true
            }]
        }
    ]})
}

fn prompt_message(description: &str, text: String) -> Value {
    json!({
        "description": description,
        "messages": [{
            "role": "user",
            "content": { "type": "text", "text": text }
        }]
    })
}

fn prompt_site_arg(arguments: &Value) -> Result<String, String> {
    let site = arguments["site"].as_str().unwrap_or("").trim();
    if !valid_resource_id(site) {
        return Err("prompt needs a valid 'site' id (letters, digits, '-', '_')".to_string());
    }
    Ok(site.to_string())
}

/// `prompts/get` result. Prompt text encodes the project rules:
/// fail closed, never guess selectors, never bypass verification,
/// credentials only in the site's own tab.
pub fn prompt_get(name: &str, arguments: &Value) -> Result<Value, String> {
    match name {
        "map_new_site" => {
            let site = prompt_site_arg(arguments)?;
            Ok(prompt_message(
                "Map a new website-model site (reviewed, fail-closed)",
                format!(
                    "Map the website-model site '{site}' for unified.\n\
                     1. Read unified://sites and unified://site/{site}/state; \
                     confirm the current mapping state before touching anything.\n\
                     2. Use the one persistent browser and the site's own tab. \
                     If sign-in is needed, ask the user to sign in in that tab; \
                     never ask for or handle passwords, and never bypass a \
                     security verification or CAPTCHA.\n\
                     3. Observe the real page (accessibility snapshot if a \
                     snapshot tool is available) and propose composer / send / \
                     assistant selectors from what is actually there. Never \
                     guess selectors from another site.\n\
                     4. Present the proposed mapping for human approval \
                     (elicitation if the client supports it) before saving it. \
                     Until approved, the site stays fail-closed \
                     (BROWSER_MAPPING_REQUIRED).\n\
                     5. After approval, prove it with one real website_chat \
                     round-trip and report exactly what was proven."
                ),
            ))
        }
        "diagnose_site" => {
            let site = prompt_site_arg(arguments)?;
            Ok(prompt_message(
                "Diagnose a website-model site",
                format!(
                    "Diagnose why website-model site '{site}' is not working.\n\
                     1. Read unified://status, unified://browser/session, \
                     unified://site/{site}/state and unified://monitor/recent.\n\
                     2. Classify the state honestly: unmapped \
                     (BROWSER_MAPPING_REQUIRED), login required, security \
                     verification, browser/tab missing, or ready. Quote the \
                     monitor cause codes you find.\n\
                     3. Do not bypass verification, do not guess selectors, \
                     and do not open a second browser. If the user must act \
                     (sign in, solve a check in the site tab), say exactly \
                     that in one short step.\n\
                     4. Report proven vs unproven separately."
                ),
            ))
        }
        "media_recipe" => {
            let goal = arguments["goal"].as_str().unwrap_or("").trim();
            if goal.is_empty() {
                return Err("prompt needs a non-empty 'goal'".to_string());
            }
            let goal: String = goal.chars().take(500).collect();
            Ok(prompt_message(
                "Media recipe via Ali Studio tools",
                format!(
                    "Goal: {goal}\n\
                     1. Check media_doctor first; if a needed engine (e.g. \
                     ffmpeg) is missing, say so instead of failing mid-run.\n\
                     2. Find tools with unified_tool_search (keywords from \
                     the goal), read each candidate with \
                     unified_tool_describe, and prefer the fewest tools \
                     that cover the goal. Do not fetch the whole catalogue.\n\
                     3. Before any tool that writes or overwrites files, \
                     state input/output paths and confirm. Never overwrite \
                     the user's input file.\n\
                     4. Run tools via unified_tool_call, verify outputs \
                     exist, and report paths plus anything that refused."
                ),
            ))
        }
        other => Err(format!("unknown prompt: {}", bounded_echo(other))),
    }
}

// ---------------------------------------------------------------------------
// Elicitation request builders (2025-06-18 form mode)
// ---------------------------------------------------------------------------

/// Generic server→client `elicitation/create` request. `schema` must
/// be a flat object of primitive properties (string/number/boolean/
/// enum) per spec. Lane A owns sending it and correlating the reply;
/// only send when [`elicitation_supported`] is true.
pub fn elicitation_request(id: Value, message: &str, schema: Value) -> Value {
    // JSON-RPC ids are strings or numbers; anything else would produce
    // an invalid request, so it is sanitised to null.
    let id = if id.is_string() || id.is_number() { id } else { Value::Null };
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "elicitation/create",
        "params": {
            "message": message,
            "requestedSchema": schema
        }
    })
}

fn elicitation_schema(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required
    })
}

fn check_site_id(site: &str) -> Result<(), String> {
    if valid_resource_id(site) {
        Ok(())
    } else {
        Err(format!("invalid site id: '{}'", bounded_echo(site)))
    }
}

/// Ask the user to approve a proposed selector mapping for a site.
/// Decline/cancel = keep the site fail-closed.
pub fn elicit_approve_site_mapping(
    id: Value,
    site: &str,
    mapping_summary: &str,
) -> Result<Value, String> {
    check_site_id(site)?;
    let summary: String = mapping_summary.chars().take(1000).collect();
    Ok(elicitation_request(
        id,
        &format!(
            "Approve this selector mapping for site '{site}'?\n{summary}\n\
             Approving enables website_chat for this site; declining keeps it fail-closed."
        ),
        elicitation_schema(
            json!({
                "approve": { "type": "boolean", "default": false,
                             "description": "Approve and save this mapping." },
                "note": { "type": "string",
                          "description": "Optional correction or note." }
            }),
            &["approve"],
        ),
    ))
}

/// Ask the user to pick one model for a site from observed options.
pub fn elicit_choose_model(
    id: Value,
    site: &str,
    models: &[String],
) -> Result<Value, String> {
    check_site_id(site)?;
    let options = dedup_capped(models, 20);
    if options.is_empty() {
        return Err("elicit_choose_model needs at least one model".to_string());
    }
    Ok(elicitation_request(
        id,
        &format!("Which model should site '{site}' use?"),
        elicitation_schema(
            json!({
                "model": { "type": "string", "enum": options,
                           "description": "Model to select on the site." }
            }),
            &["model"],
        ),
    ))
}

/// Ask the user to pick the real send/composer candidate when several
/// were observed. Candidates are labels the user recognises, never
/// raw selectors alone.
pub fn elicit_choose_candidate(
    id: Value,
    site: &str,
    what: &str,
    candidates: &[String],
) -> Result<Value, String> {
    check_site_id(site)?;
    let options = dedup_capped(candidates, 20);
    if options.len() < 2 {
        return Err("elicit_choose_candidate needs at least two candidates".to_string());
    }
    let what: String = what.chars().take(100).collect();
    Ok(elicitation_request(
        id,
        &format!(
            "Several possible {what} elements were found on site '{site}'. \
             Which one is correct? Cancelling keeps the site fail-closed."
        ),
        elicitation_schema(
            json!({
                "candidate": { "type": "string", "enum": options,
                               "description": "The correct candidate." }
            }),
            &["candidate"],
        ),
    ))
}

/// Confirm a destructive / file-writing operation before dispatch.
pub fn elicit_confirm_destructive(
    id: Value,
    tool_name: &str,
    summary: &str,
) -> Result<Value, String> {
    if tool_name.trim().is_empty()
        || tool_name.chars().count() > 200
        || tool_name.chars().any(char::is_control)
    {
        return Err(
            "elicit_confirm_destructive needs a tool name of at most 200 characters"
                .to_string());
    }
    let summary: String = summary.chars().take(500).collect();
    Ok(elicitation_request(
        id,
        &format!("Run {tool_name}? {summary}"),
        elicitation_schema(
            json!({
                "confirm": { "type": "boolean", "default": false,
                             "description": "Confirm running this operation." }
            }),
            &["confirm"],
        ),
    ))
}

/// Sign-in handoff: the user signs in inside the site's own browser
/// tab and only confirms completion here. Passwords/tokens are never
/// elicited (URL-mode elicitation is 2025-11-25, not this baseline).
pub fn elicit_sign_in_handoff(id: Value, site: &str) -> Result<Value, String> {
    check_site_id(site)?;
    Ok(elicitation_request(
        id,
        &format!(
            "Site '{site}' needs sign-in. Please sign in in the site's own \
             browser tab (the one persistent browser), then confirm here. \
             Do not enter your password in this dialog."
        ),
        elicitation_schema(
            json!({
                "signed_in": { "type": "boolean", "default": false,
                               "description": "I signed in in the site tab." }
            }),
            &["signed_in"],
        ),
    ))
}

fn dedup_capped(items: &[String], cap: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for item in items {
        // Bound each option label echoed into the elicitation schema.
        let item: String = item.trim().chars().take(200).collect();
        if !item.is_empty() && !out.contains(&item) {
            out.push(item);
            if out.len() >= cap {
                break;
            }
        }
    }
    out
}

/// Parsed elicitation reply. Anything unrecognised is `Cancel` —
/// fail closed, never treat a malformed reply as approval.
#[derive(Debug, Clone, PartialEq)]
pub enum ElicitationOutcome {
    Accept(Value),
    Decline,
    Cancel,
}

pub fn parse_elicitation_response(result: &Value) -> ElicitationOutcome {
    match result["action"].as_str() {
        Some("accept") => {
            let content = result.get("content").cloned().unwrap_or_else(|| json!({}));
            if content.is_object() {
                ElicitationOutcome::Accept(content)
            } else {
                ElicitationOutcome::Cancel
            }
        }
        Some("decline") => ElicitationOutcome::Decline,
        _ => ElicitationOutcome::Cancel,
    }
}

/// True only for an explicit accept with the named boolean true —
/// the check lane A should use before acting on an approval.
pub fn elicitation_approved(outcome: &ElicitationOutcome, field: &str) -> bool {
    matches!(outcome, ElicitationOutcome::Accept(content) if content[field] == json!(true))
}


// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_media() -> Vec<Value> {
        vec![
            json!({ "name": "ali-studio/trim",
                    "description": "Trim a video clip to start and end times",
                    "inputSchema": { "type": "object",
                        "properties": {
                            "input": { "type": "string", "description": "Input video path" },
                            "start": { "type": "number", "description": "Start seconds" }
                        },
                        "required": ["input"] } }),
            json!({ "name": "ali-studio/subtitles",
                    "description": "Burn subtitles into a video",
                    "inputSchema": { "type": "object",
                        "properties": {
                            "input": { "type": "string", "description": "Input video path" },
                            "srt": { "type": "string", "description": "Subtitle file" }
                        },
                        "required": ["input", "srt"] } }),
            json!({ "name": "ali-studio/probe",
                    "description": "Probe media file metadata with ffprobe",
                    "inputSchema": { "type": "object",
                        "properties": {
                            "input": { "type": "string", "description": "Media path" }
                        },
                        "required": ["input"] } }),
            // Junk entries must be filtered out of the catalogue.
            json!({ "name": "not-media", "description": "x", "inputSchema": {} }),
            json!({ "description": "nameless" }),
        ]
    }

    #[test]
    fn negotiation_echoes_supported_and_defaults_to_latest() {
        assert_eq!(negotiate_protocol_version(Some("2025-06-18")), "2025-06-18");
        assert_eq!(negotiate_protocol_version(Some("2025-03-26")), "2025-03-26");
        assert_eq!(negotiate_protocol_version(Some("2024-11-05")), "2024-11-05");
        assert_eq!(negotiate_protocol_version(Some("2099-01-01")), PROTOCOL_LATEST);
        assert_eq!(negotiate_protocol_version(Some("")), PROTOCOL_LATEST);
        assert_eq!(negotiate_protocol_version(None), PROTOCOL_LATEST);
    }

    #[test]
    fn initialize_declares_honest_capabilities() {
        let r = initialize_result(&json!({
            "protocolVersion": "2024-11-05",
            "capabilities": { "elicitation": {}, "sampling": {}, "roots": {} },
            "clientInfo": { "name": "test", "version": "1" }
        }));
        assert_eq!(r["protocolVersion"], "2024-11-05");
        assert_eq!(r["serverInfo"]["name"], "unified");
        assert_eq!(r["serverInfo"]["version"], "0.1");
        assert_eq!(r["capabilities"]["tools"]["listChanged"], false);
        assert_eq!(r["capabilities"]["resources"]["subscribe"], false);
        assert!(r["capabilities"].get("sampling").is_none());
        assert!(r["capabilities"].get("roots").is_none());
        assert!(r["instructions"].as_str().unwrap().contains("unified_tool_search"));
    }

    #[test]
    fn client_capabilities_record_but_ignore_deprecated() {
        let caps = client_capabilities(&json!({
            "capabilities": { "sampling": {}, "roots": { "listChanged": true } }
        }));
        assert!(!caps.elicitation);
        assert!(caps.sampling_offered && caps.roots_offered);
        assert!(!elicitation_supported(&caps));
        let caps = client_capabilities(&json!({ "capabilities": { "elicitation": {} } }));
        assert!(elicitation_supported(&caps));
        assert_eq!(client_capabilities(&json!({})), ClientCapabilities::default());
    }

    #[test]
    fn ping_and_notification_shapes() {
        assert_eq!(ping_result(), json!({}));
        assert!(is_notification(&json!({ "jsonrpc": "2.0",
            "method": "notifications/initialized" })));
        assert!(!is_notification(&json!({ "jsonrpc": "2.0", "id": 1,
            "method": "ping" })));
        assert!(!is_notification(&json!({ "jsonrpc": "2.0", "id": 1,
            "result": {} })));
    }

    #[test]
    fn core_tools_have_real_schemas_and_annotations() {
        let defs = core_tool_definitions();
        assert_eq!(defs.len(), 19);
        let names: Vec<&str> = defs.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, CORE_TOOL_NAMES);
        for t in &defs {
            assert!(t["title"].as_str().map(|s| !s.is_empty()).unwrap_or(false), "{t}");
            assert!(t["description"].as_str().map(|s| s.len() > 20).unwrap_or(false), "{t}");
            assert_eq!(t["inputSchema"]["type"], "object", "{t}");
            assert_eq!(t["outputSchema"]["type"], "object", "{t}");
            for hint in ["readOnlyHint", "destructiveHint", "idempotentHint", "openWorldHint"] {
                assert!(t["annotations"][hint].is_boolean(), "{hint} missing in {t}");
            }
        }
        // Argument-taking tools name their real arguments (the old
        // empty-schema bug), with required fields marked.
        let chat = core_tool_definition("website_chat").unwrap();
        assert_eq!(chat["inputSchema"]["required"], json!(["site", "prompt"]));
        assert_eq!(chat["inputSchema"]["properties"]["site"]["enum"].as_array().unwrap().len(), 8);
        assert_eq!(chat["annotations"]["openWorldHint"], true);
        let status = core_tool_definition("unified_status").unwrap();
        assert_eq!(status["annotations"]["readOnlyHint"], true);
        let scan = core_tool_definition("scanner_scan").unwrap();
        assert_eq!(scan["annotations"]["readOnlyHint"], false);
        assert!(core_tool_definition("nope").is_none());
    }

    #[test]
    fn profiles_list_capped_deterministic_tools() {
        assert_eq!(ToolProfile::Core.listed_tool_names().len(), 15);
        assert_eq!(ToolProfile::Website.listed_tool_names().len(), 17);
        assert_eq!(ToolProfile::Media.listed_tool_names().len(), 20);
        assert_eq!(ToolProfile::All.listed_tool_names().len(), 22);
        assert_eq!(ToolProfile::default(), ToolProfile::All);
        // No profile ever lists the media catalogue wholesale.
        for p in [ToolProfile::Core, ToolProfile::Website, ToolProfile::Media, ToolProfile::All] {
            let listed = tools_list(p);
            let tools = listed["tools"].as_array().unwrap();
            assert_eq!(tools.len(), p.listed_tool_names().len());
            assert!(tools.iter().all(|t| !is_media_tool(t["name"].as_str().unwrap())));
            // Deterministic: same call, same bytes.
            assert_eq!(tools_list(p), listed);
        }
        assert!(!ToolProfile::Core.includes_core_tool("website_chat"));
        assert!(ToolProfile::Website.includes_core_tool("website_chat"));
        assert!(!ToolProfile::Website.allows_media_tools());
        assert!(ToolProfile::Media.allows_media_tools());
    }

    #[test]
    fn profile_parsing_from_args() {
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(ToolProfile::from_args(&args(&["mcp"])).unwrap(), ToolProfile::All);
        assert_eq!(
            ToolProfile::from_args(&args(&["mcp", "--profile=media"])).unwrap(),
            ToolProfile::Media
        );
        assert_eq!(
            ToolProfile::from_args(&args(&["mcp", "--profile", "website"])).unwrap(),
            ToolProfile::Website
        );
        assert!(ToolProfile::from_args(&args(&["mcp", "--profile=nope"])).is_err());
        assert!(ToolProfile::from_args(&args(&["mcp", "--profile"])).is_err());
        assert_eq!(ToolProfile::parse("ALL"), Some(ToolProfile::All));
        assert_eq!(ToolProfile::parse(""), None);
    }

    #[test]
    fn catalogue_merges_core_and_media_sorted() {
        let cat = catalogue(&fake_media());
        assert_eq!(cat.len(), 19 + 3);
        let media_names: Vec<&str> = cat[19..]
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(media_names, ["ali-studio/probe", "ali-studio/subtitles", "ali-studio/trim"]);
        assert!(cat.iter().all(|t| !is_meta_tool(t["name"].as_str().unwrap())));
    }

    #[test]
    fn search_ranks_name_and_description_matches() {
        let cat = catalogue(&fake_media());
        let r = tool_search(&cat, "trim video", None).unwrap();
        assert_eq!(r["results"][0]["name"], "ali-studio/trim");
        assert_eq!(r["results"][0]["required_args"], json!(["input"]));
        let r = tool_search(&cat, "subtitles", Some(5)).unwrap();
        assert_eq!(r["results"][0]["name"], "ali-studio/subtitles");
        // Exact tool name phrase wins outright.
        let r = tool_search(&cat, "website_chat", None).unwrap();
        assert_eq!(r["results"][0]["name"], "website_chat");
        // Limit clamps; empty query errors; no match is empty, not error.
        let r = tool_search(&cat, "video", Some(100)).unwrap();
        assert!(r["results"].as_array().unwrap().len() <= 20);
        assert!(tool_search(&cat, "  ", None).is_err());
        let r = tool_search(&cat, "zzzzqqqq", None).unwrap();
        assert_eq!(r["total_matches"], 0);
        // Deterministic across calls.
        assert_eq!(
            tool_search(&cat, "video", None).unwrap(),
            tool_search(&cat, "video", None).unwrap()
        );
    }

    #[test]
    fn describe_returns_full_schema_and_rejects_meta() {
        let cat = catalogue(&fake_media());
        let d = tool_describe(&cat, "ali-studio/trim").unwrap();
        assert_eq!(d["tool"]["inputSchema"]["required"], json!(["input"]));
        let d = tool_describe(&cat, "gateway_chat").unwrap();
        assert!(d["tool"]["outputSchema"].is_object());
        assert!(tool_describe(&cat, "unified_tool_search").is_err());
        assert!(tool_describe(&cat, "ali-studio/nope").is_err());
    }

    #[test]
    fn resolve_enforces_profile_and_unwraps_meta_call() {
        // Direct core call in profile.
        let r = resolve_tool_call("gateway_chat", &json!({ "prompt": "hi" }),
            ToolProfile::Core).unwrap();
        assert_eq!(r.name, "gateway_chat");
        // Out-of-profile core and media calls fail with guidance.
        assert!(resolve_tool_call("website_chat", &json!({}), ToolProfile::Core).is_err());
        assert!(resolve_tool_call("ali-studio/trim", &json!({}), ToolProfile::Website).is_err());
        // Meta-call unwraps to the media tool.
        let r = resolve_tool_call(
            "unified_tool_call",
            &json!({ "name": "ali-studio/trim", "arguments": { "input": "a.mp4" } }),
            ToolProfile::All,
        ).unwrap();
        assert_eq!(r.name, "ali-studio/trim");
        assert_eq!(r.arguments["input"], "a.mp4");
        // Nested meta, search-as-dispatch, unknown, bad args all fail.
        assert!(resolve_tool_call("unified_tool_call",
            &json!({ "name": "unified_tool_call" }), ToolProfile::All).is_err());
        assert!(resolve_tool_call("unified_tool_search",
            &json!({ "query": "x" }), ToolProfile::All).is_err());
        assert!(resolve_tool_call("nope", &json!({}), ToolProfile::All).is_err());
        assert!(resolve_tool_call("unified_status", &json!([1]), ToolProfile::All).is_err());
        // Null arguments normalise to {}.
        let r = resolve_tool_call("unified_status", &Value::Null, ToolProfile::All).unwrap();
        assert_eq!(r.arguments, json!({}));
    }

    #[test]
    fn handle_meta_tool_end_to_end() {
        let cat = catalogue(&fake_media());
        // Not a meta-tool: lane A handles it as a direct call.
        assert!(handle_meta_tool("gateway_chat", &json!({}), &cat, ToolProfile::All).is_none());
        // Search returns a structured result.
        match handle_meta_tool("unified_tool_search",
            &json!({ "query": "probe metadata" }), &cat, ToolProfile::All) {
            Some(Ok(MetaOutcome::Result(v))) => {
                assert_eq!(v["structuredContent"]["results"][0]["name"], "ali-studio/probe");
                assert_eq!(v["isError"], false);
            }
            other => panic!("expected search result, got {other:?}"),
        }
        // Call returns a dispatch instruction.
        match handle_meta_tool("unified_tool_call",
            &json!({ "name": "ali-studio/probe", "arguments": { "input": "a.mp4" } }),
            &cat, ToolProfile::Media) {
            Some(Ok(MetaOutcome::Dispatch(r))) => assert_eq!(r.name, "ali-studio/probe"),
            other => panic!("expected dispatch, got {other:?}"),
        }
        // Meta-tools are off in core/website profiles.
        assert!(matches!(
            handle_meta_tool("unified_tool_search", &json!({ "query": "x" }),
                &cat, ToolProfile::Core),
            Some(Err(_))
        ));
    }

    #[test]
    fn validate_core_arguments_catches_bad_calls() {
        assert!(validate_core_arguments("website_chat",
            &json!({ "site": "gemma", "prompt": "hi" })).is_ok());
        assert!(validate_core_arguments("unified_status", &Value::Null).is_ok());
        // Missing required, bad enum, wrong type, unknown argument.
        assert!(validate_core_arguments("website_chat",
            &json!({ "site": "gemma" })).is_err());
        assert!(validate_core_arguments("website_chat",
            &json!({ "site": "nope", "prompt": "hi" })).is_err());
        assert!(validate_core_arguments("gateway_chat",
            &json!({ "prompt": 42 })).is_err());
        assert!(validate_core_arguments("unified_status",
            &json!({ "surprise": true })).is_err());
        assert!(validate_core_arguments("scanner_scan",
            &json!({ "host": "example.com", "ports": [80, 70000] })).is_err());
        assert!(validate_core_arguments("orchestration_verify",
            &json!({ "result": "x", "criteria": [] })).is_err());
        // Media/meta tools are out of scope here.
        assert!(validate_core_arguments("ali-studio/trim", &json!({ "x": 1 })).is_ok());
    }

    #[test]
    fn structured_results_wrap_arrays_and_keep_text() {
        let v = tool_result_ok("website_sites",
            json!([{ "id": "gemma", "mapped": true }]));
        assert_eq!(v["structuredContent"]["sites"][0]["id"], "gemma");
        assert_eq!(v["isError"], false);
        // Text block carries the same JSON for older clients.
        let text: Value =
            serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(text, v["structuredContent"]);
        let v = tool_result_ok("gateway_chat",
            json!({ "text": "hi", "provider": "echo" }));
        assert_eq!(v["structuredContent"]["text"], "hi");
        let v = tool_result_ok("ali-studio/probe", json!("plain"));
        assert_eq!(v["structuredContent"], json!({ "result": "plain" }));
        let e = tool_result_error("BROWSER_MAPPING_REQUIRED", "site unmapped");
        assert_eq!(e["isError"], true);
        assert_eq!(e["structuredContent"]["error"]["kind"], "BROWSER_MAPPING_REQUIRED");
        assert!(output_schema_for("website_chat").is_some());
        assert!(output_schema_for("ali-studio/probe").is_none());
    }

    #[test]
    fn resource_link_blocks() {
        let link = resource_link_block("unified://trace/abc-1", "trace",
            Some("application/json"), None);
        let v = tool_result_ok_with_links("website_chat",
            json!({ "text": "hi" }), &[link]);
        assert_eq!(v["content"][1]["type"], "resource_link");
        assert_eq!(v["content"][1]["uri"], "unified://trace/abc-1");
        assert!(v["content"][1].get("description").is_none());
    }

    #[test]
    fn resources_list_parse_and_contents() {
        let list = resources_list();
        let uris: Vec<&str> = list["resources"].as_array().unwrap()
            .iter().map(|r| r["uri"].as_str().unwrap()).collect();
        assert!(uris.contains(&"unified://browser/session"));
        assert!(uris.contains(&"unified://monitor/recent"));
        assert_eq!(resource_templates_list()["resourceTemplates"].as_array().unwrap().len(), 2);
        assert_eq!(parse_resource_uri("unified://status"), Some(ResourceRef::Status));
        assert_eq!(parse_resource_uri("unified://site/gemma/state"),
            Some(ResourceRef::SiteState("gemma".to_string())));
        assert_eq!(parse_resource_uri("unified://trace/run-42"),
            Some(ResourceRef::Trace("run-42".to_string())));
        // Unsafe / unknown URIs fail closed.
        for bad in ["unified://site/../state", "unified://site/a/b/state",
                    "unified://trace/", "file:///etc/passwd", "unified://nope",
                    "unified://site//state"] {
            assert_eq!(parse_resource_uri(bad), None, "{bad}");
        }
        let c = resource_contents("unified://status", &json!({ "ok": true }));
        assert_eq!(c["contents"][0]["mimeType"], "application/json");
        assert!(c["contents"][0]["text"].as_str().unwrap().contains("\"ok\""));
        assert_eq!(resource_not_found_error("unified://nope")["code"],
            ERR_RESOURCE_NOT_FOUND);
    }

    #[test]
    fn resource_payload_builders_cap_and_label() {
        let events: Vec<Value> = (0..300).map(|i| json!({ "i": i })).collect();
        let p = monitor_recent_payload(&events, None);
        assert_eq!(p["count"], 50);
        assert_eq!(p["total"], 300);
        assert_eq!(p["truncated"], true);
        assert_eq!(p["events"][49]["i"], 299);
        let p = monitor_recent_payload(&events[..3], Some(500));
        assert_eq!(p["count"], 3);
        assert_eq!(p["truncated"], false);
        let s = browser_session_payload(Some("/home/u/profile"), Some(9222),
            &json!([{ "id": "gemma", "tab": true }]));
        assert_eq!(s["one_browser"], true);
        assert_eq!(s["cdp_port"], 9222);
        let m = media_catalog_payload(&["ali-studio/b".to_string(),
            "ali-studio/a".to_string()]);
        assert_eq!(m["tools"], json!(["ali-studio/a", "ali-studio/b"]));
        assert_eq!(m["tool_count"], 2);
    }

    #[test]
    fn prompts_encode_fail_closed_rules() {
        let list = prompts_list();
        assert_eq!(list["prompts"].as_array().unwrap().len(), 3);
        let p = prompt_get("map_new_site", &json!({ "site": "arena" })).unwrap();
        let text = p["messages"][0]["content"]["text"].as_str().unwrap();
        assert!(text.contains("arena"));
        assert!(text.contains("Never"));
        assert!(text.contains("fail-closed"));
        let p = prompt_get("diagnose_site", &json!({ "site": "gemma" })).unwrap();
        assert!(p["messages"][0]["content"]["text"].as_str().unwrap()
            .contains("unified://monitor/recent"));
        let p = prompt_get("media_recipe", &json!({ "goal": "trim intro" })).unwrap();
        assert!(p["messages"][0]["content"]["text"].as_str().unwrap()
            .contains("unified_tool_search"));
        assert!(prompt_get("map_new_site", &json!({ "site": "../etc" })).is_err());
        assert!(prompt_get("media_recipe", &json!({ "goal": " " })).is_err());
        assert!(prompt_get("nope", &json!({})).is_err());
    }

    #[test]
    fn elicitation_builders_are_form_mode_and_safe() {
        let r = elicit_approve_site_mapping(json!(7), "arena", "composer=#x").unwrap();
        assert_eq!(r["method"], "elicitation/create");
        assert_eq!(r["id"], 7);
        assert_eq!(r["params"]["requestedSchema"]["required"], json!(["approve"]));
        // No password-shaped field is ever requested.
        let s = elicit_sign_in_handoff(json!(8), "deepseek").unwrap();
        let props = s["params"]["requestedSchema"]["properties"].as_object().unwrap();
        assert!(props.keys().all(|k| !k.contains("password") && !k.contains("token")));
        assert!(s["params"]["message"].as_str().unwrap().contains("Do not enter your password"));
        let m = elicit_choose_model(json!(9), "gemma",
            &["a".to_string(), "a".to_string(), "b".to_string()]).unwrap();
        assert_eq!(m["params"]["requestedSchema"]["properties"]["model"]["enum"],
            json!(["a", "b"]));
        assert!(elicit_choose_model(json!(9), "gemma", &[]).is_err());
        assert!(elicit_choose_candidate(json!(9), "gemma", "send button",
            &["only".to_string()]).is_err());
        assert!(elicit_confirm_destructive(json!(9), "ali-studio/trim",
            "writes out.mp4").is_ok());
        assert!(elicit_approve_site_mapping(json!(9), "../x", "y").is_err());
    }

    #[test]
    fn elicitation_responses_fail_closed() {
        let ok = parse_elicitation_response(
            &json!({ "action": "accept", "content": { "approve": true } }));
        assert!(elicitation_approved(&ok, "approve"));
        let no = parse_elicitation_response(
            &json!({ "action": "accept", "content": { "approve": false } }));
        assert!(!elicitation_approved(&no, "approve"));
        assert_eq!(parse_elicitation_response(&json!({ "action": "decline" })),
            ElicitationOutcome::Decline);
        for bad in [json!({ "action": "cancel" }), json!({ "action": "maybe" }),
                    json!({}), json!({ "action": "accept", "content": "yes" })] {
            let o = parse_elicitation_response(&bad);
            assert_eq!(o, ElicitationOutcome::Cancel, "{bad}");
            assert!(!elicitation_approved(&o, "approve"));
        }
    }

    #[test]
    fn meta_tool_definitions_have_worst_case_call_annotations() {
        let defs = meta_tool_definitions();
        assert_eq!(defs.len(), 3);
        let call = defs.iter().find(|t| t["name"] == "unified_tool_call").unwrap();
        assert_eq!(call["annotations"]["destructiveHint"], true);
        assert_eq!(call["annotations"]["readOnlyHint"], false);
        let search = defs.iter().find(|t| t["name"] == "unified_tool_search").unwrap();
        assert_eq!(search["annotations"]["readOnlyHint"], true);
    }

    #[test]
    fn wave21_hygiene_capabilities_must_be_objects() {
        // A null/false/string "capability" is not an offered capability:
        // treating it as elicitation support would send requests the
        // client never declared.
        for bad in [json!(null), json!(false), json!("yes"), json!(1), json!([])] {
            let caps = client_capabilities(&json!({
                "capabilities": { "elicitation": bad, "sampling": bad, "roots": bad }
            }));
            assert_eq!(caps, ClientCapabilities::default(), "{bad}");
            assert!(!elicitation_supported(&caps));
        }
        let caps = client_capabilities(&json!({
            "capabilities": { "elicitation": { "form": {} } }
        }));
        assert!(elicitation_supported(&caps));
    }

    #[test]
    fn wave21_hygiene_duplicate_profile_is_an_error() {
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // First-wins silently ignored a conflicting second flag.
        assert!(ToolProfile::from_args(&args(
            &["mcp", "--profile=core", "--profile=all"])).is_err());
        assert!(ToolProfile::from_args(&args(
            &["mcp", "--profile", "core", "--profile=core"])).is_err());
    }

    #[test]
    fn wave21_hygiene_meta_tools_reject_bad_arguments() {
        let cat = catalogue(&fake_media());
        // Wrong-typed limit used to fall back to the default silently.
        for bad_limit in [json!("5"), json!(-1), json!(2.5), json!(true)] {
            assert!(matches!(
                handle_meta_tool("unified_tool_search",
                    &json!({ "query": "video", "limit": bad_limit }),
                    &cat, ToolProfile::All),
                Some(Err(_))), "{bad_limit}");
        }
        // Unknown keys are rejected, matching additionalProperties:false.
        assert!(matches!(
            handle_meta_tool("unified_tool_search",
                &json!({ "query": "video", "bogus": 1 }), &cat, ToolProfile::All),
            Some(Err(_))));
        assert!(matches!(
            handle_meta_tool("unified_tool_describe",
                &json!({ "name": "ali-studio/trim", "bogus": 1 }),
                &cat, ToolProfile::All),
            Some(Err(_))));
        assert!(resolve_tool_call("unified_tool_call",
            &json!({ "name": "ali-studio/trim", "bogus": 1 }),
            ToolProfile::All).is_err());
        // Non-object arguments are errors, not empty defaults.
        assert!(matches!(
            handle_meta_tool("unified_tool_search", &json!(["video"]),
                &cat, ToolProfile::All),
            Some(Err(_))));
        // Null limit = absent, as on the ext-tool surface.
        assert!(matches!(
            handle_meta_tool("unified_tool_search",
                &json!({ "query": "video", "limit": null }),
                &cat, ToolProfile::All),
            Some(Ok(_))));
    }

    #[test]
    fn wave21_hygiene_search_dedupes_query_terms() {
        let cat = catalogue(&fake_media());
        let once = tool_search(&cat, "video", None).unwrap();
        let thrice = tool_search(&cat, "video video video", None).unwrap();
        assert_eq!(once["results"], thrice["results"]);
        assert_eq!(once["total_matches"], thrice["total_matches"]);
    }

    #[test]
    fn wave21_hygiene_media_tool_names_are_single_safe_segments() {
        for bad in ["ali-studio/../etc", "ali-studio/a/b", "ali-studio/a b",
                    "ali-studio/.hidden", "ali-studio/a..b", "ali-studio/"] {
            assert!(!is_media_tool(bad), "{bad}");
            assert!(resolve_tool_call(bad, &json!({}), ToolProfile::All).is_err(),
                "{bad}");
        }
        assert!(is_media_tool("ali-studio/subtitle-pipeline"));
        assert!(is_media_tool("ali-studio/probe"));
        // Catalogue drops unsafe names instead of advertising them.
        let cat = catalogue(&[json!({ "name": "ali-studio/../etc",
            "description": "x", "inputSchema": {} })]);
        assert_eq!(cat.len(), 19);
    }

    #[test]
    fn wave21_hygiene_elicitation_inputs_are_bounded() {
        // Oversized option labels must not be echoed into the schema.
        let long = "m".repeat(5_000);
        let r = elicit_choose_model(json!(1), "gemma", &[long]).unwrap();
        let opt = r["params"]["requestedSchema"]["properties"]["model"]["enum"][0]
            .as_str().unwrap();
        assert!(opt.chars().count() <= 200, "{}", opt.len());
        // A JSON-RPC id must be a string or number; objects/arrays/bools
        // are sanitised to null instead of producing an invalid request.
        for bad_id in [json!({ "x": 1 }), json!([1]), json!(true)] {
            assert_eq!(elicitation_request(bad_id, "m", json!({}))["id"],
                Value::Null);
        }
        assert_eq!(elicitation_request(json!("abc"), "m", json!({}))["id"], "abc");
        assert_eq!(elicitation_request(json!(7), "m", json!({}))["id"], 7);
        // Destructive-confirm tool names are bounded and control-free.
        assert!(elicit_confirm_destructive(json!(1), &"t".repeat(1_000), "s")
            .is_err());
        assert!(elicit_confirm_destructive(json!(1), "tool\nname", "s").is_err());
    }

    #[test]
    fn lane_d_mcp_error_echoes_are_bounded_and_redacted() {
        let long = "x".repeat(5_000);
        // Unknown tool / unknown key / method / prompt / URI echoes
        // are capped, never the full caller string.
        let err = resolve_tool_call(&long, &json!({}), ToolProfile::All)
            .unwrap_err();
        assert!(err.len() < 120, "{}", err.len());
        assert!(!err.contains(&long));
        let err = tool_describe(&catalogue(&[]), &long).unwrap_err();
        assert!(err.len() < 160, "{}", err.len());
        let err = validate_core_arguments("unified_status",
            &json!({ long.clone(): true })).unwrap_err();
        assert!(err.len() < 160, "{}", err.len());
        let v = method_not_found_error(&long);
        assert!(v["message"].as_str().unwrap().len() < 120);
        let v = resource_not_found_error(&long);
        assert!(v["message"].as_str().unwrap().len() < 120);
        assert!(prompt_get(&long, &json!({})).unwrap_err().len() < 120);
        // Many unknown keys: the joined problem list is capped too.
        let mut obj = serde_json::Map::new();
        for i in 0..200 {
            obj.insert(format!("k{i}"), json!(true));
        }
        let err = validate_core_arguments("unified_status",
            &Value::Object(obj)).unwrap_err();
        assert!(err.contains("more problem(s)"), "{err}");
        assert!(err.len() < 400, "{}", err.len());
        // Secret-shaped and control-char echoes are redacted/neutralised.
        assert_eq!(bounded_echo("token=hunter2value"), "***redacted***");
        assert_eq!(bounded_echo("Bearer hunter2value"), "***redacted***");
        assert_eq!(bounded_echo("a\nb\u{7}c"), "a?b?c");
        // Short ordinary names are unchanged.
        assert_eq!(bounded_echo("ali-studio/probe"), "ali-studio/probe");
        let err = resolve_tool_call("nope", &json!({}), ToolProfile::All)
            .unwrap_err();
        assert_eq!(err, "unknown tool: nope");
    }

    #[test]
    fn lane_d_validate_core_arguments_bounds() {
        // Declared integer bounds in real core schemas.
        assert!(validate_core_arguments("website_chat", &json!({
            "site": "gemma", "prompt": "hi", "debug_port": 0 })).is_err());
        assert!(validate_core_arguments("website_chat", &json!({
            "site": "gemma", "prompt": "hi", "debug_port": 70000 })).is_err());
        assert!(validate_core_arguments("website_chat", &json!({
            "site": "gemma", "prompt": "hi",
            "debug_port": 18446744073709551615u64 })).is_err());
        assert!(validate_core_arguments("media_tools",
            &json!({ "limit": 501 })).is_err());
        assert!(validate_core_arguments("media_tools",
            &json!({ "limit": 500, "offset": 0 })).is_ok());
        // Generic schema bounds: maxLength, number minimum/maximum,
        // exclusive bounds in numeric and draft-4 boolean forms.
        let s = json!({ "type": "string", "minLength": 2, "maxLength": 3 });
        assert!(check_value("k", &json!("abcd"), &s).is_some());
        assert!(check_value("k", &json!("a"), &s).is_some());
        assert!(check_value("k", &json!("abc"), &s).is_none());
        let s = json!({ "type": "number", "minimum": 0.5, "maximum": 1.5 });
        assert!(check_value("k", &json!(0.25), &s).is_some());
        assert!(check_value("k", &json!(1.75), &s).is_some());
        assert!(check_value("k", &json!(1.5), &s).is_none());
        let s = json!({ "type": "number",
            "exclusiveMinimum": 0, "exclusiveMaximum": 1 });
        assert!(check_value("k", &json!(0), &s).is_some());
        assert!(check_value("k", &json!(1), &s).is_some());
        assert!(check_value("k", &json!(0.5), &s).is_none());
        let s = json!({ "type": "integer", "minimum": 0,
            "exclusiveMinimum": true, "maximum": 10,
            "exclusiveMaximum": true });
        assert!(check_value("k", &json!(0), &s).is_some());
        assert!(check_value("k", &json!(10), &s).is_some());
        assert!(check_value("k", &json!(5), &s).is_none());
        // Bounds declared without a type still apply.
        let s = json!({ "maxLength": 2 });
        assert!(check_value("k", &json!("abc"), &s).is_some());
        let s = json!({ "maximum": 3 });
        assert!(check_value("k", &json!(4), &s).is_some());
    }
}
