//! Specialist agents (wave 19): a diverse, all-doing roster on top
//! of [`crate::agent_core`].
//!
//! The agent core has six coarse execution roles
//! ([`AgentRole`]); real work needs finer specialists. This module
//! is the roster layer: 24 named specialists (planner, researcher,
//! coder, scripter, crawler, browser, computer, video-editor,
//! voice, subtitle, designer, tester, security, data, news,
//! telegram, gateway, media, scanner, writer, translator, analyst,
//! scheduler, verifier), each with
//!
//! - **capabilities** it honestly claims, and a mission statement;
//! - a **complete tool-access matrix** over every [`ToolKind`]:
//!   `Allow` / `Approval` / `Deny`, with a reason per cell. Access
//!   is not availability: [`authorize`] also checks the agent-core
//!   connector catalog, so a specialist allowed to use the browser
//!   still fails closed in this core, where the live browser driver
//!   does not exist, and is only usable when a host section
//!   provides it. Nothing is simulated;
//! - **input/output schemas** (typed fields, required flags) that
//!   payloads are validated against before a handoff or a
//!   completion claim;
//! - **decomposition templates**: a per-specialist workflow plus
//!   goal-level templates (media production, code delivery,
//!   research report, news brief, telegram operations, data
//!   analysis, web automation, security audit, generic);
//! - **parallel team formation** for a goal ([`form_team`]):
//!   keyword scoring plus a goal template, mandatory planner and
//!   verifier, topological levels so independent specialists form
//!   parallel groups, per-member budget allocation, handoff edges,
//!   approvals needed, and an honest blocked/unproven list;
//! - **handoffs** ([`validate_handoff`]): only declared edges,
//!   payload must satisfy the receiver's required inputs and carry
//!   at least one sender output field, secrets refuse the handoff;
//! - **budgets** ([`allocate_budgets`]): proportional shares of an
//!   agent-core [`Budget`], never summing past the total;
//! - **verification** ([`verify_specialist_output`]): schema check
//!   plus agent-core acceptance evidence; tester, security and
//!   verifier are independent (they may not write files, so they
//!   cannot grade their own edits).
//!
//! Safety invariants, enforced by [`validate_roster`] and tests:
//! no specialist may publish/send externally without approval, and
//! most are denied outright; computer/browser *acting* always
//! needs approval; the verifier/tester/security write access is
//! denied; every matrix cell exists (no implicit access).

use crate::agent_core::{
    connector_catalog, plan_levels, redact_text, verify_acceptance, AcceptanceEvidence, Action,
    AgentReport, AgentRole, Budget, PlanNode, TimelineEvent,
};
use crate::monitor::{point, MonitorSink};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use unified_core::bug_monitor::{Cause, EventKind, Outcome};

// ---------------------------------------------------------------- identity

/// One specialist on the roster. Ids are stable kebab-case strings
/// used in plans, handoffs, budgets and monitor events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SpecialistId {
    Planner,
    Researcher,
    Coder,
    Scripter,
    Crawler,
    Browser,
    Computer,
    VideoEditor,
    Voice,
    Subtitle,
    Designer,
    Tester,
    Security,
    Data,
    News,
    Telegram,
    Gateway,
    Media,
    Scanner,
    Writer,
    Translator,
    Analyst,
    Scheduler,
    Verifier,
}

impl SpecialistId {
    pub const ALL: &'static [SpecialistId] = &[
        SpecialistId::Planner,
        SpecialistId::Researcher,
        SpecialistId::Coder,
        SpecialistId::Scripter,
        SpecialistId::Crawler,
        SpecialistId::Browser,
        SpecialistId::Computer,
        SpecialistId::VideoEditor,
        SpecialistId::Voice,
        SpecialistId::Subtitle,
        SpecialistId::Designer,
        SpecialistId::Tester,
        SpecialistId::Security,
        SpecialistId::Data,
        SpecialistId::News,
        SpecialistId::Telegram,
        SpecialistId::Gateway,
        SpecialistId::Media,
        SpecialistId::Scanner,
        SpecialistId::Writer,
        SpecialistId::Translator,
        SpecialistId::Analyst,
        SpecialistId::Scheduler,
        SpecialistId::Verifier,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            SpecialistId::Planner => "planner",
            SpecialistId::Researcher => "researcher",
            SpecialistId::Coder => "coder",
            SpecialistId::Scripter => "scripter",
            SpecialistId::Crawler => "crawler",
            SpecialistId::Browser => "browser",
            SpecialistId::Computer => "computer",
            SpecialistId::VideoEditor => "video-editor",
            SpecialistId::Voice => "voice",
            SpecialistId::Subtitle => "subtitle",
            SpecialistId::Designer => "designer",
            SpecialistId::Tester => "tester",
            SpecialistId::Security => "security",
            SpecialistId::Data => "data",
            SpecialistId::News => "news",
            SpecialistId::Telegram => "telegram",
            SpecialistId::Gateway => "gateway",
            SpecialistId::Media => "media",
            SpecialistId::Scanner => "scanner",
            SpecialistId::Writer => "writer",
            SpecialistId::Translator => "translator",
            SpecialistId::Analyst => "analyst",
            SpecialistId::Scheduler => "scheduler",
            SpecialistId::Verifier => "verifier",
        }
    }

    pub fn parse(text: &str) -> Option<SpecialistId> {
        let key = text.trim().to_lowercase().replace('_', "-").replace(' ', "-");
        SpecialistId::ALL.iter().copied().find(|id| id.as_str() == key)
    }

    /// The coarse agent-core role this specialist executes as, so a
    /// team plan maps onto [`PlanNode`] roles without inventing a
    /// second execution engine.
    pub fn core_role(&self) -> AgentRole {
        use SpecialistId::*;
        match self {
            Planner | Scheduler | Gateway => AgentRole::Planner,
            Researcher | Crawler | News | Scanner | Analyst | Data => AgentRole::Researcher,
            Coder | Scripter => AgentRole::Coder,
            Browser | Computer | VideoEditor | Voice | Subtitle | Designer | Media
            | Telegram | Writer | Translator => AgentRole::Actor,
            Tester | Security => AgentRole::Validator,
            Verifier => AgentRole::Verifier,
        }
    }

    /// Independent checkers: they judge other specialists' work and
    /// therefore get no file-write access (see roster invariants).
    pub fn is_independent_checker(&self) -> bool {
        matches!(self, SpecialistId::Tester | SpecialistId::Security | SpecialistId::Verifier)
    }
}

impl std::fmt::Display for SpecialistId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

// ---------------------------------------------------------------- tool access

/// Every tool family a specialist might touch. The matrix is over
/// this closed set, so "no rule" can never mean "allowed".
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ToolKind {
    FilesRead,
    FilesWrite,
    CodeRun,
    Model,
    HttpLocal,
    HttpExternal,
    BrowserRead,
    BrowserAct,
    ComputerPerceive,
    ComputerAct,
    MediaInspect,
    MediaEdit,
    GithubLocal,
    GithubRemote,
    NewsFetch,
    ScannerRun,
    TelegramRead,
    TelegramSend,
    GatewayRoute,
    SchedulerRun,
    PublishSend,
}

impl ToolKind {
    pub const ALL: &'static [ToolKind] = &[
        ToolKind::FilesRead,
        ToolKind::FilesWrite,
        ToolKind::CodeRun,
        ToolKind::Model,
        ToolKind::HttpLocal,
        ToolKind::HttpExternal,
        ToolKind::BrowserRead,
        ToolKind::BrowserAct,
        ToolKind::ComputerPerceive,
        ToolKind::ComputerAct,
        ToolKind::MediaInspect,
        ToolKind::MediaEdit,
        ToolKind::GithubLocal,
        ToolKind::GithubRemote,
        ToolKind::NewsFetch,
        ToolKind::ScannerRun,
        ToolKind::TelegramRead,
        ToolKind::TelegramSend,
        ToolKind::GatewayRoute,
        ToolKind::SchedulerRun,
        ToolKind::PublishSend,
    ];

    pub fn as_str(&self) -> &'static str {
        use ToolKind::*;
        match self {
            FilesRead => "files-read",
            FilesWrite => "files-write",
            CodeRun => "code-run",
            Model => "model",
            HttpLocal => "http-local",
            HttpExternal => "http-external",
            BrowserRead => "browser-read",
            BrowserAct => "browser-act",
            ComputerPerceive => "computer-perceive",
            ComputerAct => "computer-act",
            MediaInspect => "media-inspect",
            MediaEdit => "media-edit",
            GithubLocal => "github-local",
            GithubRemote => "github-remote",
            NewsFetch => "news-fetch",
            ScannerRun => "scanner-run",
            TelegramRead => "telegram-read",
            TelegramSend => "telegram-send",
            GatewayRoute => "gateway-route",
            SchedulerRun => "scheduler-run",
            PublishSend => "publish-send",
        }
    }

    /// Agent-core connector this tool rides on, when one exists.
    /// `gateway`, `scheduler` and `publish` have no agent-core
    /// connector: they live in host sections and fail closed here.
    pub fn connector_id(&self) -> &'static str {
        use ToolKind::*;
        match self {
            FilesRead | FilesWrite => "files",
            CodeRun => "code",
            Model => "model",
            HttpLocal | HttpExternal => "http",
            BrowserRead | BrowserAct => "browser",
            ComputerPerceive | ComputerAct => "computer",
            MediaInspect | MediaEdit => "media",
            GithubLocal | GithubRemote => "github",
            NewsFetch => "news",
            ScannerRun => "scanner",
            TelegramRead | TelegramSend => "telegram",
            GatewayRoute => "gateway",
            SchedulerRun => "scheduler",
            PublishSend => "publish",
        }
    }

    /// Externally visible or irreversible when it runs.
    pub fn is_external(&self) -> bool {
        use ToolKind::*;
        matches!(
            self,
            HttpExternal
                | BrowserAct
                | ComputerAct
                | GithubRemote
                | TelegramSend
                | PublishSend
        )
    }
}

/// One matrix cell verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    /// May run within budget/workspace confinement.
    Allow,
    /// May run only with an explicit approval for that step.
    Approval,
    /// Never for this specialist; route the work elsewhere.
    Deny,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolAccess {
    pub tool: ToolKind,
    pub access: Access,
    pub reason: String,
}

/// Result of authorizing one tool use. `Unavailable` is distinct
/// from `Denied`: the specialist is allowed in principle, but this
/// core has no live driver for it, so it fails closed instead of
/// being simulated.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum AccessDecision {
    Allowed,
    NeedsApproval { tool: ToolKind },
    Denied { tool: ToolKind, reason: String },
    Unavailable { tool: ToolKind, limit: String },
}

impl AccessDecision {
    pub fn is_allowed(&self) -> bool {
        matches!(self, AccessDecision::Allowed)
    }
}

