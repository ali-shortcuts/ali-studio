//! Wave 20 lane G: Matrix 2,314-skill inventory coverage with
//! executable equivalents.
//!
//! Provenance: ids are the Appendix A rows of
//! `docs/inventory-matrix.md`, inventoried read-only from private
//! `ali-shortcuts/matrix` at commit
//! `bbd5e8538d9c8202d81c2d3f31a25623b331681b` ("registry 2314").
//! No Matrix code/content was copied; only the directory ids.
//!
//! Honesty contract (Ali's summarized-better-equivalent rule):
//! every Matrix id gets exactly one coverage row. A row is
//! - `StrongToken`: a native, tested, executable Ali Studio skill
//!   shares >=2 meaningful name tokens (or the exact leaf) with it;
//! - `DomainEquivalent`: no strong token match, so the row maps to
//!   the domain's native executable procedure skill (planner /
//!   verifier / data / media / security core) owned by a named
//!   specialist from the wave-19 roster. This is a category-level
//!   executable equivalent, NOT a claim that niche upstream content
//!   (e.g. a specific Spring/Terraform recipe) was ported;
//! - `ManualProposed`: the 4 `skills/proposed/*` specs Matrix itself
//!   left pending owner confirmation; they refuse execution.
//!
//! Ali's dropped-by-design rule (wave 20): original parts that are
//! incompatible, meaningless or harmful in the unified tool are
//! dropped entirely and replaced by a compatible stronger
//! equivalent; they are documented `dropped_by_design`, never a
//! deletion blocker. Concretely here: (a) the 4 unconfirmed
//! proposed specs are dropped, replaced by the planner/tool-router
//! procedure; (b) niche upstream recipe content inside intake
//! skills is dropped, replaced by the domain procedure + specialist
//! + native executable core; (c) any external publish/send/deploy
//! behaviour is dropped from the core, replaced by approval-gated
//! host sections. `disposition`/`dropped_reason` record this per row.
//! `execute_equivalent` really runs the resolved native skill (on
//! caller input merged over its tested example) and returns an
//! envelope naming both ids, so coverage is executable, not a table
//! of intentions. Manifest / permission / lifecycle fields restore
//! the Matrix skill-system contract the inventory marked partial:
//! kind, permissions, registered/active/disabled/
//! specification_pending status, enable/disable, fail-closed
//! validation. External publish/send is never a granted permission;
//! it is recorded as approval-required.

use crate::{Registry, SkillError};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashSet};

pub const MATRIX_SKILL_IDS: &str = include_str!("../data/matrix-skill-ids.txt");
pub const MATRIX_SOURCE_COMMIT: &str = "bbd5e8538d9c8202d81c2d3f31a25623b331681b";
pub const MATRIX_SKILL_COUNT: usize = 2314;

