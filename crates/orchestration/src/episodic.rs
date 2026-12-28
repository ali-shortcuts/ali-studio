//! Episodic memory + consolidation into semantic (provenance) facts.
//!
//! Native implementation of research pattern 4.5
//! (`docs/research/orchestration-patterns.md`): CoALA-style episodic
//! memory (what happened, timestamped, with a Reflexion lesson) beside
//! the existing semantic provenance memory (what is true), retrieval
//! scored by relevance + recency + importance, and a consolidation job
//! that distils episode facts into [`ProvenanceMemory`] only after a
//! verifier contradiction check. Patterns only; no framework code copied.
//!
//! # Honest limits
//! - Relevance is token overlap (Unicode-aware, Persian included), not
//!   embeddings: no local embedding model exists in this binary yet, and
//!   a cloud vector store would break the offline single-binary rule.
//! - Contradiction checking reuses [`crate::assurance::would_conflict`],
//!   which groups by `(category, key)`. Facts written by consolidation
//!   are stored as `key: text`, so later consolidations can detect a
//!   disagreement. A pre-existing provenance record whose text carries
//!   no `key:` prefix cannot be matched to a key and therefore cannot
//!   contradict a candidate — that blind spot is stated, not hidden.
//! - Consolidation is fail-closed: a contradicted, secret-bearing or
//!   verifier-rejected fact is *not* written, the episode stays
//!   unconsolidated for human review, and the report says why.
//! - Memory is capped. Eviction and forgetting are explicit, reported
//!   operations, never silent growth.

use crate::agent_loop::{LoopOutcome, LoopStatus};
use crate::assurance::{scan_secrets, would_conflict, MemoryEntry};
use crate::checkpoint::ProvenanceMemory;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

/// Hard caps (honest bounds, enforced on insert and on load).
pub const MAX_EPISODES: usize = 2_000;
pub const MAX_EPISODE_TEXT_CHARS: usize = 8_000;
pub const MAX_FACTS_PER_EPISODE: usize = 32;
const MAX_LOAD_LINES: usize = 100_000;
/// Cap on malformed line numbers retained in an [`EpisodicLoad`]
/// report (the exact total is always counted).
pub const MAX_MALFORMED_REPORT: usize = 1024;
/// Cap on the episodic JSONL file accepted by `load_from`.
pub const MAX_EPISODIC_FILE_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EpisodeOutcome {
    Success,
    Failure,
    Partial,
}

impl EpisodeOutcome {
    pub fn as_str(&self) -> &'static str {
        match self {
            EpisodeOutcome::Success => "success",
            EpisodeOutcome::Failure => "failure",
            EpisodeOutcome::Partial => "partial",
        }
    }
}

/// A candidate semantic fact carried by an episode, awaiting
/// consolidation. `key` is the grouping key for contradiction
/// detection (e.g. `capital`, `max_calls`); `category` defaults to the
/// episode's section when absent.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CandidateFact {
    pub key: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    /// 0.0..=1.0; validated on insert and again at consolidation.
    #[serde(default = "default_fact_confidence")]
    pub confidence: f32,
}

fn default_fact_confidence() -> f32 {
    0.7
}

impl CandidateFact {
    pub fn new(key: &str, text: &str) -> Self {
        Self {
            key: key.to_string(),
            text: text.to_string(),
            category: None,
            confidence: default_fact_confidence(),
        }
    }
    pub fn with_confidence(mut self, confidence: f32) -> Self {
        self.confidence = confidence;
        self
    }
    pub fn category_for(&self, section: &str) -> String {
        self.category
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .unwrap_or(section)
            .to_string()
    }
}

/// One remembered run: what was attempted, how it ended, and the
/// lesson (Reflexion) to inject next time. `trajectory_ref` points at
/// the evidence/event-log record of the run; the episode itself stores
/// the summary, not the whole trajectory.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Episode {
    pub id: String,
    pub at_ms: u64,
    pub section: String,
    pub goal: String,
    pub outcome: EpisodeOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lesson: Option<String>,
    #[serde(default)]
    pub trajectory_ref: String,
    /// 0.0..=1.0 retrieval importance (failures usually matter more).
    #[serde(default = "default_importance")]
    pub importance: f32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub facts: Vec<CandidateFact>,
    /// True only when every candidate fact was written or found to be
    /// an exact duplicate. A rejected fact leaves this false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub consolidated: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub consolidated_fact_ids: Vec<String>,
}

fn default_importance() -> f32 {
    0.5
}

impl Episode {
    pub fn new(
        id: &str,
        at_ms: u64,
        section: &str,
        goal: &str,
        outcome: EpisodeOutcome,
    ) -> Self {
        Self {
            id: id.to_string(),
            at_ms,
            section: section.to_string(),
            goal: goal.to_string(),
            outcome,
            lesson: None,
            trajectory_ref: String::new(),
            importance: match outcome {
                EpisodeOutcome::Failure => 0.8,
                EpisodeOutcome::Partial => 0.6,
                EpisodeOutcome::Success => 0.5,
            },
            tags: Vec::new(),
            facts: Vec::new(),
            consolidated: false,
            consolidated_fact_ids: Vec::new(),
        }
    }

    pub fn with_lesson(mut self, lesson: &str) -> Self {
        self.lesson = Some(lesson.to_string());
        self
    }
    pub fn with_importance(mut self, importance: f32) -> Self {
        self.importance = importance;
        self
    }
    pub fn with_tags(mut self, tags: &[&str]) -> Self {
        self.tags = tags.iter().map(|t| t.to_string()).collect();
        self
    }
    pub fn with_fact(mut self, fact: CandidateFact) -> Self {
        self.facts.push(fact);
        self
    }

