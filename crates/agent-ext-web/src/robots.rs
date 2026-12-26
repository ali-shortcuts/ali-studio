//! robots.txt parsing & evaluation (RFC 9309 subset). This crate never
//! fetches anything and never bypasses robots rules: callers must consult
//! `is_allowed` before fetching, and honour `crawl_delay_secs`.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RobotsGroup {
    pub agents: Vec<String>,
    pub allow: Vec<String>,
    pub disallow: Vec<String>,
    pub crawl_delay_secs: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Robots {
    pub groups: Vec<RobotsGroup>,
    pub sitemaps: Vec<String>,
}

pub fn parse_robots(text: &str) -> Robots {
    // A UTF-8 BOM (common from Windows editors) must not hide the
    // first field name.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut robots = Robots::default();
    let mut current: Option<RobotsGroup> = None;
    let mut seen_rule = false;
    for raw_line in text.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() { continue; }
        let Some((key, value)) = line.split_once(':') else { continue };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim().to_string();
        match key.as_str() {
            "sitemap" => { if !value.is_empty() { robots.sitemaps.push(value); } }
            "user-agent" => {
                if seen_rule {
                    // Rules seen before any user-agent belong to no group;
                    // do not keep an agent-less group in the output.
                    if let Some(g) = current.take() {
                        if !g.agents.is_empty() { robots.groups.push(g); }
                    }
                    seen_rule = false;
                }
                if !value.is_empty() {
                    current.get_or_insert_with(Default::default)
                        .agents.push(value.to_ascii_lowercase());
                }
            }
            "allow" | "disallow" | "crawl-delay" => {
                seen_rule = true;
                let g = current.get_or_insert_with(Default::default);
                match key.as_str() {
                    "allow" => { if !value.is_empty() { g.allow.push(value); } }
                    "disallow" => { if !value.is_empty() { g.disallow.push(value); } }
                    // Reject NaN/inf/negative delays a caller would sleep
                    // on forever (or not at all); cap at one day. An
                    // invalid later value must not erase a valid one,
                    // and duplicates keep the most conservative delay.
                    _ => {
                        if let Some(d) = value.parse::<f64>().ok()
                            .filter(|d| d.is_finite() && *d >= 0.0)
                            .map(|d| d.min(86_400.0))
                        {
                            g.crawl_delay_secs = Some(
                                g.crawl_delay_secs.map_or(d, |old| old.max(d)));
                        }
                    }
                }
            }
            // An unknown directive (Request-rate, Host, ...) ends the
            // user-agent list just like a rule does; otherwise the next
            // user-agent silently joins this group and inherits rules
            // meant for another crawler.
            _ => { if current.is_some() { seen_rule = true; } }
        }
    }
    if let Some(g) = current.take() {
        if !g.agents.is_empty() { robots.groups.push(g); }
    }
    robots
}

