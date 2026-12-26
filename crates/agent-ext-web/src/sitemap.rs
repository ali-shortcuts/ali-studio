//! Sitemap parsing (sitemaps.org protocol): XML urlset, XML sitemapindex,
//! and plain-text sitemaps. Pure parsing — fetching is the caller's job,
//! after a robots check.
use serde::{Deserialize, Serialize};
use crate::urlnorm::canonicalize;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SitemapEntry {
    pub loc: String,
    pub lastmod: Option<String>,
    pub changefreq: Option<String>,
    pub priority: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Sitemap {
    pub entries: Vec<SitemapEntry>,
    /// Child sitemap URLs when the document was a sitemap index.
    pub child_sitemaps: Vec<String>,
}

/// Prefixes bound to the sitemap namespace, e.g. `["sm:"]` for
/// `xmlns:sm="http://www.sitemaps.org/schemas/sitemap/0.9"`, or `[""]`
/// for a default namespace / no namespace declaration at all.
/// Extension namespaces (image:, video:, news:) are deliberately not
/// included, so `<image:loc>` can never become the page `<loc>`.
fn sitemap_prefixes(xml: &str) -> Vec<String> {
    let mut prefixes = Vec::new();
    let mut rest = xml;
    while let Some(i) = rest.find("xmlns") {
        rest = &rest[i + 5..];
        let (prefix, after) = if let Some(r) = rest.strip_prefix(':') {
            match r.find('=') {
                Some(eq) => (format!("{}:", r[..eq].trim()), &r[eq + 1..]),
                None => continue,
            }
        } else if rest.starts_with('=') {
            (String::new(), &rest[1..])
        } else {
            continue;
        };
        let after = after.trim_start();
        let Some(quote) = after.chars().next().filter(|c| *c == '"' || *c == '\'') else {
            continue;
        };
        let Some(end) = after[1..].find(quote) else { continue };
        let uri = &after[1..1 + end];
        if uri.contains("sitemaps.org/schemas/sitemap") && !prefixes.contains(&prefix) {
            prefixes.push(prefix);
        }
        rest = &after[1 + end..];
    }
    if prefixes.is_empty() { prefixes.push(String::new()); }
    prefixes
}

/// Remove XML comments so a commented-out `<url>` is not collected as a
/// live page. CDATA sections are copied verbatim (a `<!--` inside one
/// is literal text, not a comment).
fn strip_comments(xml: &str) -> String {
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    loop {
        let comment = rest.find("<!--");
        let cdata = rest.find("<![CDATA[");
        match (comment, cdata) {
            (Some(c), Some(d)) if d < c => {
                let end = rest[d..].find("]]>").map(|e| d + e + 3).unwrap_or(rest.len());
                out.push_str(&rest[..end]);
                rest = &rest[end..];
            }
            (Some(c), _) => {
                out.push_str(&rest[..c]);
                match rest[c..].find("-->") {
                    Some(e) => rest = &rest[c + e + 3..],
                    None => break,
                }
            }
            _ => { out.push_str(rest); break; }
        }
    }
    out
}

fn name_matches(name: &str, tag: &str, prefixes: &[String]) -> bool {
    match name.split_once(':') {
        Some((p, local)) => local == tag && prefixes.iter().any(|x| x == &format!("{p}:")),
        None => name == tag && prefixes.iter().any(|x| x.is_empty()),
    }
}

/// Scan for the next opening element named `tag` in the sitemap
/// namespace. Returns (qualified name, index just past '>').
fn next_open<'a>(s: &'a str, tag: &str, prefixes: &[String])
    -> Option<(&'a str, usize, bool)>
{
    let mut rest = s;
    let mut offset = 0;
    loop {
        let lt = rest.find('<')?;
        let after = &rest[lt + 1..];
        if after.starts_with(['/', '!', '?']) {
            let gt = after.find('>')?;
            offset += lt + 1 + gt + 1;
            rest = &after[gt + 1..];
            continue;
        }
        let name_end = after.find(|c: char| !(c.is_ascii_alphanumeric()
            || matches!(c, ':' | '-' | '_' | '.'))).unwrap_or(after.len());
        let name = &after[..name_end];
        // '>' inside a quoted attribute value does not end the tag.
        let mut quote: Option<char> = None;
        let mut gt = None;
        for (i, c) in after.char_indices() {
            match quote {
                Some(q) if c == q => quote = None,
                Some(_) => {}
                None if c == '"' || c == '\'' => quote = Some(c),
                None if c == '>' => { gt = Some(i); break; }
                None => {}
            }
        }
        let gt = gt?;
        if name_matches(name, tag, prefixes) {
            let self_closing = after[..gt].trim_end().ends_with('/');
            return Some((name, offset + lt + 1 + gt + 1, self_closing));
        }
        offset += lt + 1 + gt + 1;
        rest = &after[gt + 1..];
    }
}

fn tag_texts(block: &str, tag: &str, prefixes: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = block;
    while let Some((name, past_open, self_closing)) = next_open(rest, tag, prefixes) {
        let inner = &rest[past_open..];
        if self_closing {
            // Self-closing element carries no text; keep looking.
            rest = inner;
            continue;
        }
        // CDATA content is literal: no entity decoding, and it may
        // contain markup-looking text. Real sitemaps wrap <loc> in
        // CDATA often enough that dropping those entries loses pages.
        if let Some(cdata) = inner.trim_start().strip_prefix("<![CDATA[") {
            let Some(end) = cdata.find("]]>") else { break };
            let text = cdata[..end].trim().to_string();
            if !text.is_empty() { out.push(text); }
            rest = &cdata[end + 3..];
            continue;
        }
        let close = format!("</{}>", name);
        let Some(end) = inner.find(&close) else { break };
        let text = crate::html::decode_entities(inner[..end].trim());
        // An empty first element must not shadow a real later one.
        if !text.is_empty() { out.push(text); }
        rest = &inner[end + close.len()..];
    }
    out
}

fn tag_text(block: &str, tag: &str, prefixes: &[String]) -> Option<String> {
    tag_texts(block, tag, prefixes).into_iter().next()
}

/// Sitemap lastmod is a W3C datetime (date or date-time). Anything
/// else is dropped instead of being handed to callers as a date.
fn parse_lastmod(raw: Option<String>) -> Option<String> {
    let v = raw?;
    let digits = |s: &str, n: usize| s.len() == n && s.chars().all(|c| c.is_ascii_digit());
    let num = |s: &str| s.parse::<u32>().unwrap_or(99);
    let (date, time) = match v.split_once(['T', ' ']) {
        Some((d, t)) => (d, Some(t)),
        None => (v.as_str(), None),
    };
    let parts: Vec<&str> = date.split('-').collect();
    let date_ok = match parts.len() {
        1 => digits(parts[0], 4),
        2 => digits(parts[0], 4) && digits(parts[1], 2)
            && (1..=12).contains(&num(parts[1])),
        3 => digits(parts[0], 4) && digits(parts[1], 2) && digits(parts[2], 2)
            && (1..=12).contains(&num(parts[1]))
            && (1..=31).contains(&num(parts[2])),
        _ => false,
    };
    if !date_ok { return None; }
    if let Some(t) = time {
        // HH:MM with optional :SS(.fff) and Z / +/-HH:MM zone.
        let t = t.strip_suffix('Z').unwrap_or(t);
        let t = match t.rfind(['+', '-']) {
            Some(i) if i > 0 => &t[..i],
            _ => t,
        };
        let tp: Vec<&str> = t.split(':').collect();
        let time_ok = (tp.len() == 2 || tp.len() == 3)
            && digits(tp[0], 2) && num(tp[0]) <= 23
            && digits(tp[1], 2) && num(tp[1]) <= 59
            && (tp.len() == 2 || {
                let sec = tp[2].split('.').next().unwrap_or("");
                digits(sec, 2) && num(sec) <= 60
            });
        if !time_ok { return None; }
    }
    Some(v)
}

/// Sitemap protocol: priority is 0.0..=1.0 (default 0.5 when absent).
/// Anything else (NaN, inf, 7, -0.5) is invalid, not a sort key.
fn parse_priority(raw: Option<String>) -> Option<f64> {
    raw.and_then(|p| p.parse::<f64>().ok())
        .filter(|p| p.is_finite() && (0.0..=1.0).contains(p))
}

/// Sitemap protocol changefreq vocabulary; normalised to lowercase.
fn parse_changefreq(raw: Option<String>) -> Option<String> {
    let v = raw?.to_ascii_lowercase();
    matches!(v.as_str(),
        "always" | "hourly" | "daily" | "weekly" | "monthly" | "yearly" | "never")
        .then_some(v)
}

/// Split into `<url>…</url>` / `<sitemap>…</sitemap>` blocks without an XML
/// parser dependency; tolerant of namespaces and whitespace.
fn blocks<'a>(xml: &'a str, tag: &str, prefixes: &[String]) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some((name, past_open, self_closing)) = next_open(rest, tag, prefixes) {
        let inner = &rest[past_open..];
        if self_closing {
            rest = inner;
            continue;
        }
        let close = format!("</{}>", name);
        let Some(end) = inner.find(&close) else { break };
        out.push(&inner[..end]);
        rest = &inner[end + close.len()..];
    }
    out
}