    /// Build an episode from a finished agent-loop run. Importance is
    /// derived from the outcome (failure > partial > success); the
    /// caller supplies the lesson, because only a verifier/human can
    /// say *why* it failed — this constructor never invents one.
    pub fn from_loop_outcome(
        id: &str,
        at_ms: u64,
        section: &str,
        goal: &str,
        outcome: &LoopOutcome,
        lesson: Option<&str>,
        trajectory_ref: &str,
    ) -> Self {
        let kind = match outcome.status {
            LoopStatus::Completed => EpisodeOutcome::Success,
            LoopStatus::Paused | LoopStatus::Interrupted | LoopStatus::BudgetExhausted => {
                EpisodeOutcome::Partial
            }
            LoopStatus::Failed | LoopStatus::Cancelled => EpisodeOutcome::Failure,
        };
        let mut ep = Episode::new(id, at_ms, section, goal, kind);
        ep.lesson = lesson.map(str::to_string);
        ep.trajectory_ref = trajectory_ref.to_string();
        ep
    }

    fn validate(&self) -> Result<(), String> {
        if self.id.trim().is_empty() || self.section.trim().is_empty() || self.goal.trim().is_empty()
        {
            return Err("episode needs non-empty id, section and goal".into());
        }
        for (name, text) in [
            ("goal", self.goal.as_str()),
            ("lesson", self.lesson.as_deref().unwrap_or("")),
        ] {
            if text.chars().count() > MAX_EPISODE_TEXT_CHARS {
                return Err(format!(
                    "episode {name} exceeds {MAX_EPISODE_TEXT_CHARS} chars (capped)"
                ));
            }
        }
        // Every other owned string is capped too: uncapped fact
        // text/tags/trajectory let one accepted episode push the
        // saved file past the loader's size cap, making the whole
        // store unloadable.
        for (name, text, cap) in [
            ("id", self.id.as_str(), 512),
            ("section", self.section.as_str(), 512),
            ("trajectory_ref", self.trajectory_ref.as_str(), 512),
        ] {
            if text.chars().count() > cap {
                return Err(format!("episode {name} exceeds {cap} chars (capped)"));
            }
        }
        if self.tags.len() > 32 || self.tags.iter().any(|t| t.chars().count() > 128) {
            return Err("episode tags exceed 32 tags of 128 chars (capped)".into());
        }
        if self.consolidated_fact_ids.len() > 256
            || self.consolidated_fact_ids.iter().any(|t| t.chars().count() > 512)
        {
            return Err("episode consolidated_fact_ids exceed caps".into());
        }
        if !self.importance.is_finite() || !(0.0..=1.0).contains(&self.importance) {
            return Err(format!("episode importance {} outside 0.0..=1.0", self.importance));
        }
        if self.facts.len() > MAX_FACTS_PER_EPISODE {
            return Err(format!("episode has more than {MAX_FACTS_PER_EPISODE} facts (capped)"));
        }
        for fact in &self.facts {
            if fact.key.trim().is_empty() || fact.text.trim().is_empty() {
                return Err("candidate fact needs non-empty key and text".into());
            }
            if fact.text.chars().count() > MAX_EPISODE_TEXT_CHARS
                || fact.key.chars().count() > 256
                || fact.category.as_deref().is_some_and(|c| c.chars().count() > 256)
            {
                return Err("candidate fact key/category/text exceeds caps".into());
            }
            if !fact.confidence.is_finite() || !(0.0..=1.0).contains(&fact.confidence) {
                return Err(format!("fact confidence {} outside 0.0..=1.0", fact.confidence));
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Retrieval: relevance + recency + importance
// ---------------------------------------------------------------------------

/// Retrieval weights; normalised to sum 1 at scoring time. Defaults
/// follow the research sketch: relevance dominates, recency and
/// importance break ties and surface painful lessons.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct RecallWeights {
    pub relevance: f64,
    pub recency: f64,
    pub importance: f64,
    /// Recency half-life: an episode this old scores 0.5 on recency.
    pub recency_half_life_ms: u64,
}

impl Default for RecallWeights {
    fn default() -> Self {
        Self {
            relevance: 0.5,
            recency: 0.3,
            importance: 0.2,
            recency_half_life_ms: 7 * 24 * 60 * 60 * 1_000,
        }
    }
}

/// Which sections a recall may see. Cross-section recall is a
/// read-only slice (CrewAI pattern): other sections' episodes can be
/// read for lessons, never written or consolidated from here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecallScope {
    Section(String),
    /// Own section first-class; other sections included, flagged
    /// `read_only` in the result.
    CrossSectionReadOnly { own_section: String },
    All,
}

impl RecallScope {
    fn allows(&self, section: &str) -> Option<bool> {
        // Some(read_only) when allowed.
        match self {
            RecallScope::Section(s) => (s == section).then_some(false),
            RecallScope::CrossSectionReadOnly { own_section } => {
                Some(own_section != section)
            }
            RecallScope::All => Some(false),
        }
    }
}

/// One recall hit with its full score breakdown, so a caller (or a
/// human auditing why a lesson was injected) can see exactly which
/// component carried it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ScoredEpisode {
    pub episode: Episode,
    pub score: f64,
    pub relevance: f64,
    pub recency: f64,
    pub importance: f64,
    pub read_only: bool,
}

// English stopwords stay plain; fa stopwords are content-processing
// data stored encoded (see unified_core::encoded_text) so no
// Arabic-script byte cluster exists in the shipped binary.
const STOPWORDS_EN: &[&str] = &[
    "the", "and", "for", "with", "that", "this", "from", "into", "are", "was", "will",
];

fn is_stopword(tok: &str) -> bool {
    STOPWORDS_EN.contains(&tok)
        || unified_core::encoded_text::dwords(
            "7c2daf7d0a7d14af7d0d7c22af7d027d17af7f0c7c22af7d147d02af7d0d7d02af7d0d7d147d027e29af7d027e297c23af7d077c23af7d027d167d0faf7c207e29",
        )
        .contains(&tok)
}

/// Unicode tokenisation: lowercase alphanumeric runs of >= 2 chars,
/// stopwords dropped. Persian/Arabic script tokenises the same way.
pub fn tokenize(text: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    let mut cur = String::new();
    let flush = |cur: &mut String, out: &mut HashSet<String>| {
        if cur.chars().count() >= 2 && !is_stopword(&cur) {
            out.insert(cur.clone());
        }
        cur.clear();
    };
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            cur.extend(ch.to_lowercase());
        } else {
            flush(&mut cur, &mut out);
        }
    }
    flush(&mut cur, &mut out);
    out
}

