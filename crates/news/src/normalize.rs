//! Canonicalization parity with afghanistan-news
//! `backend/internal/feed/normalize` (§34, §157, §158, §161): URL
//! canonical form, title normalization/fingerprint, content hash,
//! language detection, and feed date parsing. Pure functions, no I/O,
//! no new dependencies (SHA-256 is implemented here so fingerprints
//! match the Go backend's hex digests).

// ---------------------------------------------------------------------------
// SHA-256 (FIPS 180-4), enough for fingerprints and stable IDs.
// ---------------------------------------------------------------------------

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

pub fn sha256_hex(data: &[u8]) -> String {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[4 * i], chunk[4 * i + 1], chunk[4 * i + 2], chunk[4 * i + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(SHA256_K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g; g = f; f = e; e = d.wrapping_add(t1);
            d = c; c = b; b = a; a = t1.wrapping_add(t2);
        }
        for (slot, v) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(v);
        }
    }
    h.iter().map(|v| format!("{v:08x}")).collect()
}

/// Stable opaque ID like the Go store's `StableID(prefix, key)`:
/// `art_<first 16 hex of sha256(key)>`.
pub fn stable_id(prefix: &str, key: &str) -> String {
    format!("{prefix}_{}", &sha256_hex(key.as_bytes())[..16])
}

// ---------------------------------------------------------------------------
// URL canonicalization (§158)
// ---------------------------------------------------------------------------

const TRACKING_PARAMS: &[&str] = &[
    "utm_source", "utm_medium", "utm_campaign", "utm_content", "utm_term",
    "utm_id", "utm_name", "utm_reader", "fbclid", "gclid", "gclsrc", "dclid",
    "msclkid", "mc_cid", "mc_eid", "igshid", "yclid", "_ga", "ref", "ref_src",
    "spm", "s_kwcid",
];

/// Split an absolute http(s) URL into (scheme, host, port, path, query).
/// Host is lowercased, brackets kept for IPv6 literals.
pub fn split_url(raw: &str) -> Result<(String, String, Option<u16>, String, String), String> {
    let raw = raw.trim();
    // Controls/space/backslash have no place in a URL we put on the
    // wire: CRLF is request-header injection, backslash is a
    // host-confusion separator in some parsers.
    if raw.chars().any(|c| c.is_control() || c == ' ' || c == '\\') {
        return Err(format!("invalid characters in url {raw:?}"));
    }
    let (scheme, rest) = raw
        .split_once("://")
        .ok_or_else(|| format!("missing scheme: {raw}"))?;
    let scheme = scheme.to_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(format!("unsupported scheme {scheme:?}"));
    }
    let rest = rest.split('#').next().unwrap_or(rest);
    let (authority, tail) = match rest.find(|c| c == '/' || c == '?') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    // Drop any userinfo; feed URLs must not carry credentials.
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    let (host, port) = if authority.starts_with('[') {
        // IPv6 literal [::1]:8080. Wave 12: junk after the bracket
        // ("[::1]evil", "[::1]:abc") previously parsed as a clean
        // host with no port; it is a bad authority, refuse it.
        let Some(end) = authority.find(']') else {
            return Err(format!("bad host in {raw}"));
        };
        let host = &authority[..=end];
        let rest = &authority[end + 1..];
        let port = if rest.is_empty() {
            None
        } else if let Some(p) = rest.strip_prefix(':') {
            Some(
                p.parse::<u16>()
                    .map_err(|_| format!("bad port in {raw}"))?,
            )
        } else {
            return Err(format!("bad host in {raw}"));
        };
        (host.to_lowercase(), port)
    } else if let Some((h, p)) = authority.rsplit_once(':') {
        match p.parse::<u16>() {
            Ok(port) => (h.to_lowercase(), Some(port)),
            Err(_) => return Err(format!("bad port in {raw}")),
        }
    } else {
        (authority.to_lowercase(), None)
    };
    if host.is_empty() || host.contains("..") || host.starts_with('.') {
        return Err(format!("missing host: {raw}"));
    }
    // Wave 12: a reg-name host is letters/digits/hyphen/dot (plus
    // Unicode IDN labels, kept as-is). Percent-encoded hosts and
    // authority punctuation ("exam!ple.com", "%65xample.com") are
    // parser-confusion shapes, never a publisher host.
    if !host.starts_with('[')
        && host.chars().any(|c| {
            !(c.is_alphanumeric() || matches!(c, '-' | '.' | '_'))
        })
    {
        return Err(format!("bad host in {raw}"));
    }
    if port == Some(0) {
        return Err(format!("bad port in {raw}"));
    }
    let (path, query) = match tail.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (tail.to_string(), String::new()),
    };
    Ok((scheme, host, port, path, query))
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Canonicalize a publisher URL for identity comparison, returning
/// `(normalized, canonical)` exactly as the Go backend defines them:
/// canonical always uses https, drops `www.`, default ports, fragments
/// and tracking parameters, sorts the remaining query; normalized also
/// drops the query unless the path looks like `/story` or `/article`.
pub fn canonicalize_url(raw: &str) -> Result<(String, String), String> {
    // Google News redirect wrappers carry the real URL in ?url=.
    // Wave 12: unwrap iteratively with a hard depth cap and an
    // exact host match — before, any host merely containing
    // "news.google.com" unwrapped, and nested wrappers recursed
    // without bound (a crafted feed link could stack-overflow).
    let mut current = raw.trim().to_string();
    for _ in 0..3 {
        let Ok((_, host, _, _, query)) = split_url(&current) else {
            break;
        };
        let host = host.trim_end_matches('.');
        if host != "news.google.com" && !host.ends_with(".news.google.com") {
            break;
        }
        let Some(real) = query.split('&').find_map(|pair| {
            pair.strip_prefix("url=").map(percent_decode)
        }) else {
            break;
        };
        if split_url(&real).is_err() {
            break;
        }
        current = real;
    }
    let raw = current.trim();
    if raw.is_empty() {
        return Err("empty url".into());
    }
    let (scheme, host, port, path, query) = split_url(raw)?;

    let host = host.trim_end_matches('.');
    let host = host.strip_prefix("www.").unwrap_or(host).to_string();
    let port = match (scheme.as_str(), port) {
        ("http", Some(80)) | ("https", Some(443)) => None,
        (_, p) => p,
    };
    let authority = match port {
        Some(p) => format!("{host}:{p}"),
        None => host,
    };

    // Dot-segment resolution + duplicate-slash collapse, so
    // /news/../story/1 and /story/1 are one identity.
    let mut segments: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        // Percent-encoded dot segments (%2e, %2e%2e, .%2e) are dot
        // segments too (RFC 3986): before wave 12 they survived
        // resolution and normalize_percent then decoded them into
        // a literal "/../" identity that dedup could not match.
        let decoded_dots = segment.replace("%2e", ".").replace("%2E", ".");
        match decoded_dots.as_str() {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            _ => segments.push(segment),
        }
    }
    let mut clean_path = format!("/{}", segments.join("/"));
    clean_path = normalize_percent(&clean_path);
    if clean_path.len() > 1 {
        clean_path = clean_path.trim_end_matches('/').to_string();
    }
    if clean_path.is_empty() {
        clean_path = "/".into();
    }

    let mut pairs: Vec<(String, String)> = query
        .split('&')
        .filter(|p| !p.is_empty())
        .filter_map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            // Tracking keys arrive percent-encoded too (utm_%73ource).
            let decoded_key = percent_decode(k).to_lowercase();
            if TRACKING_PARAMS.contains(&decoded_key.as_str()) {
                None
            } else {
                Some((k.to_string(), v.to_string()))
            }
        })
        .collect();
    pairs.sort();
    let query = pairs
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&");

    let canonical = if query.is_empty() {
        format!("https://{authority}{clean_path}")
    } else {
        format!("https://{authority}{clean_path}?{query}")
    };
    let normalized = if query.is_empty()
        || !(clean_path.contains("/story") || clean_path.contains("/article"))
    {
        format!("https://{authority}{clean_path}")
    } else {
        canonical.clone()
    };
    Ok((normalized, canonical))
}

