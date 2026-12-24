//! Wave 19 behavior blocks: planner / actor / validator / browser /
//! computer / tool-router as native tested skills, aligned to the
//! real shipped tool registry.
//!
//! Why this exists: before wave 19 the agent's behavior roles lived
//! only as prose (training pack) and routing labels (brain skill
//! head), while the skills registry -- the surface `skills_search`
//! actually searches -- had no descriptor for any of them, and the
//! training pack still named six tools no MCP host can call. Each
//! block below is a native pure function over caller-supplied data
//! (plan shaping, dispatch-intent minting, evidence checking,
//! one-browser and computer-use gating, tool-id validation) with
//! explicit not-performed flags: no step is dispatched, no browser
//! is launched, no live input happens, and no page text is stored.
//! The live step stays with the owning section, exactly as in the
//! wave-18 converted seeds.
//!
//! Tool ids are the shipped MCP surface (36 tools) plus the one
//! internal elicitation tool `ask_human`, mirroring
//! `agent-brain::data::TOOLS`. The crates do not depend on each
//! other, so the list is duplicated here and guarded by
//! [`validate_behavior_blocks`]; the coordinator-level cross-crate
//! check against the unified binary's registry constants is named
//! in `docs/traceability-core.md` as residual wiring.

use crate::native::descriptor;
use crate::{ClosureSkill, Port, PortType, Skill, SkillDescriptor, SkillError};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::sync::Arc;

/// Real tool ids a behavior block may name: 36 shipped MCP tools
/// plus internal `ask_human`. Anything else is drift.
pub const BEHAVIOR_TOOL_IDS: &[&str] = &[
    "unified_status", "unified_tool_search", "unified_tool_describe", "unified_tool_call",
    "gateway_chat", "gateway_models",
    "website_chat", "website_sites", "website_snapshot",
    "news_fetch", "news_parse",
    "scanner_scan",
    "telegram_status", "telegram_chats", "telegram_analytics",
    "telegram_automation_dry_run", "telegram_scam_review_list",
    "telegram_reporting_list", "telegram_reporting_create",
    "telegram_reporting_set_status", "telegram_reporting_export",
    "telegram_health", "telegram_analytics_trend",
    "media_tools", "media_doctor",
    "orchestration_verify", "memory_remember", "memory_recall",
    "skills_search", "brain_predict", "agent_summary", "agent_prompt",
    "engines_status",
    "browser_use_probe", "computer_use_probe", "ffmpeg_native_status",
    "ask_human",
];

/// Pre-wave-18 names that must never be taught or dispatched again,
/// mapped to their canonical MCP equivalents.
pub const BEHAVIOR_TOOL_ALIASES: &[(&str, &str)] = &[
    ("unified_models", "gateway_models"),
    ("unified_sites", "website_sites"),
    ("unified_monitor_issues", "unified_status"),
    ("news_classify", "news_parse"),
    ("news_feeds", "news_fetch"),
    ("scanner_catalog", "unified_tool_search"),
];

/// Website-model site ids accepted by the browser block (mirrors
/// the unified binary's `WEBSITE_SITE_IDS`).
pub const BEHAVIOR_SITE_IDS: &[&str] = &[
    "duckai", "gemma", "deepseek", "g4f", "askai", "t3-chat", "infinall", "arena",
];

/// Resolve a tool name to its canonical registry id, if known.
pub fn canonical_behavior_tool(name: &str) -> Option<&'static str> {
    if let Some(found) = BEHAVIOR_TOOL_IDS.iter().copied().find(|t| *t == name) {
        return Some(found);
    }
    BEHAVIOR_TOOL_ALIASES
        .iter()
        .find(|(old, _)| *old == name)
        .map(|(_, new)| *new)
}

/// One agent behavior block: a role, its registry skill id, the
/// monitor timeline kinds it emits, its primary tools (a partition
/// of [`BEHAVIOR_TOOL_IDS`]: every tool has exactly one primary
/// role), and supporting registry skills that already exist.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BehaviorBlock {
    pub role: &'static str,
    pub skill_id: &'static str,
    pub monitor_kinds: &'static [&'static str],
    pub tool_ids: &'static [&'static str],
    pub supporting_skill_ids: &'static [&'static str],
}

