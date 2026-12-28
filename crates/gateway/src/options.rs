//! Wave 20 option expansion: a counted inventory of every gateway
//! option surface (environment, admin routes, builders, headers,
//! routing strategies, provider kinds, protocol bridges, presets)
//! plus runtime policy options an operator can change live through
//! the admin API without restarting: model aliases, blocked-model
//! patterns, deny phrases, system-prompt prefix, temperature /
//! max-tokens defaults and caps, a global requests-per-minute cap,
//! maintenance mode, default cache control, and extra response
//! headers. Runtime options are bounded, validated, secret-free,
//! audited through the normal admin-mutation audit, and carried in
//! backup/restore.

use serde_json::{json, Value};
use std::collections::HashMap;

// ---------------------------------------------------------------------
// Runtime policy options
// ---------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct RuntimeOptions {
    pub model_aliases: HashMap<String, String>,
    pub blocked_models: Vec<String>,
    pub deny_phrases: Vec<String>,
    pub system_prompt_prefix: Option<String>,
    pub default_temperature: Option<f64>,
    pub temperature_cap: Option<f64>,
    pub default_max_tokens: Option<u64>,
    pub max_tokens_cap: Option<u64>,
    pub global_rpm: Option<u64>,
    pub maintenance: bool,
    pub maintenance_message: Option<String>,
    pub default_cache_control: Option<String>,
    pub response_headers: Vec<(String, String)>,
}

fn bounded_str(
    v: &Value,
    max: usize,
    field: &str,
    allow_newlines: bool,
) -> Result<Option<String>, String> {
    match v {
        Value::Null => Ok(None),
        Value::String(s) => {
            let s = s.trim().to_string();
            if s.chars().count() > max {
                return Err(format!("{field} exceeds {max} chars"));
            }
            if s.chars().any(|c| {
                c.is_control() && !(allow_newlines && matches!(c, '\n' | '\t'))
            }) {
                return Err(format!("{field} must not contain control chars"));
            }
            Ok(if s.is_empty() { None } else { Some(s) })
        }
        _ => Err(format!("{field} must be a string or null")),
    }
}

fn str_list(v: &Value, max_items: usize, max_len: usize, field: &str) -> Result<Vec<String>, String> {
    let rows = v.as_array().ok_or_else(|| format!("{field} must be an array"))?;
    if rows.len() > max_items {
        return Err(format!("{field} exceeds {max_items} items"));
    }
    let mut out = Vec::new();
    for row in rows {
        let s = row.as_str().ok_or_else(|| format!("{field} items must be strings"))?.trim();
        if s.is_empty() || s.len() > max_len || s.chars().any(|c| c.is_control()) {
            return Err(format!("{field} item is empty, too long, or has control chars"));
        }
        if !out.iter().any(|e: &String| e.eq_ignore_ascii_case(s)) {
            out.push(s.to_string());
        }
    }
    Ok(out)
}

impl RuntimeOptions {
    /// Merge a partial JSON patch (only present fields change;
    /// explicit null clears optional fields). Unknown fields and
    /// out-of-bound values are refused, never silently ignored.
    pub fn apply_patch(&mut self, patch: &Value) -> Result<Vec<String>, String> {
        // Atomic: a refused patch changes nothing, and cross-field
        // rules are judged on the end state (so one patch may move a
        // default and its cap together).
        let mut next = self.clone();
        let changed = next.apply_patch_inner(patch)?;
        next.validate_consistency()?;
        *self = next;
        Ok(changed)
    }

    fn validate_consistency(&self) -> Result<(), String> {
        if let (Some(default), Some(cap)) = (self.default_temperature, self.temperature_cap) {
            if default > cap {
                return Err("default_temperature exceeds temperature_cap".into());
            }
        }
        if let (Some(default), Some(cap)) = (self.default_max_tokens, self.max_tokens_cap) {
            if default > cap {
                return Err("default_max_tokens exceeds max_tokens_cap".into());
            }
        }
        for alias in self.model_aliases.keys() {
            self.resolve_alias(alias)?;
        }
        Ok(())
    }