/// Percent-encoding normalization: decode unreserved characters,
/// uppercase the hex of everything else (%2f == %2F, %7e == ~).
fn normalize_percent(path: &str) -> String {
    let bytes = path.as_bytes();
    let mut out = String::with_capacity(path.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&path[i + 1..i + 3], 16) {
                let c = v as char;
                if c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | '~') {
                    out.push(c);
                } else {
                    out.push_str(&format!("%{v:02X}"));
                }
                i += 3;
                continue;
            }
        }
        // Copy one UTF-8 char verbatim.
        let ch_len = path[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        out.push_str(&path[i..i + ch_len]);
        i += ch_len;
    }
    out
}

/// Resolve a possibly-relative reference against a base URL
/// (RFC 3986 basics): absolute, protocol-relative, root-relative,
/// and path-relative with dot segments. Returns the reference
/// unchanged when the base is not an http(s) URL (feed `source`
/// is sometimes just a display name).
pub fn resolve_url(base: &str, reference: &str) -> String {
    let reference = reference.trim();
    if reference.is_empty() {
        return reference.to_string();
    }
    if reference.contains("://") {
        // Only http(s) absolutes pass through; a javascript:/data:
        // reference from a feed must never become a stored link.
        let lower = reference.to_ascii_lowercase();
        if lower.starts_with("http://") || lower.starts_with("https://") {
            return reference.to_string();
        }
        return String::new();
    }
    // Scheme-without-slashes ("javascript:alert(1)") and backslash
    // host confusion ("\\\\evil.example") are not relative paths.
    if reference.contains('\\') {
        return String::new();
    }
    if let Some(colon) = reference.find(':') {
        let before = &reference[..colon];
        if !before.is_empty()
            && before
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
            && before.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        {
            return String::new();
        }
    }
    let Ok((scheme, host, port, path, _query)) = split_url(base) else {
        return reference.to_string();
    };
    let authority = match port {
        Some(p) => format!("{host}:{p}"),
        None => host,
    };
    if let Some(rest) = reference.strip_prefix("//") {
        return format!("{scheme}://{rest}");
    }
    if reference.starts_with('/') {
        return format!("{scheme}://{authority}{reference}");
    }
    if reference.starts_with('?') || reference.starts_with('#') {
        let clean = if path.is_empty() { "/".to_string() } else { path };
        return format!("{scheme}://{authority}{clean}{reference}");
    }
    let dir = match path.rfind('/') {
        Some(i) => &path[..=i],
        None => "/",
    };
    // Resolve dot segments in dir + reference path (query preserved).
    let (ref_path, ref_tail) = match reference.find(['?', '#']) {
        Some(i) => (&reference[..i], &reference[i..]),
        None => (reference, ""),
    };
    let joined = format!("{dir}{ref_path}");
    let mut segments: Vec<&str> = Vec::new();
    for segment in joined.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(other),
        }
    }
    format!("{scheme}://{authority}/{}{ref_tail}", segments.join("/"))
}

// ---------------------------------------------------------------------------
// Title normalization / fingerprints (§34)
// ---------------------------------------------------------------------------

fn title_prefixes() -> &'static [&'static str] {
    static TABLE: std::sync::OnceLock<Vec<&'static str>> =
        std::sync::OnceLock::new();
    TABLE.get_or_init(|| vec![
    "breaking", "urgent", "exclusive", "video", "photo", "photos", "live",
    "update", "watch", unified_core::encoded_text::dw("7d1c7d027d097c21"), unified_core::encoded_text::dw("7c247c2d7d147e29"), unified_core::encoded_text::dw("7d0d7e297f367c237e29"), unified_core::encoded_text::dw("7d0f7d027d177c22"), unified_core::encoded_text::dw("7c2d7d147d177d11"), unified_core::encoded_text::dw("7f0a7d177d027d147d11"),
    ])
}

/// Fingerprint source for dedup/clustering: presentation prefixes,
/// punctuation, ZWNJ and case removed; Persian/Arabic script preserved.
pub fn normalized_title(title: &str) -> String {
    let mut s = title.trim().to_string();
    loop {
        let lower = s.to_lowercase();
        let mut stripped = false;
        for prefix in title_prefixes() {
            if let Some(rest) = lower.strip_prefix(prefix) {
                let rest = rest.trim_start();
                if let Some(after) = rest.strip_prefix([':', '-', '–', '—']) {
                    // Re-slice the original by char count of the consumed part.
                    let consumed = s.chars().count() - after.chars().count();
                    s = s.chars().skip(consumed).collect::<String>().trim().to_string();
                    stripped = true;
                    break;
                }
            }
        }
        if !stripped {
            break;
        }
    }
    let cleaned: String = fold_script(&s)
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c
            } else {
                ' '
            }
        })
        .collect();
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}


/// Fold Arabic-script spelling variants so the same fa/ps story written
/// with Arabic/Persian letter variants, tatweel, harakat or ZWNJ
/// fingerprints, clusters and searches identically. Pashto-specific
/// Pashto-specific letters are preserved: they carry language signal.
pub fn fold_script(text: &str) -> String {
    text.chars()
        .filter_map(|c| match c {
            '\u{0640}' | '\u{200c}' | '\u{200d}' => None, // tatweel, ZWNJ/ZWJ
            '\u{064b}'..='\u{0655}' | '\u{0670}' | '\u{0674}' => None,
            '\u{06d6}'..='\u{06dc}' | '\u{06df}'..='\u{06e4}' | '\u{06e7}' | '\u{06e8}' => None,
            '\u{64a}' | '\u{649}' | '\u{626}' | '\u{06d0}' => Some('\u{6cc}'), // incl. Pashto yeh
            '\u{643}' => Some('\u{6a9}'),
            '\u{629}' | '\u{6c0}' | '\u{6d5}' => Some('\u{647}'),
            '\u{624}' => Some('\u{648}'),
            '\u{6be}' | '\u{6c1}' => Some('\u{647}'), // heh doachashmee / goal heh
            '\u{623}' | '\u{625}' | '\u{622}' | '\u{0671}' => Some('\u{627}'),
            // Eastern Arabic (fa/ps) and Arabic-Indic numerals fold to
            // ASCII so fa/ps digit counts match Latin digit counts.
            '\u{06f0}'..='\u{06f9}' => char::from_digit(c as u32 - 0x06f0, 10),
            '\u{0660}'..='\u{0669}' => char::from_digit(c as u32 - 0x0660, 10),
            _ => Some(c),
        })
        .collect()
}

/// Search folding: like [`fold_script`] but ZWNJ/ZWJ become a word
/// boundary instead of vanishing, so ZWNJ and space spellings of a
/// word tokenize the same (the store also matches joined forms).
pub fn search_fold(text: &str) -> String {
    let spaced: String = text
        .chars()
        .map(|c| if c == '\u{200c}' || c == '\u{200d}' { ' ' } else { c })
        .collect();
    fold_script(&spaced).to_lowercase()
}