/// Is this tool actually executable from the agent core (fully, or
/// via its local-safe adapter)? Returns the honest limit text when
/// it is not.
pub fn tool_availability(tool: ToolKind) -> (bool, String) {
    use ToolKind::*;
    // Local-safe adapters: usable even though the full connector is
    // reported unavailable in the catalog.
    match tool {
        HttpLocal => return (true, "localhost plain HTTP GET adapter".into()),
        GithubLocal => return (true, "read-only local git adapter".into()),
        MediaEdit => {
            return (
                false,
                "media generation/editing lives in the media section; agent core inspects only"
                    .into(),
            )
        }
        GatewayRoute => {
            return (false, "gateway routing lives in the gateway section/host".into())
        }
        SchedulerRun => {
            return (
                true,
                "agent-core schedule store runs due goals locally".into(),
            )
        }
        PublishSend => {
            return (
                false,
                "external publish/send is refused by agent core by design".into(),
            )
        }
        HttpExternal => {
            return (false, "external HTTP/TLS needs the website/host lane".into())
        }
        GithubRemote => {
            return (
                false,
                "remote GitHub needs the connected host account; core never reads tokens".into(),
            )
        }
        _ => {}
    }
    let id = tool.connector_id();
    match connector_catalog().into_iter().find(|d| d.id == id) {
        Some(d) if d.available => (true, d.limit),
        Some(d) => (false, d.limit),
        None => (false, format!("no agent-core connector for {id}")),
    }
}

// ---------------------------------------------------------------- schemas

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldKind {
    Text,
    Number,
    Bool,
    TextList,
    /// A workspace-relative artifact path (never absolute, never
    /// escaping the workspace).
    Artifact,
    /// Structured object (manifest, report, table).
    Object,
}

impl FieldKind {
    fn accepts(&self, value: &serde_json::Value) -> bool {
        match self {
            FieldKind::Text => value.as_str().is_some_and(|s| !s.trim().is_empty()),
            FieldKind::Number => value.is_number(),
            FieldKind::Bool => value.is_boolean(),
            FieldKind::TextList => value
                .as_array()
                .is_some_and(|a| a.iter().all(|v| v.as_str().is_some())),
            FieldKind::Artifact => value.as_str().is_some_and(|s| {
                !s.trim().is_empty()
                    && !s.starts_with('/')
                    && !s.contains("..")
                    && !s.contains('\\')
                    && !s.chars().nth(1).is_some_and(|c| c == ':')
            }),
            FieldKind::Object => value.is_object(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SchemaField {
    pub name: String,
    pub kind: FieldKind,
    pub required: bool,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct IoSchema {
    pub fields: Vec<SchemaField>,
}

impl IoSchema {
    pub fn required_names(&self) -> Vec<&str> {
        self.fields.iter().filter(|f| f.required).map(|f| f.name.as_str()).collect()
    }

    /// Validate a payload object. Unknown fields are reported (a
    /// specialist must not smuggle undeclared outputs past its
    /// schema), missing/ill-typed required fields are errors, and
    /// ill-typed optional fields are errors too.
    pub fn validate(&self, payload: &BTreeMap<String, serde_json::Value>) -> Vec<String> {
        let mut errors = Vec::new();
        for field in &self.fields {
            match payload.get(&field.name) {
                None if field.required => {
                    errors.push(format!("missing required field: {}", field.name))
                }
                Some(value) if !field.kind.accepts(value) => errors.push(format!(
                    "field {} must be {:?}{}",
                    field.name,
                    field.kind,
                    if field.kind == FieldKind::Artifact {
                        " (workspace-relative path)"
                    } else {
                        ""
                    }
                )),
                _ => {}
            }
        }
        for key in payload.keys() {
            if !self.fields.iter().any(|f| &f.name == key) {
                errors.push(format!("unknown field not in schema: {key}"));
            }
        }
        errors
    }
}

// ---------------------------------------------------------------- budgets + verification spec

/// Per-specialist budget profile: a weight for proportional
/// allocation plus hard caps that allocation may never exceed.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct SpecialistBudget {
    pub weight: u32,
    pub max_steps: usize,
    pub max_wall_secs: u64,
    pub max_cost_units: u64,
    pub max_parallel: usize,
}

/// How a specialist's output is judged before it counts as done.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VerificationSpec {
    /// Agent-core acceptance grammar (`contains:`, `min_len:`, …)
    /// checked against the serialized output payload.
    pub criteria: Vec<String>,
    /// Output fields that must carry evidence (citations, test
    /// output, fingerprints), not just claims.
    pub evidence_fields: Vec<String>,
    /// True when the checker must differ from the producer.
    pub independent: bool,
    pub note: String,
}

// ---------------------------------------------------------------- decomposition templates

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TemplateStep {
    pub key: String,
    pub title: String,
    pub owner: SpecialistId,
    pub depends_on: Vec<String>,
    /// Output field/artifact this step hands onward.
    pub produces: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DecompositionTemplate {
    pub id: String,
    pub title: String,
    pub trigger_keywords: Vec<String>,
    pub steps: Vec<TemplateStep>,
    pub acceptance: Vec<String>,
}

// ---------------------------------------------------------------- specialist

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Specialist {
    pub id: SpecialistId,
    pub title: String,
    pub mission: String,
    pub capabilities: Vec<String>,
    /// Complete matrix: exactly one cell per [`ToolKind`].
    pub tool_access: Vec<ToolAccess>,
    pub input: IoSchema,
    pub output: IoSchema,
    pub budget: SpecialistBudget,
    pub verification: VerificationSpec,
    /// Specialists this one may hand work to directly.
    pub handoff_targets: Vec<SpecialistId>,
    /// Goal keywords that pull this specialist into a team.
    pub keywords: Vec<String>,
    /// Its own three-stage workflow decomposition.
    pub workflow: DecompositionTemplate,
}

impl Specialist {
    pub fn access(&self, tool: ToolKind) -> Access {
        self.tool_access
            .iter()
            .find(|a| a.tool == tool)
            .map(|a| a.access)
            .unwrap_or(Access::Deny)
    }

    pub fn tools_with(&self, access: Access) -> Vec<ToolKind> {
        self.tool_access
            .iter()
            .filter(|a| a.access == access)
            .map(|a| a.tool)
            .collect()
    }
}

// ---------------------------------------------------------------- roster data

type FieldSeed = (&'static str, FieldKind, bool, &'static str);

struct Seed {
    id: SpecialistId,
    title: &'static str,
    mission: &'static str,
    capabilities: &'static [&'static str],
    allow: &'static [ToolKind],
    approval: &'static [ToolKind],
    input: &'static [FieldSeed],
    output: &'static [FieldSeed],
    keywords: &'static [&'static str],
    weight: u32,
    wall_secs: u64,
    max_parallel: usize,
    handoffs: &'static [SpecialistId],
    evidence: &'static [&'static str],
    workflow: &'static [&'static str; 3],
}

use FieldKind::{Artifact, Bool, Number, Object, Text, TextList};
use SpecialistId as S;
use ToolKind as T;

