//! Request validation and size limits for both ingresses.
//!
//! Runs before routing/rate-limit charging of providers (a malformed
//! request must not burn provider quota), and reports the offending
//! field as the error `param` (e.g. `messages[2].role`) in the caller's
//! protocol shape. Limits are generous defaults, tighten-able via
//! `Gateway::with_limits`.

use crate::errors::GatewayError;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    pub max_model_chars: usize,
    pub max_messages: usize,
    /// Per-message text cap (chars).
    pub max_message_chars: usize,
    /// Whole-conversation text cap (chars) — context guard rail.
    pub max_total_chars: usize,
    pub max_tools: usize,
    pub max_tool_name_chars: usize,
    /// Upper bound accepted for `max_tokens`/`max_completion_tokens`.
    pub max_output_tokens: u64,
    /// Serialized request body cap (bytes); enforced by the HTTP layer
    /// and re-checked here on the parsed value.
    pub max_body_bytes: usize,
    /// Content parts in one message (text/image/tool blocks).
    pub max_content_parts: usize,
    /// Tool calls in one assistant message.
    pub max_tool_calls: usize,
    /// Serialized tool-call arguments cap (chars).
    pub max_arguments_chars: usize,
    pub max_stop_sequences: usize,
    pub max_metadata_entries: usize,
    pub max_metadata_value_chars: usize,
    /// Message `name` / tool-call id cap (chars).
    pub max_name_chars: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_model_chars: 256,
            max_messages: 512,
            max_message_chars: 200_000,
            max_total_chars: 1_000_000,
            max_tools: 128,
            max_tool_name_chars: 128,
            max_output_tokens: 128_000,
            max_body_bytes: 2_000_000,
            max_content_parts: 64,
            max_tool_calls: 32,
            max_arguments_chars: 100_000,
            max_stop_sequences: 16,
            max_metadata_entries: 16,
            max_metadata_value_chars: 512,
            max_name_chars: 128,
        }
    }
}

fn invalid(param: &str, msg: impl Into<String>) -> GatewayError {
    GatewayError::invalid(param, msg)
}

fn check_model(body: &Value, limits: &Limits) -> Result<String, GatewayError> {
    match body.get("model") {
        Some(Value::String(m)) if !m.trim().is_empty() => {
            if m.chars().any(|c| c.is_whitespace() || c.is_control()) {
                Err(invalid("model", "model must not contain whitespace or control characters"))
            } else if m.chars().count() > limits.max_model_chars {
                Err(GatewayError::too_large("model", "model name too long"))
            } else {
                Ok(m.clone())
            }
        }
        Some(Value::String(_)) => Err(invalid("model", "model must not be empty")),
        Some(_) => Err(invalid("model", "model must be a string")),
        None => Err(invalid("model", "model is required")),
    }
}

fn check_number_range(
    body: &Value,
    field: &str,
    lo: f64,
    hi: f64,
) -> Result<Option<f64>, GatewayError> {
    match body.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => match v.as_f64() {
            Some(n) if (lo..=hi).contains(&n) => Ok(Some(n)),
            Some(n) => Err(invalid(field, format!("{field} must be between {lo} and {hi}, got {n}"))),
            None => Err(invalid(field, format!("{field} must be a number"))),
        },
    }
}

fn check_max_tokens(body: &Value, field: &str, limits: &Limits) -> Result<Option<u64>, GatewayError> {
    match body.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => match v.as_u64() {
            Some(n) if n >= 1 && n <= limits.max_output_tokens => Ok(Some(n)),
            Some(n) => Err(invalid(
                field,
                format!("{field} must be between 1 and {}, got {n}", limits.max_output_tokens),
            )),
            None => Err(invalid(field, format!("{field} must be a positive integer"))),
        },
    }
}

fn check_stream(body: &Value) -> Result<bool, GatewayError> {
    match body.get("stream") {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(invalid("stream", "stream must be a boolean")),
    }
}

fn check_tool_name(name: &str, param: &str, limits: &Limits) -> Result<(), GatewayError> {
    if name.is_empty() {
        return Err(invalid(param, "tool name must not be empty"));
    }
    if name.chars().count() > limits.max_tool_name_chars {
        return Err(GatewayError::too_large(param, "tool name too long"));
    }
    // Ingress names may be MCP-style (`mcp.server/tool`): the
    // provider render sanitizes them via NameMap and restores the
    // original on responses (wave 11 — validation used to reject
    // them before sanitization could run). Whitespace/control
    // characters are still rejected: they cannot round-trip.
    if name.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(invalid(param, "tool name must not contain whitespace or control characters"));
    }
    Ok(())
}

