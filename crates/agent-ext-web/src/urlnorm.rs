//! URL parsing / canonicalisation (clean-room, RFC 3986 subset).
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedUrl {
    pub scheme: String,
    pub host: String,
    pub port: Option<u16>,
    pub path: String,
    pub query: Option<String>,
}

const TRACKING: &[&str] = &[
    "utm_source","utm_medium","utm_campaign","utm_term","utm_content","utm_id",
    "fbclid","gclid","dclid","msclkid","mc_cid","mc_eid","igshid","ref_src","_ga",
];

fn parse_port(s: &str) -> Option<Option<u16>> {
    // Outer None = invalid authority; Some(None) = empty port (default).
    // Previously an out-of-range port such as 99999 was silently dropped
    // and the URL canonicalised to a different origin.
    if s.is_empty() { return Some(None); }
    if !s.chars().all(|c| c.is_ascii_digit()) { return None; }
    // Port 0 is not a connectable port; keeping it canonicalises to
    // an origin nothing can fetch.
    s.parse::<u16>().ok().filter(|p| *p != 0).map(Some)
}

fn valid_host(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 { return false; }
    if let Some(inner) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        // IPv6 literal: a real address, not just hex/colon/dot soup
        // (`[12345::]`, `[1::2::3]` used to pass). Zone ids (`%eth0`)
        // are not valid in URLs and std parsing rejects them too.
        return inner.parse::<std::net::Ipv6Addr>().is_ok();
    }
    let host = host.strip_suffix('.').unwrap_or(host);
    if host.is_empty() || host.starts_with(['.', '-']) || host.ends_with('-') {
        return false;
    }
    // All-numeric hosts must be a strict dotted quad: shorthand or
    // leading-zero forms (127.1, 0177.0.0.1) resolve differently in
    // browsers than they read, which breaks same-host checks.
    if host.chars().all(|c| c.is_ascii_digit() || c == '.') {
        let octets: Vec<&str> = host.split('.').collect();
        return octets.len() == 4 && octets.iter().all(|o| {
            !o.is_empty() && o.len() <= 3
                && (o.len() == 1 || !o.starts_with('0'))
                && o.parse::<u16>().map(|n| n <= 255).unwrap_or(false)
        });
    }
    host.split('.').all(|label| {
        !label.is_empty() && label.len() <= 63
            && !label.starts_with('-') && !label.ends_with('-')
            && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    })
}

pub fn parse_url(raw: &str) -> Option<ParsedUrl> {
    let raw = raw.trim();
    // Embedded spaces/control characters are never valid in a URL we
    // canonicalise; accepting them lets "ex ample.com" or a tab-smuggled
    // scheme through as a different host than a browser would see.
    if raw.chars().any(|c| c.is_ascii_control() || c == ' ') { return None; }
    let (scheme, rest) = raw.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" { return None; }
    let rest = rest.split('#').next().unwrap_or("");
    // Browsers treat '\' as '/' in http(s) URLs, so it also ends the
    // authority: in `https://ex.com\@evil.example/` the host is
    // ex.com and `@evil.example` is path. Scanning only for '/' let
    // the '@' split below promote evil.example to host.
    let (authority, tail) = match rest.find(|c| c == '/' || c == '?' || c == '\\') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    // Normalise backslashes in the path portion only; a '\' inside
    // the query is data and must survive canonicalisation unchanged.
    let tail_owned;
    let tail = if tail.contains('\\') {
        let (p, q) = match tail.split_once('?') {
            Some((p, q)) => (p.replace('\\', "/"), Some(q)),
            None => (tail.replace('\\', "/"), None),
        };
        tail_owned = match q {
            Some(q) => format!("{p}?{q}"),
            None => p,
        };
        &tail_owned
    } else { tail };
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    let (host, port) = if let Some(stripped) = authority.strip_prefix('[') {
        let (h, p) = stripped.split_once(']')?;
        let port = if p.is_empty() { None }
            else { parse_port(p.strip_prefix(':')?)? };
        // Canonical IPv6 spelling (compressed, lowercase) so the same
        // address written expanded dedupes / same-hosts as one host.
        let addr: std::net::Ipv6Addr = h.parse().ok()?;
        (format!("[{}]", addr), port)
    } else if let Some((h, p)) = authority.rsplit_once(':') {
        // A second colon in a non-bracketed authority is invalid, not
        // part of the host name.
        if h.contains(':') { return None; }
        (h.to_ascii_lowercase(), parse_port(p)?)
    } else { (authority.to_ascii_lowercase(), None) };
    if !valid_host(&host) { return None; }
    // FQDN root dot is the same host; drop it for dedupe identity.
    let host = host.strip_suffix('.').map(str::to_string).unwrap_or(host);
    let (path, query) = match tail.split_once('?') {
        Some((p, q)) => (p.to_string(), Some(q.to_string())),
        None => (tail.to_string(), None),
    };
    Some(ParsedUrl { scheme, host, port,
        path: if path.is_empty() { "/".into() } else { normalize_path(&path) }, query })
}