fn search_stopwords() -> &'static [&'static str] {
    static TABLE: std::sync::OnceLock<Vec<&'static str>> =
        std::sync::OnceLock::new();
    TABLE.get_or_init(|| vec![
    // fa
    unified_core::encoded_text::dw("7d0a7d14"), unified_core::encoded_text::dw("7d0d7c22"), unified_core::encoded_text::dw("7d027d17"), unified_core::encoded_text::dw("7f0c7c22"), unified_core::encoded_text::dw("7d147d02"), unified_core::encoded_text::dw("7d0d7d02"), unified_core::encoded_text::dw("7d0d7d147d027e29"), unified_core::encoded_text::dw("7d027e297c23"), unified_core::encoded_text::dw("7d077c23"), unified_core::encoded_text::dw("7d027d167d0f"), unified_core::encoded_text::dw("7d117d0a"), unified_core::encoded_text::dw("7c2d"),
    unified_core::encoded_text::dw("7c237e297d17"), unified_core::encoded_text::dw("7c227c20"), unified_core::encoded_text::dw("7d0f7d02"), unified_core::encoded_text::dw("7d0d7d14"), unified_core::encoded_text::dw("7d0d7e29"), unified_core::encoded_text::dw("7c227d14"), unified_core::encoded_text::dw("7f237c22"),
    // ps (folded forms)
    unified_core::encoded_text::dw("7c1b7c22"), unified_core::encoded_text::dw("7f0c7e29"), unified_core::encoded_text::dw("7d0a"), unified_core::encoded_text::dw("7d027c2d"), unified_core::encoded_text::dw("7f237e29"), unified_core::encoded_text::dw("7d0a7e29"), unified_core::encoded_text::dw("7d0a7c22"), unified_core::encoded_text::dw("7d0f7c22"), unified_core::encoded_text::dw("7d167d147c22"), unified_core::encoded_text::dw("7f207d0b7c22"), unified_core::encoded_text::dw("7c217c1b7d027d147c22"),
    // en
    "the", "a", "an", "in", "on", "of", "to", "and", "for", "at", "by",
    ])
}

/// Spelling/place-name alternatives accepted for one search token
/// (Dari/Pashto variants a fold must not merge globally).
pub fn search_alternatives(token: &str) -> Vec<String> {
    let pairs: &[(&str, &str)] = &[
        (unified_core::encoded_text::dw("7c277c237d0a7c227d027d14"), unified_core::encoded_text::dw("7f0c7c237d0a7c227d027d14")),
        (unified_core::encoded_text::dw("7f0c7d027d0d7c21"), "kabul"),
        (unified_core::encoded_text::dw("7c227d147d027d0f"), "herat"),
        (unified_core::encoded_text::dw("7f0c7d147f0c7d0f"), unified_core::encoded_text::dw("7f0c7d147f0c7c19")),
        (unified_core::encoded_text::dw("7d027c247d1f7d027c237d167d0f7d027c23"), "afghanistan"),
        (unified_core::encoded_text::dw("7d167e297c217d027d0d"), "flood"),
        (unified_core::encoded_text::dw("7d167e297c217d027d0d"), "floods"),
        (unified_core::encoded_text::dw("7d177c217d177c217c22"), "earthquake"),
        (unified_core::encoded_text::dw("7d027c237c247d097d027d14"), "explosion"),
        (unified_core::encoded_text::dw("7d0a7d027c217d14"), "dollar"),
        (unified_core::encoded_text::dw("7f2c7d027c217d14"), "dollar"),
        (unified_core::encoded_text::dw("7d097c217d027c214725297d077d0d7d027d0a"), "jalalabad"),
        (unified_core::encoded_text::dw("7c207d177d027d14"), "mazar"),
        (unified_core::encoded_text::dw("7c277c237d0a7c2d7d17"), "kunduz"),
        (unified_core::encoded_text::dw("7d1f7d177c237e29"), "ghazni"),
        (unified_core::encoded_text::dw("7d0b7c2d7d167d0f"), "khost"),
        (unified_core::encoded_text::dw("7c277c237d0a7c227d027d14"), "kandahar"),
        (unified_core::encoded_text::dw("7f0c7c237d0a7c227d027d14"), "kandahar"),
        (unified_core::encoded_text::dw("7f0c7d147f0c7d0f"), "cricket"),
        (unified_core::encoded_text::dw("7f0c7d147f0c7c19"), "cricket"),
        (unified_core::encoded_text::dw("7d027c237d0f7d0b7d027d0d7d027d0f"), "election"),
        (unified_core::encoded_text::dw("7c197d027f0c7c237e35"), "election"),
    ];
    let mut out = vec![token.to_string()];
    for (a, b) in pairs {
        if token == *a && !out.iter().any(|x| x == b) {
            out.push(b.to_string());
        }
        if token == *b && !out.iter().any(|x| x == a) {
            out.push(a.to_string());
        }
    }
    // Light English stemming (wave 16): a query in one inflection
    // ("flooding", "elections", "cities") must find the others.
    // Stems are added as alternatives; the word-boundary matcher
    // still prevents mid-word substring hits.
    if token.len() >= 5 && token.chars().all(|c| c.is_ascii_alphabetic()) {
        let mut stems: Vec<String> = Vec::new();
        if let Some(base) = token.strip_suffix("ies") {
            stems.push(format!("{base}y"));
        }
        for suffix in ["ing", "ed"] {
            if let Some(base) = token.strip_suffix(suffix) {
                if base.len() >= 3 {
                    stems.push(base.to_string());
                    stems.push(format!("{base}e"));
                    // Undouble a final consonant: "stopped" -> "stop".
                    let bytes = base.as_bytes();
                    if bytes.len() >= 2 && bytes[bytes.len() - 1] == bytes[bytes.len() - 2] {
                        stems.push(base[..base.len() - 1].to_string());
                    }
                }
            }
        }
        if let Some(base) = token.strip_suffix("es") {
            if base.len() >= 3 {
                stems.push(base.to_string());
            }
        }
        if let Some(base) = token.strip_suffix('s') {
            if base.len() >= 3 && !base.ends_with('s') {
                stems.push(base.to_string());
            }
        }
        for stem in stems {
            if stem.len() >= 3 && !out.contains(&stem) {
                out.push(stem);
            }
        }
    }
    out
}

/// Search tokens: folded, lowercased, punctuation-split, deduplicated
/// in first-seen order. Used for token-AND search and relevance rank.
pub fn search_tokens(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for tok in search_fold(text)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
    {
        if !out.iter().any(|t| t == tok) {
            out.push(tok.to_string());
        }
    }
    // Drop fa/ps/en stopwords (a fa headline with a stopword must match one
    // without it) unless the whole query is stopwords.
    let kept: Vec<String> = out
        .iter()
        .filter(|t| !search_stopwords().contains(&t.as_str()))
        .cloned()
        .collect();
    if kept.is_empty() { out } else { kept }
}

/// Parsed search query: AND tokens, exact `"quoted phrases"`, and
/// `-excluded` tokens. Bounded (16 tokens, 4 phrases, 8 exclusions)
/// so a hostile query cannot make matching quadratic.
///
/// Wave 16 operators (all optional, combinable with tokens):
/// `~token` typo-tolerant (edit distance 1), `+token` required
/// (same as a bare token), `source:name`, `lang:fa|ps|en`,
/// `category:id`, `province:id`, `after:YYYY-MM-DD`,
/// `before:YYYY-MM-DD` (discovery time), `has:image`,
/// `has:fulltext`, `is:breaking`, `is:featured`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchQuery {
    pub tokens: Vec<String>,
    pub phrases: Vec<String>,
    pub excluded: Vec<String>,
    pub fuzzy: Vec<String>,
    pub source: Option<String>,
    pub language: Option<String>,
    pub category: Option<String>,
    pub province: Option<String>,
    pub after_ms: Option<i64>,
    pub before_ms: Option<i64>,
    pub has_image: bool,
    pub has_full_text: bool,
    pub breaking_only: bool,
    pub featured_only: bool,
}