pub fn matrix_skill_ids() -> Vec<&'static str> {
    MATRIX_SKILL_IDS
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillStatus {
    Registered,
    Active,
    Disabled,
    SpecificationPending,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoverageClass {
    StrongToken,
    DomainEquivalent,
    ManualProposed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MatrixManifest {
    pub matrix_id: String,
    /// Matrix manifest kind vocabulary.
    pub kind: String,
    pub domain: String,
    /// Wave-19 specialist roster id that owns this equivalent.
    pub specialist: String,
    pub permissions: Vec<String>,
    /// Actions that additionally need explicit user approval.
    pub approval_required: Vec<String>,
    pub status: SkillStatus,
    pub coverage: CoverageClass,
    /// Resolved native Ali Studio skill id (None only for manual).
    pub equivalent_id: Option<String>,
    pub token_score: usize,
    /// "equivalent" or "dropped_by_design" (Ali wave-20 rule:
    /// dropped parts are documented, never deletion blockers).
    pub disposition: String,
    pub dropped_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CoverageReport {
    pub total: usize,
    pub unique: usize,
    pub unmapped: usize,
    pub strong_token: usize,
    pub domain_equivalent: usize,
    pub manual_proposed: usize,
    pub dropped_by_design: usize,
    pub executable_equivalents: usize,
    pub by_source_prefix: BTreeMap<String, usize>,
    pub by_domain: BTreeMap<String, usize>,
    pub by_specialist: BTreeMap<String, usize>,
    pub distinct_equivalents: usize,
    pub source_commit: String,
}

fn tokens(text: &str) -> BTreeSet<String> {
    const STOP: &[&str] = &[
        "skills", "intake", "sagargupta", "scientific", "marketingskills", "the", "and", "for",
        "with", "using", "use", "a", "an", "to", "of", "in", "on", "pro", "max", "ai",
    ];
    text.to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| t.len() >= 3 && !STOP.contains(t))
        .map(str::to_string)
        .collect()
}

/// (domain, specialist, kind, fallback native skill, permissions)
fn classify(id: &str) -> (&'static str, &'static str, &'static str, &'static str, &'static [&'static str]) {
    let s = id.to_lowercase();
    let has = |ws: &[&str]| ws.iter().any(|w| s.contains(w));
    if s.starts_with("skills/proposed/") {
        return ("proposed", "planner", "planner", "agent.behavior.planner", &["repo.read"]);
    }
    if has(&["lean", "mathlib", "formal-proof", "proof", "theorem", "mathematics", "axiom"]) {
        return ("formal-math", "verifier", "math", "math.expression", &["repo.read", "shell.test"]);
    }
    if has(&["security", "secret", "vulnerab", "audit-prep", "soc2", "compliance", "insecure", "threat", "pentest", "auth", "oauth", "crypto", "license-check", "dependency-audit"]) {
        return ("security", "security", "reviewer", "text.mask-sensitive", &["repo.read"]);
    }
    if has(&["telegram"]) {
        return ("telegram", "telegram", "context", "telegram.status", &["repo.read"]);
    }
    if has(&["video", "vfx", "animation", "gif", "media", "audio", "voice", "subtitle", "caption", "music", "image", "photo", "thumbnail", "livestream", "live-stream", "podcast", "blender", "threejs", "motion", "genre"]) {
        return ("media", "media", "context", "pipeline.qc-checklist", &["repo.read", "docs.write"]);
    }
    if has(&["design", "ui-ux", "ux", "brand", "theme", "css", "react", "frontend", "hallmark", "layout", "icon", "logo", "color"]) {
        return ("design-frontend", "designer", "coder", "color.contrast-ratio", &["repo.read", "repo.write"]);
    }
    if has(&["marketing", "seo", "ads", "campaign", "growth", "sales", "offer", "pricing", "conversion", "social-media", "email-marketing", "copywriting", "landing"]) {
        return ("marketing", "writer", "context", "pipeline.publish-metadata", &["docs.write"]);
    }
    if has(&["terraform", "kubernetes", "docker", "deploy", "vercel", "aws", "azure", "gcp", "cloud", "devops", "ci-cd", "pipeline", "observability", "otel", "monitoring", "infra", "firebase", "migration", "migrate", "integration", "performance", "redis"]) {
        return ("devops-cloud", "gateway", "devops", "core.config-validate", &["repo.read", "shell.build"]);
    }
    if has(&["test", "benchmark", "quality", "acceptance", "verification", "evidence", "eval", "lint", "review", "debug", "diagnos"]) {
        return ("quality-verification", "tester", "reviewer", "orchestration.verify-criteria", &["repo.read", "shell.test"]);
    }
    if has(&["orchestration", "subagent", "swarm", "planner", "planning", "plan-", "agent", "hundred", "dag", "cost-estimator", "risk-assessor", "merge-planner", "context-packer", "autopilot", "dispatching", "brainstorm", "pre-mortem", "five-whys", "decide", "reflect"]) {
        return ("orchestration", "planner", "planner", "orchestration.critical-path", &["repo.read"]);
    }
    if has(&["data", "sql", "database", "analytics", "statistics", "machine-learning", "finetun", "model-training", "dataset", "csv", "chart", "report", "portfolio", "finance", "trading", "stock", "invoice", "accounting"]) {
        return ("data-finance", "data", "researcher", "data.csv-stats", &["repo.read", "docs.write"]);
    }
    if has(&["scientific", "biology", "chemistry", "physics", "genom", "protein", "medical", "health", "clinical", "research", "crawl", "search", "news"]) {
        return ("research-science", "researcher", "researcher", "text.keywords", &["repo.read"]);
    }
    if has(&["writing", "docs", "documentation", "changelog", "readme", "naming", "internal-comms", "summar", "translation", "language"]) {
        return ("writing-docs", "writer", "context", "text.summarize", &["docs.write"]);
    }
    if has(&["memory", "recall", "memorise", "forget", "context-usage", "consolidator"]) {
        return ("memory-context", "analyst", "context", "orchestration.memory-rank", &["repo.read"]);
    }
    if has(&["repo", "git", "code", "refactor", "implement", "build-fix", "patterns", "architect", "api", "sdk", "framework", "spring", "golang", "python", "java", "rust", "typescript", "javascript", "dotnet", "node", "quarkus", "micronaut", "engineering", "development", "mcp", "workflow", "automation", "project", "app-", "-app", "dbt"]) {
        return ("code-repo", "coder", "coder", "code.line-stats", &["repo.read", "repo.write", "shell.test"]);
    }
    if has(&["release", "integrator", "finishing", "worktree", "ops/", "checklist"]) {
        return ("release-ops", "scheduler", "devops", "pipeline.qc-checklist", &["repo.read", "shell.build"]);
    }
    if has(&["scanner", "scan", "network", "host", "port"]) {
        return ("scanner-network", "scanner", "devops", "scanner.port-service", &["repo.read"]);
    }
    ("general-procedure", "analyst", "researcher", "agent.behavior.tool-router", &["repo.read"])
}

fn source_prefix(id: &str) -> String {
    let parts: Vec<&str> = id.split('/').collect();
    if parts.len() >= 3 && parts[1] == "intake" {
        parts[..3].join("/")
    } else if parts.len() >= 2 {
        parts[..2].join("/")
    } else {
        id.to_string()
    }
}

struct DescriptorIndex {
    entries: Vec<String>,
    by_token: std::collections::HashMap<String, Vec<usize>>,
}
fn descriptor_index(registry: &Registry) -> DescriptorIndex {
    let mut entries = Vec::new();
    let mut by_token: std::collections::HashMap<String, Vec<usize>> = Default::default();
    for s in registry.skills() {
        let d = s.descriptor();
        if !d.execution.is_native() || !d.tested || !s.executable() { continue; }
        let idx = entries.len();
        for tok in tokens(&format!("{} {} {} {}", d.id, d.name, d.category, d.tags.join(" "))) {
            by_token.entry(tok).or_default().push(idx);
        }
        entries.push(d.id.clone());
    }
    DescriptorIndex { entries, by_token }
}

/// Resolve one Matrix id against the native registry.
pub fn resolve(registry: &Registry, matrix_id: &str) -> Option<MatrixManifest> {
    use std::cell::RefCell;
    thread_local! {
        static CACHE: RefCell<Option<((u64, usize), DescriptorIndex)>> =
            const { RefCell::new(None) };
    }
    // Keyed on the registry's process-unique instance id + length,
    // never its address: a dropped registry and a new one allocated
    // at the same address with the same length must not reuse the
    // old index and resolve to the wrong skills.
    let key = registry.cache_key();
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        let stale = !matches!(&*c, Some((fingerprint, _)) if *fingerprint == key);
        if stale { *c = Some((key, descriptor_index(registry))); }
        resolve_indexed(matrix_id, &c.as_ref().unwrap().1)
    })
}