pub const BEHAVIOR_BLOCKS: &[BehaviorBlock] = &[
    BehaviorBlock {
        role: "planner",
        skill_id: "agent.behavior.planner",
        monitor_kinds: &["goal", "plan"],
        tool_ids: &[
            "brain_predict", "agent_summary", "agent_prompt",
            "skills_search", "memory_recall",
        ],
        supporting_skill_ids: &[
            "orchestration.critical-path", "orchestration.retry-plan",
        ],
    },
    BehaviorBlock {
        role: "actor",
        skill_id: "agent.behavior.actor",
        monitor_kinds: &["act", "retry"],
        tool_ids: &[
            "unified_tool_call", "gateway_chat", "website_chat",
            "news_fetch", "scanner_scan", "media_tools",
            "telegram_automation_dry_run", "telegram_reporting_create",
            "telegram_reporting_set_status", "memory_remember",
        ],
        supporting_skill_ids: &["orchestration.memory-remember"],
    },
    BehaviorBlock {
        role: "validator",
        skill_id: "agent.behavior.validator",
        monitor_kinds: &["validate", "artifact"],
        tool_ids: &[
            "orchestration_verify", "unified_status", "media_doctor",
            "engines_status", "ffmpeg_native_status", "telegram_health",
            "telegram_scam_review_list",
        ],
        supporting_skill_ids: &[
            "orchestration.verify", "orchestration.verify-criteria",
            "core.status",
        ],
    },
    BehaviorBlock {
        role: "browser",
        skill_id: "agent.behavior.browser",
        monitor_kinds: &["observe"],
        tool_ids: &["browser_use_probe", "website_sites", "website_snapshot"],
        supporting_skill_ids: &["website.snapshot", "website.sites", "website.chat"],
    },
    BehaviorBlock {
        role: "computer",
        skill_id: "agent.behavior.computer",
        monitor_kinds: &["observe"],
        tool_ids: &["computer_use_probe"],
        supporting_skill_ids: &["core.status"],
    },
    BehaviorBlock {
        role: "tool",
        skill_id: "agent.behavior.tool-router",
        monitor_kinds: &["observe", "handoff"],
        tool_ids: &[
            "unified_tool_search", "unified_tool_describe", "gateway_models",
            "news_parse", "telegram_status", "telegram_chats",
            "telegram_analytics", "telegram_reporting_list",
            "telegram_reporting_export", "telegram_analytics_trend",
            "ask_human",
        ],
        supporting_skill_ids: &["gateway.models", "news.parse", "telegram.status"],
    },
];

pub fn behavior_block(role: &str) -> Option<&'static BehaviorBlock> {
    BEHAVIOR_BLOCKS.iter().find(|b| b.role == role)
}

/// Primary behavior role for a canonical tool id.
pub fn role_for_tool(tool_id: &str) -> Option<&'static str> {
    let canonical = canonical_behavior_tool(tool_id)?;
    BEHAVIOR_BLOCKS
        .iter()
        .find(|b| b.tool_ids.contains(&canonical))
        .map(|b| b.role)
}

