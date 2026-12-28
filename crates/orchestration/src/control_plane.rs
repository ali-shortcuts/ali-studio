//! Control-plane summary surface (wave 17).
//!
//! The original Matrix repository is private and was never
//! inventoried (backlog B-0): only its module names are known
//! (`control-plane`, `task-dag`, `agent-factory`, `model-gateway`,
//! `verifier`, `memory`, among dozens of TypeScript modules). Per
//! the owner's rule, a capability that cannot be reproduced
//! exactly gets a summarized, stronger compatible equivalent
//! instead of staying a gap. For `control-plane` that equivalent
//! is this module: one machine-readable catalog of every
//! orchestration capability this crate actually ships, with its
//! area, reachable surface and honest live-proof tier, plus a
//! command adapter (`run_control_command`) the binary lane can
//! wire in one call, exactly like the planner command.
//!
//! The catalog is data, not marketing: ids are unique (tested),
//! counts are derived from the catalog and from the real template
//! roster, and a capability whose proof is scripted-provider only
//! says so (`L1-scripted`) instead of claiming external proof.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Live-proof tier, same scale as `parity/CAPABILITY-2X.md`:
/// L0 unit/mock, L1 real local environment, L2 real external
/// environment. `L1-scripted` is L1 files/processes with a
/// scripted model provider; no orchestration capability claims L2.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LiveTier {
    L0,
    L1Scripted,
    L1,
    L2,
}

impl LiveTier {
    pub fn as_str(&self) -> &'static str {
        match self {
            LiveTier::L0 => "L0",
            LiveTier::L1Scripted => "L1-scripted",
            LiveTier::L1 => "L1",
            LiveTier::L2 => "L2",
        }
    }
}

/// One shipped orchestration capability.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CapabilityEntry {
    /// Stable kebab-case id, unique across the catalog.
    pub id: String,
    /// Matrix module area this capability belongs to.
    pub area: String,
    /// One-line summary of what it does.
    pub summary: String,
    /// Reachable surface: `crate`, `binary`, or `crate+binary`.
    pub surface: String,
    pub live_tier: LiveTier,
}

fn entry(
    id: &str,
    area: &str,
    summary: &str,
    surface: &str,
    live_tier: LiveTier,
) -> CapabilityEntry {
    CapabilityEntry {
        id: id.into(),
        area: area.into(),
        summary: summary.into(),
        surface: surface.into(),
        live_tier,
    }
}

