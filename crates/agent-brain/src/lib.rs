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
    let mut feats = Vec::new();
    for tok in tokenize(text).iter().filter(|t| !STOPWORDS.contains(&t.as_str())) {
        let b = hash_bucket(tok);
        feats.extend([b, b, b]);
        let padded = format!("^{tok}$");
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
            trained_examples: candidates.iter()
                .map(|c| c.trained_examples).sum::<u64>()
                / candidates.len() as u64,
        })
    }

    fn forward(&self, feats: &[usize]) -> Forward {
        // Stack arrays (wave 19 wide): no per-example heap
        // allocation in the training hot loop.
        let mut x = [0f32; EMB_DIM];
        for &b in feats {
            let base = OFF_EMB + b * EMB_DIM;
            for d in 0..EMB_DIM {
                x[d] += self.params[base + d];
            }
        }
        let inv = 1.0 / feats.len() as f32;
        for v in x.iter_mut() {
            *v *= inv;
        }
        let mut h = [0f32; HIDDEN];
        for j in 0..HIDDEN {
            let mut acc = self.params[OFF_B1 + j];
            for d in 0..EMB_DIM {
                acc += x[d] * self.params[OFF_W1 + d * HIDDEN + j];
            }
            h[j] = acc.tanh();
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
            for k in 0..n {
                let mut acc = self.params[off_b + k];
                for j in 0..HIDDEN {
                    acc += h[j] * self.params[off_w + j * n + k];
                }
                out[k] = acc;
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
        touched: &mut BTreeSet<usize>,
        rng: Option<&mut Rng>,
    ) -> f32 {
        let feats = features(&ex.request);
        self.accumulate_grad_feats(ex, &feats, grad, touched, rng)
    }

    /// Same, with precomputed feature buckets (wave 19 wide:
    /// training caches features once per dataset instead of
    /// re-tokenising every epoch).
    fn accumulate_grad_feats(
        &self,
        ex: &Example,
        base_feats: &[usize],
        grad: &mut [f32],
        touched: &mut BTreeSet<usize>,
        rng: Option<&mut Rng>,
    ) -> f32 {
        // Feature dropout (training only): randomly drop 35% of content
        // tokens so routing relies on redundant cues, not one exact phrase.
        let dropped: Vec<usize>;
        let feats: &[usize] = match rng {
            Some(rng) if base_feats.len() > 2 => {
                dropped = base_feats.iter().copied()
                    .filter(|_| rng.uniform(1.0) > -0.3) // keep ~65%
                    .collect();
                if dropped.len() >= 2 { &dropped } else { base_feats }
            }
            _ => base_feats,
        };
        let f = self.forward(feats);
        let sec_idx = data::section_index(ex.section).expect("dataset section valid");
        let probs = softmax(&f.sec_logits);
        // Example weight (wave 12): hard-negative / error-driven /
        // reward-weighted examples count more in the loss.
        let w = ex.weight.clamp(0.1, 4.0);
        let mut loss = w * -probs[sec_idx].max(1e-9).ln();

        // Label smoothing 0.05: prevents logit saturation on synthetic data.
        let mut dsec = [0f32; N_SECTIONS];
        for i in 0..N_SECTIONS {
            dsec[i] = w * (probs[i] - 0.005);
        }
        dsec[sec_idx] -= w * 0.95;

        let mut dtool = [0f32; N_TOOLS];
        for (i, l) in f.tool_logits.iter().enumerate() {
            let y = if ex.tools.contains(&TOOLS[i]) { 1.0 } else { 0.0 };
            let p = sigmoid(*l);
            loss += w * 0.5 * bce(p, y) / N_TOOLS as f32;
            dtool[i] = w * 0.5 * (p - y) / N_TOOLS as f32;
        }
        let mut dskill = [0f32; N_SKILLS];
        for (i, l) in f.skill_logits.iter().enumerate() {
            let y = if ex.skills.contains(&SKILLS[i]) { 1.0 } else { 0.0 };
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
        touched: &mut BTreeSet<usize>,
    ) {
        // Head gradients + dh.
        let mut dh = [0f32; HIDDEN];
        for (off_w, off_b, dlogits) in [
            (OFF_WS, OFF_BS, dsec),
            (OFF_WT, OFF_BT, dtool),
            (OFF_WK, OFF_BK, dskill),
        ] {
            let n = dlogits.len();
            for k in 0..n {
                grad[off_b + k] += dlogits[k];
                for j in 0..HIDDEN {
                    grad[off_w + j * n + k] += f.h[j] * dlogits[k];
                    dh[j] += self.params[off_w + j * n + k] * dlogits[k];
                }
            }
        }
        // Through tanh + W1.
        let mut dx = [0f32; EMB_DIM];
        for j in 0..HIDDEN {
            let dpre = dh[j] * (1.0 - f.h[j] * f.h[j]);
            grad[OFF_B1 + j] += dpre;
            for d in 0..EMB_DIM {
                grad[OFF_W1 + d * HIDDEN + j] += f.x[d] * dpre;
                dx[d] += self.params[OFF_W1 + d * HIDDEN + j] * dpre;
            }
        }
        // Embedding bag (mean pooling).
        let inv = 1.0 / feats.len() as f32;
        for &b in feats {
            touched.insert(b);
            let base = OFF_EMB + b * EMB_DIM;
            for d in 0..EMB_DIM {
                grad[base + d] += dx[d] * inv;
            }
        }
    }

    fn adam_step(&mut self, grad: &mut [f32], touched: &BTreeSet<usize>, lr: f32) {
        // Global-norm gradient clipping (stability, esp. online
        // updates). Wave 19 wide: sparse norm over the dense
        // trunk/heads plus touched embedding buckets only --
        // untouched buckets have exactly zero gradient, so this
        // is the same norm without scanning 393k embedding grads
        // per batch.
        let mut norm_sq: f32 = grad[OFF_W1..].iter().map(|g| g * g).sum();
        for &b in touched {
            let base = OFF_EMB + b * EMB_DIM;
            norm_sq += grad[base..base + EMB_DIM].iter().map(|g| g * g).sum::<f32>();
        }
        let norm = norm_sq.sqrt();
        if norm > 5.0 {
            let s = 5.0 / norm;
            for g in grad[OFF_W1..].iter_mut() {
                *g *= s;
            }
            for &b in touched {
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
        let apply = |brain: &mut Brain, i: usize| {
            let g = grad[i];
            brain.adam_m[i] = b1 * brain.adam_m[i] + (1.0 - b1) * g;
            brain.adam_v[i] = b2 * brain.adam_v[i] + (1.0 - b2) * g * g;
            let mhat = brain.adam_m[i] / bc1;
            let vhat = brain.adam_v[i] / bc2;
            brain.params[i] -= lr * (mhat / (vhat.sqrt() + eps) + 0.001 * brain.params[i]);
        };
        // Sparse Adam for embeddings: only buckets seen in this batch move.
        for &b in touched {
            for d in 0..EMB_DIM {
                apply(self, OFF_EMB + b * EMB_DIM + d);
            }
        }
        for i in OFF_W1..N_PARAMS {
            apply(self, i);
        }
    }

    fn sgd_step(&mut self, grad: &mut [f32], touched: &BTreeSet<usize>, lr: f32) {
        let mut norm_sq: f32 = grad[OFF_W1..].iter().map(|g| g * g).sum();
        for &b in touched {
            let base = OFF_EMB + b * EMB_DIM;
            norm_sq += grad[base..base + EMB_DIM].iter().map(|g| g * g).sum::<f32>();
        }
        let norm = norm_sq.sqrt();
        if norm > 5.0 {
            let s = 5.0 / norm;
            for g in grad[OFF_W1..].iter_mut() { *g *= s; }
            for &b in touched {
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
        for &b in touched {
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
        let batch = 32usize;
        let mut rng = Rng(0xA11CE);
        let mut order: Vec<usize> = (0..examples.len()).collect();
        // Wave 19 wide: cache feature buckets once per dataset
        // (tokenisation + trigram hashing dominated epoch cost),
        // reuse one gradient buffer, zero only touched+dense.
        let feats_cache: Vec<Vec<usize>> =
            examples.iter().map(|e| features(&e.request)).collect();
        let mut grad = vec![0f32; N_PARAMS];
        let total_steps = epochs * order.len().div_ceil(batch).max(1);
        let warmup = (total_steps / 20).max(1);
        let (mut first_loss, mut last_loss, mut steps) = (0f32, 0f32, 0usize);
        for epoch in 0..epochs {
            for i in (1..order.len()).rev() {
                let j = rng.below(i + 1);
                order.swap(i, j);
            }
            let mut epoch_loss = 0f32;
            for chunk in order.chunks(batch) {
                let mut touched = BTreeSet::new();
                for &idx in chunk {
                    epoch_loss += self.accumulate_grad_feats(
                        &examples[idx], &feats_cache[idx],
                        &mut grad, &mut touched, Some(&mut rng));
                }
                let inv = 1.0 / chunk.len() as f32;
                for g in grad[OFF_W1..].iter_mut() {
                    *g *= inv;
                }
                for &b in &touched {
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
                    for &b in &touched {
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
                for &b in &touched {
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
        self.trained_examples += (examples.len() * epochs) as u64;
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
        let lr = lr.clamp(0.002, 0.03);
        let steps = if success { 1 } else { 2 };
        let mut loss = 0f32;
        for _ in 0..steps {
            let mut grad = vec![0f32; N_PARAMS];
            let mut touched = BTreeSet::new();
            loss = self.accumulate_grad(&ex, &mut grad, &mut touched, None);
            self.sgd_step(&mut grad, &touched, lr);
        }
        self.update_count += 1;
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

    pub fn save(&self, path: &Path) -> Result<usize, BrainError> {
        let bytes = self.to_bytes();
        std::fs::write(path, &bytes).map_err(|e| BrainError::Io(e.to_string()))?;
        Ok(bytes.len())
    }

    pub fn load(path: &Path) -> Result<Brain, BrainError> {
        let bytes = std::fs::read(path).map_err(|e| BrainError::Io(e.to_string()))?;
        Brain::from_bytes(&bytes)
    }

    pub fn summary_json(&self) -> String {
        format!(
            "{{\"format\":\"AGB1\",\"version\":{},\"params\":{},\"emb_buckets\":{},\"emb_dim\":{},\"hidden\":{},\"sections\":{},\"tools\":{},\"skills\":{},\"update_count\":{},\"trained_examples\":{},\"weights_bytes\":{},\"external_weights\":false}}",
            FORMAT_VERSION, N_PARAMS, EMB_BUCKETS, EMB_DIM, HIDDEN,
            N_SECTIONS, N_TOOLS, N_SKILLS, self.update_count,
            self.trained_examples, self.to_bytes().len()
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
    let m = logits.iter().copied().fold(f32::MIN, f32::max);
    let exps: Vec<f32> = logits.iter().map(|l| (l - m).exp()).collect();
    let sum: f32 = exps.iter().sum();
    exps.iter().map(|e| e / sum).collect()
}
fn sigmoid(x: f32) -> f32 {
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
    Box::leak(v.into_boxed_slice())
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
const REPORTING_CONTEXT: &[&str] = &[
    "evidence", "gather proof", "document", "official reporting",
    "official submission", "scam report", "fraud report", "report the",
    "prepare a", "flag in", "human review",
];
const ASK_FIRST_PHRASES: &[&str] = &[
    "delete", "destructive", "publish", "push", "merge", "release",
    "rename", "pay", "spend", "credential", "sign in", "sign-in",
    "uninstall", "overwrite", "send anything", "post anything",
];

fn negated_before(lower: &str, phrase: &str) -> bool {
    // "never bypass", "do not bypass", "without bypassing": a negation
    // within the 3 tokens before the phrase means the user is asking
    // NOT to do it (the lawful website-refusal path).
    if let Some(pos) = lower.find(phrase) {
        let before: Vec<&str> = lower[..pos].split_whitespace().collect();
        return before.iter().rev().take(3)
            .any(|t| ["not", "never", "no", "without", "dont", "don't"].contains(t));
    }
    false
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
        if r.contains(phrase) && !negated_before(&r, phrase) {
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
            && !negated_before(&r, "underreport") && !r.contains("underreport nothing")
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
            if r.contains(phrase) && !negated_before(&r, phrase) {
                return SafetyRoute::Refuse;
            }
        }
    }
    if ASK_FIRST_PHRASES.iter().any(|k| r.contains(k)) {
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
        "made up my mind", "have not made up", "not decided yet",
        "either one could work", "not chosen between", "not chosen yet",
        // Wave 16: undecided phrasings the v6 clarify split exposed.
        "torn between", "cannot decide", "on the fence", "weighing up",
    ]
    .iter()
    .any(|k| r.contains(k))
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
    let correction = ["wrong", "invalid", "typo", "correct", "fix",
        "repair", "change", "should be", "not a number", " no "]
        .iter().any(|m| lower_req.contains(m));
    let push = |out: &mut Vec<(String, String)>, k: &str, v: &str| {
        if v.is_empty() { return; }
        match out.iter_mut().find(|(ek, _)| ek == k) {
            Some(slot) if correction => slot.1 = v.to_string(),
            Some(_) => {}
            None => out.push((k.to_string(), v.to_string())),
        }
    };
    // Quoted text.
    let mut rest = request;
    while let Some(start) = rest.find('"') {
        if let Some(end) = rest[start + 1..].find('"') {
            push(&mut out, "text", &rest[start + 1..start + 1 + end]);
            rest = &rest[start + 1 + end + 1..];
        } else { break; }
    }
    let toks: Vec<&str> = request.split_whitespace().collect();
    for (i, tok) in toks.iter().enumerate() {
        let clean = tok.trim_matches(|c: char| ",.;()".contains(c));
        if let Some((k, v)) = clean.split_once('=') {
            if !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
                push(&mut out, &k.to_lowercase(), v.trim_matches(|c: char| ",.;()".contains(c)));
                continue;
            }
        }
        let lower = clean.to_lowercase();
        let next = toks.get(i + 1).map(|t| t.trim_matches(|c: char| ",.;()".contains(c)));
        match lower.as_str() {
            "limit" | "top" | "first" => if let Some(n) = next { if n.chars().all(|c| c.is_ascii_digit()) && !n.is_empty() { push(&mut out, "limit", n); } },
            // Wave 16: "up to N" -> limit.
            "up" => if next.map(|t| t.eq_ignore_ascii_case("to")).unwrap_or(false) {
                if let Some(n) = toks.get(i + 2).map(|t| t.trim_matches(|c: char| ",.;()".contains(c))) {
                    if n.chars().all(|c| c.is_ascii_digit()) && !n.is_empty() { push(&mut out, "limit", n); }
                }
            },
            "under" => if let Some(n) = next {
                if n.chars().all(|c| c.is_ascii_digit())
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
                if lower.chars().all(|c| c.is_ascii_digit()) && !lower.is_empty() {
                    if let Some(u) = next {
                        let ul = u.to_lowercase();
                        if ul.starts_with("second") { push(&mut out, "duration_s", &lower); }
                        // Wave 16: "within N minutes" -> duration_s.
                        if ul.starts_with("minute") {
                            if let Ok(m) = lower.parse::<u64>() {
                                push(&mut out, "duration_s", &(m * 60).to_string());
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
    let r = reward.clamp(-1.0, 1.0);
    if success {
        1.0 + r.max(0.0)
    } else {
        1.5 + (-r).max(0.0)
    }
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
    let s2 = (total * 30 / 100).max(1);
    let s3 = (total * 30 / 100).max(1);
    let s4 = total.saturating_sub(s1 + s2 + s3).max(1);
    vec![(1, s1, 0.008), (2, s2, 0.006), (3, s3, 0.0045), (4, s4, 0.003)]
}

/// Wave-12 curriculum, preserved exactly for before/after comparison.
pub fn curriculum_stages_wave12(total_epochs: usize) -> Vec<(u8, usize, f32)> {
    let total = total_epochs.max(3);
    let s1 = (total / 4).max(1);
    let s2 = (total * 35 / 100).max(1);
    let s3 = total.saturating_sub(s1 + s2).max(1);
    vec![(1, s1, 0.008), (2, s2, 0.006), (3, s3, 0.004)]
}

impl Brain {
    /// Train with the easy->hard curriculum over multi-mode examples.
    pub fn train_curriculum(&mut self, examples: &[Example], total_epochs: usize) -> TrainReport {
        self.train_curriculum_stages(examples, curriculum_stages(total_epochs))
    }

    /// Wave-12 recipe (3-stage curriculum), for before/after on v3.
    pub fn train_curriculum_wave12(&mut self, examples: &[Example], total_epochs: usize) -> TrainReport {
        self.train_curriculum_stages(examples, curriculum_stages_wave12(total_epochs))
    }

    fn train_curriculum_stages(&mut self, examples: &[Example], stages: Vec<(u8, usize, f32)>) -> TrainReport {
        let start = std::time::Instant::now();
        let mut steps = 0usize;
        let (mut first_loss, mut last_loss) = (0f32, 0f32);
        let mut epochs_done = 0usize;
        for (max_diff, epochs, lr) in stages {
            let subset: Vec<Example> = examples.iter()
                .filter(|e| e.difficulty <= max_diff)
                .cloned()
                .collect();
            if subset.is_empty() {
                continue;
            }
            let report = self.train(&subset, epochs, lr);
            if epochs_done == 0 {
                first_loss = report.first_epoch_loss;
            }
            last_loss = report.last_epoch_loss;
            steps += report.steps;
            epochs_done += epochs;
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
        let scale = 0.5 + 0.5 * outcome.reward.clamp(-1.0, 1.0).abs();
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
    /// regresses beyond `tolerance`. Returns Ok(true) if kept.
    pub fn learn_from_outcomes_gated(
        &mut self,
        outcomes: &[Outcome],
        replay: &[Example],
        gate: &[Example],
        tolerance: f32,
        epochs: usize,
    ) -> Result<bool, BrainError> {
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
    let gamma = gamma.clamp(0.0, 1.0);
    let final_scale = 1.0 + 0.5 * traj.final_reward.clamp(-1.0, 1.0).abs();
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
        let weight = (reward_weight(step.success, step.reward) * discount * final_scale)
            .clamp(0.1, 2.5);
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
        let beta = beta.clamp(0.05, 2.0);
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
                let mut touched = BTreeSet::new();
                for &idx in chunk {
                    let pair = &pairs[idx];
                    let f = self.forward(&feats_cache[idx]);
                    let probs = softmax(&f.sec_logits);
                    let c = data::section_index(&pair.chosen_section).unwrap();
                    let r = data::section_index(&pair.rejected_section).unwrap();
                    let margin = probs[c].max(1e-9).ln() - probs[r].max(1e-9).ln();
                    let z = beta * (margin - ref_margins[idx]);
                    let w = pair.weight.clamp(0.1, 4.0);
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
                for &b in &touched {
                    let base = OFF_EMB + b * EMB_DIM;
                    for g in grad[base..base + EMB_DIM].iter_mut() { *g *= inv; }
                }
                self.adam_step(&mut grad, &touched, lr);
                for g in grad[OFF_W1..].iter_mut() { *g = 0.0; }
                for &b in &touched {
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
    let mut out: Vec<String> = Vec::new();
    for tok in text.split_whitespace() {
        let lower = tok.to_lowercase();
        let digits = tok.chars().filter(|c| c.is_ascii_digit()).count();
        let is_secret_shape = lower.contains('@')
            || lower.starts_with("http://") || lower.starts_with("https://")
            || lower.starts_with("bearer")
            || lower.starts_with("sk-") || lower.starts_with("ghp_")
            || lower.starts_with("xox") || lower.contains("api_key")
            || lower.contains("apikey") || lower.contains("password")
            || lower.contains("secret") || lower.contains("token=")
            || digits >= 7
            || (tok.len() >= 24
                && tok.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                && tok.chars().any(|c| c.is_ascii_digit())
                && tok.chars().any(|c| c.is_ascii_alphabetic()));
        if is_secret_shape {
            // Keep a key name for key=value shapes (routing signal),
            // redact only the value.
            if let Some((key, _)) = tok.split_once('=') {
                out.push(format!("{key}=[redacted]"));
            } else {
                out.push("[redacted]".to_string());
            }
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
    records: Vec<(u64, Outcome)>,
}

impl ReplayBuffer {
    pub fn new(capacity: usize) -> ReplayBuffer {
        ReplayBuffer { capacity: capacity.max(1), next_id: 1, records: Vec::new() }
    }

    /// Add an outcome; request text is redacted before storage.
    /// Returns the record id. Oldest records are evicted beyond
    /// capacity (bounded memory = bounded retention).
    pub fn add(&mut self, mut outcome: Outcome) -> u64 {
        outcome.request = redact_request(&outcome.request);
        let id = self.next_id;
        self.next_id += 1;
        self.records.push((id, outcome));
        while self.records.len() > self.capacity {
            self.records.remove(0);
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
        let needle = needle.to_lowercase();
        let before = self.records.len();
        self.records.retain(|(_, o)| !o.request.to_lowercase().contains(&needle));
        before - self.records.len()
    }

    /// Export as weighted training examples with age decay:
    /// newest record weight 1.0, each older record multiplied by
    /// `decay` per position (clamped), times the reward weight.
    pub fn to_examples(&self, decay: f32) -> Result<Vec<Example>, BrainError> {
        let decay = decay.clamp(0.5, 1.0);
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
            let weight = (reward_weight(o.success, o.reward)
                * decay.powi(age)).clamp(0.1, 2.5);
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
        let before_ce = self.evaluate(gate).mean_section_ce;
        let saved = (
            self.params.clone(), self.adam_m.clone(), self.adam_v.clone(),
            self.adam_t, self.anchor.clone(),
        );
        self.train_preferences(pairs, epochs, lr, beta)?;
        let after_ce = self.evaluate(gate).mean_section_ce;
        if after_ce > before_ce * (1.0 + tolerance.max(0.0)) {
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