fn resolve_indexed(matrix_id: &str, index: &DescriptorIndex) -> Option<MatrixManifest> {
    if !matrix_skill_ids().contains(&matrix_id) {
        return None;
    }
    let (domain, specialist, kind, fallback, perms) = classify(matrix_id);
    if domain == "proposed" {
        return Some(MatrixManifest {
            matrix_id: matrix_id.into(), kind: kind.into(), domain: domain.into(),
            specialist: specialist.into(), permissions: perms.iter().map(|s| s.to_string()).collect(),
            approval_required: vec!["owner-confirmation".into()],
            status: SkillStatus::SpecificationPending,
            coverage: CoverageClass::ManualProposed, equivalent_id: None, token_score: 0,
            disposition: "dropped_by_design".into(),
            dropped_reason: Some("unconfirmed proposed spec in Matrix; dropped entirely,                 replaced by planner/tool-router procedure; not a deletion blocker".into()),
        });
    }
    let want = tokens(matrix_id);
    let leaf = matrix_id.rsplit('/').next().unwrap_or("");
    let mut scores: std::collections::HashMap<usize, usize> = Default::default();
    for tok in &want {
        if let Some(idxs) = index.by_token.get(tok) {
            for &i in idxs { *scores.entry(i).or_insert(0) += 1; }
        }
    }
    // Deterministic winner: highest score, ties broken by earliest
    // registration. Iterating the scores HashMap with a strict `>`
    // made tie winners depend on hash iteration order, so the same
    // Matrix id could resolve to different skills between runs.
    let mut best: Option<(usize, usize, String)> = None;
    for (i, mut score) in scores {
        let native_id = &index.entries[i];
        if leaf.len() >= 4 && native_id.replace('.', "-").contains(leaf) { score += 2; }
        let better = match &best {
            None => score >= 2,
            Some((best_score, best_i, _)) => {
                score > *best_score || (score == *best_score && i < *best_i)
            }
        };
        if better {
            best = Some((score, i, native_id.clone()));
        }
    }
    let best = best.map(|(score, _, id)| (score, id));
    let (coverage, equivalent_id, token_score) = match best {
        Some((score, id)) => (CoverageClass::StrongToken, Some(id), score),
        None => (CoverageClass::DomainEquivalent, Some(fallback.to_string()), 0),
    };
    let mut approval_required = Vec::new();
    if matches!(domain, "devops-cloud" | "release-ops") {
        approval_required.push("external-deploy".into());
    }
    if matches!(domain, "marketing" | "telegram" | "media") {
        approval_required.push("publish-send".into());
    }
    Some(MatrixManifest {
        matrix_id: matrix_id.into(), kind: kind.into(), domain: domain.into(),
        specialist: specialist.into(), permissions: perms.iter().map(|s| s.to_string()).collect(),
        approval_required, status: SkillStatus::Active, coverage, equivalent_id, token_score,
        disposition: "equivalent".into(),
        dropped_reason: if coverage == CoverageClass::DomainEquivalent {
            Some("niche upstream recipe content dropped by design; replaced by domain                   procedure + specialist + native executable core".into())
        } else { None },
    })
}