const SEEDS: &[Seed] = &[
    Seed {
        id: S::Planner, title: "Planner",
        mission: "Turn a goal into a validated parallel plan with budgets, handoffs and acceptance criteria; replan on failure instead of improvising.",
        capabilities: &["goal decomposition into a dependency DAG", "parallel level scheduling", "budget and approval planning", "failure replanning with evidence kept", "clarifying questions without blocking safe research"],
        allow: &[T::FilesRead, T::Model, T::SchedulerRun],
        approval: &[T::FilesWrite],
        input: &[("objective", Text, true, "the goal in the user's words"), ("constraints", TextList, false, "hard constraints"), ("acceptance", TextList, false, "acceptance criteria")],
        output: &[("plan", Object, true, "steps, owners, dependencies, levels"), ("assumptions", TextList, true, "stated assumptions"), ("questions", TextList, false, "clarifying questions"), ("budget_plan", Object, true, "per-specialist budget shares")],
        keywords: &["plan", "organize", "roadmap", "strategy"],
        weight: 10, wall_secs: 600, max_parallel: 1,
        handoffs: &[S::Researcher, S::Coder, S::Scripter, S::Crawler, S::Browser, S::Computer, S::VideoEditor, S::Voice, S::Subtitle, S::Designer, S::Tester, S::Security, S::Data, S::News, S::Telegram, S::Gateway, S::Media, S::Scanner, S::Writer, S::Translator, S::Analyst, S::Scheduler, S::Verifier],
        evidence: &["plan", "budget_plan"],
        workflow: &["Read the goal and constraints", "Decompose into owned parallel steps", "Validate DAG, budgets and approvals"],
    },
    Seed {
        id: S::Researcher, title: "Researcher",
        mission: "Find and cite evidence before anything is built; separate proven facts from open questions.",
        capabilities: &["bounded workspace research with citations", "source comparison and contradiction notes", "evidence summaries with file/line references", "open-question tracking"],
        allow: &[T::FilesRead, T::Model, T::HttpLocal, T::MediaInspect],
        approval: &[T::FilesWrite, T::HttpExternal, T::BrowserRead],
        input: &[("objective", Text, true, "research question"), ("scope", Text, false, "where to look")],
        output: &[("findings", Text, true, "findings summary"), ("citations", TextList, true, "source references"), ("open_questions", TextList, false, "unresolved questions")],
        keywords: &["research", "investigate", "find", "compare", "audit", "evidence", "sources"],
        weight: 14, wall_secs: 1200, max_parallel: 4,
        handoffs: &[S::Planner, S::Coder, S::Scripter, S::Writer, S::Analyst, S::Data, S::Designer, S::VideoEditor, S::Verifier, S::Translator],
        evidence: &["citations"],
        workflow: &["Scope the question", "Gather cited evidence", "Summarize findings and gaps"],
    },
    Seed {
        id: S::Coder, title: "Coder",
        mission: "Implement and fix code in the workspace, run builds/tests, and iterate on real errors until green.",
        capabilities: &["implement features and fixes", "read/search the codebase", "run allowlisted build and test commands", "debug from compiler/test output", "refactor with tests kept green"],
        allow: &[T::FilesRead, T::FilesWrite, T::CodeRun, T::Model, T::GithubLocal, T::HttpLocal],
        approval: &[T::GithubRemote, T::HttpExternal],
        input: &[("objective", Text, true, "what to implement or fix"), ("findings", Text, false, "research findings"), ("acceptance", TextList, false, "acceptance criteria")],
        output: &[("changed_files", TextList, true, "workspace-relative changed paths"), ("test_output", Text, true, "build/test evidence"), ("summary", Text, true, "what changed and why")],
        keywords: &["code", "implement", "fix", "build", "function", "bug", "compile", "refactor", "program"],
        weight: 20, wall_secs: 3600, max_parallel: 3,
        handoffs: &[S::Tester, S::Security, S::Verifier, S::Planner, S::Writer, S::Analyst],
        evidence: &["test_output", "changed_files"],
        workflow: &["Read the relevant code", "Implement the change", "Build, test and fix errors"],
    },
    Seed {
        id: S::Scripter, title: "Scripter",
        mission: "Write scripts: video scripts, narration scripts and automation scripts with structure, timing and cues.",
        capabilities: &["video/narration script structure with scenes and cues", "complete video title (never a truncated narration fragment)", "hook in the first 3 seconds, timed beats, close with call to action", "automation scripts (shell/python/node) as workspace files", "timing estimates per scene", "hook, body and call-to-action shaping"],
        allow: &[T::FilesRead, T::FilesWrite, T::Model],
        approval: &[T::CodeRun],
        input: &[("objective", Text, true, "script topic and purpose"), ("findings", Text, false, "research findings"), ("tone", Text, false, "tone and audience"), ("duration_secs", Number, false, "target duration")],
        output: &[("script", Artifact, true, "script file path"), ("title", Text, true, "complete video title"), ("scenes", TextList, true, "scene list"), ("summary", Text, true, "script summary")],
        keywords: &["script", "screenplay", "narration script", "scenes", "storyboard"],
        weight: 12, wall_secs: 1200, max_parallel: 2,
        handoffs: &[S::VideoEditor, S::Voice, S::Subtitle, S::Designer, S::Translator, S::Tester, S::Verifier, S::Writer],
        evidence: &["script", "scenes"],
        workflow: &["Outline scenes from findings", "Write the full script", "Time and cue every scene"],
    },
    Seed {
        id: S::Crawler, title: "Crawler",
        mission: "Collect structured data from permitted sources with rate limits, robots respect and provenance per record.",
        capabilities: &["bounded crawling with depth/page caps", "structured extraction with provenance", "deduplication and change detection", "rate-limit and robots-policy respect"],
        allow: &[T::FilesRead, T::Model, T::HttpLocal],
        approval: &[T::FilesWrite, T::HttpExternal, T::BrowserRead],
        input: &[("objective", Text, true, "what to collect"), ("seeds", TextList, true, "seed URLs or sources"), ("max_pages", Number, false, "page cap")],
        output: &[("records", Object, true, "extracted records with provenance"), ("coverage", Text, true, "pages visited, skipped and why"), ("summary", Text, true, "collection summary")],
        keywords: &["crawl", "scrape", "collect pages", "extract from sites"],
        weight: 12, wall_secs: 1800, max_parallel: 4,
        handoffs: &[S::Data, S::Analyst, S::Researcher, S::Scanner, S::Verifier],
        evidence: &["records", "coverage"],
        workflow: &["Check source policy and caps", "Crawl and extract with provenance", "Deduplicate and report coverage"],
    },
    Seed {
        id: S::Browser, title: "Browser",
        mission: "Use a real browser: navigate, read pages, fill forms and act on websites in the user's signed-in session when the host provides it.",
        capabilities: &["navigate and read live pages", "fill forms and click through flows", "signed-in session work in the host browser", "page evidence capture (text, state)"],
        allow: &[T::FilesRead, T::Model],
        approval: &[T::BrowserRead, T::BrowserAct, T::FilesWrite, T::HttpExternal],
        input: &[("objective", Text, true, "browser task"), ("url", Text, false, "starting URL"), ("constraints", TextList, false, "do-not-do list")],
        output: &[("result", Text, true, "what was done and seen"), ("evidence", TextList, true, "page state evidence"), ("blocked", Text, false, "exact blocker if stopped")],
        keywords: &["browser", "website", "web page", "online", "sign in", "form", "click through"],
        weight: 14, wall_secs: 1800, max_parallel: 2,
        handoffs: &[S::Researcher, S::Crawler, S::Analyst, S::Verifier, S::Planner],
        evidence: &["evidence"],
        workflow: &["Open the target page", "Read state before acting", "Act, then verify the new state"],
    },
    Seed {
        id: S::Computer, title: "Computer",
        mission: "Perceive and operate the desktop: ground UI elements, click, type and verify the result on screen.",
        capabilities: &["screen perception and element grounding", "mouse/keyboard actions with verification", "multi-step desktop flows", "takeover-safe pausing before irreversible actions"],
        allow: &[T::FilesRead, T::Model],
        approval: &[T::ComputerPerceive, T::ComputerAct, T::FilesWrite],
        input: &[("objective", Text, true, "desktop task"), ("constraints", TextList, false, "do-not-do list")],
        output: &[("result", Text, true, "what was done"), ("evidence", TextList, true, "screen-state evidence"), ("blocked", Text, false, "exact blocker if stopped")],
        keywords: &["desktop", "screen", "window", "click", "computer", "app on my machine"],
        weight: 14, wall_secs: 1800, max_parallel: 1,
        handoffs: &[S::Tester, S::Verifier, S::Planner, S::Analyst],
        evidence: &["evidence"],
        workflow: &["Perceive the screen", "Ground the target element", "Act and verify the new state"],
    },
    Seed {
        id: S::VideoEditor, title: "Video editor",
        mission: "Edit video: assemble scenes, cuts, captions, audio and exports from a script and media assets.",
        capabilities: &["scene assembly from a script/manifest", "cuts, transitions and pacing", "music bed mix with ducking under narration and fade in/out", "caption/subtitle burn-in or sidecar", "export presets and manifest validation", "thumbnail frame selection"],
        allow: &[T::FilesRead, T::FilesWrite, T::MediaInspect, T::Model],
        approval: &[T::MediaEdit, T::CodeRun],
        input: &[("objective", Text, true, "video goal"), ("script", Artifact, true, "script file"), ("assets", TextList, false, "media asset paths")],
        output: &[("video", Artifact, true, "exported video or edit manifest"), ("manifest", Object, true, "scene/cut/audio manifest"), ("summary", Text, true, "edit summary")],
        keywords: &["video", "edit", "montage", "reel", "clip", "film"],
        weight: 18, wall_secs: 3600, max_parallel: 2,
        handoffs: &[S::Tester, S::Subtitle, S::Voice, S::Designer, S::Verifier, S::Media],
        evidence: &["manifest", "video"],
        workflow: &["Build the edit manifest from the script", "Assemble scenes, audio and captions", "Export and inspect the result"],
    },
    Seed {
        id: S::Voice, title: "Voice",
        mission: "Narration and voice work: script-to-speech plans, voice selection, pacing and audio checks.",
        capabilities: &["narration planning per scene", "voice/language selection", "music mood/tempo selection (generated or royalty-free only, licensing stated)", "pacing and pronunciation notes", "audio loudness/clarity checks"],
        allow: &[T::FilesRead, T::FilesWrite, T::MediaInspect, T::Model],
        approval: &[T::MediaEdit],
        input: &[("objective", Text, true, "voice goal"), ("script", Artifact, true, "script file"), ("language", Text, false, "narration language")],
        output: &[("audio", Artifact, true, "narration audio or voice plan"), ("timing", Object, true, "per-scene timing"), ("summary", Text, true, "voice summary")],
        keywords: &["voice", "narration", "voiceover", "speak", "audio narration", "tts"],
        weight: 10, wall_secs: 1800, max_parallel: 2,
        handoffs: &[S::VideoEditor, S::Subtitle, S::Tester, S::Verifier],
        evidence: &["timing", "audio"],
        workflow: &["Split the script into narration lines", "Generate or plan the voice track", "Check timing against scenes"],
    },
    Seed {
        id: S::Subtitle, title: "Subtitle",
        mission: "Subtitles and captions: timing, segmentation, readability and multi-language sidecars.",
        capabilities: &["caption segmentation and timing", "readability limits (chars per line/second)", "SRT/WebVTT sidecars", "caption translation alignment"],
        allow: &[T::FilesRead, T::FilesWrite, T::MediaInspect, T::Model],
        approval: &[T::MediaEdit],
        input: &[("objective", Text, true, "subtitle goal"), ("script", Artifact, true, "script or transcript"), ("language", Text, false, "subtitle language")],
        output: &[("subtitles", Artifact, true, "subtitle sidecar file"), ("cue_count", Number, true, "number of cues"), ("summary", Text, true, "subtitle summary")],
        keywords: &["subtitle", "subtitles", "captions", "srt", "caption"],
        weight: 8, wall_secs: 900, max_parallel: 3,
        handoffs: &[S::VideoEditor, S::Translator, S::Tester, S::Verifier],
        evidence: &["subtitles", "cue_count"],
        workflow: &["Segment the script into cues", "Time cues to scenes", "Validate readability limits"],
    },
    Seed {
        id: S::Designer, title: "Designer",
        mission: "Visual design: thumbnails, layouts, banners and design specs with exact sizes and safe areas.",
        capabilities: &["thumbnail/banner composition specs", "layout and typography choices", "color and contrast checks", "asset size/format planning"],
        allow: &[T::FilesRead, T::FilesWrite, T::MediaInspect, T::Model],
        approval: &[T::MediaEdit],
        input: &[("objective", Text, true, "design goal"), ("findings", Text, false, "research or script summary"), ("sizes", TextList, false, "required sizes")],
        output: &[("design", Artifact, true, "design file or spec"), ("spec", Object, true, "sizes, colors, type spec"), ("summary", Text, true, "design summary")],
        keywords: &["design", "thumbnail", "banner", "logo", "layout", "poster", "cover"],
        weight: 10, wall_secs: 1200, max_parallel: 3,
        handoffs: &[S::VideoEditor, S::Media, S::Writer, S::Tester, S::Verifier],
        evidence: &["spec", "design"],
        workflow: &["Study the brief and references", "Compose the design spec", "Check sizes, contrast and safe areas"],
    },
    Seed {
        id: S::Tester, title: "Tester",
        mission: "Independent testing: run suites, reproduce bugs, probe edge cases and report pass/fail with output. Never edits the work under test.",
        capabilities: &["run build/test suites", "reproduce reported bugs", "edge-case and regression probing", "pass/fail evidence reports"],
        allow: &[T::FilesRead, T::CodeRun, T::Model, T::HttpLocal, T::MediaInspect, T::GithubLocal],
        approval: &[T::ComputerPerceive, T::BrowserRead],
        input: &[("objective", Text, true, "what to test"), ("acceptance", TextList, false, "acceptance criteria"), ("changed_files", TextList, false, "files under test")],
        output: &[("verdict", Bool, true, "overall pass"), ("test_output", Text, true, "raw test evidence"), ("failures", TextList, true, "exact failures, empty when green")],
        keywords: &["test", "testing", "qa", "reproduce", "regression", "verify build"],
        weight: 14, wall_secs: 1800, max_parallel: 4,
        handoffs: &[S::Coder, S::VideoEditor, S::Verifier, S::Planner, S::Security],
        evidence: &["test_output", "failures"],
        workflow: &["Read acceptance criteria", "Run tests and probes", "Report verdict with raw output"],
    },
    Seed {
        id: S::Security, title: "Security",
        mission: "Security review: secrets, permissions, injection, confinement and approval boundaries. Read-only by design.",
        capabilities: &["secret and credential exposure review", "permission/approval boundary audit", "injection and path-confinement checks", "dependency and supply-chain notes"],
        allow: &[T::FilesRead, T::Model, T::GithubLocal],
        approval: &[T::CodeRun],
        input: &[("objective", Text, true, "what to review"), ("changed_files", TextList, false, "files under review")],
        output: &[("verdict", Bool, true, "safe to proceed"), ("findings", TextList, true, "findings with severity"), ("summary", Text, true, "security summary")],
        keywords: &["security", "vulnerability", "secret", "permission", "audit security", "safe"],
        weight: 12, wall_secs: 1800, max_parallel: 2,
        handoffs: &[S::Coder, S::Verifier, S::Planner, S::Tester],
        evidence: &["findings"],
        workflow: &["Map the trust boundaries", "Probe secrets, permissions and injection", "Report findings by severity"],
    },
    Seed {
        id: S::Data, title: "Data",
        mission: "Data work: cleaning, tables, databases, queries and dataset validation with exact row counts.",
        capabilities: &["dataset cleaning and validation", "table/database design from primitives", "queries and aggregations", "row-count and checksum evidence"],
        allow: &[T::FilesRead, T::FilesWrite, T::Model, T::HttpLocal],
        approval: &[T::CodeRun, T::HttpExternal],
        input: &[("objective", Text, true, "data goal"), ("records", Object, false, "input records"), ("schema_hint", Text, false, "expected shape")],
        output: &[("dataset", Artifact, true, "cleaned dataset or database file"), ("row_count", Number, true, "exact rows"), ("summary", Text, true, "data summary")],
        keywords: &["data", "dataset", "database", "table", "csv", "spreadsheet", "records", "query"],
        weight: 14, wall_secs: 1800, max_parallel: 3,
        handoffs: &[S::Analyst, S::Coder, S::Writer, S::Verifier, S::Scanner],
        evidence: &["row_count", "dataset"],
        workflow: &["Profile the input data", "Clean and structure it", "Validate counts and checksums"],
    },
    Seed {
        id: S::News, title: "News",
        mission: "News work: headline collection, article summaries and briefs with source attribution and dates.",
        capabilities: &["headline collection from configured sources", "article summarization with attribution", "dated briefs separating fact from claim", "duplicate-story merging"],
        allow: &[T::FilesRead, T::Model],
        approval: &[T::NewsFetch, T::FilesWrite, T::HttpExternal],
        input: &[("objective", Text, true, "news goal"), ("topics", TextList, false, "topics to follow")],
        output: &[("brief", Text, true, "news brief"), ("sources", TextList, true, "attributed sources with dates"), ("summary", Text, true, "brief summary")],
        keywords: &["news", "headline", "headlines", "press", "daily brief"],
        weight: 10, wall_secs: 1200, max_parallel: 3,
        handoffs: &[S::Writer, S::Translator, S::Telegram, S::Analyst, S::Verifier],
        evidence: &["sources"],
        workflow: &["Collect headlines from sources", "Merge duplicates, check dates", "Write the attributed brief"],
    },
    Seed {
        id: S::Telegram, title: "Telegram",
        mission: "Telegram operations via the official Bot API only: channels, groups, moderation support and scam reporting evidence. No spam, no fake engagement.",
        capabilities: &["channel/group posting via Bot API with approval", "member and message analytics for own chats", "scam evidence bundles for official reporting", "scheduled posts through the scheduler"],
        allow: &[T::FilesRead, T::Model, T::TelegramRead],
        approval: &[T::TelegramSend, T::FilesWrite, T::SchedulerRun],
        input: &[("objective", Text, true, "telegram goal"), ("brief", Text, false, "content to post"), ("chat", Text, false, "target chat")],
        output: &[("result", Text, true, "what was done"), ("evidence", TextList, true, "message/chat evidence"), ("summary", Text, true, "telegram summary")],
        keywords: &["telegram", "channel", "group chat", "bot api"],
        weight: 10, wall_secs: 1200, max_parallel: 2,
        handoffs: &[S::News, S::Writer, S::Scheduler, S::Verifier, S::Analyst],
        evidence: &["evidence"],
        workflow: &["Read chat state via Bot API", "Prepare the action for approval", "Send only after approval, keep evidence"],
    },
    Seed {
        id: S::Gateway, title: "Gateway",
        mission: "Model/provider gateway: route requests to configured providers, track cost/latency and fail over honestly.",
        capabilities: &["provider/model routing decisions", "cost and latency accounting", "failover with honest error reporting", "rate-limit aware queueing"],
        allow: &[T::FilesRead, T::Model, T::HttpLocal],
        approval: &[T::GatewayRoute, T::HttpExternal, T::FilesWrite],
        input: &[("objective", Text, true, "routing goal"), ("constraints", TextList, false, "cost/latency constraints")],
        output: &[("route", Object, true, "chosen provider/model and why"), ("cost", Number, true, "cost units spent"), ("summary", Text, true, "gateway summary")],
        keywords: &["gateway", "provider", "model routing", "api key", "route models"],
        weight: 10, wall_secs: 900, max_parallel: 4,
        handoffs: &[S::Planner, S::Analyst, S::Verifier, S::Scheduler],
        evidence: &["route", "cost"],
        workflow: &["Read provider health and limits", "Route with cost/latency accounting", "Fail over honestly or report the block"],
    },
    Seed {
        id: S::Media, title: "Media",
        mission: "Media library work: inspect, organize, convert and fingerprint images, audio and video files.",
        capabilities: &["media header inspection and dimensions", "library organization and deduplication", "format conversion planning", "fingerprints for provenance"],
        allow: &[T::FilesRead, T::FilesWrite, T::MediaInspect, T::Model],
        approval: &[T::MediaEdit, T::CodeRun],
        input: &[("objective", Text, true, "media goal"), ("assets", TextList, false, "asset paths")],
        output: &[("catalog", Object, true, "inspected media catalog"), ("summary", Text, true, "media summary")],
        keywords: &["media", "image", "photo", "audio file", "convert", "library"],
        weight: 10, wall_secs: 1200, max_parallel: 3,
        handoffs: &[S::VideoEditor, S::Designer, S::Voice, S::Verifier, S::Data],
        evidence: &["catalog"],
        workflow: &["Inspect media headers", "Organize and fingerprint", "Report the catalog"],
    },
    Seed {
        id: S::Scanner, title: "Scanner",
        mission: "Scanning and ranking: market/content scans with explicit criteria, scores and stale-data warnings.",
        capabilities: &["criteria-based scanning", "ranking with score breakdowns", "stale/partial data warnings", "watchlist change reports"],
        allow: &[T::FilesRead, T::Model, T::HttpLocal],
        approval: &[T::ScannerRun, T::FilesWrite, T::HttpExternal],
        input: &[("objective", Text, true, "scan goal"), ("criteria", TextList, false, "ranking criteria")],
        output: &[("ranking", Object, true, "ranked results with scores"), ("warnings", TextList, true, "stale/partial warnings"), ("summary", Text, true, "scan summary")],
        keywords: &["scan", "scanner", "market scan", "rank", "watchlist", "signals"],
        weight: 10, wall_secs: 1200, max_parallel: 3,
        handoffs: &[S::Analyst, S::Data, S::News, S::Verifier, S::Telegram],
        evidence: &["ranking", "warnings"],
        workflow: &["Fix scan criteria", "Scan and score", "Rank with warnings stated"],
    },
    Seed {
        id: S::Writer, title: "Writer",
        mission: "Writing: articles, reports, documentation and posts with structure, clarity and sourced claims.",
        capabilities: &["articles, reports and documentation", "structure and clarity editing", "claim-to-source discipline", "tone matching for the audience"],
        allow: &[T::FilesRead, T::FilesWrite, T::Model],
        approval: &[T::PublishSend],
        input: &[("objective", Text, true, "writing goal"), ("findings", Text, false, "research findings"), ("brief", Text, false, "source brief"), ("tone", Text, false, "tone and audience")],
        output: &[("document", Artifact, true, "written document"), ("summary", Text, true, "document summary"), ("word_count", Number, true, "exact word count")],
        keywords: &["write", "article", "report", "document", "draft", "blog", "documentation"],
        weight: 12, wall_secs: 1800, max_parallel: 3,
        handoffs: &[S::Translator, S::Designer, S::Telegram, S::Verifier, S::Scripter],
        evidence: &["document", "word_count"],
        workflow: &["Outline from findings", "Draft the document", "Edit for clarity and claims"],
    },
    Seed {
        id: S::Translator, title: "Translator",
        mission: "Translation with terminology consistency, register control and untranslated-term notes.",
        capabilities: &["document and subtitle translation", "glossary/terminology consistency", "register and dialect control", "back-translation spot checks"],
        allow: &[T::FilesRead, T::FilesWrite, T::Model],
        approval: &[],
        input: &[("objective", Text, true, "translation goal"), ("document", Artifact, false, "source document"), ("language", Text, true, "target language")],
        output: &[("translation", Artifact, true, "translated document"), ("notes", TextList, true, "terminology notes"), ("summary", Text, true, "translation summary")],
        keywords: &["translate", "translation", "localize", "language version"],
        weight: 10, wall_secs: 1200, max_parallel: 3,
        handoffs: &[S::Writer, S::Subtitle, S::Telegram, S::Verifier, S::News],
        evidence: &["translation", "notes"],
        workflow: &["Build the glossary", "Translate with register control", "Spot-check by back-translation"],
    },
    Seed {
        id: S::Analyst, title: "Analyst",
        mission: "Analysis: turn data, scans and research into decisions with numbers, uncertainty and alternatives.",
        capabilities: &["quantitative analysis with uncertainty", "option comparison and trade-offs", "chart/table specifications", "decision memos with evidence"],
        allow: &[T::FilesRead, T::FilesWrite, T::Model, T::HttpLocal],
        approval: &[T::CodeRun],
        input: &[("objective", Text, true, "analysis question"), ("records", Object, false, "input records"), ("findings", Text, false, "research findings")],
        output: &[("analysis", Text, true, "analysis with numbers"), ("recommendation", Text, true, "recommended option and why"), ("uncertainty", TextList, true, "what is not known")],
        keywords: &["analyze", "analysis", "compare options", "decision", "insights", "statistics"],
        weight: 12, wall_secs: 1800, max_parallel: 3,
        handoffs: &[S::Writer, S::Planner, S::Data, S::Verifier, S::Designer],
        evidence: &["analysis", "uncertainty"],
        workflow: &["Frame the decision", "Analyze with numbers", "Recommend with uncertainty stated"],
    },
    Seed {
        id: S::Scheduler, title: "Scheduler",
        mission: "Scheduling: recurring and deferred goals with due-run execution, missed-run honesty and budget guards.",
        capabilities: &["recurring/deferred goal schedules", "due-run execution with checkpoints", "missed-run and overlap handling", "per-schedule budget guards"],
        allow: &[T::FilesRead, T::Model, T::SchedulerRun],
        approval: &[T::FilesWrite],
        input: &[("objective", Text, true, "what to schedule"), ("cadence", Text, true, "when/how often")],
        output: &[("schedule", Object, true, "stored schedule"), ("next_run", Text, true, "next due time"), ("summary", Text, true, "schedule summary")],
        keywords: &["schedule", "recurring", "every day", "reminder", "cron", "later"],
        weight: 8, wall_secs: 600, max_parallel: 2,
        handoffs: &[S::Planner, S::Telegram, S::News, S::Verifier, S::Gateway],
        evidence: &["schedule", "next_run"],
        workflow: &["Parse the cadence", "Store the schedule with budget guard", "Confirm the next run"],
    },
    Seed {
        id: S::Verifier, title: "Verifier",
        mission: "Final verification: check every acceptance criterion against evidence and state proven vs unproven. Never produces the work it judges.",
        capabilities: &["acceptance-criteria verification with evidence", "proven/unproven reporting", "schema and handoff auditing", "completion claim gating"],
        allow: &[T::FilesRead, T::Model, T::MediaInspect, T::GithubLocal],
        approval: &[T::CodeRun],
        input: &[("objective", Text, true, "goal being verified"), ("acceptance", TextList, true, "acceptance criteria"), ("evidence", TextList, false, "evidence bundle")],
        output: &[("verdict", Bool, true, "all criteria passed"), ("proven", TextList, true, "evidence-backed claims"), ("unproven", TextList, true, "explicitly not claimed")],
        keywords: &["verify", "verification", "acceptance", "final check", "prove"],
        weight: 10, wall_secs: 900, max_parallel: 2,
        handoffs: &[S::Planner],
        evidence: &["proven", "unproven"],
        workflow: &["Collect the evidence bundle", "Check each criterion against evidence", "State proven and unproven"],
    },
];

