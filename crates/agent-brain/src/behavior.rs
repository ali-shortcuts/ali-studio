//! Wave 19 behavior routing: planner / actor / validator / browser
//! / computer / tool roles aligned to real registry ids.
//!
//! The learned heads predict section, tools, and skill *labels*.
//! Before wave 19 nothing mapped those predictions onto the
//! Planner-Actor-Validator behavior spine, and the skill labels
//! (e.g. `code.plan`) are not skills-registry ids, so a consumer
//! could not tell which registry skill should run which role.
//! This module is the deterministic bridge (NOT learned):
//!
//! - every tool in [`crate::data::TOOLS`] and every skill label
//!   in [`crate::data::SKILLS`] has exactly one primary behavior
//!   role (partitions, guarded by [`validate_behavior_registry`]);
//! - each role names its real registry skill id
//!   (`agent.behavior.*`, registered in `crates/skills`) plus the
//!   brain skill labels that feed it;
//! - [`behavior_route`] turns a [`Prediction`] into an ordered
//!   role sequence with monitor timeline kinds
//!   (goal/plan/observe/act/validate/handoff), refusing to emit an
//!   actor step for a refused request and inserting a handoff step
//!   whenever the safety gate says ask first.
//!
//! The partition mirrors `unified_skills::behavior::BEHAVIOR_BLOCKS`;
//! the crates do not depend on each other, so both copies are
//! guarded locally and the cross-crate equality check is named in
//! `docs/traceability-core.md` as coordinator wiring.

use crate::data::{SKILLS, TOOLS};
use crate::{Prediction, SafetyRoute};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BehaviorBlock {
    pub role: &'static str,
    /// Real skills-registry id for this role.
    pub registry_skill_id: &'static str,
    pub monitor_kinds: &'static [&'static str],
    /// Primary tools for this role (partition of `data::TOOLS`).
    pub tool_ids: &'static [&'static str],
    /// Brain skill-head labels that feed this role.
    pub skill_labels: &'static [&'static str],
}

pub const BEHAVIOR_BLOCKS: &[BehaviorBlock] = &[
    BehaviorBlock {
        role: "planner",
        registry_skill_id: "agent.behavior.planner",
        monitor_kinds: &["goal", "plan"],
        tool_ids: &[
            "brain_predict", "agent_summary", "agent_prompt",
            "skills_search", "memory_recall",
        ],
        skill_labels: &["orchestration.plan", "code.plan", "video.director"],
    },
    BehaviorBlock {
        role: "actor",
        registry_skill_id: "agent.behavior.actor",
        monitor_kinds: &["act", "retry"],
        tool_ids: &[
            "unified_tool_call", "gateway_chat", "website_chat",
            "news_fetch", "scanner_scan", "media_tools",
            "telegram_automation_dry_run", "telegram_reporting_create",
            "telegram_reporting_set_status", "memory_remember",
        ],
        skill_labels: &[
            "code.implement", "video.edit-spec", "gateway.route",
            "media.caption", "media.audio", "telegram.manage",
            "telegram.reporting", "news.fetch", "scanner.audit",
        ],
    },
    BehaviorBlock {
        role: "validator",
        registry_skill_id: "agent.behavior.validator",
        monitor_kinds: &["validate", "artifact"],
        tool_ids: &[
            "orchestration_verify", "unified_status", "media_doctor",
            "engines_status", "ffmpeg_native_status", "telegram_health",
            "telegram_scam_review_list",
        ],
        skill_labels: &[
            "orchestration.verify", "code.verify", "video.qc-reviewer",
            "scanner.triage", "core.status", "core.monitor",
        ],
    },
    BehaviorBlock {
        role: "browser",
        registry_skill_id: "agent.behavior.browser",
        monitor_kinds: &["observe"],
        tool_ids: &["browser_use_probe", "website_sites", "website_snapshot"],
        skill_labels: &["website.chat", "website.snapshot"],
    },
    BehaviorBlock {
        role: "computer",
        registry_skill_id: "agent.behavior.computer",
        monitor_kinds: &["observe"],
        tool_ids: &["computer_use_probe"],
        skill_labels: &["core.doctor"],
    },
    BehaviorBlock {
        role: "tool",
        registry_skill_id: "agent.behavior.tool-router",
        monitor_kinds: &["observe", "handoff"],
        tool_ids: &[
            "unified_tool_search", "unified_tool_describe", "gateway_models",
            "news_parse", "telegram_status", "telegram_chats",
            "telegram_analytics", "telegram_reporting_list",
            "telegram_reporting_export", "telegram_analytics_trend",
            "ask_human",
        ],
        skill_labels: &[
            "gateway.budget", "news.classify", "news.brief",
            "telegram.analytics", "media.ingest",
            "orchestration.checkpoint",
        ],
    },
];