fn normalize_path(path: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        // Percent-encoded dot segments (%2e, .%2e, %2e.) are dot
        // segments to browsers and servers, so resolve them too.
        let decoded = seg.to_ascii_lowercase().replace("%2e", ".");
        match decoded.as_str() {
            "" | "." => {}
            ".." => { out.pop(); }
            _ => out.push(seg),
        }
    }
    let mut p = format!("/{}", out.join("/"));
    // A trailing dot segment names a directory: `/a/b/.` -> `/a/b/`,
    // `/a/b/..` -> `/a/` (the slash decides relative resolution).
    let last = path.rsplit('/').next().unwrap_or("");
    let last_decoded = last.to_ascii_lowercase().replace("%2e", ".");
    if (path.ends_with('/') || matches!(last_decoded.as_str(), "." | ".."))
        && !p.ends_with('/')
    {
        p.push('/');
    }
    p
}

/// Percent-decode just enough to recognise a tracking parameter name
/// written as e.g. `utm%5Fsource`.
fn decode_key(k: &str) -> String {
    let bytes = k.as_bytes();
    let mut out = String::with_capacity(k.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = |b: u8| (b as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((hi * 16 + lo) as u8 as char);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i] as char);
        i += 1;
    }
    out.to_ascii_lowercase()
}

/// Canonical form for dedupe/citation identity: lowercase scheme+host,
/// default port and fragment dropped, tracking params stripped, remaining
/// query params sorted, dot-segments resolved.
pub fn canonicalize(raw: &str) -> Option<String> {
    let u = parse_url(raw)?;
    let port = match (u.scheme.as_str(), u.port) {
        ("http", Some(80)) | ("https", Some(443)) | (_, None) => String::new(),
        (_, Some(p)) => format!(":{}", p),
    };
    // Keep `?flag` distinct from `?flag=`; they are different queries.
    let mut params: Vec<(String, Option<String>)> = Vec::new();
    if let Some(q) = &u.query {
        for pair in q.split('&').filter(|s| !s.is_empty()) {
            let (k, v) = match pair.split_once('=') {
                Some((k, v)) => (k, Some(v.to_string())),
                None => (pair, None),
            };
            if TRACKING.contains(&decode_key(k).as_str()) { continue; }
            params.push((k.to_string(), v));
        }
    }
    params.sort();
    let query = if params.is_empty() { String::new() } else {
        format!("?{}", params.iter().map(|(k, v)| match v {
            Some(v) => format!("{}={}", k, v),
            None => k.clone(),
        }).collect::<Vec<_>>().join("&"))
    };
    Some(format!("{}://{}{}{}{}", u.scheme, u.host, port, u.path, query))
}

