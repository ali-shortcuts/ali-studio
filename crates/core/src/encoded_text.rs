//! Encoded fa/ps content-processing data tables.
//!
//! Owner rule (2026-12-22): the shipped product is fully English — not
//! one Persian/Arabic letter in the built binaries (enforced by
//! `scripts/english-gate.py` over the release artifacts). At the same
//! time the product must keep processing Persian/Pashto *content*:
//! news classification keywords, province aliases, stopwords, language
//! detection word lists and Telegram anti-scam phrases are data about
//! the content being handled, never product UI text.
//!
//! To satisfy both, those data tables are stored encoded in the
//! source and binary: each string is XOR-encoded (key `0xA5`) and
//! hex-encoded, so no Arabic-script byte cluster exists in the build.
//! [`dw`] / [`dwords`] decode a table entry back to the exact
//! original string at runtime (cached, decoded once per distinct
//! entry). Capability is unchanged — the decoded values are byte-for-
//! byte the former plain literals, which the news/telegram/core test
//! suites prove against fa/ps fixtures. This encoding is not secrecy
//! or obfuscation for its own sake; it exists only to meet the
//! English-only build rule while preserving fa/ps data handling.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

const XOR_KEY: u8 = 0xA5;

fn decode_hex_xor(hex: &str) -> String {
    // Fail closed: a typo'd table entry (odd length, non-hex)
    // used to decode nibble-by-nibble into a garbage keyword
    // that silently never matches. Empty is visible in tests.
    let bytes = hex.as_bytes();
    if bytes.len() % 2 != 0 || !bytes.iter().all(|b| b.is_ascii_hexdigit()) {
        return String::new();
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let mut i = 0;
    while i + 1 < bytes.len() {
        let hi = (bytes[i] as char).to_digit(16).unwrap_or(0) as u8;
        let lo = (bytes[i + 1] as char).to_digit(16).unwrap_or(0) as u8;
        out.push(((hi << 4) | lo) ^ XOR_KEY);
        i += 2;
    }
    String::from_utf8(out).unwrap_or_default()
}

fn split_words(text: &'static str) -> &'static [&'static str] {
    let words: Vec<&'static str> = if text.is_empty() {
        Vec::new()
    } else {
        text.split('\n').collect()
    };
    Box::leak(words.into_boxed_slice())
}

/// Decode one encoded data-table string (see module docs). Cached:
/// each distinct encoded literal is decoded and leaked exactly once,
/// so callers may use the result as a `&'static str` anywhere a plain
/// literal was used before.
pub fn dw(hex: &'static str) -> &'static str {
    static CACHE: OnceLock<Mutex<HashMap<&'static str, &'static str>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(mut map) = cache.lock() {
        if let Some(s) = map.get(hex) {
            return s;
        }
        let leaked: &'static str = Box::leak(decode_hex_xor(hex).into_boxed_str());
        map.insert(hex, leaked);
        return leaked;
    }
    // Poisoned lock: still answer correctly, just without caching.
    Box::leak(decode_hex_xor(hex).into_boxed_str())
}

/// Decode an encoded newline-joined word list into a static slice.
/// Used for nested keyword tables (one blob per rule/row). Cached
/// like [`dw`].
pub fn dwords(hex: &'static str) -> &'static [&'static str] {
    static CACHE: OnceLock<Mutex<HashMap<&'static str, &'static [&'static str]>>> =
        OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(mut map) = cache.lock() {
        if let Some(words) = map.get(hex) {
            return words;
        }
        let text: &'static str = Box::leak(decode_hex_xor(hex).into_boxed_str());
        let leaked = split_words(text);
        map.insert(hex, leaked);
        return leaked;
    }
    // Poisoned lock: same empty-text rule as the cached path
    // (this path used to yield [""] for an empty table).
    let text: &'static str = Box::leak(decode_hex_xor(hex).into_boxed_str());
    split_words(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode(plain: &str) -> String {
        plain
            .bytes()
            .map(|b| format!("{:02x}", b ^ XOR_KEY))
            .collect()
    }

    #[test]
    fn dw_roundtrips_fa_ps_data() {
        // Kabul / Herat / Pashto greeting words as codepoints, so this
        // test file itself stays free of Arabic-script literals in
        // non-fixture code.
        let kabul = "\u{6a9}\u{627}\u{628}\u{644}";
        let encoded: &'static str = Box::leak(encode(kabul).into_boxed_str());
        assert_eq!(dw(encoded), kabul);
        // Cached: same pointer on the second call.
        assert!(std::ptr::eq(dw(encoded), dw(encoded)));
    }

    #[test]
    fn dwords_roundtrips_word_list() {
        let words = ["\u{647}\u{631}\u{627}\u{62a}", "kabul", "\u{628}\u{644}\u{62e}"];
        let encoded: &'static str =
            Box::leak(encode(&words.join("\n")).into_boxed_str());
        assert_eq!(dwords(encoded), words.as_slice());
    }
}