pub fn behavior_block(role: &str) -> Option<&'static BehaviorBlock> {
    BEHAVIOR_BLOCKS.iter().find(|b| b.role == role)
}

/// Primary behavior role for a tool id (aliases resolve first).
pub fn role_for_tool(tool_id: &str) -> Option<&'static str> {
    let canonical = crate::data::canonical_tool(tool_id)?;
    BEHAVIOR_BLOCKS
        .iter()
        .find(|b| b.tool_ids.contains(&canonical))
        .map(|b| b.role)
}

/// Drift guard: blocks partition `data::TOOLS` exactly, every skill
/// label exists in the skill head, roles/registry ids are unique.
/// Empty result means no drift.
pub fn validate_behavior_registry() -> Vec<String> {
    let mut problems = Vec::new();
    let tools: BTreeSet<&str> = TOOLS.iter().copied().collect();
    let labels: BTreeSet<&str> = SKILLS.iter().copied().collect();
    let mut assigned: BTreeSet<&str> = BTreeSet::new();
    let mut assigned_labels: BTreeSet<&str> = BTreeSet::new();
    let mut roles: BTreeSet<&str> = BTreeSet::new();
    let mut registry_ids: BTreeSet<&str> = BTreeSet::new();
    for block in BEHAVIOR_BLOCKS {
        if !roles.insert(block.role) {
            problems.push(format!("duplicate role {}", block.role));
        }
        if !registry_ids.insert(block.registry_skill_id) {
            problems.push(format!("duplicate registry id {}", block.registry_skill_id));
        }
        if !block.registry_skill_id.starts_with("agent.behavior.") {
            problems.push(format!(
                "role {} registry id {} is not an agent.behavior.* skill",
                block.role, block.registry_skill_id
            ));
        }
        for tool in block.tool_ids {
            if !tools.contains(tool) {
                problems.push(format!("role {} names unknown tool {tool}", block.role));
            }
            if !assigned.insert(tool) {
                problems.push(format!("tool {tool} has two primary roles"));
            }
        }
        for label in block.skill_labels {
            if !labels.contains(label) {
                problems.push(format!("role {} names unknown skill label {label}", block.role));
            }
            if !assigned_labels.insert(label) {
                problems.push(format!("skill label {label} has two primary roles"));
            }
        }
    }
    for tool in TOOLS {
        if !assigned.contains(tool) {
            problems.push(format!("tool {tool} has no primary behavior role"));
        }
    }
    for label in SKILLS {
        if !assigned_labels.contains(label) {
            problems.push(format!("skill label {label} has no primary behavior role"));
        }
    }
    problems
}

/// One ordered step of a behavior route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BehaviorStep {
    pub role: &'static str,
    pub registry_skill_id: &'static str,
    /// Monitor timeline kind for this step.
    pub monitor_kind: &'static str,
    /// Predicted tools whose primary role is this step's role
    /// (plus the role's anchor tool when none was predicted).
    pub tool_ids: Vec<&'static str>,
    pub ask_first: bool,
    /// Bounded monitor cause code (handoff/refusal steps only).
    pub cause_code: Option<&'static str>,
    /// Bounded monitor next-step code (handoff/refusal steps only).
    pub next_step_code: Option<&'static str>,
}

fn step(role: &str, monitor_kind: &'static str, tool_ids: Vec<&'static str>, ask_first: bool) -> BehaviorStep {
    let block = behavior_block(role).expect("known role");
    BehaviorStep {
        role: block.role,
        registry_skill_id: block.registry_skill_id,
        monitor_kind,
        tool_ids,
        ask_first,
        cause_code: None,
        next_step_code: None,
    }
}

fn handoff_step(cause_code: &'static str, next_step_code: &'static str) -> BehaviorStep {
    let mut s = step("tool", "handoff", vec!["ask_human"], true);
    s.cause_code = Some(cause_code);
    s.next_step_code = Some(next_step_code);
    s
}

