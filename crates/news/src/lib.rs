//! News section (afghanistan-news backend/worker role), native Rust.
//!
//! Pipeline: SSRF-guarded fetch ([`fetch`]) -> RSS/Atom/RDF parse ->
//! canonicalize/dedup/cluster ([`normalize`], [`store`]) -> deterministic
//! topic/province classification ([`classify`]) -> JSONL store with
//! cursor pagination -> contract-shaped public API handlers ([`api`]).
//! OPML feed packs live in [`opml`]; orchestration in [`pipeline`].
//! Wave 20: the Android-equivalent reader is the installable PWA
//! ([`pwa`]) with native Web Push ([`webpush`], the FCM-equivalent
//! that needs no Firebase project) plus the FCM path ([`fcm`]) for a
//! future TWA/APK wrapper, all behind the mobile API ([`mobile`]).

pub mod admin;
pub mod api;
pub mod bundled;
pub mod console;
pub mod classify;
pub mod extract;
pub mod fcm;
pub mod fetch;
pub mod mobile;
pub mod monitor;
pub mod normalize;
pub mod opml;
pub mod options;
pub mod persist;
pub mod pipeline;
pub mod platform;
pub mod pwa;
pub mod simhash;
pub mod store;
pub mod webpush;
pub mod wire;
pub mod worker;

use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NewsItem {
    pub title: String,
    pub link: String,
    pub summary: String,
    pub source: String,
    pub category: String,
    pub fetched_ms: u128,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_url: Option<String>,
    /// Full article text when the feed ships it (`content:encoded`)
    /// or after opt-in extraction enrichment; `None` = summary only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_text: Option<String>,
    /// How `full_text` was obtained (`feed-content`, `json-ld`,
    /// `source-selector`, `dom-scoring`; see [`extract`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extraction_method: Option<String>,
}