fn check_tools(body: &Value, limits: &Limits, anthropic: bool) -> Result<usize, GatewayError> {
    // Legacy OpenAI `functions` when `tools` is absent (the parser
    // supports it; validation must bound it the same way).
    let tools = if anthropic {
        body.get("tools")
    } else {
        body.get("tools").or_else(|| body.get("functions"))
    };
    let Some(tools) = tools else { return Ok(0) };
    if tools.is_null() { return Ok(0); }
    let arr = tools.as_array().ok_or_else(|| invalid("tools", "tools must be an array"))?;
    if arr.len() > limits.max_tools {
        return Err(GatewayError::too_large(
            "tools", format!("too many tools: {} > {}", arr.len(), limits.max_tools)));
    }
    let mut seen: Vec<&str> = Vec::with_capacity(arr.len());
    for (i, t) in arr.iter().enumerate() {
        if !t.is_object() {
            return Err(invalid(&format!("tools[{i}]"), "tool must be an object"));
        }
        if !anthropic {
            if let Some(ty) = t.get("type") {
                if ty.as_str() != Some("function") {
                    return Err(invalid(&format!("tools[{i}].type"),
                        "only type \"function\" tools are supported"));
                }
            }
            if let Some(params) = t["function"].get("parameters") {
                if !params.is_object() && !params.is_null() {
                    return Err(invalid(&format!("tools[{i}].function.parameters"),
                        "parameters must be a JSON Schema object"));
                }
            }
        } else if let Some(ty) = t.get("type") {
            // Anthropic server tools have no OpenAI twin; the parser
            // fails closed, so validation must too (not pass here
            // and fail later with a different error).
            if ty.as_str() != Some("custom") {
                return Err(invalid(&format!("tools[{i}].type"),
                    "only custom (client) tools are supported"));
            }
            if let Some(schema) = t.get("input_schema") {
                if !schema.is_object() {
                    return Err(invalid(&format!("tools[{i}].input_schema"),
                        "input_schema must be a JSON Schema object"));
                }
            }
        } else if let Some(schema) = t.get("input_schema") {
            if !schema.is_object() {
                return Err(invalid(&format!("tools[{i}].input_schema"),
                    "input_schema must be a JSON Schema object"));
            }
        }
        if let Some(d) = t.get("description").or_else(|| t["function"].get("description")) {
            if !d.is_string() && !d.is_null() {
                return Err(invalid(&format!("tools[{i}].description"),
                    "description must be a string"));
            }
        }
        let name = t["function"]["name"].as_str().or_else(|| t["name"].as_str());
        let Some(name) = name else {
            return Err(invalid(&format!("tools[{i}].name"), "tool name is required"));
        };
        check_tool_name(name, &format!("tools[{i}].name"), limits)?;
        if seen.contains(&name) {
            return Err(invalid(&format!("tools[{i}].name"),
                format!("duplicate tool name {name:?}")));
        }
        seen.push(name);
    }
    Ok(arr.len())
}

fn text_of(content: &Value) -> usize {
    match content {
        Value::String(s) => s.chars().count(),
        Value::Array(parts) => parts
            .iter()
            .map(|p| {
                p["text"].as_str().map(|t| t.chars().count()).unwrap_or(0)
                    + text_of(&p["content"]) // tool_result nested content
            })
            .sum(),
        _ => 0,
    }
}

fn check_content_parts(
    parts: &[Value], msg_idx: usize, limits: &Limits, anthropic: bool,
) -> Result<(), GatewayError> {
    if parts.len() > limits.max_content_parts {
        return Err(GatewayError::too_large(
            &format!("messages[{msg_idx}].content"),
            format!("too many content parts: {} > {}", parts.len(), limits.max_content_parts)));
    }
    for (j, part) in parts.iter().enumerate() {
        let base = format!("messages[{msg_idx}].content[{j}]");
        if !part.is_object() {
            return Err(invalid(&base, "content part must be an object"));
        }
        // Unknown part types pass (forward compatibility); known types
        // must carry their required fields with the right shapes.
        match part["type"].as_str() {
            Some("text") => {
                if !part["text"].is_string() {
                    return Err(invalid(&format!("{base}.text"), "text part requires a string"));
                }
            }
            Some("image_url") if !anthropic => {
                let url = part["image_url"]["url"].as_str().unwrap_or("");
                if url.is_empty() {
                    return Err(invalid(&format!("{base}.image_url.url"), "image_url.url is required"));
                }
                if let Some(detail) = part["image_url"].get("detail") {
                    if !matches!(detail.as_str(), Some("auto" | "low" | "high" | "original")) {
                        return Err(invalid(&format!("{base}.image_url.detail"),
                            "detail must be auto, low, high or original"));
                    }
                }
            }
            Some("image") if anthropic => {
                if !part["source"].is_object() {
                    return Err(invalid(&format!("{base}.source"), "image part requires a source object"));
                }
            }
            Some("tool_use") if anthropic => {
                if part["id"].as_str().unwrap_or("").is_empty() {
                    return Err(invalid(&format!("{base}.id"), "tool_use.id is required"));
                }
                let name = part["name"].as_str().unwrap_or("");
                check_tool_name(name, &format!("{base}.name"), limits)?;
                if !part["input"].is_object() {
                    return Err(invalid(&format!("{base}.input"), "tool_use.input must be an object"));
                }
            }
            Some("tool_result") if anthropic => {
                if part["tool_use_id"].as_str().unwrap_or("").is_empty() {
                    return Err(invalid(&format!("{base}.tool_use_id"),
                        "tool_result.tool_use_id is required"));
                }
                if let Some(e) = part.get("is_error") {
                    if !e.is_boolean() {
                        return Err(invalid(&format!("{base}.is_error"), "is_error must be a boolean"));
                    }
                }
            }
            Some("cache_control") => {}
            _ => {}
        }
        if let Some(cc) = part.get("cache_control") {
            if cc["type"].as_str() != Some("ephemeral") {
                return Err(invalid(&format!("{base}.cache_control.type"),
                    "cache_control.type must be \"ephemeral\""));
            }
        }
    }
    Ok(())
}

