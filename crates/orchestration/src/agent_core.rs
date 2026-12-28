//! Agent core (waves 18-19): the 0-to-100 execution spine.
//!
//! A capable agent system is a composed pipeline, not one model
//! call: **provisional start -> intake -> research evidence ->
//! decomposition -> parallel role subagents -> real local tools ->
//! verification with evidence -> replanning on failure -> memory ->
//! monitor timeline -> proven/unproven report**, with approvals,
//! sensitive review, budgets, pause/cancel/takeover/redirect
//! control, guide-vs-do modes, user-priority interrupts, custom
//! instructions, and scheduling for deferred work.
//!
//! Honest limits, by design:
//! - Decomposition is deterministic by default. A brain/model is an
//!   optional interface ([`GoalBrain`]): the trained native brain or
//!   a connected model may supply a plan, which is validated like
//!   any other plan and still approval/budget gated. Without one,
//!   free-form clauses the local interpreter cannot map to a typed
//!   local action fail closed and replan to research evidence; no
//!   prose is invented and no completion is claimed for them.
//! - Tool availability is stated per connector. Files/code/media
//!   run locally; http and github have **local-safe partial
//!   adapters only** (localhost GET, read-only local git); browser,
//!   computer, news, scanner and telegram fail closed here because
//!   their live drivers/accounts live in other sections or the host.
//! - Side effects are workspace-confined (lexically *and* after
//!   symlink resolution, Windows prefixes included) and approval
//!   gated; external actions (publish, push, send, release) are not
//!   executable from this core at all. Detected secrets are never
//!   written, read back, remembered, or reported unredacted.

use crate::assurance::{redact_secrets, verify_with, AssuranceConfig};
use crate::monitor::{point, MonitorSink};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use unified_core::bug_monitor::{Cause, EventKind, Outcome};

pub const MAX_OBJECTIVE_CHARS: usize = 4_000;
pub const MAX_PLAN_NODES: usize = 64;
pub const MAX_RESEARCH_FILES: usize = 400;
pub const MAX_RESEARCH_FILE_BYTES: u64 = 256 * 1024;
pub const MAX_WRITE_BYTES: usize = 1024 * 1024;
pub const MAX_COMMAND_OUTPUT_CHARS: usize = 8_000;
pub const MAX_HTTP_BODY_CHARS: usize = 8_000;
/// Programs the code connector may run, as a **bare name** (an
/// optional `.exe` suffix is accepted for Windows). No shell, ever:
/// argv is executed directly, so shell metacharacters are inert
/// data, and a path-qualified lookalike (`/tmp/evil/cargo`,
/// `C:\evil\cargo.exe`) is refused - only a confined workspace
/// artifact may be run by relative path.
pub const COMMAND_ALLOWLIST: &[&str] = &[
    "cargo", "rustc", "python3", "python", "node", "git", "ls", "cat", "grep", "true", "false",
];

fn fingerprint(text: &str) -> String {
    // FNV-1a, identity only (same convention as the planner).
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Redact detected secrets from any text leaving this core.
pub fn redact_text(text: &str) -> String {
    redact_secrets(text)
}

fn has_secret(text: &str) -> bool {
    redact_secrets(text) != text
}

// ---------------------------------------------------------------- modes, roles, priority, budget

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalPolicy {
    /// Local, workspace-confined, allowlisted actions run without
    /// asking. Sensitive actions still pause for review, and
    /// external actions are still impossible in this core.
    AutoLocal,
    /// Every non-read-only node needs its id in `approved` first;
    /// the run pauses (checkpointed) listing what awaits approval.
    #[default]
    RequireApproval,
}

/// Guide vs do vs watch (Skydive-style behaviour modes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionMode {
    /// Execute the plan (subject to approvals/budgets).
    #[default]
    Do,
    /// Explain only: read-only research runs, every side effect is
    /// turned into a concrete instruction for the user and is
    /// **not** performed or checkpointed as done.
    Guide,
    /// Execute read-only work, then pause before side effects so
    /// the watching user can approve or take over.
    Watch,
}

/// Parallel subagent roles. A role is an assignment label with a
/// deterministic mapping from action kind; it never implies a
/// separate model ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRole {
    Planner,
    Researcher,
    Actor,
    Coder,
    Validator,
    Verifier,
}

impl AgentRole {
    pub fn as_str(&self) -> &'static str {
        match self {
            AgentRole::Planner => "planner",
            AgentRole::Researcher => "researcher",
            AgentRole::Actor => "actor",
            AgentRole::Coder => "coder",
            AgentRole::Validator => "validator",
            AgentRole::Verifier => "verifier",
        }
    }
}

/// User priority. `Interrupt` work preempts queued plan/schedule
/// work; a mid-task interrupt signal redirects the running goal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    Low,
    #[default]
    Normal,
    High,
    Interrupt,
}

/// Usage/time/step/cost budget. Exhaustion pauses the run with a
/// checkpoint (never a silent overrun, never a fake failure);
/// resuming with a larger budget continues from recorded usage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Budget {
    pub max_steps: usize,
    pub max_wall_secs: u64,
    /// Deterministic local cost units (see [`action_cost`]); a
    /// connected model lane reports its own spend into the same
    /// unit via control signals / caller accounting.
    pub max_cost_units: u64,
}

impl Default for Budget {
    fn default() -> Self {
        Self { max_steps: 256, max_wall_secs: 3_600, max_cost_units: 10_000 }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq)]
pub struct Usage {
    pub steps: usize,
    pub cost_units: u64,
    pub elapsed_ms: u64,
    pub replans: usize,
    pub model_calls: usize,
}

/// Deterministic cost of one node attempt, in budget units.
pub fn action_cost(action: &Action) -> u64 {
    match action {
        Action::Research { .. } => 2,
        Action::ReadFile { .. } | Action::MediaInspect { .. } => 1,
        Action::WriteFile { .. } => 2,
        Action::RunCommand { .. } => 5,
        Action::HttpGet { .. } => 3,
        Action::Connector { .. } => 10,
        Action::Task { .. } => 4,
        Action::VerifyText { .. } | Action::Report | Action::Summarize { .. }
        | Action::Note { .. } => 1,
    }
}

// ---------------------------------------------------------------- live control

/// A mid-task user signal. Signals are checked between node
/// chunks, so a redirect/feedback/pause/cancel/takeover lands at
/// the next safe boundary without corrupting a running tool.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "signal", rename_all = "snake_case")]
pub enum ControlSignal {
    Pause,
    Cancel,
    /// Hand control to the user: pause, keep every completed
    /// output/checkpoint, state the exact next manual step.
    Takeover,
    Approve { node: String },
    /// Guidance applied to the remaining work. `accept:<criterion>`
    /// adds an acceptance criterion; anything else becomes a
    /// recorded constraint for the rest of the run.
    Feedback { text: String },
    /// Replace the not-yet-run part of the plan with a fresh
    /// decomposition of the new objective; completed evidence is
    /// kept and stays in the report.
    Redirect { objective: String },
    /// User-priority interrupt: like redirect, but it preempts -
    /// the goal's priority becomes `Interrupt` and the timeline
    /// records the preemption.
    Interrupt { objective: String },
    /// Raise the running budget (usage/time pause-resume).
    IncreaseBudget { extra_steps: usize, extra_cost_units: u64, extra_wall_secs: u64 },
}

/// Cloneable live-control handle shared with a running goal.
#[derive(Debug, Clone, Default)]
pub struct RunControl {
    queue: Arc<Mutex<Vec<ControlSignal>>>,
}

impl RunControl {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn send(&self, signal: ControlSignal) {
        if let Ok(mut q) = self.queue.lock() {
            q.push(signal);
        }
    }
    pub fn pause(&self) { self.send(ControlSignal::Pause); }
    pub fn cancel(&self) { self.send(ControlSignal::Cancel); }
    pub fn takeover(&self) { self.send(ControlSignal::Takeover); }
    pub fn approve(&self, node: &str) {
        self.send(ControlSignal::Approve { node: node.into() });
    }
    pub fn feedback(&self, text: &str) {
        self.send(ControlSignal::Feedback { text: text.into() });
    }
    pub fn redirect(&self, objective: &str) {
        self.send(ControlSignal::Redirect { objective: objective.into() });
    }
    pub fn interrupt(&self, objective: &str) {
        self.send(ControlSignal::Interrupt { objective: objective.into() });
    }
    fn drain(&self) -> Vec<ControlSignal> {
        self.queue.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default()
    }
}

/// Cross-process control: the UI/CLI writes one signal JSON file;
/// the running goal consumes it at the next chunk boundary.
pub fn write_control_signal(state_dir: &Path, signal: &ControlSignal) -> Result<(), String> {
    std::fs::create_dir_all(state_dir).map_err(|e| format!("state dir: {e}"))?;
    let tmp = state_dir.join("agent-control.json.tmp");
    std::fs::write(&tmp, serde_json::to_string(signal).map_err(|e| e.to_string())?)
        .map_err(|e| format!("control write: {e}"))?;
    std::fs::rename(&tmp, state_dir.join("agent-control.json"))
        .map_err(|e| format!("control rename: {e}"))
}

fn take_control_file(state_dir: &Path) -> Option<ControlSignal> {
    let path = state_dir.join("agent-control.json");
    let text = std::fs::read_to_string(&path).ok()?;
    let _ = std::fs::remove_file(&path);
    serde_json::from_str(&text).ok()
}

// ---------------------------------------------------------------- intake

#[derive(Debug, Clone)]
pub struct GoalSpec {
    pub objective: String,
    /// Assurance-grammar acceptance criteria checked against the
    /// concatenated node outputs before completion is claimed.
    pub acceptance: Vec<String>,
    pub constraints: Vec<String>,
    /// All file/command effects are confined to this directory.
    pub workspace: PathBuf,
    /// Checkpoint, schedule, memory, and control directory.
    pub state_dir: PathBuf,
    pub approval: ApprovalPolicy,
    pub approved: BTreeSet<String>,
    pub max_parallel: usize,
    pub command_timeout: Duration,
    pub bug_monitor: MonitorSink,
    pub mode: ExecutionMode,
    pub priority: Priority,
    pub budget: Budget,
    /// `false` = the instruction is still arriving (voice/stream):
    /// read-only research/planning starts immediately, side
    /// effects wait for the completed instruction.
    pub instruction_complete: bool,
    /// Stated assumptions carried into the final report.
    pub assumptions: Vec<String>,
    /// Maximum failure replans before a node is honestly failed.
    pub max_replans: usize,
    pub control: RunControl,
}

impl GoalSpec {
    /// Goal intake: validate before any work is planned or spent.
    pub fn intake(
        objective: &str,
        workspace: impl Into<PathBuf>,
        state_dir: impl Into<PathBuf>,
    ) -> Result<Self, String> {
        let objective = objective.trim().to_string();
        if objective.chars().count() < 8 {
            return Err("goal objective is too short to act on (min 8 chars)".into());
        }
        if objective.chars().count() > MAX_OBJECTIVE_CHARS {
            return Err(format!("goal objective exceeds {MAX_OBJECTIVE_CHARS} chars"));
        }
        if has_secret(&objective) {
            return Err("goal objective contains a detected secret; remove it first".into());
        }
        let workspace = workspace.into();
        if !workspace.is_dir() {
            return Err(format!("workspace is not a directory: {}", workspace.display()));
        }
        Ok(Self {
            objective,
            acceptance: Vec::new(),
            constraints: Vec::new(),
            workspace,
            state_dir: state_dir.into(),
            approval: ApprovalPolicy::RequireApproval,
            approved: BTreeSet::new(),
            max_parallel: 4,
            command_timeout: Duration::from_secs(120),
            bug_monitor: MonitorSink::default(),
            mode: ExecutionMode::Do,
            priority: Priority::Normal,
            budget: Budget::default(),
            instruction_complete: true,
            assumptions: Vec::new(),
            max_replans: 4,
            control: RunControl::new(),
        })
    }

    pub fn fingerprint(&self) -> String {
        fingerprint(&self.objective)
    }
}

// ---------------------------------------------------------------- routing

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalKind {
    Code,
    Research,
    Report,
    Mixed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Route {
    pub kind: GoalKind,
    /// Connector ids this goal needs, in use order.
    pub connectors: Vec<String>,
    pub rationale: String,
    /// Always stated, so a report can never imply a model ran when
    /// only the deterministic router did.
    pub brain: String,
}

/// Deterministic own-router: verb/keyword routing to connectors.
/// The trained `agent-brain` router and an optional connected
/// model refine this; they are never required for local work and
/// never silently substituted.
pub fn route_goal(objective: &str) -> Route {
    let lower = objective.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| lower.contains(w));
    let code = has(&["code", "build", "fix", "implement", "test", "compile", "bug", "function"]);
    let research = has(&["research", "find", "search", "investigate", "compare", "audit"]);
    let report = has(&["report", "summarize", "summary", "write", "draft", "document"]);
    let kind = match (code, research, report) {
        (true, false, false) => GoalKind::Code,
        (false, true, false) => GoalKind::Research,
        (false, false, true) => GoalKind::Report,
        _ => GoalKind::Mixed,
    };
    let mut connectors = vec!["files".to_string()];
    if code {
        connectors.push("code".into());
    }
    for (id, words) in [
        ("github", &["github", "repository", "repo", "pull request", "issue"][..]),
        ("browser", &["browser", "website", "web page", "online", "url"][..]),
        ("computer", &["screen", "click", "desktop", "window"][..]),
        ("http", &["http", "api endpoint", "localhost"][..]),
        ("media", &["image", "photo", "video", "audio", "media"][..]),
        ("news", &["news", "headline"][..]),
        ("scanner", &["scan", "scanner", "market scan"][..]),
        ("telegram", &["telegram", "channel", "group chat"][..]),
    ] {
        if has(words) {
            connectors.push(id.into());
        }
    }
    Route {
        kind,
        connectors,
        rationale: format!("deterministic verb routing classified the goal as {kind:?}"),
        brain: "own deterministic router; optional connected model not used".into(),
    }
}

// ---------------------------------------------------------------- tool registry

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ConnectorDescriptor {
    pub id: String,
    /// Fully available from this core. A partial local-safe adapter
    /// is reported separately and never upgrades this flag.
    pub available: bool,
    pub capabilities: Vec<String>,
    /// Why it is unavailable, or the exact limit when available.
    pub limit: String,
    #[serde(default)]
    pub side_effect: String,
    #[serde(default)]
    pub requires_approval: bool,
    /// A bounded local-safe adapter exists (localhost http,
    /// read-only local git) even though the full connector does not.
    #[serde(default)]
    pub local_adapter: bool,
}

/// One tool family behind the registry abstraction. Custom
/// adapters (a host section, a connected account) register here;
/// the engine only ever sees descriptors + this execute surface,
/// so availability stays honest in one place.
pub trait ToolAdapter: Send + Sync {
    fn descriptor(&self) -> ConnectorDescriptor;
    fn execute(
        &self,
        spec: &GoalSpec,
        request: &str,
        prior_outputs: &BTreeMap<String, String>,
    ) -> Result<String, String>;
}

