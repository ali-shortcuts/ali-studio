//! SimHash-64 body fingerprints + exact Jaccard/containment
//! confirmation for story clustering beyond headlines (research
//! `docs/research/news-scanner-patterns.md` §2.3, top-5 #5).
//!
//! Own implementation of the classic algorithm: weighted normalized
//! fa/ps/en tokens (title x2, body x1, plus word-bigram features;
//! stopwords removed, Arabic-script
//! variants and fa/ps digits folded via [`crate::normalize`]) are
//! hashed with FNV-1a + a splitmix64 finalizer; each hash bit votes
//! +/- its token weight and the sign vector is the 64-bit fingerprint.
//! Near-duplicates (wire copy, republication, reordered paragraphs,
//! rewritten headline) land within a small Hamming distance; a
//! candidate is only merged after exact word-3-shingle
//! Jaccard/containment confirmation, which guards against SimHash
//! collisions between different stories on the same topic.
//!
//! [`SimHashIndex`] splits the fingerprint into 4x16-bit blocks: any
//! pair with Hamming distance <= 3 shares at least one identical block
//! (pigeonhole), so candidate lookup is sub-linear instead of O(n^2).

use crate::normalize::fold_script;
use std::collections::{BTreeSet, HashMap, HashSet};

/// Minimum distinct content tokens before a fingerprint is meaningful.
/// Below this (headline-only items, one-line summaries) we return
/// `None` and clustering stays title-based, honestly.
pub const MIN_DISTINCT_TOKENS: usize = 8;
/// Hamming radius inside which exact shingle confirmation runs.
/// Calibration note: Hamming <= 3 (the textbook near-duplicate rule,
/// and the block-index guarantee) only holds for long, near-identical
/// documents; short fa/ps wire copy with a rewritten headline and a
/// dropped sentence measured Hamming 9-19 at Jaccard 0.46-0.54 in
/// fixtures, while unrelated same-province stories stay at Jaccard
/// < 0.1. So SimHash is the cheap prefilter (radius 24 still rejects
/// ~half of random pairs) and exact 3-shingle overlap is the merge
/// evidence; title weight is x2, not x3, because x3 drowned short
/// bodies in headline noise.
pub const CANDIDATE_HAMMING: u32 = 24;
/// Jaccard (word 3-shingles) needed to confirm a close candidate.
pub const CONFIRM_JACCARD: f64 = 0.30;
/// Containment of the smaller shingle set needed to confirm (excerpt
/// of a longer wire story).
pub const CONFIRM_CONTAINMENT: f64 = 0.55;

/// fa/ps/en function words carrying no story identity. Stored in folded
/// form (ZWNJ removed, Persian yeh/kaf), matching [`content_tokens`].
fn stopwords() -> &'static [&'static str] {
    static TABLE: std::sync::OnceLock<Vec<&'static str>> =
        std::sync::OnceLock::new();
    TABLE.get_or_init(|| vec![
    // Dari / Persian
    unified_core::encoded_text::dw("7d0a7d14"), unified_core::encoded_text::dw("7d0d7c22"), unified_core::encoded_text::dw("7d027d17"), unified_core::encoded_text::dw("7f0c7c22"), unified_core::encoded_text::dw("7d147d02"), unified_core::encoded_text::dw("7c2d"), unified_core::encoded_text::dw("7d0d7d02"), unified_core::encoded_text::dw("7d027d167d0f"), unified_core::encoded_text::dw("7d027e297c23"), unified_core::encoded_text::dw("7d077c23"), unified_core::encoded_text::dw("7d0d7d147d027e29"), unified_core::encoded_text::dw("7d0d7d14"), unified_core::encoded_text::dw("7d0f7d02"),
    unified_core::encoded_text::dw("7d117d0a"), unified_core::encoded_text::dw("7d117d0a7c22"), unified_core::encoded_text::dw("7c207e297d117c2d7d0a"), unified_core::encoded_text::dw("7c207e297f0c7c237d0a"), unified_core::encoded_text::dw("7c227d02"), unified_core::encoded_text::dw("7c227d027e29"), unified_core::encoded_text::dw("7d0b7c2d7d0a"), unified_core::encoded_text::dw("7c237e297d17"), unified_core::encoded_text::dw("7c227c20"), unified_core::encoded_text::dw("7e297d02"), unified_core::encoded_text::dw("7d027c207d02"), unified_core::encoded_text::dw("7d027f0a7d14"),
    unified_core::encoded_text::dw("7c1b7d16"), unified_core::encoded_text::dw("7c1b7e297d11"), unified_core::encoded_text::dw("7d147c2d7e29"), unified_core::encoded_text::dw("7d0d7e297c23"), unified_core::encoded_text::dw("7d0d7c2d7d0a"), unified_core::encoded_text::dw("7c227d167d0f7c237d0a"), unified_core::encoded_text::dw("7d0a7d027d147d0a"), unified_core::encoded_text::dw("7d0a7d027d147c237d0a"), unified_core::encoded_text::dw("7f0c7d147d0a"), unified_core::encoded_text::dw("7f0c7d147d0a7c22"), unified_core::encoded_text::dw("7d117c2d7d0a"),
    unified_core::encoded_text::dw("7d0b7c2d7d027c227d0a"), unified_core::encoded_text::dw("7d0d7d027e297d0a"), unified_core::encoded_text::dw("7d0a7e297f0a7d14"), unified_core::encoded_text::dw("7c227d14"), unified_core::encoded_text::dw("7f237c22"), unified_core::encoded_text::dw("7f237c2d7c23"), unified_core::encoded_text::dw("7d177e297d147d02"), unified_core::encoded_text::dw("7c2d7c217e29"), unified_core::encoded_text::dw("7d0d7c217f0c7c22"), unified_core::encoded_text::dw("7c227c237f0a7d027c20"), unified_core::encoded_text::dw("7c1b7d167d027d17"),
    unified_core::encoded_text::dw("7d0d7d0a7c2d7c23"), unified_core::encoded_text::dw("7d0a7d147d0d7d027d147c22"), unified_core::encoded_text::dw("7d127e29"), unified_core::encoded_text::dw("7c237d177d0a"), unified_core::encoded_text::dw("7d167c2d7e29"), unified_core::encoded_text::dw("7d027c207d147c2d7d17"), unified_core::encoded_text::dw("7d0a7e297d147c2d7d17"), unified_core::encoded_text::dw("7f0a7c247d0f"), unified_core::encoded_text::dw("7d027c247d177c2d7d0a"), unified_core::encoded_text::dw("7f0c7d147d0a7c237d0a"),
    // Pashto (folded; special letters preserved)
    unified_core::encoded_text::dw("7c1b7c22"), unified_core::encoded_text::dw("7f0c7e35"), unified_core::encoded_text::dw("7d0a7e29"), unified_core::encoded_text::dw("7d0a7c22"), unified_core::encoded_text::dw("7d0a"), unified_core::encoded_text::dw("7c217c22"), unified_core::encoded_text::dw("7d167d147c22"), unified_core::encoded_text::dw("7c217c1b7d027d147c22"), unified_core::encoded_text::dw("7f237e35"), unified_core::encoded_text::dw("7d027c2d"), unified_core::encoded_text::dw("7c227c20"), unified_core::encoded_text::dw("7c237c22"), unified_core::encoded_text::dw("7d0d7c22"),
    unified_core::encoded_text::dw("7c2d7c2f"), unified_core::encoded_text::dw("7d117c2d"), unified_core::encoded_text::dw("7d117c2d7c2f"), unified_core::encoded_text::dw("7d117c2d7e29"), unified_core::encoded_text::dw("7f0c7f367e29"), unified_core::encoded_text::dw("7f0c7f367e35"), unified_core::encoded_text::dw("7f207d0b7c22"), unified_core::encoded_text::dw("7c2d7d147d167d147c22"), unified_core::encoded_text::dw("7e297e35"), unified_core::encoded_text::dw("7d0a7e35"), unified_core::encoded_text::dw("7c2d7d147c2d7d167d0f7c22"),
    unified_core::encoded_text::dw("7c217d0b7c2d7d02"), unified_core::encoded_text::dw("7d0f7c22"), unified_core::encoded_text::dw("7d0a7d1f7c22"), unified_core::encoded_text::dw("7c227d1f7c22"), unified_core::encoded_text::dw("7c217d147c2f"), unified_core::encoded_text::dw("7f0c7c2d7c2f"), unified_core::encoded_text::dw("7c2d7c2d7e297c21"), unified_core::encoded_text::dw("7c1b7d14"), unified_core::encoded_text::dw("7d0d7d027c237d0a7e35"), unified_core::encoded_text::dw("7c237c23"), unified_core::encoded_text::dw("7c2d7c2d"),
    // English
    "the", "a", "an", "and", "or", "of", "to", "in", "on", "for", "with", "as", "by",
    "at", "from", "is", "are", "was", "were", "be", "been", "it", "its", "this",
    "that", "said", "says", "after", "before", "over", "under", "into", "about",
    ])
}