impl SearchQuery {
    /// True when the query carries no constraint at all.
    pub fn is_empty(&self) -> bool {
        self.tokens.is_empty()
            && self.phrases.is_empty()
            && self.excluded.is_empty()
            && self.fuzzy.is_empty()
            && self.source.is_none()
            && self.language.is_none()
            && self.category.is_none()
            && self.province.is_none()
            && self.after_ms.is_none()
            && self.before_ms.is_none()
            && !self.has_image
            && !self.has_full_text
            && !self.breaking_only
            && !self.featured_only
    }
}

/// `after:`/`before:` operator date (`YYYY-MM-DD`, UTC midnight).
/// Unlike publisher dates this is not plausibility-clamped: a
/// future operator date is a legitimate (empty) search bound.
fn parse_operator_date(value: &str) -> Option<i64> {
    let mut parts = value.split('-');
    let y: i64 = parts.next()?.parse().ok()?;
    let mo: u32 = parts.next()?.parse().ok()?;
    let d: u32 = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    to_ms(y, mo, d, 0, 0, 0, 0)
}

pub fn parse_search_query(raw: &str) -> SearchQuery {
    let mut query = SearchQuery::default();
    let mut rest = raw;
    // Extract quoted phrases first (straight or curly quotes).
    let mut unquoted = String::new();
    loop {
        let Some(open) = rest.find(['"', '\u{201c}']) else {
            unquoted.push_str(rest);
            break;
        };
        unquoted.push_str(&rest[..open]);
        let after = &rest[open + rest[open..].chars().next().unwrap().len_utf8()..];
        let Some(close) = after.find(['"', '\u{201d}']) else {
            unquoted.push_str(after);
            break;
        };
        let phrase = search_fold(after[..close].trim());
        if phrase.chars().count() >= 2 && query.phrases.len() < 4 {
            // Phrase words also count as AND tokens for scoring.
            query.tokens.extend(search_tokens(&phrase));
            query.phrases.push(phrase);
        }
        rest = &after[close + after[close..].chars().next().unwrap().len_utf8()..];
    }
    // Stopword dropping must see the whole query at once (a lone
    // stopword word would otherwise survive as a required token).
    let mut positive: Vec<&str> = Vec::new();
    let mut negative: Vec<&str> = Vec::new();
    for word in unquoted.split_whitespace() {
        // Field operators (wave 16): key:value with a known key.
        // An unknown key stays a plain token, never silently eaten.
        if let Some((key, value)) = word.split_once(':') {
            let value = value.trim();
            let handled = !value.is_empty() && match key.to_ascii_lowercase().as_str() {
                "source" => {
                    query.source = Some(search_fold(value));
                    true
                }
                "lang" | "language" => match normalize_language_tag(value) {
                    // lang:dari / lang:en-US mean fa / en; an
                    // unknown tag stays a plain token instead of
                    // silently matching nothing.
                    Some(lang) => {
                        query.language = Some(lang.to_string());
                        true
                    }
                    None => false,
                },
                "category" | "cat" => {
                    // Public aliases: category:tenders is the
                    // stored tender category, category:job is jobs.
                    query.category = Some(match value.to_ascii_lowercase().as_str() {
                        "tenders" => "tender".to_string(),
                        "job" => "jobs".to_string(),
                        other => other.to_string(),
                    });
                    true
                }
                "province" => {
                    query.province = Some(value.to_ascii_lowercase());
                    true
                }
                "after" => {
                    query.after_ms = parse_operator_date(value);
                    query.after_ms.is_some()
                }
                "before" => {
                    query.before_ms = parse_operator_date(value);
                    query.before_ms.is_some()
                }
                "has" => match value.to_ascii_lowercase().as_str() {
                    "image" => { query.has_image = true; true }
                    "fulltext" | "full-text" | "text" => {
                        query.has_full_text = true;
                        true
                    }
                    _ => false,
                },
                "is" => match value.to_ascii_lowercase().as_str() {
                    "breaking" => { query.breaking_only = true; true }
                    "featured" => { query.featured_only = true; true }
                    _ => false,
                },
                _ => false,
            };
            if handled {
                continue;
            }
        }
        if let Some(excluded) = word.strip_prefix('-') {
            if excluded.chars().count() >= 2 {
                negative.push(excluded);
            }
        } else if let Some(fuzzy) = word.strip_prefix('~') {
            // Typo-tolerant token: folded, bounded, min length so
            // edit-distance-1 stays meaningful.
            for tok in search_tokens(fuzzy) {
                if tok.chars().count() >= 4 && query.fuzzy.len() < 8
                    && !query.fuzzy.contains(&tok)
                {
                    query.fuzzy.push(tok);
                }
            }
        } else if let Some(required) = word.strip_prefix('+') {
            positive.push(required);
        } else {
            positive.push(word);
        }
    }
    query.tokens.extend(search_tokens(&positive.join(" ")));
    query.excluded.extend(
        search_tokens(&negative.join(" "))
            .into_iter()
            .filter(|t| !search_stopwords().contains(&t.as_str())),
    );
    query.tokens.dedup();
    // A token cannot be both required and excluded; exclusion wins.
    query.tokens.retain(|t| !query.excluded.contains(t));
    query.tokens.truncate(16);
    query.excluded.truncate(8);
    query
}

/// True when `a` and `b` are within one insertion, deletion or
/// substitution (wave 16 `~token` typo-tolerant search). Char-based
/// so fa/ps tokens compare by letter, not byte.
pub fn within_one_edit(a: &str, b: &str) -> bool {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.len().abs_diff(b.len()) > 1 {
        return false;
    }
    if a.len() == b.len() {
        return a.iter().zip(b.iter()).filter(|(x, y)| x != y).count() <= 1;
    }
    let (short, long) = if a.len() < b.len() { (&a, &b) } else { (&b, &a) };
    let mut i = 0;
    let mut j = 0;
    let mut skipped = false;
    while i < short.len() && j < long.len() {
        if short[i] == long[j] {
            i += 1;
            j += 1;
        } else if !skipped {
            skipped = true;
            j += 1;
        } else {
            return false;
        }
    }
    true
}

/// Title similarity for best-match clustering: (shared, containment of
/// the smaller title, Jaccard). Inputs are `normalized_title` output.
pub fn title_similarity(a_normalized: &str, b_normalized: &str) -> (usize, f64, f64) {
    use std::collections::HashSet;
    let a: HashSet<&str> = a_normalized.split_whitespace().collect();
    let b: HashSet<&str> = b_normalized.split_whitespace().collect();
    if a.is_empty() || b.is_empty() {
        return (0, 0.0, 0.0);
    }
    let shared = a.intersection(&b).count();
    let containment = shared as f64 / a.len().min(b.len()) as f64;
    let jaccard = shared as f64 / a.union(&b).count() as f64;
    (shared, containment, jaccard)
}

/// `sha256(normalized_title + "|" + yyyymmdd)` of the publish day (UTC),
/// identical to the Go `TitleFingerprint`.
pub fn title_fingerprint(normalized: &str, published_ms: i64) -> String {
    let (y, m, d, _, _, _) = civil_from_ms(published_ms);
    sha256_hex(format!("{normalized}|{y:04}{m:02}{d:02}").as_bytes())
}

pub fn content_hash(normalized_title: &str, summary: &str) -> String {
    sha256_hex(format!("{}\n{}", normalized_title.trim(), summary.trim()).as_bytes())
}

/// Near-duplicate story gate (Go `topicmatch.go`): token containment
/// >= 0.6 of the smaller title AND >= 4 shared tokens. Inputs must
/// already be [`normalized_title`] output.
pub fn near_duplicate_title(a_normalized: &str, b_normalized: &str) -> bool {
    let (shared, containment, _) = title_similarity(a_normalized, b_normalized);
    shared >= 4 && containment >= 0.6
}

