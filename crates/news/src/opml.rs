//! OPML feed-pack support, province detection, and persistent storage.
//!
//! Feed packs (see afghanistan-news `feedpacks/*.opml`) are OPML 2.0
//! documents: folder `<outline>` elements (with a `categoryKey`) contain
//! self-closing feed outlines carrying `xmlUrl`, `title`/`text`, `htmlUrl`,
//! `language`, `scope`, `priority`, and `sourceType`. This module parses
//! that shape with no new dependencies (same hand-rolled approach as the
//! RSS/Atom parser in `lib.rs`), tags news items with the Afghan province
//! they mention (English or Dari names, plus provincial capitals), and
//! persists ingested items to a JSON file with link dedup across restarts.

use crate::normalize::fold_script;
use crate::NewsItem;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::Path;

// ---------------------------------------------------------------------------
// Feed pack model
// ---------------------------------------------------------------------------

/// One subscribable feed from an OPML pack.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FeedSource {
    /// Display title (`title` attribute, falling back to `text`).
    pub title: String,
    /// The RSS/Atom URL (`xmlUrl`, entity-unescaped).
    pub xml_url: String,
    /// Publisher home page (`htmlUrl`), when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html_url: Option<String>,
    /// Folder path from outermost to innermost, e.g.
    /// (fa/ps folder names). Empty for top-level feeds.
    #[serde(default)]
    pub folder: Vec<String>,
    /// `categoryKey` of the innermost enclosing folder, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// Pack-defined scope, e.g. `afghanistan`, `afghanistan-province`,
    /// `global`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
    /// Pack-defined `sourceType`, e.g. `validated-direct`,
    /// `aggregator-search`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_type: Option<String>,
}

impl FeedSource {
    /// Folder path joined for display/search, e.g. `"World / Breaking"`.
    pub fn folder_path(&self) -> String {
        self.folder.join(" / ")
    }
}

/// A parsed OPML feed pack.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct FeedPack {
    /// `<head><title>` of the pack, empty when absent.
    pub title: String,
    pub feeds: Vec<FeedSource>,
}

impl FeedPack {
    /// Drop later feeds whose `xml_url` was already seen (first wins,
    /// order preserved). Returns how many were removed.
    pub fn dedup(&mut self) -> usize {
        // Canonical identity: www/tracking/trailing-slash variants
        // of one feed count once, matching import behaviour.
        let mut seen: HashSet<String> = HashSet::new();
        let before = self.feeds.len();
        self.feeds.retain(|f| {
            let key = crate::normalize::canonicalize_url(&f.xml_url)
                .map(|(_, c)| c)
                .unwrap_or_else(|_| f.xml_url.trim().to_lowercase());
            seen.insert(key)
        });
        before - self.feeds.len()
    }

    /// Distinct folder paths (joined), in first-appearance order.
    pub fn folders(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for feed in &self.feeds {
            let path = feed.folder_path();
            if !path.is_empty() && !out.contains(&path) {
                out.push(path);
            }
        }
        out
    }

    pub fn by_category_key<'a>(&'a self, key: &str) -> Vec<&'a FeedSource> {
        self.feeds
            .iter()
            .filter(|f| f.category_key.as_deref() == Some(key))
            .collect()
    }

    pub fn by_language<'a>(&'a self, language: &str) -> Vec<&'a FeedSource> {
        self.feeds
            .iter()
            .filter(|f| f.language.as_deref() == Some(language))
            .collect()
    }

    pub fn by_scope<'a>(&'a self, scope: &str) -> Vec<&'a FeedSource> {
        self.feeds
            .iter()
            .filter(|f| f.scope.as_deref() == Some(scope))
            .collect()
    }

    /// Serialize the pack itself to JSON (for caching a parsed pack).
    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string_pretty(self).map_err(|e| format!("feed pack encode: {e}"))
    }

    pub fn from_json(json: &str) -> Result<FeedPack, String> {
        serde_json::from_str(json).map_err(|e| format!("feed pack decode: {e}"))
    }

    /// Export as OPML 2.0 preserving folder hierarchy, innermost
    /// `categoryKey`, and every feed attribute, so
    /// `parse_opml(&pack.to_opml()) == pack` (round-trip).
    pub fn to_opml(&self) -> String {
        fn esc(v: &str) -> String {
            // Strip characters XML 1.0 forbids outright.
            let v: String = v
                .chars()
                .filter(|c| (!c.is_control() || matches!(c, '\t' | '\n' | '\r'))
                        && !matches!(c, '\u{fffe}' | '\u{ffff}'))
                .collect();
            v.replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('"', "&quot;")
        }
        let mut out = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<opml version=\"2.0\">\n  <head><title>",
        );
        out.push_str(&esc(&self.title));
        out.push_str("</title></head>\n  <body>\n");
        // Open-folder stack (name, categoryKey); feeds emitted in
        // original order, folders closed/reopened as paths change.
        let mut stack: Vec<(String, Option<String>)> = Vec::new();
        for feed in &self.feeds {
            let desired: Vec<(String, Option<String>)> = feed
                .folder
                .iter()
                .enumerate()
                .map(|(i, name)| {
                    let key = if i + 1 == feed.folder.len() {
                        feed.category_key.clone()
                    } else {
                        None
                    };
                    (name.clone(), key)
                })
                .collect();
            let common = stack
                .iter()
                .zip(desired.iter())
                .take_while(|(a, b)| a == b)
                .count();
            while stack.len() > common {
                stack.pop();
                out.push_str(&format!("{}</outline>\n", "  ".repeat(stack.len() + 2)));
            }
            for (name, key) in &desired[common..] {
                let key_attr = key
                    .as_ref()
                    .map(|k| format!(" categoryKey=\"{}\"", esc(k)))
                    .unwrap_or_default();
                out.push_str(&format!(
                    "{}<outline text=\"{n}\" title=\"{n}\"{key_attr}>\n",
                    "  ".repeat(stack.len() + 2),
                    n = esc(name)
                ));
                stack.push((name.clone(), key.clone()));
            }
            let indent = "  ".repeat(stack.len() + 2);
            let mut line = format!(
                "{indent}<outline text=\"{t}\" title=\"{t}\" type=\"rss\" xmlUrl=\"{u}\"",
                t = esc(&feed.title),
                u = esc(&feed.xml_url)
            );
            // categoryKey also rides on the feed outline itself so a
            // top-level feed (no folder) round-trips its key.
            if let Some(key) = &feed.category_key {
                line.push_str(&format!(" categoryKey=\"{}\"", esc(key)));
            }
            for (name, value) in [
                ("htmlUrl", &feed.html_url),
                ("language", &feed.language),
                ("scope", &feed.scope),
                ("priority", &feed.priority),
                ("sourceType", &feed.source_type),
            ] {
                if let Some(v) = value {
                    line.push_str(&format!(" {name}=\"{}\"", esc(v)));
                }
            }
            line.push_str("/>\n");
            out.push_str(&line);
        }
        while stack.pop().is_some() {
            out.push_str(&format!("{}</outline>\n", "  ".repeat(stack.len() + 2)));
        }
        out.push_str("  </body>\n</opml>\n");
        out
    }

    /// Import OPML into this pack (merge): validates feed URLs
    /// (http/https with host), skips duplicates by canonical URL
    /// (www/tracking variants count once), fills empty titles from
    /// the host. `replace` clears existing feeds first.
    pub fn import_opml(&mut self, xml: &str, replace: bool) -> OpmlImportReport {
        let xml = if xml.len() > MAX_OPML_BYTES {
            let mut end = MAX_OPML_BYTES;
            while !xml.is_char_boundary(end) {
                end -= 1;
            }
            &xml[..end]
        } else {
            xml
        };
        let incoming = parse_opml(xml);
        if replace {
            self.feeds.clear();
            if !incoming.title.is_empty() {
                self.title = incoming.title.clone();
            }
        }
        let canon = |url: &str| {
            crate::normalize::canonicalize_url(url)
                .map(|(_, c)| c)
                .unwrap_or_else(|_| url.trim().to_lowercase())
        };
        let mut seen: HashSet<String> = self.feeds.iter().map(|f| canon(&f.xml_url)).collect();
        let mut report = OpmlImportReport {
            pack_title: incoming.title.clone(),
            ..Default::default()
        };
        for mut feed in incoming.feeds {
            report.seen += 1;
            // A fragment is never sent to the server and the fetch
            // guard refuses feed URLs carrying one; strip it on
            // import so the stored URL is the URL actually fetched.
            if let Some(hash) = feed.xml_url.find('#') {
                feed.xml_url.truncate(hash);
            }
            if crate::normalize::split_url(&feed.xml_url).is_err() {
                report.invalid += 1;
                report.invalid_urls.push(feed.xml_url.clone());
                continue;
            }
            if !seen.insert(canon(&feed.xml_url)) {
                report.duplicates += 1;
                continue;
            }
            if self.feeds.len() >= MAX_OPML_FEEDS {
                report.truncated += 1;
                continue;
            }
            if crate::fetch::check_url(&feed.xml_url, false).is_err() {
                report.blocked += 1;
                report.blocked_urls.push(feed.xml_url.clone());
            }
            if feed.title.trim().is_empty() {
                feed.title = crate::normalize::split_url(&feed.xml_url)
                    .map(|(_, host, _, _, _)| host)
                    .unwrap_or_else(|_| feed.xml_url.clone());
            }
            self.feeds.push(feed);
            report.added += 1;
        }
        report.total = self.feeds.len();
        report
    }
}