    fn apply_patch_inner(&mut self, patch: &Value) -> Result<Vec<String>, String> {
        let obj = patch.as_object().ok_or("options patch must be a JSON object")?;
        let mut changed = Vec::new();
        for (key, value) in obj {
            match key.as_str() {
                "model_aliases" => {
                    let map = value.as_object().ok_or("model_aliases must be an object")?;
                    if map.len() > 128 {
                        return Err("model_aliases exceeds 128 entries".into());
                    }
                    let mut aliases = HashMap::new();
                    for (alias, target) in map {
                        let alias = alias.trim();
                        let target = target
                            .as_str()
                            .ok_or("model_aliases targets must be strings")?
                            .trim();
                        if alias.is_empty() || alias.chars().count() > 128
                            || target.is_empty() || target.chars().count() > 256
                            || alias.chars().any(|c| c.is_control())
                            || target.chars().any(|c| c.is_control())
                        {
                            return Err("model_aliases entry is empty, too long, or has control chars".into());
                        }
                        if aliases.insert(alias.to_string(), target.to_string()).is_some() {
                            return Err("model_aliases has a duplicate alias".into());
                        }
                    }
                    self.model_aliases = aliases;
                }
                "blocked_models" => {
                    self.blocked_models = str_list(value, 128, 256, key)?;
                }
                "deny_phrases" => {
                    self.deny_phrases = str_list(value, 64, 128, key)?;
                }
                "system_prompt_prefix" => {
                    self.system_prompt_prefix = bounded_str(value, 4000, key, true)?;
                }
                "default_temperature" | "temperature_cap" => {
                    let parsed = match value {
                        Value::Null => None,
                        Value::Number(n) => {
                            let v = n.as_f64().ok_or("temperature must be a number")?;
                            if !(0.0..=2.0).contains(&v) {
                                return Err("temperature must be within 0..=2".into());
                            }
                            Some(v)
                        }
                        _ => return Err("temperature must be a number or null".into()),
                    };
                    if key == "default_temperature" {
                        self.default_temperature = parsed;
                    } else {
                        self.temperature_cap = parsed;
                    }
                }
                "default_max_tokens" | "max_tokens_cap" => {
                    let parsed = match value {
                        Value::Null => None,
                        Value::Number(n) => {
                            let v = n.as_u64().ok_or("max_tokens must be a positive integer")?;
                            if v == 0 || v > 1_000_000 {
                                return Err("max_tokens must be within 1..=1000000".into());
                            }
                            Some(v)
                        }
                        _ => return Err("max_tokens must be an integer or null".into()),
                    };
                    if key == "default_max_tokens" {
                        self.default_max_tokens = parsed;
                    } else {
                        self.max_tokens_cap = parsed;
                    }
                }
                "global_rpm" => {
                    self.global_rpm = match value {
                        Value::Null => None,
                        Value::Number(n) => {
                            let v = n.as_u64().ok_or("global_rpm must be a positive integer")?;
                            if v == 0 || v > 1_000_000 {
                                return Err("global_rpm must be within 1..=1000000".into());
                            }
                            Some(v)
                        }
                        _ => return Err("global_rpm must be an integer or null".into()),
                    };
                }
                "maintenance" => {
                    self.maintenance = value.as_bool().ok_or("maintenance must be a boolean")?;
                }
                "maintenance_message" => {
                    self.maintenance_message = bounded_str(value, 512, key, false)?;
                }
                "default_cache_control" => {
                    let parsed = bounded_str(value, 32, key, false)?;
                    if let Some(v) = &parsed {
                        if !matches!(v.as_str(), "normal" | "refresh" | "bypass" | "no-cache" | "no-store") {
                            return Err("default_cache_control must be normal|refresh|bypass|no-cache|no-store".into());
                        }
                    }
                    self.default_cache_control = parsed;
                }
                "response_headers" => {
                    let map = value.as_object().ok_or("response_headers must be an object")?;
                    if map.len() > 16 {
                        return Err("response_headers exceeds 16 entries".into());
                    }
                    let mut headers: Vec<(String, String)> = Vec::new();
                    for (name, v) in map {
                        let name = name.trim().to_ascii_lowercase();
                        let v = v
                            .as_str()
                            .ok_or("response_headers values must be strings")?
                            .trim();
                        crate::wave18::validate_custom_header(&name, v)
                            .map_err(|e| format!("response_headers: {e}"))?;
                        if headers.iter().any(|(n, _)| *n == name) {
                            return Err("response_headers has a duplicate header name".into());
                        }
                        headers.push((name, v.to_string()));
                    }
                    self.response_headers = headers;
                }
                other => return Err(format!("unknown runtime option {other:?}")),
            }
            changed.push(key.clone());
        }
        Ok(changed)
    }

    pub fn snapshot(&self) -> Value {
        json!({
            "model_aliases": self.model_aliases,
            "blocked_models": self.blocked_models,
            "deny_phrases": self.deny_phrases.len(),
            "system_prompt_prefix_set": self.system_prompt_prefix.is_some(),
            "default_temperature": self.default_temperature,
            "temperature_cap": self.temperature_cap,
            "default_max_tokens": self.default_max_tokens,
            "max_tokens_cap": self.max_tokens_cap,
            "global_rpm": self.global_rpm,
            "maintenance": self.maintenance,
            "maintenance_message": self.maintenance_message,
            "default_cache_control": self.default_cache_control,
            "response_header_names": self.response_headers.iter()
                .map(|(n, _)| n.clone()).collect::<Vec<_>>(),
        })
    }

    /// Full-fidelity export for backup (deny phrases and the system
    /// prefix are operator policy text, not secrets).
    pub fn export(&self) -> Value {
        json!({
            "model_aliases": self.model_aliases,
            "blocked_models": self.blocked_models,
            "deny_phrases": self.deny_phrases,
            "system_prompt_prefix": self.system_prompt_prefix,
            "default_temperature": self.default_temperature,
            "temperature_cap": self.temperature_cap,
            "default_max_tokens": self.default_max_tokens,
            "max_tokens_cap": self.max_tokens_cap,
            "global_rpm": self.global_rpm,
            "maintenance": self.maintenance,
            "maintenance_message": self.maintenance_message,
            "default_cache_control": self.default_cache_control,
            "response_headers": self.response_headers.iter()
                .map(|(n, v)| (n.clone(), json!(v)))
                .collect::<serde_json::Map<String, Value>>(),
        })
    }

