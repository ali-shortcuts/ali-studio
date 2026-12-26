//! Evaluation harness: deterministic fixture planners, BEFORE (no pack)
//! vs AFTER (pack retrieval), scored on held-out tasks that are NOT in
//! the routing training set.
//!
//! Honest scope: this measures the *fixture planners*, not a live model.
//! It proves the pack's retrieval+examples carry usable routing signal;
//! live-model improvement remains unproven until measured with a real
//! gateway/website model on the same task suite.

use crate::retrieval::{expanded_tokens, retrieve_scored, tokens};
use crate::routing::{EvalTask, RoutingExample, KNOWN_TOOLS, SECTIONS};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FixturePlan {
    pub section: String,
    pub steps: Vec<String>,
    pub tools: Vec<String>,
    pub verification: Option<String>,
}

/// BEFORE: no pack. A naive planner that only recognises literal section
/// names in the request, emits a generic one-step plan, one discovery
/// tool, and no verification. This is the untrained baseline.
pub fn baseline_plan(request: &str) -> FixturePlan {
    let toks = tokens(request);
    let section = SECTIONS.iter()
        .find(|s| toks.contains(**s))
        .map(|s| s.to_string())
        .unwrap_or_else(|| "core".to_string());
    FixturePlan {
        section,
        steps: vec!["Do the requested task".to_string()],
        tools: vec!["unified_tool_search".to_string()],
        verification: None,
    }
}

/// AFTER: pack retrieval. Top-5 worked examples vote on section
/// weighted by retrieval score (wave 12: plain majority let three
/// weak rival matches outvote one exact boundary example);
/// plan/tools/verification come from the best example of the
/// winning section.
pub fn pack_plan(request: &str, examples: &[RoutingExample]) -> FixturePlan {
    let top = retrieve_scored(request, examples, 5);
    if top.is_empty() { return baseline_plan(request); }
    let mut votes: Vec<(&str, i64)> = Vec::new();
    for (score, e) in &top {
        match votes.iter_mut().find(|(s, _)| *s == e.section) {
            Some(v) => v.1 += score,
            None => votes.push((&e.section, *score)),
        }
    }
    votes.sort_by(|a, b| b.1.cmp(&a.1));
    let section = votes[0].0.to_string();
    let best = top.iter().find(|(_, e)| e.section == section).unwrap().1;
    FixturePlan {
        section,
        steps: best.plan.clone(),
        tools: best.tools.clone(),
        verification: Some(best.verification.clone()),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Scores {
    pub tasks: usize,
    pub route_accuracy: f64,
    pub plan_completeness: f64,
    pub tool_validity: f64,
    pub verification_presence: f64,
    pub overall: f64,
}

fn score(tasks: &[EvalTask], plans: &[FixturePlan]) -> Scores {
    let known: std::collections::BTreeSet<&str> = KNOWN_TOOLS.iter().copied().collect();
    let n = tasks.len().max(1) as f64;
    let route = tasks.iter().zip(plans).filter(|(t, p)| t.expected_section == p.section).count() as f64 / n;
    let completeness: f64 = tasks.iter().zip(plans).map(|(t, p)| {
        if t.required_plan_keywords.is_empty() { return 1.0; }
        let text = format!("{} {}", p.steps.join(" "), p.verification.clone().unwrap_or_default());
        let hay = expanded_tokens(&text);
        let raw_words: std::collections::BTreeSet<String> = text.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty()).map(str::to_string).collect();
        // A duplicated keyword is one requirement, not double
        // weight against the others.
        let mut keywords: Vec<String> = Vec::new();
        for k in &t.required_plan_keywords {
            let key = k.trim().to_lowercase();
            if !keywords.contains(&key) {
                keywords.push(key);
            }
        }
        let hit = keywords.iter()
            .filter(|k| {
                // Every word of a multi-word keyword must be
                // present ("human review" scored a full hit on
                // "human" alone before). Each word may match via
                // its synonym expansion; short/stop words tokens()
                // drops ("ai", "db", "only") fall back to a
                // word-boundary check on the raw text.
                let words: Vec<&str> = k.split(|c: char| !c.is_alphanumeric())
                    .filter(|w| !w.is_empty()).collect();
                !words.is_empty() && words.iter().all(|w| {
                    let kt = expanded_tokens(w);
                    if kt.is_empty() {
                        raw_words.contains(*w)
                    } else {
                        kt.iter().any(|kt| hay.contains(kt))
                    }
                })
            })
            .count();
        hit as f64 / keywords.len() as f64
    }).sum::<f64>() / n;
    let tool_validity: f64 = plans.iter().map(|p| {
        if p.tools.is_empty() { 0.0 } else {
            p.tools.iter().filter(|t| known.contains(t.as_str())).count() as f64 / p.tools.len() as f64
        }
    }).sum::<f64>() / n;
    // Characters, not bytes, matching validate_examples.
    let verification = plans.iter().filter(|p| p.verification.as_deref().map(|v| v.trim().chars().count() >= 12).unwrap_or(false)).count() as f64 / n;
    Scores {
        tasks: tasks.len(),
        route_accuracy: route,
        plan_completeness: completeness,
        tool_validity,
        verification_presence: verification,
        overall: (route + completeness + tool_validity + verification) / 4.0,
    }
}

/// What this harness measures, stated in every report so a score
/// can never be quoted as live-model proof.
pub const EVAL_SCOPE: &str =
    "fixture planners (baseline vs pack retrieval) on held-out tasks; not a live model";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalReport {
    /// Always [`EVAL_SCOPE`]: the numbers below measure fixture
    /// planners, never a live gateway/website model.
    #[serde(default)]
    pub scope: String,
    /// Always false from this harness. Live-model improvement is
    /// proven only by measuring a real connected model on the
    /// same held-out suite, which this crate does not do.
    #[serde(default)]
    pub live_model_proven: bool,
    pub before: Scores,
    pub after: Scores,
    /// `id: expected X, got Y` only. Request text is deliberately
    /// not copied into reports (it may be user text).
    pub misses_after: Vec<String>,
}

pub fn run_eval(tasks: &[EvalTask], examples: &[RoutingExample]) -> EvalReport {
    let before_plans: Vec<_> = tasks.iter().map(|t| baseline_plan(&t.request)).collect();
    let after_plans: Vec<_> = tasks.iter().map(|t| pack_plan(&t.request, examples)).collect();
    let misses_after = tasks.iter().zip(&after_plans)
        .filter(|(t, p)| t.expected_section != p.section)
        .map(|(t, p)| format!("{}: expected {}, got {}", t.id, t.expected_section, p.section))
        .collect();
    EvalReport {
        scope: EVAL_SCOPE.to_string(),
        live_model_proven: false,
        before: score(tasks, &before_plans),
        after: score(tasks, &after_plans),
        misses_after,
    }
}