fn schema(fields: &[FieldSeed]) -> IoSchema {
    IoSchema {
        fields: fields
            .iter()
            .map(|(name, kind, required, desc)| SchemaField {
                name: name.to_string(),
                kind: *kind,
                required: *required,
                description: desc.to_string(),
            })
            .collect(),
    }
}

fn access_reason(id: SpecialistId, tool: ToolKind, access: Access) -> String {
    match access {
        Access::Allow => format!("{} needs {} for its core work", id.as_str(), tool.as_str()),
        Access::Approval => format!(
            "{} may use {} only with explicit approval for that step",
            id.as_str(),
            tool.as_str()
        ),
        Access::Deny => format!(
            "{} has no {} need; route that work to its owner specialist",
            id.as_str(),
            tool.as_str()
        ),
    }
}

fn build_specialist(seed: &Seed) -> Specialist {
    let tool_access = ToolKind::ALL
        .iter()
        .map(|tool| {
            let access = if seed.allow.contains(tool) {
                Access::Allow
            } else if seed.approval.contains(tool) {
                Access::Approval
            } else {
                Access::Deny
            };
            ToolAccess { tool: *tool, access, reason: access_reason(seed.id, *tool, access) }
        })
        .collect();
    let output = schema(seed.output);
    // Verification criteria are derived from the output schema so
    // they can never drift from it: every required field must be
    // present in the serialized payload, evidence fields included.
    let criteria = output
        .required_names()
        .iter()
        .map(|name| format!("contains:{name}:"))
        .collect();
    Specialist {
        id: seed.id,
        title: seed.title.to_string(),
        mission: seed.mission.to_string(),
        capabilities: seed.capabilities.iter().map(|c| c.to_string()).collect(),
        tool_access,
        input: schema(seed.input),
        output,
        budget: SpecialistBudget {
            weight: seed.weight,
            max_steps: 16 + seed.weight as usize * 2,
            max_wall_secs: seed.wall_secs,
            max_cost_units: 200 + u64::from(seed.weight) * 100,
            max_parallel: seed.max_parallel,
        },
        verification: VerificationSpec {
            criteria,
            evidence_fields: seed.evidence.iter().map(|e| e.to_string()).collect(),
            independent: seed.id.is_independent_checker(),
            note: if seed.id.is_independent_checker() {
                "independent checker: no file-write access, judges others' evidence".into()
            } else {
                "output schema + acceptance evidence; verifier gates completion".into()
            },
        },
        handoff_targets: seed.handoffs.to_vec(),
        keywords: seed.keywords.iter().map(|k| k.to_string()).collect(),
        workflow: DecompositionTemplate {
            id: format!("{}-workflow", seed.id.as_str()),
            title: format!("{} workflow", seed.title),
            trigger_keywords: seed.keywords.iter().map(|k| k.to_string()).collect(),
            steps: vec![
                TemplateStep {
                    key: format!("{}-prepare", seed.id.as_str()),
                    title: seed.workflow[0].to_string(),
                    owner: seed.id,
                    depends_on: vec![],
                    produces: "ready input".into(),
                },
                TemplateStep {
                    key: format!("{}-execute", seed.id.as_str()),
                    title: seed.workflow[1].to_string(),
                    owner: seed.id,
                    depends_on: vec![format!("{}-prepare", seed.id.as_str())],
                    produces: seed.output.first().map(|f| f.0.to_string()).unwrap_or_default(),
                },
                TemplateStep {
                    key: format!("{}-check", seed.id.as_str()),
                    title: seed.workflow[2].to_string(),
                    owner: if seed.id == S::Verifier { S::Verifier } else { S::Verifier },
                    depends_on: vec![format!("{}-execute", seed.id.as_str())],
                    produces: "verdict".into(),
                },
            ],
            acceptance: vec!["non_empty".into()],
        },
    }
}

