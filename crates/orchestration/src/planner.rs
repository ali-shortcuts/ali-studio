//! Deterministic natural-language request planner (wave 14).
//!
//! Turns one multi-step request into a [`DagNode`] graph the DAG
//! pattern runner executes: sequential clauses depend on the steps
//! before them, clauses marked parallel share the previous step's
//! dependencies, and a clause with a parenthesised sub-step list
//! becomes a sub-workflow container (expanded by
//! [`expand_subworkflows`]).
//!
//! Honest scope: this is a rule-based planner, not a model. It
//! understands explicit structure only — semicolons, newlines,
//! numbered items, `then` / `finally` sequencing, `in parallel` /
//! `meanwhile` markers, and `(sub-step, sub-step)` groups — and
//! classifies each clause by its leading verbs to pick a completion
//! marker the verifier gate can check. Separators inside
//! double-quoted or back-quoted text are literal text, never
//! structure (wave 16), and common abbreviations (`e.g.`, `etc.`,
//! `Dr.`) do not end a sentence. Anything it cannot structure (empty or
//! one-word requests, unbalanced parentheses, a one-item sub-step
//! list, more steps than the configured bound) fails closed with an
//! error instead of inventing a plan. Free-form decomposition of an
//! unstructured request remains a model job; feed the model's
//! structured steps to the same runner.
//!
//! Privacy: the bug monitor records counts and a request
//! fingerprint only, never the request text.

use crate::agent_loop::{expand_subworkflows, DagNode, PlanStep, RetryPolicy};
use crate::hitl::BudgetLimits;
use crate::monitor::{MonitorOp, MonitorSink};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use unified_core::bug_monitor::{Cause, EventKind, Outcome};

/// What a planned step is for, from its verbs. Drives the
/// completion marker written into the prompt and checked by the
/// verifier gate, so a step cannot "complete" with empty prose.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StepKind {
    Research,
    Compute,
    Write,
    Verify,
    Summarize,
    Generic,
}

impl StepKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            StepKind::Research => "research",
            StepKind::Compute => "compute",
            StepKind::Write => "write",
            StepKind::Verify => "verify",
            StepKind::Summarize => "summarize",
            StepKind::Generic => "generic",
        }
    }

    /// Exact word the step's reply must end with (checked by the
    /// verifier gate). `Generic` steps have no marker, only the
    /// non-empty criterion.
    pub fn marker(&self) -> Option<&'static str> {
        match self {
            StepKind::Research => Some("RESEARCHED"),
            StepKind::Compute => Some("RESULT"),
            StepKind::Write => Some("WRITTEN"),
            StepKind::Verify => Some("VERIFIED"),
            StepKind::Summarize => Some("SUMMARY"),
            StepKind::Generic => None,
        }
    }

    /// Classify a clause by its verbs. The leading verb wins:
    /// "collect the station totals" is research even though it
    /// mentions totals, and "check the totals" is verification,
    /// not computation. Only when the first word is no known verb
    /// does the scan fall back to any verb in the clause.
    pub fn classify(clause: &str) -> StepKind {
        let words: Vec<String> = clause
            .to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_string)
            .collect();
        if let Some(first) = words.first() {
            let leading = match first.as_str() {
                "verify" | "check" | "validate" | "audit" | "confirm" | "review"
                | "test" => Some(StepKind::Verify),
                "compute" | "calculate" | "sum" | "add" | "count" | "average"
                | "checksum" | "total" | "multiply" | "divide" => Some(StepKind::Compute),
                "research" | "find" | "gather" | "collect" | "search" | "investigate"
                | "fetch" | "look" => Some(StepKind::Research),
                "summarize" | "summarise" | "condense" => Some(StepKind::Summarize),
                "write" | "draft" | "compose" | "create" | "build" | "prepare"
                | "produce" | "save" | "generate" | "make" => Some(StepKind::Write),
                _ => None,
            };
            if let Some(kind) = leading {
                return kind;
            }
        }
        let has = |verbs: &[&str]| words.iter().any(|w| verbs.contains(&w.as_str()));
        if has(&["verify", "check", "validate", "audit", "confirm", "review", "test"]) {
            StepKind::Verify
        } else if has(&[
            "compute", "calculate", "sum", "add", "count", "average", "checksum", "total",
            "totals", "multiply", "divide",
        ]) {
            StepKind::Compute
        } else if has(&[
            "research", "find", "gather", "collect", "search", "investigate", "fetch", "look",
        ]) {
            StepKind::Research
        } else if has(&["summarize", "summarise", "condense"]) {
            StepKind::Summarize
        } else if has(&[
            "write", "draft", "compose", "create", "build", "prepare", "produce", "save",
            "generate", "make",
        ]) {
            StepKind::Write
        } else {
            StepKind::Generic
        }
    }
}

/// Bounds and per-node policy the planner stamps onto every node.
#[derive(Debug, Clone)]
pub struct PlannerConfig {
    /// Hard bound on expanded leaf steps (fail closed above it).
    pub max_steps: usize,
    /// Hard bound on sub-steps inside one parenthesised group.
    pub max_substeps: usize,
    /// Node retries granted to every planned node (0 = none).
    pub node_retries: usize,
    /// Per-node budget cap applied to every node; a container's cap
    /// also binds its children through expansion intersection.
    pub per_node_budget: Option<BudgetLimits>,
    /// Bug-monitor sink for the `plan-request` operation.
    pub bug_monitor: MonitorSink,
}

impl Default for PlannerConfig {
    fn default() -> Self {
        Self {
            max_steps: 16,
            max_substeps: 8,
            node_retries: 1,
            per_node_budget: None,
            bug_monitor: MonitorSink::default(),
        }
    }
}

/// A planned request: top-level nodes (containers unexpanded),
/// the kind of every node by id (containers and, after expansion,
/// their namespaced children), and shape counts for evidence.
#[derive(Debug, Clone)]
pub struct RequestPlan {
    pub nodes: Vec<DagNode>,
    pub kinds: BTreeMap<String, StepKind>,
    pub clause_count: usize,
    pub subworkflow_count: usize,
    /// FNV-1a fingerprint of the request text (identity only).
    pub request_fingerprint: String,
}

