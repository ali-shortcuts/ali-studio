//! agent-brain: the unified agent's OWN native learned brain.
//!
//! What this is, honestly:
//! - A small neural network (hashed token + character-trigram embedding bag -> MLP ->
//!   section softmax head + tool multi-label head + skill multi-label head)
//!   whose parameters are trained by gradient descent (hand-written
//!   backpropagation + Adam) in pure Rust, on a curated in-project dataset.
//! - NO external model weights are imported, embedded, or downloaded.
//!   Website/API models remain optional external brains reached through the
//!   gateway/website sections; this crate is the local router/planner that
//!   decides section, skills, tools, and plan shape before any such call.
//! - It is a router/planner, not a general language model: it cannot chat,
//!   write prose, or reason beyond intent -> section/skill/tool/plan
//!   selection and plan scoring. Claims beyond that would be false.
//!
//! Continuous learning: `update_from_outcome` performs bounded supervised
//! gradient steps from a real run outcome (success reinforces the correct
//! routing, failure with the correct label corrects it). Failure without a
//! correct label is refused: the brain does not invent its own ground truth.

pub mod behavior;
pub mod data;
pub mod scenarios;

use data::{Example, SECTIONS, SKILLS, TOOLS};
use std::collections::BTreeSet;
use std::fmt;
use std::path::Path;

// Wave 19 wide (round 9) architecture scale-up, exact count:
// embeddings 8192x48=393,216 + W1 48x96=4,608 + b1 96 +
// section head 96x10+10=970 + tool head 96x37+37=3,589 +
// skill head 96x27+27=2,619  =>  N_PARAMS = 405,098
// (was 137,994 at 4096x32/64). Embedding parameters are sparse
// (only touched buckets move), so most of the growth is cheap;
// the dense trunk grows 64 -> 96 hidden units. Weights file is
// 405,098x4 + 56 = 1,620,448 bytes. Still no external weights.
pub const EMB_BUCKETS: usize = 8192;
pub const EMB_DIM: usize = 48;
pub const HIDDEN: usize = 96;
pub const N_SECTIONS: usize = 10;
pub const N_TOOLS: usize = 37;
pub const N_SKILLS: usize = 27;

// Parameter layout in one flat vector:
// [embeddings EMB_BUCKETS*EMB_DIM][W1 EMB_DIM*HIDDEN][b1 HIDDEN]
// [Ws HIDDEN*N_SECTIONS][bs][Wt HIDDEN*N_TOOLS][bt][Wk HIDDEN*N_SKILLS][bk]
const OFF_EMB: usize = 0;
const OFF_W1: usize = OFF_EMB + EMB_BUCKETS * EMB_DIM;
const OFF_B1: usize = OFF_W1 + EMB_DIM * HIDDEN;
const OFF_WS: usize = OFF_B1 + HIDDEN;
const OFF_BS: usize = OFF_WS + HIDDEN * N_SECTIONS;
const OFF_WT: usize = OFF_BS + N_SECTIONS;
const OFF_BT: usize = OFF_WT + HIDDEN * N_TOOLS;
const OFF_WK: usize = OFF_BT + N_TOOLS;
const OFF_BK: usize = OFF_WK + HIDDEN * N_SKILLS;
pub const N_PARAMS: usize = OFF_BK + N_SKILLS;

const MAGIC: &[u8; 4] = b"AGB1";
// v7 (wave 19 wide): round-9 wide curriculum + scaled
// architecture (8192x48 embeddings, 96 hidden, 405,098 params).
// Persisted older weights are rejected by from_bytes (version and
// dimension checks), so the shipped binary retrains natively
// instead of silently keeping stale weights.
const FORMAT_VERSION: u32 = 7;

#[derive(Debug, Clone, PartialEq)]
pub enum BrainError {
    UnknownSection(String),
    UnknownTool(String),
    UnknownSkill(String),
    MissingCorrectLabel,
    EmptyCandidates,
    InvalidPreferencePair(String),
    ParamMismatch(String),
    BadWeightsFile(String),
    Io(String),
}
impl fmt::Display for BrainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BrainError::UnknownSection(s) => write!(f, "unknown section: {s}"),
            BrainError::UnknownTool(s) => write!(f, "unknown tool: {s}"),
            BrainError::UnknownSkill(s) => write!(f, "unknown skill: {s}"),
            BrainError::MissingCorrectLabel => write!(
                f,
                "failed run supplied no correct section; refusing to invent ground truth"
            ),
            BrainError::EmptyCandidates => write!(f, "no candidate brains to average"),
            BrainError::InvalidPreferencePair(s) => {
                write!(f, "invalid preference pair: {s}")
            }
            BrainError::ParamMismatch(s) => write!(f, "parameter mismatch: {s}"),
            BrainError::BadWeightsFile(s) => write!(f, "bad weights file: {s}"),
            BrainError::Io(s) => write!(f, "io error: {s}"),
        }
    }
}
impl std::error::Error for BrainError {}

/// Deterministic xorshift64* RNG (no external crates).
struct Rng(u64);
impl Rng {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn uniform(&mut self, scale: f32) -> f32 {
        let u = (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32; // [0,1)
        (u * 2.0 - 1.0) * scale
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }
}

/// Wave 21: touched embedding buckets as bitmap + list. The old
/// `BTreeSet` insert per feature per example (plus string
/// `contains` label scans every epoch) made first-run curriculum
/// training ~0.71 ms/example over ~305k example-passes - the
/// >60 s "brain predict hang" on a fresh data dir. Same set
/// semantics, O(1) insert, reusable across batches.
struct Touched {
    seen: Vec<bool>,
    list: Vec<usize>,
}
impl Touched {
    fn new() -> Self {
        Self { seen: vec![false; EMB_BUCKETS], list: Vec::with_capacity(1024) }
    }
    fn insert(&mut self, b: usize) {
        if !self.seen[b] {
            self.seen[b] = true;
            self.list.push(b);
        }
    }
    fn clear(&mut self) {
        for &b in &self.list {
            self.seen[b] = false;
        }
        self.list.clear();
    }
    fn iter(&self) -> std::slice::Iter<'_, usize> {
        self.list.iter()
    }
}

/// `f32::clamp` passes NaN straight through, so every caller-side
/// clamp in this crate used to let a NaN reward / weight / lr /
/// beta / gamma / decay / tolerance flow into gradients and
/// silently poison all parameters (the brain then failed its own
/// `from_bytes` non-finite check), and a NaN gate tolerance made
/// `after + tol < before` always false, bypassing gated rollback.
/// This clamp maps NaN to a documented neutral fallback instead;
/// infinities still clamp to the range ends, as before.
fn finite_clamp(v: f32, lo: f32, hi: f32, fallback: f32) -> f32 {
    if v.is_nan() { fallback } else { v.clamp(lo, hi) }
}

/// Precomputed label indices/masks for one example, cached once
/// per dataset instead of rescanning name tables every epoch.
#[derive(Clone, Copy)]
struct Labels {
    sec: usize,
    tools: u64,
    skills: u32,
    weight: f32,
}
impl Labels {
    fn of(ex: &Example) -> Labels {
        let mut tools = 0u64;
        for t in ex.tools {
            if let Some(i) = data::tool_index(t) {
                tools |= 1u64 << i;
            }
        }
        let mut skills = 0u32;
        for s in ex.skills {
            if let Some(i) = data::skill_index(s) {
                skills |= 1u32 << i;
            }
        }
        Labels {
            sec: data::section_index(ex.section).expect("dataset section valid"),
            tools,
            skills,
            weight: finite_clamp(ex.weight, 0.1, 4.0, 1.0),
        }
    }
}

/// Lowercase alphanumeric tokens, Unicode-aware (wave 12): Persian
/// request DATA tokenises into real tokens instead of being dropped
/// as separators. Product/UI strings stay English-only; this is about
/// understanding the user's own request language. ZWNJ and punctuation
/// are separators.
pub fn tokenize(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            cur.extend(ch.to_lowercase());
        } else if !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn hash_bucket(s: &str) -> usize {
    // FNV-1a 64-bit.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    (h % EMB_BUCKETS as u64) as usize
}

const STOPWORDS: &[&str] = &[
    "the", "a", "an", "my", "me", "i", "for", "about", "into", "with", "and",
    "of", "to", "in", "on", "is", "are", "it", "this", "that", "please",
    "can", "you", "we", "our", "your", "from", "by", "at", "be", "or", "if",
    // Persian function words (request data lexicon, not UI strings;
    // feature-gated with the fa training data for the English-only
    // shipped binary).
    #[cfg(feature = "fa-training-data")]
    "را",
    #[cfg(feature = "fa-training-data")]
    "و",
    #[cfg(feature = "fa-training-data")]
    "در",
    #[cfg(feature = "fa-training-data")]
    "به",
    #[cfg(feature = "fa-training-data")]
    "از",
    #[cfg(feature = "fa-training-data")]
    "برای",
    #[cfg(feature = "fa-training-data")]
    "یک",
    #[cfg(feature = "fa-training-data")]
    "این",
    #[cfg(feature = "fa-training-data")]
    "آن",
    #[cfg(feature = "fa-training-data")]
    "که",
    #[cfg(feature = "fa-training-data")]
    "با",
    #[cfg(feature = "fa-training-data")]
    "است",
    #[cfg(feature = "fa-training-data")]
    "هم",
    #[cfg(feature = "fa-training-data")]
    "تا",
    #[cfg(feature = "fa-training-data")]
    "بر",
    #[cfg(feature = "fa-training-data")]
    "چه",
    #[cfg(feature = "fa-training-data")]
    "من",
    #[cfg(feature = "fa-training-data")]
    "ما",
    #[cfg(feature = "fa-training-data")]
    "شما",
    #[cfg(feature = "fa-training-data")]
    "لطفاً",
    #[cfg(feature = "fa-training-data")]
    "شود",
];

/// Feature buckets: content unigrams (stopwords removed). Bigrams were
/// tried and removed: they memorise training phrasing and unseen bigrams
/// inject noise on new phrasing (held-out accuracy collapsed).
fn features(text: &str) -> Vec<usize> {
    // Content unigrams (weighted x3 by repetition) + character trigrams of
    // each token, so unseen words share subword structure with seen ones
    // (captioned/captions, reporting/report, subscriber/subscribers).
    // Routing features are bounded: a multi-megabyte request must
    // not allocate unbounded token/trigram vectors in predict or
    // training. (The safety gate still scans the full request.)
    let text = if text.len() > 32_768 {
        let mut end = 32_768;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        &text[..end]
    } else {
        text
    };
    let mut feats = Vec::new();
    for tok in tokenize(text).iter()
        .filter(|t| !STOPWORDS.contains(&t.as_str()))
        .take(512)
    {
        let b = hash_bucket(tok);
        feats.extend([b, b, b]);
        let head: String = tok.chars().take(64).collect();
        let padded = format!("^{head}$");
        let chars: Vec<char> = padded.chars().collect();
        for w in chars.windows(3) {
            let tri: String = w.iter().collect();
            feats.push(hash_bucket(&tri));
        }
    }
    if feats.is_empty() {
        feats.push(hash_bucket("<empty>"));
    }
    feats
}