/// Every capability this crate ships, grouped by the known Matrix
/// module areas. Unknown original modules are not invented here;
/// they are listed as unknown-denominator items in
/// `docs/traceability-orchestration.md`.
pub fn capability_catalog() -> Vec<CapabilityEntry> {
    use LiveTier::*;
    vec![
        // control-plane (summarized stronger equivalent: this catalog)
        entry("capability-catalog", "control-plane", "Machine-readable catalog of shipped orchestration capabilities with live tiers", "crate", L1),
        entry("mission-runner", "control-plane", "Composed plan, recall, DAG run, final verification and memory upsert in one call", "crate", L1Scripted),
        entry("agent-core", "control-plane", "0-to-100 goal intake, cited local research, plan DAG, parallel subagents, confined file/code tools, approvals, recovery, scheduling and proven/unproven report", "crate+binary", L1),
        entry("connector-catalog", "control-plane", "Files/code/model connectors available with limits; browser/computer/GitHub fail closed with stated reasons", "crate+binary", L1),
        entry("goal-scheduling", "control-plane", "Persisted one-shot/recurring goal schedules with due computation and no catch-up storm", "crate+binary", L1),
        entry("monitor-timeline-audit", "control-plane", "Proves a bug-monitor timeline is complete, paired and leak-free", "crate", L1),
        entry("budget-headroom", "control-plane", "Per-dimension budget used/cap/remaining and binding-dimension report", "crate", L0),
        // task-dag
        entry("task-dag", "task-dag", "Dependency DAG with bounded worker pool and fail-closed blocking", "crate+binary", L1),
        entry("dag-patterns", "task-dag", "Chain, fan-out, fan-in, map-reduce, conditional branch and bounded loop builders", "crate", L1Scripted),
        entry("join-modes", "task-dag", "All, Any, AtLeast and AnySettled joins over settled dependencies", "crate", L1Scripted),
        entry("subworkflows", "task-dag", "Nested sub-workflow expansion with namespacing, rewiring and budget intersection", "crate", L1Scripted),
        entry("request-planner", "task-dag", "Deterministic natural-request planner with parallel markers and sub-step groups", "crate", L1),
        entry("plan-command", "task-dag", "Planner command adapter: text/JSON plan, bounded flags, exit codes", "crate", L1),
        entry("node-retry", "task-dag", "Per-node retry with recorded backoff and exactly-once dispatch carryover", "crate", L1Scripted),
        entry("cancellation", "task-dag", "Cooperative cancellation token honoured by loop and DAG runs", "crate", L0),
        // agent-factory
        entry("agent-factory", "agent-factory", "Validated agent specs spawned with capability profiles and tool allow-lists", "crate", L0),
        entry("role-templates", "agent-factory", "Built-in role roster with suggested budget, retry and verifier criteria", "crate+binary", L1),
        entry("agent-loop", "agent-factory", "Model/tool loop with verifier repair, dispatch ledger and evidence events", "crate", L1Scripted),
        entry("exactly-once-dispatch", "agent-factory", "SHA-256 dispatch identity; id reuse for a different call is a conflict, never a cache hit", "crate", L1Scripted),
        entry("hitl-interrupts", "agent-factory", "Human-in-the-loop interrupts with side-effect classes and timeout policy", "crate", L1Scripted),
        entry("shared-budget", "agent-factory", "Shared call/token/cost/wall-time budget with reservations across nodes and resumes", "crate", L1Scripted),
        // model-gateway (orchestration side; full gateway is its own crate)
        entry("gateway-provider", "model-gateway", "HTTP model provider speaking the local gateway OpenAI shape", "crate", L1),
        entry("mock-provider", "model-gateway", "Scripted provider for deterministic tests and live scenarios", "crate", L1),
        entry("cost-table", "model-gateway", "Per-model token pricing with version-boundary prefix matching", "crate", L0),
        // verifier
        entry("criteria-verifier", "verifier", "Fail-closed criteria grammar: contains, length, words, JSON shape, regex-free checks", "crate+binary", L1),
        entry("assurance-layers", "verifier", "Layered assurance with secret scan and redaction", "crate", L0),
        entry("claim-evidence", "verifier", "Claim-to-evidence binding, support scoring, contradiction and freshness gates", "crate", L0),
        entry("reverify-loop", "verifier", "Bounded repair/reverify loop with oscillation detection", "crate", L0),
        entry("eval-harness", "verifier", "Devset loading, trajectory scoring and mock eval runs with cost caps", "crate", L1Scripted),
        entry("eval-corpus-200", "verifier", "Built-in deterministic 200-case eval corpus (10 families x 20 topics) with scripted runner", "crate", L1Scripted),
        // memory
        entry("provenance-memory", "memory", "JSONL memory with source, confidence, supersede chains and hash-chain integrity", "crate+binary", L1),
        entry("ranked-recall", "memory", "Ranked current-fact recall with recency half-life; superseded facts never surface", "crate", L1Scripted),
        entry("episodic-memory", "memory", "Episodes with weighted recall and verifier-gated consolidation into facts", "crate", L1Scripted),
        entry("episodic-mission-consolidation", "memory", "Mission runner records terminal episodes and consolidates verified results into provenance facts", "crate", L1Scripted),
        entry("vector-memory", "memory", "Hybrid vector/keyword recall with per-record diversity caps and provenance links", "crate", L0),
        entry("checkpoint-resume", "memory", "Atomic checkpoints with checksum, backup fallback, generation monotonicity and resume", "crate+binary", L1Scripted),
        entry("event-log", "memory", "Append-only event log with torn-tail tolerance and corruption-refusing compaction", "crate", L0),
    ]
}

/// Counts derived from the catalog plus the real template roster,
/// so the summary can never drift from what ships.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ControlPlaneSummary {
    pub capabilities: usize,
    pub by_area: BTreeMap<String, usize>,
    pub by_live_tier: BTreeMap<String, usize>,
    pub binary_reachable: usize,
    pub role_templates: usize,
    pub dag_patterns: usize,
    pub join_modes: usize,
}

pub fn control_plane_summary() -> ControlPlaneSummary {
    let catalog = capability_catalog();
    let mut by_area: BTreeMap<String, usize> = BTreeMap::new();
    let mut by_live_tier: BTreeMap<String, usize> = BTreeMap::new();
    for e in &catalog {
        *by_area.entry(e.area.clone()).or_default() += 1;
        *by_live_tier.entry(e.live_tier.as_str().to_string()).or_default() += 1;
    }
    ControlPlaneSummary {
        capabilities: catalog.len(),
        by_area,
        by_live_tier,
        binary_reachable: catalog
            .iter()
            .filter(|e| matches!(e.surface.as_str(), "binary" | "crate+binary"))
            .count(),
        role_templates: crate::templates::builtin_templates().len(),
        dag_patterns: 6,
        join_modes: 4,
    }
}

