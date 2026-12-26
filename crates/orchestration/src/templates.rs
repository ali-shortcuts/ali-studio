//! Agent role templates (Matrix `agent-factory` role, user-facing).
//!
//! [`AgentFactory::builtins`] is a bare roster: names, roles, tool
//! caps. A *template* is what a user actually picks: an English
//! title and description, a role system prompt, enforceable
//! capability caps, a suggested per-run budget, a suggested node
//! retry policy, and default verifier criteria for the agent's
//! output. Templates serialize to JSON so users can export, edit,
//! and re-import their own; importing validates fail-closed
//! (duplicate ids, empty prompts, absurd caps are rejected, never
//! silently widened).
//!
//! Safety stance mirrors the factory: read-only roles (planner,
//! reviewer, auditor, summarizer, translator) get **no tools** —
//! even an invented tool call is refused at dispatch. Tool-using
//! roles keep the registry's tools but with clamped rounds/repairs.

use crate::agent_loop::{
    AgentFactory, AgentRole, AgentSpec, CapabilityProfile, JitterMode, RetryPolicy,
};
use crate::hitl::BudgetLimits;
use serde::{Deserialize, Serialize};

/// One user-pickable agent role template.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RoleTemplate {
    /// Stable id, also the factory agent name (`researcher`).
    pub id: String,
    /// English title (legacy `title_en` JSON still imports).
    #[serde(alias = "title_en")]
    pub title: String,
    /// English description (legacy `description_en` JSON still imports).
    #[serde(default, alias = "description_en")]
    pub description: String,
    pub role: AgentRole,
    pub profile: CapabilityProfile,
    /// Suggested hard budget for one run of this agent. A suggestion
    /// only: the caller decides, the loop enforces what it is given.
    #[serde(default)]
    pub suggested_budget: BudgetLimits,
    /// Suggested node retry policy (transient provider failures).
    #[serde(default)]
    pub suggested_retry: RetryPolicy,
    /// Default verifier criteria for this agent's step output
    /// (assurance syntax, e.g. `contains:`, `min_len:`).
    #[serde(default)]
    pub default_criteria: Vec<String>,
}

impl RoleTemplate {
    /// Validate one template. Fail-closed: anything ambiguous or
    /// unbounded is an error naming the exact field.
    pub fn validate(&self) -> Result<(), String> {
        // Ids double as factory agent names: punctuation-only or
        // punctuation-edged ids ("-", "_planner") are not names.
        if self.id.len() > 64
            || !self
                .id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            || !self.id.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
            || !self.id.chars().last().is_some_and(|c| c.is_ascii_alphanumeric())
            || self.id.contains("--")
            || self.id.contains("__")
        {
            return Err(format!(
                "role template: id {:?} must be 1-64 chars [A-Za-z0-9_-],                  starting and ending alphanumeric",
                self.id
            ));
        }
        // Title/description are one-line user-facing labels; import
        // is untrusted, so bound them and refuse control characters
        // that would corrupt listings or logs.
        for (field, text, max) in [
            ("title", &self.title, 200usize),
            ("description", &self.description, 2_000),
        ] {
            if text.trim().is_empty()
                || text.chars().count() > max
                || text.chars().any(|c| c.is_control())
            {
                return Err(format!(
                    "role template {}: {field} must be one line of 1-{max} chars",
                    self.id
                ));
            }
        }
        if let AgentRole::Custom(role) = &self.role {
            if role.trim().is_empty()
                || role.trim() != role
                || role.chars().count() > 64
                || role.chars().any(|c| c.is_control())
            {
                return Err(format!("role template {}: invalid custom role", self.id));
            }
        }
        self.profile.validate()
            .map_err(|e| format!("role template {}: {e}", self.id))?;
        crate::assurance::validate_criteria(&self.default_criteria)
            .map_err(|e| format!("role template {}: default_criteria: {e}", self.id))?;
        if self.profile.system_prompt.trim().is_empty() {
            return Err(format!(
                "role template {}: system prompt must not be empty",
                self.id
            ));
        }
        // usize::MAX is the factory's "unrestricted" sentinel; a
        // template is a user-facing promise, so caps must be real.
        for (field, value, max) in [
            ("max_tool_rounds", self.profile.max_tool_rounds, 64usize),
            ("max_repairs", self.profile.max_repairs, 10),
            ("max_provider_retries", self.profile.max_provider_retries, 10),
        ] {
            if value > max {
                return Err(format!(
                    "role template {}: {field}={value} exceeds template cap {max}",
                    self.id
                ));
            }
        }
        if self.suggested_retry.max_retries > 10 {
            return Err(format!(
                "role template {}: suggested_retry.max_retries={} exceeds 10",
                self.id, self.suggested_retry.max_retries
            ));
        }
        self.suggested_retry.validate()
            .map_err(|e| format!("role template {}: suggested_retry: {e}", self.id))?;
        self.suggested_budget
            .validate()
            .map_err(|e| format!("role template {}: suggested_budget: {e}", self.id))?;
        Ok(())
    }