fn strip_tags(s: &str) -> String {
    // Script/style bodies are code, not summary text.
    let mut cleaned = String::with_capacity(s.len());
    // ASCII-only lowercasing keeps byte indices aligned with `s`
    // (Unicode lowercasing can change byte length, e.g. U+0130).
    let lower = s.to_ascii_lowercase();
    let mut rest = s;
    let mut rest_lower = lower.as_str();
    loop {
        let script = rest_lower.find("<script");
        let style = rest_lower.find("<style");
        let (start, close) = match (script, style) {
            (Some(a), Some(b)) if a <= b => (a, "</script>"),
            (Some(a), None) => (a, "</script>"),
            (_, Some(b)) => (b, "</style>"),
            (None, None) => break,
        };
        cleaned.push_str(&rest[..start]);
        match rest_lower[start..].find(close) {
            Some(end) => {
                let skip = start + end + close.len();
                rest = &rest[skip..];
                rest_lower = &rest_lower[skip..];
            }
            None => {
                rest = "";
                break;
            }
        }
    }
    cleaned.push_str(rest);
    let s = cleaned.as_str();
    let mut out = String::new();
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    let out = decode_numeric_entities(&out);
    out.replace("&nbsp;", " ").replace("&amp;", "&").replace("&lt;", "<")
        .replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'")
        .replace("&apos;", "'").replace("&hellip;", "…")
        .replace("&mdash;", "—").replace("&ndash;", "–")
        .replace("&laquo;", "«").replace("&raquo;", "»")
        .replace("&zwnj;", "\u{200c}").replace("&zwj;", "\u{200d}")
        .split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `&#1234;` / `&#x6AF;` character references (common in fa/ps feeds
/// for ZWNJ and Arabic-script letters) -> the actual char.
fn decode_numeric_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.find("&#") {
        out.push_str(&rest[..start]);
        let tail = &rest[start + 2..];
        let Some(end) = tail.find(';') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let code = &tail[..end];
        let parsed = code
            .strip_prefix(['x', 'X'])
            .map(|hex| u32::from_str_radix(hex, 16))
            .unwrap_or_else(|| code.parse::<u32>());
        match parsed.ok().and_then(char::from_u32) {
            Some(c) => out.push(c),
            None => out.push_str(&rest[start..start + 2 + end + 1]),
        }
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    out
}

/// First `<tag` whose name actually ends there (whitespace, `>` or
/// `/` next), so `<titlex>`, `<items>` or `<linkage>` never pose as
/// the real element and a later real element is still found
/// (wave 13: the first prefix match previously shadowed it).
fn find_tag_open(block: &str, tag: &str) -> Option<usize> {
    let open = format!("<{tag}");
    let mut offset = 0;
    while let Some(found) = block[offset..].find(&open) {
        let start = offset + found;
        let after = block[start + open.len()..].chars().next();
        if matches!(after, Some(c) if c.is_whitespace() || c == '>' || c == '/') {
            return Some(start);
        }
        offset = start + open.len();
    }
    None
}

fn tag_text(block: &str, tag: &str) -> String {
    // Handles <tag>...</tag>, namespaced tags, and CDATA.
    let Some(start) = find_tag_open(block, tag) else { return String::new() };
    let Some(gt) = block[start..].find('>') else { return String::new() };
    if block[start..start + gt].trim_end().ends_with('/') {
        return String::new(); // self-closing
    }
    let content_start = start + gt + 1;
    let close = format!("</{tag}>");
    let Some(end) = block[content_start..].find(&close) else { return String::new() };
    let raw = &block[content_start..content_start + end];
    let raw = raw.trim().strip_prefix("<![CDATA[").and_then(|r| r.strip_suffix("]]>"))
        .unwrap_or(raw.trim());
    strip_tags(raw)
}

fn first_tag(block: &str, tags: &[&str]) -> String {
    for tag in tags {
        let v = tag_text(block, tag);
        if !v.is_empty() {
            return v;
        }
    }
    String::new()
}

/// Attribute value from the first `<tag … attr="…">` in `block`.
fn tag_attr(block: &str, tag: &str, attr: &str) -> Option<String> {
    let mut rest = block;
    loop {
        let start = find_tag_open(rest, tag)?;
        let end = rest[start..].find('>')? + start;
        let tag_text = &rest[start..end];
        for quote in ['"', '\''] {
            let needle = format!("{attr}={quote}");
            if let Some(i) = tag_text.find(&needle) {
                let value = &tag_text[i + needle.len()..];
                if let Some(j) = value.find(quote) {
                    let v = value[..j].replace("&amp;", "&");
                    if !v.is_empty() {
                        return Some(v);
                    }
                }
            }
        }
        rest = &rest[end + 1..];
    }
}

/// Atom link: prefer rel="alternate" (or no rel) over rel="self".
fn atom_link(block: &str) -> String {
    let mut fallback = String::new();
    let mut rest = block;
    while let Some(start) = find_tag_open(rest, "link") {
        let Some(gt) = rest[start..].find('>') else { break };
        let tag = &rest[start..start + gt];
        let href = ["href=\"", "href='"].iter().find_map(|needle| {
            tag.find(needle).and_then(|i| {
                let v = &tag[i + needle.len()..];
                v.find(needle.chars().last().unwrap()).map(|j| v[..j].replace("&amp;", "&"))
            })
        });
        if let Some(href) = href {
            if tag.contains("rel=\"alternate\"") || !tag.contains("rel=") {
                return href;
            }
            if fallback.is_empty() {
                fallback = href;
            }
        }
        rest = &rest[start + gt + 1..];
    }
    fallback
}

/// Every `<tag …>` opening-tag text in `block` (for typed-media
/// scans where the first occurrence may be audio/video and a later
/// one the image).
fn tag_open_texts<'a>(block: &'a str, tag: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut rest = block;
    while let Some(start) = find_tag_open(rest, tag) {
        let Some(gt) = rest[start..].find('>') else { break };
        out.push(&rest[start..start + gt]);
        rest = &rest[start + gt + 1..];
    }
    out
}

/// Attribute value inside one opening-tag text, attribute name
/// matched case-insensitively (`URL=`, `Type=` in the wild).
fn attr_in_tag(tag_text: &str, attr: &str) -> Option<String> {
    let lower = tag_text.to_ascii_lowercase();
    for quote in ['"', '\''] {
        let needle = format!("{attr}={quote}");
        // Attribute name must start at a boundary, so `data-url=`
        // never poses as `url=`.
        let mut from = 0;
        while let Some(rel) = lower[from..].find(&needle) {
            let i = from + rel;
            let boundary = i == 0
                || lower[..i].chars().next_back()
                    .map(|c| c.is_whitespace())
                    .unwrap_or(false);
            if boundary {
                let value = &tag_text[i + needle.len()..];
                if let Some(j) = value.find(quote) {
                    let v = value[..j].replace("&amp;", "&");
                    if !v.is_empty() {
                        return Some(v);
                    }
                }
            }
            from = i + needle.len();
        }
    }
    None
}

fn looks_like_image_url(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or(url).to_ascii_lowercase();
    [".jpg", ".jpeg", ".png", ".webp", ".gif", ".avif", ".bmp"]
        .iter()
        .any(|ext| path.ends_with(ext))
}

fn usable_image_ref(url: &str) -> bool {
    (url.starts_with("http://") || url.starts_with("https://") || url.starts_with('/'))
        && !url.starts_with("data:")
}

fn extract_image(block: &str, summary_html: &str) -> Option<String> {
    // Typed media first (wave 16): an audio/video enclosure or
    // media:content is NOT the article image — podcast feeds used
    // to store their .mp3 as image_url. A candidate qualifies by
    // type="image/…", medium="image", or (untyped) an image file
    // extension; media:thumbnail is an image by definition unless
    // typed otherwise.
    for tag in ["media:content", "media:thumbnail", "enclosure"] {
        for tag_text in tag_open_texts(block, tag) {
            let Some(url) = attr_in_tag(tag_text, "url") else { continue };
            if !usable_image_ref(&url) {
                continue;
            }
            let mime = attr_in_tag(tag_text, "type")
                .map(|t| t.to_ascii_lowercase())
                .unwrap_or_default();
            let medium = attr_in_tag(tag_text, "medium")
                .map(|t| t.to_ascii_lowercase())
                .unwrap_or_default();
            let is_image = mime.starts_with("image/")
                || medium == "image"
                || (mime.is_empty() && medium.is_empty()
                    && (tag == "media:thumbnail" || looks_like_image_url(&url)));
            if is_image {
                return Some(url);
            }
        }
    }
    // Atom enclosure link typed as an image.
    for tag_text in tag_open_texts(block, "link") {
        let rel = attr_in_tag(tag_text, "rel").unwrap_or_default();
        let mime = attr_in_tag(tag_text, "type")
            .map(|t| t.to_ascii_lowercase())
            .unwrap_or_default();
        if rel.eq_ignore_ascii_case("enclosure") && mime.starts_with("image/") {
            if let Some(url) = attr_in_tag(tag_text, "href") {
                if usable_image_ref(&url) {
                    return Some(url);
                }
            }
        }
    }
    // Summary <img>: src, lazy-load data-src variants, or the first
    // srcset candidate; 1x1 tracking pixels are not article images.
    for tag_text in tag_open_texts(summary_html, "img") {
        let width = attr_in_tag(tag_text, "width").unwrap_or_default();
        let height = attr_in_tag(tag_text, "height").unwrap_or_default();
        if width.trim() == "1" && height.trim() == "1" {
            continue;
        }
        for attr in ["src", "data-src", "data-lazy-src", "data-original"] {
            if let Some(url) = attr_in_tag(tag_text, attr) {
                if usable_image_ref(&url) {
                    return Some(url);
                }
            }
        }
        if let Some(srcset) = attr_in_tag(tag_text, "srcset") {
            if let Some(first) = srcset.split(',').next() {
                let url = first.split_whitespace().next().unwrap_or("");
                if usable_image_ref(url) {
                    return Some(url.to_string());
                }
            }
        }
    }
    None
}

/// Primary topic for a title/summary (contract category id, e.g.
/// `sports`, `economy`; `afghanistan` when nothing matches). Kept for
/// the original simple callers; full multi-topic classification with
/// confidence/origin is [`classify::classify_article`].
pub fn classify(title: &str, summary: &str) -> String {
    let cls = classify::classify_article(None, None, "", title, summary);
    // Keyword-only: the folder fallback would always say "afghanistan";
    // surface the strongest RULE topic instead.
    cls.categories
        .iter()
        .filter(|c| c.origin == "RULE")
        .max_by(|a, b| a.confidence.partial_cmp(&b.confidence).unwrap_or(std::cmp::Ordering::Equal))
        .map(|c| c.id.clone())
        .unwrap_or_else(|| "general".into())
}

/// Raw inner markup of `content:encoded`/`content`, paragraph-split
/// into plain text (block closers become blank lines). `None` when
/// the feed carries no body element.
fn feed_body_text(block: &str) -> Option<String> {
    for tag in ["content:encoded", "content"] {
        let open = format!("<{tag}");
        let Some(start) = block.find(&open) else { continue };
        let after = block[start + open.len()..].chars().next();
        if !matches!(after, Some(c) if c.is_whitespace() || c == '>' || c == '/') {
            continue;
        }
        let Some(gt) = block[start..].find('>') else { continue };
        if block[start..start + gt].trim_end().ends_with('/') {
            continue;
        }
        let content_start = start + gt + 1;
        let close = format!("</{tag}>");
        let Some(end) = block[content_start..].find(&close) else { continue };
        let raw = block[content_start..content_start + end].trim();
        let raw = raw
            .strip_prefix("<![CDATA[")
            .and_then(|r| r.strip_suffix("]]>"))
            .unwrap_or(raw);
        let marked = raw
            .replace("</p>", "\u{1}")
            .replace("</div>", "\u{1}")
            .replace("</li>", "\u{1}")
            .replace("<br>", "\u{1}")
            .replace("<br/>", "\u{1}")
            .replace("<br />", "\u{1}");
        let paragraphs: Vec<String> = marked
            .split('\u{1}')
            .map(strip_tags)
            .filter(|p| !p.is_empty())
            .collect();
        if !paragraphs.is_empty() {
            return Some(paragraphs.join("\n\n"));
        }
    }
    None
}

/// Hard caps for one parsed feed document. A hostile or broken
/// publisher cannot make parsing allocate without bound: items past
/// the cap are counted in [`FeedParseReport::truncated_items`].
pub const MAX_FEED_ITEMS: usize = 2000;
pub const MAX_TITLE_CHARS: usize = 1000;
pub const MAX_SUMMARY_CHARS: usize = 10_000;
pub const MAX_BODY_CHARS: usize = 200_000;

/// Parse outcome with diagnostics: what format was detected, how
/// many item blocks were seen/skipped/truncated. Feed health uses
/// this to tell an empty feed from a malformed one.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FeedParseReport {
    pub items: Vec<NewsItem>,
    /// `rss` | `atom` | `rdf` | `json-feed` | `sitemap` |
    /// `sitemap-index` | `unknown`
    pub format: String,
    pub seen_blocks: usize,
    pub skipped_blocks: usize,
    pub truncated_items: usize,
    /// `Some` when the body is not a usable feed document at all
    /// (unknown format, invalid JSON, or every item block
    /// unusable/truncated) — as opposed to a valid feed that simply
    /// has no items right now. Callers that report success/failure
    /// (CLI exit code, feed health) must treat this as an error,
    /// never as a silent empty success (wave 21).
    pub error: Option<String>,
}