fn check_tool_calls(m: &Value, i: usize, limits: &Limits) -> Result<(), GatewayError> {
    let Some(calls) = m.get("tool_calls") else { return Ok(()) };
    if calls.is_null() { return Ok(()); }
    let arr = calls.as_array()
        .ok_or_else(|| invalid(&format!("messages[{i}].tool_calls"), "tool_calls must be an array"))?;
    if arr.len() > limits.max_tool_calls {
        return Err(GatewayError::too_large(&format!("messages[{i}].tool_calls"),
            format!("too many tool calls: {} > {}", arr.len(), limits.max_tool_calls)));
    }
    for (j, call) in arr.iter().enumerate() {
        let base = format!("messages[{i}].tool_calls[{j}]");
        let id = call["id"].as_str().unwrap_or("");
        if id.is_empty() || id.chars().count() > limits.max_name_chars {
            return Err(invalid(&format!("{base}.id"), "tool call id is required and bounded"));
        }
        if let Some(ty) = call.get("type") {
            if ty.as_str() != Some("function") {
                return Err(invalid(&format!("{base}.type"), "only function tool calls are supported"));
            }
        }
        let name = call["function"]["name"].as_str().unwrap_or("");
        check_tool_name(name, &format!("{base}.function.name"), limits)?;
        match call["function"].get("arguments") {
            Some(Value::String(args)) => {
                if args.chars().count() > limits.max_arguments_chars {
                    return Err(GatewayError::too_large(&format!("{base}.function.arguments"),
                        "tool call arguments too long"));
                }
                if !args.trim().is_empty()
                    && serde_json::from_str::<Value>(args).is_err()
                {
                    return Err(invalid(&format!("{base}.function.arguments"),
                        "tool call arguments must be valid JSON"));
                }
            }
            Some(_) => return Err(invalid(&format!("{base}.function.arguments"),
                "tool call arguments must be a JSON string")),
            None => {}
        }
    }
    Ok(())
}

/// Returns `(message_count, total_text_chars)` for usage pre-estimates.
fn check_messages(
    body: &Value,
    limits: &Limits,
    allowed_roles: &[&str],
    anthropic: bool,
) -> Result<(usize, usize), GatewayError> {
    let arr = match body.get("messages") {
        Some(Value::Array(a)) => a,
        Some(_) => return Err(invalid("messages", "messages must be an array")),
        None => return Err(invalid("messages", "messages is required")),
    };
    if arr.is_empty() {
        return Err(invalid("messages", "messages must not be empty"));
    }
    if arr.len() > limits.max_messages {
        return Err(GatewayError::too_large(
            "messages",
            format!("too many messages: {} > {}", arr.len(), limits.max_messages),
        ));
    }
    let mut total = 0usize;
    for (i, m) in arr.iter().enumerate() {
        if !m.is_object() {
            return Err(invalid(&format!("messages[{i}]"), "message must be an object"));
        }
        match m["role"].as_str() {
            Some(r) if allowed_roles.contains(&r) => {}
            Some(r) => {
                return Err(invalid(
                    &format!("messages[{i}].role"),
                    format!("unknown role {r:?} (allowed: {})", allowed_roles.join(", ")),
                ))
            }
            None => return Err(invalid(&format!("messages[{i}].role"), "role is required")),
        }
        // Assistant tool-call turns legitimately have null content.
        let has_tool_calls = m["tool_calls"].as_array().map(|a| !a.is_empty()).unwrap_or(false);
        match m.get("content") {
            None | Some(Value::Null) if has_tool_calls => {}
            Some(Value::String(_)) | Some(Value::Array(_)) => {}
            Some(_) => {
                return Err(invalid(
                    &format!("messages[{i}].content"),
                    "content must be a string or an array of parts",
                ))
            }
            None => {
                return Err(invalid(&format!("messages[{i}].content"), "content is required"))
            }
        }
        if let Some(name) = m.get("name") {
            match name.as_str() {
                Some(n) if n.chars().count() <= limits.max_name_chars => {}
                _ => return Err(invalid(&format!("messages[{i}].name"),
                    "name must be a bounded string")),
            }
        }
        if !anthropic && m["role"].as_str() == Some("tool") {
            let id = m["tool_call_id"].as_str().unwrap_or("");
            if id.is_empty() || id.chars().count() > limits.max_name_chars {
                return Err(invalid(&format!("messages[{i}].tool_call_id"),
                    "tool messages require a bounded tool_call_id"));
            }
        }
        check_tool_calls(m, i, limits)?;
        if let Some(parts) = m["content"].as_array() {
            check_content_parts(parts, i, limits, anthropic)?;
        }
        let chars = text_of(&m["content"]);
        if chars > limits.max_message_chars {
            return Err(GatewayError::too_large(
                &format!("messages[{i}].content"),
                format!("message too long: {chars} chars > {}", limits.max_message_chars),
            ));
        }
        total += chars;
        if total > limits.max_total_chars {
            return Err(GatewayError::too_large(
                "messages",
                format!("conversation too long: over {} chars", limits.max_total_chars),
            ));
        }
    }
    Ok((arr.len(), total))
}

fn check_body_size(body: &Value, limits: &Limits) -> Result<(), GatewayError> {
    // Cheap upper bound without serializing huge values twice in the
    // common case: only serialize when a quick text scan is already big.
    let approx = body.to_string().len();
    if approx > limits.max_body_bytes {
        return Err(GatewayError::too_large(
            "body",
            format!("request body too large: {approx} bytes > {}", limits.max_body_bytes),
        ));
    }
    Ok(())
}

/// Parsed, validated request fields shared by both ingresses.
#[derive(Debug, Clone, PartialEq)]
pub struct Validated {
    pub model: String,
    pub stream: bool,
    pub max_tokens: Option<u64>,
    pub temperature: Option<f64>,
    pub include_usage: bool,
    pub message_count: usize,
    pub tool_count: usize,
    /// Total input text chars (messages + system): usage pre-estimate
    /// for weighted rate limiting / quota checks before the call.
    pub input_chars: usize,
    pub stop: Vec<String>,
}