pub fn parse_sitemap(text: &str) -> Sitemap {
    // A UTF-8 BOM must not send an XML sitemap down the plain-text
    // path (where every line then fails to parse as a URL).
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let trimmed = text.trim_start();
    if !trimmed.starts_with('<') {
        // Plain-text sitemap: one URL per line.
        let entries = trimmed.lines().map(str::trim)
            .filter(|l| !l.is_empty())
            .filter_map(|l| canonicalize(l))
            .map(|loc| SitemapEntry { loc, lastmod: None, changefreq: None, priority: None })
            .collect();
        return Sitemap { entries, child_sitemaps: Vec::new() };
    }
    let cleaned = strip_comments(text);
    let prefixes = sitemap_prefixes(&cleaned);
    let mut sm = Sitemap::default();
    for block in blocks(&cleaned, "sitemap", &prefixes) {
        // First usable loc wins: an empty/invalid first <loc> must
        // not shadow a real later one. Duplicates are dropped so
        // callers do not fetch the same child/entry twice.
        if let Some(loc) = tag_texts(block, "loc", &prefixes).iter()
            .find_map(|l| canonicalize(l))
        {
            if !sm.child_sitemaps.contains(&loc) {
                sm.child_sitemaps.push(loc);
            }
        }
    }
    for block in blocks(&cleaned, "url", &prefixes) {
        if let Some(loc) = tag_texts(block, "loc", &prefixes).iter()
            .find_map(|l| canonicalize(l))
        {
            if sm.entries.iter().any(|e| e.loc == loc) { continue; }
            sm.entries.push(SitemapEntry {
                loc,
                lastmod: parse_lastmod(tag_text(block, "lastmod", &prefixes)),
                changefreq: parse_changefreq(tag_text(block, "changefreq", &prefixes)),
                priority: parse_priority(tag_text(block, "priority", &prefixes)),
            });
        }
    }
    sm
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn urlset_with_entities_and_priority() {
        let xml = r#"<?xml version="1.0"?><urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
        <url><loc>https://ex.com/a?x=1&amp;y=2</loc><lastmod>2026-12-01</lastmod>
        <changefreq>weekly</changefreq><priority>0.8</priority></url>
        <url><loc>https://ex.com/b</loc></url></urlset>"#;
        let sm = parse_sitemap(xml);
        assert_eq!(sm.entries.len(), 2);
        assert_eq!(sm.entries[0].loc, "https://ex.com/a?x=1&y=2");
        assert_eq!(sm.entries[0].priority, Some(0.8));
        assert_eq!(sm.entries[1].lastmod, None);
    }
    #[test]
    fn cdata_loc_and_invalid_priority_and_changefreq() {
        // Regression: CDATA-wrapped <loc> (common in real sitemaps) was
        // dropped, and priority accepted NaN/inf/out-of-range values
        // that then poisoned crawl-plan ordering / JSON output.
        let xml = "<urlset>\
            <url><loc><![CDATA[https://ex.com/a?x=1&y=2]]></loc>\
            <priority>NaN</priority><changefreq>sometimes</changefreq></url>\
            <url><loc>https://ex.com/b</loc><priority>7</priority>\
            <changefreq>Daily</changefreq></url>\
            <url><loc>https://ex.com/c</loc><priority>inf</priority></url>\
            <url><loc>https://ex.com/d</loc><priority>-0.5</priority></url>\
            </urlset>";
        let sm = parse_sitemap(xml);
        assert_eq!(sm.entries.len(), 4, "{sm:?}");
        assert_eq!(sm.entries[0].loc, "https://ex.com/a?x=1&y=2");
        assert_eq!(sm.entries[0].priority, None);
        assert_eq!(sm.entries[0].changefreq, None);
        assert_eq!(sm.entries[1].priority, None);
        assert_eq!(sm.entries[1].changefreq.as_deref(), Some("daily"));
        assert_eq!(sm.entries[2].priority, None);
        assert_eq!(sm.entries[3].priority, None);
    }
    #[test]
    fn tag_prefix_does_not_shadow_real_loc() {
        // Regression: <locator> matched the "<loc" prefix search, so the
        // real <loc> after it was swallowed into bogus text and the
        // entry was dropped.
        let xml = "<urlset><url><locator>https://ex.com/wrong</locator>\
                   <loc>https://ex.com/right</loc></url></urlset>";
        let sm = parse_sitemap(xml);
        assert_eq!(sm.entries.len(), 1, "{sm:?}");
        assert_eq!(sm.entries[0].loc, "https://ex.com/right");
    }
    #[test]
    fn namespace_prefixed_and_commented_out_entries() {
        // Regression: a sitemap binding the sitemap namespace to a
        // prefix (<sm:url><sm:loc>) parsed as empty, while a
        // commented-out <url> was still collected as a live page.
        // Extension elements (image:loc) must not become the page loc.
        let xml = r#"<?xml version="1.0"?>
        <sm:urlset xmlns:sm="http://www.sitemaps.org/schemas/sitemap/0.9"
                   xmlns:image="http://www.google.com/schemas/sitemap-image/1.1">
        <!-- <sm:url><sm:loc>https://ex.com/gone</sm:loc></sm:url> -->
        <sm:url><image:image><image:loc>https://ex.com/pic.png</image:loc></image:image>
        <sm:loc>https://ex.com/real</sm:loc><sm:priority>0.9</sm:priority></sm:url>
        </sm:urlset>"#;
        let sm = parse_sitemap(xml);
        assert_eq!(sm.entries.len(), 1, "{sm:?}");
        assert_eq!(sm.entries[0].loc, "https://ex.com/real");
        assert_eq!(sm.entries[0].priority, Some(0.9));
        let idx = r#"<sm:sitemapindex xmlns:sm="http://www.sitemaps.org/schemas/sitemap/0.9">
        <sm:sitemap><sm:loc>https://ex.com/s1.xml</sm:loc></sm:sitemap></sm:sitemapindex>"#;
        assert_eq!(parse_sitemap(idx).child_sitemaps,
                   vec!["https://ex.com/s1.xml".to_string()]);
    }
    #[test]
    fn index_and_plain_text() {
        let idx = "<sitemapindex><sitemap><loc>https://ex.com/s1.xml</loc></sitemap>\
                   <sitemap><loc>https://ex.com/s2.xml</loc></sitemap></sitemapindex>";
        assert_eq!(parse_sitemap(idx).child_sitemaps.len(), 2);
        let txt = parse_sitemap("https://ex.com/a\nhttps://ex.com/b\nnot a url\n");
        assert_eq!(txt.entries.len(), 2);
    }
}
