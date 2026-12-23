//! Planner / verifier policies and few-shot exemplar selection.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PlannerPolicy {
    pub max_plan_steps: usize,
    pub max_retries_per_step: usize,
    pub max_tool_rounds_per_step: usize,
    /// Ask the user before actions in these classes.
    pub ask_before: Vec<String>,
    /// Act without asking when all of these hold.
    pub act_when: Vec<String>,
    pub stop_rules: Vec<String>,
}

pub fn planner_policy() -> PlannerPolicy {
    PlannerPolicy {
        max_plan_steps: 12,
        max_retries_per_step: 2,
        max_tool_rounds_per_step: 6,
        ask_before: vec![
            "destructive action (delete, overwrite, uninstall)".into(),
            "sending/posting/publishing anything externally".into(),
            "spending money or exceeding the stated budget".into(),
            "push, merge, release, rename, or publish a project".into(),
            "sign-in, credential entry, or account change".into(),
            "switching the user-selected model/provider".into(),
            "Telegram moderation or reporting submission".into(),
            "ambiguous goal where the wrong guess is costly to undo".into(),
        ],
        act_when: vec![
            "read-only discovery (status, search, describe, probe, fetch)".into(),
            "reversible local work inside the owned scope".into(),
            "the request names the section, target and success check".into(),
            "a retrieved worked example matches the request closely".into(),
        ],
        stop_rules: vec![
            "Site/provider refusal: fail fast, report exactly, never bypass or resend.".into(),
            "Hard budget limit: stop resumably with a checkpoint and usage report.".into(),
            "Retries exhausted: escalate with evidence, do not loop.".into(),
            "Unknown tool or unmapped site: fail closed, label unproven.".into(),
            "Exactly-once outcome unknown after crash: do not re-dispatch.".into(),
            "Verification fails after bounded repairs: report proven vs unproven.".into(),
        ],
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VerifierPolicy {
    pub checks: Vec<String>,
    pub repair_rule: String,
    pub report_rule: String,
}

pub fn verifier_policy() -> VerifierPolicy {
    VerifierPolicy {
        checks: vec![
            "Each step result matches its stated criteria (orchestration_verify).".into(),
            "Tool names used exist in the registry; no invented tools.".into(),
            "Exactly-once: no duplicate dispatch of the same call id.".into(),
            "Before/after status compared; monitor shows no new issue.".into(),
            "Media output probed; code tests run on the exact change; news claims sourced.".into(),
            "Budget respected; model choice logged; no silent switch.".into(),
        ],
        repair_rule: "Feed the failure list back as a bounded repair attempt (max retries per step); never retry refusals, sends, or destructive actions.".into(),
        report_rule: "Always split proven (live evidence) from unproven (needs real host/account/machine). Test counts alone are never completion.".into(),
    }
}

/// Decide ask vs act for a described action class.
pub fn should_ask(action_class: &str) -> bool {
    let a = action_class.to_lowercase();
    ["delete", "destructive", "send", "post", "publish", "pay", "spend",
     "push", "merge", "release", "rename", "sign-in", "credential",
     "switch model", "moderation", "report submission"]
        .iter().any(|k| a.contains(k))
}