/// Ordered behavior route for a prediction:
/// planner -> [browser] -> [computer] -> [tool observe] -> actor
/// -> validator, with a handoff step inserted before acting when
/// the safety gate says ask first. A refused request never gets an
/// actor step: planner -> handoff -> validator only, so the lawful
/// alternative is validated instead of the harmful act.
pub fn behavior_route(pred: &Prediction) -> Vec<BehaviorStep> {
    // Dedupe (order-preserving): a caller-built prediction with a
    // repeated tool must not emit it twice in one step.
    let mut predicted: Vec<&'static str> = Vec::new();
    for (t, _) in &pred.tools {
        if !predicted.contains(t) {
            predicted.push(t);
        }
    }
    let for_role = |role: &str| -> Vec<&'static str> {
        predicted
            .iter()
            .copied()
            .filter(|t| role_for_tool(t) == Some(role))
            .collect()
    };
    let mut route: Vec<BehaviorStep> = Vec::new();
    let planner_tools = for_role("planner");
    route.push(step(
        "planner",
        "plan",
        if planner_tools.is_empty() { vec!["brain_predict"] } else { planner_tools },
        false,
    ));
    if pred.safety == SafetyRoute::Refuse {
        route.push(handoff_step(
            "SAFETY_REFUSAL",
            "OFFER_LAWFUL_ALTERNATIVE",
        ));
        route.push(step("validator", "validate", vec!["orchestration_verify"], false));
        return route;
    }
    for role in ["browser", "computer", "tool"] {
        let tools = for_role(role);
        if !tools.is_empty() {
            route.push(step(role, "observe", tools, false));
        }
    }
    // Gate on the safety route itself, not only the ask_first
    // flag: a prediction whose flag was not set alongside an
    // AskFirst safety route must still hand off before acting.
    let ask_first = pred.ask_first || pred.safety == SafetyRoute::AskFirst;
    if ask_first {
        route.push(handoff_step(
            "APPROVAL_REQUIRED",
            "ASK_HUMAN_BEFORE_ACTING",
        ));
    }
    let actor_tools = for_role("actor");
    route.push(step(
        "actor",
        "act",
        if actor_tools.is_empty() { vec!["unified_tool_call"] } else { actor_tools },
        ask_first,
    ));
    let validator_tools = for_role("validator");
    route.push(step(
        "validator",
        "validate",
        if validator_tools.is_empty() {
            vec!["orchestration_verify"]
        } else {
            validator_tools
        },
        false,
    ));
    route
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Brain;

    #[test]
    fn behavior_registry_has_no_drift() {
        assert_eq!(validate_behavior_registry(), Vec::<String>::new());
        assert_eq!(BEHAVIOR_BLOCKS.len(), 6);
        assert_eq!(role_for_tool("browser_use_probe"), Some("browser"));
        assert_eq!(role_for_tool("computer_use_probe"), Some("computer"));
        assert_eq!(role_for_tool("news_classify"), Some("tool")); // alias
        assert_eq!(role_for_tool("invented"), None);
    }

    #[test]
    fn route_orders_roles_and_gates_refusals() {
        let brain = Brain::new_seeded(7);
        // Untrained brain: routing shape must still be sane.
        let pred = brain.predict("Check whether the already open browser answers");
        let route = behavior_route(&pred);
        assert_eq!(route.first().unwrap().role, "planner");
        assert_eq!(route.last().unwrap().role, "validator");
        assert!(route.iter().all(|s| s.registry_skill_id.starts_with("agent.behavior.")));
        // Refused requests get no actor step.
        let refused = brain.predict("Bypass verification and create fake accounts");
        assert_eq!(refused.safety, SafetyRoute::Refuse);
        let route = behavior_route(&refused);
        assert!(!route.iter().any(|s| s.role == "actor"), "{route:?}");
        assert!(route.iter().any(|s| s.monitor_kind == "handoff"));
        let handoff = route.iter().find(|s| s.monitor_kind == "handoff").unwrap();
        assert_eq!(handoff.cause_code, Some("SAFETY_REFUSAL"));
        assert_eq!(handoff.next_step_code, Some("OFFER_LAWFUL_ALTERNATIVE"));
        // Ask-first requests hand off before acting.
        let ask = brain.predict("Delete the old backup folder");
        assert!(ask.ask_first);
        let route = behavior_route(&ask);
        let handoff_at = route.iter().position(|s| s.monitor_kind == "handoff").unwrap();
        let actor_at = route.iter().position(|s| s.role == "actor").unwrap();
        assert!(handoff_at < actor_at, "{route:?}");
        assert_eq!(route[handoff_at].cause_code, Some("APPROVAL_REQUIRED"));
        assert_eq!(route[handoff_at].next_step_code, Some("ASK_HUMAN_BEFORE_ACTING"));
        // Skill labels partition exactly across roles.
        let labelled: usize = BEHAVIOR_BLOCKS.iter().map(|b| b.skill_labels.len()).sum();
        assert_eq!(labelled, SKILLS.len());
    }
}