pub fn coverage_report(registry: &Registry) -> CoverageReport {
    let ids = matrix_skill_ids();
    let mut r = CoverageReport {
        total: ids.len(),
        unique: ids.iter().collect::<HashSet<_>>().len(),
        source_commit: MATRIX_SOURCE_COMMIT.into(),
        ..Default::default()
    };
    let mut equivalents = HashSet::new();
    let index = descriptor_index(registry);
    for id in &ids {
        *r.by_source_prefix.entry(source_prefix(id)).or_insert(0) += 1;
        match resolve_indexed(id, &index) {
            None => r.unmapped += 1,
            Some(m) => {
                *r.by_domain.entry(m.domain.clone()).or_insert(0) += 1;
                *r.by_specialist.entry(m.specialist.clone()).or_insert(0) += 1;
                if m.disposition == "dropped_by_design" { r.dropped_by_design += 1; }
                match m.coverage {
                    CoverageClass::StrongToken => r.strong_token += 1,
                    CoverageClass::DomainEquivalent => r.domain_equivalent += 1,
                    CoverageClass::ManualProposed => r.manual_proposed += 1,
                }
                if let Some(eq) = &m.equivalent_id {
                    equivalents.insert(eq.clone());
                    let ok = registry.get(eq).map(|s| {
                        s.executable() && s.descriptor().tested && s.descriptor().execution.is_native()
                    }).unwrap_or(false);
                    if ok { r.executable_equivalents += 1; } else { r.unmapped += 1; }
                }
            }
        }
    }
    r.distinct_equivalents = equivalents.len();
    r
}