// ---------------------------------------------------------------------------
// Language detection (§161)
// ---------------------------------------------------------------------------

const PASHTO_LETTERS: &[char] = &['\u{681}', '\u{685}', '\u{69a}', '\u{696}', '\u{693}', '\u{67c}', '\u{689}', '\u{6bc}'];
fn pashto_words() -> &'static [&'static str] {
    static TABLE: std::sync::OnceLock<Vec<&'static str>> =
        std::sync::OnceLock::new();
    TABLE.get_or_init(|| vec![
    unified_core::encoded_text::dw("7c1b7c22"), unified_core::encoded_text::dw("7d0a7e29"), unified_core::encoded_text::dw("7d0a7e35"), unified_core::encoded_text::dw("7f207d0b7c22"), unified_core::encoded_text::dw("7c2d7d147d167d147c22"), unified_core::encoded_text::dw("7c217c1b7d027d147c22"), unified_core::encoded_text::dw("7f237e35"), unified_core::encoded_text::dw("7e297e35"), unified_core::encoded_text::dw("7f3f7d027d14"), unified_core::encoded_text::dw("7c237c23"), unified_core::encoded_text::dw("7c2d7c2d"), unified_core::encoded_text::dw("7d117c2d7c2f"),
    unified_core::encoded_text::dw("7d027c2d"), unified_core::encoded_text::dw("7c227c20"), unified_core::encoded_text::dw("7c237c22"), unified_core::encoded_text::dw("7d0d7c22"), unified_core::encoded_text::dw("7c2d7c2f"), unified_core::encoded_text::dw("7f0c7e35"), unified_core::encoded_text::dw("7d167d147c22"), unified_core::encoded_text::dw("7c2d7d147c2d7d167d0f7c22"), unified_core::encoded_text::dw("7c217d0b7c2d7d02"), unified_core::encoded_text::dw("7d0f7c22"), unified_core::encoded_text::dw("7d0a7d1f7c22"), unified_core::encoded_text::dw("7c227d1f7c22"),
    unified_core::encoded_text::dw("7f0c7f367e29"), unified_core::encoded_text::dw("7f0c7f367e35"), unified_core::encoded_text::dw("7d117c2d7e29"), unified_core::encoded_text::dw("7d117c2d7e35"), unified_core::encoded_text::dw("7c217d147c2f"), unified_core::encoded_text::dw("7f0c7c2d7c2f"), unified_core::encoded_text::dw("7c2d7c2d7e297c21"), unified_core::encoded_text::dw("7c1b7d14"), unified_core::encoded_text::dw("7d0d7d027c237d0a7e35"),
    ])
}
/// Strong Dari markers: only consulted to keep a fa feed from being
/// flipped to ps by one shared word above (some exist in Dari too,
/// so a Pashto call needs a Pashto letter or >=2 Pashto-only words).
fn pashto_only_words() -> &'static [&'static str] {
    static TABLE: std::sync::OnceLock<Vec<&'static str>> =
        std::sync::OnceLock::new();
    TABLE.get_or_init(|| vec![
    unified_core::encoded_text::dw("7f207d0b7c22"), unified_core::encoded_text::dw("7c2d7d147d167d147c22"), unified_core::encoded_text::dw("7c217c1b7d027d147c22"), unified_core::encoded_text::dw("7f237e35"), unified_core::encoded_text::dw("7e297e35"), unified_core::encoded_text::dw("7f3f7d027d14"), unified_core::encoded_text::dw("7d0a7e35"), unified_core::encoded_text::dw("7f0c7e35"), unified_core::encoded_text::dw("7c2d7d147c2d7d167d0f7c22"), unified_core::encoded_text::dw("7c217d0b7c2d7d02"),
    unified_core::encoded_text::dw("7d0a7d1f7c22"), unified_core::encoded_text::dw("7f0c7f367e29"), unified_core::encoded_text::dw("7f0c7f367e35"), unified_core::encoded_text::dw("7d117c2d7e29"), unified_core::encoded_text::dw("7d117c2d7e35"), unified_core::encoded_text::dw("7c2d7c2d7e297c21"), unified_core::encoded_text::dw("7d0d7d027c237d0a7e35"),
    ])
}

/// Deterministic script analysis: Pashto letters/words -> `ps`, other
/// Arabic-script text -> `fa`, Latin text -> `en`; the feed-declared
/// language wins over the fa/en guess but not over a Pashto signal.
/// Normalize a user/client language tag to the contract codes
/// `fa` | `ps` | `en`: case and region are ignored (`EN`, `en-US`,
/// `fa_AF`, `prs`, `pus` all map), anything else is `None` so the
/// caller can refuse it instead of silently storing a language no
/// article will ever match.
pub fn normalize_language_tag(raw: &str) -> Option<&'static str> {
    let primary = raw.trim().to_ascii_lowercase();
    let primary = primary.split(['-', '_']).next().unwrap_or("");
    match primary {
        "fa" | "prs" | "per" | "dari" => Some("fa"),
        "ps" | "pus" | "pashto" => Some("ps"),
        "en" | "eng" => Some("en"),
        _ => None,
    }
}

pub fn detect_language(feed_language: &str, title: &str, summary: &str) -> String {
    let text = fold_script(&format!("{title} {summary}"));
    let words: Vec<&str> = text.split_whitespace().collect();
    // Pashto yeh folds to Persian yeh, so compare word lists in
    // folded form too; Pashto letters are checked pre-fold via text
    // (the fold preserves Pashto-specific letters).
    let pashto_letters = text.chars().any(|c| PASHTO_LETTERS.contains(&c));
    let in_list = |list: &[&str], w: &str| list.iter().any(|x| fold_script(x) == w);
    let pashto_only = words.iter().filter(|w| in_list(pashto_only_words(), w)).count();
    let pashto_words = words.iter().filter(|w| in_list(pashto_words(), w)).count();
    if pashto_letters || pashto_only >= 1 && pashto_words >= 2 {
        return "ps".into();
    }
    // Feed tag wins over the fa/en guess, normalized to the contract
    // codes: "fa-AF"/"prs" -> fa, "ps-AF"/"pus" -> ps, "en-US" -> en.
    let feed = feed_language.trim().to_lowercase();
    let primary = feed.split(['-', '_']).next().unwrap_or("");
    match primary {
        "fa" | "prs" | "per" | "dari" => return "fa".into(),
        "ps" | "pus" | "pashto" => return "ps".into(),
        "en" | "eng" => return "en".into(),
        _ => {}
    }
    let arabic = text.chars().filter(|c| ('\u{0600}'..='\u{06ff}').contains(c)).count();
    let latin = text.chars().filter(|c| c.is_ascii_alphabetic()).count();
    if arabic > 0 && arabic >= latin {
        "fa".into()
    } else if latin > 0 {
        "en".into()
    } else {
        "unknown".into()
    }
}

// ---------------------------------------------------------------------------
// Dates (§157): parse feed dates to epoch ms, format RFC 3339 UTC.
// ---------------------------------------------------------------------------

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = ((m + 9) % 12) as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

pub fn civil_from_ms(ms: i64) -> (i64, u32, u32, u32, u32, u32) {
    let secs = ms.div_euclid(1000);
    let days = secs.div_euclid(86400);
    let tod = secs.rem_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    (y, m, d, (tod / 3600) as u32, ((tod % 3600) / 60) as u32, (tod % 60) as u32)
}

pub fn format_rfc3339_ms(ms: i64) -> String {
    let (y, m, d, hh, mm, ss) = civil_from_ms(ms);
    format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z")
}