fn fold_digits(c: char) -> char {
    match c {
        '\u{6f0}'..='\u{6f9}' => char::from_digit(c as u32 - '\u{6f0}' as u32, 10).unwrap_or(c),
        '\u{660}'..='\u{669}' => char::from_digit(c as u32 - '\u{660}' as u32, 10).unwrap_or(c),
        _ => c,
    }
}

/// Normalized content tokens: script-folded (yeh/kaf/teh, ZWNJ,
/// tatweel, harakat), fa/ps digits folded to ASCII, lowercased,
/// punctuation-split, stopwords and 1-char tokens dropped (numbers
/// kept: casualty counts and dates are story identity).
pub fn content_tokens(text: &str) -> Vec<String> {
    // Bounded: fingerprinting a hostile 200k-char body stays cheap;
    // the opening carries the story identity.
    let text: String = text.chars().take(60_000).collect();
    fold_script(&text)
        .chars()
        .map(fold_digits)
        .collect::<String>()
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .filter(|t| t.chars().count() >= 2 || t.chars().all(|c| c.is_ascii_digit()))
        .filter(|t| !stopwords().contains(t))
        .take(4000)
        .map(|t| t.to_string())
        .collect()
}

/// FNV-1a 64 with a splitmix64 finalizer for bit avalanche (FNV alone
/// leaves high bits weakly mixed for short fa/ps tokens).
fn feature_hash(feature: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in feature.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let mut z = h.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// SimHash-64 over title (weight 2 per occurrence) + body (weight 1,
/// per-token contribution capped so a repeated boilerplate word cannot
/// dominate) + word-bigram features (weight 1, capped), which keep
/// phrase identity while paragraph reordering stays cheap.
/// `None` when there is too little content to fingerprint.
pub fn simhash(title: &str, body: &str) -> Option<u64> {
    let title_tokens = content_tokens(title);
    let body_tokens = content_tokens(body);
    let distinct: HashSet<&String> = title_tokens.iter().chain(body_tokens.iter()).collect();
    if distinct.len() < MIN_DISTINCT_TOKENS {
        return None;
    }
    let mut weights: HashMap<String, i64> = HashMap::new();
    for tok in &title_tokens {
        *weights.entry(tok.clone()).or_insert(0) += 2;
    }
    let mut body_counts: HashMap<String, i64> = HashMap::new();
    for tok in &body_tokens {
        *body_counts.entry(tok.clone()).or_insert(0) += 1;
    }
    for (tok, n) in body_counts {
        *weights.entry(tok).or_insert(0) += n.min(5);
    }
    let mut bigram_counts: HashMap<String, i64> = HashMap::new();
    for pair in title_tokens.windows(2).chain(body_tokens.windows(2)) {
        *bigram_counts
            .entry(format!("{} {}", pair[0], pair[1]))
            .or_insert(0) += 1;
    }
    for (bigram, n) in bigram_counts {
        *weights.entry(bigram).or_insert(0) += n.min(3);
    }
    let mut votes = [0i64; 64];
    for (tok, w) in &weights {
        let h = feature_hash(tok);
        for (bit, vote) in votes.iter_mut().enumerate() {
            if (h >> bit) & 1 == 1 {
                *vote += w;
            } else {
                *vote -= w;
            }
        }
    }
    let mut out = 0u64;
    for (bit, vote) in votes.iter().enumerate() {
        if *vote > 0 {
            out |= 1u64 << bit;
        }
    }
    Some(out)
}

pub fn hamming(a: u64, b: u64) -> u32 {
    (a ^ b).count_ones()
}

/// Hashed word 3-shingles over title+body content tokens (unigram
/// hashes when the text is shorter than one shingle). The exact set
/// used for Jaccard/containment confirmation.
pub fn shingles(title: &str, body: &str) -> HashSet<u64> {
    let mut toks = content_tokens(title);
    toks.extend(content_tokens(body));
    if toks.len() < 3 {
        return toks.iter().map(|t| feature_hash(t)).collect();
    }
    toks.windows(3)
        .map(|w| feature_hash(&format!("{} {} {}", w[0], w[1], w[2])))
        .collect()
}

pub fn jaccard(a: &HashSet<u64>, b: &HashSet<u64>) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let shared = a.intersection(b).count();
    shared as f64 / a.union(b).count() as f64
}

/// Fraction of the smaller set contained in the larger (excerpt test).
pub fn containment(a: &HashSet<u64>, b: &HashSet<u64>) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let shared = a.intersection(b).count();
    shared as f64 / a.len().min(b.len()) as f64
}

/// Full comparison of two articles' title+body.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StorySimilarity {
    pub hamming: u32,
    pub jaccard: f64,
    pub containment: f64,
    /// Unigram token containment of the smaller text. Heavily
    /// rewritten wire copy keeps most content words while breaking
    /// word 3-shingles (fixture corpus: same-story rewrites
    /// 0.75-0.90, different stories <= 0.24).
    pub token_containment: f64,
    /// Confirmed same story (near-duplicate / wire republication /
    /// excerpt), safe to merge clusters.
    pub same_story: bool,
}

/// The merge gate: SimHash proposes, exact shingles dispose (see
/// [`CANDIDATE_HAMMING`] calibration). Exact 3-shingle overlap is
/// strong evidence on its own — different stories on one topic share
/// vocabulary but almost no exact 3-word sequences — so:
/// - near-identical fingerprint (<=3) + modest exact overlap, or
/// - close fingerprint (<=8) + Jaccard >= 0.35, or
/// - candidate radius + Jaccard >= 0.45 (wire republication), or
/// - candidate radius + containment >= 0.70 with Jaccard >= 0.25
///   (excerpt / dropped-sentence republication).
pub fn same_story_gate(hamming: u32, jaccard: f64, containment: f64) -> bool {
    same_story_gate_tokens(hamming, jaccard, containment, 0.0)
}

/// [`same_story_gate`] plus the rewritten-wire-copy path: high
/// unigram token containment with at least some exact 3-shingle
/// evidence (vocabulary overlap alone never merges).
pub fn same_story_gate_tokens(
    hamming: u32,
    jaccard: f64,
    containment: f64,
    token_containment: f64,
) -> bool {
    if hamming > CANDIDATE_HAMMING {
        return false;
    }
    (hamming <= 3 && (jaccard >= CONFIRM_JACCARD || containment >= CONFIRM_CONTAINMENT))
        || (hamming <= 8 && jaccard >= 0.35)
        || jaccard >= 0.45
        || (containment >= 0.70 && jaccard >= 0.25)
        || (token_containment >= 0.60 && jaccard >= 0.15)
}

/// Unigram token containment between two title+body texts.
pub fn token_containment(title_a: &str, body_a: &str, title_b: &str, body_b: &str) -> f64 {
    let a: HashSet<String> = content_tokens(&format!("{title_a} {body_a}"))
        .into_iter()
        .collect();
    let b: HashSet<String> = content_tokens(&format!("{title_b} {body_b}"))
        .into_iter()
        .collect();
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    a.intersection(&b).count() as f64 / a.len().min(b.len()) as f64
}

/// Compare two title+body pairs. `None` when either side has too
/// little content to fingerprint (caller falls back to titles).
pub fn compare(title_a: &str, body_a: &str, title_b: &str, body_b: &str) -> Option<StorySimilarity> {
    let ha = simhash(title_a, body_a)?;
    let hb = simhash(title_b, body_b)?;
    let sa = shingles(title_a, body_a);
    let sb = shingles(title_b, body_b);
    let (ham, jac, cont) = (hamming(ha, hb), jaccard(&sa, &sb), containment(&sa, &sb));
    let tokens = token_containment(title_a, body_a, title_b, body_b);
    Some(StorySimilarity {
        hamming: ham,
        jaccard: jac,
        containment: cont,
        token_containment: tokens,
        same_story: same_story_gate_tokens(ham, jac, cont, tokens),
    })
}

