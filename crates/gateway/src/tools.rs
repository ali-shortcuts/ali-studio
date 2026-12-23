//! Tool-call translation between OpenAI and Anthropic shapes.
//!
//! The gateway normalizes both ingresses into [`ToolDef`] / [`ToolCall`]
//! / [`NormMessage`], then renders whichever shape the chosen provider
//! speaks — so an OpenAI client can use an Anthropic provider's tools
//! and vice versa (NexaRoute parity).
//!
//! Shape differences handled here:
//! * definitions: OpenAI `{"type":"function","function":{name,description,
//!   parameters}}` vs Anthropic `{name,description,input_schema}`;
//! * calls: OpenAI assistant `tool_calls[].function.arguments` is a JSON
//!   *string*; Anthropic `tool_use` block `input` is a JSON *object*;
//! * results: OpenAI `{"role":"tool","tool_call_id":..}` message vs
//!   Anthropic user `tool_result` block (`tool_use_id`, `is_error`);
//! * `tool_choice`: OpenAI `"auto"|"none"|"required"|{"type":"function",
//!   "function":{"name":..}}` vs Anthropic `{"type":"auto"|"any"|"none"|
//!   "tool","name":..}`;
//! * finish: OpenAI `finish_reason:"tool_calls"` (content may be null)
//!   vs Anthropic `stop_reason:"tool_use"` with `tool_use` blocks.

use crate::errors::GatewayError;
use serde_json::{json, Value};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ToolDef {
    pub name: String,
    pub description: Option<String>,
    /// JSON Schema object for the arguments.
    pub parameters: Value,
    /// Strict schema adherence (OpenAI `function.strict`, Anthropic
    /// tool `strict`); `None` = provider default.
    pub strict: Option<bool>,
    /// Anthropic prompt-cache marker, carried verbatim when present.
    pub cache_control: Option<Value>,
}

/// An image content block in either dialect: Anthropic
/// `{type:image,source:{type:base64,media_type,data}|{type:url,url}}`
/// vs OpenAI `{type:image_url,image_url:{url,detail}}` where `url` may
/// be a `data:<media_type>;base64,<data>` URI.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ImageBlock {
    pub media_type: Option<String>,
    /// Base64 payload (no data-URI prefix).
    pub data: Option<String>,
    pub url: Option<String>,
    /// OpenAI-only fidelity hint (`auto|low|high`); dropped for Anthropic.
    pub detail: Option<String>,
}

impl ImageBlock {
    /// OpenAI `image_url.url` form: the URL, or a data URI for base64.
    pub fn to_openai_url(&self) -> Option<String> {
        if let Some(u) = &self.url {
            return Some(u.clone());
        }
        match (&self.media_type, &self.data) {
            (Some(mt), Some(d)) => Some(format!("data:{mt};base64,{d}")),
            _ => None,
        }
    }
    /// Anthropic `image.source` object.
    pub fn to_anthropic_source(&self) -> Option<Value> {
        if let (Some(mt), Some(d)) = (&self.media_type, &self.data) {
            return Some(json!({"type": "base64", "media_type": normalize_media_type(mt), "data": d}));
        }
        self.url.as_ref().map(|u| json!({"type": "url", "url": u}))
    }
}

/// Map common non-standard image MIME types onto Anthropic's accepted set.
pub fn normalize_media_type(mt: &str) -> String {
    match mt.trim().to_ascii_lowercase().as_str() {
        "image/jpg" | "image/jpe" | "image/jp2" | "image/pipeg" => "image/jpeg".into(),
        "image/svg" | "image/svgz" => "image/svg+xml".into(),
        other => other.to_string(),
    }
}

/// A document block: Anthropic `{type:document,source:{type:base64|
/// url|text,...},title}` vs OpenAI `{type:file,file:{file_data,
/// filename}}` (file_data is a data URI).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DocumentBlock {
    pub media_type: Option<String>,
    pub data: Option<String>,
    pub url: Option<String>,
    /// Plain-text document body (Anthropic `source.type == "text"`).
    pub text: Option<String>,
    pub title: Option<String>,
    /// OpenAI-side uploaded file id (`file.file_id`); no Anthropic
    /// twin — preserved for OpenAI renders, fails closed cross-
    /// protocol instead of becoming a bogus `file:` URL (wave 11).
    pub file_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// Parsed arguments object (never a string internally).
    pub arguments: Value,
}

impl ToolCall {
    /// OpenAI wants arguments as a JSON string.
    pub fn arguments_string(&self) -> String {
        self.arguments.to_string()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ToolChoice {
    Auto,
    None,
    /// Model must call some tool (OpenAI "required" / Anthropic "any").
    Required,
    /// Model must call this tool.
    Specific(String),
    /// OpenAI `allowed_tools`: model may/must pick from a subset.
    /// Anthropic has no subset form: one name renders as `tool`,
    /// several render lossily as `any`/`auto` (documented, not silent
    /// in tests) — callers needing exactness must keep OpenAI upstream.
    AllowedTools { required: bool, names: Vec<String> },
}

/// Tool choice plus the orthogonal parallel-calls switch: OpenAI
/// top-level `parallel_tool_calls:false` vs Anthropic
/// `tool_choice.disable_parallel_tool_use:true`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ToolChoiceOptions {
    pub choice: Option<ToolChoice>,
    pub parallel_tool_calls: Option<bool>,
}

/// One normalized conversation message.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct NormMessage {
    /// system | user | assistant | tool
    pub role: String,
    pub text: String,
    /// Assistant tool calls (role == "assistant").
    pub tool_calls: Vec<ToolCall>,
    /// For role == "tool": the call this message answers.
    pub tool_call_id: Option<String>,
    /// For role == "tool": the tool reported an error.
    pub is_error: bool,
    /// Image blocks (user turns, and tool results carrying images).
    pub images: Vec<ImageBlock>,
    /// Document blocks (user turns).
    pub documents: Vec<DocumentBlock>,
    /// Assistant refusal text (OpenAI `refusal` part/field). Anthropic
    /// has no refusal block; it renders as text there.
    pub refusal: Option<String>,
    /// Raw Anthropic `thinking`/`redacted_thinking` blocks, preserved
    /// verbatim: signed blocks must replay unchanged or Anthropic
    /// rejects tool-use continuations. Never fabricated from OpenAI
    /// `reasoning_content` (unsigned thinking poisons replay).
    pub thinking: Vec<Value>,
    /// OpenAI-compat `reasoning_content` text (unsigned; OpenAI-side only).
    pub reasoning: Option<String>,
    /// Tool name on a tool/function result message, when supplied.
    pub name: Option<String>,
    /// Anthropic prompt-cache marker on this message's last block.
    pub cache_control: Option<Value>,
}

impl NormMessage {
    pub fn text(role: &str, text: impl Into<String>) -> Self {
        Self { role: role.into(), text: text.into(), ..Default::default() }
    }
}

// ---------------------------------------------------------------------------
// Arguments string <-> object
// ---------------------------------------------------------------------------

/// Parse OpenAI's arguments string. Empty means `{}`. A non-object JSON
/// value or invalid JSON is an invalid-request error (fail closed rather
/// than forwarding garbage to a provider).
pub fn parse_arguments(raw: &str, param: &str) -> Result<Value, GatewayError> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(json!({}));
    }
    match serde_json::from_str::<Value>(raw) {
        Ok(v @ Value::Object(_)) => Ok(v),
        Ok(_) => Err(GatewayError::invalid(param, "tool arguments must be a JSON object")),
        Err(e) => Err(GatewayError::invalid(param, format!("tool arguments are not valid JSON: {e}"))),
    }
}

// ---------------------------------------------------------------------------
// Tool definitions
// ---------------------------------------------------------------------------

fn check_tool_name(name: &str, param: &str, seen: &mut Vec<String>) -> Result<(), GatewayError> {
    if seen.iter().any(|n| n == name) {
        return Err(GatewayError::invalid(param, format!("duplicate tool name {name:?}")));
    }
    seen.push(name.to_string());
    Ok(())
}

fn check_schema(schema: &Value, param: &str) -> Result<Value, GatewayError> {
    if !schema.is_object() {
        return Err(GatewayError::invalid(param, "tool parameters must be a JSON Schema object"));
    }
    let mut schema = schema.clone();
    // Anthropic requires input_schema.type == "object"; some OpenAI
    // clients omit it. Inject rather than forwarding a certain 400.
    if schema.get("type").is_none() {
        schema["type"] = json!("object");
    }
    Ok(schema)
}

pub fn parse_openai_tools(body: &Value) -> Result<Vec<ToolDef>, GatewayError> {
    let mut out = Vec::new();
    let mut seen = Vec::new();
    // Legacy `functions: [{name,description,parameters}]` (pre-tools API).
    let legacy = body.get("tools").is_none() && body.get("functions").is_some();
    let Some(arr) = body.get("tools").or_else(|| body.get("functions")) else { return Ok(out) };
    let arr = arr.as_array().ok_or_else(|| GatewayError::invalid("tools", "tools must be an array"))?;
    for (i, t) in arr.iter().enumerate() {
        if let Some(ty) = t["type"].as_str() {
            if ty != "function" {
                // e.g. OpenAI custom/grammar tools: no Anthropic twin.
                return Err(GatewayError::invalid(
                    &format!("tools[{i}].type"),
                    format!("unsupported tool type {ty:?} (only \"function\" translates)"),
                ));
            }
        }
        let f = if legacy { t } else { t.get("function").unwrap_or(t) };
        let name = f["name"].as_str().filter(|s| !s.trim().is_empty()).ok_or_else(|| {
            GatewayError::invalid(&format!("tools[{i}].function.name"), "tool name is required")
        })?;
        check_tool_name(name, &format!("tools[{i}].function.name"), &mut seen)?;
        out.push(ToolDef {
            name: name.to_string(),
            description: f["description"].as_str().map(|s| s.to_string()),
            parameters: check_schema(
                f.get("parameters").unwrap_or(&json!({"type": "object"})),
                &format!("tools[{i}].function.parameters"),
            )?,
            strict: f["strict"].as_bool(),
            cache_control: t.get("cache_control").cloned().filter(|v| !v.is_null()),
        });
    }
    Ok(out)
}

pub fn parse_anthropic_tools(body: &Value) -> Result<Vec<ToolDef>, GatewayError> {
    let mut out = Vec::new();
    let mut seen = Vec::new();
    let Some(arr) = body.get("tools") else { return Ok(out) };
    let arr = arr.as_array().ok_or_else(|| GatewayError::invalid("tools", "tools must be an array"))?;
    for (i, t) in arr.iter().enumerate() {
        if let Some(ty) = t["type"].as_str().filter(|ty| *ty != "custom") {
            // Anthropic server tools (web_search_20250305, bash_*, ...)
            // run upstream-side; rendering one as a client function
            // would silently change who executes it. Fail closed.
            // (`"custom"` is the explicit client-tool type: allowed.)
            return Err(GatewayError::invalid(
                &format!("tools[{i}].type"),
                format!("unsupported Anthropic server tool type {ty:?} (no OpenAI twin)"),
            ));
        }
        let name = t["name"].as_str().filter(|s| !s.trim().is_empty()).ok_or_else(|| {
            GatewayError::invalid(&format!("tools[{i}].name"), "tool name is required")
        })?;
        check_tool_name(name, &format!("tools[{i}].name"), &mut seen)?;
        out.push(ToolDef {
            name: name.to_string(),
            description: t["description"].as_str().map(|s| s.to_string()),
            parameters: check_schema(
                t.get("input_schema").unwrap_or(&json!({"type": "object"})),
                &format!("tools[{i}].input_schema"),
            )?,
            strict: t["strict"].as_bool(),
            cache_control: t.get("cache_control").cloned().filter(|v| !v.is_null()),
        });
    }
    Ok(out)
}

pub fn tools_to_openai(tools: &[ToolDef]) -> Value {
    Value::Array(
        tools
            .iter()
            .map(|t| {
                let mut f = json!({"name": t.name, "parameters": t.parameters});
                if let Some(d) = &t.description {
                    f["description"] = json!(d);
                }
                if let Some(strict) = t.strict {
                    f["strict"] = json!(strict);
                }
                json!({"type": "function", "function": f})
            })
            .collect(),
    )
}

pub fn tools_to_anthropic(tools: &[ToolDef]) -> Value {
    Value::Array(
        tools
            .iter()
            .map(|t| {
                let mut v = json!({"name": t.name, "input_schema": t.parameters});
                if let Some(d) = &t.description {
                    v["description"] = json!(d);
                }
                if let Some(strict) = t.strict {
                    v["strict"] = json!(strict);
                }
                if let Some(cc) = &t.cache_control {
                    v["cache_control"] = cc.clone();
                }
                v
            })
            .collect(),
    )
}

// ---------------------------------------------------------------------------
// Tool-name sanitization (NexaRoute NameMap parity)
// ---------------------------------------------------------------------------

/// Bidirectional map between client tool names and upstream-safe names.
/// OpenAI accepts `^[a-zA-Z0-9_-]{1,64}$`, Anthropic the same to 128
/// chars, but MCP-style names carry dots/colons/slashes or overflow.
/// Well-formed names pass through byte-identical; only renamed tools
/// are recorded, and [`NameMap::reverse`] restores originals in
/// responses. NOTE: not yet wired in `lib.rs` routing — available for
/// the provider-call path; until then names forward verbatim.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NameMap {
    fwd: std::collections::HashMap<String, String>,
    rev: std::collections::HashMap<String, String>,
}

impl NameMap {
    pub fn for_openai(names: &[String]) -> Self {
        Self::new(names, 64)
    }
    pub fn for_anthropic(names: &[String]) -> Self {
        Self::new(names, 128)
    }
    fn new(names: &[String], max_len: usize) -> Self {
        let mut map = Self::default();
        let mut used: Vec<String> = Vec::new();
        for original in names {
            let original = original.trim();
            if original.is_empty() || used.iter().any(|u| u == original) {
                continue;
            }
            if original.len() <= max_len && is_safe_tool_name(original) {
                used.push(original.to_string());
                continue;
            }
            let base = sanitize_tool_name(original, max_len);
            let mut sanitized = base.clone();
            let mut i = 2;
            while used.contains(&sanitized) {
                let suffix = format!("-{i}");
                let keep = max_len.saturating_sub(suffix.len());
                sanitized = format!("{}{suffix}", &base[..keep.min(base.len())]);
                i += 1;
            }
            used.push(sanitized.clone());
            if sanitized != original {
                map.fwd.insert(original.to_string(), sanitized.clone());
                map.rev.insert(sanitized, original.to_string());
            }
        }
        map
    }
    pub fn is_empty(&self) -> bool {
        self.fwd.is_empty()
    }
    pub fn forward(&self, name: &str) -> String {
        self.fwd.get(name).cloned().unwrap_or_else(|| name.to_string())
    }
    pub fn reverse(&self, name: &str) -> String {
        self.rev.get(name).cloned().unwrap_or_else(|| name.to_string())
    }
}