struct BuiltinAdapter(&'static str);

impl ToolAdapter for BuiltinAdapter {
    fn descriptor(&self) -> ConnectorDescriptor {
        builtin_descriptor(self.0)
    }
    fn execute(
        &self,
        spec: &GoalSpec,
        request: &str,
        prior_outputs: &BTreeMap<String, String>,
    ) -> Result<String, String> {
        execute_builtin_connector(spec, self.0, request, prior_outputs)
    }
}

fn builtin_descriptor(id: &str) -> ConnectorDescriptor {
    let d = |available: bool, caps: &[&str], limit: &str, side: &str,
             approval: bool, local: bool| ConnectorDescriptor {
        id: id.into(),
        available,
        capabilities: caps.iter().map(|c| c.to_string()).collect(),
        limit: limit.into(),
        side_effect: side.into(),
        requires_approval: approval,
        local_adapter: local,
    };
    match id {
        "files" => d(true, &["research-scan", "read", "write-confined"],
            "workspace-confined incl. symlink resolution; credential files refused; writes approval-gated by policy",
            "local_write", true, true),
        "code" => d(true, &["allowlisted-command", "build", "test"],
            "bare allowlisted program names only (optional .exe); no shell; confined args; publish/push/network subcommands refused; environment scrubbed",
            "local_command", true, true),
        "model" => d(true, &["gateway-provider", "mission-runner", "trained-router", "goal-brain-interface"],
            "optional: judgement only when a provider/brain is connected and configured; deterministic core works without it",
            "read_only", false, true),
        "http" => d(false, &["get-localhost"],
            "local adapter only: plain HTTP GET to localhost/127.0.0.1/[::1]; external hosts and TLS need the website/host lane",
            "read_only", false, true),
        "media" => d(true, &["inspect-header", "dimensions", "fingerprint"],
            "local file inspection only (magic bytes, PNG dimensions, size, fingerprint); generation/editing lives in the media section",
            "read_only", false, true),
        "github" => d(false, &["local-git-status", "local-git-log", "issues", "pull-requests", "ci", "releases"],
            "local adapter only: read-only git status/log/diff-stat/branch in the workspace; remote GitHub needs the connected host account; agent core never reads tokens",
            "local_command", true, true),
        "browser" => d(false, &["navigate", "read-page", "act"],
            "live driver lives in the website section / host browser; not executable from agent core",
            "external", true, false),
        "computer" => d(false, &["perceive", "ground", "act"],
            "perception/grounding types exist in core; live desktop control needs the host machine",
            "external", true, false),
        "news" => d(false, &["headlines", "fetch-article"],
            "news fetching lives in the news section with its own sources; not executable from agent core",
            "external", false, false),
        "scanner" => d(false, &["scan", "rank"],
            "market/content scanning lives in the scanner section; not executable from agent core",
            "external", false, false),
        "telegram" => d(false, &["bot-api", "channels", "groups"],
            "Telegram Bot API work lives in the telegram section with the user's bot; agent core never holds a bot token",
            "external", true, false),
        _ => d(false, &[], "unknown connector", "external", true, false),
    }
}

pub const BUILTIN_CONNECTOR_IDS: &[&str] = &[
    "files", "code", "model", "http", "media", "github",
    "browser", "computer", "news", "scanner", "telegram",
];

/// The tool registry: every tool family the agent core can route
/// to, with honest availability. Unavailable connectors fail
/// closed; they are never simulated.
pub struct ToolRegistry {
    adapters: Vec<Box<dyn ToolAdapter>>,
}

impl ToolRegistry {
    pub fn builtin() -> Self {
        Self {
            adapters: BUILTIN_CONNECTOR_IDS.iter()
                .map(|id| Box::new(BuiltinAdapter(id)) as Box<dyn ToolAdapter>)
                .collect(),
        }
    }
    pub fn register(&mut self, adapter: Box<dyn ToolAdapter>) {
        let id = adapter.descriptor().id;
        self.adapters.retain(|a| a.descriptor().id != id);
        self.adapters.push(adapter);
    }
    pub fn catalog(&self) -> Vec<ConnectorDescriptor> {
        self.adapters.iter().map(|a| a.descriptor()).collect()
    }
    pub fn descriptor(&self, id: &str) -> Option<ConnectorDescriptor> {
        self.adapters.iter().map(|a| a.descriptor()).find(|d| d.id == id)
    }
    pub fn execute(
        &self,
        spec: &GoalSpec,
        connector: &str,
        request: &str,
        prior_outputs: &BTreeMap<String, String>,
    ) -> Result<String, String> {
        match self.adapters.iter().find(|a| a.descriptor().id == connector) {
            Some(adapter) => adapter.execute(spec, request, prior_outputs),
            None => Err(format!("unknown connector: {connector}")),
        }
    }
}

pub fn connector_catalog() -> Vec<ConnectorDescriptor> {
    ToolRegistry::builtin().catalog()
}

pub fn execute_connector(
    spec: &GoalSpec,
    connector: &str,
    request: &str,
    prior_outputs: &BTreeMap<String, String>,
) -> Result<String, String> {
    ToolRegistry::builtin().execute(spec, connector, request, prior_outputs)
}

fn execute_builtin_connector(
    spec: &GoalSpec,
    id: &str,
    request: &str,
    prior_outputs: &BTreeMap<String, String>,
) -> Result<String, String> {
    let req = request.trim();
    match id {
        "files" => {
            if let Some(path) = req.strip_prefix("read:") {
                execute_action(spec, &Action::ReadFile { path: path.trim().into() }, prior_outputs)
            } else if let Some(query) = req.strip_prefix("research:") {
                execute_action(spec, &Action::Research { query: query.trim().into() }, prior_outputs)
            } else {
                Err("files connector requests are typed: read:<path> or research:<query>".into())
            }
        }
        "code" => {
            let argv: Vec<String> = req.strip_prefix("run:")
                .ok_or("code connector requests are typed: run:<argv...>")?
                .split_whitespace().map(str::to_string).collect();
            execute_action(spec, &Action::RunCommand { argv }, prior_outputs)
        }
        "http" => {
            let url = req.strip_prefix("get:").unwrap_or(req).trim();
            execute_action(spec, &Action::HttpGet { url: url.into() }, prior_outputs)
        }
        "media" => {
            let path = req.strip_prefix("inspect:").unwrap_or(req).trim();
            execute_action(spec, &Action::MediaInspect { path: path.into() }, prior_outputs)
        }
        "github" => {
            // Local-safe partial adapter: fixed read-only git argv.
            let argv: Vec<&str> = match req {
                "status" => vec!["git", "status", "--porcelain=v1", "--branch"],
                "log" => vec!["git", "log", "--oneline", "-5"],
                "branch" => vec!["git", "branch", "--show-current"],
                "diff-stat" => vec!["git", "diff", "--stat"],
                _ => return Err(format!(
                    "github connector unavailable for {req:?}: {}",
                    builtin_descriptor("github").limit
                )),
            };
            if !spec.workspace.join(".git").exists() {
                return Err("github local adapter: workspace is not a git repository".into());
            }
            run_command(spec, &argv.iter().map(|s| s.to_string()).collect::<Vec<_>>())
        }
        "model" => Err(
            "model connector is judgement-only through GoalBrain/gateway interfaces, not free text".into(),
        ),
        other => Err(format!(
            "connector {other} unavailable: {}",
            builtin_descriptor(other).limit
        )),
    }
}

// ---------------------------------------------------------------- plan

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SideEffect {
    ReadOnly,
    LocalWrite,
    LocalCommand,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Action {
    /// Bounded keyword research over workspace files, with citations.
    Research { query: String },
    ReadFile { path: String },
    WriteFile { path: String, content: String },
    /// Direct argv execution, allowlisted program, workspace cwd.
    RunCommand { argv: Vec<String> },
    /// Fail the node unless `text` satisfies every criterion.
    VerifyText { text: String, criteria: Vec<String> },
    /// Route to a named connector; unavailable ones fail closed.
    Connector { connector: String, request: String },
    /// Localhost-only plain HTTP GET (the http local adapter).
    HttpGet { url: String },
    /// Local media header inspection (the media adapter).
    MediaInspect { path: String },
    /// A free-form clause. The deterministic local interpreter maps
    /// the patterns it honestly can (write/read/test/search/verify)
    /// to typed actions; anything else fails closed as
    /// needs-model and replans to evidence.
    Task { instruction: String },
    /// Summarize prior outputs against an instruction (planner /
    /// reporter role; deterministic, no invented prose).
    Summarize { instruction: String },
    /// An explicit note node (degradation/recovery marker).
    Note { text: String },
    Report,
}

impl Action {
    pub fn side_effect(&self) -> SideEffect {
        match self {
            Action::Research { .. } | Action::ReadFile { .. } | Action::VerifyText { .. }
            | Action::Report | Action::HttpGet { .. } | Action::MediaInspect { .. }
            | Action::Summarize { .. } | Action::Note { .. } => SideEffect::ReadOnly,
            Action::WriteFile { .. } => SideEffect::LocalWrite,
            Action::RunCommand { .. } | Action::Connector { .. } | Action::Task { .. } => {
                SideEffect::LocalCommand
            }
        }
    }
    pub fn connector_id(&self) -> &'static str {
        match self {
            Action::Research { .. } | Action::ReadFile { .. } | Action::WriteFile { .. } => "files",
            Action::RunCommand { .. } => "code",
            Action::VerifyText { .. } | Action::Report | Action::Summarize { .. }
            | Action::Note { .. } | Action::Task { .. } => "model",
            Action::HttpGet { .. } => "http",
            Action::MediaInspect { .. } => "media",
            Action::Connector { .. } => "external",
        }
    }
    /// Deterministic role assignment for parallel subagents.
    pub fn default_role(&self) -> AgentRole {
        match self {
            Action::Research { .. } | Action::ReadFile { .. } | Action::MediaInspect { .. }
            | Action::HttpGet { .. } => AgentRole::Researcher,
            Action::WriteFile { .. } | Action::RunCommand { .. } => AgentRole::Coder,
            Action::VerifyText { .. } => AgentRole::Verifier,
            Action::Summarize { .. } | Action::Report => AgentRole::Planner,
            Action::Connector { .. } | Action::Task { .. } | Action::Note { .. } => {
                AgentRole::Actor
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PlanNode {
    pub id: String,
    pub title: String,
    pub depends_on: Vec<String>,
    pub action: Action,
    #[serde(default)]
    pub role: Option<AgentRole>,
}

impl PlanNode {
    pub fn new(id: &str, title: &str, depends_on: Vec<String>, action: Action) -> Self {
        let role = Some(action.default_role());
        Self { id: id.into(), title: title.into(), depends_on, action, role }
    }
    pub fn with_role(mut self, role: AgentRole) -> Self {
        self.role = Some(role);
        self
    }
    pub fn role(&self) -> AgentRole {
        self.role.unwrap_or_else(|| self.action.default_role())
    }
}

// ---------------------------------------------------------------- wave 21: no false completion
//
// Discovery (wave21-agent) proved a code goal could "complete" on a
// research -> verify -> report plan with no edit node, no test node,
// no artifact and empty acceptance evidence while the bug and the
// failing test were untouched. The rules below close that class:
//   * a code-mutation objective always plans an edit node AND a
//     test node (canonical plan, free-form decomposition, and
//     brain plans alike);
//   * completion requires real evidence (changed diff / artifact /
//     test exit=0), checked by the acceptance gate in run_goal;
//   * when the deterministic core cannot make the edit, the edit
//     node fails closed and the goal is VerificationFailed with the
//     exact next step - never Completed on research alone.

fn objective_words(objective: &str) -> Vec<String> {
    objective.to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '.' && c != '_')
        .filter(|w| !w.is_empty())
        .map(|w| w.trim_matches('.').to_string())
        .filter(|w| !w.is_empty())
        .collect()
}

fn has_any_word(words: &[String], wanted: &[&str]) -> bool {
    words.iter().any(|w| wanted.contains(&w.as_str()))
}

/// File tokens named in the objective that look like code/test files.
pub fn named_code_files(objective: &str) -> Vec<String> {
    const EXTS: &[&str] = &[
        "py", "rs", "js", "ts", "tsx", "jsx", "go", "java", "c", "h",
        "cpp", "hpp", "cs", "rb", "php", "swift", "kt", "scala", "sh",
        "toml", "json", "yaml", "yml",
    ];
    let mut out: Vec<String> = Vec::new();
    for raw in objective.split_whitespace() {
        let tok = raw.trim_matches(|c| matches!(c, '`' | '"' | '\'' | ',' | ':' | ';' | '(' | ')'));
        if let Some((_, ext)) = tok.rsplit_once('.') {
            if EXTS.contains(&ext.to_lowercase().as_str())
                && tok.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '/' | '_' | '-'))
                && !out.iter().any(|p| p == tok)
            {
                out.push(tok.to_string());
            }
        }
    }
    out
}

/// The objective asks for a code change (not merely research about
/// code). Pure research/report phrasing ("research how to fix",
/// "explain the bug") is not a mutation.
pub fn is_code_mutation_objective(objective: &str) -> bool {
    let words = objective_words(objective);
    let lower = objective.to_lowercase();
    let research_only = has_any_word(&words, &["research", "explain", "describe",
        "investigate", "audit", "compare", "summarize", "summary"])
        && !has_any_word(&words, &["fix", "implement", "edit", "patch", "repair",
            "refactor", "change", "update", "modify", "rewrite"]);
    if research_only {
        return false;
    }
    let mutation = has_any_word(&words, &["fix", "implement", "edit", "patch",
        "repair", "refactor", "change", "update", "modify", "rewrite", "add",
        "remove", "create", "build", "write", "make"]);
    if !mutation {
        return false;
    }
    let code_noun = has_any_word(&words, &["code", "bug", "function", "module",
        "program", "app", "compile", "test", "tests", "script", "class",
        "method", "endpoint", "feature"])
        || !named_code_files(objective).is_empty()
        || lower.contains("cargo") || lower.contains("pytest");
    code_noun
}

/// A code mutation with a concrete target: a named code/test file,
/// or an explicit test-pass requirement. These goals require BOTH
/// a real diff and a real test pass before completion.
pub fn is_concrete_code_objective(objective: &str) -> bool {
    is_code_mutation_objective(objective)
        && (!named_code_files(objective).is_empty()
            || objective.to_lowercase().contains("test pass")
            || objective.to_lowercase().contains("tests pass"))
}

/// Video-creation objective (creation verb + video noun), mirroring
/// the CLI detection so direct run_goal callers get the same plan.
pub fn is_video_creation_objective(objective: &str) -> bool {
    let words = objective_words(objective);
    has_any_word(&words, &["video", "clip", "movie", "reel", "mp4"])
        && has_any_word(&words, &["make", "create", "produce", "render",
            "generate", "build", "edit"])
}

/// The objective requires something to actually be done/produced,
/// not only read about: code mutation, video creation, or an
/// explicit file/deliverable creation. Research-only goals may
/// complete on cited research evidence.
pub fn objective_requires_execution(objective: &str) -> bool {
    if is_code_mutation_objective(objective) || is_video_creation_objective(objective) {
        return true;
    }
    let words = objective_words(objective);
    let create = has_any_word(&words, &["create", "write", "build", "make",
        "generate", "produce", "save", "edit", "fix", "implement"]);
    let deliverable = has_any_word(&words, &["file", "document", "report",
        "video", "image", "script", "app", "program", "database", "table"])
        || !named_code_files(objective).is_empty()
        || objective.split_whitespace().any(|t| {
            let t = t.trim_matches(|c| matches!(c, '`' | '"' | '\'' | ','));
            t.contains('.') && t.len() >= 5
                && t.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '/' | '_' | '-'))
        });
    create && deliverable
}

/// Detect the project's real test command from the workspace.
/// `None` means no test runner was found - the test node then
/// fails honestly instead of inventing a pass.
pub fn detect_test_argv(workspace: &Path, objective: &str) -> Option<Vec<String>> {
    if workspace.join("Cargo.toml").is_file() {
        return Some(vec!["cargo".into(), "test".into()]);
    }
    // A test file named in the objective wins.
    for named in named_code_files(objective) {
        let base = named.rsplit('/').next().unwrap_or(&named);
        if (base.starts_with("test_") || base.ends_with("_test.py"))
            && workspace.join(&named).is_file()
        {
            return Some(vec!["python3".into(), named]);
        }
    }
    let is_py_test = |name: &str| {
        name.ends_with(".py") && (name.starts_with("test_") || name.ends_with("_test.py"))
    };
    let mut root_tests: Vec<String> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(workspace) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if is_py_test(&name) && entry.path().is_file() {
                root_tests.push(name);
            }
        }
    }
    root_tests.sort();
    if root_tests.len() == 1 {
        return Some(vec!["python3".into(), root_tests.remove(0)]);
    }
    if !root_tests.is_empty() {
        return Some(vec!["python3".into(), "-m".into(), "unittest".into(),
                         "discover".into(), "-p".into(), "test_*.py".into()]);
    }
    let tests_dir = workspace.join("tests");
    if tests_dir.is_dir() {
        let has_py = std::fs::read_dir(&tests_dir).map(|entries| {
            entries.flatten().any(|e| {
                is_py_test(&e.file_name().to_string_lossy()) && e.path().is_file()
            })
        }).unwrap_or(false);
        if has_py {
            return Some(vec!["python3".into(), "-m".into(), "unittest".into(),
                             "discover".into(), "-s".into(), "tests".into()]);
        }
        if workspace.join("package.json").is_file() {
            return Some(vec!["node".into(), "--test".into(), "tests".into()]);
        }
    }
    None
}

/// The mandatory edit + test implementation nodes for a code goal.
/// The edit node is a typed task the deterministic interpreter maps
/// to a real file write when it honestly can (see
/// `deterministic_code_repair`); otherwise it fails closed as
/// needs-model and the acceptance gate blocks completion.
pub fn code_implementation_nodes(spec: &GoalSpec) -> Vec<PlanNode> {
    let edit = PlanNode::new(
        "edit_code",
        "Edit the code to satisfy the goal (real diff required)",
        vec![],
        Action::Task { instruction: format!("code-edit: {}", spec.objective) },
    ).with_role(AgentRole::Coder);
    let test_action = match detect_test_argv(&spec.workspace, &spec.objective) {
        Some(argv) => Action::RunCommand { argv },
        None => Action::Task {
            instruction: format!("code-test: run the project tests for: {}", spec.objective),
        },
    };
    let test = PlanNode::new(
        "test_code",
        "Run the project tests (real exit=0 required)",
        vec!["edit_code".into()],
        test_action,
    ).with_role(AgentRole::Validator);
    vec![edit, test]
}

fn node_is_edit_like(node: &PlanNode) -> bool {
    match &node.action {
        Action::WriteFile { .. } => true,
        Action::Task { instruction } => {
            let lower = instruction.to_lowercase();
            ["code-edit", "fix", "edit", "implement", "patch", "repair",
             "refactor", "write", "create"].iter().any(|w| lower.contains(w))
        }
        _ => false,
    }
}

fn node_is_test_like(node: &PlanNode) -> bool {
    match &node.action {
        Action::RunCommand { argv } => argv.iter().any(|a| {
            let a = a.to_lowercase();
            a.contains("test") || a.contains("pytest") || a.contains("unittest")
        }),
        Action::Task { instruction } => {
            let lower = instruction.to_lowercase();
            // NB: "test passes" inside an edit clause/objective is
            // a requirement, not a test node.
            lower.contains("code-test") || lower.contains("run tests")
                || lower.contains("run the tests")
        }
        _ => false,
    }
}

/// Deterministic video brief: a real title (never a truncated
/// narration fragment), a hook-first script outline with timed
/// beats and a call to action, and a music direction. This is
/// structural direction for the media pipeline / a connected
/// model; it invents no facts about the topic - factual claims
/// still need research notes or a supplied script, and the brief
/// says so in its own text.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VideoBrief {
    pub title: String,
    pub topic: String,
    pub hook: String,
    /// Timed narration beats (hook, three beats, close/CTA).
    pub script_lines: Vec<String>,
    pub music_mood: String,
    pub music_tempo_bpm: u32,
    pub music_direction: String,
}

impl VideoBrief {
    /// Plain-text block embedded in the produce_video instruction
    /// so the media pipeline receives title/script/music direction
    /// instead of only the raw objective.
    pub fn to_instruction_block(&self) -> String {
        let mut out = format!(
            "video-brief title={:?} topic={:?}\nscript:\n",
            self.title, self.topic);
        for line in &self.script_lines {
            out.push_str(&format!("- {line}\n"));
        }
        out.push_str(&format!(
            "music: mood={} tempo_bpm={} direction={}\n\
             honesty: structural brief only; factual claims need research notes or a supplied script",
            self.music_mood, self.music_tempo_bpm, self.music_direction));
        out
    }
}

/// Extract the topic from a video objective: strip the creation
/// verb and medium words, keep what the video is about.
pub fn video_topic(objective: &str) -> String {
    let lower = objective.to_lowercase();
    let mut text = lower.trim().trim_end_matches('.').to_string();
    for marker in ["video about ", "video on ", "video for ", "clip about ",
                   "reel about ", "movie about ", "about "] {
        if let Some(i) = text.find(marker) {
            text = text[i + marker.len()..].to_string();
            break;
        }
    }
    // "…video ad for a Kabul bakery opening": the topic follows
    // "for" when what precedes it is medium/format language.
    if let Some(i) = text.rfind(" for ") {
        let head = &text[..i];
        if ["video", "clip", "reel", "movie", "ad", "promo"]
            .iter().any(|w| head.contains(w))
        {
            text = text[i + 5..].to_string();
        }
    }
    const STRIP: &[&str] = &[
        "make", "create", "produce", "render", "generate", "build", "edit",
        "a", "an", "the", "short", "new", "video", "clip", "reel", "movie",
        "please", "for", "me", "us", "second", "seconds", "minute", "minutes",
        "vertical", "horizontal", "ad", "advertisement", "promo", "promotional",
    ];
    let words: Vec<&str> = text.split_whitespace()
        .map(|w| w.trim_matches(|c| matches!(c, ',' | '.' | '"' | '\'')))
        .filter(|w| !w.is_empty())
        .collect();
    let mut start = 0;
    while start < words.len()
        && (STRIP.contains(&words[start])
            || words[start].chars().all(|c| c.is_ascii_digit())
            || (words[start].ends_with('s')
                && words[start][..words[start].len() - 1]
                    .chars().all(|c| c.is_ascii_digit())
                && words[start].len() > 1))
    {
        start += 1;
    }
    let topic = words[start..].join(" ");
    if topic.is_empty() { "this topic".to_string() } else { topic }
}