pub fn validate_openai(body: &Value, limits: &Limits) -> Result<Validated, GatewayError> {
    if !body.is_object() {
        return Err(invalid("body", "request body must be a JSON object"));
    }
    check_body_size(body, limits)?;
    let model = check_model(body, limits)?;
    let (message_count, input_chars) = check_messages(
        body, limits, &["system", "developer", "user", "assistant", "tool"], false)?;
    let tool_count = check_tools(body, limits, false)?;
    let temperature = check_number_range(body, "temperature", 0.0, 2.0)?;
    check_number_range(body, "top_p", 0.0, 1.0)?;
    check_number_range(body, "frequency_penalty", -2.0, 2.0)?;
    check_number_range(body, "presence_penalty", -2.0, 2.0)?;
    if let Some(n) = body.get("n") {
        if n.as_u64() != Some(1) {
            return Err(invalid("n", "only n=1 is supported"));
        }
    }
    let max_tokens = match check_max_tokens(body, "max_completion_tokens", limits)? {
        Some(n) => Some(n),
        None => check_max_tokens(body, "max_tokens", limits)?,
    };
    let stop = check_openai_options(body, limits)?;
    let include_usage = body["stream_options"]["include_usage"].as_bool().unwrap_or(false);
    Ok(Validated { model, stream: check_stream(body)?, max_tokens, temperature,
        include_usage, message_count, tool_count, input_chars, stop })
}

pub fn validate_anthropic(body: &Value, limits: &Limits) -> Result<Validated, GatewayError> {
    if !body.is_object() {
        return Err(invalid("body", "request body must be a JSON object"));
    }
    check_body_size(body, limits)?;
    let model = check_model(body, limits)?;
    let (message_count, mut input_chars) =
        check_messages(body, limits, &["user", "assistant"], true)?;
    let tool_count = check_tools(body, limits, true)?;
    // Anthropic temperature range is 0..1 (OpenAI allows 0..2).
    let temperature = check_number_range(body, "temperature", 0.0, 1.0)?;
    check_number_range(body, "top_p", 0.0, 1.0)?;
    if let Some(system) = body.get("system") {
        if !system.is_string() && !system.is_array() {
            return Err(invalid("system", "system must be a string or array of text blocks"));
        }
        let sys_chars = text_of(system);
        if sys_chars > limits.max_message_chars {
            return Err(GatewayError::too_large("system", "system prompt too long"));
        }
        input_chars += sys_chars;
        if let Some(blocks) = system.as_array() {
            for (i, b) in blocks.iter().enumerate() {
                if b["type"].as_str() == Some("text") && !b["text"].is_string() {
                    return Err(invalid(&format!("system[{i}].text"),
                        "system text block requires a string"));
                }
                if let Some(cc) = b.get("cache_control") {
                    if cc["type"].as_str() != Some("ephemeral") {
                        return Err(invalid(&format!("system[{i}].cache_control.type"),
                            "cache_control.type must be \"ephemeral\""));
                    }
                }
            }
        }
    }
    // Anthropic's API requires max_tokens; we accept its absence for
    // local-client compatibility and default at the provider call, but
    // a present value must be sane.
    let max_tokens = check_max_tokens(body, "max_tokens", limits)?;
    let stop = check_anthropic_options(body, limits, max_tokens)?;
    Ok(Validated {
        model,
        stream: check_stream(body)?,
        max_tokens,
        temperature,
        include_usage: true, // Anthropic streams always carry usage
        message_count,
        tool_count,
        input_chars,
        stop,
    })
}


fn check_stop_sequences(
    body: &Value, field: &str, max: usize, limits: &Limits,
) -> Result<Vec<String>, GatewayError> {
    match body.get(field) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::String(s)) => {
            if s.is_empty() {
                Err(invalid(field, "stop sequence must not be empty"))
            } else { Ok(vec![s.clone()]) }
        }
        Some(Value::Array(arr)) => {
            if arr.len() > max.min(limits.max_stop_sequences) {
                return Err(invalid(field,
                    format!("at most {} stop sequences allowed", max.min(limits.max_stop_sequences))));
            }
            let mut out = Vec::with_capacity(arr.len());
            for (i, v) in arr.iter().enumerate() {
                match v.as_str() {
                    Some(s) if !s.is_empty() && s.chars().count() <= 256 => out.push(s.to_string()),
                    _ => return Err(invalid(&format!("{field}[{i}]"),
                        "stop sequence must be a non-empty bounded string")),
                }
            }
            Ok(out)
        }
        Some(_) => Err(invalid(field, "stop must be a string or array of strings")),
    }
}

fn check_metadata(body: &Value, limits: &Limits) -> Result<(), GatewayError> {
    match body.get("metadata") {
        None | Some(Value::Null) => Ok(()),
        Some(Value::Object(map)) => {
            if map.len() > limits.max_metadata_entries {
                return Err(GatewayError::too_large("metadata",
                    format!("too many metadata entries: {} > {}",
                        map.len(), limits.max_metadata_entries)));
            }
            for (k, v) in map {
                if k.chars().count() > limits.max_name_chars {
                    return Err(invalid("metadata", "metadata key too long"));
                }
                match v.as_str() {
                    Some(s) if s.chars().count() <= limits.max_metadata_value_chars => {}
                    _ => return Err(invalid(&format!("metadata.{k}"),
                        "metadata values must be bounded strings")),
                }
            }
            Ok(())
        }
        Some(_) => Err(invalid("metadata", "metadata must be an object")),
    }
}