pub fn is_safe_tool_name(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn sanitize_tool_name(name: &str, max_len: usize) -> String {
    let mut out: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
        .collect();
    if out.is_empty() {
        out = "tool".into();
    }
    if out.len() > max_len {
        // Hash tail keeps long names unique instead of colliding.
        let mut hash: u64 = 0xcbf29ce484222325;
        for b in out.bytes() {
            hash = (hash ^ b as u64).wrapping_mul(0x100000001b3);
        }
        let tail = format!("-{:08x}", hash & 0xffff_ffff);
        let keep = max_len.saturating_sub(tail.len()).max(1);
        out = format!("{}{tail}", &out[..keep.min(out.len())]);
    }
    out
}

// ---------------------------------------------------------------------------
// tool_choice
// ---------------------------------------------------------------------------

pub fn parse_openai_tool_choice(body: &Value) -> Result<Option<ToolChoice>, GatewayError> {
    Ok(parse_openai_tool_choice_full(body)?.choice)
}

/// OpenAI choice + `parallel_tool_calls`, with legacy `function_call`
/// (`"auto"|"none"|{"name":..}`) as fallback when `tool_choice` absent.
pub fn parse_openai_tool_choice_full(body: &Value) -> Result<ToolChoiceOptions, GatewayError> {
    let parallel = match body.get("parallel_tool_calls") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => {
            return Err(GatewayError::invalid(
                "parallel_tool_calls",
                "parallel_tool_calls must be a boolean",
            ))
        }
    };
    let choice = match body.get("tool_choice") {
        None | Some(Value::Null) => match body.get("function_call") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => match s.as_str() {
                "auto" => Some(ToolChoice::Auto),
                "none" => Some(ToolChoice::None),
                other => {
                    return Err(GatewayError::invalid(
                        "function_call",
                        format!("unknown function_call {other:?} (auto|none)"),
                    ))
                }
            },
            Some(v) => match v["name"].as_str().filter(|n| !n.is_empty()) {
                Some(n) => Some(ToolChoice::Specific(n.to_string())),
                None => {
                    return Err(GatewayError::invalid(
                        "function_call",
                        "function_call object must name a function",
                    ))
                }
            },
        },
        Some(Value::String(s)) => Some(match s.as_str() {
            "auto" => ToolChoice::Auto,
            "none" => ToolChoice::None,
            "required" => ToolChoice::Required,
            other => {
                return Err(GatewayError::invalid(
                    "tool_choice",
                    format!("unknown tool_choice {other:?} (auto|none|required)"),
                ))
            }
        }),
        Some(v) if v["type"].as_str() == Some("allowed_tools") => {
            let required = match v["mode"].as_str() {
                Some("required") => true,
                Some("auto") | None => false,
                Some(other) => {
                    return Err(GatewayError::invalid(
                        "tool_choice.mode",
                        format!("unknown allowed_tools mode {other:?} (auto|required)"),
                    ))
                }
            };
            let mut names = Vec::new();
            if let Some(tools) = v["tools"].as_array() {
                for t in tools {
                    if let Some(n) = t["function"]["name"].as_str().or_else(|| t["name"].as_str()) {
                        if !n.is_empty() && !names.iter().any(|x: &String| x == n) {
                            names.push(n.to_string());
                        }
                    }
                }
            }
            if names.is_empty() {
                return Err(GatewayError::invalid(
                    "tool_choice.tools",
                    "allowed_tools must list at least one tool",
                ));
            }
            Some(ToolChoice::AllowedTools { required, names })
        }
        Some(v) => {
            if let Some(ty) = v["type"].as_str() {
                if ty != "function" {
                    return Err(GatewayError::invalid(
                        "tool_choice.type",
                        format!("unsupported tool_choice type {ty:?}"),
                    ));
                }
            }
            let name = v["function"]["name"].as_str().or_else(|| v["name"].as_str());
            match name {
                Some(n) if !n.is_empty() => Some(ToolChoice::Specific(n.to_string())),
                _ => {
                    return Err(GatewayError::invalid(
                        "tool_choice",
                        "tool_choice object must name a function",
                    ))
                }
            }
        }
    };
    Ok(ToolChoiceOptions { choice, parallel_tool_calls: parallel })
}

pub fn parse_anthropic_tool_choice(body: &Value) -> Result<Option<ToolChoice>, GatewayError> {
    Ok(parse_anthropic_tool_choice_full(body)?.choice)
}

/// Anthropic choice + `disable_parallel_tool_use` (any/auto/tool forms).
pub fn parse_anthropic_tool_choice_full(body: &Value) -> Result<ToolChoiceOptions, GatewayError> {
    match body.get("tool_choice") {
        None | Some(Value::Null) => Ok(ToolChoiceOptions::default()),
        Some(v) => {
            let parallel = match v.get("disable_parallel_tool_use") {
                None | Some(Value::Null) => None,
                Some(Value::Bool(b)) => Some(!*b),
                Some(_) => {
                    return Err(GatewayError::invalid(
                        "tool_choice.disable_parallel_tool_use",
                        "disable_parallel_tool_use must be a boolean",
                    ))
                }
            };
            let choice = match v["type"].as_str() {
                Some("auto") => ToolChoice::Auto,
                Some("none") => ToolChoice::None,
                Some("any") => ToolChoice::Required,
                Some("tool") => match v["name"].as_str().filter(|s| !s.is_empty()) {
                    Some(n) => ToolChoice::Specific(n.to_string()),
                    None => {
                        return Err(GatewayError::invalid(
                            "tool_choice.name",
                            "tool_choice type \"tool\" requires a name",
                        ))
                    }
                },
                _ => {
                    return Err(GatewayError::invalid(
                        "tool_choice.type",
                        "unknown tool_choice type (auto|any|none|tool)",
                    ))
                }
            };
            Ok(ToolChoiceOptions { choice: Some(choice), parallel_tool_calls: parallel })
        }
    }
}

pub fn tool_choice_to_openai(choice: &ToolChoice) -> Value {
    match choice {
        ToolChoice::Auto => json!("auto"),
        ToolChoice::None => json!("none"),
        ToolChoice::Required => json!("required"),
        ToolChoice::Specific(name) => {
            json!({"type": "function", "function": {"name": name}})
        }
        ToolChoice::AllowedTools { required, names } => json!({
            "type": "allowed_tools",
            "mode": if *required { "required" } else { "auto" },
            "tools": names.iter()
                .map(|n| json!({"type": "function", "function": {"name": n}}))
                .collect::<Vec<_>>(),
        }),
    }
}

pub fn tool_choice_to_anthropic(choice: &ToolChoice) -> Value {
    tool_choice_to_anthropic_full(&ToolChoiceOptions {
        choice: Some(choice.clone()),
        parallel_tool_calls: None,
    })
    .unwrap_or_else(|| json!({"type": "auto"}))
}

/// Render Anthropic `tool_choice`, folding `parallel_tool_calls:false`
/// into `disable_parallel_tool_use:true`. `None` choice renders `None`
/// unless parallel is explicitly false (then `auto` + disable, the
/// only way Anthropic can express it).
pub fn tool_choice_to_anthropic_full(opts: &ToolChoiceOptions) -> Option<Value> {
    let mut v = match &opts.choice {
        None => {
            if opts.parallel_tool_calls == Some(false) {
                json!({"type": "auto"})
            } else {
                return None;
            }
        }
        Some(ToolChoice::Auto) => json!({"type": "auto"}),
        Some(ToolChoice::None) => json!({"type": "none"}),
        Some(ToolChoice::Required) => json!({"type": "any"}),
        Some(ToolChoice::Specific(name)) => json!({"type": "tool", "name": name}),
        Some(ToolChoice::AllowedTools { required, names }) => {
            if names.len() == 1 {
                json!({"type": "tool", "name": names[0]})
            } else if *required {
                json!({"type": "any"}) // lossy: subset not expressible
            } else {
                json!({"type": "auto"}) // lossy: subset not expressible
            }
        }
    };
    if opts.parallel_tool_calls == Some(false) && v["type"] != "none" {
        v["disable_parallel_tool_use"] = json!(true);
    }
    Some(v)
}

/// Fields to merge into an OpenAI request body for these options
/// (`tool_choice` and/or `parallel_tool_calls`).
pub fn tool_choice_openai_fields(opts: &ToolChoiceOptions) -> Vec<(&'static str, Value)> {
    let mut out = Vec::new();
    if let Some(c) = &opts.choice {
        out.push(("tool_choice", tool_choice_to_openai(c)));
    }
    if let Some(p) = opts.parallel_tool_calls {
        out.push(("parallel_tool_calls", json!(p)));
    }
    out
}

// ---------------------------------------------------------------------------
// System prompt, stop sequences, reasoning effort
// ---------------------------------------------------------------------------

/// Extract the Anthropic top-level `system` (string, or array of text
/// blocks; non-text blocks are an error, never silently dropped).
pub fn parse_anthropic_system(body: &Value) -> Result<Option<String>, GatewayError> {
    match body.get("system") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone()).filter(|s| !s.is_empty())),
        Some(Value::Array(blocks)) => {
            let mut parts = Vec::new();
            for (i, b) in blocks.iter().enumerate() {
                if b["type"].as_str() != Some("text") {
                    return Err(GatewayError::invalid(
                        &format!("system[{i}].type"),
                        "only text blocks are supported in system",
                    ));
                }
                if let Some(t) = b["text"].as_str() {
                    if !t.is_empty() {
                        parts.push(t.to_string());
                    }
                }
            }
            Ok(Some(parts.join("\n")).filter(|s| !s.is_empty()))
        }
        Some(_) => Err(GatewayError::invalid("system", "system must be a string or text blocks")),
    }
}

/// Anthropic `system` as cacheable text blocks.
pub fn system_to_anthropic_blocks(system: &str, cache_control: Option<&Value>) -> Value {
    let mut block = json!({"type": "text", "text": system});
    if let Some(cc) = cache_control {
        block["cache_control"] = cc.clone();
    }
    json!([block])
}

/// Lift OpenAI system/developer turns out of a message list into one
/// system string (joined with `\n`, order preserved); the rest keep
/// their order. Developer turns have no Anthropic twin and fold into
/// system, matching NexaRoute.
pub fn extract_system(messages: Vec<NormMessage>) -> (Option<String>, Vec<NormMessage>) {
    let mut parts = Vec::new();
    let mut rest = Vec::new();
    for m in messages {
        if m.role == "system" || m.role == "developer" {
            if !m.text.is_empty() {
                parts.push(m.text);
            }
        } else {
            rest.push(m);
        }
    }
    (Some(parts.join("\n")).filter(|s| !s.is_empty()), rest)
}

/// OpenAI `stop` (string | string[]) normalized to a list.
pub fn parse_openai_stop(body: &Value) -> Vec<String> {
    match body.get("stop") {
        Some(Value::String(s)) if !s.is_empty() => vec![s.clone()],
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|v| v.as_str().filter(|s| !s.is_empty()).map(|s| s.to_string()))
            .collect(),
        _ => Vec::new(),
    }
}

/// Anthropic `stop_sequences` normalized to a list.
pub fn parse_anthropic_stop(body: &Value) -> Vec<String> {
    match body.get("stop_sequences") {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|v| v.as_str().filter(|s| !s.is_empty()).map(|s| s.to_string()))
            .collect(),
        _ => Vec::new(),
    }
}

/// Render stop sequences in OpenAI form (single string stays a string).
pub fn stop_to_openai(seqs: &[String]) -> Option<Value> {
    match seqs {
        [] => None,
        [one] => Some(json!(one)),
        many => Some(json!(many)),
    }
}

/// OpenAI `reasoning_effort` -> Anthropic thinking budget tokens.
/// `None` = thinking off/absent. Caller must keep
/// `max_tokens > budget` (Anthropic hard-rejects otherwise).
pub fn reasoning_effort_to_thinking_budget(effort: &str) -> Option<u64> {
    match effort.trim().to_ascii_lowercase().as_str() {
        "" | "none" | "off" | "disabled" => None,
        "minimal" | "low" => Some(2048),
        "medium" => Some(8192),
        "high" => Some(16384),
        "xhigh" | "max" => Some(32768),
        _ => Some(8192),
    }
}

/// Anthropic thinking budget -> OpenAI `reasoning_effort` level.
pub fn thinking_budget_to_reasoning_effort(budget: u64) -> &'static str {
    match budget {
        0 => "none",
        1..=2048 => "low",
        2049..=12288 => "medium",
        _ => "high",
    }
}

// ---------------------------------------------------------------------------
// Messages: parse each ingress, render each provider shape
// ---------------------------------------------------------------------------

fn content_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter(|p| matches!(p["type"].as_str(), Some("text") | Some("input_text") | None))
            .filter_map(|p| p["text"].as_str())
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

/// Parse an OpenAI `image_url` value (object or bare string) into an
/// [`ImageBlock`], splitting `data:` URIs into media type + payload.
/// Split a `data:` URI into (media type, base64 payload), accepting
/// parameters (`data:image/png;charset=binary;base64,...`) and
/// case-insensitive scheme/`base64` marker. None when not base64.
fn split_data_uri(url: &str) -> Option<(String, String)> {
    let rest = url.get(..5).filter(|p| p.eq_ignore_ascii_case("data:"))
        .map(|_| &url[5..])?;
    let (meta, data) = rest.split_once(',')?;
    let mut parts = meta.split(';');
    let media_type = parts.next().unwrap_or("").trim().to_string();
    if !parts.any(|p| p.trim().eq_ignore_ascii_case("base64")) {
        return None;
    }
    Some((media_type, data.to_string()))
}

fn parse_openai_image(v: &Value) -> Option<ImageBlock> {
    let (url, detail) = match v {
        Value::String(u) => (u.clone(), None),
        Value::Object(_) => (
            v["url"].as_str()?.to_string(),
            v["detail"].as_str().map(|s| s.to_string()),
        ),
        _ => return None,
    };
    let url = url.trim().to_string();
    if url.is_empty() {
        return None;
    }
    if let Some((mt, data)) = split_data_uri(&url) {
        return Some(ImageBlock {
            media_type: Some(normalize_media_type(&mt)),
            data: Some(data),
            url: None,
            detail,
        });
    }
    // Non-base64 data URI (e.g. svg): keep as URL source.
    Some(ImageBlock { media_type: None, data: None, url: Some(url), detail })
}