/// A clean, complete title: title-cased topic, capped at a word
/// boundary, never ending on a dangling article/preposition (the
/// wave21 discovery title was the truncated fragment
/// "Welcome! Today we look at a").
pub fn video_title(objective: &str) -> String {
    let topic = video_topic(objective);
    const DANGLING: &[&str] = &["a", "an", "the", "and", "of", "to", "for",
        "with", "in", "on", "at", "by"];
    let mut picked: Vec<String> = Vec::new();
    let mut len = 0usize;
    for word in topic.split_whitespace() {
        if picked.len() >= 8 || len + word.len() + 1 > 60 {
            break;
        }
        len += word.len() + 1;
        let mut chars = word.chars();
        let titled = match chars.next() {
            Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
            None => String::new(),
        };
        picked.push(titled);
    }
    while picked.len() > 1
        && DANGLING.contains(&picked.last().unwrap().to_lowercase().as_str())
    {
        picked.pop();
    }
    if picked.is_empty() {
        "New Video".to_string()
    } else {
        picked.join(" ")
    }
}

/// Build the full brief for a video objective.
pub fn video_brief(objective: &str) -> VideoBrief {
    let topic = video_topic(objective);
    let title = video_title(objective);
    let lower = objective.to_lowercase();
    let (mood, tempo, direction) = if ["bakery", "food", "cooking", "recipe",
        "restaurant", "cafe", "bread", "kitchen"].iter().any(|w| lower.contains(w)) {
        ("warm acoustic", 92,
         "generated/royalty-free warm acoustic bed, ducked -12 dB under narration, gentle fade in/out")
    } else if ["tech", "app", "software", "code", "ai", "gadget", "phone"]
        .iter().any(|w| lower.contains(w)) {
        ("modern electronic", 112,
         "generated/royalty-free electronic pulse, ducked -14 dB under narration, no drop over speech")
    } else if ["news", "report", "documentary", "history"].iter().any(|w| lower.contains(w)) {
        ("neutral piano", 80,
         "generated/royalty-free neutral piano bed, ducked -14 dB under narration, restrained")
    } else if ["sport", "fitness", "workout", "race"].iter().any(|w| lower.contains(w)) {
        ("energetic pop", 124,
         "generated/royalty-free energetic bed, ducked -12 dB under narration, lift at the close")
    } else if ["travel", "city", "kabul", "afghanistan", "market", "street"]
        .iter().any(|w| lower.contains(w)) {
        ("bright folk", 100,
         "generated/royalty-free bright folk bed, ducked -12 dB under narration, warm close")
    } else {
        ("uplifting instrumental", 104,
         "generated/royalty-free instrumental bed, ducked -12 dB under narration, fade in/out")
    };
    let hook = format!("What makes {topic} worth a closer look?");
    let script_lines = vec![
        format!("[0-3s hook] {hook}"),
        format!("[3-7s] Here is {topic} up close - watch the details most people miss."),
        format!("[7-11s] The part that matters: how {topic} actually works, step by step."),
        "[11-14s] One concrete example, shown on screen, so you can judge it yourself.".to_string(),
        format!("[14-15s close] That is {topic}. Follow for the next one, and tell us what to cover next."),
    ];
    VideoBrief {
        title,
        topic,
        hook,
        script_lines,
        music_mood: mood.to_string(),
        music_tempo_bpm: tempo,
        music_direction: direction.to_string(),
    }
}

/// The canonical 0-to-100 shape: research first, the caller's
/// implementation nodes in the middle (parallel where their
/// dependencies allow), verification, then report. Implementation
/// nodes with no declared dependencies are rewired onto research,
/// so nothing is built before the workspace has been read.
///
/// Wave 21: with no caller implementation, a code-mutation goal
/// gets the mandatory edit+test nodes and a video goal gets the
/// produce_video node - a research/verify/report-only plan can no
/// longer be handed to an execution goal. A concrete code goal
/// with caller nodes missing an edit or a test node gets the
/// missing half appended.
pub fn canonical_plan(spec: &GoalSpec, implementation: Vec<PlanNode>) -> Vec<PlanNode> {
    let mut implementation = implementation;
    if implementation.is_empty() && is_code_mutation_objective(&spec.objective) {
        implementation = code_implementation_nodes(spec);
    } else if implementation.is_empty() && is_video_creation_objective(&spec.objective) {
        let brief = video_brief(&spec.objective);
        implementation = vec![PlanNode::new(
            "produce_video",
            "Produce the video file with the native agent-video pipeline",
            vec![],
            Action::Task { instruction: format!(
                "produce video file for goal: {}\n{}",
                spec.objective, brief.to_instruction_block()) },
        )];
    } else if is_concrete_code_objective(&spec.objective) {
        let ids: Vec<String> = implementation.iter().map(|n| n.id.clone()).collect();
        if !implementation.iter().any(node_is_edit_like)
            && !ids.iter().any(|i| i == "edit_code")
        {
            let mut edit = code_implementation_nodes(spec).remove(0);
            edit.depends_on = ids.clone();
            implementation.push(edit);
        }
        if !implementation.iter().any(node_is_test_like)
            && !implementation.iter().any(|n| n.id == "test_code")
        {
            let deps: Vec<String> = implementation.iter().map(|n| n.id.clone()).collect();
            let test_action = match detect_test_argv(&spec.workspace, &spec.objective) {
                Some(argv) => Action::RunCommand { argv },
                None => Action::Task { instruction: format!(
                    "code-test: run the project tests for: {}", spec.objective) },
            };
            implementation.push(PlanNode::new(
                "test_code", "Run the project tests (real exit=0 required)",
                deps, test_action).with_role(AgentRole::Validator));
        }
    }
    let mut nodes = vec![PlanNode::new(
        "research", "Research the workspace for this goal", vec![],
        Action::Research { query: spec.objective.clone() },
    )];
    let mut impl_ids = Vec::new();
    for mut node in implementation {
        if node.depends_on.is_empty() {
            node.depends_on.push("research".into());
        }
        impl_ids.push(node.id.clone());
        nodes.push(node);
    }
    let verify_deps = if impl_ids.is_empty() { vec!["research".into()] } else { impl_ids };
    nodes.push(PlanNode::new(
        "verify", "Verify acceptance criteria", verify_deps,
        Action::VerifyText { text: String::new(), criteria: vec!["non_empty".into()] },
    ).with_role(AgentRole::Verifier));
    nodes.push(PlanNode::new(
        "report", "Report proven and unproven", vec!["verify".into()], Action::Report,
    ));
    nodes
}

/// Validate a plan DAG and return topological levels (nodes in one
/// level are independent and run as parallel subagents).
pub fn plan_levels(nodes: &[PlanNode]) -> Result<Vec<Vec<String>>, String> {
    if nodes.is_empty() {
        return Err("plan has no nodes".into());
    }
    if nodes.len() > MAX_PLAN_NODES {
        return Err(format!("plan exceeds {MAX_PLAN_NODES} nodes"));
    }
    let mut ids = HashSet::new();
    for n in nodes {
        if n.id.trim().is_empty() || !ids.insert(n.id.as_str()) {
            return Err(format!("duplicate or empty node id: {:?}", n.id));
        }
        if n.depends_on.iter().any(|d| d == &n.id) {
            return Err(format!("node {} depends on itself", n.id));
        }
    }
    for n in nodes {
        for dep in &n.depends_on {
            if !ids.contains(dep.as_str()) {
                return Err(format!("node {} depends on unknown node {dep}", n.id));
            }
        }
    }
    let mut done: HashSet<String> = HashSet::new();
    let mut levels = Vec::new();
    loop {
        let level: Vec<String> = nodes
            .iter()
            .filter(|n| !done.contains(&n.id) && n.depends_on.iter().all(|d| done.contains(d)))
            .map(|n| n.id.clone())
            .collect();
        if level.is_empty() {
            if done.len() == nodes.len() {
                return Ok(levels);
            }
            return Err("plan contains a dependency cycle".into());
        }
        for id in &level {
            done.insert(id.clone());
        }
        levels.push(level);
    }
}

// ---------------------------------------------------------------- decomposition + brain interface

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Decomposition {
    pub nodes: Vec<PlanNode>,
    /// Who produced this plan, stated honestly.
    pub source: String,
    pub assumptions: Vec<String>,
    /// Clarifying questions for the user; work that is safe to
    /// start (research) does not wait for the answers.
    pub questions: Vec<String>,
    pub rationale: String,
}

/// Optional brain/model interface. The trained native brain or a
/// connected model implements this; the deterministic core works
/// without it. Brain plans are validated exactly like caller
/// plans and remain approval/budget/sensitive gated.
pub trait GoalBrain: Send + Sync {
    fn name(&self) -> &str;
    fn decompose(&self, objective: &str, constraints: &[String])
        -> Result<Vec<PlanNode>, String>;
    fn replan(&self, _node: &PlanNode, _error: &str)
        -> Result<Option<Vec<PlanNode>>, String> {
        Ok(None)
    }
}

/// The built-in deterministic brain: clause decomposition.
pub struct DeterministicBrain;

impl GoalBrain for DeterministicBrain {
    fn name(&self) -> &str { "own deterministic decomposer" }
    fn decompose(&self, objective: &str, constraints: &[String])
        -> Result<Vec<PlanNode>, String> {
        Ok(decompose_goal(objective, constraints).nodes)
    }
}

/// Adapt any closure (e.g. a gateway model call in the host lane)
/// to the brain interface.
pub struct ClosureBrain<F> {
    pub name: String,
    pub decompose_fn: F,
}

impl<F> GoalBrain for ClosureBrain<F>
where
    F: Fn(&str, &[String]) -> Result<Vec<PlanNode>, String> + Send + Sync,
{
    fn name(&self) -> &str { &self.name }
    fn decompose(&self, objective: &str, constraints: &[String])
        -> Result<Vec<PlanNode>, String> {
        (self.decompose_fn)(objective, constraints)
    }
}

fn split_clauses(objective: &str) -> Vec<String> {
    let mut clauses = Vec::new();
    for line in objective.lines() {
        for part in line.split(';') {
            for piece in part.split(" then ") {
                let piece = piece.trim().trim_start_matches(|c: char| {
                    c.is_ascii_digit() || matches!(c, '.' | ')' | '-' | ' ')
                }).trim().trim_end_matches('.').trim();
                if piece.chars().count() >= 4 {
                    clauses.push(piece.to_string());
                }
            }
        }
    }
    if clauses.is_empty() {
        clauses.push(objective.trim().to_string());
    }
    clauses.truncate(24);
    clauses
}

fn clause_role(clause: &str) -> AgentRole {
    let lower = clause.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| lower.contains(w));
    if has(&["research", "search", "find", "investigate", "audit", "compare"]) {
        AgentRole::Researcher
    } else if has(&["verify", "validate", "check", "acceptance"]) {
        AgentRole::Validator
    } else if has(&["code", "implement", "fix", "build", "write", "create", "test"]) {
        AgentRole::Coder
    } else {
        AgentRole::Actor
    }
}

/// Free-form goal decomposition, deterministic: research ->
/// planner summary -> one parallel role node per clause ->
/// verifier -> report. Clauses become [`Action::Task`] nodes; the
/// local interpreter executes the patterns it can and fails the
/// rest closed as needs-model (then replans to evidence).
pub fn decompose_goal(objective: &str, constraints: &[String]) -> Decomposition {
    let clauses = split_clauses(objective);
    let mut nodes = vec![
        PlanNode::new("research", "Research the workspace for this goal", vec![],
            Action::Research { query: objective.to_string() }),
        PlanNode::new("plan", "Planner: confirm decomposition against research",
            vec!["research".into()],
            Action::Summarize { instruction: format!(
                "objective={objective} clauses={} constraints={}",
                clauses.len(), constraints.join("; ")) })
            .with_role(AgentRole::Planner),
    ];
    let mut clause_ids = Vec::new();
    for (i, clause) in clauses.iter().enumerate() {
        let id = format!("step-{}", i + 1);
        clause_ids.push(id.clone());
        nodes.push(PlanNode::new(&id, clause, vec!["plan".into()],
            Action::Task { instruction: clause.clone() }).with_role(clause_role(clause)));
    }
    // Wave 21: a code-mutation goal must plan a test node after the
    // edit clause(s); verification over research text is not a test.
    if is_code_mutation_objective(objective)
        && !nodes.iter().any(node_is_test_like)
    {
        nodes.push(PlanNode::new(
            "test_code", "Run the project tests (real exit=0 required)",
            clause_ids.clone(),
            Action::Task { instruction: format!(
                "code-test: run the project tests for: {objective}") })
            .with_role(AgentRole::Validator));
        clause_ids.push("test_code".into());
    }
    nodes.push(PlanNode::new("verify", "Verify acceptance criteria", clause_ids,
        Action::VerifyText { text: String::new(), criteria: vec!["non_empty".into()] })
        .with_role(AgentRole::Verifier));
    nodes.push(PlanNode::new("report", "Report proven and unproven",
        vec!["verify".into()], Action::Report));
    let mut questions = Vec::new();
    if objective.split_whitespace().count() < 5 {
        questions.push("objective is very short: what does done look like?".into());
    }
    Decomposition {
        nodes,
        source: "own deterministic decomposer; no model used".into(),
        assumptions: vec![
            "all effects stay inside the workspace".into(),
            "side effects need approval unless policy allows local work".into(),
            "clauses the local interpreter cannot map need a connected model or typed actions".into(),
        ],
        questions,
        rationale: format!("{} clause(s) became parallel role nodes after research+plan",
                           clauses.len()),
    }
}

/// Decompose with an optional brain. A brain plan is validated
/// (DAG, node cap), completed with verify/report if it lacks
/// them, and rejected to the deterministic plan - with the reason
/// recorded - if it is invalid. The brain never bypasses gates.
pub fn decompose_with_brain(
    objective: &str,
    constraints: &[String],
    brain: Option<&dyn GoalBrain>,
) -> Decomposition {
    let Some(brain) = brain else {
        return decompose_goal(objective, constraints);
    };
    match brain.decompose(objective, constraints) {
        Ok(mut nodes) => {
            for node in &mut nodes {
                if node.role.is_none() {
                    node.role = Some(node.action.default_role());
                }
            }
            // Wave 21: a brain plan for a concrete code goal that
            // lacks an edit or a test node is completed with the
            // missing half; it may not complete on research alone.
            if is_concrete_code_objective(objective) {
                let leaves = |nodes: &[PlanNode]| -> Vec<String> {
                    let depended: HashSet<&str> = nodes.iter()
                        .flat_map(|n| n.depends_on.iter().map(String::as_str))
                        .collect();
                    nodes.iter()
                        .filter(|n| !depended.contains(n.id.as_str())
                            && n.id != "verify" && n.id != "report")
                        .map(|n| n.id.clone()).collect()
                };
                if !nodes.iter().any(node_is_edit_like)
                    && !nodes.iter().any(|n| n.id == "edit_code")
                {
                    let deps = leaves(&nodes);
                    nodes.push(PlanNode::new(
                        "edit_code",
                        "Edit the code to satisfy the goal (real diff required)",
                        deps,
                        Action::Task { instruction: format!("code-edit: {objective}") })
                        .with_role(AgentRole::Coder));
                }
                if !nodes.iter().any(node_is_test_like)
                    && !nodes.iter().any(|n| n.id == "test_code")
                {
                    let deps = leaves(&nodes);
                    nodes.push(PlanNode::new(
                        "test_code",
                        "Run the project tests (real exit=0 required)",
                        deps,
                        Action::Task { instruction: format!(
                            "code-test: run the project tests for: {objective}") })
                        .with_role(AgentRole::Validator));
                }
                // The verifier must wait for the test node.
                if nodes.iter().any(|n| n.id == "test_code") {
                    for node in &mut nodes {
                        if node.id == "verify"
                            && !node.depends_on.iter().any(|d| d == "test_code")
                        {
                            node.depends_on.push("test_code".into());
                        }
                    }
                }
            }
            // Ensure a verifier + report tail exists.
            if !nodes.iter().any(|n| n.id == "verify") {
                let depended: HashSet<&str> = nodes.iter()
                    .flat_map(|n| n.depends_on.iter().map(String::as_str)).collect();
                let leaves: Vec<String> = nodes.iter()
                    .filter(|n| !depended.contains(n.id.as_str()))
                    .map(|n| n.id.clone()).collect();
                nodes.push(PlanNode::new("verify", "Verify acceptance criteria", leaves,
                    Action::VerifyText { text: String::new(),
                        criteria: vec!["non_empty".into()] })
                    .with_role(AgentRole::Verifier));
            }
            if !nodes.iter().any(|n| n.id == "report") {
                nodes.push(PlanNode::new("report", "Report proven and unproven",
                    vec!["verify".into()], Action::Report));
            }
            match plan_levels(&nodes) {
                Ok(_) => Decomposition {
                    nodes,
                    source: format!("brain/model interface: {}", brain.name()),
                    assumptions: vec![
                        "brain plan validated as a DAG; approvals/budgets still apply".into(),
                    ],
                    questions: Vec::new(),
                    rationale: "brain supplied the decomposition".into(),
                },
                Err(e) => {
                    let mut fallback = decompose_goal(objective, constraints);
                    fallback.source = format!(
                        "deterministic fallback (brain {} plan rejected: {e})", brain.name());
                    fallback
                }
            }
        }
        Err(e) => {
            let mut fallback = decompose_goal(objective, constraints);
            fallback.source = format!(
                "deterministic fallback (brain {} unavailable: {e})", brain.name());
            fallback
        }
    }
}

/// Replanning on failure: a bounded, honest alternative for a
/// failed node, or `None` when the failure is real (verification)
/// and must stand. Degradations produce evidence + an explicit
/// degraded note; they never claim the original action succeeded.
pub fn replan_on_failure(node: &PlanNode, error: &str) -> Option<Vec<PlanNode>> {
    let deps = node.depends_on.clone();
    let rid = format!("{}-replan", node.id);
    let degraded = |query: String, note: String| {
        vec![
            PlanNode::new(&rid, "Replan: gather evidence", deps.clone(),
                Action::Research { query }),
            PlanNode::new(&format!("{rid}-note"), "Replan: degraded outcome",
                vec![rid.clone()], Action::Note { text: note }),
        ]
    };
    match &node.action {
        Action::VerifyText { .. } => None,
        Action::ReadFile { path } => Some(degraded(
            path.clone(),
            format!("degraded: could not read {path} ({error}); research evidence gathered instead"),
        )),
        Action::WriteFile { path, content } => {
            let p = Path::new(path);
            let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("output");
            let ext = p.extension().and_then(|s| s.to_str());
            let alt = match (p.parent().and_then(|d| d.to_str()).filter(|d| !d.is_empty()), ext) {
                (Some(dir), Some(ext)) => format!("{dir}/{stem}.recovered.{ext}"),
                (None, Some(ext)) => format!("{stem}.recovered.{ext}"),
                (Some(dir), None) => format!("{dir}/{stem}.recovered"),
                (None, None) => format!("{stem}.recovered"),
            };
            if alt == *path {
                return None;
            }
            Some(vec![PlanNode::new(&rid, "Replan: write to recovered path", deps,
                Action::WriteFile { path: alt, content: content.clone() })])
        }
        Action::RunCommand { argv } => Some(degraded(
            argv.join(" "),
            format!("degraded: command {} failed ({error}); diagnostics evidence gathered, \
                     acceptance criteria still decide completion", argv.join(" ")),
        )),
        Action::Connector { connector, request } => Some(degraded(
            request.clone(),
            format!("degraded: connector {connector} unavailable ({error}); \
                     local research only, connector outcome unproven"),
        )),
        Action::Task { instruction } => Some(degraded(
            instruction.clone(),
            format!("degraded: clause needs a connected model or typed action ({error}); \
                     research evidence gathered, clause itself unproven"),
        )),
        Action::HttpGet { url } => Some(degraded(
            url.clone(),
            format!("degraded: http get {url} failed ({error}); no remote fetch attempted"),
        )),
        _ => None,
    }
}

