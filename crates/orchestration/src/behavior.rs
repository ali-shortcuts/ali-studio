//! Behavior spine (wave 19): a clean-room, native-Rust
//! Planner-Actor-Validator runtime model in the family of
//! browser/workflow agents (Skyvern / Operator style), built
//! stronger where those systems are usually loose:
//!
//! - **Typed goals**: a [`Goal`] decomposes into a [`Task`] of
//!   [`Subgoal`]s, each with explicit completion criteria and
//!   termination criteria. A subgoal with no completion criteria
//!   is invalid, and a criterion that cannot be evaluated from
//!   recorded evidence never counts as satisfied (fail-closed).
//! - **Triad state machine**: Planner, Actor, and Validator are
//!   distinct roles; [`BehaviorRun`] only moves through legal
//!   phase transitions, so an actor cannot validate its own step
//!   and a planner cannot dispatch actions.
//! - **Bounded everything**: step/action/replan budgets, retry
//!   attempts, loop iterations, and wait durations all have hard
//!   caps validated up front. An action whose outcome is
//!   *uncertain* and whose effect is non-idempotent is **never**
//!   resent automatically; it goes to a human or fails.
//! - **Human handoff as data**: login, payment, CAPTCHA,
//!   confirmation, watch, and takeover are typed
//!   [`HandoffReason`]s. Handoff records carry prompts and
//!   artifact references only - never passwords or codes.
//! - **Typed workflow blocks**: navigation, action, extraction,
//!   login, goto, wait, human, validation, conditional, loop,
//!   http, file, code, email, and trigger blocks are plan nodes
//!   with typed parameters, outputs, continue-on-failure, and
//!   finally clauses, validated as a graph before any step runs.
//! - **Extraction schemas** validate structured output field by
//!   field with path-addressed violations.
//! - **Deterministic serialization**: maps are `BTreeMap`s and
//!   [`canonical_json`] sorts object keys recursively, so the
//!   same run always serializes byte-identically (checkpoint,
//!   diff, and fingerprint friendly).
//!
//! This module is the pure spine: it records observations,
//! actions, and validations supplied by a host driver (browser,
//! HTTP, files) and decides what may happen next. It performs no
//! I/O itself and never simulates a driver. [`WorkflowPlan::
//! to_agent_core_nodes`] gives structural compatibility with
//! [`crate::agent_core`]; those nodes route to connectors that
//! fail closed in agent-core rather than pretending to execute.

use crate::agent_core::{Action as CoreAction, GoalSpec, PlanNode as CorePlanNode};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;

pub const MAX_SUBGOALS: usize = 128;
pub const MAX_BLOCK_NODES: usize = 256;
pub const MAX_STEPS_HARD_CAP: u64 = 10_000;
pub const MAX_RETRY_ATTEMPTS: u32 = 10;
pub const MAX_REPLANS_HARD_CAP: u32 = 32;
pub const MAX_LOOP_ITERATIONS: u32 = 1_000;
pub const MAX_WAIT_MS: u64 = 300_000;
pub const MAX_TEXT_CHARS: usize = 8_000;

// ---------------------------------------------------------------- errors

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BehaviorError {
    /// Stable machine-readable code, e.g. `INVALID_TRANSITION`.
    pub code: String,
    pub message: String,
}

impl BehaviorError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self { code: code.into(), message: message.into() }
    }
}

impl fmt::Display for BehaviorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl std::error::Error for BehaviorError {}

pub type BehaviorResult<T> = Result<T, BehaviorError>;

fn err<T>(code: &str, message: impl Into<String>) -> BehaviorResult<T> {
    Err(BehaviorError::new(code, message))
}

fn check_id(id: &str, what: &str) -> BehaviorResult<()> {
    if id.trim().is_empty() || id.chars().count() > 128 {
        return err("INVALID_ID", format!("{what} id must be 1..=128 chars"));
    }
    if !id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':')) {
        return err(
            "INVALID_ID",
            format!("{what} id {id:?} may only contain [A-Za-z0-9._:-]"),
        );
    }
    Ok(())
}

fn check_text(text: &str, what: &str) -> BehaviorResult<()> {
    if text.trim().is_empty() {
        return err("EMPTY_TEXT", format!("{what} must not be empty"));
    }
    if text.chars().count() > MAX_TEXT_CHARS {
        return err("TEXT_TOO_LONG", format!("{what} exceeds {MAX_TEXT_CHARS} chars"));
    }
    Ok(())
}

/// FNV-1a fingerprint (identity only, same convention as the
/// planner and agent-core). Not a security hash.
pub fn fingerprint(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Deterministic JSON: object keys sorted recursively at every
/// depth, regardless of `serde_json` feature unification in the
/// workspace (a `preserve_order` build elsewhere must not change
/// our checkpoints). Arrays keep their order; scalars use
/// serde_json's own rendering.
pub fn canonical_json(value: &Value) -> String {
    let mut out = String::new();
    write_canonical(value, &mut out);
    out
}

fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (i, key) in keys.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(key).unwrap_or_else(|_| "\"\"".into()));
                out.push(':');
                write_canonical(&map[*key], out);
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        other => out.push_str(&other.to_string()),
    }
}

fn to_canonical<T: Serialize>(value: &T) -> BehaviorResult<String> {
    let v = serde_json::to_value(value)
        .map_err(|e| BehaviorError::new("SERIALIZE_FAILED", e.to_string()))?;
    Ok(canonical_json(&v))
}

// ---------------------------------------------------------------- values

/// Declared type of a parameter, output, or extraction field.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ValueType {
    Any,
    Null,
    Boolean,
    Integer,
    Number,
    Text,
    Array { items: Box<ValueType> },
    Object,
}