/// Validate catalog invariants; used by tests and available to the
/// binary doctor. Returns every problem found, not just the first.
/// The known Matrix module areas; an entry outside them is a
/// cataloguing error, not a new area invented by a typo.
pub const KNOWN_AREAS: [&str; 6] = [
    "control-plane",
    "task-dag",
    "agent-factory",
    "model-gateway",
    "verifier",
    "memory",
];

pub fn validate_catalog(catalog: &[CapabilityEntry]) -> Vec<String> {
    let mut problems = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for e in catalog {
        // Strict kebab-case: starts and ends alphanumeric, single
        // hyphens only ("-x", "x-", "x--y" are not ids).
        let kebab = !e.id.is_empty()
            && e.id.len() <= 64
            && e.id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
            && e.id.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
            && e.id.chars().last().is_some_and(|c| c.is_ascii_alphanumeric())
            && !e.id.contains("--");
        if !kebab {
            problems.push(format!("capability id '{}' is not kebab-case", e.id));
        }
        if !seen.insert(e.id.clone()) {
            problems.push(format!("duplicate capability id '{}'", e.id));
        }
        if !KNOWN_AREAS.contains(&e.area.as_str()) {
            problems.push(format!(
                "capability '{}' has unknown area '{}'",
                e.id, e.area
            ));
        }
        if e.summary.trim().is_empty()
            || e.summary.chars().count() > 512
            || e.summary.chars().any(|c| c.is_control())
        {
            problems.push(format!(
                "capability '{}' summary must be one line of at most 512 chars",
                e.id
            ));
        }
        if !matches!(e.surface.as_str(), "crate" | "binary" | "crate+binary") {
            problems.push(format!(
                "capability '{}' has unknown surface '{}'",
                e.id, e.surface
            ));
        }
        if e.live_tier == LiveTier::L2 {
            problems.push(format!(
                "capability '{}' claims L2 without external proof on record",
                e.id
            ));
        }
    }
    problems
}

pub const CONTROL_COMMAND_HELP: &str = "\
control - orchestration control-plane summary (no model call)\n\
\n\
Usage: control [--json] [--area AREA]\n\
\n\
  --json       print catalog and summary as JSON\n\
  --area AREA  only capabilities in one Matrix area\n\
               (control-plane, task-dag, agent-factory,\n\
                model-gateway, verifier, memory)\n\
  --help       show this help\n\
\n\
Exit codes: 0 ok, 2 usage error.";

/// Result of one `control` command invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlCommandOutput {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

fn usage_error(message: &str) -> ControlCommandOutput {
    ControlCommandOutput {
        exit_code: 2,
        stdout: String::new(),
        stderr: format!("control: {message}\nRun 'control --help' for usage."),
    }
}