fn cap_chars(text: String, max: usize) -> String {
    if text.chars().count() > max {
        text.chars().take(max).collect()
    } else {
        text
    }
}

/// Remove XML comments and DOCTYPE (incl. internal entity subset)
/// outside CDATA, so a commented-out or entity-declared fake
/// `<item>` never parses and entity-expansion payloads stay inert
/// text (this parser never expands custom entities).
pub(crate) fn strip_comments_and_doctype(xml: &str) -> String {
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    loop {
        let cdata = rest.find("<![CDATA[");
        let comment = rest.find("<!--");
        let doctype = rest.to_ascii_lowercase().find("<!doctype");
        let next = [cdata, comment, doctype].into_iter().flatten().min();
        let Some(start) = next else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        if Some(start) == cdata {
            match tail.find("]]>") {
                Some(end) => {
                    out.push_str(&tail[..end + 3]);
                    rest = &tail[end + 3..];
                }
                None => {
                    out.push_str(tail);
                    break;
                }
            }
        } else if Some(start) == comment {
            match tail.find("-->") {
                Some(end) => rest = &tail[end + 3..],
                None => break,
            }
        } else {
            // DOCTYPE: skip to '>' at bracket depth 0.
            let mut depth = 0i32;
            let mut consumed = tail.len();
            for (i, c) in tail.char_indices() {
                match c {
                    '[' => depth += 1,
                    ']' => depth -= 1,
                    '>' if depth <= 0 => {
                        consumed = i + 1;
                        break;
                    }
                    _ => {}
                }
            }
            rest = &tail[consumed..];
        }
    }
    out
}

/// Detect the feed format from the document shape (not the URL).
pub fn detect_feed_format(body: &str) -> &'static str {
    // A UTF-8 BOM is not whitespace; BOM-prefixed JSON/XML feeds
    // from real publishers must still detect (wave 13).
    let head = body.trim_start_matches('\u{feff}').trim_start();
    if head.starts_with('{') {
        return "json-feed";
    }
    let lower = head.chars().take(4096).collect::<String>().to_lowercase();
    if lower.contains("<sitemapindex") {
        "sitemap-index"
    } else if lower.contains("<urlset") {
        // Google News sitemaps and plain sitemaps: a real ingestion
        // source for publishers with no feed (wave 16).
        "sitemap"
    } else if lower.contains("<feed") && lower.contains("atom") {
        "atom"
    } else if lower.contains("<rdf") {
        "rdf"
    } else if lower.contains("<rss") || lower.contains("<channel") {
        "rss"
    } else if lower.contains("<feed") {
        "atom"
    } else {
        "unknown"
    }
}

fn parse_json_feed(body: &str, source: &str, base: &str) -> FeedParseReport {
    let mut report = FeedParseReport { format: "json-feed".into(), ..Default::default() };
    let value = match serde_json::from_str::<serde_json::Value>(body) {
        Ok(value) => value,
        Err(e) => {
            report.error = Some(format!("malformed_feed: invalid JSON feed ({e})"));
            return report;
        }
    };
    let Some(items) = value.get("items").and_then(|v| v.as_array()) else {
        report.error = Some("malformed_feed: JSON feed has no items array".into());
        return report;
    };
    let feed_title = value
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or(source)
        .to_string();
    for entry in items {
        report.seen_blocks += 1;
        if report.items.len() >= MAX_FEED_ITEMS {
            report.truncated_items += 1;
            continue;
        }
        let get_str = |keys: &[&str]| -> String {
            keys.iter()
                .find_map(|k| entry.get(k).and_then(|v| v.as_str()))
                .unwrap_or("")
                .trim()
                .to_string()
        };
        let title = cap_chars(strip_tags(&get_str(&["title"])), MAX_TITLE_CHARS);
        let raw_link = get_str(&["url", "external_url"]);
        let link = normalize::resolve_url(base, &raw_link);
        if title.is_empty() || link.is_empty() {
            report.skipped_blocks += 1;
            continue;
        }
        let mut summary = cap_chars(
            strip_tags(&get_str(&["summary"])),
            MAX_SUMMARY_CHARS,
        );
        let content_text = get_str(&["content_text"]);
        let content_html = get_str(&["content_html"]);
        let body_text = if !content_text.is_empty() {
            content_text
        } else if !content_html.is_empty() {
            let marked = content_html
                .replace("</p>", "\u{1}")
                .replace("</div>", "\u{1}")
                .replace("<br>", "\u{1}")
                .replace("<br/>", "\u{1}");
            marked
                .split('\u{1}')
                .map(strip_tags)
                .filter(|p| !p.is_empty())
                .collect::<Vec<_>>()
                .join("\n\n")
        } else {
            String::new()
        };
        let (full_text, extraction_method) =
            if extract::word_count(&body_text) >= 30
                && body_text.chars().count() > summary.chars().count() * 2
            {
                (
                    Some(cap_chars(body_text.clone(), MAX_BODY_CHARS)),
                    Some(extract::ExtractionMethod::FeedContent.as_str().to_string()),
                )
            } else {
                (None, None)
            };
        if summary.is_empty() {
            summary = match &full_text {
                Some(body) => body.chars().take(600).collect(),
                None => cap_chars(strip_tags(&body_text), MAX_SUMMARY_CHARS),
            };
        }
        let author = entry
            .get("authors")
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
            .and_then(|a| a.get("name"))
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .or_else(|| {
                entry
                    .get("author")
                    .and_then(|a| a.get("name"))
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
            });
        let image = get_str(&["image", "banner_image"]);
        report.items.push(NewsItem {
            category: classify(&title, &summary),
            title,
            link,
            summary,
            source: if source.is_empty()
                || source.starts_with("http://")
                || source.starts_with("https://")
            {
                feed_title.clone()
            } else {
                source.to_string()
            },
            fetched_ms: unified_core::now_ms(),
            guid: {
                // JSON Feed ids may be numbers; losing them loses
                // GUID dedup identity (wave 13). Bounded either way.
                let g = match entry.get("id") {
                    Some(serde_json::Value::String(s)) => s.trim().to_string(),
                    Some(serde_json::Value::Number(n)) => n.to_string(),
                    _ => String::new(),
                };
                let g = cap_chars(g, 512);
                if g.is_empty() { None } else { Some(g) }
            },
            published_ms: normalize::parse_date_ms(&get_str(&[
                "date_published",
                "date_modified",
            ])),
            author: author.map(|a| cap_chars(a, 200)).filter(|a| !a.is_empty()),
            image_url: if image.is_empty() {
                None
            } else {
                // A refused scheme resolves to empty: store no
                // image, never an empty-string URL.
                let resolved = normalize::resolve_url(base, &image);
                if resolved.is_empty() { None } else { Some(resolved) }
            },
            full_text,
            extraction_method,
        });
    }
    if report.items.is_empty() && report.skipped_blocks > 0 {
        report.error = Some(format!(
            "malformed_feed: all {} JSON feed items were unusable (missing title or link)",
            report.skipped_blocks
        ));
    }
    report
}