/// Resolve a possibly-relative href against a base URL. Returns None for
/// non-http(s) schemes (javascript:, mailto:, data:, tel:, #fragment-only).
pub fn resolve(base: &str, href: &str) -> Option<String> {
    let href = href.trim();
    if href.is_empty() || href.starts_with('#') { return None; }
    if href.chars().any(|c| c.is_ascii_control() || c == ' ') { return None; }
    // Browsers treat backslashes as slashes in http(s) URLs, so
    // `\\evil.example` and `/\evil.example` are protocol-relative and
    // must not be resolved as same-host relative paths.
    // Only the path portion treats backslashes as slashes; a
    // backslash inside the query is data and must survive.
    let href_owned;
    let href = if href.contains('\\') {
        let (head, tail) = match href.find(['?', '#']) {
            Some(i) => (&href[..i], &href[i..]),
            None => (href, ""),
        };
        href_owned = format!("{}{}", head.replace('\\', "/"), tail);
        &href_owned
    } else { href };
    let lower = href.to_ascii_lowercase();
    for bad in ["javascript:", "mailto:", "tel:", "data:", "blob:"] {
        if lower.starts_with(bad) { return None; }
    }
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return canonicalize(href);
    }
    // Any other scheme (`file:///etc/passwd`, `ftp://host/x`,
    // `chrome-extension://…`, bare `https:host`) is not a relative
    // path: previously it fell through and was rewritten as a
    // same-host path, turning a foreign-scheme link into a fetchable
    // same-origin URL. A colon before any '/', '?' or '#' with a
    // valid scheme prefix is a scheme (RFC 3986 §3.1); a colon later
    // in the path stays relative.
    if let Some(colon) = href.find(':') {
        let before_path = href[..colon].find(['/', '?', '#']).is_none();
        let scheme = &href[..colon];
        if before_path && !scheme.is_empty()
            && scheme.as_bytes()[0].is_ascii_alphabetic()
            && scheme.chars().all(|c| c.is_ascii_alphanumeric()
                || matches!(c, '+' | '-' | '.'))
        {
            return None;
        }
    }
    let b = parse_url(base)?;
    let origin = format!("{}://{}{}", b.scheme, b.host,
        b.port.map(|p| format!(":{}", p)).unwrap_or_default());
    if let Some(rest) = href.strip_prefix("//") {
        return canonicalize(&format!("{}://{}", b.scheme, rest));
    }
    if href.starts_with('/') {
        return canonicalize(&format!("{}{}", origin, href));
    }
    if let Some(q) = href.strip_prefix('?') {
        return canonicalize(&format!("{}{}?{}", origin, b.path, q));
    }
    let dir = match b.path.rfind('/') {
        Some(i) => &b.path[..=i],
        None => "/",
    };
    canonicalize(&format!("{}{}{}", origin, dir, href))
}