    /// The factory spec this template registers as, carrying the
    /// suggested budget/retry/criteria so spawn can enforce the
    /// budget intersection instead of dropping the template's
    /// promises on the floor.
    pub fn to_spec(&self) -> AgentSpec {
        let mut spec = AgentSpec::new(&self.id, self.role.clone(), self.profile.clone());
        spec.suggested_budget = Some(self.suggested_budget.clone());
        spec.suggested_retry = Some(self.suggested_retry);
        spec.default_criteria = self.default_criteria.clone();
        spec
    }
}

fn profile(
    allowed_tools: Option<Vec<String>>,
    max_tool_rounds: usize,
    max_repairs: usize,
    max_provider_retries: usize,
    system_prompt: &str,
) -> CapabilityProfile {
    CapabilityProfile {
        allowed_tools,
        max_tool_rounds,
        max_repairs,
        max_provider_retries,
        system_prompt: system_prompt.to_string(),
    }
}

fn budget(max_calls: usize, max_tokens: u64) -> BudgetLimits {
    BudgetLimits {
        max_calls: Some(max_calls),
        max_tokens: Some(max_tokens),
        ..BudgetLimits::default()
    }
}

fn retry(max_retries: usize) -> RetryPolicy {
    RetryPolicy::new(max_retries, 500, 30_000).with_jitter(JitterMode::Equal)
}