/// Title from a URL slug (`/news/herat-floods-kill-12` ->
/// `Herat floods kill 12`) for plain sitemaps that carry no
/// headline. `None` when the slug carries no story words (a bare
/// section/index URL is not an article).
fn slug_title(link: &str) -> Option<String> {
    let path = link.split(['?', '#']).next().unwrap_or(link);
    let segment = path.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    let segment = segment
        .strip_suffix(".html")
        .or_else(|| segment.strip_suffix(".htm"))
        .or_else(|| segment.strip_suffix(".php"))
        .unwrap_or(segment);
    let words: Vec<&str> = segment
        .split(['-', '_'])
        .filter(|w| !w.is_empty() && !w.chars().all(|c| c.is_ascii_digit()))
        .collect();
    if words.len() < 3 {
        return None;
    }
    let mut title = words.join(" ");
    if let Some(first) = title.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    (title.chars().count() >= 6).then_some(title)
}

/// Google News sitemap / plain sitemap (`<urlset>`) ingestion.
/// News sitemaps carry `news:title`, `news:publication_date`,
/// `news:name` and `image:loc`; plain sitemaps fall back to a
/// slug-derived title and `lastmod`. Same caps/diagnostics as
/// feed parsing. A `<sitemapindex>` yields no items (its child
/// sitemaps are separate fetches) but is reported by format so
/// health can tell it from a malformed body.
fn parse_sitemap(xml: &str, source: &str, base: &str) -> FeedParseReport {
    let format = detect_feed_format(xml);
    let mut report = FeedParseReport { format: format.into(), ..Default::default() };
    if format == "sitemap-index" {
        report.seen_blocks = xml.matches("<sitemap>").count()
            + xml.matches("<sitemap ").count();
        return report;
    }
    let mut rest = xml;
    while let Some(start) = find_tag_open(rest, "url") {
        let (block, advance) = match rest[start..].find("</url>") {
            Some(end) => (&rest[start..start + end], start + end + "</url>".len()),
            None => (&rest[start..], rest.len()),
        };
        report.seen_blocks += 1;
        if report.items.len() >= MAX_FEED_ITEMS {
            report.truncated_items += 1;
            rest = &rest[advance..];
            continue;
        }
        let link = normalize::resolve_url(base, &tag_text(block, "loc"));
        let mut title = cap_chars(
            first_tag(block, &["news:title", "title"]),
            MAX_TITLE_CHARS,
        );
        if title.is_empty() {
            title = slug_title(&link).unwrap_or_default();
        }
        if title.is_empty() || link.is_empty() {
            report.skipped_blocks += 1;
            rest = &rest[advance..];
            continue;
        }
        let summary = cap_chars(
            first_tag(block, &["description", "news:keywords"]),
            MAX_SUMMARY_CHARS,
        );
        let publisher = first_tag(block, &["news:name"]);
        let image = tag_text(block, "image:loc");
        report.items.push(NewsItem {
            category: classify(&title, &summary),
            title,
            link: link.clone(),
            summary,
            source: if !publisher.is_empty() {
                publisher
            } else {
                source.to_string()
            },
            fetched_ms: unified_core::now_ms(),
            guid: Some(link),
            published_ms: normalize::parse_date_ms(&first_tag(
                block,
                &["news:publication_date", "lastmod"],
            )),
            author: None,
            image_url: if image.is_empty() {
                None
            } else {
                let resolved = normalize::resolve_url(base, &image);
                if resolved.is_empty() { None } else { Some(resolved) }
            },
            full_text: None,
            extraction_method: None,
        });
        rest = &rest[advance..];
    }
    report
}

/// One feed advertised by an HTML page (`<link rel="alternate">`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredFeed {
    pub url: String,
    pub title: Option<String>,
    /// Advertised MIME type, lowercased (`application/rss+xml`, …).
    pub content_type: String,
}

/// Feed autodiscovery (wave 16): the RSS/Atom/JSON feeds an HTML
/// page advertises in `<link rel="alternate" type="…">`, resolved
/// against `base`, deduplicated, capped at 20. This is how an
/// operator-supplied homepage URL (or a feed URL that now serves
/// HTML) becomes an ingestible feed instead of a dead source.
/// Only http(s) results survive; the caller still runs every URL
/// through the SSRF guard before fetching.
pub fn discover_feed_links(html: &str, base: &str) -> Vec<DiscoveredFeed> {
    const FEED_TYPES: &[&str] = &[
        "application/rss+xml",
        "application/atom+xml",
        "application/feed+json",
        "application/json",
        "text/xml",
        "application/xml",
    ];
    let mut out: Vec<DiscoveredFeed> = Vec::new();
    // Bounded scan: discovery links live in <head>; a hostile page
    // cannot make this walk megabytes of body markup.
    let head: String = html.chars().take(256_000).collect();
    let lower = head.to_ascii_lowercase();
    let mut rest = head.as_str();
    let mut rest_lower = lower.as_str();
    while let Some(start) = rest_lower.find("<link") {
        let after = rest_lower[start + 5..].chars().next();
        if !matches!(after, Some(c) if c.is_whitespace() || c == '/' || c == '>') {
            rest = &rest[start + 5..];
            rest_lower = &rest_lower[start + 5..];
            continue;
        }
        let Some(gt) = rest[start..].find('>') else { break };
        let tag_text = &rest[start..start + gt];
        rest = &rest[start + gt + 1..];
        rest_lower = &rest_lower[start + gt + 1..];
        let rel = attr_in_tag(tag_text, "rel")
            .map(|r| r.to_ascii_lowercase())
            .unwrap_or_default();
        if !rel.split_whitespace().any(|t| t == "alternate") {
            continue;
        }
        let content_type = attr_in_tag(tag_text, "type")
            .map(|t| t.to_ascii_lowercase())
            .unwrap_or_default();
        let Some(href) = attr_in_tag(tag_text, "href") else { continue };
        let href_path = href.split(['?', '#']).next().unwrap_or("").to_ascii_lowercase();
        let feed_shaped_href = [".xml", ".rss", ".atom", ".json"]
            .iter()
            .any(|ext| href_path.ends_with(ext))
            || href_path.ends_with("/feed")
            || href_path.ends_with("/rss");
        if !FEED_TYPES.contains(&content_type.as_str()) && !feed_shaped_href {
            continue;
        }
        let url = normalize::resolve_url(base, &href);
        if url.is_empty() || out.iter().any(|f: &DiscoveredFeed| f.url == url) {
            continue;
        }
        out.push(DiscoveredFeed {
            url,
            title: attr_in_tag(tag_text, "title")
                .map(|t| cap_chars(strip_tags(&t), 200))
                .filter(|t| !t.is_empty()),
            content_type,
        });
        if out.len() >= 20 {
            break;
        }
    }
    out
}