fn check_tool_choice(body: &Value, anthropic: bool) -> Result<(), GatewayError> {
    let Some(tc) = body.get("tool_choice") else {
        // Legacy OpenAI `function_call` when tool_choice is absent.
        if !anthropic {
            if let Some(fc) = body.get("function_call").filter(|v| !v.is_null()) {
                return match fc {
                    Value::String(s) if matches!(s.as_str(), "auto" | "none") => Ok(()),
                    Value::Object(_) if !fc["name"].as_str().unwrap_or("").is_empty() => Ok(()),
                    _ => Err(invalid("function_call",
                        "function_call must be auto, none or an object naming a function")),
                };
            }
        }
        return Ok(());
    };
    if tc.is_null() { return Ok(()); }
    if anthropic {
        if let Some(d) = tc.get("disable_parallel_tool_use") {
            if !d.is_boolean() && !d.is_null() {
                return Err(invalid("tool_choice.disable_parallel_tool_use",
                    "disable_parallel_tool_use must be a boolean"));
            }
        }
        match tc["type"].as_str() {
            Some("auto" | "any" | "none") => Ok(()),
            Some("tool") => {
                if tc["name"].as_str().unwrap_or("").is_empty() {
                    Err(invalid("tool_choice.name", "tool_choice type tool requires a name"))
                } else { Ok(()) }
            }
            _ => Err(invalid("tool_choice.type", "tool_choice.type must be auto, any, tool or none")),
        }
    } else {
        match tc {
            Value::String(s) if matches!(s.as_str(), "auto" | "none" | "required") => Ok(()),
            Value::Object(_) if tc["type"].as_str() == Some("allowed_tools") => {
                match tc["mode"].as_str() {
                    Some("auto" | "required") | None => {}
                    _ => return Err(invalid("tool_choice.mode",
                        "allowed_tools mode must be auto or required")),
                }
                let names: Vec<&str> = tc["tools"].as_array()
                    .map(|tools| tools.iter()
                        .filter_map(|t| t["function"]["name"].as_str()
                            .or_else(|| t["name"].as_str()))
                        .filter(|n| !n.is_empty())
                        .collect())
                    .unwrap_or_default();
                if names.is_empty() {
                    Err(invalid("tool_choice.tools",
                        "allowed_tools must list at least one tool"))
                } else { Ok(()) }
            }
            Value::Object(_) => {
                if tc["type"].as_str() != Some("function")
                    || tc["function"]["name"].as_str().unwrap_or("").is_empty()
                {
                    Err(invalid("tool_choice",
                        "tool_choice object must name a function tool"))
                } else { Ok(()) }
            }
            _ => Err(invalid("tool_choice",
                "tool_choice must be auto, none, required, allowed_tools or a function object")),
        }
    }
}

fn check_service_tier(body: &Value, anthropic: bool) -> Result<(), GatewayError> {
    match body.get("service_tier") {
        None | Some(Value::Null) => Ok(()),
        Some(Value::String(t)) => {
            let ok = if anthropic {
                matches!(t.as_str(), "auto" | "standard_only")
            } else {
                matches!(t.as_str(), "auto" | "default" | "flex" | "priority" | "scale")
            };
            if ok { Ok(()) } else {
                Err(invalid("service_tier",
                    format!("unknown service_tier {t:?} for this protocol")))
            }
        }
        Some(_) => Err(invalid("service_tier", "service_tier must be a string")),
    }
}

fn check_top_k(body: &Value) -> Result<(), GatewayError> {
    match body.get("top_k") {
        None | Some(Value::Null) => Ok(()),
        Some(v) => match v.as_u64() {
            Some(n) if (1..=10_000).contains(&n) => Ok(()),
            _ => Err(invalid("top_k", "top_k must be a positive integer")),
        },
    }
}