// ---------------------------------------------------------------------------
// Cross-language story anchors (fa/ps/en)
//
// Token overlap cannot bridge scripts: a Dari flood story and its
// English coverage share almost no tokens. What they do share is
// language-neutral evidence: the province (detected via fa/ps/en
// aliases by the caller), the event type (small trilingual lexicon
// below — content-processing data, not UI text), and the numbers
// (casualties, houses, magnitude), with fa/ps digits folded. The gate
// is deliberately conservative: different languages + same province +
// same event type + at least two shared numbers covering at least
// half of the smaller number set. One shared number, a year, or a
// same-province different-event story never merges.
// ---------------------------------------------------------------------------

/// Event-type lexicon: (id, en stems, fa/ps substrings in folded form).
fn event_lexicon() -> &'static [(&'static str, &'static [&'static str], &'static [&'static str])] {
    static TABLE: std::sync::OnceLock<Vec<(&'static str, &'static [&'static str], &'static [&'static str])>> =
        std::sync::OnceLock::new();
    TABLE.get_or_init(|| vec![
    ("flood", &["flood"], unified_core::encoded_text::dwords("7d167e297c217d027d0daf7d167e357c217d027d0daf7d167e297c21")),
    ("earthquake", &["earthquake", "quake"], unified_core::encoded_text::dwords("7d177c217d177c217c22")),
    ("explosion", &["explosion", "blast"], unified_core::encoded_text::dwords("7d027c237c247d097d027d14af7f237d027c2d7d0a7c237c22")),
    ("attack", &["attack", "strike", "killed", "killing"], unified_core::encoded_text::dwords("7d087c207c217c22af7d0d7d147e297d0aaf7f0c7d117d0f7c22af7c2d7c2d7f3d7c21af7c2d7f3d7c21af7f0c7d117d0f7d027d14")),
    ("fire", &["fire", "blaze"], unified_core::encoded_text::dwords("7d077d0f7d117d167c2d7d177e29af7d077d0f7d11857d167c2d7d177e29af7d087d147e297c27af7d027c2d7d14857c217f0e7e357d0a7c237c22")),
    ("crash", &["crash", "collision"], unified_core::encoded_text::dwords("7d0f7d107d027d0a7c24af7c197f0c7d14")),
    ("landslide", &["landslide"], unified_core::encoded_text::dwords("7d147d027c237d11857d177c207e297c23af7f247c207f0c7e35857f3f7c2d7e297e357d0a7c237c22")),
    ("drought", &["drought"], unified_core::encoded_text::dwords("7d0b7d117f0c7d167d027c217e29af7c2d7f237f0c7d027c217c2f")),
    ("storm", &["storm", "snowfall", "blizzard"], unified_core::encoded_text::dwords("7d127c2d7c247d027c23af7d0f7c2d7c1b7d027c23af7d0d7d147c247d0d7d027d147e29af7c2d7d027c2d7d147c22")),
    ("shooting", &["shooting", "gunfire"], unified_core::encoded_text::dwords("7d0f7e297d147d027c237d0a7d027d177e29af7f2c7d177e35")),
    ("collapse", &["collapse"], unified_core::encoded_text::dwords("7c247d147c2d7d147e297d0b7d0f7c23af7d147e297d177d11af7c237f367e357d0a7c237c22")),
    ("outbreak", &["outbreak", "epidemic"], unified_core::encoded_text::dwords("7d117e297c2d7d1caf7d0b7c1b7d147e357d0a7c237c22")),
    ("cricket", &["cricket"], unified_core::encoded_text::dwords("7f0c7d147f0c7d0faf7f0c7d147f0c7c19af7f0c7d147e357f0c7c19")),
    ("election", &["election", "voting", "ballot"], unified_core::encoded_text::dwords("7d027c237d0f7d0b7d027d0d7d027d0faf7c197d027f0c7c237e35")),
    ("airstrike", &["airstrike", "air strike"], unified_core::encoded_text::dwords("7d087c207c217c22857c227c2d7d027e297e29af7c227c2d7d027e297e29857d0d7d147e297c27")),
    ("aid", &["humanitarian", "relief aid"], unified_core::encoded_text::dwords("7f0c7c207f0c4725297c227d027e29857d0d7d117d147e29")),
    // Wave 15: topics real fa/ps/en coverage shares without a
    // province (trade closures, hunger warnings, health campaigns).
    ("trade", &["trade", "commerce", "border closure"], unified_core::encoded_text::dwords("7d0f7d097d027d147d0faf7d0d7d027d177d147f0a7d027c237e29af7d167c2d7d0a7d027f0e7d147c2faf7d167c2d7d0a7d027f0e7d147e28")),
    ("hunger", &["hunger", "famine", "starvation"], unified_core::encoded_text::dwords("7f0a7d147d167c237f0a7e29af7c277d087d127e29af7c217c2d7f337c22af7c217c2d7f337e35")),
    ("health", &["health", "vaccination", "vaccine"], unified_core::encoded_text::dwords("7d107d087e29af7d107d087d0faf7c2d7d027f0c7d167e297c23af7d147c2d7d1f7d0f7e297d02af7d147c2d7d1f7d0f7e297d027c2f7c2f")),
    // Wave 16: recurring Afghan story types whose fa/ps/en
    // coverage shares figures (protest crowds, avalanche tolls,
    // ceasefire days, returnee counts, disease cases, rates).
    ("protest", &["protest", "demonstration", "rally"], unified_core::encoded_text::dwords("7d027d1c7d0f7d147d027d13af7d0f7d1d7d027c227d147d027d0faf7c217d027d147e297c2d7c23")),
    ("avalanche", &["avalanche"], unified_core::encoded_text::dwords("7d0d7d147c247f0c7c2d7f23af7d0d7d147c244725297f0c7c2d7f23")),
    ("ceasefire", &["ceasefire", "cease-fire", "truce"], unified_core::encoded_text::dwords("7d077d0f7d114725297d0d7d16af7d027c2d7d147d0d7c237d0a")),
    ("deportation", &["deport", "expel", "returnees", "repatriat"], unified_core::encoded_text::dwords("7d027d0b7d147d027d09af7d117f367c21af7d147d027d167d0f7c237e357d0a7c2d7c237f0c7c2f")),
    ("polio", &["polio"], unified_core::encoded_text::dwords("7c1b7c2d7c217e297c2daf7c247c217d09")),
    ("measles", &["measles"], unified_core::encoded_text::dwords("7d167d147d0b7f0c7d027c23af7d117d147e29")),
    ("currency", &["currency", "exchange rate", "afghani"], unified_core::encoded_text::dwords("7c237d147d0baf7d027c247d1f7d027c237e29af7d027c247d1f7d027c237e28")),
    ])
}

/// Event types mentioned in `text` (any of fa/ps/en).
pub fn event_anchors(text: &str) -> BTreeSet<&'static str> {
    let folded = fold_script(text).to_lowercase();
    let en_tokens: Vec<&str> = folded
        .split(|c: char| !c.is_ascii_alphabetic())
        .filter(|s| !s.is_empty())
        .collect();
    let mut out = BTreeSet::new();
    for (id, en_stems, fa_ps) in event_lexicon() {
        let en_hit = en_tokens.iter().any(|tok| en_stems.iter().any(|s| tok.starts_with(s)));
        let fa_hit = fa_ps.iter().any(|s| folded.contains(&fold_script(s)));
        if en_hit || fa_hit {
            out.insert(*id);
        }
    }
    out
}

/// Spelled-out numbers (en/fa/ps) as anchors: wire copy often
/// writes the casualty count as a word in one language and digits
/// in another. Values 2..=100; "one" and its fa/ps equivalents are
/// excluded (too common to carry story identity). fa/ps words are
/// encoded data tables, matched in folded form.
fn number_words() -> &'static [(&'static str, u64)] {
    static TABLE: std::sync::OnceLock<Vec<(&'static str, u64)>> =
        std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table: Vec<(&'static str, u64)> = vec![
            ("two", 2), ("three", 3), ("four", 4), ("five", 5), ("six", 6),
            ("seven", 7), ("eight", 8), ("nine", 9), ("ten", 10),
            ("eleven", 11), ("twelve", 12), ("thirteen", 13),
            ("fourteen", 14), ("fifteen", 15), ("sixteen", 16),
            ("seventeen", 17), ("eighteen", 18), ("nineteen", 19),
            ("twenty", 20), ("thirty", 30), ("forty", 40), ("fifty", 50),
            ("sixty", 60), ("seventy", 70), ("eighty", 80), ("ninety", 90),
            ("hundred", 100),
        ];
        // Dari number words.
        for (encoded, value) in [
            ("7d0a7c2d", 2), ("7d167c22", 3), ("7f237c227d027d14", 4),
            ("7c1b7c237d09", 5), ("7d117d11", 6), ("7c227c247d0f", 7),
            ("7c227d117d0f", 8), ("7c237c22", 9), ("7d0a7c22", 10),
            ("7e297d027d177d0a7c22", 11), ("7d0a7c2d7d027d177d0a7c22", 12),
            ("7d167e297d177d0a7c22", 13), ("7f237c227d027d147d0a7c22", 14),
            ("7c1b7d027c237d177d0a7c22", 15), ("7d117d027c237d177d0a7c22", 16),
            ("7c227c247d0a7c22", 17), ("7c227d097d0a7c22", 18),
            ("7c237d177d0a7c22", 19), ("7d0d7e297d167d0f", 20),
            ("7d167e29", 30), ("7f237c227c21", 40), ("7c1b7c237d097d027c22", 50),
            ("7d117d107d0f", 60), ("7c227c247d0f7d027d0a", 70),
            ("7c227d117d0f7d027d0a", 80), ("7c237c2d7d0a", 90),
            ("7d107d0a", 100),
        ] {
            table.push((unified_core::encoded_text::dw(encoded), value));
        }
        // Pashto number words.
        for (encoded, value) in [
            ("7d0a7c2d7c22", 2), ("7d0a7d147e35", 3), ("7f207c217c2d7d14", 4),
            ("7c1b7c237f247c22", 5), ("7d117c1b7f33", 6), ("7d027c2d7c2d7c22", 7),
            ("7d027d0f7c22", 8), ("7c237c227c22", 9), ("7c217d16", 10),
            ("7e297c2d7c2d7c217d16", 11), ("7d0a7c2d7c217d16", 12),
            ("7d0a7e297d027d147c217d16", 13),
            ("7f207c217c2d7d147d16", 14), ("7c1b7c237f247c217d16", 15),
            ("7d117c1b7d027f367d16", 16), ("7d027c2d7c2d7c217d16", 17),
            ("7d027d0f7c217d16", 18), ("7c237c2d7c217d16", 19),
            ("7d117c21", 20), ("7d0a7e357d147d11", 30),
            ("7f207c217c2d7e357f3f7d0f", 40), ("7c1b7c237f247c2d7d16", 50),
            ("7d117c1b7e357d0f7c22", 60), ("7d027c2d7e297d02", 70),
            ("7d027d0f7e297d02", 80), ("7c237c2d7e297d02", 90),
            ("7d167c21", 100),
        ] {
            table.push((unified_core::encoded_text::dw(encoded), value));
        }
        table
    })
}