fn relevance(query_tokens: &HashSet<String>, episode: &Episode) -> f64 {
    if query_tokens.is_empty() {
        return 0.0;
    }
    // Score goal+tags and lesson separately and take the best field:
    // a long lesson must not dilute an exact goal match (and vice
    // versa), which a single pooled token set would do.
    let field_score = |hay: &HashSet<String>| -> f64 {
        let hit = query_tokens.intersection(hay).count() as f64;
        if hit == 0.0 {
            return 0.0;
        }
        let containment = hit / query_tokens.len() as f64;
        let union = (query_tokens.len() + hay.len()) as f64 - hit;
        let jaccard = if union > 0.0 { hit / union } else { 0.0 };
        0.7 * containment + 0.3 * jaccard
    };
    let mut goal_tokens = tokenize(&episode.goal);
    for tag in &episode.tags {
        goal_tokens.extend(tokenize(tag));
    }
    let mut best = field_score(&goal_tokens);
    if let Some(lesson) = &episode.lesson {
        best = best.max(field_score(&tokenize(lesson)));
    }
    best
}

fn recency(at_ms: u64, now_ms: u64, half_life_ms: u64) -> f64 {
    if half_life_ms == 0 {
        return 0.0;
    }
    // Future timestamps (clock skew) count as brand new, never > 1.
    let age = now_ms.saturating_sub(at_ms) as f64;
    0.5f64.powf(age / half_life_ms as f64)
}

// ---------------------------------------------------------------------------
// Store
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EpisodicMemory {
    pub episodes: Vec<Episode>,
    #[serde(default = "default_cap")]
    pub cap: usize,
}

fn default_cap() -> usize {
    MAX_EPISODES
}

impl Default for EpisodicMemory {
    fn default() -> Self {
        Self { episodes: Vec::new(), cap: MAX_EPISODES }
    }
}

/// Result of loading a JSONL episode file: malformed lines are
/// reported by number, never silently dropped.
#[derive(Debug, Clone, PartialEq)]
pub struct EpisodicLoad {
    pub memory: EpisodicMemory,
    /// First malformed line numbers (capped; see `malformed_total`).
    pub malformed_lines: Vec<usize>,
    /// Total malformed lines seen, including beyond the cap.
    pub malformed_total: usize,
}

impl EpisodicMemory {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn with_cap(cap: usize) -> Self {
        Self { episodes: Vec::new(), cap: cap.clamp(1, MAX_EPISODES) }
    }
    pub fn len(&self) -> usize {
        self.episodes.len()
    }
    pub fn is_empty(&self) -> bool {
        self.episodes.is_empty()
    }
    pub fn get(&self, id: &str) -> Option<&Episode> {
        self.episodes.iter().find(|e| e.id == id)
    }

    /// Insert one episode. Duplicate ids are an error (an episode is
    /// a historical record, not an upsert). When the cap is reached,
    /// the lowest-value episode is evicted — consolidated first, then
    /// lowest importance, then oldest — and its id is returned so the
    /// caller can log the forgetting instead of it happening silently.
    pub fn add(&mut self, episode: Episode) -> Result<Option<String>, String> {
        episode.validate()?;
        if self.episodes.iter().any(|e| e.id == episode.id) {
            return Err(format!("duplicate episode id: {}", episode.id));
        }
        let mut evicted = None;
        // A deserialized/hand-built cap above the hard bound must not
        // silently unbound the store.
        let cap = self.cap.clamp(1, MAX_EPISODES);
        if self.episodes.len() >= cap {
            let victim = self
                .episodes
                .iter()
                .enumerate()
                .min_by(|(_, a), (_, b)| {
                    // Consolidated episodes have already yielded their
                    // facts, so they are evicted before pending ones.
                    b.consolidated
                        .cmp(&a.consolidated)
                        .then(a.importance.total_cmp(&b.importance))
                        .then(a.at_ms.cmp(&b.at_ms))
                })
                .map(|(i, _)| i)
                .expect("cap >= 1 and store is full");
            evicted = Some(self.episodes.remove(victim).id);
        }
        self.episodes.push(episode);
        Ok(evicted)
    }