fn parse_anthropic_image(block: &Value) -> Option<ImageBlock> {
    let src = &block["source"];
    match src["type"].as_str() {
        Some("base64") => Some(ImageBlock {
            media_type: src["media_type"].as_str().map(normalize_media_type),
            data: src["data"].as_str().map(|s| s.to_string()),
            url: None,
            detail: None,
        })
        .filter(|i| i.media_type.is_some() && i.data.is_some()),
        Some("url") => src["url"].as_str().filter(|u| !u.is_empty()).map(|u| ImageBlock {
            url: Some(u.to_string()),
            ..Default::default()
        }),
        _ => None,
    }
}

fn parse_anthropic_document(block: &Value) -> Option<DocumentBlock> {
    let src = &block["source"];
    let title = block["title"].as_str().map(|s| s.to_string());
    match src["type"].as_str() {
        Some("base64") => Some(DocumentBlock {
            media_type: src["media_type"].as_str().map(|s| s.to_string()),
            data: src["data"].as_str().map(|s| s.to_string()),
            title,
            ..Default::default()
        }),
        Some("url") => Some(DocumentBlock {
            url: src["url"].as_str().map(|s| s.to_string()),
            title,
            ..Default::default()
        }),
        Some("text") => Some(DocumentBlock {
            media_type: Some("text/plain".into()),
            text: src["data"].as_str().map(|s| s.to_string()),
            title,
            ..Default::default()
        }),
        _ => None,
    }
}

/// Fill text/images/documents/refusal from an OpenAI content value.
/// Unknown part types are an error: silently dropping content changes
/// the request's meaning (fail closed, NexaRoute parity).
fn fill_openai_content(msg: &mut NormMessage, content: &Value, param: &str) -> Result<(), GatewayError> {
    match content {
        Value::Null => Ok(()),
        Value::String(s) => {
            msg.text = s.clone();
            Ok(())
        }
        Value::Array(parts) => {
            for (k, part) in parts.iter().enumerate() {
                if let Some(cc) = part.get("cache_control").filter(|v| !v.is_null()) {
                    msg.cache_control = Some(cc.clone());
                }
                match part["type"].as_str() {
                    Some("text") | Some("input_text") => {
                        if let Some(t) = part["text"].as_str() {
                            msg.text.push_str(t);
                        }
                    }
                    Some("image_url") => {
                        let img = parse_openai_image(&part["image_url"]).ok_or_else(|| {
                            GatewayError::invalid(
                                &format!("{param}[{k}].image_url"),
                                "image_url part has no usable URL",
                            )
                        })?;
                        msg.images.push(img);
                    }
                    Some("file") => {
                        let f = &part["file"];
                        let mut doc = DocumentBlock {
                            title: f["filename"].as_str().map(|s| s.to_string()),
                            ..Default::default()
                        };
                        if let Some(data) = f["file_data"].as_str() {
                            if let Some((mt, payload)) = split_data_uri(data) {
                                doc.media_type = Some(mt);
                                doc.data = Some(payload);
                            } else {
                                doc.data = Some(data.to_string());
                            }
                        }
                        doc.file_id = f["file_id"].as_str()
                            .filter(|id| !id.is_empty()).map(|id| id.to_string());
                        if doc.data.is_none() && doc.file_id.is_none() {
                            return Err(GatewayError::invalid(
                                &format!("{param}[{k}].file"),
                                "file part requires file_data or file_id",
                            ));
                        }
                        msg.documents.push(doc);
                    }
                    Some("refusal") => {
                        if let Some(t) = part["refusal"].as_str() {
                            msg.refusal = Some(t.to_string());
                        }
                    }
                    Some(other) => {
                        return Err(GatewayError::invalid(
                            &format!("{param}[{k}].type"),
                            format!("unsupported content part type {other:?} for translation"),
                        ))
                    }
                    None => {
                        return Err(GatewayError::invalid(
                            &format!("{param}[{k}].type"),
                            "content part type is required",
                        ))
                    }
                }
            }
            Ok(())
        }
        _ => Err(GatewayError::invalid(param, "content must be a string or an array of parts")),
    }
}

pub fn parse_openai_messages(body: &Value) -> Result<Vec<NormMessage>, GatewayError> {
    let mut out: Vec<NormMessage> = Vec::new();
    let Some(arr) = body["messages"].as_array() else { return Ok(out) };
    for (i, m) in arr.iter().enumerate() {
        let role_raw = m["role"].as_str().unwrap_or("user").trim().to_ascii_lowercase();
        // Legacy role "function" is a tool result keyed by name.
        let role = if role_raw == "function" { "tool".to_string() } else { role_raw };
        if !matches!(role.as_str(), "system" | "developer" | "user" | "assistant" | "tool") {
            return Err(GatewayError::invalid(
                &format!("messages[{i}].role"),
                format!("unsupported message role {role:?}"),
            ));
        }
        let mut msg = NormMessage::text(&role, "");
        fill_openai_content(&mut msg, &m["content"], &format!("messages[{i}].content"))?;
        if let Some(r) = m["refusal"].as_str() {
            msg.refusal = Some(r.to_string());
        }
        if let Some(r) = m["reasoning_content"].as_str().filter(|s| !s.is_empty()) {
            msg.reasoning = Some(r.to_string());
        }
        msg.name = m["name"].as_str().map(|s| s.to_string());
        if role == "tool" {
            msg.tool_call_id = m["tool_call_id"].as_str().map(|s| s.to_string());
            if msg.tool_call_id.is_none() {
                // Legacy function result: match the most recent assistant
                // call with this name (ids were synthesized for those).
                if let Some(name) = &msg.name {
                    msg.tool_call_id = out
                        .iter()
                        .rev()
                        .flat_map(|p| p.tool_calls.iter().rev())
                        .find(|c| &c.name == name)
                        .map(|c| c.id.clone());
                }
            }
            if msg.tool_call_id.as_deref().filter(|s| !s.is_empty()).is_none() {
                return Err(GatewayError::invalid(
                    &format!("messages[{i}].tool_call_id"),
                    "tool message requires tool_call_id",
                ));
            }
        }
        if let Some(calls) = m["tool_calls"].as_array() {
            let mut seen_ids: Vec<String> = Vec::new();
            for (j, c) in calls.iter().enumerate() {
                if let Some(ty) = c["type"].as_str() {
                    if ty != "function" {
                        return Err(GatewayError::invalid(
                            &format!("messages[{i}].tool_calls[{j}].type"),
                            format!("unsupported tool call type {ty:?}"),
                        ));
                    }
                }
                let f = c.get("function").unwrap_or(c);
                let name = f["name"].as_str().filter(|s| !s.trim().is_empty()).ok_or_else(|| {
                    GatewayError::invalid(
                        &format!("messages[{i}].tool_calls[{j}].function.name"),
                        "tool call requires a function name",
                    )
                })?;
                let id = c["id"].as_str().filter(|s| !s.is_empty()).ok_or_else(|| {
                    GatewayError::invalid(
                        &format!("messages[{i}].tool_calls[{j}].id"),
                        "tool call requires an id",
                    )
                })?;
                if seen_ids.iter().any(|x| x == id) {
                    return Err(GatewayError::invalid(
                        &format!("messages[{i}].tool_calls[{j}].id"),
                        format!("duplicate tool call id {id:?}"),
                    ));
                }
                seen_ids.push(id.to_string());
                let arguments = match &f["arguments"] {
                    Value::String(s) => parse_arguments(
                        s,
                        &format!("messages[{i}].tool_calls[{j}].function.arguments"),
                    )?,
                    Value::Object(_) => f["arguments"].clone(),
                    Value::Null => json!({}),
                    _ => {
                        return Err(GatewayError::invalid(
                            &format!("messages[{i}].tool_calls[{j}].function.arguments"),
                            "arguments must be a JSON string",
                        ))
                    }
                };
                msg.tool_calls.push(ToolCall {
                    id: id.to_string(),
                    name: name.to_string(),
                    arguments,
                });
            }
        }
        // Legacy assistant `function_call: {name, arguments}` (no id:
        // synthesize a stable one so the result turn can reference it).
        if msg.tool_calls.is_empty() && m["function_call"].is_object() {
            let f = &m["function_call"];
            if let Some(name) = f["name"].as_str().filter(|s| !s.is_empty()) {
                let arguments = match &f["arguments"] {
                    Value::String(s) => parse_arguments(
                        s,
                        &format!("messages[{i}].function_call.arguments"),
                    )?,
                    Value::Object(_) => f["arguments"].clone(),
                    _ => json!({}),
                };
                msg.tool_calls.push(ToolCall {
                    id: format!("call_{name}_{i}"),
                    name: name.to_string(),
                    arguments,
                });
            }
        }
        out.push(msg);
    }
    Ok(out)
}