/// Parse with diagnostics. See [`parse_feed`] for the simple form.
pub fn parse_feed_report(xml: &str, source: &str) -> FeedParseReport {
    parse_feed_report_with_base(xml, source, source)
}

/// [`parse_feed_report`] with an explicit base URL for relative
/// item links, distinct from the display `source` name.
pub fn parse_feed_report_with_base(xml: &str, source: &str, base: &str) -> FeedParseReport {
    let trimmed = xml.trim_start_matches('\u{feff}').trim_start();
    if trimmed.starts_with('{') {
        return parse_json_feed(trimmed, source, base);
    }
    let cleaned = strip_comments_and_doctype(xml);
    let xml = cleaned.as_str();
    if matches!(detect_feed_format(xml), "sitemap" | "sitemap-index") {
        return parse_sitemap(xml, source, base);
    }
    // Channel/feed title: the display source when the caller only
    // gave a feed URL (or nothing) — items must not carry a raw
    // URL as their publisher name (wave 16).
    let channel_title = {
        let head_end = [find_tag_open(xml, "item"), find_tag_open(xml, "entry")]
            .into_iter()
            .flatten()
            .min()
            .unwrap_or(xml.len());
        cap_chars(tag_text(&xml[..head_end], "title"), 200)
    };
    let item_source: String = if (source.is_empty()
        || source.starts_with("http://")
        || source.starts_with("https://"))
        && !channel_title.is_empty()
    {
        channel_title
    } else {
        source.to_string()
    };
    let mut report = FeedParseReport {
        format: detect_feed_format(xml).to_string(),
        ..Default::default()
    };
    // Skipped blocks from a shape that yielded no items still prove
    // the document had (broken) items; keep the count for the
    // malformed verdict below instead of resetting it away.
    let mut skipped_no_items = 0usize;
    let mut seen_no_items = 0usize;
    for (tag, close) in [("item", "</item>"), ("entry", "</entry>")] {
        let mut rest = xml;
        while let Some(start) = find_tag_open(rest, tag) {
            // An unclosed final block is salvaged when it still
            // carries a title and link (truncated publisher output
            // should not lose the last story silently).
            let (block, advance) = match rest[start..].find(close) {
                Some(end) => (&rest[start..start + end], start + end + close.len()),
                None => (&rest[start..], rest.len()),
            };
            report.seen_blocks += 1;
            if report.items.len() >= MAX_FEED_ITEMS {
                report.truncated_items += 1;
                rest = &rest[advance..];
                continue;
            }
            let title = cap_chars(tag_text(block, "title"), MAX_TITLE_CHARS);
            let mut link = tag_text(block, "link");
            if link.is_empty() {
                link = atom_link(block);
            }
            if link.is_empty() {
                // RDF items carry rdf:about on the item element itself.
                link = tag_attr(block, "item", "rdf:about").unwrap_or_default();
            }
            let guid = {
                let g = cap_chars(first_tag(block, &["guid", "id"]), 512);
                if g.is_empty() { None } else { Some(g) }
            };
            if link.is_empty() {
                // guid isPermaLink form: the guid is the URL.
                if let Some(g) = &guid {
                    if g.starts_with("http://") || g.starts_with("https://") {
                        link = g.clone();
                    }
                }
            }
            // Relative links resolve against the feed URL when the
            // caller passed one as `source`.
            let link = normalize::resolve_url(base, &link);
            let summary = cap_chars(
                first_tag(block, &["description", "summary"]),
                MAX_SUMMARY_CHARS,
            );
            // Long body shipped in-feed (`content:encoded` / Atom
            // `content`): keep as full text for clustering/search/
            // offline reading when it is materially longer than the
            // summary; summary falls back to its opening.
            let encoded = feed_body_text(block);
            let (full_text, extraction_method) = match encoded {
                Some(body)
                    if extract::word_count(&body) >= 30
                        && body.chars().count() > summary.chars().count() * 2 =>
                {
                    (
                        Some(cap_chars(body, MAX_BODY_CHARS)),
                        Some(extract::ExtractionMethod::FeedContent.as_str().to_string()),
                    )
                }
                _ => (None, None),
            };
            let summary = if summary.is_empty() {
                match &full_text {
                    Some(body) => body.chars().take(600).collect(),
                    None => cap_chars(
                        first_tag(block, &["content:encoded", "content"]),
                        MAX_SUMMARY_CHARS,
                    ),
                }
            } else {
                summary
            };
            if !title.is_empty() && !link.is_empty() {
                let published_raw = first_tag(
                    block,
                    &["pubDate", "published", "updated", "dc:date", "date"],
                );
                let author = {
                    let a = cap_chars(first_tag(block, &["dc:creator", "author", "creator"]), 200);
                    // Atom <author><name>…</name></author> flattens to the
                    // name via strip_tags; RSS "email (Name)" kept as-is.
                    if a.is_empty() { None } else { Some(a) }
                };
                report.items.push(NewsItem {
                    category: classify(&title, &summary),
                    title,
                    link,
                    summary,
                    source: item_source.clone(),
                    fetched_ms: unified_core::now_ms(),
                    guid,
                    published_ms: normalize::parse_date_ms(&published_raw),
                    author,
                    image_url: extract_image(block, block)
                        .map(|u| normalize::resolve_url(base, &u)),
                    full_text,
                    extraction_method,
                });
            } else {
                report.skipped_blocks += 1;
            }
            rest = &rest[advance..];
        }
        if !report.items.is_empty() {
            break;
        }
        // No items from this tag shape: reset counters for the next,
        // remembering what this shape saw.
        skipped_no_items = skipped_no_items.max(report.skipped_blocks);
        seen_no_items = seen_no_items.max(report.seen_blocks);
        report.seen_blocks = 0;
        report.skipped_blocks = 0;
        report.truncated_items = 0;
    }
    if report.items.is_empty() {
        report.skipped_blocks = report.skipped_blocks.max(skipped_no_items);
        report.seen_blocks = report.seen_blocks.max(seen_no_items);
        if report.format == "unknown" {
            report.error = Some(
                "malformed_feed: body is not an RSS/Atom/RDF/JSON feed document".into(),
            );
        } else if report.skipped_blocks > 0 {
            // Item/entry blocks existed but none carried a usable
            // title+link (e.g. a truncated document): that is a
            // broken feed, not an empty one.
            report.error = Some(format!(
                "malformed_feed: all {} {} item blocks were unusable or truncated",
                report.skipped_blocks, report.format
            ));
        }
    }
    report
}

