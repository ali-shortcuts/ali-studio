//! agent-ext-web — clean-room native Rust web-research tools (wave 21).
//!
//! Pattern-level inspiration from public crawler/research agents
//! (Crawl4AI Apache-2.0, browser-use MIT, Firecrawl/Skyvern AGPL-3.0 —
//! see docs/research-wave21/web-tools.md). No code copied from any of
//! them; no network access, no anti-bot/human-verification bypass.
//! Callers fetch pages themselves, only after `Robots::is_allowed`
//! permits it, honouring crawl-delay and site terms.

pub mod citation;
pub mod dedupe;
pub mod html;
pub mod markdown;
pub mod readability;
pub mod robots;
pub mod sitemap;
pub mod urlnorm;

pub use citation::{Citation, CitationLedger};
pub use readability::{extract, ExtractedPage};
pub use robots::{parse_robots, Robots};
pub use sitemap::{parse_sitemap, Sitemap, SitemapEntry};

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use urlnorm::{canonicalize, parse_url};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CrawlPlan {
    /// Canonical URLs the caller may fetch, highest priority first.
    pub queue: Vec<String>,
    /// URLs excluded by robots.txt (kept for audit, never fetched).
    pub blocked_by_robots: Vec<String>,
    pub crawl_delay_secs: Option<f64>,
    pub duplicates_removed: usize,
}

/// Build a polite crawl queue from seed URLs + sitemap entries: canonicalise,
/// dedupe, drop robots-disallowed paths, sort by sitemap priority (desc)
/// then URL. Same-host only when `restrict_host` is given.
pub fn plan_crawl(
    seeds: &[&str],
    sitemap: Option<&Sitemap>,
    robots: &Robots,
    agent: &str,
    restrict_host: Option<&str>,
    max_urls: usize,
) -> CrawlPlan {
    // Hosts compare in canonical form (lowercase, no FQDN root dot),
    // the same form parse_url produces.
    // Accept the forms callers actually pass: bare host, host:port,
    // or a bracketed IPv6 literal with/without port.
    let restrict_host = restrict_host.map(|h| {
        let h = h.trim().to_ascii_lowercase();
        let h = if let Some(rest) = h.strip_prefix('[') {
            match rest.split_once(']') {
                Some((addr, _)) => format!("[{}]",
                    addr.parse::<std::net::Ipv6Addr>()
                        .map(|a| a.to_string())
                        .unwrap_or_else(|_| addr.to_string())),
                None => h.clone(),
            }
        } else if let Some((host, port)) = h.rsplit_once(':') {
            if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) {
                host.to_string()
            } else { h.clone() }
        } else { h };
        h.trim_end_matches('.').to_string()
    });
    let mut seen: HashSet<String> = HashSet::new();
    let mut candidates: Vec<(f64, String)> = Vec::new();
    let mut duplicates = 0usize;
    let push = |url: String, priority: f64,
                    seen: &mut HashSet<String>,
                    candidates: &mut Vec<(f64, String)>,
                    duplicates: &mut usize| {
        if let Some(host) = &restrict_host {
            if parse_url(&url).map(|u| &u.host != host).unwrap_or(true) { return; }
        }
        if seen.insert(url.clone()) {
            candidates.push((priority, url));
        } else {
            *duplicates += 1;
        }
    };
    for seed in seeds {
        if let Some(u) = canonicalize(seed) {
            push(u, 1.0, &mut seen, &mut candidates, &mut duplicates);
        }
    }
    if let Some(sm) = sitemap {
        for entry in &sm.entries {
            // Never queue a sitemap loc verbatim: a Sitemap built or
            // deserialised outside parse_sitemap may carry
            // non-canonical, non-http(s) or unparseable locs, which
            // would bypass dedupe and get their robots check against
            // "/" instead of the real path. Invalid priority falls
            // back to the protocol default instead of poisoning sort.
            let Some(url) = canonicalize(&entry.loc) else { continue };
            let priority = entry.priority
                .filter(|p| p.is_finite() && (0.0..=1.0).contains(p))
                .unwrap_or(0.5);
            push(url, priority, &mut seen, &mut candidates, &mut duplicates);
        }
    }
    candidates.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal)
        .then_with(|| a.1.cmp(&b.1)));

    let mut queue = Vec::new();
    let mut blocked = Vec::new();
    for (_, url) in candidates {
        let path = parse_url(&url)
            .map(|u| match u.query {
                Some(q) => format!("{}?{}", u.path, q),
                None => u.path,
            })
            .unwrap_or_else(|| "/".into());
        if robots.is_allowed(agent, &path) {
            if queue.len() < max_urls { queue.push(url); }
        } else {
            blocked.push(url);
        }
    }
    CrawlPlan {
        queue,
        blocked_by_robots: blocked,
        crawl_delay_secs: robots.crawl_delay_secs(agent),
        duplicates_removed: duplicates,
    }
}

