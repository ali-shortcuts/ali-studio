//! End-to-end agent loop (Matrix role), native Rust, std + serde only.
//!
//! Pipeline: task DAG (plan steps with dependencies) -> model call through
//! a [`ModelProvider`] trait -> tool-call handling through a
//! [`ToolRegistry`] trait -> verifier gate ([`crate::assurance::verify_layers`])
//! -> checkpoint/resume mid-loop -> final result with an evidence trail.
//!
//! Guarantees:
//! - **Bounded**: total model calls, repairs per step, tool rounds per
//!   step, and provider retries are all capped by [`AgentLoopConfig`];
//!   there is no path that loops forever.
//! - **Cancellation**: a [`CancellationToken`] is checked before every
//!   model call, tool dispatch, and step; a cancelled run checkpoints
//!   and can be resumed.
//! - **Exactly-once tool dispatch per step id + tool-call id**: before a
//!   tool runs, a dispatch *intent* is written to the checkpoint (when
//!   one is configured); after it runs, the result is recorded. A repeat
//!   of the same call id — in a repair attempt or after a resume —
//!   returns the cached result without re-dispatching. If a crash left
//!   an intent with no result, the outcome is unknown, so on resume the
//!   tool is **not** re-dispatched; the model is told the dispatch
//!   outcome is unknown instead (fail-closed exactly-once).
//! - **Failure/refusal handling**: a provider refusal fails the step
//!   immediately (never retried); transient provider errors retry a
//!   bounded number of times; a failed step blocks its dependents
//!   (fail-closed, matching [`crate::Dag`]) while independent steps
//!   still run. Failed steps are checkpointed and not silently retried
//!   on resume.
//! - **Verifier gate**: a step's final text must pass the multi-layer
//!   assurance verifier against the step's criteria. Rejection feeds the
//!   failure list back to the model as a bounded repair attempt.
//! - **Evidence trail**: every model call, tool dispatch/cache-hit,
//!   verifier verdict, repair, checkpoint and terminal event is recorded
//!   (secret-redacted, truncated) in [`LoopOutcome::evidence`] and in
//!   the checkpoint.
//! - **Bug monitor**: run/task/model-call/tool-dispatch/verifier-gate
//!   start/finish/fail pairs plus cache-hit, outcome-unknown, blocked
//!   and budget point events go to the one unified bug file via
//!   [`crate::monitor`] (ids/counts/cause codes/fingerprints only —
//!   never prompt, result, tool or error text).
//!
//! Providers: [`MockProvider`] (scripted or closure, for tests) and
//! [`GatewayProvider`] (HTTP client speaking the local gateway's OpenAI
//! shape: `POST {base}/v1/chat/completions` with `messages`/`tools`,
//! parsing `choices[0].message.content` / `tool_calls` / `refusal`).
//! The lean core HTTP client is http:// only; an https:// gateway URL
//! fails honestly instead of silently downgrading.
//!
//! Steps run sequentially in deterministic plan order (dependencies
//! first). Parallel ready-step execution is [`crate::run_dag`]'s job;
//! the agent loop trades parallelism for exactly-once dispatch and a
//! single ordered evidence trail.
//!
//! Human-in-the-loop + budget (research 4.1/4.3, see
//! [`crate::hitl`]): destructive / approval-flagged tools, steps
//! flagged `interrupt_before`, and the opt-in `ask_human` tool pause
//! the run as `LoopStatus::Interrupted` with the question and the
//! exact resume state persisted in the checkpoint;
//! [`resume_agent_loop`] continues with the human's answer. Every
//! model call is charged to a persisted token/cost/time
//! [`BudgetLedger`] (website-model usage estimated and flagged);
//! soft limit warns, hard limit stops resumably.

use crate::assurance::{layer_faults, redact_secrets, verify_with, AssuranceConfig};
use crate::hitl::{
    estimate_usage, timeout_decision, validate_decision, BudgetDimension,
    BudgetEntry, BudgetLedger, BudgetLimits, BudgetReport, CostTable, HumanAnswer,
    HumanDecision, InterruptKind, PendingInterrupt, SharedBudget, SharedBudgetReservation,
    SideEffectClass, TimeoutPolicy, Usage,
};
use crate::monitor::{
    budget_cause, cancelled_cause, classify_failure_text, dependency_blocked_cause,
    outcome_for_cause, point, MonitorOp, MonitorSink,
};
use serde::{Deserialize, Serialize};
use unified_core::bug_monitor::{Cause, EventKind, Outcome};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// Plan
// ---------------------------------------------------------------------------

/// One DAG node of an agent plan.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PlanStep {
    pub id: String,
    pub title: String,
    pub prompt: String,
    #[serde(default)]
    pub depends_on: Vec<String>,
    /// Assurance criteria for the verifier gate, e.g. `contains:done`,
    /// `min_len:10`, `json_key:ok` (see [`crate::assurance`]).
    #[serde(default)]
    pub criteria: Vec<String>,
    /// Static human-in-the-loop interrupt: pause for approval/input
    /// before this step runs (checkpointed, resumable).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interrupt_before: bool,
}

impl PlanStep {
    pub fn new(id: &str, title: &str, prompt: &str) -> Self {
        Self {
            id: id.to_string(),
            title: title.to_string(),
            prompt: prompt.to_string(),
            depends_on: Vec::new(),
            criteria: Vec::new(),
            interrupt_before: false,
        }
    }
    pub fn depends_on(mut self, deps: &[&str]) -> Self {
        self.depends_on = deps.iter().map(|s| s.to_string()).collect();
        self
    }
    pub fn criteria(mut self, criteria: &[&str]) -> Self {
        self.criteria = criteria.iter().map(|s| s.to_string()).collect();
        self
    }
    pub fn interrupt_before(mut self) -> Self {
        self.interrupt_before = true;
        self
    }
}

/// Stable fingerprint of a plan, stored in the checkpoint so a resume
/// against a different plan fails closed instead of mixing state.
pub fn plan_fingerprint(plan: &[PlanStep]) -> String {
    let json = serde_json::to_string(plan).unwrap_or_default();
    // FNV-1a 64-bit; identity check only, not a security hash.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in json.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Plan validation fault with its exact bug-monitor cause code.
pub(crate) struct PlanFault {
    pub code: &'static str,
    pub step_id: Option<String>,
    pub dependency_id: Option<String>,
    pub message: String,
}

fn validate_plan_inner(plan: &[PlanStep]) -> Result<(), PlanFault> {
    if plan.is_empty() {
        return Err(PlanFault {
            code: "PLAN_EMPTY_CONFIG",
            step_id: None,
            dependency_id: None,
            message: "agent loop: empty plan".into(),
        });
    }
    // Validation is speculative: the run records the fault once with
    // its configured sink, so this scratch DAG records nothing.
    let mut dag = crate::Dag { bug_monitor: MonitorSink::Disabled, ..Default::default() };
    for step in plan {
        if step.id.trim().is_empty() {
            return Err(PlanFault {
                code: "PLAN_EMPTY_STEP_ID_CONFIG",
                step_id: None,
                dependency_id: None,
                message: "agent loop: step with empty id".into(),
            });
        }
        dag.add(&step.id, &step.title, step.depends_on.clone()).map_err(|e| PlanFault {
            code: if e.contains("duplicate") {
                "PLAN_DUPLICATE_STEP_ID_CONFIG"
            } else {
                "PLAN_DEPENDENCY_CYCLE_CONFIG"
            },
            step_id: Some(step.id.clone()),
            dependency_id: None,
            message: format!("agent loop: invalid plan: {e}"),
        })?;
    }
    for step in plan {
        // A duplicated dependency double-counts in join arithmetic
        // (AtLeast(2) over [a, a] met by one completion): reject it
        // as the config typo it is.
        let mut deps = BTreeSet::new();
        for dep in &step.depends_on {
            if !deps.insert(dep.as_str()) {
                return Err(PlanFault {
                    code: "PLAN_DUPLICATE_DEPENDENCY_CONFIG",
                    step_id: Some(step.id.clone()),
                    dependency_id: Some(dep.clone()),
                    message: format!(
                        "agent loop: step {} lists dependency {dep} twice",
                        step.id
                    ),
                });
            }
        }
        if let Err(msg) = crate::assurance::validate_criteria(&step.criteria) {
            return Err(PlanFault {
                code: "PLAN_CRITERIA_INVALID_CONFIG",
                step_id: Some(step.id.clone()),
                dependency_id: None,
                message: format!("agent loop: step {}: {msg}", step.id),
            });
        }
        for dep in &step.depends_on {
            if !dag.tasks.contains_key(dep) {
                return Err(PlanFault {
                    code: "PLAN_UNKNOWN_DEPENDENCY_CONFIG",
                    step_id: Some(step.id.clone()),
                    dependency_id: Some(dep.clone()),
                    message: format!(
                        "agent loop: step {} depends on unknown step {dep}",
                        step.id
                    ),
                });
            }
        }
    }
    // Cycle check over the whole graph (Dag::add only sees earlier tasks,
    // so a forward-reference cycle needs this pass).
    // Iterative DFS: a very deep plan chain must validate (or be
    // rejected for a cycle), never overflow the stack.
    let mut state: BTreeMap<&str, u8> = BTreeMap::new();
    for step in plan {
        if state.get(step.id.as_str()).copied().unwrap_or(0) == 2 {
            continue;
        }
        let mut stack: Vec<(&str, bool)> = vec![(step.id.as_str(), false)];
        while let Some((id, expanded)) = stack.pop() {
            if expanded {
                state.insert(id, 2);
                continue;
            }
            match state.get(id).copied().unwrap_or(0) {
                1 => {
                    return Err(PlanFault {
                        code: "PLAN_DEPENDENCY_CYCLE_CONFIG",
                        step_id: Some(id.to_string()),
                        dependency_id: None,
                        message: format!("agent loop: dependency cycle at {id}"),
                    })
                }
                2 => continue,
                _ => {}
            }
            state.insert(id, 1);
            stack.push((id, true));
            if let Some(task) = dag.tasks.get(id) {
                for dep in &task.depends_on {
                    stack.push((dep.as_str(), false));
                }
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Messages, tool calls, provider trait
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolCall {
    /// Provider-assigned call id. Exactly-once dispatch is keyed by
    /// (step id, call id); an empty id falls back to (tool name,
    /// arguments) so identical repeats still dedupe.
    pub id: String,
    pub name: String,
    pub arguments: serde_json::Value,
}

impl ToolCall {
    pub fn new(id: &str, name: &str, arguments: serde_json::Value) -> Self {
        Self { id: id.to_string(), name: name.to_string(), arguments }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Message {
    pub role: String,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
}

impl Message {
    pub fn system(content: impl Into<String>) -> Self {
        Self::plain("system", content)
    }
    pub fn user(content: impl Into<String>) -> Self {
        Self::plain("user", content)
    }
    pub fn assistant(content: impl Into<String>) -> Self {
        Self::plain("assistant", content)
    }
    pub fn assistant_tool_calls(calls: Vec<ToolCall>) -> Self {
        Self {
            role: "assistant".into(),
            content: String::new(),
            tool_call_id: None,
            tool_calls: calls,
        }
    }
    pub fn tool_result(tool_call_id: &str, content: impl Into<String>) -> Self {
        Self {
            role: "tool".into(),
            content: content.into(),
            tool_call_id: Some(tool_call_id.to_string()),
            tool_calls: Vec::new(),
        }
    }
    fn plain(role: &str, content: impl Into<String>) -> Self {
        Self {
            role: role.to_string(),
            content: content.into(),
            tool_call_id: None,
            tool_calls: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    /// JSON Schema for the tool arguments.
    pub parameters: serde_json::Value,
    /// Side-effect class; `Destructive` is always gated to a human
    /// approval interrupt. Undeclared defaults to `Write`.
    #[serde(default)]
    pub side_effect: SideEffectClass,
    /// Gate this tool to a human approval interrupt regardless of class.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs_approval: bool,
}

impl ToolSpec {
    pub fn new(name: &str, description: &str, parameters: serde_json::Value) -> Self {
        Self {
            name: name.to_string(),
            description: description.to_string(),
            parameters,
            side_effect: SideEffectClass::default(),
            needs_approval: false,
        }
    }
    pub fn side_effect(mut self, class: SideEffectClass) -> Self {
        self.side_effect = class;
        self
    }
    pub fn read_only(self) -> Self {
        self.side_effect(SideEffectClass::Read)
    }
    pub fn destructive(self) -> Self {
        self.side_effect(SideEffectClass::Destructive)
    }
    pub fn needs_approval(mut self) -> Self {
        self.needs_approval = true;
        self
    }
}

/// Synthetic elicitation tool, advertised only when the run opts in
/// (`AgentLoopConfig::allow_ask_human`). Calling it pauses the run
/// with an input interrupt instead of dispatching anywhere.
pub const ASK_HUMAN_TOOL: &str = "ask_human";

fn ask_human_spec() -> ToolSpec {
    ToolSpec::new(
        ASK_HUMAN_TOOL,
        "Ask the human operator a question and wait for their answer.          Use only when a decision or fact only the human can supply is required.",
        serde_json::json!({
            "type": "object",
            "properties": {
                "prompt": {"type": "string"},
                "schema": {"type": "object"}
            },
            "required": ["prompt"]
        }),
    )
    .read_only()
}

#[derive(Debug, Clone)]
pub struct ModelRequest {
    pub step_id: String,
    /// 0 = first attempt, >0 = verifier-repair attempt.
    pub attempt: usize,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolSpec>,
}

#[derive(Debug, Clone, Default)]
pub struct ModelResponse {
    pub content: Option<String>,
    pub tool_calls: Vec<ToolCall>,
    pub refusal: Option<String>,
    pub finish_reason: Option<String>,
    /// Provider-reported token usage (gateway models). `None` =
    /// not reported (website models): the loop estimates and flags it.
    pub usage: Option<Usage>,
}

impl ModelResponse {
    pub fn text(content: impl Into<String>) -> Self {
        Self {
            content: Some(content.into()),
            finish_reason: Some("stop".into()),
            ..Default::default()
        }
    }
    pub fn calls(tool_calls: Vec<ToolCall>) -> Self {
        Self {
            tool_calls,
            finish_reason: Some("tool_calls".into()),
            ..Default::default()
        }
    }
    pub fn with_usage(mut self, usage: Usage) -> Self {
        self.usage = Some(usage);
        self
    }
    pub fn refusal(reason: impl Into<String>) -> Self {
        Self {
            refusal: Some(reason.into()),
            finish_reason: Some("refusal".into()),
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ProviderError {
    /// The model/site refused. Never retried.
    Refusal(String),
    /// Worth a bounded retry (timeout, 429, 5xx, connection reset).
    Transient(String),
    /// Not worth retrying (bad request, unknown model, bad shape).
    Fatal(String),
    Http { status: u16, message: String },
}

impl ProviderError {
    pub fn is_retryable(&self) -> bool {
        match self {
            ProviderError::Transient(_) => true,
            ProviderError::Http { status, .. } => *status == 429 || *status >= 500,
            ProviderError::Refusal(_) | ProviderError::Fatal(_) => false,
        }
    }
    pub fn is_refusal(&self) -> bool {
        matches!(self, ProviderError::Refusal(_))
    }
}

impl std::fmt::Display for ProviderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProviderError::Refusal(m) => write!(f, "provider refusal: {m}"),
            ProviderError::Transient(m) => write!(f, "provider transient error: {m}"),
            ProviderError::Fatal(m) => write!(f, "provider fatal error: {m}"),
            ProviderError::Http { status, message } => {
                write!(f, "provider HTTP {status}: {message}")
            }
        }
    }
}
impl std::error::Error for ProviderError {}

/// Exact bug-monitor cause for a structured provider error. The
/// error message text is never recorded (fingerprint only).
fn provider_cause(error: &ProviderError) -> Cause {
    match error {
        ProviderError::Refusal(_) => Cause::new("TASK_PROVIDER_REFUSED"),
        ProviderError::Transient(message) | ProviderError::Fatal(message)
            if message == BUDGET_MARKER =>
        {
            budget_cause()
        }
        ProviderError::Transient(_) => Cause::new("TASK_PROVIDER_TRANSIENT_NETWORK"),
        ProviderError::Fatal(_) => Cause::new("TASK_PROVIDER_FATAL_CONFIG"),
        ProviderError::Http { status, .. } => {
            Cause::new(format!("TASK_PROVIDER_HTTP_{status}"))
        }
    }
}

fn provider_error_kind(error: &ProviderError) -> &'static str {
    match error {
        ProviderError::Refusal(_) => "refusal",
        ProviderError::Transient(_) => "transient",
        ProviderError::Fatal(_) => "fatal",
        ProviderError::Http { .. } => "http",
    }
}

/// A model backend: mock, local gateway over HTTP, or (later) a website
/// model. Implementations must be honest: refusals as
/// [`ProviderError::Refusal`] / [`ModelResponse::refusal`], never fake text.
pub trait ModelProvider: Send + Sync {
    fn complete(&self, request: &ModelRequest) -> Result<ModelResponse, ProviderError>;
    fn name(&self) -> &str {
        "provider"
    }
}

/// Tool dispatch surface. Unknown tools must return `Err` (the loop
/// feeds the error back to the model); they must not panic.
pub trait ToolRegistry: Send + Sync {
    fn specs(&self) -> Vec<ToolSpec>;
    fn dispatch(&self, call: &ToolCall) -> Result<String, String>;
    /// Whether the synthetic `ask_human` elicitation tool may be
    /// offered through this registry view. Capability-filtered views
    /// answer from the profile: a no-tools agent must not regain a
    /// tool through the elicitation back door.
    fn allows_ask_human(&self) -> bool {
        true
    }
}

// ---------------------------------------------------------------------------
// Mock provider + simple tool registry (tests and local proof)
// ---------------------------------------------------------------------------

enum MockKind {
    Script(std::collections::VecDeque<Result<ModelResponse, ProviderError>>),
    // Arc, not Box: the handler is cloned out and called WITHOUT
    // holding the kind lock, so parallel DAG nodes really do call
    // the provider concurrently (a slow handler must not serialize
    // every other node behind it).
    Handler(Arc<dyn Fn(&ModelRequest, usize) -> Result<ModelResponse, ProviderError> + Send + Sync>),
}

/// Scripted/closure provider that records every request, so tests can
/// prove tool results and dependency results actually reach the model.
pub struct MockProvider {
    kind: Mutex<MockKind>,
    requests: Arc<Mutex<Vec<ModelRequest>>>,
}

impl MockProvider {
    pub fn scripted(responses: Vec<Result<ModelResponse, ProviderError>>) -> Self {
        Self {
            kind: Mutex::new(MockKind::Script(responses.into())),
            requests: Arc::new(Mutex::new(Vec::new())),
        }
    }
    /// `handler(request, call_index)` with call_index starting at 0.
    pub fn from_fn<F>(handler: F) -> Self
    where
        F: Fn(&ModelRequest, usize) -> Result<ModelResponse, ProviderError> + Send + Sync + 'static,
    {
        Self {
            kind: Mutex::new(MockKind::Handler(Arc::new(handler))),
            requests: Arc::new(Mutex::new(Vec::new())),
        }
    }
    pub fn requests(&self) -> Vec<ModelRequest> {
        self.requests.lock().unwrap().clone()
    }
    pub fn call_count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }
}

impl ModelProvider for MockProvider {
    fn complete(&self, request: &ModelRequest) -> Result<ModelResponse, ProviderError> {
        let index = {
            let mut reqs = self.requests.lock().unwrap();
            reqs.push(request.clone());
            reqs.len() - 1
        };
        let handler = {
            let mut kind = self.kind.lock().unwrap_or_else(|p| p.into_inner());
            match &mut *kind {
                MockKind::Script(queue) => {
                    return queue.pop_front().unwrap_or_else(|| {
                        Err(ProviderError::Fatal(
                            "mock provider script exhausted (loop asked for more calls than scripted)"
                                .into(),
                        ))
                    });
                }
                MockKind::Handler(handler) => Arc::clone(handler),
            }
        };
        handler(request, index)
    }
    fn name(&self) -> &str {
        "mock"
    }
}

type ToolHandler = Box<dyn Fn(&serde_json::Value) -> Result<String, String> + Send + Sync>;

/// In-process tool registry: register named closures with JSON schemas.
#[derive(Default)]
pub struct SimpleToolRegistry {
    tools: Vec<(ToolSpec, ToolHandler)>,
}

impl SimpleToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn register<F>(&mut self, spec: ToolSpec, handler: F) -> &mut Self
    where
        F: Fn(&serde_json::Value) -> Result<String, String> + Send + Sync + 'static,
    {
        self.tools.push((spec, Box::new(handler)));
        self
    }
}

impl ToolRegistry for SimpleToolRegistry {
    fn specs(&self) -> Vec<ToolSpec> {
        self.tools.iter().map(|(s, _)| s.clone()).collect()
    }
    fn dispatch(&self, call: &ToolCall) -> Result<String, String> {
        match self.tools.iter().find(|(s, _)| s.name == call.name) {
            Some((_, handler)) => handler(&call.arguments),
            None => Err(format!("unknown tool: {}", call.name)),
        }
    }
}

/// A registry with no tools; any tool call the model invents errors back.
pub struct NoTools;
impl ToolRegistry for NoTools {
    fn specs(&self) -> Vec<ToolSpec> {
        Vec::new()
    }
    fn dispatch(&self, call: &ToolCall) -> Result<String, String> {
        Err(format!("unknown tool: {}", call.name))
    }
}

// ---------------------------------------------------------------------------
// HTTP provider speaking the local gateway endpoint shape
// ---------------------------------------------------------------------------

/// Model provider backed by the local gateway's OpenAI-compatible
/// endpoint: `POST {base_url}/v1/chat/completions`.
///
/// Request: `{model, messages:[{role,content,tool_call_id?,tool_calls?}],
/// tools:[{type:"function",function:{name,description,parameters}}],
/// tool_choice:"auto"}` (tools omitted when the registry is empty).
/// Response: `choices[0].message.{content,tool_calls,refusal}` plus
/// `choices[0].finish_reason`. A gateway that does not forward tool
/// calls simply returns content; the loop then runs text-only, which
/// the evidence trail shows honestly.
pub struct GatewayProvider {
    pub base_url: String,
    pub model: String,
    pub api_key: Option<String>,
    pub timeout: Duration,
}

impl GatewayProvider {
    pub fn new(base_url: &str, model: &str) -> Self {
        Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            model: model.to_string(),
            api_key: None,
            timeout: Duration::from_secs(120),
        }
    }
    pub fn with_api_key(mut self, key: impl Into<String>) -> Self {
        self.api_key = Some(key.into());
        self
    }

    fn request_body(&self, request: &ModelRequest) -> serde_json::Value {
        let messages: Vec<serde_json::Value> = request
            .messages
            .iter()
            .map(|m| {
                let mut v = serde_json::json!({"role": m.role, "content": m.content});
                if let Some(id) = &m.tool_call_id {
                    v["tool_call_id"] = serde_json::json!(id);
                }
                if !m.tool_calls.is_empty() {
                    v["tool_calls"] = serde_json::Value::Array(
                        m.tool_calls
                            .iter()
                            .map(|c| {
                                serde_json::json!({
                                    "id": c.id,
                                    "type": "function",
                                    "function": {
                                        "name": c.name,
                                        "arguments": c.arguments.to_string(),
                                    }
                                })
                            })
                            .collect(),
                    );
                }
                v
            })
            .collect();
        let mut body = serde_json::json!({"model": self.model, "messages": messages});
        if !request.tools.is_empty() {
            body["tools"] = serde_json::Value::Array(
                request
                    .tools
                    .iter()
                    .map(|t| {
                        serde_json::json!({
                            "type": "function",
                            "function": {
                                "name": t.name,
                                "description": t.description,
                                "parameters": t.parameters,
                            }
                        })
                    })
                    .collect(),
            );
            body["tool_choice"] = serde_json::json!("auto");
        }
        body
    }

    fn parse_response(&self, status: u16, payload: &str) -> Result<ModelResponse, ProviderError> {
        if status >= 400 {
            return Err(ProviderError::Http {
                status,
                message: snippet(payload, 300),
            });
        }
        let v: serde_json::Value = serde_json::from_str(payload).map_err(|e| {
            ProviderError::Fatal(format!("gateway returned non-JSON (HTTP {status}): {e}"))
        })?;
        if let Some(err) = v.get("error") {
            let message = err["message"].as_str().unwrap_or("gateway error").to_string();
            return Err(ProviderError::Fatal(snippet(&message, 300)));
        }
        let choice = &v["choices"][0];
        let message = &choice["message"];
        if message.is_null() {
            return Err(ProviderError::Fatal(
                "gateway response has no choices[0].message".into(),
            ));
        }
        let content = match &message["content"] {
            serde_json::Value::String(s) => Some(s.clone()),
            serde_json::Value::Array(parts) => {
                let text: String = parts
                    .iter()
                    .filter_map(|p| p["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("");
                if text.is_empty() { None } else { Some(text) }
            }
            _ => None,
        };
        let refusal = message["refusal"].as_str().map(|s| s.to_string());
        let mut tool_calls = Vec::new();
        if let Some(calls) = message["tool_calls"].as_array() {
            for call in calls {
                let function = &call["function"];
                let name = function["name"].as_str().unwrap_or_default().to_string();
                if name.is_empty() {
                    continue;
                }
                let arguments = match &function["arguments"] {
                    serde_json::Value::String(s) => {
                        serde_json::from_str(s).unwrap_or_else(|_| serde_json::json!({"raw": s}))
                    }
                    other if !other.is_null() => other.clone(),
                    _ => serde_json::json!({}),
                };
                tool_calls.push(ToolCall {
                    id: call["id"].as_str().unwrap_or_default().to_string(),
                    name,
                    arguments,
                });
            }
        }
        // Gateway usage, either shape: OpenAI prompt/completion_tokens
        // or Anthropic input/output_tokens. Absent = not reported;
        // the loop then estimates (flagged), never invents silently.
        let usage = v.get("usage").filter(|u| !u.is_null()).and_then(|u| {
            let input = u["prompt_tokens"].as_u64().or_else(|| u["input_tokens"].as_u64());
            let output = u["completion_tokens"].as_u64().or_else(|| u["output_tokens"].as_u64());
            match (input, output) {
                (Some(i), Some(o)) => Some(Usage {
                    input_tokens: i,
                    output_tokens: o,
                    estimated: false,
                    model: v["model"].as_str().map(|s| s.to_string()),
                }),
                _ => None,
            }
        });
        Ok(ModelResponse {
            content,
            tool_calls,
            refusal,
            finish_reason: choice["finish_reason"].as_str().map(|s| s.to_string()),
            usage,
        })
    }
}

impl ModelProvider for GatewayProvider {
    fn complete(&self, request: &ModelRequest) -> Result<ModelResponse, ProviderError> {
        let url = format!("{}/v1/chat/completions", self.base_url);
        let mut headers = vec![("Content-Type".to_string(), "application/json".to_string())];
        if let Some(key) = &self.api_key {
            headers.push(("Authorization".to_string(), format!("Bearer {key}")));
        }
        let body = self.request_body(request).to_string();
        let (status, payload) =
            unified_core::http_request("POST", &url, &headers, Some(&body), self.timeout)
                .map_err(|e| {
                    if e.contains("HTTPS_UNSUPPORTED") {
                        ProviderError::Fatal(e)
                    } else {
                        ProviderError::Transient(e)
                    }
                })?;
        self.parse_response(status, &payload)
    }
    fn name(&self) -> &str {
        "gateway-http"
    }
}

// ---------------------------------------------------------------------------
// Config, cancellation, outcome, evidence
// ---------------------------------------------------------------------------

/// Why a [`CancellationToken`] fired. Distinguishing these matters:
/// a user cancel parks the whole run resumably, a node deadline
/// fails just that node (retryable), and fail-fast abandonment
/// leaves unstarted nodes Pending without pretending the user
/// cancelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelReason {
    /// Explicit `cancel()` by the caller.
    User,
    /// A deadline set with [`CancellationToken::with_timeout`] passed.
    Deadline,
    /// Internal fail-fast: a sibling node failed terminally.
    FailFast,
}

impl CancelReason {
    pub fn as_str(&self) -> &'static str {
        match self {
            CancelReason::User => "user",
            CancelReason::Deadline => "deadline",
            CancelReason::FailFast => "fail_fast",
        }
    }
}

#[derive(Debug)]
struct CancelState {
    flag: AtomicBool,
    /// Reason recorded by `cancel_with`; `User` for plain `cancel()`.
    reason: Mutex<Option<CancelReason>>,
    parent: Option<CancellationToken>,
    deadline: Option<Instant>,
}

/// Cooperative cancellation: checked before every model call, tool
/// dispatch and step. Tokens form a tree — cancelling a parent
/// cancels every child, a child deadline/cancel never affects the
/// parent or siblings. Clones share one state. Cancellation is
/// cooperative: a provider/tool call already in flight is not
/// interrupted (no thread killing); the next check observes it.
#[derive(Debug, Clone)]
pub struct CancellationToken {
    state: Arc<CancelState>,
}

impl Drop for CancellationToken {
    fn drop(&mut self) {
        // A deep child chain must not drop recursively: each state
        // owns its parent token, so the default drop cascades one
        // stack frame per ancestor and overflows on long chains.
        // Dismantle uniquely-owned ancestors iteratively instead.
        let mut parent = match Arc::get_mut(&mut self.state) {
            Some(state) => state.parent.take(),
            None => return, // shared: dropping our ref is enough
        };
        while let Some(mut token) = parent {
            parent = match Arc::get_mut(&mut token.state) {
                Some(state) => state.parent.take(),
                None => None, // still shared elsewhere; stop here
            };
            // `token` now drops with no parent: no cascade.
        }
    }
}

impl Default for CancellationToken {
    fn default() -> Self {
        Self::new()
    }
}

impl CancellationToken {
    pub fn new() -> Self {
        Self {
            state: Arc::new(CancelState {
                flag: AtomicBool::new(false),
                reason: Mutex::new(None),
                parent: None,
                deadline: None,
            }),
        }
    }
    /// Child token: fires when this token fires, or when the child
    /// itself is cancelled / its deadline passes.
    pub fn child(&self) -> Self {
        Self {
            state: Arc::new(CancelState {
                flag: AtomicBool::new(false),
                reason: Mutex::new(None),
                parent: Some(self.clone()),
                deadline: None,
            }),
        }
    }
    /// Child token that also fires `timeout` from now (per-node /
    /// per-attempt deadlines). A zero timeout fires immediately.
    pub fn with_timeout(&self, timeout: Duration) -> Self {
        // `Instant + Duration::MAX` panics on overflow; clamp an
        // absurd timeout to the furthest representable deadline
        // instead of crashing the caller.
        let now = Instant::now();
        let deadline = now
            .checked_add(timeout)
            .or_else(|| now.checked_add(Duration::from_secs(365 * 24 * 3600 * 30)))
            .or_else(|| now.checked_add(Duration::from_secs(365 * 24 * 3600)))
            .unwrap_or(now);
        Self {
            state: Arc::new(CancelState {
                flag: AtomicBool::new(false),
                reason: Mutex::new(None),
                parent: Some(self.clone()),
                deadline: Some(deadline),
            }),
        }
    }
    pub fn cancel(&self) {
        self.cancel_with(CancelReason::User);
    }
    pub fn cancel_with(&self, reason: CancelReason) {
        let mut slot = self.state.reason.lock().unwrap_or_else(|p| p.into_inner());
        if slot.is_none() {
            *slot = Some(reason);
        }
        drop(slot);
        self.state.flag.store(true, Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool {
        self.cancel_reason().is_some()
    }
    /// The reason this token fired, if it has. A parent's explicit
    /// cancel outranks this token's own deadline (the run-level
    /// decision is the root cause); a deadline that passed before
    /// any explicit cancel reports `Deadline`.
    pub fn cancel_reason(&self) -> Option<CancelReason> {
        // Iterative walk to the root, then fold back down (a deep
        // child chain must not overflow the stack). Semantics: a
        // parent's reason outranks the child's, except a parent
        // deadline vs the child's own explicit cancel, where the
        // explicit cancel is more specific to this token's work.
        let mut chain: Vec<&CancellationToken> = vec![self];
        while let Some(parent) = &chain.last().unwrap().state.parent {
            chain.push(parent);
        }
        let mut reason: Option<CancelReason> = None;
        for token in chain.iter().rev() {
            reason = match reason {
                Some(CancelReason::Deadline)
                    if token.state.flag.load(Ordering::SeqCst) =>
                {
                    token.own_reason()
                }
                Some(r) => Some(r),
                None => token.own_reason(),
            };
        }
        reason
    }
    fn own_reason(&self) -> Option<CancelReason> {
        if self.state.flag.load(Ordering::SeqCst) {
            return Some(
                self.state
                    .reason
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .unwrap_or(CancelReason::User),
            );
        }
        if let Some(deadline) = self.state.deadline {
            if Instant::now() >= deadline {
                return Some(CancelReason::Deadline);
            }
        }
        None
    }
    /// Milliseconds until the nearest deadline on this token or any
    /// ancestor (0 = passed), `None` when no token in the chain has
    /// a deadline. A parent deadline bounds the child just as its
    /// own does, so reporting only the own deadline misled callers
    /// budgeting their remaining time.
    pub fn remaining_ms(&self) -> Option<u64> {
        let now = Instant::now();
        let mut best: Option<u64> = None;
        let mut cur: Option<&CancellationToken> = Some(self);
        while let Some(token) = cur {
            if let Some(d) = token.state.deadline {
                let ms = d.saturating_duration_since(now).as_millis() as u64;
                best = Some(best.map_or(ms, |b: u64| b.min(ms)));
            }
            cur = token.state.parent.as_ref();
        }
        best
    }
}

#[derive(Debug, Clone)]
pub struct AgentLoopConfig {
    /// Hard cap on model calls across the whole run (incl. retries and
    /// repairs). Reaching it ends the run as `BudgetExhausted`,
    /// checkpointed and resumable with a larger budget.
    pub max_model_calls: usize,
    /// Verifier-rejection repair attempts per step (0 = no repair).
    pub max_repairs_per_step: usize,
    /// Tool-call rounds per step attempt (0 = tools not allowed).
    pub max_tool_rounds_per_step: usize,
    /// Retries after a transient provider error (0 = fail immediately).
    pub max_provider_retries: usize,
    /// Checkpoint file. When set, dispatch intents/results and step
    /// outcomes are persisted atomically as the loop runs.
    pub checkpoint_path: Option<PathBuf>,
    /// Resume from `checkpoint_path` when it exists (default true).
    /// A checkpoint for a different plan is an error, never mixed.
    pub resume: bool,
    /// Stop cleanly (`Paused`) after this many newly completed steps in
    /// one run — a bounded slice of work per invocation.
    pub max_steps_per_run: Option<usize>,
    pub system_prompt: String,
    /// Bug-monitor sink for run/task/model/dispatch/verifier events.
    /// Default: the one shared bug file.
    pub bug_monitor: MonitorSink,
    /// Token/cost/time/call budget. `budget.max_calls`, when set,
    /// overrides `max_model_calls` as the call cap.
    pub budget: BudgetLimits,
    /// Local rate table pricing each call into the ledger.
    pub cost_table: CostTable,
    /// Model id label for cost lookup when the provider reports none
    /// (website models: label them, price them explicitly, e.g. zero).
    pub model_label: Option<String>,
    /// Human-in-the-loop gating. When false, a gated (destructive /
    /// approval-flagged) tool is refused, never dispatched unapproved.
    pub hitl_enabled: bool,
    /// Also gate `Write`-class tools to approval interrupts.
    pub gate_write_tools: bool,
    /// Advertise the synthetic `ask_human` elicitation tool.
    pub allow_ask_human: bool,
    /// Deadline for a human answer, from when the interrupt is raised.
    pub interrupt_timeout_ms: Option<u64>,
    pub interrupt_timeout_policy: TimeoutPolicy,
    /// Answers supplied for pending interrupts (matched by id;
    /// answers for other runs/nodes are ignored).
    pub human_answers: Vec<HumanAnswer>,
    /// Shared cross-node budget (DAG pattern sets this).
    pub shared_budget: Option<Arc<SharedBudget>>,
    /// Explicit checkpoint identity overriding the plan fingerprint.
    /// DAG nodes set this from the node definition *without* the
    /// dependency-result snapshot appended to the prompt, so a resume
    /// whose snapshot grew (early Any join) still resumes the same
    /// node instead of failing fingerprint mismatch, while a changed
    /// node definition still fails closed.
    pub checkpoint_identity: Option<String>,
}

impl Default for AgentLoopConfig {
    fn default() -> Self {
        Self {
            max_model_calls: 64,
            max_repairs_per_step: 2,
            max_tool_rounds_per_step: 8,
            max_provider_retries: 1,
            checkpoint_path: None,
            resume: true,
            max_steps_per_run: None,
            system_prompt: "You are an agent executing one step of a task plan. \
                Use the available tools when they help, then give the step's final result."
                .into(),
            bug_monitor: MonitorSink::default(),
            budget: BudgetLimits::default(),
            cost_table: CostTable::default(),
            model_label: None,
            hitl_enabled: true,
            gate_write_tools: false,
            allow_ask_human: false,
            interrupt_timeout_ms: None,
            interrupt_timeout_policy: TimeoutPolicy::default(),
            human_answers: Vec::new(),
            shared_budget: None,
            checkpoint_identity: None,
        }
    }
}

impl AgentLoopConfig {
    pub fn with_monitor(mut self, sink: MonitorSink) -> Self {
        self.bug_monitor = sink;
        self
    }
    pub fn with_budget(mut self, budget: BudgetLimits, cost_table: CostTable) -> Self {
        self.budget = budget;
        self.cost_table = cost_table;
        self
    }
    pub fn with_answer(mut self, answer: HumanAnswer) -> Self {
        self.human_answers.push(answer);
        self
    }
    /// Effective model-call cap: budget override wins over the legacy field.
    pub fn effective_max_calls(&self) -> usize {
        self.budget.max_calls.unwrap_or(self.max_model_calls)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum LoopStatus {
    Completed,
    Failed,
    Cancelled,
    Paused,
    BudgetExhausted,
    /// Paused for a human decision; see
    /// [`LoopOutcome::pending_interrupt`]. Resumable from checkpoint.
    Interrupted,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum StepStatus {
    Completed,
    Failed,
    Blocked,
    Pending,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StepOutcome {
    pub step_id: String,
    pub status: StepStatus,
    /// Final verified text when completed; failure reason when failed.
    pub result: Option<String>,
    /// Model attempts used (1 + repairs actually spent).
    pub attempts: usize,
    pub tool_dispatches: usize,
    /// Stable bug-monitor cause code when failed/blocked (exact root
    /// cause, no message text). Absent in legacy checkpoints.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause_code: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EvidenceEvent {
    pub seq: u64,
    pub ts_ms: u64,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_id: Option<String>,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LoopOutcome {
    pub status: LoopStatus,
    /// Step outcomes keyed by step id (terminal + pending at return).
    pub steps: BTreeMap<String, StepOutcome>,
    /// Result of the last completed sink step (no dependents), if any.
    pub final_text: Option<String>,
    pub evidence: Vec<EvidenceEvent>,
    pub model_calls: usize,
    /// Tools actually dispatched (cache hits excluded).
    pub tool_dispatches: usize,
    pub tool_cache_hits: usize,
    pub repairs: usize,
    pub checkpoint_path: Option<PathBuf>,
    /// The question waiting for a human, when `status == Interrupted`.
    pub pending_interrupt: Option<PendingInterrupt>,
    /// Token/cost/time totals charged so far (across resumes).
    pub budget: BudgetReport,
}

impl LoopOutcome {
    /// Human-readable evidence summary, one line per event.
    pub fn evidence_text(&self) -> String {
        let mut out = format!(
            "status={:?} model_calls={} tool_dispatches={} tool_cache_hits={} repairs={} \
             tokens={} (estimated={}) cost_micro_usd={} unpriced_calls={} wall_ms={}\n",
            self.status, self.model_calls, self.tool_dispatches, self.tool_cache_hits,
            self.repairs, self.budget.total_tokens, self.budget.estimated_tokens,
            self.budget.cost_micro_usd, self.budget.unpriced_calls, self.budget.wall_ms
        );
        if let Some(pending) = &self.pending_interrupt {
            out.push_str(&format!(
                "pending_interrupt id={} step={} kind={} question={}\n",
                pending.id, pending.step_id, pending.kind.as_str(), pending.question()
            ));
        }
        for e in &self.evidence {
            out.push_str(&format!(
                "#{} [{}]{} {}\n",
                e.seq,
                e.kind,
                e.step_id.as_deref().map(|s| format!(" step={s}")).unwrap_or_default(),
                e.detail
            ));
        }
        out
    }
}

/// Redact secrets and truncate, for evidence details and error snippets.
fn snippet(text: &str, max_chars: usize) -> String {
    let redacted = redact_secrets(text);
    let mut out: String = redacted.chars().take(max_chars).collect();
    if redacted.chars().count() > max_chars {
        out.push('…');
    }
    out.replace('\n', " ")
}

// ---------------------------------------------------------------------------
// Checkpoint (loop-level: outcomes + dispatch ledger + evidence)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DispatchRecord {
    pub step_id: String,
    pub call_id: String,
    pub tool: String,
    pub arguments: serde_json::Value,
    /// "intent" (written before dispatch) or "done" (result recorded).
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
    /// Identity fingerprint of (step, call id, tool, canonical
    /// arguments). A repeated call id carrying a *different* tool or
    /// arguments is a conflict, never a cache hit. Absent in legacy
    /// records, which are matched on their stored fields instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
}

/// On-disk loop checkpoint. `outcomes` holds terminal step outcomes
/// (completed steps are skipped on resume, failed steps stay failed);
/// `dispatched` is the exactly-once ledger keyed by `step_id\u{1f}call_id`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LoopCheckpoint {
    pub version: u32,
    pub saved_at_ms: u64,
    pub plan_fingerprint: String,
    pub outcomes: BTreeMap<String, StepOutcome>,
    pub dispatched: BTreeMap<String, DispatchRecord>,
    pub evidence: Vec<EvidenceEvent>,
    pub model_calls: usize,
    pub tool_dispatches: usize,
    pub tool_cache_hits: usize,
    pub repairs: usize,
    /// Question waiting for a human (HITL), if the run is parked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_interrupt: Option<PendingInterrupt>,
    /// Exact conversation state to continue the interrupted step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_state: Option<ResumeState>,
    /// Persisted token/cost/time ledger (carries across resumes).
    #[serde(default)]
    pub budget: BudgetLedger,
    /// Steps a human already approved via `interrupt_before`.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub human_approved_steps: BTreeSet<String>,
    /// Structured input a human supplied for a step review.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub human_inputs: BTreeMap<String, serde_json::Value>,
    /// Monotonic save counter (v2). A resume that recovered the
    /// previous-generation backup reports the lower generation, so
    /// the caller knows exactly how much state was rolled back.
    #[serde(default)]
    pub generation: u64,
    /// SHA-256 hex over the canonical payload (this struct serialized
    /// with `checksum: None`, domain-prefixed), same scheme as the DAG
    /// [`crate::checkpoint::Checkpoint`]. `None` only in legacy v1
    /// files or a not-yet-saved hand-built struct; v2 files without a
    /// matching checksum are corrupt and rejected (backup fallback).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checksum: Option<String>,
    /// True only on a checkpoint recovered from the `.prev` backup
    /// during load; never persisted (`serde(skip)`), so a re-save
    /// cannot launder a recovery into a clean primary.
    #[serde(skip)]
    pub recovered_from_backup: bool,
}

/// Mid-step state persisted with a pending interrupt: the conversation
/// so far (including tool results already collected) and the tool
/// calls of the current round not yet dispatched — the first of them
/// is the gated call. Resume continues here without re-calling the
/// model for work already done and without re-asking.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResumeState {
    pub step_id: String,
    pub messages: Vec<Message>,
    pub attempt: usize,
    pub tool_rounds: usize,
    pub step_dispatches: usize,
    pub remaining_calls: Vec<ToolCall>,
}

impl LoopCheckpoint {
    pub const VERSION: u32 = 2;
    pub const MIN_SUPPORTED_VERSION: u32 = 1;

    /// Sibling backup path: `node.json` -> `node.prev.json`,
    /// `checkpoint` -> `checkpoint.prev`. The previous *valid*
    /// generation lives here; a corrupt primary never overwrites it.
    pub fn backup_path(path: &Path) -> PathBuf {
        match path.file_stem().and_then(|s| s.to_str()) {
            Some(stem) => path.with_file_name(format!("{stem}.prev.json")),
            None => path.with_extension("prev.json"),
        }
    }

    fn compute_checksum(&self) -> String {
        let mut bare = self.clone();
        bare.checksum = None;
        bare.recovered_from_backup = false;
        // BTreeMaps + fixed field order: serialization is canonical.
        let payload = serde_json::to_vec(&bare).unwrap_or_default();
        let mut input = b"unified-loop-checkpoint-v2\n".to_vec();
        input.extend_from_slice(&payload);
        unified_core::bug_monitor::sha256_hex(&input)
    }

    /// Verify version + checksum. Returns the stable monitor cause
    /// code and message on fault. Legacy v1 (no checksum) is accepted
    /// and upgraded on next save; v2 requires a matching checksum.
    fn verify_integrity(&self) -> Result<(), (&'static str, String)> {
        if !(Self::MIN_SUPPORTED_VERSION..=Self::VERSION).contains(&self.version) {
            return Err((
                "CHECKPOINT_VERSION_UNSUPPORTED_CONFIG",
                format!(
                    "unsupported loop checkpoint version {} (supported {}..={})",
                    self.version,
                    Self::MIN_SUPPORTED_VERSION,
                    Self::VERSION
                ),
            ));
        }
        match &self.checksum {
            Some(stored) if *stored == self.compute_checksum() => Ok(()),
            Some(_) => Err((
                "CHECKPOINT_CHECKSUM_MISMATCH_INTERNAL",
                "corrupt loop checkpoint: checksum mismatch (tampered or torn write)".into(),
            )),
            None if self.version >= 2 => Err((
                "CHECKPOINT_CHECKSUM_ABSENT_INTERNAL",
                "corrupt loop checkpoint: v2 checkpoint without checksum".into(),
            )),
            None => Ok(()), // legacy v1
        }?;
        self.verify_semantics()
    }

    /// Structural validation beyond the checksum. A checksum proves
    /// the bytes are the ones a writer stamped; it does not prove
    /// the writer was sane. Semantically corrupt state (dispatch
    /// record in a made-up state, outcome keyed to another step,
    /// evidence sequence with gaps, interrupt without its resume
    /// state) must fail closed to the backup instead of wedging or
    /// silently bypassing exactly-once on resume.
    fn verify_semantics(&self) -> Result<(), (&'static str, String)> {
        let bad = |msg: String| Err(("CHECKPOINT_SEMANTIC_INVALID_INTERNAL", msg));
        if self.plan_fingerprint.trim().is_empty() {
            return bad("corrupt loop checkpoint: empty plan fingerprint".into());
        }
        for (key, outcome) in &self.outcomes {
            if key != &outcome.step_id || outcome.status == StepStatus::Pending {
                return bad(format!(
                    "corrupt loop checkpoint: outcome {key} is pending or keyed to {}",
                    outcome.step_id
                ));
            }
        }
        for (key, record) in &self.dispatched {
            if record.step_id.trim().is_empty() || record.tool.trim().is_empty() {
                return bad("corrupt loop checkpoint: dispatch record missing step/tool".into());
            }
            match record.state.as_str() {
                "intent" if record.ok.is_none() && record.result.is_none() => {}
                "done" if record.ok.is_some() && record.result.is_some() => {}
                _ => {
                    return bad(format!(
                        "corrupt loop checkpoint: dispatch record for step {} call {}                          has inconsistent state {:?}",
                        record.step_id, record.call_id, record.state
                    ));
                }
            }
            let call = ToolCall {
                id: record.call_id.clone(),
                name: record.tool.clone(),
                arguments: record.arguments.clone(),
            };
            if *key != dispatch_key(&record.step_id, &call)
                && *key != legacy_dispatch_key(&record.step_id, &call)
            {
                return bad(format!(
                    "corrupt loop checkpoint: dispatch key does not match its record                      (step {} call {})",
                    record.step_id, record.call_id
                ));
            }
            if let Some(fp) = &record.fingerprint {
                if *fp != dispatch_fingerprint(&record.step_id, &call) {
                    return bad(format!(
                        "corrupt loop checkpoint: dispatch fingerprint mismatch                          (step {} call {})",
                        record.step_id, record.call_id
                    ));
                }
            }
        }
        for (i, event) in self.evidence.iter().enumerate() {
            if event.seq != i as u64 + 1 {
                return bad(format!(
                    "corrupt loop checkpoint: evidence sequence gap at index {i}"
                ));
            }
        }
        for (i, entry) in self.budget.entries.iter().enumerate() {
            if entry.seq != i as u64 + 1 {
                return bad(format!(
                    "corrupt loop checkpoint: budget entry sequence gap at index {i}"
                ));
            }
        }
        let sum = |f: &dyn Fn(&BudgetEntry) -> u64| {
            self.budget.entries.iter().fold(0u64, |acc, e| acc.saturating_add(f(e)))
        };
        if self.budget.calls < self.budget.entries.len() as u64
            || self.budget.input_tokens < sum(&|e| e.input_tokens)
            || self.budget.output_tokens < sum(&|e| e.output_tokens)
            || self.budget.cost_micro_usd < sum(&|e| e.cost_micro_usd)
        {
            return bad(
                "corrupt loop checkpoint: budget totals below the sum of entries".into(),
            );
        }
        match (&self.pending_interrupt, &self.resume_state) {
            (None, None) => {}
            (Some(pending), None) if matches!(pending.kind, InterruptKind::StepReview { .. }) => {}
            (Some(pending), Some(rs))
                if pending.step_id == rs.step_id && !rs.remaining_calls.is_empty() => {}
            _ => {
                return bad(
                    "corrupt loop checkpoint: pending interrupt and resume state disagree"
                        .into(),
                );
            }
        }
        Ok(())
    }

    fn fresh(plan: &[PlanStep]) -> Self {
        Self {
            version: Self::VERSION,
            saved_at_ms: unified_core::now_ms() as u64,
            plan_fingerprint: plan_fingerprint(plan),
            outcomes: BTreeMap::new(),
            dispatched: BTreeMap::new(),
            evidence: Vec::new(),
            model_calls: 0,
            tool_dispatches: 0,
            tool_cache_hits: 0,
            repairs: 0,
            pending_interrupt: None,
            resume_state: None,
            budget: BudgetLedger::default(),
            human_approved_steps: BTreeSet::new(),
            human_inputs: BTreeMap::new(),
            generation: 0,
            checksum: None,
            recovered_from_backup: false,
        }
    }

    /// Atomic save: write sibling temp file, fsync, rename over target.
    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        self.save_to_with_monitor(path, &MonitorSink::default())
    }

    /// [`Self::save_to`] with an explicit sink. Only failures are
    /// recorded (the loop saves after every step; success pairs
    /// would flood the one bug file). Path/contents never recorded.
    pub fn save_to_with_monitor(&self, path: &Path, sink: &MonitorSink) -> Result<(), String> {
        let result = self.save_to_inner(path);
        if let Err(msg) = &result {
            point(sink, EventKind::Storage, "checkpoint-save", Outcome::Failed,
                Some(Cause::new("CHECKPOINT_SAVE_FILE_IO")), None,
                |e| e.detail_int("outcomes_count", self.outcomes.len() as i64)
                    .detail_int("dispatched_count", self.dispatched.len() as i64)
                    .detail_fingerprint("error_fingerprint", msg));
        }
        result
    }

    fn save_to_inner(&self, path: &Path) -> Result<(), String> {
        // Serialize same-path saves: load-rotate-write below is one
        // critical section, or concurrent saves collide on
        // generation and can tear the backup copy.
        let lock = crate::checkpoint::path_lock(path);
        let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("create checkpoint dir {}: {e}", parent.display()))?;
            }
        }
        // Rotate the previous *valid* primary to the backup slot
        // before replacing it, and derive the next generation from
        // what is actually on disk (the in-memory state may be older
        // than the file after a recovery). A corrupt primary never
        // overwrites a good backup.
        let mut next_generation = self.generation.saturating_add(1);
        let backup = Self::backup_path(path);
        let backup_generation = Self::load_strict(&backup).map(|cp| cp.generation).ok();
        if let Some(gen) = backup_generation {
            next_generation = next_generation.max(gen.saturating_add(1));
        }
        if let Ok(existing) = Self::load_strict(path) {
            next_generation = next_generation.max(existing.generation.saturating_add(1));
            // Rotate the previous valid primary, unless the backup
            // already holds a newer generation: rotating an older
            // primary over it would destroy the better recovery
            // (the generation-regression trap after a corrupt save).
            // Best-effort: failing to rotate must not lose the new
            // state; the primary replace below is the critical write.
            // Atomic (temp+rename), never a plain copy.
            if backup_generation.map(|gen| existing.generation >= gen).unwrap_or(true) {
                if let Ok(bytes) = std::fs::read(path) {
                    let _ = Self::atomic_write(&backup, &bytes);
                }
            }
        }
        let mut copy = self.clone();
        copy.version = Self::VERSION;
        copy.saved_at_ms = unified_core::now_ms() as u64;
        copy.generation = next_generation;
        copy.recovered_from_backup = false;
        copy.checksum = None;
        copy.checksum = Some(copy.compute_checksum());
        copy.verify_semantics().map_err(|(_, msg)| msg)?;
        let json = serde_json::to_string_pretty(&copy)
            .map_err(|e| format!("serialize loop checkpoint: {e}"))?;
        Self::atomic_write(path, format!("{json}\n").as_bytes())
    }

    /// Write-temp-fsync-rename with a per-call unique temp name, so
    /// concurrent saves in one process (parallel DAG nodes sharing a
    /// directory, or two saves of one path) never share a temp file.
    fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
        static TMP_COUNTER: std::sync::atomic::AtomicUsize =
            std::sync::atomic::AtomicUsize::new(0);
        let n = TMP_COUNTER.fetch_add(1, Ordering::SeqCst);
        let tmp = path.with_extension(format!("tmp-{}-{n}", std::process::id()));
        {
            use std::io::Write;
            let mut f = std::fs::File::create(&tmp)
                .map_err(|e| format!("create {}: {e}", tmp.display()))?;
            f.write_all(bytes)
                .and_then(|()| f.sync_all())
                .map_err(|e| format!("write {}: {e}", tmp.display()))?;
        }
        if std::fs::rename(&tmp, path).is_err() {
            // Windows rename does not replace an existing file.
            let _ = std::fs::remove_file(path);
            std::fs::rename(&tmp, path).map_err(|e| {
                let _ = std::fs::remove_file(&tmp);
                format!("rename checkpoint to {}: {e}", path.display())
            })?;
        }
        // Durability of the rename itself (best-effort, Unix).
        #[cfg(unix)]
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            if let Ok(dir) = std::fs::File::open(parent) {
                let _ = dir.sync_all();
            }
        }
        Ok(())
    }

    /// Strict load of exactly this file: no backup fallback.
    /// Returns (cause_code, message) on fault.
    fn load_strict(path: &Path) -> Result<Self, (&'static str, String)> {
        let text = std::fs::read_to_string(path).map_err(|err| {
            let code = if err.kind() == std::io::ErrorKind::NotFound {
                "CHECKPOINT_NOT_FOUND_FILE_IO"
            } else {
                "CHECKPOINT_READ_FILE_IO"
            };
            (code, format!("read loop checkpoint {}: {err}", path.display()))
        })?;
        let cp: Self = serde_json::from_str(&text).map_err(|err| {
            (
                "CHECKPOINT_PARSE_MALFORMED",
                format!("parse loop checkpoint {}: {err}", path.display()),
            )
        })?;
        cp.verify_integrity()
            .map_err(|(code, msg)| (code, format!("{msg} ({})", path.display())))?;
        Ok(cp)
    }

    pub fn load_from(path: &Path) -> Result<Self, String> {
        Self::load_from_with_monitor(path, &MonitorSink::default())
    }

    /// [`Self::load_from`] with an explicit sink: one
    /// `checkpoint-load` pair with the exact fault code
    /// (not-found / parse / checksum / unsupported version). A
    /// corrupt primary falls back to the previous-generation
    /// `.prev` backup when one exists and verifies; the returned
    /// checkpoint then has `recovered_from_backup == true` and the
    /// recovery is recorded — never silent. If both are corrupt the
    /// error names both faults. A missing primary with a present
    /// backup also recovers: the Windows replace path removes the
    /// primary before renaming, so a crash in that window leaves
    /// exactly that shape, and treating it as a fresh start would
    /// re-dispatch completed tool calls.
    pub fn load_from_with_monitor(path: &Path, sink: &MonitorSink) -> Result<Self, String> {
        Self::load_from_with_monitor_coded(path, sink).map_err(|(_, msg)| msg)
    }

    /// Coded variant: the exact fault code travels with the error so
    /// callers closing a run/dag operation repeat the true root
    /// (checksum / parse / version / io) instead of masking it as a
    /// generic read failure.
    pub(crate) fn load_from_with_monitor_coded(
        path: &Path,
        sink: &MonitorSink,
    ) -> Result<Self, (&'static str, String)> {
        let op = MonitorOp::begin(sink, EventKind::Storage, "checkpoint-load", None, |e| {
            e.detail_text("checkpoint_kind", "agent-loop")
        });
        let finish_ok = |op: MonitorOp, cp: &Self, recovered: bool| {
            op.finish(Outcome::Ok, None, |e| {
                e.detail_int("version", cp.version as i64)
                    .detail_int("generation", cp.generation as i64)
                    .detail_bool("recovered_from_backup", recovered)
                    .detail_int("outcomes_count", cp.outcomes.len() as i64)
                    .detail_int("dispatched_count", cp.dispatched.len() as i64)
            });
        };
        match Self::load_strict(path) {
            Ok(cp) => {
                finish_ok(op, &cp, false);
                Ok(cp)
            }
            Err((code, msg)) => {
                let backup = Self::backup_path(path);
                if backup.exists() {
                    match Self::load_strict(&backup) {
                        Ok(mut cp) => {
                            cp.recovered_from_backup = true;
                            point(sink, EventKind::Storage,
                                "checkpoint-recovered-from-backup", Outcome::Observed,
                                Some(Cause::new(code)), None,
                                |e| e.detail_int("generation", cp.generation as i64)
                                    .detail_text("checkpoint_kind", "agent-loop"));
                            finish_ok(op, &cp, true);
                            return Ok(cp);
                        }
                        Err((bcode, bmsg)) => {
                            let combined = format!(
                                "loop checkpoint unrecoverable: primary: {msg}; backup: {bmsg}"
                            );
                            op.fail(Cause::new(code), Outcome::Failed, |e| {
                                e.detail_text("backup_cause_code", bcode)
                                    .detail_fingerprint("error_fingerprint", &combined)
                            });
                            return Err((code, combined));
                        }
                    }
                }
                op.fail(Cause::new(code), Outcome::Failed, |e| {
                    e.detail_fingerprint("error_fingerprint", &msg)
                });
                Err((code, msg))
            }
        }
    }
}

/// Canonical JSON for identity comparison: object keys sorted
/// recursively (serde_json map order depends on feature flags),
/// integral floats normalised (`1` and `1.0` are the same argument).
fn canonical_json(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let parts: Vec<String> = keys
                .iter()
                .map(|k| {
                    format!(
                        "{}:{}",
                        serde_json::to_string(k).unwrap_or_default(),
                        canonical_json(&map[*k])
                    )
                })
                .collect();
            format!("{{{}}}", parts.join(","))
        }
        serde_json::Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(canonical_json).collect();
            format!("[{}]", parts.join(","))
        }
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i.to_string()
            } else if let Some(u) = n.as_u64() {
                u.to_string()
            } else if let Some(f) = n.as_f64() {
                if f.fract() == 0.0 && f.abs() <= 9_007_199_254_740_992.0 {
                    format!("{}", f as i64)
                } else {
                    n.to_string()
                }
            } else {
                n.to_string()
            }
        }
        other => other.to_string(),
    }
}

/// Identity fingerprint binding a dispatch to its exact tool and
/// arguments, not just its call id.
fn dispatch_fingerprint(step_id: &str, call: &ToolCall) -> String {
    let mut input = String::from("unified-dispatch-v2\n");
    for field in [step_id, call.id.trim(), call.name.as_str()] {
        input.push_str(&format!("{}:{field}\n", field.len()));
    }
    input.push_str(&canonical_json(&call.arguments));
    unified_core::bug_monitor::sha256_hex(input.as_bytes())
}

fn dispatch_key(step_id: &str, call: &ToolCall) -> String {
    if call.id.trim().is_empty() {
        // No provider id: identity is the exact tool+arguments, so an
        // identical repeat dedupes and a different call dispatches.
        format!("v2-empty:{}", dispatch_fingerprint(step_id, call))
    } else {
        // Length-prefixed: step/call ids containing the separator
        // cannot collide with a different (step, call) pair.
        format!("v2:{}:{step_id}:{}:{}", step_id.len(), call.id.len(), call.id)
    }
}

fn legacy_dispatch_key(step_id: &str, call: &ToolCall) -> String {
    if call.id.trim().is_empty() {
        format!("{step_id}\u{1f}{}:{}", call.name, call.arguments)
    } else {
        format!("{step_id}\u{1f}{}", call.id)
    }
}

/// Does a stored record describe exactly this call? Legacy records
/// without a fingerprint are matched on their stored fields.
fn dispatch_record_matches(record: &DispatchRecord, step_id: &str, call: &ToolCall) -> bool {
    if record.step_id != step_id {
        return false;
    }
    match &record.fingerprint {
        Some(fp) => *fp == dispatch_fingerprint(step_id, call),
        None => {
            record.call_id.trim() == call.id.trim()
                && record.tool == call.name
                && canonical_json(&record.arguments) == canonical_json(&call.arguments)
        }
    }
}

// ---------------------------------------------------------------------------
// The loop
// ---------------------------------------------------------------------------

enum PendingResolution {
    Waiting,
    RunStep(PlanStep, Option<ResumeState>),
    Terminal(StepOutcome),
}

enum StepRun {
    Terminal(StepOutcome),
    Cancelled,
    BudgetExhausted,
    /// Parked for a human; pending interrupt + resume state are in
    /// the checkpoint state.
    Interrupted,
}

struct Runner<'a> {
    config: &'a AgentLoopConfig,
    provider: &'a dyn ModelProvider,
    tools: &'a dyn ToolRegistry,
    cancel: &'a CancellationToken,
    state: LoopCheckpoint,
    newly_completed: usize,
    /// Correlation id of the current `agent-task` operation, if any.
    task_corr: Option<String>,
    /// Wall-clock accounting: accumulated from prior runs + this run.
    run_started: Instant,
    budget_base_wall_ms: u64,
}

impl Runner<'_> {
    fn evidence(&mut self, kind: &str, step_id: Option<&str>, detail: impl Into<String>) {
        let seq = self.state.evidence.len() as u64 + 1;
        self.state.evidence.push(EvidenceEvent {
            seq,
            ts_ms: unified_core::now_ms() as u64,
            kind: kind.to_string(),
            step_id: step_id.map(str::to_string),
            detail: snippet(&detail.into(), 400),
        });
    }

    fn wall_ms(&self) -> u64 {
        self.budget_base_wall_ms + self.run_started.elapsed().as_millis() as u64
    }

    fn save(&mut self) -> Result<(), String> {
        self.state.budget.accumulated_wall_ms = self.wall_ms();
        match &self.config.checkpoint_path {
            // Failure is recorded once inside save_to_with_monitor.
            Some(path) => self.state.save_to_with_monitor(path, &self.config.bug_monitor),
            None => Ok(()),
        }
    }

    fn sink(&self) -> &MonitorSink {
        &self.config.bug_monitor
    }

    fn is_completed(&self, id: &str) -> bool {
        self.state
            .outcomes
            .get(id)
            .map(|o| o.status == StepStatus::Completed)
            .unwrap_or(false)
    }
    fn is_terminal(&self, id: &str) -> bool {
        self.state.outcomes.contains_key(id)
    }

    /// Hard budget gate checked before spending on another call:
    /// legacy/budget call cap, token/cost/wall caps on the persisted
    /// ledger, and the shared cross-node ledger when present.
    fn budget_hard_stop(&self) -> Option<(BudgetDimension, bool)> {
        if self.state.model_calls >= self.config.effective_max_calls() {
            return Some((BudgetDimension::Calls, false));
        }
        if let Some(dim) = self.state.budget.hard_exceeded(&self.config.budget, self.wall_ms()) {
            return Some((dim, false));
        }
        // A cost cap over a model with no price can never trip at
        // cost 0. When the model identity is known (label set) and
        // unpriced, or no price exists at all, stop before spending
        // (explicit zero rate prices a free/website model). The
        // budget-hard-stop monitor point records the dimension.
        if self.config.budget.max_cost_micro_usd.is_some() {
            let label = self.config.model_label.as_deref();
            let unpriced = match label {
                Some(m) => self.config.cost_table.rate_for(Some(m)).is_none(),
                None => {
                    self.config.cost_table.rates.is_empty()
                        && self.config.cost_table.default_rate.is_none()
                }
            };
            if unpriced {
                return Some((BudgetDimension::Cost, false));
            }
        }
        if let Some(shared) = &self.config.shared_budget {
            if let Some(dim) = shared.hard_exceeded_with_reserved() {
                return Some((dim, true));
            }
        }
        None
    }

    fn note_soft_warnings(&mut self, step_id: &str, dims: Vec<BudgetDimension>, shared: bool) {
        for dim in dims {
            self.evidence(
                "budget_soft_warning",
                Some(step_id),
                format!(
                    "{} budget at >= {}% of its cap{}; hard stop is resumable with larger limits",
                    dim.as_str(),
                    (self.config.budget.soft_fraction * 100.0).round() as u64,
                    if shared { " (shared DAG budget)" } else { "" }
                ),
            );
            point(self.sink(), EventKind::Reply, "budget-soft-warning", Outcome::Observed,
                None, self.task_corr.as_deref(),
                |e| e.detail_text("task_id", step_id)
                    .detail_text("budget_dimension", dim.as_str())
                    .detail_bool("shared", shared)
                    .detail_int("tokens", self.state.budget.total_tokens() as i64)
                    .detail_int("cost_micro_usd", self.state.budget.cost_micro_usd as i64));
        }
    }

    /// Charge one model call to the persisted ledger (and the shared
    /// ledger). Reported usage wins; otherwise tokens are estimated
    /// from the request/response text and flagged `estimated`.
    fn charge_call(
        &mut self,
        step: &PlanStep,
        request: &ModelRequest,
        response: Option<&ModelResponse>,
        elapsed_ms: u64,
        reservation: Option<SharedBudgetReservation>,
    ) {
        let usage = match response.and_then(|r| r.usage.clone()) {
            Some(mut u) => {
                if u.model.is_none() {
                    u.model = self.config.model_label.clone();
                }
                u
            }
            None => {
                let mut input = String::new();
                for m in &request.messages {
                    input.push_str(&m.content);
                    for c in &m.tool_calls {
                        input.push_str(&c.name);
                        input.push_str(&c.arguments.to_string());
                    }
                }
                for t in &request.tools {
                    input.push_str(&t.name);
                    input.push_str(&t.description);
                    input.push_str(&t.parameters.to_string());
                }
                let mut output = String::new();
                if let Some(r) = response {
                    if let Some(c) = &r.content {
                        output.push_str(c);
                    }
                    if let Some(c) = &r.refusal {
                        output.push_str(c);
                    }
                    for c in &r.tool_calls {
                        output.push_str(&c.name);
                        output.push_str(&c.arguments.to_string());
                    }
                }
                estimate_usage(&input, &output, self.config.model_label.clone())
            }
        };
        let (cost, priced) = self.config.cost_table.price(&usage);
        let entry = BudgetEntry {
            seq: self.state.budget.entries.len() as u64 + 1,
            ts_ms: unified_core::now_ms() as u64,
            step_id: step.id.clone(),
            provider: self.provider.name().to_string(),
            model: usage.model.clone(),
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            estimated: usage.estimated,
            cost_micro_usd: cost,
            priced,
            elapsed_ms,
        };
        self.evidence(
            "budget_charge",
            Some(&step.id),
            format!(
                "tokens in={} out={} estimated={} cost_micro_usd={} priced={}                  totals tokens={} cost_micro_usd={}",
                entry.input_tokens,
                entry.output_tokens,
                entry.estimated,
                entry.cost_micro_usd,
                entry.priced,
                self.state.budget.total_tokens()
                    .saturating_add(entry.input_tokens)
                    .saturating_add(entry.output_tokens),
                self.state.budget.cost_micro_usd.saturating_add(entry.cost_micro_usd)
            ),
        );
        let wall = self.wall_ms();
        let limits = self.config.budget.clone();
        let dims = self.state.budget.charge(entry.clone(), &limits, wall);
        self.note_soft_warnings(&step.id, dims, false);
        // Settle the atomic admission reservation with the real
        // entry; without one (sequential run) charge directly.
        let shared_dims = match (reservation, &self.config.shared_budget) {
            (Some(reservation), _) => Some(reservation.charge(entry)),
            (None, Some(shared)) => Some(shared.charge(entry)),
            (None, None) => None,
        };
        if let Some(dims) = shared_dims {
            self.note_soft_warnings(&step.id, dims, true);
        }
    }

    /// One model call with bounded transient retries. `Err(StepRun)` is
    /// a control-flow exit (cancelled / budget / terminal step failure).
    fn call_model(
        &mut self,
        step: &PlanStep,
        attempt: usize,
        messages: &[Message],
        attempts_used: usize,
        step_dispatches: usize,
    ) -> Result<ModelResponse, StepRun> {
        let mut retries = 0usize;
        loop {
            if self.cancel.is_cancelled() {
                return Err(StepRun::Cancelled);
            }
            if let Some((dim, shared)) = self.budget_hard_stop() {
                self.evidence(
                    "budget_exhausted",
                    Some(&step.id),
                    format!(
                        "{} budget hard limit reached{} (calls={} tokens={}                          cost_micro_usd={} wall_ms={}); resume with larger limits",
                        dim.as_str(),
                        if shared { " (shared DAG budget)" } else { "" },
                        self.state.model_calls,
                        self.state.budget.total_tokens(),
                        self.state.budget.cost_micro_usd,
                        self.wall_ms()
                    ),
                );
                point(self.sink(), EventKind::Reply, "budget-hard-stop", Outcome::Failed,
                    Some(budget_cause()), self.task_corr.as_deref(),
                    |e| e.detail_text("task_id", &step.id)
                        .detail_int("attempt", attempt as i64)
                        .detail_text("budget_dimension", dim.as_str())
                        .detail_bool("shared", shared)
                        .detail_int("model_calls", self.state.model_calls as i64)
                        .detail_int("tokens", self.state.budget.total_tokens() as i64)
                        .detail_int("cost_micro_usd", self.state.budget.cost_micro_usd as i64)
                        .detail_int("wall_ms", self.wall_ms() as i64));
                return Err(StepRun::BudgetExhausted);
            }
            self.state.model_calls = self.state.model_calls.saturating_add(1);
            let mut tool_specs = self.tools.specs();
            if self.config.allow_ask_human && self.config.hitl_enabled
                && self.tools.allows_ask_human()
                && !tool_specs.iter().any(|t| t.name == ASK_HUMAN_TOOL)
            {
                tool_specs.push(ask_human_spec());
            }
            let request = ModelRequest {
                step_id: step.id.clone(),
                attempt,
                messages: messages.to_vec(),
                tools: tool_specs,
            };
            // Atomic shared-budget admission: reserve before calling
            // so parallel DAG nodes cannot all pass the hard-cap
            // check and then overshoot together (the old
            // check-then-charge race). Estimated input tokens are
            // held against token/cost caps until the real charge.
            let mut reservation: Option<SharedBudgetReservation> = None;
            if let Some(shared) = &self.config.shared_budget {
                let mut input_chars = 0usize;
                for m in &request.messages {
                    input_chars += m.content.chars().count();
                    for c in &m.tool_calls {
                        input_chars += c.name.chars().count()
                            + c.arguments.to_string().chars().count();
                    }
                }
                for tool in &request.tools {
                    input_chars += tool.name.chars().count()
                        + tool.description.chars().count()
                        + tool.parameters.to_string().chars().count();
                }
                let est_input = if input_chars == 0 { 0 } else { (input_chars as u64 + 3) / 4 };
                match shared.try_reserve(est_input, self.config.model_label.as_deref()) {
                    Ok(r) => reservation = Some(r),
                    Err(dim) => {
                        self.state.model_calls = self.state.model_calls.saturating_sub(1); // never dispatched
                        self.evidence(
                            "budget_exhausted",
                            Some(&step.id),
                            format!(
                                "{} shared budget admission refused (spent + reserved                                  would cross the cap); resume with larger limits",
                                dim.as_str()
                            ),
                        );
                        point(self.sink(), EventKind::Reply, "budget-hard-stop",
                            Outcome::Failed, Some(budget_cause()),
                            self.task_corr.as_deref(),
                            |e| e.detail_text("task_id", &step.id)
                                .detail_int("attempt", attempt as i64)
                                .detail_text("budget_dimension", dim.as_str())
                                .detail_bool("shared", true)
                                .detail_bool("admission_refused", true));
                        return Err(StepRun::BudgetExhausted);
                    }
                }
            }
            self.evidence(
                "model_call",
                Some(&step.id),
                format!(
                    "provider={} attempt={} messages={} tools={}",
                    self.provider.name(),
                    attempt,
                    request.messages.len(),
                    request.tools.len()
                ),
            );
            let model_op = MonitorOp::begin(
                self.sink(), EventKind::Reply, "model-call", self.task_corr.as_deref(),
                |e| e.detail_text("task_id", &step.id)
                    .detail_text("provider", self.provider.name())
                    .detail_int("attempt", attempt as i64)
                    .detail_int("retry_index", retries as i64)
                    .detail_int("messages_count", request.messages.len() as i64)
                    .detail_int("tools_count", request.tools.len() as i64),
            );
            let call_started = Instant::now();
            // A panicking provider fails this step; it must not
            // unwind the run (or a DAG scheduler thread) and lose
            // every other step's state. The call is charged: it was
            // dispatched, whatever happened inside.
            let provider_result = std::panic::catch_unwind(
                std::panic::AssertUnwindSafe(|| self.provider.complete(&request)),
            );
            let provider_result = match provider_result {
                Ok(result) => result,
                Err(_) => {
                    self.charge_call(step, &request, None,
                        call_started.elapsed().as_millis() as u64, reservation.take());
                    self.evidence("provider_panic", Some(&step.id),
                        "provider panicked; step failed, run state preserved");
                    model_op.fail(Cause::new("TASK_PROVIDER_PANIC_INTERNAL"), Outcome::Failed,
                        |e| e.detail_text("task_id", &step.id)
                            .detail_text("provider_error_kind", "panic"));
                    return Err(StepRun::Terminal(StepOutcome {
                        step_id: step.id.clone(),
                        status: StepStatus::Failed,
                        result: Some("provider_error: provider panicked".into()),
                        attempts: attempts_used,
                        tool_dispatches: step_dispatches,
                        cause_code: Some("TASK_PROVIDER_PANIC_INTERNAL".into()),
                    }));
                }
            };
            match provider_result {
                Ok(response) => {
                    self.charge_call(step, &request, Some(&response),
                        call_started.elapsed().as_millis() as u64, reservation.take());
                    let refusal = response.refusal.is_some()
                        || matches!(response.finish_reason.as_deref(),
                            Some("refusal") | Some("content_filter"));
                    if refusal {
                        model_op.fail(Cause::new("TASK_PROVIDER_REFUSED"), Outcome::Refused,
                            |e| e.detail_text("task_id", &step.id)
                                .detail_bool("refusal", true));
                    } else {
                        model_op.finish(Outcome::Ok, None, |e| {
                            e.detail_text("task_id", &step.id)
                                .detail_int("tool_calls_count", response.tool_calls.len() as i64)
                                .detail_bool("has_content", response.content.is_some())
                        });
                    }
                    return Ok(response);
                }
                Err(e) if matches!(&e, ProviderError::Transient(m) | ProviderError::Fatal(m) if m == BUDGET_MARKER) => {
                    // The pattern budget refused admission: the call
                    // was never dispatched, so it is never charged.
                    // Charging it would make resume seeding count a
                    // call that never happened and starve the node
                    // even after the budget is raised.
                    self.state.model_calls = self.state.model_calls.saturating_sub(1);
                    drop(reservation.take());
                    self.evidence(
                        "budget_exhausted",
                        Some(&step.id),
                        "shared model-call budget spent; call not dispatched",
                    );
                    model_op.fail(budget_cause(), Outcome::Failed, |ev| {
                        ev.detail_text("task_id", &step.id)
                            .detail_bool("admission_refused", true)
                    });
                    return Err(StepRun::BudgetExhausted);
                }
                Err(e) if e.is_refusal() => {
                    self.charge_call(step, &request, None,
                        call_started.elapsed().as_millis() as u64, reservation.take());
                    self.evidence("provider_refusal", Some(&step.id), e.to_string());
                    let cause = provider_cause(&e);
                    let cause_code = cause.code.clone();
                    model_op.fail(cause, Outcome::Refused, |ev| {
                        ev.detail_text("task_id", &step.id)
                            .detail_text("provider_error_kind", provider_error_kind(&e))
                            .detail_fingerprint("error_fingerprint", &e.to_string())
                    });
                    return Err(StepRun::Terminal(StepOutcome {
                        step_id: step.id.clone(),
                        status: StepStatus::Failed,
                        result: Some(format!("refusal: {e}")),
                        attempts: attempts_used,
                        tool_dispatches: step_dispatches,
                        cause_code: Some(cause_code),
                    }));
                }
                Err(e) if e.is_retryable() && retries < self.config.max_provider_retries => {
                    self.charge_call(step, &request, None,
                        call_started.elapsed().as_millis() as u64, reservation.take());
                    retries += 1;
                    self.evidence(
                        "provider_retry",
                        Some(&step.id),
                        format!("retry {retries}/{} after: {e}", self.config.max_provider_retries),
                    );
                    let cause = provider_cause(&e);
                    let outcome = outcome_for_cause(&cause);
                    model_op.fail(cause, outcome, |ev| {
                        ev.detail_text("task_id", &step.id)
                            .detail_text("provider_error_kind", provider_error_kind(&e))
                            .detail_bool("will_retry", true)
                            .detail_int("retry_index", retries as i64)
                            .detail_fingerprint("error_fingerprint", &e.to_string())
                    });
                }
                Err(e) => {
                    self.charge_call(step, &request, None,
                        call_started.elapsed().as_millis() as u64, reservation.take());
                    self.evidence("provider_error", Some(&step.id), e.to_string());
                    let cause = provider_cause(&e);
                    let cause_code = cause.code.clone();
                    let outcome = outcome_for_cause(&cause);
                    model_op.fail(cause, outcome, |ev| {
                        ev.detail_text("task_id", &step.id)
                            .detail_text("provider_error_kind", provider_error_kind(&e))
                            .detail_bool("will_retry", false)
                            .detail_fingerprint("error_fingerprint", &e.to_string())
                    });
                    return Err(StepRun::Terminal(StepOutcome {
                        step_id: step.id.clone(),
                        status: StepStatus::Failed,
                        result: Some(format!("provider_error: {e}")),
                        attempts: attempts_used,
                        tool_dispatches: step_dispatches,
                        cause_code: Some(cause_code),
                    }));
                }
            }
        }
    }

    /// Exactly-once dispatch. Returns the tool result text fed back to
    /// the model (errors included, prefixed `ERROR:`). A checkpoint
    /// write failure before dispatch aborts the whole run (`Err(String)`)
    /// rather than dispatching without an intent record.
    fn dispatch_once(
        &mut self,
        step: &PlanStep,
        call: &ToolCall,
        step_dispatches: &mut usize,
    ) -> Result<String, String> {
        let key = dispatch_key(&step.id, call);
        let existing = self
            .state
            .dispatched
            .get(&key)
            .or_else(|| self.state.dispatched.get(&legacy_dispatch_key(&step.id, call)))
            .cloned();
        if let Some(record) = existing {
            if !dispatch_record_matches(&record, &step.id, call) {
                // Same call id, different tool/arguments: the provider
                // reused an id (or a retry mutated the call). Serving
                // the cached result would silently skip a different
                // side effect; dispatching could duplicate one. Fail
                // closed and tell the model to use a fresh call id.
                let message = format!(
                    "dispatch_id_conflict: call {} was already used for tool {}                      with different arguments; not dispatched and cached result                      not reused. Retry with a new call id if this is a new action",
                    call.id, record.tool
                );
                self.evidence("tool_dispatch_conflict", Some(&step.id), message.clone());
                point(self.sink(), EventKind::Dispatch, "tool-dispatch",
                    Outcome::Failed, Some(Cause::new("TOOL_DISPATCH_ID_CONFLICT_INTERNAL")),
                    self.task_corr.as_deref(),
                    |e| e.detail_text("task_id", &step.id)
                        .detail_text("tool_name", &call.name)
                        .detail_text("call_id", &call.id)
                        .detail_bool("dispatched", false)
                        .detail_bool("cache_hit", false));
                return Ok(format!("ERROR: {message}"));
            }
            if record.state == "done" {
                self.state.tool_cache_hits += 1;
                self.evidence(
                    "tool_cache_hit",
                    Some(&step.id),
                    format!(
                        "tool={} call_id={} not re-dispatched; cached result reused",
                        record.tool, record.call_id
                    ),
                );
                point(self.sink(), EventKind::Dispatch, "tool-dispatch",
                    Outcome::Observed, None, self.task_corr.as_deref(),
                    |e| e.detail_text("task_id", &step.id)
                        .detail_text("tool_name", &record.tool)
                        .detail_text("call_id", &record.call_id)
                        .detail_bool("cache_hit", true)
                        .detail_bool("redispatched", false)
                        .detail_bool("cached_ok", record.ok == Some(true)));
                let result = record.result.unwrap_or_default();
                return Ok(if record.ok == Some(true) {
                    result
                } else {
                    format!("ERROR: {result}")
                });
            }
            // Intent without result: a previous process died mid-dispatch.
            // Outcome unknown -> never re-dispatch (exactly-once).
            let message = format!(
                "dispatch_outcome_unknown: tool {} call {} was dispatched before a crash; \
                 not re-dispatched to preserve exactly-once",
                record.tool, record.call_id
            );
            if let Some(r) = self.state.dispatched.get_mut(&key) {
                r.state = "done".into();
                r.ok = Some(false);
                r.result = Some(message.clone());
            }
            self.state.tool_cache_hits += 1;
            self.evidence("tool_dispatch_unknown", Some(&step.id), message.clone());
            point(self.sink(), EventKind::Dispatch, "tool-dispatch",
                Outcome::Failed, Some(Cause::new("TOOL_DISPATCH_OUTCOME_UNKNOWN")),
                self.task_corr.as_deref(),
                |e| e.detail_text("task_id", &step.id)
                    .detail_text("tool_name", &record.tool)
                    .detail_text("call_id", &record.call_id)
                    .detail_bool("cache_hit", true)
                    .detail_bool("redispatched", false)
                    .detail_text("dispatch_state", "intent_without_result"));
            self.save()?;
            return Ok(format!("ERROR: {message}"));
        }

        self.state.dispatched.insert(
            key.clone(),
            DispatchRecord {
                step_id: step.id.clone(),
                call_id: call.id.clone(),
                tool: call.name.clone(),
                arguments: call.arguments.clone(),
                state: "intent".into(),
                ok: None,
                result: None,
                fingerprint: Some(dispatch_fingerprint(&step.id, call)),
            },
        );
        let dispatch_op = MonitorOp::begin(
            self.sink(), EventKind::Dispatch, "tool-dispatch", self.task_corr.as_deref(),
            |e| e.detail_text("task_id", &step.id)
                .detail_text("tool_name", &call.name)
                .detail_text("call_id", &call.id)
                .detail_bool("cache_hit", false),
        );
        // Intent must be durable before the tool runs.
        if let Err(msg) = self.save() {
            dispatch_op.fail(Cause::new("CHECKPOINT_SAVE_FILE_IO"), Outcome::Failed, |e| {
                e.detail_text("task_id", &step.id)
                    .detail_text("tool_name", &call.name)
                    .detail_text("call_id", &call.id)
                    .detail_bool("dispatched", false)
                    .detail_fingerprint("error_fingerprint", &msg)
            });
            return Err(msg);
        }

        // A panicking tool may or may not have applied its side
        // effect: outcome unknown. Keep the intent record, abort the
        // run with an error, and let resume report unknown instead
        // of re-dispatching. Unwinding would lose the whole run.
        let outcome = match std::panic::catch_unwind(
            std::panic::AssertUnwindSafe(|| self.tools.dispatch(call)),
        ) {
            Ok(outcome) => outcome,
            Err(_) => {
                self.state.tool_dispatches = self.state.tool_dispatches.saturating_add(1);
                *step_dispatches = step_dispatches.saturating_add(1);
                self.evidence(
                    "tool_dispatch_panic",
                    Some(&step.id),
                    format!(
                        "tool={} call_id={} panicked; outcome unknown, intent preserved",
                        call.name, call.id
                    ),
                );
                dispatch_op.fail(
                    Cause::new("TOOL_DISPATCH_PANIC_INTERNAL"),
                    Outcome::Failed,
                    |e| e.detail_text("task_id", &step.id)
                        .detail_text("tool_name", &call.name)
                        .detail_text("call_id", &call.id)
                        .detail_bool("dispatched", true)
                        .detail_text("dispatch_state", "intent_without_result"),
                );
                self.save()?;
                return Err(format!(
                    "tool dispatch panicked (tool {} call {}); outcome unknown,                      not re-dispatched on resume",
                    call.name, call.id
                ));
            }
        };
        self.state.tool_dispatches = self.state.tool_dispatches.saturating_add(1);
        *step_dispatches += 1;
        let (ok, text) = match &outcome {
            Ok(text) => (true, text.clone()),
            Err(e) => (false, e.clone()),
        };
        if let Some(r) = self.state.dispatched.get_mut(&key) {
            r.state = "done".into();
            r.ok = Some(ok);
            r.result = Some(text.clone());
        }
        self.evidence(
            if ok { "tool_dispatch" } else { "tool_error" },
            Some(&step.id),
            format!(
                "tool={} call_id={} args={} -> {}",
                call.name,
                call.id,
                snippet(&call.arguments.to_string(), 120),
                snippet(&text, 200)
            ),
        );
        // Arguments and result/error text are never recorded:
        // ids + fingerprint only.
        if ok {
            dispatch_op.finish(Outcome::Ok, None, |e| {
                e.detail_text("task_id", &step.id)
                    .detail_text("tool_name", &call.name)
                    .detail_text("call_id", &call.id)
                    .detail_bool("dispatched", true)
                    .detail_fingerprint("result_fingerprint", &text)
            });
        } else {
            let cause = if text.starts_with("unknown tool:") {
                Cause::new("UNKNOWN_TOOL_CONFIG")
            } else if text.starts_with("tool_forbidden_for_agent:") {
                Cause::new("TOOL_NOT_ALLOWED_FOR_AGENT_CONFIG")
            } else {
                Cause::new("TOOL_DISPATCH_ERROR")
            };
            dispatch_op.fail(cause, Outcome::Failed, |e| {
                e.detail_text("task_id", &step.id)
                    .detail_text("tool_name", &call.name)
                    .detail_text("call_id", &call.id)
                    .detail_bool("dispatched", true)
                    .detail_fingerprint("error_fingerprint", &text)
            });
        }
        self.save()?;
        Ok(if ok { text } else { format!("ERROR: {text}") })
    }

    /// Persist a pending interrupt + resume state and park the run.
    /// The gated call is NOT dispatched and no dispatch intent is
    /// written yet; approval later goes through `dispatch_once`.
    #[allow(clippy::too_many_arguments)]
    fn raise_interrupt(
        &mut self,
        step: &PlanStep,
        kind: InterruptKind,
        tool_name: Option<String>,
        side_effect: Option<SideEffectClass>,
        dispatch_key: Option<String>,
        resume_state: Option<ResumeState>,
    ) -> Result<StepRun, String> {
        let now = unified_core::now_ms() as u64;
        let id = format!(
            "hitl-{}-{}-{}",
            step.id,
            now,
            self.state.evidence.len() + 1
        );
        let pending = PendingInterrupt {
            id: id.clone(),
            step_id: step.id.clone(),
            kind,
            created_at_ms: now,
            deadline_ms: self.config.interrupt_timeout_ms.map(|t| now + t),
            timeout_policy: self.config.interrupt_timeout_policy,
            dispatch_key,
            tool_name,
            side_effect,
            decision: None,
            decided_at_ms: None,
            decided_by_timeout: false,
        };
        self.evidence(
            "hitl_interrupt",
            Some(&step.id),
            format!(
                "interrupt {id} kind={} tool={} side_effect={} question={}",
                pending.kind.as_str(),
                pending.tool_name.as_deref().unwrap_or("-"),
                pending.side_effect.map(|c| c.as_str()).unwrap_or("-"),
                snippet(&pending.question(), 200)
            ),
        );
        point(self.sink(), EventKind::Orchestration, "hitl-interrupt", Outcome::Observed,
            None, self.task_corr.as_deref(),
            |e| {
                let mut e = e.detail_text("task_id", &step.id)
                    .detail_text("interrupt_id", &id)
                    .detail_text("interrupt_kind", pending.kind.as_str())
                    .detail_text("timeout_policy", pending.timeout_policy.as_str())
                    .detail_bool("has_deadline", pending.deadline_ms.is_some());
                if let Some(tool) = &pending.tool_name {
                    e = e.detail_text("tool_name", tool);
                }
                if let Some(class) = &pending.side_effect {
                    e = e.detail_text("side_effect", class.as_str());
                }
                e
            });
        self.state.pending_interrupt = Some(pending);
        self.state.resume_state = resume_state;
        self.save()?;
        Ok(StepRun::Interrupted)
    }

    /// Dispatch one tool round, gating destructive / approval-flagged
    /// / (opt-in) write tools and the `ask_human` elicitation tool to
    /// a persisted human interrupt. Already-dispatched calls are
    /// cache hits and never re-gated.
    fn drain_calls(
        &mut self,
        step: &PlanStep,
        calls: &[ToolCall],
        messages: &mut Vec<Message>,
        attempt: usize,
        tool_rounds: usize,
        step_dispatches: &mut usize,
    ) -> Result<Option<StepRun>, String> {
        for (idx, call) in calls.iter().enumerate() {
            if self.cancel.is_cancelled() {
                return Ok(Some(StepRun::Cancelled));
            }
            let key = dispatch_key(&step.id, call);
            let already = self.state.dispatched.contains_key(&key)
                || self.state.dispatched.contains_key(&legacy_dispatch_key(&step.id, call));
            if !already {
                let is_ask_human = call.name == ASK_HUMAN_TOOL
                    && self.config.allow_ask_human
                    && self.config.hitl_enabled
                    && self.tools.allows_ask_human();
                let spec = self.tools.specs().into_iter().find(|t| t.name == call.name);
                let gated = spec.as_ref().map(|t| {
                    t.side_effect
                        .needs_interrupt(t.needs_approval, self.config.gate_write_tools)
                });
                if is_ask_human || gated == Some(true) {
                    if !self.config.hitl_enabled {
                        // Fail-closed: never dispatch a gated tool
                        // without a human when HITL is off.
                        self.evidence("hitl_gate_refused", Some(&step.id), format!(
                            "tool={} requires human approval but hitl_enabled=false; not dispatched",
                            call.name));
                        point(self.sink(), EventKind::Dispatch, "hitl-gate",
                            Outcome::Refused,
                            Some(Cause::new("HUMAN_APPROVAL_REQUIRED_CONFIG")),
                            self.task_corr.as_deref(),
                            |e| e.detail_text("task_id", &step.id)
                                .detail_text("tool_name", &call.name)
                                .detail_bool("dispatched", false));
                        messages.push(Message::tool_result(&call.id, format!(
                            "ERROR: approval_required: tool {} needs human approval                              and human-in-the-loop is disabled; not dispatched",
                            call.name)));
                        continue;
                    }
                    let resume_state = ResumeState {
                        step_id: step.id.clone(),
                        messages: messages.clone(),
                        attempt,
                        tool_rounds,
                        step_dispatches: *step_dispatches,
                        remaining_calls: calls[idx..].to_vec(),
                    };
                    let run = if is_ask_human {
                        let prompt = call.arguments["prompt"]
                            .as_str()
                            .unwrap_or("The agent asks for human input.")
                            .to_string();
                        let schema = call.arguments.get("schema").cloned()
                            .unwrap_or_else(|| serde_json::json!({}));
                        self.raise_interrupt(
                            step,
                            InterruptKind::Input { prompt, schema },
                            Some(call.name.clone()),
                            Some(SideEffectClass::Read),
                            Some(key),
                            Some(resume_state),
                        )?
                    } else {
                        let spec = spec.expect("gated implies spec");
                        self.raise_interrupt(
                            step,
                            InterruptKind::Approval {
                                action: format!("{} ({})", call.name, spec.side_effect.as_str()),
                                detail: call.arguments.clone(),
                            },
                            Some(call.name.clone()),
                            Some(spec.side_effect),
                            Some(key),
                            Some(resume_state),
                        )?
                    };
                    return Ok(Some(run));
                }
            }
            let result = self.dispatch_once(step, call, step_dispatches)?;
            messages.push(Message::tool_result(&call.id, result));
        }
        Ok(None)
    }

    /// Resolve a parked interrupt if a decision is available:
    /// recorded decision (crash after answering) > supplied answer >
    /// timeout policy. The decision is persisted before it is
    /// applied, so re-entry never re-asks and never re-dispatches.
    fn resolve_pending(
        &mut self,
        plan: &[PlanStep],
    ) -> Result<Option<PendingResolution>, String> {
        let Some(pending) = self.state.pending_interrupt.clone() else {
            return Ok(None);
        };
        let step = plan
            .iter()
            .find(|s| s.id == pending.step_id)
            .cloned()
            .ok_or_else(|| {
                format!("agent loop: pending interrupt for unknown step {}", pending.step_id)
            })?;
        let (decision, by_timeout) = if let Some(d) = &pending.decision {
            (Some(d.clone()), pending.decided_by_timeout)
        } else if let Some(answer) =
            self.config.human_answers.iter().find(|a| a.interrupt_id == pending.id)
        {
            validate_decision(&pending.kind, &answer.decision)?;
            (Some(answer.decision.clone()), false)
        } else {
            (timeout_decision(&pending, unified_core::now_ms() as u64), true)
        };
        let Some(decision) = decision else {
            if pending.decision.is_none() && !self.config.human_answers.is_empty() {
                // Answers were supplied but none matched this
                // interrupt (typo'd id, or answers for another node):
                // record it, or this poll is indistinguishable in the
                // monitor from nobody answering at all. Supplied ids
                // are fingerprinted, never recorded raw.
                let supplied = self.config.human_answers.len();
                point(self.sink(), EventKind::Orchestration, "hitl-answer-unmatched",
                    Outcome::Observed, None, self.task_corr.as_deref(),
                    |e| e.detail_text("task_id", &step.id)
                        .detail_text("interrupt_id", &pending.id)
                        .detail_text("interrupt_kind", pending.kind.as_str())
                        .detail_int("answers_supplied_count", supplied as i64));
            }
            self.evidence("hitl_waiting", Some(&step.id), format!(
                "interrupt {} still waiting for a human answer (kind={})",
                pending.id, pending.kind.as_str()));
            return Ok(Some(PendingResolution::Waiting));
        };
        if pending.decision.is_none() {
            if let Some(p) = &mut self.state.pending_interrupt {
                p.decision = Some(decision.clone());
                p.decided_at_ms = Some(unified_core::now_ms() as u64);
                p.decided_by_timeout = by_timeout;
            }
            self.save()?; // recorded before applying: crash-safe, no re-ask
        }
        self.evidence("hitl_resume", Some(&step.id), format!(
            "interrupt {} decision={} by_timeout={}",
            pending.id, decision.as_str(), by_timeout));
        point(self.sink(), EventKind::Orchestration, "hitl-resume", Outcome::Observed,
            None, self.task_corr.as_deref(),
            |e| e.detail_text("task_id", &step.id)
                .detail_text("interrupt_id", &pending.id)
                .detail_text("interrupt_kind", pending.kind.as_str())
                .detail_text("decision", decision.as_str())
                .detail_bool("by_timeout", by_timeout));
        let fail_step = matches!(&decision, HumanDecision::Rejected(r)
            if r.starts_with("interrupt_timeout_fail_step:"));
        match &pending.kind {
            InterruptKind::StepReview { .. } => {
                self.state.pending_interrupt = None;
                match decision {
                    HumanDecision::Approved => {
                        self.state.human_approved_steps.insert(step.id.clone());
                        self.save()?;
                        Ok(Some(PendingResolution::RunStep(step, None)))
                    }
                    HumanDecision::Input(value) => {
                        self.state.human_approved_steps.insert(step.id.clone());
                        self.state.human_inputs.insert(step.id.clone(), value);
                        self.save()?;
                        Ok(Some(PendingResolution::RunStep(step, None)))
                    }
                    HumanDecision::Rejected(reason) => {
                        self.save()?;
                        Ok(Some(PendingResolution::Terminal(StepOutcome {
                            step_id: step.id.clone(),
                            status: StepStatus::Failed,
                            result: Some(format!("human_rejected: {reason}")),
                            attempts: 0,
                            tool_dispatches: 0,
                            cause_code: Some(if by_timeout {
                                "HUMAN_ANSWER_TIMEOUT_CONFIG".into()
                            } else {
                                "HUMAN_REVIEW_REJECTED_CONFIG".into()
                            }),
                        })))
                    }
                    HumanDecision::Edited(_) => {
                        Err("human answer: edited does not fit a step review".into())
                    }
                }
            }
            InterruptKind::Approval { .. } | InterruptKind::Input { .. } => {
                let mut rs = self.state.resume_state.clone().ok_or_else(|| {
                    "agent loop: pending tool interrupt without resume state (corrupt checkpoint)"
                        .to_string()
                })?;
                let call = rs.remaining_calls.first().cloned().ok_or_else(|| {
                    "agent loop: pending tool interrupt without a gated call".to_string()
                })?;
                if fail_step {
                    self.state.pending_interrupt = None;
                    self.state.resume_state = None;
                    self.save()?;
                    return Ok(Some(PendingResolution::Terminal(StepOutcome {
                        step_id: step.id.clone(),
                        status: StepStatus::Failed,
                        result: Some(
                            "human_timeout: no answer before the deadline; step failed".into()),
                        attempts: rs.attempt + 1,
                        tool_dispatches: rs.step_dispatches,
                        cause_code: Some("HUMAN_ANSWER_TIMEOUT_CONFIG".into()),
                    })));
                }
                let result = match &decision {
                    HumanDecision::Approved => {
                        self.dispatch_once(&step, &call, &mut rs.step_dispatches)?
                    }
                    HumanDecision::Edited(arguments) => {
                        self.evidence("hitl_edited", Some(&step.id), format!(
                            "tool={} arguments edited by human: {}",
                            call.name, snippet(&arguments.to_string(), 160)));
                        let mut edited = call.clone();
                        edited.arguments = arguments.clone();
                        self.dispatch_once(&step, &edited, &mut rs.step_dispatches)?
                    }
                    HumanDecision::Input(value) => value.to_string(),
                    HumanDecision::Rejected(reason) => format!(
                        "ERROR: human_rejected: {reason}; tool {} was not dispatched",
                        call.name
                    ),
                };
                self.state.pending_interrupt = None;
                rs.messages.push(Message::tool_result(&call.id, result));
                rs.remaining_calls.remove(0);
                self.state.resume_state = None;
                self.save()?;
                Ok(Some(PendingResolution::RunStep(step, Some(rs))))
            }
        }
    }

    fn run_step_from(
        &mut self,
        step: &PlanStep,
        resume: Option<ResumeState>,
    ) -> Result<StepRun, String> {
        let mut user = format!("# Step {}: {}\n\n{}", step.id, step.title, step.prompt);
        if !step.depends_on.is_empty() {
            user.push_str("\n\n## Results from dependency steps\n");
            for dep in &step.depends_on {
                let result = self
                    .state
                    .outcomes
                    .get(dep)
                    .and_then(|o| o.result.clone())
                    .unwrap_or_default();
                user.push_str(&format!("\n### {dep}\n{result}\n"));
            }
        }
        if let Some(input) = self.state.human_inputs.get(&step.id) {
            user.push_str(&format!("\n\n## Human input\n{input}\n"));
        }
        let (mut messages, start_attempt, mut step_dispatches, mut pending_calls, start_rounds) =
            match resume {
                Some(rs) => {
                    self.evidence("step_resumed", Some(&step.id), format!(
                        "resuming after human answer: attempt={} remaining_calls={}",
                        rs.attempt, rs.remaining_calls.len()));
                    (rs.messages, rs.attempt, rs.step_dispatches, rs.remaining_calls, rs.tool_rounds)
                }
                None => (
                    vec![
                        Message::system(self.config.system_prompt.clone()),
                        Message::user(user),
                    ],
                    0,
                    0,
                    Vec::new(),
                    0,
                ),
            };
        self.evidence("step_started", Some(&step.id), step.title.clone());

        for attempt in start_attempt..=self.config.max_repairs_per_step {
            let attempts_used = attempt + 1;
            let mut tool_rounds = if attempt == start_attempt { start_rounds } else { 0 };
            if attempt == start_attempt && !pending_calls.is_empty() {
                let calls = std::mem::take(&mut pending_calls);
                if let Some(control) = self.drain_calls(
                    step, &calls, &mut messages, attempt, tool_rounds, &mut step_dispatches,
                )? {
                    return Ok(control);
                }
            }
            loop {
                let response = match self.call_model(
                    step,
                    attempt,
                    &messages,
                    attempts_used,
                    step_dispatches,
                ) {
                    Ok(r) => r,
                    Err(control) => return Ok(control),
                };
                // A reply that arrives after the per-attempt deadline
                // (or after a fail-fast abandon) is late: accepting it
                // would complete a node that already timed out / was
                // abandoned, with no timeout event in the monitor.
                // User cancellation stays graceful: an in-flight reply
                // may still complete its step, then the run stops.
                if matches!(
                    self.cancel.cancel_reason(),
                    Some(CancelReason::Deadline) | Some(CancelReason::FailFast)
                ) {
                    self.evidence(
                        "late_reply_discarded",
                        Some(&step.id),
                        "model reply arrived after deadline/fail-fast; step not completed",
                    );
                    return Ok(StepRun::Cancelled);
                }

                let refusal = response.refusal.clone().or_else(|| {
                    match response.finish_reason.as_deref() {
                        Some("refusal") | Some("content_filter") => {
                            Some(format!("finish_reason={}", response.finish_reason.as_deref().unwrap()))
                        }
                        _ => None,
                    }
                });
                if let Some(reason) = refusal {
                    self.evidence("provider_refusal", Some(&step.id), reason.clone());
                    return Ok(StepRun::Terminal(StepOutcome {
                        step_id: step.id.clone(),
                        status: StepStatus::Failed,
                        result: Some(format!("refusal: {reason}")),
                        attempts: attempts_used,
                        tool_dispatches: step_dispatches,
                        cause_code: Some("TASK_PROVIDER_REFUSED".to_string()),
                    }));
                }

                if !response.tool_calls.is_empty() {
                    if tool_rounds >= self.config.max_tool_rounds_per_step {
                        self.evidence(
                            "tool_round_budget",
                            Some(&step.id),
                            format!(
                                "tool round budget {} exhausted; {} further call(s) not dispatched",
                                self.config.max_tool_rounds_per_step,
                                response.tool_calls.len()
                            ),
                        );
                        point(self.sink(), EventKind::Dispatch, "tool-round-budget",
                            Outcome::Failed,
                            Some(Cause::new("TOOL_ROUND_BUDGET_EXHAUSTED_CONFIG")),
                            self.task_corr.as_deref(),
                            |e| e.detail_text("task_id", &step.id)
                                .detail_int("tool_rounds", tool_rounds as i64)
                                .detail_int("max_tool_rounds",
                                    self.config.max_tool_rounds_per_step as i64)
                                .detail_int("undispatched_calls",
                                    response.tool_calls.len() as i64));
                        return Ok(StepRun::Terminal(StepOutcome {
                            step_id: step.id.clone(),
                            status: StepStatus::Failed,
                            result: Some(format!(
                                "tool_round_budget_exhausted: {} rounds",
                                self.config.max_tool_rounds_per_step
                            )),
                            attempts: attempts_used,
                            tool_dispatches: step_dispatches,
                            cause_code: Some(
                                "TOOL_ROUND_BUDGET_EXHAUSTED_CONFIG".to_string()),
                        }));
                    }
                    tool_rounds += 1;
                    messages.push(Message::assistant_tool_calls(response.tool_calls.clone()));
                    if let Some(control) = self.drain_calls(
                        step,
                        &response.tool_calls.clone(),
                        &mut messages,
                        attempt,
                        tool_rounds,
                        &mut step_dispatches,
                    )? {
                        return Ok(control);
                    }
                    continue;
                }

                // Final text for this attempt: verifier gate. The
                // assurance pass itself runs recording-disabled; this
                // gate pair (with task/attempt context) is the record.
                let text = response.content.clone().unwrap_or_default();
                let gate_op = MonitorOp::begin(
                    self.sink(), EventKind::Orchestration, "verifier-gate",
                    self.task_corr.as_deref(),
                    |e| e.detail_text("task_id", &step.id)
                        .detail_int("attempt", attempt as i64)
                        .detail_int("criteria_count", step.criteria.len() as i64)
                        .detail_fingerprint("result_fingerprint", &text),
                );
                let gate_corr = gate_op.correlation_id().to_string();
                let report = verify_with(&text, &AssuranceConfig {
                    criteria: step.criteria.clone(),
                    bug_monitor: MonitorSink::Disabled,
                    ..Default::default()
                });
                if report.passed {
                    self.evidence(
                        "verifier_passed",
                        Some(&step.id),
                        format!("attempt={attempt} result: {}", snippet(&text, 200)),
                    );
                    gate_op.finish(Outcome::Ok, None, |e| {
                        e.detail_text("task_id", &step.id)
                            .detail_int("attempt", attempt as i64)
                    });
                    return Ok(StepRun::Terminal(StepOutcome {
                        step_id: step.id.clone(),
                        status: StepStatus::Completed,
                        result: Some(text),
                        attempts: attempts_used,
                        tool_dispatches: step_dispatches,
                        cause_code: None,
                    }));
                }
                let failures = report.failures();
                self.evidence(
                    "verifier_rejected",
                    Some(&step.id),
                    format!("attempt={attempt} failures={failures:?}"),
                );
                let faults = layer_faults(&report);
                for fault in &faults {
                    point(self.sink(), EventKind::Orchestration, "verifier-layer",
                        Outcome::Failed, Some(Cause::new(fault.cause_code)),
                        Some(&gate_corr),
                        |e| {
                            let mut e = e.detail_text("task_id", &step.id)
                                .detail_int("attempt", attempt as i64)
                                .detail_text("layer", &fault.layer)
                                .detail_text("failure_kinds", &fault.kinds.join(","))
                                .detail_int("failures_count", fault.failures as i64);
                            if let Some(kind) = &fault.secret_kind {
                                e = e.detail_text("secret_kind", kind);
                            }
                            if let Some(offset) = fault.secret_byte_offset {
                                e = e.detail_int("secret_byte_offset", offset as i64);
                            }
                            e
                        });
                }
                let cause_code = faults.first()
                    .map(|f| f.cause_code.to_string())
                    .unwrap_or_else(|| "VERIFIER_REJECTED_INTERNAL".to_string());
                let will_repair = attempt < self.config.max_repairs_per_step;
                gate_op.fail(Cause::new(cause_code.clone()), Outcome::Failed, |e| {
                    e.detail_text("task_id", &step.id)
                        .detail_int("attempt", attempt as i64)
                        .detail_bool("will_repair", will_repair)
                        .detail_int("failed_layers_count", faults.len() as i64)
                });
                if attempt >= self.config.max_repairs_per_step {
                    return Ok(StepRun::Terminal(StepOutcome {
                        step_id: step.id.clone(),
                        status: StepStatus::Failed,
                        result: Some(format!(
                            "verifier_rejected after {} attempt(s): {}",
                            attempts_used,
                            failures.join("; ")
                        )),
                        attempts: attempts_used,
                        tool_dispatches: step_dispatches,
                        cause_code: Some(cause_code),
                    }));
                }
                self.state.repairs += 1;
                messages.push(Message::assistant(text));
                messages.push(Message::user(format!(
                    "Your previous result was rejected by the verifier:\n{}\n\
                     Repair it and give the corrected final result for this step.",
                    failures
                        .iter()
                        .map(|f| format!("- {f}"))
                        .collect::<Vec<_>>()
                        .join("\n")
                )));
                break; // next repair attempt, conversation preserved
            }
        }
        unreachable!("repair loop always returns within max_repairs_per_step + 1 attempts")
    }
}

/// Run (or resume) the agent loop over `plan`.
///
/// Returns `Err` only for caller/checkpoint problems (invalid plan,
/// checkpoint for a different plan, checkpoint write failure). Step
/// failures, refusals, cancellation and budget exhaustion are reported
/// in [`LoopOutcome::status`] with the full evidence trail.
pub fn run_agent_loop(
    plan: &[PlanStep],
    provider: &dyn ModelProvider,
    tools: &dyn ToolRegistry,
    config: &AgentLoopConfig,
    cancel: &CancellationToken,
) -> Result<LoopOutcome, String> {
    run_agent_loop_inner(plan, provider, tools, config, cancel, None)
}

/// Resume a run parked on a human interrupt with the human's answer.
/// Equivalent to `run_agent_loop` with the answer added to the
/// config; the checkpoint must be configured so the pending question
/// and resume state can be loaded. A mismatched interrupt id leaves
/// the run parked (`Interrupted`); a decision kind that does not fit
/// the question is an error and nothing is dispatched.
pub fn resume_agent_loop(
    plan: &[PlanStep],
    provider: &dyn ModelProvider,
    tools: &dyn ToolRegistry,
    config: &AgentLoopConfig,
    cancel: &CancellationToken,
    answer: HumanAnswer,
) -> Result<LoopOutcome, String> {
    let mut config = config.clone();
    config.human_answers.push(answer);
    run_agent_loop_inner(plan, provider, tools, &config, cancel, None)
}

/// The pending human question in a checkpoint file, without running
/// anything (CLI/console listing surface).
pub fn pending_interrupt_at(path: &Path) -> Result<Option<PendingInterrupt>, String> {
    Ok(LoopCheckpoint::load_from(path)?.pending_interrupt)
}

fn run_agent_loop_inner(
    plan: &[PlanStep],
    provider: &dyn ModelProvider,
    tools: &dyn ToolRegistry,
    config: &AgentLoopConfig,
    cancel: &CancellationToken,
    parent_corr: Option<&str>,
) -> Result<LoopOutcome, String> {
    Ok(run_agent_loop_inner_state(plan, provider, tools, config, cancel, parent_corr, None)?.0)
}

/// Like [`run_agent_loop_inner`] but carries the loop checkpoint
/// state in memory. DAG node retries without a checkpoint directory
/// use this so the exactly-once dispatch ledger, evidence and budget
/// survive a retry exactly as they do with a checkpoint file —
/// previously a no-checkpoint retry started from a blank ledger and
/// re-dispatched tool calls the first attempt had already made.
fn run_agent_loop_inner_state(
    plan: &[PlanStep],
    provider: &dyn ModelProvider,
    tools: &dyn ToolRegistry,
    config: &AgentLoopConfig,
    cancel: &CancellationToken,
    parent_corr: Option<&str>,
    initial_state: Option<LoopCheckpoint>,
) -> Result<(LoopOutcome, LoopCheckpoint), String> {
    let sink = &config.bug_monitor;
    let run_op = MonitorOp::begin(sink, EventKind::Orchestration, "agent-run", parent_corr, |e| {
        e.detail_int("plan_steps_count", plan.len() as i64)
            .detail_text("provider", provider.name())
            .detail_bool("checkpoint_configured", config.checkpoint_path.is_some())
    });
    let run_corr = run_op.correlation_id().to_string();
    if let Err(fault) = validate_plan_inner(plan) {
        run_op.fail(Cause::new(fault.code), Outcome::Failed, |e| {
            let mut e = e;
            if let Some(id) = &fault.step_id {
                e = e.detail_text("task_id", id);
            }
            if let Some(id) = &fault.dependency_id {
                e = e.detail_text("dependency_id", id);
            }
            e
        });
        return Err(fault.message);
    }
    if config.effective_max_calls() == 0 {
        run_op.fail(
            Cause::new("AGENT_MODEL_CALL_BUDGET_INVALID_CONFIG"),
            Outcome::Failed,
            |e| e.detail_int("max_model_calls", 0),
        );
        return Err("agent loop: max_model_calls must be at least 1".into());
    }
    if let Err(msg) = config.budget.validate() {
        run_op.fail(Cause::new("AGENT_BUDGET_INVALID_CONFIG"), Outcome::Failed, |e| {
            e.detail_fingerprint("error_fingerprint", &msg)
        });
        return Err(msg);
    }

    let mut state = LoopCheckpoint::fresh(plan);
    if let Some(identity) = &config.checkpoint_identity {
        state.plan_fingerprint = identity.clone();
    }
    let mut resumed = false;
    if let Some(initial) = initial_state {
        if initial.plan_fingerprint != state.plan_fingerprint {
            run_op.fail(
                Cause::new("CHECKPOINT_PLAN_FINGERPRINT_MISMATCH_CONFIG"),
                Outcome::Failed,
                |e| e.detail_text("checkpoint_fingerprint", &initial.plan_fingerprint)
                    .detail_text("plan_fingerprint", &state.plan_fingerprint),
            );
            return Err(
                "agent loop: carried state belongs to a different plan; refusing to mix state"
                    .into(),
            );
        }
        state = initial;
        resumed = true;
    } else if let Some(path) = &config.checkpoint_path {
        // Primary OR backup: a crash in the Windows replace window
        // leaves only the backup, and that is a resume, not a fresh
        // start that would re-dispatch completed tool calls.
        if config.resume && (path.exists() || LoopCheckpoint::backup_path(path).exists()) {
            let loaded = match LoopCheckpoint::load_from_with_monitor_coded(path, sink) {
                Ok(loaded) => loaded,
                Err((code, msg)) => {
                    // Exact fault already recorded by the load pair;
                    // the run close repeats its code for attribution
                    // (never a generic io mask over checksum/parse).
                    run_op.fail(Cause::new(code), Outcome::Failed, |e| {
                        e.detail_fingerprint("error_fingerprint", &msg)
                    });
                    return Err(msg);
                }
            };
            if loaded.plan_fingerprint != state.plan_fingerprint {
                let msg = format!(
                    "agent loop: checkpoint {} belongs to a different plan \
                     (fingerprint {} != {}); refusing to mix state",
                    path.display(),
                    loaded.plan_fingerprint,
                    state.plan_fingerprint
                );
                run_op.fail(
                    Cause::new("CHECKPOINT_PLAN_FINGERPRINT_MISMATCH_CONFIG"),
                    Outcome::Failed,
                    |e| e.detail_text("checkpoint_fingerprint", &loaded.plan_fingerprint)
                        .detail_text("plan_fingerprint", &state.plan_fingerprint),
                );
                return Err(msg);
            }
            for id in loaded.outcomes.keys() {
                if !plan.iter().any(|s| &s.id == id) {
                    let msg = format!(
                        "agent loop: checkpoint {} has outcome for unknown step {id}",
                        path.display()
                    );
                    run_op.fail(
                        Cause::new("CHECKPOINT_UNKNOWN_STEP_OUTCOME_CONFIG"),
                        Outcome::Failed,
                        |e| e.detail_text("task_id", id),
                    );
                    return Err(msg);
                }
            }
            state = loaded;
            resumed = true;
        }
    }

    // Legacy checkpoint (pre-ledger): seed call count so budget caps
    // account for calls already spent.
    if state.budget.calls == 0 && state.model_calls > 0 {
        state.budget.calls = state.model_calls as u64;
    }
    let budget_base_wall_ms = state.budget.accumulated_wall_ms;
    let mut runner = Runner {
        config,
        provider,
        tools,
        cancel,
        state,
        newly_completed: 0,
        task_corr: None,
        run_started: Instant::now(),
        budget_base_wall_ms,
    };
    if resumed {
        let done: Vec<String> = runner
            .state
            .outcomes
            .values()
            .filter(|o| o.status == StepStatus::Completed)
            .map(|o| o.step_id.clone())
            .collect();
        let recovered = runner.state.recovered_from_backup;
        let generation = runner.state.generation;
        runner.evidence(
            "resumed",
            None,
            format!(
                "checkpoint resumed{}; completed steps skipped: {done:?}",
                if recovered {
                    format!(" from previous-generation backup (generation {generation}); primary was corrupt")
                } else {
                    String::new()
                }
            ),
        );
        point(sink, EventKind::Storage, "checkpoint-resume", Outcome::Observed, None,
            Some(&run_corr), |e| {
                e.detail_bool("resumed", true)
                    .detail_bool("recovered_from_backup", recovered)
                    .detail_int("generation", generation as i64)
                    .detail_int("skipped_completed_count", done.len() as i64)
                    .detail_int("outcomes_count", runner.state.outcomes.len() as i64)
                    .detail_int("dispatched_count", runner.state.dispatched.len() as i64)
            });
    } else {
        runner.evidence(
            "run_started",
            None,
            format!("plan steps={} provider={}", plan.len(), provider.name()),
        );
    }
    if let Err(msg) = runner.save() {
        run_op.fail(Cause::new("CHECKPOINT_SAVE_FILE_IO"), Outcome::Failed, |e| {
            e.detail_fingerprint("error_fingerprint", &msg)
        });
        return Err(msg);
    }

    let status = loop {
        if plan.iter().all(|s| runner.is_completed(&s.id)) {
            runner.evidence("run_completed", None, "all steps completed and verified");
            break LoopStatus::Completed;
        }
        if cancel.is_cancelled() {
            runner.evidence("run_cancelled", None, "cancellation token set");
            break LoopStatus::Cancelled;
        }
        // Parked human interrupt: apply a decision if one is
        // available (answer / recorded / timeout), else stay parked
        // without spending a model call.
        let mut forced: Option<(PlanStep, Option<ResumeState>)> = None;
        match runner.resolve_pending(plan) {
            Ok(None) => {}
            Ok(Some(PendingResolution::Waiting)) => break LoopStatus::Interrupted,
            Ok(Some(PendingResolution::RunStep(step, rs))) => forced = Some((step, rs)),
            Ok(Some(PendingResolution::Terminal(outcome))) => {
                runner.evidence("step_failed", Some(&outcome.step_id),
                    outcome.result.clone().unwrap_or_default());
                runner.state.outcomes.insert(outcome.step_id.clone(), outcome);
                if let Err(msg) = runner.save() {
                    run_op.fail(Cause::new("CHECKPOINT_SAVE_FILE_IO"), Outcome::Failed, |e| {
                        e.detail_fingerprint("error_fingerprint", &msg)
                    });
                    return Err(msg);
                }
                continue;
            }
            Err(msg) => {
                run_op.fail(Cause::new("HUMAN_ANSWER_INVALID_CONFIG"), Outcome::Failed, |e| {
                    e.detail_fingerprint("error_fingerprint", &msg)
                });
                return Err(msg);
            }
        }
        if forced.is_none() {
        if let Some(limit) = config.max_steps_per_run {
            if runner.newly_completed >= limit {
                runner.evidence(
                    "run_paused",
                    None,
                    format!("step slice limit {limit} reached; resume to continue"),
                );
                break LoopStatus::Paused;
            }
        }
        let ready: Vec<&PlanStep> = plan
            .iter()
            .filter(|s| {
                !runner.is_terminal(&s.id)
                    && s.depends_on.iter().all(|d| runner.is_completed(d))
            })
            .collect();
        if ready.is_empty() {
            // Everything left is blocked by a failed/blocked dependency.
            for step in plan {
                if !runner.is_terminal(&step.id) {
                    runner.evidence(
                        "step_blocked",
                        Some(&step.id),
                        "dependency failed or blocked; not run (fail-closed)",
                    );
                    let blocked_by = step.depends_on.iter()
                        .find(|d| !runner.is_completed(d))
                        .cloned().unwrap_or_default();
                    point(sink, EventKind::Orchestration, "agent-task", Outcome::Failed,
                        Some(dependency_blocked_cause()), Some(&run_corr),
                        |e| e.detail_text("task_id", &step.id)
                            .detail_text("blocked_by_task_id", &blocked_by)
                            .detail_bool("dispatched", false));
                    runner.state.outcomes.insert(
                        step.id.clone(),
                        StepOutcome {
                            step_id: step.id.clone(),
                            status: StepStatus::Blocked,
                            result: Some("blocked: dependency did not complete".into()),
                            attempts: 0,
                            tool_dispatches: 0,
                            cause_code: Some(dependency_blocked_cause().code),
                        },
                    );
                }
            }
            runner.evidence("run_failed", None, "one or more steps failed/blocked");
            break LoopStatus::Failed;
        }
        forced = Some((ready[0].clone(), None));
        }

        let (step, resume_state) = forced.expect("forced step selected");
        // Static interrupt_before gate (skipped for a resumed step and
        // for a step a human already approved).
        if resume_state.is_none()
            && step.interrupt_before
            && !runner.state.human_approved_steps.contains(&step.id)
        {
            if !config.hitl_enabled {
                runner.evidence("hitl_gate_refused", Some(&step.id),
                    "step requires human review but hitl_enabled=false; not run");
                runner.state.outcomes.insert(step.id.clone(), StepOutcome {
                    step_id: step.id.clone(),
                    status: StepStatus::Failed,
                    result: Some(
                        "human_review_required: step is flagged interrupt_before                          and human-in-the-loop is disabled; not run".into()),
                    attempts: 0,
                    tool_dispatches: 0,
                    cause_code: Some("HUMAN_REVIEW_REQUIRED_CONFIG".into()),
                });
                if let Err(msg) = runner.save() {
                    run_op.fail(Cause::new("CHECKPOINT_SAVE_FILE_IO"), Outcome::Failed, |e| {
                        e.detail_fingerprint("error_fingerprint", &msg)
                    });
                    return Err(msg);
                }
                continue;
            }
            match runner.raise_interrupt(
                &step,
                InterruptKind::StepReview { title: step.title.clone() },
                None,
                None,
                None,
                None,
            ) {
                Ok(_) => break LoopStatus::Interrupted,
                Err(msg) => {
                    run_op.fail(Cause::new("CHECKPOINT_SAVE_FILE_IO"), Outcome::Failed, |e| {
                        e.detail_fingerprint("error_fingerprint", &msg)
                    });
                    return Err(msg);
                }
            }
        }
        let task_op = MonitorOp::begin(
            sink, EventKind::Orchestration, "agent-task", Some(&run_corr),
            |e| e.detail_text("task_id", &step.id)
                .detail_int("dependency_count", step.depends_on.len() as i64)
                .detail_int("criteria_count", step.criteria.len() as i64),
        );
        runner.task_corr = Some(task_op.correlation_id().to_string());
        let step_result = runner.run_step_from(&step, resume_state);
        runner.task_corr = None;
        match step_result {
            Err(msg) => {
                // Checkpoint write failure mid-step (already recorded
                // at the save site); close task + run with that cause.
                task_op.fail(Cause::new("CHECKPOINT_SAVE_FILE_IO"), Outcome::Failed, |e| {
                    e.detail_text("task_id", &step.id)
                        .detail_fingerprint("error_fingerprint", &msg)
                });
                run_op.fail(Cause::new("CHECKPOINT_SAVE_FILE_IO"), Outcome::Failed, |e| {
                    e.detail_text("task_id", &step.id)
                        .detail_fingerprint("error_fingerprint", &msg)
                });
                return Err(msg);
            }
            Ok(StepRun::Terminal(outcome)) => {
                let completed = outcome.status == StepStatus::Completed;
                runner.evidence(
                    if completed { "step_completed" } else { "step_failed" },
                    Some(&step.id),
                    outcome
                        .result
                        .as_deref()
                        .map(|r| snippet(r, 200))
                        .unwrap_or_default(),
                );
                if completed {
                    let result_text = outcome.result.clone().unwrap_or_default();
                    task_op.finish(Outcome::Ok, None, |e| {
                        e.detail_text("task_id", &step.id)
                            .detail_int("attempts", outcome.attempts as i64)
                            .detail_int("tool_dispatches", outcome.tool_dispatches as i64)
                            .detail_fingerprint("result_fingerprint", &result_text)
                    });
                } else {
                    let cause = outcome.cause_code.clone()
                        .map(Cause::new)
                        .unwrap_or_else(|| classify_failure_text(
                            outcome.result.as_deref().unwrap_or_default()));
                    let outcome_kind = outcome_for_cause(&cause);
                    let result_text = outcome.result.clone().unwrap_or_default();
                    task_op.fail(cause, outcome_kind, |e| {
                        e.detail_text("task_id", &step.id)
                            .detail_int("attempts", outcome.attempts as i64)
                            .detail_int("tool_dispatches", outcome.tool_dispatches as i64)
                            .detail_fingerprint("error_fingerprint", &result_text)
                    });
                }
                runner.state.outcomes.insert(step.id.clone(), outcome);
                if completed {
                    runner.newly_completed += 1;
                }
                if let Err(msg) = runner.save() {
                    run_op.fail(Cause::new("CHECKPOINT_SAVE_FILE_IO"), Outcome::Failed, |e| {
                        e.detail_text("task_id", &step.id)
                            .detail_fingerprint("error_fingerprint", &msg)
                    });
                    return Err(msg);
                }
            }
            Ok(StepRun::Cancelled) => {
                runner.evidence("run_cancelled", Some(&step.id), "cancelled mid-step");
                task_op.fail(cancelled_cause(), Outcome::Abandoned, |e| {
                    e.detail_text("task_id", &step.id)
                });
                break LoopStatus::Cancelled;
            }
            Ok(StepRun::BudgetExhausted) => {
                task_op.finish(Outcome::Observed, Some(budget_cause()), |e| {
                    e.detail_text("task_id", &step.id)
                        .detail_text("status", "budget_exhausted")
                });
                break LoopStatus::BudgetExhausted;
            }
            Ok(StepRun::Interrupted) => {
                task_op.finish(Outcome::Observed, None, |e| {
                    e.detail_text("task_id", &step.id)
                        .detail_text("status", "interrupted")
                });
                break LoopStatus::Interrupted;
            }
        }
    };
    if let Err(msg) = runner.save() {
        run_op.fail(Cause::new("CHECKPOINT_SAVE_FILE_IO"), Outcome::Failed, |e| {
            e.detail_fingerprint("error_fingerprint", &msg)
        });
        return Err(msg);
    }

    // Final text: last completed sink step in plan order.
    let has_dependents: std::collections::HashSet<&str> = plan
        .iter()
        .flat_map(|s| s.depends_on.iter().map(|d| d.as_str()))
        .collect();
    let final_text = plan
        .iter()
        .rev()
        .filter(|s| !has_dependents.contains(s.id.as_str()))
        .find_map(|s| {
            runner
                .state
                .outcomes
                .get(&s.id)
                .filter(|o| o.status == StepStatus::Completed)
                .and_then(|o| o.result.clone())
        });

    let mut steps = runner.state.outcomes.clone();
    for step in plan {
        steps.entry(step.id.clone()).or_insert(StepOutcome {
            step_id: step.id.clone(),
            status: StepStatus::Pending,
            result: None,
            attempts: 0,
            tool_dispatches: 0,
            cause_code: None,
        });
    }

    let counts = |e: unified_core::bug_monitor::BugEvent| {
        e.detail_int("model_calls", runner.state.model_calls as i64)
            .detail_int("tool_dispatches", runner.state.tool_dispatches as i64)
            .detail_int("tool_cache_hits", runner.state.tool_cache_hits as i64)
            .detail_int("repairs", runner.state.repairs as i64)
            .detail_int("tokens", runner.state.budget.total_tokens() as i64)
            .detail_int("estimated_tokens", runner.state.budget.estimated_tokens as i64)
            .detail_int("cost_micro_usd", runner.state.budget.cost_micro_usd as i64)
            .detail_bool("resumed", resumed)
    };
    match status {
        LoopStatus::Completed => run_op.finish(Outcome::Ok, None, |e| {
            counts(e).detail_text("status", "completed")
        }),
        LoopStatus::Paused => run_op.finish(Outcome::Observed, None, |e| {
            counts(e).detail_text("status", "paused")
        }),
        LoopStatus::BudgetExhausted => {
            run_op.finish(Outcome::Observed, Some(budget_cause()), |e| {
                counts(e).detail_text("status", "budget_exhausted")
            })
        }
        LoopStatus::Interrupted => run_op.finish(Outcome::Observed, None, |e| {
            counts(e).detail_text("status", "interrupted")
        }),
        LoopStatus::Cancelled => run_op.fail(cancelled_cause(), Outcome::Abandoned, |e| {
            counts(e).detail_text("status", "cancelled")
        }),
        LoopStatus::Failed => {
            // Root cause: first failed step in plan order.
            let cause = plan.iter()
                .filter_map(|s| steps.get(&s.id))
                .find(|o| o.status == StepStatus::Failed)
                .and_then(|o| o.cause_code.clone())
                .map(Cause::new)
                .unwrap_or_else(dependency_blocked_cause);
            let outcome = outcome_for_cause(&cause);
            run_op.fail(cause, outcome, |e| counts(e).detail_text("status", "failed"));
        }
    }

    let outcome = LoopOutcome {
        status,
        steps,
        final_text,
        evidence: runner.state.evidence.clone(),
        model_calls: runner.state.model_calls,
        tool_dispatches: runner.state.tool_dispatches,
        tool_cache_hits: runner.state.tool_cache_hits,
        repairs: runner.state.repairs,
        checkpoint_path: config.checkpoint_path.clone(),
        pending_interrupt: runner.state.pending_interrupt.clone(),
        budget: runner.state.budget.report(&config.budget, runner.wall_ms()),
    };
    Ok((outcome, runner.state.clone()))
}

// ---------------------------------------------------------------------------
// Agent factory (Matrix `agent-factory` role): roles + capability profiles
// ---------------------------------------------------------------------------
//
// A factory spawns named agents. Each agent carries a role and an
// enforceable capability profile: a tool allowlist (enforced both in the
// specs the model sees AND at dispatch, so an invented/forbidden tool
// call is refused before it can reach the inner registry), plus caps on
// tool rounds / verifier repairs / provider retries that clamp (never
// widen) the base loop config, and a role system prompt appended to the
// base prompt. Spawning an unknown name fails closed.

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum AgentRole {
    Planner,
    Researcher,
    Coder,
    Reviewer,
    Executor,
    Summarizer,
    Custom(String),
}

impl AgentRole {
    pub fn as_str(&self) -> &str {
        match self {
            AgentRole::Planner => "planner",
            AgentRole::Researcher => "researcher",
            AgentRole::Coder => "coder",
            AgentRole::Reviewer => "reviewer",
            AgentRole::Executor => "executor",
            AgentRole::Summarizer => "summarizer",
            AgentRole::Custom(name) => name,
        }
    }
    fn default_prompt(&self) -> &'static str {
        match self {
            AgentRole::Planner => {
                "Role: planner. Break the step into a concrete, ordered plan; do not invent tool results."
            }
            AgentRole::Researcher => {
                "Role: researcher. Gather evidence with the available tools and cite what you found."
            }
            AgentRole::Coder => {
                "Role: coder. Produce correct, minimal code or edits and verify them with tools when available."
            }
            AgentRole::Reviewer => {
                "Role: reviewer. Check the work against the criteria; name every defect precisely, approve only what passes."
            }
            AgentRole::Executor => {
                "Role: executor. Carry the step out with tools, then report exactly what was done."
            }
            AgentRole::Summarizer => {
                "Role: summarizer. Compress the dependency results faithfully; add nothing that is not in them."
            }
            AgentRole::Custom(_) => "Role: custom agent. Follow the step prompt exactly.",
        }
    }
}

/// Enforceable limits for one agent. `allowed_tools: None` = every tool
/// in the registry; `Some(vec![])` = no tools at all.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CapabilityProfile {
    pub allowed_tools: Option<Vec<String>>,
    pub max_tool_rounds: usize,
    pub max_repairs: usize,
    pub max_provider_retries: usize,
    pub system_prompt: String,
}

impl CapabilityProfile {
    pub fn unrestricted() -> Self {
        Self {
            allowed_tools: None,
            max_tool_rounds: usize::MAX,
            max_repairs: usize::MAX,
            max_provider_retries: usize::MAX,
            system_prompt: String::new(),
        }
    }
    pub fn no_tools() -> Self {
        Self { allowed_tools: Some(Vec::new()), max_tool_rounds: 0, ..Self::unrestricted() }
    }
    pub fn only_tools(tools: &[&str]) -> Self {
        Self {
            allowed_tools: Some(tools.iter().map(|s| s.to_string()).collect()),
            ..Self::unrestricted()
        }
    }
    /// Fail-closed profile validation for factory registration and
    /// template import: tool names are exact, unique and sane; a
    /// no-tools profile cannot also promise tool rounds.
    pub fn validate(&self) -> Result<(), String> {
        if self.system_prompt.chars().count() > 20_000 {
            return Err("capability profile: system prompt exceeds 20000 chars".into());
        }
        if let Some(tools) = &self.allowed_tools {
            // An empty allowlist with tool rounds > 0 is a
            // legitimate "attempts are refused at dispatch" profile;
            // rounds = 0 instead fails the step on any attempt.
            let mut seen = BTreeSet::new();
            for tool in tools {
                if tool.trim().is_empty()
                    || tool.trim() != tool
                    || tool.chars().any(|c| c.is_control())
                    || tool.chars().count() > 128
                {
                    return Err(format!("capability profile: invalid tool name {tool:?}"));
                }
                if !seen.insert(tool.as_str()) {
                    return Err(format!("capability profile: duplicate tool {tool}"));
                }
            }
        }
        Ok(())
    }
    pub fn allows(&self, tool: &str) -> bool {
        match &self.allowed_tools {
            None => true,
            Some(list) => list.iter().any(|t| t == tool),
        }
    }
    /// Clamp `base` by this profile (caps only ever narrow) and append
    /// the role prompt. Checkpoint/budget fields stay the caller's.
    fn clamp(&self, base: &AgentLoopConfig, role: &AgentRole) -> AgentLoopConfig {
        let mut cfg = base.clone();
        cfg.max_tool_rounds_per_step = cfg.max_tool_rounds_per_step.min(self.max_tool_rounds);
        cfg.max_repairs_per_step = cfg.max_repairs_per_step.min(self.max_repairs);
        cfg.max_provider_retries = cfg.max_provider_retries.min(self.max_provider_retries);
        let role_prompt = if self.system_prompt.trim().is_empty() {
            role.default_prompt().to_string()
        } else {
            self.system_prompt.clone()
        };
        cfg.system_prompt = format!("{}\n{role_prompt}", base.system_prompt);
        cfg
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentSpec {
    pub name: String,
    pub role: AgentRole,
    pub profile: CapabilityProfile,
    /// Preferred model id hint for the caller's provider routing; the
    /// loop itself never switches models on its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_hint: Option<String>,
    /// Template-suggested per-run budget. Spawn intersects it with
    /// the caller budget (never widens either side).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_budget: Option<BudgetLimits>,
    /// Template-suggested node retry policy (DAG pattern applies it
    /// when the node itself does not set one).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_retry: Option<RetryPolicy>,
    /// Template default verifier criteria for this agent's output.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub default_criteria: Vec<String>,
}

impl AgentSpec {
    pub fn new(name: &str, role: AgentRole, profile: CapabilityProfile) -> Self {
        Self {
            name: name.to_string(),
            role,
            profile,
            model_hint: None,
            suggested_budget: None,
            suggested_retry: None,
            default_criteria: Vec::new(),
        }
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty()
            || self.name.trim() != self.name
            || self.name.chars().any(|c| c.is_control())
            || self.name.chars().count() > 128
        {
            return Err(format!("agent factory: invalid agent name {:?}", self.name));
        }
        if let AgentRole::Custom(role) = &self.role {
            if role.trim().is_empty() || role.trim() != role {
                return Err(format!("agent factory: agent {} has an invalid custom role", self.name));
            }
        }
        self.profile.validate()
            .map_err(|e| format!("agent factory: agent {}: {e}", self.name))?;
        if let Some(budget) = &self.suggested_budget {
            budget.validate()
                .map_err(|e| format!("agent factory: agent {} suggested_budget: {e}", self.name))?;
        }
        if let Some(retry) = &self.suggested_retry {
            retry.validate()
                .map_err(|e| format!("agent factory: agent {} suggested_retry: {e}", self.name))?;
        }
        crate::assurance::validate_criteria(&self.default_criteria)
            .map_err(|e| format!("agent factory: agent {} default_criteria: {e}", self.name))?;
        Ok(())
    }
    pub fn model_hint(mut self, model: &str) -> Self {
        self.model_hint = Some(model.to_string());
        self
    }
}

/// Tool registry view restricted to a capability profile. Forbidden
/// tools are hidden from `specs()` and refused in `dispatch()` without
/// ever reaching the inner registry (so they cannot be dispatched,
/// exactly-once ledger included: the refusal is the recorded result).
pub struct FilteredToolRegistry<'a> {
    inner: &'a dyn ToolRegistry,
    profile: CapabilityProfile,
    agent_name: String,
}

impl ToolRegistry for FilteredToolRegistry<'_> {
    fn allows_ask_human(&self) -> bool {
        self.profile.allows(ASK_HUMAN_TOOL)
    }
    fn specs(&self) -> Vec<ToolSpec> {
        self.inner
            .specs()
            .into_iter()
            .filter(|s| self.profile.allows(&s.name))
            .collect()
    }
    fn dispatch(&self, call: &ToolCall) -> Result<String, String> {
        if !self.profile.allows(&call.name) {
            return Err(format!(
                "tool_forbidden_for_agent: agent {} may not dispatch {}",
                self.agent_name, call.name
            ));
        }
        self.inner.dispatch(call)
    }
}

/// A spawned agent: its spec plus the loop config clamped by its profile.
#[derive(Debug, Clone)]
pub struct AgentInstance {
    pub spec: AgentSpec,
    pub config: AgentLoopConfig,
}

impl AgentInstance {
    pub fn name(&self) -> &str {
        &self.spec.name
    }
    /// Run a plan as this agent (capability-filtered tools, clamped caps).
    pub fn run(
        &self,
        plan: &[PlanStep],
        provider: &dyn ModelProvider,
        tools: &dyn ToolRegistry,
        cancel: &CancellationToken,
    ) -> Result<LoopOutcome, String> {
        self.run_with_parent(plan, provider, tools, cancel, None)
    }

    /// Run with a human answer for a parked interrupt.
    pub fn run_with_answers(
        &self,
        plan: &[PlanStep],
        provider: &dyn ModelProvider,
        tools: &dyn ToolRegistry,
        cancel: &CancellationToken,
        answers: Vec<HumanAnswer>,
    ) -> Result<LoopOutcome, String> {
        let mut inst = self.clone();
        inst.config.human_answers.extend(answers);
        inst.run(plan, provider, tools, cancel)
    }

    pub(crate) fn run_with_parent(
        &self,
        plan: &[PlanStep],
        provider: &dyn ModelProvider,
        tools: &dyn ToolRegistry,
        cancel: &CancellationToken,
        parent_corr: Option<&str>,
    ) -> Result<LoopOutcome, String> {
        Ok(self.run_with_parent_state(plan, provider, tools, cancel, parent_corr, None)?.0)
    }

    pub(crate) fn run_with_parent_state(
        &self,
        plan: &[PlanStep],
        provider: &dyn ModelProvider,
        tools: &dyn ToolRegistry,
        cancel: &CancellationToken,
        parent_corr: Option<&str>,
        initial_state: Option<LoopCheckpoint>,
    ) -> Result<(LoopOutcome, LoopCheckpoint), String> {
        let filtered = FilteredToolRegistry {
            inner: tools,
            profile: self.spec.profile.clone(),
            agent_name: self.spec.name.clone(),
        };
        run_agent_loop_inner_state(
            plan, provider, &filtered, &self.config, cancel, parent_corr, initial_state,
        )
    }
}

#[derive(Debug, Clone, Default)]
pub struct AgentFactory {
    agents: BTreeMap<String, AgentSpec>,
}

impl AgentFactory {
    pub fn new() -> Self {
        Self::default()
    }

    /// Built-in Matrix-style roster. Tool-less roles (planner, reviewer,
    /// summarizer) cannot dispatch even if the model invents a call.
    pub fn builtins() -> Self {
        let mut f = Self::new();
        let roster = [
            ("planner", AgentRole::Planner, CapabilityProfile::no_tools()),
            ("researcher", AgentRole::Researcher, CapabilityProfile::unrestricted()),
            ("coder", AgentRole::Coder, CapabilityProfile::unrestricted()),
            ("reviewer", AgentRole::Reviewer, CapabilityProfile::no_tools()),
            (
                "executor",
                AgentRole::Executor,
                CapabilityProfile { max_tool_rounds: 16, ..CapabilityProfile::unrestricted() },
            ),
            ("summarizer", AgentRole::Summarizer, CapabilityProfile::no_tools()),
        ];
        for (name, role, profile) in roster {
            f.register(AgentSpec::new(name, role, profile))
                .expect("builtin roster names are unique");
        }
        f
    }

    pub fn register(&mut self, spec: AgentSpec) -> Result<&mut Self, String> {
        spec.validate()?;
        // Case-insensitive uniqueness: `Coder` beside `coder` is a
        // routing typo waiting to happen, not two agents.
        if self.agents.keys().any(|n| n.eq_ignore_ascii_case(&spec.name)) {
            return Err(format!("agent factory: duplicate agent name {}", spec.name));
        }
        self.agents.insert(spec.name.clone(), spec);
        Ok(self)
    }

    pub fn get(&self, name: &str) -> Option<&AgentSpec> {
        self.agents.get(name)
    }
    pub fn names(&self) -> Vec<String> {
        self.agents.keys().cloned().collect()
    }
    /// First registered agent with `role`, if any.
    pub fn by_role(&self, role: &AgentRole) -> Option<&AgentSpec> {
        self.agents.values().find(|s| &s.role == role)
    }

    /// Spawn by name; unknown names fail closed (no silent default agent).
    pub fn spawn(&self, name: &str, base: &AgentLoopConfig) -> Result<AgentInstance, String> {
        let spec = self
            .agents
            .get(name)
            .ok_or_else(|| format!("agent factory: unknown agent {name}"))?
            .clone();
        let mut config = spec.profile.clamp(base, &spec.role);
        if let Some(suggested) = &spec.suggested_budget {
            config.budget = config.budget.intersect(suggested);
            if let Some(calls) = config.budget.max_calls {
                config.max_model_calls = config.max_model_calls.min(calls);
            }
        }
        Ok(AgentInstance { config, spec })
    }

    pub fn spawn_role(
        &self,
        role: &AgentRole,
        base: &AgentLoopConfig,
    ) -> Result<AgentInstance, String> {
        let name = self
            .by_role(role)
            .map(|s| s.name.clone())
            .ok_or_else(|| format!("agent factory: no agent with role {}", role.as_str()))?;
        self.spawn(&name, base)
    }
}

// ---------------------------------------------------------------------------
// Multi-agent DAG patterns (Matrix `task-dag` role)
// ---------------------------------------------------------------------------
//
// Layered on the sequential loop above, which stays the single-node
// executor so exactly-once dispatch, verifier repairs, refusal handling
// and checkpoint/resume keep their proven semantics per node:
// - fan-out / fan-in builders (+ item expansion) and chains;
// - conditional branches: a node whose condition on a dependency result
//   is false is `Skipped` (not Failed); join modes decide how skipped /
//   failed branches affect a fan-in node (`All` / `Any` / `AtLeast(n)`);
// - per-node retry-with-backoff for retryable provider failures only
//   (refusals, verifier rejections and tool-round exhaustion are never
//   node-retried). A retry reuses the node's checkpoint with only its
//   terminal outcome cleared, so the dispatch ledger survives and a
//   repeated tool call id is a cache hit, never a re-dispatch;
// - bounded parallelism: ready nodes run in waves of at most
//   `max_parallel` scoped threads; the observed peak is reported.
//   A shared atomic budget caps total model calls across all nodes.
// Each node gets its own checkpoint file under `checkpoint_dir`
// (`<node-id>.json`) when configured, so a resumed pattern run skips
// completed nodes exactly like the sequential loop does.

/// How node-retry backoff is spread so many nodes failing against
/// the same provider do not retry in lockstep (thundering herd).
/// Jitter is *deterministic*: seeded by node id + attempt, so the
/// scheduled delay in evidence is exactly reproducible — no RNG
/// state, no clock dependence.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum JitterMode {
    /// Exact exponential delay (legacy behaviour, default).
    #[default]
    None,
    /// Uniform in `[0, delay]` (AWS "full jitter").
    Full,
    /// `delay/2 + uniform in [0, delay/2]` (AWS "equal jitter"):
    /// spreads retries while keeping a minimum wait.
    Equal,
}

impl JitterMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            JitterMode::None => "none",
            JitterMode::Full => "full",
            JitterMode::Equal => "equal",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct RetryPolicy {
    /// Extra node attempts after the first (0 = no node retry).
    pub max_retries: usize,
    pub base_backoff_ms: u64,
    pub max_backoff_ms: u64,
    /// Backoff spreading; absent in legacy serialized policies.
    #[serde(default)]
    pub jitter: JitterMode,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_retries: 0,
            base_backoff_ms: 250,
            max_backoff_ms: 30_000,
            jitter: JitterMode::None,
        }
    }
}

impl RetryPolicy {
    pub fn new(max_retries: usize, base_backoff_ms: u64, max_backoff_ms: u64) -> Self {
        Self { max_retries, base_backoff_ms, max_backoff_ms, jitter: JitterMode::None }
    }
    /// Sane bounds: a backoff policy is a promise about waiting, so
    /// absurd values (base above cap, hour-long sleeps, hundreds of
    /// retries) are config errors, not behaviour.
    pub fn validate(&self) -> Result<(), String> {
        if self.max_retries > 100 {
            return Err(format!("retry policy: max_retries {} exceeds 100", self.max_retries));
        }
        if self.base_backoff_ms > self.max_backoff_ms {
            return Err(format!(
                "retry policy: base_backoff_ms {} exceeds max_backoff_ms {}",
                self.base_backoff_ms, self.max_backoff_ms
            ));
        }
        if self.max_backoff_ms > 300_000 {
            return Err(format!(
                "retry policy: max_backoff_ms {} exceeds 300000",
                self.max_backoff_ms
            ));
        }
        Ok(())
    }
    pub fn with_jitter(mut self, jitter: JitterMode) -> Self {
        self.jitter = jitter;
        self
    }
    /// Deterministic capped exponential backoff for retry `attempt`
    /// (0 = first retry): base, 2·base, 4·base, …, capped, before
    /// jitter / Retry-After are applied.
    pub fn delay_for(&self, attempt: usize) -> Duration {
        let shift = attempt.min(31) as u32;
        let ms = self
            .base_backoff_ms
            .saturating_mul(1u64.checked_shl(shift).unwrap_or(u64::MAX))
            .min(self.max_backoff_ms);
        Duration::from_millis(ms)
    }
    /// The delay actually scheduled for `node_id`'s retry `attempt`:
    /// exponential cap, then deterministic jitter seeded by
    /// (node, attempt), then a server `Retry-After` hint parsed from
    /// `failure_text` as a floor (honoured up to 5 minutes so a
    /// hostile/buggy hint cannot park the run forever).
    pub fn scheduled_delay(
        &self,
        node_id: &str,
        attempt: usize,
        failure_text: Option<&str>,
    ) -> Duration {
        let cap_ms = self.delay_for(attempt).as_millis() as u64;
        let jittered = match self.jitter {
            JitterMode::None => cap_ms,
            JitterMode::Full => seeded_below(node_id, attempt, cap_ms.saturating_add(1)),
            JitterMode::Equal => {
                let half = cap_ms / 2;
                half + seeded_below(node_id, attempt, half.saturating_add(1))
            }
        };
        let hint_ms = failure_text
            .and_then(parse_retry_after_ms)
            .map(|h| h.min(300_000))
            .unwrap_or(0);
        Duration::from_millis(jittered.max(hint_ms))
    }
}

/// Deterministic value in `[0, bound)` from FNV-1a(node, attempt)
/// finished with a splitmix64 avalanche. Same inputs, same delay,
/// on every machine and every resume.
fn seeded_below(node_id: &str, attempt: usize, bound: u64) -> u64 {
    if bound <= 1 {
        return 0;
    }
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in node_id.as_bytes().iter().chain(attempt.to_le_bytes().iter()) {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash ^= hash >> 30;
    hash = hash.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    hash ^= hash >> 27;
    hash = hash.wrapping_mul(0x94d0_49bb_1331_11eb);
    hash ^= hash >> 31;
    hash % bound
}

/// Parse a server retry hint from provider failure text. Recognised
/// shapes (case-insensitive): `retry-after: 5`, `Retry-After: 5s`,
/// `retry_after_ms=1500`, `retry after 2 seconds`. Returns ms.
pub fn parse_retry_after_ms(text: &str) -> Option<u64> {
    let lower = text.to_lowercase();
    for key in ["retry_after_ms", "retry-after-ms"] {
        if let Some(pos) = lower.find(key) {
            if let Some(n) = leading_number(&lower[pos + key.len()..]) {
                return Some(n);
            }
        }
    }
    for key in ["retry-after", "retry_after", "retry after"] {
        if let Some(pos) = lower.find(key) {
            let rest = &lower[pos + key.len()..];
            if let Some(n) = leading_number(rest) {
                // `retry-after: 1500ms` is already milliseconds.
                let after = rest
                    .trim_start_matches(|c: char| c == ':' || c == '=' || c.is_whitespace())
                    .trim_start_matches(|c: char| c.is_ascii_digit() || c == '.');
                if after.trim_start().starts_with("ms") {
                    return Some(n);
                }
                return Some(n.saturating_mul(1000));
            }
        }
    }
    None
}

/// First number after optional `:`/`=`/space separators, as u64
/// (fractional seconds round up so the hint is never undershot).
fn leading_number(rest: &str) -> Option<u64> {
    let rest = rest.trim_start_matches(|c: char| c == ':' || c == '=' || c.is_whitespace());
    let mut num = String::new();
    for c in rest.chars() {
        if c.is_ascii_digit() || (c == '.' && !num.contains('.')) {
            num.push(c);
        } else {
            break;
        }
    }
    if num.is_empty() || num == "." {
        return None;
    }
    num.parse::<f64>().ok().map(|v| v.ceil() as u64)
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum ConditionKind {
    Contains,
    NotContains,
    Equals,
    StartsWith,
}

/// Branch predicate over a dependency step's final result text.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BranchCondition {
    /// Must be one of the node's `depends_on` (validated, fail-closed).
    pub on_step: String,
    pub kind: ConditionKind,
    pub value: String,
}

impl BranchCondition {
    pub fn contains(on_step: &str, needle: &str) -> Self {
        Self { on_step: on_step.into(), kind: ConditionKind::Contains, value: needle.into() }
    }
    pub fn not_contains(on_step: &str, needle: &str) -> Self {
        Self { on_step: on_step.into(), kind: ConditionKind::NotContains, value: needle.into() }
    }
    pub fn equals(on_step: &str, value: &str) -> Self {
        Self { on_step: on_step.into(), kind: ConditionKind::Equals, value: value.into() }
    }
    pub fn starts_with(on_step: &str, prefix: &str) -> Self {
        Self { on_step: on_step.into(), kind: ConditionKind::StartsWith, value: prefix.into() }
    }
    pub fn evaluate(&self, result: &str) -> bool {
        match self.kind {
            ConditionKind::Contains => result.contains(&self.value),
            ConditionKind::NotContains => !result.contains(&self.value),
            ConditionKind::Equals => result.trim() == self.value.trim(),
            ConditionKind::StartsWith => result.trim_start().starts_with(&self.value),
        }
    }
    pub fn describe(&self) -> String {
        format!("{:?}({:?}) on {}", self.kind, self.value, self.on_step)
    }
}

/// How a fan-in node treats its dependencies once all are terminal.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum JoinMode {
    /// Every dependency must complete; a skipped one skips this node,
    /// a failed/blocked one blocks it.
    #[default]
    All,
    /// At least one dependency completed (classic conditional join).
    Any,
    /// At least `n` dependencies completed.
    AtLeast(usize),
    /// At least one dependency completed, decided only once every
    /// dependency is terminal. This is the loop/branch join: `Any`
    /// fires on the first completion, which is wrong when a later
    /// branch is the real result (bounded-loop iterations, then/else).
    AnySettled,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct NodePolicy {
    #[serde(default)]
    pub retry: RetryPolicy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<BranchCondition>,
    #[serde(default)]
    pub join: JoinMode,
    /// Factory agent name assigned to this node (validated up front).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// Scheduling priority: higher runs earlier under
    /// [`SchedulingPolicy::Priority`]. Default 0; ties fall back to
    /// critical-path rank, then plan order (fully deterministic).
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub priority: i32,
    /// Caller's rough duration estimate for this node, used as the
    /// weight in critical-path ranking. `None` counts as one unit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_ms: Option<u64>,
    /// Per-attempt deadline for this node (cooperative: checked
    /// before every model call / tool dispatch / repair; a call
    /// already in flight is not interrupted). Exceeding it fails
    /// the node with cause `DAG_NODE_TIMEOUT_INTERNAL` and is
    /// node-retryable when `retry.max_retries > 0` — each attempt
    /// gets a fresh deadline. `None` = no deadline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    /// Per-node budget cap (wave 13): intersected with the shared
    /// DAG budget for this node only, so one node cannot consume
    /// the whole graph budget. Cumulative across resumes via the
    /// node checkpoint ledger. `None` = shared budget only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<BudgetLimits>,
}

/// What the DAG runner does when a node fails terminally.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum FailurePolicy {
    /// Independent branches keep running; only dependents of the
    /// failed node are blocked/skipped (default, legacy behaviour).
    #[default]
    ContinueIndependent,
    /// First terminal node failure stops dispatching new nodes and
    /// cooperatively cancels in-flight ones (they end Pending, not
    /// Failed). Unstarted nodes stay Pending; run status is Failed.
    /// Use when partial results have no value and spend matters.
    FailFast,
}

impl FailurePolicy {
    pub fn as_str(&self) -> &'static str {
        match self {
            FailurePolicy::ContinueIndependent => "continue_independent",
            FailurePolicy::FailFast => "fail_fast",
        }
    }
}

fn is_zero_i32(v: &i32) -> bool {
    *v == 0
}

/// Order in which ready nodes claim the bounded parallel slots.
/// Without this, plan order alone decides: a wide fan-out listed
/// before a long chain starves the chain (the run's critical path)
/// behind every fan-out wave, inflating total latency.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum SchedulingPolicy {
    /// Ready nodes in plan order (legacy behaviour, default).
    #[default]
    PlanOrder,
    /// Longest weighted downstream chain first (HLFET list
    /// scheduling): nodes on the critical path claim slots before
    /// side branches, minimising makespan under the parallel bound.
    CriticalPath,
    /// Explicit [`NodePolicy::priority`] first, critical-path rank
    /// as tiebreak, then plan order.
    Priority,
}

impl SchedulingPolicy {
    pub fn as_str(&self) -> &'static str {
        match self {
            SchedulingPolicy::PlanOrder => "plan_order",
            SchedulingPolicy::CriticalPath => "critical_path",
            SchedulingPolicy::Priority => "priority",
        }
    }
}

/// Weighted critical-path rank per node id: own estimated duration
/// plus the longest chain of dependents behind it. Sinks rank by
/// their own weight. Unknown dependencies are ignored here (plan
/// validation rejects them before scheduling).
pub fn critical_path_ranks(nodes: &[DagNode]) -> BTreeMap<String, u64> {
    let mut dependents: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for node in nodes {
        for dep in &node.step.depends_on {
            dependents.entry(dep.as_str()).or_default().push(node.id());
        }
    }
    let weights: BTreeMap<&str, u64> = nodes
        .iter()
        .map(|n| (n.id(), n.policy.estimated_ms.unwrap_or(1).max(1)))
        .collect();
    // Iterative post-order (deep chains must not overflow the
    // stack). A back edge into a node still being ranked counts 0:
    // cycles are validation's job to reject, never spin here.
    let mut memo: BTreeMap<&str, u64> = BTreeMap::new();
    for node in nodes {
        if memo.contains_key(node.id()) {
            continue;
        }
        let mut visiting: BTreeSet<&str> = BTreeSet::new();
        let mut stack: Vec<(&str, bool)> = vec![(node.id(), false)];
        while let Some((id, expanded)) = stack.pop() {
            if expanded {
                visiting.remove(id);
                let downstream = dependents
                    .get(id)
                    .map(|ds| {
                        ds.iter()
                            .map(|d| memo.get(d).copied().unwrap_or(0))
                            .max()
                            .unwrap_or(0)
                    })
                    .unwrap_or(0);
                let r = weights.get(id).copied().unwrap_or(1).saturating_add(downstream);
                memo.insert(id, r);
                continue;
            }
            if memo.contains_key(id) || !visiting.insert(id) {
                continue;
            }
            stack.push((id, true));
            if let Some(ds) = dependents.get(id) {
                for d in ds {
                    if !memo.contains_key(d) {
                        stack.push((d, false));
                    }
                }
            }
        }
    }
    nodes
        .iter()
        .map(|n| (n.id().to_string(), memo.get(n.id()).copied().unwrap_or(1)))
        .collect()
}

/// One DAG node: a plan step plus its pattern policy.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DagNode {
    pub step: PlanStep,
    #[serde(default)]
    pub policy: NodePolicy,
    /// Nested sub-workflow (wave 13): when set, this node is a
    /// container expanded by [`expand_subworkflows`] before
    /// scheduling — children are namespaced `<parent>__<child>`,
    /// entry children inherit this node's dependencies, and
    /// dependents of this node depend on every exit child. The
    /// container's own prompt is not executed; its agent/budget/
    /// retry/timeout/interrupt/criteria are inherited by children
    /// that do not set their own (budget is intersected).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subworkflow: Option<Vec<DagNode>>,
}

impl DagNode {
    pub fn new(step: PlanStep) -> Self {
        Self { step, policy: NodePolicy::default(), subworkflow: None }
    }
    pub fn agent(mut self, name: &str) -> Self {
        self.policy.agent = Some(name.to_string());
        self
    }
    pub fn retry(mut self, retry: RetryPolicy) -> Self {
        self.policy.retry = retry;
        self
    }
    pub fn when(mut self, condition: BranchCondition) -> Self {
        self.policy.condition = Some(condition);
        self
    }
    pub fn join(mut self, join: JoinMode) -> Self {
        self.policy.join = join;
        self
    }
    pub fn priority(mut self, priority: i32) -> Self {
        self.policy.priority = priority;
        self
    }
    pub fn estimated_ms(mut self, estimated_ms: u64) -> Self {
        self.policy.estimated_ms = Some(estimated_ms);
        self
    }
    /// Per-attempt deadline (see [`NodePolicy::timeout_ms`]).
    pub fn timeout_ms(mut self, timeout_ms: u64) -> Self {
        self.policy.timeout_ms = Some(timeout_ms);
        self
    }
    pub fn id(&self) -> &str {
        &self.step.id
    }
    /// Per-node budget cap (see [`NodePolicy::budget`]).
    pub fn budget(mut self, budget: BudgetLimits) -> Self {
        self.policy.budget = Some(budget);
        self
    }
    /// Make this node a sub-workflow container (see
    /// [`DagNode::subworkflow`]).
    pub fn subworkflow(mut self, children: Vec<DagNode>) -> Self {
        self.subworkflow = Some(children);
        self
    }
    pub fn is_subworkflow(&self) -> bool {
        self.subworkflow.is_some()
    }
}

/// Maximum nesting depth of sub-workflows.
pub const MAX_SUBWORKFLOW_DEPTH: usize = 8;
/// Maximum nodes after sub-workflow expansion.
pub const MAX_EXPANDED_NODES: usize = 4096;

/// Expand sub-workflow containers into a flat node list (see
/// [`DagNode::subworkflow`]). Deterministic order: children take
/// their container's position. Errors on empty containers, nesting
/// beyond [`MAX_SUBWORKFLOW_DEPTH`], expansion beyond
/// [`MAX_EXPANDED_NODES`], duplicate ids after namespacing, a
/// non-`All` join on a container, or a branch condition reading a
/// container with more than one exit.
pub fn expand_subworkflows(nodes: &[DagNode]) -> Result<Vec<DagNode>, String> {
    fn expand_level(
        nodes: &[DagNode],
        depth: usize,
    ) -> Result<(Vec<DagNode>, std::collections::BTreeMap<String, Vec<String>>), String> {
        if depth > MAX_SUBWORKFLOW_DEPTH {
            return Err(format!(
                "dag subworkflow: nesting deeper than {MAX_SUBWORKFLOW_DEPTH}"
            ));
        }
        let mut out: Vec<DagNode> = Vec::new();
        // container id -> exit child ids, for dependent rewiring
        let mut exits_of: std::collections::BTreeMap<String, Vec<String>> =
            std::collections::BTreeMap::new();
        for node in nodes {
            let Some(children) = &node.subworkflow else {
                out.push(node.clone());
                continue;
            };
            if children.is_empty() {
                return Err(format!(
                    "dag subworkflow: node {} has an empty subworkflow",
                    node.id()
                ));
            }
            if node.policy.join != JoinMode::All {
                return Err(format!(
                    "dag subworkflow: container {} join must be All (dependents wait for every exit)",
                    node.id()
                ));
            }
            // Namespace children, then expand nested containers.
            let namespaced: Vec<DagNode> = children
                .iter()
                .map(|child| {
                    let mut child = child.clone();
                    let prefix = format!("{}__", node.id());
                    child.step.id = format!("{prefix}{}", child.step.id);
                    for dep in &mut child.step.depends_on {
                        // Only deps naming a sibling are namespaced;
                        // external deps are left for validation to
                        // reject (children may not reach outside).
                        if children.iter().any(|c| &c.step.id == dep) {
                            *dep = format!("{prefix}{dep}");
                        }
                    }
                    if let Some(cond) = &mut child.policy.condition {
                        if children.iter().any(|c| c.step.id == cond.on_step) {
                            cond.on_step = format!("{prefix}{}", cond.on_step);
                        }
                    }
                    child
                })
                .collect();
            let (mut expanded, _) = expand_level(&namespaced, depth + 1)?;
            let inner_ids: std::collections::BTreeSet<String> =
                expanded.iter().map(|n| n.id().to_string()).collect();
            let depended_on: std::collections::BTreeSet<String> = expanded
                .iter()
                .flat_map(|n| n.step.depends_on.iter().cloned())
                .filter(|d| inner_ids.contains(d))
                .collect();
            let mut exits: Vec<String> = Vec::new();
            for child in &mut expanded {
                let is_entry = !child
                    .step
                    .depends_on
                    .iter()
                    .any(|d| inner_ids.contains(d));
                let is_exit = !depended_on.contains(child.id());
                if is_entry {
                    for dep in &node.step.depends_on {
                        if !child.step.depends_on.contains(dep) {
                            child.step.depends_on.push(dep.clone());
                        }
                    }
                    if node.step.interrupt_before {
                        child.step.interrupt_before = true;
                    }
                    if child.policy.condition.is_none() {
                        child.policy.condition = node.policy.condition.clone();
                    }
                }
                if is_exit {
                    exits.push(child.id().to_string());
                    for criterion in &node.step.criteria {
                        if !child.step.criteria.contains(criterion) {
                            child.step.criteria.push(criterion.clone());
                        }
                    }
                }
                // Inherited container policy (child wins; budget
                // intersects so a container cap binds every child).
                if child.policy.agent.is_none() {
                    child.policy.agent = node.policy.agent.clone();
                }
                if child.policy.retry == RetryPolicy::default() {
                    child.policy.retry = node.policy.retry;
                }
                if child.policy.timeout_ms.is_none() {
                    child.policy.timeout_ms = node.policy.timeout_ms;
                }
                child.policy.budget = match (&node.policy.budget, &child.policy.budget) {
                    (Some(parent), Some(own)) => Some(parent.intersect(own)),
                    (Some(parent), None) => Some(parent.clone()),
                    (None, own) => own.clone(),
                };
            }
            if exits.is_empty() {
                return Err(format!(
                    "dag subworkflow: container {} has no exit node (cycle?)",
                    node.id()
                ));
            }
            exits_of.insert(node.id().to_string(), exits);
            out.extend(expanded);
            if out.len() > MAX_EXPANDED_NODES {
                return Err(format!(
                    "dag subworkflow: expansion exceeds {MAX_EXPANDED_NODES} nodes"
                ));
            }
        }
        // Rewire dependents of containers onto every exit.
        for node in &mut out {
            if node.step.depends_on.iter().any(|d| exits_of.contains_key(d)) {
                let mut deps: Vec<String> = Vec::new();
                for dep in &node.step.depends_on {
                    match exits_of.get(dep) {
                        Some(exits) => {
                            for exit in exits {
                                if !deps.contains(exit) {
                                    deps.push(exit.clone());
                                }
                            }
                        }
                        None => {
                            if !deps.contains(dep) {
                                deps.push(dep.clone());
                            }
                        }
                    }
                }
                node.step.depends_on = deps;
            }
            let node_id = node.id().to_string();
            if let Some(cond) = &mut node.policy.condition {
                if let Some(exits) = exits_of.get(&cond.on_step) {
                    if exits.len() == 1 {
                        cond.on_step = exits[0].clone();
                    } else {
                        return Err(format!(
                            "dag subworkflow: condition on {} reads container {} with {} exits; read one exit node instead",
                            node_id,
                            cond.on_step,
                            exits.len()
                        ));
                    }
                }
            }
        }
        Ok((out, exits_of))
    }
    let (expanded, _) = expand_level(nodes, 0)?;
    if expanded.len() > MAX_EXPANDED_NODES {
        return Err(format!(
            "dag subworkflow: expansion exceeds {MAX_EXPANDED_NODES} nodes"
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    for node in &expanded {
        if !seen.insert(node.id().to_string()) {
            return Err(format!(
                "dag subworkflow: duplicate node id {} after expansion",
                node.id()
            ));
        }
    }
    Ok(expanded)
}

/// Sequential chain: each step depends on the previous one.
pub fn chain(steps: Vec<PlanStep>) -> Vec<DagNode> {
    let mut prev: Option<String> = None;
    steps
        .into_iter()
        .map(|mut step| {
            if let Some(p) = &prev {
                if !step.depends_on.contains(p) {
                    step.depends_on.push(p.clone());
                }
            }
            prev = Some(step.id.clone());
            DagNode::new(step)
        })
        .collect()
}

/// Fan-out: expand `template` once per item. `{item}` and `{index}`
/// (1-based) in title/prompt are substituted; ids become
/// `<template-id>-1`, `-2`, …; dependencies/criteria are inherited.
pub fn fan_out(template: &PlanStep, items: &[String]) -> Vec<DagNode> {
    items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let subst = |s: &str| {
                s.replace("{item}", item).replace("{index}", &(i + 1).to_string())
            };
            let mut step = template.clone();
            step.id = format!("{}-{}", template.id, i + 1);
            step.title = subst(&template.title);
            step.prompt = subst(&template.prompt);
            DagNode::new(step)
        })
        .collect()
}

/// Fan-in: a join node depending on every branch node.
pub fn fan_in(id: &str, title: &str, prompt: &str, branches: &[DagNode], join: JoinMode) -> DagNode {
    let deps: Vec<&str> = branches.iter().map(|b| b.id()).collect();
    DagNode::new(PlanStep::new(id, title, prompt).depends_on(&deps)).join(join)
}

/// Map-reduce: fan `template` out over `items`, then one reduce node
/// joining every branch. `{item}`/`{index}` substitution as in
/// [`fan_out`].
pub fn map_reduce(
    template: &PlanStep,
    items: &[String],
    reduce_id: &str,
    reduce_title: &str,
    reduce_prompt: &str,
    join: JoinMode,
) -> Vec<DagNode> {
    let mut nodes = fan_out(template, items);
    nodes.push(fan_in(reduce_id, reduce_title, reduce_prompt, &nodes.clone(), join));
    nodes
}

/// Conditional branch pattern: `predicate` runs first; `then_node`
/// runs when its result contains `condition_value`, `else_node` when
/// it does not; the join node (AnySettled) runs once the taken branch
/// completes and the untaken one is skipped. Exactly one branch runs.
pub fn conditional_branch(
    predicate: DagNode,
    mut then_node: DagNode,
    mut else_node: DagNode,
    condition_value: &str,
    join_id: &str,
    join_title: &str,
    join_prompt: &str,
) -> Result<Vec<DagNode>, String> {
    if condition_value.is_empty() {
        return Err("conditional branch: condition value must not be empty".into());
    }
    let ids = [predicate.id(), then_node.id(), else_node.id(), join_id];
    let mut seen = BTreeSet::new();
    if ids.iter().any(|id| id.trim().is_empty() || !seen.insert(*id)) {
        return Err("conditional branch: node ids must be non-empty and distinct".into());
    }
    for (node, condition) in [
        (&mut then_node, BranchCondition::contains(predicate.id(), condition_value)),
        (&mut else_node, BranchCondition::not_contains(predicate.id(), condition_value)),
    ] {
        if !node.step.depends_on.iter().any(|d| d == predicate.id()) {
            node.step.depends_on.push(predicate.id().to_string());
        }
        node.policy.condition = Some(condition);
        node.policy.join = JoinMode::All;
    }
    let branches = vec![then_node, else_node];
    let join = fan_in(join_id, join_title, join_prompt, &branches, JoinMode::AnySettled);
    let mut nodes = vec![predicate];
    nodes.extend(branches);
    nodes.push(join);
    Ok(nodes)
}

/// Bounded conditional loop, unrolled into the DAG: iteration 1 runs
/// the template; iteration i>1 runs only while the previous
/// iteration's result satisfies the continue condition; a result
/// node (AnySettled over all iterations) runs once the loop exits
/// or the iteration bound is reached, seeing every completed
/// iteration. The bound is hard (1..=64): a model that always says
/// "continue" cannot loop forever, and each iteration is an ordinary
/// checkpointed node, so a crash resumes mid-loop without repeating
/// completed iterations. `{iteration}` and `{max_iterations}` in the
/// template title/prompt are substituted.
pub fn bounded_loop(
    template: &DagNode,
    max_iterations: usize,
    continue_kind: ConditionKind,
    continue_value: &str,
) -> Result<Vec<DagNode>, String> {
    if !(1..=64).contains(&max_iterations) {
        return Err(format!(
            "bounded loop: max_iterations {max_iterations} outside 1..=64"
        ));
    }
    if continue_value.is_empty() && continue_kind != ConditionKind::Equals {
        return Err("bounded loop: continue value must not be empty".into());
    }
    if template.id().trim().is_empty() {
        return Err("bounded loop: template id must not be empty".into());
    }
    let mut nodes = Vec::new();
    for i in 1..=max_iterations {
        let mut node = template.clone();
        node.step.id = format!("{}-iter-{i}", template.id());
        let subst = |text: &str| {
            text.replace("{iteration}", &i.to_string())
                .replace("{max_iterations}", &max_iterations.to_string())
        };
        node.step.title = subst(&template.step.title);
        node.step.prompt = subst(&template.step.prompt);
        if i > 1 {
            let prev = format!("{}-iter-{}", template.id(), i - 1);
            node.step.depends_on = vec![prev.clone()];
            node.policy.condition = Some(BranchCondition {
                on_step: prev,
                kind: continue_kind,
                value: continue_value.to_string(),
            });
            node.policy.join = JoinMode::All;
        }
        nodes.push(node);
    }
    let mut result = DagNode::new(
        PlanStep::new(
            &format!("{}-result", template.id()),
            &format!("{} result", template.step.title),
            "Use the latest completed loop iteration result from the dependency              results as the final answer. If iterations were skipped, the loop              exited early; do not invent further iterations.",
        )
        .criteria(&template.step.criteria.iter().map(String::as_str).collect::<Vec<_>>()),
    )
    .join(JoinMode::AnySettled);
    result.step.depends_on = nodes.iter().map(|n| n.id().to_string()).collect();
    result.policy.agent = template.policy.agent.clone();
    nodes.push(result);
    Ok(nodes)
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum NodeStatus {
    Completed,
    Failed,
    Blocked,
    Skipped,
    Pending,
    /// Parked for a human decision (see `pending_interrupt`).
    Interrupted,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DagNodeOutcome {
    pub step_id: String,
    pub status: NodeStatus,
    pub result: Option<String>,
    /// Node attempts used (1 + node retries actually spent).
    pub attempts: usize,
    pub agent: Option<String>,
    pub tool_dispatches: usize,
    /// Stable bug-monitor cause code when failed/blocked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause_code: Option<String>,
    /// Question waiting for a human, when `status == Interrupted`.
    /// Resuming needs the per-node checkpoint (`checkpoint_dir`) plus
    /// a `HumanAnswer` with this interrupt id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_interrupt: Option<PendingInterrupt>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DagRunOutcome {
    pub status: LoopStatus,
    pub nodes: BTreeMap<String, DagNodeOutcome>,
    /// Result of the last completed sink node in plan order, if any.
    pub final_text: Option<String>,
    /// Pattern events merged with per-node loop evidence, renumbered in
    /// deterministic (wave, plan order) sequence.
    pub evidence: Vec<EvidenceEvent>,
    pub model_calls: usize,
    pub tool_dispatches: usize,
    pub tool_cache_hits: usize,
    /// Node retries spent across the graph.
    pub node_retries: usize,
    /// Highest number of nodes observed executing at once (≤ bound).
    pub peak_parallel: usize,
    /// Human questions parked across nodes (status `Interrupted`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_interrupts: Vec<PendingInterrupt>,
    /// Shared token/cost/time totals across all nodes.
    pub budget: BudgetReport,
}

impl DagRunOutcome {
    pub fn evidence_text(&self) -> String {
        let mut out = format!(
            "status={:?} model_calls={} tool_dispatches={} tool_cache_hits={} \
             node_retries={} peak_parallel={}\n",
            self.status,
            self.model_calls,
            self.tool_dispatches,
            self.tool_cache_hits,
            self.node_retries,
            self.peak_parallel
        );
        out.push_str(&format!(
            "budget tokens={} (estimated={}) cost_micro_usd={} unpriced_calls={} wall_ms={}\n",
            self.budget.total_tokens, self.budget.estimated_tokens,
            self.budget.cost_micro_usd, self.budget.unpriced_calls, self.budget.wall_ms
        ));
        for pending in &self.pending_interrupts {
            out.push_str(&format!(
                "pending_interrupt id={} step={} kind={} question={}\n",
                pending.id, pending.step_id, pending.kind.as_str(), pending.question()
            ));
        }
        for e in &self.evidence {
            out.push_str(&format!(
                "#{} [{}]{} {}\n",
                e.seq,
                e.kind,
                e.step_id.as_deref().map(|s| format!(" step={s}")).unwrap_or_default(),
                e.detail
            ));
        }
        out
    }
}

#[derive(Debug, Clone)]
pub struct DagPatternConfig {
    /// Hard bound on concurrently executing nodes (≥1).
    pub max_parallel: usize,
    /// Total model-call budget across all nodes *and across resumes*
    /// (seeded from node checkpoints; raise it to grant more). A node
    /// that cannot reserve a call ends the run BudgetExhausted with
    /// that node left Pending, never Failed.
    pub max_model_calls: usize,
    /// Per-node checkpoint directory (`<node-id>.json` each).
    pub checkpoint_dir: Option<PathBuf>,
    /// Actually sleep the backoff between node retries. Tests may turn
    /// this off; the scheduled delay is recorded in evidence either way.
    pub sleep_backoff: bool,
    /// Base loop config each node starts from (profile caps clamp it;
    /// its checkpoint_path/max_steps_per_run are ignored per node).
    pub base: AgentLoopConfig,
    /// Bug-monitor sink for dag/node events and every node's loop.
    /// `None` (default) uses `base.bug_monitor`.
    pub bug_monitor: Option<MonitorSink>,
    /// Shared token/cost/time budget across all nodes (authoritative
    /// over `base.budget` in pattern runs). Call count stays capped
    /// by `max_model_calls` reservation.
    pub budget: BudgetLimits,
    pub cost_table: CostTable,
    /// Human answers for parked node interrupts (matched by id).
    pub human_answers: Vec<HumanAnswer>,
    /// Ready-node ordering for the parallel slots (default plan
    /// order; see [`SchedulingPolicy`]).
    pub scheduling: SchedulingPolicy,
    /// Partial-failure policy (default: independent branches run).
    pub failure_policy: FailurePolicy,
}

impl Default for DagPatternConfig {
    fn default() -> Self {
        Self {
            max_parallel: 4,
            max_model_calls: 256,
            checkpoint_dir: None,
            sleep_backoff: true,
            base: AgentLoopConfig::default(),
            bug_monitor: None,
            budget: BudgetLimits::default(),
            cost_table: CostTable::default(),
            human_answers: Vec::new(),
            scheduling: SchedulingPolicy::default(),
            failure_policy: FailurePolicy::default(),
        }
    }
}

impl DagPatternConfig {
    pub fn with_monitor(mut self, sink: MonitorSink) -> Self {
        self.bug_monitor = Some(sink);
        self
    }
    pub fn with_answer(mut self, answer: HumanAnswer) -> Self {
        self.human_answers.push(answer);
        self
    }
    fn sink(&self) -> MonitorSink {
        self.bug_monitor.clone().unwrap_or_else(|| self.base.bug_monitor.clone())
    }
}

fn validate_dag_nodes(
    nodes: &[DagNode],
    factory: Option<&AgentFactory>,
    config: &DagPatternConfig,
) -> Result<(), PlanFault> {
    let fault = |code: &'static str, node: Option<&DagNode>, message: String| PlanFault {
        code,
        step_id: node.map(|n| n.id().to_string()),
        dependency_id: None,
        message,
    };
    if config.max_parallel == 0 {
        return Err(fault(
            "DAG_PATTERN_PARALLEL_INVALID_CONFIG", None,
            "dag pattern: max_parallel must be at least 1".into(),
        ));
    }
    if config.max_model_calls == 0 {
        return Err(fault(
            "DAG_PATTERN_BUDGET_INVALID_CONFIG", None,
            "dag pattern: max_model_calls must be at least 1".into(),
        ));
    }
    let steps: Vec<PlanStep> = nodes.iter().map(|n| n.step.clone()).collect();
    validate_plan_inner(&steps)?;
    for node in nodes {
        if let JoinMode::AtLeast(n) = node.policy.join {
            if n == 0 || n > node.step.depends_on.len() {
                return Err(fault(
                    "DAG_PATTERN_JOIN_INVALID_CONFIG", Some(node),
                    format!(
                        "dag pattern: node {} join AtLeast({n}) outside 1..={}",
                        node.id(),
                        node.step.depends_on.len()
                    ),
                ));
            }
        }
        if let Err(msg) = node.policy.retry.validate() {
            return Err(fault(
                "DAG_PATTERN_RETRY_INVALID_CONFIG", Some(node),
                format!("dag pattern: node {}: {msg}", node.id()),
            ));
        }
        if node.policy.estimated_ms == Some(0) {
            return Err(fault(
                "DAG_PATTERN_ESTIMATE_INVALID_CONFIG", Some(node),
                format!("dag pattern: node {} estimated_ms must be at least 1", node.id()),
            ));
        }
        if let Some(budget) = &node.policy.budget {
            if let Err(msg) = budget.validate() {
                return Err(fault(
                    "DAG_PATTERN_BUDGET_INVALID_CONFIG", Some(node),
                    format!("dag pattern: node {} budget: {msg}", node.id()),
                ));
            }
        }
        if node.policy.timeout_ms == Some(0) {
            return Err(fault(
                "DAG_PATTERN_TIMEOUT_INVALID_CONFIG", Some(node),
                format!("dag pattern: node {} timeout_ms must be at least 1", node.id()),
            ));
        }
        if matches!(node.policy.join, JoinMode::Any | JoinMode::AnySettled)
            && node.step.depends_on.is_empty()
        {
            return Err(fault(
                "DAG_PATTERN_JOIN_INVALID_CONFIG", Some(node),
                format!(
                    "dag pattern: node {} join Any needs at least one dependency",
                    node.id()
                ),
            ));
        }
        if let Some(cond) = &node.policy.condition {
            // Vacuous predicates: Contains("")/StartsWith("") are
            // always true, NotContains("") always false — a config
            // typo must not silently pick a branch.
            if cond.value.is_empty() && cond.kind != ConditionKind::Equals {
                return Err(fault(
                    "DAG_PATTERN_CONDITION_INVALID_CONFIG", Some(node),
                    format!(
                        "dag pattern: node {} branch condition value must not be empty",
                        node.id()
                    ),
                ));
            }
            if !node.step.depends_on.iter().any(|d| d == &cond.on_step) {
                return Err(PlanFault {
                    code: "DAG_PATTERN_CONDITION_INVALID_CONFIG",
                    step_id: Some(node.id().to_string()),
                    dependency_id: Some(cond.on_step.clone()),
                    message: format!(
                        "dag pattern: node {} condition reads {} which is not a dependency",
                        node.id(),
                        cond.on_step
                    ),
                });
            }
        }
        if let Some(agent) = &node.policy.agent {
            match factory {
                None => {
                    return Err(fault(
                        "DAG_PATTERN_AGENT_FACTORY_ABSENT_CONFIG", Some(node),
                        format!(
                            "dag pattern: node {} names agent {agent} but no factory was given",
                            node.id()
                        ),
                    ))
                }
                Some(f) if f.get(agent).is_none() => {
                    return Err(fault(
                        "DAG_PATTERN_AGENT_UNKNOWN_CONFIG", Some(node),
                        format!(
                            "dag pattern: node {} names unknown agent {agent}",
                            node.id()
                        ),
                    ))
                }
                _ => {}
            }
        }
        if config.checkpoint_dir.is_some()
            && !node
                .id()
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(fault(
                "DAG_PATTERN_NODE_ID_INVALID_CONFIG", Some(node),
                format!(
                    "dag pattern: node id {} is not filename-safe for per-node checkpoints",
                    node.id()
                ),
            ));
        }
    }
    Ok(())
}

/// Node-retryable = the loop failed the step on a transient/429/5xx
/// provider error after its own bounded provider retries. Refusals,
/// verifier rejections, tool-round exhaustion and fatal provider
/// errors are never node-retried.
fn is_retryable_node_failure(result: &str) -> bool {
    result.starts_with("node_timeout:")
        || result.starts_with("provider_error:")
        && (result.contains("transient")
            || result.contains("HTTP 429")
            || (500..=599).any(|s| result.contains(&format!("HTTP {s}"))))
}

const BUDGET_MARKER: &str = "pattern_budget_exhausted";

/// Provider wrapper enforcing the shared cross-node model-call budget.
struct BudgetProvider<'a> {
    inner: &'a dyn ModelProvider,
    remaining: Arc<std::sync::atomic::AtomicUsize>,
}

impl ModelProvider for BudgetProvider<'_> {
    fn complete(&self, request: &ModelRequest) -> Result<ModelResponse, ProviderError> {
        // Reserve one call; fail closed when the budget is spent.
        let mut cur = self.remaining.load(Ordering::SeqCst);
        loop {
            if cur == 0 {
                return Err(ProviderError::Fatal(BUDGET_MARKER.into()));
            }
            match self.remaining.compare_exchange_weak(
                cur,
                cur - 1,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => break,
                Err(actual) => cur = actual,
            }
        }
        self.inner.complete(request)
    }
    fn name(&self) -> &str {
        self.inner.name()
    }
}

struct NodeRunResult {
    outcome: DagNodeOutcome,
    evidence: Vec<EvidenceEvent>,
    model_calls: usize,
    tool_dispatches: usize,
    tool_cache_hits: usize,
    node_retries: usize,
    /// Budget/cancel/interrupt stop: run ends with this status.
    stop: Option<LoopStatus>,
}

fn pattern_evidence(
    events: &mut Vec<EvidenceEvent>,
    kind: &str,
    step_id: Option<&str>,
    detail: impl Into<String>,
) {
    events.push(EvidenceEvent {
        seq: 0, // renumbered on merge
        ts_ms: unified_core::now_ms() as u64,
        kind: kind.to_string(),
        step_id: step_id.map(str::to_string),
        detail: snippet(&detail.into(), 400),
    });
}

/// Execute one node (with its agent profile, node retries and per-node
/// checkpoint) through the sequential loop. Dependency results are
/// appended to the prompt, mirroring the sequential loop's hand-off.
#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
fn run_dag_node(
    node: &DagNode,
    dep_results: &[(String, String)],
    provider: &dyn ModelProvider,
    tools: &dyn ToolRegistry,
    factory: Option<&AgentFactory>,
    config: &DagPatternConfig,
    cancel: &CancellationToken,
    sink: &MonitorSink,
    dag_corr: &str,
    shared_budget: &Arc<SharedBudget>,
) -> Result<NodeRunResult, String> {
    let node_op = MonitorOp::begin(
        sink, EventKind::Orchestration, "dag-node", Some(dag_corr),
        |e| {
            let mut e = e.detail_text("task_id", node.id())
                .detail_int("dependency_count", node.step.depends_on.len() as i64);
            if let Some(agent) = &node.policy.agent {
                e = e.detail_text("agent_name", agent);
            }
            e
        },
    );
    let node_corr = node_op.correlation_id().to_string();
    let mut events = Vec::new();
    let mut step = node.step.clone();
    if !dep_results.is_empty() {
        step.prompt.push_str("\n\n## Results from dependency steps\n");
        for (dep, result) in dep_results {
            step.prompt.push_str(&format!("\n### {dep}\n{result}\n"));
        }
    }
    // The single-step plan handed to the loop has no dependencies; the
    // hand-off above already carries their results.
    step.depends_on.clear();

    let mut node_config = config.base.clone();
    node_config.max_steps_per_run = None;
    node_config.checkpoint_path =
        config.checkpoint_dir.as_ref().map(|d| d.join(format!("{}.json", node.id())));
    node_config.resume = true;
    // Per-node loop budget is bounded by the shared pattern budget,
    // which the BudgetProvider enforces exactly.
    node_config.max_model_calls = config.max_model_calls;
    node_config.bug_monitor = sink.clone();
    // Per-node budget: intersect the shared limits with the node's
    // own cap (never widens either). The shared ledger still binds
    // the whole graph; this binds the single node.
    node_config.budget = match &node.policy.budget {
        Some(own) => config.budget.intersect(own),
        None => config.budget.clone(),
    };
    node_config.cost_table = config.cost_table.clone();
    node_config.human_answers = config.human_answers.clone();
    node_config.shared_budget = Some(Arc::clone(shared_budget));
    // Node identity excludes the dependency-result snapshot appended
    // above: a resume whose snapshot grew (early Any join, a slow
    // sibling finishing during the crash window) is the same node,
    // while a changed node definition/agent still fails closed.
    node_config.checkpoint_identity = Some(format!(
        "dag-node:{}:{}",
        plan_fingerprint(std::slice::from_ref(&node.step)),
        node.policy.agent.as_deref().unwrap_or("-")
    ));
    // Legacy migration: a wave-10 node checkpoint fingerprints the
    // step *with* its dependency snapshot. When that exact snapshot
    // is what we recomputed, rewrite the identity in place; any
    // other mismatch stays fail-closed in the loop.
    if let Some(path) = &node_config.checkpoint_path {
        if path.exists() || LoopCheckpoint::backup_path(path).exists() {
            if let Ok(mut cp) = LoopCheckpoint::load_from_with_monitor(path, sink) {
                let legacy = plan_fingerprint(std::slice::from_ref(&step));
                if cp.plan_fingerprint == legacy {
                    cp.plan_fingerprint =
                        node_config.checkpoint_identity.clone().unwrap_or_default();
                    let _ = cp.save_to_with_monitor(path, sink);
                }
            }
        }
    }

    let instance = match (&node.policy.agent, factory) {
        (Some(name), Some(f)) => match f.spawn(name, &node_config) {
            Ok(inst) => Some(inst),
            Err(msg) => {
                node_op.fail(
                    Cause::new("DAG_PATTERN_AGENT_UNKNOWN_CONFIG"),
                    Outcome::Failed,
                    |e| e.detail_text("task_id", node.id())
                        .detail_text("agent_name", name)
                        .detail_fingerprint("error_fingerprint", &msg),
                );
                return Err(msg);
            }
        },
        _ => None,
    };
    if let Some(inst) = &instance {
        pattern_evidence(
            &mut events,
            "agent_spawned",
            Some(node.id()),
            format!(
                "agent={} role={} tools={} model_hint={}",
                inst.spec.name,
                inst.spec.role.as_str(),
                match &inst.spec.profile.allowed_tools {
                    None => "all".to_string(),
                    Some(list) => format!("{list:?}"),
                },
                inst.spec.model_hint.as_deref().unwrap_or("-")
            ),
        );
        point(sink, EventKind::Orchestration, "agent-spawned", Outcome::Observed, None,
            Some(&node_corr), |e| {
                e.detail_text("task_id", node.id())
                    .detail_text("agent_name", &inst.spec.name)
                    .detail_text("agent_role", inst.spec.role.as_str())
            });
    }

    // Template promises apply when the node did not set its own:
    // suggested retry policy and default verifier criteria.
    let retry_policy = if node.policy.retry == RetryPolicy::default() {
        instance
            .as_ref()
            .and_then(|inst| inst.spec.suggested_retry)
            .unwrap_or(node.policy.retry)
    } else {
        node.policy.retry
    };
    if step.criteria.is_empty() {
        if let Some(inst) = &instance {
            step.criteria = inst.spec.default_criteria.clone();
        }
    }

    let mut attempts = 0usize;
    let mut node_retries = 0usize;
    // Carried loop state across node retries (exactly-once ledger,
    // evidence, budget) whether or not a checkpoint file is set.
    let mut carried_state: Option<LoopCheckpoint> = None;
    let mut evidence_seen = 0usize;
    loop {
        attempts += 1;
        // Per-attempt deadline: a fresh child token each attempt, so
        // a node retry is not born already timed out. Parent cancel
        // (user / fail-fast) still propagates into the attempt.
        let attempt_token = match node.policy.timeout_ms {
            Some(ms) => cancel.with_timeout(Duration::from_millis(ms)),
            None => cancel.child(),
        };
        let outcome = match &instance {
            Some(inst) => inst.run_with_parent_state(
                std::slice::from_ref(&step), provider, tools, &attempt_token,
                Some(&node_corr), carried_state.take(),
            ),
            None => run_agent_loop_inner_state(
                std::slice::from_ref(&step),
                provider,
                tools,
                &node_config,
                &attempt_token,
                Some(&node_corr),
                carried_state.take(),
            ),
        };
        let (outcome, state_after) = match outcome {
            Ok(pair) => pair,
            Err(msg) => {
                node_op.fail(Cause::new("CHECKPOINT_SAVE_FILE_IO"), Outcome::Failed, |e| {
                    e.detail_text("task_id", node.id())
                        .detail_fingerprint("error_fingerprint", &msg)
                });
                return Err(msg);
            }
        };
        // Loop counters are cumulative across checkpoint resumes; only
        // the latest run's totals describe this node, so replace.
        let totals = (outcome.model_calls, outcome.tool_dispatches, outcome.tool_cache_hits);
        carried_state = Some(state_after);
        // Evidence is cumulative in the carried state; merge only
        // this attempt's new events, not the whole trail again.
        if outcome.evidence.len() >= evidence_seen {
            events.extend(outcome.evidence[evidence_seen..].iter().cloned());
        } else {
            events.extend(outcome.evidence.iter().cloned());
        }
        evidence_seen = outcome.evidence.len();
        let mut step_outcome = outcome
            .steps
            .get(node.id())
            .cloned()
            .unwrap_or(StepOutcome {
                step_id: node.id().to_string(),
                status: StepStatus::Pending,
                result: None,
                attempts: 0,
                tool_dispatches: 0,
                cause_code: None,
            });

        let budget_hit = step_outcome
            .result
            .as_deref()
            .map(|r| r.contains(BUDGET_MARKER))
            .unwrap_or(false);
        if budget_hit || outcome.status == LoopStatus::BudgetExhausted {
            pattern_evidence(&mut events, "node_budget_exhausted", Some(node.id()),
                "shared model-call budget spent; node left pending");
            node_op.finish(Outcome::Observed, Some(budget_cause()), |e| {
                e.detail_text("task_id", node.id())
                    .detail_text("status", "budget_exhausted")
                    .detail_int("attempts", attempts as i64)
            });
            return Ok(NodeRunResult {
                outcome: DagNodeOutcome {
                    step_id: node.id().to_string(),
                    status: NodeStatus::Pending,
                    result: None,
                    attempts,
                    agent: node.policy.agent.clone(),
                    tool_dispatches: totals.1,
                    cause_code: Some(budget_cause().code),
                    pending_interrupt: None,
                },
                evidence: events,
                model_calls: totals.0,
                tool_dispatches: totals.1,
                tool_cache_hits: totals.2,
                node_retries,
                stop: Some(LoopStatus::BudgetExhausted),
            });
        }
        if outcome.status == LoopStatus::Cancelled {
            match attempt_token.cancel_reason() {
                Some(CancelReason::Deadline) => {
                    // Node deadline, not a run cancel: fail this node
                    // (retryable below), siblings keep running.
                    let ms = node.policy.timeout_ms.unwrap_or_default();
                    pattern_evidence(&mut events, "node_timeout", Some(node.id()),
                        format!("per-attempt deadline {ms}ms exceeded on attempt {attempts}"));
                    point(sink, EventKind::Orchestration, "dag-node-timeout",
                        Outcome::Failed, Some(Cause::new("DAG_NODE_TIMEOUT_INTERNAL")),
                        Some(&node_corr), |e| {
                            e.detail_text("task_id", node.id())
                                .detail_int("timeout_ms", ms as i64)
                                .detail_int("attempts", attempts as i64)
                        });
                    step_outcome = StepOutcome {
                        step_id: node.id().to_string(),
                        status: StepStatus::Failed,
                        result: Some(format!(
                            "node_timeout: per-attempt deadline {ms}ms exceeded"
                        )),
                        attempts,
                        tool_dispatches: totals.1,
                        cause_code: Some("DAG_NODE_TIMEOUT_INTERNAL".to_string()),
                    };
                    // Fall through to the retry / terminal handling.
                }
                Some(CancelReason::FailFast) => {
                    pattern_evidence(&mut events, "node_abandoned_fail_fast",
                        Some(node.id()),
                        "in-flight node cooperatively cancelled after a sibling failure");
                    node_op.fail(Cause::new("DAG_FAIL_FAST_ABANDONED_INTERNAL"),
                        Outcome::Abandoned, |e| {
                            e.detail_text("task_id", node.id())
                                .detail_int("attempts", attempts as i64)
                        });
                    return Ok(NodeRunResult {
                        outcome: DagNodeOutcome {
                            step_id: node.id().to_string(),
                            status: NodeStatus::Pending,
                            result: None,
                            attempts,
                            agent: node.policy.agent.clone(),
                            tool_dispatches: totals.1,
                            cause_code: Some(
                                "DAG_FAIL_FAST_ABANDONED_INTERNAL".to_string()),
                            pending_interrupt: None,
                        },
                        evidence: events,
                        model_calls: totals.0,
                        tool_dispatches: totals.1,
                        tool_cache_hits: totals.2,
                        node_retries,
                        stop: None,
                    });
                }
                _ => {
                    node_op.fail(cancelled_cause(), Outcome::Abandoned, |e| {
                        e.detail_text("task_id", node.id())
                            .detail_int("attempts", attempts as i64)
                    });
                    return Ok(NodeRunResult {
                        outcome: DagNodeOutcome {
                            step_id: node.id().to_string(),
                            status: NodeStatus::Pending,
                            result: None,
                            attempts,
                            agent: node.policy.agent.clone(),
                            tool_dispatches: totals.1,
                            cause_code: Some(cancelled_cause().code),
                            pending_interrupt: None,
                        },
                        evidence: events,
                        model_calls: totals.0,
                        tool_dispatches: totals.1,
                        tool_cache_hits: totals.2,
                        node_retries,
                        stop: Some(LoopStatus::Cancelled),
                    });
                }
            }
        }

        if outcome.status == LoopStatus::Interrupted {
            pattern_evidence(&mut events, "node_interrupted", Some(node.id()), format!(
                "waiting for human answer{}",
                if config.checkpoint_dir.is_none() {
                    " (WARNING: no checkpoint_dir; interrupt state is not resumable)"
                } else { "" }));
            node_op.finish(Outcome::Observed, None, |e| {
                e.detail_text("task_id", node.id())
                    .detail_text("status", "interrupted")
                    .detail_int("attempts", attempts as i64)
            });
            return Ok(NodeRunResult {
                outcome: DagNodeOutcome {
                    step_id: node.id().to_string(),
                    status: NodeStatus::Interrupted,
                    result: None,
                    attempts,
                    agent: node.policy.agent.clone(),
                    tool_dispatches: totals.1,
                    cause_code: None,
                    pending_interrupt: outcome.pending_interrupt.clone(),
                },
                evidence: events,
                model_calls: totals.0,
                tool_dispatches: totals.1,
                tool_cache_hits: totals.2,
                node_retries,
                stop: Some(LoopStatus::Interrupted),
            });
        }

        let status = match step_outcome.status {
            StepStatus::Completed => NodeStatus::Completed,
            StepStatus::Failed => NodeStatus::Failed,
            StepStatus::Blocked => NodeStatus::Blocked,
            StepStatus::Pending => NodeStatus::Pending,
        };

        if status == NodeStatus::Failed
            && node_retries < retry_policy.max_retries
            && step_outcome
                .result
                .as_deref()
                .map(is_retryable_node_failure)
                .unwrap_or(false)
            && !cancel.is_cancelled()
        {
            let delay = retry_policy.scheduled_delay(
                node.id(),
                node_retries,
                step_outcome.result.as_deref(),
            );
            node_retries += 1;
            pattern_evidence(
                &mut events,
                "node_retry",
                Some(node.id()),
                format!(
                    "retry {node_retries}/{} after {}ms backoff: {}",
                    retry_policy.max_retries,
                    delay.as_millis(),
                    snippet(step_outcome.result.as_deref().unwrap_or_default(), 160)
                ),
            );
            point(sink, EventKind::Orchestration, "dag-node-retry", Outcome::Observed,
                None, Some(&node_corr), |e| {
                    e.detail_text("task_id", node.id())
                        .detail_int("retry_index", node_retries as i64)
                        .detail_int("max_retries", retry_policy.max_retries as i64)
                        .detail_int("backoff_ms", delay.as_millis() as i64)
                        .detail_text("root_cause_code",
                            step_outcome.cause_code.as_deref().unwrap_or("unknown"))
                });
            // Clear only the terminal outcome; the exactly-once
            // dispatch ledger, evidence and budget survive in the
            // carried state (and in the checkpoint file when set),
            // so a repeated tool call id on the retry is a cache hit
            // with or without a checkpoint directory.
            if let Some(state) = &mut carried_state {
                state.outcomes.remove(node.id());
                if let Some(path) = &node_config.checkpoint_path {
                    if let Err(msg) = state.save_to_with_monitor(path, sink) {
                        node_op.fail(
                            Cause::new("CHECKPOINT_SAVE_FILE_IO"), Outcome::Failed,
                            |e| e.detail_text("task_id", node.id())
                                .detail_fingerprint("error_fingerprint", &msg));
                        return Err(msg);
                    }
                }
            }
            if config.sleep_backoff && !delay.is_zero() {
                // Sleep in slices: a cancel during a long backoff
                // must not hold the parallel slot (or the whole run)
                // hostage until the delay expires.
                let deadline = Instant::now() + delay;
                while Instant::now() < deadline && !cancel.is_cancelled() {
                    let left = deadline.saturating_duration_since(Instant::now());
                    std::thread::sleep(left.min(Duration::from_millis(10)));
                }
                if cancel.is_cancelled() {
                    let reason = cancel.cancel_reason().unwrap_or(CancelReason::User);
                    pattern_evidence(&mut events, "node_retry_abandoned", Some(node.id()),
                        format!("cancelled ({}) during retry backoff", reason.as_str()));
                    node_op.fail(cancelled_cause(), Outcome::Abandoned, |e| {
                        e.detail_text("task_id", node.id())
                            .detail_int("attempts", attempts as i64)
                            .detail_text("cancel_reason", reason.as_str())
                    });
                    return Ok(NodeRunResult {
                        outcome: DagNodeOutcome {
                            step_id: node.id().to_string(),
                            status: NodeStatus::Pending,
                            result: None,
                            attempts,
                            agent: node.policy.agent.clone(),
                            tool_dispatches: totals.1,
                            cause_code: Some(cancelled_cause().code),
                            pending_interrupt: None,
                        },
                        evidence: events,
                        model_calls: totals.0,
                        tool_dispatches: totals.1,
                        tool_cache_hits: totals.2,
                        node_retries,
                        stop: if reason == CancelReason::FailFast {
                            None
                        } else {
                            Some(LoopStatus::Cancelled)
                        },
                    });
                }
            }
            continue;
        }

        // A terminal timeout was synthesized here, not by the loop,
        // so the node checkpoint has no Failed outcome yet: record
        // it, or a resume would silently re-run the timed-out node.
        if step_outcome.cause_code.as_deref() == Some("DAG_NODE_TIMEOUT_INTERNAL") {
            if let Some(path) = &node_config.checkpoint_path {
                // Persist or fail loudly: silently dropping this save
                // would let a resume re-run the timed-out node.
                let mut cp = carried_state.clone().unwrap_or_else(|| {
                    LoopCheckpoint::load_from_with_monitor(path, sink)
                        .unwrap_or_else(|_| LoopCheckpoint::fresh(std::slice::from_ref(&step)))
                });
                cp.outcomes.insert(node.id().to_string(), step_outcome.clone());
                if let Err(msg) = cp.save_to_with_monitor(path, sink) {
                    node_op.fail(
                        Cause::new("CHECKPOINT_SAVE_FILE_IO"), Outcome::Failed,
                        |e| e.detail_text("task_id", node.id())
                            .detail_fingerprint("error_fingerprint", &msg));
                    return Err(msg);
                }
            }
        }
        pattern_evidence(
            &mut events,
            match status {
                NodeStatus::Completed => "node_completed",
                NodeStatus::Failed => "node_failed",
                NodeStatus::Blocked => "node_blocked",
                NodeStatus::Skipped => "node_skipped",
                NodeStatus::Pending => "node_pending",
                NodeStatus::Interrupted => "node_interrupted",
            },
            Some(node.id()),
            step_outcome.result.as_deref().map(|r| snippet(r, 200)).unwrap_or_default(),
        );
        match status {
            NodeStatus::Completed => node_op.finish(Outcome::Ok, None, |e| {
                e.detail_text("task_id", node.id())
                    .detail_int("attempts", attempts as i64)
                    .detail_int("node_retries", node_retries as i64)
                    .detail_int("tool_dispatches", totals.1 as i64)
            }),
            NodeStatus::Failed | NodeStatus::Blocked => {
                let cause = step_outcome.cause_code.clone()
                    .map(Cause::new)
                    .unwrap_or_else(|| classify_failure_text(
                        step_outcome.result.as_deref().unwrap_or_default()));
                let outcome_kind = outcome_for_cause(&cause);
                let result_text = step_outcome.result.clone().unwrap_or_default();
                node_op.fail(cause, outcome_kind, |e| {
                    e.detail_text("task_id", node.id())
                        .detail_int("attempts", attempts as i64)
                        .detail_int("node_retries", node_retries as i64)
                        .detail_fingerprint("error_fingerprint", &result_text)
                });
            }
            NodeStatus::Skipped | NodeStatus::Pending | NodeStatus::Interrupted => {
                node_op.finish(Outcome::Observed, None, |e| {
                    e.detail_text("task_id", node.id())
                        .detail_int("attempts", attempts as i64)
                });
            }
        }
        return Ok(NodeRunResult {
            outcome: DagNodeOutcome {
                step_id: node.id().to_string(),
                status,
                result: step_outcome.result,
                attempts,
                agent: node.policy.agent.clone(),
                tool_dispatches: totals.1,
                cause_code: step_outcome.cause_code.clone(),
                pending_interrupt: None,
            },
            evidence: events,
            model_calls: totals.0,
            tool_dispatches: totals.1,
            tool_cache_hits: totals.2,
            node_retries,
            stop: None,
        });
    }
}

/// Run a multi-agent DAG pattern. Returns `Err` only for caller
/// problems (invalid graph/policy/agent, checkpoint write failure);
/// node failures, skips, cancellation and budget exhaustion are
/// reported in the outcome with the merged evidence trail.
///
/// Scheduling is work-conserving: a parallel slot refills as soon as
/// its node finishes (no wave barrier). `Any` joins become runnable
/// as soon as one dependency completes (`AtLeast` waits for all
/// branches to settle), and impossible
/// joins are decided Blocked without waiting for slow siblings.
/// Partial failure follows [`DagPatternConfig::failure_policy`].
pub fn run_dag_pattern(
    nodes: &[DagNode],
    provider: &dyn ModelProvider,
    tools: &dyn ToolRegistry,
    factory: Option<&AgentFactory>,
    config: &DagPatternConfig,
    cancel: &CancellationToken,
) -> Result<DagRunOutcome, String> {
    let sink = config.sink();
    let dag_op = MonitorOp::begin(&sink, EventKind::Orchestration, "dag-run", None, |e| {
        e.detail_int("nodes_count", nodes.len() as i64)
            .detail_int("max_parallel", config.max_parallel as i64)
            .detail_int("max_model_calls", config.max_model_calls as i64)
            .detail_text("provider", provider.name())
    });
    let dag_corr = dag_op.correlation_id().to_string();
    // Sub-workflow containers expand to flat namespaced nodes
    // before validation/scheduling; shared budget, checkpoints and
    // joins then apply uniformly to the expanded graph.
    let expanded_nodes;
    let nodes: &[DagNode] = if nodes.iter().any(|n| n.is_subworkflow()) {
        match expand_subworkflows(nodes) {
            Ok(expanded) => {
                point(&sink, EventKind::Orchestration, "dag-subworkflow-expanded",
                    Outcome::Observed, None, Some(&dag_corr), |e| {
                        e.detail_int("expanded_nodes_count", expanded.len() as i64)
                    });
                expanded_nodes = expanded;
                &expanded_nodes
            }
            Err(msg) => {
                dag_op.fail(
                    Cause::new("DAG_SUBWORKFLOW_INVALID_CONFIG"),
                    Outcome::Failed,
                    |e| e.detail_fingerprint("error_fingerprint", &msg),
                );
                return Err(msg);
            }
        }
    } else {
        nodes
    };
    if let Err(fault) = validate_dag_nodes(nodes, factory, config) {
        dag_op.fail(Cause::new(fault.code), Outcome::Failed, |e| {
            let mut e = e;
            if let Some(id) = &fault.step_id {
                e = e.detail_text("task_id", id);
            }
            if let Some(id) = &fault.dependency_id {
                e = e.detail_text("dependency_id", id);
            }
            e
        });
        return Err(fault.message);
    }
    if let Err(msg) = config.budget.validate() {
        dag_op.fail(Cause::new("AGENT_BUDGET_INVALID_CONFIG"), Outcome::Failed, |e| {
            e.detail_fingerprint("error_fingerprint", &msg)
        });
        return Err(msg);
    }
    // Shared token/cost/time ledger across nodes, seeded from node
    // checkpoints on resume so the cap survives a process restart.
    // A corrupt node checkpoint fails the run before any dispatch:
    // seeding from zero because a file would not parse would hand
    // back a full budget the run already spent.
    let mut prior = BudgetLedger::default();
    if let Some(dir) = &config.checkpoint_dir {
        for node in nodes {
            let path = dir.join(format!("{}.json", node.id()));
            if path.exists() || LoopCheckpoint::backup_path(&path).exists() {
                match LoopCheckpoint::load_from_with_monitor_coded(&path, &sink) {
                    Ok(cp) => {
                        prior.calls = prior.calls.saturating_add(cp.budget.calls);
                        prior.input_tokens = prior.input_tokens.saturating_add(cp.budget.input_tokens);
                        prior.output_tokens = prior.output_tokens.saturating_add(cp.budget.output_tokens);
                        prior.estimated_tokens = prior.estimated_tokens.saturating_add(cp.budget.estimated_tokens);
                        prior.cost_micro_usd = prior.cost_micro_usd.saturating_add(cp.budget.cost_micro_usd);
                        prior.unpriced_calls = prior.unpriced_calls.saturating_add(cp.budget.unpriced_calls);
                        prior.accumulated_wall_ms =
                            prior.accumulated_wall_ms.max(cp.budget.accumulated_wall_ms);
                        prior.soft_warned.extend(cp.budget.soft_warned);
                    }
                    Err((code, msg)) => {
                        dag_op.fail(
                            Cause::new(code),
                            Outcome::Failed,
                            |e| e.detail_text("task_id", node.id())
                                .detail_fingerprint("error_fingerprint", &msg),
                        );
                        return Err(msg);
                    }
                }
            }
        }
    }
    let prior_calls = usize::try_from(prior.calls).unwrap_or(usize::MAX);
    let shared_budget = Arc::new(SharedBudget::seeded(
        config.budget.clone(),
        config.cost_table.clone(),
        &prior,
    ));
    // The call cap is a total across resumes, like the sequential
    // loop's cumulative model_calls: resuming with the same config
    // grants no fresh calls. Raise max_model_calls to grant more.
    let budget = BudgetProvider {
        inner: provider,
        remaining: Arc::new(std::sync::atomic::AtomicUsize::new(
            config.max_model_calls.saturating_sub(prior_calls),
        )),
    };
    let in_flight = std::sync::atomic::AtomicUsize::new(0);
    let peak = std::sync::atomic::AtomicUsize::new(0);

    let mut outcomes: BTreeMap<String, DagNodeOutcome> = BTreeMap::new();
    // Dispatched nodes that ended Pending (budget / cancel /
    // fail-fast abandon): kept apart so the scheduler's
    // decided-count break cannot fire while siblings are in
    // flight, but merged back at the end — discarding them reset
    // attempts/cause_code to 0/None and hid why the node stopped.
    let mut pending_outcomes: BTreeMap<String, DagNodeOutcome> = BTreeMap::new();
    let mut evidence: Vec<EvidenceEvent> = Vec::new();
    let (mut model_calls, mut dispatches, mut cache_hits, mut node_retries) = (0, 0, 0, 0);
    pattern_evidence(
        &mut evidence,
        "dag_started",
        None,
        format!(
            "nodes={} max_parallel={} budget={} provider={}",
            nodes.len(),
            config.max_parallel,
            config.max_model_calls,
            provider.name()
        ),
    );

    // Work-conserving scheduler (wave 10): a parallel slot is
    // refilled as soon as its node finishes, instead of waiting for
    // the slowest node of a whole wave. Joins decide early:
    // `Any`/`AtLeast` nodes become runnable the moment enough
    // dependencies completed (dependency results are the snapshot of
    // completed deps at dispatch), and a join that can no longer be
    // met is decided Blocked as soon as a dependency failure makes
    // it impossible, without waiting for slow sibling branches.
    // Evidence is merged in completion order and renumbered.
    let run_token = cancel.child();
    let mut stop: Option<LoopStatus> = None;
    let mut fail_fast_triggered = false;
    let ranks = critical_path_ranks(nodes);
    let plan_index: BTreeMap<&str, usize> =
        nodes.iter().enumerate().map(|(i, n)| (n.id(), i)).collect();

    let schedule_result: Result<(), (String, &'static str)> =
        std::thread::scope(|scope| {
        let (tx, rx) =
            std::sync::mpsc::channel::<Result<NodeRunResult, String>>();
        let mut dispatched: BTreeSet<String> = BTreeSet::new();
        let mut branch_announced: BTreeSet<String> = BTreeSet::new();
        let mut in_flight_count = 0usize;

        loop {
            // Decide + dispatch until slots are full or nothing is
            // currently decidable/runnable.
            loop {
                if stop.is_some() || fail_fast_triggered || cancel.is_cancelled() {
                    break;
                }
                let mut runnable: Vec<&DagNode> = Vec::new();
                let mut decided_any = false;
                for node in nodes {
                    if outcomes.contains_key(node.id()) || dispatched.contains(node.id()) {
                        continue;
                    }
                    let mut completed = 0usize;
                    let mut failed = 0usize;
                    let mut pending_deps = 0usize;
                    for dep in &node.step.depends_on {
                        match outcomes.get(dep) {
                            Some(o) if o.status == NodeStatus::Completed => completed += 1,
                            Some(o)
                                if matches!(
                                    o.status,
                                    NodeStatus::Failed | NodeStatus::Blocked
                                ) =>
                            {
                                failed += 1
                            }
                            Some(o) if o.status != NodeStatus::Pending => {}
                            _ => pending_deps += 1,
                        }
                    }
                    let deps_len = node.step.depends_on.len();
                    let needed = match node.policy.join {
                        JoinMode::All => deps_len,
                        JoinMode::Any | JoinMode::AnySettled => 1,
                        JoinMode::AtLeast(n) => n,
                    };
                    // Any runs as soon as one dep completes (one is
                    // enough by definition). AtLeast waits for every
                    // dep to settle so the join sees all completed
                    // branches, not just the first n; only an
                    // impossible AtLeast/All decides early (below).
                    let join_met = completed >= needed
                        && (node.policy.join == JoinMode::Any || pending_deps == 0);
                    // AnySettled deliberately falls in the wait-for-all
                    // arm above: one completion is enough, but only
                    // once every branch has settled.
                    let join_impossible = completed + pending_deps < needed;
                    if !join_met {
                        // Decide early only when definitive: a failure
                        // already makes it Blocked, or every dep is
                        // terminal (legacy all-settled decision). A
                        // merely-skipped dep with siblings still
                        // running could still become Blocked, so wait.
                        if join_impossible && (failed > 0 || pending_deps == 0) {
                            let status = if failed > 0 {
                                NodeStatus::Blocked
                            } else {
                                NodeStatus::Skipped
                            };
                            pattern_evidence(
                                &mut evidence,
                                if status == NodeStatus::Blocked {
                                    "node_blocked"
                                } else {
                                    "node_skipped"
                                },
                                Some(node.id()),
                                format!(
                                    "join {:?} not met: completed={completed} \
                                     failed/blocked={failed} deps={deps_len}{}",
                                    node.policy.join,
                                    if pending_deps > 0 {
                                        " (decided early; sibling branches still running)"
                                    } else {
                                        ""
                                    }
                                ),
                            );
                            let join_label = match node.policy.join {
                                JoinMode::All => "all",
                                JoinMode::Any => "any",
                                JoinMode::AnySettled => "any_settled",
                                JoinMode::AtLeast(_) => "at_least",
                            };
                            if status == NodeStatus::Blocked {
                                point(&sink, EventKind::Orchestration, "dag-node",
                                    Outcome::Failed,
                                    Some(Cause::new(
                                        "DAG_JOIN_DEPENDENCY_NOT_COMPLETED_INTERNAL")),
                                    Some(&dag_corr), |e| {
                                        e.detail_text("task_id", node.id())
                                            .detail_text("join_mode", join_label)
                                            .detail_int("completed_count", completed as i64)
                                            .detail_int("failed_or_blocked_count", failed as i64)
                                            .detail_int("dependency_count", deps_len as i64)
                                            .detail_bool("dispatched", false)
                                    });
                            } else {
                                point(&sink, EventKind::Orchestration, "dag-node",
                                    Outcome::Skipped, None, Some(&dag_corr), |e| {
                                        e.detail_text("task_id", node.id())
                                            .detail_text("join_mode", join_label)
                                            .detail_text("skip_reason", "join_not_met")
                                            .detail_bool("dispatched", false)
                                    });
                            }
                            outcomes.insert(
                                node.id().to_string(),
                                DagNodeOutcome {
                                    step_id: node.id().to_string(),
                                    status,
                                    result: Some(match status {
                                        NodeStatus::Blocked => {
                                            "blocked: join not met (dependency failed/blocked)"
                                                .into()
                                        }
                                        _ => "skipped: join not met (branches skipped)".into(),
                                    }),
                                    attempts: 0,
                                    agent: node.policy.agent.clone(),
                                    tool_dispatches: 0,
                                    cause_code: if status == NodeStatus::Blocked {
                                        Some(
                                            "DAG_JOIN_DEPENDENCY_NOT_COMPLETED_INTERNAL"
                                                .to_string(),
                                        )
                                    } else {
                                        None
                                    },
                                    pending_interrupt: None,
                                },
                            );
                            decided_any = true;
                            if status == NodeStatus::Blocked
                                && config.failure_policy == FailurePolicy::FailFast
                                && !fail_fast_triggered
                            {
                                fail_fast_triggered = true;
                                run_token.cancel_with(CancelReason::FailFast);
                                pattern_evidence(&mut evidence, "fail_fast_triggered",
                                    Some(node.id()),
                                    "blocked join under fail-fast; no new nodes dispatched");
                            }
                        }
                        continue;
                    }
                    if let Some(cond) = &node.policy.condition {
                        let cond_outcome = outcomes.get(&cond.on_step);
                        let cond_terminal = cond_outcome
                            .map(|o| o.status != NodeStatus::Pending)
                            .unwrap_or(false);
                        if !cond_terminal {
                            continue; // join met, condition dep still running
                        }
                        // A condition reads a *completed* result only.
                        // Evaluating it against a skipped/failed node's
                        // synthetic status text ("skipped: branch
                        // condition false...") could take a branch on
                        // words the step never produced.
                        let cond_completed = cond_outcome
                            .map(|o| o.status == NodeStatus::Completed)
                            .unwrap_or(false);
                        let dep_result = cond_outcome
                            .and_then(|o| o.result.clone())
                            .unwrap_or_default();
                        if !cond_completed || !cond.evaluate(&dep_result) {
                            pattern_evidence(
                                &mut evidence,
                                "node_skipped",
                                Some(node.id()),
                                format!("branch condition false: {}", cond.describe()),
                            );
                            point(&sink, EventKind::Orchestration, "dag-node",
                                Outcome::Skipped, None, Some(&dag_corr), |e| {
                                    e.detail_text("task_id", node.id())
                                        .detail_text("skip_reason", "branch_condition_false")
                                        .detail_text("condition_on_task_id", &cond.on_step)
                                        .detail_bool("dispatched", false)
                                });
                            outcomes.insert(
                                node.id().to_string(),
                                DagNodeOutcome {
                                    step_id: node.id().to_string(),
                                    status: NodeStatus::Skipped,
                                    result: Some(format!(
                                        "skipped: branch condition false ({})",
                                        cond.describe()
                                    )),
                                    attempts: 0,
                                    agent: node.policy.agent.clone(),
                                    tool_dispatches: 0,
                                    cause_code: None,
                                    pending_interrupt: None,
                                },
                            );
                            decided_any = true;
                            continue;
                        }
                        if branch_announced.insert(node.id().to_string()) {
                            pattern_evidence(
                                &mut evidence,
                                "branch_taken",
                                Some(node.id()),
                                format!("branch condition true: {}", cond.describe()),
                            );
                            point(&sink, EventKind::Orchestration, "dag-branch",
                                Outcome::Observed, None, Some(&dag_corr), |e| {
                                    e.detail_text("task_id", node.id())
                                        .detail_text("condition_on_task_id", &cond.on_step)
                                        .detail_bool("branch_taken", true)
                                });
                        }
                    }
                    runnable.push(node);
                }
                if fail_fast_triggered {
                    break;
                }
                // Order runnable nodes by the scheduling policy, then
                // fill every free slot (work-conserving).
                if config.scheduling != SchedulingPolicy::PlanOrder {
                    runnable.sort_by(|a, b| {
                        let by_priority = if config.scheduling == SchedulingPolicy::Priority {
                            b.policy.priority.cmp(&a.policy.priority)
                        } else {
                            std::cmp::Ordering::Equal
                        };
                        by_priority
                            .then_with(|| {
                                ranks
                                    .get(b.id())
                                    .copied()
                                    .unwrap_or(0)
                                    .cmp(&ranks.get(a.id()).copied().unwrap_or(0))
                            })
                            .then_with(|| plan_index[a.id()].cmp(&plan_index[b.id()]))
                    });
                }
                let free = config.max_parallel.saturating_sub(in_flight_count);
                let batch: Vec<&DagNode> = runnable.into_iter().take(free).collect();
                if batch.is_empty() {
                    if decided_any {
                        continue; // decisions may have unlocked dependents
                    }
                    break;
                }
                pattern_evidence(
                    &mut evidence,
                    "wave_started",
                    None,
                    format!(
                        "parallel={} scheduling={} nodes={:?}",
                        batch.len(),
                        config.scheduling.as_str(),
                        batch.iter().map(|n| n.id()).collect::<Vec<_>>()
                    ),
                );
                for node in batch {
                    let dep_results: Vec<(String, String)> = node
                        .step
                        .depends_on
                        .iter()
                        .filter(|d| {
                            outcomes
                                .get(*d)
                                .map(|o| o.status == NodeStatus::Completed)
                                .unwrap_or(false)
                        })
                        .map(|d| {
                            (
                                d.clone(),
                                outcomes[d].result.clone().unwrap_or_default(),
                            )
                        })
                        .collect();
                    dispatched.insert(node.id().to_string());
                    in_flight_count += 1;
                    let tx = tx.clone();
                    let budget = &budget;
                    let in_flight = &in_flight;
                    let peak = &peak;
                    let sink = &sink;
                    let dag_corr = &dag_corr;
                    let shared_budget = &shared_budget;
                    let run_token = &run_token;
                    scope.spawn(move || {
                        let now = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                        peak.fetch_max(now, Ordering::SeqCst);
                        // Every dispatched node sends exactly once,
                        // even on panic, so the scheduler never waits
                        // on a dead thread.
                        let out = std::panic::catch_unwind(
                            std::panic::AssertUnwindSafe(|| {
                                run_dag_node(
                                    node, &dep_results, budget, tools, factory, config,
                                    run_token, sink, dag_corr, shared_budget,
                                )
                            }),
                        )
                        .unwrap_or_else(|_| {
                            Err("dag pattern: node thread panicked".to_string())
                        });
                        in_flight.fetch_sub(1, Ordering::SeqCst);
                        let _ = tx.send(out);
                    });
                }
                if decided_any {
                    continue;
                }
                break;
            }

            if outcomes.len() >= nodes.len() {
                break;
            }
            if in_flight_count == 0 {
                if cancel.is_cancelled() && stop.is_none() && !fail_fast_triggered {
                    stop = Some(LoopStatus::Cancelled);
                }
                if stop.is_some() || fail_fast_triggered {
                    break;
                }
                // Unreachable after validation (acyclic, deps known);
                // fail closed rather than spin.
                return Err((
                    "dag pattern: no runnable or decidable nodes (graph stuck)".into(),
                    "DAG_STUCK_MISSING_DEPENDENCY_CONFIG",
                ));
            }
            // Wait for the next node to finish, then refill its slot.
            let result = match rx.recv() {
                Ok(result) => result,
                Err(_) => {
                    return Err((
                        "dag pattern: node thread panicked".into(),
                        "DAG_NODE_THREAD_PANIC_INTERNAL",
                    ));
                }
            };
            in_flight_count -= 1;
            let result = match result {
                Ok(result) => result,
                Err(msg) => {
                    // Fatal (checkpoint/agent/panic): stop siblings
                    // cooperatively; scope join drains them.
                    run_token.cancel_with(CancelReason::FailFast);
                    let cause = if msg.contains("panicked") {
                        "DAG_NODE_THREAD_PANIC_INTERNAL"
                    } else {
                        "CHECKPOINT_SAVE_FILE_IO"
                    };
                    return Err((msg, cause));
                }
            };
            model_calls += result.model_calls;
            dispatches += result.tool_dispatches;
            cache_hits += result.tool_cache_hits;
            node_retries += result.node_retries;
            evidence.extend(result.evidence);
            if let Some(s) = result.stop {
                if stop.is_none() {
                    stop = Some(s);
                }
            }
            let node_failed = matches!(
                result.outcome.status,
                NodeStatus::Failed | NodeStatus::Blocked
            );
            let failed_id = result.outcome.step_id.clone();
            if result.outcome.status != NodeStatus::Pending {
                outcomes.insert(result.outcome.step_id.clone(), result.outcome);
            } else {
                pending_outcomes.insert(result.outcome.step_id.clone(), result.outcome);
            }
            if node_failed
                && config.failure_policy == FailurePolicy::FailFast
                && !fail_fast_triggered
                && stop.is_none()
            {
                fail_fast_triggered = true;
                run_token.cancel_with(CancelReason::FailFast);
                pattern_evidence(
                    &mut evidence,
                    "fail_fast_triggered",
                    Some(&failed_id),
                    "terminal node failure under fail-fast; in-flight nodes \
                     cooperatively cancelled, no new nodes dispatched",
                );
                point(&sink, EventKind::Orchestration, "dag-fail-fast",
                    Outcome::Observed, None, Some(&dag_corr), |e| {
                        e.detail_text("task_id", &failed_id)
                            .detail_text("failure_policy", config.failure_policy.as_str())
                    });
            }
        }
        Ok(())
    });
    if let Err((msg, cause)) = schedule_result {
        dag_op.fail(Cause::new(cause), Outcome::Failed, |e| {
            e.detail_fingerprint("error_fingerprint", &msg)
                .detail_int("decided_count", outcomes.len() as i64)
                .detail_int("nodes_count", nodes.len() as i64)
        });
        return Err(msg);
    }

    let status = if let Some(s) = stop {
        s
    } else if outcomes.values().all(|o| o.status == NodeStatus::Completed) {
        LoopStatus::Completed
    } else if outcomes
        .values()
        .any(|o| matches!(o.status, NodeStatus::Failed | NodeStatus::Blocked))
    {
        LoopStatus::Failed
    } else {
        // Completed + skipped branches only: the taken path succeeded.
        LoopStatus::Completed
    };
    pattern_evidence(&mut evidence, "dag_finished", None, format!("status={status:?}"));
    for (i, e) in evidence.iter_mut().enumerate() {
        e.seq = i as u64 + 1;
    }

    let has_dependents: std::collections::HashSet<&str> = nodes
        .iter()
        .flat_map(|n| n.step.depends_on.iter().map(|d| d.as_str()))
        .collect();
    let final_text = nodes
        .iter()
        .rev()
        .filter(|n| !has_dependents.contains(n.id()))
        .find_map(|n| {
            outcomes
                .get(n.id())
                .filter(|o| o.status == NodeStatus::Completed)
                .and_then(|o| o.result.clone())
        });
    for node in nodes {
        if outcomes.contains_key(node.id()) {
            continue;
        }
        if let Some(pending) = pending_outcomes.remove(node.id()) {
            outcomes.insert(node.id().to_string(), pending);
            continue;
        }
        // Never dispatched (budget stop / cancel / fail-fast /
        // waiting on a human interrupt): say so in the outcome and
        // in the monitor, or the node is invisible in the timeline
        // and its Pending status has no recorded reason.
        let (stop_reason, cause): (&str, Option<Cause>) = match status {
            LoopStatus::BudgetExhausted => ("budget_exhausted", Some(budget_cause())),
            LoopStatus::Cancelled => ("cancelled", Some(cancelled_cause())),
            LoopStatus::Interrupted => ("interrupted", None),
            LoopStatus::Paused => ("paused", None),
            LoopStatus::Failed if fail_fast_triggered => (
                "fail_fast",
                Some(Cause::new("DAG_FAIL_FAST_ABANDONED_INTERNAL")),
            ),
            _ => ("not_dispatched", None),
        };
        point(&sink, EventKind::Orchestration, "dag-node", Outcome::Observed,
            cause.clone(), Some(&dag_corr), |e| {
                e.detail_text("task_id", node.id())
                    .detail_text("status", "pending")
                    .detail_text("stop_reason", stop_reason)
                    .detail_bool("dispatched", false)
            });
        outcomes.insert(node.id().to_string(), DagNodeOutcome {
            step_id: node.id().to_string(),
            status: NodeStatus::Pending,
            result: None,
            attempts: 0,
            agent: node.policy.agent.clone(),
            tool_dispatches: 0,
            cause_code: cause.map(|c| c.code),
            pending_interrupt: None,
        });
    }

    let peak_parallel = peak.load(Ordering::SeqCst);
    let dag_counts = |e: unified_core::bug_monitor::BugEvent| {
        e.detail_int("model_calls", model_calls as i64)
            .detail_int("tool_dispatches", dispatches as i64)
            .detail_int("tool_cache_hits", cache_hits as i64)
            .detail_int("node_retries", node_retries as i64)
            .detail_int("peak_parallel", peak_parallel as i64)
    };
    match status {
        LoopStatus::Completed => dag_op.finish(Outcome::Ok, None, |e| {
            dag_counts(e).detail_text("status", "completed")
        }),
        LoopStatus::Paused => dag_op.finish(Outcome::Observed, None, |e| {
            dag_counts(e).detail_text("status", "paused")
        }),
        LoopStatus::BudgetExhausted => {
            dag_op.finish(Outcome::Observed, Some(budget_cause()), |e| {
                dag_counts(e).detail_text("status", "budget_exhausted")
            })
        }
        LoopStatus::Interrupted => dag_op.finish(Outcome::Observed, None, |e| {
            dag_counts(e).detail_text("status", "interrupted")
        }),
        LoopStatus::Cancelled => dag_op.fail(cancelled_cause(), Outcome::Abandoned, |e| {
            dag_counts(e).detail_text("status", "cancelled")
        }),
        LoopStatus::Failed => {
            let cause = nodes.iter()
                .filter_map(|n| outcomes.get(n.id()))
                .find(|o| o.status == NodeStatus::Failed)
                .and_then(|o| o.cause_code.clone())
                .map(Cause::new)
                .unwrap_or_else(|| Cause::new("DAG_JOIN_DEPENDENCY_NOT_COMPLETED_INTERNAL"));
            let outcome = outcome_for_cause(&cause);
            dag_op.fail(cause, outcome, |e| dag_counts(e).detail_text("status", "failed"));
        }
    }

    let pending_interrupts: Vec<PendingInterrupt> = outcomes
        .values()
        .filter_map(|o| o.pending_interrupt.clone())
        .collect();
    Ok(DagRunOutcome {
        status,
        nodes: outcomes,
        final_text,
        evidence,
        model_calls,
        tool_dispatches: dispatches,
        tool_cache_hits: cache_hits,
        node_retries,
        peak_parallel,
        pending_interrupts,
        budget: shared_budget.report(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

    fn temp_checkpoint(tag: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, AtomicOrdering::SeqCst);
        std::env::temp_dir().join(format!(
            "unified-agent-loop-{tag}-{}-{n}/checkpoint.json",
            std::process::id()
        ))
    }

    fn add_tool(counter: Arc<AtomicUsize>) -> SimpleToolRegistry {
        let mut tools = SimpleToolRegistry::new();
        tools.register(
            ToolSpec::new(
                "add",
                "Add two numbers",
                json!({"type":"object","properties":{"a":{"type":"number"},"b":{"type":"number"}}}),
            ),
            move |args| {
                counter.fetch_add(1, AtomicOrdering::SeqCst);
                let a = args["a"].as_i64().ok_or("a missing")?;
                let b = args["b"].as_i64().ok_or("b missing")?;
                Ok(format!("{}", a + b))
            },
        );
        tools
    }

    #[test]
    fn multi_step_plan_completes_and_tool_result_feeds_next_step() {
        let counter = Arc::new(AtomicUsize::new(0));
        let tools = add_tool(Arc::clone(&counter));
        // Step a: call add(20,22), then answer using the tool result.
        // Step b: must see step a's result in its prompt.
        let provider = MockProvider::from_fn(|req, _| {
            let joined: String = req
                .messages
                .iter()
                .map(|m| m.content.clone())
                .collect::<Vec<_>>()
                .join("\n");
            match req.step_id.as_str() {
                "compute" if req.messages.len() == 2 => {
                    Ok(ModelResponse::calls(vec![ToolCall::new(
                        "call-1",
                        "add",
                        json!({"a": 20, "b": 22}),
                    )]))
                }
                "compute" => {
                    let tool_msg = req
                        .messages
                        .iter()
                        .find(|m| m.role == "tool")
                        .expect("tool result must be fed back to the model");
                    assert_eq!(tool_msg.tool_call_id.as_deref(), Some("call-1"));
                    assert_eq!(tool_msg.content, "42");
                    Ok(ModelResponse::text(format!("sum is {}", tool_msg.content)))
                }
                "report" => {
                    assert!(
                        joined.contains("sum is 42"),
                        "dependency result must reach next step prompt: {joined}"
                    );
                    Ok(ModelResponse::text("REPORT: sum is 42"))
                }
                other => Err(ProviderError::Fatal(format!("unexpected step {other}"))),
            }
        });
        let plan = vec![
            PlanStep::new("compute", "Compute", "add 20 and 22").criteria(&["contains:42"]),
            PlanStep::new("report", "Report", "report the sum")
                .depends_on(&["compute"])
                .criteria(&["contains:REPORT"]),
        ];
        let outcome = run_agent_loop(
            &plan,
            &provider,
            &tools,
            &AgentLoopConfig::default(),
            &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(outcome.status, LoopStatus::Completed, "{}", outcome.evidence_text());
        assert_eq!(outcome.final_text.as_deref(), Some("REPORT: sum is 42"));
        assert_eq!(counter.load(AtomicOrdering::SeqCst), 1);
        assert_eq!(outcome.tool_dispatches, 1);
        assert_eq!(outcome.model_calls, 3);
        let kinds: Vec<&str> = outcome.evidence.iter().map(|e| e.kind.as_str()).collect();
        for expected in ["model_call", "tool_dispatch", "verifier_passed", "step_completed", "run_completed"] {
            assert!(kinds.contains(&expected), "evidence missing {expected}: {kinds:?}");
        }
    }

    #[test]
    fn verifier_rejection_triggers_bounded_repair_and_dedupes_tool_call() {
        let counter = Arc::new(AtomicUsize::new(0));
        let tools = add_tool(Arc::clone(&counter));
        // Attempt 0: tool call, then a final missing the criterion.
        // Repair attempt: repeats the SAME tool call id (must be cached,
        // not re-dispatched), then a correct final.
        let provider = MockProvider::scripted(vec![
            Ok(ModelResponse::calls(vec![ToolCall::new("c1", "add", json!({"a":1,"b":2}))])),
            Ok(ModelResponse::text("done")),
            Ok(ModelResponse::calls(vec![ToolCall::new("c1", "add", json!({"a":1,"b":2}))])),
            Ok(ModelResponse::text("answer 3")),
        ]);
        let plan = vec![PlanStep::new("s", "S", "add").criteria(&["contains:3"])];
        let outcome = run_agent_loop(
            &plan,
            &provider,
            &tools,
            &AgentLoopConfig::default(),
            &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(outcome.status, LoopStatus::Completed, "{}", outcome.evidence_text());
        assert_eq!(outcome.repairs, 1);
        assert_eq!(counter.load(AtomicOrdering::SeqCst), 1, "exactly-once per call id");
        assert_eq!(outcome.tool_cache_hits, 1);
        // The repair prompt carried the verifier failure.
        let repair_req = &provider.requests()[2];
        assert_eq!(repair_req.attempt, 1);
        assert!(repair_req
            .messages
            .iter()
            .any(|m| m.content.contains("rejected by the verifier")));
    }

    #[test]
    fn verifier_rejection_exhausts_repairs_and_blocks_dependents() {
        let provider = MockProvider::from_fn(|_, _| Ok(ModelResponse::text("never right")));
        let plan = vec![
            PlanStep::new("a", "A", "x").criteria(&["contains:required"]),
            PlanStep::new("b", "B", "y").depends_on(&["a"]),
            PlanStep::new("independent", "I", "z").criteria(&["contains:never"]),
        ];
        let config = AgentLoopConfig { max_repairs_per_step: 2, ..Default::default() };
        let outcome =
            run_agent_loop(&plan, &provider, &NoTools, &config, &CancellationToken::new())
                .unwrap();
        assert_eq!(outcome.status, LoopStatus::Failed);
        assert_eq!(outcome.steps["a"].status, StepStatus::Failed);
        assert_eq!(outcome.steps["a"].attempts, 3, "1 + 2 bounded repairs, no infinite loop");
        assert_eq!(outcome.steps["b"].status, StepStatus::Blocked);
        assert_eq!(
            outcome.steps["independent"].status,
            StepStatus::Completed,
            "independent steps still run"
        );
    }

    #[test]
    fn checkpoint_resume_does_not_redispatch_completed_steps() {
        let path = temp_checkpoint("resume");
        let counter = Arc::new(AtomicUsize::new(0));
        let tools = add_tool(Arc::clone(&counter));
        let plan = vec![
            PlanStep::new("first", "First", "add").criteria(&["contains:3"]),
            PlanStep::new("second", "Second", "finish")
                .depends_on(&["first"])
                .criteria(&["contains:FINAL"]),
        ];
        // Run 1: bounded slice of one step, then Paused with checkpoint.
        let provider1 = MockProvider::scripted(vec![
            Ok(ModelResponse::calls(vec![ToolCall::new("c1", "add", json!({"a":1,"b":2}))])),
            Ok(ModelResponse::text("got 3")),
        ]);
        let config = AgentLoopConfig {
            checkpoint_path: Some(path.clone()),
            max_steps_per_run: Some(1),
            ..Default::default()
        };
        let out1 =
            run_agent_loop(&plan, &provider1, &tools, &config, &CancellationToken::new())
                .unwrap();
        assert_eq!(out1.status, LoopStatus::Paused, "{}", out1.evidence_text());
        assert_eq!(out1.steps["first"].status, StepStatus::Completed);
        assert_eq!(out1.steps["second"].status, StepStatus::Pending);
        assert!(path.exists(), "checkpoint written mid-loop");

        // Run 2 (fresh provider): only the second step may be asked.
        let provider2 = MockProvider::from_fn(|req, _| {
            assert_eq!(req.step_id, "second", "completed step must not re-run");
            Ok(ModelResponse::text("FINAL"))
        });
        let config2 = AgentLoopConfig {
            checkpoint_path: Some(path.clone()),
            ..Default::default()
        };
        let out2 =
            run_agent_loop(&plan, &provider2, &tools, &config2, &CancellationToken::new())
                .unwrap();
        assert_eq!(out2.status, LoopStatus::Completed, "{}", out2.evidence_text());
        assert_eq!(out2.final_text.as_deref(), Some("FINAL"));
        assert_eq!(provider2.call_count(), 1);
        assert_eq!(counter.load(AtomicOrdering::SeqCst), 1, "tool not re-dispatched on resume");
        assert!(out2.evidence.iter().any(|e| e.kind == "resumed"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn crash_intent_is_not_redispatched_on_resume() {
        let path = temp_checkpoint("intent");
        let counter = Arc::new(AtomicUsize::new(0));
        let tools = add_tool(Arc::clone(&counter));
        let plan = vec![PlanStep::new("s", "S", "add").criteria(&["contains:recovered"])];
        // Simulate a crash after the intent was checkpointed but before
        // the tool result was recorded.
        let mut cp = LoopCheckpoint::fresh(&plan);
        let call = ToolCall::new("c-crash", "add", json!({"a": 1, "b": 2}));
        cp.dispatched.insert(
            dispatch_key("s", &call),
            DispatchRecord {
                step_id: "s".into(),
                call_id: "c-crash".into(),
                tool: "add".into(),
                arguments: call.arguments.clone(),
                state: "intent".into(),
                ok: None,
                result: None,
                fingerprint: None,
            },
        );
        cp.save_to(&path).unwrap();

        let provider = MockProvider::from_fn(|req, i| {
            if i == 0 {
                Ok(ModelResponse::calls(vec![ToolCall::new(
                    "c-crash",
                    "add",
                    json!({"a": 1, "b": 2}),
                )]))
            } else {
                let tool_msg = req.messages.iter().find(|m| m.role == "tool").unwrap();
                assert!(
                    tool_msg.content.contains("dispatch_outcome_unknown"),
                    "{}",
                    tool_msg.content
                );
                Ok(ModelResponse::text("recovered without redispatch"))
            }
        });
        let config = AgentLoopConfig {
            checkpoint_path: Some(path.clone()),
            ..Default::default()
        };
        let outcome =
            run_agent_loop(&plan, &provider, &tools, &config, &CancellationToken::new())
                .unwrap();
        assert_eq!(outcome.status, LoopStatus::Completed, "{}", outcome.evidence_text());
        assert_eq!(counter.load(AtomicOrdering::SeqCst), 0, "unknown dispatch never repeated");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn cancellation_checkpoints_and_resume_finishes() {
        let path = temp_checkpoint("cancel");
        let cancel = CancellationToken::new();
        let cancel_in_provider = cancel.clone();
        let provider = MockProvider::from_fn(move |req, _| {
            if req.step_id == "b" {
                cancel_in_provider.cancel();
            }
            Ok(ModelResponse::text(format!("done {}", req.step_id)))
        });
        let plan = vec![
            PlanStep::new("a", "A", "x"),
            PlanStep::new("b", "B", "y").depends_on(&["a"]),
            PlanStep::new("c", "C", "z").depends_on(&["b"]),
        ];
        let config = AgentLoopConfig {
            checkpoint_path: Some(path.clone()),
            ..Default::default()
        };
        let out1 = run_agent_loop(&plan, &provider, &NoTools, &config, &cancel).unwrap();
        assert_eq!(out1.status, LoopStatus::Cancelled, "{}", out1.evidence_text());
        assert_eq!(out1.steps["c"].status, StepStatus::Pending);

        let provider2 = MockProvider::from_fn(|req, _| {
            assert_eq!(req.step_id, "c", "only the unfinished step resumes");
            Ok(ModelResponse::text("done c"))
        });
        let out2 =
            run_agent_loop(&plan, &provider2, &NoTools, &config, &CancellationToken::new())
                .unwrap();
        assert_eq!(out2.status, LoopStatus::Completed, "{}", out2.evidence_text());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn refusal_is_not_retried_and_transient_errors_are_bounded() {
        // Refusal: one call, step failed, dependent blocked.
        let provider = MockProvider::from_fn(|req, _| {
            if req.step_id == "a" {
                Ok(ModelResponse::refusal("site refused the request"))
            } else {
                Ok(ModelResponse::text("ok"))
            }
        });
        let plan = vec![
            PlanStep::new("a", "A", "x"),
            PlanStep::new("b", "B", "y").depends_on(&["a"]),
        ];
        let outcome = run_agent_loop(
            &plan,
            &provider,
            &NoTools,
            &AgentLoopConfig::default(),
            &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(outcome.status, LoopStatus::Failed);
        assert_eq!(provider.call_count(), 1, "refusal never retried");
        assert!(outcome.steps["a"].result.as_deref().unwrap().contains("refusal"));
        assert_eq!(outcome.steps["b"].status, StepStatus::Blocked);

        // Transient: retried up to the bound, then succeeds.
        let provider = MockProvider::scripted(vec![
            Err(ProviderError::Transient("connection reset".into())),
            Err(ProviderError::Http { status: 503, message: "busy".into() }),
            Ok(ModelResponse::text("recovered")),
        ]);
        let config = AgentLoopConfig { max_provider_retries: 2, ..Default::default() };
        let outcome = run_agent_loop(
            &[PlanStep::new("s", "S", "x")],
            &provider,
            &NoTools,
            &config,
            &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(outcome.status, LoopStatus::Completed);
        assert_eq!(provider.call_count(), 3);

        // Transient forever: bounded, then failed (no infinite loop).
        let provider =
            MockProvider::from_fn(|_, _| Err(ProviderError::Transient("down".into())));
        let outcome = run_agent_loop(
            &[PlanStep::new("s", "S", "x")],
            &provider,
            &NoTools,
            &config,
            &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(outcome.status, LoopStatus::Failed);
        assert_eq!(provider.call_count(), 3, "1 + 2 retries");
    }

    #[test]
    fn tool_round_and_model_call_budgets_stop_runaway_loops() {
        let counter = Arc::new(AtomicUsize::new(0));
        let tools = add_tool(Arc::clone(&counter));
        // Model that always wants another tool call (fresh id each time).
        let provider = MockProvider::from_fn(|_, i| {
            Ok(ModelResponse::calls(vec![ToolCall::new(
                &format!("c{i}"),
                "add",
                json!({"a": 1, "b": 1}),
            )]))
        });
        let config = AgentLoopConfig { max_tool_rounds_per_step: 2, ..Default::default() };
        let outcome = run_agent_loop(
            &[PlanStep::new("s", "S", "loop")],
            &provider,
            &tools,
            &config,
            &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(outcome.status, LoopStatus::Failed);
        assert_eq!(counter.load(AtomicOrdering::SeqCst), 2, "dispatch stops at the round budget");

        // Model-call budget: resumable BudgetExhausted, not a hang.
        let provider = MockProvider::from_fn(|_, _| Ok(ModelResponse::text("ok")));
        let plan = vec![
            PlanStep::new("a", "A", "x"),
            PlanStep::new("b", "B", "y").depends_on(&["a"]),
        ];
        let config = AgentLoopConfig { max_model_calls: 1, ..Default::default() };
        let outcome =
            run_agent_loop(&plan, &provider, &NoTools, &config, &CancellationToken::new())
                .unwrap();
        assert_eq!(outcome.status, LoopStatus::BudgetExhausted);
        assert_eq!(outcome.steps["a"].status, StepStatus::Completed);
        assert_eq!(outcome.steps["b"].status, StepStatus::Pending);
    }

    #[test]
    fn unknown_tool_error_feeds_back_and_model_recovers() {
        let provider = MockProvider::scripted(vec![
            Ok(ModelResponse::calls(vec![ToolCall::new("c1", "nope", json!({}))])),
            Ok(ModelResponse::text("recovered")),
        ]);
        let outcome = run_agent_loop(
            &[PlanStep::new("s", "S", "x").criteria(&["contains:recovered"])],
            &provider,
            &NoTools,
            &AgentLoopConfig::default(),
            &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(outcome.status, LoopStatus::Completed, "{}", outcome.evidence_text());
        let second = &provider.requests()[1];
        assert!(second
            .messages
            .iter()
            .any(|m| m.role == "tool" && m.content.contains("unknown tool: nope")));
    }

    #[test]
    fn invalid_plan_and_foreign_checkpoint_fail_closed() {
        let provider = MockProvider::scripted(vec![]);
        let cycle = vec![
            PlanStep::new("a", "A", "x").depends_on(&["b"]),
            PlanStep::new("b", "B", "y").depends_on(&["a"]),
        ];
        assert!(run_agent_loop(
            &cycle,
            &provider,
            &NoTools,
            &AgentLoopConfig::default(),
            &CancellationToken::new()
        )
        .unwrap_err()
        .contains("cycle"));
        let unknown = vec![PlanStep::new("a", "A", "x").depends_on(&["ghost"])];
        assert!(run_agent_loop(
            &unknown,
            &provider,
            &NoTools,
            &AgentLoopConfig::default(),
            &CancellationToken::new()
        )
        .unwrap_err()
        .contains("unknown step"));

        let path = temp_checkpoint("foreign");
        LoopCheckpoint::fresh(&[PlanStep::new("other", "O", "x")])
            .save_to(&path)
            .unwrap();
        let config = AgentLoopConfig {
            checkpoint_path: Some(path.clone()),
            ..Default::default()
        };
        let err = run_agent_loop(
            &[PlanStep::new("s", "S", "x")],
            &provider,
            &NoTools,
            &config,
            &CancellationToken::new(),
        )
        .unwrap_err();
        assert!(err.contains("different plan"), "{err}");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn evidence_trail_redacts_secrets() {
        let provider = MockProvider::scripted(vec![
            Ok(ModelResponse::text("api_key = sk-1234567890abcdefghij")),
            Ok(ModelResponse::text("clean answer")),
        ]);
        let outcome = run_agent_loop(
            &[PlanStep::new("s", "S", "x")],
            &provider,
            &NoTools,
            &AgentLoopConfig::default(),
            &CancellationToken::new(),
        )
        .unwrap();
        // Secret scan rejects attempt 0, repair succeeds.
        assert_eq!(outcome.status, LoopStatus::Completed, "{}", outcome.evidence_text());
        assert!(
            !outcome.evidence_text().contains("sk-1234567890abcdefghij"),
            "evidence must not leak the secret"
        );
    }

    #[test]
    fn factory_roles_profiles_clamp_and_forbidden_tools_never_dispatch() {
        let factory = AgentFactory::builtins();
        assert_eq!(factory.names().len(), 6);
        assert_eq!(factory.by_role(&AgentRole::Reviewer).unwrap().name, "reviewer");
        assert!(factory.spawn("ghost", &AgentLoopConfig::default()).is_err());
        let mut dup = AgentFactory::builtins();
        assert!(dup
            .register(AgentSpec::new("coder", AgentRole::Coder, CapabilityProfile::unrestricted()))
            .is_err());

        // Profile caps clamp, never widen, the base config.
        let base = AgentLoopConfig {
            max_tool_rounds_per_step: 8,
            max_repairs_per_step: 2,
            ..Default::default()
        };
        let reviewer = factory.spawn("reviewer", &base).unwrap();
        assert_eq!(reviewer.config.max_tool_rounds_per_step, 0);
        assert!(reviewer.config.system_prompt.contains("Role: reviewer"));

        // Reviewer sees no tools; an invented call is refused at the
        // filter and never reaches the inner registry.
        let counter = Arc::new(AtomicUsize::new(0));
        let tools = add_tool(Arc::clone(&counter));
        let provider = MockProvider::from_fn(|req, i| {
            assert!(req.tools.is_empty(), "no-tool profile must hide specs");
            if i == 0 {
                Ok(ModelResponse::calls(vec![ToolCall::new("x1", "add", json!({"a":1,"b":2}))]))
            } else {
                let tool_msg = req.messages.iter().find(|m| m.role == "tool").unwrap();
                assert!(tool_msg.content.contains("tool_forbidden_for_agent"), "{}", tool_msg.content);
                Ok(ModelResponse::text("reviewed without tools"))
            }
        });
        // Tool rounds clamp to 0 would fail the step before dispatch;
        // use a custom agent with rounds allowed but an empty allowlist
        // to prove the dispatch-side refusal itself.
        let mut f2 = AgentFactory::new();
        f2.register(AgentSpec::new(
            "auditor",
            AgentRole::Custom("auditor".into()),
            CapabilityProfile { max_tool_rounds: 4, ..CapabilityProfile::no_tools() },
        ))
        .unwrap();
        let auditor = f2.spawn("auditor", &base).unwrap();
        let outcome = auditor
            .run(
                &[PlanStep::new("s", "S", "review").criteria(&["contains:reviewed"])],
                &provider,
                &tools,
                &CancellationToken::new(),
            )
            .unwrap();
        assert_eq!(outcome.status, LoopStatus::Completed, "{}", outcome.evidence_text());
        assert_eq!(counter.load(AtomicOrdering::SeqCst), 0, "forbidden tool never dispatched");
    }

    #[test]
    fn fan_out_fan_in_bounded_parallelism_and_join_sees_all_branches() {
        let in_flight = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        // Lock-free provider: MockProvider runs its handler under a
        // mutex, which would serialize the branches it should prove
        // parallel.
        struct SleepProvider {
            in_flight: Arc<AtomicUsize>,
            peak: Arc<AtomicUsize>,
            requests: Mutex<Vec<ModelRequest>>,
        }
        impl ModelProvider for SleepProvider {
            fn complete(&self, req: &ModelRequest) -> Result<ModelResponse, ProviderError> {
                self.requests.lock().unwrap().push(req.clone());
                let now = self.in_flight.fetch_add(1, AtomicOrdering::SeqCst) + 1;
                self.peak.fetch_max(now, AtomicOrdering::SeqCst);
                std::thread::sleep(Duration::from_millis(30));
                self.in_flight.fetch_sub(1, AtomicOrdering::SeqCst);
                Ok(ModelResponse::text(format!("result-{}", req.step_id)))
            }
        }
        let provider = SleepProvider {
            in_flight: Arc::clone(&in_flight),
            peak: Arc::clone(&peak),
            requests: Mutex::new(Vec::new()),
        };
        let items: Vec<String> = (1..=6).map(|i| format!("item{i}")).collect();
        let branches = fan_out(
            &PlanStep::new("branch", "Research {item}", "research {item}").criteria(&["contains:result-"]),
            &items,
        );
        assert_eq!(branches[2].id(), "branch-3");
        assert!(branches[2].step.prompt.contains("item3"));
        let mut nodes = branches.clone();
        nodes.push(fan_in("join", "Join", "combine", &branches, JoinMode::All));
        let config = DagPatternConfig { max_parallel: 2, ..Default::default() };
        let outcome = run_dag_pattern(
            &nodes, &provider, &NoTools, None, &config, &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(outcome.status, LoopStatus::Completed, "{}", outcome.evidence_text());
        assert!(outcome.peak_parallel <= 2, "bound respected: {}", outcome.peak_parallel);
        assert_eq!(peak.load(AtomicOrdering::SeqCst), 2, "branches really ran in parallel");
        // Join prompt carried every branch result.
        let join_req = provider.requests.lock().unwrap().clone().into_iter().find(|r| r.step_id == "join").unwrap();
        let joined = join_req.messages.iter().map(|m| m.content.as_str()).collect::<Vec<_>>().join("\n");
        for i in 1..=6 {
            assert!(joined.contains(&format!("result-branch-{i}")), "missing branch {i}: {joined}");
        }
        assert_eq!(outcome.final_text.as_deref(), Some("result-join"));
    }

    #[test]
    fn conditional_branches_skip_and_any_join_completes() {
        let provider = MockProvider::from_fn(|req, _| {
            Ok(ModelResponse::text(match req.step_id.as_str() {
                "triage" => "severity: high".to_string(),
                other => format!("did {other}"),
            }))
        });
        let nodes = vec![
            DagNode::new(PlanStep::new("triage", "Triage", "classify")),
            DagNode::new(PlanStep::new("escalate", "Escalate", "page").depends_on(&["triage"]))
                .when(BranchCondition::contains("triage", "high")),
            DagNode::new(PlanStep::new("close", "Close", "close quietly").depends_on(&["triage"]))
                .when(BranchCondition::contains("triage", "low")),
            DagNode::new(
                PlanStep::new("report", "Report", "report").depends_on(&["escalate", "close"]),
            )
            .join(JoinMode::Any),
            // All-join over a skipped branch skips (does not fail).
            DagNode::new(PlanStep::new("audit", "Audit", "audit").depends_on(&["close"])),
        ];
        let outcome = run_dag_pattern(
            &nodes, &provider, &NoTools, None, &DagPatternConfig::default(),
            &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(outcome.status, LoopStatus::Completed, "{}", outcome.evidence_text());
        assert_eq!(outcome.nodes["escalate"].status, NodeStatus::Completed);
        assert_eq!(outcome.nodes["close"].status, NodeStatus::Skipped);
        assert_eq!(outcome.nodes["report"].status, NodeStatus::Completed);
        assert_eq!(outcome.nodes["audit"].status, NodeStatus::Skipped);
        // Skipped nodes never called the model.
        assert!(!provider.requests().iter().any(|r| r.step_id == "close" || r.step_id == "audit"));
        let kinds: Vec<&str> = outcome.evidence.iter().map(|e| e.kind.as_str()).collect();
        assert!(kinds.contains(&"branch_taken") && kinds.contains(&"node_skipped"));

        // Condition on a non-dependency and unknown agent fail closed
        // before any model call.
        let bad = vec![
            DagNode::new(PlanStep::new("a", "A", "x")),
            DagNode::new(PlanStep::new("b", "B", "y").depends_on(&["a"]))
                .when(BranchCondition::contains("ghost", "x")),
        ];
        assert!(run_dag_pattern(&bad, &provider, &NoTools, None,
            &DagPatternConfig::default(), &CancellationToken::new()).is_err());
        let bad_agent = vec![DagNode::new(PlanStep::new("a", "A", "x")).agent("ghost")];
        assert!(run_dag_pattern(&bad_agent, &provider, &NoTools,
            Some(&AgentFactory::builtins()), &DagPatternConfig::default(),
            &CancellationToken::new()).is_err());
    }

    #[test]
    fn node_retry_backoff_preserves_exactly_once_and_never_retries_refusal() {
        // Backoff schedule: deterministic capped exponential.
        let policy = RetryPolicy::new(4, 100, 350);
        let delays: Vec<u64> = (0..4).map(|i| policy.delay_for(i).as_millis() as u64).collect();
        assert_eq!(delays, vec![100, 200, 350, 350]);
        assert!(is_retryable_node_failure("provider_error: provider transient error: down"));
        assert!(is_retryable_node_failure("provider_error: provider HTTP 503: busy"));
        assert!(!is_retryable_node_failure("refusal: provider refusal: no"));
        assert!(!is_retryable_node_failure("verifier_rejected after 3 attempt(s): x"));
        assert!(!is_retryable_node_failure("provider_error: provider HTTP 400: bad"));

        // Attempt 1: tool dispatched, then transient provider failure
        // (provider retries off) fails the node. Node retry repeats the
        // same call id: checkpoint ledger must cache-hit, not re-dispatch.
        let dir = temp_checkpoint("dag-retry").parent().unwrap().to_path_buf();
        let counter = Arc::new(AtomicUsize::new(0));
        let tools = add_tool(Arc::clone(&counter));
        let calls = Arc::new(AtomicUsize::new(0));
        let calls2 = Arc::clone(&calls);
        let provider = MockProvider::from_fn(move |req, _| {
            let n = calls2.fetch_add(1, AtomicOrdering::SeqCst);
            match n {
                0 | 2 => Ok(ModelResponse::calls(vec![ToolCall::new(
                    "c1", "add", json!({"a": 20, "b": 22}),
                )])),
                1 => Err(ProviderError::Transient("connection reset".into())),
                _ => {
                    let tool_msg = req.messages.iter().find(|m| m.role == "tool").unwrap();
                    assert_eq!(tool_msg.content, "42", "cached result on retry");
                    Ok(ModelResponse::text("sum is 42"))
                }
            }
        });
        let nodes = vec![DagNode::new(
            PlanStep::new("calc", "Calc", "add").criteria(&["contains:42"]),
        )
        .retry(RetryPolicy::new(2, 1, 2))];
        let config = DagPatternConfig {
            checkpoint_dir: Some(dir.clone()),
            base: AgentLoopConfig { max_provider_retries: 0, ..Default::default() },
            ..Default::default()
        };
        let outcome = run_dag_pattern(
            &nodes, &provider, &tools, None, &config, &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(outcome.status, LoopStatus::Completed, "{}", outcome.evidence_text());
        assert_eq!(outcome.nodes["calc"].attempts, 2);
        assert_eq!(outcome.node_retries, 1);
        assert_eq!(counter.load(AtomicOrdering::SeqCst), 1, "exactly-once across node retry");
        assert_eq!(outcome.tool_dispatches, 1);
        assert!(outcome.tool_cache_hits >= 1);
        assert!(outcome.evidence.iter().any(|e| e.kind == "node_retry"
            && e.detail.contains("1ms backoff")));
        let _ = std::fs::remove_dir_all(&dir);

        // Refusal with a retry policy: exactly one attempt.
        let provider = MockProvider::from_fn(|_, _| Ok(ModelResponse::refusal("no")));
        let nodes = vec![DagNode::new(PlanStep::new("s", "S", "x"))
            .retry(RetryPolicy::new(3, 1, 2))];
        let outcome = run_dag_pattern(
            &nodes, &provider, &NoTools, None, &DagPatternConfig::default(),
            &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(outcome.status, LoopStatus::Failed);
        assert_eq!(outcome.nodes["s"].attempts, 1);
        assert_eq!(provider.call_count(), 1);
    }

    /// Live-ish multi-agent loop: factory agents fan out over items with
    /// tools, a conditional branch is skipped, a summarizer joins.
    #[test]
    fn liveish_multi_agent_factory_dag_with_mock_model() {
        let counter = Arc::new(AtomicUsize::new(0));
        let tools = add_tool(Arc::clone(&counter));
        let provider = MockProvider::from_fn(|req, _| {
            let joined = req.messages.iter().map(|m| m.content.as_str())
                .collect::<Vec<_>>().join("\n");
            // Role prompt from the factory profile must reach the model.
            assert!(joined.contains("Role:"), "agent role prompt missing: {joined}");
            if req.step_id.starts_with("research-") {
                if req.messages.iter().any(|m| m.role == "tool") {
                    let v = &req.messages.iter().find(|m| m.role == "tool").unwrap().content;
                    Ok(ModelResponse::text(format!("finding {} = {v}", req.step_id)))
                } else {
                    Ok(ModelResponse::calls(vec![ToolCall::new(
                        &format!("call-{}", req.step_id), "add", json!({"a": 1, "b": 2}),
                    )]))
                }
            } else if req.step_id == "summary" {
                for i in 1..=3 {
                    assert!(joined.contains(&format!("finding research-{i} = 3")),
                        "summary must see branch {i}: {joined}");
                }
                assert!(req.tools.is_empty(), "summarizer profile has no tools");
                Ok(ModelResponse::text("SUMMARY of 3 findings"))
            } else {
                Err(ProviderError::Fatal(format!("unexpected step {}", req.step_id)))
            }
        });
        let items: Vec<String> = vec!["alpha".into(), "beta".into(), "gamma".into()];
        let branches: Vec<DagNode> = fan_out(
            &PlanStep::new("research", "Research {item}", "research {item}")
                .criteria(&["contains:finding"]),
            &items,
        )
        .into_iter()
        .map(|n| n.agent("researcher").retry(RetryPolicy::new(1, 1, 2)))
        .collect();
        let mut nodes = branches.clone();
        nodes.push(
            fan_in("summary", "Summary", "summarize", &branches, JoinMode::AtLeast(2))
                .agent("summarizer"),
        );
        let factory = AgentFactory::builtins();
        let config = DagPatternConfig { max_parallel: 3, ..Default::default() };
        let outcome = run_dag_pattern(
            &nodes, &provider, &tools, Some(&factory), &config, &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(outcome.status, LoopStatus::Completed, "{}", outcome.evidence_text());
        assert_eq!(outcome.final_text.as_deref(), Some("SUMMARY of 3 findings"));
        assert_eq!(counter.load(AtomicOrdering::SeqCst), 3, "one dispatch per branch");
        assert_eq!(outcome.nodes["summary"].agent.as_deref(), Some("summarizer"));
        assert!(outcome.evidence.iter().filter(|e| e.kind == "agent_spawned").count() == 4);
        assert!(outcome.peak_parallel >= 1 && outcome.peak_parallel <= 3);
    }

    #[test]
    fn shared_budget_exhaustion_leaves_nodes_pending_not_failed() {
        let provider = MockProvider::from_fn(|req, _| {
            Ok(ModelResponse::text(format!("done {}", req.step_id)))
        });
        let nodes = chain(vec![
            PlanStep::new("a", "A", "x"),
            PlanStep::new("b", "B", "y"),
            PlanStep::new("c", "C", "z"),
        ]);
        let config = DagPatternConfig { max_model_calls: 2, max_parallel: 1, ..Default::default() };
        let outcome = run_dag_pattern(
            &nodes, &provider, &NoTools, None, &config, &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(outcome.status, LoopStatus::BudgetExhausted, "{}", outcome.evidence_text());
        assert_eq!(outcome.nodes["a"].status, NodeStatus::Completed);
        assert_eq!(outcome.nodes["b"].status, NodeStatus::Completed);
        assert_eq!(outcome.nodes["c"].status, NodeStatus::Pending);
        assert_eq!(provider.call_count(), 2, "shared budget is a hard cap");
    }

    /// HTTP client against a mock server speaking the gateway endpoint
    /// shape: first response asks for a tool, second must receive the
    /// tool result message and answer.
    #[test]
    fn gateway_http_shape_tool_roundtrip() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let bodies = Arc::new(Mutex::new(Vec::<String>::new()));
        let bodies_server = Arc::clone(&bodies);
        let server = std::thread::spawn(move || {
            for i in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut raw = String::new();
                let mut buf = [0u8; 8192];
                loop {
                    let n = stream.read(&mut buf).unwrap();
                    if n == 0 {
                        break;
                    }
                    raw.push_str(&String::from_utf8_lossy(&buf[..n]));
                    if let Some(pos) = raw.find("\r\n\r\n") {
                        let head = raw[..pos].to_lowercase();
                        let len: usize = head
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length:"))
                            .and_then(|v| v.trim().parse().ok())
                            .unwrap_or(0);
                        if raw.len() >= pos + 4 + len {
                            break;
                        }
                    }
                }
                bodies_server.lock().unwrap().push(raw.clone());
                let payload = if i == 0 {
                    json!({"choices":[{"message":{"role":"assistant","content":null,
                        "tool_calls":[{"id":"call-9","type":"function",
                            "function":{"name":"add","arguments":"{\"a\":20,\"b\":22}"}}]},
                        "finish_reason":"tool_calls"}]})
                    .to_string()
                } else {
                    assert!(raw.contains("\"role\":\"tool\""), "tool result sent: {raw}");
                    assert!(raw.contains("call-9"), "tool_call_id sent: {raw}");
                    assert!(raw.contains("42"), "tool result value sent: {raw}");
                    json!({"choices":[{"message":{"role":"assistant",
                        "content":"sum is 42"},"finish_reason":"stop"}]})
                    .to_string()
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{}",
                    payload.len(),
                    payload
                );
                stream.write_all(resp.as_bytes()).unwrap();
            }
        });

        let counter = Arc::new(AtomicUsize::new(0));
        let tools = add_tool(Arc::clone(&counter));
        let provider = GatewayProvider::new(&format!("http://127.0.0.1:{port}"), "mock-1");
        let outcome = run_agent_loop(
            &[PlanStep::new("s", "S", "add 20 and 22").criteria(&["contains:42"])],
            &provider,
            &tools,
            &AgentLoopConfig::default(),
            &CancellationToken::new(),
        )
        .unwrap();
        server.join().unwrap();
        assert_eq!(outcome.status, LoopStatus::Completed, "{}", outcome.evidence_text());
        assert_eq!(outcome.final_text.as_deref(), Some("sum is 42"));
        assert_eq!(counter.load(AtomicOrdering::SeqCst), 1);
        let bodies = bodies.lock().unwrap();
        assert!(bodies[0].contains("POST /v1/chat/completions"), "{}", bodies[0]);
        assert!(bodies[0].contains("\"tools\""), "tool specs sent: {}", bodies[0]);
        assert!(bodies[0].contains("\"model\":\"mock-1\""));
    }

    // ---- Wave 7 lane J: HITL interrupts + budget ledger (live mock loop) ----

    fn delete_tool(counter: Arc<AtomicUsize>, seen: Arc<Mutex<Vec<String>>>) -> SimpleToolRegistry {
        let mut tools = SimpleToolRegistry::new();
        tools.register(
            ToolSpec::new("delete_file", "Delete a file", json!({"type":"object"}))
                .destructive(),
            move |args| {
                counter.fetch_add(1, AtomicOrdering::SeqCst);
                seen.lock().unwrap().push(args.to_string());
                Ok(format!("deleted {}", args["path"].as_str().unwrap_or("?")))
            },
        );
        tools
    }

    fn destructive_plan() -> Vec<PlanStep> {
        vec![PlanStep::new("s", "Clean", "delete the temp file").criteria(&["contains:done"])]
    }

    fn destructive_provider() -> MockProvider {
        MockProvider::scripted(vec![
            Ok(ModelResponse::calls(vec![ToolCall::new(
                "c1", "delete_file", json!({"path": "/tmp/x"}))])),
            Ok(ModelResponse::text("done")),
        ])
    }

    #[test]
    fn hitl_destructive_interrupts_then_approved_resume_dispatches_once() {
        let checkpoint = temp_checkpoint("hitl-approve");
        let counter = Arc::new(AtomicUsize::new(0));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let tools = delete_tool(Arc::clone(&counter), Arc::clone(&seen));
        let config = AgentLoopConfig {
            checkpoint_path: Some(checkpoint.clone()),
            ..Default::default()
        };
        let plan = destructive_plan();
        let out = run_agent_loop(&plan, &destructive_provider(), &tools, &config,
            &CancellationToken::new()).unwrap();
        assert_eq!(out.status, LoopStatus::Interrupted, "{}", out.evidence_text());
        assert_eq!(counter.load(AtomicOrdering::SeqCst), 0, "not dispatched before approval");
        let pending = out.pending_interrupt.clone().expect("pending question");
        assert_eq!(pending.tool_name.as_deref(), Some("delete_file"));
        assert_eq!(pending.side_effect, Some(SideEffectClass::Destructive));
        // Persisted in checkpoint, readable without running.
        assert_eq!(pending_interrupt_at(&checkpoint).unwrap().unwrap().id, pending.id);
        // Polling without an answer stays parked, spends no model call.
        let poll_provider = MockProvider::scripted(vec![]);
        let out2 = run_agent_loop(&plan, &poll_provider, &tools, &config,
            &CancellationToken::new()).unwrap();
        assert_eq!(out2.status, LoopStatus::Interrupted);
        assert_eq!(poll_provider.call_count(), 0);
        // Approve: dispatch exactly once, model continues, completes.
        let provider = MockProvider::scripted(vec![Ok(ModelResponse::text("done"))]);
        let out3 = resume_agent_loop(&plan, &provider, &tools, &config,
            &CancellationToken::new(), HumanAnswer::approve(&pending.id)).unwrap();
        assert_eq!(out3.status, LoopStatus::Completed, "{}", out3.evidence_text());
        assert_eq!(counter.load(AtomicOrdering::SeqCst), 1);
        assert!(provider.requests()[0].messages.iter()
            .any(|m| m.content.contains("deleted /tmp/x")), "tool result reached model");
        // Re-run: no re-ask, no re-dispatch.
        let out4 = run_agent_loop(&plan, &MockProvider::scripted(vec![]), &tools, &config,
            &CancellationToken::new()).unwrap();
        assert_eq!(out4.status, LoopStatus::Completed);
        assert_eq!(counter.load(AtomicOrdering::SeqCst), 1);
    }

    #[test]
    fn hitl_rejected_and_edited_answers() {
        // Rejected: tool never runs, model is told, finishes honestly.
        let checkpoint = temp_checkpoint("hitl-reject");
        let counter = Arc::new(AtomicUsize::new(0));
        let tools = delete_tool(Arc::clone(&counter), Arc::new(Mutex::new(Vec::new())));
        let config = AgentLoopConfig {
            checkpoint_path: Some(checkpoint),
            ..Default::default()
        };
        let plan = destructive_plan();
        let out = run_agent_loop(&plan, &destructive_provider(), &tools, &config,
            &CancellationToken::new()).unwrap();
        let id = out.pending_interrupt.unwrap().id;
        let provider = MockProvider::scripted(vec![Ok(ModelResponse::text("done, kept file"))]);
        let out = resume_agent_loop(&plan, &provider, &tools, &config,
            &CancellationToken::new(), HumanAnswer::reject(&id, "keep it")).unwrap();
        assert_eq!(out.status, LoopStatus::Completed, "{}", out.evidence_text());
        assert_eq!(counter.load(AtomicOrdering::SeqCst), 0);
        assert!(provider.requests()[0].messages.iter()
            .any(|m| m.content.contains("human_rejected")), "rejection reached model");

        // Edited: dispatched with the human's arguments, not the model's.
        let checkpoint = temp_checkpoint("hitl-edit");
        let counter = Arc::new(AtomicUsize::new(0));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let tools = delete_tool(Arc::clone(&counter), Arc::clone(&seen));
        let config = AgentLoopConfig {
            checkpoint_path: Some(checkpoint),
            ..Default::default()
        };
        let out = run_agent_loop(&plan, &destructive_provider(), &tools, &config,
            &CancellationToken::new()).unwrap();
        let id = out.pending_interrupt.unwrap().id;
        let provider = MockProvider::scripted(vec![Ok(ModelResponse::text("done"))]);
        let out = resume_agent_loop(&plan, &provider, &tools, &config,
            &CancellationToken::new(),
            HumanAnswer::edited(&id, json!({"path": "/tmp/safe"}))).unwrap();
        assert_eq!(out.status, LoopStatus::Completed, "{}", out.evidence_text());
        assert_eq!(seen.lock().unwrap()[0], json!({"path": "/tmp/safe"}).to_string());
    }

    #[test]
    fn hitl_wrong_id_stays_parked_wrong_kind_errors() {
        let checkpoint = temp_checkpoint("hitl-wrong");
        let counter = Arc::new(AtomicUsize::new(0));
        let tools = delete_tool(Arc::clone(&counter), Arc::new(Mutex::new(Vec::new())));
        let config = AgentLoopConfig {
            checkpoint_path: Some(checkpoint),
            ..Default::default()
        };
        let plan = destructive_plan();
        let out = run_agent_loop(&plan, &destructive_provider(), &tools, &config,
            &CancellationToken::new()).unwrap();
        let id = out.pending_interrupt.unwrap().id;
        let out = resume_agent_loop(&plan, &MockProvider::scripted(vec![]), &tools, &config,
            &CancellationToken::new(), HumanAnswer::approve("hitl-nope")).unwrap();
        assert_eq!(out.status, LoopStatus::Interrupted, "mismatched id must not approve");
        assert_eq!(counter.load(AtomicOrdering::SeqCst), 0);
        let err = resume_agent_loop(&plan, &MockProvider::scripted(vec![]), &tools, &config,
            &CancellationToken::new(), HumanAnswer::input(&id, json!(1)));
        assert!(err.is_err(), "input does not fit an approval question");
        assert_eq!(counter.load(AtomicOrdering::SeqCst), 0);
    }

    #[test]
    fn hitl_ask_human_input_interrupt() {
        let checkpoint = temp_checkpoint("hitl-ask");
        let tools = NoTools;
        let config = AgentLoopConfig {
            checkpoint_path: Some(checkpoint),
            allow_ask_human: true,
            ..Default::default()
        };
        let plan = vec![PlanStep::new("s", "Ask", "ask which city")
            .criteria(&["contains:Kabul"])];
        let provider = MockProvider::scripted(vec![
            Ok(ModelResponse::calls(vec![ToolCall::new(
                "q1", ASK_HUMAN_TOOL, json!({"prompt": "Which city?"}))])),
        ]);
        let out = run_agent_loop(&plan, &provider, &tools, &config,
            &CancellationToken::new()).unwrap();
        assert_eq!(out.status, LoopStatus::Interrupted, "{}", out.evidence_text());
        let pending = out.pending_interrupt.unwrap();
        assert_eq!(pending.question(), "Which city?");
        let provider = MockProvider::scripted(vec![Ok(ModelResponse::text("city is Kabul"))]);
        let out = resume_agent_loop(&plan, &provider, &tools, &config,
            &CancellationToken::new(),
            HumanAnswer::input(&pending.id, json!("Kabul"))).unwrap();
        assert_eq!(out.status, LoopStatus::Completed, "{}", out.evidence_text());
        assert!(provider.requests()[0].messages.iter()
            .any(|m| m.content.contains("Kabul")), "human input reached model");
    }

    #[test]
    fn hitl_interrupt_before_step_and_timeout_auto_reject() {
        // Step review: pause before running, approve to proceed.
        let checkpoint = temp_checkpoint("hitl-step");
        let config = AgentLoopConfig {
            checkpoint_path: Some(checkpoint.clone()),
            ..Default::default()
        };
        let plan = vec![PlanStep::new("s", "Risky", "do it")
            .criteria(&["contains:done"]).interrupt_before()];
        let provider = MockProvider::scripted(vec![]);
        let out = run_agent_loop(&plan, &provider, &NoTools, &config,
            &CancellationToken::new()).unwrap();
        assert_eq!(out.status, LoopStatus::Interrupted);
        assert_eq!(provider.call_count(), 0, "no model call before approval");
        let id = out.pending_interrupt.unwrap().id;
        let provider = MockProvider::scripted(vec![Ok(ModelResponse::text("done"))]);
        let out = resume_agent_loop(&plan, &provider, &NoTools, &config,
            &CancellationToken::new(), HumanAnswer::approve(&id)).unwrap();
        assert_eq!(out.status, LoopStatus::Completed, "{}", out.evidence_text());

        // Timeout: deadline already past + auto-reject => tool not
        // dispatched, model told, run completes without a human.
        let checkpoint = temp_checkpoint("hitl-timeout");
        let counter = Arc::new(AtomicUsize::new(0));
        let tools = delete_tool(Arc::clone(&counter), Arc::new(Mutex::new(Vec::new())));
        let config = AgentLoopConfig {
            checkpoint_path: Some(checkpoint.clone()),
            interrupt_timeout_ms: Some(60_000),
            interrupt_timeout_policy: TimeoutPolicy::AutoReject,
            ..Default::default()
        };
        let plan = destructive_plan();
        let out = run_agent_loop(&plan, &destructive_provider(), &tools, &config,
            &CancellationToken::new()).unwrap();
        assert_eq!(out.status, LoopStatus::Interrupted);
        // Move the deadline into the past, as a later poll would see it.
        let mut cp = LoopCheckpoint::load_from(&checkpoint).unwrap();
        cp.pending_interrupt.as_mut().unwrap().deadline_ms = Some(1);
        cp.save_to(&checkpoint).unwrap();
        let provider = MockProvider::scripted(vec![Ok(ModelResponse::text("done, timed out"))]);
        let out = run_agent_loop(&plan, &provider, &tools, &config,
            &CancellationToken::new()).unwrap();
        assert_eq!(out.status, LoopStatus::Completed, "{}", out.evidence_text());
        assert_eq!(counter.load(AtomicOrdering::SeqCst), 0, "timeout never dispatches");
        assert!(out.evidence.iter().any(|e| e.kind == "hitl_resume"
            && e.detail.contains("by_timeout=true")));
    }

    #[test]
    fn hitl_disabled_refuses_destructive_and_write_gate_opt_in() {
        // HITL off: destructive refused fail-closed, never dispatched.
        let counter = Arc::new(AtomicUsize::new(0));
        let tools = delete_tool(Arc::clone(&counter), Arc::new(Mutex::new(Vec::new())));
        let config = AgentLoopConfig { hitl_enabled: false, ..Default::default() };
        let out = run_agent_loop(&destructive_plan(), &destructive_provider(), &tools,
            &config, &CancellationToken::new()).unwrap();
        assert_eq!(out.status, LoopStatus::Completed, "{}", out.evidence_text());
        assert_eq!(counter.load(AtomicOrdering::SeqCst), 0);

        // Read tool: no interrupt. Write tool: interrupt only when gated.
        let mut tools = SimpleToolRegistry::new();
        tools.register(ToolSpec::new("read_it", "read", json!({})).read_only(),
            |_| Ok("data".into()));
        tools.register(ToolSpec::new("write_it", "write", json!({})),
            |_| Ok("written".into()));
        let plan = vec![PlanStep::new("s", "S", "use tools").criteria(&["contains:done"])];
        let provider = || MockProvider::scripted(vec![
            Ok(ModelResponse::calls(vec![
                ToolCall::new("c1", "read_it", json!({})),
                ToolCall::new("c2", "write_it", json!({})),
            ])),
            Ok(ModelResponse::text("done")),
        ]);
        let out = run_agent_loop(&plan, &provider(), &tools,
            &AgentLoopConfig::default(), &CancellationToken::new()).unwrap();
        assert_eq!(out.status, LoopStatus::Completed, "{}", out.evidence_text());
        let checkpoint = temp_checkpoint("hitl-write-gate");
        let config = AgentLoopConfig {
            checkpoint_path: Some(checkpoint),
            gate_write_tools: true,
            ..Default::default()
        };
        let out = run_agent_loop(&plan, &provider(), &tools, &config,
            &CancellationToken::new()).unwrap();
        assert_eq!(out.status, LoopStatus::Interrupted, "{}", out.evidence_text());
        assert_eq!(out.pending_interrupt.unwrap().tool_name.as_deref(), Some("write_it"));
    }

    #[test]
    fn budget_ledger_soft_warn_hard_stop_resume_larger() {
        let checkpoint = temp_checkpoint("budget-tokens");
        let plan = vec![
            PlanStep::new("a", "A", "first").criteria(&["contains:done"]),
            PlanStep::new("b", "B", "second").depends_on(&["a"]).criteria(&["contains:done"]),
        ];
        let usage = |i: u64, o: u64| {
            let mut u = Usage::reported(i, o);
            u.model = Some("gw-model".into());
            u
        };
        let config = AgentLoopConfig {
            checkpoint_path: Some(checkpoint.clone()),
            budget: BudgetLimits { max_tokens: Some(100), ..Default::default() },
            cost_table: CostTable::new(vec![crate::hitl::ModelRate::new("gw-model", 1000, 1000)]),
            ..Default::default()
        };
        // Call 1: 85 tokens => crosses 80% soft, step a completes.
        // Before call 2 totals 85 < 100, so it runs and charges 30 =>
        // 115 total. Step b done... use 3 steps would be cleaner; here
        // assert soft warning + ledger, then hard stop on a second run
        // shape below.
        let provider = MockProvider::scripted(vec![
            Ok(ModelResponse::text("done").with_usage(usage(60, 25))),
            Ok(ModelResponse::text("done").with_usage(usage(20, 10))),
        ]);
        let out = run_agent_loop(&plan, &provider, &NoTools, &config,
            &CancellationToken::new()).unwrap();
        assert_eq!(out.status, LoopStatus::Completed, "{}", out.evidence_text());
        assert_eq!(out.budget.total_tokens, 115);
        assert_eq!(out.budget.estimated_tokens, 0, "gateway usage is reported, not estimated");
        assert_eq!(out.budget.cost_micro_usd, 115, "115 tokens at 1000 micro/1k");
        assert!(out.evidence.iter().any(|e| e.kind == "budget_soft_warning"),
            "80% soft warning fired: {}", out.evidence_text());
        let cp = LoopCheckpoint::load_from(&checkpoint).unwrap();
        assert_eq!(cp.budget.entries.len(), 2, "ledger persisted in checkpoint");

        // Hard stop: cap 90, first call 85 (soft), second call blocked
        // only after crossing... cap 80: first call charges 85 >= 80,
        // second step never calls the model; resume with larger cap.
        let checkpoint = temp_checkpoint("budget-hard");
        let config = AgentLoopConfig {
            checkpoint_path: Some(checkpoint),
            budget: BudgetLimits { max_tokens: Some(80), ..Default::default() },
            ..Default::default()
        };
        let provider = MockProvider::scripted(vec![
            Ok(ModelResponse::text("done").with_usage(usage(60, 25))),
        ]);
        let out = run_agent_loop(&plan, &provider, &NoTools, &config,
            &CancellationToken::new()).unwrap();
        assert_eq!(out.status, LoopStatus::BudgetExhausted, "{}", out.evidence_text());
        assert_eq!(out.steps["a"].status, StepStatus::Completed);
        assert_eq!(out.steps["b"].status, StepStatus::Pending);
        assert_eq!(out.budget.hard_exceeded.as_deref(), Some("tokens"));
        let bigger = AgentLoopConfig {
            budget: BudgetLimits { max_tokens: Some(1000), ..Default::default() },
            ..config.clone()
        };
        let provider = MockProvider::scripted(vec![
            Ok(ModelResponse::text("done").with_usage(usage(10, 5))),
        ]);
        let out = run_agent_loop(&plan, &provider, &NoTools, &bigger,
            &CancellationToken::new()).unwrap();
        assert_eq!(out.status, LoopStatus::Completed, "{}", out.evidence_text());
        assert_eq!(out.budget.total_tokens, 100, "ledger carried across resume");
    }

    #[test]
    fn budget_website_usage_estimated_and_cost_hard_stop() {
        // No reported usage (website model): estimated + flagged, and
        // priced only via the explicit label rate.
        let plan = vec![PlanStep::new("s", "S", "hello website model, please answer")
            .criteria(&["contains:done"])];
        let config = AgentLoopConfig {
            model_label: Some("site:duck".into()),
            cost_table: CostTable::new(vec![crate::hitl::ModelRate::new("site:duck", 0, 0)]),
            ..Default::default()
        };
        let provider = MockProvider::scripted(vec![Ok(ModelResponse::text("done"))]);
        let out = run_agent_loop(&plan, &provider, &NoTools, &config,
            &CancellationToken::new()).unwrap();
        assert_eq!(out.status, LoopStatus::Completed);
        assert!(out.budget.total_tokens > 0);
        assert_eq!(out.budget.estimated_tokens, out.budget.total_tokens);
        assert_eq!(out.budget.cost_micro_usd, 0);
        assert_eq!(out.budget.unpriced_calls, 0, "explicit zero rate = priced");

        // Cost hard stop + wall-time cap validation.
        let plan2 = vec![
            PlanStep::new("a", "A", "x").criteria(&["contains:done"]),
            PlanStep::new("b", "B", "y").depends_on(&["a"]).criteria(&["contains:done"]),
        ];
        let checkpoint = temp_checkpoint("budget-cost");
        let mut u = Usage::reported(1000, 0);
        u.model = Some("pricey".into());
        let config = AgentLoopConfig {
            checkpoint_path: Some(checkpoint),
            budget: BudgetLimits { max_cost_micro_usd: Some(500), ..Default::default() },
            cost_table: CostTable::new(vec![crate::hitl::ModelRate::new("pricey", 1000, 1000)]),
            ..Default::default()
        };
        let provider = MockProvider::scripted(vec![
            Ok(ModelResponse::text("done").with_usage(u)),
        ]);
        let out = run_agent_loop(&plan2, &provider, &NoTools, &config,
            &CancellationToken::new()).unwrap();
        assert_eq!(out.status, LoopStatus::BudgetExhausted, "{}", out.evidence_text());
        assert_eq!(out.budget.cost_micro_usd, 1000);
        assert_eq!(out.budget.hard_exceeded.as_deref(), Some("cost_micro_usd"));
        let bad = AgentLoopConfig {
            budget: BudgetLimits { soft_fraction: 2.0, ..Default::default() },
            ..Default::default()
        };
        assert!(run_agent_loop(&plan, &MockProvider::scripted(vec![]), &NoTools,
            &bad, &CancellationToken::new()).is_err());
    }

    #[test]
    fn dag_hitl_interrupt_resume_and_shared_budget() {
        let dir = temp_checkpoint("dag-hitl").parent().unwrap().to_path_buf();
        let counter = Arc::new(AtomicUsize::new(0));
        let tools = delete_tool(Arc::clone(&counter), Arc::new(Mutex::new(Vec::new())));
        let nodes = vec![
            DagNode::new(PlanStep::new("clean", "Clean", "delete temp")
                .criteria(&["contains:done"])),
            DagNode::new(PlanStep::new("report", "Report", "report")
                .depends_on(&["clean"]).criteria(&["contains:done"])),
        ];
        let config = DagPatternConfig {
            max_parallel: 1,
            checkpoint_dir: Some(dir.clone()),
            budget: BudgetLimits { max_tokens: Some(10_000), ..Default::default() },
            ..Default::default()
        };
        let provider = MockProvider::from_fn(|req, _| {
            if req.step_id == "clean"
                && !req.messages.iter().any(|m| m.role == "tool")
            {
                Ok(ModelResponse::calls(vec![ToolCall::new(
                    "c1", "delete_file", json!({"path": "/tmp/x"}))]))
            } else {
                Ok(ModelResponse::text("done"))
            }
        });
        let out = run_dag_pattern(&nodes, &provider, &tools, None, &config,
            &CancellationToken::new()).unwrap();
        assert_eq!(out.status, LoopStatus::Interrupted, "{}", out.evidence_text());
        assert_eq!(out.nodes["clean"].status, NodeStatus::Interrupted);
        assert_eq!(counter.load(AtomicOrdering::SeqCst), 0);
        assert_eq!(out.pending_interrupts.len(), 1);
        assert!(out.budget.total_tokens > 0, "shared ledger charged");
        assert_eq!(out.budget.estimated_tokens, out.budget.total_tokens);
        let id = out.pending_interrupts[0].id.clone();
        let config2 = config.clone().with_answer(HumanAnswer::approve(&id));
        let out = run_dag_pattern(&nodes, &provider, &tools, None, &config2,
            &CancellationToken::new()).unwrap();
        assert_eq!(out.status, LoopStatus::Completed, "{}", out.evidence_text());
        assert_eq!(counter.load(AtomicOrdering::SeqCst), 1, "dispatched once after approval");
        assert!(out.budget.total_tokens > 0);
    }

    /// Live-loop proof with a mock model, printed for the evidence
    /// trail (`--nocapture`): destructive gate -> park -> approve ->
    /// dispatch once -> complete, with the budget ledger summary.
    #[test]
    fn live_proof_hitl_budget_mock() {
        let checkpoint = temp_checkpoint("live-proof");
        let counter = Arc::new(AtomicUsize::new(0));
        let tools = delete_tool(Arc::clone(&counter), Arc::new(Mutex::new(Vec::new())));
        let config = AgentLoopConfig {
            checkpoint_path: Some(checkpoint),
            model_label: Some("site:mock".into()),
            budget: BudgetLimits { max_tokens: Some(100_000), ..Default::default() },
            cost_table: CostTable::new(vec![crate::hitl::ModelRate::new("site:mock", 0, 0)]),
            ..Default::default()
        };
        let plan = destructive_plan();
        let out = run_agent_loop(&plan, &destructive_provider(), &tools, &config,
            &CancellationToken::new()).unwrap();
        println!("[live-proof] parked: {}", out.evidence_text());
        let id = out.pending_interrupt.unwrap().id;
        let provider = MockProvider::scripted(vec![Ok(ModelResponse::text("done"))]);
        let out = resume_agent_loop(&plan, &provider, &tools, &config,
            &CancellationToken::new(), HumanAnswer::approve(&id)).unwrap();
        println!("[live-proof] resumed: {}", out.evidence_text());
        assert_eq!(out.status, LoopStatus::Completed);
        assert_eq!(counter.load(AtomicOrdering::SeqCst), 1);
    }

    // ---- wave 9: checkpoint integrity, scheduling, jitter ----

    #[test]
    fn loop_checkpoint_v2_checksum_backup_and_recovery() {
        let path = temp_checkpoint("v2-integrity");
        let plan = vec![PlanStep::new("a", "A", "do a")];
        let mut cp = LoopCheckpoint::fresh(&plan);
        cp.model_calls = 1;
        cp.save_to(&path).unwrap();
        let loaded = LoopCheckpoint::load_from(&path).unwrap();
        assert_eq!(loaded.version, 2);
        assert_eq!(loaded.generation, 1);
        assert!(loaded.checksum.is_some());
        assert!(!loaded.recovered_from_backup);

        // Second save rotates gen-1 to the backup slot.
        cp.model_calls = 2;
        cp.save_to(&path).unwrap();
        let backup = LoopCheckpoint::backup_path(&path);
        assert!(backup.exists(), "previous generation rotated to backup");
        assert_eq!(LoopCheckpoint::load_from(&path).unwrap().generation, 2);
        assert_eq!(LoopCheckpoint::load_from(&backup).unwrap().generation, 1);

        // Tamper with the primary (parseable, wrong checksum):
        // load recovers the backup and says so.
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, text.replace("\"model_calls\": 2", "\"model_calls\": 99")).unwrap();
        let recovered = LoopCheckpoint::load_from(&path).unwrap();
        assert!(recovered.recovered_from_backup);
        assert_eq!(recovered.generation, 1);
        assert_eq!(recovered.model_calls, 1, "tampered value never trusted");

        // Corrupt both: error names both faults, nothing loads.
        std::fs::write(&backup, "{torn").unwrap();
        let err = LoopCheckpoint::load_from(&path).unwrap_err();
        assert!(err.contains("unrecoverable") && err.contains("backup"), "{err}");

        // Missing primary does not silently resurrect the backup.
        std::fs::remove_file(&path).unwrap();
        assert!(LoopCheckpoint::load_from(&path).is_err());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn loop_checkpoint_legacy_v1_loads_and_upgrades_on_save() {
        let path = temp_checkpoint("v1-legacy");
        let plan = vec![PlanStep::new("a", "A", "do a")];
        let mut cp = LoopCheckpoint::fresh(&plan);
        cp.version = 1;
        cp.checksum = None;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&path, serde_json::to_string_pretty(&cp).unwrap()).unwrap();
        let loaded = LoopCheckpoint::load_from(&path).unwrap();
        assert_eq!(loaded.version, 1, "legacy v1 accepted");
        loaded.save_to(&path).unwrap();
        let upgraded = LoopCheckpoint::load_from(&path).unwrap();
        assert_eq!(upgraded.version, 2, "upgraded on save");
        assert!(upgraded.checksum.is_some());
        // A v2 file stripped of its checksum is corrupt, not legacy.
        let text = std::fs::read_to_string(&path).unwrap();
        let mut value: serde_json::Value = serde_json::from_str(&text).unwrap();
        value.as_object_mut().unwrap().remove("checksum");
        std::fs::write(&path, value.to_string()).unwrap();
        let _ = std::fs::remove_file(LoopCheckpoint::backup_path(&path));
        assert!(LoopCheckpoint::load_from(&path)
            .unwrap_err()
            .contains("without checksum"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn critical_path_ranks_weighted_and_cycle_safe() {
        // a -> b -> c chain (weights 10 each) vs wide sink d.
        let nodes = vec![
            DagNode::new(PlanStep::new("d", "D", "d")).estimated_ms(5),
            DagNode::new(PlanStep::new("a", "A", "a")).estimated_ms(10),
            DagNode::new(PlanStep::new("b", "B", "b").depends_on(&["a"])).estimated_ms(10),
            DagNode::new(PlanStep::new("c", "C", "c").depends_on(&["b"])).estimated_ms(10),
        ];
        let ranks = critical_path_ranks(&nodes);
        assert_eq!(ranks["a"], 30);
        assert_eq!(ranks["b"], 20);
        assert_eq!(ranks["c"], 10);
        assert_eq!(ranks["d"], 5);
        // Deep chain: iterative ranking, no stack overflow.
        let n = 20_000usize;
        let nodes: Vec<DagNode> = (0..n)
            .map(|i| {
                let step = PlanStep::new(&format!("t{i}"), "T", "t");
                let step = if i == 0 {
                    step
                } else {
                    step.depends_on(&[&format!("t{}", i - 1)])
                };
                DagNode::new(step)
            })
            .collect();
        let ranks = critical_path_ranks(&nodes);
        assert_eq!(ranks["t0"], n as u64);
        assert_eq!(ranks[&format!("t{}", n - 1)], 1);
    }

    #[test]
    fn critical_path_scheduling_starts_chain_before_fanout() {
        // Plan order puts two side sinks first; with one slot the
        // chain head must still run first under CriticalPath.
        let nodes = vec![
            DagNode::new(PlanStep::new("side1", "S1", "side one")),
            DagNode::new(PlanStep::new("side2", "S2", "side two")),
            DagNode::new(PlanStep::new("head", "H", "chain head")),
            DagNode::new(PlanStep::new("tail", "T", "chain tail").depends_on(&["head"])),
        ];
        let provider = MockProvider::from_fn(|req, _| {
            Ok(ModelResponse::text(format!("done {}", req.step_id)))
        });
        let config = DagPatternConfig {
            max_parallel: 1,
            scheduling: SchedulingPolicy::CriticalPath,
            base: AgentLoopConfig {
                bug_monitor: MonitorSink::Disabled,
                ..Default::default()
            },
            ..Default::default()
        };
        let out = run_dag_pattern(&nodes, &provider, &NoTools, None, &config,
            &CancellationToken::new()).unwrap();
        assert_eq!(out.status, LoopStatus::Completed);
        let first_wave = out.evidence.iter()
            .find(|e| e.kind == "wave_started").unwrap();
        assert!(first_wave.detail.contains("scheduling=critical_path"), "{}", first_wave.detail);
        assert!(first_wave.detail.contains("\"head\""), "chain head first: {}", first_wave.detail);

        // Priority overrides rank: side2 boosted runs first.
        let nodes: Vec<DagNode> = nodes.into_iter().map(|n| {
            if n.id() == "side2" { n.priority(10) } else { n }
        }).collect();
        let config = DagPatternConfig {
            scheduling: SchedulingPolicy::Priority,
            ..config
        };
        let out = run_dag_pattern(&nodes, &provider, &NoTools, None, &config,
            &CancellationToken::new()).unwrap();
        let first_wave = out.evidence.iter()
            .find(|e| e.kind == "wave_started").unwrap();
        assert!(first_wave.detail.contains("\"side2\""), "priority first: {}", first_wave.detail);
    }

    #[test]
    fn jitter_is_deterministic_bounded_and_spreads_nodes() {
        let policy = RetryPolicy::new(3, 1000, 30_000).with_jitter(JitterMode::Full);
        // Same node+attempt => same delay, always within [0, cap].
        let d1 = policy.scheduled_delay("node-a", 1, None);
        assert_eq!(d1, policy.scheduled_delay("node-a", 1, None));
        assert!(d1 <= Duration::from_millis(2000));
        // Different nodes spread out (not lockstep).
        let delays: std::collections::BTreeSet<u128> = (0..16)
            .map(|i| policy.scheduled_delay(&format!("node-{i}"), 1, None).as_millis())
            .collect();
        assert!(delays.len() > 8, "jitter spreads retries: {delays:?}");
        // Equal jitter keeps at least half the cap.
        let equal = RetryPolicy::new(3, 1000, 30_000).with_jitter(JitterMode::Equal);
        for i in 0..16 {
            let d = equal.scheduled_delay(&format!("n{i}"), 0, None);
            assert!(d >= Duration::from_millis(500) && d <= Duration::from_millis(1000), "{d:?}");
        }
        // No jitter = legacy exact delay; legacy JSON still parses.
        assert_eq!(RetryPolicy::new(1, 250, 30_000).scheduled_delay("x", 2, None),
            Duration::from_millis(1000));
        let legacy: RetryPolicy =
            serde_json::from_str(r#"{"max_retries":1,"base_backoff_ms":250,"max_backoff_ms":30000}"#)
                .unwrap();
        assert_eq!(legacy.jitter, JitterMode::None);
    }

    #[test]
    fn retry_after_hint_parsed_and_honoured_as_floor() {
        assert_eq!(parse_retry_after_ms("HTTP 429 retry-after: 5"), Some(5000));
        assert_eq!(parse_retry_after_ms("Retry-After: 2s"), Some(2000));
        assert_eq!(parse_retry_after_ms("retry_after_ms=1500"), Some(1500));
        assert_eq!(parse_retry_after_ms("retry-after: 750ms"), Some(750));
        assert_eq!(parse_retry_after_ms("please retry after 3 seconds"), Some(3000));
        assert_eq!(parse_retry_after_ms("transient boom"), None);
        let policy = RetryPolicy::new(2, 100, 30_000).with_jitter(JitterMode::Full);
        // Hint above the jittered delay wins; absurd hint is capped.
        assert_eq!(
            policy.scheduled_delay("n", 0, Some("HTTP 429 retry-after: 5")),
            Duration::from_millis(5000)
        );
        assert_eq!(
            policy.scheduled_delay("n", 0, Some("retry-after: 99999")),
            Duration::from_millis(300_000)
        );
    }

    fn dag_config(max_parallel: usize) -> DagPatternConfig {
        DagPatternConfig {
            max_parallel,
            base: AgentLoopConfig {
                bug_monitor: MonitorSink::Disabled,
                max_provider_retries: 0,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn cancellation_token_tree_deadline_and_reasons() {
        let parent = CancellationToken::new();
        let child = parent.child();
        let grandchild = child.child();
        child.cancel();
        assert_eq!(child.cancel_reason(), Some(CancelReason::User));
        assert!(grandchild.is_cancelled(), "cancel propagates down");
        assert!(!parent.is_cancelled(), "child cancel never affects parent");

        let timed = parent.with_timeout(Duration::from_millis(30));
        assert!(!timed.is_cancelled());
        assert!(timed.remaining_ms().unwrap() <= 30);
        std::thread::sleep(Duration::from_millis(45));
        assert_eq!(timed.cancel_reason(), Some(CancelReason::Deadline));
        assert!(!parent.is_cancelled(), "deadline never affects parent");

        // Parent explicit cancel outranks a passed child deadline.
        let timed2 = parent.with_timeout(Duration::from_millis(1));
        std::thread::sleep(Duration::from_millis(5));
        parent.cancel_with(CancelReason::FailFast);
        assert_eq!(timed2.cancel_reason(), Some(CancelReason::FailFast));
        // First reason wins.
        parent.cancel();
        assert_eq!(parent.cancel_reason(), Some(CancelReason::FailFast));

        // Absurd timeout clamps instead of panicking on overflow.
        let root = CancellationToken::new();
        let huge = root.with_timeout(Duration::MAX);
        assert!(!huge.is_cancelled());
        assert!(huge.remaining_ms().unwrap() > 0);
        // remaining_ms reports the nearest ancestor deadline.
        let bounded = root.with_timeout(Duration::from_millis(60_000));
        let inner = bounded.child();
        let left = inner.remaining_ms().expect("ancestor deadline bounds child");
        assert!(left <= 60_000 && left > 0, "{left}");
        // Deep child chain: iterative reason walk, no stack overflow.
        let mut deep = root.child();
        for _ in 0..20_000 {
            deep = deep.child();
        }
        assert!(!deep.is_cancelled());
        root.cancel();
        assert_eq!(deep.cancel_reason(), Some(CancelReason::User));
    }

    #[test]
    fn work_conserving_slot_refills_without_wave_barrier() {
        // max_parallel=2: slow + fast start together; third node
        // must start when fast finishes, before slow finishes (a
        // wave barrier would start it only after slow).
        let starts: Arc<Mutex<Vec<(String, Instant)>>> = Arc::new(Mutex::new(Vec::new()));
        let starts2 = Arc::clone(&starts);
        let provider = MockProvider::from_fn(move |req, _| {
            starts2
                .lock()
                .unwrap()
                .push((req.step_id.clone(), Instant::now()));
            match req.step_id.as_str() {
                "slow" => std::thread::sleep(Duration::from_millis(1500)),
                "fast" => std::thread::sleep(Duration::from_millis(10)),
                _ => {}
            }
            Ok(ModelResponse::text(format!("done {}", req.step_id)))
        });
        let nodes = vec![
            DagNode::new(PlanStep::new("slow", "S", "x")),
            DagNode::new(PlanStep::new("fast", "F", "x")),
            DagNode::new(PlanStep::new("third", "T", "x")),
        ];
        let outcome = run_dag_pattern(
            &nodes, &provider, &NoTools, None, &dag_config(2), &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(outcome.status, LoopStatus::Completed, "{}", outcome.evidence_text());
        assert!(outcome.peak_parallel <= 2);
        let starts = starts.lock().unwrap();
        let slow_start = starts.iter().find(|(id, _)| id == "slow").unwrap().1;
        let third_start = starts.iter().find(|(id, _)| id == "third").unwrap().1;
        assert!(
            third_start.duration_since(slow_start) < Duration::from_millis(1000),
            "third node waited for the wave barrier: {:?} after slow start",
            third_start.duration_since(slow_start)
        );
    }

    #[test]
    fn mock_provider_handler_calls_run_concurrently() {
        // Regression: the handler used to run under the provider's
        // kind lock, serializing every parallel node's model call
        // behind the slowest handler.
        let in_flight = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let (in2, peak2) = (Arc::clone(&in_flight), Arc::clone(&peak));
        let provider = MockProvider::from_fn(move |req, _| {
            let now = in2.fetch_add(1, AtomicOrdering::SeqCst) + 1;
            peak2.fetch_max(now, AtomicOrdering::SeqCst);
            // Wait (bounded) for the sibling call to overlap.
            let deadline = Instant::now() + Duration::from_secs(5);
            while in2.load(AtomicOrdering::SeqCst) < 2 && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            in2.fetch_sub(1, AtomicOrdering::SeqCst);
            Ok(ModelResponse::text(format!("done {}", req.step_id)))
        });
        let nodes = vec![
            DagNode::new(PlanStep::new("a", "A", "x")),
            DagNode::new(PlanStep::new("b", "B", "x")),
        ];
        let outcome = run_dag_pattern(
            &nodes, &provider, &NoTools, None, &dag_config(2), &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(outcome.status, LoopStatus::Completed);
        assert_eq!(peak.load(AtomicOrdering::SeqCst), 2, "handler calls overlapped");
    }

    #[test]
    fn any_join_runs_early_and_impossible_join_blocks_early() {
        // Any-join: fast branch completes, slow branch still running;
        // join must not wait for slow.
        let provider = MockProvider::from_fn(|req, _| {
            if req.step_id == "slow" {
                std::thread::sleep(Duration::from_millis(400));
            }
            Ok(ModelResponse::text(format!("result {}", req.step_id)))
        });
        let nodes = vec![
            DagNode::new(PlanStep::new("fast", "F", "x")),
            DagNode::new(PlanStep::new("slow", "S", "x")),
            DagNode::new(
                PlanStep::new("join", "J", "combine").depends_on(&["fast", "slow"]),
            )
            .join(JoinMode::Any),
        ];
        let t0 = Instant::now();
        let outcome = run_dag_pattern(
            &nodes, &provider, &NoTools, None, &dag_config(3), &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(outcome.status, LoopStatus::Completed, "{}", outcome.evidence_text());
        assert_eq!(outcome.nodes["join"].status, NodeStatus::Completed);
        // Join saw the fast branch (snapshot at dispatch).
        let join_req = provider
            .requests()
            .into_iter()
            .find(|r| r.step_id == "join")
            .unwrap();
        let joined = join_req
            .messages
            .iter()
            .map(|m| m.content.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(joined.contains("result fast"), "{joined}");
        assert!(
            t0.elapsed() >= Duration::from_millis(400),
            "slow branch still runs to completion in background of the run"
        );

        // Impossible All-join: one branch fails fast, other is slow;
        // dependent is Blocked early and its dependent too, while the
        // slow independent branch still completes (continue policy).
        let provider = MockProvider::from_fn(|req, _| match req.step_id.as_str() {
            "bad" => Ok(ModelResponse::refusal("no")),
            "slow" => {
                std::thread::sleep(Duration::from_millis(1500));
                Ok(ModelResponse::text("slow done"))
            }
            other => Ok(ModelResponse::text(format!("done {other}"))),
        });
        let nodes = vec![
            DagNode::new(PlanStep::new("bad", "B", "x")),
            DagNode::new(PlanStep::new("slow", "S", "x")),
            DagNode::new(
                PlanStep::new("join", "J", "x").depends_on(&["bad", "slow"]),
            ),
            DagNode::new(PlanStep::new("after", "A", "x").depends_on(&["join"])),
        ];
        let outcome = run_dag_pattern(
            &nodes, &provider, &NoTools, None, &dag_config(2), &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(outcome.status, LoopStatus::Failed);
        assert_eq!(outcome.nodes["join"].status, NodeStatus::Blocked);
        assert_eq!(outcome.nodes["after"].status, NodeStatus::Blocked);
        assert_eq!(outcome.nodes["slow"].status, NodeStatus::Completed);
        assert!(
            outcome.evidence.iter().any(|e| e.kind == "node_blocked"
                && e.detail.contains("decided early")),
            "{}",
            outcome.evidence_text()
        );
    }

    #[test]
    fn fail_fast_stops_dispatch_and_abandons_in_flight() {
        // bad fails immediately; slow is in flight (cooperative
        // cancel observed at its next model call via a tool round);
        // queued must never be dispatched.
        let provider = MockProvider::from_fn(|req, _| match req.step_id.as_str() {
            "bad" => Ok(ModelResponse::refusal("no")),
            "slow" => {
                std::thread::sleep(Duration::from_millis(800));
                // Second round would be another model call; first
                // answer asks for a tool so the loop checks cancel
                // before dispatching / calling again.
                if req.messages.iter().any(|m| m.role == "tool") {
                    Ok(ModelResponse::text("slow done"))
                } else {
                    Ok(ModelResponse::calls(vec![ToolCall::new(
                        "c1", "add", json!({"a": 1, "b": 2}),
                    )]))
                }
            }
            other => Ok(ModelResponse::text(format!("done {other}"))),
        });
        let counter = Arc::new(AtomicUsize::new(0));
        let tools = add_tool(Arc::clone(&counter));
        let nodes = vec![
            DagNode::new(PlanStep::new("bad", "B", "x")),
            DagNode::new(PlanStep::new("slow", "S", "x")),
            DagNode::new(PlanStep::new("queued", "Q", "x")),
        ];
        let config = DagPatternConfig {
            failure_policy: FailurePolicy::FailFast,
            ..dag_config(2)
        };
        let outcome = run_dag_pattern(
            &nodes, &provider, &tools, None, &config, &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(outcome.status, LoopStatus::Failed, "{}", outcome.evidence_text());
        assert_eq!(outcome.nodes["bad"].status, NodeStatus::Failed);
        assert_eq!(outcome.nodes["queued"].status, NodeStatus::Pending);
        assert_eq!(outcome.nodes["queued"].attempts, 0, "never dispatched");
        assert!(
            provider.requests().iter().all(|r| r.step_id != "queued"),
            "fail-fast must not dispatch queued nodes"
        );
        assert!(
            outcome.evidence.iter().any(|e| e.kind == "fail_fast_triggered"),
            "{}",
            outcome.evidence_text()
        );

        // Same graph, default policy: queued runs, slow completes.
        let provider = MockProvider::from_fn(|req, _| match req.step_id.as_str() {
            "bad" => Ok(ModelResponse::refusal("no")),
            other => Ok(ModelResponse::text(format!("done {other}"))),
        });
        let outcome = run_dag_pattern(
            &nodes, &provider, &NoTools, None, &dag_config(2), &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(outcome.status, LoopStatus::Failed);
        assert_eq!(outcome.nodes["queued"].status, NodeStatus::Completed);
        assert_eq!(outcome.nodes["slow"].status, NodeStatus::Completed);
    }

    #[test]
    fn wave15_late_reply_after_deadline_or_fail_fast_never_completes() {
        // Deadline: provider returns a *final* answer after the
        // per-attempt deadline. It must be discarded as a timeout
        // (retryable), not accepted as a completion with no
        // timeout event. Retry with a fresh deadline completes.
        let calls = Arc::new(AtomicUsize::new(0));
        let calls2 = Arc::clone(&calls);
        let provider = MockProvider::from_fn(move |req, _| {
            if req.step_id == "flaky" && calls2.fetch_add(1, AtomicOrdering::SeqCst) == 0 {
                std::thread::sleep(Duration::from_millis(90));
                return Ok(ModelResponse::text("late recovered"));
            }
            Ok(ModelResponse::text("recovered"))
        });
        let nodes = vec![
            DagNode::new(PlanStep::new("flaky", "F", "x").criteria(&["contains:recovered"]))
                .timeout_ms(40)
                .retry(RetryPolicy::new(1, 1, 2)),
        ];
        let config = DagPatternConfig { sleep_backoff: false, ..dag_config(1) };
        let outcome = run_dag_pattern(
            &nodes, &provider, &NoTools, None, &config, &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(outcome.status, LoopStatus::Completed, "{}", outcome.evidence_text());
        assert_eq!(outcome.nodes["flaky"].attempts, 2, "late reply must retry, not complete");
        assert_eq!(outcome.node_retries, 1);
        assert!(outcome.evidence.iter().any(|e| e.kind == "node_timeout"));

        // Fail-fast: in-flight node whose final answer arrives after
        // a sibling failure is abandoned Pending (attempts/cause
        // preserved), and the never-dispatched queued node is
        // Pending with the same recorded reason, attempts 0.
        let provider = MockProvider::from_fn(|req, _| match req.step_id.as_str() {
            "boom" => Err(ProviderError::Fatal("boom".into())),
            "slow" => {
                std::thread::sleep(Duration::from_millis(80));
                Ok(ModelResponse::text("slow done"))
            }
            other => Ok(ModelResponse::text(format!("done {other}"))),
        });
        let nodes = vec![
            DagNode::new(PlanStep::new("boom", "B", "x")),
            DagNode::new(PlanStep::new("slow", "S", "x")),
            DagNode::new(PlanStep::new("queued", "Q", "x")),
        ];
        let config = DagPatternConfig {
            failure_policy: FailurePolicy::FailFast,
            sleep_backoff: false,
            ..dag_config(2)
        };
        let outcome = run_dag_pattern(
            &nodes, &provider, &NoTools, None, &config, &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(outcome.status, LoopStatus::Failed, "{}", outcome.evidence_text());
        assert_eq!(outcome.nodes["slow"].status, NodeStatus::Pending);
        assert_eq!(outcome.nodes["slow"].attempts, 1, "pending outcome preserved");
        assert_eq!(
            outcome.nodes["slow"].cause_code.as_deref(),
            Some("DAG_FAIL_FAST_ABANDONED_INTERNAL")
        );
        assert_eq!(outcome.nodes["queued"].status, NodeStatus::Pending);
        assert_eq!(outcome.nodes["queued"].attempts, 0, "never dispatched");
        assert_eq!(
            outcome.nodes["queued"].cause_code.as_deref(),
            Some("DAG_FAIL_FAST_ABANDONED_INTERNAL")
        );
        assert!(provider.requests().iter().all(|r| r.step_id != "queued"));
    }

    #[test]
    fn wave15_budget_pending_node_outcome_preserved() {
        // A dispatched node stopped by the shared call budget keeps
        // its attempts and budget cause in the outcome (previously
        // discarded and reset to attempts=0, cause=None).
        let provider = MockProvider::from_fn(|req, _| {
            Ok(ModelResponse::text(format!("done {}", req.step_id)))
        });
        let nodes = vec![
            DagNode::new(PlanStep::new("a", "A", "x")),
            DagNode::new(PlanStep::new("b", "B", "x").depends_on(&["a"])),
        ];
        let config = DagPatternConfig {
            max_model_calls: 1,
            sleep_backoff: false,
            ..dag_config(1)
        };
        let outcome = run_dag_pattern(
            &nodes, &provider, &NoTools, None, &config, &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(outcome.status, LoopStatus::BudgetExhausted, "{}", outcome.evidence_text());
        assert_eq!(outcome.nodes["a"].status, NodeStatus::Completed);
        assert_eq!(outcome.nodes["b"].status, NodeStatus::Pending);
        assert_eq!(outcome.nodes["b"].attempts, 1);
        assert_eq!(
            outcome.nodes["b"].cause_code.as_deref(),
            Some("TASK_BUDGET_EXHAUSTED_CONFIG")
        );
    }

    #[test]
    fn node_timeout_fails_node_not_run_and_retries_with_fresh_deadline() {
        // Attempt 1: model asks for a tool after 80ms; deadline 40ms
        // fires before tool dispatch. Retry (fresh deadline) answers
        // immediately and completes. Sibling is unaffected.
        let calls = Arc::new(AtomicUsize::new(0));
        let calls2 = Arc::clone(&calls);
        let provider = MockProvider::from_fn(move |req, _| match req.step_id.as_str() {
            "flaky" => {
                if calls2.fetch_add(1, AtomicOrdering::SeqCst) == 0 {
                    std::thread::sleep(Duration::from_millis(80));
                    Ok(ModelResponse::calls(vec![ToolCall::new(
                        "c1", "add", json!({"a": 1, "b": 2}),
                    )]))
                } else {
                    Ok(ModelResponse::text("recovered"))
                }
            }
            other => Ok(ModelResponse::text(format!("done {other}"))),
        });
        let counter = Arc::new(AtomicUsize::new(0));
        let tools = add_tool(Arc::clone(&counter));
        let nodes = vec![
            DagNode::new(PlanStep::new("flaky", "F", "x").criteria(&["contains:recovered"]))
                .timeout_ms(40)
                .retry(RetryPolicy::new(1, 1, 2)),
            DagNode::new(PlanStep::new("sibling", "S", "x")),
        ];
        let config = DagPatternConfig { sleep_backoff: false, ..dag_config(2) };
        let outcome = run_dag_pattern(
            &nodes, &provider, &tools, None, &config, &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(outcome.status, LoopStatus::Completed, "{}", outcome.evidence_text());
        assert_eq!(outcome.nodes["flaky"].attempts, 2);
        assert_eq!(outcome.nodes["sibling"].status, NodeStatus::Completed);
        assert_eq!(counter.load(AtomicOrdering::SeqCst), 0, "timed-out tool never dispatched");
        assert!(outcome.evidence.iter().any(|e| e.kind == "node_timeout"));

        // No retry: terminal Failed with timeout cause, run Failed
        // (not Cancelled), dependent Blocked.
        let provider = MockProvider::from_fn(|req, _| {
            if req.step_id == "slow" {
                std::thread::sleep(Duration::from_millis(80));
                Ok(ModelResponse::calls(vec![ToolCall::new(
                    "c1", "add", json!({"a": 1, "b": 2}),
                )]))
            } else {
                Ok(ModelResponse::text("done"))
            }
        });
        let nodes = vec![
            DagNode::new(PlanStep::new("slow", "S", "x")).timeout_ms(30),
            DagNode::new(PlanStep::new("after", "A", "x").depends_on(&["slow"])),
        ];
        let outcome = run_dag_pattern(
            &nodes, &provider, &tools, None, &dag_config(2), &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(outcome.status, LoopStatus::Failed, "{}", outcome.evidence_text());
        assert_eq!(outcome.nodes["slow"].status, NodeStatus::Failed);
        assert_eq!(
            outcome.nodes["slow"].cause_code.as_deref(),
            Some("DAG_NODE_TIMEOUT_INTERNAL")
        );
        assert_eq!(outcome.nodes["after"].status, NodeStatus::Blocked);
        assert!(is_retryable_node_failure("node_timeout: per-attempt deadline 30ms exceeded"));
    }

    #[test]
    fn dag_validation_rejects_vacuous_and_invalid_policies() {
        let provider = MockProvider::scripted(vec![]);
        let run = |nodes: Vec<DagNode>| {
            run_dag_pattern(
                &nodes, &provider, &NoTools, None, &dag_config(1),
                &CancellationToken::new(),
            )
        };
        // timeout_ms = 0
        let nodes = vec![DagNode::new(PlanStep::new("a", "A", "x")).timeout_ms(0)];
        assert!(run(nodes).unwrap_err().contains("timeout_ms"));
        // Any join with no dependencies can never be met
        let nodes = vec![DagNode::new(PlanStep::new("a", "A", "x")).join(JoinMode::Any)];
        assert!(run(nodes).unwrap_err().contains("join Any"));
        // Vacuous branch condition
        let nodes = vec![
            DagNode::new(PlanStep::new("a", "A", "x")),
            DagNode::new(PlanStep::new("b", "B", "x").depends_on(&["a"]))
                .when(BranchCondition::contains("a", "")),
        ];
        assert!(run(nodes).unwrap_err().contains("must not be empty"));
    }

    #[test]
    fn shared_budget_call_cap_is_exact_under_concurrency() {
        // 8 parallel nodes, shared call cap 3: exactly 3 provider
        // calls may happen (old check-then-charge race let all 8
        // through). Rest end Pending / BudgetExhausted.
        let provider = MockProvider::from_fn(|req, _| {
            std::thread::sleep(Duration::from_millis(20));
            Ok(ModelResponse::text(format!("done {}", req.step_id)))
        });
        let nodes: Vec<DagNode> = (0..8)
            .map(|i| DagNode::new(PlanStep::new(&format!("n{i}"), "N", "x")))
            .collect();
        let config = DagPatternConfig {
            budget: BudgetLimits { max_calls: Some(3), ..Default::default() },
            ..dag_config(8)
        };
        let outcome = run_dag_pattern(
            &nodes, &provider, &NoTools, None, &config, &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(provider.call_count(), 3, "{}", outcome.evidence_text());
        assert_eq!(outcome.status, LoopStatus::BudgetExhausted);
        assert_eq!(outcome.budget.calls, 3);
        let completed = outcome
            .nodes
            .values()
            .filter(|o| o.status == NodeStatus::Completed)
            .count();
        assert_eq!(completed, 3);
    }

    // ---- Wave 11 adversarial tests ----

    fn wave11_config() -> AgentLoopConfig {
        AgentLoopConfig { bug_monitor: MonitorSink::Disabled, ..Default::default() }
    }

    #[test]
    fn wave11_reused_call_id_with_different_args_is_conflict_not_cache_hit() {
        let counter = Arc::new(AtomicUsize::new(0));
        let tools = add_tool(Arc::clone(&counter));
        let plan = vec![PlanStep::new("s", "S", "add").criteria(&["contains:done"])];
        // Model reuses call id c1 for a *different* addition, then
        // recovers with a fresh id. The second call must neither
        // dispatch nor silently receive the first result (3).
        let provider = MockProvider::from_fn(|req, i| match i {
            0 => Ok(ModelResponse::calls(vec![ToolCall::new("c1", "add", json!({"a": 1, "b": 2}))])),
            1 => Ok(ModelResponse::calls(vec![ToolCall::new("c1", "add", json!({"a": 10, "b": 20}))])),
            2 => {
                let tool_msg = req.messages.iter().rev().find(|m| m.role == "tool").unwrap();
                assert!(tool_msg.content.contains("dispatch_id_conflict"), "{}", tool_msg.content);
                Ok(ModelResponse::calls(vec![ToolCall::new("c2", "add", json!({"a": 10, "b": 20}))]))
            }
            _ => Ok(ModelResponse::text("done")),
        });
        let out = run_agent_loop(&plan, &provider, &tools, &wave11_config(), &CancellationToken::new()).unwrap();
        assert_eq!(out.status, LoopStatus::Completed, "{}", out.evidence_text());
        assert_eq!(counter.load(AtomicOrdering::SeqCst), 2, "c1 once + c2 once, conflict never dispatched");
        assert!(out.evidence.iter().any(|e| e.kind == "tool_dispatch_conflict"));
    }

    #[test]
    fn wave11_node_retry_without_checkpoint_dir_is_exactly_once() {
        // No checkpoint_dir: the carried in-memory ledger must stop
        // the retry re-dispatching the first attempt's tool call.
        let counter = Arc::new(AtomicUsize::new(0));
        let tools = add_tool(Arc::clone(&counter));
        let calls = Arc::new(AtomicUsize::new(0));
        let provider = MockProvider::from_fn(move |req, _| {
            let n = calls.fetch_add(1, AtomicOrdering::SeqCst);
            let has_tool = req.messages.iter().any(|m| m.role == "tool");
            match (n, has_tool) {
                (0, _) => Ok(ModelResponse::calls(vec![ToolCall::new("c1", "add", json!({"a": 1, "b": 2}))])),
                (1, _) => Err(ProviderError::Transient("HTTP 503 transient".into())),
                (_, false) => Ok(ModelResponse::calls(vec![ToolCall::new("c1", "add", json!({"a": 1, "b": 2}))])),
                _ => Ok(ModelResponse::text("done")),
            }
        });
        let nodes = vec![DagNode::new(PlanStep::new("n", "N", "add"))
            .retry(RetryPolicy::new(1, 0, 0))];
        let config = DagPatternConfig { sleep_backoff: false, ..dag_config(1) };
        assert!(config.checkpoint_dir.is_none());
        let out = run_dag_pattern(&nodes, &provider, &tools, None, &config, &CancellationToken::new()).unwrap();
        assert_eq!(out.status, LoopStatus::Completed, "{}", out.evidence_text());
        assert_eq!(counter.load(AtomicOrdering::SeqCst), 1, "exactly once across node retry");
        assert_eq!(out.node_retries, 1);
    }

    #[test]
    fn wave11_bounded_loop_exits_early_and_hits_bound() {
        // Exit early: iteration 2 says STOP, iteration 3 skipped,
        // result node still runs (AnySettled).
        let provider = MockProvider::from_fn(|req, _| {
            if req.step_id == "work-iter-1" {
                Ok(ModelResponse::text("CONTINUE draft"))
            } else if req.step_id == "work-iter-2" {
                Ok(ModelResponse::text("STOP final"))
            } else {
                Ok(ModelResponse::text(format!("result from {}", req.step_id)))
            }
        });
        let template = DagNode::new(PlanStep::new("work", "Work", "iterate {iteration}"));
        let nodes = bounded_loop(&template, 3, ConditionKind::Contains, "CONTINUE").unwrap();
        let out = run_dag_pattern(&nodes, &provider, &NoTools, None, &dag_config(2), &CancellationToken::new()).unwrap();
        assert_eq!(out.status, LoopStatus::Completed, "{}", out.evidence_text());
        assert_eq!(out.nodes["work-iter-3"].status, NodeStatus::Skipped);
        assert_eq!(out.nodes["work-result"].status, NodeStatus::Completed);

        // Bound: model always continues; exactly max_iterations run.
        let provider = MockProvider::from_fn(|req, _| {
            Ok(ModelResponse::text(format!("CONTINUE {}", req.step_id)))
        });
        let nodes = bounded_loop(&template, 2, ConditionKind::Contains, "CONTINUE").unwrap();
        let out = run_dag_pattern(&nodes, &provider, &NoTools, None, &dag_config(2), &CancellationToken::new()).unwrap();
        assert_eq!(out.nodes["work-iter-2"].status, NodeStatus::Completed);
        assert_eq!(out.nodes["work-result"].status, NodeStatus::Completed);
        assert!(bounded_loop(&template, 0, ConditionKind::Contains, "x").is_err());
        assert!(bounded_loop(&template, 65, ConditionKind::Contains, "x").is_err());
    }

    #[test]
    fn wave11_conditional_branch_runs_exactly_one_side() {
        let provider = MockProvider::from_fn(|req, _| {
            Ok(ModelResponse::text(match req.step_id.as_str() {
                "gate" => "verdict: APPROVED",
                "yes" => "then ran",
                "no" => "else ran",
                _ => "joined",
            }))
        });
        let nodes = conditional_branch(
            DagNode::new(PlanStep::new("gate", "Gate", "decide")),
            DagNode::new(PlanStep::new("yes", "Yes", "go")),
            DagNode::new(PlanStep::new("no", "No", "stop")),
            "APPROVED",
            "join", "Join", "combine",
        ).unwrap();
        let out = run_dag_pattern(&nodes, &provider, &NoTools, None, &dag_config(2), &CancellationToken::new()).unwrap();
        assert_eq!(out.status, LoopStatus::Completed, "{}", out.evidence_text());
        assert_eq!(out.nodes["yes"].status, NodeStatus::Completed);
        assert_eq!(out.nodes["no"].status, NodeStatus::Skipped);
        assert_eq!(out.nodes["join"].status, NodeStatus::Completed);
    }

    #[test]
    fn wave11_condition_on_failed_dep_never_takes_branch() {
        // Join Any is met by the good branch, but the condition reads
        // the failed branch whose error text contains the needle.
        // The node must skip, not take the branch on error text.
        let provider = MockProvider::from_fn(|req, _| match req.step_id.as_str() {
            "bad" => Err(ProviderError::Fatal("APPROVED in error text".into())),
            _ => Ok(ModelResponse::text(format!("done {}", req.step_id))),
        });
        let nodes = vec![
            DagNode::new(PlanStep::new("bad", "Bad", "x")),
            DagNode::new(PlanStep::new("good", "Good", "x")),
            DagNode::new(PlanStep::new("next", "Next", "x").depends_on(&["bad", "good"]))
                .join(JoinMode::Any)
                .when(BranchCondition::contains("bad", "APPROVED")),
        ];
        let out = run_dag_pattern(&nodes, &provider, &NoTools, None, &dag_config(2), &CancellationToken::new()).unwrap();
        assert_eq!(out.nodes["next"].status, NodeStatus::Skipped, "{}", out.evidence_text());
    }

    #[test]
    fn wave11_duplicate_dependency_and_bad_criteria_rejected() {
        let provider = MockProvider::scripted(vec![]);
        let nodes = vec![
            DagNode::new(PlanStep::new("a", "A", "x")),
            DagNode::new(PlanStep::new("b", "B", "x").depends_on(&["a", "a"]))
                .join(JoinMode::AtLeast(2)),
        ];
        let err = run_dag_pattern(&nodes, &provider, &NoTools, None, &dag_config(1), &CancellationToken::new()).unwrap_err();
        assert!(err.contains("duplicate dependency"), "{err}");
        let plan = vec![PlanStep::new("s", "S", "x").criteria(&["contain:typo"])];
        assert!(run_agent_loop(&plan, &provider, &NoTools, &wave11_config(), &CancellationToken::new()).is_err());
    }

    #[test]
    fn wave11_missing_primary_recovers_backup_and_budget_is_total_across_resume() {
        let dir = temp_checkpoint("wave11-budget").parent().unwrap().to_path_buf();
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let provider = MockProvider::from_fn(|req, _| {
            Ok(ModelResponse::text(format!("done {}", req.step_id)))
        });
        let nodes = vec![
            DagNode::new(PlanStep::new("a", "A", "x")),
            DagNode::new(PlanStep::new("b", "B", "x").depends_on(&["a"])),
        ];
        // Budget 1: a completes, b starves. Resume with same budget
        // grants no fresh call; b stays pending.
        let config = DagPatternConfig {
            max_model_calls: 1,
            checkpoint_dir: Some(dir.clone()),
            ..dag_config(1)
        };
        let out = run_dag_pattern(&nodes, &provider, &NoTools, None, &config, &CancellationToken::new()).unwrap();
        assert_eq!(out.status, LoopStatus::BudgetExhausted, "{}", out.evidence_text());
        assert_eq!(provider.call_count(), 1);
        let out = run_dag_pattern(&nodes, &provider, &NoTools, None, &config, &CancellationToken::new()).unwrap();
        assert_eq!(out.status, LoopStatus::BudgetExhausted, "{}", out.evidence_text());
        assert_eq!(provider.call_count(), 1, "resume must not grant a fresh call budget");
        // Raise the total: b runs. Then delete b's primary (Windows
        // replace crash window): resume recovers from backup and
        // does not re-run b.
        let config2 = DagPatternConfig { max_model_calls: 2, ..config.clone() };
        let out = run_dag_pattern(&nodes, &provider, &NoTools, None, &config2, &CancellationToken::new()).unwrap();
        assert_eq!(out.status, LoopStatus::Completed, "{}", out.evidence_text());
        assert_eq!(provider.call_count(), 2);
        let b_path = dir.join("b.json");
        assert!(LoopCheckpoint::backup_path(&b_path).exists());
        std::fs::remove_file(&b_path).unwrap();
        let loaded = LoopCheckpoint::load_from(&b_path).unwrap();
        assert!(loaded.recovered_from_backup);
        let out = run_dag_pattern(&nodes, &provider, &NoTools, None, &config2, &CancellationToken::new()).unwrap();
        assert_eq!(out.status, LoopStatus::Completed, "{}", out.evidence_text());
        assert_eq!(provider.call_count(), 2, "recovered node not re-run");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wave11_semantically_corrupt_checkpoint_falls_back_to_backup() {
        let path = temp_checkpoint("wave11-semantic");
        let plan = vec![PlanStep::new("s", "S", "x")];
        let mut cp = LoopCheckpoint::fresh(&plan);
        cp.save_to(&path).unwrap();
        cp.save_to(&path).unwrap(); // backup = generation 1
        // Forge a checksummed but semantically corrupt primary:
        // dispatch record in a made-up state.
        let call = ToolCall::new("c1", "add", json!({"a": 1}));
        cp.dispatched.insert(dispatch_key("s", &call), DispatchRecord {
            step_id: "s".into(), call_id: "c1".into(), tool: "add".into(),
            arguments: call.arguments.clone(), state: "banana".into(),
            ok: None, result: None, fingerprint: None,
        });
        // save_to refuses semantic corruption...
        assert!(cp.save_to(&path).is_err());
        // ...and a hand-stamped file is rejected on load, recovering backup.
        cp.generation = 99;
        cp.checksum = None;
        cp.checksum = Some(cp.compute_checksum());
        std::fs::write(&path, serde_json::to_string_pretty(&cp).unwrap()).unwrap();
        let loaded = LoopCheckpoint::load_from(&path).unwrap();
        assert!(loaded.recovered_from_backup);
        assert!(loaded.dispatched.is_empty());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn wave11_provider_and_tool_panics_are_contained() {
        let plan = vec![PlanStep::new("s", "S", "x")];
        let provider = MockProvider::from_fn(|_, _| panic!("provider exploded"));
        let out = run_agent_loop(&plan, &provider, &NoTools, &wave11_config(), &CancellationToken::new()).unwrap();
        assert_eq!(out.status, LoopStatus::Failed);
        assert_eq!(out.steps["s"].cause_code.as_deref(), Some("TASK_PROVIDER_PANIC_INTERNAL"));

        // Tool panic: run errors, intent preserved, resume reports
        // unknown and never re-dispatches.
        let path = temp_checkpoint("wave11-tool-panic");
        let counter = Arc::new(AtomicUsize::new(0));
        let c2 = Arc::clone(&counter);
        let mut tools = SimpleToolRegistry::new();
        tools.register(ToolSpec::new("boom", "panics", json!({"type": "object"})), move |_| {
            c2.fetch_add(1, AtomicOrdering::SeqCst);
            panic!("tool exploded")
        });
        let provider = MockProvider::from_fn(|_, i| {
            if i == 0 {
                Ok(ModelResponse::calls(vec![ToolCall::new("c1", "boom", json!({}))]))
            } else {
                Ok(ModelResponse::text("recovered"))
            }
        });
        let config = AgentLoopConfig {
            checkpoint_path: Some(path.clone()),
            bug_monitor: MonitorSink::Disabled,
            ..Default::default()
        };
        let plan = vec![PlanStep::new("s", "S", "x").criteria(&["contains:recovered"])];
        assert!(run_agent_loop(&plan, &provider, &tools, &config, &CancellationToken::new()).is_err());
        assert_eq!(counter.load(AtomicOrdering::SeqCst), 1);
        let out = run_agent_loop(&plan, &provider, &tools, &config, &CancellationToken::new()).unwrap();
        assert_eq!(out.status, LoopStatus::Completed, "{}", out.evidence_text());
        assert_eq!(counter.load(AtomicOrdering::SeqCst), 1, "panicked tool never re-dispatched");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn wave11_factory_validation_and_template_budget_intersection() {
        let mut factory = AgentFactory::new();
        assert!(factory.register(AgentSpec::new(" coder ", AgentRole::Coder, CapabilityProfile::unrestricted())).is_err());
        factory.register(AgentSpec::new("coder", AgentRole::Coder, CapabilityProfile::unrestricted())).unwrap();
        assert!(factory.register(AgentSpec::new("Coder", AgentRole::Coder, CapabilityProfile::unrestricted())).is_err(),
            "case-insensitive duplicate rejected");
        let bad_profile = CapabilityProfile {
            allowed_tools: Some(vec!["read".into(), "read".into()]),
            ..CapabilityProfile::unrestricted()
        };
        assert!(factory.register(AgentSpec::new("dup", AgentRole::Coder, bad_profile)).is_err());

        // Template suggested budget intersects, never widens.
        let templates = crate::templates::builtin_templates();
        let coder = templates.iter().find(|t| t.id == "coder").unwrap();
        let mut factory = AgentFactory::new();
        factory.register(coder.to_spec()).unwrap();
        let base = AgentLoopConfig {
            budget: BudgetLimits { max_calls: Some(1000), max_tokens: Some(10_000), ..Default::default() },
            max_model_calls: 1000,
            bug_monitor: MonitorSink::Disabled,
            ..Default::default()
        };
        let inst = factory.spawn("coder", &base).unwrap();
        assert_eq!(inst.config.budget.max_calls, coder.suggested_budget.max_calls);
        assert_eq!(inst.config.budget.max_tokens, Some(10_000), "caller tighter cap kept");
        assert_eq!(inst.config.max_model_calls, coder.suggested_budget.max_calls.unwrap());
    }

    #[test]
    fn wave11_no_tools_agent_cannot_use_ask_human() {
        let mut factory = AgentFactory::new();
        factory.register(AgentSpec::new(
            "reader",
            AgentRole::Researcher,
            CapabilityProfile::only_tools(&["read"]),
        )).unwrap();
        let base = AgentLoopConfig {
            allow_ask_human: true,
            bug_monitor: MonitorSink::Disabled,
            ..Default::default()
        };
        let inst = factory.spawn("reader", &base).unwrap();
        let provider = MockProvider::from_fn(|req, i| {
            assert!(!req.tools.iter().any(|t| t.name == ASK_HUMAN_TOOL),
                "ask_human must not be offered to a no-tools agent");
            if i == 0 {
                Ok(ModelResponse::calls(vec![ToolCall::new("c1", ASK_HUMAN_TOOL, json!({"prompt": "help?"}))]))
            } else {
                Ok(ModelResponse::text("planned without tools, long enough to pass"))
            }
        });
        let plan = vec![PlanStep::new("s", "S", "plan").criteria(&["min_len:10"])];
        let out = inst.run(&plan, &provider, &NoTools, &CancellationToken::new()).unwrap();
        assert_eq!(out.status, LoopStatus::Completed, "{}", out.evidence_text());
        assert!(out.pending_interrupt.is_none());
    }
}
