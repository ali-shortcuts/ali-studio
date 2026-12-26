//! Serializable descriptors and payloads shared by every trait.
//! Everything here is plain data (serde) so it can cross a process,
//! MCP, or future kernel boundary unchanged.

use crate::capability::Capability;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Stable identifier of a section, e.g. `media`, `telegram`, `news`.
/// Free-form (validated like a capability segment) so future sections
/// need no enum change here; the `unified-core` feature maps the
/// existing `Section` enum onto this.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SectionId(pub String);

impl SectionId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
    pub fn is_valid(&self) -> bool {
        // Same segment rule as capabilities, so `section.<id>` is
        // always a valid capability: start/end alphanumeric, so "-",
        // "_" and "-media" are not section ids.
        let bytes = self.0.as_bytes();
        !bytes.is_empty()
            && bytes.len() <= 64
            && bytes[0].is_ascii_alphanumeric()
            && bytes[bytes.len() - 1].is_ascii_alphanumeric()
            && bytes
                .iter()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-' || *b == b'_')
    }
}
impl From<&str> for SectionId {
    fn from(s: &str) -> Self {
        Self(s.to_string())
    }
}
impl std::fmt::Display for SectionId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SectionDescriptor {
    pub id: SectionId,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub capabilities: BTreeSet<Capability>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolDescriptor {
    pub name: String,
    pub section: SectionId,
    #[serde(default)]
    pub description: String,
    /// JSON Schema object describing the arguments.
    pub input_schema: serde_json::Value,
    /// True when calling the tool can change state outside the process
    /// (write files, send messages, ...). Hosts use this for approval
    /// and audit policy; it must be honest.
    #[serde(default)]
    pub side_effecting: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub name: String,
    #[serde(default)]
    pub arguments: serde_json::Value,
    /// Correlation id supplied by the caller (agent turn, MCP request).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolResult {
    pub ok: bool,
    #[serde(default)]
    pub content: serde_json::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl ToolResult {
    pub fn ok(content: serde_json::Value) -> Self {
        Self { ok: true, content, error: None }
    }
    pub fn err(message: impl Into<String>) -> Self {
        Self { ok: false, content: serde_json::Value::Null, error: Some(message.into()) }
    }
}

// ---------------------------------------------------------------- agent

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentDescriptor {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub capabilities: BTreeSet<Capability>,
    /// Sections this agent may drive; empty means "host decides".
    #[serde(default)]
    pub sections: BTreeSet<SectionId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentRequest {
    pub goal: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Hard step budget; the agent must stop and report, not overrun.
    #[serde(default = "default_max_steps")]
    pub max_steps: u32,
    #[serde(default)]
    pub context: serde_json::Value,
}
fn default_max_steps() -> u32 {
    32
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AgentStatus {
    Completed,
    NeedsInput,
    BudgetExhausted,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentResponse {
    pub status: AgentStatus,
    #[serde(default)]
    pub summary: String,
    pub steps_used: u32,
    #[serde(default)]
    pub output: serde_json::Value,
}

// ---------------------------------------------------------------- memory

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryRecord {
    pub id: String,
    /// Namespace, usually a section id or `agent`.
    pub namespace: String,
    pub text: String,
    #[serde(default)]
    pub tags: BTreeSet<String>,
    /// Unix milliseconds; 0 when the writer does not track time.
    #[serde(default)]
    pub created_ms: u128,
    #[serde(default)]
    pub metadata: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryQuery {
    pub namespace: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub tags: BTreeSet<String>,
    #[serde(default = "default_limit")]
    pub limit: usize,
}
fn default_limit() -> usize {
    20
}

// ---------------------------------------------------------------- monitor / events

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Severity {
    Info,
    Warning,
    Error,
    Critical,
}

/// One monitor observation. Mirrors the spirit of unified-core's bug
/// monitor (stable cause codes, no free-text-only failures) without
/// depending on it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MonitorEvent {
    pub section: SectionId,
    pub operation: String,
    pub severity: Severity,
    /// Stable machine-readable cause code, e.g. `TOOL_TIMEOUT`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause_code: Option<String>,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub at_ms: u128,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KernelEvent {
    /// Namespaced topic, e.g. `section.media.job-done`.
    pub topic: String,
    pub section: SectionId,
    #[serde(default)]
    pub payload: serde_json::Value,
    #[serde(default)]
    pub at_ms: u128,
}