/// Language-neutral numeric anchors: fa/ps digits folded, thousands
/// separators removed, decimals normalized, spelled-out en/fa/ps
/// number words included. Years (1900..=2100) and zero are excluded
/// — they are shared by unrelated stories.
pub fn numeric_anchors(text: &str) -> BTreeSet<String> {
    let folded: String = fold_script(text).chars().map(fold_digits)
        .map(|c| match c { '\u{066b}' => '.', '\u{066c}' => ',', _ => c })
        .collect();
    let chars: Vec<char> = folded.chars().collect();
    let mut out = BTreeSet::new();
    let mut i = 0;
    while i < chars.len() {
        if !chars[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let start = i;
        let mut seen_dot = false;
        let mut raw = String::new();
        while i < chars.len() {
            let c = chars[i];
            if c.is_ascii_digit() {
                raw.push(c);
                i += 1;
            } else if c == ',' && i > start && chars[i - 1].is_ascii_digit()
                && i + 1 < chars.len() && chars[i + 1].is_ascii_digit() {
                // Wave 16: a comma is a thousands separator only
                // when a full 3-digit group follows ("146,000");
                // "5,8" (decimal comma, common in wire copy) is
                // 5.8, not 58. A 1-2 digit tail with no dot yet is
                // the decimal separator.
                let tail_digits = chars[i + 1..]
                    .iter()
                    .take_while(|c| c.is_ascii_digit())
                    .count();
                if tail_digits == 3 {
                    i += 1; // thousands separator: drop the comma
                } else if !seen_dot && tail_digits <= 2 {
                    seen_dot = true;
                    raw.push('.');
                    i += 1;
                } else {
                    break;
                }
            } else if c == '.' && !seen_dot && i + 1 < chars.len()
                && chars[i + 1].is_ascii_digit() {
                seen_dot = true;
                raw.push('.');
                i += 1;
            } else {
                break;
            }
        }
        if let Some(norm) = normalize_number(&raw) {
            out.insert(norm);
        }
    }
    // Spelled-out numbers, whole-token matches in folded form.
    let folded_lower = folded.to_lowercase();
    let tokens: Vec<&str> = folded_lower
        .split(|c: char| !c.is_alphanumeric() && c != '.')
        .filter(|t| !t.is_empty())
        .collect();
    for token in &tokens {
        if let Some((_, value)) = number_words()
            .iter()
            .find(|(word, _)| fold_script(word) == *token)
        {
            out.insert(value.to_string());
        }
    }
    // Compound spelled-out numbers (wave 16): "twenty-five",
    // fa/ps tens + conjunction + unit, and "two hundred (fifty)"
    // anchor as their total, so word-form coverage matches the
    // digit form in another language. The parts stay anchored too.
    let word_value = |token: &str| -> Option<u64> {
        number_words()
            .iter()
            .find(|(word, _)| fold_script(word) == token)
            .map(|(_, v)| *v)
    };
    let conjunctions = [
        "and",
        unified_core::encoded_text::dw("7c2d"),
        unified_core::encoded_text::dw("7d027c2d"),
    ];
    for i in 0..tokens.len() {
        let Some(value) = word_value(tokens[i]) else { continue };
        // Tens + [conjunction] + unit: 25, 47, …
        if (20..=90).contains(&value) && value % 10 == 0 {
            let unit_at = if tokens.get(i + 1)
                .map(|t| conjunctions.contains(t))
                .unwrap_or(false)
            {
                i + 2
            } else {
                i + 1
            };
            if let Some(unit) = tokens.get(unit_at).and_then(|t| word_value(t)) {
                if (2..=9).contains(&unit) {
                    out.insert((value + unit).to_string());
                }
            }
        }
        // Unit + hundred [+ tens/unit]: 200, 250, 205, …
        if (2..=9).contains(&value)
            && tokens.get(i + 1).and_then(|t| word_value(t)) == Some(100)
        {
            let mut total = value * 100;
            let mut next = i + 2;
            if tokens.get(next).map(|t| conjunctions.contains(t)).unwrap_or(false) {
                next += 1;
            }
            if let Some(extra) = tokens.get(next).and_then(|t| word_value(t)) {
                if (2..=90).contains(&extra) {
                    total += extra;
                    // "two hundred twenty five": trailing unit.
                    if extra % 10 == 0 && extra >= 20 {
                        if let Some(unit) =
                            tokens.get(next + 1).and_then(|t| word_value(t))
                        {
                            if (2..=9).contains(&unit) {
                                total += unit;
                            }
                        }
                    }
                }
            }
            out.insert(total.to_string());
        }
    }
    // Scale words (wave 15): "146 thousand" / fa-ps equivalents and
    // "1.5 billion" must anchor identically to "146,000" /
    // "1500000000" in the other language's coverage. The scaled
    // value is added alongside the bare number, never replacing it.
    for pair in tokens.windows(2) {
        let Some(scale) = scale_word(pair[1]) else { continue };
        let base = pair[0].parse::<f64>().ok().or_else(|| {
            number_words()
                .iter()
                .find(|(word, _)| fold_script(word) == pair[0])
                .map(|(_, v)| *v as f64)
        });
        if let Some(base) = base {
            let scaled = base * scale;
            if scaled >= 1.0 && scaled.fract() == 0.0 && scaled < 1e15 {
                out.insert(format!("{}", scaled as u64));
            }
        }
    }
    // Compound + scale (wave 16): "twenty five thousand" = 25000.
    for i in 0..tokens.len() {
        let Some(tens) = word_value(tokens[i]) else { continue };
        if !(20..=90).contains(&tens) || tens % 10 != 0 {
            continue;
        }
        let unit_at = if tokens.get(i + 1)
            .map(|t| conjunctions.contains(t))
            .unwrap_or(false)
        {
            i + 2
        } else {
            i + 1
        };
        let Some(unit) = tokens.get(unit_at).and_then(|t| word_value(t)) else {
            continue;
        };
        if !(2..=9).contains(&unit) {
            continue;
        }
        if let Some(scale) = tokens.get(unit_at + 1).and_then(|t| scale_word(t)) {
            let scaled = (tens + unit) as f64 * scale;
            if scaled.fract() == 0.0 && scaled < 1e15 {
                out.insert(format!("{}", scaled as u64));
            }
        }
    }
    out
}

/// Scale multiplier for a folded token (en/fa/ps), wave 15.
fn scale_word(token: &str) -> Option<f64> {
    let thousand = unified_core::encoded_text::dwords("7c227d177d027d14af7d177d147c22");
    let million = unified_core::encoded_text::dwords(
        "7c207e297c217e297c2d7c23af7c207e357c217e297c2d7c23af7c207e297c217c2f7c2d7c23");
    let billion = unified_core::encoded_text::dwords("7c207e297c217e297d027d147d0aaf7c207e357c217e297d027d147d0a");
    if token == "thousand" || thousand.iter().any(|w| fold_script(w) == token) {
        Some(1_000.0)
    } else if token == "million" || million.iter().any(|w| fold_script(w) == token) {
        Some(1_000_000.0)
    } else if token == "billion" || billion.iter().any(|w| fold_script(w) == token) {
        Some(1_000_000_000.0)
    } else {
        None
    }
}

/// Month/day date anchors (wave 15): a fixture date ("January 7",
/// fa/ps month names with a day number or ordinal word) is strong
/// language-neutral story identity for scheduled events. Returns
/// `date:M-D` strings; a bare month or bare day never anchors.
pub fn date_anchors(text: &str) -> BTreeSet<String> {
    use unified_core::encoded_text::dwords;
    let months: &[(u32, &[&str], &[&str])] = &[
        (1, &["january", "jan"], dwords("7d097c237c2d7d147e29af7d097c237c2d7d147e28")),
        (2, &["february", "feb"], dwords("7c247d0d7d147c2d7d147e29af7c247d0d7d147c2d7d147e28")),
        (3, &["march", "mar"], dwords("7c207d027d147f23")),
        (4, &["april", "apr"], dwords("7d027c1b7d147e297c21af7d027c1b7d147e357c21")),
        (5, &["may"], dwords("7c207e29af7c207e35")),
        (6, &["june", "jun"], dwords("7d097c2d7c23")),
        (7, &["july", "jul"], dwords("7d097c2d7c217d027e29af7d097c2d7c217d027e297c2f")),
        (8, &["august", "aug"], dwords("7d027f0a7d167d0faf7d027f0e7d167d0f")),
        (9, &["september", "sept", "sep"], dwords("7d167c1b7d0f7c207d0d7d14")),
        (10, &["october", "oct"], dwords("7d027f0c7d0f7c2d7d0d7d14")),
        (11, &["november", "nov"], dwords("7c237c2d7c207d0d7d14")),
        (12, &["december", "dec"], dwords("7d0a7d167c207d0d7d14")),
    ];
    // Ordinal day words 1..=10 (ps then fa), folded forms.
    let ordinals_ps = dwords("7c217c2d7c207f367e28af7d0a7c2d7c227c207c22af7d0a7d147e357e297c207c22af7f207c217c2d7d147c207c22af7c1b7c237f247c207c22af7d117c1b7f337c207c22af7d027c2d7c2d7c207c22af7d027d0f7c207c22af7c237c227c207c22af7c217d167c207c22");
    let ordinals_fa = dwords("7d027c2d7c21af7d0a7c2d7c20af7d167c2d7c20af7f237c227d027d147c20af7c1b7c237d097c20af7d117d117c20af7c227c247d0f7c20af7c227d117d0f7c20af7c237c227c20af7d0a7c227c20");
    let folded: String = fold_script(text).chars().map(fold_digits).collect();
    let tokens: Vec<String> = folded
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| t.to_string())
        .collect();
    let day_of = |token: &str| -> Option<u32> {
        let bare = token
            .strip_suffix("st")
            .or_else(|| token.strip_suffix("nd"))
            .or_else(|| token.strip_suffix("rd"))
            .or_else(|| token.strip_suffix("th"))
            .unwrap_or(token);
        if let Ok(n) = bare.parse::<u32>() {
            return (1..=31).contains(&n).then_some(n);
        }
        for (i, w) in ordinals_ps.iter().chain(ordinals_fa.iter()).enumerate() {
            if fold_script(w) == token {
                return Some((i % 10) as u32 + 1);
            }
        }
        None
    };
    let mut out = BTreeSet::new();
    for (i, token) in tokens.iter().enumerate() {
        let Some((month, _, _)) = months.iter().find(|(_, en, fa_ps)| {
            en.contains(&token.as_str())
                || fa_ps.iter().any(|w| fold_script(w) == *token)
        }) else {
            continue;
        };
        // Day immediately before the month name, or within two
        // tokens after it (Pashto puts a preposition between the
        // month and the ordinal day: month + "par" + seventh).
        for neighbour in [i.checked_sub(1), Some(i + 1), Some(i + 2)] {
            if let Some(day) = neighbour.and_then(|j| tokens.get(j)).and_then(|t| day_of(t)) {
                out.insert(format!("date:{month}-{day}"));
            }
        }
    }
    out
}