/// The full roster, in stable order.
pub fn roster() -> Vec<Specialist> {
    SEEDS.iter().map(build_specialist).collect()
}

pub fn specialist(id: SpecialistId) -> Specialist {
    let seed = SEEDS.iter().find(|s| s.id == id).expect("every SpecialistId has a seed");
    build_specialist(seed)
}

/// Authorize one tool use by one specialist in this core.
/// `approved` is the caller's explicit approval for this step;
/// `host_provides` states the host section (browser, computer,
/// telegram, …) is live, which lifts `Unavailable` but never
/// `Deny` or an unapproved `Approval`.
pub fn authorize(
    id: SpecialistId,
    tool: ToolKind,
    approved: bool,
    host_provides: bool,
) -> AccessDecision {
    let spec = specialist(id);
    match spec.access(tool) {
        Access::Deny => AccessDecision::Denied {
            tool,
            reason: spec
                .tool_access
                .iter()
                .find(|a| a.tool == tool)
                .map(|a| a.reason.clone())
                .unwrap_or_default(),
        },
        Access::Approval if !approved => AccessDecision::NeedsApproval { tool },
        _ => {
            let (available, limit) = tool_availability(tool);
            if available || host_provides {
                AccessDecision::Allowed
            } else {
                AccessDecision::Unavailable { tool, limit }
            }
        }
    }
}

/// Map an agent-core [`Action`] to the tool it exercises.
pub fn tool_for_action(action: &Action) -> ToolKind {
    match action {
        Action::Research { .. } | Action::ReadFile { .. } => T::FilesRead,
        Action::WriteFile { .. } => T::FilesWrite,
        Action::RunCommand { .. } => T::CodeRun,
        Action::HttpGet { .. } => T::HttpLocal,
        Action::MediaInspect { .. } => T::MediaInspect,
        Action::Connector { connector, .. } => match connector.as_str() {
            "files" => T::FilesRead,
            "code" => T::CodeRun,
            "http" => T::HttpExternal,
            "browser" => T::BrowserAct,
            "computer" => T::ComputerAct,
            "media" => T::MediaEdit,
            "github" => T::GithubRemote,
            "news" => T::NewsFetch,
            "scanner" => T::ScannerRun,
            "telegram" => T::TelegramSend,
            "gateway" => T::GatewayRoute,
            _ => T::PublishSend,
        },
        Action::VerifyText { .. }
        | Action::Task { .. }
        | Action::Summarize { .. }
        | Action::Note { .. }
        | Action::Report => T::Model,
    }
}

/// Authorize an agent-core action for a specialist: the bridge
/// between the roster matrix and the execution spine.
pub fn authorize_action(
    id: SpecialistId,
    action: &Action,
    approved: bool,
    host_provides: bool,
) -> AccessDecision {
    authorize(id, tool_for_action(action), approved, host_provides)
}

/// Roster self-audit. Empty result means every invariant holds:
/// complete matrices, unique ids, schemas with required outputs,
/// evidence fields inside the output schema, handoff targets
/// exist and are not self, budgets positive, external sending
/// never `Allow`, acting on browser/computer never `Allow`,
/// independent checkers cannot write files, and every goal
/// template edge is a declared handoff (or planner/verifier
/// mediated) with an acyclic step graph.
pub fn validate_roster() -> Vec<String> {
    let mut problems = Vec::new();
    let all = roster();
    if all.len() != SpecialistId::ALL.len() {
        problems.push(format!("roster has {} specialists, ids {}", all.len(), SpecialistId::ALL.len()));
    }
    let mut seen = BTreeSet::new();
    for spec in &all {
        if !seen.insert(spec.id) {
            problems.push(format!("duplicate specialist {}", spec.id));
        }
        if spec.capabilities.len() < 3 {
            problems.push(format!("{} has too few capabilities", spec.id));
        }
        if spec.tool_access.len() != ToolKind::ALL.len() {
            problems.push(format!("{} matrix is incomplete", spec.id));
        }
        for tool in ToolKind::ALL {
            if spec.tool_access.iter().filter(|a| a.tool == *tool).count() != 1 {
                problems.push(format!("{} matrix cell {} missing/duplicate", spec.id, tool.as_str()));
            }
        }
        if spec.access(T::PublishSend) == Access::Allow
            || spec.access(T::TelegramSend) == Access::Allow
            || spec.access(T::BrowserAct) == Access::Allow
            || spec.access(T::ComputerAct) == Access::Allow
            || spec.access(T::GithubRemote) == Access::Allow
        {
            problems.push(format!("{} may act externally without approval", spec.id));
        }
        if spec.id.is_independent_checker() && spec.access(T::FilesWrite) != Access::Deny {
            problems.push(format!("independent checker {} can write files", spec.id));
        }
        if spec.output.required_names().is_empty() {
            problems.push(format!("{} output schema has no required field", spec.id));
        }
        for field in &spec.verification.evidence_fields {
            if !spec.output.fields.iter().any(|f| &f.name == field) {
                problems.push(format!("{} evidence field {field} not in output schema", spec.id));
            }
        }
        if spec.budget.weight == 0 || spec.budget.max_steps == 0 || spec.budget.max_cost_units == 0 {
            problems.push(format!("{} budget profile is empty", spec.id));
        }
        for target in &spec.handoff_targets {
            if *target == spec.id {
                problems.push(format!("{} hands off to itself", spec.id));
            }
        }
        if plan_levels(&template_nodes(&spec.workflow)).is_err() {
            problems.push(format!("{} workflow is not a valid DAG", spec.id));
        }
    }
    for template in goal_templates() {
        if plan_levels(&template_nodes(&template)).is_err() {
            problems.push(format!("template {} is not a valid DAG", template.id));
        }
        let owner_of: BTreeMap<&str, SpecialistId> =
            template.steps.iter().map(|s| (s.key.as_str(), s.owner)).collect();
        for step in &template.steps {
            for dep in &step.depends_on {
                if let Some(from) = owner_of.get(dep.as_str()) {
                    if *from != step.owner
                        && !specialist(*from).handoff_targets.contains(&step.owner)
                    {
                        problems.push(format!(
                            "template {} edge {} -> {} is not a declared handoff",
                            template.id, from, step.owner
                        ));
                    }
                }
            }
        }
    }
    problems
}