fn check_openai_options(body: &Value, limits: &Limits) -> Result<Vec<String>, GatewayError> {
    let stop = check_stop_sequences(body, "stop", 4, limits)?;
    if let Some(seed) = body.get("seed") {
        if !seed.is_null() && seed.as_i64().is_none() {
            return Err(invalid("seed", "seed must be an integer"));
        }
    }
    if let Some(bias) = body.get("logit_bias") {
        let map = bias.as_object()
            .ok_or_else(|| invalid("logit_bias", "logit_bias must be an object"))?;
        if map.len() > 512 {
            return Err(GatewayError::too_large("logit_bias", "too many logit_bias entries"));
        }
        for (k, v) in map {
            if k.parse::<u64>().is_err() {
                return Err(invalid("logit_bias", "logit_bias keys must be token ids"));
            }
            match v.as_f64() {
                Some(n) if (-100.0..=100.0).contains(&n) => {}
                _ => return Err(invalid(&format!("logit_bias.{k}"),
                    "logit_bias values must be numbers between -100 and 100")),
            }
        }
    }
    if let Some(rf) = body.get("response_format") {
        match rf["type"].as_str() {
            Some("text" | "json_object") => {}
            Some("json_schema") => {
                if !rf["json_schema"].is_object() {
                    return Err(invalid("response_format.json_schema",
                        "json_schema response format requires a schema object"));
                }
            }
            _ => return Err(invalid("response_format.type",
                "response_format.type must be text, json_object or json_schema")),
        }
    }
    if let Some(so) = body.get("stream_options") {
        if !so.is_object() && !so.is_null() {
            return Err(invalid("stream_options", "stream_options must be an object"));
        }
        if let Some(iu) = so.get("include_usage") {
            if !iu.is_boolean() {
                return Err(invalid("stream_options.include_usage",
                    "include_usage must be a boolean"));
            }
        }
    }
    if let Some(p) = body.get("parallel_tool_calls") {
        if !p.is_boolean() && !p.is_null() {
            return Err(invalid("parallel_tool_calls", "parallel_tool_calls must be a boolean"));
        }
    }
    if let Some(user) = body.get("user") {
        match user.as_str() {
            Some(u) if u.chars().count() <= limits.max_name_chars => {}
            _ if user.is_null() => {}
            _ => return Err(invalid("user", "user must be a bounded string")),
        }
    }
    // Both spellings at once is ambiguous; OpenAI rejects the pair.
    if body.get("max_tokens").map(|v| !v.is_null()).unwrap_or(false)
        && body.get("max_completion_tokens").map(|v| !v.is_null()).unwrap_or(false)
    {
        return Err(invalid("max_completion_tokens",
            "pass only one of max_tokens and max_completion_tokens"));
    }
    if let Some(effort) = body.get("reasoning_effort")
        .or_else(|| body.get("reasoning").and_then(|r| r.get("effort")))
    {
        match effort.as_str() {
            Some(e) if matches!(
                e.trim().to_ascii_lowercase().as_str(),
                "none" | "minimal" | "low" | "medium" | "high" | "xhigh"
            ) => {}
            _ if effort.is_null() => {}
            _ => return Err(invalid("reasoning_effort",
                "reasoning_effort must be none, minimal, low, medium, high or xhigh")),
        }
    }
    check_top_k(body)?;
    check_service_tier(body, false)?;
    check_tool_choice(body, false)?;
    check_metadata(body, limits)?;
    Ok(stop)
}

fn check_anthropic_options(
    body: &Value, limits: &Limits, max_tokens: Option<u64>,
) -> Result<Vec<String>, GatewayError> {
    let stop = check_stop_sequences(body, "stop_sequences", usize::MAX, limits)?;
    check_top_k(body)?;
    if let Some(thinking) = body.get("thinking") {
        match thinking["type"].as_str() {
            Some("disabled") | Some("adaptive") => {}
            Some("enabled") => {
                let budget = thinking["budget_tokens"].as_u64().unwrap_or(0);
                if budget < 1024 {
                    return Err(invalid("thinking.budget_tokens",
                        "thinking.budget_tokens must be at least 1024"));
                }
                if let Some(mt) = max_tokens {
                    if budget >= mt {
                        return Err(invalid("thinking.budget_tokens",
                            "thinking.budget_tokens must be less than max_tokens"));
                    }
                }
            }
            _ => return Err(invalid("thinking.type",
                "thinking.type must be enabled, adaptive or disabled")),
        }
    }
    if let Some(format) = body.get("output_config")
        .and_then(|c| c.get("format")).filter(|f| !f.is_null())
    {
        match format["type"].as_str() {
            Some("json_schema") => {
                if !format["schema"].is_object() {
                    return Err(invalid("output_config.format.schema",
                        "json_schema format requires a schema object"));
                }
            }
            _ => return Err(invalid("output_config.format.type",
                "output_config format type must be json_schema")),
        }
    }
    check_service_tier(body, true)?;
    check_tool_choice(body, true)?;
    check_metadata(body, limits)?;
    Ok(stop)
}

/// Multi-error validation: every independent section's first error, so
/// clients (and the bug monitor) see all problems in one round trip
/// instead of fix-one-retry. Capped at 16 errors. Empty = valid.
pub fn validate_openai_collect(body: &Value, limits: &Limits) -> Vec<GatewayError> {
    collect(body, limits, false)
}
pub fn validate_anthropic_collect(body: &Value, limits: &Limits) -> Vec<GatewayError> {
    collect(body, limits, true)
}

