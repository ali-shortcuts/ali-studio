//! Vector memory: exact-cosine + hybrid recall over provenance memory.
//!
//! Research basis: `docs/research/observability-runtime-patterns.md` §2.6/§3.7
//! (rank 6). Decisions implemented here, native Rust, no new dependency:
//!
//! - **Exact brute-force cosine** over L2-normalized `f32` vectors (dot
//!   product, `f64` accumulation). No ANN index: HNSW is only warranted
//!   past ~100k vectors or a measured p95 latency breach, so the store
//!   caps at [`DEFAULT_MAX_ENTRIES`] and reports `hnsw_recommended`
//!   instead of silently degrading. The store interface stays ANN-ready.
//! - **Namespace per embedding space**: every row carries
//!   `model + dim + pooling + prefix scheme`. Vectors from different
//!   namespaces are never mixed in one store — changing the embedding
//!   model means a new store file / re-embed, never silent mixing.
//! - **Provenance link**: each entry keys to a [`ProvenanceMemory`]
//!   record id (+ chunk index). Recall against provenance memory
//!   excludes superseded and orphaned (record-gone) entries fail-closed
//!   and returns source/confidence/current with every hit.
//! - **Hybrid score**: weighted fusion of vector cosine, BM25-lite
//!   keyword score (Arabic-script aware tokenization for fa/ps text:
//!   letter-variant folding, diacritic/tatweel stripping, ZWNJ splitting) and
//!   exponential recency decay, with a per-hit score breakdown.
//! - **Storage**: append-only JSONL (`vectors.jsonl`, last write wins
//!   per record+chunk, torn final line tolerated) plus a compact
//!   binary sidecar (`UVEC` v1, SHA-256 trailer, corrupt = rejected).
//!   Construction/load create nothing; only an explicit save/append
//!   writes, mirroring [`crate::Memory`]'s lazy-creation rule.
//! - **Capacity guard**: entry/dimension/estimated-bytes caps are
//!   enforced on insert (fail-closed); upserts of existing keys stay
//!   allowed at capacity so corrections never deadlock.
//!
//! Integration note (embeddings endpoint, lane D): this module owns no
//! HTTP and no model. Lane D's gateway embeddings surface (local
//! llama-server / OpenAI-compatible remote) implements
//! [`EmbeddingProvider`]; [`VectorStore::index_record`] and
//! [`VectorStore::recall_text`] then apply the namespace prefix scheme
//! (e.g. E5 `query:`/`passage:`) and dimension checks at this seam.
//! Until that endpoint is live-proven, embeddings here are whatever
//! vectors the caller supplies — tests use synthetic vectors only, and
//! fa/ps retrieval quality of any real model remains unproven.

use crate::checkpoint::ProvenanceMemory;
use crate::monitor::{point, MonitorSink};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use unified_core::bug_monitor::{Cause, EventKind, Outcome};

/// Exact-scan scale ceiling from the research: past ~100k vectors,
/// measure latency and consider HNSW behind this same interface.
pub const HNSW_TRIGGER_ENTRIES: usize = 100_000;
pub const DEFAULT_MAX_ENTRIES: usize = HNSW_TRIGGER_ENTRIES;
pub const DEFAULT_MAX_DIM: usize = 4_096;
pub const DEFAULT_MAX_BYTES: usize = 512 * 1024 * 1024;
const ENTRY_OVERHEAD_BYTES: usize = 128;
const BINARY_MAGIC: &[u8; 4] = b"UVEC";
const BINARY_VERSION: u8 = 1;

/// On-disk load cap derived from the store byte cap. Serialized
/// entries are larger than their in-memory estimate (JSON floats,
/// escaped text), so allow generous headroom — but a corrupt or
/// hostile multi-GB file must be refused before it is allocated,
/// not after. The episodic loader already bounds its reads; the
/// vector loaders used to read whole files unbounded.
fn load_cap_bytes(config: &VectorStoreConfig) -> u64 {
    (config.max_bytes as u64)
        .saturating_mul(8)
        .saturating_add(16 * 1024 * 1024)
}

fn read_bounded_file(path: &Path, cap: u64) -> std::io::Result<Vec<u8>> {
    use std::io::Read as _;
    let meta = std::fs::metadata(path)?;
    if meta.len() > cap {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("file too large ({} bytes, cap {cap})", meta.len()),
        ));
    }
    let mut buf = Vec::new();
    std::fs::File::open(path)?
        .take(cap.saturating_add(1))
        .read_to_end(&mut buf)?;
    if buf.len() as u64 > cap {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("file too large ({} bytes, cap {cap})", buf.len()),
        ));
    }
    Ok(buf)
}

// ---------------------------------------------------------------------------
// Namespace: one embedding space. Mixing spaces is a hard error.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub struct EmbeddingNamespace {
    /// Embedding model identity, e.g. `multilingual-e5-small`.
    pub model: String,
    pub dim: usize,
    /// Pooling used to produce the vectors: `mean`, `cls`, `last`, ...
    pub pooling: String,
    /// Prefix scheme: `none`, `e5` (`query:`/`passage:`), ...
    pub prefix_scheme: String,
}

impl EmbeddingNamespace {
    pub fn new(model: &str, dim: usize, pooling: &str, prefix_scheme: &str) -> Result<Self, String> {
        let ns = Self {
            model: model.trim().to_string(),
            dim,
            pooling: pooling.trim().to_string(),
            prefix_scheme: prefix_scheme.trim().to_string(),
        };
        ns.validate()?;
        Ok(ns)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.model.is_empty() || self.pooling.is_empty() || self.prefix_scheme.is_empty() {
            return Err("embedding namespace needs non-empty model, pooling and prefix_scheme".into());
        }
        if self.dim == 0 || self.dim > DEFAULT_MAX_DIM {
            return Err(format!("embedding dim {} outside 1..={DEFAULT_MAX_DIM}", self.dim));
        }
        Ok(())
    }

    /// Stable key for file naming / logs: `model|dim|pooling|prefix`.
    pub fn key(&self) -> String {
        format!("{}|{}|{}|{}", self.model, self.dim, self.pooling, self.prefix_scheme)
    }