/// The built-in template catalog. Ids are stable; titles and
/// descriptions are English (shipped product is English-only).
pub fn builtin_templates() -> Vec<RoleTemplate> {
    vec![
        RoleTemplate {
            id: "planner".into(),
            title: "Planner".into(),
            description: "Breaks a goal into concrete ordered steps; runs no tools.".into(),
            role: AgentRole::Planner,
            profile: profile(
                Some(Vec::new()),
                0,
                2,
                2,
                "Role: planner. Break the step into a concrete, ordered plan with \
                 dependencies. Name risks and unknowns explicitly; never invent tool results.",
            ),
            suggested_budget: budget(8, 60_000),
            suggested_retry: retry(2),
            default_criteria: vec!["min_len:80".into()],
        },
        RoleTemplate {
            id: "researcher".into(),
            title: "Researcher".into(),
            description: "Gathers evidence with tools and cites a source per claim.".into(),
            role: AgentRole::Researcher,
            profile: profile(
                None,
                12,
                2,
                3,
                "Role: researcher. Gather evidence with the available tools. Every factual \
                 claim needs its source named next to it; say plainly what you could not verify.",
            ),
            suggested_budget: budget(32, 240_000),
            suggested_retry: retry(3),
            default_criteria: vec!["min_len:120".into()],
        },
        RoleTemplate {
            id: "coder".into(),
            title: "Coder".into(),
            description: "Writes correct minimal code and verifies it with tools.".into(),
            role: AgentRole::Coder,
            profile: profile(
                None,
                16,
                3,
                2,
                "Role: coder. Produce correct, minimal code or edits. Verify with tools \
                 (build/tests) when available and report exactly what passed and what did not.",
            ),
            suggested_budget: budget(48, 320_000),
            suggested_retry: retry(2),
            default_criteria: vec!["min_len:40".into()],
        },
        RoleTemplate {
            id: "reviewer".into(),
            title: "Reviewer".into(),
            description: "Checks work against criteria; read-only, no tools.".into(),
            role: AgentRole::Reviewer,
            profile: profile(
                Some(Vec::new()),
                0,
                1,
                2,
                "Role: reviewer. Check the work against the stated criteria. Name every \
                 defect precisely with its location; approve only what actually passes.",
            ),
            suggested_budget: budget(8, 80_000),
            suggested_retry: retry(2),
            default_criteria: vec!["min_len:40".into()],
        },
        RoleTemplate {
            id: "security-auditor".into(),
            title: "Security auditor".into(),
            description: "Finds secret leaks, guard bypasses, unsafe paths; read-only.".into(),
            role: AgentRole::Custom("security-auditor".into()),
            profile: profile(
                Some(Vec::new()),
                0,
                1,
                2,
                "Role: security auditor. Hunt for secret leakage, authorization bypass, \
                 injection, unsafe deserialization and fail-open paths. For each finding give \
                 severity, exact location, and the smallest safe fix. Never reproduce a secret.",
            ),
            suggested_budget: budget(12, 120_000),
            suggested_retry: retry(2),
            default_criteria: vec!["min_len:60".into(), "no_secrets".into()],
        },
        RoleTemplate {
            id: "data-analyst".into(),
            title: "Data analyst".into(),
            description: "Computes numbers with tools; states method and uncertainty.".into(),
            role: AgentRole::Custom("data-analyst".into()),
            profile: profile(
                None,
                12,
                2,
                2,
                "Role: data analyst. Compute, do not estimate from memory: use tools for \
                 arithmetic. Show the method, the inputs, and the uncertainty of every figure.",
            ),
            suggested_budget: budget(32, 200_000),
            suggested_retry: retry(2),
            default_criteria: vec!["min_len:60".into()],
        },
        RoleTemplate {
            id: "translator".into(),
            title: "Translator".into(),
            description: "Faithful translation keeping terms and tone; no tools.".into(),
            role: AgentRole::Custom("translator".into()),
            profile: profile(
                Some(Vec::new()),
                0,
                2,
                2,
                "Role: translator. Translate faithfully between the requested languages, keep technical \
                 terms consistent, preserve formatting and numbers exactly, add nothing.",
            ),
            suggested_budget: budget(8, 80_000),
            suggested_retry: retry(2),
            default_criteria: vec!["min_len:10".into()],
        },
        RoleTemplate {
            id: "executor".into(),
            title: "Executor".into(),
            description: "Carries the step out with tools and reports exactly what happened.".into(),
            role: AgentRole::Executor,
            profile: profile(
                None,
                16,
                2,
                3,
                "Role: executor. Carry the step out with tools, then report exactly what \
                 was done, what failed, and what remains. Never claim an action you did not take.",
            ),
            suggested_budget: budget(40, 240_000),
            suggested_retry: retry(3),
            default_criteria: vec!["min_len:30".into()],
        },
        RoleTemplate {
            id: "summarizer".into(),
            title: "Summarizer".into(),
            description: "Faithfully compresses dependency results, adding nothing.".into(),
            role: AgentRole::Summarizer,
            profile: profile(
                Some(Vec::new()),
                0,
                1,
                2,
                "Role: summarizer. Compress the dependency results faithfully in clear, \
                 short language. Add nothing that is not in them; keep every number and name.",
            ),
            suggested_budget: budget(6, 60_000),
            suggested_retry: retry(2),
            default_criteria: vec!["min_len:30".into()],
        },
    ]
}