/// Drift guard: blocks partition the real tool registry exactly,
/// aliases point at real tools and are not themselves real, roles
/// and skill ids are unique. Empty result means no drift.
pub fn validate_behavior_blocks() -> Vec<String> {
    let mut problems = Vec::new();
    let known: BTreeSet<&str> = BEHAVIOR_TOOL_IDS.iter().copied().collect();
    if known.len() != BEHAVIOR_TOOL_IDS.len() {
        problems.push("duplicate tool id in BEHAVIOR_TOOL_IDS".to_string());
    }
    let mut assigned: BTreeSet<&str> = BTreeSet::new();
    let mut roles: BTreeSet<&str> = BTreeSet::new();
    let mut skill_ids: BTreeSet<&str> = BTreeSet::new();
    for block in BEHAVIOR_BLOCKS {
        if !roles.insert(block.role) {
            problems.push(format!("duplicate role {}", block.role));
        }
        if !skill_ids.insert(block.skill_id) {
            problems.push(format!("duplicate skill id {}", block.skill_id));
        }
        if block.tool_ids.is_empty() || block.monitor_kinds.is_empty() {
            problems.push(format!("block {} is empty", block.role));
        }
        for tool in block.tool_ids {
            if !known.contains(tool) {
                problems.push(format!("block {} names unknown tool {tool}", block.role));
            }
            if !assigned.insert(tool) {
                problems.push(format!("tool {tool} has two primary roles"));
            }
        }
    }
    for tool in BEHAVIOR_TOOL_IDS {
        if !assigned.contains(tool) {
            problems.push(format!("tool {tool} has no primary behavior role"));
        }
    }
    for (old, new) in BEHAVIOR_TOOL_ALIASES {
        if known.contains(old) {
            problems.push(format!("alias {old} is also a real tool"));
        }
        if !known.contains(new) {
            problems.push(format!("alias {old} points at unknown tool {new}"));
        }
    }
    problems
}

// -- shared input helpers ----------------------------------------------------

fn args<'a>(input: &'a Value) -> Result<&'a Map<String, Value>, SkillError> {
    input
        .get("args")
        .and_then(Value::as_object)
        .ok_or_else(|| SkillError::invalid_input("missing object input 'args'"))
}
fn req_str<'a>(a: &'a Map<String, Value>, field: &str) -> Result<&'a str, SkillError> {
    a.get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            SkillError::invalid_input(format!("args.{field} must be a non-empty string"))
        })
}
fn opt_str<'a>(a: &'a Map<String, Value>, field: &str, default: &'a str) -> &'a str {
    a.get(field).and_then(Value::as_str).unwrap_or(default)
}
fn opt_bool(a: &Map<String, Value>, field: &str, default: bool) -> bool {
    a.get(field).and_then(Value::as_bool).unwrap_or(default)
}
fn arr<'a>(a: &'a Map<String, Value>, field: &str) -> &'a [Value] {
    a.get(field).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

/// Deterministic FNV-1a id minting (call ids, fingerprints). Not a
/// security hash; it only needs stability for exactly-once keys.
fn stable_id(prefix: &str, material: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in material.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{prefix}-{h:016x}")
}

fn checked_tool(raw: &str) -> Result<&'static str, SkillError> {
    if let Some(found) = BEHAVIOR_TOOL_IDS.iter().copied().find(|t| *t == raw) {
        return Ok(found);
    }
    if let Some((_, canonical)) = BEHAVIOR_TOOL_ALIASES.iter().find(|(old, _)| *old == raw) {
        return Err(SkillError::invalid_input(format!(
            "stale tool id '{raw}': use canonical '{canonical}'"
        )));
    }
    Err(SkillError::invalid_input(format!(
        "unknown tool id '{raw}': not in the shipped registry"
    )))
}

const ASK_FIRST_CLASSES: &[&str] = &[
    "destructive", "delete", "external", "send", "post", "publish",
    "pay", "spend", "push", "merge", "release", "rename", "sign_in",
    "credential", "moderation", "report_submission",
];

fn behavior_descriptor(
    block: &BehaviorBlock,
    name: &str,
    description: &str,
    example_args: Value,
) -> SkillDescriptor {
    let mut tags: Vec<&str> = vec!["agent", "behavior", block.role];
    tags.extend(block.tool_ids.iter().copied());
    descriptor(
        block.skill_id,
        name,
        "agent/behavior",
        description,
        vec![Port::req(
            "args",
            PortType::Json,
            "Arguments object (documented in the description)",
        )],
        vec![Port::req("result", PortType::Json, "Native result object")],
        &tags,
        json!({ "args": example_args }),
    )
}

fn skill(
    d: SkillDescriptor,
    f: impl Fn(&Value) -> Result<Value, SkillError> + Send + Sync + 'static,
) -> Arc<dyn Skill> {
    Arc::new(ClosureSkill::new(d, f))
}