    /// Apply the namespace prefix scheme to text before embedding.
    pub fn apply_prefix(&self, kind: EmbedKind, text: &str) -> String {
        match (self.prefix_scheme.as_str(), kind) {
            ("e5", EmbedKind::Query) => format!("query: {text}"),
            ("e5", EmbedKind::Passage) => format!("passage: {text}"),
            _ => text.to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmbedKind {
    Query,
    Passage,
}

/// Seam for lane D's embeddings endpoint. Implementations embed texts
/// (prefixes already applied by the caller helpers) and must return one
/// vector per input, each of `namespace().dim` finite components.
pub trait EmbeddingProvider {
    fn namespace(&self) -> &EmbeddingNamespace;
    fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String>;
}

// ---------------------------------------------------------------------------
// Entries and configuration
// ---------------------------------------------------------------------------

/// One embedded chunk of one provenance record.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VectorEntry {
    /// Provenance link: `MemoryRecord.id` this chunk came from.
    pub record_id: String,
    /// Chunk index within the record (0 for whole-record embedding).
    #[serde(default)]
    pub chunk_index: u32,
    pub namespace: EmbeddingNamespace,
    /// Chunk text snapshot, for keyword scoring and display. The
    /// provenance record stays the source of truth for source/time.
    pub text: String,
    /// Source snapshot at index time (record source wins at recall).
    pub source: String,
    pub ts_ms: u64,
    /// L2-normalized on insert; stored normalized.
    pub vector: Vec<f32>,
}

impl VectorEntry {
    fn key(&self) -> (String, u32) {
        (self.record_id.clone(), self.chunk_index)
    }
    fn est_bytes(&self) -> usize {
        // Count every owned string: omitting `source` and the
        // per-entry namespace strings let a huge source sail under
        // the byte cap while stats reported a tiny footprint.
        ENTRY_OVERHEAD_BYTES
            .saturating_add(self.vector.len().saturating_mul(4))
            .saturating_add(self.text.len())
            .saturating_add(self.record_id.len())
            .saturating_add(self.source.len())
            .saturating_add(self.namespace.model.len())
            .saturating_add(self.namespace.pooling.len())
            .saturating_add(self.namespace.prefix_scheme.len())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VectorStoreConfig {
    pub max_entries: usize,
    pub max_dim: usize,
    pub max_bytes: usize,
}

impl Default for VectorStoreConfig {
    fn default() -> Self {
        Self {
            max_entries: DEFAULT_MAX_ENTRIES,
            max_dim: DEFAULT_MAX_DIM,
            max_bytes: DEFAULT_MAX_BYTES,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct VectorStoreStats {
    pub entries: usize,
    pub dim: usize,
    pub est_bytes: usize,
    /// entries / max_entries, 0.0..=1.0+.
    pub capacity_fraction: f64,
    /// True at/after the research trigger: exact scan should be
    /// re-measured and HNSW considered behind this interface.
    pub hnsw_recommended: bool,
}

// ---------------------------------------------------------------------------
// Recall request / result
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct HybridWeights {
    pub vector: f64,
    pub keyword: f64,
    pub recency: f64,
}

impl Default for HybridWeights {
    fn default() -> Self {
        Self { vector: 0.6, keyword: 0.3, recency: 0.1 }
    }
}

impl HybridWeights {
    fn normalized(&self) -> Result<(f64, f64, f64), String> {
        let parts = [self.vector, self.keyword, self.recency];
        if parts.iter().any(|w| !w.is_finite() || *w < 0.0) {
            return Err("hybrid weights must be finite and >= 0".into());
        }
        // Scale by the max first: 1e308 + 1e308 overflows to inf
        // and every weight / inf silently became 0.
        let max = parts.iter().copied().fold(0.0f64, f64::max);
        if max <= 0.0 {
            return Err("hybrid weights must not all be zero".into());
        }
        let (v, k, r) = (self.vector / max, self.keyword / max, self.recency / max);
        let sum = v + k + r;
        Ok((v / sum, k / sum, r / sum))
    }
}

#[derive(Debug, Clone, Default)]
pub struct RecallFilters {
    /// Exact source match (entry snapshot, or record source with provenance).
    pub source: Option<String>,
    pub since_ms: Option<u64>,
    pub until_ms: Option<u64>,
    /// Record ids to exclude (e.g. caller-known superseded set).
    pub exclude_record_ids: HashSet<String>,
}

#[derive(Debug, Clone)]
pub struct RecallQuery {
    /// Query embedding (any scale; normalized internally). `None` =
    /// keyword+recency only.
    pub vector: Option<Vec<f32>>,
    /// Raw query text for keyword scoring. Empty = vector+recency only.
    pub text: String,
    pub k: usize,
    pub weights: HybridWeights,
    /// Recency half-life; score halves every this many ms of age.
    pub recency_half_life_ms: u64,
    pub now_ms: u64,
    /// Drop hits whose fused score is below this (0.0 = keep all top-k).
    pub min_score: f64,
    pub filters: RecallFilters,
    /// Diversity cap: at most this many chunks of one record in the
    /// result, so one long document cannot crowd out every other
    /// source. `None` = no cap (legacy).
    pub max_per_record: Option<usize>,
}

impl RecallQuery {
    pub fn new(k: usize) -> Self {
        Self {
            vector: None,
            text: String::new(),
            k,
            weights: HybridWeights::default(),
            recency_half_life_ms: 30 * 24 * 60 * 60 * 1_000,
            now_ms: unified_core::now_ms() as u64,
            min_score: 0.0,
            filters: RecallFilters::default(),
            max_per_record: None,
        }
    }
}

/// Provenance carried with every hit.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProvenanceLink {
    pub record_id: String,
    pub chunk_index: u32,
    pub source: String,
    pub ts_ms: u64,
    /// From the provenance record when recall ran against it.
    pub confidence: Option<f32>,
    /// `Some(true)` current, `Some(false)` superseded (only returned
    /// when no provenance filter was applied), `None` unknown.
    pub current: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ScoreBreakdown {
    /// Raw exact cosine, -1.0..=1.0 (0.0 when no query vector).
    pub cosine: f64,
    /// BM25-lite keyword score normalized to the best candidate, 0..=1.
    pub keyword: f64,
    /// Recency decay, 0..=1.
    pub recency: f64,
    /// Weighted fused score used for ranking.
    pub fused: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RecallHit {
    pub provenance: ProvenanceLink,
    pub text: String,
    pub score: ScoreBreakdown,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct RecallReport {
    pub hits: Vec<RecallHit>,
    pub scanned: usize,
    pub excluded_superseded: usize,
    pub excluded_orphan: usize,
    pub excluded_filtered: usize,
}

// ---------------------------------------------------------------------------
// Text normalization / tokenization (fa/ps/en)
// ---------------------------------------------------------------------------

/// Fold Arabic-script variants so Persian/Dari/Pashto text matches
/// across keyboards (Arabic yeh/kaf/teh-marbuta/alef-maksura fold to
/// their Persian forms); strip tatweel and vowel diacritics; ZWNJ
/// becomes a token boundary. User-content processing only: the
/// script literals below are written as unicode escapes so shipped
/// source carries no non-English text.
pub fn normalize_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\u{064A}' | '\u{0649}' => out.push('\u{06CC}'), // arabic yeh / alef maksura -> persian yeh
            '\u{0643}' => out.push('\u{06A9}'),              // arabic kaf -> persian kaf
            '\u{0629}' => out.push('\u{0647}'),              // teh marbuta -> heh
            '\u{0640}' => {}                                 // tatweel
            '\u{064B}'..='\u{0652}' | '\u{0670}' => {}       // diacritics
            '\u{200C}' | '\u{200D}' => out.push(' '),        // ZWNJ/ZWJ
            c => out.extend(c.to_lowercase()),
        }
    }
    out
}

pub fn tokenize(text: &str) -> Vec<String> {
    normalize_text(text)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect()
}

/// Exact cosine of two raw vectors; `None` on dim mismatch / zero norm.
pub fn cosine(a: &[f32], b: &[f32]) -> Option<f64> {
    if a.len() != b.len() || a.is_empty() {
        return None;
    }
    if a.iter().chain(b.iter()).any(|x| !x.is_finite()) {
        return None; // NaN/inf components: no meaningful angle
    }
    let (mut dot, mut na, mut nb) = (0f64, 0f64, 0f64);
    for (x, y) in a.iter().zip(b) {
        let (x, y) = (*x as f64, *y as f64);
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    if na <= 0.0 || nb <= 0.0 || !dot.is_finite() {
        return None;
    }
    Some((dot / (na.sqrt() * nb.sqrt())).clamp(-1.0, 1.0))
}

fn normalize_vector(v: &[f32]) -> Result<Vec<f32>, String> {
    if v.iter().any(|x| !x.is_finite()) {
        return Err("vector contains non-finite component".into());
    }
    let norm = v.iter().map(|x| (*x as f64) * (*x as f64)).sum::<f64>().sqrt();
    if norm <= 0.0 {
        return Err("zero vector cannot be indexed or queried".into());
    }
    Ok(v.iter().map(|x| (*x as f64 / norm) as f32).collect())
}

// ---------------------------------------------------------------------------
// Store
// ---------------------------------------------------------------------------

pub struct VectorStore {
    namespace: EmbeddingNamespace,
    config: VectorStoreConfig,
    entries: Vec<VectorEntry>,
    index: HashMap<(String, u32), usize>,
    est_bytes: usize,
    pub bug_monitor: MonitorSink,
}

impl VectorStore {
    pub fn new(namespace: EmbeddingNamespace) -> Result<Self, String> {
        Self::with_config(namespace, VectorStoreConfig::default())
    }

    pub fn with_config(namespace: EmbeddingNamespace, config: VectorStoreConfig) -> Result<Self, String> {
        namespace.validate()?;
        if namespace.dim > config.max_dim {
            return Err(format!(
                "namespace dim {} exceeds store max_dim {}",
                namespace.dim, config.max_dim
            ));
        }
        if config.max_entries == 0 || config.max_bytes == 0 {
            return Err("vector store capacity caps must be positive".into());
        }
        Ok(Self {
            namespace,
            config,
            entries: Vec::new(),
            index: HashMap::new(),
            est_bytes: 0,
            bug_monitor: MonitorSink::default(),
        })
    }

    pub fn with_monitor(mut self, sink: MonitorSink) -> Self {
        self.bug_monitor = sink;
        self
    }

    pub fn namespace(&self) -> &EmbeddingNamespace {
        &self.namespace
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn stats(&self) -> VectorStoreStats {
        VectorStoreStats {
            entries: self.entries.len(),
            dim: self.namespace.dim,
            est_bytes: self.est_bytes,
            capacity_fraction: self.entries.len() as f64 / self.config.max_entries as f64,
            hnsw_recommended: self.entries.len() >= HNSW_TRIGGER_ENTRIES,
        }
    }

    /// Insert or replace (same record_id + chunk_index). Namespace and
    /// dimension must match the store exactly; capacity caps fail
    /// closed for new keys, upserts always allowed.
    pub fn upsert(&mut self, mut entry: VectorEntry) -> Result<(), String> {
        if entry.record_id.trim().is_empty() {
            return Err("vector entry needs a provenance record_id".into());
        }
        if entry.namespace != self.namespace {
            return Err(format!(
                "namespace mismatch: entry {} vs store {} (re-embed into a new store)",
                entry.namespace.key(),
                self.namespace.key()
            ));
        }
        if entry.vector.len() != self.namespace.dim {
            return Err(format!(
                "vector dim {} != namespace dim {}",
                entry.vector.len(),
                self.namespace.dim
            ));
        }
        entry.vector = normalize_vector(&entry.vector)?;
        let key = entry.key();
        if let Some(&pos) = self.index.get(&key) {
            // Replacement respects the byte cap too: swapping a small
            // entry for a huge text must not unbound memory.
            let new_total = self
                .est_bytes
                .saturating_sub(self.entries[pos].est_bytes())
                .saturating_add(entry.est_bytes());
            if new_total > self.config.max_bytes {
                self.capacity_point("bytes");
                return Err(format!(
                    "vector store byte cap exceeded ({new_total} > {})",
                    self.config.max_bytes
                ));
            }
            self.est_bytes = new_total;
            self.entries[pos] = entry;
            return Ok(());
        }
        if self.entries.len() >= self.config.max_entries {
            self.capacity_point("entries");
            return Err(format!(
                "vector store at capacity ({} entries); exact-scan ceiling reached — \
                 prune, compact, or move to HNSW past {HNSW_TRIGGER_ENTRIES}",
                self.config.max_entries
            ));
        }
        if self.est_bytes.saturating_add(entry.est_bytes()) > self.config.max_bytes {
            self.capacity_point("bytes");
            return Err(format!(
                "vector store byte cap exceeded ({} + {} > {})",
                self.est_bytes,
                entry.est_bytes(),
                self.config.max_bytes
            ));
        }
        self.est_bytes += entry.est_bytes();
        self.index.insert(key, self.entries.len());
        self.entries.push(entry);
        Ok(())
    }

    fn capacity_point(&self, dimension: &str) {
        point(
            &self.bug_monitor,
            EventKind::Storage,
            "vector-store-capacity",
            Outcome::Failed,
            Some(Cause::new("VECTOR_STORE_CAPACITY_CONFIG")),
            None,
            |e| {
                e.detail_text("capacity_dimension", dimension)
                    .detail_int("entries", self.entries.len() as i64)
                    .detail_int("max_entries", self.config.max_entries as i64)
            },
        );
    }

    /// Convenience: embed + index one provenance record via a provider
    /// (lane D seam). Applies the passage prefix; validates the reply.
    pub fn index_record(
        &mut self,
        provider: &dyn EmbeddingProvider,
        record_id: &str,
        text: &str,
        source: &str,
        ts_ms: u64,
    ) -> Result<(), String> {
        if provider.namespace() != &self.namespace {
            return Err(format!(
                "provider namespace {} != store namespace {}",
                provider.namespace().key(),
                self.namespace.key()
            ));
        }
        let input = self.namespace.apply_prefix(EmbedKind::Passage, text);
        let mut vectors = provider.embed(&[input])?;
        if vectors.len() != 1 {
            return Err(format!("embedding provider returned {} vectors for 1 text", vectors.len()));
        }
        self.upsert(VectorEntry {
            record_id: record_id.to_string(),
            chunk_index: 0,
            namespace: self.namespace.clone(),
            text: text.to_string(),
            source: source.to_string(),
            ts_ms,
            vector: vectors.remove(0),
        })
    }

    /// Remove every chunk of a record. Returns chunks removed.
    pub fn remove_record(&mut self, record_id: &str) -> usize {
        let before = self.entries.len();
        self.entries.retain(|e| e.record_id != record_id);
        if self.entries.len() != before {
            self.rebuild_index();
        }
        before - self.entries.len()
    }

    /// Drop entries whose record is superseded or absent in provenance
    /// memory. Returns (removed_superseded, removed_orphan).
    pub fn prune_against_provenance(&mut self, memory: &ProvenanceMemory) -> (usize, usize) {
        let (mut sup, mut orphan) = (0usize, 0usize);
        self.entries.retain(|e| {
            if memory.is_current(&e.record_id) {
                true
            } else if memory.records.iter().any(|r| r.id == e.record_id) {
                sup += 1;
                false
            } else {
                orphan += 1;
                false
            }
        });
        if sup + orphan > 0 {
            self.rebuild_index();
        }
        (sup, orphan)
    }

    fn rebuild_index(&mut self) {
        self.index = self.entries.iter().enumerate().map(|(i, e)| (e.key(), i)).collect();
        self.est_bytes = self.entries.iter().map(VectorEntry::est_bytes).sum();
    }

    // -- Recall ------------------------------------------------------------

    /// Hybrid recall without provenance filtering (hits carry
    /// `current: None`, confidence `None`).
    pub fn recall(&self, query: &RecallQuery) -> Result<RecallReport, String> {
        self.recall_inner(query, None)
    }

    /// Hybrid recall over provenance memory: superseded and orphaned
    /// entries are excluded fail-closed; hits carry the record's
    /// source, timestamp and confidence.
    pub fn recall_with_provenance(
        &self,
        query: &RecallQuery,
        memory: &ProvenanceMemory,
    ) -> Result<RecallReport, String> {
        self.recall_inner(query, Some(memory))
    }

    /// Embed the query text via a provider (query prefix applied),
    /// then hybrid-recall with provenance filtering.
    pub fn recall_text(
        &self,
        provider: &dyn EmbeddingProvider,
        text: &str,
        k: usize,
        memory: &ProvenanceMemory,
    ) -> Result<RecallReport, String> {
        if provider.namespace() != &self.namespace {
            return Err(format!(
                "provider namespace {} != store namespace {}",
                provider.namespace().key(),
                self.namespace.key()
            ));
        }
        let input = self.namespace.apply_prefix(EmbedKind::Query, text);
        let mut vectors = provider.embed(&[input])?;
        if vectors.len() != 1 {
            return Err(format!("embedding provider returned {} vectors for 1 text", vectors.len()));
        }
        let mut query = RecallQuery::new(k);
        query.vector = Some(vectors.remove(0));
        query.text = text.to_string();
        self.recall_with_provenance(&query, memory)
    }

    fn recall_inner(
        &self,
        query: &RecallQuery,
        memory: Option<&ProvenanceMemory>,
    ) -> Result<RecallReport, String> {
        if !query.min_score.is_finite() {
            return Err("recall min_score must be finite".into());
        }
        if query.max_per_record == Some(0) {
            return Err("recall max_per_record must be at least 1 when set".into());
        }
        let (wv, wk, wr) = query.weights.normalized()?;
        let query_vec = match &query.vector {
            Some(v) => {
                if v.len() != self.namespace.dim {
                    return Err(format!(
                        "query vector dim {} != namespace dim {}",
                        v.len(),
                        self.namespace.dim
                    ));
                }
                Some(normalize_vector(v)?)
            }
            None => None,
        };
        let mut report = RecallReport { scanned: self.entries.len(), ..Default::default() };
        if query.k == 0 || self.entries.is_empty() {
            return Ok(report);
        }

        // Candidate selection + provenance gate.
        let records: HashMap<&str, &crate::checkpoint::MemoryRecord> = memory
            .map(|m| m.records.iter().map(|r| (r.id.as_str(), r)).collect())
            .unwrap_or_default();
        let mut candidates: Vec<&VectorEntry> = Vec::new();
        for entry in &self.entries {
            if query.filters.exclude_record_ids.contains(&entry.record_id) {
                report.excluded_filtered += 1;
                continue;
            }
            if let Some(m) = memory {
                match records.get(entry.record_id.as_str()) {
                    None => {
                        report.excluded_orphan += 1;
                        continue;
                    }
                    Some(_) if !m.is_current(&entry.record_id) => {
                        report.excluded_superseded += 1;
                        continue;
                    }
                    Some(_) => {}
                }
            }
            let (source, ts_ms) = match records.get(entry.record_id.as_str()) {
                Some(r) => (r.source.as_str(), r.ts_ms),
                None => (entry.source.as_str(), entry.ts_ms),
            };
            if query.filters.source.as_deref().is_some_and(|s| s != source)
                || query.filters.since_ms.is_some_and(|t| ts_ms < t)
                || query.filters.until_ms.is_some_and(|t| ts_ms > t)
            {
                report.excluded_filtered += 1;
                continue;
            }
            candidates.push(entry);
        }

        // BM25-lite keyword scores over candidates.
        let query_tokens = tokenize(&query.text);
        let keyword_raw = bm25_scores(&candidates, &query_tokens);
        let keyword_max = keyword_raw.iter().copied().fold(0f64, f64::max);

        let mut hits: Vec<RecallHit> = candidates
            .iter()
            .zip(&keyword_raw)
            .map(|(entry, &kw_raw)| {
                let cos = query_vec
                    .as_ref()
                    .map(|qv| {
                        qv.iter()
                            .zip(&entry.vector)
                            .map(|(a, b)| *a as f64 * *b as f64)
                            .sum::<f64>()
                            .clamp(-1.0, 1.0)
                    })
                    .unwrap_or(0.0);
                let keyword = if keyword_max > 0.0 { kw_raw / keyword_max } else { 0.0 };
                let record = records.get(entry.record_id.as_str());
                let ts_ms = record.map(|r| r.ts_ms).unwrap_or(entry.ts_ms);
                let recency = recency_score(ts_ms, query.now_ms, query.recency_half_life_ms);
                // Negative cosine contributes nothing; breakdown keeps raw.
                let fused = wv * cos.max(0.0) + wk * keyword + wr * recency;
                RecallHit {
                    provenance: ProvenanceLink {
                        record_id: entry.record_id.clone(),
                        chunk_index: entry.chunk_index,
                        source: record.map(|r| r.source.clone()).unwrap_or_else(|| entry.source.clone()),
                        ts_ms,
                        confidence: record.map(|r| r.confidence),
                        current: memory.map(|m| m.is_current(&entry.record_id)),
                    },
                    text: entry.text.clone(),
                    score: ScoreBreakdown { cosine: cos, keyword, recency, fused },
                }
            })
            .filter(|h| h.score.fused >= query.min_score)
            .collect();

        // Deterministic order: fused desc, cosine desc, newest, id.
        hits.sort_by(|a, b| {
            b.score
                .fused
                .partial_cmp(&a.score.fused)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| {
                    b.score.cosine.partial_cmp(&a.score.cosine).unwrap_or(std::cmp::Ordering::Equal)
                })
                .then_with(|| b.provenance.ts_ms.cmp(&a.provenance.ts_ms))
                .then_with(|| a.provenance.record_id.cmp(&b.provenance.record_id))
                .then_with(|| a.provenance.chunk_index.cmp(&b.provenance.chunk_index))
        });
        if let Some(cap) = query.max_per_record {
            let mut per_record: HashMap<String, usize> = HashMap::new();
            hits.retain(|h| {
                let count = per_record.entry(h.provenance.record_id.clone()).or_insert(0);
                *count += 1;
                *count <= cap
            });
        }
        hits.truncate(query.k);
        report.hits = hits;
        Ok(report)
    }

    // -- Persistence ---------------------------------------------------------

    /// Append one entry as a JSONL row (creating dirs/file lazily).
    /// The entry must already be in the store (normalized form wins).
    pub fn append_jsonl(&self, path: &Path, record_id: &str, chunk_index: u32) -> Result<(), String> {
        let entry = self
            .index
            .get(&(record_id.to_string(), chunk_index))
            .map(|&i| &self.entries[i])
            .ok_or_else(|| format!("no vector entry for {record_id}#{chunk_index}"))?;
        let line = serde_json::to_string(entry).map_err(|e| format!("serialize vector entry: {e}"))?;
        write_append(path, &format!("{line}\n")).map_err(|e| {
            self.io_point("vector-append-jsonl");
            e
        })
    }

    /// Rewrite the whole store as JSONL (atomic temp+rename).
    pub fn save_jsonl(&self, path: &Path) -> Result<(), String> {
        let mut out = String::new();
        for entry in &self.entries {
            out.push_str(&serde_json::to_string(entry).map_err(|e| format!("serialize: {e}"))?);
            out.push('\n');
        }
        atomic_write(path, out.as_bytes()).map_err(|e| {
            self.io_point("vector-save-jsonl");
            e
        })
    }

    /// Load JSONL into a fresh store. Rows of a foreign namespace are
    /// skipped and counted (never mixed); a torn final line is
    /// tolerated, a corrupt middle line is an error. Last row wins
    /// per record+chunk. Returns (store, skipped_foreign, torn_tail).
    pub fn load_jsonl(
        path: &Path,
        namespace: EmbeddingNamespace,
        config: VectorStoreConfig,
    ) -> Result<(Self, usize, bool), String> {
        let bytes = match read_bounded_file(path, load_cap_bytes(&config)) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(format!("read {}: {e}", path.display())),
        };
        let text = String::from_utf8(bytes)
            .map_err(|e| format!("read {}: invalid UTF-8: {e}", path.display()))?;
        let mut store = Self::with_config(namespace, config)?;
        let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        let (mut skipped_foreign, mut torn_tail) = (0usize, false);
        for (i, line) in lines.iter().enumerate() {
            let entry: VectorEntry = match serde_json::from_str(line) {
                Ok(e) => e,
                Err(e) if i + 1 == lines.len() => {
                    torn_tail = true;
                    let _ = e;
                    break;
                }
                Err(e) => return Err(format!("corrupt vectors.jsonl line {}: {e}", i + 1)),
            };
            if entry.namespace != store.namespace {
                skipped_foreign += 1;
                continue;
            }
            store.upsert(entry)?;
        }
        Ok((store, skipped_foreign, torn_tail))
    }

    /// Compact binary sidecar: `UVEC` v1 + header JSON + per-entry
    /// meta JSON + raw f32-LE vector + SHA-256 hex trailer.
    pub fn save_binary(&self, path: &Path) -> Result<(), String> {
        let header = serde_json::json!({
            "namespace": self.namespace,
            "count": self.entries.len(),
        });
        let header = serde_json::to_vec(&header).map_err(|e| format!("serialize header: {e}"))?;
        let mut buf = Vec::new();
        buf.extend_from_slice(BINARY_MAGIC);
        buf.push(BINARY_VERSION);
        buf.extend_from_slice(&(header.len() as u32).to_le_bytes());
        buf.extend_from_slice(&header);
        for entry in &self.entries {
            let meta = serde_json::json!({
                "record_id": entry.record_id,
                "chunk_index": entry.chunk_index,
                "text": entry.text,
                "source": entry.source,
                "ts_ms": entry.ts_ms,
            });
            let meta = serde_json::to_vec(&meta).map_err(|e| format!("serialize meta: {e}"))?;
            buf.extend_from_slice(&(meta.len() as u32).to_le_bytes());
            buf.extend_from_slice(&meta);
            for x in &entry.vector {
                buf.extend_from_slice(&x.to_le_bytes());
            }
        }
        let digest = unified_core::bug_monitor::sha256_hex(&buf);
        buf.extend_from_slice(digest.as_bytes());
        atomic_write(path, &buf).map_err(|e| {
            self.io_point("vector-save-binary");
            e
        })
    }

    /// Load the binary sidecar; checksum/magic/version/namespace
    /// mismatch is rejected fail-closed. Missing file = empty store.
    pub fn load_binary(
        path: &Path,
        namespace: EmbeddingNamespace,
        config: VectorStoreConfig,
    ) -> Result<Self, String> {
        let buf = match read_bounded_file(path, load_cap_bytes(&config)) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Self::with_config(namespace, config);
            }
            Err(e) => return Err(format!("read {}: {e}", path.display())),
        };
        if buf.len() < 4 + 1 + 4 + 64 || &buf[..4] != BINARY_MAGIC {
            return Err("not a UVEC binary vector file".into());
        }
        if buf[4] != BINARY_VERSION {
            return Err(format!("unsupported UVEC version {}", buf[4]));
        }
        let (payload, trailer) = buf.split_at(buf.len() - 64);
        let expected = unified_core::bug_monitor::sha256_hex(payload);
        if trailer != expected.as_bytes() {
            return Err("UVEC checksum mismatch: file corrupt or tampered".into());
        }
        let mut pos = 5usize;
        let take_u32 = |buf: &[u8], pos: &mut usize| -> Result<u32, String> {
            let bytes = buf.get(*pos..*pos + 4).ok_or("UVEC truncated")?;
            *pos += 4;
            Ok(u32::from_le_bytes(bytes.try_into().unwrap()))
        };
        let header_len = take_u32(payload, &mut pos)? as usize;
        let header_bytes = payload.get(pos..pos + header_len).ok_or("UVEC truncated header")?;
        pos += header_len;
        let header: serde_json::Value =
            serde_json::from_slice(header_bytes).map_err(|e| format!("UVEC header: {e}"))?;
        let file_ns: EmbeddingNamespace = serde_json::from_value(header["namespace"].clone())
            .map_err(|e| format!("UVEC namespace: {e}"))?;
        if file_ns != namespace {
            return Err(format!(
                "UVEC namespace {} != requested {} (re-embed into a new store)",
                file_ns.key(),
                namespace.key()
            ));
        }
        let count = header["count"].as_u64().ok_or("UVEC header missing count")? as usize;
        let mut store = Self::with_config(namespace, config)?;
        for _ in 0..count {
            let meta_len = take_u32(payload, &mut pos)? as usize;
            let meta_bytes = payload.get(pos..pos + meta_len).ok_or("UVEC truncated meta")?;
            pos += meta_len;
            let meta: serde_json::Value =
                serde_json::from_slice(meta_bytes).map_err(|e| format!("UVEC meta: {e}"))?;
            let dim = store.namespace.dim;
            let vec_bytes = payload.get(pos..pos + dim * 4).ok_or("UVEC truncated vector")?;
            pos += dim * 4;
            let vector: Vec<f32> = vec_bytes
                .chunks_exact(4)
                .map(|c| f32::from_le_bytes(c.try_into().unwrap()))
                .collect();
            // Strict meta: silently defaulting missing fields or
            // truncating chunk_index corrupts provenance identity.
            let chunk_index = meta["chunk_index"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or("UVEC meta chunk_index")?;
            store.upsert(VectorEntry {
                record_id: meta["record_id"].as_str().ok_or("UVEC meta record_id")?.to_string(),
                chunk_index,
                namespace: store.namespace.clone(),
                text: meta["text"].as_str().ok_or("UVEC meta text")?.to_string(),
                source: meta["source"].as_str().ok_or("UVEC meta source")?.to_string(),
                ts_ms: meta["ts_ms"].as_u64().ok_or("UVEC meta ts_ms")?,
                vector,
            })?;
        }
        if pos != payload.len() {
            return Err("UVEC trailing bytes after last entry".into());
        }
        if store.len() != count {
            return Err(format!(
                "UVEC header count {count} but {} distinct entries (duplicates in file)",
                store.len()
            ));
        }
        Ok(store)
    }

    fn io_point(&self, operation: &str) {
        point(
            &self.bug_monitor,
            EventKind::Storage,
            operation,
            Outcome::Failed,
            Some(Cause::new("VECTOR_STORE_FILE_IO")),
            None,
            |e| e.detail_int("entries", self.entries.len() as i64),
        );
    }
}

/// Default store paths inside a data dir (nothing created).
pub fn default_paths(data_dir: &Path) -> (PathBuf, PathBuf) {
    (data_dir.join("vectors.jsonl"), data_dir.join("vectors.uvec"))
}

fn recency_score(ts_ms: u64, now_ms: u64, half_life_ms: u64) -> f64 {
    if half_life_ms == 0 || ts_ms >= now_ms {
        return 1.0;
    }
    0.5f64.powf((now_ms - ts_ms) as f64 / half_life_ms as f64)
}

/// BM25-lite over candidate texts for the query tokens.
fn bm25_scores(candidates: &[&VectorEntry], query_tokens: &[String]) -> Vec<f64> {
    if query_tokens.is_empty() || candidates.is_empty() {
        return vec![0.0; candidates.len()];
    }
    let docs: Vec<Vec<String>> = candidates.iter().map(|e| tokenize(&e.text)).collect();
    let n = docs.len() as f64;
    let avg_len = docs.iter().map(|d| d.len()).sum::<usize>() as f64 / n;
    let mut df: HashMap<&str, usize> = HashMap::new();
    for doc in &docs {
        for tok in doc.iter().collect::<HashSet<_>>() {
            *df.entry(tok.as_str()).or_default() += 1;
        }
    }
    let (k1, b) = (1.2f64, 0.75f64);
    docs.iter()
        .map(|doc| {
            let mut tf: HashMap<&str, usize> = HashMap::new();
            for tok in doc {
                *tf.entry(tok.as_str()).or_default() += 1;
            }
            query_tokens
                .iter()
                .map(|qt| {
                    let f = *tf.get(qt.as_str()).unwrap_or(&0) as f64;
                    if f == 0.0 {
                        return 0.0;
                    }
                    let d = *df.get(qt.as_str()).unwrap_or(&0) as f64;
                    let idf = (1.0 + (n - d + 0.5) / (d + 0.5)).ln();
                    let denom = f + k1 * (1.0 - b + b * doc.len() as f64 / avg_len.max(1.0));
                    idf * (f * (k1 + 1.0)) / denom
                })
                .sum()
        })
        .collect()
}

fn write_append(path: &Path, text: &str) -> Result<(), String> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| format!("create dir {}: {e}", parent.display()))?;
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| format!("open {}: {e}", path.display()))?;
    f.write_all(text.as_bytes()).map_err(|e| format!("append {}: {e}", path.display()))
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| format!("create dir {}: {e}", parent.display()))?;
    }
    static TMP_COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let tmp = path.with_extension(format!("tmp-{}-{n}", std::process::id()));
    {
        let mut f = std::fs::File::create(&tmp).map_err(|e| format!("create {}: {e}", tmp.display()))?;
        f.write_all(bytes)
            .and_then(|()| f.sync_all())
            .map_err(|e| format!("write {}: {e}", tmp.display()))?;
    }
    if std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(path);
        std::fs::rename(&tmp, path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("rename to {}: {e}", path.display())
        })?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Tests: synthetic vectors + fa/ps fixtures. No live model is claimed.
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn ns(dim: usize) -> EmbeddingNamespace {
        EmbeddingNamespace::new("synthetic-test", dim, "mean", "e5").unwrap()
    }

    fn entry(id: &str, text: &str, ts: u64, vector: Vec<f32>) -> VectorEntry {
        VectorEntry {
            record_id: id.into(),
            chunk_index: 0,
            namespace: ns(vector.len()),
            text: text.into(),
            source: "test".into(),
            ts_ms: ts,
            vector,
        }
    }

    fn tmpdir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "unified-vector-{tag}-{}-{}",
            std::process::id(),
            unified_core::now_ms()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn exact_cosine_ranks_nearest_first() {
        let mut store = VectorStore::new(ns(3)).unwrap();
        store.upsert(entry("a", "alpha", 100, vec![1.0, 0.0, 0.0])).unwrap();
        store.upsert(entry("b", "beta", 100, vec![0.0, 1.0, 0.0])).unwrap();
        store.upsert(entry("c", "gamma", 100, vec![0.8, 0.6, 0.0])).unwrap();
        let mut q = RecallQuery::new(3);
        q.vector = Some(vec![2.0, 0.0, 0.0]); // scale must not matter
        q.now_ms = 100;
        q.weights = HybridWeights { vector: 1.0, keyword: 0.0, recency: 0.0 };
        let report = store.recall(&q).unwrap();
        let ids: Vec<&str> = report.hits.iter().map(|h| h.provenance.record_id.as_str()).collect();
        assert_eq!(ids, ["a", "c", "b"]);
        assert!((report.hits[0].score.cosine - 1.0).abs() < 1e-6);
        assert!((report.hits[1].score.cosine - 0.8).abs() < 1e-6);
        assert_eq!(cosine(&[1.0, 0.0], &[0.0, 1.0]), Some(0.0));
        assert_eq!(cosine(&[0.0, 0.0], &[1.0, 0.0]), None);
    }

    #[test]
    fn namespace_dim_and_zero_vector_rejected() {
        let mut store = VectorStore::new(ns(2)).unwrap();
        let mut foreign = entry("x", "t", 1, vec![1.0, 0.0]);
        foreign.namespace = EmbeddingNamespace::new("other-model", 2, "mean", "none").unwrap();
        assert!(store.upsert(foreign).is_err(), "mixed vector spaces must fail");
        assert!(store.upsert(entry("y", "t", 1, vec![1.0, 0.0, 0.0])).is_err());
        assert!(store.upsert(entry("z", "t", 1, vec![0.0, 0.0])).is_err());
        assert!(store.upsert(entry("w", "t", 1, vec![f32::NAN, 0.0])).is_err());
        assert!(store.is_empty());
    }

    #[test]
    fn capacity_guard_fails_closed_but_upsert_allowed() {
        let config = VectorStoreConfig { max_entries: 2, max_dim: 8, max_bytes: 1_000_000 };
        let mut store = VectorStore::with_config(ns(2), config).unwrap();
        store.upsert(entry("a", "t", 1, vec![1.0, 0.0])).unwrap();
        store.upsert(entry("b", "t", 1, vec![0.0, 1.0])).unwrap();
        assert!(store.upsert(entry("c", "t", 1, vec![1.0, 1.0])).is_err());
        store.upsert(entry("a", "corrected", 2, vec![0.0, 1.0])).unwrap();
        assert_eq!(store.len(), 2);
        assert!(!store.stats().hnsw_recommended);
        assert_eq!(HNSW_TRIGGER_ENTRIES, 100_000);
    }

    #[test]
    fn hybrid_keyword_recency_and_fa_ps_tokenization() {
        // fa fixture with Arabic-keyboard \u{64A}/\u{643} + ZWNJ; query in Persian forms.
        assert_eq!(tokenize("\u{645}\u{64A}‌\u{634}\u{648}\u{62F} \u{643}\u{62A}\u{627}\u{628}"), ["\u{645}\u{6CC}", "\u{634}\u{648}\u{62F}", "\u{6A9}\u{62A}\u{627}\u{628}"]);
        // ps fixture: Pashto-specific letters survive normalization.
        assert_eq!(tokenize("\u{69A}\u{648}\u{648}\u{646}\u{681}\u{6CC} \u{67E}\u{647} \u{6A9}\u{627}\u{628}\u{644} \u{6A9}\u{6D0} \u{62F}\u{6CC}"), ["\u{69A}\u{648}\u{648}\u{646}\u{681}\u{6CC}", "\u{67E}\u{647}", "\u{6A9}\u{627}\u{628}\u{644}", "\u{6A9}\u{6D0}", "\u{62F}\u{6CC}"]);

        let mut store = VectorStore::new(ns(2)).unwrap();
        store
            .upsert(entry("fa", "\u{642}\u{64A}\u{645}\u{62A} \u{637}\u{644}\u{627} \u{62F}\u{631} \u{628}\u{627}\u{632}\u{627}\u{631} \u{643}\u{627}\u{628}\u{644} \u{627}\u{645}\u{631}\u{648}\u{632} \u{628}\u{627}\u{644}\u{627} \u{631}\u{641}\u{62A}", 1_000, vec![1.0, 0.0]))
            .unwrap();
        store
            .upsert(entry("ps", "\u{62F} \u{633}\u{631}\u{648} \u{632}\u{631}\u{648} \u{628}\u{64A}\u{647} \u{67E}\u{647} \u{6A9}\u{627}\u{628}\u{644} \u{6A9}\u{6D0} \u{644}\u{648}\u{693}\u{647} \u{634}\u{648}\u{647}", 1_000, vec![0.0, 1.0]))
            .unwrap();
        store.upsert(entry("en", "unrelated weather note", 1_000, vec![0.0, 1.0])).unwrap();

        let mut q = RecallQuery::new(3);
        q.text = "\u{642}\u{6CC}\u{645}\u{62A} \u{637}\u{644}\u{627} \u{6A9}\u{627}\u{628}\u{644}".into();
        q.now_ms = 1_000;
        q.weights = HybridWeights { vector: 0.0, keyword: 1.0, recency: 0.0 };
        let report = store.recall(&q).unwrap();
        assert_eq!(report.hits[0].provenance.record_id, "fa");
        assert!(report.hits[0].score.keyword > 0.99);

        // Recency: identical vectors/text, newer wins when weighted.
        let mut store2 = VectorStore::new(ns(2)).unwrap();
        store2.upsert(entry("old", "same", 0, vec![1.0, 0.0])).unwrap();
        store2.upsert(entry("new", "same", 10_000, vec![1.0, 0.0])).unwrap();
        let mut q2 = RecallQuery::new(2);
        q2.vector = Some(vec![1.0, 0.0]);
        q2.now_ms = 10_000;
        q2.recency_half_life_ms = 10_000;
        let hits = store2.recall(&q2).unwrap().hits;
        assert_eq!(hits[0].provenance.record_id, "new");
        assert!((hits[1].score.recency - 0.5).abs() < 1e-9);
    }

    #[test]
    fn provenance_recall_excludes_superseded_and_orphans() {
        let mut memory = ProvenanceMemory::new();
        memory.record_at("r1", "fact", "\u{646}\u{631}\u{62E} \u{62F}\u{627}\u{644}\u{631} \u{6F7}\u{6F0} \u{627}\u{641}\u{63A}\u{627}\u{646}\u{6CC}", "user", 0.9, 100, None).unwrap();
        memory.record_at("r2", "fact", "\u{646}\u{631}\u{62E} \u{62F}\u{627}\u{644}\u{631} \u{6F7}\u{6F2} \u{627}\u{641}\u{63A}\u{627}\u{646}\u{6CC}", "user", 0.95, 200, Some("r1")).unwrap();
        let mut store = VectorStore::new(ns(2)).unwrap();
        store.upsert(entry("r1", "\u{646}\u{631}\u{62E} \u{62F}\u{627}\u{644}\u{631} \u{6F7}\u{6F0}", 100, vec![1.0, 0.0])).unwrap();
        store.upsert(entry("r2", "\u{646}\u{631}\u{62E} \u{62F}\u{627}\u{644}\u{631} \u{6F7}\u{6F2}", 200, vec![0.9, 0.1])).unwrap();
        store.upsert(entry("ghost", "orphan", 200, vec![1.0, 0.0])).unwrap();

        let mut q = RecallQuery::new(5);
        q.vector = Some(vec![1.0, 0.0]);
        q.now_ms = 200;
        let report = store.recall_with_provenance(&q, &memory).unwrap();
        assert_eq!(report.hits.len(), 1);
        assert_eq!(report.hits[0].provenance.record_id, "r2");
        assert_eq!(report.hits[0].provenance.confidence, Some(0.95));
        assert_eq!(report.hits[0].provenance.current, Some(true));
        assert_eq!(report.excluded_superseded, 1);
        assert_eq!(report.excluded_orphan, 1);

        let (sup, orphan) = store.prune_against_provenance(&memory);
        assert_eq!((sup, orphan), (1, 1));
        assert_eq!(store.len(), 1);
    }

    #[test]
    fn jsonl_and_binary_round_trip_with_guards() {
        let dir = tmpdir("roundtrip");
        let (jsonl, binary) = default_paths(&dir);
        let mut store = VectorStore::new(ns(3)).unwrap();
        store.upsert(entry("a", "\u{633}\u{644}\u{627}\u{645} \u{62F}\u{646}\u{6CC}\u{627}", 10, vec![3.0, 4.0, 0.0])).unwrap();
        store.upsert(entry("b", "\u{69A}\u{647} \u{631}\u{627}\u{63A}\u{644}\u{627}\u{633}\u{62A}", 20, vec![0.0, 0.0, 5.0])).unwrap();
        assert!(!dir.exists(), "no writes before explicit save");

        store.save_jsonl(&jsonl).unwrap();
        // Foreign-namespace row + torn tail must not poison the load.
        let mut foreign = entry("f", "x", 1, vec![1.0, 0.0, 0.0]);
        foreign.namespace = EmbeddingNamespace::new("other", 3, "cls", "none").unwrap();
        let mut raw = std::fs::read_to_string(&jsonl).unwrap();
        raw.push_str(&serde_json::to_string(&foreign).unwrap());
        raw.push_str("\n{\"record_id\":\"torn\"");
        std::fs::write(&jsonl, raw).unwrap();
        let (loaded, skipped, torn) =
            VectorStore::load_jsonl(&jsonl, ns(3), VectorStoreConfig::default()).unwrap();
        assert_eq!((loaded.len(), skipped, torn), (2, 1, true));

        store.save_binary(&binary).unwrap();
        let loaded = VectorStore::load_binary(&binary, ns(3), VectorStoreConfig::default()).unwrap();
        assert_eq!(loaded.len(), 2);
        let mut q = RecallQuery::new(1);
        q.vector = Some(vec![3.0, 4.0, 0.0]);
        q.now_ms = 20;
        assert_eq!(loaded.recall(&q).unwrap().hits[0].provenance.record_id, "a");

        // Corrupt one payload byte: checksum rejects fail-closed.
        let mut bytes = std::fs::read(&binary).unwrap();
        bytes[20] ^= 0xFF;
        std::fs::write(&binary, bytes).unwrap();
        assert!(VectorStore::load_binary(&binary, ns(3), VectorStoreConfig::default()).is_err());
        // Missing file = empty store, creates nothing.
        let missing = dir.join("nope.uvec");
        assert!(VectorStore::load_binary(&missing, ns(3), VectorStoreConfig::default())
            .unwrap()
            .is_empty());
        assert!(!missing.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    struct FakeProvider(EmbeddingNamespace);
    impl EmbeddingProvider for FakeProvider {
        fn namespace(&self) -> &EmbeddingNamespace {
            &self.0
        }
        fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
            // Deterministic synthetic embedding; asserts prefix seam.
            Ok(texts
                .iter()
                .map(|t| {
                    assert!(t.starts_with("query: ") || t.starts_with("passage: "), "prefix: {t}");
                    vec![t.len() as f32, 1.0]
                })
                .collect())
        }
    }

    #[test]
    fn provider_seam_applies_prefixes_and_checks_namespace() {
        let provider = FakeProvider(ns(2));
        let mut memory = ProvenanceMemory::new();
        memory.record_at("r1", "fact", "\u{645}\u{62A}\u{646} \u{646}\u{645}\u{648}\u{646}\u{647}", "user", 0.8, 100, None).unwrap();
        let mut store = VectorStore::new(ns(2)).unwrap();
        store.index_record(&provider, "r1", "\u{645}\u{62A}\u{646} \u{646}\u{645}\u{648}\u{646}\u{647}", "user", 100).unwrap();
        let report = store.recall_text(&provider, "\u{645}\u{62A}\u{646}", 5, &memory).unwrap();
        assert_eq!(report.hits[0].provenance.record_id, "r1");

        let wrong = FakeProvider(EmbeddingNamespace::new("other", 2, "mean", "e5").unwrap());
        assert!(store.index_record(&wrong, "r1", "x", "user", 100).is_err());
        assert_eq!(ns(2).apply_prefix(EmbedKind::Query, "\u{633}\u{644}\u{627}\u{645}"), "query: \u{633}\u{644}\u{627}\u{645}");
    }

    // ---- Wave 11 adversarial tests ----

    #[test]
    fn wave11_recall_diversity_cap_and_nan_min_score() {
        let mut store = VectorStore::new(ns(2)).unwrap();
        for chunk in 0..4u32 {
            let mut e = entry("long-doc", "alpha beta", 100, vec![1.0, 0.0]);
            e.chunk_index = chunk;
            store.upsert(e).unwrap();
        }
        store.upsert(entry("other", "alpha beta", 100, vec![0.9, 0.1])).unwrap();
        let mut q = RecallQuery::new(5);
        q.vector = Some(vec![1.0, 0.0]);
        q.now_ms = 100;
        q.max_per_record = Some(1);
        let report = store.recall(&q).unwrap();
        let ids: Vec<&str> = report.hits.iter().map(|h| h.provenance.record_id.as_str()).collect();
        assert_eq!(ids.iter().filter(|id| **id == "long-doc").count(), 1, "diversity cap: {ids:?}");
        assert!(ids.contains(&"other"));
        q.min_score = f64::NAN;
        assert!(store.recall(&q).is_err(), "NaN min_score must error, not filter all");
        q.min_score = 0.0;
        q.max_per_record = Some(0);
        assert!(store.recall(&q).is_err());
    }
}