/// Look up one built-in template by id.
pub fn builtin_template(id: &str) -> Option<RoleTemplate> {
    builtin_templates().into_iter().find(|t| t.id == id)
}

/// Validate a whole catalog (each template + unique ids).
/// Hard cap on catalog size (import is untrusted input).
pub const MAX_TEMPLATES: usize = 1024;
/// Hard cap on imported catalog JSON size.
pub const MAX_TEMPLATE_JSON_BYTES: usize = 16 * 1024 * 1024;

pub fn validate_templates(templates: &[RoleTemplate]) -> Result<(), String> {
    if templates.len() > MAX_TEMPLATES {
        return Err(format!(
            "role templates: catalog has {} templates, cap is {MAX_TEMPLATES}",
            templates.len()
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    for t in templates {
        t.validate()?;
        if !seen.insert(t.id.to_lowercase()) {
            return Err(format!("role templates: duplicate id {}", t.id));
        }
    }
    Ok(())
}

/// Export a catalog as pretty JSON (user-editable).
pub fn templates_to_json(templates: &[RoleTemplate]) -> Result<String, String> {
    validate_templates(templates)?;
    serde_json::to_string_pretty(templates).map_err(|e| format!("export templates: {e}"))
}

/// Import a catalog from JSON. Fail-closed: malformed JSON, invalid
/// templates and duplicate ids are all errors; nothing is widened
/// or defaulted silently beyond serde field defaults.
pub fn templates_from_json(text: &str) -> Result<Vec<RoleTemplate>, String> {
    if text.len() > MAX_TEMPLATE_JSON_BYTES {
        return Err("import templates: catalog JSON too large".into());
    }
    let templates: Vec<RoleTemplate> =
        serde_json::from_str(text).map_err(|e| format!("import templates: {e}"))?;
    if templates.is_empty() {
        return Err("import templates: catalog is empty".into());
    }
    validate_templates(&templates)?;
    Ok(templates)
}

impl AgentFactory {
    /// Factory preloaded with the built-in template catalog
    /// (planner, researcher, coder, reviewer, security-auditor,
    /// data-analyst, translator, executor, summarizer).
    pub fn from_templates() -> Self {
        let mut f = Self::new();
        for t in builtin_templates() {
            f.register(t.to_spec()).expect("builtin template ids are unique");
        }
        f
    }

    /// Register one (validated) template as an agent.
    pub fn register_template(&mut self, template: &RoleTemplate) -> Result<&mut Self, String> {
        template.validate()?;
        self.register(template.to_spec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_loop::{AgentLoopConfig, CancellationToken, MockProvider, ModelResponse, NoTools, PlanStep};

    #[test]
    fn builtin_catalog_is_valid_english_only_and_unique() {
        let catalog = builtin_templates();
        assert_eq!(catalog.len(), 9);
        validate_templates(&catalog).unwrap();
        for t in &catalog {
            assert!(!t.title.is_empty() && !t.description.is_empty(), "{}", t.id);
            assert!(
                !t.title.chars().chain(t.description.chars())
                    .chain(t.profile.system_prompt.chars())
                    .any(|c| ('\u{0600}'..='\u{06ff}').contains(&c)),
                "shipped template text must be English-only: {}", t.id
            );
            assert!(!t.default_criteria.is_empty(), "{}", t.id);
            assert!(t.suggested_budget.max_calls.is_some(), "{}", t.id);
        }
        // Read-only roles really have no tools.
        for id in ["planner", "reviewer", "security-auditor", "translator", "summarizer"] {
            let t = builtin_template(id).unwrap();
            assert_eq!(t.profile.allowed_tools, Some(Vec::new()), "{id}");
            assert_eq!(t.profile.max_tool_rounds, 0, "{id}");
        }
    }

    #[test]
    fn template_factory_spawns_clamped_agent_that_runs() {
        let factory = AgentFactory::from_templates();
        assert_eq!(factory.names().len(), 9);
        let base = AgentLoopConfig {
            max_tool_rounds_per_step: 99,
            bug_monitor: crate::MonitorSink::Disabled,
            ..Default::default()
        };
        let inst = factory.spawn("reviewer", &base).unwrap();
        assert_eq!(inst.config.max_tool_rounds_per_step, 0, "profile clamps, never widens");
        assert!(inst.config.system_prompt.contains("reviewer"));
        let plan = vec![PlanStep::new("s1", "review", "check it")
            .criteria(&["min_len:10"])];
        let provider = MockProvider::scripted(vec![Ok(ModelResponse::text(
            "reviewed: all criteria pass, no defects found",
        ))]);
        let out = inst
            .run(&plan, &provider, &NoTools, &CancellationToken::new())
            .unwrap();
        assert_eq!(out.status, crate::agent_loop::LoopStatus::Completed);
        assert!(factory.spawn("nope", &base).is_err(), "unknown template fails closed");
    }

    #[test]
    fn json_round_trip_and_fail_closed_import() {
        let catalog = builtin_templates();
        let json = templates_to_json(&catalog).unwrap();
        assert_eq!(templates_from_json(&json).unwrap(), catalog);

        // Duplicate ids, absurd caps, empty prompt, bad id, empty catalog.
        let mut dup = catalog.clone();
        dup.push(catalog[0].clone());
        assert!(templates_to_json(&dup).unwrap_err().contains("duplicate"));
        let mut wide = catalog[0].clone();
        wide.profile.max_tool_rounds = usize::MAX;
        assert!(wide.validate().unwrap_err().contains("max_tool_rounds"));
        let mut blank = catalog[0].clone();
        blank.profile.system_prompt = "  ".into();
        assert!(blank.validate().is_err());
        let mut bad_id = catalog[0].clone();
        bad_id.id = "bad id!".into();
        assert!(bad_id.validate().is_err());
        assert!(templates_from_json("[]").is_err());
        assert!(templates_from_json("{nope").is_err());
    }

    #[test]
    fn legacy_bilingual_template_json_imports_english_fields() {
        let catalog = builtin_templates();
        let mut value = serde_json::to_value(&catalog).unwrap();
        // Rewrite first template to the pre-English-only shape.
        let first = &mut value[0];
        let title = first["title"].take();
        let description = first["description"].take();
        first.as_object_mut().unwrap().remove("title");
        first.as_object_mut().unwrap().remove("description");
        first["title_en"] = title;
        first["description_en"] = description;
        first["title_fa"] = serde_json::json!("legacy");
        first["description_fa"] = serde_json::json!("legacy");
        let imported = templates_from_json(&value.to_string()).unwrap();
        assert_eq!(imported, catalog);
    }

    // ---- Wave 11 adversarial tests ----

    #[test]
    fn wave11_template_validation_and_spec_carryover() {
        let mut catalog = builtin_templates();
        assert!(validate_templates(&catalog).is_ok());
        // Case-insensitive duplicate id.
        let mut dup = catalog[0].clone();
        dup.id = catalog[0].id.to_uppercase();
        catalog.push(dup);
        assert!(validate_templates(&catalog).is_err());
        // Empty description / invalid criteria / bad retry rejected.
        let mut bad = builtin_templates()[0].clone();
        bad.description = " ".into();
        assert!(bad.validate().is_err());
        let mut bad = builtin_templates()[0].clone();
        bad.default_criteria = vec!["contain:typo".into()];
        assert!(bad.validate().is_err());
        // to_spec carries budget/retry/criteria promises.
        let coder = builtin_templates().into_iter().find(|t| t.id == "coder").unwrap();
        let spec = coder.to_spec();
        assert_eq!(spec.suggested_budget, Some(coder.suggested_budget.clone()));
        assert_eq!(spec.suggested_retry, Some(coder.suggested_retry));
        assert_eq!(spec.default_criteria, coder.default_criteria);
    }
}