/// Outcome of [`FeedPack::import_opml`].
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct OpmlImportReport {
    pub pack_title: String,
    pub seen: usize,
    pub added: usize,
    pub duplicates: usize,
    pub invalid: usize,
    pub invalid_urls: Vec<String>,
    pub total: usize,
    /// Added feeds the SSRF guard will refuse at fetch time
    /// (private/localhost/metadata targets): imported so the
    /// operator can see and fix them, never silently fetched.
    #[serde(default)]
    pub blocked: usize,
    #[serde(default)]
    pub blocked_urls: Vec<String>,
    /// Feeds dropped by the pack size cap.
    #[serde(default)]
    pub truncated: usize,
}

/// Pack caps: a hostile OPML cannot allocate without bound.
pub const MAX_OPML_FEEDS: usize = 10_000;
pub const MAX_OPML_DEPTH: usize = 32;
pub const MAX_OPML_BYTES: usize = 8 << 20;

// ---------------------------------------------------------------------------
// OPML parsing
// ---------------------------------------------------------------------------

/// Unescape the XML entities that appear in OPML attribute values,
/// including numeric character references (`&#39;`, `&#x27;`).
fn unescape_xml(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let Some(semi) = tail.find(';') else {
            out.push_str(tail);
            return out;
        };
        // Entities are short; a far-away ';' means a bare '&'.
        if semi > 32 {
            out.push('&');
            rest = &tail[1..];
            continue;
        }
        let entity = &tail[1..semi];
        let decoded: Option<String> = match entity {
            "amp" => Some("&".into()),
            "lt" => Some("<".into()),
            "gt" => Some(">".into()),
            "quot" => Some("\"".into()),
            "apos" => Some("'".into()),
            _ => entity
                .strip_prefix("#x")
                .or_else(|| entity.strip_prefix("#X"))
                .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                .or_else(|| {
                    entity
                        .strip_prefix('#')
                        .and_then(|dec| dec.parse::<u32>().ok())
                })
                .and_then(char::from_u32)
                .map(|c| {
                    // XML 1.0 forbids most controls and the
                    // U+FFFE/U+FFFF noncharacters; a numeric ref
                    // must not smuggle them into titles/URLs.
                    if matches!(c, '\t' | '\n' | '\r')
                        || ('\u{20}'..='\u{d7ff}').contains(&c)
                        || ('\u{e000}'..='\u{fffd}').contains(&c)
                        || c >= '\u{10000}'
                    {
                        c.to_string()
                    } else {
                        "\u{fffd}".to_string()
                    }
                }),
        };
        match decoded {
            Some(text) => out.push_str(&text),
            // Unknown entity: keep it verbatim rather than dropping data.
            None => out.push_str(&tail[..=semi]),
        }
        rest = &tail[semi + 1..];
    }
    out.push_str(rest);
    out
}

/// Parse the attributes of one tag body (`name="value" name='value' ...`).
/// Attribute names are matched case-sensitively, as OPML defines them
/// (`xmlUrl`, `htmlUrl`, `categoryKey`).
fn parse_attrs(tag: &str) -> Vec<(String, String)> {
    let bytes = tag.as_bytes();
    let mut attrs = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        // Skip separators (whitespace and the self-closing '/').
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'/'
        {
            i += 1;
        }
        let name = &tag[name_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            // Valueless attribute: record empty and move on.
            if !name.is_empty() {
                attrs.push((name.to_string(), String::new()));
            }
            continue;
        }
        i += 1; // '='
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
            let quote = bytes[i];
            i += 1;
            let value_start = i;
            while i < bytes.len() && bytes[i] != quote {
                i += 1;
            }
            let value = &tag[value_start..i.min(tag.len())];
            if i < bytes.len() {
                i += 1; // closing quote
            }
            if !name.is_empty() {
                attrs.push((name.to_string(), unescape_xml(value)));
            }
            continue;
        }
        // Unquoted value (HTML-style exporters emit these): runs to
        // whitespace or the end of the tag body. A trailing '/' at
        // the very end of the body is the self-closing marker, not
        // part of the value (`xmlUrl=https://a.af/feed/>`).
        let value_start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = &tag[value_start..i];
        if i >= bytes.len() {
            value = value.strip_suffix('/').unwrap_or(value);
        }
        if !name.is_empty() && !value.is_empty() {
            attrs.push((name.to_string(), unescape_xml(value)));
        }
    }
    attrs
}

/// Like [`attr`] but a present-but-empty value stays `Some("")`, so
/// optional attributes round-trip through [`FeedPack::to_opml`]
/// exactly instead of silently becoming absent.
fn attr_raw<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(n, _)| n == name)
        .or_else(|| attrs.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)))
        .map(|(_, v)| v.as_str())
}