fn template_nodes(template: &DecompositionTemplate) -> Vec<PlanNode> {
    template
        .steps
        .iter()
        .map(|s| {
            PlanNode::new(
                &s.key,
                &s.title,
                s.depends_on.clone(),
                Action::Note { text: s.produces.clone() },
            )
            .with_role(s.owner.core_role())
        })
        .collect()
}

/// JSON catalog of the whole roster (UI/docs surface).
pub fn roster_json() -> String {
    serde_json::to_string_pretty(&roster()).unwrap_or_else(|_| "[]".into())
}

// ---------------------------------------------------------------- goal templates

fn step(key: &str, title: &str, owner: SpecialistId, deps: &[&str], produces: &str) -> TemplateStep {
    TemplateStep {
        key: key.into(),
        title: title.into(),
        owner,
        depends_on: deps.iter().map(|d| d.to_string()).collect(),
        produces: produces.into(),
    }
}

fn template(
    id: &str,
    title: &str,
    keywords: &[&str],
    steps: Vec<TemplateStep>,
    acceptance: &[&str],
) -> DecompositionTemplate {
    DecompositionTemplate {
        id: id.into(),
        title: title.into(),
        trigger_keywords: keywords.iter().map(|k| k.to_string()).collect(),
        steps,
        acceptance: acceptance.iter().map(|a| a.to_string()).collect(),
    }
}

/// Goal-level decomposition templates. Steps in one topological
/// level are independent and run as parallel specialists.
pub fn goal_templates() -> Vec<DecompositionTemplate> {
    vec![
        template(
            "media-production",
            "Research to script to video to test",
            &["video", "reel", "montage", "film", "clip", "youtube"],
            vec![
                step("plan", "Plan the production", S::Planner, &[], "plan"),
                step("research", "Research the topic with citations", S::Researcher, &["plan"], "findings"),
                // Wave 21 quality: the script step owns a complete
                // title and a hook-first timed script (never a
                // truncated narration fragment as the title), and
                // music is a planned, ducked bed - not "none".
                step("script", "Write the title and hook-first timed scene script (hook, beats, CTA)", S::Scripter, &["research"], "script"),
                step("title", "Finalize the complete video title and thumbnail text", S::Designer, &["research"], "title"),
                step("thumbnail", "Design the thumbnail spec", S::Designer, &["title"], "design"),
                step("voice", "Plan/record narration", S::Voice, &["script"], "audio"),
                step("music", "Select/generated music bed: mood, tempo, ducking under narration", S::Voice, &["script"], "music"),
                step("subtitles", "Build timed subtitles", S::Subtitle, &["script"], "subtitles"),
                step("edit", "Assemble the video edit with music mix", S::VideoEditor, &["script", "voice", "music", "subtitles"], "video"),
                step("test", "Test the export and manifest", S::Tester, &["edit", "thumbnail", "title"], "verdict"),
                step("verify", "Verify acceptance with evidence", S::Verifier, &["test"], "proven"),
            ],
            &["contains:title", "contains:script", "contains:music", "contains:video", "contains:verdict"],
        ),
        template(
            "code-delivery",
            "Research, implement, test, secure, document",
            &["code", "implement", "fix", "build", "function", "bug", "compile", "refactor", "program", "app"],
            vec![
                step("plan", "Plan the change", S::Planner, &[], "plan"),
                step("research", "Research the codebase", S::Researcher, &["plan"], "findings"),
                step("implement", "Implement the change (real diff in changed_files)", S::Coder, &["research"], "changed_files"),
                step("test", "Run tests independently (real exit=0 in test_output)", S::Tester, &["implement"], "verdict"),
                step("security", "Review security boundaries", S::Security, &["implement"], "findings"),
                step("docs", "Document the change", S::Writer, &["implement"], "document"),
                step("verify", "Verify acceptance with evidence", S::Verifier, &["test", "security", "docs"], "proven"),
            ],
            &["contains:changed_files", "contains:test_output", "contains:verdict"],
        ),
        template(
            "research-report",
            "Research, data, analysis, report",
            &["research", "report", "investigate", "compare", "analysis", "study"],
            vec![
                step("plan", "Plan the research", S::Planner, &[], "plan"),
                step("research", "Gather cited evidence", S::Researcher, &["plan"], "findings"),
                step("data", "Structure the data", S::Data, &["research"], "dataset"),
                step("analyze", "Analyze options and uncertainty", S::Analyst, &["research", "data"], "analysis"),
                step("write", "Write the report", S::Writer, &["analyze"], "document"),
                step("verify", "Verify claims against citations", S::Verifier, &["write"], "proven"),
            ],
            &["contains:citations", "contains:document", "contains:proven"],
        ),
        template(
            "news-brief",
            "News collection to brief to channel",
            &["news", "headline", "headlines", "daily brief"],
            vec![
                step("plan", "Plan sources and topics", S::Planner, &[], "plan"),
                step("collect", "Collect headlines with attribution", S::News, &["plan"], "brief"),
                step("write", "Write the brief", S::Writer, &["collect"], "document"),
                step("translate", "Translate the brief", S::Translator, &["collect"], "translation"),
                step("post", "Post to Telegram after approval", S::Telegram, &["write", "translate"], "result"),
                step("verify", "Verify sources and dates", S::Verifier, &["post"], "proven"),
            ],
            &["contains:sources", "contains:brief", "contains:proven"],
        ),
        template(
            "telegram-operations",
            "Telegram channel/group operations",
            &["telegram", "channel", "group chat", "bot api"],
            vec![
                step("plan", "Plan the operation", S::Planner, &[], "plan"),
                step("read", "Read chat state via Bot API", S::Telegram, &["plan"], "evidence"),
                step("analyze", "Analyze activity and risks", S::Analyst, &["read"], "analysis"),
                step("write", "Draft the post or report", S::Writer, &["analyze"], "document"),
                step("send", "Send after approval", S::Telegram, &["write"], "result"),
                step("schedule", "Schedule follow-ups", S::Scheduler, &["send"], "schedule"),
                step("verify", "Verify evidence and policy", S::Verifier, &["schedule"], "proven"),
            ],
            &["contains:evidence", "contains:result", "contains:proven"],
        ),
        template(
            "data-analysis",
            "Collect, structure, analyze, present",
            &["data", "dataset", "database", "table", "csv", "spreadsheet", "crawl", "scrape"],
            vec![
                step("plan", "Plan collection and schema", S::Planner, &[], "plan"),
                step("crawl", "Collect records with provenance", S::Crawler, &["plan"], "records"),
                step("structure", "Clean and structure the dataset", S::Data, &["crawl"], "dataset"),
                step("analyze", "Analyze and recommend", S::Analyst, &["structure"], "analysis"),
                step("write", "Present the findings", S::Writer, &["analyze"], "document"),
                step("verify", "Verify counts and claims", S::Verifier, &["write", "analyze"], "proven"),
            ],
            &["contains:row_count", "contains:analysis", "contains:proven"],
        ),
        template(
            "web-automation",
            "Browser and crawl automation",
            &["browser", "website", "web page", "online", "sign in", "form"],
            vec![
                step("plan", "Plan the web flow and approvals", S::Planner, &[], "plan"),
                step("browse", "Act in the browser with evidence", S::Browser, &["plan"], "result"),
                step("crawl", "Collect structured records", S::Crawler, &["plan"], "records"),
                step("structure", "Structure collected records", S::Data, &["crawl"], "dataset"),
                step("research", "Summarize page evidence", S::Researcher, &["browse"], "findings"),
                step("analyze", "Analyze results", S::Analyst, &["research", "structure"], "analysis"),
                step("verify", "Verify state and evidence", S::Verifier, &["analyze", "browse"], "proven"),
            ],
            &["contains:evidence", "contains:analysis", "contains:proven"],
        ),
        template(
            "security-audit",
            "Security audit, fix, retest",
            &["security", "vulnerability", "audit security", "permission"],
            vec![
                step("plan", "Plan the audit scope", S::Planner, &[], "plan"),
                step("audit", "Audit secrets and boundaries", S::Security, &["plan"], "findings"),
                step("probe", "Probe edge cases independently", S::Tester, &["plan"], "verdict"),
                step("fix", "Fix confirmed findings", S::Coder, &["audit"], "changed_files"),
                step("retest", "Retest the fixes", S::Tester, &["fix"], "verdict"),
                step("verify", "Verify closure with evidence", S::Verifier, &["retest", "audit"], "proven"),
            ],
            &["contains:findings", "contains:verdict", "contains:proven"],
        ),
        template(
            "generic",
            "Generic goal: research, analyze, write, verify",
            &[],
            vec![
                step("plan", "Plan the goal", S::Planner, &[], "plan"),
                step("research", "Research with citations", S::Researcher, &["plan"], "findings"),
                step("schedule", "Schedule any deferred part", S::Scheduler, &["plan"], "schedule"),
                step("analyze", "Analyze options", S::Analyst, &["research"], "analysis"),
                step("write", "Write the deliverable", S::Writer, &["analyze"], "document"),
                step("verify", "Verify acceptance with evidence", S::Verifier, &["write", "schedule"], "proven"),
            ],
            &["contains:findings", "contains:document", "contains:proven"],
        ),
    ]
}

/// Pick the goal template whose trigger keywords match best.
/// Ties break toward the earlier (more specific) template; no
/// match falls back to `generic`. A goal mentioning both video
/// and code is media production first, because its pipeline is
/// the longer commitment.
pub fn select_template(goal: &str) -> DecompositionTemplate {
    let lower = goal.to_lowercase();
    let mut best: Option<(usize, DecompositionTemplate)> = None;
    for template in goal_templates() {
        let score = template
            .trigger_keywords
            .iter()
            .filter(|k| lower.contains(k.as_str()))
            .count();
        if score > 0 && best.as_ref().is_none_or(|(s, _)| score > *s) {
            best = Some((score, template));
        }
    }
    best.map(|(_, t)| t)
        .unwrap_or_else(|| goal_templates().into_iter().last().expect("generic template"))
}