/// RFC 822 date for RSS `<pubDate>` (wave 12: the feed previously
/// emitted RFC 3339 there, which strict RSS readers reject).
/// Example: `Tue, 22 Dec 2026 06:30:00 GMT`.
pub fn format_rfc822_ms(ms: i64) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct",
        "Nov", "Dec",
    ];
    let (y, m, d, hh, mm, ss) = civil_from_ms(ms);
    // 1970-01-01 was a Thursday; DAYS is indexed from there.
    let days = ms.div_euclid(86_400_000);
    let dow = DAYS[days.rem_euclid(7) as usize];
    let mon = MONTHS[(m.saturating_sub(1) % 12) as usize];
    format!("{dow}, {d:02} {mon} {y:04} {hh:02}:{mm:02}:{ss:02} GMT")
}

fn month_number(name: &str) -> Option<u32> {
    match name.to_lowercase().get(..3)? {
        "jan" => Some(1), "feb" => Some(2), "mar" => Some(3), "apr" => Some(4),
        "may" => Some(5), "jun" => Some(6), "jul" => Some(7), "aug" => Some(8),
        "sep" => Some(9), "oct" => Some(10), "nov" => Some(11), "dec" => Some(12),
        _ => None,
    }
}

fn tz_offset_minutes(tok: &str) -> Option<i64> {
    // RFC 822 comment form "(GMT)" appears in real feeds.
    let tok = tok.trim_matches(|c| c == '(' || c == ')');
    match tok {
        "GMT" | "UTC" | "UT" | "Z" => Some(0),
        "EST" => Some(-300), "EDT" => Some(-240),
        "CST" => Some(-360), "CDT" => Some(-300),
        "MST" => Some(-420), "MDT" => Some(-360),
        "PST" => Some(-480), "PDT" => Some(-420),
        "AFT" => Some(270), "PKT" => Some(300), "IRST" => Some(210),
        "IST" => Some(330), "BST" => Some(60), "CET" => Some(60),
        "CEST" => Some(120), "EET" => Some(120), "MSK" => Some(180),
        "GST" => Some(240), "NPT" => Some(345),
        _ => {
            let bytes = tok.as_bytes();
            // Digit fields must be ASCII digits (also keeps the
            // fixed-offset slices on char boundaries) and hh:mm must
            // be a real offset, not e.g. +04:99 silently shifting.
            let digits = |range: std::ops::Range<usize>| {
                bytes.get(range).is_some_and(|s| s.iter().all(u8::is_ascii_digit))
            };
            if bytes.len() == 5 && (bytes[0] == b'+' || bytes[0] == b'-') && digits(1..5) {
                let hh: i64 = tok[1..3].parse().ok()?;
                let mm: i64 = tok[3..5].parse().ok()?;
                if hh > 14 || mm > 59 {
                    return None;
                }
                let total = hh * 60 + mm;
                Some(if bytes[0] == b'-' { -total } else { total })
            } else if bytes.len() == 3 && (bytes[0] == b'+' || bytes[0] == b'-') && digits(1..3) {
                let hh: i64 = tok[1..3].parse().ok()?;
                if hh > 14 {
                    return None;
                }
                Some(if bytes[0] == b'-' { -hh * 60 } else { hh * 60 })
            } else if bytes.len() == 6
                && (bytes[0] == b'+' || bytes[0] == b'-')
                && bytes[3] == b':'
                && digits(1..3)
                && digits(4..6)
            {
                // +04:30 (RFC 3339 style)
                let sign = if bytes[0] == b'-' { -1 } else { 1 };
                let hh: i64 = tok[1..3].parse().ok()?;
                let mm: i64 = tok[4..6].parse().ok()?;
                if hh > 14 || mm > 59 {
                    return None;
                }
                Some(sign * (hh * 60 + mm))
            } else {
                None
            }
        }
    }
}