fn attr<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    // Real-world exporters vary case (xmlurl, XMLURL); OPML names
    // are matched case-insensitively, exact match preferred.
    attrs
        .iter()
        .find(|(n, _)| n == name)
        .or_else(|| attrs.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)))
        .map(|(_, v)| v.as_str())
        .filter(|v| !v.is_empty())
}

/// Find the `>` closing the tag that starts at `start` (the `<`),
/// ignoring `>` inside quoted attribute values.
fn tag_end(xml: &str, start: usize) -> Option<usize> {
    let bytes = xml.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = start;
    while i < bytes.len() {
        match quote {
            Some(q) if bytes[i] == q => quote = None,
            Some(_) => {}
            None if bytes[i] == b'"' || bytes[i] == b'\'' => quote = Some(bytes[i]),
            None if bytes[i] == b'>' => return Some(i),
            None => {}
        }
        i += 1;
    }
    None
}

/// `<head><title>` text, when the pack declares one.
fn head_title(xml: &str) -> String {
    let head_end = xml.find("<body").unwrap_or(xml.len());
    let head = &xml[..head_end];
    let mut from = 0;
    let start = loop {
        let Some(rel) = head[from..].find("<title") else {
            return String::new();
        };
        let at = from + rel;
        // Whole tag name only: <titles> is not the pack title.
        match head[at + "<title".len()..].chars().next() {
            Some(c) if c.is_whitespace() || c == '>' || c == '/' => break at,
            _ => from = at + "<title".len(),
        }
    };
    let Some(gt) = head[start..].find('>') else {
        return String::new();
    };
    if head[start..start + gt].trim_end().ends_with('/') {
        return String::new(); // self-closing <title/>
    }
    let content_start = start + gt + 1;
    let Some(end) = head[content_start..].find("</title>") else {
        return String::new();
    };
    let raw = head[content_start..content_start + end].trim();
    // CDATA content is literal: no entity unescaping inside it.
    if let Some(inner) = raw
        .strip_prefix("<![CDATA[")
        .and_then(|r| r.strip_suffix("]]>"))
    {
        return inner.trim().to_string();
    }
    unescape_xml(raw)
}

struct FolderFrame {
    name: String,
    category_key: Option<String>,
}

/// Parse an OPML feed pack. Folder outlines (no `xmlUrl`) nest; feed
/// outlines record their enclosing folder path and innermost
/// `categoryKey`. A container outline that also has an `xmlUrl` is both
/// a feed and a folder for its children. Malformed tails are ignored
/// rather than failing the whole pack; feeds are NOT deduplicated here
/// (call [`FeedPack::dedup`]) so callers can see the pack as authored.
pub fn parse_opml(xml: &str) -> FeedPack {
    // Commented-out outlines are not subscriptions.
    let xml_owned = crate::strip_comments_and_doctype(xml);
    let xml = xml_owned.as_str();
    let mut pack = FeedPack {
        title: head_title(xml),
        feeds: Vec::new(),
    };
    let mut stack: Vec<FolderFrame> = Vec::new();
    // Containers past MAX_OPML_DEPTH are not pushed; their closing
    // tags must be absorbed here, not pop real ancestors.
    let mut ignored_depth = 0usize;
    let mut rest = xml;
    loop {
        // Walk tag by tag: an <outline> quoted inside another
        // tag's attribute value is text, not a subscription, so
        // non-outline tags are skipped whole (quote-aware) rather
        // than searched through.
        let Some(lt) = rest.find('<') else { break };
        rest = &rest[lt..];
        // CDATA, processing instructions and comments hold text,
        // not outlines: a ghost <outline> inside one is not a
        // subscription.
        let shield = if rest.starts_with("<![CDATA[") {
            Some("]]>")
        } else if rest.starts_with("<?") {
            Some("?>")
        } else if rest.starts_with("<!--") {
            Some("-->")
        } else {
            None
        };
        if let Some(closer) = shield {
            match rest.find(closer) {
                Some(end) => {
                    rest = &rest[end + closer.len()..];
                    continue;
                }
                None => break, // unterminated shield swallows the tail
            }
        }
        if rest.starts_with("</outline>") {
            if ignored_depth > 0 {
                ignored_depth -= 1;
            } else {
                stack.pop();
            }
            rest = &rest["</outline>".len()..];
            continue;
        }
        // "<outline" must be a whole tag name, not e.g. "<outlines>".
        let is_outline = rest.starts_with("<outline")
            && matches!(
                rest["<outline".len()..].chars().next(),
                Some(c) if c.is_whitespace() || c == '/' || c == '>'
            );
        if !is_outline {
            match rest[1..].chars().next() {
                // Another element (open, close or declaration):
                // skip it whole so its attribute values are never
                // mistaken for markup.
                Some(c) if c.is_alphabetic() || matches!(c, '_' | '!' | '?' | '/') => {
                    let Some(end) = tag_end(rest, 0) else { break };
                    rest = &rest[end + 1..];
                }
                // A '<' that starts no tag is literal text.
                _ => rest = &rest[1..],
            }
            continue;
        }
        let start = 0;
        let Some(end) = tag_end(rest, start) else { break };
        let tag = &rest[start + "<outline".len()..end];
        let self_closing = tag.trim_end().ends_with('/');
        let attrs = parse_attrs(tag);
        let title = attr(&attrs, "title")
            .or_else(|| attr(&attrs, "text"))
            .unwrap_or("")
            .to_string();
        // Some exporters put the feed in `url` with type="rss".
        let xml_url = attr(&attrs, "xmlUrl").or_else(|| {
            let ty = attr(&attrs, "type").unwrap_or("");
            if ty.eq_ignore_ascii_case("rss") || ty.eq_ignore_ascii_case("atom") {
                attr(&attrs, "url")
            } else {
                None
            }
        });
        if let Some(xml_url) = xml_url {
            if pack.feeds.len() < MAX_OPML_FEEDS {
            pack.feeds.push(FeedSource {
                title: title.clone(),
                xml_url: xml_url.to_string(),
                html_url: attr_raw(&attrs, "htmlUrl").map(str::to_string),
                folder: stack.iter().map(|f| f.name.clone()).collect(),
                category_key: stack
                    .iter()
                    .rev()
                    .find_map(|f| f.category_key.clone())
                    .or_else(|| attr_raw(&attrs, "categoryKey").map(str::to_string)),
                language: attr_raw(&attrs, "language").map(str::to_string),
                scope: attr_raw(&attrs, "scope").map(str::to_string),
                priority: attr_raw(&attrs, "priority").map(str::to_string),
                source_type: attr_raw(&attrs, "sourceType").map(str::to_string),
            });
            }
        }
        if !self_closing {
            if stack.len() < MAX_OPML_DEPTH {
                // Container: folder for whatever nests inside (also
                // when it carried its own xmlUrl above). Depth is
                // capped so a nesting bomb cannot grow folder paths
                // without bound.
                stack.push(FolderFrame {
                    name: title,
                    category_key: attr_raw(&attrs, "categoryKey").map(str::to_string),
                });
            } else {
                ignored_depth += 1;
            }
        }
        rest = &rest[end + 1..];
    }
    pack
}