// ---------------------------------------------------------------- research evidence

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Citation {
    pub path: String,
    pub line: usize,
    pub excerpt: String,
}

/// One ranked piece of research evidence with an exact locator.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Evidence {
    pub id: String,
    pub kind: String,
    pub source: String,
    pub locator: String,
    pub excerpt: String,
    pub score: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct ResearchResult {
    pub files_scanned: usize,
    pub citations: Vec<Citation>,
    #[serde(default)]
    pub evidence: Vec<Evidence>,
    /// Credential-looking files seen and deliberately not read.
    #[serde(default)]
    pub skipped_sensitive: usize,
}

fn keywords(query: &str) -> Vec<String> {
    const STOP: &[&str] = &["the", "and", "for", "with", "this", "that", "from", "into", "goal", "please"];
    let mut seen = HashSet::new();
    query
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 3 && !STOP.contains(w) && seen.insert(w.to_string()))
        .map(str::to_string)
        .take(24)
        .collect()
}

fn is_sensitive_path(path: &str) -> bool {
    let lower = path.to_lowercase().replace('\\', "/");
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    name == ".env" || name.starts_with(".env.")
        || name.ends_with(".pem") || name.ends_with(".key")
        || name.starts_with("id_rsa") || name.starts_with("id_ed25519")
        || lower.contains("/.ssh/") || lower.contains("/.aws/")
        || name.contains("credentials") || name.contains("secret")
}

/// Bounded local research: scan workspace text files (skipping
/// `.git`, `target`, `node_modules`, credential files, and any
/// symlink escaping the workspace), cite exact file/line hits,
/// rank evidence by keyword coverage, redact secrets from
/// excerpts. This is evidence, not prose.
pub fn research_files(workspace: &Path, query: &str) -> ResearchResult {
    let keys = keywords(query);
    let canonical_ws = workspace.canonicalize().unwrap_or_else(|_| workspace.to_path_buf());
    let mut scored: Vec<(usize, Citation)> = Vec::new();
    let mut scanned = 0usize;
    let mut skipped_sensitive = 0usize;
    let mut stack = vec![workspace.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if scanned >= MAX_RESEARCH_FILES {
            break;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for path in paths {
            if scanned >= MAX_RESEARCH_FILES {
                break;
            }
            // Never follow a symlink out of the workspace.
            if path.symlink_metadata().is_ok_and(|m| m.file_type().is_symlink()) {
                match path.canonicalize() {
                    Ok(real) if real.starts_with(&canonical_ws) => {}
                    _ => continue,
                }
            }
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if path.is_dir() {
                if !matches!(name, ".git" | "target" | "node_modules" | ".unified") {
                    stack.push(path);
                }
                continue;
            }
            let rel = path.strip_prefix(workspace).unwrap_or(&path)
                .to_string_lossy().into_owned();
            if is_sensitive_path(&rel) {
                skipped_sensitive += 1;
                continue;
            }
            let Ok(meta) = path.metadata() else { continue };
            if meta.len() > MAX_RESEARCH_FILE_BYTES {
                continue;
            }
            let Ok(content) = std::fs::read_to_string(&path) else { continue };
            scanned += 1;
            if keys.is_empty() {
                continue;
            }
            for (i, line) in content.lines().enumerate() {
                let lower = line.to_lowercase();
                let score = keys.iter().filter(|k| lower.contains(k.as_str())).count();
                if score > 0 {
                    scored.push((score, Citation {
                        path: rel.clone(),
                        line: i + 1,
                        excerpt: redact_secrets(line.trim()).chars().take(200).collect(),
                    }));
                }
            }
        }
    }
    // Rank by coverage, then stable file/line order; cap output.
    scored.sort_by(|a, b| b.0.cmp(&a.0)
        .then_with(|| a.1.path.cmp(&b.1.path)).then_with(|| a.1.line.cmp(&b.1.line)));
    scored.truncate(40);
    let evidence = scored.iter().enumerate().map(|(i, (score, c))| Evidence {
        id: format!("ev-{}", i + 1),
        kind: "file_line".into(),
        source: c.path.clone(),
        locator: format!("{}:{}", c.path, c.line),
        excerpt: c.excerpt.clone(),
        score: *score,
    }).collect();
    ResearchResult {
        files_scanned: scanned,
        citations: scored.into_iter().map(|(_, c)| c).collect(),
        evidence,
        skipped_sensitive,
    }
}

// ---------------------------------------------------------------- confinement (incl. Windows prefixes)

/// Resolve `rel` inside `workspace`, refusing every escape form:
/// absolute paths, `..`, root, **Windows drive/UNC prefixes**
/// (`C:evil`, `C:\evil`, `\\server\share` - `Component::Prefix`,
/// which `is_absolute()` alone misses for drive-relative paths),
/// backslash separators, and symlink escapes (the deepest existing
/// ancestor, and the target itself when it exists, must
/// canonicalize inside the canonical workspace).
fn confined_path(workspace: &Path, rel: &str) -> Result<PathBuf, String> {
    let bytes = rel.as_bytes();
    let drive_prefixed = bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic();
    if rel.trim().is_empty() || rel.contains('\\') || rel.contains('\0') || drive_prefixed {
        return Err(format!("path escapes the workspace: {rel:?}"));
    }
    let rel_path = Path::new(rel);
    if rel_path.is_absolute()
        || rel_path.components().any(|c| matches!(
            c, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
    {
        return Err(format!("path escapes the workspace: {rel:?}"));
    }
    let joined = workspace.join(rel_path);
    let canonical_ws = workspace.canonicalize()
        .map_err(|e| format!("workspace canonicalize: {e}"))?;
    // Symlink check on the deepest existing ancestor (and target).
    let mut probe: &Path = &joined;
    loop {
        if probe.exists() || probe.symlink_metadata().is_ok() {
            let real = probe.canonicalize()
                .map_err(|_| format!("path escapes the workspace: {rel:?}"))?;
            if !real.starts_with(&canonical_ws) {
                return Err(format!("path escapes the workspace via symlink: {rel:?}"));
            }
            break;
        }
        match probe.parent() {
            Some(parent) if parent != probe => probe = parent,
            _ => break,
        }
    }
    Ok(joined)
}

// ---------------------------------------------------------------- sensitive review

/// Why an action needs human review even under `AutoLocal`:
/// detected secrets, credential paths, personal-data shapes,
/// external/destructive intent. Empty means not sensitive.
pub fn sensitive_reasons(action: &Action) -> Vec<String> {
    let mut reasons = Vec::new();
    fn check_text(reasons: &mut Vec<String>, text: &str, what: &str) {
        if has_secret(text) {
            reasons.push(format!("{what} contains a detected secret"));
        }
        let lower = text.to_lowercase();
        if lower.contains('@') && lower.split('@').nth(1)
            .is_some_and(|d| d.contains('.') && d.len() > 3) {
            reasons.push(format!("{what} contains an email-like personal datum"));
        }
        let digits: usize = text.chars().filter(|c| c.is_ascii_digit()).count();
        let longest_digit_run = text.split(|c: char| !c.is_ascii_digit())
            .map(str::len).max().unwrap_or(0);
        if longest_digit_run >= 12 || (digits >= 13 && text.contains('-')) {
            reasons.push(format!("{what} contains a long numeric identifier"));
        }
        for word in ["delete all", "wipe", "drop table", "force push", "send to everyone"] {
            if lower.contains(word) {
                reasons.push(format!("{what} mentions destructive/external action: {word}"));
            }
        }
    }
    match action {
        Action::WriteFile { path, content } => {
            if is_sensitive_path(path) {
                reasons.push(format!("write target is a credential path: {path}"));
            }
            check_text(&mut reasons, content, "write content");
        }
        Action::ReadFile { path } | Action::MediaInspect { path } => {
            if is_sensitive_path(path) {
                reasons.push(format!("read target is a credential path: {path}"));
            }
        }
        Action::Task { instruction } => check_text(&mut reasons, instruction, "task instruction"),
        Action::Connector { connector, request } => {
            check_text(&mut reasons, request, "connector request");
            if matches!(connector.as_str(),
                        "browser" | "computer" | "telegram" | "news" | "scanner") {
                reasons.push(format!("connector {connector} is external"));
            }
            let lower = request.to_lowercase();
            if ["push", "publish", "release", "create issue", "pull request", "send"]
                .iter().any(|w| lower.contains(w)) {
                reasons.push("connector request is an external action".into());
            }
        }
        Action::RunCommand { argv } => {
            let joined = argv.join(" ");
            check_text(&mut reasons, &joined, "command");
        }
        Action::HttpGet { url } => {
            if !is_localhost_url(url) {
                reasons.push(format!("http target is not localhost: {url}"));
            }
        }
        _ => {}
    }
    reasons.sort();
    reasons.dedup();
    reasons
}

fn is_localhost_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else { return false };
    let hostport = rest.split('/').next().unwrap_or("");
    let host = if let Some(end) = hostport.find(']') {
        &hostport[..=end]
    } else {
        hostport.split(':').next().unwrap_or("")
    };
    matches!(host, "localhost" | "127.0.0.1" | "[::1]")
}

// ---------------------------------------------------------------- command execution

/// Validate a program reference. Bare allowlisted name (optional
/// `.exe`) or a confined existing workspace artifact by relative
/// path. Anything path-qualified outside the workspace - including
/// a lookalike `cargo` - is refused.
fn validate_program(spec: &GoalSpec, program: &str) -> Result<PathBuf, String> {
    if program.is_empty() || program.contains('\\') || program.contains('\0') {
        return Err(format!("program not allowlisted: {program:?}"));
    }
    let bytes = program.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        return Err(format!("program not allowlisted: {program:?}"));
    }
    if program.contains('/') {
        // Workspace artifact only, confined incl. symlinks.
        let full = confined_path(&spec.workspace, program)?;
        if full.is_file() {
            return Ok(full);
        }
        return Err(format!("program not allowlisted: {program:?}"));
    }
    let lower = program.to_lowercase();
    let base = lower.strip_suffix(".exe").unwrap_or(&lower);
    if base.contains('.') || !COMMAND_ALLOWLIST.contains(&base) {
        return Err(format!("program not allowlisted: {program}"));
    }
    Ok(PathBuf::from(program))
}

fn validate_command_args(spec: &GoalSpec, program_base: &str, args: &[String])
    -> Result<(), String> {
    // External/destructive subcommands are refused by token, so
    // flag-smuggling (`git -c x push`) cannot slip past a substring.
    let denied_tokens: &[&str] = match program_base {
        "git" => &["push", "fetch", "pull", "clone", "remote", "config",
                   "reset", "clean", "checkout", "switch", "rebase", "merge"],
        "cargo" => &["publish", "install", "add", "remove", "update", "login", "owner"],
        _ => &[],
    };
    for arg in args {
        let lower = arg.to_lowercase();
        if denied_tokens.contains(&lower.as_str()) {
            return Err(format!(
                "command refused: {program_base} {lower} is an external/destructive action"));
        }
        // No argument may reference outside the workspace: absolute
        // paths, drive prefixes, `..`, home, or URLs.
        let value = arg.split('=').nth(1).unwrap_or(arg);
        let vbytes = value.as_bytes();
        let drive = vbytes.len() >= 2 && vbytes[1] == b':' && vbytes[0].is_ascii_alphabetic();
        if value.starts_with('/') || value.starts_with('~') || value.contains('\\')
            || value.contains("://") || drive
            || Path::new(value).components()
                .any(|c| matches!(c, Component::ParentDir | Component::Prefix(_)))
        {
            return Err(format!("command argument escapes the workspace: {arg:?}"));
        }
    }
    // Interpreters run confined script files only: no inline code,
    // no stdin program, no module execution outside a small set.
    if matches!(program_base, "python3" | "python" | "node") {
        let mut script_seen = false;
        let mut iter = args.iter().peekable();
        while let Some(arg) = iter.next() {
            match arg.as_str() {
                "-c" | "-e" | "--eval" | "-p" | "--print" | "-" => {
                    return Err(format!(
                        "command refused: {program_base} {arg} (inline code) is not allowed"));
                }
                "-m" => {
                    let module = iter.next().map(String::as_str).unwrap_or("");
                    if !matches!(module, "pytest" | "unittest") {
                        return Err(format!(
                            "command refused: {program_base} -m {module} is not allowlisted"));
                    }
                    script_seen = true;
                }
                "-u" | "-B" | "--unbuffered" => {}
                other if other.starts_with('-') && !script_seen => {
                    return Err(format!(
                        "command refused: {program_base} flag {other} is not allowlisted"));
                }
                other => {
                    if !script_seen {
                        let full = confined_path(&spec.workspace, other)?;
                        if !full.is_file() {
                            return Err(format!("script not in workspace: {other}"));
                        }
                        script_seen = true;
                    }
                }
            }
        }
        if !script_seen {
            return Err(format!("command refused: {program_base} needs a workspace script"));
        }
    }
    Ok(())
}

fn run_command(spec: &GoalSpec, argv: &[String]) -> Result<String, String> {
    let Some(program) = argv.first() else {
        return Err("empty command".into());
    };
    let program_path = validate_program(spec, program)?;
    let base = program.rsplit('/').next().unwrap_or(program)
        .to_lowercase().trim_end_matches(".exe").to_string();
    validate_command_args(spec, &base, &argv[1..])?;
    let mut command = Command::new(&program_path);
    command
        .args(&argv[1..])
        .current_dir(&spec.workspace)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // Scrubbed environment: toolchain discovery vars only, no
        // inherited API keys/tokens reach a child process.
        .env_clear();
    for key in ["PATH", "HOME", "CARGO_HOME", "RUSTUP_HOME", "LANG",
                "SystemRoot", "WINDIR", "TEMP", "TMP", "PATHEXT"] {
        if let Ok(value) = std::env::var(key) {
            command.env(key, value);
        }
    }
    let mut child = command.spawn().map_err(|e| format!("spawn {base}: {e}"))?;
    let deadline = Instant::now() + spec.command_timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("command timed out after {:?}", spec.command_timeout));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => return Err(format!("wait {base}: {e}")),
        }
    }
    let out = child.wait_with_output().map_err(|e| format!("output {base}: {e}"))?;
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    let text: String = redact_secrets(&text).chars().take(MAX_COMMAND_OUTPUT_CHARS).collect();
    if out.status.success() {
        Ok(format!("exit=0\n{text}"))
    } else {
        Err(format!("exit={}\n{text}", out.status.code().unwrap_or(-1)))
    }
}

// ---------------------------------------------------------------- local adapters: http + media