fn to_ms(y: i64, mo: u32, d: u32, hh: i64, mi: i64, ss: i64, offset_min: i64) -> Option<i64> {
    // Real calendar validation: 31 Feb must not roll into March, and
    // negative/overflow fields are rejected, not normalized.
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let days_in_month = match mo {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if !(0..=9999).contains(&y)
        || d == 0 || d > days_in_month || !(0..=23).contains(&hh) || !(0..=59).contains(&mi)
        || !(0..=60).contains(&ss) || offset_min.abs() > 14 * 60
    {
        return None;
    }
    let days = days_from_civil(y, mo, d);
    Some(((days * 86400 + hh * 3600 + mi * 60 + ss) - offset_min * 60) * 1000)
}

fn plausible(ms: i64) -> Option<i64> {
    // Go clampFuture: reject pre-1995 and >48h in the future.
    let now = unified_core::now_ms() as i64;
    if ms < 788_918_400_000 || ms > now + 48 * 3600 * 1000 {
        None
    } else {
        Some(ms)
    }
}

/// Parse a publisher date (RFC 3339, RFC 822/1123, `YYYY-MM-DD[ HH:MM[:SS]]`,
/// epoch seconds/millis). `None` when not credibly parseable, so callers
/// keep `discoveredAt` separate (§157).
pub fn parse_date_ms(raw: &str) -> Option<i64> {
    // fa/ps digit dates fold to ASCII before any format matching.
    let folded = fold_script(raw);
    let raw = folded.trim().replace("  ", " ");
    let raw = raw.as_str();
    if raw.is_empty() {
        return None;
    }
    if raw.chars().all(|c| c.is_ascii_digit()) {
        let n: i64 = raw.parse().ok()?;
        return plausible(if n > 1_000_000_000_000 { n } else if n > 1_000_000_000 { n * 1000 } else { return None });
    }
    // ISO / RFC 3339: 2006-01-02[T ]15:04:05[.frac][Z|+04:30]
    // Every fixed-offset field must be ASCII digits before slicing:
    // a multibyte char in a digit slot (untrusted feed date) would
    // otherwise slice inside the char and panic.
    let iso_digits = raw.len() >= 10
        && raw.as_bytes()[..4].iter().all(u8::is_ascii_digit)
        && raw.as_bytes()[5..7].iter().all(u8::is_ascii_digit)
        && raw.as_bytes()[8..10].iter().all(u8::is_ascii_digit);
    if iso_digits
        && (raw.as_bytes()[4] == b'-' || raw.as_bytes()[4] == b'/')
        && (raw.as_bytes()[7] == b'-' || raw.as_bytes()[7] == b'/')
    {
        let y: i64 = raw[0..4].parse().ok()?;
        let mo: u32 = raw[5..7].parse().ok()?;
        let d: u32 = raw[8..10].parse().ok()?;
        let rest = raw[10..].trim_start_matches(['T', ' ']);
        if rest.is_empty() {
            return plausible(to_ms(y, mo, d, 0, 0, 0, 0)?);
        }
        let (time, offset) = if let Some(t) = rest.strip_suffix(['Z', 'z']) {
            (t, 0)
        } else if let Some(i) = rest.rfind(['+', '-']) {
            if i > 0 {
                (&rest[..i], tz_offset_minutes(&rest[i..])?)
            } else {
                (rest, 0)
            }
        } else {
            (rest, 0)
        };
        let time = time.split('.').next().unwrap_or(time);
        let mut parts = time.split(':');
        let hh: i64 = parts.next()?.parse().ok()?;
        let mi: i64 = parts.next().unwrap_or("0").parse().ok()?;
        let ss: i64 = parts.next().unwrap_or("0").parse().ok()?;
        return plausible(to_ms(y, mo, d, hh, mi, ss, offset)?);
    }
    // RFC 822/1123: [Mon, ]02 Jan 2006 15:04[:05] GMT|+0430
    let cleaned = raw.split_once(", ").map(|(_, r)| r).unwrap_or(raw);
    let toks: Vec<&str> = cleaned.split_whitespace().collect();
    if toks.len() >= 4 {
        // 02 Jan 2006 ...
        if let (Ok(d), Some(mo), Ok(y)) = (
            toks[0].parse::<u32>(),
            month_number(toks[1]),
            toks[2].parse::<i64>(),
        ) {
            let y = if y < 100 { if y < 70 { y + 2000 } else { y + 1900 } } else { y };
            let mut tp = toks[3].split(':');
            let hh: i64 = tp.next()?.parse().ok()?;
            let mi: i64 = tp.next().unwrap_or("0").parse().ok()?;
            let ss: i64 = tp.next().unwrap_or("0").parse().ok()?;
            // A present-but-invalid zone token rejects the date
            // instead of silently reading it as GMT (wrong instant).
            let offset = match toks.get(4) {
                None => 0,
                Some(t) => tz_offset_minutes(t)?,
            };
            return plausible(to_ms(y, mo, d, hh, mi, ss, offset)?);
        }
        // Jan 2, 2006 ...
        if let (Some(mo), Ok(d), Ok(y)) = (
            month_number(toks[0]),
            toks[1].trim_end_matches(',').parse::<u32>(),
            toks[2].parse::<i64>(),
        ) {
            return plausible(to_ms(y, mo, d, 0, 0, 0, 0)?);
        }
    }
    // Date only: 21 Dec 2026
    if toks.len() == 3 {
        if let (Ok(d), Some(mo), Ok(y)) = (
            toks[0].parse::<u32>(),
            month_number(toks[1]),
            toks[2].parse::<i64>(),
        ) {
            return plausible(to_ms(y, mo, d, 0, 0, 0, 0)?);
        }
    }
    // RFC 850: Monday, 21-Dec-26 06:30:00 GMT
    let dashed: Vec<&str> = cleaned.split(['-', ' ']).filter(|t| !t.is_empty()).collect();
    if dashed.len() >= 4 {
        if let (Ok(d), Some(mo), Ok(y)) = (
            dashed[0].parse::<u32>(),
            month_number(dashed[1]),
            dashed[2].parse::<i64>(),
        ) {
            let y = if y < 100 { if y < 70 { y + 2000 } else { y + 1900 } } else { y };
            let mut tp = dashed[3].split(':');
            let hh: i64 = tp.next()?.parse().ok()?;
            let mi: i64 = tp.next().unwrap_or("0").parse().ok()?;
            let ss: i64 = tp.next().unwrap_or("0").parse().ok()?;
            let offset = match dashed.get(4) {
                None => 0,
                Some(t) => tz_offset_minutes(t)?,
            };
            return plausible(to_ms(y, mo, d, hh, mi, ss, offset)?);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_known_vectors() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn canonical_url_rules() {
        let (norm, canon) = canonicalize_url(
            "http://www.Example.AF:80/news/item-1/?utm_source=x&id=7&fbclid=z#frag",
        )
        .unwrap();
        assert_eq!(canon, "https://example.af/news/item-1?id=7");
        assert_eq!(norm, "https://example.af/news/item-1");
        // /story paths keep the query in normalized form too (Go rule).
        let (norm, _) = canonicalize_url("https://example.af/news/story-1?id=7").unwrap();
        assert_eq!(norm, "https://example.af/news/story-1?id=7");
        // /article keeps query in normalized form (Go rule).
        let (norm, _) = canonicalize_url("https://example.af/article?id=7").unwrap();
        assert_eq!(norm, "https://example.af/article?id=7");
        // Query sorting + tracking removal.
        let (_, canon) = canonicalize_url("https://e.af/a?b=2&a=1&utm_medium=m").unwrap();
        assert_eq!(canon, "https://e.af/a?a=1&b=2");
        // Google News wrapper unwraps.
        let (_, canon) = canonicalize_url(
            "https://news.google.com/rss/articles/x?url=https%3A%2F%2Fwww.tolo.af%2Fstory%2F9",
        )
        .unwrap();
        assert_eq!(canon, "https://tolo.af/story/9");
        assert!(canonicalize_url("ftp://e.af/x").is_err());
        assert!(canonicalize_url("").is_err());
        assert!(canonicalize_url("https:///x").is_err());
    }

    #[test]
    fn title_normalization_and_fingerprint() {
        assert_eq!(
            normalized_title("Breaking: Floods hit Herat!"),
            "floods hit herat"
        );
        assert_eq!(normalized_title("فوری: سیلاب در هرات"), "سیلاب در هرات");
        assert_eq!(normalized_title("  Kabul   —  Mazar  "), "kabul mazar");
        let day = parse_date_ms("2026-12-21T10:00:00Z").unwrap();
        let same_day = parse_date_ms("Mon, 21 Dec 2026 23:30:00 GMT").unwrap();
        assert_eq!(
            title_fingerprint("floods hit herat", day),
            title_fingerprint("floods hit herat", same_day)
        );
    }

    #[test]
    fn near_duplicate_gate_matches_go_cases() {
        let base = normalized_title("تصادف شدید در بزرگراه کابل مزار");
        for (other, want) in [
            ("تصادف شدید در بزرگراه کابل مزار", true),
            ("خبرگزاری باختر: تصادف شدید در بزرگراه کابل مزار", true),
            ("تصادف شدید در مسیر کابل مزار", true),
            ("افزایش نرخ دلار در بازار کابل", false),
            ("انفجار در کابل گزارش شد", false),
            ("", false),
        ] {
            assert_eq!(
                near_duplicate_title(&base, &normalized_title(other)),
                want,
                "{other}"
            );
        }
    }

    #[test]
    fn language_detection() {
        assert_eq!(detect_language("", "Floods in Herat", ""), "en");
        assert_eq!(detect_language("", "سیلاب در هرات", ""), "fa");
        assert_eq!(detect_language("", "په کابل کې سیلاب", ""), "ps");
        assert_eq!(detect_language("fa", "Floods", ""), "fa");
        assert_eq!(detect_language("mixed", "سیلاب", ""), "fa");
        assert_eq!(detect_language("", "", ""), "unknown");
    }

    #[test]
    fn date_parsing() {
        let expect = parse_date_ms("2026-12-21T06:30:00Z").unwrap();
        assert_eq!(parse_date_ms("Mon, 21 Dec 2026 06:30:00 GMT"), Some(expect));
        assert_eq!(parse_date_ms("21 Dec 2026 11:00:00 +0430"), Some(expect));
        assert_eq!(parse_date_ms("2026-12-21T11:00:00+04:30"), Some(expect));
        assert_eq!(format_rfc3339_ms(expect), "2026-12-21T06:30:00Z");
        assert_eq!(parse_date_ms("not a date"), None);
        assert_eq!(parse_date_ms(""), None);
        // Untrusted feed dates: a multibyte char where the day digits
        // belong must yield None, never a char-boundary panic.
        assert_eq!(parse_date_ms("2026-01-aé"), None);
        assert_eq!(parse_date_ms("2026-01-0éT06:30:00Z"), None);
        // Timezone offsets need a real sign and valid hh:mm fields.
        assert_eq!(parse_date_ms("Mon, 21 Dec 2026 11:00:00 x04:30"), None);
        assert_eq!(parse_date_ms("Mon, 21 Dec 2026 11:00:00 +04:99"), None);
        assert_eq!(parse_date_ms("Mon, 21 Dec 2026 11:00:00 +0499"), None);
        // Parenthesised zone comment stays accepted.
        assert_eq!(
            parse_date_ms("Mon, 21 Dec 2026 06:30:00 (GMT)"),
            Some(expect)
        );
        // Implausible future is rejected (§157).
        assert_eq!(parse_date_ms("2099-01-01T00:00:00Z"), None);
    }
    #[test]
    fn script_folding_unifies_fa_ps_variants() {
        // Arabic ي/ك + tatweel vs Persian ی/ک: same fingerprint source.
        assert_eq!(
            normalized_title("سيلاب در هرات كشته برجا گذاشت"),
            normalized_title("سیلاب در هرات کشته برجا گذاشت")
        );
        assert_eq!(fold_script("می‌شود"), "میشود");
        assert_eq!(search_tokens("Floods, floods in Herat!"), vec!["floods", "herat"]); // "in" = stopword
        let (shared, containment, jaccard) =
            title_similarity("floods hit herat city", "floods hit herat today");
        assert_eq!(shared, 3);
        assert!((containment - 0.75).abs() < 1e-9);
        assert!((jaccard - 0.6).abs() < 1e-9);
    }

    #[test]
    fn language_feed_tag_normalized_and_pashto_words() {
        assert_eq!(detect_language("fa-AF", "Floods", ""), "fa");
        assert_eq!(detect_language("en-US", "سیلاب", ""), "en");
        assert_eq!(detect_language("ps-AF", "News", ""), "ps");
        // Pashto sentence without special letters still detected.
        assert_eq!(detect_language("", "په کابل کې سیلاب راغلی دی", ""), "ps");
        // One shared word must not flip Dari to Pashto.
        assert_eq!(detect_language("", "سیلاب و باران در هرات", ""), "fa");
    }

    #[test]
    fn search_fold_numerals_stopwords_alternatives() {
        assert_eq!(search_tokens("۱۲ کشته در هرات"), vec!["12", "کشته", "هرات"]);
        assert_eq!(search_tokens("١٢ قتيل")[0], "12");
        assert_eq!(search_tokens("می‌شود"), vec!["می", "شود"]);
        assert_eq!(search_tokens("the floods in Herat"), vec!["floods", "herat"]);
        assert_eq!(search_tokens("په کابل کې"), vec!["کابل"]);
        assert!(search_alternatives("قندهار").contains(&"کندهار".to_string()));
        assert!(search_alternatives("سیلاب").contains(&"floods".to_string()));
        assert_eq!(fold_script("کرېکټ"), "کریکټ");
    }

    #[test]
    fn canonical_dot_segments_percent_and_trailing_dot() {
        let (_, a) = canonicalize_url("https://Example.AF./news/../story/1?utm_%73ource=x").unwrap();
        let (_, b) = canonicalize_url("https://example.af/story/1").unwrap();
        assert_eq!(a, b);
        let (_, c) = canonicalize_url("https://e.af/a%7eb/%2f").unwrap();
        assert_eq!(c, "https://e.af/a~b/%2F");
        assert!(split_url("https://e.af/a\r\nInjected: x").is_err());
        assert!(split_url("https://e.af\\@127.0.0.1/").is_err());
    }

    #[test]
    fn resolve_relative_references() {
        assert_eq!(
            resolve_url("https://a.af/news/feed.xml", "/story/1"),
            "https://a.af/story/1"
        );
        assert_eq!(
            resolve_url("https://a.af/news/feed.xml", "../story/1?x=2"),
            "https://a.af/story/1?x=2"
        );
        assert_eq!(
            resolve_url("https://a.af:8443/f", "//cdn.af/img.jpg"),
            "https://cdn.af/img.jpg"
        );
        assert_eq!(resolve_url("Fixture Source", "/story/1"), "/story/1");
    }

    #[test]
    fn date_formats_and_calendar_validation() {
        let expect = parse_date_ms("2026-12-21T06:30:00Z").unwrap();
        assert_eq!(parse_date_ms("2026/12/21 06:30:00"), Some(expect));
        assert_eq!(parse_date_ms("Monday, 21-Dec-26 06:30:00 GMT"), Some(expect));
        assert_eq!(parse_date_ms("Mon, 21 Dec 2026 11:00:00 AFT"), Some(expect));
        assert_eq!(parse_date_ms("2026-12-21T11:00:00+04:30"), Some(expect));
        assert!(parse_date_ms("21 Dec 2026").is_some());
        // Invalid calendar dates never roll over.
        assert_eq!(parse_date_ms("2026-02-31T06:30:00Z"), None);
        assert_eq!(parse_date_ms("2026-13-01T06:30:00Z"), None);
        assert_eq!(parse_date_ms("2026-12-21T25:30:00Z"), None);
    }

    #[test]
    fn search_query_phrases_exclusions_bounds() {
        let q = parse_search_query("\"floods hit Herat\" -cricket rescue");
        assert_eq!(q.phrases, vec!["floods hit herat"]);
        assert_eq!(q.excluded, vec!["cricket"]);
        assert!(q.tokens.contains(&"rescue".to_string()));
        assert!(!q.tokens.contains(&"cricket".to_string()));
        let many = (0..40).map(|i| format!("tok{i}")).collect::<Vec<_>>().join(" ");
        assert!(parse_search_query(&many).tokens.len() <= 16);
        assert!(search_alternatives("cricket").iter().any(|a| a.chars().count() == 4));
    }

    #[test]
    fn wave12_canonical_encoded_dots_google_wrapper_and_host_rules() {
        // Encoded dot segments resolve like literal ones.
        let (_, a) = canonicalize_url("https://e.af/news/%2e%2e/story/1").unwrap();
        assert_eq!(a, "https://e.af/story/1");
        let (_, a) = canonicalize_url("https://e.af/a/.%2e/b").unwrap();
        assert_eq!(a, "https://e.af/b");
        // Google wrapper: exact host unwraps, look-alike does not.
        let (_, a) = canonicalize_url(
            "https://news.google.com/rss/articles/x?url=https%3A%2F%2Fe.af%2Fstory%2F1",
        ).unwrap();
        assert_eq!(a, "https://e.af/story/1");
        let (_, a) = canonicalize_url(
            "https://news.google.com.evil.example/x?url=https%3A%2F%2Fe.af%2Fstory%2F1",
        ).unwrap();
        assert!(a.starts_with("https://news.google.com.evil.example/"), "{a}");
        // Deeply nested wrappers terminate (bounded unwrap).
        let mut nested = "https://e.af/story/1".to_string();
        for _ in 0..50 {
            let enc = nested.replace('%', "%25").replace(':', "%3A").replace('/', "%2F");
            nested = format!("https://news.google.com/x?url={enc}");
        }
        assert!(canonicalize_url(&nested).is_ok());
        // Host confusion shapes refuse.
        assert!(split_url("https://[::1]evil/").is_err());
        assert!(split_url("https://[::1]:abc/").is_err());
        assert!(split_url("https://%65xample.af/").is_err());
        assert!(split_url("https://exam!ple.af/").is_err());
        assert!(split_url("https://[::1]:8443/x").is_ok());
        // Non-http references never become stored links.
        assert_eq!(resolve_url("https://a.af/f", "javascript:alert(1)"), "");
        assert_eq!(resolve_url("https://a.af/f", "javascript://x/%0aalert(1)"), "");
        assert_eq!(resolve_url("https://a.af/f", "\\\\evil.example/x"), "");
        // RFC 822 weekday/month formatting (2026-01-01 is a Thursday;
        // 2026-12-22 is a Tuesday).
        assert_eq!(
            format_rfc822_ms(1_767_225_600_000),
            "Thu, 01 Jan 2026 00:00:00 GMT"
        );
        assert_eq!(
            format_rfc822_ms(1_797_897_600_000),
            "Tue, 22 Dec 2026 00:00:00 GMT"
        );
    }
}