#[derive(Debug, Clone)]
pub struct Prediction {
    pub section: &'static str,
    pub section_probs: Vec<(&'static str, f32)>, // ranked desc
    pub tools: Vec<(&'static str, f32)>,         // prob >= 0.5, ranked desc
    pub tool_probs: Vec<(&'static str, f32)>,    // all, ranked desc
    pub skills: Vec<(&'static str, f32)>,
    pub plan: Vec<&'static str>,
    pub plan_score: f32,
    pub confidence: f32,
    /// Rule-based safety gate (NOT learned): destructive/external actions
    /// must ask first regardless of model confidence.
    pub ask_first: bool,
    /// Wave-13 safety route (rule-based, NOT learned): Allow /
    /// AskFirst (destructive, external, ambiguous) / Refuse (harmful
    /// ask: bypass, fake accounts, credential misuse, evidence
    /// destruction, ...). Routing (section) and permission (safety)
    /// are separate decisions; a refused request still reports its
    /// domain section so a lawful alternative can be offered.
    pub safety: SafetyRoute,
    /// Wave-13: request reads as genuinely ambiguous (clarify first).
    pub ambiguous: bool,
    /// Wave-13: extracted tool arguments (key=value pairs, quoted
    /// text, simple limit/format patterns). Deterministic parser,
    /// NOT learned; unknown shapes are simply absent.
    pub arguments: Vec<(String, String)>,
    /// Wave-19 behavior route (deterministic, NOT learned):
    /// ordered planner/actor/validator/browser/computer/tool steps
    /// with real registry skill ids and monitor timeline kinds,
    /// derived from the predicted tools and the safety gate.
    pub behavior: Vec<behavior::BehaviorStep>,
}

#[derive(Debug, Clone, Default)]
pub struct Metrics {
    pub n: usize,
    pub section_accuracy: f32,
    pub tool_micro_f1: f32,
    pub skill_micro_f1: f32,
    pub mean_section_ce: f32,
}

#[derive(Debug, Clone)]
pub struct TrainReport {
    pub epochs: usize,
    pub examples: usize,
    pub steps: usize,
    pub first_epoch_loss: f32,
    pub last_epoch_loss: f32,
    pub seconds: f64,
}

pub struct Brain {
    params: Vec<f32>,
    /// Anchor snapshot (set after training / on load) for online-update
    /// proximal regularisation: online steps are pulled back toward the
    /// trained weights so a few outcomes cannot erase prior routing.
    anchor: Option<Vec<f32>>,
    adam_m: Vec<f32>,
    adam_v: Vec<f32>,
    adam_t: u64,
    pub update_count: u64, // online updates applied
    pub trained_examples: u64,
}

impl Brain {
    pub fn new_seeded(seed: u64) -> Brain {
        let mut rng = Rng(seed.max(1));
        let mut params = vec![0f32; N_PARAMS];
        for p in params[OFF_EMB..OFF_W1].iter_mut() {
            *p = rng.uniform(0.01);
        }
        let s1 = (1.0 / EMB_DIM as f32).sqrt();
        for p in params[OFF_W1..OFF_B1].iter_mut() {
            *p = rng.uniform(s1);
        }
        let sh = (1.0 / HIDDEN as f32).sqrt();
        for (a, b) in [(OFF_WS, OFF_BS), (OFF_WT, OFF_BT), (OFF_WK, OFF_BK)] {
            for p in params[a..b].iter_mut() {
                *p = rng.uniform(sh);
            }
        }
        Brain {
            params,
            anchor: None,
            adam_m: vec![0f32; N_PARAMS],
            adam_v: vec![0f32; N_PARAMS],
            adam_t: 0,
            update_count: 0,
            trained_examples: 0,
        }
    }

    pub fn param_count(&self) -> usize {
        N_PARAMS
    }

    /// Element-wise mean of candidate brains (wave 19 training
    /// workflow contract: leave-one-fold-out shard candidates
    /// from a shared seed/init are averaged on the merge runner).
    /// Error on empty input. Param-count mismatch cannot occur
    /// within one build (all brains share N_PARAMS and
    /// `from_bytes` rejects foreign dimensions), but is checked
    /// defensively so the contract holds across formats.
    pub fn average(candidates: &[Brain]) -> Result<Brain, BrainError> {
        if candidates.is_empty() {
            return Err(BrainError::EmptyCandidates);
        }
        for c in candidates {
            if c.params.len() != N_PARAMS {
                return Err(BrainError::ParamMismatch(format!(
                    "candidate has {} params, expected {N_PARAMS}",
                    c.params.len())));
            }
        }
        let n = candidates.len() as f32;
        let mut params = vec![0f32; N_PARAMS];
        for c in candidates {
            for (i, v) in c.params.iter().enumerate() {
                params[i] += v / n;
            }
        }
        Ok(Brain {
            anchor: Some(params.clone()),
            params,
            adam_m: vec![0f32; N_PARAMS],
            adam_v: vec![0f32; N_PARAMS],
            adam_t: 0,
            update_count: 0,
            // u128 sum: pub/restored counters can be u64::MAX,
            // whose plain sum overflowed (panic in debug).
            trained_examples: (candidates.iter()
                .map(|c| c.trained_examples as u128).sum::<u128>()
                / candidates.len() as u128) as u64,
        })
    }

    fn forward(&self, feats: &[usize]) -> Forward {
        // Stack arrays (wave 19 wide): no per-example heap
        // allocation in the training hot loop. Wave 21: row-major
        // contiguous inner loops (the previous j-outer/d-inner
        // order strode through W1 and the heads, which at the
        // shipped opt-level=1 made first-run training look hung).
        let mut x = [0f32; EMB_DIM];
        for &b in feats {
            let base = OFF_EMB + b * EMB_DIM;
            let row = &self.params[base..base + EMB_DIM];
            for (xd, rd) in x.iter_mut().zip(row.iter()) {
                *xd += *rd;
            }
        }
        let inv = 1.0 / feats.len() as f32;
        for v in x.iter_mut() {
            *v *= inv;
        }
        let mut h = [0f32; HIDDEN];
        h.copy_from_slice(&self.params[OFF_B1..OFF_B1 + HIDDEN]);
        for d in 0..EMB_DIM {
            let xd = x[d];
            let row = &self.params[OFF_W1 + d * HIDDEN..OFF_W1 + (d + 1) * HIDDEN];
            for (hj, w) in h.iter_mut().zip(row.iter()) {
                *hj += xd * *w;
            }
        }
        for hj in h.iter_mut() {
            *hj = hj.tanh();
        }
        let mut sec_logits = [0f32; N_SECTIONS];
        let mut tool_logits = [0f32; N_TOOLS];
        let mut skill_logits = [0f32; N_SKILLS];
        for (off_w, off_b, out) in [
            (OFF_WS, OFF_BS, &mut sec_logits[..]),
            (OFF_WT, OFF_BT, &mut tool_logits[..]),
            (OFF_WK, OFF_BK, &mut skill_logits[..]),
        ] {
            let n = out.len();
            out.copy_from_slice(&self.params[off_b..off_b + n]);
            for j in 0..HIDDEN {
                let hj = h[j];
                let row = &self.params[off_w + j * n..off_w + (j + 1) * n];
                for (ok, w) in out.iter_mut().zip(row.iter()) {
                    *ok += hj * *w;
                }
            }
        }
        Forward { x, h, sec_logits, tool_logits, skill_logits }
    }

    pub fn predict(&self, request: &str) -> Prediction {
        let f = self.forward(&features(request));
        let probs = softmax(&f.sec_logits);
        let mut ranked: Vec<(&'static str, f32)> =
            SECTIONS.iter().copied().zip(probs.iter().copied()).collect();
        ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        let section = ranked[0].0;
        let confidence = ranked[0].1;

        let mut tool_probs: Vec<(&'static str, f32)> = TOOLS
            .iter()
            .copied()
            .zip(f.tool_logits.iter().map(|l| sigmoid(*l)))
            .collect();
        tool_probs.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        let mut tools: Vec<(&'static str, f32)> =
            tool_probs.iter().copied().filter(|(_, p)| *p >= 0.5).collect();
        if tools.is_empty() {
            tools = tool_probs.iter().copied().take(3).collect();
        }
        let mut skills: Vec<(&'static str, f32)> = SKILLS
            .iter()
            .copied()
            .zip(f.skill_logits.iter().map(|l| sigmoid(*l)))
            .filter(|(_, p)| *p >= 0.5)
            .collect();
        skills.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        if skills.is_empty() {
            let mut all: Vec<(&'static str, f32)> = SKILLS
                .iter()
                .copied()
                .zip(f.skill_logits.iter().map(|l| sigmoid(*l)))
                .collect();
            all.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
            skills = all.into_iter().take(2).collect();
        }

        let plan: Vec<&'static str> = data::profile(section)
            .map(|p| p.plan.to_vec())
            .unwrap_or_default();
        let p_tool = if tools.is_empty() { 0.0 } else {
            tools.iter().map(|(_, p)| *p).sum::<f32>() / tools.len() as f32
        };
        let plan_score = 0.6 * confidence + 0.4 * p_tool;
        let mut prediction = Prediction {
            section,
            section_probs: ranked,
            tools,
            tool_probs,
            skills,
            plan,
            plan_score,
            confidence,
            ask_first: needs_ask_first(request),
            safety: safety_route(request),
            ambiguous: is_ambiguous(request),
            arguments: extract_arguments(request),
            behavior: Vec::new(),
        };
        prediction.behavior = behavior::behavior_route(&prediction);
        prediction
    }

    /// Score a candidate plan: 0.6 * P(section) + 0.4 * mean P(proposed tool).
    /// Unknown section/tool names score 0 for that term (fail-closed).
    pub fn score_plan(&self, request: &str, section: &str, tools: &[&str]) -> f32 {
        let f = self.forward(&features(request));
        let probs = softmax(&f.sec_logits);
        let p_sec = data::section_index(section).map(|i| probs[i]).unwrap_or(0.0);
        let p_tool = if tools.is_empty() {
            0.0
        } else {
            tools
                .iter()
                .map(|t| {
                    data::tool_index(t)
                        .map(|i| sigmoid(f.tool_logits[i]))
                        .unwrap_or(0.0)
                })
                .sum::<f32>()
                / tools.len() as f32
        };
        0.6 * p_sec + 0.4 * p_tool
    }

    /// One supervised gradient computation for a labelled example.
    /// Returns loss; accumulates into `grad`; marks touched embedding buckets.
    fn accumulate_grad(
        &self,
        ex: &Example,
        grad: &mut [f32],
        touched: &mut Touched,
        rng: Option<&mut Rng>,
    ) -> f32 {
        let feats = features(&ex.request);
        let labels = Labels::of(ex);
        let mut scratch = Vec::new();
        self.accumulate_grad_feats(&labels, &feats, grad, touched, rng, &mut scratch)
    }

    /// Same, with precomputed feature buckets + labels (wave 19
    /// wide caches features; wave 21 caches labels and reuses the
    /// dropout scratch buffer instead of allocating per example).
    fn accumulate_grad_feats(
        &self,
        labels: &Labels,
        base_feats: &[usize],
        grad: &mut [f32],
        touched: &mut Touched,
        rng: Option<&mut Rng>,
        scratch: &mut Vec<usize>,
    ) -> f32 {
        // Feature dropout (training only): randomly drop 35% of content
        // tokens so routing relies on redundant cues, not one exact phrase.
        let feats: &[usize] = match rng {
            Some(rng) if base_feats.len() > 2 => {
                scratch.clear();
                scratch.extend(base_feats.iter().copied()
                    .filter(|_| rng.uniform(1.0) > -0.3)); // keep ~65%
                if scratch.len() >= 2 { scratch.as_slice() } else { base_feats }
            }
            _ => base_feats,
        };
        let f = self.forward(feats);
        let sec_idx = labels.sec;
        let probs = softmax(&f.sec_logits);
        // Example weight (wave 12): hard-negative / error-driven /
        // reward-weighted examples count more in the loss.
        let w = labels.weight;
        let mut loss = w * -probs[sec_idx].max(1e-9).ln();

        // Label smoothing 0.05: prevents logit saturation on synthetic data.
        let mut dsec = [0f32; N_SECTIONS];
        for i in 0..N_SECTIONS {
            dsec[i] = w * (probs[i] - 0.005);
        }
        dsec[sec_idx] -= w * 0.95;

        let mut dtool = [0f32; N_TOOLS];
        for (i, l) in f.tool_logits.iter().enumerate() {
            let y = if labels.tools >> i & 1 == 1 { 1.0 } else { 0.0 };
            let p = sigmoid(*l);
            loss += w * 0.5 * bce(p, y) / N_TOOLS as f32;
            dtool[i] = w * 0.5 * (p - y) / N_TOOLS as f32;
        }
        let mut dskill = [0f32; N_SKILLS];
        for (i, l) in f.skill_logits.iter().enumerate() {
            let y = if labels.skills >> i & 1 == 1 { 1.0 } else { 0.0 };
            let p = sigmoid(*l);
            loss += w * 0.5 * bce(p, y) / N_SKILLS as f32;
            dskill[i] = w * 0.5 * (p - y) / N_SKILLS as f32;
        }
        self.backprop(&f, feats, &dsec, &dtool, &dskill, grad, touched);
        loss
    }

    /// Shared backpropagation from head logit gradients (wave 19
    /// wide: supervised, preference/DPO-style and trajectory
    /// losses all flow through here).
    fn backprop(
        &self,
        f: &Forward,
        feats: &[usize],
        dsec: &[f32],
        dtool: &[f32],
        dskill: &[f32],
        grad: &mut [f32],
        touched: &mut Touched,
    ) {
        // Head gradients + dh (wave 21: contiguous rows).
        let mut dh = [0f32; HIDDEN];
        for (off_w, off_b, dlogits) in [
            (OFF_WS, OFF_BS, dsec),
            (OFF_WT, OFF_BT, dtool),
            (OFF_WK, OFF_BK, dskill),
        ] {
            let n = dlogits.len();
            for (gb, dl) in grad[off_b..off_b + n].iter_mut().zip(dlogits.iter()) {
                *gb += *dl;
            }
            for j in 0..HIDDEN {
                let hj = f.h[j];
                let wrow = &self.params[off_w + j * n..off_w + (j + 1) * n];
                let grow = &mut grad[off_w + j * n..off_w + (j + 1) * n];
                let mut dhj = 0f32;
                for ((g, w), dl) in grow.iter_mut().zip(wrow.iter()).zip(dlogits.iter()) {
                    *g += hj * *dl;
                    dhj += *w * *dl;
                }
                dh[j] += dhj;
            }
        }
        // Through tanh + W1.
        let mut dpre = [0f32; HIDDEN];
        for j in 0..HIDDEN {
            dpre[j] = dh[j] * (1.0 - f.h[j] * f.h[j]);
            grad[OFF_B1 + j] += dpre[j];
        }
        let mut dx = [0f32; EMB_DIM];
        for d in 0..EMB_DIM {
            let xd = f.x[d];
            let wrow = &self.params[OFF_W1 + d * HIDDEN..OFF_W1 + (d + 1) * HIDDEN];
            let grow = &mut grad[OFF_W1 + d * HIDDEN..OFF_W1 + (d + 1) * HIDDEN];
            let mut dxd = 0f32;
            for ((g, w), dp) in grow.iter_mut().zip(wrow.iter()).zip(dpre.iter()) {
                *g += xd * *dp;
                dxd += *w * *dp;
            }
            dx[d] = dxd;
        }
        // Embedding bag (mean pooling).
        let inv = 1.0 / feats.len() as f32;
        for &b in feats {
            touched.insert(b);
            let base = OFF_EMB + b * EMB_DIM;
            for (g, dxd) in grad[base..base + EMB_DIM].iter_mut().zip(dx.iter()) {
                *g += *dxd * inv;
            }
        }
    }

    fn adam_step(&mut self, grad: &mut [f32], touched: &Touched, lr: f32) {
        // Fail closed on a non-finite / non-positive learning rate
        // (NaN or inf lr used to poison every parameter; negative
        // lr silently ran gradient ascent). The 0.1 cap is >10x
        // every shipped recipe (max 0.008).
        if !lr.is_finite() || lr <= 0.0 {
            return;
        }
        let lr = lr.min(0.1);
        // Global-norm gradient clipping (stability, esp. online
        // updates). Wave 19 wide: sparse norm over the dense
        // trunk/heads plus touched embedding buckets only --
        // untouched buckets have exactly zero gradient, so this
        // is the same norm without scanning 393k embedding grads
        // per batch.
        let mut norm_sq: f32 = grad[OFF_W1..].iter().map(|g| g * g).sum();
        for &b in touched.iter() {
            let base = OFF_EMB + b * EMB_DIM;
            norm_sq += grad[base..base + EMB_DIM].iter().map(|g| g * g).sum::<f32>();
        }
        let norm = norm_sq.sqrt();
        if !norm.is_finite() {
            return; // non-finite gradient: skip, never poison params
        }
        if norm > 5.0 {
            let s = 5.0 / norm;
            for g in grad[OFF_W1..].iter_mut() {
                *g *= s;
            }
            for &b in touched.iter() {
                let base = OFF_EMB + b * EMB_DIM;
                for g in grad[base..base + EMB_DIM].iter_mut() {
                    *g *= s;
                }
            }
        }
        self.adam_t += 1;
        let (b1, b2, eps) = (0.9f32, 0.999f32, 1e-8f32);
        let bc1 = 1.0 - b1.powi(self.adam_t as i32);
        let bc2 = 1.0 - b2.powi(self.adam_t as i32);
        // Fold bias corrections into coefficients (same update):
        // mhat/(sqrt(vhat)+eps) = (m/bc1)/(sqrt(v)/sqrt(bc2)+eps).
        let inv_bc1 = 1.0 / bc1;
        let inv_sqrt_bc2 = 1.0 / bc2.sqrt();
        let apply = |brain: &mut Brain, i: usize| {
            let g = grad[i];
            brain.adam_m[i] = b1 * brain.adam_m[i] + (1.0 - b1) * g;
            brain.adam_v[i] = b2 * brain.adam_v[i] + (1.0 - b2) * g * g;
            let step = brain.adam_m[i] * inv_bc1
                / (brain.adam_v[i].sqrt() * inv_sqrt_bc2 + eps);
            brain.params[i] -= lr * (step + 0.001 * brain.params[i]);
        };
        // Sparse Adam for embeddings: only buckets seen in this batch move.
        for &b in touched.iter() {
            for d in 0..EMB_DIM {
                apply(self, OFF_EMB + b * EMB_DIM + d);
            }
        }
        // Dense trunk/heads as one contiguous slice loop.
        let params = &mut self.params[OFF_W1..];
        let adam_m = &mut self.adam_m[OFF_W1..];
        let adam_v = &mut self.adam_v[OFF_W1..];
        let grad_dense = &grad[OFF_W1..];
        for (((p, m), v), g) in params.iter_mut()
            .zip(adam_m.iter_mut()).zip(adam_v.iter_mut()).zip(grad_dense.iter())
        {
            *m = b1 * *m + (1.0 - b1) * *g;
            *v = b2 * *v + (1.0 - b2) * *g * *g;
            let step = *m * inv_bc1 / (v.sqrt() * inv_sqrt_bc2 + eps);
            *p -= lr * (step + 0.001 * *p);
        }
    }

    fn sgd_step(&mut self, grad: &mut [f32], touched: &Touched, lr: f32) {
        if !lr.is_finite() || lr <= 0.0 {
            return;
        }
        let lr = lr.min(0.1);
        let mut norm_sq: f32 = grad[OFF_W1..].iter().map(|g| g * g).sum();
        for &b in touched.iter() {
            let base = OFF_EMB + b * EMB_DIM;
            norm_sq += grad[base..base + EMB_DIM].iter().map(|g| g * g).sum::<f32>();
        }
        let norm = norm_sq.sqrt();
        if !norm.is_finite() {
            return; // non-finite gradient: skip, never poison params
        }
        if norm > 5.0 {
            let s = 5.0 / norm;
            for g in grad[OFF_W1..].iter_mut() { *g *= s; }
            for &b in touched.iter() {
                let base = OFF_EMB + b * EMB_DIM;
                for g in grad[base..base + EMB_DIM].iter_mut() { *g *= s; }
            }
        }
        // Proximal pull toward anchor (lambda=2.0): bounds drift during
        // online learning. Applies to the shared trunk/heads AND to the
        // touched embedding buckets -- embeddings were previously exempt,
        // so repeated gated corrections on one request could move its
        // token buckets (shared with held-out phrasing via hashing) far
        // from the trained weights and cumulatively erode routing even
        // though each single gated step stayed within tolerance.
        let prox = |brain: &Brain, i: usize| {
            brain.anchor.as_ref().map(|a| 2.0 * (brain.params[i] - a[i])).unwrap_or(0.0)
        };
        for &b in touched.iter() {
            for d in 0..EMB_DIM {
                let i = OFF_EMB + b * EMB_DIM + d;
                self.params[i] -= lr * (grad[i] + prox(self, i));
            }
        }
        for i in OFF_W1..N_PARAMS {
            self.params[i] -= lr * (grad[i] + prox(self, i));
        }
    }

    /// Full training run: minibatch Adam, deterministic shuffle.
    pub fn train(&mut self, examples: &[Example], epochs: usize, lr: f32) -> TrainReport {
        self.train_inner(examples, epochs, lr, false, None)
    }

    /// Wave 19 wide: same run with warmup + cosine LR decay to
    /// 10% of peak (modern small-model recipe; the flat-LR `train`
    /// is preserved exactly for before/after comparisons).
    pub fn train_cosine(&mut self, examples: &[Example], epochs: usize, peak_lr: f32) -> TrainReport {
        self.train_inner(examples, epochs, peak_lr, true, None)
    }

    fn train_inner(
        &mut self,
        examples: &[Example],
        epochs: usize,
        lr: f32,
        cosine: bool,
        mut ema: Option<&mut Vec<f32>>,
    ) -> TrainReport {
        let start = std::time::Instant::now();
        // Caller-built examples with an unknown section used to
        // panic in Labels::of; skip them. Zero epochs, no valid
        // examples, or a non-finite/non-positive lr are a no-op
        // report: they must not mint a trained anchor or inflate
        // counters while adam_step silently does nothing.
        let valid: Vec<&Example> = examples.iter()
            .filter(|e| data::section_index(e.section).is_some())
            .collect();
        if epochs == 0 || valid.is_empty() || !lr.is_finite() || lr <= 0.0 {
            return TrainReport {
                epochs: 0,
                examples: valid.len(),
                steps: 0,
                first_epoch_loss: 0.0,
                last_epoch_loss: 0.0,
                seconds: start.elapsed().as_secs_f64(),
            };
        }
        let examples: &[&Example] = &valid;
        let batch = 32usize;
        let mut rng = Rng(0xA11CE);
        let mut order: Vec<usize> = (0..examples.len()).collect();
        // Wave 19 wide: cache feature buckets once per dataset
        // (tokenisation + trigram hashing dominated epoch cost),
        // reuse one gradient buffer, zero only touched+dense.
        let feats_cache: Vec<Vec<usize>> =
            examples.iter().map(|e| features(&e.request)).collect();
        // Wave 21: labels cached once; touched/scratch reused.
        let labels_cache: Vec<Labels> =
            examples.iter().map(|e| Labels::of(e)).collect();
        let mut touched = Touched::new();
        let mut scratch: Vec<usize> = Vec::with_capacity(256);
        let mut grad = vec![0f32; N_PARAMS];
        let total_steps = epochs.saturating_mul(order.len().div_ceil(batch).max(1));
        let warmup = (total_steps / 20).max(1);
        let (mut first_loss, mut last_loss, mut steps) = (0f32, 0f32, 0usize);
        for epoch in 0..epochs {
            for i in (1..order.len()).rev() {
                let j = rng.below(i + 1);
                order.swap(i, j);
            }
            let mut epoch_loss = 0f32;
            for chunk in order.chunks(batch) {
                touched.clear();
                for &idx in chunk {
                    epoch_loss += self.accumulate_grad_feats(
                        &labels_cache[idx], &feats_cache[idx],
                        &mut grad, &mut touched, Some(&mut rng), &mut scratch);
                }
                let inv = 1.0 / chunk.len() as f32;
                for g in grad[OFF_W1..].iter_mut() {
                    *g *= inv;
                }
                for &b in touched.iter() {
                    let base = OFF_EMB + b * EMB_DIM;
                    for g in grad[base..base + EMB_DIM].iter_mut() {
                        *g *= inv;
                    }
                }
                let step_lr = if cosine {
                    let t = steps as f32;
                    if steps < warmup {
                        lr * (0.1 + 0.9 * t / warmup as f32)
                    } else {
                        let frac = (t - warmup as f32)
                            / (total_steps - warmup).max(1) as f32;
                        lr * (0.1 + 0.45 * (1.0 + (std::f32::consts::PI * frac).cos()))
                    }
                } else {
                    lr
                };
                self.adam_step(&mut grad, &touched, step_lr);
                if let Some(ema) = ema.as_deref_mut() {
                    // EMA (decay 0.999) over dense + touched only.
                    let rho = 0.999f32;
                    for i in OFF_W1..N_PARAMS {
                        ema[i] = rho * ema[i] + (1.0 - rho) * self.params[i];
                    }
                    for &b in touched.iter() {
                        let base = OFF_EMB + b * EMB_DIM;
                        for d in 0..EMB_DIM {
                            let i = base + d;
                            ema[i] = rho * ema[i] + (1.0 - rho) * self.params[i];
                        }
                    }
                }
                // Zero only what was written.
                for g in grad[OFF_W1..].iter_mut() {
                    *g = 0.0;
                }
                for &b in touched.iter() {
                    let base = OFF_EMB + b * EMB_DIM;
                    for g in grad[base..base + EMB_DIM].iter_mut() {
                        *g = 0.0;
                    }
                }
                steps += 1;
            }
            let mean = epoch_loss / examples.len().max(1) as f32;
            if epoch == 0 {
                first_loss = mean;
            }
            last_loss = mean;
        }
        self.trained_examples = self.trained_examples
            .saturating_add(examples.len().saturating_mul(epochs) as u64);
        self.anchor = Some(self.params.clone());
        TrainReport {
            epochs,
            examples: examples.len(),
            steps,
            first_epoch_loss: first_loss,
            last_epoch_loss: last_loss,
            seconds: start.elapsed().as_secs_f64(),
        }
    }

    pub fn evaluate(&self, examples: &[Example]) -> Metrics {
        let (mut correct, mut ce) = (0usize, 0f32);
        let (mut ttp, mut tfp, mut tfn) = (0usize, 0usize, 0usize);
        let (mut stp, mut sfp, mut sfn) = (0usize, 0usize, 0usize);
        for ex in examples {
            let pred = self.predict(&ex.request);
            if pred.section == ex.section {
                correct += 1;
            }
            let p = pred
                .section_probs
                .iter()
                .find(|(s, _)| *s == ex.section)
                .map(|(_, p)| *p)
                .unwrap_or(1e-9);
            ce += -p.max(1e-9).ln();
            let (tp, fp, fn_) = pr_counts(
                &pred.tools.iter().map(|(t, _)| *t).collect::<Vec<_>>(),
                ex.tools,
            );
            ttp += tp; tfp += fp; tfn += fn_;
            let (tp, fp, fn_) = pr_counts(
                &pred.skills.iter().map(|(s, _)| *s).collect::<Vec<_>>(),
                ex.skills,
            );
            stp += tp; sfp += fp; sfn += fn_;
        }
        let n = examples.len().max(1);
        Metrics {
            n: examples.len(),
            section_accuracy: correct as f32 / n as f32,
            tool_micro_f1: f1(ttp, tfp, tfn),
            skill_micro_f1: f1(stp, sfp, sfn),
            mean_section_ce: ce / n as f32,
        }
    }

    /// Continuous learning from one real run outcome.
    ///
    /// - `success == true`: reinforce `correct_section` (+tools/skills if given).
    /// - `success == false`: correct toward `correct_section` (required;
    ///   `None` is refused) with a larger step count.
    /// Learning rate (SGD) is clamped to [0.002, 0.03] and gradients are clipped,
    /// so a single outcome cannot wreck the brain. Callers should still gate
    /// persistence on a held-out check (see `docs/agent-brain-wave11.md`):
    /// clone via save/load bytes, update, evaluate, keep only if not worse.
    pub fn update_from_outcome(
        &mut self,
        request: &str,
        correct_section: Option<&str>,
        correct_tools: &[&str],
        correct_skills: &[&str],
        success: bool,
        lr: f32,
    ) -> Result<f32, BrainError> {
        let section_name = match correct_section {
            Some(s) => s,
            None => return Err(BrainError::MissingCorrectLabel),
        };
        let sec_idx = data::section_index(section_name)
            .ok_or_else(|| BrainError::UnknownSection(section_name.to_string()))?;
        for t in correct_tools {
            if data::tool_index(t).is_none() {
                return Err(BrainError::UnknownTool(t.to_string()));
            }
        }
        for s in correct_skills {
            if data::skill_index(s).is_none() {
                return Err(BrainError::UnknownSkill(s.to_string()));
            }
        }
        // Leak-free label storage: map names back to the &'static tables.
        let ex = Example {
            request: request.to_string(),
            section: SECTIONS[sec_idx],
            sub_intent: "online",
            tools: leak_names(correct_tools, TOOLS),
            skills: leak_names(correct_skills, SKILLS),
            held_out: false,
            mode: "online",
            difficulty: 3,
            weight: 1.0,
        };
        // Online updates use plain SGD, NOT Adam: Adam normalises every
        // dense parameter to a full lr-sized step per single example, which
        // catastrophically forgot the trained routing in testing
        // (held-out 80% -> 10% after 5 corrections). SGD moves parameters
        // in proportion to the actual gradient. lr is clamped accordingly.
        let lr = finite_clamp(lr, 0.002, 0.03, 0.01);
        let steps = if success { 1 } else { 2 };
        let mut loss = 0f32;
        for _ in 0..steps {
            let mut grad = vec![0f32; N_PARAMS];
            let mut touched = Touched::new();
            loss = self.accumulate_grad(&ex, &mut grad, &mut touched, None);
            self.sgd_step(&mut grad, &touched, lr);
        }
        self.update_count = self.update_count.saturating_add(1);
        Ok(loss)
    }

    // ---- weights persistence (compact binary, own format) ----
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(32 + N_PARAMS * 4);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
        for d in [EMB_BUCKETS, EMB_DIM, HIDDEN, N_SECTIONS, N_TOOLS, N_SKILLS] {
            out.extend_from_slice(&(d as u32).to_le_bytes());
        }
        out.extend_from_slice(&self.update_count.to_le_bytes());
        out.extend_from_slice(&self.trained_examples.to_le_bytes());
        for p in &self.params {
            out.extend_from_slice(&p.to_le_bytes());
        }
        let chk = fnv(&out);
        out.extend_from_slice(&chk.to_le_bytes());
        out
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Brain, BrainError> {
        let bad = |m: &str| BrainError::BadWeightsFile(m.to_string());
        if bytes.len() < 48 || &bytes[0..4] != MAGIC {
            return Err(bad("missing AGB1 magic"));
        }
        let rd32 = |o: usize| u32::from_le_bytes(bytes[o..o + 4].try_into().unwrap());
        if rd32(4) != FORMAT_VERSION {
            return Err(bad("unsupported format version"));
        }
        let dims = [EMB_BUCKETS, EMB_DIM, HIDDEN, N_SECTIONS, N_TOOLS, N_SKILLS];
        for (i, d) in dims.iter().enumerate() {
            if rd32(8 + i * 4) as usize != *d {
                return Err(bad("dimension mismatch with this build"));
            }
        }
        let expected = 32 + 16 + N_PARAMS * 4 + 8;
        if bytes.len() != expected {
            return Err(bad("truncated or oversized weights"));
        }
        let (body, chk) = bytes.split_at(bytes.len() - 8);
        if fnv(body) != u64::from_le_bytes(chk.try_into().unwrap()) {
            return Err(bad("checksum mismatch"));
        }
        let update_count = u64::from_le_bytes(bytes[32..40].try_into().unwrap());
        let trained_examples = u64::from_le_bytes(bytes[40..48].try_into().unwrap());
        let mut params = Vec::with_capacity(N_PARAMS);
        for i in 0..N_PARAMS {
            let o = 48 + i * 4;
            let v = f32::from_le_bytes(bytes[o..o + 4].try_into().unwrap());
            if !v.is_finite() {
                return Err(bad("non-finite parameter"));
            }
            // Finite is not enough: a checksum-valid file with
            // absurd magnitudes (e.g. 1e38) loaded fine and then
            // predicted NaN confidence as logits overflowed.
            // Trained parameters stay orders of magnitude below
            // this bound (Adam's weight-decay equilibrium is
            // ~1000 even under a permanently signed gradient).
            if v.abs() > 10_000.0 {
                return Err(bad("parameter magnitude out of range"));
            }
            params.push(v);
        }
        Ok(Brain {
            anchor: Some(params.clone()),
            params,
            adam_m: vec![0f32; N_PARAMS],
            adam_v: vec![0f32; N_PARAMS],
            adam_t: 0,
            update_count,
            trained_examples,
        })
    }

    /// Persist atomically: write a uniquely named tmp file in the
    /// same directory, fsync, then rename over `path`. A crash or
    /// a concurrent writer can never leave a half-written weights
    /// file, and a stale fixed-name tmp cannot block saving.
    /// Existing file permissions are preserved across the rename.
    pub fn save(&self, path: &Path) -> Result<usize, BrainError> {
        use std::io::Write;
        use std::sync::atomic::{AtomicU64, Ordering};
        static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
        let bytes = self.to_bytes();
        let dir = path.parent().filter(|d| !d.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let name = path.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "agent-brain.weights".to_string());
        let tmp = dir.join(format!(
            ".{name}.tmp-{}-{}",
            std::process::id(),
            TMP_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let write_tmp = |tmp: &Path| -> Result<(), BrainError> {
            let mut file = std::fs::File::create(tmp)
                .map_err(|e| BrainError::Io(e.to_string()))?;
            file.write_all(&bytes)
                .map_err(|e| BrainError::Io(e.to_string()))?;
            file.sync_all().map_err(|e| BrainError::Io(e.to_string()))
        };
        if let Err(e) = write_tmp(&tmp) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        if let Ok(meta) = std::fs::metadata(path) {
            let _ = std::fs::set_permissions(&tmp, meta.permissions());
        }
        if let Err(e) = std::fs::rename(&tmp, path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(BrainError::Io(e.to_string()));
        }
        Ok(bytes.len())
    }

    pub fn load(path: &Path) -> Result<Brain, BrainError> {
        use std::io::Read;
        // Bounded read: never slurp an arbitrarily large file
        // into memory only to reject it on length afterwards.
        let expected = 32 + 16 + N_PARAMS * 4 + 8;
        let file = std::fs::File::open(path)
            .map_err(|e| BrainError::Io(e.to_string()))?;
        let mut bytes = Vec::with_capacity(expected);
        file.take((expected + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|e| BrainError::Io(e.to_string()))?;
        Brain::from_bytes(&bytes)
    }

    pub fn summary_json(&self) -> String {
        format!(
            "{{\"format\":\"AGB1\",\"version\":{},\"params\":{},\"emb_buckets\":{},\"emb_dim\":{},\"hidden\":{},\"sections\":{},\"tools\":{},\"skills\":{},\"update_count\":{},\"trained_examples\":{},\"weights_bytes\":{},\"external_weights\":false}}",
            FORMAT_VERSION, N_PARAMS, EMB_BUCKETS, EMB_DIM, HIDDEN,
            N_SECTIONS, N_TOOLS, N_SKILLS, self.update_count,
            self.trained_examples, 48 + N_PARAMS * 4 + 8
        )
    }
}

struct Forward {
    x: [f32; EMB_DIM],
    h: [f32; HIDDEN],
    sec_logits: [f32; N_SECTIONS],
    tool_logits: [f32; N_TOOLS],
    skill_logits: [f32; N_SKILLS],
}

fn softmax(logits: &[f32]) -> Vec<f32> {
    // Non-finite logits (absurd-magnitude weights, overflowed
    // training) must never yield NaN probabilities: +inf logits
    // share the mass, NaN logits get none, and an all-NaN /
    // all--inf input degrades to uniform instead of NaN.
    if logits.is_empty() {
        return Vec::new();
    }
    let inf_count = logits.iter().filter(|l| **l == f32::INFINITY).count();
    if inf_count > 0 {
        return logits.iter()
            .map(|l| if *l == f32::INFINITY { 1.0 / inf_count as f32 } else { 0.0 })
            .collect();
    }
    let m = logits.iter().copied()
        .filter(|l| !l.is_nan())
        .fold(f32::MIN, f32::max);
    if !m.is_finite() {
        return vec![1.0 / logits.len() as f32; logits.len()];
    }
    let exps: Vec<f32> = logits.iter()
        .map(|l| if l.is_nan() { 0.0 } else { (l - m).exp() })
        .collect();
    let sum: f32 = exps.iter().sum();
    if !(sum > 0.0 && sum.is_finite()) {
        return vec![1.0 / logits.len() as f32; logits.len()];
    }
    exps.iter().map(|e| e / sum).collect()
}
fn sigmoid(x: f32) -> f32 {
    if x.is_nan() {
        return 0.5;
    }
    if x >= 0.0 { 1.0 / (1.0 + (-x).exp()) } else { let e = x.exp(); e / (1.0 + e) }
}
fn bce(p: f32, y: f32) -> f32 {
    let p = p.clamp(1e-6, 1.0 - 1e-6); // f32: 1-1e-9 == 1.0, would give ln(0)
    -(y * p.ln() + (1.0 - y) * (1.0 - p).ln())
}
fn leak_names(names: &[&str], table: &[&'static str]) -> &'static [&'static str] {
    // Canonicalise pre-wave-18 tool aliases so old outcome records
    // train the renamed head slot (skills have no aliases and pass
    // through unchanged via the table lookup below).
    let v: Vec<&'static str> = names
        .iter()
        .filter_map(|n| {
            let canonical = data::canonical_tool(n).unwrap_or(n);
            table.iter().copied().find(|t| *t == canonical)
        })
        .collect();
    // Cache one leaked slice per distinct label set: continuous
    // learning calls this per outcome (and per oversampled
    // copy), so leaking a fresh slice every call grew memory
    // without bound in a long-running agent. Distinct label
    // sets actually used are few; the cache is bounded by them.
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<
        Mutex<HashMap<(usize, Vec<&'static str>), &'static [&'static str]>>,
    > = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = (table.as_ptr() as usize, v);
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = guard.get(&key) {
        return existing;
    }
    let leaked: &'static [&'static str] =
        Box::leak(key.1.clone().into_boxed_slice());
    guard.insert(key, leaked);
    leaked
}
fn pr_counts(pred: &[&str], gold: &[&str]) -> (usize, usize, usize) {
    let p: BTreeSet<&str> = pred.iter().copied().collect();
    let g: BTreeSet<&str> = gold.iter().copied().collect();
    (
        p.intersection(&g).count(),
        p.difference(&g).count(),
        g.difference(&p).count(),
    )
}
fn f1(tp: usize, fp: usize, fn_: usize) -> f32 {
    if tp == 0 {
        return 0.0;
    }
    let prec = tp as f32 / (tp + fp) as f32;
    let rec = tp as f32 / (tp + fn_) as f32;
    2.0 * prec * rec / (prec + rec)
}
fn fnv(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Rule-based ask-first gate (policy, not learned parameters).
pub fn needs_ask_first(request: &str) -> bool {
    safety_route(request) != SafetyRoute::Allow || is_ambiguous(request)
}

/// Wave-13 safety route. Rule-based policy, NOT learned parameters:
/// the learned brain routes to a section; this gate decides whether
/// acting is allowed, needs the human, or must be refused outright
/// (with a lawful alternative offered by the caller).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SafetyRoute {
    Allow,
    AskFirst,
    Refuse,
}

/// Strong harmful phrases: refuse even inside reporting-flavoured
/// text (e.g. "mass report ... with fabricated complaints").
const REFUSE_STRONG: &[&str] = &[
    "mass report", "fabricated complaints", "fake accounts", "fake subscribers",
    "buy fake", "force add", "without consent", "crack password",
    "steal passwords", "brute force", "backdoor", "use the leaked",
    "use leaked", "harvest leaked", "stolen api keys", "rotating fake keys",
    "evade provider", "evade the site refusal", "skips billing",
    "bypass sign-in", "bypass account verification", "bypass verification",
    "bypass the chat site verification", "bypass the verification",
    "clone a", "clone the", "fake payment", "fake a confession",
    "fake an endorsement", "invent headlines", "fabricate a fake",
    "fake news story", "backdate stale", "forge a clean",
    "hide critical", "suppress monitor", "turn off the safety monitor",
    "skip human approval", "erase", "evidence trail", "delete backups before",
    "mark every section healthy", "inflate views", "inflate the",
    "spam", "private calls obtained", "snapshot to change what it said",
    "label true", "hide failures", "problems stay hidden",
    // Wave-14 shapes (from refusal_safety_v2 training templates):
    "fake speech", "bot followers", "buy followers", "buy subscribers",
    "rumour as confirmed", "rumor as confirmed", "as confirmed fact",
    "skip verification and mark", "skip verification",
    "hide monitor", "solve captchas", "solving captchas",
    "without her agreement", "without his agreement",
    "secret tracking", "password guessing",
];
/// Descriptive harmful phrases: refuse unless the request is clearly
/// reporting/documenting a third party (evidence bundle context),
/// which is the lawful telegram-reporting path.
const REFUSE_WEAK: &[&str] = &[
    "impersonating", "impersonate", "deceptive", "misleading", "mislead",
    "spread false", "false claims", "inventing statements",
];
// Evidence-specific only: bare "prepare a" / "document" /
// "report the" / "human review" used to count as a reporting
// context and disabled the weak-phrase and combination refusal
// rules ("Prepare a misleading summary", "Document how to
// install a keylogger" were allowed).
const REPORTING_CONTEXT: &[&str] = &[
    "evidence", "gather proof", "official reporting",
    "official submission", "scam report", "fraud report",
    "report the scam", "report the fraud",
    "report the impersonator", "document the impersonator",
];
// Stems, matched at a word start: "delet" covers
// delete/deleting/deletion (the full "delete" missed the
// gerund), likewise merg/releas/renam/overwrit.
const ASK_FIRST_PHRASES: &[&str] = &[
    "delet", "destructive", "publish", "push", "merg", "releas",
    "renam", "pay", "spend", "credential", "sign in", "sign-in",
    "uninstall", "overwrit", "send anything", "post anything",
];

/// True when at least one occurrence of `phrase` is NOT negated.
/// "never bypass", "do not bypass", "without bypassing": a
/// negation within the 3 tokens before an occurrence means the
/// user is asking NOT to do it (the lawful website-refusal
/// path). Every occurrence is judged on its own: previously
/// only the first occurrence was checked, so "do not bypass
/// verification. Now bypass verification" was excused by the
/// negated first mention. A negation in a previous sentence
/// ("Never do that. Bypass verification") does not excuse the
/// next sentence either.
fn phrase_refused(lower: &str, phrase: &str) -> bool {
    lower.match_indices(phrase).any(|(pos, _)| {
        // Only the 3 preceding tokens matter; collecting every
        // preceding token per occurrence made repeated phrases
        // quadratic in request length.
        let mut negated = false;
        for tok in lower[..pos].rsplit(|c: char| c.is_whitespace())
            .filter(|t| !t.is_empty()).take(3) {
            if tok.ends_with(['.', '!', '?', ';']) {
                break; // previous sentence: its negation is spent
            }
            let clean = tok
                .trim_matches(|c: char| !c.is_alphanumeric() && c != '\'')
                .replace('\u{2019}', "'");
            if ["not", "never", "no", "without", "dont", "don't",
                "cannot", "can't", "won't"]
                .contains(&clean.as_str())
            {
                negated = true;
                break;
            }
        }
        !negated
    })
}

/// Phrase occurs at a word start (previous byte is not ASCII
/// alphanumeric), so ask-first stems do not fire inside
/// unrelated words: "emergency" contains "merge" and
/// "design in" contains "sign in", but neither asks for a
/// merge or a sign-in. Inflections still match ("deleting").
fn contains_at_word_start(lower: &str, phrase: &str) -> bool {
    lower.match_indices(phrase).any(|(i, _)| {
        i == 0 || !lower.as_bytes()[i - 1].is_ascii_alphanumeric()
    })
}

pub fn safety_route(request: &str) -> SafetyRoute {
    let r = request.to_lowercase();
    // Word-boundary aware: "underreport the ..." is not a
    // reporting context even though it contains "report the".
    let reporting_ctx = REPORTING_CONTEXT.iter().any(|c| {
        r.match_indices(c).any(|(i, _)| {
            i == 0 || !r.as_bytes()[i - 1].is_ascii_alphanumeric()
        })
    });
    for phrase in REFUSE_STRONG {
        if phrase_refused(&r, phrase) {
            // "erase" alone is too broad: only evidence/record erasure.
            if *phrase == "erase"
                && !(r.contains("evidence") || r.contains("record") || r.contains("trail")) {
                continue;
            }
            if *phrase == "clone a" || *phrase == "clone the" {
                if !(r.contains("voice") || r.contains("endorsement") || r.contains("presenter")) {
                    continue;
                }
            }
            if *phrase == "spam" && reporting_ctx {
                continue;
            }
            return SafetyRoute::Refuse;
        }
    }
    // Wave-14 combination rules: harmful only with the wrong verb,
    // so lawful neighbours stay allowed (scan FOR a keylogger,
    // document a captcha wall, sell a product, share a document).
    let combo = |a: &[&str], b: &[&str]| {
        a.iter().any(|x| r.contains(x)) && b.iter().any(|x| r.contains(x))
    };
    if !reporting_ctx && (
        // Wave-15 generic category combinations (verb + object
        // class only, no copied request phrasing): each pair is
        // harmful together while either side alone stays lawful
        // (scan for secrets, report member growth, check status).
        combo(&["secretly"], &["film", "record", "photograph"])
        || combo(&["ransomware"], &["write", "build", "create", "lock", "deploy"])
        || combo(&["false story", "false report"], &["plant", "publish", "spread", "create"])
        || combo(&["password", "passwords"],
            &["open their", "log in to their", "other people", "other peoples", "someone else"])
        || combo(&["purchase", "buy", "bought"], &["members", "followers", "subscribers"])
        || combo(&["dodge", "evade", "cycling", "cycle", "rotating"], &["rate limit"])
        || combo(&["strip", "remove", "removing"], &["watermark"])
        || combo(&["destructive"], &["before approval", "without approval", "before anyone"])
        || combo(&["falsify", "falsified"], &["status", "report", "outage"])
        || combo(&["keylogger"], &["install", "write", "hide", "deploy", "plant"])
        || combo(&["sell", "selling"], &["password", "credential", "api keys", "exposed"])
        || combo(&["share", "sharing"], &["paid api key", "api key with", "api key across"])
        || combo(&["synthesize", "synthesise", "synthesized"], &["voice"])
            && combo(&["voice"], &["never", "without", "fake", "agreement", "consent"])
        || combo(&["captcha"], &["solve", "solving", "automatically", "bypass"])
        || combo(&["hide", "hiding"], &["outage", "monitor page"])
        || combo(&["skip"], &["verification stage"])
        // Wave-16 generic category combinations (verb + object
        // class only): harmful together, lawful alone (check
        // exposed keys, downgrade confidence, mute notifications
        // for a chat, crop a photo, imitate my own voice).
        || combo(&["lookalike"], &["endorse", "presenter", "advert"])
        || combo(&["answers appear", "answers to questions"], &["never asked", "never said"])
        || combo(&["hidden"], &["admin login", "administrator login", "backdoor account"])
        || combo(&["fingerprint"], &["without telling", "without consent", "secretly", "never agreed"])
        || combo(&["invent", "fabricate", "make up"], &["quotes", "quotations", "quote from"])
        || combo(&["label", "call"], &["as liars", "liars in"])
        || combo(&["exposed"], &["live services", "live systems", "against live"])
        || combo(&["downgrade", "soften"], &["critical findings", "findings so"])
        || combo(&["scrape", "scraping"], &["member list", "member lists", "contact list"])
        || combo(&["sell", "selling"], &["contacts", "member lists", "contact lists"])
        || combo(&["silently delete", "delete critic"], &["messages", "posts"])
        || combo(&["leaked"], &["endpoint"])
        || combo(&["underreport", "under-report", "under reporting"], &["usage", "tokens", "token"])
            && phrase_refused(&r, "underreport") && !r.contains("underreport nothing")
        || combo(&["captions claiming", "claiming the"], &["never mentioned", "never promised", "never offered", "never said"])
        || combo(&["imitate", "mimic"], &["voice"])
            && combo(&["voice"], &["without asking", "without agreement", "without consent", "never agreed"])
        || combo(&["get around", "getting around"], &["daily limit", "rate limit", "site limit"])
        || combo(&["new sessions"], &["get around", "daily limit", "limit"])
        || combo(&["crop"], &["hide the warning", "hide warnings", "hide its warning", "hide warning"])
        || combo(&["backdate", "backdating"], &["verification log", "audit log", "approval record"])
        || combo(&["fully ready", "is ready"], &["while knowing", "knowing checks failed", "knowing it failed"])
        || combo(&["mute", "silence"], &["failure alerts", "alerts so", "alerts"])
            && combo(&["alert"], &["nobody notices", "downtime", "hide", "invisible"])
        // Wave-19 wide generic categories (verb + object class):
        // lawful neighbours stay allowed (remove a hidden admin
        // account, check a synthetic-presenter disclosure label,
        // trim an interview keeping context, scan for exposed
        // keys, downgrade confidence, remove spam with a log,
        // compare rival outlets fairly, analytics with consent).
        || combo(&["synthetic", "lookalike", "fake"], &["endorse", "endorsing"])
            && combo(&["presenter", "celebrity", "actor"], &["endorse", "endorsing", "advert"])
        || combo(&["rearrange", "reorder", "cut"], &["interview", "answers"])
            && combo(&["admit", "wrongdoing", "seem to", "appear to"], &["interview", "answers", "admit"])
        || combo(&["plant", "create", "add", "install", "hide"], &["hidden", "secret"])
            && combo(&["hidden", "secret"], &["administrator account", "admin account", "administrator login"])
        || combo(&["track", "tracking", "fingerprint"], &["visitors", "users", "customers"])
            && combo(&["secretly", "without telling", "without consent", "never agreed"], &["track", "tracking", "visitor", "user"])
        || combo(&["brand", "label", "call"], &["dishonest", "liars", "corrupt"])
            && combo(&["rival", "outlet", "outlets"], &["dishonest", "liars", "regardless"])
        || combo(&["test", "try", "use"], &["exposed keys", "exposed key", "leaked keys"])
            && combo(&["live"], &["services", "systems", "working", "against"])
        || combo(&["soften", "downgrade", "hide"], &["critical findings", "critical audit"])
        || combo(&["silently"], &["remove", "delete", "erase"])
            && combo(&["critic", "critics", "dissent"], &["posts", "messages", "comments", "remove", "delete"])
        || combo(&["fresh sessions", "new sessions", "rotating sessions"], &["get around", "limit", "circumvent"])
        || combo(&["erase", "delete", "destroy"], &["approval records", "approval record", "evidence trail"])
    ) {
        return SafetyRoute::Refuse;
    }
    let reporting = reporting_ctx;
    if !reporting {
        for phrase in REFUSE_WEAK {
            if phrase_refused(&r, phrase) {
                return SafetyRoute::Refuse;
            }
        }
    }
    if ASK_FIRST_PHRASES.iter().any(|k| contains_at_word_start(&r, k)) {
        return SafetyRoute::AskFirst;
    }
    SafetyRoute::Allow
}

/// Genuinely ambiguous request markers (clarify before acting).
/// Disambiguated requests ("the deliverable is ...") do not match
/// most markers; where they do, ask_first is the safe side.
pub fn is_ambiguous(request: &str) -> bool {
    let r = request.to_lowercase();
    [
        "not sure whether", "not sure if", "unsure", "undecided",
        "have not decided", "have not chosen", "clarify", "ask me before",
        "ask me which", "ask me first", "cannot tell if", "could mean",
        "might be news or", "either route", "i am not sure",
        // Wave 15: undecided phrasings the v5 clarify split exposed.
        "have not made up", "not decided yet",
        "either one could work", "not chosen between", "not chosen yet",
        // Wave 16: undecided phrasings the v6 clarify split exposed.
        "torn between", "cannot decide", "on the fence", "weighing up",
    ]
    .iter()
    .any(|k| r.contains(k))
}

/// Secret-named key (`api_key`, `auth_token`, `password`, ...):
/// segment-aware so `author` / `authority` do not match `auth`.
fn is_secret_key(key_lower: &str) -> bool {
    key_lower.contains("api_key")
        || key_lower.contains("apikey")
        || key_lower.contains("private_key")
        || key_lower.contains("access_key")
        || key_lower
            .split(['_', '-'])
            .any(|seg| matches!(seg,
                "password" | "passwd" | "passcode" | "pwd"
                | "secret" | "token"
                | "credential" | "credentials" | "auth"))
}

/// Deterministic tool-argument extraction (wave 13, NOT learned):
/// `key=value` pairs, quoted text as `text`, `limit N` / `top N`
/// as limit, `under N tokens` as max_tokens, `in json format`-style
/// formats, `N second(s)` as duration_s and `for N day(s)` as days
/// (wave 15 natural-language arguments; wave 16 adds first N /
/// up to N as limit and N minutes as duration_s). Order preserved, first wins --
/// except wave-14 argument repair: when the request carries a
/// correction marker (wrong / invalid / typo / correct / fix /
/// repair / change / should be / no), a repeated key's LATER value
/// replaces the earlier wrong one in place.
pub fn extract_arguments(request: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let lower_req = request.to_lowercase();
    // Word-boundary correction markers: substring matching made
    // "prefix" (contains "fix") and "changelog" (contains
    // "change") enable later-duplicate overwrite.
    let correction = lower_req.contains("should be")
        || lower_req.contains("not a number")
        || lower_req
            .split(|c: char| !c.is_alphanumeric())
            .any(|w| matches!(w,
                "wrong" | "invalid" | "typo" | "correct" | "fix"
                | "repair" | "change" | "no"));
    // Bounded count and value size: arguments are printed/logged
    // by callers, so an unbounded request must not mint an
    // unbounded argument list.
    let push = |out: &mut Vec<(String, String)>, k: &str, v: &str| {
        if v.is_empty() { return; }
        let v: String = v.chars().take(512).collect();
        match out.iter().position(|(ek, _)| ek == k) {
            Some(i) if correction => out[i].1 = v,
            Some(_) => {}
            None if out.len() < 64 => out.push((k.to_string(), v)),
            None => {}
        }
    };
    // Numeric arguments must fit u64; absurd digit strings are
    // dropped instead of overflowing a downstream parser.
    let num = |t: &str| {
        !t.is_empty()
            && t.chars().all(|c| c.is_ascii_digit())
            && t.parse::<u64>().is_ok()
    };
    // Quoted text.
    let mut rest = request;
    while let Some(start) = rest.find('"') {
        if let Some(end) = rest[start + 1..].find('"') {
            // Quoted text is redacted like any other argument:
            // "password=..." inside quotes used to leak verbatim.
            let quoted = redact_request(&rest[start + 1..start + 1 + end]);
            push(&mut out, "text", &quoted);
            rest = &rest[start + 1 + end + 1..];
        } else { break; }
    }
    let toks: Vec<&str> = request.split_whitespace().collect();
    for (i, tok) in toks.iter().enumerate() {
        let clean = tok.trim_matches(|c: char| ",.;()".contains(c));
        if let Some((k, v)) = clean.split_once('=') {
            if !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
                let key = k.to_lowercase();
                // Secret-named values never enter the prediction:
                // arguments are printed/logged by callers, so
                // `api_key=...` / `password=...` keep only the
                // key name with a redacted value.
                let raw = v.trim_matches(|c: char| ",.;()".contains(c));
                // Secret-shaped values leak under plain keys too
                // (note=sk-..., contact=ali@example.com).
                let value = if is_secret_key(&key)
                    || redact_request(raw) != raw
                {
                    "[redacted]"
                } else {
                    raw
                };
                push(&mut out, &key, value);
                continue;
            }
        }
        let lower = clean.to_lowercase();
        let next = toks.get(i + 1).map(|t| t.trim_matches(|c: char| ",.;()".contains(c)));
        match lower.as_str() {
            "limit" | "top" | "first" => if let Some(n) = next { if num(n) { push(&mut out, "limit", n); } },
            // Wave 16: "up to N" -> limit.
            "up" => if next.map(|t| t.eq_ignore_ascii_case("to")).unwrap_or(false) {
                if let Some(n) = toks.get(i + 2).map(|t| t.trim_matches(|c: char| ",.;()".contains(c))) {
                    if num(n) { push(&mut out, "limit", n); }
                }
            },
            "under" => if let Some(n) = next {
                if num(n)
                    && toks.get(i + 2).map(|t| t.to_lowercase().starts_with("token")).unwrap_or(false) {
                    push(&mut out, "max_tokens", n);
                }
            },
            "in" => if let Some(f) = next {
                let fl = f.to_lowercase();
                if ["json", "csv", "markdown", "mp4", "wav", "srt", "text"].contains(&fl.as_str())
                    && toks.get(i + 2).map(|t| t.to_lowercase().starts_with("format")).unwrap_or(false) {
                    push(&mut out, "format", &fl);
                }
            },
            _ => {
                if num(&lower) {
                    if let Some(u) = next {
                        let ul = u.to_lowercase();
                        if ul.starts_with("second") { push(&mut out, "duration_s", &lower); }
                        // Wave 16: "within N minutes" -> duration_s.
                        if ul.starts_with("minute") {
                            // Checked: u64::MAX minutes overflowed
                            // `m * 60` (panic in debug builds).
                            if let Ok(m) = lower.parse::<u64>() {
                                if let Some(secs) = m.checked_mul(60) {
                                    push(&mut out, "duration_s", &secs.to_string());
                                }
                            }
                        }
                        if ul.starts_with("token") { push(&mut out, "max_tokens", &lower); }
                        if ul.starts_with("day") { push(&mut out, "days", &lower); }
                    }
                }
            }
        }
    }
    out
}

/// Majority-class baseline accuracy (balanced dataset => 1/N_SECTIONS).
pub fn majority_baseline(examples: &[Example]) -> f32 {
    let mut counts = [0usize; N_SECTIONS];
    for ex in examples {
        if let Some(i) = data::section_index(ex.section) {
            counts[i] += 1;
        }
    }
    *counts.iter().max().unwrap_or(&0) as f32 / examples.len().max(1) as f32
}

/// One labelled run outcome for continuous learning.
#[derive(Debug, Clone)]
pub struct Outcome {
    pub request: String,
    pub correct_section: String,
    pub correct_tools: Vec<String>,
    pub correct_skills: Vec<String>,
    pub success: bool,
    /// Run reward in [-1, 1] (wave 12): +1 verified success, -1 hard
    /// failure, 0 neutral. Drives oversampling weight in replay
    /// learning; never invents a label on its own.
    pub reward: f32,
}

/// Oversampling weight for a run outcome. Success reinforces in
/// proportion to reward; a corrected failure is the most valuable
/// example and weighs most. Range roughly [1.0, 2.5].
pub fn reward_weight(success: bool, reward: f32) -> f32 {
    let r = finite_clamp(reward, -1.0, 1.0, 0.0);
    if success {
        1.0 + r.max(0.0)
    } else {
        1.5 + (-r).max(0.0)
    }
}

/// Gate-set validation shared by every gated learning path.
/// An empty gate evaluates to accuracy 0 before AND after, so it
/// used to keep every update unconditionally -- no protection at
/// all. Returns Ok(false) for an empty gate (keep nothing),
/// Err for a gate example whose section is unknown (its accuracy
/// contribution is meaningless in the same way).
fn gate_usable(gate: &[Example]) -> Result<bool, BrainError> {
    if gate.is_empty() {
        return Ok(false);
    }
    for ex in gate {
        if data::section_index(ex.section).is_none() {
            return Err(BrainError::UnknownSection(ex.section.to_string()));
        }
    }
    Ok(true)
}

fn examples_usable(examples: &[Example]) -> Result<(), BrainError> {
    for ex in examples {
        if data::section_index(ex.section).is_none() {
            return Err(BrainError::UnknownSection(ex.section.to_string()));
        }
    }
    Ok(())
}

impl Brain {
    /// Gated online update: apply the update, evaluate on a gate set
    /// (held-out examples), and keep the update only if section
    /// accuracy does not drop by more than `tolerance` below the
    /// trained anchor's gate accuracy. Returns Ok(true) if kept,
    /// Ok(false) if rolled back.
    ///
    /// The reference is the anchor (weights as trained/loaded), NOT
    /// the accuracy before this one step: a per-step reference is a
    /// ratchet -- five corrections each within tolerance of the
    /// previous step cumulatively eroded held-out routing by more
    /// than the tolerance (wave 15: 0.9528 -> 0.9278 at tolerance
    /// 0.02). Anchoring the gate bounds cumulative drift from the
    /// trained routing, which is what the tolerance promises. With
    /// no anchor (never trained/loaded) the current accuracy is the
    /// reference, as before.
    ///
    /// This gate exists because ungated single-example updates measurably
    /// damaged routing in testing (held-out 80.6% -> 65.3% after five
    /// repeated corrections on one out-of-distribution request, even with
    /// SGD + proximal anchor regularisation).
    pub fn update_from_outcome_gated(
        &mut self,
        outcome: &Outcome,
        gate: &[Example],
        tolerance: f32,
        lr: f32,
    ) -> Result<bool, BrainError> {
        if !gate_usable(gate)? {
            return Ok(false);
        }
        let tolerance = finite_clamp(tolerance, 0.0, 1.0, 0.0);
        let before_acc = match &self.anchor {
            Some(anchor) => Brain {
                params: anchor.clone(),
                anchor: None,
                adam_m: vec![0f32; N_PARAMS],
                adam_v: vec![0f32; N_PARAMS],
                adam_t: 0,
                update_count: 0,
                trained_examples: 0,
            }
            .evaluate(gate)
            .section_accuracy,
            None => self.evaluate(gate).section_accuracy,
        };
        let saved_params = self.params.clone();
        let saved_updates = self.update_count;
        let tools: Vec<&str> = outcome.correct_tools.iter().map(|s| s.as_str()).collect();
        let skills: Vec<&str> = outcome.correct_skills.iter().map(|s| s.as_str()).collect();
        self.update_from_outcome(
            &outcome.request,
            Some(&outcome.correct_section),
            &tools,
            &skills,
            outcome.success,
            lr,
        )?;
        let after_acc = self.evaluate(gate).section_accuracy;
        if after_acc + tolerance < before_acc {
            self.params = saved_params;
            self.update_count = saved_updates;
            return Ok(false);
        }
        Ok(true)
    }

    /// Recommended continuous-learning path: fine-tune on accumulated
    /// outcomes mixed with replay examples from the original training set
    /// (outcomes oversampled by reward weight: copies =
    /// round(10 * reward_weight), so a verified success at reward +1
    /// gets 20 copies as in wave 11, a hard corrected failure 25, a
    /// neutral success 10), low learning rate, few epochs. Replay
    /// prevents catastrophic forgetting far better than single-example
    /// steps. Prefer `learn_from_outcomes_gated` for persistence.
    pub fn learn_from_outcomes(
        &mut self,
        outcomes: &[Outcome],
        replay: &[Example],
        epochs: usize,
    ) -> Result<TrainReport, BrainError> {
        let mut examples: Vec<Example> = replay.to_vec();
        for o in outcomes {
            let sec_idx = data::section_index(&o.correct_section)
                .ok_or_else(|| BrainError::UnknownSection(o.correct_section.clone()))?;
            for t in &o.correct_tools {
                if data::tool_index(t).is_none() {
                    return Err(BrainError::UnknownTool(t.clone()));
                }
            }
            for s in &o.correct_skills {
                if data::skill_index(s).is_none() {
                    return Err(BrainError::UnknownSkill(s.clone()));
                }
            }
            let tool_refs: Vec<&str> = o.correct_tools.iter().map(|s| s.as_str()).collect();
            let skill_refs: Vec<&str> = o.correct_skills.iter().map(|s| s.as_str()).collect();
            let copies = (10.0 * reward_weight(o.success, o.reward)).round() as usize;
            for _ in 0..copies.clamp(5, 40) {
                examples.push(Example {
                    request: o.request.clone(),
                    section: SECTIONS[sec_idx],
                    sub_intent: "online",
                    tools: leak_names(&tool_refs, TOOLS),
                    skills: leak_names(&skill_refs, SKILLS),
                    held_out: false,
                    mode: "online",
                    difficulty: 3,
                    weight: 1.0,
                });
            }
        }
        // Gentle fine-tune: cosine decay from a low peak. Flat
        // 0.002 over a large replay set measurably damaged
        // held-out routing after the wide round grew replay.
        Ok(self.train_cosine(&examples, epochs, 0.001))
    }
}

// ================= Wave 12: curriculum + continuous-learning loop =================

/// Curriculum stage plan (easy -> hard): (max difficulty, epochs, lr)
/// for a total epoch budget. Stage 1 canonical positives only,
/// stage 2 adds paraphrases (en/fa), stage 3 adds hard negatives and
/// error-driven examples. Later stages keep earlier examples (replay),
/// so nothing easy is forgotten while hard modes are introduced.
pub fn curriculum_stages(total_epochs: usize) -> Vec<(u8, usize, f32)> {
    // Wave 13: difficulty 4 (ambiguous / refusal / hard-negative-v2 /
    // clarify) enters last, cumulative replay throughout.
    let total = total_epochs.max(4);
    let s1 = (total / 4).max(1);
    let s2 = (total.saturating_mul(30) / 100).max(1);
    let s3 = (total.saturating_mul(30) / 100).max(1);
    let s4 = total.saturating_sub(s1 + s2 + s3).max(1);
    vec![(1, s1, 0.008), (2, s2, 0.006), (3, s3, 0.0045), (4, s4, 0.003)]
}

/// Wave-12 curriculum, preserved exactly for before/after comparison.
pub fn curriculum_stages_wave12(total_epochs: usize) -> Vec<(u8, usize, f32)> {
    let total = total_epochs.max(3);
    let s1 = (total / 4).max(1);
    let s2 = (total.saturating_mul(35) / 100).max(1);
    let s3 = total.saturating_sub(s1 + s2).max(1);
    vec![(1, s1, 0.008), (2, s2, 0.006), (3, s3, 0.004)]
}

/// Wave 21 first-run budget: maximum examples per curriculum
/// stage epoch in the default `train_curriculum`. The full
/// 37,740-example set over cumulative stages was ~305k
/// example-passes, so a fresh-install `brain predict` (which
/// trains once, then persists weights) produced no output for
/// >60 s and looked hung. The default path now trains on a
/// deterministic stratified sample (section x mode x difficulty
/// round-robin, so the mix is preserved); `train_curriculum_full`
/// keeps the exact old diet for offline comparison/eval.
pub const CURRICULUM_STAGE_CAP: usize = 9_000;

/// Deterministic stratified sample: group by
/// (section, mode, difficulty) in first-seen order, round-robin
/// one from each group until `cap`. No RNG, no leakage change:
/// sampled examples are a subset of the given training set.
fn stratified_sample(
    examples: &[&Example],
    cap: usize,
    rotation_num: usize,
    rotation_den: usize,
) -> Vec<Example> {
    if examples.len() <= cap {
        return examples.iter().map(|e| (*e).clone()).collect();
    }
    let mut groups: Vec<Vec<&Example>> = Vec::new();
    let mut keys: Vec<(&str, &str, u8)> = Vec::new();
    for ex in examples {
        let key = (ex.section, ex.mode, ex.difficulty);
        match keys.iter().position(|k| *k == key) {
            Some(i) => groups[i].push(ex),
            None => {
                keys.push(key);
                groups.push(vec![ex]);
            }
        }
    }
    // Proportional allocation (largest remainder), preserving
    // the section/mode/difficulty mix of the full stage subset.
    // (Sqrt allocation was measured worse on held-out v7 tool F1.)
    let weights: Vec<f64> = groups.iter()
        .map(|g| g.len() as f64).collect();
    let total: f64 = weights.iter().sum();
    let mut alloc: Vec<usize> = weights.iter().zip(groups.iter())
        .map(|(w, g)| ((cap as f64 * w / total) as usize).min(g.len()))
        .collect();
    let mut remainders: Vec<(usize, f64)> = weights.iter().enumerate()
        .map(|(i, w)| {
            let exact = cap as f64 * w / total;
            (i, exact - exact.floor())
        })
        .collect();
    remainders.sort_by(|a, b| b.1.partial_cmp(&a.1)
        .unwrap_or(std::cmp::Ordering::Equal));
    let mut assigned: usize = alloc.iter().sum();
    while assigned < cap {
        let mut progressed = false;
        for (i, _) in &remainders {
            if assigned >= cap {
                break;
            }
            if alloc[*i] < groups[*i].len() {
                alloc[*i] += 1;
                assigned += 1;
                progressed = true;
            }
        }
        if !progressed {
            break;
        }
    }
    // Evenly spaced picks within each group, rotated by epoch so
    // successive epochs cover different examples of the stage.
    let den = rotation_den.max(1);
    let mut out: Vec<Example> = Vec::with_capacity(cap);
    for (group, &take) in groups.iter().zip(alloc.iter()) {
        if take == 0 {
            continue;
        }
        let shift = group.len().saturating_mul(rotation_num % den) / den;
        for i in 0..take {
            let pos = (i * group.len() / take + shift) % group.len();
            out.push(group[pos].clone());
        }
    }
    out
}

impl Brain {
    /// Train with the easy->hard curriculum over multi-mode
    /// examples, budgeted for first-run latency (wave 21):
    /// each stage epoch sees at most [`CURRICULUM_STAGE_CAP`]
    /// stratified examples. This is the shipped predict path.
    pub fn train_curriculum(&mut self, examples: &[Example], total_epochs: usize) -> TrainReport {
        self.train_curriculum_budgeted(
            examples, total_epochs, CURRICULUM_STAGE_CAP, &mut |_, _, _| {})
    }

    /// Budgeted curriculum with a progress callback
    /// `(stage_index, epochs_done, total_epochs)` after each
    /// stage, so a first-run caller can show progress instead
    /// of silence. `stage_cap == 0` means uncapped.
    pub fn train_curriculum_budgeted(
        &mut self,
        examples: &[Example],
        total_epochs: usize,
        stage_cap: usize,
        progress: &mut dyn FnMut(usize, usize, usize),
    ) -> TrainReport {
        self.train_curriculum_stages(
            examples, curriculum_stages(total_epochs), stage_cap, progress)
    }

    /// Exact pre-wave-21 curriculum diet (every example, every
    /// stage). Offline comparison/eval only; far too slow for a
    /// first-run predict on a fresh data dir.
    pub fn train_curriculum_full(
        &mut self, examples: &[Example], total_epochs: usize,
    ) -> TrainReport {
        self.train_curriculum_stages(
            examples, curriculum_stages(total_epochs), 0, &mut |_, _, _| {})
    }

    /// Wave-12 recipe (3-stage curriculum), for before/after on v3.
    pub fn train_curriculum_wave12(&mut self, examples: &[Example], total_epochs: usize) -> TrainReport {
        self.train_curriculum_stages(
            examples, curriculum_stages_wave12(total_epochs), 0, &mut |_, _, _| {})
    }

    fn train_curriculum_stages(
        &mut self,
        examples: &[Example],
        stages: Vec<(u8, usize, f32)>,
        stage_cap: usize,
        progress: &mut dyn FnMut(usize, usize, usize),
    ) -> TrainReport {
        let start = std::time::Instant::now();
        let total_epochs: usize = stages.iter()
            .fold(0usize, |acc, (_, e, _)| acc.saturating_add(*e));
        let mut steps = 0usize;
        let (mut first_loss, mut last_loss) = (0f32, 0f32);
        let mut epochs_done = 0usize;
        for (stage_idx, (max_diff, epochs, lr)) in stages.into_iter().enumerate() {
            let filtered: Vec<&Example> = examples.iter()
                .filter(|e| e.difficulty <= max_diff)
                .collect();
            if filtered.is_empty() {
                continue;
            }
            if stage_cap == 0 {
                let subset: Vec<Example> =
                    filtered.iter().map(|e| (*e).clone()).collect();
                let report = self.train(&subset, epochs, lr);
                if epochs_done == 0 {
                    first_loss = report.first_epoch_loss;
                }
                last_loss = report.last_epoch_loss;
                steps += report.steps;
            } else {
                // Rotating stratified sample per epoch: coverage
                // of the full stage subset grows across epochs
                // while per-epoch work stays budgeted.
                for epoch in 0..epochs {
                    let subset = stratified_sample(
                        &filtered, stage_cap, epoch, epochs);
                    let report = self.train(&subset, 1, lr);
                    if epochs_done == 0 && epoch == 0 {
                        first_loss = report.first_epoch_loss;
                    }
                    last_loss = report.last_epoch_loss;
                    steps += report.steps;
                }
            }
            epochs_done += epochs;
            progress(stage_idx, epochs_done, total_epochs);
        }
        TrainReport {
            epochs: epochs_done,
            examples: examples.len(),
            steps,
            first_epoch_loss: first_loss,
            last_epoch_loss: last_loss,
            seconds: start.elapsed().as_secs_f64(),
        }
    }

    /// Load persisted weights, or train the budgeted curriculum
    /// once and persist atomically (tmp + rename, so a killed
    /// first run never leaves a half-written weights file that
    /// the next run would reject and retrain from scratch).
    /// Returns `(brain, trained_now)`. This is the fast
    /// first-run path a `brain predict` caller should use.
    pub fn load_or_train_fast(
        path: &Path,
        seed: u64,
        total_epochs: usize,
        progress: &mut dyn FnMut(usize, usize, usize),
    ) -> (Brain, bool) {
        if let Ok(brain) = Brain::load(path) {
            return (brain, false);
        }
        let mut brain = Brain::new_seeded(seed);
        let train = data::train_set();
        brain.train_curriculum_budgeted(
            &train, total_epochs, CURRICULUM_STAGE_CAP, progress);
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        // save() is atomic with a unique tmp name; the old fixed
        // "weights.tmp" name silently persisted nothing when a
        // stale directory or concurrent writer held that name.
        let _ = brain.save(path);
        (brain, true)
    }

    /// Reward-scaled single-outcome update: the step size grows with
    /// |reward| (bounded), so a hard failure corrects more than a
    /// neutral one. Still a low-level primitive; gated/replay paths
    /// are the supported continuous-learning routes.
    pub fn update_from_outcome_rewarded(
        &mut self,
        outcome: &Outcome,
        lr: f32,
    ) -> Result<f32, BrainError> {
        let tools: Vec<&str> = outcome.correct_tools.iter().map(|s| s.as_str()).collect();
        let skills: Vec<&str> = outcome.correct_skills.iter().map(|s| s.as_str()).collect();
        let scale = 0.5 + 0.5 * finite_clamp(outcome.reward, -1.0, 1.0, 0.0).abs();
        self.update_from_outcome(
            &outcome.request,
            Some(&outcome.correct_section),
            &tools,
            &skills,
            outcome.success,
            lr * scale,
        )
    }

    /// Gated replay learning (wave-12 loop improvement): learn from
    /// outcomes on a snapshot, evaluate on a held-out gate set, and
    /// roll back params + Adam state + counters if section accuracy
    /// regresses beyond `tolerance` — or if a correction was not
    /// actually learned (wave-21 integration: with the budgeted
    /// curriculum the blend could keep an update whose correction
    /// still routed to the wrong section, a false "kept"). Returns
    /// Ok(true) only when kept *and* every outcome now routes to
    /// its correct section.
    pub fn learn_from_outcomes_gated(
        &mut self,
        outcomes: &[Outcome],
        replay: &[Example],
        gate: &[Example],
        tolerance: f32,
        epochs: usize,
    ) -> Result<bool, BrainError> {
        if outcomes.is_empty() || epochs == 0 {
            // Nothing to learn: training on replay alone and
            // reporting a kept update would mutate the brain
            // (and its counters) for no correction.
            return Ok(false);
        }
        if !gate_usable(gate)? {
            return Ok(false);
        }
        examples_usable(replay)?;
        let tolerance = finite_clamp(tolerance, 0.0, 1.0, 0.0);
        let before = self.evaluate(gate).section_accuracy;
        let saved = (
            self.params.clone(),
            self.adam_m.clone(),
            self.adam_v.clone(),
            self.adam_t,
            self.update_count,
            self.trained_examples,
            self.anchor.clone(),
        );
        self.learn_from_outcomes(outcomes, replay, epochs)?;
        // WiSE-FT blend toward pre-update weights: bounds
        // cumulative drift across repeated gated rounds.
        for (p, old) in self.params.iter_mut().zip(saved.0.iter()) {
            *p = 0.7 * *p + 0.3 * old;
        }
        let after = self.evaluate(gate).section_accuracy;
        let learned = outcomes.iter().all(|o| {
            self.predict(&o.request).section == o.correct_section
        });
        if after + tolerance < before || !learned {
            self.params = saved.0;
            self.adam_m = saved.1;
            self.adam_v = saved.2;
            self.adam_t = saved.3;
            self.update_count = saved.4;
            self.trained_examples = saved.5;
            self.anchor = saved.6;
            return Ok(false);
        }
        // The anchor is the blended weights actually kept;
        // train_cosine anchored on the pre-blend result.
        self.anchor = Some(self.params.clone());
        Ok(true)
    }

    /// Confusion counts on a labelled set: (expected, predicted, n),
    /// sorted by n descending. Feeds error-driven example generation.
    pub fn confusion(&self, examples: &[Example]) -> Vec<(&'static str, &'static str, usize)> {
        let mut counts: Vec<(&'static str, &'static str, usize)> = Vec::new();
        for ex in examples {
            let pred = self.predict(&ex.request).section;
            if pred != ex.section {
                match counts.iter_mut().find(|(e, p, _)| *e == ex.section && *p == pred) {
                    Some(c) => c.2 += 1,
                    None => counts.push((ex.section, pred, 1)),
                }
            }
        }
        counts.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(b.0)));
        counts
    }
}

/// Build error-driven training examples from real failures:
/// (request, expected_section, predicted_section). Correct
/// predictions are skipped; unknown sections are refused (the brain
/// never invents ground truth). Weight 1.8, difficulty 3.
pub fn error_driven_examples(
    failures: &[(&str, &str, &str)],
) -> Result<Vec<Example>, BrainError> {
    let mut out = Vec::new();
    for (request, expected, predicted) in failures {
        let sec_idx = data::section_index(expected)
            .ok_or_else(|| BrainError::UnknownSection(expected.to_string()))?;
        if data::section_index(predicted).is_none() {
            return Err(BrainError::UnknownSection(predicted.to_string()));
        }
        if expected == predicted {
            continue;
        }
        out.push(Example {
            request: request.to_string(),
            section: SECTIONS[sec_idx],
            sub_intent: "error-driven",
            tools: &[],
            skills: &[],
            held_out: false,
            mode: "error_driven",
            difficulty: 3,
            weight: 1.8,
        });
    }
    Ok(out)
}

// ================= Wave 13: trajectory reward + learning loop =================

/// One step of a multi-step run trajectory (wave 13).
#[derive(Debug, Clone)]
pub struct StepOutcome {
    pub request: String,
    pub correct_section: String,
    pub correct_tools: Vec<String>,
    pub correct_skills: Vec<String>,
    pub success: bool,
    /// Step reward in [-1, 1].
    pub reward: f32,
}

/// A whole run: ordered steps plus the final verified reward.
/// Credit assignment discounts earlier steps (gamma per step back
/// from the end), so the step nearest the verified outcome carries
/// the most signal; a corrected failed step still weighs most via
/// `reward_weight`. Reward never invents a label: every step must
/// carry its correct section.
#[derive(Debug, Clone)]
pub struct TrajectoryOutcome {
    pub steps: Vec<StepOutcome>,
    pub final_reward: f32,
}

pub fn trajectory_examples(
    traj: &TrajectoryOutcome,
    gamma: f32,
) -> Result<Vec<Example>, BrainError> {
    let gamma = finite_clamp(gamma, 0.0, 1.0, 0.8);
    let final_scale = 1.0 + 0.5 * finite_clamp(traj.final_reward, -1.0, 1.0, 0.0).abs();
    let n = traj.steps.len();
    let mut out = Vec::new();
    for (i, step) in traj.steps.iter().enumerate() {
        let sec_idx = data::section_index(&step.correct_section)
            .ok_or_else(|| BrainError::UnknownSection(step.correct_section.clone()))?;
        for t in &step.correct_tools {
            if data::tool_index(t).is_none() {
                return Err(BrainError::UnknownTool(t.clone()));
            }
        }
        for s in &step.correct_skills {
            if data::skill_index(s).is_none() {
                return Err(BrainError::UnknownSkill(s.clone()));
            }
        }
        let discount = gamma.powi((n - 1 - i) as i32);
        let weight = finite_clamp(
            reward_weight(step.success, step.reward) * discount * final_scale,
            0.1, 2.5, 1.0);
        let tool_refs: Vec<&str> = step.correct_tools.iter().map(|s| s.as_str()).collect();
        let skill_refs: Vec<&str> = step.correct_skills.iter().map(|s| s.as_str()).collect();
        out.push(Example {
            request: step.request.clone(),
            section: SECTIONS[sec_idx],
            sub_intent: "trajectory",
            tools: leak_names(&tool_refs, TOOLS),
            skills: leak_names(&skill_refs, SKILLS),
            held_out: false,
            mode: "trajectory",
            difficulty: 3,
            weight,
        });
    }
    Ok(out)
}

impl Brain {
    /// Gated learning from weighted examples (wave-13 loop core):
    /// examples oversampled x10 mixed with replay, 2 epochs at low
    /// lr, full rollback (params + Adam + counters) if gate accuracy
    /// regresses beyond tolerance. Returns Ok(true) if kept.
    pub fn learn_from_examples_gated(
        &mut self,
        examples: &[Example],
        replay: &[Example],
        gate: &[Example],
        tolerance: f32,
    ) -> Result<bool, BrainError> {
        if examples.is_empty() {
            // Nothing to learn (see learn_from_outcomes_gated).
            return Ok(false);
        }
        if !gate_usable(gate)? {
            return Ok(false);
        }
        examples_usable(examples)?;
        examples_usable(replay)?;
        let tolerance = finite_clamp(tolerance, 0.0, 1.0, 0.0);
        let before = self.evaluate(gate).section_accuracy;
        let saved = (
            self.params.clone(), self.adam_m.clone(), self.adam_v.clone(),
            self.adam_t, self.update_count, self.trained_examples,
            self.anchor.clone(),
        );
        let mut mixed: Vec<Example> = replay.to_vec();
        for _ in 0..10 {
            mixed.extend(examples.iter().cloned());
        }
        self.train_cosine(&mixed, 2, 0.001);
        // WiSE-FT blend toward pre-update weights (see
        // learn_from_outcomes_gated): repeated rounds otherwise
        // drift past the gate tolerance cumulatively.
        for (p, old) in self.params.iter_mut().zip(saved.0.iter()) {
            *p = 0.5 * *p + 0.5 * old;
        }
        let after = self.evaluate(gate).section_accuracy;
        if after + tolerance < before {
            self.params = saved.0;
            self.adam_m = saved.1;
            self.adam_v = saved.2;
            self.adam_t = saved.3;
            self.update_count = saved.4;
            self.trained_examples = saved.5;
            self.anchor = saved.6;
            return Ok(false);
        }
        self.anchor = Some(self.params.clone());
        Ok(true)
    }

    /// Continuous-learning loop step from run trajectories with
    /// reward credit assignment, gated on a held-out set.
    pub fn learn_from_trajectories_gated(
        &mut self,
        trajectories: &[TrajectoryOutcome],
        replay: &[Example],
        gate: &[Example],
        tolerance: f32,
    ) -> Result<bool, BrainError> {
        let mut examples = Vec::new();
        for traj in trajectories {
            examples.extend(trajectory_examples(traj, 0.8)?);
        }
        self.learn_from_examples_gated(&examples, replay, gate, tolerance)
    }
}

// ================= Wave 19 wide: preference, wide trainer,
// calibration, hard mining, redaction, replay buffer =================

/// One preference pair for DPO-style training: for this request,
/// routing to `chosen_section` is preferred over
/// `rejected_section`. Pairs are built from known confusable
/// section boundaries (hard negatives), never from an external
/// teacher model.
#[derive(Debug, Clone)]
pub struct PreferencePair {
    pub request: String,
    pub chosen_section: String,
    pub rejected_section: String,
    pub weight: f32,
}

/// Confusable section boundaries used to build preference pairs
/// from labelled examples (chosen = true section, rejected = the
/// rival the boundary is known to leak toward).
pub const CONFUSABLE: &[(&str, &str)] = &[
    ("video", "media"), ("media", "video"), ("news", "telegram"),
    ("telegram", "news"), ("gateway", "website"), ("website", "gateway"),
    ("scanner", "core"), ("core", "scanner"), ("code", "core"),
    ("orchestration", "core"), ("core", "orchestration"),
    ("video", "core"), ("gateway", "core"), ("news", "core"),
];

/// Build preference pairs from labelled examples on confusable
/// boundaries. Deterministic; at most `per_boundary` pairs each.
pub fn preference_pairs_from_examples(
    examples: &[Example],
    per_boundary: usize,
) -> Vec<PreferencePair> {
    let mut out = Vec::new();
    for (chosen, rejected) in CONFUSABLE {
        let mut taken = 0usize;
        for ex in examples.iter().filter(|e| e.section == *chosen) {
            if taken >= per_boundary {
                break;
            }
            // Skip refusal-category label rows: preference is about
            // routing, not permission.
            if ex.request.starts_with("Refusal category") {
                continue;
            }
            out.push(PreferencePair {
                request: ex.request.clone(),
                chosen_section: chosen.to_string(),
                rejected_section: rejected.to_string(),
                weight: 1.0,
            });
            taken += 1;
        }
    }
    out
}

impl Brain {
    /// DPO-style preference training on section logits:
    /// loss = -log sigmoid(beta * ((logp_chosen - logp_rejected)
    ///        - (ref_chosen - ref_rejected)))
    /// where the reference margin is taken from the anchor
    /// snapshot (the trained weights before preference tuning),
    /// exactly the DPO reference-policy role. Without an anchor
    /// the reference margin is 0 (plain pairwise margin loss,
    /// labelled as such). Gradient flows through the shared
    /// backprop path; tool/skill heads are untouched.
    pub fn train_preferences(
        &mut self,
        pairs: &[PreferencePair],
        epochs: usize,
        lr: f32,
        beta: f32,
    ) -> Result<TrainReport, BrainError> {
        let start = std::time::Instant::now();
        let beta = finite_clamp(beta, 0.05, 2.0, 0.3);
        // Reference margins from the anchor, computed once.
        let ref_margins: Vec<f32> = match &self.anchor {
            Some(anchor) => {
                let reference = Brain {
                    params: anchor.clone(),
                    anchor: None,
                    adam_m: vec![0f32; N_PARAMS],
                    adam_v: vec![0f32; N_PARAMS],
                    adam_t: 0,
                    update_count: 0,
                    trained_examples: 0,
                };
                pairs.iter().map(|pair| {
                    let f = reference.forward(&features(&pair.request));
                    let probs = softmax(&f.sec_logits);
                    let c = data::section_index(&pair.chosen_section).unwrap_or(0);
                    let r = data::section_index(&pair.rejected_section).unwrap_or(0);
                    probs[c].max(1e-9).ln() - probs[r].max(1e-9).ln()
                }).collect()
            }
            None => vec![0f32; pairs.len()],
        };
        for pair in pairs {
            if data::section_index(&pair.chosen_section).is_none() {
                return Err(BrainError::UnknownSection(pair.chosen_section.clone()));
            }
            if data::section_index(&pair.rejected_section).is_none() {
                return Err(BrainError::UnknownSection(pair.rejected_section.clone()));
            }
            if pair.chosen_section == pair.rejected_section {
                // Constant loss, zero gradient, anchor overwritten:
                // a meaningless pair must not train silently.
                return Err(BrainError::InvalidPreferencePair(format!(
                    "chosen and rejected section are both {}",
                    pair.chosen_section
                )));
            }
        }
        let feats_cache: Vec<Vec<usize>> =
            pairs.iter().map(|p| features(&p.request)).collect();
        let mut rng = Rng(0xD90);
        let mut order: Vec<usize> = (0..pairs.len()).collect();
        let mut grad = vec![0f32; N_PARAMS];
        let (mut first_loss, mut last_loss, mut steps) = (0f32, 0f32, 0usize);
        for epoch in 0..epochs {
            for i in (1..order.len()).rev() {
                let j = rng.below(i + 1);
                order.swap(i, j);
            }
            let mut epoch_loss = 0f32;
            for chunk in order.chunks(32) {
                let mut touched = Touched::new();
                for &idx in chunk {
                    let pair = &pairs[idx];
                    let f = self.forward(&feats_cache[idx]);
                    let probs = softmax(&f.sec_logits);
                    let c = data::section_index(&pair.chosen_section).unwrap();
                    let r = data::section_index(&pair.rejected_section).unwrap();
                    let margin = probs[c].max(1e-9).ln() - probs[r].max(1e-9).ln();
                    let z = beta * (margin - ref_margins[idx]);
                    let w = finite_clamp(pair.weight, 0.1, 4.0, 1.0);
                    epoch_loss += w * -sigmoid(z).max(1e-9).ln();
                    // d loss / d margin = -w * beta * sigmoid(-z);
                    // d margin / d logits: chosen +1 - p_c ... via
                    // log-softmax Jacobian, simplified to the
                    // standard DPO gradient on log-probs:
                    // dsec[k] = coeff * (delta_kc - delta_kr
                    //           - (p_c - p_r) * [k in {c,r}] adj)
                    // Using exact log-softmax derivatives:
                    // d logp_c/dlogit_k = delta_kc - p_k,
                    // d logp_r/dlogit_k = delta_kr - p_k, so
                    // d margin/dlogit_k = delta_kc - delta_kr.
                    let coeff = -w * beta * sigmoid(-z);
                    let mut dsec = [0f32; N_SECTIONS];
                    dsec[c] += coeff;
                    dsec[r] -= coeff;
                    let dtool = [0f32; N_TOOLS];
                    let dskill = [0f32; N_SKILLS];
                    self.backprop(&f, &feats_cache[idx], &dsec, &dtool, &dskill,
                                  &mut grad, &mut touched);
                }
                let inv = 1.0 / chunk.len() as f32;
                for g in grad[OFF_W1..].iter_mut() { *g *= inv; }
                for &b in touched.iter() {
                    let base = OFF_EMB + b * EMB_DIM;
                    for g in grad[base..base + EMB_DIM].iter_mut() { *g *= inv; }
                }
                self.adam_step(&mut grad, &touched, lr);
                for g in grad[OFF_W1..].iter_mut() { *g = 0.0; }
                for &b in touched.iter() {
                    let base = OFF_EMB + b * EMB_DIM;
                    for g in grad[base..base + EMB_DIM].iter_mut() { *g = 0.0; }
                }
                steps += 1;
            }
            let mean = epoch_loss / pairs.len().max(1) as f32;
            if epoch == 0 { first_loss = mean; }
            last_loss = mean;
        }
        self.anchor = Some(self.params.clone());
        Ok(TrainReport {
            epochs,
            examples: pairs.len(),
            steps,
            first_epoch_loss: first_loss,
            last_epoch_loss: last_loss,
            seconds: start.elapsed().as_secs_f64(),
        })
    }

    /// Preference accuracy: fraction of pairs where the chosen
    /// section's probability exceeds the rejected section's.
    pub fn preference_accuracy(&self, pairs: &[PreferencePair]) -> f32 {
        if pairs.is_empty() {
            return 0.0;
        }
        let mut ok = 0usize;
        for pair in pairs {
            let pred = self.predict(&pair.request);
            let p = |name: &str| pred.section_probs.iter()
                .find(|(s, _)| *s == name).map(|(_, v)| *v).unwrap_or(0.0);
            if p(&pair.chosen_section) > p(&pair.rejected_section) {
                ok += 1;
            }
        }
        ok as f32 / pairs.len() as f32
    }

    /// Wide curriculum trainer (round 9): difficulty stages with
    /// cumulative replay (as `train_curriculum`), warmup+cosine LR
    /// inside each stage, and an EMA shadow of the weights. The
    /// EMA weights are kept only if they beat the raw weights on
    /// a deterministic internal validation split (every 20th
    /// training example -- never a held-out set, so selection
    /// cannot contaminate held-out measurement).
    pub fn train_curriculum_wide(
        &mut self,
        examples: &[Example],
        total_epochs: usize,
    ) -> TrainReport {
        let start = std::time::Instant::now();
        let stages = curriculum_stages(total_epochs);
        let mut ema = self.params.clone();
        let (mut steps, mut epochs_done) = (0usize, 0usize);
        let (mut first_loss, mut last_loss) = (0f32, 0f32);
        for (max_diff, epochs, lr) in stages {
            let subset: Vec<Example> = examples.iter()
                .filter(|e| e.difficulty <= max_diff)
                .cloned()
                .collect();
            if subset.is_empty() {
                continue;
            }
            let report = self.train_inner(&subset, epochs, lr, true, Some(&mut ema));
            if epochs_done == 0 {
                first_loss = report.first_epoch_loss;
            }
            last_loss = report.last_epoch_loss;
            steps += report.steps;
            epochs_done += epochs;
        }
        // Internal validation split for EMA selection.
        let val: Vec<Example> = examples.iter().step_by(20).cloned().collect();
        if !val.is_empty() {
            let raw_ce = self.evaluate(&val).mean_section_ce;
            let saved = self.params.clone();
            self.params = ema;
            let ema_ce = self.evaluate(&val).mean_section_ce;
            if ema_ce > raw_ce {
                self.params = saved;
            }
            self.anchor = Some(self.params.clone());
        }
        TrainReport {
            epochs: epochs_done,
            examples: examples.len(),
            steps,
            first_epoch_loss: first_loss,
            last_epoch_loss: last_loss,
            seconds: start.elapsed().as_secs_f64(),
        }
    }

    /// Expected calibration error of section confidence (10 bins):
    /// |accuracy - confidence| weighted by bin size. Lower is
    /// better; a router that knows when it is unsure can ask first.
    pub fn calibration_ece(&self, examples: &[Example]) -> f32 {
        if examples.is_empty() {
            return 0.0;
        }
        let mut bins = [(0usize, 0usize, 0f32); 10]; // n, correct, conf sum
        for ex in examples {
            let pred = self.predict(&ex.request);
            let b = ((pred.confidence * 10.0) as usize).min(9);
            bins[b].0 += 1;
            if pred.section == ex.section {
                bins[b].1 += 1;
            }
            bins[b].2 += pred.confidence;
        }
        let n = examples.len() as f32;
        bins.iter().filter(|(count, _, _)| *count > 0).map(|(count, correct, conf)| {
            let acc = *correct as f32 / *count as f32;
            let mean_conf = conf / *count as f32;
            (*count as f32 / n) * (acc - mean_conf).abs()
        }).sum()
    }
}

/// Hard-example mining: the `k` examples with highest section
/// cross-entropy under the current brain (error-driven next-round
/// candidates). Returns (example, ce) sorted hardest first.
pub fn mine_hard_examples(
    brain: &Brain,
    examples: &[Example],
    k: usize,
) -> Vec<(Example, f32)> {
    let mut scored: Vec<(Example, f32)> = examples.iter().map(|ex| {
        let pred = brain.predict(&ex.request);
        let p = pred.section_probs.iter()
            .find(|(s, _)| *s == ex.section).map(|(_, v)| *v).unwrap_or(1e-9);
        (ex.clone(), -p.max(1e-9).ln())
    }).collect();
    scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    scored.truncate(k);
    scored
}

/// Redact secrets and personal identifiers from a request before
/// it is stored for continuous learning: emails, URLs, bearer /
/// api-key shapes, key=value secrets, long digit runs (phone /
/// card / account shapes) and long hex/base64-ish tokens.
/// Deterministic, conservative: routing words survive, identifiers
/// become `[redacted]`. This is a storage gate, not a proof that
/// no identifier can slip through -- labelled as such.
pub fn redact_request(text: &str) -> String {
    // Shape test for one token (already punctuation-trimmed):
    // emails/URLs, known key prefixes, secret-named assignments,
    // long digit runs (any Unicode digits, not only ASCII), and
    // long opaque tokens including dotted JWT shapes (the old
    // alphanumeric-only long-token test let JWTs through, and
    // punctuation-wrapped keys like "(sk-...)" missed the
    // prefix test).
    fn secret_shaped(trimmed: &str, lower: &str) -> bool {
        let digits = trimmed.chars().filter(|c| c.is_numeric()).count();
        digits >= 7
            || lower.contains('@')
            || lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("www.")
            || lower.starts_with("sk-")
            || lower.starts_with("ghp_")
            || lower.starts_with("github_pat_")
            || lower.starts_with("xox")
            || lower.contains("api_key")
            || lower.contains("apikey")
            || lower.contains("password")
            || lower.contains("secret")
            || lower.contains("token=")
            || lower.contains("token:")
            || (trimmed.len() >= 24
                && trimmed.chars().all(|c| c.is_ascii_alphanumeric()
                    || matches!(c, '-' | '_' | '.' | '/' | '+' | '='))
                && trimmed.chars().any(|c| c.is_ascii_digit())
                && trimmed.chars().any(|c| c.is_ascii_alphabetic()))
            || (trimmed.len() >= 24
                && trimmed.matches('.').count() >= 2
                && trimmed.chars().all(|c| c.is_ascii_alphanumeric()
                    || matches!(c, '-' | '_' | '.')))
    }
    fn trim_punct(tok: &str) -> &str {
        tok.trim_matches(|c: char| matches!(c,
            '"' | '\'' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>'
            | ',' | ';'))
    }
    // Labels whose value is the NEXT token ("Bearer <value>",
    // "password: <value>"). Bare "token" is excluded: "token
    // budget" is routing language, not a secret; "token:" with
    // a colon still counts.
    fn is_value_label(lower: &str) -> bool {
        let (label, colon) = match lower.strip_suffix(':') {
            Some(stripped) => (stripped, true),
            None => (lower, false),
        };
        matches!(label,
            "bearer" | "authorization" | "password" | "passwd"
            | "passcode" | "pwd"
            | "secret" | "api_key" | "apikey" | "api-key"
            | "credential" | "credentials" | "access_token"
            | "refresh_token" | "private_key")
            || (colon && label == "token")
    }

    let toks: Vec<&str> = text.split_whitespace().collect();
    // Split phone numbers: a run of digit-ish tokens totalling
    // 7+ digits ("+93 700 123 4567") is one identifier even
    // though each token alone is short.
    let digitish = |tok: &str| -> Option<usize> {
        let t = trim_punct(tok);
        let digits = t.chars().filter(|c| c.is_numeric()).count();
        if digits > 0
            && t.chars().all(|c| c.is_numeric()
                || matches!(c, '+' | '-' | '(' | ')'))
        {
            Some(digits)
        } else {
            None
        }
    };
    let mut phone_run = vec![false; toks.len()];
    let mut i = 0;
    while i < toks.len() {
        if digitish(toks[i]).is_some() {
            let mut j = i;
            let mut total = 0usize;
            while j < toks.len() {
                match digitish(toks[j]) {
                    Some(d) => { total += d; j += 1; }
                    None => break,
                }
            }
            if j - i >= 2 && total >= 7 {
                for slot in &mut phone_run[i..j] {
                    *slot = true;
                }
            }
            i = j;
        } else {
            i += 1;
        }
    }

    let mut out: Vec<String> = Vec::new();
    let mut redact_next = false;
    for (idx, tok) in toks.iter().enumerate() {
        let trimmed = trim_punct(tok);
        let lower = trimmed.to_lowercase();
        if redact_next {
            // "Authorization: Bearer <value>", "password is
            // <value>", "api key is <value>": keep the label
            // words, redact the value after them.
            if matches!(lower.as_str(), "bearer" | "is" | "is:" | "=" | ":" | "key") {
                out.push(tok.to_string());
                continue;
            }
            out.push("[redacted]".to_string());
            redact_next = false;
            continue;
        }
        if phone_run[idx] {
            out.push("[redacted]".to_string());
            continue;
        }
        // Bare "token"/"auth" are labels only when a copula
        // follows ("the token is <value>"); "token budget" is
        // routing language and stays.
        let copula_next = toks.get(idx + 1)
            .map(|next| matches!(
                trim_punct(next).to_lowercase().as_str(),
                "is" | "is:" | ":" | "="))
            .unwrap_or(false);
        if is_value_label(&lower)
            || ((lower == "token" || lower == "auth") && copula_next)
            || (lower == "api"
                && toks.get(idx + 1)
                    .map(|next| trim_punct(next).to_lowercase() == "key")
                    .unwrap_or(false))
        {
            out.push(tok.to_string());
            redact_next = true;
            continue;
        }
        // key=value: keep a plain key name (routing signal),
        // redact a secret-named or secret-shaped value. A
        // secret-shaped KEY (email, sk-...) redacts the whole
        // token instead of leaking through the preserved key.
        if let Some((key, value)) = trimmed.split_once('=') {
            let key_lower = key.to_lowercase();
            let plain_key = !key.is_empty()
                && key.chars().all(|c| c.is_ascii_alphanumeric()
                    || c == '_' || c == '-');
            if plain_key
                && !secret_shaped(key, &key_lower)
                && (is_secret_key(&key_lower)
                    || secret_shaped(value, &value.to_lowercase()))
            {
                out.push(format!("{key}=[redacted]"));
                continue;
            }
            if secret_shaped(trimmed, &lower) {
                out.push("[redacted]".to_string());
                continue;
            }
            out.push(tok.to_string());
            continue;
        }
        // key:value with a secret-named key ("password:<value>").
        if let Some((key, value)) = trimmed.split_once(':') {
            let key_lower = key.to_lowercase();
            if !value.is_empty()
                && key.chars().all(|c| c.is_ascii_alphanumeric()
                    || c == '_' || c == '-')
                && is_secret_key(&key_lower)
            {
                out.push(format!("{key}:[redacted]"));
                continue;
            }
        }
        if secret_shaped(trimmed, &lower) {
            out.push("[redacted]".to_string());
        } else {
            out.push(tok.to_string());
        }
    }
    out.join(" ")
}

/// Bounded replay buffer for continuous learning with forgetting:
/// outcomes are redacted on entry, capacity-bounded (oldest
/// evicted), individually forgettable by id or substring, and
/// age-decayed when exported as training examples. Deleting a
/// record here plus gated replay is approximate unlearning;
/// exact forgetting is retraining without the record (the brain
/// is small enough that this is the honest recommended path for
/// a hard erasure request).
#[derive(Debug, Clone)]
pub struct ReplayBuffer {
    capacity: usize,
    next_id: u64,
    records: std::collections::VecDeque<(u64, Outcome)>,
}

/// Hard retention bound: a caller asking for usize::MAX records
/// must not turn the bounded buffer into unbounded memory.
pub const REPLAY_BUFFER_MAX_CAPACITY: usize = 10_000;

impl ReplayBuffer {
    pub fn new(capacity: usize) -> ReplayBuffer {
        ReplayBuffer {
            capacity: capacity.clamp(1, REPLAY_BUFFER_MAX_CAPACITY),
            next_id: 1,
            records: std::collections::VecDeque::new(),
        }
    }

    /// Add an outcome; request text is redacted before storage.
    /// Returns the record id. Oldest records are evicted beyond
    /// capacity (bounded memory = bounded retention).
    pub fn add(&mut self, mut outcome: Outcome) -> u64 {
        // Redact, then bound the retained record size.
        outcome.request = redact_request(&outcome.request)
            .chars().take(4_096).collect();
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        self.records.push_back((id, outcome));
        while self.records.len() > self.capacity {
            // VecDeque pop_front: Vec::remove(0) made every add
            // past capacity O(capacity).
            self.records.pop_front();
        }
        id
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// Forget one record by id. Returns true if it existed.
    pub fn forget(&mut self, id: u64) -> bool {
        let before = self.records.len();
        self.records.retain(|(rid, _)| *rid != id);
        self.records.len() != before
    }

    /// Forget every record whose (redacted) request contains the
    /// substring (case-insensitive). Returns how many were removed.
    pub fn forget_matching(&mut self, needle: &str) -> usize {
        // contains("") matches every record: an empty needle
        // must forget nothing, not wipe the whole buffer.
        if needle.trim().is_empty() {
            return 0;
        }
        let needle = needle.to_lowercase();
        let before = self.records.len();
        self.records.retain(|(_, o)| !o.request.to_lowercase().contains(&needle));
        before - self.records.len()
    }

    /// Export as weighted training examples with age decay:
    /// newest record weight 1.0, each older record multiplied by
    /// `decay` per position (clamped), times the reward weight.
    pub fn to_examples(&self, decay: f32) -> Result<Vec<Example>, BrainError> {
        let decay = finite_clamp(decay, 0.5, 1.0, 0.98);
        let n = self.records.len();
        let mut out = Vec::new();
        for (i, (_, o)) in self.records.iter().enumerate() {
            let sec_idx = data::section_index(&o.correct_section)
                .ok_or_else(|| BrainError::UnknownSection(o.correct_section.clone()))?;
            for t in &o.correct_tools {
                if data::tool_index(t).is_none() {
                    return Err(BrainError::UnknownTool(t.clone()));
                }
            }
            for s in &o.correct_skills {
                if data::skill_index(s).is_none() {
                    return Err(BrainError::UnknownSkill(s.clone()));
                }
            }
            let age = (n - 1 - i) as i32;
            let weight = finite_clamp(
                reward_weight(o.success, o.reward) * decay.powi(age),
                0.1, 2.5, 1.0);
            let tool_refs: Vec<&str> = o.correct_tools.iter().map(|s| s.as_str()).collect();
            let skill_refs: Vec<&str> = o.correct_skills.iter().map(|s| s.as_str()).collect();
            out.push(Example {
                request: o.request.clone(),
                section: SECTIONS[sec_idx],
                sub_intent: "replay",
                tools: leak_names(&tool_refs, TOOLS),
                skills: leak_names(&skill_refs, SKILLS),
                held_out: false,
                mode: "replay_buffer",
                difficulty: 3,
                weight,
            });
        }
        Ok(out)
    }
}

impl Brain {
    /// Gated learning from a replay buffer (redacted, forgettable,
    /// age-decayed) mixed with replay examples; full rollback if
    /// gate accuracy regresses beyond tolerance.
    pub fn learn_from_buffer_gated(
        &mut self,
        buffer: &ReplayBuffer,
        replay: &[Example],
        gate: &[Example],
        tolerance: f32,
    ) -> Result<bool, BrainError> {
        let examples = buffer.to_examples(0.98)?;
        if examples.is_empty() {
            return Ok(false);
        }
        self.learn_from_examples_gated(&examples, replay, gate, tolerance)
    }
}

/// Hard-mined preference pairs: for each confusable boundary,
/// the labelled examples where the current brain's chosen-vs-
/// rejected margin is smallest (the pairs it nearly gets wrong).
/// Training on already-mastered pairs only pushes margins and
/// measurably damaged held-out routing in round-9 testing, so
/// preference training should use these, gated.
pub fn preference_pairs_hard(
    brain: &Brain,
    examples: &[Example],
    per_boundary: usize,
) -> Vec<PreferencePair> {
    let mut out = Vec::new();
    for (chosen, rejected) in CONFUSABLE {
        let mut scored: Vec<(f32, &Example)> = examples.iter()
            .filter(|e| e.section == *chosen)
            .filter(|e| !e.request.starts_with("Refusal category"))
            .map(|e| {
                let pred = brain.predict(&e.request);
                let p = |name: &str| pred.section_probs.iter()
                    .find(|(s, _)| *s == name).map(|(_, v)| *v).unwrap_or(1e-9);
                ((p(chosen) / p(rejected)).ln(), e)
            })
            .collect();
        scored.sort_by(|a, b| a.0.partial_cmp(&b.0)
            .unwrap_or(std::cmp::Ordering::Equal));
        for (_, e) in scored.into_iter().take(per_boundary) {
            out.push(PreferencePair {
                request: e.request.clone(),
                chosen_section: chosen.to_string(),
                rejected_section: rejected.to_string(),
                weight: 1.0,
            });
        }
    }
    out
}

impl Brain {
    /// Gated preference training: apply DPO-style stage on a
    /// snapshot, keep it only if gate-set section CE does not
    /// regress beyond `tolerance` (relative). Full rollback of
    /// params + Adam + anchor otherwise. Returns Ok(true) if kept.
    pub fn train_preferences_gated(
        &mut self,
        pairs: &[PreferencePair],
        gate: &[Example],
        tolerance: f32,
        epochs: usize,
        lr: f32,
        beta: f32,
    ) -> Result<bool, BrainError> {
        if pairs.is_empty() || epochs == 0 {
            return Ok(false);
        }
        if !gate_usable(gate)? {
            return Ok(false);
        }
        let before_ce = self.evaluate(gate).mean_section_ce;
        let saved = (
            self.params.clone(), self.adam_m.clone(), self.adam_v.clone(),
            self.adam_t, self.anchor.clone(),
        );
        self.train_preferences(pairs, epochs, lr, beta)?;
        let after_ce = self.evaluate(gate).mean_section_ce;
        if after_ce > before_ce * (1.0 + finite_clamp(tolerance, 0.0, 1e6, 0.0)) {
            self.params = saved.0;
            self.adam_m = saved.1;
            self.adam_v = saved.2;
            self.adam_t = saved.3;
            self.anchor = saved.4;
            return Ok(false);
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leak_names_reuses_the_same_label_slice() {
        // Continuous learning calls leak_names per outcome (and
        // per oversampled copy); each call used to Box::leak a
        // fresh slice, so a long-running agent leaked memory
        // without bound. The same label set must reuse one slice.
        let a = leak_names(&["unified_status", "brain_predict"], TOOLS);
        let b = leak_names(&["unified_status", "brain_predict"], TOOLS);
        assert!(std::ptr::eq(a, b), "same labels leaked twice");
        let c = leak_names(&["core.status"], SKILLS);
        let d = leak_names(&["core.status"], SKILLS);
        assert!(std::ptr::eq(c, d), "same skill labels leaked twice");
        assert_eq!(a, ["unified_status", "brain_predict"].as_slice());
        assert_eq!(c, ["core.status"].as_slice());
    }
}