// ---------------------------------------------------------------------------
// Afghanistan province detection (34 provinces, English + Dari)
// ---------------------------------------------------------------------------

/// (canonical English name, aliases). Aliases include common English
/// spellings, the Dari/Pashto names, and the provincial capital when it differs
/// from the province name (Jalalabad -> Nangarhar, Mazar-e-Sharif ->
/// Balkh, ...). English aliases are matched case-insensitively on word
/// boundaries; Dari/Pashto aliases on letter boundaries (yeh suffix ok).
pub fn provinces() -> &'static [(&'static str, &'static [&'static str])] {
    static TABLE: std::sync::OnceLock<Vec<(&'static str, &'static [&'static str])>> =
        std::sync::OnceLock::new();
    TABLE.get_or_init(|| vec![
    ("Badakhshan", unified_core::encoded_text::dwords("c7c4c1c4cecdd6cdc4cbafc3c4dcdfc4c7c4c1afc3c4ccdfc4c7c4c1af7d0d7d0a7d0b7d117d027c23af7c247e297d134725297d077d0d7d027d0aaf7c247e297d13857d077d0d7d027d0a")),
    ("Badghis", unified_core::encoded_text::dwords("c7c4c1c2cdccd6afd4c4c9c488c085cbc4d2afd4c4c9c485cc85cbc4d2af7d0d7d027d0a7d1f7e297d16af7c277c217d1c7c22857c237c2d")),
    ("Baghlan", unified_core::encoded_text::dwords("c7c4c2cdc9c4cbafd5d0c988c085cecdd0c8d7ccafd5d0c9cc85cecdd0c8d7ccaf7d0d7d1f7c217d027c23af7c1b7c217d0b7c207d147e29")),
    ("Balkh", unified_core::encoded_text::dwords("c7c4c9cecdafc8c4dfc4d788c088d6cdc4d7ccc3afc8c4dfc4d788cc88d6cdc4d7ccc3afc8c4dfc4d785d6cdc4d7ccc3af7d0d7c217d0baf7c207d177d027d147d117d147e297c24af7c207d177d027d14857d117d147e297c24")),
    ("Bamyan", unified_core::encoded_text::dwords("c7c4c8dcc4cbafc7c4c8ccdcc4cbaf7d0d7d027c207e297d027c23")),
    ("Daykundi", unified_core::encoded_text::dwords("c1c4dcced0cbc1ccafc1c4ccced0cbc1ccafcbccc9ccaf7d0a7d027e297f0c7c237d0a7e29af7c237e297c217e29")),
    ("Farah", unified_core::encoded_text::dwords("c3c4d7c4cdaf7c247d147d027c22")),
    ("Faryab", unified_core::encoded_text::dwords("c3c4d7dcc4c7afc8c4dcc8c4cbc4afc8c4ccc8c4cbc4af7c247d027d147e297d027d0daf7c207e297c207c237c22")),
    ("Ghazni", unified_core::encoded_text::dwords("c2cdc4dfcbccaf7d1f7d177c237e29af7d1f7d177c237c2f")),
    ("Ghor", unified_core::encoded_text::dwords("c2cdcad7afc6cdc4c2cdc6cdc4d7c4cbafc3ccd7cadfcecacdaf7d1f7c2d7d14af7f237d1f7f237d147d027c23af7c247e297d147c2d7d177f0c7c2d7c22")),
    ("Helmand", unified_core::encoded_text::dwords("cdc0c9c8c4cbc1afcdccc9c8c4cbc1afc9c4d6cdcec4d785c2c4cdafc9c4d6cdcec4d7c2c4cdaf7c227c217c207c237d0aaf7c217d117f0c7d147f0a7d027c22")),
    ("Herat", unified_core::encoded_text::dwords("cdc0d7c4d1afcdccd7c4d1af7c227d147d027d0f")),
    ("Jowzjan", unified_core::encoded_text::dwords("cfcad2dfcfc4cbafcfc4d2dfcfc4cbafd6cdc0c7c0d7c2cdc4cbafd6cdccc7c0d7c2cdc4cbaf7d097c2d7d177d097d027c23af7d117d0d7d147d1f7d027c23")),
    ("Kabul", unified_core::encoded_text::dwords("cec4c7d0c9af7f0c7d027d0d7c21")),
    ("Kandahar", unified_core::encoded_text::dwords("cec4cbc1c4cdc4d7afd4c4cbc1c4cdc4d7af7c277c237d0a7c227d027d14af7f0c7c237d0a7c227d027d14")),
    ("Kapisa", unified_core::encoded_text::dwords("cec4d5ccd6c4afcec4d5ccd6d6c4afc8c4cdc8d0c188c085d7c4d4ccafc8c4cdc8d0c185d7c4d4ccaf7f0c7d027c1b7e297d167d02af7c207d087c207c2d7d0a857d147d027c277e29")),
    ("Khost", unified_core::encoded_text::dwords("cecdcad6d1af7d0b7c2d7d167d0f")),
    ("Kunar", unified_core::encoded_text::dwords("ced0cbc4d7afc4d6c4c1c4c7c4c1af7f0c7c237d14af7f0c7c2d7c237f36af7d027d167d1c7d0a7d077d0d7d027d0aaf7d027d167d1c7d0a857d077d0d7d027d0a")),
    ("Kunduz", unified_core::encoded_text::dwords("ced0cbc1d0dfafd4d0cbc1d0dfaf7c277c237d0a7c2d7d17af7f0c7c237d0a7d17")),
    ("Laghman", unified_core::encoded_text::dwords("c9c4c2cdc8c4cbafc8cccdd1c4d7c9c4c8afc8c0cdd1c4d7c9c4c8af7c217d1f7c207d027c23af7c207c227d0f7d147c217d027c20")),
    ("Logar", unified_core::encoded_text::dwords("c9cac2c4d7afc9cad2c2c4d7afd5d0c988c085c4c9c4c8afd5d0c9cc85c4c9c4c8af7c217c2d7f0a7d14af7c1b7c21857d1c7c217c20")),
    ("Nangarhar", unified_core::encoded_text::dwords("cbc4cbc2c4d7cdc4d7afcfc4c9c4c9c4c7c4c1af7c237c237f0a7d147c227d027d14af7d097c217d027c214725297d077d0d7d027d0aaf7d097c217d027c21857d077d0d7d027d0aaf7c237c237f0e7d147c227d027d14")),
    ("Nimruz", unified_core::encoded_text::dwords("cbccc8d7d0dfafcbccc8d7cadfafdfc4d7c4cbcfaf7c237e297c207d147c2d7d17af7d177d147c237d09")),
    ("Nuristan", unified_core::encoded_text::dwords("cbd0d7ccd6d1c4cbafcbcacad7ccd6d1c4cbafd5c4d7d0cbaf7c237c2d7d147d167d0f7d027c23af7c1b7d027d147c2d7c23")),
    ("Paktia", unified_core::encoded_text::dwords("d5c4ced1ccc4afc2c4d7c1c0dfaf7c1b7f0c7d0f7e297d02af7f0a7d147d0a7e297d17")),
    ("Paktika", unified_core::encoded_text::dwords("d5c4ced1cccec4afd6cdc4d7c4cbc4afd6cdc4d7c4cbaf7c1b7f0c7d0f7e297f0c7d02af7d117d147c237c22")),
    ("Panjshir", unified_core::encoded_text::dwords("d5c4cbcfd6cdccd7afd5c4cbcfd6cdc0d7afc7c4dfc4d7c4ceaf7c1b7c237d097d117e297d14af7d0d7d027d177d027d147f0c")),
    ("Parwan", unified_core::encoded_text::dwords("d5c4d7d2c4cbafc6cdc4d7cccec4d7afc6cdc4d7cccec4d7ccaf7c1b7d147c2d7d027c23af7f237d027d147e297f0c7d027d14")),
    ("Samangan", unified_core::encoded_text::dwords("d6c4c8c4cbc2c4cbafc4dcc7c4ceafc4ccc7c4ceaf7d167c207c237f0a7d027c23af7d167c207c237f0e7d027c23af7d027e297d0d7f0c")),
    ("Sar-e Pol", unified_core::encoded_text::dwords("d6c4d788c085d5cac9afd6c4d788cc88d5d0c9afd6c4d7cc85d5d0c9afd6c4d7ccd5d0c9af7d167d147c1b7c21af7d167d14857c1b7c21")),
    ("Takhar", unified_core::encoded_text::dwords("d1c4cecdc4d7afd1c4c9cad4c4cbafd1c4c9d0d4c4cbaf7d0f7d0b7d027d14af7d0f7d027c217c277d027c23")),
    ("Uruzgan", unified_core::encoded_text::dwords("d0d7d0dfc2c4cbafcad7d0dfc2c4cbafd1c4d7cccbcecad1afd1c4d7cccb85cecad1af7d027d147d177f0a7d027c23af7d027d147d177f0e7d027c23af7d0f7d147e297c234725297f0c7c2d7d0faf7d0f7d147e297c23857f0c7c2d7d0f")),
    ("Wardak", unified_core::encoded_text::dwords("d2c4d7c1c4ceafc8c4ccc1c4cb85d2c4d7c1c4ceafc8c4ccc1c4cb85d6cdc4cdd7af7c207e297d0a7d027c23857c2d7d147d0a7f0caf7c207e297d0a7d027c23857c2d7d147d0a7f0eaf7c2d7d147d0a7f0caf7c2d7d147d0a7f0eaf7c207e297d0a7d027c234725297d117c227d14af7c207e297d0a7d027c23857d117c227d14")),
    ("Zabul", unified_core::encoded_text::dwords("dfc4c7d0c9afd4c4c9c4d1af7d177d027d0d7c21af7c277c217d027d0f")),
    ])
}

/// First position where `alias` occurs in `lower_text` (already
/// lowercased). ASCII aliases require non-letter boundaries so e.g.
/// "ghor" does not fire inside "Ghorband" (a district in Parwan) and
/// "khost" does not fire inside other words; Dari/Pashto aliases
/// match on letter boundaries too (adjectival yeh suffix allowed).
fn alias_position(lower_text: &str, alias: &str) -> Option<usize> {
    if !alias.is_ascii() {
        // Arabic-script aliases also need boundaries (wave 15): plain
        // substring matching fired Ghor inside the Pashto word for
        // "best/premier" and would fire other short province names
        // inside unrelated words. A following adjectival yeh is
        // allowed (Herati/Kabuli still name the province); any other
        // following letter means the alias is only a word fragment.
        let mut from = 0;
        while let Some(rel) = lower_text[from..].find(alias) {
            let start = from + rel;
            let end = start + alias.len();
            let before_ok = lower_text[..start]
                .chars()
                .next_back()
                .map(|c| !(c.is_alphanumeric() || c == '_'))
                .unwrap_or(true);
            let mut after = lower_text[end..].chars();
            let after_ok = match after.next() {
                None => true,
                Some(c) if !(c.is_alphanumeric() || c == '_') => true,
                Some(c) if matches!(c, '\u{6cc}' | '\u{64a}' | '\u{6d0}') => {
                    after
                        .next()
                        .map(|n| !(n.is_alphanumeric() || n == '_'))
                        .unwrap_or(true)
                }
                Some(_) => false,
            };
            if before_ok && after_ok {
                return Some(start);
            }
            from = start + alias.chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        }
        return None;
    }
    let mut from = 0;
    while let Some(rel) = lower_text[from..].find(alias) {
        let start = from + rel;
        let end = start + alias.len();
        let before_ok = lower_text[..start]
            .chars()
            .next_back()
            .map(|c| !(c.is_alphanumeric() || c == '_'))
            .unwrap_or(true);
        let after_ok = lower_text[end..]
            .chars()
            .next()
            .map(|c| !(c.is_alphanumeric() || c == '_'))
            .unwrap_or(true);
        if before_ok && after_ok {
            return Some(start);
        }
        from = start + 1;
    }
    None
}

/// All provinces mentioned in `text`, canonical English names, ordered
/// by first mention, each at most once.
pub fn provinces_in(text: &str) -> Vec<&'static str> {
    // Fold Arabic-script variants (yeh/kaf/teh, ZWNJ, tatweel) so
    // spelling Dari and Pashto text match the same aliases.
    let lower = fold_script(&text.to_lowercase());
    let mut hits: Vec<(usize, &'static str)> = Vec::new();
    for (name, aliases) in provinces() {
        let first = aliases
            .iter()
            .filter_map(|alias| alias_position(&lower, &fold_script(alias)))
            .min();
        if let Some(pos) = first {
            hits.push((pos, name));
        }
    }
    hits.sort_by_key(|(pos, _)| *pos);
    hits.into_iter().map(|(_, name)| name).collect()
}

/// The province a news item is about: title mentions win over summary
/// mentions; within one field, the earliest mention wins.
pub fn detect_province(title: &str, summary: &str) -> Option<&'static str> {
    provinces_in(title)
        .into_iter()
        .next()
        .or_else(|| provinces_in(summary).into_iter().next())
}

// ---------------------------------------------------------------------------
// Persistent JSON store
// ---------------------------------------------------------------------------

/// A stored news item plus its detected province (canonical English
/// name, `None` when no province is mentioned).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StoredNews {
    pub item: NewsItem,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub province: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct StoreFile {
    /// Format marker so future migrations can recognize old files.
    version: u32,
    items: Vec<StoredNews>,
}

const STORE_VERSION: u32 = 1;

/// News items persisted to a JSON file, deduplicated by link both when
/// ingesting and when loading (so a hand-edited or merged file cannot
/// reintroduce duplicates).
#[derive(Debug, Default)]
pub struct PersistentNewsStore {
    pub items: Vec<StoredNews>,
    seen: HashSet<String>,
}

/// Dedup identity for a stored link: canonical URL (www/tracking
/// variants of one story count once, matching feed-pack import).
/// `None` for an empty link: link-less items are distinct items,
/// not duplicates of each other.
fn link_key(link: &str) -> Option<String> {
    if link.trim().is_empty() {
        return None;
    }
    Some(
        crate::normalize::canonicalize_url(link)
            .map(|(_, c)| c)
            .unwrap_or_else(|_| link.trim().to_lowercase()),
    )
}

impl PersistentNewsStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Ingest items, tagging each with its detected province. Items
    /// whose link is already stored are skipped. Returns the number
    /// actually added.
    pub fn ingest(&mut self, new_items: Vec<NewsItem>) -> usize {
        let mut added = 0;
        for item in new_items {
            let fresh = match link_key(&item.link) {
                Some(key) => self.seen.insert(key),
                None => true,
            };
            if fresh {
                let province =
                    detect_province(&item.title, &item.summary).map(str::to_string);
                self.items.push(StoredNews { item, province });
                added += 1;
            }
        }
        added
    }

    /// Items tagged with `province` (canonical English name).
    pub fn by_province<'a>(&'a self, province: &str) -> Vec<&'a StoredNews> {
        self.items
            .iter()
            .filter(|s| s.province.as_deref() == Some(province))
            .collect()
    }

    /// Case-insensitive title/summary/category search, like
    /// `NewsStore::search` but over stored items.
    pub fn search<'a>(&'a self, needle: &str) -> Vec<&'a StoredNews> {
        let n = needle.to_lowercase();
        self.items
            .iter()
            .filter(|s| {
                s.item.title.to_lowercase().contains(&n)
                    || s.item.summary.to_lowercase().contains(&n)
                    || s.item.category == n
            })
            .collect()
    }

    /// Keep only the `max` most recently fetched items (by
    /// `fetched_ms`), dropping the rest from the dedup set too, so a
    /// pruned link can be ingested again later.
    pub fn retain_latest(&mut self, max: usize) {
        if self.items.len() <= max {
            return;
        }
        // On fetched_ms ties the most recently ingested wins, so
        // order by (fetched_ms, ingest index), not timestamp alone.
        let mut indexed: Vec<(usize, StoredNews)> =
            self.items.drain(..).enumerate().collect();
        indexed.sort_by_key(|(i, s)| (s.item.fetched_ms, *i));
        let keep_from = indexed.len() - max;
        self.items = indexed.drain(keep_from..).map(|(_, s)| s).collect();
        self.seen = self
            .items
            .iter()
            .filter_map(|s| link_key(&s.item.link))
            .collect();
    }

    /// Save atomically: write a sibling temp file, then rename over
    /// `path`, so a crash mid-write cannot corrupt the previous store.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let file = StoreFile {
            version: STORE_VERSION,
            items: self.items.clone(),
        };
        let json = serde_json::to_string_pretty(&file)
            .map_err(|e| format!("news store encode: {e}"))?;
        // Locked + atomic with a unique temp name: the previous
        // fixed `*.json.tmp` let two savers interleave/truncate
        // each other's temp file (wave 21).
        crate::persist::atomic_write(path, json.as_bytes())
            .map_err(|e| format!("news store save {}: {e}", path.display()))
    }

    /// Load a store saved by [`PersistentNewsStore::save`]. A missing
    /// file is an empty store (first run), not an error; a corrupt or
    /// unreadable file is an error so data loss is never silent.
    /// Duplicate links inside the file are dropped (first wins).
    pub fn load(path: &Path) -> Result<PersistentNewsStore, String> {
        let raw = match crate::persist::read_locked(path)
            .map_err(|e| format!("news store read {}: {e}", path.display()))?
        {
            Some(raw) => raw,
            None => return Ok(PersistentNewsStore::new()),
        };
        let file: StoreFile = serde_json::from_str(&raw)
            .map_err(|e| format!("news store decode {}: {e}", path.display()))?;
        if file.version != STORE_VERSION {
            // The marker exists so a future format is never silently
            // misread as this one (and data loss stays loud).
            return Err(format!(
                "news store {}: unsupported format version {} (expected {STORE_VERSION})",
                path.display(),
                file.version
            ));
        }
        let mut store = PersistentNewsStore::new();
        for stored in file.items {
            let fresh = match link_key(&stored.item.link) {
                Some(key) => store.seen.insert(key),
                None => true,
            };
            if fresh {
                store.items.push(stored);
            }
        }
        Ok(store)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Mirrors the real pack shape: Dari folder with categoryKey,
    // self-closing feeds, &amp;-escaped xmlUrl, optional attributes.
    const PACK: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<opml version="2.0">
  <head><title>Afghanistan + Global News Master v0.3</title></head>
  <body>
    <outline text="افغانستان | منابع خبری مستقیم" title="افغانستان | منابع خبری مستقیم" categoryKey="afghanistan-direct-news">
      <outline text="آریانا نیوز — دری" title="آریانا نیوز — دری" type="rss" xmlUrl="https://www.ariananews.af/fa/feed/" language="fa" sourceType="validated-direct" priority="high" scope="afghanistan" htmlUrl="https://www.ariananews.af/"/>
      <outline text="Kabul breaking" title="Kabul breaking" type="rss" xmlUrl="https://news.google.com/rss/search?q=Kabul&amp;hl=en-US&amp;gl=US" language="en" sourceType="aggregator-search" priority="high" scope="afghanistan" htmlUrl="https://news.google.com/"/>
    </outline>
    <outline text="جهان" title="جهان" categoryKey="world">
      <outline text="Breaking" title="Breaking" categoryKey="world-breaking">
        <outline text='Single quoted' type="rss" xmlUrl='https://example.com/feed.xml'/>
      </outline>
    </outline>
    <outline text="Top level" title="Top level" type="rss" xmlUrl="https://example.org/top.xml"/>
  </body>
</opml>"#;

    #[test]
    fn parses_pack_folders_and_feeds() {
        let pack = parse_opml(PACK);
        assert_eq!(pack.title, "Afghanistan + Global News Master v0.3");
        assert_eq!(pack.feeds.len(), 4);

        let dari = &pack.feeds[0];
        assert_eq!(dari.title, "آریانا نیوز — دری");
        assert_eq!(dari.xml_url, "https://www.ariananews.af/fa/feed/");
        assert_eq!(dari.html_url.as_deref(), Some("https://www.ariananews.af/"));
        assert_eq!(dari.folder, vec!["افغانستان | منابع خبری مستقیم"]);
        assert_eq!(dari.category_key.as_deref(), Some("afghanistan-direct-news"));
        assert_eq!(dari.language.as_deref(), Some("fa"));
        assert_eq!(dari.scope.as_deref(), Some("afghanistan"));
        assert_eq!(dari.priority.as_deref(), Some("high"));
        assert_eq!(dari.source_type.as_deref(), Some("validated-direct"));

        // &amp; in xmlUrl is unescaped back to a usable URL.
        assert_eq!(
            pack.feeds[1].xml_url,
            "https://news.google.com/rss/search?q=Kabul&hl=en-US&gl=US"
        );

        // Nested folders: full path, innermost categoryKey wins,
        // single-quoted attributes and text-only title both work.
        let nested = &pack.feeds[2];
        assert_eq!(nested.title, "Single quoted");
        assert_eq!(nested.folder, vec!["جهان", "Breaking"]);
        assert_eq!(nested.folder_path(), "جهان / Breaking");
        assert_eq!(nested.category_key.as_deref(), Some("world-breaking"));
        assert_eq!(nested.language, None);

        // Top-level feed has no folder.
        assert!(pack.feeds[3].folder.is_empty());
        assert_eq!(pack.feeds[3].category_key, None);

        assert_eq!(pack.by_language("fa").len(), 1);
        assert_eq!(pack.by_scope("afghanistan").len(), 2);
        assert_eq!(pack.by_category_key("world-breaking").len(), 1);
        assert_eq!(pack.folders().len(), 2);
    }

    #[test]
    fn pack_dedup_by_xml_url() {
        let xml = r#"<opml><body>
          <outline text="A" xmlUrl="https://x.example/feed"/>
          <outline text="B" xmlUrl="https://y.example/feed"/>
          <outline text="A again" xmlUrl="https://x.example/feed"/>
        </body></opml>"#;
        let mut pack = parse_opml(xml);
        assert_eq!(pack.feeds.len(), 3);
        assert_eq!(pack.dedup(), 1);
        assert_eq!(pack.feeds.len(), 2);
        assert_eq!(pack.feeds[0].title, "A"); // first wins
        assert_eq!(pack.dedup(), 0);
    }

    #[test]
    fn pack_json_roundtrip() {
        let pack = parse_opml(PACK);
        let back = FeedPack::from_json(&pack.to_json().unwrap()).unwrap();
        assert_eq!(pack, back);
    }

    #[test]
    fn empty_and_garbage_opml() {
        assert_eq!(parse_opml("").feeds.len(), 0);
        assert_eq!(parse_opml("not xml at all").feeds.len(), 0);
        // Folder with no feeds, unclosed tail: no panic, no feeds.
        let pack = parse_opml(r#"<opml><body><outline text="F"><outline text="x""#);
        assert_eq!(pack.feeds.len(), 0);
    }

    #[test]
    fn province_detection_english_and_dari() {
        assert_eq!(detect_province("Floods hit Herat city", ""), Some("Herat"));
        assert_eq!(detect_province("سیلاب در هرات", ""), Some("Herat"));
        assert_eq!(detect_province("خبر تازه از کابل", ""), Some("Kabul"));
        // Provincial capitals map to their province.
        assert_eq!(
            detect_province("Blast reported in Jalalabad", ""),
            Some("Nangarhar")
        );
        assert_eq!(
            detect_province("انفجار در جلال‌آباد", ""),
            Some("Nangarhar")
        );
        assert_eq!(
            detect_province("Market reopens in Mazar-e-Sharif", ""),
            Some("Balkh")
        );
        // Alternate spellings.
        assert_eq!(detect_province("Qandahar airport reopens", ""), Some("Kandahar"));
        assert_eq!(detect_province("Snow in Qunduz", ""), Some("Kunduz"));
        // Title beats summary; summary is the fallback.
        assert_eq!(
            detect_province("Aid convoy leaves Kabul", "bound for Kandahar"),
            Some("Kabul")
        );
        assert_eq!(
            detect_province("Aid convoy departs", "bound for Kandahar province"),
            Some("Kandahar")
        );
        assert_eq!(detect_province("Global markets rally", "stocks up"), None);
        // Pashto province names + Arabic-spelling Dari (ي/ك) fold.
        assert_eq!(detect_province("په کندهار کې چاودنه شوې ده", ""), Some("Kandahar"));
        assert_eq!(detect_province("په کونړ کې سېلاب راغلی", ""), Some("Kunar"));
        assert_eq!(detect_province("انفجار در كابل رخ داد", ""), Some("Kabul"));
        assert_eq!(detect_province("سيلاب در هرات خسارت زد", ""), Some("Herat"));
    }

    #[test]
    fn province_detection_boundaries_and_order() {
        // "ghor" must not fire inside "Ghorband" (Parwan district).
        assert_eq!(detect_province("Road to Ghorband reopened", ""), None);
        // Multiple mentions: earliest first, each once.
        assert_eq!(
            provinces_in("From Kabul to Herat, back to Kabul, then Kandahar"),
            vec!["Kabul", "Herat", "Kandahar"]
        );
        // Paktia and Paktika are distinct despite the shared prefix.
        assert_eq!(detect_province("Gardez, Paktia", ""), Some("Paktia"));
        assert_eq!(detect_province("Sharana, Paktika", ""), Some("Paktika"));
        assert_eq!(detect_province("پکتیکا", ""), Some("Paktika"));
        assert_eq!(provinces().len(), 34);
        // Wave 15: Arabic-script boundaries. The Pashto word for
        // "premier/best" contains Ghor as a fragment and must not
        // fire it; adjectival yeh still names the province; the
        // Pashto spelling of Nangarhar is an alias.
        assert_eq!(detect_province("د کرېکټ غوره ليګ پيلېږي", ""), None);
        assert_eq!(detect_province("تیم هراتی پیروز شد", ""), Some("Herat"));
        assert_eq!(detect_province("په ننګرهار کې پېښه", ""), Some("Nangarhar"));
    }

    fn item(title: &str, link: &str, fetched_ms: u128) -> NewsItem {
        NewsItem {
            title: title.to_string(),
            link: link.to_string(),
            summary: String::new(),
            source: "test".to_string(),
            category: "general".to_string(),
            fetched_ms,
            guid: None,
            published_ms: None,
            author: None,
            image_url: None,
            full_text: None,
            extraction_method: None,
        }
    }

    fn temp_path(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "unified-news-opml-test-{}-{name}.json",
            std::process::id()
        ))
    }

    #[test]
    fn store_save_load_roundtrip_with_dedup() {
        let path = temp_path("roundtrip");
        let _ = std::fs::remove_file(&path);

        // Missing file loads as an empty store.
        let mut store = PersistentNewsStore::load(&path).unwrap();
        assert!(store.is_empty());

        let batch = vec![
            item("Floods in Herat", "https://example.af/1", 100),
            item("سیلاب در کابل", "https://example.af/2", 200),
            item("Floods in Herat", "https://example.af/1", 300), // dup link
        ];
        assert_eq!(store.ingest(batch), 2);
        assert_eq!(store.by_province("Herat").len(), 1);
        assert_eq!(store.by_province("Kabul").len(), 1);
        store.save(&path).unwrap();

        // Reload: items and province tags survive; dedup still applies.
        let mut loaded = PersistentNewsStore::load(&path).unwrap();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded.items[0].province.as_deref(), Some("Herat"));
        assert_eq!(loaded.items[1].province.as_deref(), Some("Kabul"));
        assert_eq!(
            loaded.ingest(vec![item("Again", "https://example.af/1", 400)]),
            0
        );
        assert_eq!(
            loaded.ingest(vec![item("New in Balkh", "https://example.af/3", 400)]),
            1
        );
        assert_eq!(loaded.search("herat").len(), 1);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn store_load_dedups_and_rejects_corrupt() {
        let path = temp_path("corrupt");
        // Hand-written file with a duplicate link: first wins.
        let dup = r#"{"version":1,"items":[
          {"item":{"title":"A","link":"https://e.af/1","summary":"","source":"t","category":"general","fetched_ms":1}},
          {"item":{"title":"B","link":"https://e.af/1","summary":"","source":"t","category":"general","fetched_ms":2}}
        ]}"#;
        std::fs::write(&path, dup).unwrap();
        let store = PersistentNewsStore::load(&path).unwrap();
        assert_eq!(store.len(), 1);
        assert_eq!(store.items[0].item.title, "A");
        assert_eq!(store.items[0].province, None);

        std::fs::write(&path, "{not json").unwrap();
        assert!(PersistentNewsStore::load(&path).is_err());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn store_retain_latest() {
        let mut store = PersistentNewsStore::new();
        store.ingest(vec![
            item("old", "https://e.af/1", 100),
            item("mid", "https://e.af/2", 200),
            item("new", "https://e.af/3", 300),
        ]);
        store.retain_latest(2);
        assert_eq!(store.len(), 2);
        assert_eq!(store.items[0].item.title, "mid");
        assert_eq!(store.items[1].item.title, "new");
        // Pruned link may be ingested again.
        assert_eq!(store.ingest(vec![item("old", "https://e.af/1", 400)]), 1);
    }

    #[test]
    fn opml_export_import_roundtrip() {
        let pack = parse_opml(PACK);
        let exported = pack.to_opml();
        let back = parse_opml(&exported);
        assert_eq!(pack, back, "exported:\n{exported}");
        // Special chars + fa folder survive.
        let mut pack2 = FeedPack { title: "A & B <news>".into(), feeds: vec![] };
        let report = pack2.import_opml(
            r#"<opml><head><title>T</title></head><body>
              <outline text="هرات" categoryKey="provincial">
                <outline text="A &amp; B &quot;quoted&quot;" xmlUrl="https://x.af/feed?a=1&amp;b=2" language="fa"/>
                <outline text="dup www" xmlUrl="https://www.x.af/feed?a=1&amp;b=2&amp;utm_source=z"/>
                <outline text="bad" xmlUrl="ftp://nope/feed"/>
                <outline text="" xmlUrl="https://y.af/rss"/>
              </outline>
            </body></opml>"#,
            false,
        );
        assert_eq!(report.seen, 4);
        assert_eq!(report.added, 2, "{report:?}");
        assert_eq!(report.duplicates, 1);
        assert_eq!(report.invalid, 1);
        assert_eq!(pack2.feeds[1].title, "y.af"); // host fallback
        assert_eq!(parse_opml(&pack2.to_opml()), pack2);
        // Merge import is idempotent; replace swaps content.
        let again = pack2.import_opml(&pack2.clone().to_opml(), false);
        assert_eq!(again.added, 0);
        let replaced = pack2.import_opml(PACK, true);
        assert_eq!(replaced.added, 4);
        assert_eq!(pack2.title, "Afghanistan + Global News Master v0.3");
    }

    #[test]
    fn opml_case_variants_comments_and_blocked_import() {
        let xml = r#"<opml><body>
          <!-- <outline text="Ghost" xmlUrl="https://ghost.af/feed"/> -->
          <outline text="A" type="rss" XMLURL="https://a.af/feed"/>
          <outline text="B" type="rss" url="https://b.af/feed"/>
          <outline text="Local" type="rss" xmlUrl="http://127.0.0.1:8080/feed"/>
          <outline text="Dup" type="rss" xmlUrl="https://www.a.af/feed?utm_source=x"/>
        </body></opml>"#;
        let pack = parse_opml(xml);
        assert_eq!(pack.feeds.len(), 4, "{pack:?}");
        let mut imported = FeedPack::default();
        let report = imported.import_opml(xml, false);
        assert_eq!(report.added, 3, "{report:?}");
        assert_eq!(report.duplicates, 1);
        assert_eq!(report.blocked, 1, "localhost feed flagged, not hidden");
        assert!(report.blocked_urls[0].contains("127.0.0.1"));
        // Canonical dedup on the parsed pack too.
        let mut pack2 = pack.clone();
        assert_eq!(pack2.dedup(), 1);
    }

    #[test]
    fn opml_top_level_category_key_roundtrips() {
        let pack = FeedPack {
            title: "T".into(),
            feeds: vec![FeedSource {
                title: "Solo".into(),
                xml_url: "https://solo.af/feed".into(),
                html_url: None,
                folder: Vec::new(),
                category_key: Some("afghanistan".into()),
                language: Some("fa".into()),
                scope: None,
                priority: None,
                source_type: None,
            }],
        };
        assert_eq!(parse_opml(&pack.to_opml()), pack);
    }

    #[test]
    fn outline_inside_attribute_value_is_not_a_feed() {
        // A ghost outline quoted inside another tag's attribute
        // value (and a ghost closing tag likewise) is text, not a
        // subscription, and must not disturb the folder stack.
        let xml = r#"<opml><body>
          <outline text="Folder">
          <note data="<outline text='Ghost' xmlUrl='https://ghost.af/feed'/>"/>
          <note data="</outline>"/>
          <outline text="Real" xmlUrl="https://real.af/feed"/>
          </outline>
        </body></opml>"#;
        let pack = parse_opml(xml);
        assert_eq!(pack.feeds.len(), 1, "{pack:?}");
        assert_eq!(pack.feeds[0].title, "Real");
        assert_eq!(pack.feeds[0].folder, vec!["Folder"]);
    }

    #[test]
    fn unquoted_attribute_values_parse() {
        let xml = "<opml><body>\
          <outline text=Plain type=rss xmlUrl=https://a.af/feed/ />\
          <outline text=B xmlUrl=https://b.af/feed/>\
          </body></opml>";
        let pack = parse_opml(xml);
        assert_eq!(pack.feeds.len(), 2, "{pack:?}");
        assert_eq!(pack.feeds[0].title, "Plain");
        assert_eq!(pack.feeds[0].xml_url, "https://a.af/feed/");
        assert_eq!(pack.feeds[1].xml_url, "https://b.af/feed");
    }

    #[test]
    fn import_strips_feed_url_fragment() {
        let xml = r#"<opml><body>
          <outline text="A" xmlUrl="https://a.af/feed#section"/>
          <outline text="B" xmlUrl="https://b.af/feed?x=1#frag"/>
        </body></opml>"#;
        let mut pack = FeedPack::default();
        let report = pack.import_opml(xml, false);
        assert_eq!(report.added, 2, "{report:?}");
        assert_eq!(report.blocked, 0, "{report:?}");
        assert_eq!(pack.feeds[0].xml_url, "https://a.af/feed");
        assert_eq!(pack.feeds[1].xml_url, "https://b.af/feed?x=1");
    }
}