/// Parse an RSS 2.0, Atom, RDF/RSS 1.0, or JSON Feed document into
/// items (pure, testable, no network). Extracts title/link/summary
/// plus guid, published date, author and image where the feed
/// provides them. Relative links resolve against `source` when it
/// is the feed URL. Diagnostics: [`parse_feed_report`].
pub fn parse_feed(xml: &str, source: &str) -> Vec<NewsItem> {
    parse_feed_report(xml, source).items
}

/// [`parse_feed`] that fails on a malformed document
/// ([`FeedParseReport::error`]) instead of returning a silent empty
/// list. A valid-but-empty feed is `Ok(vec![])`. This is the entry
/// point a CLI must use so `news parse bad.xml` exits non-zero.
pub fn parse_feed_checked(xml: &str, source: &str) -> Result<Vec<NewsItem>, String> {
    let report = parse_feed_report(xml, source);
    match report.error {
        Some(error) => Err(error),
        None => Ok(report.items),
    }
}

/// Simple in-memory store (original API). Dedup is by canonical URL and
/// by title fingerprint, matching the pipeline's identity rules; for
/// persistence/clustering/pagination use [`store::NewsDb`].
#[derive(Default)]
pub struct NewsStore {
    pub items: Vec<NewsItem>,
    seen_urls: HashSet<String>,
    seen_titles: HashSet<String>,
}
impl NewsStore {
    pub fn ingest(&mut self, new_items: Vec<NewsItem>) -> usize {
        let mut added = 0;
        for item in new_items {
            let canonical = normalize::canonicalize_url(&item.link)
                .map(|(_, c)| c)
                .unwrap_or_else(|_| item.link.clone());
            let normalized = normalize::normalized_title(&item.title);
            let fingerprint = normalize::title_fingerprint(
                &normalized,
                item.published_ms.unwrap_or(item.fetched_ms as i64),
            );
            // Generic short titles are not identity (wave 13, same
            // rule as the store): URL dedup still applies.
            let title_is_identity = normalized.split_whitespace().count() >= 4;
            if self.seen_urls.contains(&canonical)
                || (title_is_identity && self.seen_titles.contains(&fingerprint))
            {
                continue;
            }
            self.seen_urls.insert(canonical);
            if title_is_identity {
                self.seen_titles.insert(fingerprint);
            }
            self.items.push(item);
            added += 1;
        }
        added
    }
    pub fn search(&self, needle: &str) -> Vec<&NewsItem> {
        let query = normalize::parse_search_query(needle);
        if query.is_empty() {
            return Vec::new();
        }
        self.items.iter()
            .filter(|i| {
                let haystack = normalize::search_fold(&format!(
                    "{} {} {} {}",
                    i.title,
                    i.summary,
                    i.category,
                    i.full_text.as_deref().unwrap_or("")
                ));
                query.tokens.iter().all(|t| {
                    normalize::search_alternatives(t)
                        .iter()
                        .any(|alt| haystack.contains(alt.as_str()))
                }) && query.phrases.iter().all(|p| haystack.contains(p.as_str()))
                    && !query.excluded.iter().any(|t| haystack.contains(t.as_str()))
                    && query.fuzzy.iter().all(|t| {
                        haystack
                            .split(|c: char| !c.is_alphanumeric())
                            .any(|w| normalize::within_one_edit(t, w))
                    })
                    && query.source.as_ref()
                        .map(|s| normalize::search_fold(&i.source).contains(s.as_str()))
                        .unwrap_or(true)
                    && query.category.as_ref()
                        .map(|c| &i.category == c)
                        .unwrap_or(true)
                    && (!query.has_image || i.image_url.is_some())
                    && (!query.has_full_text || i.full_text.is_some())
            })
            .collect()
    }
}

/// Fetch one feed (SSRF-guarded; see [`fetch`] for the https limitation)
/// and parse it. For conditional GET / pack ingestion use [`pipeline`].
pub fn fetch_feed(url: &str) -> Result<Vec<NewsItem>, String> {
    let resp = fetch::fetch_url(url, &fetch::FetchOptions::default())?;
    if resp.not_modified {
        return Ok(Vec::new());
    }
    parse_feed_checked(&resp.body, url)
}

/// [`fetch_feed`] recording failures into an explicit bug monitor.
pub fn fetch_feed_with_monitor(
    url: &str,
    monitor: &unified_core::bug_monitor::BugMonitor,
) -> Result<Vec<NewsItem>, String> {
    let resp = fetch::fetch_url_with_monitor(url, &fetch::FetchOptions::default(), monitor)?;
    if resp.not_modified {
        return Ok(Vec::new());
    }
    parse_feed_checked(&resp.body, url)
}

#[cfg(test)]
mod tests {
    use super::*;
    const RSS: &str = r#"<?xml version="1.0"?><rss><channel>
      <item><title><![CDATA[Afghanistan cricket wins]]></title>
      <link>https://example.af/1</link><description>Big match</description>
      <pubDate>Mon, 21 Dec 2026 06:30:00 GMT</pubDate><guid>g-1</guid>
      <media:content url="https://example.af/img1.jpg" medium="image"/></item>
      <item><title>Trade grows in Kabul</title><link>https://example.af/2</link>
      <description>Economy &amp; trade</description></item>
    </channel></rss>"#;