fn http_get_localhost(url: &str) -> Result<String, String> {
    if url.starts_with("https://") {
        return Err("http adapter: TLS is not available in agent core; use the website/host lane".into());
    }
    if !is_localhost_url(url) {
        return Err(format!(
            "http adapter: only localhost is allowed locally, refused {url}"));
    }
    let rest = url.strip_prefix("http://").unwrap();
    if rest.contains('@') {
        return Err("http adapter: credentials in URL are refused".into());
    }
    let (hostport, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let (host, port) = if let Some(end) = hostport.find(']') {
        let port = hostport[end + 1..].strip_prefix(':')
            .and_then(|p| p.parse::<u16>().ok()).unwrap_or(80);
        (&hostport[1..end], port)
    } else if let Some((h, p)) = hostport.rsplit_once(':') {
        (h, p.parse::<u16>().map_err(|_| format!("http adapter: bad port in {url}"))?)
    } else {
        (hostport, 80)
    };
    let connect_host = if host == "localhost" { "127.0.0.1" } else { host };
    let addr: std::net::SocketAddr = format!("{connect_host}:{port}")
        .parse().map_err(|_| format!("http adapter: bad address {hostport}"))?;
    let mut stream = std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(3))
        .map_err(|e| format!("http connect {hostport}: {e}"))?;
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
    stream.set_write_timeout(Some(Duration::from_secs(5))).ok();
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {hostport}\r\nAccept: */*\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes())
        .map_err(|e| format!("http write: {e}"))?;
    let mut raw = Vec::new();
    stream.take(256 * 1024).read_to_end(&mut raw)
        .map_err(|e| format!("http read: {e}"))?;
    let text = String::from_utf8_lossy(&raw).into_owned();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let status = head.lines().next().unwrap_or("").to_string();
    let body: String = redact_secrets(body).chars().take(MAX_HTTP_BODY_CHARS).collect();
    if status.contains(" 200") || status.contains(" 201") || status.contains(" 204") {
        Ok(format!("{status}\n{body}"))
    } else {
        Err(format!("{status}\n{body}"))
    }
}

fn media_inspect(spec: &GoalSpec, path: &str) -> Result<String, String> {
    if is_sensitive_path(path) {
        return Err(format!("media inspect refused for credential path: {path}"));
    }
    let full = confined_path(&spec.workspace, path)?;
    let bytes = std::fs::read(&full).map_err(|e| format!("read {path}: {e}"))?;
    let kind = if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        "png"
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "jpeg"
    } else if bytes.starts_with(b"GIF8") {
        "gif"
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "webp"
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE" {
        "wav"
    } else if bytes.starts_with(b"ID3") || bytes.starts_with(&[0xFF, 0xFB]) {
        "mp3"
    } else if bytes.starts_with(b"%PDF") {
        "pdf"
    } else if std::str::from_utf8(&bytes).is_ok() {
        "text"
    } else {
        "unknown-binary"
    };
    let mut out = format!(
        "media path={path} kind={kind} bytes={} fingerprint={}",
        bytes.len(), fingerprint(&String::from_utf8_lossy(&bytes)));
    if kind == "png" && bytes.len() >= 24 {
        let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        out.push_str(&format!(" width={width} height={height}"));
    }
    Ok(out)
}

// ---------------------------------------------------------------- free-form task interpreter

fn find_path_token(text: &str) -> Option<String> {
    text.split_whitespace()
        .map(|t| t.trim_matches(|c| matches!(c, '`' | '"' | '\'' | ',' | ':')))
        .find(|t| (t.contains('.') || t.contains('/'))
            && !t.starts_with("http") && t.len() >= 3
            && t.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '/' | '_' | '-')))
        .map(str::to_string)
}

/// Bounded deterministic code repair (wave 21): the one repair
/// class the core can make honestly without a model - a named
/// file whose arithmetic function returns the wrong operator for
/// its stated intent ("add returns the sum" but the body is
/// `return a - b`). Exactly one unambiguous candidate line is
/// rewritten; anything else returns `None` (needs-model) and the
/// goal fails honestly. An already-correct body yields an
/// explicit already-satisfied note so the test node decides.
fn deterministic_code_repair(spec: &GoalSpec, instruction: &str) -> Option<Action> {
    let lower = instruction.to_lowercase();
    // Desired operator from stated intent, else from function name.
    let desired: Option<char> = if ["sum", "add", "plus", "addition"]
        .iter().any(|w| lower.contains(w)) {
        Some('+')
    } else if ["difference", "subtract", "minus"].iter().any(|w| lower.contains(w)) {
        Some('-')
    } else if ["product", "multiply", "times"].iter().any(|w| lower.contains(w)) {
        Some('*')
    } else if ["quotient", "divide", "divided"].iter().any(|w| lower.contains(w)) {
        Some('/')
    } else {
        None
    };
    let desired = desired?;
    // Candidate files: named non-test code files that exist.
    let mut candidates: Vec<String> = named_code_files(instruction).into_iter()
        .filter(|p| {
            let base = p.rsplit('/').next().unwrap_or(p);
            !base.starts_with("test_") && !base.contains("_test.")
                && !is_sensitive_path(p)
                && spec.workspace.join(p).is_file()
        })
        .collect();
    if candidates.is_empty() {
        return None;
    }
    candidates.sort();
    candidates.dedup();
    // Function-name hint: a known arithmetic name in the text.
    let fn_hint = ["add", "subtract", "multiply", "divide", "sum", "product"]
        .iter().find(|name| lower.contains(**name)).copied();
    for path in candidates {
        let full = confined_path(&spec.workspace, &path).ok()?;
        let content = std::fs::read_to_string(&full).ok()?;
        if content.len() > MAX_RESEARCH_FILE_BYTES as usize {
            continue;
        }
        // Collect `return <ident> <op> <ident>` lines with the
        // enclosing function name (nearest preceding def/fn/function).
        let mut current_fn = String::new();
        let mut wrong: Vec<(usize, usize)> = Vec::new(); // (line, op byte idx in line)
        let mut right = 0usize;
        for (i, line) in content.lines().enumerate() {
            let trimmed = line.trim();
            for kw in ["def ", "fn ", "function ", "func "] {
                if let Some(rest) = trimmed.strip_prefix(kw) {
                    current_fn = rest.split(|c: char| !(c.is_alphanumeric() || c == '_'))
                        .next().unwrap_or("").to_lowercase();
                }
            }
            let Some(ret) = trimmed.strip_prefix("return ") else { continue };
            let ret = ret.trim_end_matches(';').trim();
            // `<ident> <op> <ident>` with optional spaces (a-b / a - b).
            let ident = |s: &str| !s.is_empty()
                && s.chars().all(|c| c.is_alphanumeric() || c == '_');
            let parsed = ret.char_indices()
                .find(|(_, c)| "+-*/".contains(*c))
                .and_then(|(idx, op)| {
                    let (lhs, rhs) = (ret[..idx].trim(), ret[idx + 1..].trim());
                    if ident(lhs) && ident(rhs) {
                        // Byte position of the operator in the raw line.
                        let ret_start = line.find(ret).unwrap_or(0);
                        Some((op, ret_start + idx))
                    } else {
                        None
                    }
                });
            let Some((op, op_pos)) = parsed else { continue };
            if let Some(hint) = fn_hint {
                if !current_fn.is_empty() && current_fn != hint
                    && !(hint == "sum" && current_fn == "add")
                    && !(hint == "product" && current_fn == "multiply")
                {
                    continue;
                }
            }
            if op == desired {
                right += 1;
            } else {
                wrong.push((i, op_pos));
            }
        }
        if wrong.len() == 1 {
            let (line_no, op_pos) = wrong[0];
            let mut lines: Vec<String> = content.lines().map(str::to_string).collect();
            let mut bytes = lines[line_no].clone().into_bytes();
            if op_pos < bytes.len() {
                bytes[op_pos] = desired as u8;
                lines[line_no] = String::from_utf8(bytes).ok()?;
                let mut new_content = lines.join("\n");
                if content.ends_with('\n') {
                    new_content.push('\n');
                }
                if new_content != content {
                    return Some(Action::WriteFile { path, content: new_content });
                }
            }
        }
        if wrong.is_empty() && right > 0 {
            return Some(Action::Note { text: format!(
                "code-edit already_satisfied path={path} diff_lines=0 \
                 (body already returns the stated operation; test node decides)") });
        }
    }
    None
}

/// Map a free-form clause to a typed local action where the
/// mapping is unambiguous; `None` means needs-model/typed action.
pub fn interpret_clause(spec: &GoalSpec, instruction: &str) -> Option<Action> {
    let lower = instruction.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| lower.contains(w));
    // Wave 21 typed code nodes first: they embed the whole
    // objective, which may itself contain write/read verbs.
    if lower.starts_with("code-test:") {
        return detect_test_argv(&spec.workspace, instruction)
            .map(|argv| Action::RunCommand { argv });
    }
    if lower.starts_with("code-edit:") {
        return deterministic_code_repair(spec, instruction);
    }
    if has(&["fix ", "repair ", "patch ", "edit "])
        && !named_code_files(instruction).is_empty()
    {
        if let Some(action) = deterministic_code_repair(spec, instruction) {
            return Some(action);
        }
        return None;
    }
    if has(&["write ", "create ", "save "]) {
        if let Some(path) = find_path_token(instruction) {
            let content = ["with content", "saying", "containing", ":"]
                .iter()
                .filter_map(|marker| instruction.to_lowercase().find(marker)
                    .map(|i| instruction[i + marker.len()..].trim()
                        .trim_matches(|c| matches!(c, '"' | '\'' | '`')).to_string()))
                .find(|c| !c.is_empty() && c != &path)
                .unwrap_or_else(|| format!("{instruction}\n"));
            return Some(Action::WriteFile { path, content });
        }
    }
    if has(&["read ", "open ", "show "]) {
        if let Some(path) = find_path_token(instruction) {
            return Some(Action::ReadFile { path });
        }
    }
    if has(&["inspect image", "inspect media", "inspect photo"]) {
        if let Some(path) = find_path_token(instruction) {
            return Some(Action::MediaInspect { path });
        }
    }
    if has(&["run tests", "run the tests", "cargo test", "test the",
             "test passes", "tests pass", "run test", "pytest", "unittest"]) {
        // Real detected runner (cargo / python test file /
        // unittest / node --test); none found = honest None.
        return detect_test_argv(&spec.workspace, instruction)
            .map(|argv| Action::RunCommand { argv });
    }
    if has(&["cargo build", "build the project", "compile"]) {
        if spec.workspace.join("Cargo.toml").exists() {
            return Some(Action::RunCommand {
                argv: vec!["cargo".into(), "build".into()] });
        }
        return None;
    }
    if has(&["verify contains", "check contains", "ensure contains"]) {
        let needle = instruction.split("contains").nth(1)
            .map(|s| s.trim().trim_matches(|c| matches!(c, '"' | '\'' | '`')).to_string())
            .filter(|s| !s.is_empty())?;
        return Some(Action::VerifyText {
            text: String::new(), criteria: vec![format!("contains:{needle}")] });
    }
    if has(&["search", "research", "find ", "investigate", "audit"]) {
        return Some(Action::Research { query: instruction.to_string() });
    }
    if has(&["summarize", "summary", "report on"]) {
        return Some(Action::Summarize { instruction: instruction.to_string() });
    }
    if lower.contains("http://localhost") || lower.contains("http://127.0.0.1") {
        let url = instruction.split_whitespace()
            .find(|t| t.starts_with("http://"))?
            .trim_matches(|c| matches!(c, '"' | '\'' | '`' | ',')).to_string();
        return Some(Action::HttpGet { url });
    }
    None
}

/// Execute one node's action through its connector. Unavailable
/// connectors fail closed with their stated limit.
pub fn execute_action(
    spec: &GoalSpec,
    action: &Action,
    prior_outputs: &BTreeMap<String, String>,
) -> Result<String, String> {
    match action {
        Action::Research { query } => {
            let r = research_files(&spec.workspace, query);
            let mut out = format!(
                "files_scanned={} citations={} skipped_sensitive={}\n",
                r.files_scanned, r.citations.len(), r.skipped_sensitive);
            for c in &r.citations {
                out.push_str(&format!("{}:{} {}\n", c.path, c.line, c.excerpt));
            }
            Ok(out)
        }
        Action::ReadFile { path } => {
            if is_sensitive_path(path) {
                return Err(format!("read refused for credential path: {path}"));
            }
            let full = confined_path(&spec.workspace, path)?;
            let content = std::fs::read_to_string(&full)
                .map_err(|e| format!("read {path}: {e}"))?;
            Ok(redact_secrets(&content).chars().take(MAX_COMMAND_OUTPUT_CHARS).collect())
        }
        Action::WriteFile { path, content } => {
            if is_sensitive_path(path) {
                return Err(format!("write refused for credential path: {path}"));
            }
            if content.len() > MAX_WRITE_BYTES {
                return Err(format!("write exceeds {MAX_WRITE_BYTES} bytes"));
            }
            // Detected secrets are never written to disk.
            let redacted = has_secret(content);
            let safe = if redacted { redact_secrets(content) } else { content.clone() };
            let full = confined_path(&spec.workspace, path)?;
            if let Some(parent) = full.parent() {
                std::fs::create_dir_all(parent).map_err(|e| format!("mkdir for {path}: {e}"))?;
            }
            // Re-check confinement after mkdir (symlink race guard).
            let full = confined_path(&spec.workspace, path)?;
            // Wave 21 diff evidence: a write that changes nothing
            // is not an edit, and completion must not claim it was.
            let before = std::fs::read_to_string(&full).unwrap_or_default();
            let changed = before != safe;
            let diff_lines = {
                let old: Vec<&str> = before.lines().collect();
                let new: Vec<&str> = safe.lines().collect();
                let common = old.iter().zip(new.iter())
                    .filter(|(a, b)| a == b).count();
                old.len().max(new.len()).saturating_sub(common)
            };
            std::fs::write(&full, &safe).map_err(|e| format!("write {path}: {e}"))?;
            Ok(format!(
                "wrote {path} bytes={} redacted={redacted} changed={changed} \
                 diff_lines={diff_lines} before_fp={} after_fp={}",
                safe.len(), fingerprint(&before), fingerprint(&safe)))
        }
        Action::RunCommand { argv } => run_command(spec, argv),
        Action::HttpGet { url } => http_get_localhost(url),
        Action::MediaInspect { path } => media_inspect(spec, path),
        Action::Task { instruction } => {
            match interpret_clause(spec, instruction) {
                Some(typed) => execute_action(spec, &typed, prior_outputs),
                None => Err(format!(
                    "needs a connected model or typed action: {instruction}")),
            }
        }
        Action::Summarize { instruction } => {
            let mut out = format!(
                "summary instruction={} prior_nodes={}\n",
                redact_secrets(instruction), prior_outputs.len());
            for (id, output) in prior_outputs {
                let first = output.lines().next().unwrap_or("");
                out.push_str(&format!("- {id}: {}\n",
                    redact_secrets(first).chars().take(160).collect::<String>()));
            }
            Ok(out)
        }
        Action::Note { text } => Ok(redact_secrets(text)),
        Action::VerifyText { text, criteria } => {
            // Empty text means "verify everything produced so far".
            let subject = if text.is_empty() {
                prior_outputs.values().cloned().collect::<Vec<_>>().join("\n")
            } else {
                text.clone()
            };
            let evidence = verify_acceptance(&subject, criteria);
            if evidence.iter().all(|e| e.passed) {
                Ok(format!("verified criteria={}", criteria.len()))
            } else {
                let failures: Vec<String> = evidence.iter().filter(|e| !e.passed)
                    .map(|e| format!("{} ({})", e.criterion, e.evidence)).collect();
                Err(format!("verification failed: {}", failures.join("; ")))
            }
        }
        Action::Connector { connector, request } => {
            execute_connector(spec, connector, request, prior_outputs)
        }
        Action::Report => Ok(format!("prior_nodes={}", prior_outputs.len())),
    }
}

/// The guide-mode rendering of a side-effect node: a concrete
/// instruction for the user, explicitly not performed.
pub fn guide_instruction(node: &PlanNode) -> String {
    match &node.action {
        Action::WriteFile { path, content } => format!(
            "GUIDE (not performed): create file {path} with {} bytes:\n{}",
            content.len(), redact_secrets(content)),
        Action::RunCommand { argv } => format!(
            "GUIDE (not performed): run in the workspace: {}", argv.join(" ")),
        Action::Connector { connector, request } => format!(
            "GUIDE (not performed): use connector {connector}: {}",
            redact_secrets(request)),
        Action::Task { instruction } => format!(
            "GUIDE (not performed): {}", redact_secrets(instruction)),
        other => format!("GUIDE (not performed): {} via {}", node.title, other.connector_id()),
    }
}

// ---------------------------------------------------------------- verification evidence

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AcceptanceEvidence {
    pub criterion: String,
    pub passed: bool,
    /// The exact line/value that decided it (redacted).
    pub evidence: String,
}

/// Per-criterion acceptance verdicts with evidence, so completion
/// is an auditable claim rather than a boolean.
pub fn verify_acceptance(subject: &str, criteria: &[String]) -> Vec<AcceptanceEvidence> {
    criteria.iter().map(|criterion| {
        let (passed, evidence) = if criterion == "non_empty" {
            (!subject.trim().is_empty(),
             format!("subject chars={}", subject.chars().count()))
        } else if let Some(needle) = criterion.strip_prefix("contains:") {
            match subject.lines().find(|l| l.contains(needle.trim())) {
                Some(line) => (true, redact_secrets(line.trim())
                    .chars().take(200).collect()),
                None => (false, format!("no line contains {:?}", needle.trim())),
            }
        } else if let Some(needle) = criterion.strip_prefix("not_contains:") {
            (!subject.contains(needle.trim()),
             format!("forbidden text present={}", subject.contains(needle.trim())))
        } else if let Some(n) = criterion.strip_prefix("min_len:")
            .and_then(|v| v.trim().parse::<usize>().ok()) {
            (subject.chars().count() >= n,
             format!("subject chars={} required>={n}", subject.chars().count()))
        } else {
            let config = AssuranceConfig {
                criteria: vec![criterion.clone()],
                bug_monitor: MonitorSink::disabled(),
                ..AssuranceConfig::default()
            };
            let report = verify_with(subject, &config);
            (report.passed, if report.passed {
                "assurance layer passed".into()
            } else {
                report.failures().join("; ")
            })
        };
        AcceptanceEvidence { criterion: criterion.clone(), passed, evidence }
    }).collect()
}

// ---------------------------------------------------------------- report

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Completed,
    /// Guide mode finished: instructions produced, nothing done.
    Guided,
    PausedForApproval,
    /// Paused by the user; resume by running again (checkpoint).
    Paused,
    /// Instruction still arriving: read-only start done, side
    /// effects wait for the completed instruction.
    PausedForInstruction,
    /// Usage/time/step/cost budget exhausted; resume with more.
    PausedBudget,
    /// Watching user took over (or watch gate reached).
    PausedTakeover,
    Cancelled,
    Failed,
    VerificationFailed,
}