    /// Ranked recall. Episodes with zero relevance are excluded when
    /// the query has tokens (a lesson about something else is noise);
    /// an empty query returns by recency+importance only. Ties break
    /// deterministically: newer first, then id.
    pub fn recall(
        &self,
        query: &str,
        scope: &RecallScope,
        now_ms: u64,
        limit: usize,
        weights: RecallWeights,
    ) -> Vec<ScoredEpisode> {
        let query_tokens = tokenize(query);
        // A non-empty query with no usable tokens ("the and", "C")
        // is not an empty query: returning recency-ranked episodes
        // would inject unrelated lessons. Only a truly empty query
        // ranks by recency+importance alone.
        if query_tokens.is_empty() && !query.trim().is_empty() {
            return Vec::new();
        }
        // Negative/NaN weights are a caller bug; fall back to the
        // documented defaults instead of ranking by nonsense.
        let sane = [weights.relevance, weights.recency, weights.importance]
            .iter()
            .all(|w| w.is_finite() && *w >= 0.0);
        let weights = if sane { weights } else { RecallWeights::default() };
        // Scale by the max first: 1e308 + 1e308 overflows to inf
        // and every normalised weight silently became 0.
        let max_w = weights.relevance.max(weights.recency).max(weights.importance);
        let (wr, wc, wi) = if max_w > 0.0 {
            let (r, c, i) = (
                weights.relevance / max_w,
                weights.recency / max_w,
                weights.importance / max_w,
            );
            let total_w = r + c + i;
            (r / total_w, c / total_w, i / total_w)
        } else {
            (0.5, 0.3, 0.2)
        };
        let mut scored: Vec<ScoredEpisode> = self
            .episodes
            .iter()
            .filter_map(|ep| {
                let read_only = scope.allows(&ep.section)?;
                let rel = relevance(&query_tokens, ep);
                if !query_tokens.is_empty() && rel == 0.0 {
                    return None;
                }
                let rec = recency(ep.at_ms, now_ms, weights.recency_half_life_ms);
                let imp = ep.importance as f64;
                Some(ScoredEpisode {
                    episode: ep.clone(),
                    score: wr * rel + wc * rec + wi * imp,
                    relevance: rel,
                    recency: rec,
                    importance: imp,
                    read_only,
                })
            })
            .collect();
        scored.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then(b.episode.at_ms.cmp(&a.episode.at_ms))
                .then(a.episode.id.cmp(&b.episode.id))
        });
        scored.truncate(limit);
        scored
    }

    /// Reflexion injection block: lessons from the most relevant
    /// episodes, bounded in count and total chars so it can go into a
    /// prompt without unbounded growth. Empty string when nothing
    /// relevant was learned — the caller injects nothing, honestly.
    pub fn lessons_for(
        &self,
        goal: &str,
        section: &str,
        now_ms: u64,
        limit: usize,
        max_chars: usize,
    ) -> String {
        let hits = self.recall(
            goal,
            &RecallScope::Section(section.to_string()),
            now_ms,
            limit.saturating_mul(4).max(limit),
            RecallWeights::default(),
        );
        let mut out = String::new();
        let mut taken = 0usize;
        for hit in hits {
            if taken >= limit {
                break;
            }
            let Some(lesson) = hit.episode.lesson.as_deref().map(str::trim).filter(|l| !l.is_empty())
            else {
                continue;
            };
            let line = format!("- [{}] {}\n", hit.episode.outcome.as_str(), lesson);
            if out.chars().count() + line.chars().count() > max_chars {
                break;
            }
            out.push_str(&line);
            taken += 1;
        }
        out
    }

    /// Forgetting as a production control: prune episodes that are
    /// old, low-importance *and* already consolidated (their facts
    /// survive in provenance memory). Unconsolidated episodes and
    /// important lessons are never pruned by age alone. Returns the
    /// pruned ids.
    pub fn prune(&mut self, now_ms: u64, max_age_ms: u64, min_importance: f32) -> Vec<String> {
        let mut pruned = Vec::new();
        self.episodes.retain(|ep| {
            let old = now_ms.saturating_sub(ep.at_ms) > max_age_ms;
            let drop = old && ep.consolidated && ep.importance < min_importance;
            if drop {
                pruned.push(ep.id.clone());
            }
            !drop
        });
        pruned
    }

    // -- persistence (JSONL, one episode per line) --------------------

    pub fn to_jsonl(&self) -> String {
        let mut out = String::new();
        for ep in &self.episodes {
            if let Ok(line) = serde_json::to_string(ep) {
                out.push_str(&line);
                out.push('\n');
            }
        }
        out
    }

    pub fn from_jsonl(content: &str) -> EpisodicLoad {
        let mut memory = EpisodicMemory::default();
        let mut malformed_lines = Vec::new();
        let mut malformed_total = 0usize;
        // Bounded report: a hostile/corrupt file must not turn the
        // malformed-line list itself into unbounded memory. The
        // total stays exact.
        let note_malformed = |line_no: usize,
                                  lines: &mut Vec<usize>,
                                  total: &mut usize| {
            *total = total.saturating_add(1);
            if lines.len() < MAX_MALFORMED_REPORT {
                lines.push(line_no);
            }
        };
        for (idx, line) in content.lines().enumerate() {
            if idx >= MAX_LOAD_LINES {
                note_malformed(idx + 1, &mut malformed_lines, &mut malformed_total);
                continue;
            }
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<Episode>(line) {
                Ok(ep) if ep.validate().is_ok() && memory.get(&ep.id).is_none() => {
                    // Cap on load too: keep the newest MAX_EPISODES.
                    if memory.episodes.len() >= MAX_EPISODES {
                        memory.episodes.remove(0);
                    }
                    memory.episodes.push(ep);
                }
                _ => note_malformed(idx + 1, &mut malformed_lines, &mut malformed_total),
            }
        }
        EpisodicLoad { memory, malformed_lines, malformed_total }
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        // Never write a file load_from would refuse as too large:
        // that silently bricks the whole store on next load. Fail
        // here instead, leaving any previous good file untouched.
        let jsonl = self.to_jsonl();
        if jsonl.len() as u64 > MAX_EPISODIC_FILE_BYTES {
            return Err(format!(
                "episodic memory: serialized size {} bytes exceeds load cap \
                 {MAX_EPISODIC_FILE_BYTES}; refusing to write an unloadable file",
                jsonl.len()
            ));
        }
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("episodic memory: create dir: {e}"))?;
        }
        // Atomic replace with a per-call unique temp (a fixed temp
        // name let concurrent saves tear each other's file), fsync
        // before rename, and a Windows-safe replace.
        static TMP_COUNTER: std::sync::atomic::AtomicUsize =
            std::sync::atomic::AtomicUsize::new(0);
        let n = TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let tmp = path.with_extension(format!("tmp-{}-{n}", std::process::id()));
        {
            use std::io::Write;
            let mut f = std::fs::File::create(&tmp)
                .map_err(|e| format!("episodic memory: write: {e}"))?;
            f.write_all(jsonl.as_bytes())
                .and_then(|()| f.sync_all())
                .map_err(|e| format!("episodic memory: write: {e}"))?;
        }
        if std::fs::rename(&tmp, path).is_err() {
            let _ = std::fs::remove_file(path);
            std::fs::rename(&tmp, path)
                .map_err(|e| format!("episodic memory: rename: {e}"))?;
        }
        Ok(())
    }

    pub fn load_from(path: &Path) -> Result<EpisodicLoad, String> {
        // Bounded read: refuse an oversized file before allocating.
        if let Ok(meta) = std::fs::metadata(path) {
            if meta.len() > MAX_EPISODIC_FILE_BYTES {
                return Err(format!(
                    "episodic memory: file too large ({} bytes, cap {MAX_EPISODIC_FILE_BYTES})",
                    meta.len()
                ));
            }
        }
        match std::fs::read_to_string(path) {
            Ok(content) => Ok(Self::from_jsonl(&content)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(EpisodicLoad {
                memory: EpisodicMemory::default(),
                malformed_lines: Vec::new(),
                malformed_total: 0,
            }),
            Err(e) => Err(format!("episodic memory: read: {e}")),
        }
    }
}