    #[test]
    fn parses_rss_and_classifies() {
        let items = parse_feed(RSS, "test");
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].category, "cricket");
        assert_eq!(items[1].category, "economy");
        assert_eq!(items[0].guid.as_deref(), Some("g-1"));
        assert!(items[0].published_ms.is_some());
        assert_eq!(items[0].image_url.as_deref(), Some("https://example.af/img1.jpg"));
    }

    #[test]
    fn parses_atom_and_rdf() {
        let atom = r#"<feed xmlns="http://www.w3.org/2005/Atom">
          <entry><title>Floods in Herat province</title>
          <link rel="self" href="https://b.af/feed.atom"/>
          <link rel="alternate" href="https://b.af/news/1"/>
          <summary>Water rising</summary>
          <published>2026-12-21T06:30:00Z</published><id>urn:1</id></entry>
        </feed>"#;
        let items = parse_feed(atom, "atom");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].link, "https://b.af/news/1");
        assert_eq!(items[0].category, "disasters");

        let rdf = r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
          <item rdf:about="https://c.af/story/9"><title>Road reopened in Bamyan</title>
          <link>https://c.af/story/9</link><description>Open again</description>
          <dc:date>2026-12-21T06:30:00Z</dc:date></item></rdf:RDF>"#;
        let items = parse_feed(rdf, "rdf");
        assert_eq!(items.len(), 1);
        assert!(items[0].published_ms.is_some());
    }

    #[test]
    fn dedup_by_canonical_url_and_title() {
        let mut store = NewsStore::default();
        assert_eq!(store.ingest(parse_feed(RSS, "t")), 2);
        assert_eq!(store.ingest(parse_feed(RSS, "t")), 0);
        assert_eq!(store.search("cricket").len(), 1);
        // Same story, tracking-param URL variant + retitled prefix: dup.
        let variant = RSS.replace("https://example.af/1", "https://www.example.af/1?utm_source=x")
            .replace("Afghanistan cricket wins", "Breaking: Afghanistan cricket wins");
        assert_eq!(store.ingest(parse_feed(&variant, "t")), 0);
    }
    #[test]
    fn numeric_entities_and_token_search() {
        let xml = r#"<rss><channel><item>
          <title>&#1587;&#x6CC;لاب در هرات</title>
          <link>https://a.af/9</link><description>کمک&#8204;های بشری</description>
        </item></channel></rss>"#;
        let items = parse_feed(xml, "t");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "سیلاب در هرات");
        let mut store = NewsStore::default();
        store.ingest(items);
        assert_eq!(store.search("هرات سيلاب").len(), 1);
        assert_eq!(store.search("کابل").len(), 0);
    }

    #[test]
    fn content_encoded_becomes_full_text() {
        let body = "<p>سیلاب شدید در ولایت هرات خسارات گسترده به بار آورد و دست کم دوازده نفر جان باختند. مقام های محلی گفتند که تیم های نجات به مناطق آسیب دیده اعزام شده اند.</p><p>باشندگان محل از کمبود آب آشامیدنی شکایت دارند و خواهان کمک فوری نهادهای امدادرسان شدند. اداره هواشناسی هشدار داده است که بارندگی ادامه خواهد یافت.</p>";
        let xml = format!(
            "<rss xmlns:content=\"http://purl.org/rss/1.0/modules/content/\"><channel><item>             <title>سیلاب در هرات</title><link>https://a.af/1</link>             <description>خلاصه کوتاه</description>             <content:encoded><![CDATA[{body}]]></content:encoded></item></channel></rss>"
        );
        let items = parse_feed(&xml, "t");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].summary, "خلاصه کوتاه");
        let full = items[0].full_text.as_deref().expect("full text kept");
        assert!(full.contains("سیلاب شدید") && full.contains("\n\n"), "{full}");
        assert_eq!(items[0].extraction_method.as_deref(), Some("feed-content"));
    }

    #[test]
    fn json_feed_relative_links_and_report() {
        let json = r#"{"version":"https://jsonfeed.org/version/1.1","title":"Fixture",
          "items":[{"id":"1","title":"Floods hit Herat city","url":"/story/1",
            "summary":"Rescue under way","date_published":"2026-12-21T06:30:00Z",
            "authors":[{"name":"A Reporter"}],"image":"/img/1.jpg"},
           {"id":"2","title":"","url":"https://e.af/2"}]}"#;
        let report = parse_feed_report(json, "https://e.af/feed.json");
        assert_eq!(report.format, "json-feed");
        assert_eq!(report.items.len(), 1);
        assert_eq!(report.skipped_blocks, 1);
        assert_eq!(report.items[0].link, "https://e.af/story/1");
        assert_eq!(report.items[0].image_url.as_deref(), Some("https://e.af/img/1.jpg"));
        assert_eq!(report.items[0].author.as_deref(), Some("A Reporter"));
        assert!(report.items[0].published_ms.is_some());
    }

    #[test]
    fn malformed_feeds_salvage_and_fake_items_ignored() {
        // Commented-out item + DOCTYPE entity subset must not parse;
        // unclosed final item with title+link is salvaged.
        let xml = r#"<?xml version="1.0"?>
        <!DOCTYPE rss [ <!ENTITY xxe "boom"> ]>
        <rss><channel>
        <!-- <item><title>Fake commented story here</title><link>https://e.af/fake</link></item> -->
        <item><title>Real story one from Herat</title><link>/story/1</link>
        <description>Text <script>alert(1)</script> more text</description></item>
        <item><title>Truncated final story from Kabul</title><link>https://e.af/2</link>
        </channel></rss>"#;
        let report = parse_feed_report(xml, "https://e.af/feed.xml");
        assert_eq!(report.format, "rss");
        assert_eq!(report.items.len(), 2, "{report:?}");
        assert_eq!(report.items[0].link, "https://e.af/story/1");
        assert!(!report.items[0].summary.contains("alert"), "{}", report.items[0].summary);
        assert!(report.items[1].title.contains("Truncated"));
        assert_eq!(detect_feed_format("<html><body>hi</body></html>"), "unknown");
        assert_eq!(parse_feed("not a feed at all", "x").len(), 0);
        assert_eq!(parse_feed("", "x").len(), 0);
    }

    #[test]
    fn wave21_malformed_feed_is_error_not_silent_empty() {
        // Probe fixture: truncated RSS must be an error (CLI rc != 0
        // via parse_feed_checked), distinct from a valid empty feed.
        let bad = "<rss><channel><item><title>broken";
        let report = parse_feed_report(bad, "bad.xml");
        assert!(report.items.is_empty());
        assert!(report.error.as_deref().unwrap().contains("malformed_feed"), "{report:?}");
        assert!(parse_feed_checked(bad, "bad.xml").is_err());
        for body in ["not a feed at all", "", "<html><body>bot wall</body></html>",
                     "{\"items\": [", "{\"version\":\"https://jsonfeed.org/version/1\"}",
                     "<rss><channel><item><title>Only a title</title></item></channel></rss>"] {
            assert!(parse_feed_checked(body, "x").is_err(), "{body:?} must be malformed");
        }
        // Valid but empty feeds stay Ok — empty is not malformed.
        for body in ["<rss><channel><title>Wire</title></channel></rss>",
                     "<feed xmlns=\"http://www.w3.org/2005/Atom\"><title>Wire</title></feed>",
                     "{\"version\":\"https://jsonfeed.org/version/1.1\",\"title\":\"Wire\",\"items\":[]}"] {
            assert_eq!(parse_feed_checked(body, "x").unwrap().len(), 0, "{body:?}");
        }
        assert_eq!(parse_feed_checked(RSS, "t").unwrap().len(), 2);
    }

    #[test]
    fn huge_feed_capped_with_truncation_count() {
        let mut xml = String::from("<rss><channel>");
        for i in 0..(MAX_FEED_ITEMS + 50) {
            xml.push_str(&format!(
                "<item><title>Story number {i} from Herat</title><link>https://e.af/{i}</link></item>"
            ));
        }
        xml.push_str("</channel></rss>");
        let report = parse_feed_report(&xml, "big");
        assert_eq!(report.items.len(), MAX_FEED_ITEMS);
        assert_eq!(report.truncated_items, 50);
        // Oversized title is capped, not stored whole.
        let long_title = "x".repeat(5000);
        let xml = format!(
            "<rss><channel><item><title>{long_title}</title><link>https://e.af/1</link></item></channel></rss>"
        );
        let items = parse_feed(&xml, "t");
        assert_eq!(items[0].title.chars().count(), MAX_TITLE_CHARS);
    }

    #[test]
    fn wave13_feed_resilience_bom_boundaries_and_json_ids() {
        // BOM-prefixed JSON Feed parses; numeric id is guid identity;
        // a refused image scheme stores no empty URL.
        let json = "\u{feff}{\"version\":\"https://jsonfeed.org/version/1.1\",\
            \"title\":\"Wire\",\"items\":[{\"id\":12345,\
            \"title\":\"Floods hit Herat city\",\"url\":\"https://e.af/1\",\
            \"image\":\"javascript:alert(1)\"}]}";
        assert_eq!(detect_feed_format(json), "json-feed");
        let items = parse_feed(json, "wire");
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].guid.as_deref(), Some("12345"));
        assert_eq!(items[0].image_url, None);
        // BOM-prefixed RSS still detects and parses.
        let rss = "\u{feff}<rss><channel><item><title>Floods hit Herat city</title>\
            <link>https://e.af/2</link></item></channel></rss>";
        assert_eq!(detect_feed_format(rss), "rss");
        assert_eq!(parse_feed(rss, "wire").len(), 1);
        // Prefix lookalikes do not shadow real elements: <items>
        // wrapper, <titlex> and <linkage> before the real fields.
        let rss = "<rss><channel><items>junk</items><item>\
            <titlex>Wrong headline here</titlex><title>Floods hit Herat city</title>\
            <linkage>https://wrong.example/</linkage><link>https://e.af/3</link>\
            </item></channel></rss>";
        let items = parse_feed(rss, "wire");
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].title, "Floods hit Herat city");
        assert_eq!(items[0].link, "https://e.af/3");
        // Flood-length guid/author are bounded at parse time.
        let rss = format!(
            "<rss><channel><item><title>Floods hit Herat city</title>\
             <link>https://e.af/4</link><guid>{}</guid>\
             <author>{}</author></item></channel></rss>",
            "g".repeat(5000), "a".repeat(5000));
        let items = parse_feed(&rss, "wire");
        assert_eq!(items[0].guid.as_ref().unwrap().chars().count(), 512);
        assert_eq!(items[0].author.as_ref().unwrap().chars().count(), 200);
    }

    #[test]
    fn wave16_sitemap_discovery_typed_media_and_channel_source() {
        // Google News sitemap: news:title/date/name + image:loc.
        let sitemap = r#"<?xml version="1.0" encoding="UTF-8"?>
        <urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9"
                xmlns:news="http://www.google.com/schemas/sitemap-news/0.9"
                xmlns:image="http://www.google.com/schemas/sitemap-image/1.1">
          <url><loc>https://e.af/news/herat-floods-1</loc>
            <news:news><news:publication><news:name>Example News</news:name>
            <news:language>fa</news:language></news:publication>
            <news:publication_date>2026-12-21T06:30:00Z</news:publication_date>
            <news:title>Floods hit Herat city center</news:title></news:news>
            <image:image><image:loc>https://e.af/img/herat.jpg</image:loc></image:image>
          </url>
          <url><loc>https://e.af/news/kabul-cricket-final-win</loc>
            <lastmod>2026-12-21</lastmod></url>
          <url><loc>https://e.af/news/</loc></url>
        </urlset>"#;
        let report = parse_feed_report(sitemap, "https://e.af/sitemap.xml");
        assert_eq!(report.format, "sitemap");
        assert_eq!(report.items.len(), 2, "{report:?}");
        assert_eq!(report.skipped_blocks, 1); // bare section URL
        assert_eq!(report.items[0].source, "Example News");
        assert_eq!(report.items[0].image_url.as_deref(), Some("https://e.af/img/herat.jpg"));
        assert!(report.items[0].published_ms.is_some());
        // Plain sitemap entry: slug-derived title + lastmod.
        assert_eq!(report.items[1].title, "Kabul cricket final win");
        assert!(report.items[1].published_ms.is_some());
        // Sitemap index: reported, no items.
        let index = "<sitemapindex><sitemap><loc>https://e.af/s1.xml</loc></sitemap>\
            <sitemap><loc>https://e.af/s2.xml</loc></sitemap></sitemapindex>";
        let report = parse_feed_report(index, "x");
        assert_eq!(report.format, "sitemap-index");
        assert_eq!(report.seen_blocks, 2);
        assert!(report.items.is_empty());

        // Autodiscovery: alternate feed links only, resolved, deduped.
        let html = r#"<html><head>
          <link rel="stylesheet" href="/style.css">
          <link rel="alternate" type="application/rss+xml" title="Main feed" href="/feed.xml">
          <LINK REL="alternate" TYPE="application/atom+xml" HREF="https://e.af/atom.xml">
          <link rel="alternate" type="text/html" href="/en/">
          <link rel="alternate" type="application/rss+xml" href="/feed.xml">
          <link rel="alternate" href="/rss">
          <link rel="alternate" type="application/rss+xml" href="javascript:alert(1)">
        </head><body>hi</body></html>"#;
        let found = discover_feed_links(html, "https://e.af/news/page");
        let urls: Vec<&str> = found.iter().map(|f| f.url.as_str()).collect();
        assert_eq!(
            urls,
            ["https://e.af/feed.xml", "https://e.af/atom.xml", "https://e.af/rss"],
            "{found:?}"
        );
        assert_eq!(found[0].title.as_deref(), Some("Main feed"));
        assert_eq!(found[0].content_type, "application/rss+xml");

        // Typed media: podcast enclosure is not the image; a later
        // typed image wins; lazy/data-src and srcset work; 1x1
        // tracking pixels are skipped.
        let rss = r#"<rss><channel><title>Example Wire</title>
          <item><title>Podcast episode about Herat floods</title>
            <link>https://e.af/pod/1</link>
            <enclosure url="https://e.af/pod/1.mp3" type="audio/mpeg"/>
            <media:content url="https://e.af/pod/cover.jpg" type="image/jpeg"/>
          </item>
          <item><title>Video report from Kabul market</title>
            <link>https://e.af/vid/2</link>
            <enclosure url="https://e.af/vid/2.mp4" type="video/mp4"/>
            <description><![CDATA[<img width="1" height="1" src="https://e.af/pixel.gif">
              <img data-src="/img/kabul.jpg">]]></description>
          </item>
          <item><title>Photo story from Bamyan valley</title>
            <link>https://e.af/pic/3</link>
            <description><![CDATA[<img srcset="/img/bamyan-400.jpg 400w, /img/bamyan-800.jpg 800w">]]></description>
          </item>
        </channel></rss>"#;
        let items = parse_feed(rss, "https://e.af/feed.xml");
        assert_eq!(items.len(), 3, "{items:?}");
        assert_eq!(items[0].image_url.as_deref(), Some("https://e.af/pod/cover.jpg"));
        assert_eq!(items[1].image_url.as_deref(), Some("https://e.af/img/kabul.jpg"));
        assert_eq!(items[2].image_url.as_deref(), Some("https://e.af/img/bamyan-400.jpg"));
        // Channel title is the display source, not the feed URL.
        assert!(items.iter().all(|i| i.source == "Example Wire"), "{items:?}");
    }
}