/// Regional place anchors beyond Afghan provinces (wave 15):
/// countries and hub cities fa/ps/en coverage names identically.
/// Arabic-script forms match as substrings so adjectival forms
/// (Iranian/Pakistani/Afghan) still anchor; English forms match
/// whole tokens.
pub fn place_anchors(text: &str) -> BTreeSet<&'static str> {
    use unified_core::encoded_text::dwords;
    let places: &[(&str, &[&str], &[&str])] = &[
        ("afghanistan", &["afghanistan", "afghan", "afghans"], dwords("7d027c247d1f7d027c237d167d0f7d027c23")),
        ("pakistan", &["pakistan", "pakistani", "pakistanis"], dwords("7c1b7d027f0c7d167d0f7d027c23")),
        ("iran", &["iran", "iranian", "iranians", "tehran"], dwords("7d027e297d147d027c23af7d0f7c227d147d027c23")),
        ("iraq", &["iraq", "iraqi", "iraqis", "baghdad"], dwords("7d1c7d147d027c27")),
        ("india", &["india", "indian", "indians"], dwords("7c227c237d0aaf7c227c237d0a7c2d7d167d0f7d027c23")),
        ("china", &["china", "chinese"], dwords("7f237e297c23")),
        ("sharjah", &["sharjah"], dwords("7d117d027d147d097c22")),
        ("islamabad", &["islamabad"], dwords("7d027d167c217d027c204725297d077d0d7d027d0aaf7d027d167c217d027c20857d027d0d7d027d0a")),
        ("dubai", &["dubai"], dwords("7d0a7d0d7e29af7d0a7c2d7d0d7e28")),
        ("tajikistan", &["tajikistan"], dwords("7d0f7d027d097e297f0c7d167d0f7d027c23af7d0f7d027d097f0c7d167d0f7d027c23")),
        ("uzbekistan", &["uzbekistan"], dwords("7d027d177d0d7f0c7d167d0f7d027c23af7d027c2d7d177d0d7e357f0c7d167d0f7d027c23")),
        ("turkmenistan", &["turkmenistan"], dwords("7d0f7d147f0c7c207c237d167d0f7d027c23")),
        ("qatar", &["qatar"], dwords("7c277d127d14")),
        ("turkey", &["turkey", "turkish"], dwords("7d0f7d147f0c7e297c22af7d0f7d147f0c7c2f7e35")),
        ("russia", &["russia", "russian"], dwords("7d147c2d7d167e297c22af7d147c2d7d167e297c2f7e35")),
        ("usa", &["america", "american", "washington"], dwords("7d077c207d147e297f0c7d02af7d027c207d147e297f0c7d02")),
    ];
    let folded = fold_script(text).to_lowercase();
    let tokens: HashSet<&str> = folded
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect();
    let mut out = BTreeSet::new();
    for (id, en, fa_ps) in places {
        // Before-boundary for Arabic-script forms: the India form
        // must not fire inside the fa word for "engineer", while a
        // following adjectival yeh (Iranian/Pakistani) still counts.
        let fa_hit = fa_ps.iter().any(|w| {
            let needle = fold_script(w);
            let mut from = 0;
            while let Some(rel) = folded[from..].find(&needle) {
                let start = from + rel;
                let before_ok = folded[..start]
                    .chars()
                    .next_back()
                    .map(|c| !c.is_alphabetic())
                    .unwrap_or(true);
                if before_ok {
                    return true;
                }
                from = start + needle.chars().next().map(|c| c.len_utf8()).unwrap_or(1);
            }
            false
        });
        if en.iter().any(|w| tokens.contains(w)) || fa_hit {
            out.insert(*id);
        }
    }
    out
}