    fn resolve_alias(&self, model: &str) -> Result<String, String> {
        Ok(self.resolve_alias_chain(model)?.pop().unwrap_or_else(|| model.to_string()))
    }

    /// Every name visited, starting with `model`; at most 4 hops.
    fn resolve_alias_chain(&self, model: &str) -> Result<Vec<String>, String> {
        let mut chain = vec![model.to_string()];
        loop {
            let current = chain.last().unwrap();
            match self.model_aliases.get(current) {
                Some(next) => {
                    if chain.len() > 4 {
                        return Err("model alias chain exceeds 4 hops".into());
                    }
                    if chain.contains(next) {
                        return Err(format!("model alias cycle at {next}"));
                    }
                    chain.push(next.clone());
                }
                None => return Ok(chain),
            }
        }
    }

    /// Apply transforms to one data-plane request body. Returns the
    /// transformed body plus the names of transforms that fired.
    /// `protocol` is openai | anthropic | responses | embeddings.
    pub fn apply_body(&self, protocol: &str, body: &Value) -> Result<(Value, Vec<String>), String> {
        let mut out = body.clone();
        let mut applied: Vec<String> = Vec::new();
        if let Some(model) = body["model"].as_str() {
            let model = model.trim();
            let chain = self.resolve_alias_chain(model)?;
            for candidate in &chain {
                if self.blocked_models.iter().any(|p| pattern_match(p, candidate)) {
                    return Err(format!("model {candidate} is blocked by gateway policy"));
                }
            }
            let resolved = chain.last().unwrap();
            if resolved != model {
                out["model"] = json!(resolved);
                applied.push("model_alias".into());
            }
        }
        if !self.deny_phrases.is_empty() {
            // Match against decoded string values, not the JSON text:
            // a phrase containing a quote or newline must still match
            // the content it names, and case folding is Unicode-wide.
            // A phrase split across two adjacent fields must also
            // match (split at a word boundary or mid-word), so the
            // text-bearing values are additionally checked joined
            // with a space, joined raw, and whitespace-collapsed.
            // Only adjacent values join: intervening content or
            // reverse order does not match, and structural enum
            // fields (role/type/model) never form half a phrase with
            // neighbouring content. Object keys are visited in
            // reading order (system/instructions before messages)
            // because JSON object order itself is not semantic;
            // array order is preserved.
            fn rank(key: &str) -> usize {
                match key {
                    "system" => 0,
                    "instructions" => 1,
                    "input" => 2,
                    "messages" => 3,
                    "prompt" => 4,
                    "content" => 5,
                    "text" => 6,
                    _ => 7,
                }
            }
            fn collect(v: &Value, key: &str, all: &mut Vec<String>, text: &mut Vec<String>) {
                match v {
                    Value::String(s) => {
                        all.push(s.clone());
                        if !matches!(key, "role" | "type" | "model") {
                            text.push(s.clone());
                        }
                    }
                    Value::Array(rows) => rows.iter().for_each(|r| collect(r, key, all, text)),
                    Value::Object(map) => {
                        let mut entries: Vec<(&String, &Value)> = map.iter().collect();
                        entries.sort_by_key(|(k, _)| rank(k));
                        for (k, r) in entries {
                            collect(r, k, all, text);
                        }
                    }
                    _ => {}
                }
            }
            let (mut all, mut text) = (Vec::new(), Vec::new());
            collect(body, "", &mut all, &mut text);
            let collapse = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
            let haystacks = [
                all.join("\n").to_lowercase(),
                text.join("\n").to_lowercase(),
                text.join(" ").to_lowercase(),
                text.concat().to_lowercase(),
                collapse(&text.join(" ").to_lowercase()),
            ];
            for phrase in &self.deny_phrases {
                let needle = phrase.to_lowercase();
                let collapsed = collapse(&needle);
                if haystacks[..4].iter().any(|h| h.contains(&needle))
                    || (!collapsed.is_empty() && haystacks[4].contains(&collapsed))
                {
                    return Err("request blocked by gateway deny-phrase policy".into());
                }
            }
        }
        if let Some(prefix) = &self.system_prompt_prefix {
            match protocol {
                "anthropic" => match out.get_mut("system") {
                    None | Some(Value::Null) => {
                        out["system"] = json!(prefix);
                        applied.push("system_prompt_prefix".into());
                    }
                    Some(Value::String(existing)) => {
                        if !existing.starts_with(prefix.as_str()) {
                            *existing = if existing.is_empty() {
                                prefix.clone()
                            } else {
                                format!("{prefix}\n\n{existing}")
                            };
                            applied.push("system_prompt_prefix".into());
                        }
                    }
                    Some(Value::Array(blocks)) => {
                        // Block-form system prompt: prepend a text
                        // block, never destroy the client's blocks.
                        let already = blocks.first().is_some_and(|b| {
                            b["text"].as_str().is_some_and(|t| t.starts_with(prefix.as_str()))
                        });
                        if !already {
                            blocks.insert(0, json!({"type": "text", "text": prefix}));
                            applied.push("system_prompt_prefix".into());
                        }
                    }
                    Some(_) => return Err("system must be a string or an array of blocks".into()),
                },
                "responses" => match out.get_mut("instructions") {
                    None | Some(Value::Null) => {
                        out["instructions"] = json!(prefix);
                        applied.push("system_prompt_prefix".into());
                    }
                    Some(Value::String(existing)) => {
                        if !existing.starts_with(prefix.as_str()) {
                            *existing = if existing.is_empty() {
                                prefix.clone()
                            } else {
                                format!("{prefix}\n\n{existing}")
                            };
                            applied.push("system_prompt_prefix".into());
                        }
                    }
                    Some(_) => return Err("instructions must be a string".into()),
                },
                "openai" => {
                    if out.get("messages").is_none_or(|m| m.is_null()) {
                        out["messages"] = json!([{"role": "system", "content": prefix}]);
                        applied.push("system_prompt_prefix".into());
                    } else if let Some(messages) = out["messages"].as_array_mut() {
                        let already = messages.first().is_some_and(|m| {
                            m["role"] == "system"
                                && m["content"].as_str().is_some_and(|c| c.starts_with(prefix.as_str()))
                        });
                        if !already {
                            messages.insert(0, json!({"role": "system", "content": prefix}));
                            applied.push("system_prompt_prefix".into());
                        }
                    } else {
                        return Err("messages must be an array".into());
                    }
                }
                _ => {}
            }
        }
        if protocol != "embeddings" {
            // Only police a field when policy touches it; with no
            // default/cap the value passes through for downstream
            // validation. With policy, a malformed value must not be
            // silently masked by the default or slip past the cap,
            // and a default never exceeds its own cap.
            if self.default_temperature.is_some() || self.temperature_cap.is_some() {
                match out.get("temperature") {
                    None | Some(Value::Null) => {
                        if let Some(default) = self.default_temperature {
                            let value = self.temperature_cap.map_or(default, |cap| default.min(cap));
                            out["temperature"] = json!(value);
                            applied.push("default_temperature".into());
                        }
                    }
                    Some(v) => {
                        let current = v.as_f64().filter(|t| t.is_finite() && *t >= 0.0)
                            .ok_or("temperature must be a non-negative number")?;
                        if let Some(cap) = self.temperature_cap.filter(|cap| *cap <= 2.0) {
                            // Operator cap clamps, as before; a cap at
                            // or below 2 also keeps the value inside
                            // the provider range.
                            if current > cap {
                                out["temperature"] = json!(cap);
                                applied.push("temperature_cap".into());
                            }
                        } else if current > 2.0 {
                            // No rescuing cap (none set, or a hand-built
                            // cap above 2 the value sits under): reject
                            // above the provider range, matching
                            // validate.rs and the patch validation.
                            return Err("temperature must be within 0..=2".into());
                        }
                    }
                }
            }
            let tokens_field = if protocol == "responses" { "max_output_tokens" } else { "max_tokens" };
            if self.default_max_tokens.is_some() || self.max_tokens_cap.is_some() {
                match out.get(tokens_field) {
                    None | Some(Value::Null) => {
                        if let Some(default) = self.default_max_tokens {
                            let value = self.max_tokens_cap.map_or(default, |cap| default.min(cap));
                            out[tokens_field] = json!(value);
                            applied.push("default_max_tokens".into());
                        }
                    }
                    Some(v) => {
                        let current = v.as_u64().or_else(|| {
                            v.as_f64()
                                .filter(|t| t.is_finite() && t.fract() == 0.0 && *t >= 1.0 && *t <= 1e15)
                                .map(|t| t as u64)
                        }).filter(|t| *t >= 1)
                            .ok_or("max_tokens must be a positive integer")?;
                        if let Some(cap) = self.max_tokens_cap {
                            if current > cap {
                                out[tokens_field] = json!(cap);
                                applied.push("max_tokens_cap".into());
                            }
                        }
                    }
                }
            }
        }
        Ok((out, applied))
    }
}