/// Normalise a rule or path for comparison: percent-encoded unreserved
/// ASCII (`%61` = `a`) and percent-encoded UTF-8 (`%C3%A9` = `é`) must
/// compare equal to their literal spellings, or a disallow is bypassed
/// by re-encoding the URL. Other percent triplets stay encoded (with
/// uppercase hex) so `%2F` does not become a path separator and `%2A`
/// does not become a wildcard.
fn normalize_match_bytes(s: &str) -> Vec<u8> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = |b: u8| (b as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                let b = (hi * 16 + lo) as u8;
                if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~')
                    || b >= 0x80
                {
                    out.push(b);
                } else {
                    out.extend_from_slice(format!("%{b:02X}").as_bytes());
                }
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

/// Pattern match with `*` wildcard and trailing `$` anchor (RFC 9309),
/// over normalised bytes. Returns the normalised pattern length (the
/// specificity measure) when it matches: specificity must not be
/// inflatable by percent-encoding every character of a short rule.
fn pattern_match_len(pattern: &str, path: &[u8]) -> Option<usize> {
    // Rules are rooted at "/"; a rule written without it (`private/`)
    // is still meant as that path, not as a pattern that can never
    // match a rooted path.
    let pattern = pattern.trim();
    let owned;
    let pattern = if pattern.starts_with('/') || pattern.starts_with('*') {
        pattern
    } else {
        owned = format!("/{pattern}");
        &owned
    };
    let pat_norm = normalize_match_bytes(pattern);
    let anchored = pat_norm.last() == Some(&b'$');
    let mut pat: &[u8] = if anchored { &pat_norm[..pat_norm.len() - 1] } else { &pat_norm };
    let spec_len = pat_norm.len();
    let owned_pat;
    if !anchored {
        owned_pat = [pat, b"*"].concat();
        pat = &owned_pat;
    }
    // Greedy wildcard match over bytes.
    let (p, s) = (pat, path);
    let (mut pi, mut si, mut star, mut mark) = (0usize, 0usize, None::<usize>, 0usize);
    while si < s.len() {
        if pi < p.len() && p[pi] == b'*' { star = Some(pi); mark = si; pi += 1; }
        else if pi < p.len() && p[pi] == s[si] { pi += 1; si += 1; }
        else if let Some(st) = star { pi = st + 1; mark += 1; si = mark; }
        else { return None; }
    }
    while pi < p.len() && p[pi] == b'*' { pi += 1; }
    if pi != p.len() { return None; }
    Some(spec_len)
}

impl Robots {
    /// All groups tied at the highest specificity. A robots.txt may
    /// repeat the same user-agent in several groups; their rules combine
    /// (previously only the last such group was consulted, so an earlier
    /// `Disallow` for the same agent was silently dropped).
    fn groups_for(&self, agent: &str) -> Vec<&RobotsGroup> {
        let agent = agent.to_ascii_lowercase();
        // Most specific (longest matching token) wins; "*" is least specific.
        let mut best: Option<usize> = None;
        let mut out: Vec<&RobotsGroup> = Vec::new();
        for g in &self.groups {
            // Normalise here, not only in parse_robots: a Robots value
            // built or deserialised elsewhere may carry mixed-case or
            // padded agent tokens, or a version suffix (`Bot/1.0`).
            let specificity = g.agents.iter().filter_map(|a| {
                let a = a.trim().to_ascii_lowercase();
                let a = a.split('/').next().unwrap_or("").trim();
                if a == "*" { Some(0) }
                else if !a.is_empty() && agent.contains(a) { Some(a.len()) }
                else { None }
            }).max();
            if let Some(s) = specificity {
                match best {
                    Some(b) if s < b => {}
                    Some(b) if s == b => out.push(g),
                    _ => { best = Some(s); out.clear(); out.push(g); }
                }
            }
        }
        out
    }

    /// Longest matching rule wins; Allow wins ties (RFC 9309 §2.2.2).
    pub fn is_allowed(&self, agent: &str, path_and_query: &str) -> bool {
        let groups = self.groups_for(agent);
        if groups.is_empty() { return true; }
        // Callers sometimes pass a bare path; rules are rooted at "/".
        let owned;
        let path = if path_and_query.is_empty() { "/" }
            else if path_and_query.starts_with('/') { path_and_query }
            else { owned = format!("/{path_and_query}"); &owned };
        let path = normalize_match_bytes(path);
        let mut best_len: Option<usize> = None;
        let mut allowed = true;
        for g in groups {
            for (rules, is_allow) in [(&g.disallow, false), (&g.allow, true)] {
                for rule in rules {
                    if let Some(len) = pattern_match_len(rule, &path) {
                        if best_len.map(|b| len > b || (len == b && is_allow)).unwrap_or(true) {
                            best_len = Some(len);
                            allowed = is_allow;
                        }
                    }
                }
            }
        }
        allowed
    }

    pub fn crawl_delay_secs(&self, agent: &str) -> Option<f64> {
        // With combined groups, honour the most conservative delay.
        self.groups_for(agent).iter()
            .filter_map(|g| g.crawl_delay_secs)
            .fold(None, |acc: Option<f64>, d| Some(acc.map_or(d, |a| a.max(d))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SAMPLE: &str = "\
# comment
User-agent: *
Disallow: /private/
Allow: /private/public.html
Crawl-delay: 2.5

User-agent: AliStudioBot
Disallow: /tmp/*
Disallow: /*.pdf$

Sitemap: https://ex.com/sitemap.xml
";
    #[test]
    fn parses_groups_and_sitemap() {
        let r = parse_robots(SAMPLE);
        assert_eq!(r.groups.len(), 2);
        assert_eq!(r.sitemaps, vec!["https://ex.com/sitemap.xml"]);
        assert_eq!(r.crawl_delay_secs("OtherBot"), Some(2.5));
    }
    #[test]
    fn longest_match_and_specific_agent() {
        let r = parse_robots(SAMPLE);
        assert!(!r.is_allowed("OtherBot", "/private/secret"));
        assert!(r.is_allowed("OtherBot", "/private/public.html"));
        assert!(r.is_allowed("OtherBot", "/open"));
        assert!(!r.is_allowed("AliStudioBot/1.0", "/tmp/x"));
        assert!(!r.is_allowed("AliStudioBot/1.0", "/doc.pdf"));
        assert!(r.is_allowed("AliStudioBot/1.0", "/doc.pdf?dl=1")); // $ anchor
        // Specific group replaces * group entirely.
        assert!(r.is_allowed("AliStudioBot/1.0", "/private/secret"));
    }
    #[test]
    fn repeated_agent_groups_combine() {
        // Regression: only the last group for an agent was consulted, so
        // the first group's Disallow (and delay) vanished.
        let r = parse_robots(
            "User-agent: *\nDisallow: /private/\nCrawl-delay: 3\n\n\
             User-agent: *\nDisallow: /admin/\nCrawl-delay: 7\n");
        assert!(!r.is_allowed("AnyBot", "/private/x"));
        assert!(!r.is_allowed("AnyBot", "/admin/x"));
        assert_eq!(r.crawl_delay_secs("AnyBot"), Some(7.0));
        // Bare path without the leading slash still matches rooted rules.
        assert!(!r.is_allowed("AnyBot", "private/x"));
        assert!(r.is_allowed("AnyBot", ""));
    }
    #[test]
    fn invalid_crawl_delay_and_orphan_rules() {
        for bad in ["NaN", "inf", "-5", "abc"] {
            let r = parse_robots(&format!("User-agent: *\nCrawl-delay: {bad}\n"));
            assert_eq!(r.crawl_delay_secs("AnyBot"), None, "{bad}");
        }
        let r = parse_robots("Disallow: /orphan/\nUser-agent: *\nDisallow: /real/\n");
        assert_eq!(r.groups.len(), 1);
        assert!(r.is_allowed("AnyBot", "/orphan/x"));
        assert!(!r.is_allowed("AnyBot", "/real/x"));
    }
    #[test]
    fn empty_robots_allows_all() {
        assert!(parse_robots("").is_allowed("AnyBot", "/anything"));
    }
}
