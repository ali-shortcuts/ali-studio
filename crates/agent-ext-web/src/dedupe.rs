//! Content hashing and near-duplicate detection (clean-room SHA-256 and
//! SimHash implementations; no external crates).
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

// ---- SHA-256 (FIPS 180-4) ----
const K: [u32; 64] = [
    0x428a2f98,0x71374491,0xb5c0fbcf,0xe9b5dba5,0x3956c25b,0x59f111f1,0x923f82a4,0xab1c5ed5,
    0xd807aa98,0x12835b01,0x243185be,0x550c7dc3,0x72be5d74,0x80deb1fe,0x9bdc06a7,0xc19bf174,
    0xe49b69c1,0xefbe4786,0x0fc19dc6,0x240ca1cc,0x2de92c6f,0x4a7484aa,0x5cb0a9dc,0x76f988da,
    0x983e5152,0xa831c66d,0xb00327c8,0xbf597fc7,0xc6e00bf3,0xd5a79147,0x06ca6351,0x14292967,
    0x27b70a85,0x2e1b2138,0x4d2c6dfc,0x53380d13,0x650a7354,0x766a0abb,0x81c2c92e,0x92722c85,
    0xa2bfe8a1,0xa81a664b,0xc24b8b70,0xc76c51a3,0xd192e819,0xd6990624,0xf40e3585,0x106aa070,
    0x19a4c116,0x1e376c08,0x2748774c,0x34b0bcb5,0x391c0cb3,0x4ed8aa4a,0x5b9cca4f,0x682e6ff3,
    0x748f82ee,0x78a5636f,0x84c87814,0x8cc70208,0x90befffa,0xa4506ceb,0xbef9a3f7,0xc67178f2,
];

pub fn sha256_hex(data: &[u8]) -> String {
    let mut h: [u32; 8] = [0x6a09e667,0xbb67ae85,0x3c6ef372,0xa54ff53a,
                            0x510e527f,0x9b05688c,0x1f83d9ab,0x5be0cd19];
    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 { msg.push(0); }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[4*i], chunk[4*i+1], chunk[4*i+2], chunk[4*i+3]]);
        }
        for i in 16..64 {
            let s0 = w[i-15].rotate_right(7) ^ w[i-15].rotate_right(18) ^ (w[i-15] >> 3);
            let s1 = w[i-2].rotate_right(17) ^ w[i-2].rotate_right(19) ^ (w[i-2] >> 10);
            w[i] = w[i-16].wrapping_add(s0).wrapping_add(w[i-7]).wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g; g = f; f = e; e = d.wrapping_add(t1);
            d = c; c = b; b = a; a = t1.wrapping_add(t2);
        }
        for (hi, v) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *hi = hi.wrapping_add(v);
        }
    }
    h.iter().map(|x| format!("{:08x}", x)).collect()
}

/// Normalise text before hashing so whitespace/case-only edits dedupe.
pub fn normalize_text(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

pub fn content_hash(text: &str) -> String {
    sha256_hex(normalize_text(text).as_bytes())
}

// ---- SimHash near-duplicate detection ----
fn fnv1a64(s: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// 64-bit SimHash over word 3-shingles (falls back to words when short).
pub fn simhash(text: &str) -> u64 {
    let words: Vec<String> = normalize_text(text)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| w.to_string())
        .collect();
    if words.is_empty() { return 0; }
    let shingles: Vec<String> = if words.len() >= 3 {
        words.windows(3).map(|w| w.join(" ")).collect()
    } else { words };
    let mut v = [0i64; 64];
    for shingle in &shingles {
        let h = fnv1a64(shingle);
        for (i, slot) in v.iter_mut().enumerate() {
            if (h >> i) & 1 == 1 { *slot += 1; } else { *slot -= 1; }
        }
    }
    let mut out = 0u64;
    for (i, slot) in v.iter().enumerate() {
        if *slot > 0 { out |= 1 << i; }
    }
    out
}

pub fn hamming(a: u64, b: u64) -> u32 { (a ^ b).count_ones() }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DedupedItem<T> {
    pub item: T,
    pub content_hash: String,
    pub simhash: u64,
}

/// Keep first occurrence of each exact hash; also drop items whose SimHash
/// is within `near_threshold` bits of a kept item (0 = exact only).
/// Returns (kept, dropped_count).
pub fn dedupe<T, F: Fn(&T) -> &str>(items: Vec<T>, text_of: F, near_threshold: u32)
    -> (Vec<DedupedItem<T>>, usize)
{
    let mut seen_hashes: HashMap<String, ()> = HashMap::new();
    let mut kept: Vec<DedupedItem<T>> = Vec::new();
    let mut dropped = 0;
    for item in items {
        let text = text_of(&item);
        let hash = content_hash(text);
        if seen_hashes.contains_key(&hash) { dropped += 1; continue; }
        let sh = simhash(text);
        // Wordless texts (punctuation only) all hash to simhash 0;
        // in near mode they are duplicates of each other, not
        // distinct pages that each survive.
        if near_threshold > 0
            && kept.iter().any(|k| {
                if sh == 0 || k.simhash == 0 {
                    sh == 0 && k.simhash == 0
                } else {
                    hamming(k.simhash, sh) <= near_threshold
                }
            })
        {
            dropped += 1;
            continue;
        }
        seen_hashes.insert(hash.clone(), ());
        kept.push(DedupedItem { item, content_hash: hash, simhash: sh });
    }
    (kept, dropped)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sha256_known_vectors() {
        assert_eq!(sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
    #[test]
    fn exact_and_near_dedupe() {
        let base = "the quick brown fox jumps over the lazy dog near the river bank today";
        let near = "the quick brown fox jumps over the lazy dog near the river bank tomorrow";
        let other = "quantum computers use qubits and superposition to solve certain problems faster";
        let (kept, dropped) = dedupe(
            vec![base.to_string(), base.to_uppercase(), near.to_string(), other.to_string()],
            |s: &String| s.as_str(), 8);
        assert_eq!(dropped, 2, "kept={:?}", kept.iter().map(|k| &k.item).collect::<Vec<_>>());
        assert_eq!(kept.len(), 2);
        assert!(hamming(simhash(base), simhash(other)) > 8);
    }
}