impl RunStatus {
    pub fn is_terminal(&self) -> bool {
        matches!(self, RunStatus::Completed | RunStatus::Guided | RunStatus::Cancelled
            | RunStatus::Failed | RunStatus::VerificationFailed)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TimelineEvent {
    pub seq: usize,
    pub phase: String,
    pub node: Option<String>,
    pub outcome: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct Artifact {
    pub path: String,
    pub bytes: usize,
    pub fingerprint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentReport {
    pub status: RunStatus,
    pub goal_fingerprint: String,
    pub route: Route,
    pub plan: Vec<String>,
    pub node_outputs: BTreeMap<String, String>,
    pub failed_nodes: BTreeMap<String, String>,
    pub pending_approvals: Vec<String>,
    pub peak_parallel: usize,
    pub recovered_nodes: Vec<String>,
    pub timeline: Vec<TimelineEvent>,
    /// Claims backed by evidence from this run only.
    pub proven: Vec<String>,
    /// Explicitly not claimed, always present.
    pub unproven: Vec<String>,
    #[serde(default)]
    pub objective: String,
    #[serde(default)]
    pub mode: ExecutionMode,
    #[serde(default)]
    pub priority: Priority,
    #[serde(default)]
    pub usage: Usage,
    #[serde(default)]
    pub budget: Budget,
    #[serde(default)]
    pub artifacts: Vec<Artifact>,
    #[serde(default)]
    pub role_assignments: BTreeMap<String, String>,
    #[serde(default)]
    pub replanned_nodes: Vec<String>,
    #[serde(default)]
    pub degraded_nodes: Vec<String>,
    #[serde(default)]
    pub sensitive_reviews: Vec<String>,
    #[serde(default)]
    pub acceptance_evidence: Vec<AcceptanceEvidence>,
    #[serde(default)]
    pub assumptions: Vec<String>,
    #[serde(default)]
    pub feedback_applied: Vec<String>,
    #[serde(default)]
    pub custom_instructions_applied: Vec<String>,
    #[serde(default)]
    pub decomposition_source: String,
    /// The one exact step only the user/host can do next, if any.
    #[serde(default)]
    pub next_manual_step: Option<String>,
}

impl AgentReport {
    pub fn summary(&self) -> String {
        format!(
            "agent-core status={:?} mode={:?} priority={:?} nodes_done={} failed={} \
             pending_approvals={} peak_parallel={} recovered={} replanned={} \
             steps={}/{} cost={}/{} artifacts={} timeline_events={}",
            self.status, self.mode, self.priority, self.node_outputs.len(),
            self.failed_nodes.len(), self.pending_approvals.len(), self.peak_parallel,
            self.recovered_nodes.len(), self.replanned_nodes.len(),
            self.usage.steps, self.budget.max_steps,
            self.usage.cost_units, self.budget.max_cost_units,
            self.artifacts.len(), self.timeline.len(),
        )
    }
}

fn honest_unproven(degraded: &[String], mode: ExecutionMode) -> Vec<String> {
    let mut unproven = vec![
        "browser, computer, news, scanner and telegram live actions (connectors fail closed here)".into(),
        "external http/TLS and remote GitHub (local adapters are localhost / read-only local git only)".into(),
        "external actions: publish, push, send, release (refused by design)".into(),
        "real Windows/desktop and signed-in website proof (host machine only)".into(),
        "command timeout kills the child process; a detached process tree is not guaranteed reaped".into(),
    ];
    if mode == ExecutionMode::Guide {
        unproven.push("guide mode performed no side effects; guided steps are unproven until done".into());
    }
    for node in degraded {
        unproven.push(format!("degraded node {node}: original action did not succeed"));
    }
    unproven
}

/// Wave 21 completion gate. Completion is an auditable claim:
/// synthesized criteria (from the objective kind) plus the user's
/// own criteria, each with the exact evidence that decided it.
/// A research/verify/report-only run of an execution goal, a
/// degraded edit, an unchanged write, or a missing test pass all
/// fail here - the caller downgrades Completed to
/// VerificationFailed and the monitor records the block.
fn completion_gate(
    objective: &str,
    nodes: &[PlanNode],
    outputs: &BTreeMap<String, String>,
    artifacts: &[Artifact],
    degraded_nodes: &[String],
    user_criteria: &[String],
) -> Vec<AcceptanceEvidence> {
    let mut evidence: Vec<AcceptanceEvidence> = Vec::new();
    let mut add = |criterion: &str, passed: bool, ev: String| {
        evidence.push(AcceptanceEvidence {
            criterion: criterion.to_string(), passed, evidence: ev,
        });
    };
    let subject = outputs.values().cloned().collect::<Vec<_>>().join("\n");
    add("node_outputs_non_empty", !outputs.is_empty(),
        format!("nodes_done={}", outputs.len()));

    // Executable evidence: a node that actually did something.
    // Research/summarize/note/report outputs, replanned markers
    // and degraded notes never count.
    let executable: Vec<&str> = nodes.iter()
        .filter(|n| outputs.contains_key(&n.id))
        .filter(|n| !n.id.ends_with("-replan-note"))
        .filter(|n| {
            let out = &outputs[&n.id];
            !out.starts_with("replanned after failure")
                && !out.starts_with("degraded:")
                && !out.starts_with("GUIDE (not performed)")
        })
        .filter(|n| match &n.action {
            Action::WriteFile { .. } | Action::RunCommand { .. }
            | Action::Connector { .. } | Action::HttpGet { .. }
            | Action::MediaInspect { .. } => true,
            Action::Task { .. } => {
                let out = &outputs[&n.id];
                !out.starts_with("files_scanned=")
                    && !out.starts_with("summary instruction=")
            }
            _ => false,
        })
        .map(|n| n.id.as_str())
        .collect();

    let changed_diff = subject.contains("changed=true")
        && !subject.contains("diff_lines=0 changed")
        && subject.lines().any(|l| {
            l.contains("changed=true")
                && l.split("diff_lines=").nth(1)
                    .and_then(|v| v.split_whitespace().next())
                    .and_then(|v| v.parse::<usize>().ok())
                    .is_some_and(|n| n > 0)
        });
    let already_satisfied = subject.contains("already_satisfied");
    let test_pass = nodes.iter().any(|n| {
        outputs.get(&n.id).is_some_and(|out| out.starts_with("exit=0"))
            && (node_is_test_like(n) || n.id.contains("test"))
    });
    let artifact_evidence = if artifacts.is_empty() {
        "artifacts=[]".to_string()
    } else {
        format!("artifacts=[{}]", artifacts.iter()
            .map(|a| format!("{}:{}B", a.path, a.bytes))
            .collect::<Vec<_>>().join(","))
    };

    if objective_requires_execution(objective) {
        add("executable_node_ran", !executable.is_empty(),
            format!("executable_nodes=[{}]", executable.join(",")));
    }
    if is_concrete_code_objective(objective) {
        add("code_edit_diff", changed_diff || already_satisfied,
            if changed_diff {
                "changed=true with diff_lines>0 in node output".into()
            } else if already_satisfied {
                "edit already_satisfied; test pass decides".into()
            } else {
                "no changed diff recorded (no edit, unchanged write, or degraded edit)".into()
            });
        add("code_test_pass", test_pass,
            if test_pass {
                "test node output exit=0".into()
            } else {
                "no test node produced exit=0".into()
            });
        add("artifacts_present", !artifacts.is_empty() || already_satisfied,
            artifact_evidence.clone());
    } else if is_code_mutation_objective(objective)
        || objective_requires_execution(objective)
    {
        if is_video_creation_objective(objective) {
            let video_artifact = artifacts.iter().any(|a| {
                a.bytes > 0 && [".mp4", ".mov", ".webm", ".mkv"]
                    .iter().any(|ext| a.path.to_lowercase().ends_with(ext))
            }) || subject.lines().any(|l| {
                (l.contains(".mp4") || l.contains(".mov") || l.contains(".webm"))
                    && (l.contains("bytes=") || l.contains("video_bytes"))
            });
            add("video_artifact", video_artifact,
                format!("{artifact_evidence}; video file evidence required"));
        } else {
            add("deliverable_evidence",
                !artifacts.is_empty() || changed_diff || test_pass,
                format!("{artifact_evidence} changed_diff={changed_diff} test_pass={test_pass}"));
        }
    }
    if !degraded_nodes.is_empty() && objective_requires_execution(objective) {
        // A degraded original is compensated only by real
        // deliverable + (for concrete code) test evidence.
        let compensated = (!artifacts.is_empty() || already_satisfied)
            && (!is_concrete_code_objective(objective) || test_pass);
        add("no_uncompensated_degraded_execution", compensated,
            format!("degraded=[{}] compensated={compensated}",
                    degraded_nodes.join(",")));
    }
    evidence.extend(verify_acceptance(&subject, user_criteria));
    evidence
}

// ---------------------------------------------------------------- checkpoint

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct Checkpoint {
    goal_fingerprint: String,
    /// Fingerprint of the caller-supplied plan this checkpoint
    /// belongs to; a different supplied plan starts fresh.
    #[serde(default)]
    supplied_fingerprint: String,
    completed: BTreeMap<String, String>,
    /// Current plan snapshot, including replans/redirects, so a
    /// resume continues the adapted plan rather than the original.
    #[serde(default)]
    plan: Vec<PlanNode>,
    #[serde(default)]
    usage: Usage,
    #[serde(default)]
    artifacts: Vec<Artifact>,
    #[serde(default)]
    cancelled: bool,
}

fn checkpoint_path(spec: &GoalSpec) -> PathBuf {
    spec.state_dir.join("agent-core-checkpoint.json")
}

fn save_checkpoint(spec: &GoalSpec, cp: &Checkpoint) -> Result<(), String> {
    std::fs::create_dir_all(&spec.state_dir).map_err(|e| format!("state dir: {e}"))?;
    let tmp = spec.state_dir.join("agent-core-checkpoint.json.tmp");
    let text = serde_json::to_string_pretty(cp).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, text).map_err(|e| format!("checkpoint write: {e}"))?;
    std::fs::rename(&tmp, checkpoint_path(spec)).map_err(|e| format!("checkpoint rename: {e}"))
}

fn load_checkpoint(spec: &GoalSpec) -> Checkpoint {
    let Ok(text) = std::fs::read_to_string(checkpoint_path(spec)) else {
        return Checkpoint::default();
    };
    let cp: Checkpoint = serde_json::from_str(&text).unwrap_or_default();
    if cp.goal_fingerprint == spec.fingerprint() {
        cp
    } else {
        Checkpoint::default()
    }
}

/// Discard checkpointed progress (e.g. after a cancel, to start
/// the same goal from zero).
pub fn clear_checkpoint(state_dir: &Path) -> Result<(), String> {
    let path = state_dir.join("agent-core-checkpoint.json");
    if path.exists() {
        std::fs::remove_file(&path).map_err(|e| format!("checkpoint clear: {e}"))?;
    }
    Ok(())
}

// ---------------------------------------------------------------- memory + custom instructions

fn append_jsonl(path: &Path, record: &serde_json::Value) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{record}");
    }
}

fn read_jsonl(path: &Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(path).unwrap_or_default().lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .collect()
}

fn rewrite_jsonl(path: &Path, records: &[serde_json::Value]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("state dir: {e}"))?;
    }
    let text = records.iter().map(|r| r.to_string()).collect::<Vec<_>>().join("\n");
    std::fs::write(path, if text.is_empty() { text } else { format!("{text}\n") })
        .map_err(|e| format!("memory rewrite: {e}"))
}

/// Append one run record to agent memory (JSONL). Summaries only;
/// objective text is fingerprinted, never stored raw.
fn remember_run(spec: &GoalSpec, report: &AgentReport) {
    let record = serde_json::json!({
        "goal_fingerprint": report.goal_fingerprint,
        "status": format!("{:?}", report.status),
        "nodes_done": report.node_outputs.len(),
        "keywords": keywords(&spec.objective),
    });
    append_jsonl(&spec.state_dir.join("agent-memory.jsonl"), &record);
}

pub fn recall_prior_runs(state_dir: &Path, query: &str) -> Vec<serde_json::Value> {
    let keys = keywords(query);
    read_jsonl(&state_dir.join("agent-memory.jsonl")).into_iter()
        .filter(|v| {
            v["keywords"].as_array().is_some_and(|ks| {
                ks.iter().any(|k| k.as_str().is_some_and(|k| keys.iter().any(|q| q == k)))
            })
        })
        .collect()
}

/// Forget prior-run records matching a query. Returns how many
/// records were removed.
pub fn forget_prior_runs(state_dir: &Path, query: &str) -> Result<usize, String> {
    let path = state_dir.join("agent-memory.jsonl");
    let records = read_jsonl(&path);
    let keys = keywords(query);
    let kept: Vec<_> = records.iter().filter(|v| {
        !v["keywords"].as_array().is_some_and(|ks| {
            ks.iter().any(|k| k.as_str().is_some_and(|k| keys.iter().any(|q| q == k)))
        })
    }).cloned().collect();
    let removed = records.len() - kept.len();
    rewrite_jsonl(&path, &kept)?;
    Ok(removed)
}

/// Remember a fact under a key. Secrets are redacted before
/// storage; the stored text is what recall returns.
pub fn remember_fact(state_dir: &Path, key: &str, text: &str) -> Result<(), String> {
    if key.trim().is_empty() || text.trim().is_empty() {
        return Err("remember_fact needs a non-empty key and text".into());
    }
    let safe = redact_secrets(text.trim());
    append_jsonl(&state_dir.join("agent-facts.jsonl"), &serde_json::json!({
        "key": key.trim(), "text": safe, "keywords": keywords(&format!("{key} {safe}")),
    }));
    Ok(())
}

pub fn recall_facts(state_dir: &Path, query: &str) -> Vec<serde_json::Value> {
    let keys = keywords(query);
    read_jsonl(&state_dir.join("agent-facts.jsonl")).into_iter()
        .filter(|v| {
            v["key"].as_str() == Some(query)
                || v["keywords"].as_array().is_some_and(|ks| {
                    ks.iter().any(|k| k.as_str().is_some_and(|k| keys.iter().any(|q| q == k)))
                })
        })
        .collect()
}

/// Forget every fact stored under `key`. Returns the count.
pub fn forget_fact(state_dir: &Path, key: &str) -> Result<usize, String> {
    let path = state_dir.join("agent-facts.jsonl");
    let records = read_jsonl(&path);
    let kept: Vec<_> = records.iter()
        .filter(|v| v["key"].as_str() != Some(key)).cloned().collect();
    let removed = records.len() - kept.len();
    rewrite_jsonl(&path, &kept)?;
    Ok(removed)
}

/// Persistent custom instructions, applied to every goal run from
/// this state dir. Precedence: safety rules > current instruction
/// > custom instructions > remembered facts. Secrets are redacted
/// on save; duplicates and overlong entries are refused.
pub fn add_custom_instruction(state_dir: &Path, text: &str) -> Result<(), String> {
    let text = redact_secrets(text.trim());
    if text.is_empty() || text.chars().count() > 500 {
        return Err("custom instruction must be 1..=500 chars".into());
    }
    let mut all = list_custom_instructions(state_dir);
    if all.contains(&text) {
        return Ok(());
    }
    if all.len() >= 50 {
        return Err("custom instruction limit (50) reached".into());
    }
    all.push(text);
    save_custom_instructions(state_dir, &all)
}

