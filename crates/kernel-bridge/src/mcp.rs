//! MCP / JSON-RPC 2.0 protocol types and dispatcher.
//!
//! This is the wire shape a separate-process Living Kernel (or any MCP
//! client) uses to talk to a [`KernelHost`]: `initialize`, `ping`,
//! `tools/list`, `tools/call`, plus notifications. Types are plain
//! serde data; transport (stdio lines, socket, HTTP) is the embedder's
//! choice and deliberately not baked in.

use crate::capability::{negotiate, Capability, CapabilityRequest};
use crate::host::KernelHost;
use crate::traits::CallContext;
use crate::types::ToolCall;
use crate::version::API_VERSION;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// MCP protocol revision this bridge speaks.
pub const MCP_PROTOCOL_VERSION: &str = "2025-03-26";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RequestId {
    Number(i64),
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JsonRpcRequest {
    pub jsonrpc: String,
    /// Absent => notification (no response is sent).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<RequestId>,
    pub method: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

impl JsonRpcRequest {
    pub fn is_notification(&self) -> bool {
        self.id.is_none()
    }
    pub fn parse(text: &str) -> Result<Self, JsonRpcError> {
        let req: Self = serde_json::from_str(text)
            .map_err(|e| JsonRpcError::new(-32700, format!("parse error: {e}")))?;
        if req.jsonrpc != "2.0" {
            return Err(JsonRpcError::new(-32600, "jsonrpc must be \"2.0\""));
        }
        if req.method.is_empty() {
            return Err(JsonRpcError::new(-32600, "method must not be empty"));
        }
        Ok(req)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JsonRpcError {
    pub code: i64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}
impl JsonRpcError {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self { code, message: message.into(), data: None }
    }
    pub fn method_not_found(method: &str) -> Self {
        Self::new(-32601, format!("method not found: {method}"))
    }
    pub fn invalid_params(message: impl Into<String>) -> Self {
        Self::new(-32602, message)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: String,
    pub id: RequestId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcError>,
}
impl JsonRpcResponse {
    pub fn ok(id: RequestId, result: Value) -> Self {
        Self { jsonrpc: "2.0".into(), id, result: Some(result), error: None }
    }
    pub fn err(id: RequestId, error: JsonRpcError) -> Self {
        Self { jsonrpc: "2.0".into(), id, result: None, error: Some(error) }
    }
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".into())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeParams {
    pub protocol_version: String,
    #[serde(default)]
    pub capabilities: Value,
    #[serde(default)]
    pub client_info: Value,
    /// Bridge-specific extension: capabilities the client requires.
    /// Unknown to plain MCP clients, which simply omit it.
    #[serde(default)]
    pub required_capabilities: Vec<Capability>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeResult {
    pub protocol_version: String,
    pub capabilities: Value,
    pub server_info: Value,
    /// Bridge API version, e.g. `"v1.0"`.
    pub bridge_api: String,
    pub granted_capabilities: Vec<Capability>,
    pub missing_optional_capabilities: Vec<Capability>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolsCallParams {
    pub name: String,
    #[serde(default)]
    pub arguments: Value,
}

/// Dispatch one request against a host. Returns `None` for
/// notifications. Tool-level failures are MCP results with
/// `isError: true`, not JSON-RPC errors, matching MCP convention.
pub fn dispatch(
    host: &mut KernelHost,
    request: &JsonRpcRequest,
    ctx: &mut dyn CallContext,
) -> Option<JsonRpcResponse> {
    let id = request.id.clone()?;
    // Requests built directly (not via JsonRpcRequest::parse) must get
    // the same envelope validation; dispatch is the trust boundary.
    if request.jsonrpc != "2.0" || request.method.trim().is_empty() {
        return Some(JsonRpcResponse::err(
            id,
            JsonRpcError::new(-32600, "invalid request: jsonrpc must be \"2.0\" and method must not be empty"),
        ));
    }
    let result = match request.method.as_str() {
        "initialize" => initialize(host, request.params.clone()),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({
            "tools": host.tools().iter().map(|t| json!({
                "name": t.name,
                "description": t.description,
                "inputSchema": t.input_schema,
                "annotations": {"section": t.section.as_str(),
                                "sideEffecting": t.side_effecting},
            })).collect::<Vec<_>>()
        })),
        "tools/call" => tools_call(host, request.params.clone(), ctx),
        other => Err(JsonRpcError::method_not_found(other)),
    };
    Some(match result {
        Ok(value) => JsonRpcResponse::ok(id, value),
        Err(e) => JsonRpcResponse::err(id, e),
    })
}

fn initialize(host: &KernelHost, params: Option<Value>) -> Result<Value, JsonRpcError> {
    let params: InitializeParams = serde_json::from_value(params.unwrap_or_else(|| json!({})))
        .map_err(|e| JsonRpcError::invalid_params(format!("initialize params: {e}")))?;
    let offer = host.offer();
    let negotiated = negotiate(
        &offer,
        &CapabilityRequest {
            api: API_VERSION,
            required: params.required_capabilities.iter().cloned().collect(),
            optional: Default::default(),
        },
    )
    .map_err(|e| JsonRpcError { code: -32000, message: e.message, data: Some(json!({"code": e.code})) })?;
    let result = InitializeResult {
        protocol_version: MCP_PROTOCOL_VERSION.into(),
        capabilities: json!({"tools": {"listChanged": false}}),
        server_info: json!({"name": "ali-studio-kernel-bridge", "version": "0.1"}),
        bridge_api: API_VERSION.to_string(),
        granted_capabilities: negotiated.granted.into_iter().collect(),
        missing_optional_capabilities: negotiated.missing_optional.into_iter().collect(),
    };
    serde_json::to_value(result).map_err(|e| JsonRpcError::new(-32603, e.to_string()))
}

fn tools_call(
    host: &mut KernelHost,
    params: Option<Value>,
    ctx: &mut dyn CallContext,
) -> Result<Value, JsonRpcError> {
    let params: ToolsCallParams = serde_json::from_value(params.unwrap_or_else(|| json!({})))
        .map_err(|e| JsonRpcError::invalid_params(format!("tools/call params: {e}")))?;
    if params.name.trim().is_empty() {
        return Err(JsonRpcError::invalid_params("tools/call name must not be empty"));
    }
    // MCP arguments is an object (absent/null means no arguments); an
    // array or scalar would reach the tool as a shape it never declared.
    if !params.arguments.is_object() && !params.arguments.is_null() {
        return Err(JsonRpcError::invalid_params("tools/call arguments must be an object"));
    }
    let call = ToolCall { name: params.name, arguments: params.arguments, call_id: None };
    match host.call_tool(&call, ctx) {
        Ok(result) if result.ok => Ok(json!({
            "content": [{"type": "text", "text": result.content.to_string()}],
            "structuredContent": result.content,
            "isError": false,
        })),
        Ok(result) => Ok(json!({
            "content": [{"type": "text",
                          "text": result.error.unwrap_or_else(|| "tool failed".into())}],
            "isError": true,
        })),
        // Unknown tool / host not running: still a tool-level result so
        // an agent can see and recover, with the stable code attached.
        Err(e) => Ok(json!({
            "content": [{"type": "text", "text": e.message}],
            "isError": true,
            "code": e.code,
        })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::traits::CollectingContext;

    #[test]
    fn dispatch_validates_envelope_and_arguments() {
        let mut host = KernelHost::new();
        // Built directly, bypassing parse(): wrong jsonrpc version.
        let req = JsonRpcRequest {
            jsonrpc: "1.0".into(),
            id: Some(RequestId::Number(1)),
            method: "ping".into(),
            params: None,
        };
        assert_eq!(dispatch(&mut host, &req, &mut CollectingContext::default()).unwrap().error.unwrap().code, -32600);
        // Non-object arguments are invalid params, not a tool call.
        let req = JsonRpcRequest::parse(
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"x","arguments":[1,2]}}"#,
        )
        .unwrap();
        assert_eq!(dispatch(&mut host, &req, &mut CollectingContext::default()).unwrap().error.unwrap().code, -32602);
    }
}
