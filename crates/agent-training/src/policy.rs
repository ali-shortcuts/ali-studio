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

/// Decide ask vs act for a described action class. Covers every
/// class in [`planner_policy`]'s `ask_before` list (including
/// overwrite/uninstall, sign-in phrasings, account change and
/// switching provider, which substring matching used to miss),
/// and matches on word boundaries so read-only classes such as
/// "read payload status" ("pay"), "postpone" ("post") or
/// "list senders" ("send") do not ask.
pub fn should_ask(action_class: &str) -> bool {
    // Split camelCase first ("deleteFiles" is a delete), then
    // normalise separators and case for word-boundary matching.
    let mut spaced = String::with_capacity(action_class.len() + 4);
    let mut prev_lower = false;
    for c in action_class.chars() {
        if c.is_uppercase() && prev_lower {
            spaced.push(' ');
        }
        prev_lower = c.is_lowercase() || c.is_numeric();
        spaced.push(c);
    }
    let a = spaced.to_lowercase().replace(['-', '_'], " ");
    const ASK: &[&str] = &[
        "delete", "deleting", "deletion", "destructive", "overwrite",
        "overwriting", "uninstall", "uninstalling", "erase", "erasing",
        "wipe", "wiping", "remove", "removing", "removal",
        "revoke", "revoking", "truncate", "truncating", "drop table",
        "send", "sending", "post", "posting", "publish", "publishing",
        "upload", "uploading",
        "pay", "paying", "payment", "spend", "spending",
        "purchase", "purchasing", "buy", "buying", "charging",
        "charge card", "charge the card", "charge account",
        "transferring", "transfer funds", "transfer the funds",
        "transfer money", "transfer the money",
        "exceed budget", "exceeding budget",
        "push", "pushing", "merge", "merging", "release", "releasing",
        "rename", "renaming",
        "sign in", "signing in", "log in", "login", "credential",
        "credentials", "account change", "change password",
        "reset password", "grant access",
        "switch model", "switch provider", "switching model",
        "switching provider",
        "moderation", "report submission", "submit report",
        "submitting report",
        "ambiguous",
        // Destructive synonyms and reversed noun phrases name the
        // same ask-first classes.
        "destroy", "destroying", "destruction", "purge", "purging",
        "password change", "password reset", "model switch",
        "provider switch", "access grant",
        // Third-person forms with an explicit object ("deletes
        // the files"); bare "deletes" is handled by the
        // verb-first check below so noun uses ("list uploads")
        // stay read-only.
        "deletes the", "sends the", "posts the", "publishes the",
        "uploads the", "overwrites the", "uninstalls the",
        "removes the", "revokes the", "erases the", "wipes the",
        "truncates the", "destroys the", "pushes the", "merges the",
        "releases the", "renames the", "pays the", "buys the",
        "purchases the", "spends the", "charges the",
        "transfers the funds", "transfers the money",
        "exceeds budget", "exceeds the budget",
        "switches model", "switches provider",
        "switches the model", "switches the provider",
        "signs in", "logs in",
    ];
    // Verb-first action classes ("deletes files", "uploads
    // report"): a third-person ask verb as the first word is an
    // action, not a noun mention.
    const ASK_FIRST: &[&str] = &[
        "deletes", "sends", "posts", "publishes", "uploads",
        "overwrites", "uninstalls", "removes", "revokes", "erases",
        "wipes", "truncates", "destroys", "purges", "pushes",
        "merges", "releases", "renames", "pays", "buys",
        "purchases", "spends", "charges", "transfers", "exceeds",
    ];
    let first = a.split(|c: char| !c.is_alphanumeric())
        .find(|w| !w.is_empty()).unwrap_or("");
    if ASK_FIRST.contains(&first) {
        return true;
    }
    ASK.iter().any(|k| {
        a.match_indices(k).any(|(i, _)| {
            let before_ok = a[..i].chars().next_back()
                .map(|c| !c.is_alphanumeric()).unwrap_or(true);
            let after_ok = a[i + k.len()..].chars().next()
                .map(|c| !c.is_alphanumeric()).unwrap_or(true);
            before_ok && after_ok
        })
    })
}