pub fn list_custom_instructions(state_dir: &Path) -> Vec<String> {
    std::fs::read_to_string(state_dir.join("custom-instructions.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Vec<String>>(&t).ok())
        .unwrap_or_default()
}

fn save_custom_instructions(state_dir: &Path, all: &[String]) -> Result<(), String> {
    std::fs::create_dir_all(state_dir).map_err(|e| format!("state dir: {e}"))?;
    let tmp = state_dir.join("custom-instructions.json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(all).map_err(|e| e.to_string())?)
        .map_err(|e| format!("instructions write: {e}"))?;
    std::fs::rename(&tmp, state_dir.join("custom-instructions.json"))
        .map_err(|e| format!("instructions rename: {e}"))
}

pub fn remove_custom_instruction(state_dir: &Path, text: &str) -> Result<bool, String> {
    let mut all = list_custom_instructions(state_dir);
    let before = all.len();
    all.retain(|i| i != text);
    save_custom_instructions(state_dir, &all)?;
    Ok(all.len() != before)
}

pub fn clear_custom_instructions(state_dir: &Path) -> Result<(), String> {
    save_custom_instructions(state_dir, &[])
}

// ---------------------------------------------------------------- provisional start

/// Work started before the instruction is complete: read-only
/// research + a suggested decomposition + stated assumptions and
/// questions. No side effect has happened or will happen from
/// this struct; reconcile it with the completed instruction.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProvisionalGoal {
    pub partial_objective: String,
    pub assumptions: Vec<String>,
    pub questions: Vec<String>,
    pub research: ResearchResult,
    pub suggested: Decomposition,
    pub read_only: bool,
}

pub fn start_provisional(workspace: &Path, partial_objective: &str)
    -> Result<ProvisionalGoal, String> {
    let partial = partial_objective.trim();
    if partial.chars().count() < 3 {
        return Err("partial objective is too short to start on".into());
    }
    if has_secret(partial) {
        return Err("partial objective contains a detected secret; remove it first".into());
    }
    if !workspace.is_dir() {
        return Err(format!("workspace is not a directory: {}", workspace.display()));
    }
    let suggested = decompose_goal(partial, &[]);
    Ok(ProvisionalGoal {
        partial_objective: partial.to_string(),
        assumptions: suggested.assumptions.clone(),
        questions: suggested.questions.clone(),
        research: research_files(workspace, partial),
        suggested,
        read_only: true,
    })
}

/// Reconcile a provisional start with the completed instruction:
/// fresh decomposition of the full objective, carrying the
/// provisional research evidence count into the assumptions.
pub fn reconcile_provisional(spec: &GoalSpec, provisional: &ProvisionalGoal) -> Decomposition {
    let mut decomposition = decompose_goal(&spec.objective, &spec.constraints);
    decomposition.assumptions.push(format!(
        "provisional start researched {} files / {} citations before the instruction completed",
        provisional.research.files_scanned, provisional.research.citations.len()));
    if provisional.partial_objective != spec.objective {
        decomposition.assumptions.push(format!(
            "instruction changed from provisional {:?} to the completed objective; \
             provisional plan was not executed",
            provisional.partial_objective));
    }
    decomposition
}

// ---------------------------------------------------------------- run engine

struct EngineState {
    objective: String,
    constraints: Vec<String>,
    acceptance: Vec<String>,
    approved: BTreeSet<String>,
    priority: Priority,
    budget: Budget,
    feedback_applied: Vec<String>,
    assumptions: Vec<String>,
}

/// Run a free-form goal: decompose (deterministic, or via the
/// optional brain) and execute 0-to-100.
pub fn run_freeform_goal(
    spec: &GoalSpec,
    brain: Option<&dyn GoalBrain>,
) -> Result<AgentReport, String> {
    let decomposition = decompose_with_brain(&spec.objective, &spec.constraints, brain);
    let mut spec = spec.clone();
    spec.assumptions.extend(decomposition.assumptions.iter().cloned());
    let source = decomposition.source.clone();
    let mut report = run_goal_inner(&spec, decomposition.nodes, &source)?;
    if brain.is_some() {
        report.usage.model_calls += 1;
    }
    Ok(report)
}

/// Run a goal 0-to-100: route, custom instructions, ready-node
/// loop with parallel role subagents, approval + sensitive gates,
/// budget accounting, live control signals (pause/cancel/
/// takeover/approve/feedback/redirect/interrupt/budget), one
/// repair retry per node, replanning on failure, checkpoint after
/// every chunk (resume skips completed nodes and continues the
/// adapted plan), acceptance verification with evidence, memory
/// record, proven/unproven report with the next manual step.
pub fn run_goal(spec: &GoalSpec, nodes: Vec<PlanNode>) -> Result<AgentReport, String> {
    run_goal_inner(spec, nodes, "caller-supplied typed plan")
}

fn run_goal_inner(
    spec: &GoalSpec,
    supplied_nodes: Vec<PlanNode>,
    decomposition_source: &str,
) -> Result<AgentReport, String> {
    let started = Instant::now();
    let route = route_goal(&spec.objective);
    plan_levels(&supplied_nodes)?;
    let supplied_fp = fingerprint(
        &serde_json::to_string(&supplied_nodes).unwrap_or_default());

    let custom_instructions = list_custom_instructions(&spec.state_dir);
    let mut state = EngineState {
        objective: spec.objective.clone(),
        constraints: spec.constraints.clone(),
        acceptance: spec.acceptance.clone(),
        approved: spec.approved.clone(),
        priority: spec.priority,
        budget: spec.budget,
        feedback_applied: Vec::new(),
        assumptions: spec.assumptions.clone(),
    };
    for instruction in &custom_instructions {
        state.constraints.push(format!("custom instruction: {instruction}"));
    }

    let mut timeline: Vec<TimelineEvent> = Vec::new();
    let push = |timeline: &mut Vec<TimelineEvent>, phase: &str, node: Option<&str>,
                    outcome: &str, detail: String| {
        timeline.push(TimelineEvent {
            seq: timeline.len() + 1,
            phase: phase.into(),
            node: node.map(str::to_string),
            outcome: outcome.into(),
            detail,
        });
    };
    push(&mut timeline, "intake", None, "ok", format!(
        "route={:?} connectors={} mode={:?} priority={:?} custom_instructions={} \
         instruction_complete={} source={}",
        route.kind, route.connectors.join(","), spec.mode, state.priority,
        custom_instructions.len(), spec.instruction_complete, decomposition_source));

    // Checkpoint / resume.
    let mut checkpoint = load_checkpoint(spec);
    let same_supplied = checkpoint.supplied_fingerprint == supplied_fp;
    let mut nodes = supplied_nodes;
    let mut usage = Usage::default();
    let mut artifacts: Vec<Artifact> = Vec::new();
    if same_supplied && !checkpoint.plan.is_empty() {
        nodes = checkpoint.plan.clone();
        usage = checkpoint.usage;
        artifacts = checkpoint.artifacts.clone();
    }
    checkpoint.goal_fingerprint = spec.fingerprint();
    checkpoint.supplied_fingerprint = supplied_fp;
    let base_elapsed_ms = usage.elapsed_ms;

    let mut outputs: BTreeMap<String, String> = BTreeMap::new();
    let mut recovered = Vec::new();
    let node_ids: HashSet<String> = nodes.iter().map(|n| n.id.clone()).collect();
    // Wave 20 fix: completed outputs belong to the supplied plan
    // that produced them. A different supplied plan (same objective,
    // same node ids, different actions) must start fresh instead of
    // silently reusing stale outputs as if its nodes had run.
    for (id, out) in &checkpoint.completed {
        if same_supplied && node_ids.contains(id) {
            outputs.insert(id.clone(), out.clone());
            recovered.push(id.clone());
        }
    }
    if !recovered.is_empty() {
        push(&mut timeline, "recovery", None, "ok",
             format!("resumed completed nodes: {}", recovered.join(",")));
    }
    push(&mut timeline, "plan", None, "ok", format!(
        "nodes={} levels={}", nodes.len(),
        plan_levels(&nodes).map(|l| l.len()).unwrap_or(0)));

    let mut failed: BTreeMap<String, String> = BTreeMap::new();
    let mut pending_approvals: Vec<String> = Vec::new();
    let mut sensitive_reviews: Vec<String> = Vec::new();
    let mut replanned_nodes: Vec<String> = Vec::new();
    let mut degraded_nodes: Vec<String> = Vec::new();
    let mut peak_parallel = 0usize;
    let mut status: Option<RunStatus> = None;
    if checkpoint.cancelled && same_supplied {
        status = Some(RunStatus::Cancelled);
        push(&mut timeline, "control", None, "cancelled",
             "checkpoint is cancelled; clear_checkpoint to start over".into());
    }

    let save_state = |checkpoint: &mut Checkpoint, nodes: &[PlanNode],
                          outputs: &BTreeMap<String, String>, usage: &Usage,
                          artifacts: &[Artifact]| -> Result<(), String> {
        checkpoint.plan = nodes.to_vec();
        checkpoint.completed = outputs.clone();
        checkpoint.usage = Usage {
            elapsed_ms: base_elapsed_ms + started.elapsed().as_millis() as u64,
            ..*usage
        };
        checkpoint.artifacts = artifacts.to_vec();
        save_checkpoint(spec, checkpoint)
    };

    while status.is_none() {
        // ---- live control signals (in-process + control file)
        let mut signals = spec.control.drain();
        if let Some(signal) = take_control_file(&spec.state_dir) {
            signals.push(signal);
        }
        let mut redirect_is_interrupt = false;
        while !signals.is_empty() {
            let signal = signals.remove(0);
            match signal {
                ControlSignal::Pause => {
                    push(&mut timeline, "control", None, "paused", "user pause".into());
                    status = Some(RunStatus::Paused);
                }
                ControlSignal::Cancel => {
                    checkpoint.cancelled = true;
                    push(&mut timeline, "control", None, "cancelled", "user cancel".into());
                    status = Some(RunStatus::Cancelled);
                }
                ControlSignal::Takeover => {
                    push(&mut timeline, "control", None, "takeover",
                         "user took over; completed work checkpointed".into());
                    status = Some(RunStatus::PausedTakeover);
                }
                ControlSignal::Approve { node } => {
                    push(&mut timeline, "control", Some(&node), "approved",
                         "approved mid-task".into());
                    state.approved.insert(node);
                }
                ControlSignal::Feedback { text } => {
                    let safe = redact_secrets(text.trim());
                    if let Some(criterion) = safe.strip_prefix("accept:") {
                        state.acceptance.push(criterion.trim().to_string());
                        push(&mut timeline, "control", None, "feedback",
                             format!("acceptance criterion added: {}", criterion.trim()));
                    } else {
                        state.constraints.push(format!("user feedback: {safe}"));
                        push(&mut timeline, "control", None, "feedback", safe.clone());
                    }
                    state.feedback_applied.push(safe);
                }
                ControlSignal::Redirect { objective } => {
                    let is_interrupt = redirect_is_interrupt;
                    redirect_is_interrupt = false;
                    if is_interrupt {
                        state.priority = Priority::Interrupt;
                    }
                    let safe_objective = redact_secrets(objective.trim());
                    push(&mut timeline, "control", None,
                         if is_interrupt { "interrupt" } else { "redirect" },
                         format!("objective redirected to: {safe_objective}"));
                    state.assumptions.push(format!(
                        "mid-task {} replaced the pending plan; completed evidence kept",
                        if is_interrupt { "interrupt" } else { "redirect" }));
                    state.objective = safe_objective.clone();
                    // Replace pending nodes (keep verify/report tail).
                    let decomposition = decompose_goal(&safe_objective, &state.constraints);
                    let prefix = format!("redirect-{}", timeline.len());
                    let mut new_nodes: Vec<PlanNode> = nodes.iter()
                        .filter(|n| outputs.contains_key(&n.id)
                            || failed.contains_key(&n.id)
                            || n.id == "verify" || n.id == "report")
                        .cloned().collect();
                    let mut tail_ids = Vec::new();
                    for mut node in decomposition.nodes {
                        if node.id == "verify" || node.id == "report" {
                            continue;
                        }
                        node.id = format!("{prefix}-{}", node.id);
                        node.depends_on = node.depends_on.iter()
                            .map(|d| format!("{prefix}-{d}")).collect();
                        // First redirected node also waits for any
                        // already-completed research evidence.
                        if node.depends_on.is_empty() && outputs.contains_key("research") {
                            node.depends_on.push("research".into());
                        }
                        tail_ids.push(node.id.clone());
                        new_nodes.push(node);
                    }
                    for node in &mut new_nodes {
                        if node.id == "verify" {
                            node.depends_on = tail_ids.clone();
                        }
                    }
                    if plan_levels(&new_nodes).is_ok() {
                        nodes = new_nodes;
                    } else {
                        push(&mut timeline, "control", None, "redirect-rejected",
                             "redirected plan invalid; keeping current plan".into());
                    }
                }
                ControlSignal::Interrupt { objective } => {
                    state.priority = Priority::Interrupt;
                    redirect_is_interrupt = true;
                    // Land in this same control pass, ahead of
                    // any other queued signals.
                    signals.insert(0, ControlSignal::Redirect { objective });
                    push(&mut timeline, "control", None, "interrupt",
                         "user interrupt preempted the current plan".into());
                }
                ControlSignal::IncreaseBudget { extra_steps, extra_cost_units, extra_wall_secs } => {
                    state.budget.max_steps += extra_steps;
                    state.budget.max_cost_units += extra_cost_units;
                    state.budget.max_wall_secs += extra_wall_secs;
                    push(&mut timeline, "control", None, "budget",
                         format!("budget raised to steps={} cost={} wall_secs={}",
                                 state.budget.max_steps, state.budget.max_cost_units,
                                 state.budget.max_wall_secs));
                }
            }
            if status.is_some() {
                break;
            }
        }
        if status.is_some() {
            break;
        }

        // ---- ready set
        let pending: Vec<PlanNode> = nodes.iter()
            .filter(|n| !outputs.contains_key(&n.id) && !failed.contains_key(&n.id))
            .cloned().collect();
        if pending.is_empty() {
            break;
        }
        let ready: Vec<PlanNode> = pending.iter()
            .filter(|n| n.depends_on.iter().all(|d| outputs.contains_key(d)))
            .cloned().collect();
        if ready.is_empty() {
            // Blocked by failures (or a cycle plan_levels missed
            // after replanning): fail the blocked nodes honestly.
            for node in &pending {
                let blocked_by: Vec<&String> = node.depends_on.iter()
                    .filter(|d| failed.contains_key(*d)).collect();
                if !blocked_by.is_empty() {
                    failed.insert(node.id.clone(),
                        format!("blocked: dependency failed ({})",
                                blocked_by.iter().map(|s| s.as_str())
                                    .collect::<Vec<_>>().join(",")));
                    push(&mut timeline, "execute", Some(&node.id), "blocked",
                         "dependency failed".into());
                }
            }
            if pending.iter().all(|n| failed.contains_key(&n.id)) {
                break;
            }
            // Remaining pending form a cycle introduced by replan.
            for node in &pending {
                if !failed.contains_key(&node.id) {
                    failed.insert(node.id.clone(), "blocked: dependency cycle".into());
                }
            }
            break;
        }

        // ---- gates: instruction, approval, sensitive, watch
        let mut runnable: Vec<PlanNode> = Vec::new();
        let mut waiting: Vec<(String, String)> = Vec::new();
        for node in ready {
            let side = node.action.side_effect() != SideEffect::ReadOnly;
            let sensitive = sensitive_reasons(&node.action);
            if !spec.instruction_complete && side && spec.mode != ExecutionMode::Guide {
                waiting.push((node.id.clone(), "instruction".into()));
            } else if spec.mode == ExecutionMode::Guide {
                runnable.push(node);
            } else if !sensitive.is_empty() && !state.approved.contains(&node.id) {
                let review = format!("{}: {}", node.id, sensitive.join("; "));
                if !sensitive_reviews.contains(&review) {
                    sensitive_reviews.push(review);
                }
                waiting.push((node.id.clone(), "sensitive".into()));
            } else if side && spec.mode == ExecutionMode::Watch
                && !state.approved.contains(&node.id) {
                waiting.push((node.id.clone(), "watch".into()));
            } else if side && spec.approval == ApprovalPolicy::RequireApproval
                && !state.approved.contains(&node.id) {
                waiting.push((node.id.clone(), "approval".into()));
            } else {
                runnable.push(node);
            }
        }
        if runnable.is_empty() && !waiting.is_empty() {
            pending_approvals = waiting.iter().map(|(id, _)| id.clone()).collect();
            let kind = waiting[0].1.as_str();
            status = Some(match kind {
                "instruction" => RunStatus::PausedForInstruction,
                "watch" => RunStatus::PausedTakeover,
                _ => RunStatus::PausedForApproval,
            });
            push(&mut timeline, "approval", None, "paused", format!(
                "awaiting {kind}: {}", pending_approvals.join(",")));
            break;
        }

        // ---- budget gate (shrink the chunk to what fits)
        let elapsed_ms = base_elapsed_ms + started.elapsed().as_millis() as u64;
        if elapsed_ms > state.budget.max_wall_secs.saturating_mul(1000) {
            status = Some(RunStatus::PausedBudget);
            push(&mut timeline, "budget", None, "paused", format!(
                "wall budget exhausted: elapsed_ms={elapsed_ms} max_wall_secs={}",
                state.budget.max_wall_secs));
            break;
        }
        let mut chunk: Vec<PlanNode> = Vec::new();
        let mut chunk_cost = 0u64;
        for node in runnable.into_iter().take(spec.max_parallel.max(1)) {
            let cost = action_cost(&node.action);
            if usage.steps + chunk.len() + 1 > state.budget.max_steps
                || usage.cost_units + chunk_cost + cost > state.budget.max_cost_units {
                break;
            }
            chunk_cost += cost;
            chunk.push(node);
        }
        if chunk.is_empty() {
            status = Some(RunStatus::PausedBudget);
            push(&mut timeline, "budget", None, "paused", format!(
                "step/cost budget exhausted: steps={}/{} cost={}/{}",
                usage.steps, state.budget.max_steps,
                usage.cost_units, state.budget.max_cost_units));
            break;
        }

        // ---- parallel role subagents
        peak_parallel = peak_parallel.max(chunk.len());
        let prior = outputs.clone();
        let guide = spec.mode == ExecutionMode::Guide;
        let results: Vec<(PlanNode, Result<String, String>, usize)> =
            std::thread::scope(|scope| {
                // Retry headroom: every chunk node already reserved
                // one step/cost in the budget gate; a second attempt
                // for all of them must also fit, else no retries.
                let retry_allowed = !guide
                    && usage.steps + chunk.len() * 2 <= state.budget.max_steps
                    && usage.cost_units + chunk_cost * 2 <= state.budget.max_cost_units;
                let handles: Vec<_> = chunk.iter().map(|node| {
                    let prior = &prior;
                    scope.spawn(move || {
                        if guide && node.action.side_effect() != SideEffect::ReadOnly {
                            return (node.clone(), Ok(guide_instruction(node)), 1);
                        }
                        // One repair retry for transient tool failures,
                        // only when the budget gate reserved room for it
                        // (wave 20: a retry must never push usage past
                        // max_steps / max_cost_units).
                        let max_attempts = if retry_allowed { 2 } else { 1 };
                        let mut attempt = 0;
                        loop {
                            attempt += 1;
                            match execute_action(spec, &node.action, prior) {
                                Ok(out) => return (node.clone(), Ok(out), attempt),
                                Err(_) if attempt < max_attempts => {}
                                Err(e) => return (node.clone(), Err(e), attempt),
                            }
                        }
                    })
                }).collect();
                handles.into_iter().enumerate().map(|(i, h)| {
                    h.join().unwrap_or_else(|_| {
                        (chunk[i].clone(), Err("subagent thread panicked".into()), 1)
                    })
                }).collect()
            });

        for (node, result, attempts) in results {
            usage.steps += attempts;
            usage.cost_units += action_cost(&node.action) * attempts as u64;
            match result {
                Ok(out) => {
                    push(&mut timeline, "execute", Some(&node.id), "ok", format!(
                        "role={} connector={} attempts={attempts} output_chars={}",
                        node.role().as_str(), node.action.connector_id(), out.len()));
                    let written = match &node.action {
                        Action::WriteFile { path, content } =>
                            Some((path.clone(), content.clone())),
                        Action::Task { instruction } =>
                            match interpret_clause(spec, instruction) {
                                Some(Action::WriteFile { path, content }) =>
                                    Some((path, content)),
                                // Wave 21: after a code-edit task runs,
                                // re-interpreting it yields
                                // already-satisfied, not the write.
                                // Recover the artifact from the node's
                                // own "wrote <path> ... changed=true"
                                // output and the file now on disk.
                                _ => out.strip_prefix("wrote ")
                                    .and_then(|rest| rest.split_whitespace().next())
                                    .filter(|_| out.contains("changed=true"))
                                    .and_then(|path| {
                                        let full = confined_path(
                                            &spec.workspace, path).ok()?;
                                        let content = std::fs::read_to_string(&full).ok()?;
                                        Some((path.to_string(), content))
                                    }),
                            },
                        _ => None,
                    };
                    if let Some((path, content)) = &written {
                        // An unchanged write is not a deliverable.
                        if !guide && !out.contains("changed=false") {
                            artifacts.retain(|a| &a.path != path);
                            artifacts.push(Artifact {
                                path: path.clone(),
                                bytes: content.len(),
                                fingerprint: fingerprint(content),
                            });
                        }
                    }
                    if node.id.ends_with("-replan-note") {
                        degraded_nodes.push(node.id.clone());
                    }
                    outputs.insert(node.id.clone(), out);
                }
                Err(error) => {
                    // Replanning on failure, bounded.
                    let replacement = if usage.replans < spec.max_replans
                        && !node.id.contains("-replan") {
                        replan_on_failure(&node, &error)
                    } else {
                        None
                    };
                    match replacement {
                        Some(replacements) => {
                            usage.replans += 1;
                            replanned_nodes.push(node.id.clone());
                            let tail: Vec<String> = replacements.iter()
                                .filter(|r| !replacements.iter()
                                    .any(|o| o.depends_on.contains(&r.id)))
                                .map(|r| r.id.clone()).collect();
                            push(&mut timeline, "replan", Some(&node.id), "replanned",
                                 format!("error={} replacement={}",
                                         redact_secrets(&error).chars().take(160)
                                             .collect::<String>(),
                                         replacements.iter().map(|r| r.id.as_str())
                                             .collect::<Vec<_>>().join(",")));
                            // The failed node is superseded: mark it
                            // done-with-replan so dependents rewire
                            // to the replacement tail instead.
                            outputs.insert(node.id.clone(), format!(
                                "replanned after failure: {}",
                                redact_secrets(&error).chars().take(200).collect::<String>()));
                            for other in &mut nodes {
                                if other.depends_on.contains(&node.id) {
                                    other.depends_on.retain(|d| d != &node.id);
                                    other.depends_on.extend(tail.iter().cloned());
                                }
                            }
                            nodes.extend(replacements);
                        }
                        None => {
                            push(&mut timeline, "execute", Some(&node.id), "failed",
                                 format!("role={} attempts={attempts}",
                                         node.role().as_str()));
                            failed.insert(node.id.clone(), redact_secrets(&error));
                        }
                    }
                }
            }
        }
        if spec.mode != ExecutionMode::Guide {
            save_state(&mut checkpoint, &nodes, &outputs, &usage, &artifacts)?;
        }
        point(&spec.bug_monitor, EventKind::Orchestration, "agent-core-level",
              if failed.is_empty() { Outcome::Ok } else { Outcome::Failed },
              if failed.is_empty() { None }
              else { Some(Cause::new("AGENT_CORE_NODE_FAILED_INTERNAL")) },
              None, |e| e.detail_int("nodes_done", outputs.len() as i64));
    }

    let mut status = status.unwrap_or_else(|| {
        if spec.mode == ExecutionMode::Guide && failed.is_empty() {
            RunStatus::Guided
        } else if failed.is_empty() {
            RunStatus::Completed
        } else {
            RunStatus::Failed
        }
    });

    // Acceptance gate (wave 21): completion is claimed only if
    // synthesized + user criteria pass over real evidence. Empty
    // acceptance can no longer vacuously pass an execution goal.
    let mut acceptance_evidence = Vec::new();
    let mut false_completion_blocked = false;
    if matches!(status, RunStatus::Completed | RunStatus::Failed
        | RunStatus::VerificationFailed)
    {
        acceptance_evidence = completion_gate(
            &state.objective, &nodes, &outputs, &artifacts,
            &degraded_nodes, &state.acceptance);
        let passed = !acceptance_evidence.is_empty()
            && acceptance_evidence.iter().all(|e| e.passed);
        push(&mut timeline, "verify", None,
             if passed { "ok" } else { "failed" },
             format!("acceptance criteria={} passed={}",
                     acceptance_evidence.len(),
                     acceptance_evidence.iter().filter(|e| e.passed).count()));
        if status == RunStatus::Completed && !passed {
            false_completion_blocked = true;
            status = RunStatus::VerificationFailed;
            failed.insert("acceptance".into(), acceptance_evidence.iter()
                .filter(|e| !e.passed)
                .map(|e| format!("{} ({})", e.criterion, e.evidence))
                .collect::<Vec<_>>().join("; "));
            push(&mut timeline, "verify", None, "false_completion_blocked",
                 "goal would have completed without required evidence; \
                  downgraded to verification_failed".into());
        }
    }

    usage.elapsed_ms = base_elapsed_ms + started.elapsed().as_millis() as u64;
    if spec.mode != ExecutionMode::Guide {
        save_state(&mut checkpoint, &nodes, &outputs, &usage, &artifacts)?;
    }

    let next_manual_step = match status {
        RunStatus::PausedForApproval => Some(format!(
            "review and approve node(s) {} (sensitive reviews: {}), then resume",
            pending_approvals.join(", "),
            if sensitive_reviews.is_empty() { "none".into() }
            else { sensitive_reviews.join(" | ") })),
        RunStatus::PausedForInstruction => Some(
            "finish the instruction, then resume; read-only research is already done".into()),
        RunStatus::PausedBudget => Some(format!(
            "raise the budget (steps {}/{}, cost {}/{}, wall {}s) and resume; \
             usage is checkpointed and will not reset",
            usage.steps, state.budget.max_steps, usage.cost_units,
            state.budget.max_cost_units, state.budget.max_wall_secs)),
        RunStatus::PausedTakeover => Some(format!(
            "you have control; completed nodes are checkpointed. Approve {} or edit \
             the workspace yourself, then resume",
            if pending_approvals.is_empty() { "the next step".into() }
            else { pending_approvals.join(", ") })),
        RunStatus::Paused => Some("resume when ready; progress is checkpointed".into()),
        RunStatus::Cancelled => Some(
            "goal cancelled; clear_checkpoint before starting it again".into()),
        RunStatus::Guided => Some(
            "follow the GUIDE steps yourself, or re-run in do mode to execute them".into()),
        RunStatus::Failed | RunStatus::VerificationFailed => Some(format!(
            "inspect failed node(s) {} and the timeline, fix the cause, then resume{}",
            failed.keys().cloned().collect::<Vec<_>>().join(", "),
            if false_completion_blocked {
                "; completion was blocked for missing evidence - approve \
                 edit_code/test_code, supply typed edit+test nodes or a \
                 connected model, or clear the checkpoint and plan a new goal"
            } else { "" })),
        RunStatus::Completed => None,
    };

    let mut proven = vec![
        format!("goal intake validated and routed ({:?})", route.kind),
        format!("plan DAG executed: {} nodes, peak parallel {} role subagents",
                nodes.len(), peak_parallel),
        "monitor timeline recorded for every phase".into(),
    ];
    if outputs.contains_key("research") {
        proven.push("bounded local research with ranked file/line evidence".into());
    }
    if !recovered.is_empty() {
        proven.push(format!("checkpoint recovery resumed {} nodes", recovered.len()));
    }
    if !replanned_nodes.is_empty() {
        proven.push(format!("failure replanning recovered: {}",
                            replanned_nodes.join(",")));
    }
    if !artifacts.is_empty() {
        proven.push(format!("artifacts written: {}",
            artifacts.iter().map(|a| a.path.as_str()).collect::<Vec<_>>().join(",")));
    }
    if status == RunStatus::Completed
        && !acceptance_evidence.is_empty()
        && acceptance_evidence.iter().all(|e| e.passed)
    {
        proven.push(format!(
            "acceptance verification passed over real node outputs ({} criteria with evidence)",
            acceptance_evidence.len()));
    }
    if false_completion_blocked {
        // Explicitly unproven, in the report and the monitor.
        push(&mut timeline, "report", None, "false_completion_blocked",
             "no completion claimed: required edit/test/artifact evidence missing".into());
    }
    push(&mut timeline, "report", None, "ok", format!("status={status:?}"));

    let report = AgentReport {
        status,
        goal_fingerprint: spec.fingerprint(),
        route,
        plan: nodes.iter().map(|n| format!(
            "{} role={} deps=[{}] {}", n.id, n.role().as_str(),
            n.depends_on.join(","), n.title)).collect(),
        node_outputs: outputs,
        failed_nodes: failed,
        pending_approvals,
        peak_parallel,
        recovered_nodes: recovered,
        timeline,
        proven,
        unproven: {
            let mut unproven = honest_unproven(&degraded_nodes, spec.mode);
            if false_completion_blocked {
                unproven.push(
                    "goal outcome itself: required edit/test/artifact evidence \
                     was missing, so completion was blocked (false-completion guard)"
                        .into());
            }
            unproven
        },
        objective: state.objective.clone(),
        mode: spec.mode,
        priority: state.priority,
        usage,
        budget: state.budget,
        artifacts,
        role_assignments: nodes.iter()
            .map(|n| (n.id.clone(), n.role().as_str().to_string())).collect(),
        replanned_nodes,
        degraded_nodes,
        sensitive_reviews,
        acceptance_evidence,
        assumptions: state.assumptions.clone(),
        feedback_applied: state.feedback_applied.clone(),
        custom_instructions_applied: custom_instructions,
        decomposition_source: decomposition_source.to_string(),
        next_manual_step,
    };
    remember_run(spec, &report);
    // Monitor honesty (wave 21): a blocked false completion and
    // any failed/verification-failed run are recorded as Failed
    // with a cause, never as ok/observed. Paused/guided states
    // stay Observed - they claim nothing.
    point(&spec.bug_monitor, EventKind::Orchestration, "agent-core-run",
          match report.status {
              RunStatus::Completed => Outcome::Ok,
              RunStatus::Failed | RunStatus::VerificationFailed => Outcome::Failed,
              _ => Outcome::Observed,
          },
          if false_completion_blocked {
              Some(Cause::new("AGENT_CORE_FALSE_COMPLETION_BLOCKED"))
          } else if matches!(report.status,
              RunStatus::Failed | RunStatus::VerificationFailed) {
              Some(Cause::new("AGENT_CORE_ACCEPTANCE_GATE_FAILED"))
          } else {
              None
          },
          None,
          |e| e.detail_int("nodes_done", report.node_outputs.len() as i64)
              .detail_int("acceptance_criteria",
                          report.acceptance_evidence.len() as i64)
              .detail_int("false_completion_blocked",
                          i64::from(false_completion_blocked)));
    Ok(report)
}

// ---------------------------------------------------------------- scheduling

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ScheduledGoal {
    pub id: String,
    pub objective: String,
    /// Recurrence in seconds; `None` means one-shot.
    pub every_secs: Option<u64>,
    pub next_due_unix: u64,
    pub enabled: bool,
    pub runs: u64,
}

/// Persisted schedule store (JSON in the state dir). Due execution
/// is [`run_due_schedules`]: the host loop (serve/cron) calls it;
/// this core never spawns a background daemon by itself.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScheduleStore {
    pub jobs: Vec<ScheduledGoal>,
    /// User priority per job id; interrupt jobs run first.
    #[serde(default)]
    pub priorities: BTreeMap<String, Priority>,
}

impl ScheduleStore {
    pub fn load(state_dir: &Path) -> Result<Self, String> {
        let path = state_dir.join("agent-schedule.json");
        if !path.exists() {
            return Ok(Self::default());
        }
        let text = std::fs::read_to_string(&path).map_err(|e| format!("schedule read: {e}"))?;
        serde_json::from_str(&text).map_err(|e| format!("schedule corrupt: {e}"))
    }

    pub fn save(&self, state_dir: &Path) -> Result<(), String> {
        std::fs::create_dir_all(state_dir).map_err(|e| format!("state dir: {e}"))?;
        let tmp = state_dir.join("agent-schedule.json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self).map_err(|e| e.to_string())?)
            .map_err(|e| format!("schedule write: {e}"))?;
        std::fs::rename(&tmp, state_dir.join("agent-schedule.json"))
            .map_err(|e| format!("schedule rename: {e}"))
    }

    pub fn add(&mut self, job: ScheduledGoal) -> Result<(), String> {
        if job.id.trim().is_empty() || self.jobs.iter().any(|j| j.id == job.id) {
            return Err(format!("duplicate or empty schedule id: {:?}", job.id));
        }
        if job.every_secs == Some(0) {
            return Err("every_secs must be at least 1".into());
        }
        if has_secret(&job.objective) {
            return Err("scheduled objective contains a detected secret".into());
        }
        self.jobs.push(job);
        Ok(())
    }

    pub fn set_priority(&mut self, id: &str, priority: Priority) {
        self.priorities.insert(id.to_string(), priority);
    }

    pub fn priority_of(&self, id: &str) -> Priority {
        self.priorities.get(id).copied().unwrap_or_default()
    }

    pub fn due(&self, now_unix: u64) -> Vec<String> {
        self.jobs.iter()
            .filter(|j| j.enabled && j.next_due_unix <= now_unix)
            .map(|j| j.id.clone())
            .collect()
    }

    /// Due jobs in execution order: user priority first
    /// (interrupt preempts), then earliest due.
    pub fn due_sorted(&self, now_unix: u64) -> Vec<String> {
        let mut due: Vec<&ScheduledGoal> = self.jobs.iter()
            .filter(|j| j.enabled && j.next_due_unix <= now_unix).collect();
        due.sort_by(|a, b| {
            self.priority_of(&b.id).cmp(&self.priority_of(&a.id))
                .then_with(|| a.next_due_unix.cmp(&b.next_due_unix))
                .then_with(|| a.id.cmp(&b.id))
        });
        due.into_iter().map(|j| j.id.clone()).collect()
    }

    /// Record a run: recurring jobs advance past `now` (no catch-up
    /// storm after downtime), one-shot jobs disable themselves.
    pub fn mark_ran(&mut self, id: &str, now_unix: u64) -> Result<(), String> {
        let job = self.jobs.iter_mut().find(|j| j.id == id)
            .ok_or_else(|| format!("unknown schedule id: {id}"))?;
        job.runs += 1;
        match job.every_secs {
            Some(every) => {
                while job.next_due_unix <= now_unix {
                    job.next_due_unix += every;
                }
            }
            None => job.enabled = false,
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DueRunOutcome {
    pub id: String,
    pub priority: Priority,
    /// `None` when the factory could not build the goal.
    pub status: Option<RunStatus>,
    pub detail: String,
}

/// Execute due scheduled goals in priority order. The factory
/// builds each goal's spec+plan (workspace, approvals, budget);
/// terminal outcomes are marked ran, paused outcomes stay due so
/// the next host tick resumes them from checkpoint.
pub fn run_due_schedules<F>(
    store: &mut ScheduleStore,
    state_dir: &Path,
    now_unix: u64,
    max_jobs: usize,
    mut factory: F,
) -> Result<Vec<DueRunOutcome>, String>
where
    F: FnMut(&ScheduledGoal) -> Result<(GoalSpec, Vec<PlanNode>), String>,
{
    let due_ids = store.due_sorted(now_unix);
    let mut outcomes = Vec::new();
    for id in due_ids.into_iter().take(max_jobs.max(1)) {
        let Some(job) = store.jobs.iter().find(|j| j.id == id).cloned() else {
            continue;
        };
        let priority = store.priority_of(&id);
        match factory(&job).and_then(|(spec, nodes)| run_goal(&spec, nodes)) {
            Ok(report) => {
                let terminal = report.status.is_terminal();
                outcomes.push(DueRunOutcome {
                    id: id.clone(),
                    priority,
                    status: Some(report.status),
                    detail: report.summary(),
                });
                if terminal {
                    store.mark_ran(&id, now_unix)?;
                }
            }
            Err(e) => outcomes.push(DueRunOutcome {
                id,
                priority,
                status: None,
                detail: redact_secrets(&e),
            }),
        }
    }
    store.save(state_dir)?;
    Ok(outcomes)
}

// ---------------------------------------------------------------- command adapter

pub struct GoalCommandOutput {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

pub const GOAL_COMMAND_HELP: &str = "\
goal - agent core 0-to-100 (provisional start, research, decompose, parallel\n\
       role subagents, tools, verify, replan, report)\n\
\n\
Usage: goal connectors [--json]            tool registry + honest availability\n\
       goal research --workspace DIR <query...>\n\
       goal decompose <objective...> [--json]   plan preview, nothing runs\n\
       goal schedule-list --state DIR [--json]\n\
       goal schedule-due --state DIR --now UNIX [--json]\n\
       goal memory-recall --state DIR <query...>\n\
       goal memory-forget --state DIR <key-or-query...>\n\
       goal instructions --state DIR [--add TEXT | --clear] [--json]\n\
       goal control --state DIR pause|cancel|takeover|redirect <objective...>|feedback <text...>\n\
\n\
Full goal execution is a crate/API call (run_goal / run_freeform_goal)\n\
because a plan carries typed actions; the CLI exposes read-only\n\
surfaces plus control/instruction/memory writes to the state dir.\n";

/// Command adapter in the planner/control pattern, so the binary
/// (and a future API/MCP lane) wires this in one call.
pub fn run_goal_command(args: &[String]) -> GoalCommandOutput {
    let out = |exit_code, stdout: String, stderr: String| {
        GoalCommandOutput { exit_code, stdout, stderr }
    };
    let json = args.iter().any(|a| a == "--json");
    let flag = |name: &str| args.windows(2)
        .find(|w| w[0] == name).map(|w| w[1].clone());
    let positional = |skip: usize, exclude: &[String]| -> Vec<String> {
        args.iter().skip(skip)
            .filter(|a| !a.starts_with("--") && !exclude.contains(a))
            .cloned().collect()
    };
    match args.first().map(String::as_str) {
        Some("connectors") | Some("tools") => {
            let catalog = connector_catalog();
            if json {
                out(0, serde_json::to_string_pretty(&catalog).unwrap_or_default(), String::new())
            } else {
                let lines = catalog.iter().map(|c| format!(
                    "{} available={} local_adapter={} approval={} caps=[{}] limit: {}",
                    c.id, c.available, c.local_adapter, c.requires_approval,
                    c.capabilities.join(","), c.limit,
                )).collect::<Vec<_>>().join("\n");
                out(0, lines, String::new())
            }
        }
        Some("research") => {
            let Some(workspace) = flag("--workspace") else {
                return out(2, String::new(), "research needs --workspace DIR".into());
            };
            let query = positional(1, std::slice::from_ref(&workspace));
            if query.is_empty() {
                return out(2, String::new(), "research needs a query".into());
            }
            let result = research_files(Path::new(&workspace), &query.join(" "));
            if json {
                out(0, serde_json::to_string_pretty(&result).unwrap_or_default(), String::new())
            } else {
                let mut text = format!(
                    "files_scanned={} citations={} skipped_sensitive={}",
                    result.files_scanned, result.citations.len(), result.skipped_sensitive);
                for e in &result.evidence {
                    text.push_str(&format!("\n{} score={} {}", e.locator, e.score, e.excerpt));
                }
                out(0, text, String::new())
            }
        }
        Some("decompose") => {
            let objective = positional(1, &[]).join(" ");
            if objective.trim().len() < 8 {
                return out(2, String::new(), "decompose needs an objective".into());
            }
            let decomposition = decompose_goal(&objective, &[]);
            if json {
                out(0, serde_json::to_string_pretty(&decomposition).unwrap_or_default(),
                    String::new())
            } else {
                let mut text = format!("source: {}\nrationale: {}",
                                       decomposition.source, decomposition.rationale);
                for node in &decomposition.nodes {
                    text.push_str(&format!("\n{} role={} deps=[{}] {}",
                        node.id, node.role().as_str(),
                        node.depends_on.join(","), node.title));
                }
                for q in &decomposition.questions {
                    text.push_str(&format!("\nquestion: {q}"));
                }
                out(0, text, String::new())
            }
        }
        Some("schedule-list") | Some("schedule-due") => {
            let Some(state) = flag("--state") else {
                return out(2, String::new(), "schedule commands need --state DIR".into());
            };
            match ScheduleStore::load(Path::new(&state)) {
                Ok(store) if args[0] == "schedule-due" => {
                    let now: u64 = flag("--now").and_then(|v| v.parse().ok()).unwrap_or(0);
                    let due = store.due_sorted(now);
                    if json {
                        out(0, serde_json::to_string_pretty(&due).unwrap_or_default(),
                            String::new())
                    } else {
                        out(0, due.join("\n"), String::new())
                    }
                }
                Ok(store) if json => out(0,
                    serde_json::to_string_pretty(&store).unwrap_or_default(), String::new()),
                Ok(store) => out(0, store.jobs.iter().map(|j| format!(
                    "{} enabled={} priority={:?} next_due={} every={:?} runs={}",
                    j.id, j.enabled, store.priority_of(&j.id),
                    j.next_due_unix, j.every_secs, j.runs,
                )).collect::<Vec<_>>().join("\n"), String::new()),
                Err(e) => out(1, String::new(), e),
            }
        }
        Some("memory-recall") => {
            let Some(state) = flag("--state") else {
                return out(2, String::new(), "memory-recall needs --state DIR".into());
            };
            let query = positional(1, std::slice::from_ref(&state)).join(" ");
            let mut found = recall_prior_runs(Path::new(&state), &query);
            found.extend(recall_facts(Path::new(&state), &query));
            out(0, serde_json::to_string_pretty(&found).unwrap_or_default(), String::new())
        }
        Some("memory-forget") => {
            let Some(state) = flag("--state") else {
                return out(2, String::new(), "memory-forget needs --state DIR".into());
            };
            let query = positional(1, std::slice::from_ref(&state)).join(" ");
            let runs = forget_prior_runs(Path::new(&state), &query).unwrap_or(0);
            let facts = forget_fact(Path::new(&state), &query).unwrap_or(0);
            out(0, format!("forgot runs={runs} facts={facts}"), String::new())
        }
        Some("instructions") => {
            let Some(state) = flag("--state") else {
                return out(2, String::new(), "instructions needs --state DIR".into());
            };
            let state = Path::new(&state);
            if args.iter().any(|a| a == "--clear") {
                return match clear_custom_instructions(state) {
                    Ok(()) => out(0, "custom instructions cleared".into(), String::new()),
                    Err(e) => out(1, String::new(), e),
                };
            }
            if let Some(text) = flag("--add") {
                return match add_custom_instruction(state, &text) {
                    Ok(()) => out(0, "custom instruction saved".into(), String::new()),
                    Err(e) => out(1, String::new(), e),
                };
            }
            let all = list_custom_instructions(state);
            if json {
                out(0, serde_json::to_string_pretty(&all).unwrap_or_default(), String::new())
            } else {
                out(0, all.join("\n"), String::new())
            }
        }
        Some("control") => {
            let Some(state) = flag("--state") else {
                return out(2, String::new(), "control needs --state DIR".into());
            };
            let rest = positional(1, std::slice::from_ref(&state));
            let signal = match rest.first().map(String::as_str) {
                Some("pause") => ControlSignal::Pause,
                Some("cancel") => ControlSignal::Cancel,
                Some("takeover") => ControlSignal::Takeover,
                Some("redirect") if rest.len() > 1 => ControlSignal::Redirect {
                    objective: rest[1..].join(" ") },
                Some("interrupt") if rest.len() > 1 => ControlSignal::Interrupt {
                    objective: rest[1..].join(" ") },
                Some("feedback") if rest.len() > 1 => ControlSignal::Feedback {
                    text: rest[1..].join(" ") },
                Some("approve") if rest.len() > 1 => ControlSignal::Approve {
                    node: rest[1].clone() },
                _ => return out(2, String::new(), GOAL_COMMAND_HELP.into()),
            };
            match write_control_signal(Path::new(&state), &signal) {
                Ok(()) => out(0, "control signal queued".into(), String::new()),
                Err(e) => out(1, String::new(), e),
            }
        }
        _ => out(2, String::new(), GOAL_COMMAND_HELP.into()),
    }
}