impl ValueType {
    pub fn accepts(&self, value: &Value) -> bool {
        match (self, value) {
            (ValueType::Any, _) => true,
            (ValueType::Null, Value::Null) => true,
            (ValueType::Boolean, Value::Bool(_)) => true,
            (ValueType::Integer, Value::Number(n)) => n.is_i64() || n.is_u64(),
            (ValueType::Number, Value::Number(_)) => true,
            (ValueType::Text, Value::String(_)) => true,
            (ValueType::Array { items }, Value::Array(arr)) => {
                arr.iter().all(|v| items.accepts(v))
            }
            (ValueType::Object, Value::Object(_)) => true,
            _ => false,
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            ValueType::Any => "any",
            ValueType::Null => "null",
            ValueType::Boolean => "boolean",
            ValueType::Integer => "integer",
            ValueType::Number => "number",
            ValueType::Text => "text",
            ValueType::Array { .. } => "array",
            ValueType::Object => "object",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Parameter {
    pub name: String,
    pub value_type: ValueType,
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
}

impl Parameter {
    pub fn required(name: &str, value_type: ValueType) -> Self {
        Self {
            name: name.into(),
            value_type,
            required: true,
            default: None,
            description: String::new(),
        }
    }
    pub fn optional(name: &str, value_type: ValueType, default: Value) -> Self {
        Self {
            name: name.into(),
            value_type,
            required: false,
            default: Some(default),
            description: String::new(),
        }
    }
    pub fn validate(&self) -> BehaviorResult<()> {
        check_id(&self.name, "parameter")?;
        if let Some(default) = &self.default {
            if !self.value_type.accepts(default) {
                return err(
                    "PARAMETER_DEFAULT_TYPE",
                    format!("parameter {} default is not {}", self.name, self.value_type.name()),
                );
            }
        }
        if self.required && self.default.is_some() {
            return err(
                "PARAMETER_REQUIRED_WITH_DEFAULT",
                format!("parameter {} is required but declares a default", self.name),
            );
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutputSpec {
    pub name: String,
    pub value_type: ValueType,
    pub required: bool,
}

impl OutputSpec {
    pub fn required(name: &str, value_type: ValueType) -> Self {
        Self { name: name.into(), value_type, required: true }
    }
}

/// Bind supplied values against parameter specs: unknown names
/// are rejected, missing required names are rejected, defaults
/// fill optional gaps, and every bound value is type-checked.
/// The result is a `BTreeMap`, so downstream serialization is
/// deterministic.
pub fn bind_parameters(
    specs: &[Parameter],
    supplied: &BTreeMap<String, Value>,
) -> BehaviorResult<BTreeMap<String, Value>> {
    let mut seen = HashSet::new();
    for spec in specs {
        spec.validate()?;
        if !seen.insert(spec.name.as_str()) {
            return err("DUPLICATE_PARAMETER", format!("duplicate parameter {}", spec.name));
        }
    }
    for name in supplied.keys() {
        if !seen.contains(name.as_str()) {
            return err("UNKNOWN_PARAMETER", format!("unknown parameter {name}"));
        }
    }
    let mut bound = BTreeMap::new();
    for spec in specs {
        match supplied.get(&spec.name) {
            Some(value) => {
                if !spec.value_type.accepts(value) {
                    return err(
                        "PARAMETER_TYPE",
                        format!("parameter {} must be {}", spec.name, spec.value_type.name()),
                    );
                }
                bound.insert(spec.name.clone(), value.clone());
            }
            None if spec.required => {
                return err("MISSING_PARAMETER", format!("missing required parameter {}", spec.name));
            }
            None => {
                if let Some(default) = &spec.default {
                    bound.insert(spec.name.clone(), default.clone());
                }
            }
        }
    }
    Ok(bound)
}

/// Substitute `{{name}}` placeholders from bound parameters.
/// Unknown placeholders and unclosed braces are errors, never
/// silently left in an instruction sent to a driver. Values are
/// rendered as plain text (strings verbatim, other JSON values
/// in canonical form).
pub fn render_template(
    template: &str,
    bound: &BTreeMap<String, Value>,
) -> BehaviorResult<String> {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    loop {
        match rest.find("{{") {
            None => {
                if rest.contains("}}") {
                    return err("TEMPLATE_UNMATCHED_CLOSE", "unmatched }} in template");
                }
                out.push_str(rest);
                return Ok(out);
            }
            Some(open) => {
                out.push_str(&rest[..open]);
                let after = &rest[open + 2..];
                let Some(close) = after.find("}}") else {
                    return err("TEMPLATE_UNCLOSED", "unclosed {{ in template");
                };
                let name = after[..close].trim();
                let Some(value) = bound.get(name) else {
                    return err("TEMPLATE_UNKNOWN_PARAMETER", format!("no bound parameter {name}"));
                };
                match value {
                    Value::String(s) => out.push_str(s),
                    other => out.push_str(&canonical_json(other)),
                }
                rest = &after[close + 2..];
            }
        }
    }
}

// ---------------------------------------------------------------- artifacts

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ArtifactKind {
    Screenshot,
    DomSnapshot,
    ExtractedData,
    DownloadedFile,
    UploadedFile,
    Log,
    Trace,
    Video,
    Other { label: String },
}

/// A reference to evidence produced during a run. The spine
/// stores references only; bytes live with the host driver.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArtifactRef {
    pub id: String,
    pub kind: ArtifactKind,
    /// Where the host stored it (file path or opaque URI).
    pub uri: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    pub step: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
}

impl ArtifactRef {
    pub fn validate(&self) -> BehaviorResult<()> {
        check_id(&self.id, "artifact")?;
        check_text(&self.uri, "artifact uri")?;
        // A URI with embedded credentials would leak a secret
        // into every checkpoint and report that cites evidence.
        if let Some((_, rest)) = self.uri.split_once("://") {
            let authority = rest.split('/').next().unwrap_or("");
            if authority.contains('@') {
                return err(
                    "ARTIFACT_URI_CREDENTIALS",
                    "artifact uri must not embed credentials",
                );
            }
        }
        if let Some(sha) = &self.sha256 {
            if sha.len() != 64 || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
                return err("ARTIFACT_SHA256", "sha256 must be 64 hex chars");
            }
        }
        if let ArtifactKind::Other { label } = &self.kind {
            check_text(label, "artifact kind label")?;
        }
        Ok(())
    }
}

// ---------------------------------------------------------------- criteria

/// Evidence a criterion is evaluated against. Everything here
/// comes from recorded run state, never from a model's say-so.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Evidence {
    pub outputs: BTreeMap<String, Value>,
    pub artifacts: Vec<ArtifactRef>,
    /// Summaries of recorded observations, oldest first.
    pub observation_summaries: Vec<String>,
    pub completed_subgoals: BTreeSet<String>,
    pub total_subgoals: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CriterionOutcome {
    Satisfied,
    Unsatisfied,
    /// Cannot be decided from recorded evidence. Treated as
    /// not satisfied everywhere completion is claimed.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "criterion", rename_all = "snake_case")]
pub enum Criterion {
    OutputPresent { output: String },
    OutputEquals { output: String, value: Value },
    OutputContains { output: String, needle: String },
    OutputAtLeast { output: String, minimum: f64 },
    ArtifactPresent { label: String },
    ObservationContains { needle: String },
    SubgoalComplete { subgoal_id: String },
    AllSubgoalsComplete,
    /// Free-text criterion a human or connected model must
    /// judge. The spine reports it `Unknown`; it can only be
    /// satisfied by an explicit validator verdict recorded
    /// against it, never by default.
    Judged { description: String },
}

impl Criterion {
    pub fn evaluate(&self, evidence: &Evidence) -> CriterionOutcome {
        use CriterionOutcome::*;
        match self {
            Criterion::OutputPresent { output } => {
                if evidence.outputs.contains_key(output) { Satisfied } else { Unsatisfied }
            }
            Criterion::OutputEquals { output, value } => match evidence.outputs.get(output) {
                Some(actual) if actual == value => Satisfied,
                _ => Unsatisfied,
            },
            Criterion::OutputContains { output, needle } => {
                match evidence.outputs.get(output) {
                    Some(Value::String(s)) if s.contains(needle.as_str()) => Satisfied,
                    _ => Unsatisfied,
                }
            }
            Criterion::OutputAtLeast { output, minimum } => {
                match evidence.outputs.get(output).and_then(Value::as_f64) {
                    Some(n) if n >= *minimum => Satisfied,
                    _ => Unsatisfied,
                }
            }
            Criterion::ArtifactPresent { label } => {
                let found = evidence.artifacts.iter().any(|a| match &a.kind {
                    ArtifactKind::Other { label: l } => l == label,
                    kind => artifact_kind_label(kind) == label,
                });
                if found { Satisfied } else { Unsatisfied }
            }
            Criterion::ObservationContains { needle } => {
                if evidence.observation_summaries.iter().any(|s| s.contains(needle.as_str())) {
                    Satisfied
                } else {
                    Unsatisfied
                }
            }
            Criterion::SubgoalComplete { subgoal_id } => {
                if evidence.completed_subgoals.contains(subgoal_id) {
                    Satisfied
                } else {
                    Unsatisfied
                }
            }
            Criterion::AllSubgoalsComplete => {
                if evidence.total_subgoals > 0
                    && evidence.completed_subgoals.len() >= evidence.total_subgoals
                {
                    Satisfied
                } else {
                    Unsatisfied
                }
            }
            Criterion::Judged { .. } => Unknown,
        }
    }

    pub fn validate(&self) -> BehaviorResult<()> {
        match self {
            Criterion::OutputPresent { output }
            | Criterion::OutputEquals { output, .. }
            | Criterion::OutputContains { output, .. }
            | Criterion::OutputAtLeast { output, .. } => check_id(output, "criterion output"),
            Criterion::ArtifactPresent { label } => check_text(label, "artifact label"),
            Criterion::ObservationContains { needle } => check_text(needle, "observation needle"),
            Criterion::SubgoalComplete { subgoal_id } => check_id(subgoal_id, "subgoal"),
            Criterion::AllSubgoalsComplete => Ok(()),
            Criterion::Judged { description } => check_text(description, "judged criterion"),
        }
    }
}

fn artifact_kind_label(kind: &ArtifactKind) -> &'static str {
    match kind {
        ArtifactKind::Screenshot => "screenshot",
        ArtifactKind::DomSnapshot => "dom_snapshot",
        ArtifactKind::ExtractedData => "extracted_data",
        ArtifactKind::DownloadedFile => "downloaded_file",
        ArtifactKind::UploadedFile => "uploaded_file",
        ArtifactKind::Log => "log",
        ArtifactKind::Trace => "trace",
        ArtifactKind::Video => "video",
        ArtifactKind::Other { .. } => "other",
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CriterionResult {
    pub criterion: Criterion,
    pub outcome: CriterionOutcome,
}

/// Completion requires every `all_of` criterion satisfied and,
/// when `any_of` is non-empty, at least one of those satisfied.
/// An empty criteria set is never "complete" - that is the
/// classic vacuous-pass bug this spine refuses.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CompletionCriteria {
    pub all_of: Vec<Criterion>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub any_of: Vec<Criterion>,
}

impl CompletionCriteria {
    pub fn all(criteria: Vec<Criterion>) -> Self {
        Self { all_of: criteria, any_of: Vec::new() }
    }
    pub fn is_empty(&self) -> bool {
        self.all_of.is_empty() && self.any_of.is_empty()
    }
    pub fn validate(&self) -> BehaviorResult<()> {
        for c in self.all_of.iter().chain(&self.any_of) {
            c.validate()?;
        }
        Ok(())
    }
    pub fn evaluate(&self, evidence: &Evidence) -> Vec<CriterionResult> {
        self.all_of
            .iter()
            .chain(&self.any_of)
            .map(|c| CriterionResult { criterion: c.clone(), outcome: c.evaluate(evidence) })
            .collect()
    }
    pub fn is_satisfied(&self, evidence: &Evidence) -> bool {
        if self.is_empty() {
            return false;
        }
        self.all_of
            .iter()
            .all(|c| c.evaluate(evidence) == CriterionOutcome::Satisfied)
            && (self.any_of.is_empty()
                || self
                    .any_of
                    .iter()
                    .any(|c| c.evaluate(evidence) == CriterionOutcome::Satisfied))
    }
}

/// Conditions under which a goal/subgoal must stop even though
/// it is not complete. Evaluated against a run snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "termination", rename_all = "snake_case")]
pub enum TerminationCriterion {
    StepBudgetExhausted,
    NoProgress { window: u32 },
    HumanHandoffRequired,
    FatalFailure,
    DeadlineExceeded,
    CostBudgetExhausted,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RunSnapshot {
    pub steps_used: u64,
    pub max_steps: u64,
    pub no_progress_streak: u32,
    pub awaiting_human: bool,
    pub fatal_failure: bool,
    pub deadline_exceeded: bool,
    pub cost_used: u64,
    pub max_cost: Option<u64>,
}

impl TerminationCriterion {
    pub fn is_met(&self, snap: &RunSnapshot) -> bool {
        match self {
            TerminationCriterion::StepBudgetExhausted => {
                snap.max_steps > 0 && snap.steps_used >= snap.max_steps
            }
            TerminationCriterion::NoProgress { window } => {
                *window > 0 && snap.no_progress_streak >= *window
            }
            TerminationCriterion::HumanHandoffRequired => snap.awaiting_human,
            TerminationCriterion::FatalFailure => snap.fatal_failure,
            TerminationCriterion::DeadlineExceeded => snap.deadline_exceeded,
            TerminationCriterion::CostBudgetExhausted => {
                snap.max_cost.map(|m| snap.cost_used >= m).unwrap_or(false)
            }
        }
    }
}

// ---------------------------------------------------------------- goal/task

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Goal {
    pub id: String,
    pub title: String,
    pub objective: String,
    pub completion: CompletionCriteria,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub termination: Vec<TerminationCriterion>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub constraints: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parameters: Vec<Parameter>,
}

impl Goal {
    pub fn validate(&self) -> BehaviorResult<()> {
        check_id(&self.id, "goal")?;
        check_text(&self.title, "goal title")?;
        check_text(&self.objective, "goal objective")?;
        if self.completion.is_empty() {
            return err(
                "GOAL_NO_COMPLETION_CRITERIA",
                "a goal without completion criteria can never be proven complete",
            );
        }
        self.completion.validate()?;
        for p in &self.parameters {
            p.validate()?;
        }
        Ok(())
    }

    /// Structural compatibility with agent-core intake: the
    /// objective and constraints carry over, and assurance-
    /// grammar acceptance strings become evidence criteria
    /// (`contains:x` / `non_empty` map exactly; anything else
    /// becomes a `Judged` criterion that stays `Unknown` until
    /// a validator records a verdict - never auto-passed).
    pub fn from_goal_spec(id: &str, spec: &GoalSpec) -> Self {
        let mut criteria: Vec<Criterion> = spec
            .acceptance
            .iter()
            .map(|a| {
                if let Some(needle) = a.strip_prefix("contains:") {
                    Criterion::ObservationContains { needle: needle.trim().to_string() }
                } else {
                    Criterion::Judged { description: a.clone() }
                }
            })
            .collect();
        if criteria.is_empty() {
            criteria.push(Criterion::AllSubgoalsComplete);
        }
        Self {
            id: id.to_string(),
            title: spec.objective.chars().take(80).collect(),
            objective: spec.objective.clone(),
            completion: CompletionCriteria::all(criteria),
            termination: vec![
                TerminationCriterion::StepBudgetExhausted,
                TerminationCriterion::FatalFailure,
            ],
            constraints: spec.constraints.clone(),
            parameters: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubgoalStatus {
    Pending,
    Active,
    Complete,
    Failed,
    Skipped,
    Terminated,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Subgoal {
    pub id: String,
    pub title: String,
    pub objective: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<String>,
    pub completion: CompletionCriteria,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub termination: Vec<TerminationCriterion>,
    /// Per-subgoal step cap; `None` inherits the run budget.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_steps: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outputs: Vec<OutputSpec>,
    pub status: SubgoalStatus,
}

impl Subgoal {
    pub fn new(id: &str, title: &str, objective: &str, completion: CompletionCriteria) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            objective: objective.into(),
            depends_on: Vec::new(),
            completion,
            termination: Vec::new(),
            max_steps: None,
            outputs: Vec::new(),
            status: SubgoalStatus::Pending,
        }
    }
    pub fn validate(&self) -> BehaviorResult<()> {
        check_id(&self.id, "subgoal")?;
        check_text(&self.title, "subgoal title")?;
        check_text(&self.objective, "subgoal objective")?;
        if self.completion.is_empty() {
            return err(
                "SUBGOAL_NO_COMPLETION_CRITERIA",
                format!("subgoal {} has no completion criteria", self.id),
            );
        }
        self.completion.validate()?;
        if self.max_steps == Some(0) {
            return err("SUBGOAL_ZERO_STEP_CAP", format!("subgoal {} max_steps is 0", self.id));
        }
        let mut outputs = HashSet::new();
        for o in &self.outputs {
            check_id(&o.name, "output")?;
            if !outputs.insert(o.name.as_str()) {
                return err("DUPLICATE_OUTPUT", format!("subgoal {} repeats output {}", self.id, o.name));
            }
        }
        Ok(())
    }
}

/// A goal decomposed into subgoals with a dependency order.
/// Decomposition is data the Planner produces and the spine
/// validates; it is never trusted as-is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub goal_id: String,
    pub title: String,
    pub subgoals: Vec<Subgoal>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parameters: Vec<Parameter>,
}

impl Task {
    pub fn validate(&self) -> BehaviorResult<()> {
        check_id(&self.id, "task")?;
        check_id(&self.goal_id, "goal")?;
        check_text(&self.title, "task title")?;
        if self.subgoals.is_empty() {
            return err("TASK_NO_SUBGOALS", "a task needs at least one subgoal");
        }
        if self.subgoals.len() > MAX_SUBGOALS {
            return err("TASK_TOO_MANY_SUBGOALS", format!("task exceeds {MAX_SUBGOALS} subgoals"));
        }
        let mut ids = HashSet::new();
        for sg in &self.subgoals {
            sg.validate()?;
            if !ids.insert(sg.id.as_str()) {
                return err("DUPLICATE_SUBGOAL", format!("duplicate subgoal {}", sg.id));
            }
        }
        for sg in &self.subgoals {
            let mut deps = HashSet::new();
            for dep in &sg.depends_on {
                if dep == &sg.id {
                    return err("SUBGOAL_SELF_DEPENDENCY", format!("subgoal {} depends on itself", sg.id));
                }
                if !ids.contains(dep.as_str()) {
                    return err(
                        "SUBGOAL_UNKNOWN_DEPENDENCY",
                        format!("subgoal {} depends on unknown {dep}", sg.id),
                    );
                }
                if !deps.insert(dep.as_str()) {
                    return err("SUBGOAL_DUPLICATE_DEPENDENCY", format!("subgoal {} repeats {dep}", sg.id));
                }
            }
        }
        // Cycle check via topological levels.
        self.levels()?;
        for p in &self.parameters {
            p.validate()?;
        }
        Ok(())
    }

    /// Topological levels: subgoals in one level are independent.
    pub fn levels(&self) -> BehaviorResult<Vec<Vec<String>>> {
        let mut done: BTreeSet<String> = BTreeSet::new();
        let mut levels = Vec::new();
        loop {
            let level: Vec<String> = self
                .subgoals
                .iter()
                .filter(|sg| {
                    !done.contains(&sg.id)
                        && sg.depends_on.iter().all(|d| done.contains(d))
                })
                .map(|sg| sg.id.clone())
                .collect();
            if level.is_empty() {
                if done.len() == self.subgoals.len() {
                    return Ok(levels);
                }
                return err("SUBGOAL_CYCLE", "subgoal dependencies contain a cycle");
            }
            for id in &level {
                done.insert(id.clone());
            }
            levels.push(level);
        }
    }

    /// Pending subgoals whose dependencies are all complete.
    pub fn ready(&self) -> Vec<String> {
        let complete: HashSet<&str> = self
            .subgoals
            .iter()
            .filter(|sg| sg.status == SubgoalStatus::Complete)
            .map(|sg| sg.id.as_str())
            .collect();
        self.subgoals
            .iter()
            .filter(|sg| {
                sg.status == SubgoalStatus::Pending
                    && sg.depends_on.iter().all(|d| complete.contains(d.as_str()))
            })
            .map(|sg| sg.id.clone())
            .collect()
    }

    pub fn subgoal_mut(&mut self, id: &str) -> Option<&mut Subgoal> {
        self.subgoals.iter_mut().find(|sg| sg.id == id)
    }
}

// ---------------------------------------------------------------- handoff

/// Why a run must stop and involve a human. These are never
/// worked around by the spine: no credential entry, no CAPTCHA
/// solving, no payment submission, no silent confirmation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandoffReason {
    /// A sign-in (including any second factor) is required.
    LoginRequired,
    PaymentRequired,
    CaptchaPresent,
    /// A consequential or irreversible step needs an explicit
    /// human yes, or an uncertain outcome must be checked.
    ConfirmationRequired,
    /// The human wants to watch the run live before it proceeds.
    Watch,
    /// The human takes control of the session directly.
    Takeover,
}

impl HandoffReason {
    pub fn as_str(&self) -> &'static str {
        match self {
            HandoffReason::LoginRequired => "login_required",
            HandoffReason::PaymentRequired => "payment_required",
            HandoffReason::CaptchaPresent => "captcha_present",
            HandoffReason::ConfirmationRequired => "confirmation_required",
            HandoffReason::Watch => "watch",
            HandoffReason::Takeover => "takeover",
        }
    }
    /// After resolution the actor must re-observe before acting:
    /// the page state the plan assumed may have changed under
    /// the human's hands. True for every reason; kept as a
    /// method so a future read-only reason can opt out openly.
    pub fn requires_reobservation(&self) -> bool {
        true
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HandoffRequest {
    pub id: String,
    pub reason: HandoffReason,
    pub step: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subgoal_id: Option<String>,
    /// What the human is being asked to do, in plain words.
    /// Must never ask for a password or code to be pasted back.
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_artifacts: Vec<ArtifactRef>,
}

impl HandoffRequest {
    pub fn validate(&self) -> BehaviorResult<()> {
        check_id(&self.id, "handoff")?;
        check_text(&self.prompt, "handoff prompt")?;
        for a in &self.context_artifacts {
            a.validate()?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum HandoffOutcome {
    /// The human did the thing (signed in, paid, confirmed).
    Resolved { note: String },
    /// The human declined; the run must replan or fail, never
    /// proceed as if it had been approved.
    Declined { note: String },
    /// The human drove the session and handed it back.
    TakeoverComplete { note: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HandoffResolution {
    pub request_id: String,
    pub outcome: HandoffOutcome,
    pub resolved_by: String,
}

// ---------------------------------------------------------------- failure policy

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureClass {
    TransientNetwork,
    Timeout,
    ElementNotFound,
    ValidationFailed,
    RateLimited,
    ServerError,
    AuthRequired,
    Captcha,
    PaymentRequired,
    ConfirmationRequired,
    /// The action may or may not have taken effect. The most
    /// dangerous class: resending can double-submit.
    UncertainOutcome,
    BudgetExhausted,
    NoProgress,
    Fatal,
}

impl FailureClass {
    /// Failures that always route to a human, whatever the
    /// retry policy says.
    pub fn handoff_reason(&self) -> Option<HandoffReason> {
        match self {
            FailureClass::AuthRequired => Some(HandoffReason::LoginRequired),
            FailureClass::Captcha => Some(HandoffReason::CaptchaPresent),
            FailureClass::PaymentRequired => Some(HandoffReason::PaymentRequired),
            FailureClass::ConfirmationRequired => Some(HandoffReason::ConfirmationRequired),
            _ => None,
        }
    }
    pub fn is_retryable_by_default(&self) -> bool {
        matches!(
            self,
            FailureClass::TransientNetwork
                | FailureClass::Timeout
                | FailureClass::ElementNotFound
                | FailureClass::RateLimited
                | FailureClass::ServerError
        )
    }
}

/// How much damage repeating an action can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectClass {
    ReadOnly,
    /// Safe to repeat: repeating converges to the same state
    /// (goto a URL, set a field to a value, idempotency-keyed
    /// request).
    IdempotentWrite,
    /// Repeating may double-apply (submit, send, pay, create).
    NonIdempotent,
    /// Only a human may perform it (login, payment, CAPTCHA).
    HumanOnly,
}

impl EffectClass {
    pub fn safe_to_resend(&self) -> bool {
        matches!(self, EffectClass::ReadOnly | EffectClass::IdempotentWrite)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Backoff {
    pub base_ms: u64,
    /// Growth per attempt, in hundredths (200 = x2.0).
    pub multiplier_x100: u32,
    pub max_ms: u64,
    /// Deterministic jitter seed: same seed + attempt always
    /// yields the same delay, so runs replay identically.
    pub jitter_seed: u64,
}

impl Default for Backoff {
    fn default() -> Self {
        Self { base_ms: 500, multiplier_x100: 200, max_ms: 30_000, jitter_seed: 0 }
    }
}

impl Backoff {
    pub fn delay_for_attempt(&self, attempt: u32) -> u64 {
        let mut delay = self.base_ms as f64;
        for _ in 1..attempt.max(1) {
            delay *= f64::from(self.multiplier_x100) / 100.0;
            if delay > self.max_ms as f64 {
                break;
            }
        }
        let capped = (delay as u64).min(self.max_ms);
        if self.jitter_seed == 0 || capped == 0 {
            return capped;
        }
        // Deterministic jitter in [0, capped/4], from the seed.
        let mixed = fingerprint(&format!("{}:{}", self.jitter_seed, attempt));
        let n = u64::from_str_radix(&mixed[..8], 16).unwrap_or(0);
        capped + n % (capped / 4 + 1)
    }
    pub fn validate(&self) -> BehaviorResult<()> {
        if self.multiplier_x100 < 100 {
            return err("BACKOFF_SHRINKS", "backoff multiplier must be >= 1.0");
        }
        if self.max_ms < self.base_ms {
            return err("BACKOFF_MAX_BELOW_BASE", "backoff max_ms is below base_ms");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetryPolicy {
    /// Total attempts including the first. 1 = never retry.
    pub max_attempts: u32,
    pub backoff: Backoff,
    /// Classes this node may retry. Human-routed and fatal
    /// classes are refused here even if listed.
    pub retryable: Vec<FailureClass>,
    /// Must stay `false`: an uncertain non-idempotent action is
    /// never resent automatically. The field exists so a plan
    /// that asks for it is rejected loudly at validation time
    /// instead of being silently honored by a driver.
    pub allow_uncertain_resend: bool,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 3,
            backoff: Backoff::default(),
            retryable: vec![
                FailureClass::TransientNetwork,
                FailureClass::Timeout,
                FailureClass::ElementNotFound,
                FailureClass::RateLimited,
                FailureClass::ServerError,
            ],
            allow_uncertain_resend: false,
        }
    }
}

impl RetryPolicy {
    pub fn none() -> Self {
        Self { max_attempts: 1, retryable: Vec::new(), ..Self::default() }
    }
    pub fn validate(&self) -> BehaviorResult<()> {
        if self.max_attempts == 0 || self.max_attempts > MAX_RETRY_ATTEMPTS {
            return err(
                "RETRY_ATTEMPTS_OUT_OF_RANGE",
                format!("max_attempts must be 1..={MAX_RETRY_ATTEMPTS}"),
            );
        }
        if self.allow_uncertain_resend {
            return err(
                "UNCERTAIN_RESEND_FORBIDDEN",
                "uncertain non-idempotent actions are never resent automatically",
            );
        }
        for class in &self.retryable {
            if class.handoff_reason().is_some()
                || matches!(
                    class,
                    FailureClass::Fatal
                        | FailureClass::UncertainOutcome
                        | FailureClass::BudgetExhausted
                )
            {
                return err(
                    "RETRY_CLASS_FORBIDDEN",
                    format!("{class:?} must never be retried automatically"),
                );
            }
        }
        self.backoff.validate()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReplanPolicy {
    pub max_replans: u32,
    pub triggers: Vec<FailureClass>,
    /// Completed subgoals and their outputs survive a replan;
    /// the planner may not quietly redo finished work.
    pub preserve_completed: bool,
}

impl Default for ReplanPolicy {
    fn default() -> Self {
        Self {
            max_replans: 3,
            triggers: vec![
                FailureClass::ElementNotFound,
                FailureClass::ValidationFailed,
                FailureClass::NoProgress,
            ],
            preserve_completed: true,
        }
    }
}

impl ReplanPolicy {
    pub fn validate(&self) -> BehaviorResult<()> {
        if self.max_replans > MAX_REPLANS_HARD_CAP {
            return err(
                "REPLAN_CAP_EXCEEDED",
                format!("max_replans exceeds {MAX_REPLANS_HARD_CAP}"),
            );
        }
        Ok(())
    }
}

/// What the spine decides after a failure. Exactly one of these;
/// a driver never improvises its own recovery.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum FailureDecision {
    Retry { next_attempt: u32, delay_ms: u64 },
    Replan { reason: String },
    Handoff { reason: HandoffReason },
    ContinueOnFailure,
    Fail { reason: String },
}

/// Decide recovery for one failed attempt. Order of precedence
/// is deliberate and safety-first:
/// 1. human-routed classes (auth/CAPTCHA/payment/confirmation)
///    always hand off;
/// 2. an uncertain outcome on a non-idempotent or human-only
///    effect hands off for confirmation - never a resend;
/// 3. fatal / budget failures fail (or continue, if the node
///    declared continue-on-failure and the class is not fatal);
/// 4. bounded retry for listed retryable classes;
/// 5. bounded replan for listed triggers;
/// 6. continue-on-failure, else fail.
#[allow(clippy::too_many_arguments)]
pub fn decide_failure(
    retry: &RetryPolicy,
    replan: &ReplanPolicy,
    class: FailureClass,
    effect: EffectClass,
    attempt: u32,
    replans_used: u32,
    continue_on_failure: bool,
) -> FailureDecision {
    if let Some(reason) = class.handoff_reason() {
        return FailureDecision::Handoff { reason };
    }
    if class == FailureClass::UncertainOutcome && !effect.safe_to_resend() {
        return FailureDecision::Handoff { reason: HandoffReason::ConfirmationRequired };
    }
    if class == FailureClass::Fatal {
        return FailureDecision::Fail { reason: "fatal failure".into() };
    }
    if class == FailureClass::BudgetExhausted {
        return FailureDecision::Fail { reason: "budget exhausted".into() };
    }
    if attempt < retry.max_attempts && retry.retryable.contains(&class) {
        let next = attempt + 1;
        return FailureDecision::Retry {
            next_attempt: next,
            delay_ms: retry.backoff.delay_for_attempt(next),
        };
    }
    if replans_used < replan.max_replans && replan.triggers.contains(&class) {
        return FailureDecision::Replan {
            reason: format!("{class:?} after {attempt} attempt(s)"),
        };
    }
    if continue_on_failure {
        return FailureDecision::ContinueOnFailure;
    }
    FailureDecision::Fail {
        reason: format!("{class:?} with retries and replans exhausted"),
    }
}

// ---------------------------------------------------------------- budget

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StepBudget {
    pub max_steps: u64,
    pub max_actions: u64,
    pub max_replans: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_wall_ms: Option<u64>,
    /// Abstract cost units (model tokens, API credits) as
    /// reported by the host; the spine only enforces the cap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_cost_units: Option<u64>,
}

impl Default for StepBudget {
    fn default() -> Self {
        Self {
            max_steps: 100,
            max_actions: 100,
            max_replans: 3,
            max_wall_ms: None,
            max_cost_units: None,
        }
    }
}

impl StepBudget {
    pub fn validate(&self) -> BehaviorResult<()> {
        if self.max_steps == 0 || self.max_steps > MAX_STEPS_HARD_CAP {
            return err(
                "BUDGET_STEPS_OUT_OF_RANGE",
                format!("max_steps must be 1..={MAX_STEPS_HARD_CAP}"),
            );
        }
        if self.max_actions == 0 || self.max_actions > MAX_STEPS_HARD_CAP {
            return err(
                "BUDGET_ACTIONS_OUT_OF_RANGE",
                format!("max_actions must be 1..={MAX_STEPS_HARD_CAP}"),
            );
        }
        if self.max_replans > MAX_REPLANS_HARD_CAP {
            return err("BUDGET_REPLANS_OUT_OF_RANGE", "max_replans over hard cap");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BudgetUsage {
    pub steps: u64,
    pub actions: u64,
    pub replans: u32,
    pub wall_ms: u64,
    pub cost_units: u64,
}

impl BudgetUsage {
    /// The first exhausted dimension, if any.
    pub fn exhausted(&self, budget: &StepBudget) -> Option<&'static str> {
        if self.steps >= budget.max_steps {
            Some("steps")
        } else if self.actions >= budget.max_actions {
            Some("actions")
        } else if self.replans > budget.max_replans {
            Some("replans")
        } else if budget.max_wall_ms.map(|m| self.wall_ms >= m).unwrap_or(false) {
            Some("wall_ms")
        } else if budget.max_cost_units.map(|m| self.cost_units >= m).unwrap_or(false) {
            Some("cost_units")
        } else {
            None
        }
    }
    pub fn remaining_steps(&self, budget: &StepBudget) -> u64 {
        budget.max_steps.saturating_sub(self.steps)
    }
}

// ---------------------------------------------------------------- progress

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProgressConfig {
    /// Consecutive observations with no new progress units and
    /// no state change before the run is declared stuck.
    pub no_progress_window: u32,
    /// How many times a short observation cycle must repeat
    /// before it counts as a loop (A-B-A-B-A-B at 3).
    pub loop_repetitions: u32,
}

impl Default for ProgressConfig {
    fn default() -> Self {
        Self { no_progress_window: 5, loop_repetitions: 3 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "assessment", rename_all = "snake_case")]
pub enum ProgressAssessment {
    Progressing,
    NoProgress { streak: u32 },
    LoopDetected { period: usize, repetitions: u32 },
}

/// Tracks observation fingerprints plus cumulative progress
/// units (completed subgoals, new outputs, validated steps -
/// whatever the host counts, monotonically). Detects both
/// "nothing is changing" and "the same short cycle repeats",
/// which a plain step cap cannot distinguish from real work.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProgressTracker {
    pub config: ProgressConfig,
    pub fingerprints: Vec<String>,
    pub best_progress_units: u64,
    pub no_progress_streak: u32,
}

impl Default for ProgressTracker {
    fn default() -> Self {
        Self::new(ProgressConfig::default())
    }
}

impl ProgressTracker {
    pub fn new(config: ProgressConfig) -> Self {
        Self {
            config,
            fingerprints: Vec::new(),
            best_progress_units: 0,
            no_progress_streak: 0,
        }
    }

    pub fn record(&mut self, observation_fingerprint: &str, progress_units: u64) -> ProgressAssessment {
        let changed = self
            .fingerprints
            .last()
            .map(|last| last != observation_fingerprint)
            .unwrap_or(true);
        let advanced = progress_units > self.best_progress_units;
        if advanced {
            self.best_progress_units = progress_units;
        }
        if advanced || changed {
            // A changed observation alone is weak progress: it
            // resets the streak only when units also advanced,
            // otherwise endless navigation looks like work.
            if advanced {
                self.no_progress_streak = 0;
            } else {
                self.no_progress_streak += 1;
            }
        } else {
            self.no_progress_streak += 1;
        }
        self.fingerprints.push(observation_fingerprint.to_string());
        // Keep the window bounded; loop detection only needs
        // the recent tail.
        let keep = 64usize;
        if self.fingerprints.len() > keep {
            let drop = self.fingerprints.len() - keep;
            self.fingerprints.drain(..drop);
        }
        if let Some((period, repetitions)) = self.detect_loop() {
            return ProgressAssessment::LoopDetected { period, repetitions };
        }
        if self.no_progress_streak >= self.config.no_progress_window.max(1) {
            return ProgressAssessment::NoProgress { streak: self.no_progress_streak };
        }
        ProgressAssessment::Progressing
    }

    fn detect_loop(&self) -> Option<(usize, u32)> {
        let fps = &self.fingerprints;
        let reps_needed = self.config.loop_repetitions.max(2) as usize;
        for period in 1..=4usize {
            let needed = period * reps_needed;
            if fps.len() < needed {
                continue;
            }
            let tail = &fps[fps.len() - needed..];
            let pattern = &tail[..period];
            // A period-1 "loop" of identical fingerprints is
            // no-progress, reported as such, not as a cycle.
            if period == 1 {
                continue;
            }
            if pattern.iter().collect::<HashSet<_>>().len() < period {
                continue;
            }
            if tail.chunks(period).all(|chunk| chunk == pattern) {
                return Some((period, reps_needed as u32));
            }
        }
        None
    }
}

// ---------------------------------------------------------------- records

/// Signals a host driver can report from an observation. The
/// human-routed ones make the spine hand off automatically;
/// a driver cannot "forget" to mention a CAPTCHA it reported.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "signal", rename_all = "snake_case")]
pub enum Signal {
    PageLoaded,
    ElementFound { label: String },
    ElementMissing { label: String },
    ErrorBanner { message: String },
    LoginRequired,
    CaptchaPresent,
    PaymentRequired,
    ConfirmationRequired,
    DownloadComplete,
    NoChange,
}

impl Signal {
    pub fn handoff_reason(&self) -> Option<HandoffReason> {
        match self {
            Signal::LoginRequired => Some(HandoffReason::LoginRequired),
            Signal::CaptchaPresent => Some(HandoffReason::CaptchaPresent),
            Signal::PaymentRequired => Some(HandoffReason::PaymentRequired),
            Signal::ConfirmationRequired => Some(HandoffReason::ConfirmationRequired),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Observation {
    pub step: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub signals: Vec<Signal>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artifact_refs: Vec<ArtifactRef>,
    /// Computed by [`Observation::new`]; stored so checkpoints
    /// and loop detection do not recompute differently.
    pub fingerprint: String,
}

impl Observation {
    pub fn new(step: u64, node_id: Option<String>, summary: &str) -> Self {
        let mut obs = Self {
            step,
            node_id,
            url: None,
            title: None,
            summary: summary.to_string(),
            signals: Vec::new(),
            artifact_refs: Vec::new(),
            fingerprint: String::new(),
        };
        obs.fingerprint = obs.compute_fingerprint();
        obs
    }
    pub fn compute_fingerprint(&self) -> String {
        let signals = serde_json::to_string(&self.signals).unwrap_or_default();
        fingerprint(&format!(
            "{}|{}|{}|{}",
            self.url.as_deref().unwrap_or(""),
            self.title.as_deref().unwrap_or(""),
            self.summary,
            signals
        ))
    }
    pub fn refresh_fingerprint(&mut self) {
        self.fingerprint = self.compute_fingerprint();
    }
    pub fn required_handoff(&self) -> Option<HandoffReason> {
        self.signals.iter().find_map(|s| s.handoff_reason())
    }
    pub fn validate(&self) -> BehaviorResult<()> {
        check_text(&self.summary, "observation summary")?;
        for a in &self.artifact_refs {
            a.validate()?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionStatus {
    Proposed,
    Dispatched,
    Acknowledged,
    /// Sent, but whether it took effect is unknown.
    Uncertain,
    Completed,
    Failed,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActionRecord {
    pub step: u64,
    pub node_id: String,
    pub block: BlockKind,
    pub intent: String,
    pub effect: EffectClass,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
    pub attempt: u32,
    pub status: ActionStatus,
}

impl ActionRecord {
    /// An idempotency key makes a write safe to resend even
    /// after an uncertain outcome - the one honest exception,
    /// and only when the key was actually sent with it.
    pub fn effective_effect(&self) -> EffectClass {
        if self.effect == EffectClass::NonIdempotent && self.idempotency_key.is_some() {
            EffectClass::IdempotentWrite
        } else {
            self.effect
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Pass,
    Fail,
    Inconclusive,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ValidationRecord {
    pub step: u64,
    pub node_id: String,
    pub verdict: Verdict,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub criteria_results: Vec<CriterionResult>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence_artifacts: Vec<ArtifactRef>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notes: String,
}

impl ValidationRecord {
    /// A `Pass` verdict contradicted by its own criteria
    /// results is rejected: the validator's word does not
    /// override recorded evidence.
    pub fn validate(&self) -> BehaviorResult<()> {
        check_id(&self.node_id, "node")?;
        if self.verdict == Verdict::Pass
            && self
                .criteria_results
                .iter()
                .any(|r| r.outcome != CriterionOutcome::Satisfied)
        {
            return err(
                "VALIDATION_PASS_CONTRADICTED",
                "verdict is Pass but a criterion is not Satisfied",
            );
        }
        for a in &self.evidence_artifacts {
            a.validate()?;
        }
        Ok(())
    }
}

/// One step of the run: what was seen, what was done, and how
/// it was judged. Any part may be absent (a pure observation
/// step, a skipped node), but the record itself always exists
/// once a step is consumed from the budget.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StepRecord {
    pub step: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subgoal_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observation: Option<Observation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<ActionRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation: Option<ValidationRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<ProgressAssessment>,
}

// ---------------------------------------------------------------- blocks

/// The workflow block vocabulary. Every block a plan can
/// contain is one of these; there is no free-form escape hatch
/// node, so validation, budgeting, and handoff rules apply
/// uniformly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockKind {
    Navigation,
    Action,
    Extraction,
    Login,
    Goto,
    Wait,
    Human,
    Validation,
    Conditional,
    Loop,
    Http,
    File,
    Code,
    Email,
    Trigger,
}

impl BlockKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            BlockKind::Navigation => "navigation",
            BlockKind::Action => "action",
            BlockKind::Extraction => "extraction",
            BlockKind::Login => "login",
            BlockKind::Goto => "goto",
            BlockKind::Wait => "wait",
            BlockKind::Human => "human",
            BlockKind::Validation => "validation",
            BlockKind::Conditional => "conditional",
            BlockKind::Loop => "loop",
            BlockKind::Http => "http",
            BlockKind::File => "file",
            BlockKind::Code => "code",
            BlockKind::Email => "email",
            BlockKind::Trigger => "trigger",
        }
    }
    pub fn all() -> [BlockKind; 15] {
        [
            BlockKind::Navigation, BlockKind::Action, BlockKind::Extraction,
            BlockKind::Login, BlockKind::Goto, BlockKind::Wait, BlockKind::Human,
            BlockKind::Validation, BlockKind::Conditional, BlockKind::Loop,
            BlockKind::Http, BlockKind::File, BlockKind::Code, BlockKind::Email,
            BlockKind::Trigger,
        ]
    }
    /// Default effect classification; a node may declare a
    /// stronger (less safe) class, never a weaker one than the
    /// block's floor for human-only kinds.
    pub fn default_effect(&self) -> EffectClass {
        match self {
            BlockKind::Extraction
            | BlockKind::Wait
            | BlockKind::Validation
            | BlockKind::Conditional
            | BlockKind::Trigger => EffectClass::ReadOnly,
            BlockKind::Navigation | BlockKind::Goto | BlockKind::Loop => {
                EffectClass::IdempotentWrite
            }
            BlockKind::Action | BlockKind::Http | BlockKind::File | BlockKind::Code
            | BlockKind::Email => EffectClass::NonIdempotent,
            BlockKind::Login | BlockKind::Human => EffectClass::HumanOnly,
        }
    }
    /// Connector family this block routes to in agent-core
    /// terms. Browser-family blocks name the (host-owned)
    /// browser connector, which agent-core fails closed on.
    pub fn connector_id(&self) -> &'static str {
        match self {
            BlockKind::Navigation
            | BlockKind::Action
            | BlockKind::Extraction
            | BlockKind::Login
            | BlockKind::Goto
            | BlockKind::Wait
            | BlockKind::Human
            | BlockKind::Conditional
            | BlockKind::Loop => "browser",
            BlockKind::File => "files",
            BlockKind::Code => "code",
            BlockKind::Validation => "model",
            BlockKind::Http | BlockKind::Email | BlockKind::Trigger => "external",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "condition", rename_all = "snake_case")]
pub enum ConditionExpr {
    Always,
    Never,
    OutputPresent { output: String },
    OutputEquals { output: String, value: Value },
    ObservationContains { needle: String },
    SubgoalComplete { subgoal_id: String },
}

impl ConditionExpr {
    pub fn evaluate(&self, evidence: &Evidence) -> bool {
        match self {
            ConditionExpr::Always => true,
            ConditionExpr::Never => false,
            ConditionExpr::OutputPresent { output } => evidence.outputs.contains_key(output),
            ConditionExpr::OutputEquals { output, value } => {
                evidence.outputs.get(output) == Some(value)
            }
            ConditionExpr::ObservationContains { needle } => evidence
                .observation_summaries
                .iter()
                .any(|s| s.contains(needle.as_str())),
            ConditionExpr::SubgoalComplete { subgoal_id } => {
                evidence.completed_subgoals.contains(subgoal_id)
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HttpMethod {
    Get,
    Head,
    Post,
    Put,
    Patch,
    Delete,
}

impl HttpMethod {
    pub fn is_idempotent(&self) -> bool {
        matches!(self, HttpMethod::Get | HttpMethod::Head | HttpMethod::Put | HttpMethod::Delete)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileOp {
    Read,
    Write,
    Download,
    Upload,
    Delete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerKind {
    Manual,
    Schedule,
    Webhook,
    Event,
}

/// Typed configuration per block kind. The variant *is* the
/// kind, so a block can never carry another kind's fields.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "block", rename_all = "snake_case")]
pub enum BlockConfig {
    Navigation {
        url: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        instruction: String,
    },
    Action {
        instruction: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target_label: Option<String>,
    },
    Extraction {
        instruction: String,
        /// Id of an [`ExtractionSchema`] the result must satisfy.
        schema_id: String,
    },
    Login {
        /// Human-readable provider/site label.
        provider_label: String,
        /// Reference to a credential held by the host's secure
        /// store - an id, never the secret itself. The spine
        /// rejects anything that looks like an inline secret.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        credential_ref: Option<String>,
    },
    Goto {
        target_node: String,
    },
    Wait {
        millis: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        until_signal: Option<String>,
    },
    Human {
        reason: HandoffReason,
        prompt: String,
    },
    Validation {
        criteria: Vec<Criterion>,
    },
    Conditional {
        condition: ConditionExpr,
        then_node: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        else_node: Option<String>,
    },
    Loop {
        body_nodes: Vec<String>,
        max_iterations: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        until: Option<ConditionExpr>,
    },
    Http {
        method: HttpMethod,
        url: String,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        headers: BTreeMap<String, String>,
        /// Reference to a secret header value in the host's
        /// secure store; inline Authorization is rejected.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        secret_ref: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        body_template: Option<String>,
    },
    File {
        op: FileOp,
        /// Workspace-relative path; absolute paths and `..`
        /// traversal are rejected at validation.
        path: String,
    },
    Code {
        language: String,
        entry: String,
        /// Must be true: unsandboxed code blocks are invalid.
        sandboxed: bool,
    },
    Email {
        recipients: Vec<String>,
        subject_template: String,
        body_template: String,
    },
    Trigger {
        kind: TriggerKind,
        expression: String,
    },
}

impl BlockConfig {
    pub fn kind(&self) -> BlockKind {
        match self {
            BlockConfig::Navigation { .. } => BlockKind::Navigation,
            BlockConfig::Action { .. } => BlockKind::Action,
            BlockConfig::Extraction { .. } => BlockKind::Extraction,
            BlockConfig::Login { .. } => BlockKind::Login,
            BlockConfig::Goto { .. } => BlockKind::Goto,
            BlockConfig::Wait { .. } => BlockKind::Wait,
            BlockConfig::Human { .. } => BlockKind::Human,
            BlockConfig::Validation { .. } => BlockKind::Validation,
            BlockConfig::Conditional { .. } => BlockKind::Conditional,
            BlockConfig::Loop { .. } => BlockKind::Loop,
            BlockConfig::Http { .. } => BlockKind::Http,
            BlockConfig::File { .. } => BlockKind::File,
            BlockConfig::Code { .. } => BlockKind::Code,
            BlockConfig::Email { .. } => BlockKind::Email,
            BlockConfig::Trigger { .. } => BlockKind::Trigger,
        }
    }

    /// Node ids this block references (branch/loop/goto
    /// targets), checked against the plan graph.
    pub fn referenced_nodes(&self) -> Vec<String> {
        match self {
            BlockConfig::Goto { target_node } => vec![target_node.clone()],
            BlockConfig::Conditional { then_node, else_node, .. } => {
                let mut v = vec![then_node.clone()];
                if let Some(e) = else_node {
                    v.push(e.clone());
                }
                v
            }
            BlockConfig::Loop { body_nodes, .. } => body_nodes.clone(),
            _ => Vec::new(),
        }
    }

    pub fn validate(&self) -> BehaviorResult<()> {
        match self {
            BlockConfig::Navigation { url, .. } => check_url(url),
            BlockConfig::Action { instruction, .. } => check_text(instruction, "action instruction"),
            BlockConfig::Extraction { instruction, schema_id } => {
                check_text(instruction, "extraction instruction")?;
                check_id(schema_id, "extraction schema")
            }
            BlockConfig::Login { provider_label, credential_ref } => {
                check_text(provider_label, "login provider label")?;
                if let Some(r) = credential_ref {
                    check_secret_ref(r)?;
                }
                Ok(())
            }
            BlockConfig::Goto { target_node } => check_id(target_node, "goto target"),
            BlockConfig::Wait { millis, .. } => {
                if *millis > MAX_WAIT_MS {
                    return err("WAIT_TOO_LONG", format!("wait exceeds {MAX_WAIT_MS} ms"));
                }
                Ok(())
            }
            BlockConfig::Human { prompt, .. } => check_text(prompt, "human prompt"),
            BlockConfig::Validation { criteria } => {
                if criteria.is_empty() {
                    return err("VALIDATION_NO_CRITERIA", "validation block needs criteria");
                }
                for c in criteria {
                    c.validate()?;
                }
                Ok(())
            }
            BlockConfig::Conditional { then_node, else_node, .. } => {
                check_id(then_node, "conditional then node")?;
                if let Some(e) = else_node {
                    check_id(e, "conditional else node")?;
                }
                Ok(())
            }
            BlockConfig::Loop { body_nodes, max_iterations, .. } => {
                if body_nodes.is_empty() {
                    return err("LOOP_EMPTY_BODY", "loop block needs body nodes");
                }
                if *max_iterations == 0 || *max_iterations > MAX_LOOP_ITERATIONS {
                    return err(
                        "LOOP_ITERATIONS_OUT_OF_RANGE",
                        format!("max_iterations must be 1..={MAX_LOOP_ITERATIONS}"),
                    );
                }
                for n in body_nodes {
                    check_id(n, "loop body node")?;
                }
                Ok(())
            }
            BlockConfig::Http { url, headers, secret_ref, .. } => {
                check_url(url)?;
                for name in headers.keys() {
                    if name.eq_ignore_ascii_case("authorization")
                        || name.eq_ignore_ascii_case("cookie")
                    {
                        return err(
                            "HTTP_INLINE_SECRET_HEADER",
                            "secret headers must go through secret_ref, not inline values",
                        );
                    }
                    if name.contains(['\r', '\n']) {
                        return err("HTTP_HEADER_INJECTION", "header name contains a newline");
                    }
                }
                if let Some(r) = secret_ref {
                    check_secret_ref(r)?;
                }
                Ok(())
            }
            BlockConfig::File { path, .. } => check_relative_path(path),
            BlockConfig::Code { language, entry, sandboxed } => {
                check_text(language, "code language")?;
                check_text(entry, "code entry")?;
                if !sandboxed {
                    return err("CODE_NOT_SANDBOXED", "code blocks must run sandboxed");
                }
                Ok(())
            }
            BlockConfig::Email { recipients, subject_template, body_template } => {
                if recipients.is_empty() {
                    return err("EMAIL_NO_RECIPIENTS", "email block needs recipients");
                }
                for r in recipients {
                    if !r.contains('@') || r.contains(['\r', '\n', ' ']) {
                        return err("EMAIL_BAD_RECIPIENT", format!("bad recipient {r:?}"));
                    }
                }
                if subject_template.contains(['\r', '\n']) {
                    return err("EMAIL_HEADER_INJECTION", "subject contains a newline");
                }
                check_text(subject_template, "email subject")?;
                check_text(body_template, "email body")
            }
            BlockConfig::Trigger { expression, .. } => check_text(expression, "trigger expression"),
        }
    }
}

fn check_url(url: &str) -> BehaviorResult<()> {
    check_text(url, "url")?;
    if url.contains(char::is_whitespace) {
        return err("URL_WHITESPACE", "url contains whitespace");
    }
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| BehaviorError::new("URL_NO_SCHEME", "url needs a scheme"))?;
    let authority = rest.split('/').next().unwrap_or("");
    if authority.contains('@') {
        return err("URL_CREDENTIALS", "url must not embed credentials");
    }
    let host = authority.split(':').next().unwrap_or("");
    let local = matches!(host, "localhost" | "127.0.0.1" | "[::1]");
    match scheme {
        "https" => Ok(()),
        "http" if local => Ok(()),
        "http" => err("URL_NOT_HTTPS", "non-local urls must be https"),
        other => err("URL_BAD_SCHEME", format!("unsupported url scheme {other}")),
    }
}

fn check_secret_ref(reference: &str) -> BehaviorResult<()> {
    check_id(reference, "secret reference")?;
    let lower = reference.to_lowercase();
    if ["password", "passwd", "secret=", "token=", "api_key", "apikey"]
        .iter()
        .any(|bad| lower.contains(bad))
    {
        return err(
            "SECRET_REF_LOOKS_INLINE",
            "secret reference looks like an inline secret; pass a store id only",
        );
    }
    Ok(())
}

fn check_relative_path(path: &str) -> BehaviorResult<()> {
    check_text(path, "file path")?;
    if path.starts_with('/') || path.starts_with('\\') || path.contains(':') && path.chars().nth(1) == Some(':') {
        return err("FILE_PATH_ABSOLUTE", "file path must be workspace-relative");
    }
    if path.split(['/', '\\']).any(|part| part == "..") {
        return err("FILE_PATH_TRAVERSAL", "file path must not contain ..");
    }
    Ok(())
}

/// One typed node of a workflow plan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BehaviorNode {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subgoal_id: Option<String>,
    pub title: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<String>,
    pub config: BlockConfig,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parameters: Vec<Parameter>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outputs: Vec<OutputSpec>,
    /// On failure (after retry/replan policy), record and move
    /// on instead of failing the run. Never applies to fatal
    /// failures or human-routed ones.
    pub continue_on_failure: bool,
    /// Node ids that run afterwards regardless of outcome
    /// (cleanup, close, report). Must exist in the plan.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub finally: Vec<String>,
    pub retry: RetryPolicy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    /// Declared effect; defaults to the block kind's class.
    /// May be stronger than the default, and for human-only
    /// blocks it may not be weakened.
    pub effect: EffectClass,
}

impl BehaviorNode {
    pub fn new(id: &str, title: &str, config: BlockConfig) -> Self {
        let effect = config.kind().default_effect();
        Self {
            id: id.into(),
            subgoal_id: None,
            title: title.into(),
            depends_on: Vec::new(),
            config,
            parameters: Vec::new(),
            outputs: Vec::new(),
            continue_on_failure: false,
            finally: Vec::new(),
            retry: RetryPolicy::default(),
            timeout_ms: None,
            effect,
        }
    }

    pub fn validate(&self) -> BehaviorResult<()> {
        check_id(&self.id, "node")?;
        check_text(&self.title, "node title")?;
        self.config.validate()?;
        self.retry.validate()?;
        if self.config.kind().default_effect() == EffectClass::HumanOnly
            && self.effect != EffectClass::HumanOnly
        {
            return err(
                "EFFECT_WEAKENED",
                format!("node {} is human-only and may not declare a weaker effect", self.id),
            );
        }
        // An idempotent HTTP method may honestly declare
        // IdempotentWrite; a POST may not claim ReadOnly.
        if let BlockConfig::Http { method, .. } = &self.config {
            if !method.is_idempotent() && self.effect == EffectClass::ReadOnly {
                return err(
                    "EFFECT_UNDERSTATED",
                    format!("node {} uses a non-idempotent method but claims read-only", self.id),
                );
            }
        }
        let mut params = HashSet::new();
        for p in &self.parameters {
            p.validate()?;
            if !params.insert(p.name.as_str()) {
                return err("DUPLICATE_PARAMETER", format!("node {} repeats {}", self.id, p.name));
            }
        }
        let mut outputs = HashSet::new();
        for o in &self.outputs {
            check_id(&o.name, "output")?;
            if !outputs.insert(o.name.as_str()) {
                return err("DUPLICATE_OUTPUT", format!("node {} repeats output {}", self.id, o.name));
            }
        }
        if self.timeout_ms == Some(0) {
            return err("NODE_ZERO_TIMEOUT", format!("node {} timeout is 0", self.id));
        }
        Ok(())
    }
}

/// A versioned workflow plan produced by the Planner. Versions
/// increase monotonically across replans; a stale plan can
/// never replace a newer one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkflowPlan {
    pub id: String,
    pub goal_id: String,
    pub version: u32,
    pub nodes: Vec<BehaviorNode>,
}

impl WorkflowPlan {
    pub fn validate(&self) -> BehaviorResult<()> {
        check_id(&self.id, "plan")?;
        check_id(&self.goal_id, "goal")?;
        if self.version == 0 {
            return err("PLAN_VERSION_ZERO", "plan version starts at 1");
        }
        if self.nodes.is_empty() {
            return err("PLAN_NO_NODES", "a plan needs at least one node");
        }
        if self.nodes.len() > MAX_BLOCK_NODES {
            return err("PLAN_TOO_MANY_NODES", format!("plan exceeds {MAX_BLOCK_NODES} nodes"));
        }
        let mut ids = HashSet::new();
        for node in &self.nodes {
            node.validate()?;
            if !ids.insert(node.id.as_str()) {
                return err("DUPLICATE_NODE", format!("duplicate node {}", node.id));
            }
        }
        for node in &self.nodes {
            for dep in &node.depends_on {
                if dep == &node.id {
                    return err("NODE_SELF_DEPENDENCY", format!("node {} depends on itself", node.id));
                }
                if !ids.contains(dep.as_str()) {
                    return err(
                        "NODE_UNKNOWN_DEPENDENCY",
                        format!("node {} depends on unknown {dep}", node.id),
                    );
                }
            }
            for target in node.config.referenced_nodes() {
                if !ids.contains(target.as_str()) {
                    return err(
                        "NODE_UNKNOWN_REFERENCE",
                        format!("node {} references unknown node {target}", node.id),
                    );
                }
            }
            for fin in &node.finally {
                if fin == &node.id {
                    return err("NODE_FINALLY_SELF", format!("node {} is its own finally", node.id));
                }
                if !ids.contains(fin.as_str()) {
                    return err(
                        "NODE_UNKNOWN_FINALLY",
                        format!("node {} finally references unknown {fin}", node.id),
                    );
                }
            }
        }
        self.levels()?;
        Ok(())
    }

    pub fn node(&self, id: &str) -> Option<&BehaviorNode> {
        self.nodes.iter().find(|n| n.id == id)
    }

    /// Dependency levels over `depends_on` edges only; branch,
    /// loop, and goto references are control flow inside the
    /// run, not scheduling edges.
    pub fn levels(&self) -> BehaviorResult<Vec<Vec<String>>> {
        let mut done: BTreeSet<String> = BTreeSet::new();
        let mut levels = Vec::new();
        loop {
            let level: Vec<String> = self
                .nodes
                .iter()
                .filter(|n| {
                    !done.contains(&n.id) && n.depends_on.iter().all(|d| done.contains(d))
                })
                .map(|n| n.id.clone())
                .collect();
            if level.is_empty() {
                if done.len() == self.nodes.len() {
                    return Ok(levels);
                }
                return err("PLAN_CYCLE", "plan dependencies contain a cycle");
            }
            for id in &level {
                done.insert(id.clone());
            }
            levels.push(level);
        }
    }

    /// Structural bridge to agent-core: same ids, titles, and
    /// dependency shape, routed to the block's connector
    /// family. Agent-core fails closed on connectors it does
    /// not drive, so this conversion can never smuggle a
    /// browser/payment/email action into local execution.
    pub fn to_agent_core_nodes(&self) -> Vec<CorePlanNode> {
        self.nodes
            .iter()
            .map(|n| {
                CorePlanNode::new(
                    &n.id,
                    &n.title,
                    n.depends_on.clone(),
                    CoreAction::Connector {
                        connector: n.config.kind().connector_id().to_string(),
                        request: format!("{} block: {}", n.config.kind().as_str(), n.title),
                    },
                )
            })
            .collect()
    }

    pub fn to_canonical_json(&self) -> BehaviorResult<String> {
        to_canonical(self)
    }
}

// ---------------------------------------------------------------- extraction schema

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "field_type", rename_all = "snake_case")]
pub enum FieldType {
    Any,
    Text,
    Integer,
    Number,
    Boolean,
    Array { items: Box<FieldType> },
    Object { fields: Vec<FieldSchema> },
}

impl FieldType {
    fn accepts_shallow(&self, value: &Value) -> bool {
        match (self, value) {
            (FieldType::Any, _) => true,
            (FieldType::Text, Value::String(_)) => true,
            (FieldType::Integer, Value::Number(n)) => n.is_i64() || n.is_u64(),
            (FieldType::Number, Value::Number(_)) => true,
            (FieldType::Boolean, Value::Bool(_)) => true,
            (FieldType::Array { .. }, Value::Array(_)) => true,
            (FieldType::Object { .. }, Value::Object(_)) => true,
            _ => false,
        }
    }
    fn name(&self) -> &'static str {
        match self {
            FieldType::Any => "any",
            FieldType::Text => "text",
            FieldType::Integer => "integer",
            FieldType::Number => "number",
            FieldType::Boolean => "boolean",
            FieldType::Array { .. } => "array",
            FieldType::Object { .. } => "object",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldSchema {
    pub name: String,
    pub field_type: FieldType,
    pub required: bool,
    /// Allowed values; empty means unconstrained.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub enum_values: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimum: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maximum: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_length: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_length: Option<usize>,
    /// Substring the text value must contain (a deliberately
    /// small, predictable alternative to regex in schemas).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contains: Option<String>,
}

impl FieldSchema {
    pub fn required(name: &str, field_type: FieldType) -> Self {
        Self {
            name: name.into(),
            field_type,
            required: true,
            enum_values: Vec::new(),
            minimum: None,
            maximum: None,
            min_length: None,
            max_length: None,
            contains: None,
        }
    }
    fn validate(&self) -> BehaviorResult<()> {
        check_id(&self.name, "field")?;
        if let (Some(min), Some(max)) = (self.minimum, self.maximum) {
            if min > max {
                return err("SCHEMA_RANGE_INVERTED", format!("field {} minimum > maximum", self.name));
            }
        }
        if let (Some(min), Some(max)) = (self.min_length, self.max_length) {
            if min > max {
                return err("SCHEMA_LENGTH_INVERTED", format!("field {} min_length > max_length", self.name));
            }
        }
        if let FieldType::Object { fields } = &self.field_type {
            validate_field_set(fields)?;
        }
        if let FieldType::Array { items } = &self.field_type {
            if let FieldType::Object { fields } = items.as_ref() {
                validate_field_set(fields)?;
            }
        }
        Ok(())
    }
}

fn validate_field_set(fields: &[FieldSchema]) -> BehaviorResult<()> {
    let mut seen = HashSet::new();
    for f in fields {
        f.validate()?;
        if !seen.insert(f.name.as_str()) {
            return err("SCHEMA_DUPLICATE_FIELD", format!("duplicate field {}", f.name));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SchemaViolation {
    /// Dotted path, e.g. `items[2].price`.
    pub path: String,
    pub code: String,
    pub message: String,
}

/// Schema an extraction block's output must satisfy before the
/// Validator may pass the step. Extra fields are rejected
/// unless `allow_additional` is set - silently accepting
/// hallucinated fields is how extraction pipelines rot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtractionSchema {
    pub id: String,
    pub fields: Vec<FieldSchema>,
    pub allow_additional: bool,
}

impl ExtractionSchema {
    pub fn validate_schema(&self) -> BehaviorResult<()> {
        check_id(&self.id, "extraction schema")?;
        if self.fields.is_empty() {
            return err("SCHEMA_NO_FIELDS", "extraction schema needs fields");
        }
        validate_field_set(&self.fields)
    }

    /// All violations in `value` (empty = valid). Collects
    /// every problem instead of stopping at the first, so one
    /// replan can fix the whole extraction.
    pub fn validate_value(&self, value: &Value) -> Vec<SchemaViolation> {
        let mut out = Vec::new();
        validate_object(&self.fields, self.allow_additional, value, "", &mut out);
        out
    }

    pub fn is_valid(&self, value: &Value) -> bool {
        self.validate_value(value).is_empty()
    }
}

fn violation(out: &mut Vec<SchemaViolation>, path: &str, code: &str, message: String) {
    out.push(SchemaViolation {
        path: if path.is_empty() { "$".into() } else { path.into() },
        code: code.into(),
        message,
    });
}

fn validate_object(
    fields: &[FieldSchema],
    allow_additional: bool,
    value: &Value,
    path: &str,
    out: &mut Vec<SchemaViolation>,
) {
    let Some(obj) = value.as_object() else {
        violation(out, path, "TYPE_MISMATCH", "expected object".into());
        return;
    };
    for field in fields {
        let field_path = if path.is_empty() {
            field.name.clone()
        } else {
            format!("{path}.{}", field.name)
        };
        match obj.get(&field.name) {
            None => {
                if field.required {
                    violation(
                        out,
                        &field_path,
                        "MISSING_REQUIRED",
                        format!("required field {} is missing", field.name),
                    );
                }
            }
            Some(v) => validate_field(field, v, &field_path, allow_additional, out),
        }
    }
    if !allow_additional {
        let known: HashSet<&str> = fields.iter().map(|f| f.name.as_str()).collect();
        let mut extra: Vec<&String> =
            obj.keys().filter(|k| !known.contains(k.as_str())).collect();
        extra.sort();
        for key in extra {
            let p = if path.is_empty() { key.clone() } else { format!("{path}.{key}") };
            violation(out, &p, "ADDITIONAL_FIELD", format!("field {key} is not in the schema"));
        }
    }
}

fn validate_field(
    field: &FieldSchema,
    value: &Value,
    path: &str,
    allow_additional: bool,
    out: &mut Vec<SchemaViolation>,
) {
    if !field.field_type.accepts_shallow(value) {
        violation(
            out,
            path,
            "TYPE_MISMATCH",
            format!("expected {}, got {}", field.field_type.name(), json_kind(value)),
        );
        return;
    }
    if !field.enum_values.is_empty() && !field.enum_values.contains(value) {
        violation(out, path, "ENUM_MISMATCH", "value is not one of the allowed values".into());
    }
    if let Some(n) = value.as_f64() {
        if let Some(min) = field.minimum {
            if n < min {
                violation(out, path, "BELOW_MINIMUM", format!("{n} < minimum {min}"));
            }
        }
        if let Some(max) = field.maximum {
            if n > max {
                violation(out, path, "ABOVE_MAXIMUM", format!("{n} > maximum {max}"));
            }
        }
    }
    if let Some(s) = value.as_str() {
        let len = s.chars().count();
        if let Some(min) = field.min_length {
            if len < min {
                violation(out, path, "TOO_SHORT", format!("{len} chars < min_length {min}"));
            }
        }
        if let Some(max) = field.max_length {
            if len > max {
                violation(out, path, "TOO_LONG", format!("{len} chars > max_length {max}"));
            }
        }
        if let Some(needle) = &field.contains {
            if !s.contains(needle.as_str()) {
                violation(out, path, "MISSING_SUBSTRING", format!("text must contain {needle:?}"));
            }
        }
    }
    match &field.field_type {
        FieldType::Array { items } => {
            if let Some(arr) = value.as_array() {
                for (i, item) in arr.iter().enumerate() {
                    let item_path = format!("{path}[{i}]");
                    let probe = FieldSchema::required(&field.name, (**items).clone());
                    validate_field(&probe, item, &item_path, allow_additional, out);
                }
            }
        }
        FieldType::Object { fields } => {
            validate_object(fields, allow_additional, value, path, out);
        }
        _ => {}
    }
}

fn json_kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "text",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// Named schemas a plan's extraction blocks reference.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SchemaRegistry {
    pub schemas: BTreeMap<String, ExtractionSchema>,
}

impl SchemaRegistry {
    pub fn register(&mut self, schema: ExtractionSchema) -> BehaviorResult<()> {
        schema.validate_schema()?;
        if self.schemas.insert(schema.id.clone(), schema).is_some() {
            return err("SCHEMA_DUPLICATE_ID", "schema id already registered");
        }
        Ok(())
    }
    /// Every extraction block in the plan must name a
    /// registered schema; an extraction without a schema is
    /// unvalidated model output and is refused.
    pub fn check_plan(&self, plan: &WorkflowPlan) -> BehaviorResult<()> {
        for node in &plan.nodes {
            if let BlockConfig::Extraction { schema_id, .. } = &node.config {
                if !self.schemas.contains_key(schema_id) {
                    return err(
                        "EXTRACTION_SCHEMA_UNKNOWN",
                        format!("node {} references unregistered schema {schema_id}", node.id),
                    );
                }
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------- triad run

/// The three roles of the triad, plus the human and the spine
/// itself. Each phase has exactly one owner role; only that
/// role's methods may move the run out of the phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Planner,
    Actor,
    Validator,
    Human,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Intake,
    Planning,
    Planned,
    Acting,
    Validating,
    Replanning,
    AwaitingHuman,
    Completed,
    Failed,
    Terminated,
}

impl Phase {
    pub fn owner(&self) -> Role {
        match self {
            Phase::Intake | Phase::Completed | Phase::Failed | Phase::Terminated => Role::System,
            Phase::Planning | Phase::Replanning => Role::Planner,
            Phase::Planned | Phase::Acting => Role::Actor,
            Phase::Validating => Role::Validator,
            Phase::AwaitingHuman => Role::Human,
        }
    }
    pub fn is_terminal(&self) -> bool {
        matches!(self, Phase::Completed | Phase::Failed | Phase::Terminated)
    }
}

/// Audit entry for every phase transition, in order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunEventRecord {
    pub step: u64,
    pub event: String,
    pub phase_after: Phase,
}

/// One behavior run: goal, decomposition, current plan, budget,
/// records, outputs, artifacts, and handoff state. All fields
/// serialize deterministically, so a run is its own checkpoint:
/// [`BehaviorRun::to_canonical_json`] out,
/// [`BehaviorRun::from_json`] back in, byte-identical.
///
/// Legal flow:
/// `Intake -> Planning -> Planned -> Acting -> Validating ->
/// Planned ... -> Completed`, with `Replanning` entered from a
/// failure decision and `AwaitingHuman` from a handoff signal,
/// a human/login block, or an uncertain non-idempotent action.
/// After any handoff or replan the actor must record a fresh
/// observation before acting again.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BehaviorRun {
    pub goal: Goal,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<Task>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<WorkflowPlan>,
    pub phase: Phase,
    pub budget: StepBudget,
    pub usage: BudgetUsage,
    pub replan_policy: ReplanPolicy,
    pub progress: ProgressTracker,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub records: Vec<StepRecord>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub outputs: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artifacts: Vec<ArtifactRef>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub completed_nodes: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub failed_nodes: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff: Option<HandoffRequest>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub handoff_history: Vec<HandoffResolution>,
    /// Set after a handoff, replan, or retry decision: the
    /// next thing recorded must be an observation.
    pub must_observe_before_action: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<RunEventRecord>,
    handoff_seq: u64,
}

impl BehaviorRun {
    pub fn new(
        goal: Goal,
        task: Option<Task>,
        budget: StepBudget,
        replan_policy: ReplanPolicy,
    ) -> BehaviorResult<Self> {
        goal.validate()?;
        budget.validate()?;
        replan_policy.validate()?;
        if let Some(task) = &task {
            task.validate()?;
            if task.goal_id != goal.id {
                return err(
                    "TASK_GOAL_MISMATCH",
                    format!("task {} belongs to goal {}, not {}", task.id, task.goal_id, goal.id),
                );
            }
        }
        Ok(Self {
            goal,
            task,
            plan: None,
            phase: Phase::Intake,
            budget,
            usage: BudgetUsage::default(),
            replan_policy,
            progress: ProgressTracker::default(),
            records: Vec::new(),
            outputs: BTreeMap::new(),
            artifacts: Vec::new(),
            completed_nodes: BTreeSet::new(),
            failed_nodes: BTreeSet::new(),
            handoff: None,
            handoff_history: Vec::new(),
            must_observe_before_action: false,
            failure: None,
            events: Vec::new(),
            handoff_seq: 0,
        })
    }

    fn transition(&mut self, event: &str, phase: Phase) {
        self.phase = phase;
        self.events.push(RunEventRecord {
            step: self.usage.steps,
            event: event.to_string(),
            phase_after: phase,
        });
    }

    fn require_phase(&self, allowed: &[Phase], what: &str) -> BehaviorResult<()> {
        if allowed.contains(&self.phase) {
            Ok(())
        } else {
            err(
                "INVALID_TRANSITION",
                format!("{what} is not allowed in phase {:?} (owner {:?})", self.phase, self.phase.owner()),
            )
        }
    }

    pub fn accept_goal(&mut self) -> BehaviorResult<()> {
        self.require_phase(&[Phase::Intake], "accept_goal")?;
        self.transition("goal_accepted", Phase::Planning);
        Ok(())
    }

    /// Planner submits (or resubmits, after a replan decision)
    /// a plan. Versions must increase; completed subgoals and
    /// outputs are preserved across replans by construction -
    /// they live on the run, not on the plan.
    pub fn submit_plan(&mut self, plan: WorkflowPlan) -> BehaviorResult<()> {
        self.require_phase(&[Phase::Planning, Phase::Replanning], "submit_plan")?;
        plan.validate()?;
        if plan.goal_id != self.goal.id {
            return err(
                "PLAN_GOAL_MISMATCH",
                format!("plan {} belongs to goal {}, not {}", plan.id, plan.goal_id, self.goal.id),
            );
        }
        if let Some(current) = &self.plan {
            if plan.version <= current.version {
                return err(
                    "PLAN_VERSION_NOT_NEWER",
                    format!("plan version {} does not supersede {}", plan.version, current.version),
                );
            }
        }
        let replanning = self.phase == Phase::Replanning;
        self.plan = Some(plan);
        if replanning {
            self.must_observe_before_action = true;
        }
        self.transition("plan_ready", Phase::Planned);
        Ok(())
    }

    fn plan_node(&self, node_id: &str) -> BehaviorResult<BehaviorNode> {
        let plan = self
            .plan
            .as_ref()
            .ok_or_else(|| BehaviorError::new("NO_PLAN", "no plan has been submitted"))?;
        plan.node(node_id)
            .cloned()
            .ok_or_else(|| BehaviorError::new("UNKNOWN_NODE", format!("no node {node_id} in plan")))
    }

    fn consume_step(&mut self) -> BehaviorResult<u64> {
        if self.usage.steps >= self.budget.max_steps {
            self.failure = Some("step budget exhausted".into());
            self.transition("budget_exhausted", Phase::Terminated);
            return err("BUDGET_EXHAUSTED", "step budget exhausted");
        }
        self.usage.steps += 1;
        Ok(self.usage.steps)
    }

    /// Actor begins a node. Human-only blocks (login, human)
    /// do not "begin": they create a handoff and park the run
    /// in `AwaitingHuman`, returning the handoff error code so
    /// the host surfaces it instead of acting.
    pub fn begin_action(
        &mut self,
        node_id: &str,
        intent: &str,
        attempt: u32,
        idempotency_key: Option<String>,
    ) -> BehaviorResult<ActionRecord> {
        self.require_phase(&[Phase::Planned], "begin_action")?;
        if self.must_observe_before_action {
            return err(
                "REOBSERVATION_REQUIRED",
                "a fresh observation must be recorded before the next action",
            );
        }
        check_text(intent, "action intent")?;
        let node = self.plan_node(node_id)?;
        if node.effect == EffectClass::HumanOnly {
            let (reason, prompt) = match &node.config {
                BlockConfig::Human { reason, prompt } => (*reason, prompt.clone()),
                BlockConfig::Login { provider_label, .. } => (
                    HandoffReason::LoginRequired,
                    format!("Sign in to {provider_label} in the open session, then resume."),
                ),
                _ => (
                    HandoffReason::Takeover,
                    format!("Human action required for node {}", node.id),
                ),
            };
            self.open_handoff(reason, &prompt, Some(node.id.clone()), node.subgoal_id.clone());
            return err(
                "HANDOFF_REQUIRED",
                format!("node {} is human-only; handoff {} opened", node.id, reason.as_str()),
            );
        }
        let in_loop_body = self.plan.as_ref().map(|p| {
            p.nodes.iter().any(|n| match &n.config {
                BlockConfig::Loop { body_nodes, .. } => body_nodes.iter().any(|b| b == node_id),
                _ => false,
            })
        }).unwrap_or(false);
        if self.completed_nodes.contains(node_id) && !in_loop_body {
            return err("NODE_ALREADY_COMPLETE", format!("node {node_id} already completed"));
        }
        for dep in &node.depends_on {
            if !self.completed_nodes.contains(dep) {
                return err(
                    "NODE_DEPENDENCY_INCOMPLETE",
                    format!("node {node_id} waits on {dep}"),
                );
            }
        }
        if attempt == 0 || attempt > node.retry.max_attempts {
            return err(
                "ATTEMPT_OUT_OF_RANGE",
                format!("attempt {attempt} exceeds node retry policy {}", node.retry.max_attempts),
            );
        }
        if self.usage.actions >= self.budget.max_actions {
            self.failure = Some("action budget exhausted".into());
            self.transition("budget_exhausted", Phase::Terminated);
            return err("BUDGET_EXHAUSTED", "action budget exhausted");
        }
        let step = self.consume_step()?;
        self.usage.actions += 1;
        let record = ActionRecord {
            step,
            node_id: node.id.clone(),
            block: node.config.kind(),
            intent: intent.to_string(),
            effect: node.effect,
            idempotency_key,
            attempt,
            status: ActionStatus::Dispatched,
        };
        self.records.push(StepRecord {
            step,
            subgoal_id: node.subgoal_id.clone(),
            observation: None,
            action: Some(record.clone()),
            validation: None,
            progress: None,
        });
        self.transition("action_dispatched", Phase::Acting);
        Ok(record)
    }

    /// Mark the in-flight action's outcome. `Uncertain` on a
    /// non-idempotent effect immediately opens a confirmation
    /// handoff - the spine will not let the actor retry past it.
    pub fn settle_action(&mut self, status: ActionStatus) -> BehaviorResult<()> {
        self.require_phase(&[Phase::Acting], "settle_action")?;
        let Some(record) = self.records.last_mut() else {
            return err("NO_IN_FLIGHT_ACTION", "no step record to settle");
        };
        let Some(action) = record.action.as_mut() else {
            return err("NO_IN_FLIGHT_ACTION", "current step has no action");
        };
        action.status = status;
        let uncertain_unsafe = status == ActionStatus::Uncertain
            && !action.effective_effect().safe_to_resend();
        let node_id = action.node_id.clone();
        if uncertain_unsafe {
            self.open_handoff(
                HandoffReason::ConfirmationRequired,
                "An action's outcome is uncertain and repeating it could double-apply it. \
                 Check the result, then resume.",
                Some(node_id),
                None,
            );
        }
        Ok(())
    }

    /// Record an observation. In `Planned` it is a pure
    /// observation step (and clears the re-observation gate);
    /// in `Acting` it attaches to the in-flight step and moves
    /// the run to the Validator. A human-routed signal opens a
    /// handoff automatically.
    pub fn record_observation(
        &mut self,
        mut observation: Observation,
    ) -> BehaviorResult<ProgressAssessment> {
        self.require_phase(&[Phase::Planned, Phase::Acting], "record_observation")?;
        observation.validate()?;
        observation.refresh_fingerprint();
        for artifact in &observation.artifact_refs {
            if !self.artifacts.iter().any(|a| a.id == artifact.id) {
                self.artifacts.push(artifact.clone());
            }
        }
        let handoff = observation.required_handoff();
        let units = self.progress_units();
        let assessment = self.progress.record(&observation.fingerprint, units);
        if self.phase == Phase::Planned {
            let step = self.consume_step()?;
            observation.step = step;
            self.records.push(StepRecord {
                step,
                subgoal_id: None,
                observation: Some(observation),
                action: None,
                validation: None,
                progress: Some(assessment.clone()),
            });
            self.must_observe_before_action = false;
            self.transition("observation_recorded", Phase::Planned);
        } else {
            let Some(record) = self.records.last_mut() else {
                return err("NO_IN_FLIGHT_STEP", "acting without a step record");
            };
            if record.observation.is_some() {
                return err("OBSERVATION_ALREADY_RECORDED", "step already has an observation");
            }
            observation.step = record.step;
            record.observation = Some(observation);
            record.progress = Some(assessment.clone());
            self.transition("observation_recorded", Phase::Validating);
        }
        if let Some(reason) = handoff {
            self.open_handoff(
                reason,
                &format!("The observed page requires a human: {}.", reason.as_str()),
                None,
                None,
            );
        }
        Ok(assessment)
    }

    /// Validator records its verdict on the in-flight step. A
    /// pass completes the node; a fail or inconclusive verdict
    /// returns the run to `Planned`, where
    /// [`Self::handle_failure`] decides retry/replan/handoff.
    pub fn record_validation(&mut self, validation: ValidationRecord) -> BehaviorResult<Verdict> {
        self.require_phase(&[Phase::Validating], "record_validation")?;
        validation.validate()?;
        let verdict = validation.verdict;
        let node_id = validation.node_id.clone();
        for artifact in &validation.evidence_artifacts {
            if !self.artifacts.iter().any(|a| a.id == artifact.id) {
                self.artifacts.push(artifact.clone());
            }
        }
        let Some(record) = self.records.last_mut() else {
            return err("NO_IN_FLIGHT_STEP", "validating without a step record");
        };
        if record.validation.is_some() {
            return err("VALIDATION_ALREADY_RECORDED", "step already validated");
        }
        record.validation = Some(validation);
        if verdict == Verdict::Pass {
            self.completed_nodes.insert(node_id);
            self.failed_nodes.remove(&record_node_id(record));
        }
        self.transition("validation_recorded", Phase::Planned);
        Ok(verdict)
    }

    /// Apply the failure policy for a node and move the run to
    /// wherever the decision says. This is the only recovery
    /// path; drivers report the class, the spine decides.
    pub fn handle_failure(
        &mut self,
        node_id: &str,
        class: FailureClass,
        attempt: u32,
    ) -> BehaviorResult<FailureDecision> {
        self.require_phase(
            &[Phase::Planned, Phase::Acting, Phase::Validating],
            "handle_failure",
        )?;
        let node = self.plan_node(node_id)?;
        // An idempotency key actually sent with the action
        // upgrades its effect for the resend decision.
        let effect = self
            .records
            .iter()
            .rev()
            .filter_map(|r| r.action.as_ref())
            .find(|a| a.node_id == node_id)
            .map(|a| a.effective_effect())
            .unwrap_or(node.effect);
        let mut replan = self.replan_policy.clone();
        replan.max_replans = replan.max_replans.min(self.budget.max_replans);
        let decision = decide_failure(
            &node.retry,
            &replan,
            class,
            effect,
            attempt,
            self.usage.replans,
            node.continue_on_failure,
        );
        match &decision {
            FailureDecision::Retry { .. } => {
                self.must_observe_before_action = true;
                self.transition("failure_retry", Phase::Planned);
            }
            FailureDecision::Replan { .. } => {
                self.usage.replans += 1;
                self.transition("failure_replan", Phase::Replanning);
            }
            FailureDecision::Handoff { reason } => {
                self.open_handoff(
                    *reason,
                    &format!("Node {node_id} needs a human: {}.", reason.as_str()),
                    Some(node_id.to_string()),
                    node.subgoal_id.clone(),
                );
            }
            FailureDecision::ContinueOnFailure => {
                self.failed_nodes.insert(node_id.to_string());
                self.transition("failure_continued", Phase::Planned);
            }
            FailureDecision::Fail { reason } => {
                self.failed_nodes.insert(node_id.to_string());
                self.failure = Some(reason.clone());
                self.transition("failure_terminal", Phase::Failed);
            }
        }
        Ok(decision)
    }

    fn open_handoff(
        &mut self,
        reason: HandoffReason,
        prompt: &str,
        node_id: Option<String>,
        subgoal_id: Option<String>,
    ) {
        self.handoff_seq += 1;
        self.handoff = Some(HandoffRequest {
            id: format!("handoff-{}", self.handoff_seq),
            reason,
            step: self.usage.steps,
            node_id,
            subgoal_id,
            prompt: prompt.to_string(),
            context_artifacts: self.artifacts.iter().rev().take(4).cloned().collect(),
        });
        self.transition("handoff_requested", Phase::AwaitingHuman);
    }

    /// Explicitly park the run for a human (watch / takeover /
    /// confirmation the plan did not foresee).
    pub fn request_handoff(
        &mut self,
        reason: HandoffReason,
        prompt: &str,
    ) -> BehaviorResult<HandoffRequest> {
        self.require_phase(
            &[Phase::Planned, Phase::Acting, Phase::Validating],
            "request_handoff",
        )?;
        check_text(prompt, "handoff prompt")?;
        self.open_handoff(reason, prompt, None, None);
        Ok(self.handoff.clone().expect("just opened"))
    }

    /// Human resolves the open handoff. Declined never means
    /// approved: it routes to replan, or fails when replans are
    /// exhausted. Resolved/takeover returns to `Planned` with
    /// the re-observation gate set.
    pub fn resolve_handoff(&mut self, resolution: HandoffResolution) -> BehaviorResult<()> {
        self.require_phase(&[Phase::AwaitingHuman], "resolve_handoff")?;
        let Some(open) = self.handoff.take() else {
            return err("NO_OPEN_HANDOFF", "no handoff is open");
        };
        if resolution.request_id != open.id {
            self.handoff = Some(open);
            return err(
                "HANDOFF_ID_MISMATCH",
                format!("resolution is for {}, open handoff differs", resolution.request_id),
            );
        }
        let declined = matches!(resolution.outcome, HandoffOutcome::Declined { .. });
        self.handoff_history.push(resolution);
        if declined {
            if self.usage.replans < self.replan_policy.max_replans.min(self.budget.max_replans) {
                self.usage.replans += 1;
                self.transition("handoff_declined_replan", Phase::Replanning);
            } else {
                self.failure = Some("human declined and replans are exhausted".into());
                self.transition("handoff_declined_terminal", Phase::Failed);
            }
        } else {
            self.must_observe_before_action = open.reason.requires_reobservation();
            self.transition("handoff_resolved", Phase::Planned);
        }
        Ok(())
    }

    fn progress_units(&self) -> u64 {
        let completed = self
            .task
            .as_ref()
            .map(|t| {
                t.subgoals.iter().filter(|s| s.status == SubgoalStatus::Complete).count() as u64
            })
            .unwrap_or(0);
        completed * 100 + self.completed_nodes.len() as u64 * 10 + self.outputs.len() as u64
    }

    pub fn evidence(&self) -> Evidence {
        let (completed, total) = match &self.task {
            Some(task) => (
                task.subgoals
                    .iter()
                    .filter(|s| s.status == SubgoalStatus::Complete)
                    .map(|s| s.id.clone())
                    .collect(),
                task.subgoals.len(),
            ),
            None => (BTreeSet::new(), 0),
        };
        Evidence {
            outputs: self.outputs.clone(),
            artifacts: self.artifacts.clone(),
            observation_summaries: self
                .records
                .iter()
                .filter_map(|r| r.observation.as_ref().map(|o| o.summary.clone()))
                .collect(),
            completed_subgoals: completed,
            total_subgoals: total,
        }
    }

    pub fn snapshot(&self) -> RunSnapshot {
        RunSnapshot {
            steps_used: self.usage.steps,
            max_steps: self.budget.max_steps,
            no_progress_streak: self.progress.no_progress_streak,
            awaiting_human: self.phase == Phase::AwaitingHuman,
            fatal_failure: self.phase == Phase::Failed,
            deadline_exceeded: self
                .budget
                .max_wall_ms
                .map(|m| self.usage.wall_ms >= m)
                .unwrap_or(false),
            cost_used: self.usage.cost_units,
            max_cost: self.budget.max_cost_units,
        }
    }

    /// First goal termination criterion currently met, if any.
    pub fn termination_met(&self) -> Option<TerminationCriterion> {
        let snap = self.snapshot();
        self.goal.termination.iter().find(|c| c.is_met(&snap)).cloned()
    }

    /// Validate an extraction result against its schema and,
    /// only if valid, record it as the node's output. Invalid
    /// extractions change nothing.
    pub fn record_extraction(
        &mut self,
        node_id: &str,
        schema: &ExtractionSchema,
        value: Value,
    ) -> BehaviorResult<String> {
        let node = self.plan_node(node_id)?;
        match &node.config {
            BlockConfig::Extraction { schema_id, .. } if schema_id == &schema.id => {}
            BlockConfig::Extraction { schema_id, .. } => {
                return err(
                    "EXTRACTION_SCHEMA_MISMATCH",
                    format!("node {node_id} expects schema {schema_id}, got {}", schema.id),
                );
            }
            _ => {
                return err("NOT_EXTRACTION_NODE", format!("node {node_id} is not an extraction block"));
            }
        }
        schema.validate_schema()?;
        let violations = schema.validate_value(&value);
        if !violations.is_empty() {
            let paths: Vec<String> =
                violations.iter().map(|v| format!("{} ({})", v.path, v.code)).collect();
            return err(
                "EXTRACTION_INVALID",
                format!("extraction failed schema {}: {}", schema.id, paths.join(", ")),
            );
        }
        let output_name = node
            .outputs
            .first()
            .map(|o| o.name.clone())
            .unwrap_or_else(|| node.id.clone());
        self.outputs.insert(output_name.clone(), value);
        Ok(output_name)
    }

    pub fn record_outputs(&mut self, outputs: BTreeMap<String, Value>) {
        self.outputs.extend(outputs);
    }

    /// Complete a subgoal atomically: declared required
    /// outputs must be present and typed, and completion
    /// criteria must be satisfied by evidence including the
    /// new outputs. On any miss, nothing is recorded.
    pub fn complete_subgoal(
        &mut self,
        subgoal_id: &str,
        new_outputs: BTreeMap<String, Value>,
    ) -> BehaviorResult<()> {
        if self.phase.is_terminal() {
            return err("INVALID_TRANSITION", "run is terminal");
        }
        let Some(task) = &self.task else {
            return err("NO_TASK", "run has no task decomposition");
        };
        let Some(subgoal) = task.subgoals.iter().find(|s| s.id == subgoal_id).cloned() else {
            return err("UNKNOWN_SUBGOAL", format!("no subgoal {subgoal_id}"));
        };
        if subgoal.status == SubgoalStatus::Complete {
            return err("SUBGOAL_ALREADY_COMPLETE", format!("subgoal {subgoal_id} is complete"));
        }
        let complete: HashSet<&str> = task
            .subgoals
            .iter()
            .filter(|s| s.status == SubgoalStatus::Complete)
            .map(|s| s.id.as_str())
            .collect();
        for dep in &subgoal.depends_on {
            if !complete.contains(dep.as_str()) {
                return err(
                    "SUBGOAL_DEPENDENCY_INCOMPLETE",
                    format!("subgoal {subgoal_id} waits on {dep}"),
                );
            }
        }
        let mut candidate_outputs = self.outputs.clone();
        candidate_outputs.extend(new_outputs.clone());
        for spec in &subgoal.outputs {
            match candidate_outputs.get(&spec.name) {
                None if spec.required => {
                    return err(
                        "SUBGOAL_OUTPUT_MISSING",
                        format!("subgoal {subgoal_id} requires output {}", spec.name),
                    );
                }
                Some(value) if !spec.value_type.accepts(value) => {
                    return err(
                        "SUBGOAL_OUTPUT_TYPE",
                        format!("output {} must be {}", spec.name, spec.value_type.name()),
                    );
                }
                _ => {}
            }
        }
        let mut evidence = self.evidence();
        evidence.outputs = candidate_outputs;
        evidence.completed_subgoals.insert(subgoal_id.to_string());
        if !subgoal.completion.is_satisfied(&evidence) {
            let results = subgoal.completion.evaluate(&evidence);
            let unmet: Vec<String> = results
                .iter()
                .filter(|r| r.outcome != CriterionOutcome::Satisfied)
                .map(|r| format!("{:?}", r.outcome))
                .collect();
            return err(
                "SUBGOAL_CRITERIA_NOT_MET",
                format!("subgoal {subgoal_id} criteria not satisfied ({})", unmet.join(", ")),
            );
        }
        self.outputs.extend(new_outputs);
        if let Some(task) = &mut self.task {
            if let Some(sg) = task.subgoal_mut(subgoal_id) {
                sg.status = SubgoalStatus::Complete;
            }
        }
        self.events.push(RunEventRecord {
            step: self.usage.steps,
            event: format!("subgoal_complete:{subgoal_id}"),
            phase_after: self.phase,
        });
        Ok(())
    }

    /// Finally-clause nodes that are due: their owner finished
    /// (completed or failed-and-continued) and they have not
    /// run yet. Deterministic order (plan order).
    pub fn pending_finally(&self) -> Vec<String> {
        let Some(plan) = &self.plan else { return Vec::new() };
        let mut due = Vec::new();
        for node in &plan.nodes {
            if self.completed_nodes.contains(&node.id) || self.failed_nodes.contains(&node.id) {
                for fin in &node.finally {
                    if !self.completed_nodes.contains(fin) && !due.contains(fin) {
                        due.push(fin.clone());
                    }
                }
            }
        }
        due
    }

    /// Claim completion. Refused unless goal criteria are
    /// satisfied by evidence and every subgoal is complete -
    /// the run cannot talk its way into `Completed`.
    pub fn finish(&mut self) -> BehaviorResult<()> {
        self.require_phase(&[Phase::Planned], "finish")?;
        if let Some(task) = &self.task {
            let incomplete: Vec<&str> = task
                .subgoals
                .iter()
                .filter(|s| s.status != SubgoalStatus::Complete)
                .map(|s| s.id.as_str())
                .collect();
            if !incomplete.is_empty() {
                return err(
                    "GOAL_SUBGOALS_INCOMPLETE",
                    format!("subgoals not complete: {}", incomplete.join(", ")),
                );
            }
        }
        if !self.goal.completion.is_satisfied(&self.evidence()) {
            return err(
                "GOAL_CRITERIA_NOT_MET",
                "goal completion criteria are not satisfied by recorded evidence",
            );
        }
        self.transition("goal_completed", Phase::Completed);
        Ok(())
    }

    pub fn fail(&mut self, reason: &str) -> BehaviorResult<()> {
        if self.phase.is_terminal() {
            return err("INVALID_TRANSITION", "run is already terminal");
        }
        check_text(reason, "failure reason")?;
        self.failure = Some(reason.to_string());
        self.transition("goal_failed", Phase::Failed);
        Ok(())
    }

    pub fn terminate(&mut self, criterion: &TerminationCriterion) -> BehaviorResult<()> {
        if self.phase.is_terminal() {
            return err("INVALID_TRANSITION", "run is already terminal");
        }
        self.failure = Some(format!("terminated: {criterion:?}"));
        self.transition("goal_terminated", Phase::Terminated);
        Ok(())
    }

    /// Deterministic checkpoint form.
    pub fn to_canonical_json(&self) -> BehaviorResult<String> {
        to_canonical(self)
    }

    pub fn from_json(text: &str) -> BehaviorResult<Self> {
        let run: BehaviorRun = serde_json::from_str(text)
            .map_err(|e| BehaviorError::new("CHECKPOINT_PARSE", e.to_string()))?;
        run.goal.validate()?;
        run.budget.validate()?;
        run.replan_policy.validate()?;
        if let Some(task) = &run.task {
            task.validate()?;
        }
        if let Some(plan) = &run.plan {
            plan.validate()?;
        }
        Ok(run)
    }

    pub fn fingerprint(&self) -> BehaviorResult<String> {
        Ok(fingerprint(&self.to_canonical_json()?))
    }
}

fn record_node_id(record: &StepRecord) -> String {
    record
        .action
        .as_ref()
        .map(|a| a.node_id.clone())
        .unwrap_or_default()
}

/// Convenience for hosts: map of block kind -> count in a
/// plan, deterministic (BTreeMap) for reports.
pub fn plan_block_counts(plan: &WorkflowPlan) -> BTreeMap<String, usize> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for node in &plan.nodes {
        *counts.entry(node.config.kind().as_str().to_string()).or_default() += 1;
    }
    counts
}

/// Index a plan's nodes by id for host drivers.
pub fn plan_node_index(plan: &WorkflowPlan) -> HashMap<String, BehaviorNode> {
    plan.nodes.iter().map(|n| (n.id.clone(), n.clone())).collect()
}