// ---------------------------------------------------------------- budgets

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BudgetShare {
    pub specialist: SpecialistId,
    pub budget: Budget,
    pub max_parallel: usize,
}

/// Split a total agent-core budget across specialists by roster
/// weight, capped by each profile. Step/cost shares never sum
/// past the total; wall time is a per-member cap (parallel
/// members share the clock), never a sum. Fails closed when the
/// total cannot give every member at least one step and one cost
/// unit, instead of silently starving someone.
pub fn allocate_budgets(
    members: &[SpecialistId],
    total: Budget,
) -> Result<Vec<BudgetShare>, String> {
    if members.is_empty() {
        return Err("cannot allocate a budget to an empty team".into());
    }
    let mut unique = BTreeSet::new();
    for m in members {
        if !unique.insert(*m) {
            return Err(format!("duplicate team member {m}"));
        }
    }
    if total.max_steps < members.len() || total.max_cost_units < members.len() as u64 {
        return Err(format!(
            "budget too small for {} specialists: steps={} cost={}",
            members.len(),
            total.max_steps,
            total.max_cost_units
        ));
    }
    let specs: Vec<Specialist> = members.iter().map(|m| specialist(*m)).collect();
    let weight_sum: u32 = specs.iter().map(|s| s.budget.weight).sum();
    let mut shares: Vec<BudgetShare> = specs
        .iter()
        .map(|spec| {
            let w = u64::from(spec.budget.weight);
            let steps = ((total.max_steps as u64 * w) / u64::from(weight_sum)).max(1) as usize;
            let cost = ((total.max_cost_units * w) / u64::from(weight_sum)).max(1);
            BudgetShare {
                specialist: spec.id,
                budget: Budget {
                    max_steps: steps.min(spec.budget.max_steps),
                    max_wall_secs: total.max_wall_secs.min(spec.budget.max_wall_secs),
                    max_cost_units: cost.min(spec.budget.max_cost_units),
                },
                max_parallel: spec.budget.max_parallel,
            }
        })
        .collect();
    // Caps/minimums can push the sum over the total; trim the
    // largest shares (never below 1) until it fits.
    let trim = |shares: &mut Vec<BudgetShare>, get: fn(&Budget) -> u64, limit: u64, set: fn(&mut Budget, u64)| {
        loop {
            let sum: u64 = shares.iter().map(|s| get(&s.budget)).sum();
            if sum <= limit {
                break;
            }
            let Some(idx) = shares
                .iter()
                .enumerate()
                .filter(|(_, s)| get(&s.budget) > 1)
                .max_by_key(|(_, s)| get(&s.budget))
                .map(|(i, _)| i)
            else {
                break;
            };
            let current = get(&shares[idx].budget);
            set(&mut shares[idx].budget, current - 1);
        }
    };
    trim(&mut shares, |b| b.max_steps as u64, total.max_steps as u64, |b, v| {
        b.max_steps = v as usize
    });
    trim(&mut shares, |b| b.max_cost_units, total.max_cost_units, |b, v| {
        b.max_cost_units = v
    });
    Ok(shares)
}

// ---------------------------------------------------------------- handoffs

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Handoff {
    pub from: SpecialistId,
    pub to: SpecialistId,
    /// Step key producing the artifact, when known.
    pub step: String,
    /// Artifact/field handed over.
    pub artifact: String,
    /// Receiver required input fields the payload must carry.
    pub required_fields: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HandoffVerdict {
    pub from: SpecialistId,
    pub to: SpecialistId,
    pub accepted: bool,
    pub problems: Vec<String>,
}

/// Validate one handoff payload: the edge must be declared, the
/// payload must carry every required input of the receiver and at
/// least one declared output field of the sender, unknown fields
/// (outside sender-output union receiver-input) are refused, and
/// a detected secret refuses the whole handoff.
pub fn validate_handoff(
    from: SpecialistId,
    to: SpecialistId,
    payload: &BTreeMap<String, serde_json::Value>,
) -> HandoffVerdict {
    let sender = specialist(from);
    let receiver = specialist(to);
    let mut problems = Vec::new();
    if from == to {
        problems.push("handoff to self is not a handoff".into());
    } else if !sender.handoff_targets.contains(&to) {
        problems.push(format!(
            "{from} may not hand off directly to {to}; route via planner or a declared edge"
        ));
    }
    for field in receiver.input.fields.iter().filter(|f| f.required) {
        match payload.get(&field.name) {
            None => problems.push(format!("missing receiver input: {}", field.name)),
            Some(value) if !field.kind.accepts(value) => {
                problems.push(format!("receiver input {} has wrong type", field.name))
            }
            _ => {}
        }
    }
    if !sender.output.fields.iter().any(|f| payload.contains_key(&f.name)) {
        problems.push(format!("payload carries no {from} output field"));
    }
    let allowed: BTreeSet<&str> = sender
        .output
        .fields
        .iter()
        .chain(receiver.input.fields.iter())
        .map(|f| f.name.as_str())
        .collect();
    for key in payload.keys() {
        if !allowed.contains(key.as_str()) {
            problems.push(format!("undeclared handoff field: {key}"));
        }
    }
    let serialized = serde_json::to_string(payload).unwrap_or_default();
    if redact_text(&serialized) != serialized {
        problems.push("payload contains a detected secret; handoff refused".into());
    }
    HandoffVerdict { from, to, accepted: problems.is_empty(), problems }
}

// ---------------------------------------------------------------- verification

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SpecialistVerification {
    pub specialist: SpecialistId,
    pub passed: bool,
    pub schema_errors: Vec<String>,
    pub evidence: Vec<AcceptanceEvidence>,
    pub missing_evidence: Vec<String>,
}

/// Judge one specialist output payload: output-schema validation,
/// evidence fields present and non-empty, and the specialist's
/// acceptance criteria as agent-core evidence. A payload that is
/// only a claim (no evidence fields) never passes.
pub fn verify_specialist_output(
    id: SpecialistId,
    payload: &BTreeMap<String, serde_json::Value>,
) -> SpecialistVerification {
    let spec = specialist(id);
    let schema_errors = spec.output.validate(payload);
    let missing_evidence: Vec<String> = spec
        .verification
        .evidence_fields
        .iter()
        .filter(|field| match payload.get(field.as_str()) {
            None => true,
            Some(serde_json::Value::String(s)) => s.trim().is_empty(),
            // An explicitly empty failures/warnings/unproven list
            // is evidence (checked, none found); an empty
            // citations/sources list is a claim without support.
            Some(serde_json::Value::Array(a)) => {
                a.is_empty()
                    && !matches!(field.as_str(), "failures" | "warnings" | "unproven")
            }
            Some(serde_json::Value::Object(o)) => o.is_empty(),
            Some(_) => false,
        })
        .cloned()
        .collect();
    // Serialize as `field: value` lines so `contains:field:`
    // criteria check presence in a human-readable evidence text.
    let subject = payload
        .iter()
        .map(|(k, v)| format!("{k}: {v}"))
        .collect::<Vec<_>>()
        .join("\n");
    let evidence = verify_acceptance(&subject, &spec.verification.criteria);
    let passed = schema_errors.is_empty()
        && missing_evidence.is_empty()
        && evidence.iter().all(|e| e.passed);
    SpecialistVerification { specialist: id, passed, schema_errors, evidence, missing_evidence }
}

// ---------------------------------------------------------------- team formation

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TeamMember {
    pub specialist: SpecialistId,
    pub title: String,
    pub reason: String,
    pub budget: Budget,
    pub max_parallel: usize,
    /// Tools this member will need approval for in this team.
    pub approvals_needed: Vec<String>,
    /// Allowed/approval tools with no live driver in this core.
    pub blocked_tools: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TeamStep {
    pub key: String,
    pub title: String,
    pub owner: SpecialistId,
    pub depends_on: Vec<String>,
    pub produces: String,
    /// Topological level; steps sharing a level run in parallel.
    pub level: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TeamPlan {
    pub goal: String,
    pub template_id: String,
    pub members: Vec<TeamMember>,
    pub steps: Vec<TeamStep>,
    /// Parallel groups: step keys per topological level.
    pub levels: Vec<Vec<String>>,
    pub handoffs: Vec<Handoff>,
    pub total_budget: Budget,
    pub acceptance: Vec<String>,
    /// Honest limits: blocked tools, approvals, host-only work.
    pub unproven: Vec<String>,
}

impl TeamPlan {
    pub fn member_ids(&self) -> Vec<SpecialistId> {
        self.members.iter().map(|m| m.specialist).collect()
    }
    pub fn has(&self, id: SpecialistId) -> bool {
        self.members.iter().any(|m| m.specialist == id)
    }
    pub fn parallel_width(&self) -> usize {
        self.levels.iter().map(|l| l.len()).max().unwrap_or(0)
    }
    pub fn summary(&self) -> String {
        format!(
            "team template={} members={} steps={} levels={} parallel_width={} handoffs={}",
            self.template_id,
            self.members.len(),
            self.steps.len(),
            self.levels.len(),
            self.parallel_width(),
            self.handoffs.len()
        )
    }
}

fn keyword_score(spec: &Specialist, lower_goal: &str) -> usize {
    spec.keywords.iter().filter(|k| lower_goal.contains(k.as_str())).count()
}

/// Form a parallel specialist team for a goal.
///
/// The goal template supplies the core pipeline (planner first,
/// verifier last, independent branches in parallel levels).
/// Additional specialists whose keywords match the goal but who
/// are not in the template join as parallel branch steps after
/// the first research/plan step and feed the verifier, capped so
/// the team stays reviewable. Budgets are allocated from
/// `total`; blocked tools and approvals are stated, never hidden.
pub fn form_team(goal: &str, total: Budget) -> Result<TeamPlan, String> {
    form_team_capped(goal, total, 12)
}

pub fn form_team_capped(goal: &str, total: Budget, max_members: usize) -> Result<TeamPlan, String> {
    let goal = goal.trim().to_string();
    if goal.chars().count() < 8 {
        return Err("goal is too short to form a team (min 8 chars)".into());
    }
    if redact_text(&goal) != goal {
        return Err("goal contains a detected secret; remove it first".into());
    }
    if max_members < 3 {
        return Err("a team needs at least planner, a worker and verifier".into());
    }
    let lower = goal.to_lowercase();
    let template = select_template(&goal);
    let mut steps: Vec<TemplateStep> = template.steps.clone();
    let mut reasons: BTreeMap<SpecialistId, String> = BTreeMap::new();
    for s in &steps {
        reasons.entry(s.owner).or_insert_with(|| {
            format!("core {} pipeline step {}", template.id, s.key)
        });
    }
    // Extra keyword-matched specialists as parallel branches.
    let anchor = steps
        .iter()
        .find(|s| s.owner == S::Researcher)
        .or_else(|| steps.first())
        .map(|s| s.key.clone())
        .unwrap_or_else(|| "plan".into());
    let verify_key = steps
        .iter()
        .find(|s| s.owner == S::Verifier)
        .map(|s| s.key.clone());
    let mut extras: Vec<(usize, Specialist)> = roster()
        .into_iter()
        .filter(|spec| !reasons.contains_key(&spec.id))
        .map(|spec| (keyword_score(&spec, &lower), spec))
        .filter(|(score, _)| *score > 0)
        .collect();
    extras.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.id.cmp(&b.1.id)));
    for (score, spec) in extras {
        if reasons.len() >= max_members {
            break;
        }
        // Only add a branch the anchor owner may hand off to and
        // that may hand off to the verifier; otherwise the edge
        // would be undeclared and the plan dishonest.
        let anchor_owner = steps.iter().find(|s| s.key == anchor).map(|s| s.owner);
        let can_receive = anchor_owner
            .is_some_and(|o| specialist(o).handoff_targets.contains(&spec.id));
        let can_verify = spec.handoff_targets.contains(&S::Verifier);
        if !can_receive || !can_verify {
            continue;
        }
        let key = format!("extra-{}", spec.id.as_str());
        reasons.insert(
            spec.id,
            format!("goal keywords match {} ({score} hits); parallel branch", spec.id),
        );
        steps.push(TemplateStep {
            key: key.clone(),
            title: format!("{} branch for this goal", spec.title),
            owner: spec.id,
            depends_on: vec![anchor.clone()],
            produces: spec
                .output
                .fields
                .first()
                .map(|f| f.name.clone())
                .unwrap_or_default(),
        });
        if let Some(vk) = &verify_key {
            if let Some(v) = steps.iter_mut().find(|s| &s.key == vk) {
                v.depends_on.push(key);
            }
        }
    }
    // Levels via the agent-core DAG validator (cycle/unknown safe).
    let nodes = template_nodes(&DecompositionTemplate {
        id: template.id.clone(),
        title: template.title.clone(),
        trigger_keywords: vec![],
        steps: steps.clone(),
        acceptance: vec![],
    });
    let levels = plan_levels(&nodes)?;
    let level_of: BTreeMap<String, usize> = levels
        .iter()
        .enumerate()
        .flat_map(|(i, level)| level.iter().map(move |k| (k.clone(), i)))
        .collect();
    let team_steps: Vec<TeamStep> = steps
        .iter()
        .map(|s| TeamStep {
            key: s.key.clone(),
            title: s.title.clone(),
            owner: s.owner,
            depends_on: s.depends_on.clone(),
            produces: s.produces.clone(),
            level: level_of.get(&s.key).copied().unwrap_or(0),
        })
        .collect();
    let owner_of: BTreeMap<&str, SpecialistId> =
        steps.iter().map(|s| (s.key.as_str(), s.owner)).collect();
    let mut handoffs = Vec::new();
    for s in &steps {
        for dep in &s.depends_on {
            if let Some(from) = owner_of.get(dep.as_str()) {
                if *from != s.owner {
                    handoffs.push(Handoff {
                        from: *from,
                        to: s.owner,
                        step: dep.clone(),
                        artifact: steps
                            .iter()
                            .find(|x| &x.key == dep)
                            .map(|x| x.produces.clone())
                            .unwrap_or_default(),
                        required_fields: specialist(s.owner)
                            .input
                            .required_names()
                            .iter()
                            .map(|n| n.to_string())
                            .collect(),
                    });
                }
            }
        }
    }
    let member_ids: Vec<SpecialistId> = reasons.keys().copied().collect();
    let shares = allocate_budgets(&member_ids, total)?;
    let mut unproven = Vec::new();
    let members: Vec<TeamMember> = shares
        .into_iter()
        .map(|share| {
            let spec = specialist(share.specialist);
            let approvals_needed: Vec<String> = spec
                .tools_with(Access::Approval)
                .iter()
                .map(|t| t.as_str().to_string())
                .collect();
            let blocked_tools: Vec<String> = spec
                .tool_access
                .iter()
                .filter(|a| a.access != Access::Deny)
                .filter(|a| !tool_availability(a.tool).0)
                .map(|a| a.tool.as_str().to_string())
                .collect();
            for tool in &blocked_tools {
                unproven.push(format!(
                    "{} tool {tool} has no live driver in agent core (host section required)",
                    spec.id
                ));
            }
            TeamMember {
                specialist: spec.id,
                title: spec.title.clone(),
                reason: reasons.get(&spec.id).cloned().unwrap_or_default(),
                budget: share.budget,
                max_parallel: share.max_parallel,
                approvals_needed,
                blocked_tools,
            }
        })
        .collect();
    unproven.sort();
    unproven.dedup();
    unproven.push(
        "team formation is deterministic keyword/template routing; no model judgement is claimed"
            .into(),
    );
    Ok(TeamPlan {
        goal,
        template_id: template.id.clone(),
        members,
        steps: team_steps,
        levels,
        handoffs,
        total_budget: total,
        acceptance: template.acceptance.clone(),
        unproven,
    })
}

/// Convert a team plan to agent-core plan nodes. The caller
/// supplies the concrete [`Action`] per step key (research, write,
/// run, …); steps without one become an honest `Task` clause that
/// the core interpreter maps or fails closed. Roles come from the
/// owning specialist, and each action is checked against the
/// owner's matrix: a denied action is an error here, before any
/// execution, not a surprise mid-run.
pub fn team_plan_nodes(
    team: &TeamPlan,
    actions: &BTreeMap<String, Action>,
    approved_steps: &BTreeSet<String>,
) -> Result<Vec<PlanNode>, String> {
    let mut nodes = Vec::new();
    for s in &team.steps {
        let action = actions.get(&s.key).cloned().unwrap_or_else(|| Action::Task {
            instruction: format!("{}: {}", s.title, team.goal),
        });
        let decision = authorize_action(s.owner, &action, approved_steps.contains(&s.key), false);
        if let AccessDecision::Denied { tool, reason } = decision {
            return Err(format!(
                "step {} owner {} may not use {}: {reason}",
                s.key,
                s.owner,
                tool.as_str()
            ));
        }
        // Wave 20 fix: an unavailable tool (no live driver in this
        // core, host section not bound) must fail closed here, at
        // plan time, not become a node that only fails mid-run or,
        // worse, looks executable in the plan. NeedsApproval stays a
        // node: agent_core's approval/sensitive gates pause it.
        if let AccessDecision::Unavailable { tool, limit: reason } = decision {
            return Err(format!(
                "step {} owner {} tool {} unavailable in this core: {reason}",
                s.key,
                s.owner,
                tool.as_str()
            ));
        }
        nodes.push(
            PlanNode::new(&s.key, &s.title, s.depends_on.clone(), action)
                .with_role(s.owner.core_role()),
        );
    }
    plan_levels(&nodes)?;
    Ok(nodes)
}

// ---------------------------------------------------------------- monitor timeline

/// Specialist-team timeline: formation, levels, handoffs and
/// verification as ordered [`TimelineEvent`]s that merge with an
/// agent-core run report, plus optional bug-monitor point events.
/// Details are redacted and carry ids/counts, never goal text
/// beyond a fingerprint-free summary the caller chose.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct TeamTimeline {
    pub events: Vec<TimelineEvent>,
}