fn collect(body: &Value, limits: &Limits, anthropic: bool) -> Vec<GatewayError> {
    if !body.is_object() {
        return vec![invalid("body", "request body must be a JSON object")];
    }
    let mut errors: Vec<GatewayError> = Vec::new();
    let mut push = |r: Result<(), GatewayError>| {
        if let Err(e) = r { if errors.len() < 16 { errors.push(e); } }
    };
    push(check_body_size(body, limits));
    push(check_model(body, limits).map(|_| ()));
    let roles: &[&str] = if anthropic { &["user", "assistant"] }
        else { &["system", "developer", "user", "assistant", "tool"] };
    push(check_messages(body, limits, roles, anthropic).map(|_| ()));
    push(check_tools(body, limits, anthropic).map(|_| ()));
    push(check_stream(body).map(|_| ()));
    let temp_hi = if anthropic { 1.0 } else { 2.0 };
    push(check_number_range(body, "temperature", 0.0, temp_hi).map(|_| ()));
    push(check_number_range(body, "top_p", 0.0, 1.0).map(|_| ()));
    if anthropic {
        push(check_max_tokens(body, "max_tokens", limits).map(|_| ()));
        let mt = check_max_tokens(body, "max_tokens", limits).ok().flatten();
        push(check_anthropic_options(body, limits, mt).map(|_| ()));
    } else {
        push(check_max_tokens(body, "max_tokens", limits).map(|_| ()));
        push(check_max_tokens(body, "max_completion_tokens", limits).map(|_| ()));
        push(check_openai_options(body, limits).map(|_| ()));
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ok_openai() -> Value {
        json!({"model":"echo-1","messages":[{"role":"user","content":"salam"}]})
    }

    #[test]
    fn valid_requests_pass() {
        let v = validate_openai(&ok_openai(), &Limits::default()).unwrap();
        assert_eq!(v.model, "echo-1");
        assert!(!v.stream);
        let v = validate_anthropic(
            &json!({"model":"echo-1","max_tokens":100,"stream":true,
                    "messages":[{"role":"user","content":"hi"}]}),
            &Limits::default(),
        )
        .unwrap();
        assert!(v.stream);
        assert_eq!(v.max_tokens, Some(100));
    }

    #[test]
    fn missing_or_bad_model() {
        for body in [
            json!({"messages":[{"role":"user","content":"x"}]}),
            json!({"model":"","messages":[{"role":"user","content":"x"}]}),
            json!({"model":42,"messages":[{"role":"user","content":"x"}]}),
        ] {
            let e = validate_openai(&body, &Limits::default()).unwrap_err();
            assert_eq!(e.param.as_deref(), Some("model"));
            assert_eq!(e.openai_status(), 400);
        }
    }

    #[test]
    fn messages_required_nonempty_array() {
        for body in [
            json!({"model":"m"}),
            json!({"model":"m","messages":[]}),
            json!({"model":"m","messages":"hi"}),
        ] {
            assert_eq!(
                validate_openai(&body, &Limits::default()).unwrap_err().param.as_deref(),
                Some("messages")
            );
        }
    }

    #[test]
    fn role_validation_differs_by_protocol() {
        let body = json!({"model":"m","messages":[{"role":"system","content":"x"}]});
        assert!(validate_openai(&body, &Limits::default()).is_ok());
        let e = validate_anthropic(&body, &Limits::default()).unwrap_err();
        assert_eq!(e.param.as_deref(), Some("messages[0].role"));
        let body = json!({"model":"m","messages":[{"role":"root","content":"x"}]});
        assert!(validate_openai(&body, &Limits::default()).is_err());
    }

    #[test]
    fn numeric_ranges() {
        let mut b = ok_openai();
        b["temperature"] = json!(2.5);
        assert_eq!(validate_openai(&b, &Limits::default()).unwrap_err().param.as_deref(), Some("temperature"));
        b["temperature"] = json!(1.5); // fine for OpenAI, not Anthropic
        assert!(validate_openai(&b, &Limits::default()).is_ok());
        assert!(validate_anthropic(&b, &Limits::default()).is_err());
        b = ok_openai();
        b["top_p"] = json!(-0.1);
        assert!(validate_openai(&b, &Limits::default()).is_err());
        b = ok_openai();
        b["max_tokens"] = json!(0);
        assert!(validate_openai(&b, &Limits::default()).is_err());
        b["max_tokens"] = json!(-5);
        assert!(validate_openai(&b, &Limits::default()).is_err());
        b["max_tokens"] = json!(999_999_999);
        assert!(validate_openai(&b, &Limits::default()).is_err());
        b = ok_openai();
        b["n"] = json!(3);
        assert!(validate_openai(&b, &Limits::default()).is_err());
        b = ok_openai();
        b["stream"] = json!("yes");
        assert!(validate_openai(&b, &Limits::default()).is_err());
    }

    #[test]
    fn size_limits_are_413() {
        let limits = Limits { max_message_chars: 5, max_total_chars: 8, ..Limits::default() };
        let body = json!({"model":"m","messages":[{"role":"user","content":"123456"}]});
        let e = validate_openai(&body, &limits).unwrap_err();
        assert_eq!(e.openai_status(), 413);
        assert_eq!(e.param.as_deref(), Some("messages[0].content"));
        let body = json!({"model":"m","messages":[
            {"role":"user","content":"12345"},{"role":"user","content":"1234"}]});
        assert_eq!(validate_openai(&body, &limits).unwrap_err().openai_status(), 413);
        let limits = Limits { max_messages: 1, ..Limits::default() };
        assert_eq!(validate_openai(&body, &limits).unwrap_err().openai_status(), 413);
        let limits = Limits { max_body_bytes: 10, ..Limits::default() };
        assert_eq!(validate_openai(&ok_openai(), &limits).unwrap_err().openai_status(), 413);
    }

    #[test]
    fn tool_limits_and_names() {
        let mut b = ok_openai();
        b["tools"] = json!([{"type":"function","function":{"name":"bad name!"}}]);
        assert!(validate_openai(&b, &Limits::default()).is_err());
        b["tools"] = json!([{"type":"function","function":{"name":"good_name-1"}}]);
        assert!(validate_openai(&b, &Limits::default()).is_ok());
        let limits = Limits { max_tools: 0, ..Limits::default() };
        assert_eq!(validate_openai(&b, &limits).unwrap_err().openai_status(), 413);
    }

    #[test]
    fn assistant_tool_call_null_content_ok() {
        let body = json!({"model":"m","messages":[
            {"role":"assistant","content":null,"tool_calls":[
                {"id":"c1","type":"function","function":{"name":"f","arguments":"{}"}}]}]});
        assert!(validate_openai(&body, &Limits::default()).is_ok());
        let body = json!({"model":"m","messages":[{"role":"user"}]});
        assert!(validate_openai(&body, &Limits::default()).is_err());
    }

    #[test]
    fn include_usage_parsed() {
        let mut b = ok_openai();
        b["stream"] = json!(true);
        b["stream_options"] = json!({"include_usage": true});
        assert!(validate_openai(&b, &Limits::default()).unwrap().include_usage);
    }
    #[test]
    fn deep_openai_options() {
        let mut b = ok_openai();
        b["stop"] = json!(["END", "STOP"]);
        b["seed"] = json!(42);
        let v = validate_openai(&b, &Limits::default()).unwrap();
        assert_eq!(v.stop, vec!["END", "STOP"]);
        assert_eq!((v.message_count, v.tool_count, v.input_chars), (1, 0, 5));
        for (field, val) in [
            ("stop", json!(["a","b","c","d","e"])),
            ("seed", json!(1.5)),
            ("logit_bias", json!({"x": 1})),
            ("logit_bias", json!({"12": 101})),
            ("response_format", json!({"type": "yaml"})),
            ("response_format", json!({"type": "json_schema"})),
            ("stream_options", json!({"include_usage": "yes"})),
            ("parallel_tool_calls", json!("yes")),
            ("tool_choice", json!("sometimes")),
            ("tool_choice", json!({"type": "function", "function": {}})),
            ("metadata", json!({"k": 5})),
        ] {
            let mut b = ok_openai(); b[field] = val;
            assert!(validate_openai(&b, &Limits::default()).is_err(), "{field}");
        }
        let mut b = ok_openai();
        b["max_tokens"] = json!(10); b["max_completion_tokens"] = json!(10);
        assert_eq!(validate_openai(&b, &Limits::default()).unwrap_err()
            .param.as_deref(), Some("max_completion_tokens"));
        let mut b = ok_openai(); b["model"] = json!("bad model");
        assert!(validate_openai(&b, &Limits::default()).is_err());
    }

    #[test]
    fn deep_anthropic_options() {
        let base = || json!({"model":"m","max_tokens":4096,
            "messages":[{"role":"user","content":"hi"}]});
        let mut b = base();
        b["stop_sequences"] = json!(["END"]);
        b["top_k"] = json!(40);
        b["thinking"] = json!({"type":"enabled","budget_tokens":2048});
        b["tool_choice"] = json!({"type":"auto"});
        assert_eq!(validate_anthropic(&b, &Limits::default()).unwrap().stop, vec!["END"]);
        for (field, val) in [
            ("top_k", json!(0)),
            ("thinking", json!({"type":"enabled","budget_tokens":100})),
            ("thinking", json!({"type":"enabled","budget_tokens":4096})),
            ("thinking", json!({"type":"maybe"})),
            ("tool_choice", json!({"type":"tool"})),
            ("stop_sequences", json!([""])),
        ] {
            let mut b = base(); b[field] = val;
            assert!(validate_anthropic(&b, &Limits::default()).is_err(), "{field}");
        }
    }

    #[test]
    fn deep_message_and_tool_shapes() {
        // Tool role without tool_call_id; bad tool-call arguments JSON.
        let b = json!({"model":"m","messages":[{"role":"tool","content":"r"}]});
        assert_eq!(validate_openai(&b, &Limits::default()).unwrap_err()
            .param.as_deref(), Some("messages[0].tool_call_id"));
        let b = json!({"model":"m","messages":[{"role":"assistant","content":null,
            "tool_calls":[{"id":"c1","type":"function",
                "function":{"name":"f","arguments":"{oops"}}]}]});
        assert!(validate_openai(&b, &Limits::default()).is_err());
        // Duplicate tool names; missing name; bad parameters shape.
        let mut b = ok_openai();
        b["tools"] = json!([{"type":"function","function":{"name":"f"}},
                            {"type":"function","function":{"name":"f"}}]);
        assert!(validate_openai(&b, &Limits::default()).is_err());
        b["tools"] = json!([{"type":"function","function":{}}]);
        assert!(validate_openai(&b, &Limits::default()).is_err());
        b["tools"] = json!([{"type":"function","function":{"name":"f","parameters":[]}}]);
        assert!(validate_openai(&b, &Limits::default()).is_err());
        // Content parts: image_url without url, text without text.
        let b = json!({"model":"m","messages":[{"role":"user","content":[
            {"type":"image_url","image_url":{}}]}]});
        assert!(validate_openai(&b, &Limits::default()).is_err());
        let b = json!({"model":"m","messages":[{"role":"user","content":[
            {"type":"text"}]}]});
        assert!(validate_anthropic(&b, &Limits::default()).is_err());
        // Anthropic tool_use/tool_result blocks.
        let b = json!({"model":"m","max_tokens":10,"messages":[
            {"role":"assistant","content":[{"type":"tool_use","id":"t1","name":"f","input":{}}]},
            {"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]}]});
        assert!(validate_anthropic(&b, &Limits::default()).is_ok());
        let b = json!({"model":"m","max_tokens":10,"messages":[
            {"role":"user","content":[{"type":"tool_result","content":"ok"}]}]});
        assert!(validate_anthropic(&b, &Limits::default()).is_err());
    }

    #[test]
    fn collect_reports_all_sections() {
        let b = json!({"model":"","messages":[],"temperature":9,"stream":"yes",
                       "tools":[{"type":"function","function":{"name":"bad name"}}]});
        let errors = validate_openai_collect(&b, &Limits::default());
        let params: Vec<_> = errors.iter().filter_map(|e| e.param.as_deref()).collect();
        for expected in ["model", "messages", "temperature", "stream"] {
            assert!(params.contains(&expected), "{params:?}");
        }
        assert!(validate_openai_collect(&ok_openai(), &Limits::default()).is_empty());
        assert_eq!(validate_anthropic_collect(&json!(42), &Limits::default()).len(), 1);
    }
}