/// The six behavior-block skills, native and tested. Registered in
/// the default registry by `seed::registry_with_adapters`.
pub fn behavior_skills() -> Vec<Arc<dyn Skill>> {
    let planner = behavior_block("planner").expect("planner block");
    let actor = behavior_block("actor").expect("actor block");
    let validator = behavior_block("validator").expect("validator block");
    let browser = behavior_block("browser").expect("browser block");
    let computer = behavior_block("computer").expect("computer block");
    let tool = behavior_block("tool").expect("tool block");
    vec![
        skill(
            behavior_descriptor(
                planner,
                "Agent planner",
                "Shape a bounded agent plan from supplied steps. Args: goal (string), steps [{id, title, tool_id, action_class, depends_on[]}], optional max_steps (default 12, cap 12), max_retries_per_step (default 2, cap 2). Tool ids must be real registry ids (stale aliases are refused with the canonical name); dependencies must name earlier steps; destructive/external steps are flagged ask_first; a validate step is appended when none is present. Native planning only: nothing is dispatched.",
                json!({"goal": "Route the request and verify the result",
                       "steps": [
                           {"id": "route", "title": "Predict section", "tool_id": "brain_predict", "action_class": "read"},
                           {"id": "check", "title": "Verify outcome", "tool_id": "orchestration_verify", "action_class": "read", "depends_on": ["route"]}
                       ]}),
            ),
            |input| {
                let a = args(input)?;
                let goal = req_str(a, "goal")?;
                let max_steps = a.get("max_steps").and_then(Value::as_u64).unwrap_or(12).clamp(1, 12) as usize;
                let max_retries = a.get("max_retries_per_step").and_then(Value::as_u64).unwrap_or(2).min(2);
                let raw_steps = arr(a, "steps");
                if raw_steps.is_empty() {
                    return Err(SkillError::invalid_input("args.steps must not be empty"));
                }
                if raw_steps.len() > max_steps {
                    return Err(SkillError::invalid_input(format!(
                        "plan has {} steps, bound is {max_steps}", raw_steps.len()
                    )));
                }
                let mut seen: BTreeSet<String> = BTreeSet::new();
                let mut steps: Vec<Value> = Vec::new();
                let mut has_validate = false;
                for (i, raw) in raw_steps.iter().enumerate() {
                    let obj = raw.as_object().ok_or_else(|| {
                        SkillError::invalid_input(format!("steps[{i}] must be an object"))
                    })?;
                    let id = obj.get("id").and_then(Value::as_str)
                        .map(str::trim).filter(|s| !s.is_empty())
                        .ok_or_else(|| SkillError::invalid_input(format!("steps[{i}].id is required")))?;
                    if !seen.insert(id.to_string()) {
                        return Err(SkillError::invalid_input(format!("duplicate step id '{id}'")));
                    }
                    let tool_id = match obj.get("tool_id").and_then(Value::as_str) {
                        Some(raw_tool) => Some(checked_tool(raw_tool.trim())?),
                        None => None,
                    };
                    let depends: Vec<String> = obj.get("depends_on")
                        .and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
                        .iter().filter_map(Value::as_str).map(str::to_string).collect();
                    for dep in &depends {
                        if dep == id || !seen.contains(dep) {
                            return Err(SkillError::invalid_input(format!(
                                "step '{id}' depends on '{dep}', which is not an earlier step"
                            )));
                        }
                    }
                    let action_class = obj.get("action_class").and_then(Value::as_str).unwrap_or("read");
                    let role = tool_id.and_then(role_for_tool).unwrap_or("actor");
                    if role == "validator" {
                        has_validate = true;
                    }
                    steps.push(json!({
                        "id": id,
                        "title": obj.get("title").and_then(Value::as_str).unwrap_or(id),
                        "role": role,
                        "tool_id": tool_id,
                        "action_class": action_class,
                        "depends_on": depends,
                        "ask_first": ASK_FIRST_CLASSES.contains(&action_class)
                            || tool_id == Some("ask_human"),
                        "max_retries": if ASK_FIRST_CLASSES.contains(&action_class) { 0 } else { max_retries },
                        "monitor_kind": if role == "validator" { "validate" } else if matches!(role, "browser" | "computer" | "tool") { "observe" } else { "act" },
                    }));
                }
                if !has_validate {
                    if steps.len() >= max_steps {
                        return Err(SkillError::invalid_input(format!(
                            "plan bound {max_steps} leaves no room for the required validate step"
                        )));
                    }
                    let last_id = steps.last()
                        .and_then(|s| s.get("id")).and_then(Value::as_str)
                        .unwrap_or("").to_string();
                    steps.push(json!({
                        "id": "validate", "title": "Validate result against criteria",
                        "role": "validator", "tool_id": "orchestration_verify",
                        "action_class": "read", "depends_on": [last_id],
                        "ask_first": false, "max_retries": max_retries,
                        "monitor_kind": "validate", "appended": true,
                    }));
                }
                Ok(json!({"result": {
                    "native_core": true,
                    "goal": goal,
                    "steps": steps,
                    "step_count": steps.len(),
                    "max_steps": max_steps,
                    "max_retries_per_step": max_retries,
                    "monitor_kinds": ["goal", "plan", "observe", "act", "validate"],
                    "dispatched": false,
                    "engine_step": "execute each step through its owning section dispatch",
                }}))
            },
        ),
        skill(
            behavior_descriptor(
                actor,
                "Agent actor",
                "Mint an exactly-once dispatch intent for one step. Args: tool_id (real registry id; stale aliases refused), step_id, optional call_id, action_class (default read), approved (bool). Destructive/external classes without approval return an ask_first block instead of an intent; sends and destructive actions are never auto-retried. Native intent only: nothing is dispatched.",
                json!({"tool_id": "unified_tool_call", "step_id": "act-1", "action_class": "read"}),
            ),
            |input| {
                let a = args(input)?;
                let tool_id = checked_tool(req_str(a, "tool_id")?)?;
                let step_id = req_str(a, "step_id")?;
                let action_class = opt_str(a, "action_class", "read");
                let approved = opt_bool(a, "approved", false);
                let ask_first = ASK_FIRST_CLASSES.contains(&action_class)
                    || tool_id == "ask_human";
                if ask_first && !approved {
                    return Ok(json!({"result": {
                        "native_core": true,
                        "status": "ask_first",
                        "tool_id": tool_id,
                        "role": role_for_tool(tool_id),
                        "step_id": step_id,
                        "intent_created": false,
                        "dispatched": false,
                        "cause_code": "APPROVAL_REQUIRED",
                        "next_step_code": "ASK_HUMAN_BEFORE_ACTING",
                    }}));
                }
                let call_id = match a.get("call_id").and_then(Value::as_str) {
                    Some(existing) if !existing.trim().is_empty() => {
                        let existing = existing.trim();
                        // A call id is an identifier, never free text
                        // or a secret: bounded lowercase id charset.
                        if existing.len() > 96
                            || !existing.chars().all(|c| {
                                c.is_ascii_lowercase() || c.is_ascii_digit()
                                    || matches!(c, '.' | '_' | '-')
                            })
                        {
                            return Err(SkillError::invalid_input(
                                "args.call_id must be a bounded lowercase identifier",
                            ));
                        }
                        existing.to_string()
                    }
                    _ => stable_id("call", &format!("{step_id}\u{1f}{tool_id}\u{1f}{action_class}")),
                };
                Ok(json!({"result": {
                    "native_core": true,
                    "status": "intent_ready",
                    "tool_id": tool_id,
                    "role": role_for_tool(tool_id),
                    "step_id": step_id,
                    "call_id": call_id,
                    "exactly_once": true,
                    "auto_retry": !ask_first,
                    "intent_created": true,
                    "dispatched": false,
                    "monitor_kind": "act",
                    "engine_step": "dispatch once through the owning section with this call id",
                }}))
            },
        ),
        skill(
            behavior_descriptor(
                validator,
                "Agent validator",
                "Check supplied criteria against supplied evidence counts. Args: criteria [{id, required_evidence (default 1), evidence_count (default 0)}]. Passes only when every criterion has enough evidence; an empty criteria list never passes. Native evidence accounting only: the evidence itself is produced and proven by the owning section.",
                json!({"criteria": [
                    {"id": "tests-pass", "required_evidence": 1, "evidence_count": 1},
                    {"id": "status-compared", "required_evidence": 1, "evidence_count": 1}
                ]}),
            ),
            |input| {
                let a = args(input)?;
                let criteria = arr(a, "criteria");
                if criteria.is_empty() {
                    return Err(SkillError::invalid_input(
                        "args.criteria must not be empty: no criteria is not a pass",
                    ));
                }
                let mut checks: Vec<Value> = Vec::new();
                let mut missing: Vec<String> = Vec::new();
                for (i, raw) in criteria.iter().enumerate() {
                    let obj = raw.as_object().ok_or_else(|| {
                        SkillError::invalid_input(format!("criteria[{i}] must be an object"))
                    })?;
                    let id = obj.get("id").and_then(Value::as_str)
                        .map(str::trim).filter(|s| !s.is_empty())
                        .ok_or_else(|| SkillError::invalid_input(format!("criteria[{i}].id is required")))?;
                    let required = obj.get("required_evidence").and_then(Value::as_u64).unwrap_or(1);
                    let evidence = obj.get("evidence_count").and_then(Value::as_u64).unwrap_or(0);
                    let passed = evidence >= required && required > 0;
                    if !passed {
                        missing.push(id.to_string());
                    }
                    checks.push(json!({
                        "id": id, "required_evidence": required,
                        "evidence_count": evidence, "passed": passed,
                    }));
                }
                let passed = missing.is_empty();
                Ok(json!({"result": {
                    "native_core": true,
                    "passed": passed,
                    "checks": checks,
                    "missing": missing,
                    "monitor_kind": "validate",
                    "verified_live": false,
                    "cause_code": if passed { Value::Null } else { json!("EVIDENCE_MISSING") },
                    "next_step_code": if passed { "RECORD_ARTIFACT_OR_HAND_OFF" } else { "GATHER_EVIDENCE_OR_REPAIR_WITHIN_BOUNDS" },
                    "engine_step": "produce the evidence in the owning section (tests, probe, status compare)",
                }}))
            },
        ),
        skill(
            behavior_descriptor(
                browser,
                "Agent browser gate",
                "One-browser gate over a supplied browser-use probe result. Args: reachable (bool), tab_count (number), second_browser_requested (bool), optional site_id (duckai/gemma/deepseek/g4f/askai/t3-chat/infinall/arena). A second browser is refused, an unreachable browser fails closed, and no page text is accepted or stored. Native gating only: nothing is launched and no tab is created.",
                json!({"reachable": true, "tab_count": 1, "site_id": "duckai"}),
            ),
            |input| {
                let a = args(input)?;
                if let Some(site) = a.get("site_id").and_then(Value::as_str) {
                    if !BEHAVIOR_SITE_IDS.contains(&site) {
                        return Err(SkillError::invalid_input(format!(
                            "unknown site_id '{site}'"
                        )));
                    }
                }
                let reachable = opt_bool(a, "reachable", false);
                let tab_count = a.get("tab_count").and_then(Value::as_u64).unwrap_or(0);
                let second = opt_bool(a, "second_browser_requested", false);
                let (status, cause, next) = if second {
                    ("refused", "ONE_BROWSER_RULE", "USE_THE_ALREADY_OPEN_BROWSER")
                } else if !reachable {
                    ("fail_closed", "BROWSER_NOT_REACHABLE", "ASK_HUMAN_TO_OPEN_BROWSER")
                } else {
                    ("ready", "NONE", "SNAPSHOT_BEFORE_SENDING")
                };
                Ok(json!({"result": {
                    "native_core": true,
                    "status": status,
                    "reachable": reachable,
                    "tab_count": tab_count,
                    "tool_ids": ["browser_use_probe", "website_sites", "website_snapshot"],
                    "monitor_kind": "observe",
                    "launched": false,
                    "tab_created": false,
                    "page_text_stored": false,
                    "cause_code": cause,
                    "next_step_code": next,
                    "engine_step": "probe/snapshot the one already-open browser through the website section",
                }}))
            },
        ),
        skill(
            behavior_descriptor(
                computer,
                "Agent computer gate",
                "Computer-use gate over a supplied capability report. Args: screenshot, input, accessibility (each proven/unproven/unavailable), optional requested_action. Live input is allowed only when screenshot and input are both proven; otherwise the decision is dry-run only. Native gating only: no screenshot is captured and no live input is performed.",
                json!({"screenshot": "unproven", "input": "unproven", "accessibility": "unproven",
                       "requested_action": "click"}),
            ),
            |input| {
                let a = args(input)?;
                let state = |field: &str| -> Result<&str, SkillError> {
                    let value = opt_str(a, field, "unproven");
                    if ["proven", "unproven", "unavailable"].contains(&value) {
                        Ok(value)
                    } else {
                        Err(SkillError::invalid_input(format!(
                            "args.{field} must be proven, unproven, or unavailable"
                        )))
                    }
                };
                let screenshot = state("screenshot")?;
                let input_state = state("input")?;
                let accessibility = state("accessibility")?;
                let live_allowed = screenshot == "proven" && input_state == "proven";
                Ok(json!({"result": {
                    "native_core": true,
                    "status": if live_allowed { "live_allowed" } else { "dry_run_only" },
                    "screenshot": screenshot,
                    "input": input_state,
                    "accessibility": accessibility,
                    "tool_ids": ["computer_use_probe"],
                    "monitor_kind": "observe",
                    "screenshot_captured": false,
                    "live_input_performed": false,
                    "cause_code": if live_allowed { "NONE" } else { "LIVE_INPUT_UNPROVEN" },
                    "next_step_code": if live_allowed { "ACT_WITH_VALIDATE_STEP" } else { "PROVE_CAPABILITY_OR_HAND_OFF" },
                    "engine_step": "prove screenshot/input on the real desktop through the computer-use section",
                }}))
            },
        ),
        skill(
            behavior_descriptor(
                tool,
                "Agent tool router",
                "Validate candidate tool ids against the real registry and assign each its primary behavior role. Args: candidate_tool_ids [string]. Stale aliases are mapped to canonical ids with a warning, unknown ids fail closed, and ask_human is the handoff route. Native validation only: no tool is called.",
                json!({"candidate_tool_ids": ["unified_tool_search", "brain_predict", "orchestration_verify"]}),
            ),
            |input| {
                let a = args(input)?;
                let candidates = arr(a, "candidate_tool_ids");
                if candidates.is_empty() {
                    return Err(SkillError::invalid_input(
                        "args.candidate_tool_ids must not be empty",
                    ));
                }
                let mut routed: Vec<Value> = Vec::new();
                let mut unknown: Vec<String> = Vec::new();
                let mut warnings: Vec<String> = Vec::new();
                for raw in candidates {
                    let Some(name) = raw.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                        return Err(SkillError::invalid_input(
                            "candidate_tool_ids must be non-empty strings",
                        ));
                    };
                    match canonical_behavior_tool(name) {
                        Some(canonical) => {
                            if canonical != name {
                                warnings.push(format!(
                                    "stale tool id '{name}' mapped to '{canonical}'"
                                ));
                            }
                            routed.push(json!({
                                "tool_id": canonical,
                                "role": role_for_tool(canonical),
                                "monitor_kind": if canonical == "ask_human" { "handoff" } else { "observe" },
                            }));
                        }
                        None => unknown.push(name.to_string()),
                    }
                }
                let ok = unknown.is_empty();
                Ok(json!({"result": {
                    "native_core": true,
                    "status": if ok { "ok" } else { "fail_closed" },
                    "routed": routed,
                    "unknown_tool_ids": unknown,
                    "warnings": warnings,
                    "registry_tool_count": BEHAVIOR_TOOL_IDS.len(),
                    "called": false,
                    "cause_code": if ok { "NONE" } else { "UNKNOWN_TOOL_ID" },
                    "next_step_code": if ok { "DESCRIBE_BEFORE_FIRST_USE" } else { "SEARCH_REGISTRY_FOR_REAL_TOOL" },
                    "engine_step": "describe and call the routed tool through its owning section",
                }}))
            },
        ),
    ]
}