pub fn same_host(a: &str, b: &str) -> bool {
    match (parse_url(a), parse_url(b)) {
        (Some(x), Some(y)) => x.host == y.host,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn canonical_strips_tracking_and_default_port() {
        assert_eq!(canonicalize("HTTPS://Example.COM:443/a/../b/?utm_source=x&z=1&a=2#frag").unwrap(),
                   "https://example.com/b/?a=2&z=1");
    }
    #[test]
    fn resolve_relative_and_reject_schemes() {
        assert_eq!(resolve("https://ex.com/docs/page.html", "../about").unwrap(), "https://ex.com/about");
        assert_eq!(resolve("https://ex.com/", "//cdn.ex.com/x").unwrap(), "https://cdn.ex.com/x");
        assert!(resolve("https://ex.com/", "javascript:alert(1)").is_none());
        assert!(resolve("https://ex.com/", "#top").is_none());
    }
    #[test]
    fn invalid_authority_rejected_not_rewritten() {
        // Regression: out-of-range / non-numeric ports were dropped and
        // the URL silently became a different origin.
        for bad in [
            "https://ex.com:99999/", "https://ex.com:abc/", "https://ex.com:80:90/",
            "https://[::1]:99999/", "https://[::1]junk/", "https://[not-an-ip]/",
            "https://ex ample.com/", "https://ex_ample.com/", "https://.ex.com/",
            "https://ex..com/", "https://127.1/admin", "https://0177.0.0.1/admin",
            "https://999.1.1.1/", "https://ex.com:443x/",
        ] {
            assert!(canonicalize(bad).is_none(), "{bad}");
        }
        assert_eq!(canonicalize("https://ex.com:/a").unwrap(), "https://ex.com/a");
        assert_eq!(canonicalize("https://[::1]:8443/a").unwrap(), "https://[::1]:8443/a");
        assert_eq!(canonicalize("https://127.0.0.1/a").unwrap(), "https://127.0.0.1/a");
        // FQDN root dot is the same host for dedupe / same-host checks.
        assert_eq!(canonicalize("https://Example.COM./a").unwrap(), "https://example.com/a");
        assert!(same_host("https://example.com./a", "https://example.com/b"));
    }
    #[test]
    fn encoded_dot_segments_and_tracking_keys() {
        assert_eq!(canonicalize("https://ex.com/a/%2e%2e/b").unwrap(), "https://ex.com/b");
        assert_eq!(canonicalize("https://ex.com/a/.%2E/b").unwrap(), "https://ex.com/b");
        assert_eq!(canonicalize("https://ex.com/?utm%5Fsource=x&id=1").unwrap(),
                   "https://ex.com/?id=1");
        // `?flag` and `?flag=` stay distinct.
        assert_eq!(canonicalize("https://ex.com/?flag").unwrap(), "https://ex.com/?flag");
        assert_eq!(canonicalize("https://ex.com/?flag=").unwrap(), "https://ex.com/?flag=");
    }
    #[test]
    fn backslash_href_is_protocol_relative() {
        assert_eq!(resolve("https://ex.com/docs/", "\\\\cdn.ex.com/x").unwrap(),
                   "https://cdn.ex.com/x");
        assert_eq!(resolve("https://ex.com/docs/", "/\\cdn.ex.com/x").unwrap(),
                   "https://cdn.ex.com/x");
        assert!(resolve("https://ex.com/", "\u{1}javascript:alert(1)").is_none());
    }
    #[test]
    fn backslash_in_authority_does_not_swap_host() {
        // Browsers treat '\' as '/' in http(s) URLs, so the host here
        // is ex.com and '@evil.example' is path text. Previously the
        // authority ran to the next '/', the '@' split then made
        // evil.example the host: same-host checks saw the wrong origin.
        assert_eq!(canonicalize(r"https://ex.com\@evil.example/").unwrap(),
                   "https://ex.com/@evil.example/");
        assert!(same_host(r"https://ex.com\@evil.example/", "https://ex.com/"));
        assert!(!same_host(r"https://ex.com\@evil.example/", "https://evil.example/"));
        assert_eq!(canonicalize(r"https://ex.com\admin\panel").unwrap(),
                   "https://ex.com/admin/panel");
        // A backslash inside the query is data, not a separator.
        assert_eq!(canonicalize(r"https://ex.com/?q=a\b").unwrap(),
                   r"https://ex.com/?q=a\b");
    }
    #[test]
    fn invalid_ipv6_literals_rejected() {
        // Previously any hex/colon/dot mix passed, so non-addresses
        // canonicalised as if they were hosts.
        for bad in [
            "https://[12345::]/", "https://[:::]/", "https://[1::2::3]/",
            "https://[::ffff:999.1.1.1]/", "https://[1:2:3:4:5:6:7:8:9]/",
            "https://[:]/", "https://[::1%25eth0]/",
        ] {
            assert!(canonicalize(bad).is_none(), "{bad}");
        }
        assert_eq!(canonicalize("https://[2001:DB8::1]/a").unwrap(),
                   "https://[2001:db8::1]/a");
        assert_eq!(canonicalize("https://[::ffff:127.0.0.1]/a").unwrap(),
                   "https://[::ffff:127.0.0.1]/a");
    }
    #[test]
    fn foreign_scheme_href_not_rewritten_same_host() {
        // Regression: only a hard-coded scheme list was rejected, so
        // file:/ftp:/extension links became same-origin paths.
        for bad in ["file:///etc/passwd", "ftp://files.ex.com/x",
                    "chrome-extension://abc/page.html", "https:ex.com/x",
                    "view-source:https://ex.com/", "ws://ex.com/socket"] {
            assert!(resolve("https://ex.com/docs/", bad).is_none(), "{bad}");
        }
        // A colon inside a later path segment is still relative.
        assert_eq!(resolve("https://ex.com/docs/", "a/b:c").unwrap(),
                   "https://ex.com/docs/a/b:c");
        assert_eq!(resolve("https://ex.com/docs/", "?t=12:30").unwrap(),
                   "https://ex.com/docs/?t=12:30");
    }
}
