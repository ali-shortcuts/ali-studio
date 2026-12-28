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

/// Hard cap on recorded runs. The store rewrites its whole JSON file
/// on every record, so unbounded growth meant unbounded memory, disk
/// and per-record rewrite cost. At the cap, record() refuses (the
/// store's existing fail-closed style) rather than evicting: silently
/// dropping history would change promotion counts under the caller.
pub const MAX_RUNS: usize = 10_000;
/// Hard cap on the serialized store file, checked before reading a
/// store file into memory and before writing one back out.
pub const MAX_STORE_BYTES: u64 = 64 * 1024 * 1024;
/// Per-run field bounds (summaries, not transcripts): one record
/// must not be able to bloat the store on its own.
const MAX_TEXT_BYTES: usize = 4096;
const MAX_ENTRY_BYTES: usize = 512;
const MAX_ENTRIES: usize = 64;
const MAX_STEPS: usize = 1024;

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
    /// Set when an existing store file could not be read or parsed.
    /// While set, persist() refuses to write: a corrupt/unreadable
    /// file is preserved for repair instead of being silently
    /// replaced by an empty store on the next record.
    #[serde(skip)]
    load_error: Option<String>,
}

impl SkillStore {
    pub fn new() -> Self { Self::default() }
    pub fn with_path(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let mut store = SkillStore::default();
        match read_store_file(&path) {
            // No file yet is a fresh store, not an error.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => store.load_error = Some(format!("cannot read store: {e}")),
            Ok(text) => match serde_json::from_str::<SkillStore>(&text) {
                Ok(loaded) => {
                    // A hand-edited/corrupt file must not smuggle in
                    // runs record() would have refused (out-of-range
                    // reward poisons summaries and promotion).
                    match loaded.runs.iter().find_map(|r| validate_run(r).err()) {
                        Some(problem) => store.load_error =
                            Some(format!("store file holds an invalid run: {problem}")),
                        None => store = loaded,
                    }
                }
                Err(e) => store.load_error = Some(format!("cannot parse store: {e}")),
            },
        }
        store.path = Some(path);
        store
    }
    /// Why an existing store file failed to load, if it did. While
    /// this is set the store is read-only (record fails closed).
    pub fn load_error(&self) -> Option<&str> { self.load_error.as_deref() }
    /// Record a run. Only verified runs count toward distillation.
    /// Returns Err on empty section/verification (fail-closed).
    pub fn record(&mut self, run: RunRecord) -> Result<(), String> {
        validate_run(&run)?;
        if self.runs.len() >= MAX_RUNS {
            return Err(format!(
                "skill store is full ({MAX_RUNS} runs); refusing to record more"));
        }
        self.runs.push(run);
        // Roll back on persist failure: the caller sees Err and may
        // retry, and a lingering in-memory copy would duplicate the
        // run (and double-count it toward promotion).
        if let Err(e) = self.persist() {
            self.runs.pop();
            return Err(e);
        }
        Ok(())
    }
    fn persist(&self) -> Result<(), String> {
        if let Some(error) = &self.load_error {
            return Err(format!("store not loaded ({error}); refusing to overwrite it"));
        }
        if let Some(path) = &self.path {
            if let Some(parent) = path.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
            }
            // Unique temp name: two stores (or processes) writing the
            // same path must not clobber each other's temp file.
            static COUNTER: std::sync::atomic::AtomicU64 =
                std::sync::atomic::AtomicU64::new(0);
            let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let tmp = path.with_extension(format!("json.tmp-{}-{n}", std::process::id()));
            let write = serde_json::to_string_pretty(self)
                .map_err(|e| e.to_string())
                .and_then(|text| {
                    if text.len() as u64 > MAX_STORE_BYTES {
                        return Err(format!(
                            "skill store exceeds {MAX_STORE_BYTES} bytes; refusing to write"));
                    }
                    write_synced(&tmp, text.as_bytes())
                })
                .and_then(|()| std::fs::rename(&tmp, path).map_err(|e| e.to_string()))
                // The rename itself is only durable once the parent
                // directory is synced; without it a crash can lose
                // the new store (or resurrect the old one) even
                // though record() reported success.
                .and_then(|()| sync_parent_dir(path));
            if write.is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
            write?;
        }
        Ok(())
    }
    /// Distill patterns whose reward-weighted verified successes
    /// reach PROMOTE_AFTER (wave 12; see promotion_weight).
    /// Unverified runs and failures never count toward promotion.
    pub fn distilled(&self) -> Vec<DistilledSkill> {
        // Structured key: a comma-joined string merged distinct
        // patterns such as ["a,b"] and ["a", "b"] into one group.
        let mut groups: BTreeMap<(String, Vec<String>), Vec<&RunRecord>> = BTreeMap::new();
        // Only verified successes count: a verified run with a
        // negative reward is a failure signal and must not lend
        // its plan, request or a full promotion point. Skills are
        // a set, so the group key sorts them: the same pattern
        // listed in a different order is the same pattern.
        for r in self.runs.iter().filter(|r| r.verified && r.reward >= 0.0) {
            let mut skills = r.skills.clone();
            skills.sort();
            groups.entry((r.section.clone(), skills)).or_default().push(r);
        }
        let mut out = Vec::new();
        for ((section, skills), runs) in groups {
            if promotion_weight(&runs) >= PROMOTE_AFTER as f64 {
                let first = runs[0];
                // Readable slug plus a hash of the exact key, so
                // patterns differing only in punctuation still get
                // distinct ids.
                let slug = format!("{}-{}", section, skills.join("-"))
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' })
                    .collect::<String>();
                let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
                for part in std::iter::once(&section).chain(skills.iter()) {
                    for byte in part.bytes().chain(std::iter::once(0)) {
                        hash ^= u64::from(byte);
                        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
                    }
                }
                let mut example_requests: Vec<String> = Vec::new();
                for r in &runs {
                    if !example_requests.contains(&r.request_summary) {
                        example_requests.push(r.request_summary.clone());
                    }
                }
                out.push(DistilledSkill {
                    id: format!("distilled-{slug}-{hash:08x}"),
                    section,
                    skills,
                    tools: first.tools.clone(),
                    plan: first.plan.clone(),
                    verification: first.verification.clone(),
                    successes: runs.len(),
                    example_requests,
                });
            }
        }
        out
    }
    /// Convert a distilled skill back into a routing example so it joins
    /// retrieval (the learning loop). Human review before shipping.
    pub fn as_routing_example(s: &DistilledSkill) -> crate::routing::RoutingExample {
        let request = s.example_requests.first().cloned().unwrap_or_default();
        // fa only for Arabic-script requests, matching
        // modes::error_driven_examples: hardcoding "en" produced
        // an example validate_examples itself refuses.
        let lang = if request.chars().any(|c| ('\u{0600}'..='\u{06ff}').contains(&c)) {
            "fa"
        } else {
            "en"
        };
        crate::routing::RoutingExample {
            id: s.id.clone(),
            section: s.section.clone(),
            request,
            plan: s.plan.clone(),
            skills: s.skills.clone(),
            tools: s.tools.clone(),
            verification: s.verification.clone(),
            ask_first: false,
            stop_rules: vec!["Stop on refusal or hard budget limit; report, do not bypass.".into()],
            mode: "positive".into(),
            difficulty: 1,
            weight: 1.0,
            lang: lang.into(),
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

/// The one validation rule set for a run, applied both when a run
/// is recorded and when a store file is loaded, so the file cannot
/// smuggle in what record() would refuse.
fn validate_run(run: &RunRecord) -> Result<(), String> {
    // Size bounds first: summaries are short by contract, and one
    // oversized record must not bloat memory/disk or the distilled
    // example built from it. Applied on load too, so a hand-edited
    // file cannot smuggle in what record() would refuse.
    for (name, text) in [
        ("request summary", &run.request_summary),
        ("verification", &run.verification),
        ("evidence", &run.evidence),
    ] {
        if text.len() > MAX_TEXT_BYTES {
            return Err(format!("run {name} exceeds {MAX_TEXT_BYTES} bytes"));
        }
    }
    for (name, entries) in [("plan", &run.plan), ("skills", &run.skills), ("tools", &run.tools)] {
        if entries.len() > MAX_ENTRIES {
            return Err(format!("run {name} exceeds {MAX_ENTRIES} entries"));
        }
        if entries.iter().any(|e| e.len() > MAX_ENTRY_BYTES) {
            return Err(format!("run {name} entry exceeds {MAX_ENTRY_BYTES} bytes"));
        }
    }
    if run.steps.len() > MAX_STEPS {
        return Err(format!("run steps exceed {MAX_STEPS} entries"));
    }
    // Sections must be real routing sections: a verified run is
    // distilled into a routing example and a misrouted run into
    // an error-driven candidate, and both refuse unknown labels
    // downstream -- refuse here instead of storing dead records.
    if !crate::routing::SECTIONS.contains(&run.section.as_str()) {
        return Err(format!("unknown run section: {}", run.section));
    }
    if run.request_summary.trim().is_empty() {
        return Err("run request summary is empty".into());
    }
    // A verified run is distilled into a routing example, which
    // needs a real plan, skills and tools; blank entries anywhere
    // are dead weight that validation downstream would refuse.
    for (name, entries) in [("plan", &run.plan), ("skills", &run.skills), ("tools", &run.tools)] {
        if run.verified && entries.is_empty() {
            return Err(format!("verified run needs {name}"));
        }
        if entries.iter().any(|e| e.trim().is_empty()) {
            return Err(format!("run {name} holds a blank entry"));
        }
        let unique: std::collections::BTreeSet<&str> =
            entries.iter().map(String::as_str).collect();
        if unique.len() != entries.len() {
            return Err(format!("run {name} holds a duplicate entry"));
        }
    }
    // Skills belong to the run's section (or core), and tools
    // must be real registry names: a distilled skill naming a
    // foreign skill or a dead/invented tool teaches exactly the
    // routing the pack exists to prevent.
    for s in &run.skills {
        if !s.starts_with(&format!("{}.", run.section)) && !s.starts_with("core.") {
            return Err(format!("skill {s} not in section {}", run.section));
        }
        // "news." names no skill; an empty or whitespace-bearing
        // segment is a dead name, not a skill.
        if s.split('.').any(|seg| seg.is_empty() || seg.chars().any(char::is_whitespace)) {
            return Err(format!("skill {s} has an empty or blank segment"));
        }
    }
    for t in &run.tools {
        if !crate::routing::KNOWN_TOOLS.contains(&t.as_str()) {
            return Err(match crate::routing::TOOL_ALIASES.iter()
                .find(|(old, _)| *old == t.as_str())
            {
                Some((_, canonical)) =>
                    format!("stale tool {t}, use canonical {canonical}"),
                None => format!("unknown tool {t}"),
            });
        }
    }
    // The distilled example must pass validate_examples: request
    // >= 8 chars, plan >= 3 steps, verification >= 12 chars.
    if run.verified && run.request_summary.trim().chars().count() < 8 {
        return Err("verified run request summary too short".into());
    }
    if run.verified && run.plan.len() < 3 {
        return Err("verified run plan needs >=3 steps".into());
    }
    if run.verified && run.verification.trim().chars().count() < 12 {
        return Err("verified run needs a verification statement".into());
    }
    if run.verified && run.evidence.trim().is_empty() {
        return Err("verified run needs evidence".into());
    }
    if !(-1.0..=1.0).contains(&run.reward) {
        return Err("reward must be in [-1, 1]".into());
    }
    if let Some(p) = &run.predicted_section {
        if !crate::routing::SECTIONS.contains(&p.as_str()) {
            return Err(format!("unknown predicted section: {p}"));
        }
    }
    if run.steps.iter().any(|s| !(-1.0..=1.0).contains(&s.reward)
        || !crate::routing::SECTIONS.contains(&s.section.as_str())) {
        return Err("step reward must be in [-1, 1] with a known section".into());
    }
    Ok(())
}

/// Read a store file with a hard size bound: metadata is checked
/// first (cheap refusal of a huge file) and the read itself is
/// capped, so a file that grows between the two cannot force an
/// unbounded allocation either.
fn read_store_file(path: &Path) -> std::io::Result<String> {
    use std::io::Read;
    let meta = std::fs::metadata(path)?;
    if meta.len() > MAX_STORE_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("store file exceeds {MAX_STORE_BYTES} bytes")));
    }
    let mut text = String::new();
    std::fs::File::open(path)?
        .take(MAX_STORE_BYTES + 1)
        .read_to_string(&mut text)?;
    if text.len() as u64 > MAX_STORE_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("store file exceeds {MAX_STORE_BYTES} bytes")));
    }
    Ok(text)
}

/// Write `bytes` to a fresh temp file and fsync it before returning,
/// so the rename in persist() never publishes data that a crash
/// could still lose. `create_new` also refuses to follow a
/// pre-planted symlink at the (predictable) temp path.
fn write_synced(tmp: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(tmp)
        .map_err(|e| e.to_string())?;
    file.write_all(bytes).map_err(|e| e.to_string())?;
    file.sync_all().map_err(|e| e.to_string())?;
    Ok(())
}

/// Fsync the directory holding `path` so the rename into it is
/// durable. Directory fsync is a Unix facility; elsewhere the file
/// fsync in write_synced is what the platform offers.
fn sync_parent_dir(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        let parent = match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        std::fs::File::open(parent)
            .and_then(|dir| dir.sync_all())
            .map_err(|e| e.to_string())?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}