/// Glob match (case-insensitive): `*` anywhere in the pattern
/// matches any run of characters, including none — so `exact`,
/// `prefix*`, `*suffix`, `*contains*` and middle/multiple-star
/// forms like `gpt-*-turbo` or `*-4-*` all work.
pub fn pattern_match(pattern: &str, value: &str) -> bool {
    let p: Vec<char> = pattern.trim().to_lowercase().chars().collect();
    let v: Vec<char> = value.trim().to_lowercase().chars().collect();
    // Classic two-pointer wildcard match with backtracking to the
    // most recent `*`.
    let (mut pi, mut vi) = (0usize, 0usize);
    let (mut star, mut star_vi) = (None::<usize>, 0usize);
    while vi < v.len() {
        if pi < p.len() && p[pi] == v[vi] {
            pi += 1;
            vi += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            star_vi = vi;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            star_vi += 1;
            vi = star_vi;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

// ---------------------------------------------------------------------
// Option inventory catalog
// ---------------------------------------------------------------------

fn entry(category: &str, name: &str, kind: &str, default: &str, mutable: bool, description: &str) -> Value {
    json!({
        "category": category, "name": name, "kind": kind,
        "default": default, "mutable_at_runtime": mutable,
        "description": description,
    })
}

/// Counted inventory of the gateway option surfaces. `preset_count`
/// is the live provider-preset catalog size; every other entry maps
/// to a real env var, route, builder, header, strategy, kind or
/// protocol bridge in this crate.
pub fn inventory(preset_count: usize) -> Value {
    let mut rows: Vec<Value> = Vec::new();
    // Runtime policy options (wave 20, admin-mutable).
    for (name, default, desc) in [
        ("model_aliases", "{}", "Alias model names to real models (chain <= 4)"),
        ("blocked_models", "[]", "Blocked model patterns (glob, * anywhere)"),
        ("deny_phrases", "[]", "Request deny phrases (guardrail supplement)"),
        ("system_prompt_prefix", "null", "System prompt prefix for chat/messages/responses"),
        ("default_temperature", "null", "Temperature when the client omits it"),
        ("temperature_cap", "null", "Maximum client temperature"),
        ("default_max_tokens", "null", "Max tokens when the client omits it"),
        ("max_tokens_cap", "null", "Maximum client max_tokens"),
        ("global_rpm", "null", "Global data-plane requests-per-minute cap"),
        ("maintenance", "false", "Maintenance mode: data plane 503, admin/health stay up"),
        ("maintenance_message", "null", "Maintenance response message"),
        ("default_cache_control", "null", "Default exact-cache control when client sends none"),
        ("response_headers", "{}", "Extra response headers on data-plane replies"),
    ] {
        rows.push(entry("runtime_policy", name, "admin", default, true, desc));
    }
    // Routing policies.
    for (name, desc) in [
        ("strict_priority", "Lowest priority tier first"),
        ("weighted", "Weighted-random by candidate weight"),
        ("p2c_peak_ewma", "Power-of-two-choices on peak EWMA x in-flight"),
        ("least_busy", "Fewest in-flight requests"),
        ("cost_aware", "Cheapest known cost first, unknown never free"),
        ("session_affinity", "Sticky provider per hashed session key with failover rebind"),
        ("hedging", "Opt-in hedged attempts with commit-point streaming"),
        ("circuit_breaker", "Closed/degraded/open/half-open with recovery probes"),
        ("credential_pools", "Per-provider key pools with rotation and cooldowns"),
        ("failover", "Pre-commit retry/failover across candidates"),
        ("route_preview", "Explainable ranked candidates without an upstream call"),
        ("declarative_routing", "Model-to-provider candidate config (UNIFIED_GATEWAY_ROUTING_JSON)"),
    ] {
        rows.push(entry("routing", name, "builder/env/admin", "-", false, desc));
    }
    // Provider kinds.
    for kind in ["openai", "openai-responses", "anthropic", "gemini", "azure-openai",
                 "ollama", "bedrock", "vertex", "opencode-console", "opencode-go",
                 "echo", "website"] {
        rows.push(entry("provider_kinds", kind, "config", "-", false,
                        "Native upstream adapter kind"));
    }
    rows.push(entry("provider_presets", "preset_catalog", "admin",
                    &format!("{preset_count} presets"), false,
                    "Provider preset catalog with honest per-row status"));
    // Protocol bridges (ingress dialects).
    for (name, desc) in [
        ("openai_chat", "POST /v1/chat/completions"),
        ("anthropic_messages", "POST /v1/messages + count_tokens"),
        ("openai_responses", "POST /v1/responses"),
        ("gemini_generate", "POST /v1beta/models/{model}:generateContent"),
        ("embeddings", "POST /v1/embeddings (multi-kind)"),
        ("media_passthrough", "rerank/images/audio/moderations/completions raw passthrough"),
        ("models_list", "GET /v1/models + /v1/models/{id} (virtual-key filtered)"),
        ("capabilities", "GET /v1/capabilities discovery document"),
        ("alias_tolerance", "Trailing-slash and no-/v1 alias tolerance"),
        ("streaming_translation", "Cross-dialect SSE translation with exactly-once terminal"),
        ("tool_translation", "Tool calls/results across all dialect pairs"),
    ] {
        rows.push(entry("protocol_bridges", name, "route", "-", false, desc));
    }
    // Guardrails / cache / quotas.
    for (cat, name, desc) in [
        ("guardrails", "pii_action", "PII finding action: mask/block/log/off"),
        ("guardrails", "secret_action", "Secret finding action"),
        ("guardrails", "injection_action", "Prompt-injection heuristic action"),
        ("guardrails", "denied_phrase_action", "Deny-phrase action"),
        ("guardrails", "deny_phrases", "Operator deny phrases (config JSON)"),
        ("guardrails", "allow_phrases", "Allow phrases suppressing injection findings"),
        ("guardrails", "max_scan_bytes", "Guardrail scan cap"),
        ("cache", "enabled", "Exact response cache (opt-in)"),
        ("cache", "ttl_secs", "Cache entry TTL"),
        ("cache", "max_entries", "Cache entry cap"),
        ("cache", "max_bytes", "Cache byte cap"),
        ("cache", "max_entry_bytes", "Per-entry byte cap"),
        ("cache", "flight_wait", "Singleflight follower wait"),
        ("cache", "cache_control_header", "Per-request cache control header"),
        ("quotas", "per_key_rate", "Per-virtual-key rate bucket"),
        ("quotas", "per_provider_rate", "Per-provider rate bucket"),
        ("quotas", "per_key_quota", "Per-key hourly request/token quota"),
        ("quotas", "per_provider_quota", "Per-provider hourly quota"),
        ("quotas", "virtual_key_budgets", "Spend budgets with ledger settle"),
        ("quotas", "price_book", "Ledger price map for budget estimates"),
        ("quotas", "admission_bounds", "Bounded admission / body / framing limits"),
    ] {
        rows.push(entry(cat, name, "builder/env", "-", false, desc));
    }
    // Observability + admin + security + deployment surfaces.
    for (cat, name, kind, desc) in [
        ("observability", "prometheus_metrics", "route", "GET /metrics histograms + counters"),
        ("observability", "otlp_push", "env/admin", "OTLP metrics+traces push exporter"),
        ("observability", "traceparent", "header", "W3C trace propagation + span ring"),
        ("observability", "request_inspector", "admin", "Bounded per-request inspector ring"),
        ("observability", "events_sse", "admin", "SSE operator event stream"),
        ("observability", "grafana_dashboard", "admin", "Grafana dashboard JSON"),
        ("observability", "prometheus_alerts", "admin", "Prometheus alert rules"),
        ("observability", "audit_chain", "admin", "Hash-chained admin audit"),
        ("observability", "bug_monitor", "env", "Secret-free bug monitor JSONL (core)"),
        ("admin", "provider_crud", "admin", "Provider row create/update/delete overlay"),
        ("admin", "provider_discover_probe", "admin", "Model discovery + connection probe"),
        ("admin", "settings_patch", "admin", "Validated runtime settings patch"),
        ("admin", "config_validate_diff", "admin", "Config validate/dry-run/diff"),
        ("admin", "backup_restore", "admin", "Checksummed secret-free backup/restore"),
        ("admin", "drain", "admin", "Drain/readiness control"),
        ("admin", "ha_export_import", "admin", "Peer HA state merge"),
        ("admin", "virtual_keys_crud", "admin", "Virtual key CRUD/rotate/revoke/teams"),
        ("admin", "options_inventory", "admin", "This counted option inventory"),
        ("admin", "transform_preview", "admin", "Preview runtime transforms on a sample body"),
        ("security", "admin_token", "env", "Admin token gate (fail closed)"),
        ("security", "oidc_sso", "env", "OIDC SSO sessions + roles"),
        ("security", "csrf", "header", "Double-submit CSRF for cookie mutations"),
        ("security", "egress_policy", "env/admin", "Egress allow-list + private/loopback denial"),
        ("security", "dns_pinning", "env", "Resolved-address validation + dial pinning"),
        ("security", "proxy_per_provider", "env/admin", "HTTP/CONNECT/SOCKS5 proxies + NO_PROXY"),
        ("security", "custom_headers", "env/admin", "Per-provider custom/header-from-env/path-prefix"),
        ("security", "tls_mtls", "config", "TLS/mTLS listener with cert reload"),
        ("deployment", "docker_compose_systemd_helm", "admin", "Rendered deployment bundle + validation"),
        ("deployment", "healthcheck_cli", "cli", "gateway-serve --healthcheck"),
        ("deployment", "bind_address", "env", "GATEWAY_BIND listen address"),
    ] {
        rows.push(entry(cat, name, kind, "-", kind.contains("admin"), desc));
    }
    // Environment options (real names read by this crate).
    for name in [
        "UNIFIED_GATEWAY_ADMIN_TOKEN", "UNIFIED_GATEWAY_REQUIRE_VIRTUAL_KEY",
        "UNIFIED_GATEWAY_VIRTUAL_KEYS_FILE", "UNIFIED_GATEWAY_ROUTING_STRATEGY",
        "UNIFIED_GATEWAY_ROUTING_JSON", "UNIFIED_GATEWAY_HEDGE",
        "UNIFIED_GATEWAY_HEDGE_DELAY_MS", "UNIFIED_GATEWAY_HEDGE_MAX_ATTEMPTS",
        "UNIFIED_GATEWAY_CACHE", "UNIFIED_GATEWAY_CACHE_TTL_SECS",
        "UNIFIED_GATEWAY_GUARDRAILS", "UNIFIED_GATEWAY_GUARDRAILS_JSON",
        "UNIFIED_GATEWAY_PROXY", "UNIFIED_GATEWAY_NO_PROXY",
        "UNIFIED_GATEWAY_EGRESS_ALLOW_HOSTS", "UNIFIED_GATEWAY_EGRESS_DENY_PRIVATE",
        "UNIFIED_GATEWAY_EGRESS_DENY_LOOPBACK", "UNIFIED_GATEWAY_DNS_PIN",
        "UNIFIED_GATEWAY_SESSION_AFFINITY_TTL_MS", "UNIFIED_GATEWAY_INSTANCE_ID",
        "UNIFIED_GATEWAY_PROVIDER_HEADERS_JSON", "UNIFIED_GATEWAY_PROVIDER_HEADER_ENV_JSON",
        "UNIFIED_GATEWAY_EMBEDDING_UPSTREAM", "UNIFIED_GATEWAY_EMBEDDING_MODEL",
        "UNIFIED_GATEWAY_EMBEDDING_MODELS", "UNIFIED_GATEWAY_EMBEDDING_KIND",
        "UNIFIED_GATEWAY_EMBEDDING_API_KEY_ENV", "UNIFIED_AZURE_API_VERSION",
        "UNIFIED_BEDROCK_ACCESS_KEY_ID", "UNIFIED_BEDROCK_REGION",
        "UNIFIED_VERTEX_PROJECT", "UNIFIED_VERTEX_LOCATION",
        "UNIFIED_VERTEX_ACCESS_TOKEN", "UNIFIED_VERTEX_SERVICE_ACCOUNT_JSON",
        "UNIFIED_GATEWAY_OIDC_ISSUER", "UNIFIED_GATEWAY_OIDC_CLIENT_ID",
        "UNIFIED_GATEWAY_OIDC_CLIENT_SECRET_ENV", "UNIFIED_GATEWAY_OIDC_REDIRECT_URI",
        "UNIFIED_GATEWAY_OIDC_SCOPES", "UNIFIED_GATEWAY_OIDC_ALLOWED_EMAILS",
        "UNIFIED_GATEWAY_OIDC_ALLOWED_DOMAINS", "UNIFIED_GATEWAY_OIDC_ALLOWED_GROUPS",
        "UNIFIED_GATEWAY_OIDC_VIEWER_GROUPS", "UNIFIED_GATEWAY_OIDC_SESSION_TTL_MS",
        "UNIFIED_GATEWAY_OTLP_ENDPOINT", "UNIFIED_GATEWAY_OTLP_HEADERS_ENV",
        "UNIFIED_GATEWAY_OTLP_INTERVAL_MS", "UNIFIED_GATEWAY_OTLP_TIMEOUT_MS",
        "OTEL_EXPORTER_OTLP_ENDPOINT", "GATEWAY_PORT", "GATEWAY_BIND",
        "GATEWAY_RATE_BURST", "GATEWAY_RATE_PER_SEC",
        "GATEWAY_QUOTA_REQUESTS", "GATEWAY_QUOTA_TOKENS",
        "UNIFIED_PRICES_FILE", "UNIFIED_USAGE_FILE",
    ] {
        rows.push(entry("environment", name, "env", "-", false,
                        "Environment variable read at startup/call time"));
    }
    let mut by_category: HashMap<String, usize> = HashMap::new();
    for row in &rows {
        *by_category.entry(row["category"].as_str().unwrap_or("").to_string()).or_default() += 1;
    }
    json!({
        "count": rows.len(),
        "preset_count": preset_count,
        "by_category": by_category,
        "options": rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inventory_is_counted_and_categorized() {
        let inv = inventory(50);
        let count = inv["count"].as_u64().unwrap() as usize;
        assert_eq!(count, inv["options"].as_array().unwrap().len());
        assert_eq!(count, 157, "inventory count drifted: {count}");
        for cat in ["runtime_policy", "routing", "guardrails", "cache", "quotas",
                    "observability", "provider_presets", "protocol_bridges", "admin",
                    "environment"] {
            assert!(inv["by_category"][cat].as_u64().unwrap_or(0) > 0, "{cat}");
        }
    }

    #[test]
    fn transforms_alias_clamp_prefix_and_block() {
        let mut opts = RuntimeOptions::default();
        opts.apply_patch(&json!({
            "model_aliases": {"fast": "m-1"},
            "blocked_models": ["bad-*"],
            "system_prompt_prefix": "Be brief.",
            "temperature_cap": 0.5,
            "default_max_tokens": 256,
        })).unwrap();
        let (body, applied) = opts.apply_body("openai", &json!({
            "model": "fast", "temperature": 1.5,
            "messages": [{"role": "user", "content": "hi"}],
        })).unwrap();
        assert_eq!(body["model"], "m-1");
        assert_eq!(body["temperature"], 0.5);
        assert_eq!(body["max_tokens"], 256);
        assert_eq!(body["messages"][0]["role"], "system");
        assert!(applied.len() >= 4);
        assert!(opts.apply_body("openai", &json!({"model": "bad-x", "messages": []})).is_err());
        assert!(opts.apply_patch(&json!({"nope": 1})).is_err());
        assert!(opts.apply_patch(&json!({"temperature_cap": 9})).is_err());
    }

    #[test]
    fn blocked_model_glob_star_anywhere() {
        // Middle / multiple stars are wildcards, not literals.
        assert!(pattern_match("gpt-*-turbo", "gpt-4-turbo"));
        assert!(pattern_match("gpt-*-turbo", "gpt--turbo"));
        assert!(!pattern_match("gpt-*-turbo", "gpt-4"));
        assert!(!pattern_match("gpt-*-turbo", "gpt-4-turbo-x"));
        assert!(pattern_match("*-4-*", "gpt-4-turbo"));
        assert!(pattern_match("a*b*c", "aXbYc"));
        assert!(!pattern_match("a*b*c", "acb"));
        assert!(pattern_match("*a*a*b", "aaab"));
        assert!(!pattern_match("*a*a*b", "aaa"));
        assert!(pattern_match("*", "anything"));
        // Pre-existing forms keep working, case-insensitively.
        assert!(pattern_match("bad-*", "BAD-x"));
        assert!(pattern_match("*-turbo", "gpt-turbo"));
        assert!(pattern_match("*mid*", "a-mid-b"));
        assert!(pattern_match("exact", "EXACT"));
        assert!(!pattern_match("exact", "exactly"));
        // End to end through the blocked-model policy.
        let mut opts = RuntimeOptions::default();
        opts.apply_patch(&json!({"blocked_models": ["gpt-*-turbo"]})).unwrap();
        assert!(opts.apply_body("openai",
            &json!({"model": "gpt-4-turbo", "messages": []})).is_err());
        assert!(opts.apply_body("openai",
            &json!({"model": "gpt-4", "messages": []})).is_ok());
    }

    #[test]
    fn deny_phrase_spanning_two_fields() {
        let mut opts = RuntimeOptions::default();
        opts.apply_patch(&json!({"deny_phrases": ["internal codename"]})).unwrap();
        // Split across two message contents (role values intervene in
        // raw traversal and must not break the match).
        assert!(opts.apply_body("openai", &json!({"model": "m", "messages": [
            {"role": "user", "content": "internal"},
            {"role": "user", "content": "codename"},
        ]})).is_err());
        // Split mid-word across content parts (raw concatenation).
        assert!(opts.apply_body("openai", &json!({"model": "m", "messages": [
            {"role": "user", "content": [
                {"type": "text", "text": "internal code"},
                {"type": "text", "text": "name"},
            ]},
        ]})).is_err());
        // Split across system prompt and message content.
        assert!(opts.apply_body("anthropic", &json!({"model": "m",
            "system": "internal",
            "messages": [{"role": "user", "content": "codename"}],
        })).is_err());
        // Trailing-space half still matches.
        assert!(opts.apply_body("openai", &json!({"model": "m", "messages": [
            {"role": "user", "content": "internal "},
            {"role": "user", "content": "codename"},
        ]})).is_err());
        // No false positive when other content intervenes, when the
        // halves are in reverse order, or across a structural field.
        assert!(opts.apply_body("openai", &json!({"model": "m", "messages": [
            {"role": "user", "content": "internal"},
            {"role": "user", "content": "unrelated"},
            {"role": "user", "content": "codename"},
        ]})).is_ok());
        assert!(opts.apply_body("openai", &json!({"model": "m", "messages": [
            {"role": "user", "content": "codename"},
            {"role": "user", "content": "internal"},
        ]})).is_ok());
        let mut role_opts = RuntimeOptions::default();
        role_opts.apply_patch(&json!({"deny_phrases": ["user hello"]})).unwrap();
        assert!(role_opts.apply_body("openai", &json!({"model": "m", "messages": [
            {"role": "user", "content": "hello"},
        ]})).is_ok());
    }

    #[test]
    fn client_temperature_above_two_never_passes() {
        // Default set, no cap: >2 is rejected, as in validate.rs and
        // in the options patch validation (0..=2).
        let mut opts = RuntimeOptions::default();
        opts.apply_patch(&json!({"default_temperature": 0.2})).unwrap();
        assert!(opts.apply_body("openai", &json!({"model": "m", "messages": [],
            "temperature": 2.5})).is_err());
        let (body, _) = opts.apply_body("openai", &json!({"model": "m",
            "messages": [], "temperature": 2.0})).unwrap();
        assert_eq!(body["temperature"], 2.0);
        // Hand-built cap above 2: a value under that cap but above 2
        // is still rejected.
        let mut legacy = RuntimeOptions::default();
        legacy.temperature_cap = Some(3.0);
        assert!(legacy.apply_body("openai", &json!({"model": "m", "messages": [],
            "temperature": 2.5})).is_err());
        // An operator cap at or below 2 still clamps as before.
        let mut capped = RuntimeOptions::default();
        capped.apply_patch(&json!({"temperature_cap": 0.5})).unwrap();
        let (body, applied) = capped.apply_body("openai", &json!({"model": "m",
            "messages": [], "temperature": 2.5})).unwrap();
        assert_eq!(body["temperature"], 0.5);
        assert!(applied.iter().any(|a| a == "temperature_cap"));
    }
}