/// Fail-closed manifest validation (Matrix registry.yaml role).
pub fn validate_manifest(m: &MatrixManifest) -> Vec<String> {
    let mut problems = Vec::new();
    if !matrix_skill_ids().contains(&m.matrix_id.as_str()) {
        problems.push(format!("unknown matrix id {}", m.matrix_id));
    }
    if !["planner", "coder", "reviewer", "researcher", "math", "devops", "context"].contains(&m.kind.as_str()) {
        problems.push(format!("invalid kind {}", m.kind));
    }
    for p in &m.permissions {
        if !["repo.read", "repo.write", "shell.test", "shell.build", "docs.write"].contains(&p.as_str()) {
            problems.push(format!("ungranted permission {p}"));
        }
    }
    if m.coverage != CoverageClass::ManualProposed && m.equivalent_id.is_none() {
        problems.push("active row without equivalent".into());
    }
    if m.status == SkillStatus::SpecificationPending && m.coverage != CoverageClass::ManualProposed {
        problems.push("pending spec must be manual".into());
    }
    problems
}

/// Enable/disable lifecycle over the coverage rows.
#[derive(Debug, Default)]
pub struct CoverageGate {
    disabled: BTreeSet<String>,
}
impl CoverageGate {
    pub fn disable(&mut self, matrix_id: &str) { self.disabled.insert(matrix_id.into()); }
    pub fn enable(&mut self, matrix_id: &str) { self.disabled.remove(matrix_id); }
    pub fn is_disabled(&self, matrix_id: &str) -> bool { self.disabled.contains(matrix_id) }
    pub fn status_of(&self, m: &MatrixManifest) -> SkillStatus {
        if self.is_disabled(&m.matrix_id) { SkillStatus::Disabled } else { m.status }
    }
}

/// Execute the equivalent native skill; envelope names both ids and
/// the honest coverage class. Caller input merges over the native
/// skill's tested example so required ports are always satisfied.
pub fn execute_equivalent(
    registry: &Registry,
    gate: &CoverageGate,
    matrix_id: &str,
    input: &Value,
) -> Result<Value, SkillError> {
    let m = resolve(registry, matrix_id)
        .ok_or_else(|| SkillError::new("unknown_matrix_skill", format!("no Matrix skill '{matrix_id}'")))?;
    if gate.is_disabled(matrix_id) {
        return Err(SkillError::new("skill_disabled", format!("Matrix skill '{matrix_id}' is disabled")));
    }
    let problems = validate_manifest(&m);
    if !problems.is_empty() {
        return Err(SkillError::new("invalid_manifest", problems.join("; ")));
    }
    let Some(eq) = &m.equivalent_id else {
        return Err(SkillError::new(
            "specification_pending",
            format!("'{matrix_id}' is a proposed spec awaiting owner confirmation; not executable"),
        ));
    };
    let skill = registry.get(eq)
        .ok_or_else(|| SkillError::new("equivalent_missing", format!("equivalent '{eq}' not in registry")))?;
    // A non-object caller input must refuse, not silently run the
    // example input as if the caller's data had been used.
    let Some(src) = input.as_object() else {
        return Err(SkillError::invalid_input(
            "execute_equivalent input must be a JSON object keyed by port name",
        ));
    };
    let mut merged = skill.descriptor().example_input.clone().unwrap_or_else(|| json!({}));
    if !merged.is_object() {
        merged = json!({});
    }
    if let Some(dst) = merged.as_object_mut() {
        for (k, v) in src { dst.insert(k.clone(), v.clone()); }
    }
    let output = registry.call(eq, &merged)?;
    Ok(json!({
        "matrix_id": m.matrix_id, "equivalent_id": eq, "coverage": m.coverage,
        "domain": m.domain, "specialist": m.specialist, "kind": m.kind,
        "permissions": m.permissions, "approval_required": m.approval_required,
        "status": "active", "output": output,
    }))
}
