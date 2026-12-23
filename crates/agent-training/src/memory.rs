//! Memory of successful runs -> reusable skill distillation.
//!
//! A run that passed verification is recorded; when the same
//! section+skill pattern succeeds `PROMOTE_AFTER` times, it is distilled
//! into a reusable skill card that can join the retrieval set. Failed or
//! unverified runs are never promoted. Store is one JSON file, atomic
//! replace, no secrets (callers must pass redacted summaries).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const PROMOTE_AFTER: usize = 3;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RunRecord {
    pub section: String,
    pub request_summary: String,
    pub skills: Vec<String>,
    pub tools: Vec<String>,
    pub plan: Vec<String>,
    pub verification: String,
    pub verified: bool,
    pub evidence: String,
    /// Run reward in [-1, 1] (wave 12). Defaults to 0 so wave-11
    /// store files still load.
    #[serde(default)]
    pub reward: f64,
    /// Section the agent actually routed to, when known. A verified
    /// failure with predicted != section becomes an error-driven
    /// training candidate; without a true label nothing is invented.
    #[serde(default)]
    pub predicted_section: Option<String>,
    /// Wave-13 multi-step trajectory: ordered step outcomes with
    /// per-step reward, for credit assignment. Defaults empty so
    /// older store files still load.
    #[serde(default)]
    pub steps: Vec<StepRecord>,
}

/// One step of a recorded run trajectory (wave 13).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StepRecord {
    pub section: String,
    pub success: bool,
    pub reward: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DistilledSkill {
    pub id: String,
    pub section: String,
    pub skills: Vec<String>,
    pub tools: Vec<String>,
    pub plan: Vec<String>,
    pub verification: String,
    pub successes: usize,
    pub example_requests: Vec<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct SkillStore {
    pub runs: Vec<RunRecord>,
    #[serde(skip)]
    path: Option<PathBuf>,
}

impl SkillStore {
    pub fn new() -> Self { Self::default() }
    pub fn with_path(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let mut store = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str::<SkillStore>(&t).ok())
            .unwrap_or_default();
        store.path = Some(path);
        store
    }
    /// Record a run. Only verified runs count toward distillation.
    /// Returns Err on empty section/verification (fail-closed).
    pub fn record(&mut self, run: RunRecord) -> Result<(), String> {
        if run.section.trim().is_empty() { return Err("run section is empty".into()); }
        if run.verified && run.verification.trim().is_empty() {
            return Err("verified run needs a verification statement".into());
        }
        if run.verified && run.evidence.trim().is_empty() {
            return Err("verified run needs evidence".into());
        }
        if !(-1.0..=1.0).contains(&run.reward) {
            return Err("reward must be in [-1, 1]".into());
        }
        if run.steps.iter().any(|s| !(-1.0..=1.0).contains(&s.reward) || s.section.trim().is_empty()) {
            return Err("step reward must be in [-1, 1] with a section".into());
        }
        self.runs.push(run);
        self.persist()
    }
    fn persist(&self) -> Result<(), String> {
        if let Some(path) = &self.path {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let tmp = path.with_extension("json.tmp");
            std::fs::write(&tmp, serde_json::to_string_pretty(self).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
            std::fs::rename(&tmp, path).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
    /// Distill patterns whose reward-weighted verified successes
    /// reach PROMOTE_AFTER (wave 12; see promotion_weight).
    /// Unverified runs and failures never count toward promotion.
    pub fn distilled(&self) -> Vec<DistilledSkill> {
        let mut groups: BTreeMap<String, Vec<&RunRecord>> = BTreeMap::new();
        for r in self.runs.iter().filter(|r| r.verified) {
            let key = format!("{}|{}", r.section, r.skills.join(","));
            groups.entry(key).or_default().push(r);
        }
        let mut out = Vec::new();
        for (key, runs) in groups {
            if promotion_weight(&runs) >= PROMOTE_AFTER as f64 {
                let first = runs[0];
                out.push(DistilledSkill {
                    id: format!("distilled-{}", key.replace(['|', ',', '.'], "-")),
                    section: first.section.clone(),
                    skills: first.skills.clone(),
                    tools: first.tools.clone(),
                    plan: first.plan.clone(),
                    verification: first.verification.clone(),
                    successes: runs.len(),
                    example_requests: runs.iter().map(|r| r.request_summary.clone()).collect(),
                });
            }
        }
        out
    }
    /// Convert a distilled skill back into a routing example so it joins
    /// retrieval (the learning loop). Human review before shipping.
    pub fn as_routing_example(s: &DistilledSkill) -> crate::routing::RoutingExample {
        crate::routing::RoutingExample {
            id: s.id.clone(),
            section: s.section.clone(),
            request: s.example_requests.first().cloned().unwrap_or_default(),
            plan: s.plan.clone(),
            skills: s.skills.clone(),
            tools: s.tools.clone(),
            verification: s.verification.clone(),
            ask_first: false,
            stop_rules: vec!["Stop on refusal or hard budget limit; report, do not bypass.".into()],
            mode: "positive".into(),
            difficulty: 1,
            weight: 1.0,
            lang: "en".into(),
        }
    }
    pub fn path(&self) -> Option<&Path> { self.path.as_deref() }

    /// Error-driven candidates from recorded failures: runs whose
    /// predicted section differs from the true section. These feed
    /// `modes::error_driven_examples`; human review before shipping.
    pub fn error_driven_candidates(&self) -> Vec<crate::modes::RoutingFailure> {
        self.runs.iter()
            .filter_map(|r| match &r.predicted_section {
                Some(p) if p != &r.section => Some(crate::modes::RoutingFailure {
                    request: r.request_summary.clone(),
                    expected_section: r.section.clone(),
                    predicted_section: p.clone(),
                }),
                _ => None,
            })
            .collect()
    }

    /// Trajectory credit weights for a recorded run (wave 13):
    /// discounted per-step weights from modes::credit_assignment,
    /// empty when the run has no recorded steps.
    pub fn trajectory_weights(run: &RunRecord) -> Vec<f64> {
        let steps: Vec<(bool, f64)> = run.steps.iter()
            .map(|s| (s.success, s.reward)).collect();
        crate::modes::credit_assignment(&steps, run.reward, 0.8)
    }

    /// Reward summary over recorded runs (count, mean reward,
    /// verified count) for status/doctor surfaces.
    pub fn reward_summary(&self) -> (usize, f64, usize) {
        let n = self.runs.len();
        let mean = if n == 0 { 0.0 } else {
            self.runs.iter().map(|r| r.reward).sum::<f64>() / n as f64
        };
        (n, mean, self.runs.iter().filter(|r| r.verified).count())
    }
}

/// Promotion weight of verified successes: each counts
/// 1.0 + 0.5 * max(reward, 0). Reward-0 records (the wave-11
/// default) count 1.0 each, preserving the wave-11 rule exactly
/// (3 verified successes promote); strong +1-reward successes
/// count 1.5, so two of them also reach the threshold.
fn promotion_weight(runs: &[&RunRecord]) -> f64 {
    runs.iter()
        .map(|r| 1.0 + 0.5 * r.reward.clamp(0.0, 1.0))
        .sum()
}