pub fn parse_anthropic_messages(body: &Value) -> Result<Vec<NormMessage>, GatewayError> {
    let mut out = Vec::new();
    let Some(arr) = body["messages"].as_array() else { return Ok(out) };
    for (i, m) in arr.iter().enumerate() {
        let role = m["role"].as_str().unwrap_or("user").trim().to_ascii_lowercase();
        if role != "user" && role != "assistant" {
            return Err(GatewayError::invalid(
                &format!("messages[{i}].role"),
                format!("unsupported Anthropic message role {role:?} (system is top-level)"),
            ));
        }
        match &m["content"] {
            Value::String(s) => out.push(NormMessage::text(&role, s.clone())),
            Value::Array(blocks) => {
                // Tool results are emitted BEFORE any trailing user text
                // so OpenAI rendering keeps tool messages immediately
                // after the assistant tool_calls they answer.
                let mut msg = NormMessage::text(&role, "");
                let mut results = Vec::new();
                for (k, b) in blocks.iter().enumerate() {
                    if let Some(cc) = b.get("cache_control").filter(|v| !v.is_null()) {
                        msg.cache_control = Some(cc.clone());
                    }
                    match b["type"].as_str() {
                        Some("text") => {
                            if let Some(t) = b["text"].as_str() {
                                msg.text.push_str(t);
                            }
                        }
                        Some("image") => {
                            let img = parse_anthropic_image(b).ok_or_else(|| {
                                GatewayError::invalid(
                                    &format!("messages[{i}].content[{k}].source"),
                                    "image block has no usable source",
                                )
                            })?;
                            msg.images.push(img);
                        }
                        Some("document") => {
                            let doc = parse_anthropic_document(b).ok_or_else(|| {
                                GatewayError::invalid(
                                    &format!("messages[{i}].content[{k}].source"),
                                    "document block has no usable source",
                                )
                            })?;
                            msg.documents.push(doc);
                        }
                        Some("thinking") | Some("redacted_thinking") => {
                            msg.thinking.push(b.clone());
                        }
                        Some("tool_use") => {
                            if role != "assistant" {
                                return Err(GatewayError::invalid(
                                    &format!("messages[{i}].content[{k}]"),
                                    "tool_use blocks require assistant role",
                                ));
                            }
                            let id = b["id"].as_str().filter(|s| !s.is_empty()).ok_or_else(|| {
                                GatewayError::invalid(
                                    &format!("messages[{i}].content[{k}].id"),
                                    "tool_use requires an id",
                                )
                            })?;
                            let name = b["name"].as_str().filter(|s| !s.is_empty()).ok_or_else(|| {
                                GatewayError::invalid(
                                    &format!("messages[{i}].content[{k}].name"),
                                    "tool_use requires a name",
                                )
                            })?;
                            if !b["input"].is_object() && !b["input"].is_null() {
                                return Err(GatewayError::invalid(
                                    &format!("messages[{i}].content[{k}].input"),
                                    "tool_use input must be an object",
                                ));
                            }
                            msg.tool_calls.push(ToolCall {
                                id: id.to_string(),
                                name: name.to_string(),
                                arguments: if b["input"].is_object() {
                                    b["input"].clone()
                                } else {
                                    json!({})
                                },
                            });
                        }
                        Some("tool_result") => {
                            if role != "user" {
                                return Err(GatewayError::invalid(
                                    &format!("messages[{i}].content[{k}]"),
                                    "tool_result blocks require user role",
                                ));
                            }
                            let id = b["tool_use_id"].as_str().filter(|s| !s.is_empty()).ok_or_else(|| {
                                GatewayError::invalid(
                                    &format!("messages[{i}].content[{k}].tool_use_id"),
                                    "tool_result requires tool_use_id",
                                )
                            })?;
                            let mut result = NormMessage {
                                role: "tool".into(),
                                text: content_text(&b["content"]),
                                tool_call_id: Some(id.to_string()),
                                is_error: b["is_error"].as_bool().unwrap_or(false),
                                ..Default::default()
                            };
                            if let Some(inner) = b["content"].as_array() {
                                for ib in inner {
                                    match ib["type"].as_str() {
                                        Some("image") => {
                                            if let Some(img) = parse_anthropic_image(ib) {
                                                result.images.push(img);
                                            }
                                        }
                                        Some("document") => {
                                            if let Some(doc) = parse_anthropic_document(ib) {
                                                result.documents.push(doc);
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                            }
                            results.push(result);
                        }
                        Some(other) => {
                            return Err(GatewayError::invalid(
                                &format!("messages[{i}].content[{k}].type"),
                                format!("unsupported Anthropic content block {other:?} for translation"),
                            ))
                        }
                        None => {
                            return Err(GatewayError::invalid(
                                &format!("messages[{i}].content[{k}].type"),
                                "content block type is required",
                            ))
                        }
                    }
                }
                let has_results = !results.is_empty();
                out.extend(results);
                // Skip a purely-empty shell left by a results-only
                // turn; keep genuinely empty turns otherwise.
                let shell = msg.text.is_empty()
                    && msg.tool_calls.is_empty()
                    && msg.images.is_empty()
                    && msg.documents.is_empty()
                    && msg.thinking.is_empty();
                if !shell || !has_results {
                    out.push(msg);
                }
            }
            _ => out.push(NormMessage::text(&role, "")),
        }
    }
    Ok(out)
}

fn openai_image_part(img: &ImageBlock) -> Option<Value> {
    let url = img.to_openai_url()?;
    let mut iu = json!({"url": url});
    if let Some(d) = &img.detail {
        iu["detail"] = json!(d);
    }
    Some(json!({"type": "image_url", "image_url": iu}))
}

fn openai_document_part(doc: &DocumentBlock) -> Option<Value> {
    if doc.data.is_none() && doc.text.is_none() {
        if let Some(file_id) = &doc.file_id {
            let mut f = json!({"file_id": file_id});
            if let Some(t) = &doc.title {
                f["filename"] = json!(t);
            }
            return Some(json!({"type": "file", "file": f}));
        }
    }
    if let Some(text) = &doc.text {
        return Some(json!({"type": "text", "text": text}));
    }
    let data = match (&doc.media_type, &doc.data) {
        (Some(mt), Some(d)) => format!("data:{mt};base64,{d}"),
        (None, Some(d)) => d.clone(),
        _ => return doc.url.as_ref().map(|u| json!({"type": "text", "text": u})),
    };
    let mut f = json!({"file_data": data});
    if let Some(t) = &doc.title {
        f["filename"] = json!(t);
    }
    Some(json!({"type": "file", "file": f}))
}

/// Render normalized messages as OpenAI `messages` (system included).
/// Anthropic `is_error` has no OpenAI field, so it is preserved as a
/// visible `[tool error] ` prefix instead of being dropped.
pub fn messages_to_openai(messages: &[NormMessage]) -> Value {
    Value::Array(
        messages
            .iter()
            .map(|m| {
                if m.role == "tool" {
                    let text = if m.is_error && !m.text.starts_with("[tool error]") {
                        format!("[tool error] {}", if m.text.is_empty() { "(empty result)" } else { &m.text })
                    } else {
                        m.text.clone()
                    };
                    let content = if m.images.is_empty() && m.documents.is_empty() {
                        json!(text)
                    } else {
                        let mut parts = Vec::new();
                        if !text.is_empty() {
                            parts.push(json!({"type": "text", "text": text}));
                        }
                        parts.extend(m.images.iter().filter_map(openai_image_part));
                        parts.extend(m.documents.iter().filter_map(openai_document_part));
                        Value::Array(parts)
                    };
                    let mut v = json!({
                        "role": "tool",
                        "tool_call_id": m.tool_call_id.clone().unwrap_or_default(),
                        "content": content,
                    });
                    if let Some(n) = &m.name {
                        v["name"] = json!(n);
                    }
                    return v;
                }
                let has_parts = !m.images.is_empty() || !m.documents.is_empty() || m.refusal.is_some();
                let content = if has_parts {
                    let mut parts = Vec::new();
                    if !m.text.is_empty() {
                        parts.push(json!({"type": "text", "text": m.text}));
                    }
                    parts.extend(m.images.iter().filter_map(openai_image_part));
                    parts.extend(m.documents.iter().filter_map(openai_document_part));
                    if let Some(r) = &m.refusal {
                        parts.push(json!({"type": "refusal", "refusal": r}));
                    }
                    Value::Array(parts)
                } else if m.text.is_empty() && !m.tool_calls.is_empty() {
                    Value::Null
                } else {
                    json!(m.text)
                };
                let mut v = json!({"role": m.role, "content": content});
                if let Some(r) = &m.reasoning {
                    v["reasoning_content"] = json!(r);
                } else if !m.thinking.is_empty() {
                    // Signed thinking cannot replay to OpenAI; surface
                    // its text as reasoning_content (never the reverse).
                    let text: Vec<&str> =
                        m.thinking.iter().filter_map(|b| b["thinking"].as_str()).collect();
                    if !text.is_empty() {
                        v["reasoning_content"] = json!(text.join("\n"));
                    }
                }
                if !m.tool_calls.is_empty() {
                    v["tool_calls"] = tool_calls_to_openai(&m.tool_calls);
                }
                v
            })
            .collect(),
    )
}

fn anthropic_document_block(doc: &DocumentBlock) -> Option<Value> {
    let source = if let Some(text) = &doc.text {
        json!({"type": "text", "media_type": "text/plain", "data": text})
    } else if let (Some(mt), Some(d)) = (&doc.media_type, &doc.data) {
        json!({"type": "base64", "media_type": mt, "data": d})
    } else if let Some(u) = &doc.url {
        json!({"type": "url", "url": u})
    } else {
        return None;
    };
    let mut block = json!({"type": "document", "source": source});
    if let Some(t) = &doc.title {
        block["title"] = json!(t);
    }
    Some(block)
}

/// Placeholder for empty content, which Anthropic hard-rejects
/// ("text: String should have at least 1 character").
pub const EMPTY_TEXT_PLACEHOLDER: &str = "...";

/// Render normalized messages as Anthropic `messages` (system excluded —
/// it travels in the top-level `system` field). Enforces the invariants
/// real Anthropic upstreams hard-reject: strict role alternation
/// (consecutive same-role turns and parallel tool results coalesce
/// into one turn), first turn is `user`, no empty text blocks.
pub fn messages_to_anthropic(messages: &[NormMessage]) -> Value {
    let mut out: Vec<Value> = Vec::new();
    let push_turn = |out: &mut Vec<Value>, role: &str, blocks: Vec<Value>| {
        if blocks.is_empty() {
            return;
        }
        if let Some(last) = out.last_mut() {
            if last["role"] == role {
                last["content"].as_array_mut().unwrap().extend(blocks);
                return;
            }
        }
        out.push(json!({"role": role, "content": blocks}));
    };
    for m in messages.iter().filter(|m| m.role != "system" && m.role != "developer") {
        if m.role == "tool" {
            let content: Value = if m.images.is_empty() && m.documents.is_empty() {
                json!(m.text)
            } else {
                let mut blocks = Vec::new();
                if !m.text.is_empty() {
                    blocks.push(json!({"type": "text", "text": m.text}));
                }
                for img in &m.images {
                    if let Some(src) = img.to_anthropic_source() {
                        blocks.push(json!({"type": "image", "source": src}));
                    }
                }
                for doc in &m.documents {
                    if let Some(block) = anthropic_document_block(doc) {
                        blocks.push(block);
                    }
                }
                Value::Array(blocks)
            };
            let block = json!({
                "type": "tool_result",
                "tool_use_id": m.tool_call_id.clone().unwrap_or_default(),
                "content": content,
                "is_error": m.is_error,
            });
            push_turn(&mut out, "user", vec![block]);
            continue;
        }
        let role = if m.role == "assistant" { "assistant" } else { "user" };
        let mut blocks: Vec<Value> = Vec::new();
        // Signed thinking blocks must precede tool_use in the turn.
        blocks.extend(m.thinking.iter().cloned());
        if !m.text.is_empty() {
            blocks.push(json!({"type": "text", "text": m.text}));
        }
        if let Some(r) = &m.refusal {
            if !r.is_empty() {
                blocks.push(json!({"type": "text", "text": r}));
            }
        }
        for img in &m.images {
            if let Some(src) = img.to_anthropic_source() {
                blocks.push(json!({"type": "image", "source": src}));
            }
        }
        for doc in &m.documents {
            if let Some(block) = anthropic_document_block(doc) {
                blocks.push(block);
            }
        }
        for c in &m.tool_calls {
            blocks.push(json!({
                "type": "tool_use", "id": c.id, "name": c.name, "input": c.arguments,
            }));
        }
        if blocks.is_empty() {
            blocks.push(json!({"type": "text", "text": EMPTY_TEXT_PLACEHOLDER}));
        }
        if let Some(cc) = &m.cache_control {
            if let Some(last) = blocks.last_mut() {
                last["cache_control"] = cc.clone();
            }
        }
        push_turn(&mut out, role, blocks);
    }
    if out.first().map(|m| m["role"] != "user").unwrap_or(false) {
        out.insert(
            0,
            json!({"role": "user", "content": [{"type": "text", "text": EMPTY_TEXT_PLACEHOLDER}]}),
        );
    }
    Value::Array(out)
}

pub fn tool_calls_to_openai(calls: &[ToolCall]) -> Value {
    Value::Array(
        calls
            .iter()
            .enumerate()
            .map(|(i, c)| {
                json!({
                    "index": i,
                    "id": c.id,
                    "type": "function",
                    "function": {"name": c.name, "arguments": c.arguments_string()},
                })
            })
            .collect(),
    )
}

/// Arguments from an upstream response: malformed/non-object JSON is
/// preserved as `{"_raw": ...}` rather than failing the whole turn or
/// silently becoming `{}` — the data reaches the client unchanged and
/// the conversation stays recoverable (ingress history, by contrast,
/// fails closed in [`parse_openai_messages`]).
fn response_arguments(raw: &Value) -> Value {
    match raw {
        Value::String(s) if s.trim().is_empty() => json!({}),
        Value::String(s) => match serde_json::from_str::<Value>(s) {
            Ok(v @ Value::Object(_)) => v,
            _ => json!({"_raw": s}),
        },
        Value::Object(_) => raw.clone(),
        Value::Null => json!({}),
        other => json!({"_raw": other}),
    }
}

/// Strict variant: invalid upstream arguments are an error.
pub fn try_tool_calls_from_openai_message(message: &Value) -> Result<Vec<ToolCall>, GatewayError> {
    let mut out = Vec::new();
    if let Some(calls) = message["tool_calls"].as_array() {
        for (j, c) in calls.iter().enumerate() {
            let f = c.get("function").unwrap_or(c);
            let arguments = match &f["arguments"] {
                Value::String(s) => parse_arguments(s, &format!("tool_calls[{j}].function.arguments"))?,
                Value::Object(_) => f["arguments"].clone(),
                Value::Null => json!({}),
                _ => {
                    return Err(GatewayError::invalid(
                        &format!("tool_calls[{j}].function.arguments"),
                        "arguments must be a JSON string",
                    ))
                }
            };
            out.push(ToolCall {
                id: c["id"].as_str().unwrap_or("").to_string(),
                name: f["name"].as_str().unwrap_or("").to_string(),
                arguments,
            });
        }
    }
    // Legacy single function_call response.
    if out.is_empty() && message["function_call"].is_object() {
        let f = &message["function_call"];
        if let Some(name) = f["name"].as_str().filter(|s| !s.is_empty()) {
            let arguments = match &f["arguments"] {
                Value::String(s) => parse_arguments(s, "function_call.arguments")?,
                Value::Object(_) => f["arguments"].clone(),
                _ => json!({}),
            };
            out.push(ToolCall { id: format!("call_{name}"), name: name.to_string(), arguments });
        }
    }
    Ok(out)
}

/// Extract tool calls from an OpenAI assistant message object
/// (malformed arguments preserved as `{"_raw": ...}`, see above).
pub fn tool_calls_from_openai_message(message: &Value) -> Vec<ToolCall> {
    let mut out = Vec::new();
    if let Some(calls) = message["tool_calls"].as_array() {
        for c in calls {
            let f = c.get("function").unwrap_or(c);
            out.push(ToolCall {
                id: c["id"].as_str().unwrap_or("").to_string(),
                name: f["name"].as_str().unwrap_or("").to_string(),
                arguments: response_arguments(&f["arguments"]),
            });
        }
    }
    if out.is_empty() && message["function_call"].is_object() {
        let f = &message["function_call"];
        if let Some(name) = f["name"].as_str().filter(|s| !s.is_empty()) {
            out.push(ToolCall {
                id: format!("call_{name}"),
                name: name.to_string(),
                arguments: response_arguments(&f["arguments"]),
            });
        }
    }
    out
}

/// Text of an OpenAI assistant message, from string or part-array
/// content; refusal parts are returned separately by
/// [`refusal_from_openai_message`].
pub fn text_from_openai_message(message: &Value) -> String {
    content_text(&message["content"])
}

pub fn refusal_from_openai_message(message: &Value) -> Option<String> {
    if let Some(r) = message["refusal"].as_str().filter(|s| !s.is_empty()) {
        return Some(r.to_string());
    }
    message["content"].as_array().and_then(|parts| {
        parts
            .iter()
            .find(|p| p["type"].as_str() == Some("refusal"))
            .and_then(|p| p["refusal"].as_str())
            .map(|s| s.to_string())
    })
}

/// Extract (text, tool calls) from Anthropic response content blocks.
/// Thinking text is NOT folded into `text`; use
/// [`reasoning_from_anthropic_content`] for `reasoning_content`.
/// Non-object `tool_use.input` is preserved as `{"_raw": ...}`.
pub fn from_anthropic_content(content: &Value) -> (String, Vec<ToolCall>) {
    let mut text = String::new();
    let mut calls = Vec::new();
    if let Some(blocks) = content.as_array() {
        for b in blocks {
            match b["type"].as_str() {
                Some("text") => {
                    if let Some(t) = b["text"].as_str() {
                        text.push_str(t);
                    }
                }
                Some("tool_use") => calls.push(ToolCall {
                    id: b["id"].as_str().unwrap_or("").to_string(),
                    name: b["name"].as_str().unwrap_or("").to_string(),
                    arguments: response_arguments(&b["input"]),
                }),
                _ => {}
            }
        }
    }
    (text, calls)
}

/// Thinking-block text from an Anthropic response, for OpenAI
/// `reasoning_content` (safe: OpenAI clients never replay it with
/// signature requirements).
pub fn reasoning_from_anthropic_content(content: &Value) -> Option<String> {
    let parts: Vec<&str> = content
        .as_array()?
        .iter()
        .filter(|b| b["type"].as_str() == Some("thinking"))
        .filter_map(|b| b["thinking"].as_str().filter(|s| !s.is_empty()))
        .collect();
    Some(parts.join("\n")).filter(|s| !s.is_empty())
}

/// Anthropic response content blocks for a text + tool-call reply.
pub fn to_anthropic_content(text: &str, calls: &[ToolCall]) -> Value {
    let mut blocks = Vec::new();
    if !text.is_empty() || calls.is_empty() {
        blocks.push(json!({"type": "text", "text": text}));
    }
    for c in calls {
        blocks.push(json!({
            "type": "tool_use", "id": c.id, "name": c.name, "input": c.arguments,
        }));
    }
    Value::Array(blocks)
}

/// OpenAI assistant message for a text + tool-call reply. Content is
/// `null` when the reply is only tool calls (OpenAI convention).
pub fn to_openai_message(text: &str, calls: &[ToolCall]) -> Value {
    to_openai_message_full(text, calls, None, None)
}

/// [`to_openai_message`] plus refusal and reasoning_content. A refusal
/// with no text renders as a refusal content part (and the `refusal`
/// field), matching OpenAI's shape.
pub fn to_openai_message_full(
    text: &str,
    calls: &[ToolCall],
    refusal: Option<&str>,
    reasoning: Option<&str>,
) -> Value {
    let content = if let Some(r) = refusal.filter(|r| !r.is_empty()) {
        if text.is_empty() && calls.is_empty() {
            json!([{"type": "refusal", "refusal": r}])
        } else if text.is_empty() {
            Value::Null
        } else {
            json!([{"type": "text", "text": text}, {"type": "refusal", "refusal": r}])
        }
    } else if text.is_empty() && !calls.is_empty() {
        Value::Null
    } else {
        json!(text)
    };
    let mut v = json!({"role": "assistant", "content": content});
    if let Some(r) = refusal.filter(|r| !r.is_empty()) {
        v["refusal"] = json!(r);
    }
    if let Some(r) = reasoning.filter(|r| !r.is_empty()) {
        v["reasoning_content"] = json!(r);
    }
    if !calls.is_empty() {
        v["tool_calls"] = tool_calls_to_openai(calls);
    }
    v
}

// ---------------------------------------------------------------------------
// Whole-request / whole-response translation (the request-path bridge)
//
// `lib.rs` historically parsed messages/tools/tool_choice piecemeal and
// silently dropped stop sequences, parallel_tool_calls, thinking /
// reasoning_effort, cache_control, top_p, seed and response_format, and
// forwarded tool names verbatim (MCP-style dotted names 400 upstream).
// NormalizedRequest captures every translatable field once; render_*
// emits a complete upstream body with NameMap sanitization applied
// consistently to definitions, history calls and tool_choice, and
// returns the map so response call names can be restored.
// ---------------------------------------------------------------------------

use crate::streaming::{StopReason, Usage};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct NormalizedRequest {
    pub model: String,
    /// Non-system messages (system/developer lifted into `system`).
    pub messages: Vec<NormMessage>,
    pub system: Option<String>,
    pub system_cache_control: Option<Value>,
    pub tools: Vec<ToolDef>,
    pub tool_choice: ToolChoiceOptions,
    pub stop: Vec<String>,
    pub max_tokens: Option<u64>,
    pub temperature: Option<f64>,
    pub top_p: Option<f64>,
    pub stream: bool,
    pub include_usage: bool,
    /// Anthropic thinking budget, when enabled.
    pub thinking_budget: Option<u64>,
    /// OpenAI reasoning_effort, when set (derived from budget if absent).
    pub reasoning_effort: Option<String>,
    pub seed: Option<i64>,
    /// Structured-output format in OpenAI `response_format` shape;
    /// Anthropic `output_config.format` (json_schema) parses into
    /// this and renders back out (wave 11).
    pub response_format: Option<Value>,
    /// Anthropic `top_k` (also accepted from OpenAI-compat clients).
    pub top_k: Option<u64>,
    /// OpenAI sampling penalties; no Anthropic twin (non-zero fails
    /// closed on the Anthropic render instead of vanishing).
    pub frequency_penalty: Option<f64>,
    pub presence_penalty: Option<f64>,
    /// OpenAI `logit_bias` verbatim; no Anthropic twin.
    pub logit_bias: Option<Value>,
    /// Caller metadata (OpenAI arbitrary string map; Anthropic only
    /// carries `user_id` — see render mapping).
    pub metadata: Option<Value>,
    /// OpenAI `user` / Anthropic `metadata.user_id`.
    pub user: Option<String>,
    /// `service_tier` in the ingress dialect; mapped on render
    /// (auto<->auto, default<->standard_only, others fail closed
    /// cross-dialect).
    pub service_tier: Option<String>,
}

impl NameMap {
    /// Rename response/history calls to upstream-safe names.
    pub fn rename_calls(&self, calls: &[ToolCall]) -> Vec<ToolCall> {
        calls.iter().map(|c| ToolCall { name: self.forward(&c.name), ..c.clone() }).collect()
    }
    /// Restore client-original names on upstream response calls.
    pub fn restore_calls(&self, calls: &[ToolCall]) -> Vec<ToolCall> {
        calls.iter().map(|c| ToolCall { name: self.reverse(&c.name), ..c.clone() }).collect()
    }
    fn rename_choice(&self, opts: &ToolChoiceOptions) -> ToolChoiceOptions {
        let choice = opts.choice.as_ref().map(|c| match c {
            ToolChoice::Specific(n) => ToolChoice::Specific(self.forward(n)),
            ToolChoice::AllowedTools { required, names } => ToolChoice::AllowedTools {
                required: *required,
                names: names.iter().map(|n| self.forward(n)).collect(),
            },
            other => other.clone(),
        });
        ToolChoiceOptions { choice, parallel_tool_calls: opts.parallel_tool_calls }
    }
    fn rename_messages(&self, messages: &[NormMessage]) -> Vec<NormMessage> {
        if self.is_empty() {
            return messages.to_vec();
        }
        messages.iter().map(|m| {
            let mut m = m.clone();
            m.tool_calls = self.rename_calls(&m.tool_calls);
            if let Some(n) = &m.name {
                m.name = Some(self.forward(n));
            }
            m
        }).collect()
    }
    fn rename_tools(&self, tools: &[ToolDef]) -> Vec<ToolDef> {
        tools.iter().map(|t| ToolDef { name: self.forward(&t.name), ..t.clone() }).collect()
    }
}

fn check_choice_names(req: &NormalizedRequest) -> Result<(), GatewayError> {
    let names: Vec<&str> = match &req.tool_choice.choice {
        Some(ToolChoice::Specific(n)) => vec![n.as_str()],
        Some(ToolChoice::AllowedTools { names, .. }) => names.iter().map(|s| s.as_str()).collect(),
        Some(ToolChoice::Required) if req.tools.is_empty() => {
            return Err(GatewayError::invalid("tool_choice", "tool_choice requires at least one tool"));
        }
        _ => Vec::new(),
    };
    for n in names {
        if !req.tools.iter().any(|t| t.name == n) {
            return Err(GatewayError::invalid(
                "tool_choice", format!("tool_choice names unknown tool {n:?}")));
        }
    }
    Ok(())
}

/// Anthropic structured outputs (`output_config.format`) into the
/// OpenAI `response_format` shape. Unknown format types fail closed.
fn anthropic_output_config_to_response_format(
    body: &Value,
) -> Result<Option<Value>, GatewayError> {
    let Some(format) = body.get("output_config")
        .and_then(|c| c.get("format"))
        .filter(|f| !f.is_null())
    else {
        return Ok(None);
    };
    match format["type"].as_str() {
        Some("json_schema") => {
            let schema = format.get("schema").filter(|v| v.is_object())
                .ok_or_else(|| GatewayError::invalid(
                    "output_config.format.schema",
                    "json_schema format requires a schema object"))?;
            Ok(Some(json!({
                "type": "json_schema",
                "json_schema": {"name": "structured_output", "schema": schema},
            })))
        }
        Some(other) => Err(GatewayError::invalid(
            "output_config.format.type",
            format!("unsupported output_config format type {other:?}"))),
        None => Err(GatewayError::invalid(
            "output_config.format.type", "output_config format requires a type")),
    }
}

impl NormalizedRequest {
    /// Parse either ingress (`"openai"` | `"anthropic"`) in full.
    pub fn parse(protocol: &str, body: &Value) -> Result<Self, GatewayError> {
        if protocol == "anthropic" {
            Self::parse_anthropic(body)
        } else {
            Self::parse_openai(body)
        }
    }

    pub fn parse_openai(body: &Value) -> Result<Self, GatewayError> {
        let messages = parse_openai_messages(body)?;
        let system_cache_control = messages.iter()
            .filter(|m| m.role == "system" || m.role == "developer")
            .filter_map(|m| m.cache_control.clone()).last();
        let (system, messages) = extract_system(messages);
        let reasoning_effort = match body["reasoning_effort"].as_str()
            .or_else(|| body["reasoning"]["effort"].as_str())
            .filter(|s| !s.is_empty())
        {
            None => None,
            Some(e) => {
                let e = e.trim().to_ascii_lowercase();
                match e.as_str() {
                    "none" | "minimal" | "low" | "medium" | "high" | "xhigh" => Some(e),
                    other => return Err(GatewayError::invalid(
                        "reasoning_effort",
                        format!("unknown reasoning_effort {other:?} \
                                 (none|minimal|low|medium|high|xhigh)"))),
                }
            }
        };
        let req = Self {
            model: body["model"].as_str().unwrap_or("").to_string(),
            messages,
            system,
            system_cache_control,
            tools: parse_openai_tools(body)?,
            tool_choice: parse_openai_tool_choice_full(body)?,
            stop: parse_openai_stop(body),
            max_tokens: body["max_completion_tokens"].as_u64().or_else(|| body["max_tokens"].as_u64()),
            temperature: body["temperature"].as_f64(),
            top_p: body["top_p"].as_f64(),
            stream: body["stream"].as_bool().unwrap_or(false),
            include_usage: body["stream_options"]["include_usage"].as_bool().unwrap_or(false),
            thinking_budget: reasoning_effort.as_deref().and_then(reasoning_effort_to_thinking_budget),
            reasoning_effort,
            seed: body["seed"].as_i64(),
            response_format: body.get("response_format").filter(|v| !v.is_null()).cloned(),
            top_k: body["top_k"].as_u64(),
            frequency_penalty: body["frequency_penalty"].as_f64(),
            presence_penalty: body["presence_penalty"].as_f64(),
            logit_bias: body.get("logit_bias")
                .filter(|v| v.is_object() && !v.as_object().unwrap().is_empty()).cloned(),
            metadata: body.get("metadata").filter(|v| v.is_object()).cloned(),
            user: body["user"].as_str().filter(|u| !u.is_empty()).map(|u| u.to_string()),
            service_tier: body["service_tier"].as_str()
                .filter(|t| !t.is_empty()).map(|t| t.to_string()),
        };
        check_choice_names(&req)?;
        Ok(req)
    }

    pub fn parse_anthropic(body: &Value) -> Result<Self, GatewayError> {
        let system_cache_control = body["system"].as_array()
            .and_then(|blocks| blocks.iter().filter_map(|b| {
                b.get("cache_control").filter(|v| !v.is_null()).cloned()
            }).last());
        let (thinking_budget, reasoning_effort) = match body["thinking"]["type"].as_str() {
            Some("enabled") => {
                let budget = body["thinking"]["budget_tokens"].as_u64().unwrap_or(0);
                if budget < 1024 {
                    return Err(GatewayError::invalid(
                        "thinking.budget_tokens", "thinking.budget_tokens must be at least 1024"));
                }
                (Some(budget), Some(thinking_budget_to_reasoning_effort(budget).to_string()))
            }
            Some("adaptive") => (Some(8192), Some("medium".to_string())),
            Some("disabled") | None => (None, None),
            Some(other) => return Err(GatewayError::invalid(
                "thinking.type", format!("unknown thinking.type {other:?}"))),
        };
        let req = Self {
            model: body["model"].as_str().unwrap_or("").to_string(),
            messages: parse_anthropic_messages(body)?,
            system: parse_anthropic_system(body)?,
            system_cache_control,
            tools: parse_anthropic_tools(body)?,
            tool_choice: parse_anthropic_tool_choice_full(body)?,
            stop: parse_anthropic_stop(body),
            max_tokens: body["max_tokens"].as_u64(),
            temperature: body["temperature"].as_f64(),
            top_p: body["top_p"].as_f64(),
            stream: body["stream"].as_bool().unwrap_or(false),
            include_usage: false,
            thinking_budget,
            reasoning_effort,
            seed: None,
            response_format: anthropic_output_config_to_response_format(body)?,
            top_k: body["top_k"].as_u64(),
            frequency_penalty: None,
            presence_penalty: None,
            logit_bias: None,
            metadata: body.get("metadata").filter(|v| v.is_object()).cloned(),
            user: body["metadata"]["user_id"].as_str()
                .filter(|u| !u.is_empty()).map(|u| u.to_string()),
            service_tier: body["service_tier"].as_str()
                .filter(|t| !t.is_empty()).map(|t| t.to_string()),
        };
        check_choice_names(&req)?;
        Ok(req)
    }

    fn name_map(&self, anthropic: bool) -> NameMap {
        let mut names: Vec<String> = self.tools.iter().map(|t| t.name.clone()).collect();
        for m in &self.messages {
            names.extend(m.tool_calls.iter().map(|c| c.name.clone()));
        }
        if anthropic { NameMap::for_anthropic(&names) } else { NameMap::for_openai(&names) }
    }

    /// Complete OpenAI upstream body + the name map to restore with.
    pub fn render_openai(&self) -> (Value, NameMap) {
        let map = self.name_map(false);
        let mut msgs = Vec::new();
        if let Some(s) = &self.system {
            let mut sys = NormMessage::text("system", s.clone());
            sys.cache_control = self.system_cache_control.clone();
            msgs.push(sys);
        }
        msgs.extend(map.rename_messages(&self.messages));
        let mut rendered = messages_to_openai(&msgs);
        // cache_control rides on the system content part (OpenAI-compat).
        if let (Some(cc), Some(first)) = (&self.system_cache_control, rendered.as_array_mut().and_then(|a| a.first_mut())) {
            if first["role"] == "system" {
                let text = first["content"].as_str().unwrap_or("").to_string();
                first["content"] = json!([{"type": "text", "text": text, "cache_control": cc}]);
            }
        }
        let mut body = json!({"model": self.model, "messages": rendered});
        let tools = map.rename_tools(&self.tools);
        if !tools.is_empty() {
            body["tools"] = tools_to_openai(&tools);
        }
        for (k, v) in tool_choice_openai_fields(&map.rename_choice(&self.tool_choice)) {
            if k != "tool_choice" || !tools.is_empty() {
                body[k] = v;
            }
        }
        if let Some(stop) = stop_to_openai(&self.stop) {
            body["stop"] = stop;
        }
        if let Some(n) = self.max_tokens { body["max_tokens"] = json!(n); }
        if let Some(t) = self.temperature { body["temperature"] = json!(t); }
        if let Some(t) = self.top_p { body["top_p"] = json!(t); }
        if let Some(e) = &self.reasoning_effort { body["reasoning_effort"] = json!(e); }
        if let Some(s) = self.seed { body["seed"] = json!(s); }
        if let Some(rf) = &self.response_format { body["response_format"] = rf.clone(); }
        if let Some(k) = self.top_k { body["top_k"] = json!(k); }
        if let Some(v) = self.frequency_penalty { body["frequency_penalty"] = json!(v); }
        if let Some(v) = self.presence_penalty { body["presence_penalty"] = json!(v); }
        if let Some(v) = &self.logit_bias { body["logit_bias"] = v.clone(); }
        if let Some(v) = &self.metadata { body["metadata"] = v.clone(); }
        let user = self.user.clone().or_else(|| {
            self.metadata.as_ref()
                .and_then(|m| m["user_id"].as_str())
                .filter(|u| !u.is_empty()).map(|u| u.to_string())
        });
        if let Some(u) = user { body["user"] = json!(u); }
        if let Some(tier) = &self.service_tier {
            // Anthropic standard_only == OpenAI default tier.
            body["service_tier"] = json!(match tier.as_str() {
                "standard_only" => "default",
                other => other,
            });
        }
        if self.stream {
            body["stream"] = json!(true);
            if self.include_usage {
                body["stream_options"] = json!({"include_usage": true});
            }
        }
        (body, map)
    }

    /// Complete Anthropic upstream body + name map. Structured
    /// outputs cross-translate (`response_format` json_schema <->
    /// `output_config.format`); `json_object` without a schema and
    /// non-zero OpenAI sampling penalties / `logit_bias` fail closed
    /// (no Anthropic twin — silently dropping them would change
    /// sampling without telling the caller). `seed` is dropped (no
    /// twin, documented). Thinking bumps `max_tokens` above the
    /// budget when needed, since Anthropic hard-rejects
    /// `max_tokens <= budget_tokens`.
    pub fn render_anthropic(&self) -> Result<(Value, NameMap), GatewayError> {
        let output_config = match &self.response_format {
            None => None,
            Some(rf) => match rf["type"].as_str() {
                Some("text") | None => None,
                Some("json_schema") => {
                    let schema = rf["json_schema"].get("schema")
                        .filter(|v| v.is_object())
                        .ok_or_else(|| GatewayError::invalid(
                            "response_format.json_schema.schema",
                            "json_schema response format requires a schema object"))?;
                    Some(json!({"format": {"type": "json_schema", "schema": schema}}))
                }
                Some(other) => return Err(GatewayError::invalid(
                    "response_format",
                    format!("response_format type {other:?} has no Anthropic \
                             equivalent (use json_schema with a schema)"))),
            },
        };
        for (field, value) in [
            ("frequency_penalty", self.frequency_penalty),
            ("presence_penalty", self.presence_penalty),
        ] {
            if value.is_some_and(|v| v != 0.0) {
                return Err(GatewayError::invalid(
                    field,
                    format!("{field} has no Anthropic equivalent; \
                             remove it or route to an OpenAI provider")));
            }
        }
        if self.logit_bias.is_some() {
            return Err(GatewayError::invalid(
                "logit_bias",
                "logit_bias has no Anthropic equivalent; \
                 remove it or route to an OpenAI provider"));
        }
        if self.messages.iter()
            .flat_map(|m| m.documents.iter())
            .any(|d| d.file_id.is_some() && d.data.is_none()
                && d.url.is_none() && d.text.is_none())
        {
            return Err(GatewayError::invalid(
                "messages.file_id",
                "file_id references an OpenAI-side upload with no \
                 Anthropic equivalent; send file_data instead"));
        }
        let service_tier = match self.service_tier.as_deref() {
            None => None,
            Some("auto") => Some("auto"),
            Some("default") | Some("standard_only") => Some("standard_only"),
            Some(other) => return Err(GatewayError::invalid(
                "service_tier",
                format!("service_tier {other:?} has no Anthropic equivalent"))),
        };
        let map = self.name_map(true);
        let mut max_tokens = self.max_tokens.unwrap_or(4096);
        if let Some(budget) = self.thinking_budget {
            max_tokens = max_tokens.max(budget + 1024);
        }
        let mut body = json!({
            "model": self.model,
            "max_tokens": max_tokens,
            "messages": messages_to_anthropic(&map.rename_messages(&self.messages)),
        });
        if let Some(s) = &self.system {
            body["system"] = match &self.system_cache_control {
                Some(cc) => system_to_anthropic_blocks(s, Some(cc)),
                None => json!(s),
            };
        }
        let tools = map.rename_tools(&self.tools);
        if !tools.is_empty() {
            body["tools"] = tools_to_anthropic(&tools);
        }
        if let Some(tc) = tool_choice_to_anthropic_full(&map.rename_choice(&self.tool_choice)) {
            if !tools.is_empty() || tc["type"] == "none" {
                body["tool_choice"] = tc;
            }
        }
        if !self.stop.is_empty() {
            body["stop_sequences"] = json!(self.stop);
        }
        if let Some(budget) = self.thinking_budget {
            body["thinking"] = json!({"type": "enabled", "budget_tokens": budget});
        }
        if let Some(t) = self.temperature { body["temperature"] = json!(t.clamp(0.0, 1.0)); }
        if let Some(t) = self.top_p { body["top_p"] = json!(t); }
        if let Some(k) = self.top_k { body["top_k"] = json!(k); }
        if let Some(oc) = output_config { body["output_config"] = oc; }
        // Anthropic metadata carries only user_id; other caller
        // metadata keys are observability data with no twin there.
        let user_id = self.user.clone().or_else(|| {
            self.metadata.as_ref()
                .and_then(|m| m["user_id"].as_str())
                .filter(|u| !u.is_empty()).map(|u| u.to_string())
        });
        if let Some(u) = user_id {
            body["metadata"] = json!({"user_id": u});
        }
        if let Some(tier) = service_tier { body["service_tier"] = json!(tier); }
        if self.stream { body["stream"] = json!(true); }
        Ok((body, map))
    }

    pub fn to_openai_body(&self) -> Value { self.render_openai().0 }
    pub fn to_anthropic_body(&self) -> Result<Value, GatewayError> {
        Ok(self.render_anthropic()?.0)
    }
}

/// One-shot request translation between ingress shapes.
pub fn translate_request_openai_to_anthropic(body: &Value) -> Result<Value, GatewayError> {
    NormalizedRequest::parse_openai(body)?.to_anthropic_body()
}
pub fn translate_request_anthropic_to_openai(body: &Value) -> Result<Value, GatewayError> {
    Ok(NormalizedRequest::parse_anthropic(body)?.to_openai_body())
}

/// Whole-response bridge: one normalized reply renders to either shape
/// preserving text, refusal, reasoning/signed thinking, tool calls,
/// stop reason (+ matched sequence) and cache-aware usage.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NormalizedResponse {
    pub id: String,
    pub model: String,
    pub text: String,
    pub refusal: Option<String>,
    pub reasoning: Option<String>,
    /// Signed Anthropic thinking blocks, verbatim (never fabricated).
    pub thinking: Vec<Value>,
    pub tool_calls: Vec<ToolCall>,
    pub stop: StopReason,
    pub usage: Option<Usage>,
}

impl NormalizedResponse {
    pub fn parse_openai(v: &Value) -> Self {
        let message = &v["choices"][0]["message"];
        Self {
            id: v["id"].as_str().unwrap_or("").to_string(),
            model: v["model"].as_str().unwrap_or("").to_string(),
            text: text_from_openai_message(message),
            refusal: refusal_from_openai_message(message),
            reasoning: message["reasoning_content"].as_str()
                .or_else(|| message["reasoning"].as_str())
                .filter(|s| !s.is_empty()).map(|s| s.to_string()),
            thinking: Vec::new(),
            tool_calls: tool_calls_from_openai_message(message),
            stop: StopReason::from_openai(
                v["choices"][0]["finish_reason"].as_str().unwrap_or("stop")),
            usage: v.get("usage").filter(|u| !u.is_null()).and_then(Usage::from_openai_json),
        }
    }

    pub fn parse_anthropic(v: &Value) -> Self {
        let (text, tool_calls) = from_anthropic_content(&v["content"]);
        let thinking: Vec<Value> = v["content"].as_array().map(|blocks| blocks.iter()
            .filter(|b| matches!(b["type"].as_str(), Some("thinking") | Some("redacted_thinking")))
            .cloned().collect()).unwrap_or_default();
        // Anthropic has no refusal block; a refusal stop surfaces the
        // text as refusal for OpenAI clients when there are no calls.
        let stop = StopReason::from_anthropic(
            v["stop_reason"].as_str().unwrap_or("end_turn"), v["stop_sequence"].as_str());
        let refusal = if stop == StopReason::Refusal && tool_calls.is_empty() && !text.is_empty() {
            Some(text.clone())
        } else { None };
        Self {
            id: v["id"].as_str().unwrap_or("").to_string(),
            model: v["model"].as_str().unwrap_or("").to_string(),
            text: if refusal.is_some() { String::new() } else { text },
            refusal,
            reasoning: reasoning_from_anthropic_content(&v["content"]),
            thinking,
            tool_calls,
            stop,
            usage: v.get("usage").filter(|u| !u.is_null()).and_then(Usage::from_anthropic_json),
        }
    }

    pub fn to_openai_json(&self, created: u64) -> Value {
        let mut v = json!({
            "id": if self.id.is_empty() { "chatcmpl-gateway".to_string() } else { self.id.clone() },
            "object": "chat.completion", "created": created, "model": self.model,
            "choices": [{
                "index": 0,
                "message": to_openai_message_full(
                    &self.text, &self.tool_calls,
                    self.refusal.as_deref(), self.reasoning.as_deref()),
                "logprobs": null,
                "finish_reason": self.stop.to_openai(),
            }],
        });
        if let Some(u) = &self.usage { v["usage"] = u.to_openai_json(); }
        v
    }

    pub fn to_anthropic_json(&self) -> Value {
        let mut blocks: Vec<Value> = self.thinking.clone();
        // Refusal has no Anthropic block: render as text (stop_reason
        // still says "refusal"), never drop it.
        let text = if self.text.is_empty() {
            self.refusal.clone().unwrap_or_default()
        } else { self.text.clone() };
        if !text.is_empty() || self.tool_calls.is_empty() {
            blocks.push(json!({"type": "text", "text": text}));
        }
        for c in &self.tool_calls {
            blocks.push(json!({"type": "tool_use", "id": c.id, "name": c.name, "input": c.arguments}));
        }
        let mut v = json!({
            "id": if self.id.is_empty() { "msg_gateway".to_string() } else { self.id.clone() },
            "type": "message", "role": "assistant", "model": self.model,
            "content": blocks,
            "stop_reason": self.stop.to_anthropic(),
            "stop_sequence": self.stop.stop_sequence(),
        });
        if let Some(u) = &self.usage { v["usage"] = u.to_anthropic_json(); }
        v
    }
}

pub fn translate_response_openai_to_anthropic(v: &Value) -> Value {
    NormalizedResponse::parse_openai(v).to_anthropic_json()
}
pub fn translate_response_anthropic_to_openai(v: &Value, created: u64) -> Value {
    NormalizedResponse::parse_anthropic(v).to_openai_json(created)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn weather() -> ToolDef {
        ToolDef {
            name: "get_weather".into(),
            description: Some("weather".into()),
            parameters: json!({"type":"object","properties":{"city":{"type":"string"}},"required":["city"]}),
            ..Default::default()
        }
    }

    #[test]
    fn tool_defs_roundtrip_openai_anthropic() {
        let openai = json!({"tools": tools_to_openai(&[weather()])});
        let parsed = parse_openai_tools(&openai).unwrap();
        assert_eq!(parsed, vec![weather()]);
        let anthropic = json!({"tools": tools_to_anthropic(&parsed)});
        assert_eq!(anthropic["tools"][0]["input_schema"]["required"][0], "city");
        assert_eq!(parse_anthropic_tools(&anthropic).unwrap(), vec![weather()]);
    }

    #[test]
    fn tool_def_missing_name_is_invalid() {
        let e = parse_openai_tools(&json!({"tools":[{"type":"function","function":{}}]})).unwrap_err();
        assert_eq!(e.param.as_deref(), Some("tools[0].function.name"));
        assert!(parse_anthropic_tools(&json!({"tools":"nope"})).is_err());
        assert!(parse_openai_tools(&json!({})).unwrap().is_empty());
    }

    #[test]
    fn arguments_string_object_translation() {
        assert_eq!(parse_arguments("", "p").unwrap(), json!({}));
        assert_eq!(parse_arguments("{\"city\":\"Kabul\"}", "p").unwrap()["city"], "Kabul");
        assert!(parse_arguments("[1,2]", "p").is_err());
        assert!(parse_arguments("{broken", "p").is_err());
        let call = ToolCall { id: "c1".into(), name: "f".into(), arguments: json!({"a":1}) };
        assert_eq!(call.arguments_string(), "{\"a\":1}");
    }

    #[test]
    fn tool_choice_both_ways() {
        for (o, a, want) in [
            (json!("auto"), json!({"type":"auto"}), ToolChoice::Auto),
            (json!("none"), json!({"type":"none"}), ToolChoice::None),
            (json!("required"), json!({"type":"any"}), ToolChoice::Required),
            (
                json!({"type":"function","function":{"name":"get_weather"}}),
                json!({"type":"tool","name":"get_weather"}),
                ToolChoice::Specific("get_weather".into()),
            ),
        ] {
            assert_eq!(parse_openai_tool_choice(&json!({"tool_choice": o})).unwrap(), Some(want.clone()));
            assert_eq!(parse_anthropic_tool_choice(&json!({"tool_choice": a})).unwrap(), Some(want.clone()));
            assert_eq!(parse_openai_tool_choice(&json!({"tool_choice": tool_choice_to_openai(&want)})).unwrap(), Some(want.clone()));
            assert_eq!(parse_anthropic_tool_choice(&json!({"tool_choice": tool_choice_to_anthropic(&want)})).unwrap(), Some(want));
        }
        assert!(parse_openai_tool_choice(&json!({"tool_choice":"sometimes"})).is_err());
        assert!(parse_anthropic_tool_choice(&json!({"tool_choice":{"type":"tool"}})).is_err());
        assert_eq!(parse_openai_tool_choice(&json!({})).unwrap(), None);
    }

    #[test]
    fn openai_conversation_to_anthropic_and_back() {
        let body = json!({"messages":[
            {"role":"system","content":"be brief"},
            {"role":"user","content":"weather in Kabul?"},
            {"role":"assistant","content":null,"tool_calls":[
                {"id":"call_1","type":"function","function":{"name":"get_weather","arguments":"{\"city\":\"Kabul\"}"}}]},
            {"role":"tool","tool_call_id":"call_1","content":"sunny 20C"},
            {"role":"assistant","content":"It is sunny."}
        ]});
        let msgs = parse_openai_messages(&body).unwrap();
        assert_eq!(msgs[2].tool_calls[0].arguments["city"], "Kabul");
        assert_eq!(msgs[3].tool_call_id.as_deref(), Some("call_1"));

        let anthropic = messages_to_anthropic(&msgs);
        // system dropped, tool result merged into a user turn
        assert_eq!(anthropic.as_array().unwrap().len(), 4);
        assert_eq!(anthropic[1]["content"][0]["type"], "tool_use");
        assert_eq!(anthropic[1]["content"][0]["input"]["city"], "Kabul");
        assert_eq!(anthropic[2]["role"], "user");
        assert_eq!(anthropic[2]["content"][0]["type"], "tool_result");
        assert_eq!(anthropic[2]["content"][0]["tool_use_id"], "call_1");

        // Back to OpenAI: arguments are a string again.
        let back = messages_to_openai(&msgs);
        assert_eq!(back[2]["content"], Value::Null);
        assert_eq!(back[2]["tool_calls"][0]["function"]["arguments"], "{\"city\":\"Kabul\"}");
        assert_eq!(back[3]["role"], "tool");
    }

    #[test]
    fn anthropic_conversation_to_openai() {
        let body = json!({"messages":[
            {"role":"user","content":[{"type":"text","text":"hi"}]},
            {"role":"assistant","content":[
                {"type":"text","text":"checking"},
                {"type":"tool_use","id":"toolu_1","name":"get_weather","input":{"city":"Herat"}}]},
            {"role":"user","content":[
                {"type":"tool_result","tool_use_id":"toolu_1","content":"rain","is_error":true},
                {"type":"tool_result","tool_use_id":"toolu_2","content":"ok"}]}
        ]});
        let msgs = parse_anthropic_messages(&body).unwrap();
        assert_eq!(msgs.len(), 4); // user, assistant, tool, tool
        assert_eq!(msgs[1].text, "checking");
        assert_eq!(msgs[1].tool_calls[0].id, "toolu_1");
        assert!(msgs[2].is_error);
        let openai = messages_to_openai(&msgs);
        assert_eq!(openai[1]["tool_calls"][0]["function"]["arguments"], "{\"city\":\"Herat\"}");
        assert_eq!(openai[2]["tool_call_id"], "toolu_1");
        // Rendering back merges both results into one user turn.
        let anthropic = messages_to_anthropic(&msgs);
        let last = anthropic.as_array().unwrap().last().unwrap();
        assert_eq!(last["content"].as_array().unwrap().len(), 2);
        assert_eq!(last["content"][0]["is_error"], true);
    }

    #[test]
    fn response_shapes() {
        let call = ToolCall { id: "c1".into(), name: "get_weather".into(), arguments: json!({"city":"Kabul"}) };
        let msg = to_openai_message("", std::slice::from_ref(&call));
        assert_eq!(msg["content"], Value::Null);
        assert_eq!(msg["tool_calls"][0]["index"], 0);
        assert_eq!(tool_calls_from_openai_message(&msg), vec![call.clone()]);

        let blocks = to_anthropic_content("", std::slice::from_ref(&call));
        assert_eq!(blocks.as_array().unwrap().len(), 1); // no empty text block
        let (text, calls) = from_anthropic_content(&blocks);
        assert_eq!(text, "");
        assert_eq!(calls, vec![call]);

        let blocks = to_anthropic_content("hello", &[]);
        assert_eq!(blocks[0], json!({"type":"text","text":"hello"}));
    }

    #[test]
    fn tool_message_without_id_is_invalid() {
        let e = parse_openai_messages(&json!({"messages":[{"role":"tool","content":"x"}]})).unwrap_err();
        assert_eq!(e.param.as_deref(), Some("messages[0].tool_call_id"));
    }

    #[test]
    fn bad_arguments_in_history_is_invalid() {
        let body = json!({"messages":[{"role":"assistant","tool_calls":[
            {"id":"c","type":"function","function":{"name":"f","arguments":"{oops"}}]}]});
        assert!(parse_openai_messages(&body).is_err());
    }

    #[test]
    fn parallel_tool_calls_both_dialects() {
        // Anthropic disable_parallel_tool_use -> OpenAI parallel_tool_calls.
        let opts = parse_anthropic_tool_choice_full(
            &json!({"tool_choice":{"type":"any","disable_parallel_tool_use":true}}),
        ).unwrap();
        assert_eq!(opts.choice, Some(ToolChoice::Required));
        assert_eq!(opts.parallel_tool_calls, Some(false));
        let fields = tool_choice_openai_fields(&opts);
        assert!(fields.contains(&("tool_choice", json!("required"))));
        assert!(fields.contains(&("parallel_tool_calls", json!(false))));
        // And back.
        let back = parse_openai_tool_choice_full(
            &json!({"tool_choice":"required","parallel_tool_calls":false}),
        ).unwrap();
        assert_eq!(
            tool_choice_to_anthropic_full(&back),
            Some(json!({"type":"any","disable_parallel_tool_use":true}))
        );
        // Parallel=false with no choice still expressible Anthropic-side.
        let only = parse_openai_tool_choice_full(&json!({"parallel_tool_calls":false})).unwrap();
        assert_eq!(
            tool_choice_to_anthropic_full(&only),
            Some(json!({"type":"auto","disable_parallel_tool_use":true}))
        );
        assert!(parse_openai_tool_choice_full(&json!({"parallel_tool_calls":"no"})).is_err());
        assert!(parse_anthropic_tool_choice_full(
            &json!({"tool_choice":{"type":"auto","disable_parallel_tool_use":"yes"}})
        ).is_err());
    }

    #[test]
    fn allowed_tools_and_legacy_function_call_choice() {
        let c = parse_openai_tool_choice(&json!({"tool_choice":{
            "type":"allowed_tools","mode":"required",
            "tools":[{"type":"function","function":{"name":"a"}},
                     {"type":"function","function":{"name":"b"}}]}})).unwrap();
        assert_eq!(c, Some(ToolChoice::AllowedTools {
            required: true, names: vec!["a".into(), "b".into()] }));
        // OpenAI render is exact; Anthropic multi-name is lossy any.
        assert_eq!(tool_choice_to_openai(c.as_ref().unwrap())["mode"], "required");
        assert_eq!(tool_choice_to_anthropic(c.as_ref().unwrap()), json!({"type":"any"}));
        let one = ToolChoice::AllowedTools { required: false, names: vec!["a".into()] };
        assert_eq!(tool_choice_to_anthropic(&one), json!({"type":"tool","name":"a"}));
        assert!(parse_openai_tool_choice(&json!({"tool_choice":{
            "type":"allowed_tools","mode":"sometimes","tools":[]}})).is_err());
        // Legacy function_call fallback.
        assert_eq!(parse_openai_tool_choice(&json!({"function_call":{"name":"f"}})).unwrap(),
                   Some(ToolChoice::Specific("f".into())));
        assert_eq!(parse_openai_tool_choice(&json!({"function_call":"none"})).unwrap(),
                   Some(ToolChoice::None));
        // tool_choice wins over legacy when both present.
        assert_eq!(parse_openai_tool_choice(
            &json!({"tool_choice":"auto","function_call":{"name":"f"}})).unwrap(),
            Some(ToolChoice::Auto));
    }

    #[test]
    fn legacy_functions_and_strict_and_server_tools() {
        let defs = parse_openai_tools(&json!({"functions":[
            {"name":"f","parameters":{"properties":{}}} ]})).unwrap();
        assert_eq!(defs[0].parameters["type"], "object"); // injected
        let defs = parse_openai_tools(&json!({"tools":[
            {"type":"function","function":{"name":"f","strict":true,
             "parameters":{"type":"object","additionalProperties":false}}} ]})).unwrap();
        assert_eq!(defs[0].strict, Some(true));
        assert_eq!(tools_to_anthropic(&defs)[0]["strict"], true);
        assert_eq!(tools_to_openai(&defs)[0]["function"]["strict"], true);
        // Custom tool + Anthropic server tool fail closed, duplicates too.
        assert!(parse_openai_tools(&json!({"tools":[{"type":"custom","custom":{"name":"g"}}]})).is_err());
        assert!(parse_anthropic_tools(&json!({"tools":[
            {"type":"web_search_20250305","name":"web_search"}]})).is_err());
        assert!(parse_openai_tools(&json!({"tools":[
            {"type":"function","function":{"name":"f"}},
            {"type":"function","function":{"name":"f"}}]})).is_err());
        assert!(parse_openai_tools(&json!({"tools":[
            {"type":"function","function":{"name":"f","parameters":"nope"}}]})).is_err());
    }

    #[test]
    fn name_map_sanitizes_only_when_needed() {
        let names = vec!["get_weather".to_string(), "mcp:server.tool/name".to_string(),
                         "a".repeat(80), "a".repeat(81)];
        let map = NameMap::for_openai(&names);
        assert_eq!(map.forward("get_weather"), "get_weather"); // untouched
        let sanitized = map.forward("mcp:server.tool/name");
        assert!(is_safe_tool_name(&sanitized) && sanitized.len() <= 64);
        assert_eq!(map.reverse(&sanitized), "mcp:server.tool/name");
        let (l1, l2) = (map.forward(&"a".repeat(80)), map.forward(&"a".repeat(81)));
        assert!(l1.len() <= 64 && l2.len() <= 64 && l1 != l2); // hash tail
        assert_eq!(map.reverse(&l1), "a".repeat(80));
        assert!(NameMap::for_anthropic(&["ok-name_1".to_string()]).is_empty());
        // Anthropic limit is looser: 80 chars pass through there.
        assert_eq!(NameMap::for_anthropic(&names).forward(&"a".repeat(80)), "a".repeat(80));
    }

    #[test]
    fn images_roundtrip_both_dialects() {
        let body = json!({"messages":[{"role":"user","content":[
            {"type":"text","text":"what is this?"},
            {"type":"image_url","image_url":{"url":"data:image/jpg;base64,QUJD","detail":"high"}},
            {"type":"image_url","image_url":{"url":"https://example.com/x.png"}}]}]});
        let msgs = parse_openai_messages(&body).unwrap();
        assert_eq!(msgs[0].images.len(), 2);
        assert_eq!(msgs[0].images[0].media_type.as_deref(), Some("image/jpeg")); // jpg normalized
        let anthropic = messages_to_anthropic(&msgs);
        assert_eq!(anthropic[0]["content"][1]["type"], "image");
        assert_eq!(anthropic[0]["content"][1]["source"]["type"], "base64");
        assert_eq!(anthropic[0]["content"][1]["source"]["data"], "QUJD");
        assert_eq!(anthropic[0]["content"][2]["source"]["type"], "url");
        // Back through Anthropic parse -> OpenAI render (data URI rebuilt).
        let back = parse_anthropic_messages(&json!({"messages": anthropic})).unwrap();
        let openai = messages_to_openai(&back);
        assert_eq!(openai[0]["content"][1]["image_url"]["url"], "data:image/jpeg;base64,QUJD");
        // Unknown part / unusable image fail closed instead of dropping.
        assert!(parse_openai_messages(&json!({"messages":[{"role":"user","content":[
            {"type":"input_audio","input_audio":{"data":"x"}}]}]})).is_err());
        assert!(parse_openai_messages(&json!({"messages":[{"role":"user","content":[
            {"type":"image_url","image_url":{"url":""}}]}]})).is_err());
        assert!(parse_anthropic_messages(&json!({"messages":[{"role":"user","content":[
            {"type":"image","source":{"type":"file","file_id":"f1"}}]}]})).is_err());
    }

    #[test]
    fn documents_and_tool_result_images() {
        let msgs = parse_anthropic_messages(&json!({"messages":[
            {"role":"user","content":[
                {"type":"document","title":"report.pdf",
                 "source":{"type":"base64","media_type":"application/pdf","data":"UERG"}},
                {"type":"text","text":"summarize"}]},
            {"role":"assistant","content":[
                {"type":"tool_use","id":"t1","name":"shot","input":{}}]},
            {"role":"user","content":[
                {"type":"tool_result","tool_use_id":"t1","content":[
                    {"type":"text","text":"screenshot:"},
                    {"type":"image","source":{"type":"base64","media_type":"image/png","data":"aW1n"}}]}]}
        ]})).unwrap();
        let openai = messages_to_openai(&msgs);
        assert_eq!(openai[0]["content"][1]["type"], "file");
        assert_eq!(openai[0]["content"][1]["file"]["file_data"], "data:application/pdf;base64,UERG");
        assert_eq!(openai[0]["content"][1]["file"]["filename"], "report.pdf");
        // Tool result image survives as an OpenAI part array.
        let tool = openai.as_array().unwrap().last().unwrap();
        assert_eq!(tool["content"][1]["image_url"]["url"], "data:image/png;base64,aW1n");
        // And back to Anthropic tool_result block array.
        let anthropic = messages_to_anthropic(&msgs);
        let last = anthropic.as_array().unwrap().last().unwrap();
        assert_eq!(last["content"][0]["content"][1]["type"], "image");
    }

    #[test]
    fn anthropic_alternation_first_user_and_empty_placeholder() {
        // Consecutive user turns + leading assistant + empty text.
        let msgs = vec![
            NormMessage::text("assistant", "earlier"),
            NormMessage::text("user", "one"),
            NormMessage::text("user", "two"),
            NormMessage::text("assistant", ""),
        ];
        let anthropic = messages_to_anthropic(&msgs);
        let arr = anthropic.as_array().unwrap();
        assert_eq!(arr.len(), 4); // placeholder user, assistant, merged user, assistant
        assert_eq!(arr[0]["role"], "user");
        assert_eq!(arr[0]["content"][0]["text"], "...");
        assert_eq!(arr[2]["content"].as_array().unwrap().len(), 2); // one+two merged
        assert_eq!(arr[3]["content"][0]["text"], "..."); // empty -> placeholder
    }

    #[test]
    fn parallel_tool_results_coalesce_and_precede_text() {
        let body = json!({"messages":[
            {"role":"user","content":"go"},
            {"role":"assistant","content":[
                {"type":"tool_use","id":"t1","name":"a","input":{}},
                {"type":"tool_use","id":"t2","name":"b","input":{}}]},
            {"role":"user","content":[
                {"type":"text","text":"also this"},
                {"type":"tool_result","tool_use_id":"t1","content":"r1"},
                {"type":"tool_result","tool_use_id":"t2","content":"r2","is_error":true}]}
        ]});
        let msgs = parse_anthropic_messages(&body).unwrap();
        let openai = messages_to_openai(&msgs);
        let roles: Vec<&str> = openai.as_array().unwrap().iter()
            .map(|m| m["role"].as_str().unwrap()).collect();
        // Tool messages immediately follow assistant; text after them.
        assert_eq!(roles, ["user", "assistant", "tool", "tool", "user"]);
        assert_eq!(openai[3]["content"], "[tool error] r2"); // is_error preserved
        let anthropic = messages_to_anthropic(&msgs);
        let last = anthropic.as_array().unwrap().last().unwrap();
        assert_eq!(last["role"], "user");
        let types: Vec<&str> = last["content"].as_array().unwrap().iter()
            .map(|b| b["type"].as_str().unwrap()).collect();
        assert_eq!(types, ["tool_result", "tool_result", "text"]); // one turn
    }

    #[test]
    fn thinking_preserved_signed_reasoning_not_fabricated() {
        let thinking = json!({"type":"thinking","thinking":"hmm","signature":"sig123"});
        let msgs = parse_anthropic_messages(&json!({"messages":[
            {"role":"user","content":"q"},
            {"role":"assistant","content":[thinking.clone(),
                {"type":"tool_use","id":"t1","name":"f","input":{}}]}]})).unwrap();
        let anthropic = messages_to_anthropic(&msgs);
        assert_eq!(anthropic[1]["content"][0], thinking); // verbatim, first
        let openai = messages_to_openai(&msgs);
        assert_eq!(openai[1]["reasoning_content"], "hmm");
        // OpenAI reasoning_content never becomes unsigned Anthropic thinking.
        let msgs = parse_openai_messages(&json!({"messages":[
            {"role":"user","content":"q"},
            {"role":"assistant","content":"a","reasoning_content":"secret"}]})).unwrap();
        let anthropic = messages_to_anthropic(&msgs);
        assert!(!anthropic.to_string().contains("thinking"));
        assert!(!anthropic.to_string().contains("secret"));
        assert_eq!(reasoning_from_anthropic_content(&json!([thinking])), Some("hmm".into()));
    }

    #[test]
    fn refusal_roundtrip() {
        let msg = to_openai_message_full("", &[], Some("I cannot."), None);
        assert_eq!(msg["content"][0]["type"], "refusal");
        assert_eq!(refusal_from_openai_message(&msg).as_deref(), Some("I cannot."));
        let msgs = parse_openai_messages(&json!({"messages":[
            {"role":"user","content":"q"},
            {"role":"assistant","content":[{"type":"refusal","refusal":"no"}]}]})).unwrap();
        assert_eq!(msgs[1].refusal.as_deref(), Some("no"));
        let anthropic = messages_to_anthropic(&msgs);
        assert_eq!(anthropic[1]["content"][0]["text"], "no");
    }

    #[test]
    fn malformed_upstream_arguments_preserved_as_raw() {
        let calls = tool_calls_from_openai_message(&json!({"tool_calls":[
            {"id":"c1","type":"function","function":{"name":"f","arguments":"{broken"}},
            {"id":"c2","type":"function","function":{"name":"g","arguments":"[1,2]"}},
            {"id":"c3","type":"function","function":{"name":"h","arguments":""}}]}));
        assert_eq!(calls[0].arguments, json!({"_raw": "{broken"}));
        assert_eq!(calls[1].arguments, json!({"_raw": "[1,2]"}));
        assert_eq!(calls[2].arguments, json!({}));
        assert!(try_tool_calls_from_openai_message(&json!({"tool_calls":[
            {"id":"c1","function":{"name":"f","arguments":"{broken"}}]})).is_err());
        let (_, calls) = from_anthropic_content(&json!([
            {"type":"tool_use","id":"t","name":"f","input":"oops"}]));
        assert_eq!(calls[0].arguments, json!({"_raw": "oops"}));
    }

    #[test]
    fn history_validation_fails_closed() {
        // Missing/duplicate ids, missing names, wrong-role blocks,
        // tool_result without id, unknown blocks: all errors, no
        // silent empty-string rendering.
        assert!(parse_openai_messages(&json!({"messages":[{"role":"assistant","tool_calls":[
            {"type":"function","function":{"name":"f","arguments":"{}"}}]}]})).is_err());
        assert!(parse_openai_messages(&json!({"messages":[{"role":"assistant","tool_calls":[
            {"id":"c","function":{"name":"f","arguments":"{}"}},
            {"id":"c","function":{"name":"g","arguments":"{}"}}]}]})).is_err());
        assert!(parse_anthropic_messages(&json!({"messages":[{"role":"user","content":[
            {"type":"tool_result","content":"x"}]}]})).is_err());
        assert!(parse_anthropic_messages(&json!({"messages":[{"role":"user","content":[
            {"type":"tool_use","id":"t","name":"f","input":{}}]}]})).is_err());
        assert!(parse_anthropic_messages(&json!({"messages":[{"role":"assistant","content":[
            {"type":"server_tool_use","id":"t","name":"web_search","input":{}}]}]})).is_err());
        assert!(parse_anthropic_messages(&json!({"messages":[
            {"role":"system","content":"s"}]})).is_err());
    }

    #[test]
    fn legacy_function_call_history_roundtrip() {
        let msgs = parse_openai_messages(&json!({"messages":[
            {"role":"user","content":"weather?"},
            {"role":"assistant","content":null,
             "function_call":{"name":"get_weather","arguments":"{\"city\":\"Kabul\"}"}},
            {"role":"function","name":"get_weather","content":"sunny"}]})).unwrap();
        assert_eq!(msgs[1].tool_calls[0].name, "get_weather");
        assert_eq!(msgs[2].role, "tool");
        assert_eq!(msgs[2].tool_call_id.as_deref(), Some(msgs[1].tool_calls[0].id.as_str()));
        let anthropic = messages_to_anthropic(&msgs);
        assert_eq!(anthropic[1]["content"][0]["type"], "tool_use");
        assert_eq!(anthropic[2]["content"][0]["type"], "tool_result");
    }

    #[test]
    fn system_stop_and_reasoning_helpers() {
        assert_eq!(parse_anthropic_system(&json!({"system":"be brief"})).unwrap().as_deref(),
                   Some("be brief"));
        assert_eq!(parse_anthropic_system(&json!({"system":[
            {"type":"text","text":"a"},{"type":"text","text":"b"}]})).unwrap().as_deref(),
            Some("a\nb"));
        assert!(parse_anthropic_system(&json!({"system":[
            {"type":"image","source":{}}]})).is_err());
        let (system, rest) = extract_system(parse_openai_messages(&json!({"messages":[
            {"role":"system","content":"s1"},
            {"role":"developer","content":"d1"},
            {"role":"user","content":"hi"}]})).unwrap());
        assert_eq!(system.as_deref(), Some("s1\nd1"));
        assert_eq!(rest.len(), 1);
        assert_eq!(parse_openai_stop(&json!({"stop":"END"})), ["END"]);
        assert_eq!(parse_openai_stop(&json!({"stop":["a","","b"]})), ["a", "b"]);
        assert_eq!(parse_anthropic_stop(&json!({"stop_sequences":["x"]})), ["x"]);
        assert_eq!(stop_to_openai(&["x".to_string()]), Some(json!("x")));
        assert_eq!(reasoning_effort_to_thinking_budget("high"), Some(16384));
        assert_eq!(reasoning_effort_to_thinking_budget("none"), None);
        assert_eq!(thinking_budget_to_reasoning_effort(8192), "medium");
        let blocks = system_to_anthropic_blocks("s", Some(&json!({"type":"ephemeral"})));
        assert_eq!(blocks[0]["cache_control"]["type"], "ephemeral");
    }
}

#[cfg(test)]
mod lane_b_tests {
    use super::*;

    #[test]
    fn normalized_openai_request_renders_complete_anthropic_body() {
        let body = json!({
            "model": "m1", "stream": true, "temperature": 1.7, "top_p": 0.9,
            "max_completion_tokens": 500, "stop": ["END", "STOP"],
            "reasoning_effort": "high", "parallel_tool_calls": false,
            "tool_choice": {"type": "function", "function": {"name": "mcp.weather/get"}},
            "tools": [{"type": "function", "function": {
                "name": "mcp.weather/get", "description": "w",
                "parameters": {"type": "object", "properties": {"city": {"type": "string"}}}}}],
            "messages": [
                {"role": "system", "content": [{"type": "text", "text": "be brief",
                    "cache_control": {"type": "ephemeral"}}]},
                {"role": "user", "content": [
                    {"type": "text", "text": "weather in Kabul?"},
                    {"type": "image_url", "image_url": {
                        "url": "data:image/jpg;base64,/9j/abc", "detail": "high"}},
                    {"type": "file", "file": {
                        "filename": "report.pdf",
                        "file_data": "data:application/pdf;base64,JVBERi0="}}]},
            ]
        });
        let req = NormalizedRequest::parse_openai(&body).unwrap();
        let (out, map) = req.render_anthropic().unwrap();
        assert_eq!(out["system"][0]["cache_control"]["type"], "ephemeral");
        assert_eq!(out["stop_sequences"], json!(["END", "STOP"]));
        assert_eq!(out["thinking"], json!({"type": "enabled", "budget_tokens": 16384}));
        // max_tokens bumped above the thinking budget.
        assert!(out["max_tokens"].as_u64().unwrap() > 16384);
        assert_eq!(out["temperature"], 1.0); // clamped to Anthropic range
        assert_eq!(out["tool_choice"]["disable_parallel_tool_use"], true);
        // Dotted/slashed MCP name sanitized consistently everywhere.
        let safe = out["tools"][0]["name"].as_str().unwrap().to_string();
        assert!(is_safe_tool_name(&safe), "{safe}");
        assert_eq!(out["tool_choice"]["name"], safe);
        assert_eq!(map.reverse(&safe), "mcp.weather/get");
        let blocks = &out["messages"][0]["content"];
        assert_eq!(blocks[1]["type"], "image");
        assert_eq!(blocks[1]["source"]["media_type"], "image/jpeg"); // jpg normalized
        assert_eq!(blocks[2]["type"], "document");
        assert_eq!(blocks[2]["source"]["media_type"], "application/pdf");
        assert_eq!(blocks[2]["title"], "report.pdf");
        // Response names restore to the client's originals.
        let restored = map.restore_calls(&[ToolCall {
            id: "t1".into(), name: safe, arguments: json!({"city": "Kabul"}) }]);
        assert_eq!(restored[0].name, "mcp.weather/get");
    }

    #[test]
    fn normalized_anthropic_request_renders_complete_openai_body() {
        let body = json!({
            "model": "m2", "max_tokens": 2000, "stream": true,
            "thinking": {"type": "enabled", "budget_tokens": 4096},
            "stop_sequences": ["END"],
            "system": [{"type": "text", "text": "sys",
                        "cache_control": {"type": "ephemeral", "ttl": "1h"}}],
            "tools": [{"type": "custom", "name": "get_weather",
                       "input_schema": {"type": "object"}}],
            "tool_choice": {"type": "any", "disable_parallel_tool_use": true},
            "messages": [
                {"role": "user", "content": "weather?"},
                {"role": "assistant", "content": [
                    {"type": "thinking", "thinking": "check", "signature": "sig123"},
                    {"type": "tool_use", "id": "toolu_1", "name": "get_weather",
                     "input": {"city": "Herat"}}]},
                {"role": "user", "content": [
                    {"type": "tool_result", "tool_use_id": "toolu_1", "is_error": false,
                     "content": [
                        {"type": "text", "text": "sunny"},
                        {"type": "image", "source": {"type": "base64",
                            "media_type": "image/png", "data": "iVBOR"}},
                        {"type": "document", "title": "notes.txt",
                         "source": {"type": "text", "media_type": "text/plain",
                                    "data": "field notes"}}]}]},
            ]
        });
        let out = translate_request_anthropic_to_openai(&body).unwrap();
        assert_eq!(out["messages"][0]["role"], "system");
        assert_eq!(out["messages"][0]["content"][0]["cache_control"]["ttl"], "1h");
        assert_eq!(out["reasoning_effort"], "medium"); // 4096 budget
        assert_eq!(out["stop"], "END");
        assert_eq!(out["parallel_tool_calls"], false);
        assert_eq!(out["tool_choice"], "required");
        assert_eq!(out["tools"][0]["function"]["name"], "get_weather");
        let assistant = &out["messages"][2];
        assert_eq!(assistant["reasoning_content"], "check");
        assert_eq!(assistant["tool_calls"][0]["function"]["arguments"], "{\"city\":\"Herat\"}");
        let tool = &out["messages"][3];
        assert_eq!(tool["role"], "tool");
        let parts = tool["content"].as_array().unwrap();
        assert!(parts.iter().any(|p| p["type"] == "image_url"
            && p["image_url"]["url"] == "data:image/png;base64,iVBOR"));
        assert!(parts.iter().any(|p| p["type"] == "text" && p["text"] == "field notes"));
        // And back: signed thinking survives Anthropic rendering.
        let req = NormalizedRequest::parse_anthropic(&body).unwrap();
        let back = req.to_anthropic_body().unwrap();
        let thinking = &back["messages"][1]["content"][0];
        assert_eq!(thinking["signature"], "sig123");
        // tool_result document survives the Anthropic round-trip too.
        let result = &back["messages"][2]["content"][0];
        assert_eq!(result["type"], "tool_result");
        assert!(result["content"].as_array().unwrap().iter()
            .any(|b| b["type"] == "document" && b["title"] == "notes.txt"));
    }

    #[test]
    fn normalized_request_fails_closed() {
        // response_format has no Anthropic twin.
        let body = json!({"model": "m", "response_format": {"type": "json_object"},
            "messages": [{"role": "user", "content": "x"}]});
        let e = translate_request_openai_to_anthropic(&body).unwrap_err();
        assert_eq!(e.param.as_deref(), Some("response_format"));
        // allowed_tools naming an unknown tool.
        let body = json!({"model": "m",
            "tools": [{"type": "function", "function": {"name": "a"}}],
            "tool_choice": {"type": "allowed_tools", "mode": "required",
                "tools": [{"type": "function", "function": {"name": "nope"}}]},
            "messages": [{"role": "user", "content": "x"}]});
        assert!(NormalizedRequest::parse_openai(&body).is_err());
        // required with no tools at all.
        let body = json!({"model": "m", "tool_choice": {"type": "any"},
            "messages": [{"role": "user", "content": "x"}]});
        assert!(NormalizedRequest::parse_anthropic(&body).is_err());
    }

    #[test]
    fn response_translation_both_directions() {
        let anthropic = json!({
            "id": "msg_9", "type": "message", "role": "assistant", "model": "m2",
            "content": [
                {"type": "thinking", "thinking": "hmm", "signature": "sig"},
                {"type": "text", "text": "calling"},
                {"type": "tool_use", "id": "toolu_2", "name": "get_weather",
                 "input": {"city": "Kabul"}}],
            "stop_reason": "tool_use", "stop_sequence": null,
            "usage": {"input_tokens": 100, "output_tokens": 20,
                      "cache_read_input_tokens": 80, "cache_creation_input_tokens": 10}});
        let openai = translate_response_anthropic_to_openai(&anthropic, 42);
        assert_eq!(openai["choices"][0]["finish_reason"], "tool_calls");
        assert_eq!(openai["choices"][0]["message"]["reasoning_content"], "hmm");
        assert_eq!(openai["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"],
                   "{\"city\":\"Kabul\"}");
        assert_eq!(openai["usage"]["prompt_tokens_details"]["cached_tokens"], 80);
        // Back to Anthropic: signed thinking preserved verbatim.
        let parsed = NormalizedResponse::parse_anthropic(&anthropic);
        let back = parsed.to_anthropic_json();
        assert_eq!(back["content"][0]["signature"], "sig");
        assert_eq!(back["usage"]["cache_creation_input_tokens"], 10);

        let openai = json!({
            "id": "chatcmpl-9", "object": "chat.completion", "created": 42, "model": "m1",
            "choices": [{"index": 0, "finish_reason": "content_filter",
                "message": {"role": "assistant", "content": null,
                            "refusal": "cannot help with that"}}],
            "usage": {"prompt_tokens": 5, "completion_tokens": 3, "total_tokens": 8}});
        let anthropic = translate_response_openai_to_anthropic(&openai);
        assert_eq!(anthropic["stop_reason"], "refusal");
        assert_eq!(anthropic["content"][0]["text"], "cannot help with that");
        assert_eq!(anthropic["usage"]["input_tokens"], 5);

        // Matched stop sequence survives Anthropic -> normalized -> Anthropic.
        let v = json!({"id": "msg_1", "model": "m", "content": [{"type": "text", "text": "hi"}],
            "stop_reason": "stop_sequence", "stop_sequence": "END",
            "usage": {"input_tokens": 1, "output_tokens": 1}});
        let back = NormalizedResponse::parse_anthropic(&v).to_anthropic_json();
        assert_eq!(back["stop_sequence"], "END");
    }
}