impl RequestPlan {
    /// Flat leaf nodes with sub-workflows expanded and rewired.
    pub fn expanded(&self) -> Result<Vec<DagNode>, String> {
        expand_subworkflows(&self.nodes)
    }

    /// One line per expanded leaf: id, kind, dependencies, title.
    /// This is the human-readable plan shown before execution.
    pub fn describe(&self) -> String {
        match self.expanded() {
            Ok(leaves) => leaves
                .iter()
                .enumerate()
                .map(|(i, node)| {
                    let kind = self
                        .kinds
                        .get(node.id())
                        .map(|k| k.as_str())
                        .unwrap_or("generic");
                    format!(
                        "{}. {} [{}] deps=[{}] {}",
                        i + 1,
                        node.id(),
                        kind,
                        node.step.depends_on.join(","),
                        node.step.title
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"),
            Err(e) => format!("plan does not expand: {e}"),
        }
    }
}

fn fingerprint(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.as_bytes() {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

const STOPWORDS: &[&str] = &[
    "the", "a", "an", "of", "for", "to", "and", "into", "with", "on", "in", "at", "from", "by",
    "then", "finally", "also", "please",
];

/// Stable node id from a clause: first three content words,
/// hyphenated. Deduplicated by the caller.
fn slug(clause: &str, fallback_index: usize) -> String {
    let words: Vec<String> = clause
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty() && !STOPWORDS.contains(w))
        .take(3)
        .map(str::to_string)
        .collect();
    if words.is_empty() {
        format!("step-{}", fallback_index + 1)
    } else {
        words.join("-")
    }
}

fn dedupe_id(base: String, taken: &mut std::collections::BTreeSet<String>) -> String {
    if taken.insert(base.clone()) {
        return base;
    }
    for n in 2.. {
        let candidate = format!("{base}-{n}");
        if taken.insert(candidate.clone()) {
            return candidate;
        }
    }
    unreachable!("unbounded suffix search always finds a free id")
}

/// Split a request into top-level clauses. Separators at
/// parenthesis depth zero and outside quotes: `;`, newline,
/// sentence-ending `.`, numbered items (`2. ` / `2) `), and the
/// sequencing words `and then` / `then` / `finally` / `after that`
/// / `afterwards` / `subsequently` / `lastly`. Double-quoted and
/// back-quoted spans are literal: `write "ready; then go"` is one
/// step, and parentheses inside quotes do not open a sub-workflow.
/// An unterminated quote fails closed. Empty clauses from doubled
/// separators are an error (the request is malformed), a trailing
/// separator is ignored.
fn split_clauses(request: &str) -> Result<Vec<String>, String> {
    let chars: Vec<char> = request.chars().collect();
    let lower: String = request.to_lowercase();
    let lower_chars: Vec<char> = lower.chars().collect();
    let mut clauses: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut depth: i32 = 0;
    // Open quote character (`"` or '`') while inside a literal span.
    let mut quote: Option<char> = None;
    let mut i = 0usize;
    let word_at = |pos: usize, word: &str| -> bool {
        let w: Vec<char> = word.chars().collect();
        if pos + w.len() > lower_chars.len() {
            return false;
        }
        if lower_chars[pos..pos + w.len()] != w[..] {
            return false;
        }
        let before_ok = pos == 0 || !lower_chars[pos - 1].is_alphanumeric();
        let after = pos + w.len();
        let after_ok = after >= lower_chars.len() || !lower_chars[after].is_alphanumeric();
        before_ok && after_ok
    };
    let push_clause = |current: &mut String, clauses: &mut Vec<String>| -> Result<(), String> {
        let clause = current.trim().trim_matches(',').trim().to_string();
        current.clear();
        if clause.is_empty() {
            return Err("planner: empty step between separators".into());
        }
        clauses.push(clause);
        Ok(())
    };
    while i < chars.len() {
        let c = chars[i];
        // Inside a quoted span everything is literal text: no
        // separators, sequencing words, or parenthesis depth.
        if let Some(open) = quote {
            current.push(c);
            if c == '\\' && open == '"' && i + 1 < chars.len() {
                current.push(chars[i + 1]);
                i += 2;
                continue;
            }
            if c == open {
                quote = None;
            }
            i += 1;
            continue;
        }
        if c == '"' || c == '`' {
            quote = Some(c);
            current.push(c);
            i += 1;
            continue;
        }
        match c {
            '(' => {
                depth += 1;
                current.push(c);
                i += 1;
            }
            ')' => {
                depth -= 1;
                if depth < 0 {
                    return Err("planner: unbalanced closing parenthesis".into());
                }
                current.push(c);
                i += 1;
            }
            ';' | '\n' if depth == 0 => {
                if !current.trim().is_empty() || !clauses.is_empty() {
                    push_clause(&mut current, &mut clauses)?;
                }
                i += 1;
            }
            '.' if depth == 0 => {
                // Decimal points (3.5) are not sentence ends.
                let prev_digit = i > 0 && chars[i - 1].is_ascii_digit();
                let next_digit =
                    i + 1 < chars.len() && chars[i + 1].is_ascii_digit();
                // A leading number ("1. research ...") is list
                // numbering, handled by stripping, not a split.
                let only_number = current.trim().chars().all(|c| c.is_ascii_digit())
                    && !current.trim().is_empty();
                // Abbreviations and initials ("e.g.", "etc.",
                // "Dr.", "A. Smith") and "Step 1." numbering do
                // not end a sentence (wave 16).
                let word_before: String = {
                    let mut w: Vec<char> = Vec::new();
                    let mut j = i;
                    while j > 0 && chars[j - 1].is_alphanumeric() {
                        w.push(chars[j - 1].to_ascii_lowercase());
                        j -= 1;
                    }
                    w.iter().rev().collect()
                };
                let abbreviation = matches!(
                    word_before.as_str(),
                    "e" | "i" | "etc" | "mr" | "mrs" | "ms" | "dr" | "st" | "vs"
                        | "no" | "approx" | "fig" | "al"
                ) || (word_before.chars().count() == 1
                    && word_before.chars().all(|c| c.is_ascii_alphabetic()))
                    || (prev_digit
                        && current
                            .trim_end()
                            .trim_end_matches(|c: char| c.is_ascii_digit())
                            .trim_end()
                            .to_lowercase()
                            .ends_with("step"));
                if (prev_digit && next_digit) || only_number || abbreviation {
                    current.push(c);
                    i += 1;
                } else {
                    if !current.trim().is_empty() {
                        push_clause(&mut current, &mut clauses)?;
                    }
                    i += 1;
                }
            }
            _ if depth == 0 => {
                // Sequencing words split clauses.
                let mut split_len = 0usize;
                for phrase in [
                    "and then",
                    "after that",
                    "and afterwards",
                    "afterwards",
                    "subsequently",
                    "then",
                    "finally",
                    "lastly",
                ] {
                    if word_at(i, phrase) && !current.trim().is_empty() {
                        split_len = phrase.chars().count();
                        break;
                    }
                }
                if split_len > 0 {
                    push_clause(&mut current, &mut clauses)?;
                    i += split_len;
                    // Swallow one following comma ("finally, write").
                    while i < chars.len() && (chars[i] == ',' || chars[i] == ' ') {
                        i += 1;
                    }
                    continue;
                }
                // Inline numbered item: " ... 2. verify ..." or
                // " ... 2) verify ..." starts a new clause. But
                // "Step 2. verify" is a step label, not a split
                // point that would orphan the word "Step" (wave 16).
                if c.is_ascii_digit()
                    && (i == 0 || chars[i - 1] == ' ')
                    && !current.trim().is_empty()
                    && !current
                        .trim_end()
                        .to_lowercase()
                        .ends_with("step")
                {
                    let mut j = i;
                    while j < chars.len() && chars[j].is_ascii_digit() {
                        j += 1;
                    }
                    if j < chars.len()
                        && (chars[j] == '.' || chars[j] == ')')
                        && (j + 1 >= chars.len() || chars[j + 1] == ' ')
                    {
                        push_clause(&mut current, &mut clauses)?;
                        i = j + 1;
                        continue;
                    }
                }
                current.push(c);
                i += 1;
            }
            _ => {
                current.push(c);
                i += 1;
            }
        }
    }
    if quote.is_some() {
        return Err("planner: unterminated quoted text in request".into());
    }
    if depth != 0 {
        return Err("planner: unbalanced opening parenthesis".into());
    }
    if !current.trim().is_empty() {
        push_clause(&mut current, &mut clauses)?;
    }
    Ok(clauses)
}

/// Strip list numbering / sequencing / parallel markers from a
/// clause; returns (parallel, cleaned clause).
fn clean_clause(raw: &str) -> (bool, String) {
    let mut text = raw.trim().trim_matches(',').trim().to_string();
    // Leading numbering / bullets: "1. ", "2) ", "- ", "* ", bullet.
    let stripped = text
        .trim_start_matches(['-', '*', '\u{2022}', ' '])
        .to_string();
    text = stripped;
    // "Step 1: ", "Step 2. ", "Step 3 - " (wave 16).
    {
        let lower = text.to_lowercase();
        if let Some(rest) = lower.strip_prefix("step ") {
            let digits = rest.chars().take_while(|c| c.is_ascii_digit()).count();
            if digits > 0 {
                let after = &rest[digits..];
                if after.starts_with([':', '.', ')', '-']) {
                    text = text[5 + digits + 1..].trim().to_string();
                }
            }
        }
    }
    let digits: usize = text.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 {
        let rest = &text[digits..];
        if rest.starts_with('.') || rest.starts_with(')') || rest.starts_with(':') {
            text = rest[1..].trim().to_string();
        }
    }
    let lower = text.to_lowercase();
    for prefix in [
        "and then ",
        "after that ",
        "and afterwards, ",
        "and afterwards ",
        "afterwards, ",
        "afterwards ",
        "subsequently, ",
        "subsequently ",
        "then ",
        "finally, ",
        "finally ",
        "lastly, ",
        "lastly ",
        // Ordinal openers are sequencing, not step content; the
        // comma is required so "first aid kit" stays intact.
        "first, ",
        "second, ",
        "third, ",
        "fourth, ",
        "next, ",
    ] {
        if lower.starts_with(prefix) {
            text = text[prefix.len()..].trim().to_string();
            break;
        }
    }
    let lower = text.to_lowercase();
    for prefix in [
        "in parallel, ",
        "in parallel ",
        "at the same time, ",
        "at the same time ",
        "meanwhile, ",
        "meanwhile ",
        "simultaneously, ",
        "simultaneously ",
        "concurrently, ",
        "concurrently ",
        "in the background, ",
        "in the background ",
        "also, ",
        "also ",
    ] {
        if lower.starts_with(prefix) {
            return (true, text[prefix.len()..].trim().to_string());
        }
    }
    (false, text)
}

/// Byte index of the first `target` outside double/back quotes.
fn find_outside_quotes(text: &str, target: char) -> Option<usize> {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (idx, c) in text.char_indices() {
        if let Some(open) = quote {
            if escaped {
                escaped = false;
            } else if c == '\\' && open == '"' {
                escaped = true;
            } else if c == open {
                quote = None;
            }
            continue;
        }
        if c == '"' || c == '`' {
            quote = Some(c);
        } else if c == target {
            return Some(idx);
        }
    }
    None
}

/// Split on commas that are outside quotes and nested parentheses,
/// so a quoted sub-step (`write "a, b", check totals`) stays whole.
fn split_sub_clauses(inner: &str) -> Vec<String> {
    let mut parts: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut depth: i32 = 0;
    for c in inner.chars() {
        if let Some(open) = quote {
            current.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' && open == '"' {
                escaped = true;
            } else if c == open {
                quote = None;
            }
            continue;
        }
        match c {
            '"' | '`' => {
                quote = Some(c);
                current.push(c);
            }
            '(' => {
                depth += 1;
                current.push(c);
            }
            ')' => {
                depth -= 1;
                current.push(c);
            }
            ',' if depth == 0 => {
                parts.push(current.trim().to_string());
                current.clear();
            }
            _ => current.push(c),
        }
    }
    parts.push(current.trim().to_string());
    parts
        .into_iter()
        .flat_map(|part| {
            // "..., draft sections and check totals" — split the
            // last top-level " and " only when it is unquoted.
            let lower = part.to_lowercase();
            let mut split_at: Option<usize> = None;
            let mut search_from = 0usize;
            while let Some(rel) = lower[search_from..].find(" and ") {
                let pos = search_from + rel;
                // Lowercasing can change byte lengths; never slice
                // the original at a non-boundary offset.
                if part.is_char_boundary(pos)
                    && part.is_char_boundary(pos + 5)
                    && part[..pos].matches('"').count() % 2 == 0
                    && part[..pos].matches('`').count() % 2 == 0
                {
                    split_at = Some(pos);
                }
                search_from = pos + 5;
            }
            match split_at {
                Some(pos) => vec![
                    part[..pos].trim().to_string(),
                    part[pos + 5..].trim().to_string(),
                ],
                None => vec![part],
            }
        })
        .filter(|s| !s.is_empty())
        .collect()
}

fn title_of(clause: &str) -> String {
    let mut title: String = clause.chars().take(60).collect();
    if clause.chars().count() > 60 {
        title.push_str("...");
    }
    let mut chars = title.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => title,
    }
}

fn leaf_node(
    id: String,
    clause: &str,
    depends_on: Vec<String>,
    config: &PlannerConfig,
) -> (DagNode, StepKind) {
    let kind = StepKind::classify(clause);
    let mut prompt = format!(
        "Request step: {clause}. Use the dependency results and the available \
         tools when they help; do not invent numbers or tool results."
    );
    let mut criteria = vec!["non_empty".to_string()];
    if let Some(marker) = kind.marker() {
        prompt.push_str(&format!(
            " End your reply with the exact word {marker} when this step is truly done."
        ));
        criteria.push(format!("contains:{marker}"));
    }
    let mut step = PlanStep::new(&id, &title_of(clause), &prompt);
    step.depends_on = depends_on;
    step.criteria = criteria;
    let mut node = DagNode::new(step);
    if config.node_retries > 0 {
        node = node.retry(RetryPolicy::new(config.node_retries, 10, 100));
    }
    if let Some(budget) = &config.per_node_budget {
        node = node.budget(budget.clone());
    }
    (node, kind)
}

/// Plan one natural-language multi-step request into a DAG.
///
/// Sequential clauses depend on the current frontier; a parallel
/// clause shares the previous clause's dependencies and joins the
/// frontier, so the next sequential clause waits for all of them.
/// A clause ending in `(sub-step, sub-step, ...)` becomes a
/// sub-workflow container whose children run in order.
pub fn plan_request(request: &str, config: &PlannerConfig) -> Result<RequestPlan, String> {
    let op = MonitorOp::begin(
        &config.bug_monitor,
        EventKind::Orchestration,
        "plan-request",
        None,
        |e| {
            e.detail_int("request_chars", request.chars().count() as i64)
                .detail_fingerprint("request_fingerprint", request)
        },
    );
    match plan_inner(request, config) {
        Ok(plan) => {
            let expanded = plan.expanded().map(|v| v.len()).unwrap_or(0);
            op.finish(Outcome::Ok, None, |e| {
                e.detail_int("clauses_count", plan.clause_count as i64)
                    .detail_int("subworkflows_count", plan.subworkflow_count as i64)
                    .detail_int("expanded_steps_count", expanded as i64)
            });
            Ok(plan)
        }
        Err(message) => {
            op.fail(
                Cause::new(planner_error_code(&message)),
                Outcome::Failed,
                |e| e.detail_fingerprint("error_fingerprint", &message),
            );
            Err(message)
        }
    }
}

/// Exact monitor cause per planner fault class: one generic code
/// for every invalid request hid whether the request was empty,
/// unbalanced, or over a bound. Message text itself is never
/// recorded (fingerprint only); the code names the root.
fn planner_error_code(message: &str) -> &'static str {
    if message.contains("request is empty") || message.contains("no steps found") {
        "PLANNER_EMPTY_REQUEST_CONFIG"
    } else if message.contains("exceeds 8000") {
        "PLANNER_REQUEST_TOO_LONG_CONFIG"
    } else if message.contains("too short") {
        "PLANNER_REQUEST_TOO_SHORT_CONFIG"
    } else if message.contains("unterminated quoted") {
        "PLANNER_UNTERMINATED_QUOTE_CONFIG"
    } else if message.contains("unbalanced") {
        "PLANNER_UNBALANCED_PARENTHESES_CONFIG"
    } else if message.contains("empty step between separators") {
        "PLANNER_EMPTY_STEP_CONFIG"
    } else if message.contains("sub-step group") || message.contains("sub-workflow step") {
        "PLANNER_SUBWORKFLOW_INVALID_CONFIG"
    } else if message.contains("more than") && message.contains("steps") {
        "PLANNER_TOO_MANY_STEPS_CONFIG"
    } else if message.contains("step bounds") {
        "PLANNER_BOUNDS_INVALID_CONFIG"
    } else if message.contains("budget") {
        "PLANNER_BUDGET_INVALID_CONFIG"
    } else {
        "PLANNER_INVALID_REQUEST_CONFIG"
    }
}

fn plan_inner(request: &str, config: &PlannerConfig) -> Result<RequestPlan, String> {
    let request = request.trim();
    if request.is_empty() {
        return Err("planner: request is empty".into());
    }
    if request.chars().count() > 8000 {
        return Err("planner: request exceeds 8000 characters".into());
    }
    if request.split_whitespace().count() < 3 {
        return Err(
            "planner: request is too short to plan; describe the steps to run".into(),
        );
    }
    if config.max_steps == 0 || config.max_substeps == 0 {
        return Err("planner: step bounds must be at least 1".into());
    }
    if let Some(budget) = &config.per_node_budget {
        budget.validate().map_err(|e| format!("planner: {e}"))?;
    }
    let raw_clauses = split_clauses(request)?;
    if raw_clauses.is_empty() {
        return Err("planner: no steps found in request".into());
    }

    let mut nodes: Vec<DagNode> = Vec::new();
    let mut kinds: BTreeMap<String, StepKind> = BTreeMap::new();
    let mut taken: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut frontier: Vec<String> = Vec::new();
    let mut prev_deps: Vec<String> = Vec::new();
    let mut subworkflow_count = 0usize;
    let mut leaf_count = 0usize;

    for (index, raw) in raw_clauses.iter().enumerate() {
        let (parallel, clause) = clean_clause(raw);
        if clause.split_whitespace().count() < 2 {
            return Err(format!(
                "planner: step {} is too short to execute: {clause:?}",
                index + 1
            ));
        }
        let deps = if parallel && !frontier.is_empty() {
            prev_deps.clone()
        } else {
            frontier.clone()
        };

        // Parenthesised sub-step group at the end of the clause?
        // A '(' inside quoted text is literal, not a group (wave 16).
        let node = if let Some(open) = find_outside_quotes(&clause, '(') {
            let head = clause[..open].trim().trim_matches(',').trim();
            let rest = clause[open..].trim();
            if !rest.ends_with(')') {
                return Err(
                    "planner: sub-step group must end the step, like \
                     'build the report (collect totals, draft sections)'"
                        .into(),
                );
            }
            if head.split_whitespace().count() < 2 {
                return Err("planner: sub-workflow step needs a title before '('".into());
            }
            let inner = &rest[1..rest.len() - 1];
            let sub_clauses: Vec<String> = split_sub_clauses(inner);
            if sub_clauses.len() < 2 {
                return Err(
                    "planner: a sub-step group needs at least two sub-steps".into(),
                );
            }
            if sub_clauses.len() > config.max_substeps {
                return Err(format!(
                    "planner: sub-step group has {} sub-steps, bound is {}",
                    sub_clauses.len(),
                    config.max_substeps
                ));
            }
            subworkflow_count += 1;
            let container_id = dedupe_id(slug(head, index), &mut taken);
            kinds.insert(container_id.clone(), StepKind::classify(head));
            let mut child_taken = std::collections::BTreeSet::new();
            let mut children: Vec<DagNode> = Vec::new();
            let mut prev_child: Option<String> = None;
            for (child_index, sub) in sub_clauses.iter().enumerate() {
                if sub.split_whitespace().count() < 2 {
                    return Err(format!(
                        "planner: sub-step {} is too short to execute: {sub:?}",
                        child_index + 1
                    ));
                }
                let child_id = dedupe_id(slug(sub, child_index), &mut child_taken);
                let child_deps = prev_child.clone().into_iter().collect();
                let (child, kind) = leaf_node(child_id.clone(), sub, child_deps, config);
                kinds.insert(format!("{container_id}__{child_id}"), kind);
                prev_child = Some(child_id);
                children.push(child);
                leaf_count += 1;
            }
            let mut step = PlanStep::new(
                &container_id,
                &title_of(head),
                &format!("Sub-workflow: {head}. Its sub-steps run in order."),
            );
            step.depends_on = deps.clone();
            let mut container = DagNode::new(step).subworkflow(children);
            if config.node_retries > 0 {
                container = container.retry(RetryPolicy::new(config.node_retries, 10, 100));
            }
            if let Some(budget) = &config.per_node_budget {
                container = container.budget(budget.clone());
            }
            container
        } else {
            if find_outside_quotes(&clause, ')').is_some() {
                return Err("planner: unbalanced closing parenthesis".into());
            }
            let id = dedupe_id(slug(&clause, index), &mut taken);
            let (node, kind) = leaf_node(id.clone(), &clause, deps.clone(), config);
            kinds.insert(id, kind);
            leaf_count += 1;
            node
        };

        if leaf_count > config.max_steps {
            return Err(format!(
                "planner: plan has more than {} steps; split the request",
                config.max_steps
            ));
        }
        let id = node.id().to_string();
        if parallel && !frontier.is_empty() {
            frontier.push(id);
        } else {
            prev_deps = deps;
            frontier = vec![id];
        }
        nodes.push(node);
    }

    let plan = RequestPlan {
        nodes,
        kinds,
        clause_count: raw_clauses.len(),
        subworkflow_count,
        request_fingerprint: fingerprint(request),
    };
    // Expansion is the structural proof: duplicate ids, empty
    // containers and rewiring faults surface here, before any
    // model call is spent.
    plan.expanded()?;
    Ok(plan)
}


/// Help text for the `plan` command surface (wave 17). The binary
/// lane owns argv dispatch; this crate owns parsing, bounds, output
/// shape and exit codes so the wiring is one call and cannot drift
/// from the planner's own limits.
pub const PLAN_COMMAND_HELP: &str = "\
plan - turn a multi-step request into a task DAG (no model call)\n\
\n\
Usage: plan [--json] [--max-steps N] [--max-substeps N] [--retries N] [--] <request...>\n\
\n\
  --json            print the plan as JSON instead of text\n\
  --max-steps N     expanded leaf bound, 1..=256 (default 16)\n\
  --max-substeps N  sub-steps per group bound, 2..=64 (default 8)\n\
  --retries N       node retries stamped on each step, 0..=8 (default 1)\n\
  --help            show this help\n\
\n\
Structure the planner understands: ';' / newline / sentence splits,\n\
'then' / 'finally' sequencing, 'in parallel' / 'meanwhile' markers,\n\
and '(sub-step, sub-step)' groups. Exit codes: 0 planned, 1 request\n\
could not be planned, 2 usage error.";

/// Result of one `plan` command invocation: the binary prints
/// `stdout`/`stderr` verbatim and exits with `exit_code`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanCommandOutput {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

fn plan_usage_error(message: &str) -> PlanCommandOutput {
    PlanCommandOutput {
        exit_code: 2,
        stdout: String::new(),
        stderr: format!("plan: {message}\nRun 'plan --help' for usage."),
    }
}

fn parse_bounded(
    flag: &str,
    value: Option<&str>,
    lo: usize,
    hi: usize,
) -> Result<usize, PlanCommandOutput> {
    let raw = value.ok_or_else(|| plan_usage_error(&format!("{flag} needs a value")))?;
    let n: usize = raw
        .parse()
        .map_err(|_| plan_usage_error(&format!("{flag} value '{raw}' is not a number")))?;
    if !(lo..=hi).contains(&n) {
        return Err(plan_usage_error(&format!(
            "{flag} must be between {lo} and {hi}"
        )));
    }
    Ok(n)
}

/// Machine-readable plan: expanded leaves in run order with kind,
/// dependencies and verifier criteria. Titles echo the caller's own
/// request words back to the caller; nothing here is written to the
/// bug monitor (which keeps fingerprints and counts only).
pub fn plan_to_json(plan: &RequestPlan) -> Result<String, String> {
    let leaves = plan.expanded()?;
    let steps: Vec<serde_json::Value> = leaves
        .iter()
        .map(|node| {
            let kind = plan
                .kinds
                .get(node.id())
                .copied()
                .unwrap_or(StepKind::Generic);
            serde_json::json!({
                "id": node.id(),
                "kind": kind.as_str(),
                "marker": kind.marker(),
                "title": node.step.title,
                "depends_on": node.step.depends_on,
                "criteria": node.step.criteria,
            })
        })
        .collect();
    serde_json::to_string_pretty(&serde_json::json!({
        "request_fingerprint": plan.request_fingerprint,
        "clauses": plan.clause_count,
        "subworkflows": plan.subworkflow_count,
        "expanded_steps": steps.len(),
        "steps": steps,
    }))
    .map_err(|e| format!("plan: cannot render JSON: {e}"))
}

/// Run the `plan` command over arguments after the subcommand name.
/// Pure apart from the planner's monitor sink: no model call, no
/// file writes, unknown flags fail closed instead of being planned
/// as request text (a mistyped flag must never become a task).
pub fn run_plan_command(args: &[String], bug_monitor: MonitorSink) -> PlanCommandOutput {
    let mut config = PlannerConfig {
        bug_monitor,
        ..PlannerConfig::default()
    };
    let mut json = false;
    let mut request_words: Vec<&str> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        if !request_words.is_empty() {
            request_words.push(arg);
            i += 1;
            continue;
        }
        match arg {
            "--help" | "-h" => {
                return PlanCommandOutput {
                    exit_code: 0,
                    stdout: PLAN_COMMAND_HELP.to_string(),
                    stderr: String::new(),
                };
            }
            "--json" => json = true,
            "--" => {
                request_words.extend(args[i + 1..].iter().map(String::as_str));
                break;
            }
            "--max-steps" | "--max-substeps" | "--retries" => {
                let (lo, hi) = match arg {
                    "--max-steps" => (1, 256),
                    "--max-substeps" => (2, 64),
                    _ => (0, 8),
                };
                match parse_bounded(arg, args.get(i + 1).map(String::as_str), lo, hi) {
                    Ok(n) => {
                        match arg {
                            "--max-steps" => config.max_steps = n,
                            "--max-substeps" => config.max_substeps = n,
                            _ => config.node_retries = n,
                        }
                        i += 1;
                    }
                    Err(out) => return out,
                }
            }
            _ if arg.starts_with("--max-steps=")
                || arg.starts_with("--max-substeps=")
                || arg.starts_with("--retries=") =>
            {
                let (flag, value) = arg.split_once('=').unwrap();
                let (lo, hi) = match flag {
                    "--max-steps" => (1, 256),
                    "--max-substeps" => (2, 64),
                    _ => (0, 8),
                };
                match parse_bounded(flag, Some(value), lo, hi) {
                    Ok(n) => match flag {
                        "--max-steps" => config.max_steps = n,
                        "--max-substeps" => config.max_substeps = n,
                        _ => config.node_retries = n,
                    },
                    Err(out) => return out,
                }
            }
            _ if arg.starts_with('-') && arg.len() > 1 => {
                return plan_usage_error(&format!("unknown flag '{arg}'"));
            }
            _ => request_words.push(arg),
        }
        i += 1;
    }
    let request = request_words.join(" ");
    if request.trim().is_empty() {
        return plan_usage_error("a request is required");
    }
    match plan_request(&request, &config) {
        Ok(plan) => {
            let stdout = if json {
                match plan_to_json(&plan) {
                    Ok(text) => text,
                    Err(message) => {
                        return PlanCommandOutput {
                            exit_code: 1,
                            stdout: String::new(),
                            stderr: message,
                        };
                    }
                }
            } else {
                let expanded = plan.expanded().map(|v| v.len()).unwrap_or(0);
                format!(
                    "plan: {} clause(s), {} sub-workflow(s), {} step(s), fingerprint {}\n{}",
                    plan.clause_count,
                    plan.subworkflow_count,
                    expanded,
                    plan.request_fingerprint,
                    plan.describe()
                )
            };
            PlanCommandOutput {
                exit_code: 0,
                stdout,
                stderr: String::new(),
            }
        }
        Err(message) => PlanCommandOutput {
            exit_code: 1,
            stdout: String::new(),
            stderr: message,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitor::MonitorSink;
    use unified_core::bug_monitor::BugMonitor;

    fn plan(request: &str) -> RequestPlan {
        plan_request(request, &PlannerConfig::default()).unwrap()
    }

    #[test]
    fn sequential_and_parallel_dependencies() {
        let plan = plan(
            "Research the depot figures; then build the report; \
             in parallel compute the checksum; then verify the totals",
        );
        let leaves = plan.expanded().unwrap();
        let ids: Vec<&str> = leaves.iter().map(|n| n.id()).collect();
        assert_eq!(
            ids,
            vec![
                "research-depot-figures",
                "build-report",
                "compute-checksum",
                "verify-totals"
            ]
        );
        let deps = |id: &str| {
            leaves.iter().find(|n| n.id() == id).unwrap().step.depends_on.clone()
        };
        assert_eq!(deps("build-report"), vec!["research-depot-figures"]);
        // Parallel shares the previous step's deps, not the step.
        assert_eq!(deps("compute-checksum"), vec!["research-depot-figures"]);
        // The next sequential step waits for the whole frontier.
        let mut verify_deps = deps("verify-totals");
        verify_deps.sort();
        assert_eq!(verify_deps, vec!["build-report", "compute-checksum"]);
        assert_eq!(plan.kinds["verify-totals"], StepKind::Verify);
        assert!(leaves[3].step.criteria.iter().any(|c| c == "contains:VERIFIED"));
    }

    #[test]
    fn subworkflow_clause_expands_and_rewires() {
        let plan = plan(
            "Research the figures; then build the monthly report \
             (collect the station totals, draft the summary sections, \
             check the arithmetic); finally write the summary file",
        );
        assert_eq!(plan.subworkflow_count, 1);
        let leaves = plan.expanded().unwrap();
        let ids: Vec<&str> = leaves.iter().map(|n| n.id()).collect();
        assert_eq!(
            ids,
            vec![
                "research-figures",
                "build-monthly-report__collect-station-totals",
                "build-monthly-report__draft-summary-sections",
                "build-monthly-report__check-arithmetic",
                "write-summary-file",
            ]
        );
        let deps = |id: &str| {
            leaves.iter().find(|n| n.id() == id).unwrap().step.depends_on.clone()
        };
        // Entry child inherits the container's dependency.
        assert_eq!(
            deps("build-monthly-report__collect-station-totals"),
            vec!["research-figures"]
        );
        assert_eq!(
            deps("build-monthly-report__draft-summary-sections"),
            vec!["build-monthly-report__collect-station-totals"]
        );
        // Dependent waits for the exit child.
        assert_eq!(
            deps("write-summary-file"),
            vec!["build-monthly-report__check-arithmetic"]
        );
        assert_eq!(
            plan.kinds["build-monthly-report__check-arithmetic"],
            StepKind::Verify
        );
        assert!(plan.describe().contains("build-monthly-report__collect-station-totals"));
    }

    #[test]
    fn numbered_sentences_and_duplicate_slugs() {
        let plan = plan("1. Research the prices. 2. Research the prices again. 3. Write the note.");
        let leaves = plan.expanded().unwrap();
        let ids: Vec<&str> = leaves.iter().map(|n| n.id()).collect();
        assert_eq!(
            ids,
            vec!["research-prices", "research-prices-again", "write-note"]
        );
        let plan2 = plan_request(
            "Check the totals; check the totals; write the result",
            &PlannerConfig::default(),
        )
        .unwrap();
        let ids: Vec<String> =
            plan2.expanded().unwrap().iter().map(|n| n.id().to_string()).collect();
        assert_eq!(ids[0], "check-totals");
        assert_eq!(ids[1], "check-totals-2", "duplicate slugs deduplicated");
    }

    #[test]
    fn fails_closed_on_unplannable_requests() {
        for bad in [
            "",
            "hi",
            "do it",
            "Research the figures;; write the report",
            "Build the report (collect totals); write the file",
            "Build the report (collect totals, draft sections; write the file",
            "Write the file (save it) and email it to the team",
            "Research x; y",
        ] {
            assert!(
                plan_request(bad, &PlannerConfig::default()).is_err(),
                "{bad:?} must fail closed"
            );
        }
        let bounded = PlannerConfig { max_steps: 2, ..Default::default() };
        assert!(plan_request(
            "Research the figures; build the report; verify the totals",
            &bounded
        )
        .is_err());
    }

    #[test]
    fn per_node_budget_and_retry_stamped_on_leaves() {
        let config = PlannerConfig {
            per_node_budget: Some(BudgetLimits { max_calls: Some(3), ..Default::default() }),
            ..Default::default()
        };
        let plan = plan_request(
            "Build the report (collect the totals, draft the sections); verify the totals",
            &config,
        )
        .unwrap();
        for leaf in plan.expanded().unwrap() {
            assert_eq!(
                leaf.policy.budget.as_ref().unwrap().max_calls,
                Some(3),
                "{}",
                leaf.id()
            );
            assert_eq!(leaf.policy.retry.max_retries, 1);
        }
    }

    #[test]
    fn monitor_records_plan_without_request_text() {
        let dir = std::env::temp_dir().join(format!(
            "unified-planner-monitor-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bugs.jsonl");
        let config = PlannerConfig {
            bug_monitor: MonitorSink::handle(BugMonitor::with_path(&path)),
            ..Default::default()
        };
        plan_request("Research the SECRET_MARKER figures; write the report", &config).unwrap();
        assert!(plan_request("hi", &config).is_err());
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("SECRET_MARKER"), "request text leaked:\n{text}");
        let events: Vec<serde_json::Value> = text
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(events.len(), 4, "start+finish, start+error: {text}");
        assert!(events.iter().all(|e| e["operation"] == "plan-request"));
        assert_eq!(events[1]["phase"], "finish");
        assert_eq!(events[3]["phase"], "error");
        assert_eq!(events[3]["cause"]["code"], "PLANNER_REQUEST_TOO_SHORT_CONFIG");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- Wave 16: natural-request structure faults ----

    #[test]
    fn wave16_quoted_separators_are_literal_text() {
        // Before wave 16 the quoted '; then' split the write step
        // into two bogus steps and the quoted '(' opened a group.
        let planned = plan(
            "Research the depot figures; then write the note \"ready; then go (now)\" \
             to the board; finally verify the note text",
        );
        let leaves = planned.expanded().unwrap();
        assert_eq!(leaves.len(), 3, "{}", planned.describe());
        assert!(leaves[1].step.prompt.contains("ready; then go (now)"));
        assert_eq!(planned.subworkflow_count, 0);
        // Back-quoted separators are literal too.
        let backquoted =
            plan("Research the figures; write the marker `a; b` exactly; verify the marker");
        assert_eq!(backquoted.expanded().unwrap().len(), 3);
        // Unterminated quote fails closed, never a guessed plan.
        assert!(plan_request(
            "Research the figures; write the note \"ready to go",
            &PlannerConfig::default()
        )
        .is_err());
    }

    #[test]
    fn wave16_quoted_substeps_and_abbreviations() {
        let planned = plan(
            "Build the closing pack (write the label \"cash, card and credit\", \
             check the totals); verify the pack contents",
        );
        let leaves = planned.expanded().unwrap();
        assert_eq!(leaves.len(), 3, "{}", planned.describe());
        assert!(leaves[0].step.prompt.contains("cash, card and credit"));
        // Abbreviations do not end sentences.
        let abbreviated = plan(
            "Research the prices, e.g. fuel and bread, etc. for March. \
             Then write the summary note. Finally verify the summary totals",
        );
        assert_eq!(
            abbreviated.expanded().unwrap().len(),
            3,
            "{}",
            abbreviated.describe()
        );
    }

    #[test]
    fn wave16_meanwhile_step_numbering_and_ordinals() {
        let planned = plan(
            "Step 1: Research the depot figures; meanwhile compute the checksum; \
             Step 2. Verify the figures against the checksum",
        );
        let leaves = planned.expanded().unwrap();
        let ids: Vec<&str> = leaves.iter().map(|n| n.id()).collect();
        assert_eq!(
            ids,
            vec!["research-depot-figures", "compute-checksum", "verify-figures-against"],
            "{}",
            planned.describe()
        );
        // Meanwhile shares the previous step's dependencies.
        assert!(leaves[1].step.depends_on.is_empty());
        let mut verify_deps = leaves[2].step.depends_on.clone();
        verify_deps.sort();
        assert_eq!(verify_deps, vec!["compute-checksum", "research-depot-figures"]);
        let ordinals = plan(
            "First, research the prices; next, write the price note; \
             afterwards verify the note prices",
        );
        let leaves = ordinals.expanded().unwrap();
        assert_eq!(leaves.len(), 3, "{}", ordinals.describe());
        assert!(leaves[0].id().starts_with("research-prices"));
    }
    fn plan_cmd(args: &[&str]) -> PlanCommandOutput {
        let owned: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        run_plan_command(&owned, MonitorSink::disabled())
    }

    #[test]
    fn wave17_plan_command_text_and_json() {
        let out = plan_cmd(&[
            "Research", "the", "depot", "figures;", "then", "verify", "the", "totals",
        ]);
        assert_eq!(out.exit_code, 0, "{}", out.stderr);
        assert!(out.stdout.contains("2 step(s)"), "{}", out.stdout);
        assert!(out.stdout.contains("research-depot-figures [research]"));
        assert!(out.stdout.contains("deps=[research-depot-figures]"));
        assert!(out.stderr.is_empty());

        let out = plan_cmd(&[
            "--json",
            "--max-steps=4",
            "Research the figures; then verify the totals",
        ]);
        assert_eq!(out.exit_code, 0, "{}", out.stderr);
        let value: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
        assert_eq!(value["expanded_steps"], 2);
        assert_eq!(value["steps"][1]["kind"], "verify");
        assert_eq!(value["steps"][1]["marker"], "VERIFIED");
        assert_eq!(
            value["steps"][1]["depends_on"][0],
            value["steps"][0]["id"]
        );
        assert!(value["request_fingerprint"].as_str().unwrap().len() == 16);
    }

    #[test]
    fn wave17_plan_command_usage_errors_fail_closed() {
        for args in [
            vec![],
            vec!["--bogus", "Research the figures; then verify them"],
            vec!["--max-steps"],
            vec!["--max-steps", "0", "Research figures; then verify them"],
            vec!["--max-steps=999", "Research figures; then verify them"],
            vec!["--retries", "many", "Research figures; then verify them"],
            vec!["--max-substeps", "1", "Research figures; then verify them"],
        ] {
            let out = plan_cmd(&args);
            assert_eq!(out.exit_code, 2, "{args:?} -> {out:?}");
            assert!(out.stdout.is_empty(), "{args:?}");
            assert!(out.stderr.contains("plan --help"), "{args:?} {}", out.stderr);
        }
        let help = plan_cmd(&["--help"]);
        assert_eq!(help.exit_code, 0);
        assert!(help.stdout.contains("Usage: plan"));
    }

    #[test]
    fn wave17_plan_command_unplannable_and_separator() {
        // One word cannot be structured: exit 1, nothing planned.
        let out = plan_cmd(&["hello"]);
        assert_eq!(out.exit_code, 1, "{out:?}");
        assert!(out.stdout.is_empty());
        // After `--`, flag-like words are request text, and the
        // bound flags before it still apply.
        let out = plan_cmd(&[
            "--max-steps",
            "2",
            "--",
            "Research the --json figures; then verify the totals",
        ]);
        assert_eq!(out.exit_code, 0, "{}", out.stderr);
        assert!(out.stdout.contains("2 step(s)"), "{}", out.stdout);
        // The bound is real: 2 steps under --max-steps 1 fails.
        let out = plan_cmd(&[
            "--max-steps=1",
            "Research the figures; then verify the totals",
        ]);
        assert_eq!(out.exit_code, 1, "{out:?}");
    }

}