fn normalize_number(raw: &str) -> Option<String> {
    if let Some((int, frac)) = raw.split_once('.') {
        let int = int.trim_start_matches('0');
        let int = if int.is_empty() { "0" } else { int };
        let frac = frac.trim_end_matches('0');
        if frac.is_empty() {
            return normalize_number(int);
        }
        return Some(format!("{int}.{frac}"));
    }
    let value: u64 = raw.parse().ok()?;
    if value == 0 || (1900..=2100).contains(&value) {
        return None;
    }
    Some(value.to_string())
}

/// Cross-language same-story gate. `provinces_*` are canonical English
/// province names detected in each text (fa/ps/en aliases already
/// resolved by the caller). Returns a match score (higher = stronger)
/// or `None`. Same-language pairs return `None`: title/body matching
/// owns those, this bridge must not loosen same-language clustering.
///
/// Evidence (wave 15, measured on the labelled sample in
/// `tests/cluster_quality.rs`): a shared place (province or regional
/// gazetteer), a shared event/topic anchor, and numeric evidence in
/// one of four shapes — two shared numbers covering half the smaller
/// set (classic), a shared fixture date plus a shared number, two
/// shared places plus one shared number covering half the smaller
/// set, or one distinctive shared number (>= 100, e.g. a scaled
/// crowd/aid figure) covering half the smaller set. One shared
/// small number with one place, or place/event alone, never merges.
#[allow(clippy::too_many_arguments)]
pub fn cross_language_match(
    title_a: &str, summary_a: &str, lang_a: &str, provinces_a: &[&str],
    title_b: &str, summary_b: &str, lang_b: &str, provinces_b: &[&str],
) -> Option<f64> {
    if lang_a == lang_b {
        return None;
    }
    let text_a = format!("{title_a} {summary_a}");
    let text_b = format!("{title_b} {summary_b}");
    let shared_provinces = provinces_a.iter().filter(|p| provinces_b.contains(p)).count();
    let places_a = place_anchors(&text_a);
    let places_b = place_anchors(&text_b);
    let shared_places = shared_provinces
        + places_a.intersection(&places_b).count();
    if shared_places == 0 {
        return None;
    }
    let events_a = event_anchors(&text_a);
    let events_b = event_anchors(&text_b);
    let shared_events = events_a.intersection(&events_b).count();
    if shared_events == 0 {
        return None;
    }
    let nums_a = numeric_anchors(&text_a);
    let nums_b = numeric_anchors(&text_b);
    let shared_nums: Vec<&String> = nums_a.intersection(&nums_b).collect();
    if shared_nums.is_empty() {
        return None;
    }
    let coeff = shared_nums.len() as f64 / nums_a.len().min(nums_b.len()) as f64;
    let distinctive = shared_nums
        .iter()
        .any(|n| n.parse::<f64>().map(|v| v >= 100.0).unwrap_or(false));
    let dates_a = date_anchors(&text_a);
    let dates_b = date_anchors(&text_b);
    let shared_date = !dates_a.is_disjoint(&dates_b);
    let pass = (shared_nums.len() >= 2 && coeff >= 0.5)
        || shared_date
        || (shared_places >= 2 && coeff >= 0.5)
        || (distinctive && coeff >= 0.5);
    if !pass {
        return None;
    }
    Some(
        shared_places as f64 * 2.0
            + shared_events as f64
            + shared_nums.len() as f64
            + coeff
            + if shared_date { 2.0 } else { 0.0 },
    )
}

/// 4x16-bit block index over fingerprints. [`SimHashIndex::near`]
/// with `max_hamming <= 3` is exact (pigeonhole: <=3 differing bits
/// leave at least one of 4 blocks identical); larger radii return
/// the block-sharing subset and are documented as approximate.
#[derive(Debug, Default)]
pub struct SimHashIndex {
    blocks: HashMap<(u8, u16), Vec<String>>,
    entries: HashMap<String, u64>,
}

fn block_keys(hash: u64) -> [(u8, u16); 4] {
    [
        (0, (hash & 0xffff) as u16),
        (1, ((hash >> 16) & 0xffff) as u16),
        (2, ((hash >> 32) & 0xffff) as u16),
        (3, ((hash >> 48) & 0xffff) as u16),
    ]
}

impl SimHashIndex {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn insert(&mut self, id: &str, hash: u64) {
        if let Some(old) = self.entries.insert(id.to_string(), hash) {
            if old == hash {
                return;
            }
            for key in block_keys(old) {
                if let Some(ids) = self.blocks.get_mut(&key) {
                    ids.retain(|x| x != id);
                }
            }
        }
        for key in block_keys(hash) {
            self.blocks.entry(key).or_default().push(id.to_string());
        }
    }