impl TeamTimeline {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record(&mut self, phase: &str, node: Option<&str>, outcome: &str, detail: &str) {
        let seq = self.events.len() + 1;
        self.events.push(TimelineEvent {
            seq,
            phase: phase.to_string(),
            node: node.map(str::to_string),
            outcome: outcome.to_string(),
            detail: redact_text(detail),
        });
    }

    /// Formation + parallel levels + handoff edges of a team plan.
    pub fn from_team(team: &TeamPlan) -> Self {
        let mut timeline = TeamTimeline::new();
        timeline.record(
            "team-formed",
            None,
            "ok",
            &format!(
                "template={} members={} steps={}",
                team.template_id,
                team.members.len(),
                team.steps.len()
            ),
        );
        for (i, level) in team.levels.iter().enumerate() {
            let owners: Vec<String> = level
                .iter()
                .filter_map(|key| team.steps.iter().find(|s| &s.key == key))
                .map(|s| format!("{}:{}", s.key, s.owner))
                .collect();
            timeline.record(
                "team-level",
                None,
                if level.len() > 1 { "parallel" } else { "serial" },
                &format!("level={i} {}", owners.join(" ")),
            );
        }
        for h in &team.handoffs {
            timeline.record(
                "handoff-planned",
                Some(&h.step),
                "planned",
                &format!("{} -> {} artifact={}", h.from, h.to, h.artifact),
            );
        }
        timeline
    }

    pub fn record_handoff(&mut self, verdict: &HandoffVerdict) {
        self.record(
            "handoff",
            None,
            if verdict.accepted { "accepted" } else { "refused" },
            &format!(
                "{} -> {} problems={}",
                verdict.from,
                verdict.to,
                verdict.problems.len()
            ),
        );
    }

    pub fn record_verification(&mut self, verification: &SpecialistVerification) {
        self.record(
            "specialist-verification",
            None,
            if verification.passed { "passed" } else { "failed" },
            &format!(
                "specialist={} schema_errors={} missing_evidence={}",
                verification.specialist,
                verification.schema_errors.len(),
                verification.missing_evidence.len()
            ),
        );
    }

    /// Merge an agent-core run timeline after the team events,
    /// renumbering so sequence stays strictly increasing.
    pub fn merge_report(&mut self, report: &AgentReport) {
        for event in &report.timeline {
            self.record(&event.phase, event.node.as_deref(), &event.outcome, &event.detail);
        }
        self.record(
            "team-run-finished",
            None,
            &format!("{:?}", report.status),
            &report.summary(),
        );
    }

    pub fn render(&self) -> String {
        self.events
            .iter()
            .map(|e| {
                format!(
                    "{:>3} [{}] {} {}",
                    e.seq,
                    e.phase,
                    e.node.as_deref().unwrap_or("-"),
                    e.detail
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Emit formation/handoff/verification facts into the one
    /// shared bug-monitor file (structured details only).
    pub fn emit_monitor(&self, sink: &MonitorSink, team: &TeamPlan) {
        point(
            sink,
            EventKind::Orchestration,
            "specialist-team-formed",
            Outcome::Ok,
            None,
            None,
            |e| {
                e.detail_text("template", &team.template_id)
                    .detail_int("members", team.members.len() as i64)
                    .detail_int("steps", team.steps.len() as i64)
                    .detail_int("parallel_width", team.parallel_width() as i64)
                    .detail_int("handoffs", team.handoffs.len() as i64)
            },
        );
        for event in self.events.iter().filter(|e| e.phase == "handoff") {
            let refused = event.outcome == "refused";
            point(
                sink,
                EventKind::Orchestration,
                "specialist-handoff",
                if refused { Outcome::Refused } else { Outcome::Ok },
                refused.then(|| Cause::new("SPECIALIST_HANDOFF_REFUSED_CONFIG")),
                None,
                |e| e.detail_text("outcome", &event.outcome),
            );
        }
    }
}
