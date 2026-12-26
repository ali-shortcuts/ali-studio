//! MCP-shaped tool descriptors for the ops primitives (descriptor only;
//! transport/dispatch belongs to kernel-bridge's MCP module). Names are
//! namespaced `ops.*` so a capability broker can gate them.

pub fn tool_descriptors() -> serde_json::Value {
    let tool = |name: &str, desc: &str, props: serde_json::Value| {
        let required: Vec<String> = props.as_object()
            .map(|o| o.keys().cloned().collect()).unwrap_or_default();
        serde_json::json!({
        "name": name, "description": desc,
        "inputSchema": { "type": "object", "properties": props,
                         "required": required, "additionalProperties": false } })
    };
    serde_json::json!({ "tools": [
        tool("ops.secret_scan", "Scan text for secret-shaped values; returns redacted findings only.",
             serde_json::json!({"text": {"type": "string"}})),
        tool("ops.inventory", "Parse a dependency manifest into components with licence classes and purls.",
             serde_json::json!({"manifest_kind": {"type": "string", "enum": ["cargo","npm","pypi","go"]}, "text": {"type": "string"}})),
        tool("ops.eval_score", "Score rubric axes with anti-reward-hacking hard gates.",
             serde_json::json!({"axes": {"type": "array"}})),
        tool("ops.sandbox_check", "Deny-by-default allow/ask/deny check for a proposed agent action.",
             serde_json::json!({"action": {"type": "object"}})),
        tool("ops.trajectory_verify", "Verify a hash-chained JSONL trajectory and diff a replay.",
             serde_json::json!({"jsonl": {"type": "string"}})),
    ]})
}

#[cfg(test)]
mod tests {
    #[test] fn descriptors_namespaced() {
        let v = super::tool_descriptors();
        let tools = v["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 5);
        assert!(tools.iter().all(|t| t["name"].as_str().unwrap().starts_with("ops.")));
    }
}