// ---------------------------------------------------------------------------
// Consolidation: episodes -> verified semantic facts
// ---------------------------------------------------------------------------

/// Verifier gate for one candidate fact against the current semantic
/// memory. `Err(reason)` = do not write this fact. Implementations
/// must be deterministic and local; a model-based verifier can be
/// layered by the caller but is never required.
pub trait FactVerifier: Send + Sync {
    fn verify(
        &self,
        episode: &Episode,
        fact: &CandidateFact,
        existing: &[MemoryEntry],
    ) -> Result<(), String>;
}

/// Default verifier: contradiction check against current provenance
/// facts (same category+key, different value) plus a secret scan —
/// a secret learned in an episode must never become a stored fact.
pub struct ContradictionVerifier;

impl FactVerifier for ContradictionVerifier {
    fn verify(
        &self,
        episode: &Episode,
        fact: &CandidateFact,
        existing: &[MemoryEntry],
    ) -> Result<(), String> {
        if !scan_secrets(&fact.text).is_empty() || !scan_secrets(&fact.key).is_empty() {
            return Err("fact contains a suspected secret; refusing to store it".into());
        }
        let category = fact.category_for(&episode.section);
        if let Some(conflicts) = would_conflict(existing, &category, &fact.key, &fact.text) {
            let prior: Vec<&str> = conflicts.iter().map(|c| c.text.as_str()).collect();
            return Err(format!(
                "contradicts existing fact(s) for {category}/{}: {}",
                fact.key,
                prior.join(" | ")
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ConsolidationPolicy {
    /// Facts below this confidence are held back, not written.
    pub min_confidence: f32,
    /// When true, only successful episodes yield facts.
    pub only_successful: bool,
    /// Cap on episodes processed per call (bounded job).
    pub max_episodes: usize,
}

impl Default for ConsolidationPolicy {
    fn default() -> Self {
        Self { min_confidence: 0.5, only_successful: false, max_episodes: 100 }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ConsolidationReport {
    pub episodes_processed: usize,
    pub episodes_consolidated: usize,
    /// Provenance record ids written, in write order.
    pub facts_written: Vec<String>,
    pub facts_duplicate: usize,
    pub facts_held_low_confidence: usize,
    /// `episode_id/key: reason` for every rejected fact. A rejection
    /// is a safety outcome, reported in full, never averaged away.
    pub facts_rejected: Vec<String>,
}

impl ConsolidationReport {
    pub fn summary(&self) -> String {
        format!(
            "consolidation: episodes {}/{} consolidated, facts written={} duplicate={} \
             held_low_confidence={} rejected={}",
            self.episodes_consolidated,
            self.episodes_processed,
            self.facts_written.len(),
            self.facts_duplicate,
            self.facts_held_low_confidence,
            self.facts_rejected.len()
        )
    }
}

fn provenance_entries(memory: &ProvenanceMemory) -> Vec<MemoryEntry> {
    memory
        .current()
        .into_iter()
        .map(|r| MemoryEntry {
            ts_ms: Some(r.ts_ms as i64),
            category: r.category.clone(),
            key: None, // derived from the `key: text` form we write
            text: r.text.clone(),
            source: Some(r.source.clone()),
            line: 0,
        })
        .collect()
}

fn normalize_fact_text(text: &str) -> String {
    text.trim().to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Distil unconsolidated episodes into provenance facts.
///
/// Per fact, in order: confidence floor -> exact-duplicate skip ->
/// verifier (contradiction + secret) -> batch-internal contradiction
/// check -> write with `source = "episode:<id>"` and text
/// `"<key>: <text>"` so future contradiction checks can group it.
/// An episode is marked consolidated only when no fact was rejected
/// or held; otherwise it stays pending for a human/verifier decision.
/// Re-running consolidation is idempotent: written facts come back as
/// duplicates, never as second copies.
pub fn consolidate(
    episodic: &mut EpisodicMemory,
    semantic: &mut ProvenanceMemory,
    verifier: &dyn FactVerifier,
    policy: &ConsolidationPolicy,
    now_ms: u64,
) -> ConsolidationReport {
    let mut report = ConsolidationReport::default();
    // NaN floor compares false against everything and would write
    // every fact; treat it as the strictest floor.
    let min_confidence = if policy.min_confidence.is_finite() {
        policy.min_confidence.clamp(0.0, 1.0)
    } else {
        1.0
    };
    // Facts accepted in this batch, for intra-batch contradiction
    // detection: (category, key) -> normalised text.
    let mut batch: BTreeMap<(String, String), (String, String)> = BTreeMap::new();

    let pending: Vec<usize> = episodic
        .episodes
        .iter()
        .enumerate()
        .filter(|(_, ep)| !ep.consolidated && !ep.facts.is_empty())
        .filter(|(_, ep)| !policy.only_successful || ep.outcome == EpisodeOutcome::Success)
        .map(|(i, _)| i)
        .take(policy.max_episodes)
        .collect();

    for idx in pending {
        report.episodes_processed += 1;
        let episode = episodic.episodes[idx].clone();
        // Re-validate at consolidation, as documented: episodes can
        // arrive via deserialize/hand-built structs that never went
        // through add(), and an invalid fact (empty key/text, NaN or
        // out-of-range confidence) must not reach provenance memory.
        if let Err(reason) = episode.validate() {
            for fact in &episode.facts {
                report.facts_rejected.push(format!(
                    "{}/{}: invalid episode: {reason}",
                    episode.id, fact.key
                ));
            }
            continue;
        }
        let mut all_settled = true;
        let mut written_ids: Vec<String> = Vec::new();

        for (n, fact) in episode.facts.iter().enumerate() {
            let category = fact.category_for(&episode.section);
            let stored_text = format!("{}: {}", fact.key.trim(), fact.text.trim());

            if fact.confidence < min_confidence {
                report.facts_held_low_confidence += 1;
                all_settled = false;
                continue;
            }
            // Exact duplicate already in semantic memory: settled,
            // and the existing record id is the consolidation proof.
            let duplicate_id = semantic.current().iter().find(|r| {
                r.category == category
                    && normalize_fact_text(&r.text) == normalize_fact_text(&stored_text)
            }).map(|r| r.id.clone());
            if let Some(id) = duplicate_id {
                report.facts_duplicate += 1;
                written_ids.push(id);
                continue;
            }
            // Intra-batch contradiction: two episodes in this run
            // disagreeing on the same key. First wins, second is
            // rejected and reported — never silently overwritten.
            let batch_key = (category.clone(), fact.key.trim().to_lowercase());
            if let Some((prior, prior_id)) = batch.get(&batch_key) {
                if *prior != normalize_fact_text(&fact.text) {
                    report.facts_rejected.push(format!(
                        "{}/{}: contradicts another episode consolidated in this batch",
                        episode.id, fact.key
                    ));
                    all_settled = false;
                    continue;
                }
                report.facts_duplicate += 1;
                written_ids.push(prior_id.clone());
                continue;
            }
            let existing = provenance_entries(semantic);
            if let Err(reason) = verifier.verify(&episode, fact, &existing) {
                report
                    .facts_rejected
                    .push(format!("{}/{}: {reason}", episode.id, fact.key));
                all_settled = false;
                continue;
            }
            let fact_id = format!("fact-{}-{}", episode.id, n + 1);
            // A previous partial run may have written this id already
            // — but only the *same* fact counts as a duplicate. The
            // same id carrying different text is a collision and must
            // be rejected, never silently settled as written.
            if let Some(existing) = semantic.records.iter().find(|r| r.id == fact_id) {
                if existing.category == category
                    && normalize_fact_text(&existing.text) == normalize_fact_text(&stored_text)
                {
                    report.facts_duplicate += 1;
                    written_ids.push(fact_id);
                } else {
                    report.facts_rejected.push(format!(
                        "{}/{}: fact id {fact_id} already exists with different content",
                        episode.id, fact.key
                    ));
                    all_settled = false;
                }
                continue;
            }
            match semantic.record_at(
                &fact_id,
                &category,
                &stored_text,
                &format!("episode:{}", episode.id),
                fact.confidence,
                now_ms,
                None,
            ) {
                Ok(id) => {
                    batch.insert(batch_key, (normalize_fact_text(&fact.text), id.clone()));
                    report.facts_written.push(id.clone());
                    written_ids.push(id);
                }
                Err(e) => {
                    report
                        .facts_rejected
                        .push(format!("{}/{}: provenance write failed: {e}", episode.id, fact.key));
                    all_settled = false;
                }
            }
        }

        let ep = &mut episodic.episodes[idx];
        for id in written_ids {
            if !ep.consolidated_fact_ids.contains(&id) {
                ep.consolidated_fact_ids.push(id);
            }
        }
        if all_settled {
            ep.consolidated = true;
            report.episodes_consolidated += 1;
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 24 * 60 * 60 * 1_000;

    fn ep(id: &str, at: u64, section: &str, goal: &str, outcome: EpisodeOutcome) -> Episode {
        Episode::new(id, at, section, goal, outcome)
    }

    #[test]
    fn recall_ranks_relevance_recency_importance_with_breakdown() {
        let now = 100 * DAY;
        let mut mem = EpisodicMemory::new();
        mem.add(
            ep("old-relevant", now - 60 * DAY, "news", "fetch afghanistan news headlines", EpisodeOutcome::Success)
                .with_importance(0.5),
        )
        .unwrap();
        mem.add(
            ep("new-relevant", now - DAY, "news", "fetch afghanistan news headlines", EpisodeOutcome::Failure)
                .with_lesson("site blocks without user agent")
                .with_importance(0.9),
        )
        .unwrap();
        mem.add(ep("irrelevant", now, "news", "render video thumbnail", EpisodeOutcome::Success))
            .unwrap();
        let hits = mem.recall(
            "afghanistan news headlines",
            &RecallScope::Section("news".into()),
            now,
            10,
            RecallWeights::default(),
        );
        assert_eq!(hits.len(), 2, "zero-relevance episode excluded");
        assert_eq!(hits[0].episode.id, "new-relevant");
        assert!(hits[0].relevance > 0.9);
        assert!(hits[0].recency > hits[1].recency);
        assert_eq!(hits[0].importance, 0.9f32 as f64);
        assert!(hits[0].score > hits[1].score);
    }

    #[test]
    fn recall_scope_and_cross_section_read_only() {
        let now = 10 * DAY;
        let mut mem = EpisodicMemory::new();
        mem.add(ep("a", now, "news", "fetch headlines", EpisodeOutcome::Success)).unwrap();
        mem.add(ep("b", now, "media", "fetch headlines art", EpisodeOutcome::Success)).unwrap();
        let own = mem.recall("headlines", &RecallScope::Section("news".into()), now, 10, Default::default());
        assert_eq!(own.len(), 1);
        assert!(!own[0].read_only);
        let cross = mem.recall(
            "headlines",
            &RecallScope::CrossSectionReadOnly { own_section: "news".into() },
            now,
            10,
            Default::default(),
        );
        assert_eq!(cross.len(), 2);
        assert!(cross.iter().find(|h| h.episode.id == "b").unwrap().read_only);
        assert!(!cross.iter().find(|h| h.episode.id == "a").unwrap().read_only);
    }

    #[test]
    fn persian_tokenisation_and_lessons_block() {
        let now = 10 * DAY;
        let mut mem = EpisodicMemory::new();
        mem.add(
            ep("fa", now, "news", "\u{6AF}\u{631}\u{641}\u{62A}\u{646} \u{62E}\u{628}\u{631}\u{647}\u{627}\u{6CC} \u{627}\u{641}\u{63A}\u{627}\u{646}\u{633}\u{62A}\u{627}\u{646}", EpisodeOutcome::Failure)
                .with_lesson("\u{633}\u{627}\u{6CC}\u{62A} \u{628}\u{62F}\u{648}\u{646} \u{647}\u{62F}\u{631} \u{67E}\u{627}\u{633}\u{62E} \u{646}\u{645}\u{6CC}‌\u{62F}\u{647}\u{62F}"),
        )
        .unwrap();
        let lessons = mem.lessons_for("\u{62E}\u{628}\u{631}\u{647}\u{627}\u{6CC} \u{627}\u{641}\u{63A}\u{627}\u{646}\u{633}\u{62A}\u{627}\u{646}", "news", now, 3, 500);
        assert!(lessons.contains("\u{633}\u{627}\u{6CC}\u{62A} \u{628}\u{62F}\u{648}\u{646} \u{647}\u{62F}\u{631}"), "{lessons}");
        assert!(mem.lessons_for("unrelated cooking recipe", "news", now, 3, 500).is_empty());
    }

    #[test]
    fn cap_evicts_consolidated_low_importance_first_and_reports() {
        let mut mem = EpisodicMemory::with_cap(2);
        let mut done = ep("done", 1, "s", "goal one", EpisodeOutcome::Success).with_importance(0.1);
        done.consolidated = true;
        mem.add(done).unwrap();
        mem.add(ep("keep", 2, "s", "goal two", EpisodeOutcome::Failure).with_importance(0.9)).unwrap();
        let evicted = mem.add(ep("new", 3, "s", "goal three", EpisodeOutcome::Success)).unwrap();
        assert_eq!(evicted.as_deref(), Some("done"));
        assert!(mem.get("keep").is_some() && mem.get("new").is_some());
        assert!(mem.add(ep("new", 4, "s", "dup", EpisodeOutcome::Success)).is_err());
    }

    #[test]
    fn prune_only_old_consolidated_low_importance() {
        let now = 200 * DAY;
        let mut mem = EpisodicMemory::new();
        let mut old_done = ep("old-done", 0, "s", "g", EpisodeOutcome::Success).with_importance(0.1);
        old_done.consolidated = true;
        mem.add(old_done).unwrap();
        mem.add(ep("old-pending", 0, "s", "g", EpisodeOutcome::Failure).with_importance(0.1)).unwrap();
        let pruned = mem.prune(now, 90 * DAY, 0.3);
        assert_eq!(pruned, vec!["old-done".to_string()]);
        assert!(mem.get("old-pending").is_some());
    }

    #[test]
    fn consolidation_writes_fact_with_episode_provenance_and_is_idempotent() {
        let mut episodic = EpisodicMemory::new();
        episodic
            .add(
                ep("ep1", 100, "news", "check capital", EpisodeOutcome::Success)
                    .with_fact(CandidateFact::new("capital", "Kabul")),
            )
            .unwrap();
        let mut semantic = ProvenanceMemory::new();
        let report = consolidate(
            &mut episodic,
            &mut semantic,
            &ContradictionVerifier,
            &ConsolidationPolicy::default(),
            200,
        );
        assert_eq!(report.facts_written, vec!["fact-ep1-1".to_string()]);
        assert_eq!(report.episodes_consolidated, 1);
        let rec = &semantic.records[0];
        assert_eq!(rec.text, "capital: Kabul");
        assert_eq!(rec.source, "episode:ep1");
        assert!(episodic.get("ep1").unwrap().consolidated);
        // Re-run: nothing pending, no second copy.
        let again = consolidate(
            &mut episodic,
            &mut semantic,
            &ContradictionVerifier,
            &ConsolidationPolicy::default(),
            300,
        );
        assert_eq!(again.episodes_processed, 0);
        assert_eq!(semantic.records.len(), 1);
    }

    #[test]
    fn consolidation_rejects_contradiction_and_secret_fail_closed() {
        let mut semantic = ProvenanceMemory::new();
        semantic
            .record_at("seed", "news", "capital: Kabul", "user", 0.95, 50, None)
            .unwrap();
        let mut episodic = EpisodicMemory::new();
        episodic
            .add(
                ep("bad", 100, "news", "check capital", EpisodeOutcome::Success)
                    .with_fact(CandidateFact::new("capital", "Herat")),
            )
            .unwrap();
        episodic
            .add(
                ep("leak", 100, "news", "login", EpisodeOutcome::Success).with_fact(
                    CandidateFact::new("api_key", "sk-1234567890abcdefghijklmnopqrstuv"),
                ),
            )
            .unwrap();
        let report = consolidate(
            &mut episodic,
            &mut semantic,
            &ContradictionVerifier,
            &ConsolidationPolicy::default(),
            200,
        );
        assert!(report.facts_written.is_empty(), "{report:?}");
        assert_eq!(report.facts_rejected.len(), 2, "{report:?}");
        assert!(!episodic.get("bad").unwrap().consolidated);
        assert_eq!(semantic.records.len(), 1, "nothing written past the verifier");
    }

    #[test]
    fn consolidation_holds_low_confidence_and_batch_conflicts() {
        let mut episodic = EpisodicMemory::new();
        episodic
            .add(
                ep("e1", 1, "s", "g", EpisodeOutcome::Success)
                    .with_fact(CandidateFact::new("limit", "10")),
            )
            .unwrap();
        episodic
            .add(
                ep("e2", 2, "s", "g", EpisodeOutcome::Success)
                    .with_fact(CandidateFact::new("limit", "20")),
            )
            .unwrap();
        episodic
            .add(
                ep("e3", 3, "s", "g", EpisodeOutcome::Success)
                    .with_fact(CandidateFact::new("guess", "maybe").with_confidence(0.2)),
            )
            .unwrap();
        let mut semantic = ProvenanceMemory::new();
        let report = consolidate(
            &mut episodic,
            &mut semantic,
            &ContradictionVerifier,
            &ConsolidationPolicy::default(),
            100,
        );
        assert_eq!(report.facts_written.len(), 1);
        assert_eq!(report.facts_rejected.len(), 1, "{report:?}");
        assert_eq!(report.facts_held_low_confidence, 1);
        assert!(episodic.get("e1").unwrap().consolidated);
        assert!(!episodic.get("e2").unwrap().consolidated);
    }

    #[test]
    fn jsonl_roundtrip_reports_malformed_lines() {
        let mut mem = EpisodicMemory::new();
        mem.add(ep("x", 5, "s", "goal", EpisodeOutcome::Partial).with_lesson("lesson")).unwrap();
        let mut text = mem.to_jsonl();
        text.push_str("{not json}\n\n");
        text.push_str(&serde_json::to_string(&ep("x", 6, "s", "dup", EpisodeOutcome::Success)).unwrap());
        text.push('\n');
        let load = EpisodicMemory::from_jsonl(&text);
        assert_eq!(load.memory.len(), 1);
        assert_eq!(load.malformed_lines, vec![2, 4]);
        assert_eq!(load.memory.get("x").unwrap().lesson.as_deref(), Some("lesson"));
    }

    // ---- Wave 11 adversarial tests ----

    #[test]
    fn wave11_deserialized_cap_cannot_unbound_store_and_nan_weights_sane() {
        let mut mem = EpisodicMemory { episodes: Vec::new(), cap: usize::MAX };
        for i in 0..(MAX_EPISODES + 5) {
            mem.add(ep(&format!("e{i}"), i as u64, "s", "goal token", EpisodeOutcome::Success)).unwrap();
        }
        assert_eq!(mem.len(), MAX_EPISODES, "cap clamped to hard bound");
        let weights = RecallWeights { relevance: f64::NAN, recency: -1.0, importance: 0.2, recency_half_life_ms: 1_000 };
        let hits = mem.recall("goal token", &RecallScope::Section("s".into()), MAX_EPISODES as u64, 3, weights);
        assert_eq!(hits.len(), 3);
        assert!(hits.iter().all(|h| h.score.is_finite()));
    }

    #[test]
    fn wave11_consolidation_nan_floor_holds_facts() {
        let mut episodic = EpisodicMemory::new();
        episodic.add(
            ep("ep1", 100, "news", "check capital", EpisodeOutcome::Success)
                .with_fact(CandidateFact::new("capital", "Kabul")),
        ).unwrap();
        let mut semantic = ProvenanceMemory::new();
        let policy = ConsolidationPolicy { min_confidence: f32::NAN, ..Default::default() };
        let report = consolidate(&mut episodic, &mut semantic, &ContradictionVerifier, &policy, 200);
        assert!(report.facts_written.is_empty(), "NaN floor wrote facts");
        assert_eq!(report.facts_held_low_confidence, 1);
        assert!(semantic.records.is_empty());
    }
}