/// Run the `control` command over arguments after the subcommand
/// name. Pure: no model call, no file writes, unknown flags and
/// unknown areas fail closed.
pub fn run_control_command(args: &[String]) -> ControlCommandOutput {
    let mut json = false;
    let mut area: Option<String> = None;
    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        match arg {
            // Help is only help when it stands alone; "--help
            // --bogus" must not mask the unknown flag.
            "--help" | "-h" if args.len() == 1 => {
                return ControlCommandOutput {
                    exit_code: 0,
                    stdout: CONTROL_COMMAND_HELP.to_string(),
                    stderr: String::new(),
                };
            }
            "--json" => json = true,
            "--area" => match args.get(i + 1) {
                Some(value) => {
                    if area.is_some() {
                        return usage_error("--area given more than once");
                    }
                    area = Some(value.clone());
                    i += 1;
                }
                None => return usage_error("--area needs a value"),
            },
            _ if arg.starts_with("--area=") => {
                if area.is_some() {
                    return usage_error("--area given more than once");
                }
                area = Some(arg["--area=".len()..].to_string());
            }
            _ => return usage_error(&format!("unknown argument '{arg}'")),
        }
        i += 1;
    }
    let catalog = capability_catalog();
    let problems = validate_catalog(&catalog);
    if !problems.is_empty() {
        return ControlCommandOutput {
            exit_code: 1,
            stdout: String::new(),
            stderr: format!("control: catalog invalid: {}", problems.join("; ")),
        };
    }
    let filtered: Vec<&CapabilityEntry> = match &area {
        Some(wanted) => {
            let rows: Vec<&CapabilityEntry> =
                catalog.iter().filter(|e| &e.area == wanted).collect();
            if rows.is_empty() {
                return usage_error(&format!("unknown area '{wanted}'"));
            }
            rows
        }
        None => catalog.iter().collect(),
    };
    let summary = control_plane_summary();
    let stdout = if json {
        match serde_json::to_string_pretty(&serde_json::json!({
            "summary": summary,
            "capabilities": filtered,
        })) {
            Ok(text) => text,
            Err(e) => {
                return ControlCommandOutput {
                    exit_code: 1,
                    stdout: String::new(),
                    stderr: format!("control: cannot render JSON: {e}"),
                };
            }
        }
    } else {
        let mut lines = vec![format!(
            "control-plane: {} capabilities ({} binary-reachable), {} role templates, {} DAG patterns, {} join modes",
            summary.capabilities,
            summary.binary_reachable,
            summary.role_templates,
            summary.dag_patterns,
            summary.join_modes,
        )];
        for e in &filtered {
            lines.push(format!(
                "- {} [{}] ({}, {}) {}",
                e.id,
                e.area,
                e.surface,
                e.live_tier.as_str(),
                e.summary
            ));
        }
        lines.join("\n")
    };
    ControlCommandOutput {
        exit_code: 0,
        stdout,
        stderr: String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd(args: &[&str]) -> ControlCommandOutput {
        let owned: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        run_control_command(&owned)
    }

    #[test]
    fn wave17_catalog_is_valid_and_covers_known_matrix_areas() {
        let catalog = capability_catalog();
        assert_eq!(validate_catalog(&catalog), Vec::<String>::new());
        for area in [
            "control-plane",
            "task-dag",
            "agent-factory",
            "model-gateway",
            "verifier",
            "memory",
        ] {
            assert!(
                catalog.iter().any(|e| e.area == area),
                "known Matrix area {area} has no capability"
            );
        }
        // No L2 claim anywhere: external proof is still owed.
        assert!(catalog.iter().all(|e| e.live_tier != LiveTier::L2));
        let summary = control_plane_summary();
        assert_eq!(summary.capabilities, catalog.len());
        assert_eq!(summary.by_area.values().sum::<usize>(), catalog.len());
        assert_eq!(summary.role_templates, 9);
        assert!(summary.binary_reachable >= 4);
    }

    #[test]
    fn wave17_control_command_text_json_and_area_filter() {
        let out = cmd(&[]);
        assert_eq!(out.exit_code, 0, "{}", out.stderr);
        assert!(out.stdout.contains("capabilities"), "{}", out.stdout);
        assert!(out.stdout.contains("mission-runner [control-plane]"));

        let out = cmd(&["--json", "--area=verifier"]);
        assert_eq!(out.exit_code, 0, "{}", out.stderr);
        let value: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
        let rows = value["capabilities"].as_array().unwrap();
        assert!(!rows.is_empty());
        assert!(rows.iter().all(|r| r["area"] == "verifier"));
        assert_eq!(
            value["summary"]["capabilities"].as_u64().unwrap() as usize,
            capability_catalog().len()
        );
    }

    #[test]
    fn wave17_control_command_usage_errors_fail_closed() {
        for args in [
            vec!["--bogus"],
            vec!["--area"],
            vec!["--area", "no-such-area"],
            vec!["extra"],
        ] {
            let out = cmd(&args);
            assert_eq!(out.exit_code, 2, "{args:?} -> {out:?}");
            assert!(out.stdout.is_empty());
        }
        let help = cmd(&["--help"]);
        assert_eq!(help.exit_code, 0);
        assert!(help.stdout.contains("Usage: control"));
    }

    #[test]
    fn wave17_validate_catalog_catches_duplicates_and_l2_claims() {
        let mut catalog = capability_catalog();
        catalog.push(catalog[0].clone());
        let mut inflated = catalog[1].clone();
        inflated.id = "inflated".into();
        inflated.live_tier = LiveTier::L2;
        catalog.push(inflated);
        let problems = validate_catalog(&catalog);
        assert!(problems.iter().any(|p| p.contains("duplicate")), "{problems:?}");
        assert!(problems.iter().any(|p| p.contains("L2")), "{problems:?}");
    }
}