/// One-shot research pipeline over already-fetched pages:
/// extract -> dedupe (exact + near) -> citation ledger + combined Markdown
/// report with numbered sources. Fetching stays with the caller.
pub struct ResearchReport {
    pub pages: Vec<ExtractedPage>,
    pub ledger: CitationLedger,
    pub markdown: String,
    pub duplicates_dropped: usize,
}

pub fn build_report(fetched: &[(String, String)], accessed_at: &str) -> ResearchReport {
    let extracted: Vec<ExtractedPage> = fetched.iter()
        .map(|(url, html)| extract(html, url))
        .filter(|p| p.word_count > 0)
        .collect();
    let (kept, dropped) = dedupe::dedupe(extracted, |p| p.text.as_str(), 3);
    let mut ledger = CitationLedger::new();
    let mut markdown = String::new();
    let mut pages = Vec::new();
    for entry in kept {
        let page = entry.item;
        let id = ledger.record(&page.url, page.title.as_deref(), page.author.as_deref(),
                               page.published.as_deref(), accessed_at, &page.text)
            .unwrap_or(0);
        if let Some(title) = &page.title {
            // Page-controlled title: escape it so `[click](evil)`
            // or raw HTML in a title cannot inject into the report
            // (the bibliography already escaped its copy).
            markdown.push_str(&format!(
                "# {} [{}]\n\n", crate::markdown::escape_md(title), id));
        }
        markdown.push_str(&page.markdown);
        markdown.push('\n');
        pages.push(page);
    }
    markdown.push_str(&ledger.bibliography_markdown());
    ResearchReport { pages, ledger, markdown, duplicates_dropped: dropped }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn crawl_plan_respects_robots_and_dedupes() {
        let robots = parse_robots("User-agent: *\nDisallow: /admin/\nCrawl-delay: 1\n");
        let sm = parse_sitemap(
            "<urlset><url><loc>https://ex.com/a</loc><priority>0.9</priority></url>\
             <url><loc>https://ex.com/admin/panel</loc></url>\
             <url><loc>https://other.com/x</loc></url></urlset>");
        let plan = plan_crawl(
            &["https://ex.com/a?utm_source=ad", "https://ex.com/"],
            Some(&sm), &robots, "AliStudioBot", Some("ex.com"), 100);
        assert_eq!(plan.queue, vec!["https://ex.com/", "https://ex.com/a"]);
        assert_eq!(plan.blocked_by_robots, vec!["https://ex.com/admin/panel"]);
        assert_eq!(plan.crawl_delay_secs, Some(1.0));
        assert_eq!(plan.duplicates_removed, 1);
    }
    #[test]
    fn crawl_plan_canonicalises_sitemap_entries() {
        // Regression: sitemap locs were queued verbatim, so a Sitemap
        // built/deserialised outside parse_sitemap could put
        // non-canonical, non-http(s) or unparseable "URLs" in the
        // fetch queue, bypass dedupe against seeds, and get a robots
        // check against "/" instead of its real path. NaN priority
        // also made the sort order arbitrary.
        let robots = parse_robots("User-agent: *\nDisallow: /admin/\n");
        let entry = |loc: &str, priority: Option<f64>| SitemapEntry {
            loc: loc.into(), lastmod: None, changefreq: None, priority,
        };
        let sm = Sitemap {
            entries: vec![
                entry("HTTPS://EX.com:443/a?utm_source=x", Some(0.9)),
                entry("not a url", Some(1.0)),
                entry("ftp://ex.com/file", Some(1.0)),
                entry("https://ex.com:443/admin/panel?utm_source=x", Some(1.0)),
                entry("https://ex.com/low", Some(0.1)),
                entry("https://ex.com/nan", Some(f64::NAN)),
            ],
            child_sitemaps: Vec::new(),
        };
        let plan = plan_crawl(&["https://ex.com/a"], Some(&sm), &robots,
                              "AliStudioBot", Some("EX.com."), 100);
        assert_eq!(plan.queue,
                   vec!["https://ex.com/a", "https://ex.com/nan", "https://ex.com/low"],
                   "{plan:?}");
        assert_eq!(plan.blocked_by_robots, vec!["https://ex.com/admin/panel"]);
        assert_eq!(plan.duplicates_removed, 1);
    }
    #[test]
    fn report_pipeline_cites_and_dedupes() {
        let body = "<html><head><title>Story</title></head><body><article>\
            <p>This is a sufficiently long paragraph about the topic at hand, with \
            several sentences. It explains the background clearly. Readers can follow \
            the argument without difficulty at all.</p></article></body></html>";
        let fetched = vec![
            ("https://ex.com/story".to_string(), body.to_string()),
            ("https://mirror.com/story".to_string(), body.to_string()),
        ];
        let report = build_report(&fetched, "2026-12-25T00:00:00Z");
        assert_eq!(report.pages.len(), 1);
        assert_eq!(report.duplicates_dropped, 1);
        assert!(report.markdown.contains("# Story [1]"), "{}", report.markdown);
        assert!(report.markdown.contains("## Sources"));
    }
}