    /// Ids sharing at least one 16-bit block with `hash` (superset of
    /// the Hamming<=3 neighbourhood), sorted and deduplicated.
    pub fn candidates(&self, hash: u64) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for key in block_keys(hash) {
            if let Some(ids) = self.blocks.get(&key) {
                out.extend(ids.iter().cloned());
            }
        }
        out.sort();
        out.dedup();
        out
    }

    /// `(id, hamming)` pairs within `max_hamming`, closest first.
    /// Exact for `max_hamming <= 3`; approximate above (see type doc).
    pub fn near(&self, hash: u64, max_hamming: u32) -> Vec<(String, u32)> {
        let mut out: Vec<(String, u32)> = self
            .candidates(hash)
            .into_iter()
            .filter_map(|id| {
                let d = hamming(hash, *self.entries.get(&id)?);
                (d <= max_hamming).then_some((id, d))
            })
            .collect();
        out.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FA_BODY: &str = "سیلاب شدید در ولایت هرات خسارات گسترده به بار آورد و دست کم \
        دوازده نفر جان باختند. مقام های محلی گفتند که تیم های نجات به مناطق آسیب دیده \
        اعزام شده اند و راه های مواصلاتی چندین ولسوالی قطع شده است. باشندگان محل از \
        کمبود آب آشامیدنی و مواد غذایی شکایت دارند و خواهان کمک فوری نهادهای امدادرسان شدند. \
        اداره هواشناسی هشدار داده است که بارندگی در دو روز آینده ادامه خواهد یافت.";
    // Same wire story: Arabic ي/ك spelling, fa digits, paragraphs
    // reordered, one sentence dropped, headline rewritten.
    const FA_BODY_WIRE: &str = "باشندگان محل از کمبود آب آشاميدني و مواد غذايي شكايت دارند و \
        خواهان كمك فوري نهادهاي امدادرسان شدند. سيلاب شديد در ولايت هرات خسارات گسترده به \
        بار آورد و دست كم ۱۲ نفر جان باختند. مقام هاي محلي گفتند كه تيم هاي نجات به مناطق \
        آسيب ديده اعزام شده اند و راه هاي مواصلاتي چندين ولسوالي قطع شده است.";
    const FA_OTHER: &str = "بازار ارز کابل امروز شاهد افزایش نرخ دالر در برابر افغانی بود و \
        صرافان دلیل آن را کاهش عرضه ارز در بازار دانستند. بانک مرکزی اعلام کرد که برای \
        ثبات نرخ ارز مقدار بیشتری دالر به بازار عرضه میکند. تاجران از افزایش قیمت مواد \
        وارداتی نگران هستند و خواهان نظارت بیشتر حکومت بر بازار شدند.";

    #[test]
    fn fa_wire_copy_same_story_despite_headline_and_script() {
        let sim = compare(
            "سیلاب در هرات دوازده کشته برجا گذاشت",
            FA_BODY,
            "تلفات سیلاب هرات افزایش یافت",
            FA_BODY_WIRE,
        )
        .expect("enough tokens");
        assert!(sim.same_story, "{sim:?}");
        assert!(sim.hamming <= CANDIDATE_HAMMING, "{sim:?}");
    }

    #[test]
    fn fa_unrelated_story_rejected() {
        let sim = compare("سیلاب در هرات", FA_BODY, "نرخ دالر در کابل", FA_OTHER).unwrap();
        assert!(!sim.same_story, "{sim:?}");
        assert!(sim.jaccard < 0.1, "{sim:?}");
    }

    #[test]
    fn ps_wire_copy_and_unrelated() {
        let body = "په هرات ولایت کې سخت سیلاب راغلی دی او لږ تر لږه دولس کسان مړه شوي دي. \
            ځایي چارواکي وایي چې د ژغورنې ډلې زیانمنو سیمو ته لېږل شوي دي او د څو ولسوالیو \
            لارې تړل شوي دي. اوسېدونکي د څښاک اوبو او خوړو له کمښت څخه شکایت کوي او له \
            مرستندویه بنسټونو څخه د بیړنۍ مرستې غوښتنه کوي.";
        let wire = "ځایي چارواکي وایي چې د ژغورنې ډلې زیانمنو سیمو ته لېږل شوي دي او د څو \
            ولسوالیو لارې تړل شوي دي. په هرات ولایت کې سخت سیلاب راغلی دی او لږ تر لږه \
            ۱۲ کسان مړه شوي دي. اوسېدونکي د څښاک اوبو او خوړو له کمښت څخه شکایت کوي.";
        let sim = compare("په هرات کې سیلاب", body, "د هرات سیلاب تلفات", wire).unwrap();
        assert!(sim.same_story, "{sim:?}");
        let other = "د افغانستان کرکټ ملي لوبډلې په کابل کې خپله سیالي وګټله او مینه والو \
            یې هرکلی وکړ. لوبغاړو وویل چې راتلونکې سیالۍ ته چمتووالی نیسي او هیله لري چې \
            په نړیوال جام کې ښه وځلېږي. د کرکټ بورډ چارواکو له لوبډلې سره د ملاتړ ژمنه وکړه.";
        let sim = compare("په هرات کې سیلاب", body, "کرکټ سیالي", other).unwrap();
        assert!(!sim.same_story, "{sim:?}");
    }

    #[test]
    fn en_excerpt_containment_confirms() {
        let full = "Floods swept through Herat province on Monday killing at least twelve \
            people and destroying hundreds of homes, officials said. Rescue teams were \
            dispatched to the worst hit districts where roads were cut off and drinking \
            water ran short. The weather department warned that heavy rain would continue \
            for two more days across western Afghanistan.";
        let excerpt = "Floods swept through Herat province on Monday killing at least twelve \
            people and destroying hundreds of homes, officials said. Rescue teams were \
            dispatched to the worst hit districts where roads were cut off and drinking \
            water ran short.";
        let sim = compare("Herat floods kill twelve", full, "Twelve dead in Herat", excerpt).unwrap();
        assert!(sim.containment >= 0.7, "{sim:?}");
        assert!(sim.same_story, "{sim:?}");
    }

    #[test]
    fn short_text_has_no_fingerprint() {
        assert!(simhash("سیلاب هرات", "خبر کوتاه").is_none());
        assert!(simhash("", "").is_none());
        assert!(compare("a b", "c", "d e", "f").is_none());
        // Digit folding: ۱۲ == 12 == ١٢ in tokens.
        assert_eq!(content_tokens("۱۲ نفر ١٢"), vec!["12", "نفر", "12"]);
    }

    #[test]
    fn block_index_finds_hamming_le_3_exactly() {
        let mut idx = SimHashIndex::new();
        let base: u64 = 0x0123_4567_89ab_cdef;
        idx.insert("base", base);
        idx.insert("near1", base ^ 0b1);
        idx.insert("near3", base ^ (1 << 5) ^ (1 << 40) ^ (1 << 63));
        idx.insert("far", !base);
        for i in 0..200u64 {
            idx.insert(&format!("noise{i}"), feature_hash(&format!("noise-{i}")));
        }
        let near = idx.near(base, 3);
        let ids: Vec<&str> = near.iter().map(|(id, _)| id.as_str()).collect();
        assert!(ids.contains(&"base") && ids.contains(&"near1") && ids.contains(&"near3"), "{near:?}");
        assert!(!ids.contains(&"far"));
        assert_eq!(near[0], ("base".to_string(), 0));
        // Re-insert replaces the old fingerprint.
        idx.insert("far", base);
        assert!(idx.near(base, 0).iter().any(|(id, _)| id == "far"));
        assert_eq!(idx.len(), 204);
    }

    #[test]
    fn gate_thresholds() {
        assert!(same_story_gate(2, 0.4, 0.4));
        assert!(!same_story_gate(2, 0.1, 0.2)); // collision, exact check saves us
        assert!(same_story_gate(6, 0.6, 0.6));
        assert!(same_story_gate(19, 0.54, 0.78)); // fa wire fixture, measured
        assert!(same_story_gate(9, 0.46, 0.68)); // ps wire fixture, measured
        assert!(same_story_gate(10, 0.3, 0.8)); // excerpt
        assert!(!same_story_gate(12, 0.2, 0.3)); // same topic, different story
        assert!(!same_story_gate(30, 0.9, 0.9)); // outside candidate radius
    }

    #[test]
    fn cross_language_anchors_fa_ps_en() {
        // Numeric anchors: fa digits, thousands separators, decimals,
        // years and zero excluded.
        let nums = numeric_anchors("۱۲ کشته و ۳۴۰ خانه در سال ۲۰۲۶؛ قدرت ۵٫۴");
        assert!(nums.contains("12") && nums.contains("340"), "{nums:?}");
        assert!(!nums.contains("2026"), "{nums:?}");
        let en = numeric_anchors("1,200 homes, magnitude 5.40, in 2026, 0 missing");
        assert!(en.contains("1200") && en.contains("5.4") && !en.contains("0"), "{en:?}");
        // Event anchors across scripts.
        assert!(event_anchors("سیلاب در هرات").contains("flood"));
        assert!(event_anchors("په کندهار کې چاودنه شوې").contains("explosion"));
        assert!(event_anchors("Floods hit Herat").contains("flood"));
        assert!(event_anchors("earthquake in Badakhshan").contains("earthquake"));

        // fa <-> en same story: province + event + 2 shared numbers.
        let m = cross_language_match(
            "سیلاب در هرات ۱۲ کشته برجا گذاشت", "۳۴۰ خانه ویران شد", "fa", &["Herat"],
            "Herat floods kill 12 people", "340 homes destroyed", "en", &["Herat"]);
        assert!(m.is_some(), "fa/en flood must match");
        // ps <-> en explosion.
        let m = cross_language_match(
            "په کندهار کې چاودنه ۵ تنه ووژل", "۲۳ تنه ټپیان شول", "ps", &["Kandahar"],
            "Kandahar blast kills 5", "23 wounded", "en", &["Kandahar"]);
        assert!(m.is_some(), "ps/en blast must match");
        // Adversarial negatives.
        // Different province, same numbers/event.
        assert!(cross_language_match(
            "سیلاب در هرات ۱۲ کشته", "۳۴۰ خانه", "fa", &["Herat"],
            "Kabul floods kill 12", "340 homes", "en", &["Kabul"]).is_none());
        // Same province+numbers, different event.
        assert!(cross_language_match(
            "زلزله در هرات ۱۲ کشته", "۳۴۰ خانه", "fa", &["Herat"],
            "Herat floods kill 12", "340 homes", "en", &["Herat"]).is_none());
        // Only one shared number.
        assert!(cross_language_match(
            "سیلاب در هرات ۱۲ کشته", "خانه های زیادی ویران شد", "fa", &["Herat"],
            "Herat floods kill 12", "many homes destroyed", "en", &["Herat"]).is_none());
        // Shared numbers are a minority of both sets (coeff < 0.5).
        assert!(cross_language_match(
            "سیلاب هرات ۱۲ ۳۴۰ ۷۷ ۸۸ ۹۹", "", "fa", &["Herat"],
            "Herat flood 12 340 11 22 33", "", "en", &["Herat"]).is_none());
        // Same language never uses the bridge.
        assert!(cross_language_match(
            "Herat floods kill 12", "340 homes", "en", &["Herat"],
            "Floods in Herat: 12 dead", "340 houses", "en", &["Herat"]).is_none());
        // No province detected.
        assert!(cross_language_match(
            "سیلاب ۱۲ کشته", "۳۴۰ خانه", "fa", &[],
            "Floods kill 12", "340 homes", "en", &["Herat"]).is_none());
    }

    #[test]
    fn spelled_number_anchors_trilingual() {
        // Word in one language, digits in another: same anchor.
        assert!(numeric_anchors("twelve people killed, 40 homes destroyed")
            .contains("12"));
        let fa = numeric_anchors("دوازده نفر جان باختند و چهل خانه ویران شد");
        assert!(fa.contains("12") && fa.contains("40"), "{fa:?}");
        let ps = numeric_anchors("دولس کسان مړه شوي او څلوېښت کورونه ویجاړ شوي");
        assert!(ps.contains("12"), "{ps:?}");
        // Cross-language gate now bridges word-vs-digit coverage.
        let score = cross_language_match(
            "سیلاب در هرات", "دوازده نفر جان باختند و 40 خانه ویران شد", "fa", &["Herat"],
            "Floods in Herat", "12 killed and forty homes destroyed", "en", &["Herat"],
        );
        assert!(score.is_some(), "word/digit anchors must bridge");
        assert!(event_anchors("Afghanistan cricket team wins").contains("cricket"));
        assert!(event_anchors("کرکټ لوبډلې سیالي وګټله").contains("cricket"));
    }

    #[test]
    fn wave13_clustering_quality_corpus() {
        // Labeled pairs: (title_a, body_a, title_b, body_b, same).
        // Precision and recall are both asserted over the corpus,
        // including boilerplate-sharing and same-topic negatives.
        let flood = "Floods swept through Herat province on Monday killing at least \
            twelve people and destroying hundreds of homes, officials said. Rescue \
            teams were dispatched to the worst hit districts where roads were cut \
            off and drinking water ran short. The weather department warned that \
            heavy rain would continue for two more days across western districts.";
        let flood_rewrite = "Rescue teams were dispatched to the worst hit districts \
            of Herat where roads were cut off and drinking water ran short after \
            floods swept through the province on Monday. Officials said at least \
            twelve people were killed and hundreds of homes destroyed, and the \
            weather department warned heavy rain would continue for two more days.";
        let flood_update = "Floods swept through Herat province on Monday killing at \
            least twenty people and destroying hundreds of homes, officials said. \
            Rescue teams were dispatched to the worst hit districts where roads \
            were cut off and drinking water ran short. The weather department \
            warned that heavy rain would continue for two more days across \
            western districts.";
        let boilerplate = "Subscribe to our daily newsletter for the latest headlines \
            from across Afghanistan and the region. Follow our coverage on social \
            media and share this story with your friends and family members today. \
            Copyright notice and privacy policy links appear at the bottom of \
            every article page on this website for all readers everywhere. ";
        let cricket = format!("{boilerplate}The national cricket team defeated its \
            rivals in Kabul on Friday with a century from the opening batter and \
            four wickets from the young fast bowler. Fans celebrated in the \
            stadium while the coach praised the fielding effort and promised \
            changes for the next match of the series next week.");
        let market = format!("{boilerplate}Currency traders in the capital reported \
            a stronger afghani against the dollar on Friday as the central bank \
            sold more foreign exchange at auction. Shopkeepers said imported \
            food prices eased slightly while fuel costs stayed high and transport \
            unions asked the government for relief on diesel taxes this winter.");
        let quake = "An earthquake struck Badakhshan province before dawn on Tuesday, \
            damaging mud brick houses in remote mountain villages and injuring \
            several residents, local officials reported. Aid agencies sent tents \
            and blankets while engineers inspected bridges and the main highway \
            for cracks caused by the tremor and falling rocks along the valley.";
        let pairs: [(&str, &str, &str, &str, bool); 6] = [
            ("Herat floods kill twelve", flood,
             "Twelve dead as Herat floods spread", flood_rewrite, true),
            ("Herat floods kill twelve", flood,
             "Herat flood toll rises to twenty", flood_update, true),
            ("Herat floods kill twelve", flood,
             "Badakhshan earthquake damages villages", quake, false),
            ("Cricket team wins in Kabul", &cricket,
             "Afghani strengthens in Kabul market", &market, false),
            ("Herat floods kill twelve", flood,
             "Cricket team wins in Kabul", &cricket, false),
            ("Badakhshan earthquake damages villages", quake,
             "Afghani strengthens in Kabul market", &market, false),
        ];
        let (mut tp, mut fp, mut fn_, mut tn) = (0, 0, 0, 0);
        for (ta, ba, tb, bb, same) in pairs {
            let sim = compare(ta, ba, tb, bb).expect("corpus bodies fingerprint");
            match (sim.same_story, same) {
                (true, true) => tp += 1,
                (true, false) => fp += 1,
                (false, true) => fn_ += 1,
                (false, false) => tn += 1,
            }
            assert_eq!(sim.same_story, same, "{ta} vs {tb}: {sim:?}");
        }
        assert_eq!((tp, fp, fn_, tn), (2, 0, 0, 4));
    }

    #[test]
    fn wave15_scale_date_place_anchors() {
        // Scale words anchor identically across languages.
        assert!(numeric_anchors("146,000 people reached").contains("146000"));
        assert!(numeric_anchors("۱۴۶ هزار نفر").contains("146000"));
        assert!(numeric_anchors("cost $1.5 billion").contains("1500000000"));
        assert!(numeric_anchors("۱٫۵ میلیارد دالر").contains("1500000000"));
        assert!(numeric_anchors("17 million people").contains("17000000"));
        assert!(numeric_anchors("۱۷ میلیون نفر").contains("17000000"));
        // Fixture dates: en, fa digits, ps ordinal word.
        assert!(date_anchors("begin on January 7 in Sharjah").contains("date:1-7"));
        assert!(date_anchors("۷ جنوری در شارجه").contains("date:1-7"));
        assert!(date_anchors("د جنورۍ پر اوومه پيلېږي").contains("date:1-7"));
        assert!(date_anchors("in January sometime").is_empty());
        assert!(date_anchors("7 people attended").is_empty());
        // Places: adjectival forms anchor, fragments do not.
        assert!(place_anchors("three Iranians killed").contains("iran"));
        assert!(place_anchors("سه ایرانی در عراق").contains("iran"));
        assert!(place_anchors("سه ایرانی در عراق").contains("iraq"));
        assert!(!place_anchors("مهندس ساختمان").contains("india"));
        assert!(place_anchors("هندوستان").contains("india"));
    }

    #[test]
    fn wave15_cross_language_without_province() {
        // Trade closure: places + topic + distinctive scaled figure.
        assert!(cross_language_match(
            "Pakistan says Afghanistan trade closure cost $1.5 billion",
            "border crossings shut", "en", &[],
            "پاکستان: بسته‌ماندن تجارت با افغانستان ۱٫۵ میلیارد دالر زیان",
            "گذرگاه‌های مرزی بسته ماند", "fa", &[],
        ).is_some());
        // One small shared number + one place + topic: no merge.
        assert!(cross_language_match(
            "Kabul cricket match ends with 6 wickets",
            "", "en", &["Kabul"],
            "کرکت در کابل با ۶ ویکت پایان یافت",
            "", "fa", &["Kabul"],
        ).is_none());
        // Place + topic but disjoint figures: no merge.
        assert!(cross_language_match(
            "UN warns 17 million face hunger in Afghanistan",
            "", "en", &[],
            "ملل متحد: ۹ میلیون نفر در افغانستان با گرسنگی روبه‌رو هستند",
            "", "fa", &[],
        ).is_none());
    }

    #[test]
    fn wave16_compound_numbers_decimal_comma_and_events() {
        // Compound spelled-out numbers anchor as totals.
        assert!(numeric_anchors("twenty-five people killed").contains("25"));
        assert!(numeric_anchors("بیست و پنج نفر جان باختند").contains("25"));
        assert!(numeric_anchors("two hundred fifty homes").contains("250"));
        assert!(numeric_anchors("twenty five thousand people").contains("25000"));
        // Decimal comma is a decimal, thousands comma is not.
        let mag = numeric_anchors("earthquake of magnitude 5,8 struck");
        assert!(mag.contains("5.8") && !mag.contains("58"), "{mag:?}");
        assert!(numeric_anchors("146,000 people").contains("146000"));
        assert!(numeric_anchors("1,5 billion dollars").contains("1.5"));
        // New event anchors fire in en and fa/ps.
        assert!(event_anchors("Protesters rallied in Kabul").contains("protest"));
        assert!(event_anchors("اعتراض در کابل برگزار شد").contains("protest"));
        assert!(event_anchors("An avalanche buried the village").contains("avalanche"));
        assert!(event_anchors("برفکوچ روستا را زیر برف برد").contains("avalanche"));
        assert!(event_anchors("ceasefire extended").contains("ceasefire"));
        assert!(event_anchors("اوربند وغځېد").contains("ceasefire"));
        assert!(event_anchors("polio campaign begins").contains("polio"));
        // Compound-word en coverage bridges to fa digits.
        assert!(cross_language_match(
            "Avalanche kills twenty-five in Badakhshan", "40 houses buried",
            "en", &["Badakhshan"],
            "برفکوچ در بدخشان ۲۵ کشته", "۴۰ خانه زیر برف شد",
            "fa", &["Badakhshan"],
        ).is_some());
    }
}
