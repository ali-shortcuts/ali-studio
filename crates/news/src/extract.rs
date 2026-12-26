//! Full-text article extraction (research
//! `docs/research/news-scanner-patterns.md` §2.4, top-1 priority):
//! cascade **JSON-LD `articleBody` -> per-source selector rules ->
//! DOM scoring**, falling back to the feed summary. Own native
//! implementation of the readability/trafilatura *patterns* — no
//! copied code, no new dependencies: a small tolerant HTML DOM
//! parser, a tiny CSS-selector subset, and paragraph scoring tuned
//! for fa/ps (fa/ps sentence punctuation, class/id hints for article
//! vs boilerplate text, ZWNJ-aware word counts).
//!
//! Extraction is for reading/search/clustering inside the tool, not
//! republishing. Fetching goes through the SSRF-guarded
//! [`crate::fetch`] path; callers own rate-limit/robots policy and
//! enrichment is opt-in (see `pipeline::enrich_article_full_text`),
//! never automatic per feed item.

use crate::fetch::{fetch_url, FetchOptions};
use crate::normalize::detect_language;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Hard caps so a hostile/huge page cannot blow up memory or time.
pub const MAX_HTML_BYTES: usize = 4 << 20;
const MAX_NODES: usize = 200_000;
const MAX_TEXT_CHARS: usize = 200_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExtractionMethod {
    JsonLd,
    SourceSelector,
    DomScoring,
    /// Long body shipped inside the feed itself (`content:encoded`).
    FeedContent,
    /// Body embedded in a page JSON blob (`__NEXT_DATA__` and kin).
    EmbeddedJson,
    /// Nothing extracted; the feed summary stands in.
    SummaryOnly,
}

impl ExtractionMethod {
    pub fn as_str(&self) -> &'static str {
        match self {
            ExtractionMethod::JsonLd => "json-ld",
            ExtractionMethod::SourceSelector => "source-selector",
            ExtractionMethod::DomScoring => "dom-scoring",
            ExtractionMethod::FeedContent => "feed-content",
            ExtractionMethod::EmbeddedJson => "embedded-json",
            ExtractionMethod::SummaryOnly => "summary-only",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtractedArticle {
    pub title: Option<String>,
    /// Paragraphs joined by blank lines.
    pub text: String,
    pub paragraphs: Vec<String>,
    pub word_count: usize,
    pub method: ExtractionMethod,
    pub author: Option<String>,
    /// Raw publisher date string (JSON-LD `datePublished`,
    /// `article:published_time`, `<time datetime>`); parse with
    /// [`crate::normalize::parse_date_ms`] if needed.
    pub published_raw: Option<String>,
    pub image_url: Option<String>,
    pub description: Option<String>,
    /// fa | ps | en | unknown, from page lang + script analysis.
    pub language: String,
}

#[derive(Debug, Clone)]
pub struct ExtractOptions {
    /// Per-source selector rules (tiny CSS subset, see
    /// [`parse_selector`]), tried in order after JSON-LD. This is the
    /// Miniflux-style scraper-rule hook: a source pack can pin e.g.
    /// `div.story-body` for a known outlet layout.
    pub selectors: Vec<String>,
    /// Minimum words for a cascade stage to accept its result.
    pub min_words: usize,
}

impl Default for ExtractOptions {
    fn default() -> Self {
        Self { selectors: Vec::new(), min_words: 30 }
    }
}

// ---------------------------------------------------------------------------
// Tiny tolerant HTML DOM (own implementation)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Node {
    tag: String, // lowercase; "#text" / "#root" for non-elements
    attrs: Vec<(String, String)>,
    children: Vec<usize>,
    parent: Option<usize>,
    text: String,
}

impl Node {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
    fn class_id(&self) -> String {
        format!(
            "{} {}",
            self.attr("class").unwrap_or(""),
            self.attr("id").unwrap_or("")
        )
        .to_lowercase()
    }
}

struct Dom {
    nodes: Vec<Node>,
}

const VOID_TAGS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta",
    "param", "source", "track", "wbr",
];
const RAW_TAGS: &[&str] = &["script", "style", "textarea", "title"];
/// Start tags that implicitly close an open `<p>`.
const P_CLOSERS: &[&str] = &[
    "address", "article", "aside", "blockquote", "div", "dl", "fieldset", "figure",
    "footer", "form", "h1", "h2", "h3", "h4", "h5", "h6", "header", "hr", "li",
    "main", "nav", "ol", "p", "pre", "section", "table", "ul",
];

fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let Some(semi) = tail.find(';').filter(|&j| j <= 12) else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let ent = &tail[1..semi];
        let decoded: Option<String> = if let Some(num) = ent.strip_prefix('#') {
            let parsed = num
                .strip_prefix(['x', 'X'])
                .map(|h| u32::from_str_radix(h, 16))
                .unwrap_or_else(|| num.parse::<u32>());
            parsed.ok().and_then(char::from_u32).map(|c| c.to_string())
        } else {
            match ent {
                "amp" => Some("&".into()),
                "lt" => Some("<".into()),
                "gt" => Some(">".into()),
                "quot" => Some("\"".into()),
                "apos" => Some("'".into()),
                "nbsp" => Some(" ".into()),
                "hellip" => Some("…".into()),
                "mdash" => Some("—".into()),
                "ndash" => Some("–".into()),
                "laquo" => Some("«".into()),
                "raquo" => Some("»".into()),
                "zwnj" => Some("\u{200c}".into()),
                "zwj" => Some("\u{200d}".into()),
                "copy" => Some("©".into()),
                "reg" => Some("®".into()),
                "trade" => Some("™".into()),
                "bull" => Some("•".into()),
                "middot" => Some("·".into()),
                "rsquo" => Some("’".into()),
                "lsquo" => Some("‘".into()),
                "rdquo" => Some("”".into()),
                "ldquo" => Some("“".into()),
                _ => None,
            }
        };
        match decoded {
            Some(d) => out.push_str(&d),
            None => out.push_str(&tail[..=semi]),
        }
        rest = &tail[semi + 1..];
    }
    out.push_str(rest);
    out
}

fn parse_attrs(raw: &str) -> Vec<(String, String)> {
    let mut attrs = Vec::new();
    let bytes: Vec<char> = raw.chars().collect();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_whitespace() || bytes[i] == '/') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let start = i;
        while i < bytes.len() && !bytes[i].is_whitespace() && bytes[i] != '=' && bytes[i] != '/' {
            i += 1;
        }
        if start == i {
            i += 1;
            continue;
        }
        let name: String = bytes[start..i].iter().collect::<String>().to_lowercase();
        while i < bytes.len() && bytes[i].is_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if i < bytes.len() && bytes[i] == '=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == '"' || bytes[i] == '\'') {
                let quote = bytes[i];
                i += 1;
                let vstart = i;
                while i < bytes.len() && bytes[i] != quote {
                    i += 1;
                }
                value = bytes[vstart..i].iter().collect();
                i = (i + 1).min(bytes.len());
            } else {
                let vstart = i;
                while i < bytes.len() && !bytes[i].is_whitespace() {
                    i += 1;
                }
                value = bytes[vstart..i].iter().collect();
            }
        }
        attrs.push((name, decode_entities(&value)));
    }
    attrs
}

fn parse_dom(html: &str) -> Dom {
    let html = if html.len() > MAX_HTML_BYTES {
        // Truncate on a char boundary; extraction caps apply anyway.
        let mut end = MAX_HTML_BYTES;
        while !html.is_char_boundary(end) {
            end -= 1;
        }
        &html[..end]
    } else {
        html
    };
    let mut dom = Dom {
        nodes: vec![Node {
            tag: "#root".into(),
            attrs: Vec::new(),
            children: Vec::new(),
            parent: None,
            text: String::new(),
        }],
    };
    let mut stack: Vec<usize> = vec![0];
    // ASCII-only: Unicode lowercasing can change byte length
    // (U+0130), which would shift every index taken from `lower`
    // when it is used to slice `html`.
    let lower = html.to_ascii_lowercase();
    let mut pos = 0usize;
    let push_node = |dom: &mut Dom, stack: &Vec<usize>, node: Node| -> usize {
        let id = dom.nodes.len();
        let parent = *stack.last().unwrap_or(&0);
        dom.nodes.push(Node { parent: Some(parent), ..node });
        dom.nodes[parent].children.push(id);
        id
    };
    while pos < html.len() && dom.nodes.len() < MAX_NODES {
        let Some(lt_rel) = html[pos..].find('<') else {
            let text = decode_entities(&html[pos..]);
            if !text.trim().is_empty() {
                push_node(&mut dom, &stack, Node {
                    tag: "#text".into(), attrs: Vec::new(), children: Vec::new(),
                    parent: None, text,
                });
            }
            break;
        };
        let lt = pos + lt_rel;
        if lt > pos {
            let text = decode_entities(&html[pos..lt]);
            if !text.trim().is_empty() {
                push_node(&mut dom, &stack, Node {
                    tag: "#text".into(), attrs: Vec::new(), children: Vec::new(),
                    parent: None, text,
                });
            }
        }
        let rest = &html[lt..];
        if rest.starts_with("<!--") {
            pos = match rest.find("-->") {
                Some(end) => lt + end + 3,
                None => html.len(),
            };
            continue;
        }
        if rest.starts_with("<!") || rest.starts_with("<?") {
            pos = match rest.find('>') {
                Some(end) => lt + end + 1,
                None => html.len(),
            };
            continue;
        }
        // Find tag end, respecting quoted attribute values.
        let mut gt = None;
        let mut quote: Option<char> = None;
        for (i, c) in rest.char_indices().skip(1) {
            match quote {
                Some(q) if c == q => quote = None,
                Some(_) => {}
                None if c == '"' || c == '\'' => quote = Some(c),
                None if c == '>' => {
                    gt = Some(i);
                    break;
                }
                None => {}
            }
        }
        let Some(gt) = gt else { break };
        let tag_raw = &rest[1..gt];
        pos = lt + gt + 1;
        if let Some(close) = tag_raw.strip_prefix('/') {
            let name = close.trim().split_whitespace().next().unwrap_or("").to_lowercase();
            // Pop to the matching open element; ignore stray closers.
            if let Some(idx) = stack.iter().rposition(|&id| dom.nodes[id].tag == name) {
                if idx > 0 {
                    stack.truncate(idx);
                }
            }
            continue;
        }
        let self_closing = tag_raw.trim_end().ends_with('/');
        let name_end = tag_raw
            .find(|c: char| c.is_whitespace() || c == '/')
            .unwrap_or(tag_raw.len());
        let name = tag_raw[..name_end].to_lowercase();
        if name.is_empty() || !name.chars().next().map(|c| c.is_alphabetic()).unwrap_or(false) {
            continue;
        }
        // Implicit closes: <p> before blocks, same-tag list/table cells.
        loop {
            let top = *stack.last().unwrap_or(&0);
            let top_tag = dom.nodes[top].tag.as_str();
            let implicit = (top_tag == "p" && P_CLOSERS.contains(&name.as_str()))
                || (top_tag == name && ["li", "tr", "td", "th", "dt", "dd", "option"].contains(&name.as_str()))
                || (top_tag == "head" && name == "body");
            if implicit && stack.len() > 1 {
                stack.pop();
            } else {
                break;
            }
        }
        let attrs = parse_attrs(&tag_raw[name_end..]);
        let id = push_node(&mut dom, &stack, Node {
            tag: name.clone(), attrs, children: Vec::new(), parent: None, text: String::new(),
        });
        if RAW_TAGS.contains(&name.as_str()) && !self_closing {
            // Raw content up to the matching close tag (JSON-LD lives here).
            let close_pat = format!("</{name}");
            let content_end = lower[pos..].find(&close_pat).map(|i| pos + i).unwrap_or(html.len());
            let raw_text = &html[pos..content_end];
            if !raw_text.trim().is_empty() {
                let tid = dom.nodes.len();
                dom.nodes.push(Node {
                    tag: "#text".into(), attrs: Vec::new(), children: Vec::new(),
                    parent: Some(id),
                    text: if name == "title" || name == "textarea" {
                        decode_entities(raw_text)
                    } else {
                        raw_text.to_string()
                    },
                });
                dom.nodes[id].children.push(tid);
            }
            pos = match lower[content_end..].find('>') {
                Some(i) => content_end + i + 1,
                None => html.len(),
            };
            continue;
        }
        if !self_closing && !VOID_TAGS.contains(&name.as_str()) {
            stack.push(id);
        }
    }
    dom
}

impl Dom {
    fn descendants(&self, root: usize) -> Vec<usize> {
        let mut out = Vec::new();
        let mut stack: Vec<usize> = self.nodes[root].children.iter().rev().copied().collect();
        while let Some(id) = stack.pop() {
            out.push(id);
            stack.extend(self.nodes[id].children.iter().rev().copied());
        }
        out
    }

    fn ancestors(&self, mut id: usize) -> Vec<usize> {
        let mut out = Vec::new();
        while let Some(parent) = self.nodes[id].parent {
            out.push(parent);
            id = parent;
        }
        out
    }

    /// Visible text of a subtree; script/style/noscript/svg excluded,
    /// `<br>` and block boundaries become spaces.
    fn text_of(&self, root: usize) -> String {
        let mut out = String::new();
        let mut stack: Vec<usize> = vec![root];
        while let Some(id) = stack.pop() {
            let node = &self.nodes[id];
            match node.tag.as_str() {
                "#text" => {
                    out.push_str(&node.text);
                    out.push(' ');
                }
                "script" | "style" | "noscript" | "svg" | "iframe" => {}
                "br" => out.push(' '),
                _ => stack.extend(node.children.iter().rev().copied()),
            }
            if out.len() > MAX_TEXT_CHARS {
                break;
            }
        }
        clean_inline(&out)
    }

    /// Text inside `<a>` descendants (link-density numerator).
    fn link_text_len(&self, root: usize) -> usize {
        self.descendants(root)
            .into_iter()
            .filter(|&id| self.nodes[id].tag == "a")
            .map(|id| self.text_of(id).chars().count())
            .sum()
    }

    fn find_all(&self, tag: &str) -> Vec<usize> {
        (0..self.nodes.len()).filter(|&id| self.nodes[id].tag == tag).collect()
    }
}

fn clean_inline(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn word_count(text: &str) -> usize {
    text.split_whitespace().count()
}

// ---------------------------------------------------------------------------
// Paragraph qualification (fa/ps/en boilerplate aware)
// ---------------------------------------------------------------------------

fn positive_hints() -> &'static [&'static str] {
    static TABLE: std::sync::OnceLock<Vec<&'static str>> =
        std::sync::OnceLock::new();
    TABLE.get_or_init(|| vec![
    "article", "content", "story", "post-body", "entry", "main-text", "body-text",
    "full-text", "news-text", unified_core::encoded_text::dw("7c207d0f7c23"), unified_core::encoded_text::dw("7d0b7d0d7d14"), unified_core::encoded_text::dw("7f0a7d177d027d147d11"), unified_core::encoded_text::dw("7c207d127c217d0d"), unified_core::encoded_text::dw("7d097d177d037e297d027d0f"), unified_core::encoded_text::dw("7d0f7c247d107e297c21"),
    ])
}
fn negative_hints() -> &'static [&'static str] {
    static TABLE: std::sync::OnceLock<Vec<&'static str>> =
        std::sync::OnceLock::new();
    TABLE.get_or_init(|| vec![
    "nav", "footer", "sidebar", "related", "comment", "share", "social", "promo",
    "advert", "banner", "menu", "breadcrumb", "newsletter", "popup", "modal",
    "cookie", "widget", "toolbar", "pagination", "tag-list", "author-box",
    unified_core::encoded_text::dw("7d0f7d0d7c217e297d1f"), unified_core::encoded_text::dw("7c207d147d0f7d0d7d12"), unified_core::encoded_text::dw("7d0a7e297d0a7f0a7d027c22"), unified_core::encoded_text::dw("7d027d117d0f7d147d027f0c"), unified_core::encoded_text::dw("7c207c237c2d"), unified_core::encoded_text::dw("7c1b7d027c237c2d7e297d16"), unified_core::encoded_text::dw("7c237d1d7d147d027d0f"),
    ])
}
fn boilerplate() -> &'static [&'static str] {
    static TABLE: std::sync::OnceLock<Vec<&'static str>> =
        std::sync::OnceLock::new();
    TABLE.get_or_init(|| vec![
    unified_core::encoded_text::dw("7d027d117d0f7d147d027f0c857f0a7d157d027d147e29"), unified_core::encoded_text::dw("7d027d117d0f7d147d027f0c4725297f0a7d157d027d147e29"), unified_core::encoded_text::dw("7d0a7c237d0d7d027c21857f0c7c237e297d0a"), unified_core::encoded_text::dw("7c227c207c22857d087c277c2d7c27857c207d087c247c2d7d1d"), unified_core::encoded_text::dw("7f0c7d027c1b7e29857d147d027e297d0f"),
    unified_core::encoded_text::dw("7d0d7e297d117d0f7d14857d0d7d0b7c2d7d027c237e297d0a"), unified_core::encoded_text::dw("7c207d127d027c217d0d857c207d147d0f7d0d7d12"), unified_core::encoded_text::dw("7d0a7e297d0a7f0a7d027c22857d0b7c2d7d0a857d147d02"), unified_core::encoded_text::dw("7c237d1d7d14857d117c207d02"), unified_core::encoded_text::dw("7d0f7d0d7c217e297d1f7d027d0f"),
    unified_core::encoded_text::dw("7d117d147e297f0c857e297e35857f0c7f367d03"), unified_core::encoded_text::dw("7c197c2d7c21857d087c277c2d7c237c22857d0b7c2d7c237d0a7c2f"), unified_core::encoded_text::dw("7c237c2d7d14857c2d7c217c2d7c217d03"), unified_core::encoded_text::dw("7d027f367c2d7c237d0a857c207d127d027c217d0d"),
    "share this", "subscribe", "sign up", "read more", "related stories",
    "all rights reserved", "advertisement", "sponsored", "follow us",
    "leave a comment", "copyright",
    ])
}

fn hint_score(class_id: &str) -> i64 {
    let mut score = 0i64;
    for h in positive_hints() {
        if class_id.contains(h) {
            score += 120;
        }
    }
    for h in negative_hints() {
        if class_id.contains(h) {
            score -= 200;
        }
    }
    score
}

/// Inside nav/footer/aside/form or a negatively-hinted container
/// (that carries no positive hint of its own).
fn in_boilerplate_container(dom: &Dom, id: usize, stop_at: Option<usize>) -> bool {
    for anc in dom.ancestors(id) {
        if Some(anc) == stop_at {
            break;
        }
        let node = &dom.nodes[anc];
        if ["nav", "footer", "aside", "form", "header"].contains(&node.tag.as_str()) {
            return true;
        }
        let ci = node.class_id();
        if negative_hints().iter().any(|h| ci.contains(h))
            && !positive_hints().iter().any(|h| ci.contains(h))
        {
            return true;
        }
    }
    false
}

fn is_boilerplate_paragraph(text: &str) -> bool {
    let lower = text.to_lowercase();
    let words = word_count(text);
    boilerplate().iter().any(|phrase| {
        lower.contains(phrase) && (words <= 25 || lower.starts_with(phrase))
    })
}

fn qualifies(text: &str) -> bool {
    let chars = text.chars().count();
    chars >= 35 && word_count(text) >= 7 && !is_boilerplate_paragraph(text)
}

/// Qualifying paragraphs under `root`: `<p>` first; when a layout has
/// no `<p>` (bare div text, common on older fa/ps outlets), long
/// direct-text blocks stand in. Deduplicated, document order.
fn paragraphs_in(dom: &Dom, root: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for id in dom.descendants(root) {
        let tag = dom.nodes[id].tag.as_str();
        // Subheads and pull-quotes are story structure, kept in
        // document order with a lower bar than body paragraphs.
        let structural = matches!(tag, "h2" | "h3" | "blockquote");
        if (!structural && tag != "p") || in_boilerplate_container(dom, id, Some(root)) {
            continue;
        }
        let text = dom.text_of(id);
        if structural {
            if text.chars().count() < 12 || word_count(&text) < 3
                || is_boilerplate_paragraph(&text)
            {
                continue;
            }
        } else if !qualifies(&text) {
            continue;
        }
        let total = text.chars().count().max(1);
        if dom.link_text_len(id) as f64 / total as f64 > 0.5 {
            continue; // link list dressed as a paragraph
        }
        if seen.insert(text.clone()) {
            out.push(text);
        }
    }
    if out.is_empty() {
        // Direct-text blocks: element whose own text children are long
        // and which contains no qualifying <p> descendant.
        for id in dom.descendants(root) {
            let node = &dom.nodes[id];
            if !["div", "section", "article", "main", "td", "li", "span"].contains(&node.tag.as_str())
                || in_boilerplate_container(dom, id, Some(root))
            {
                continue;
            }
            let direct: String = node
                .children
                .iter()
                .filter(|&&c| dom.nodes[c].tag == "#text")
                .map(|&c| dom.nodes[c].text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            let text = clean_inline(&direct);
            if qualifies(&text) && seen.insert(text.clone()) {
                out.push(text);
            }
        }
    }
    dedup_near_duplicate_paragraphs(out)
}

/// Drop paragraphs that repeat an earlier one with minor edits
/// (mobile/desktop copies, sticky summary boxes): token Jaccard
/// >= 0.85 against any kept paragraph. Bounded pairwise scan.
fn dedup_near_duplicate_paragraphs(paragraphs: Vec<String>) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    let mut kept_tokens: Vec<HashSet<String>> = Vec::new();
    for para in paragraphs.into_iter().take(200) {
        let tokens: HashSet<String> = crate::simhash::content_tokens(&para)
            .into_iter()
            .collect();
        let duplicate = !tokens.is_empty()
            && kept_tokens.iter().any(|other| {
                if other.is_empty() {
                    return false;
                }
                let shared = tokens.intersection(other).count() as f64;
                let union = tokens.union(other).count() as f64;
                shared / union >= 0.85
            });
        if !duplicate {
            kept.push(para);
            kept_tokens.push(tokens);
        }
    }
    kept
}

/// Extraction quality 0.0..=1.0 for editorial/health surfaces:
/// word count, paragraph structure, and method confidence. A
/// summary-only fallback scores near zero, honestly.
pub fn quality_score(article: &ExtractedArticle) -> f64 {
    let words = article.word_count as f64;
    let length = (words / 400.0).min(1.0) * 0.55;
    let structure = (article.paragraphs.len() as f64 / 6.0).min(1.0) * 0.25;
    let method = match article.method {
        ExtractionMethod::JsonLd | ExtractionMethod::SourceSelector => 0.20,
        ExtractionMethod::FeedContent | ExtractionMethod::EmbeddedJson => 0.18,
        ExtractionMethod::DomScoring => 0.14,
        ExtractionMethod::SummaryOnly => 0.0,
    };
    (length + structure + method).min(1.0)
}

fn sentence_punct_count(text: &str) -> usize {
    text.chars().filter(|c| ['.', '\u{61f}', '?', '!', '\u{60c}', '\u{61b}', ';', '…'].contains(c)).count()
}

/// Split a wall of plain text (JSON-LD body, selector plain text)
/// into paragraphs: blank lines first, then sentence groups.
fn split_plain_text(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for chunk in text.split("\n\n") {
        let chunk = clean_inline(&chunk.replace('\n', " "));
        if chunk.is_empty() {
            continue;
        }
        if word_count(&chunk) <= 90 {
            out.push(chunk);
            continue;
        }
        // Group ~3 sentences per paragraph.
        let mut current = String::new();
        let mut sentences = 0;
        for part in chunk.split_inclusive(['.', '\u{61f}', '!', '…']) {
            current.push_str(part);
            sentences += 1;
            if sentences >= 3 && word_count(&current) >= 30 {
                out.push(clean_inline(&current));
                current = String::new();
                sentences = 0;
            }
        }
        if !current.trim().is_empty() {
            out.push(clean_inline(&current));
        }
    }
    out.into_iter().filter(|p| !is_boilerplate_paragraph(p)).collect()
}

// ---------------------------------------------------------------------------
// Metadata (OpenGraph / meta / h1 / time)
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Metadata {
    title: Option<String>,
    description: Option<String>,
    image_url: Option<String>,
    author: Option<String>,
    published_raw: Option<String>,
    lang: String,
}

fn metadata(dom: &Dom) -> Metadata {
    let mut meta = Metadata::default();
    for id in dom.find_all("html") {
        if let Some(lang) = dom.nodes[id].attr("lang") {
            meta.lang = lang.to_string();
        }
    }
    let mut og_title = None;
    for id in dom.find_all("meta") {
        let node = &dom.nodes[id];
        let key = node
            .attr("property")
            .or_else(|| node.attr("name"))
            .unwrap_or("")
            .to_lowercase();
        let Some(content) = node.attr("content").map(|c| clean_inline(c)).filter(|c| !c.is_empty())
        else {
            continue;
        };
        match key.as_str() {
            "og:title" | "twitter:title" => og_title = Some(content),
            "og:description" | "twitter:description" | "description" => {
                meta.description.get_or_insert(content);
            }
            "og:image" | "twitter:image" => {
                meta.image_url.get_or_insert(content);
            }
            "author" | "article:author" => {
                meta.author.get_or_insert(content);
            }
            "article:published_time" | "datepublished" | "publish-date" => {
                meta.published_raw.get_or_insert(content);
            }
            _ => {}
        }
    }
    meta.title = og_title
        .or_else(|| {
            dom.find_all("h1")
                .into_iter()
                .map(|id| dom.text_of(id))
                .find(|t| !t.is_empty())
        })
        .or_else(|| {
            dom.find_all("title")
                .into_iter()
                .map(|id| dom.text_of(id))
                .find(|t| !t.is_empty())
        });
    if meta.published_raw.is_none() {
        meta.published_raw = dom
            .find_all("time")
            .into_iter()
            .find_map(|id| dom.nodes[id].attr("datetime").map(|d| d.to_string()));
    }
    meta
}

// ---------------------------------------------------------------------------
// Cascade stage 1: JSON-LD
// ---------------------------------------------------------------------------

struct JsonLdHit {
    paragraphs: Vec<String>,
    title: Option<String>,
    author: Option<String>,
    published_raw: Option<String>,
    image_url: Option<String>,
    description: Option<String>,
}

fn json_ld_objects(value: &serde_json::Value, out: &mut Vec<serde_json::Value>) {
    match value {
        serde_json::Value::Array(items) => {
            for item in items {
                json_ld_objects(item, out);
            }
        }
        serde_json::Value::Object(map) => {
            out.push(value.clone());
            if let Some(graph) = map.get("@graph") {
                json_ld_objects(graph, out);
            }
            if let Some(main) = map.get("mainEntity") {
                json_ld_objects(main, out);
            }
        }
        _ => {}
    }
}

fn json_str(value: &serde_json::Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        match value.get(key) {
            Some(serde_json::Value::String(s)) if !s.trim().is_empty() => {
                return Some(s.trim().to_string());
            }
            Some(serde_json::Value::Object(obj)) => {
                if let Some(serde_json::Value::String(s)) = obj.get("name").or_else(|| obj.get("url")) {
                    if !s.trim().is_empty() {
                        return Some(s.trim().to_string());
                    }
                }
            }
            Some(serde_json::Value::Array(items)) => {
                for item in items {
                    if let Some(s) = json_str(&serde_json::json!({ "v": item }), &["v"]) {
                        return Some(s);
                    }
                }
            }
            _ => {}
        }
    }
    None
}

fn extract_json_ld(dom: &Dom) -> Option<JsonLdHit> {
    let mut best: Option<JsonLdHit> = None;
    let mut best_words = 0usize;
    for id in dom.find_all("script") {
        let node = &dom.nodes[id];
        let ty = node.attr("type").unwrap_or("").to_lowercase();
        if !ty.contains("ld+json") {
            continue;
        }
        let raw: String = node
            .children
            .iter()
            .map(|&c| dom.nodes[c].text.as_str())
            .collect();
        let Ok(value) = serde_json::from_str::<serde_json::Value>(raw.trim()) else {
            continue; // malformed JSON-LD: cascade falls through
        };
        let mut objects = Vec::new();
        json_ld_objects(&value, &mut objects);
        for obj in objects {
            let body = json_str(&obj, &["articleBody", "text"]);
            let Some(body) = body else { continue };
            // Body may itself carry HTML markup on some outlets.
            let plain = if body.contains('<') {
                let sub = parse_dom(&body);
                let paras = paragraphs_in(&sub, 0);
                if paras.is_empty() {
                    sub.text_of(0)
                } else {
                    paras.join("\n\n")
                }
            } else {
                decode_entities(&body)
            };
            let paragraphs = split_plain_text(&plain);
            let words: usize = paragraphs.iter().map(|p| word_count(p)).sum();
            if words > best_words {
                best_words = words;
                best = Some(JsonLdHit {
                    paragraphs,
                    title: json_str(&obj, &["headline", "name"]),
                    author: json_str(&obj, &["author", "creator"]),
                    published_raw: json_str(&obj, &["datePublished", "dateCreated"]),
                    image_url: json_str(&obj, &["image", "thumbnailUrl"]),
                    description: json_str(&obj, &["description"]),
                });
            }
        }
    }
    best
}

// ---------------------------------------------------------------------------
// Cascade stage 1b: embedded page JSON (__NEXT_DATA__ and kin)
// ---------------------------------------------------------------------------

/// Search a JSON blob for the longest plausible article body under
/// known keys, bounded in depth and nodes visited so a hostile blob
/// cannot make extraction walk forever.
fn embedded_json_body(value: &serde_json::Value, depth: usize, budget: &mut usize) -> Option<String> {
    if depth > 8 || *budget == 0 {
        return None;
    }
    *budget -= 1;
    let mut best: Option<String> = None;
    let consider = |candidate: String, best: &mut Option<String>| {
        if word_count(&candidate) >= 30
            && best.as_ref().map(|b| candidate.len() > b.len()).unwrap_or(true)
        {
            *best = Some(candidate);
        }
    };
    match value {
        serde_json::Value::Object(map) => {
            for key in ["articleBody", "body", "content", "text", "html", "bodyHtml"] {
                if let Some(serde_json::Value::String(s)) = map.get(key) {
                    let plain = if s.contains('<') {
                        let sub = parse_dom(s);
                        let paras = paragraphs_in(&sub, 0);
                        if paras.is_empty() { sub.text_of(0) } else { paras.join("\n\n") }
                    } else {
                        decode_entities(s)
                    };
                    consider(plain, &mut best);
                }
            }
            for child in map.values() {
                if let Some(found) = embedded_json_body(child, depth + 1, budget) {
                    consider(found, &mut best);
                }
            }
        }
        serde_json::Value::Array(items) => {
            for child in items.iter().take(50) {
                if let Some(found) = embedded_json_body(child, depth + 1, budget) {
                    consider(found, &mut best);
                }
            }
        }
        _ => {}
    }
    best
}

fn extract_embedded_json(dom: &Dom) -> Option<Vec<String>> {
    let mut best: Option<Vec<String>> = None;
    let mut best_words = 0usize;
    for id in dom.find_all("script") {
        let node = &dom.nodes[id];
        let ty = node.attr("type").unwrap_or("").to_lowercase();
        let script_id = node.attr("id").unwrap_or("");
        let is_json = ty.contains("application/json")
            || script_id == "__NEXT_DATA__"
            || script_id == "__NUXT_DATA__";
        if !is_json {
            continue;
        }
        let raw: String = node
            .children
            .iter()
            .map(|&c| dom.nodes[c].text.as_str())
            .collect();
        if raw.len() > 2_000_000 {
            continue;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(raw.trim()) else {
            continue;
        };
        let mut budget = 20_000usize;
        if let Some(body) = embedded_json_body(&value, 0, &mut budget) {
            let paragraphs = split_plain_text(&body);
            let words: usize = paragraphs.iter().map(|p| word_count(p)).sum();
            if words > best_words {
                best_words = words;
                best = Some(paragraphs);
            }
        }
    }
    best
}

// ---------------------------------------------------------------------------
// Cascade stage 2: per-source selectors (tiny CSS subset)
// ---------------------------------------------------------------------------

/// One compound selector: optional tag + `.class` / `#id` /
/// `[attr]`, `[attr="v"]`, `[attr*="v"]`, `[attr^="v"]` parts.
#[derive(Debug, Clone, PartialEq)]
struct Compound {
    tag: Option<String>,
    classes: Vec<String>,
    id: Option<String>,
    attrs: Vec<(String, Option<(char, String)>)>, // op: = * ^
}

/// A selector chain: compounds joined by descendant (space) or child
/// (`>`) combinators. Public parse so source packs can validate rules
/// before storing them; invalid rules are ignored by extraction.
#[derive(Debug, Clone, PartialEq)]
pub struct Selector {
    parts: Vec<(bool, Compound)>, // (child_combinator_from_previous, compound)
}

pub fn parse_selector(raw: &str) -> Option<Selector> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > 300 {
        return None;
    }
    // Tokenize respecting [...] and quotes.
    let mut tokens: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    for c in raw.chars() {
        match quote {
            Some(q) => {
                current.push(c);
                if c == q {
                    quote = None;
                }
            }
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                current.push(c);
            }
            None if c == '[' => {
                depth += 1;
                current.push(c);
            }
            None if c == ']' => {
                depth -= 1;
                current.push(c);
            }
            None if depth == 0 && (c.is_whitespace() || c == '>') => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
                if c == '>' {
                    tokens.push(">".to_string());
                }
            }
            None => current.push(c),
        }
    }
    if depth != 0 || quote.is_some() {
        return None;
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    let mut parts: Vec<(bool, Compound)> = Vec::new();
    let mut child_next = false;
    for token in tokens {
        if token == ">" {
            if parts.is_empty() || child_next {
                return None;
            }
            child_next = true;
            continue;
        }
        parts.push((child_next, parse_compound(&token)?));
        child_next = false;
    }
    if parts.is_empty() || child_next {
        return None;
    }
    Some(Selector { parts })
}

fn parse_compound(raw: &str) -> Option<Compound> {
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;
    let mut compound = Compound { tag: None, classes: Vec::new(), id: None, attrs: Vec::new() };
    let read_name = |chars: &[char], i: &mut usize| -> String {
        let start = *i;
        while *i < chars.len()
            && (chars[*i].is_alphanumeric() || ['-', '_', ':'].contains(&chars[*i]))
        {
            *i += 1;
        }
        chars[start..*i].iter().collect()
    };
    if i < chars.len() && (chars[i].is_alphabetic() || chars[i] == '*') {
        if chars[i] == '*' {
            i += 1;
        } else {
            compound.tag = Some(read_name(&chars, &mut i).to_lowercase());
        }
    }
    while i < chars.len() {
        match chars[i] {
            '.' => {
                i += 1;
                let name = read_name(&chars, &mut i);
                if name.is_empty() {
                    return None;
                }
                compound.classes.push(name);
            }
            '#' => {
                i += 1;
                let name = read_name(&chars, &mut i);
                if name.is_empty() {
                    return None;
                }
                compound.id = Some(name);
            }
            '[' => {
                let end = chars[i..].iter().position(|&c| c == ']')? + i;
                let inner: String = chars[i + 1..end].iter().collect();
                let inner = inner.trim();
                let (name, cond) = if let Some((n, v)) = inner.split_once("*=") {
                    (n.trim().to_lowercase(), Some(('*', unquote(v.trim()))))
                } else if let Some((n, v)) = inner.split_once("^=") {
                    (n.trim().to_lowercase(), Some(('^', unquote(v.trim()))))
                } else if let Some((n, v)) = inner.split_once('=') {
                    (n.trim().to_lowercase(), Some(('=', unquote(v.trim()))))
                } else {
                    (inner.to_lowercase(), None)
                };
                if name.is_empty() {
                    return None;
                }
                compound.attrs.push((name, cond));
                i = end + 1;
            }
            _ => return None,
        }
    }
    if compound.tag.is_none()
        && compound.classes.is_empty()
        && compound.id.is_none()
        && compound.attrs.is_empty()
    {
        return None;
    }
    Some(compound)
}

fn unquote(s: &str) -> String {
    s.trim_matches(|c| c == '"' || c == '\'').to_string()
}

fn matches_compound(dom: &Dom, id: usize, compound: &Compound) -> bool {
    let node = &dom.nodes[id];
    if node.tag.starts_with('#') {
        return false;
    }
    if let Some(tag) = &compound.tag {
        if &node.tag != tag {
            return false;
        }
    }
    if let Some(want_id) = &compound.id {
        if node.attr("id") != Some(want_id.as_str()) {
            return false;
        }
    }
    if !compound.classes.is_empty() {
        let classes: Vec<&str> = node.attr("class").unwrap_or("").split_whitespace().collect();
        if !compound.classes.iter().all(|c| classes.contains(&c.as_str())) {
            return false;
        }
    }
    for (name, cond) in &compound.attrs {
        let Some(value) = node.attr(name) else { return false };
        if let Some((op, want)) = cond {
            let ok = match op {
                '=' => value == want,
                '*' => value.contains(want.as_str()),
                '^' => value.starts_with(want.as_str()),
                _ => false,
            };
            if !ok {
                return false;
            }
        }
    }
    true
}

fn matches_selector(dom: &Dom, id: usize, selector: &Selector) -> bool {
    fn rec(dom: &Dom, id: usize, parts: &[(bool, Compound)], idx: usize) -> bool {
        if !matches_compound(dom, id, &parts[idx].1) {
            return false;
        }
        if idx == 0 {
            return true;
        }
        let child = parts[idx].0;
        let ancestors = dom.ancestors(id);
        if child {
            match ancestors.first() {
                Some(&parent) => rec(dom, parent, parts, idx - 1),
                None => false,
            }
        } else {
            ancestors.iter().any(|&anc| rec(dom, anc, parts, idx - 1))
        }
    }
    rec(dom, id, &selector.parts, selector.parts.len() - 1)
}

/// All elements matching a selector string (document order); empty
/// for an invalid selector.
pub fn select(html: &str, selector: &str) -> Vec<String> {
    let dom = parse_dom(html);
    let Some(sel) = parse_selector(selector) else { return Vec::new() };
    (0..dom.nodes.len())
        .filter(|&id| matches_selector(&dom, id, &sel))
        .map(|id| dom.text_of(id))
        .collect()
}

fn extract_by_selectors(dom: &Dom, selectors: &[String], min_words: usize) -> Option<Vec<String>> {
    for raw in selectors {
        let Some(sel) = parse_selector(raw) else { continue };
        for id in 0..dom.nodes.len() {
            if !matches_selector(dom, id, &sel) {
                continue;
            }
            let mut paragraphs = paragraphs_in(dom, id);
            if paragraphs.is_empty() {
                paragraphs = split_plain_text(&dom.text_of(id));
            }
            let words: usize = paragraphs.iter().map(|p| word_count(p)).sum();
            if words >= min_words {
                return Some(paragraphs);
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Cascade stage 3: DOM scoring (readability-pattern, own scoring)
// ---------------------------------------------------------------------------

fn extract_by_scoring(dom: &Dom, min_words: usize) -> Option<Vec<String>> {
    // Each qualifying paragraph scores its ancestors (decaying), so
    // the article container outranks <body> and sibling sidebars.
    let mut scores: Vec<f64> = vec![0.0; dom.nodes.len()];
    let mut para_ids: Vec<usize> = Vec::new();
    for id in dom.find_all("p") {
        if in_boilerplate_container(dom, id, None) {
            continue;
        }
        let text = dom.text_of(id);
        if !qualifies(&text) {
            continue;
        }
        let total = text.chars().count().max(1);
        let link_density = dom.link_text_len(id) as f64 / total as f64;
        if link_density > 0.5 {
            continue;
        }
        para_ids.push(id);
        let p_score = (10.0
            + word_count(&text).min(90) as f64
            + sentence_punct_count(&text) as f64 * 4.0
            + text.chars().count() as f64 / 60.0)
            * (1.0 - link_density);
        let mut factor = 1.0;
        for anc in dom.ancestors(id).into_iter().take(5) {
            scores[anc] += p_score * factor;
            factor *= 0.45;
        }
    }
    if para_ids.is_empty() {
        // No <p> layout: fall back to direct-text blocks under body.
        let body = dom.find_all("body").first().copied().unwrap_or(0);
        let paragraphs = paragraphs_in(dom, body);
        let words: usize = paragraphs.iter().map(|p| word_count(p)).sum();
        return (words >= min_words).then_some(paragraphs);
    }
    // Candidate adjustment: semantic tags and class/id hints; a
    // container that is mostly links is penalized.
    let mut best: Option<(usize, f64)> = None;
    for (id, &base) in scores.iter().enumerate() {
        if base <= 0.0 {
            continue;
        }
        let node = &dom.nodes[id];
        if ["#root", "html", "body", "p"].contains(&node.tag.as_str())
            || in_boilerplate_container(dom, id, None)
        {
            continue;
        }
        let mut score = base + hint_score(&node.class_id()) as f64;
        match node.tag.as_str() {
            "article" => score += 250.0,
            "main" => score += 120.0,
            "section" => score += 40.0,
            _ => {}
        }
        if node.attr("itemprop") == Some("articleBody") {
            score += 400.0;
        }
        let text_len = dom.text_of(id).chars().count().max(1);
        let link_density = dom.link_text_len(id) as f64 / text_len as f64;
        score *= 1.0 - link_density.min(0.9);
        if best.map(|(_, s)| score > s).unwrap_or(true) {
            best = Some((id, score));
        }
    }
    let (top, top_score) = best?;
    let mut chosen: Vec<usize> = vec![top];
    // Sibling expansion: story split across sibling containers.
    if let Some(parent) = dom.nodes[top].parent {
        for &sibling in &dom.nodes[parent].children {
            if sibling == top || scores[sibling] < top_score * 0.22 {
                continue;
            }
            let node = &dom.nodes[sibling];
            if node.tag.starts_with('#') || in_boilerplate_container(dom, sibling, None) {
                continue;
            }
            if hint_score(&node.class_id()) < 0 {
                continue;
            }
            chosen.push(sibling);
        }
    }
    chosen.sort_unstable(); // document order (node ids are parse order)
    let mut paragraphs: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for root in chosen {
        for para in paragraphs_in(dom, root) {
            if seen.insert(para.clone()) {
                paragraphs.push(para);
            }
        }
    }
    let words: usize = paragraphs.iter().map(|p| word_count(p)).sum();
    (words >= min_words).then_some(paragraphs)
}

// ---------------------------------------------------------------------------
// Public cascade
// ---------------------------------------------------------------------------

fn build(
    paragraphs: Vec<String>,
    method: ExtractionMethod,
    meta: &Metadata,
    ld: Option<&JsonLdHit>,
) -> ExtractedArticle {
    let mut text = paragraphs.join("\n\n");
    if text.chars().count() > MAX_TEXT_CHARS {
        text = text.chars().take(MAX_TEXT_CHARS).collect();
    }
    let title = ld
        .and_then(|h| h.title.clone())
        .or_else(|| meta.title.clone());
    let language = detect_language(
        &meta.lang,
        title.as_deref().unwrap_or(""),
        &text.chars().take(600).collect::<String>(),
    );
    ExtractedArticle {
        word_count: word_count(&text),
        text,
        paragraphs,
        method,
        title,
        author: ld.and_then(|h| h.author.clone()).or_else(|| meta.author.clone()),
        published_raw: ld
            .and_then(|h| h.published_raw.clone())
            .or_else(|| meta.published_raw.clone()),
        image_url: ld
            .and_then(|h| h.image_url.clone())
            .or_else(|| meta.image_url.clone()),
        description: ld
            .and_then(|h| h.description.clone())
            .or_else(|| meta.description.clone()),
        language,
    }
}

/// Run the cascade over already-fetched HTML. `None` when no stage
/// reaches `min_words` (paywall stub, index page, JS-only shell) —
/// the caller keeps the feed summary; see [`extract_or_summary`].
pub fn extract_from_html(html: &str, opts: &ExtractOptions) -> Option<ExtractedArticle> {
    let dom = parse_dom(html);
    let meta = metadata(&dom);
    let ld = extract_json_ld(&dom);
    if let Some(hit) = &ld {
        let words: usize = hit.paragraphs.iter().map(|p| word_count(p)).sum();
        if words >= opts.min_words {
            return Some(build(hit.paragraphs.clone(), ExtractionMethod::JsonLd, &meta, Some(hit)));
        }
    }
    if let Some(paragraphs) = extract_embedded_json(&dom) {
        let words: usize = paragraphs.iter().map(|p| word_count(p)).sum();
        if words >= opts.min_words {
            return Some(build(paragraphs, ExtractionMethod::EmbeddedJson, &meta, ld.as_ref()));
        }
    }
    if let Some(paragraphs) = extract_by_selectors(&dom, &opts.selectors, opts.min_words) {
        return Some(build(paragraphs, ExtractionMethod::SourceSelector, &meta, ld.as_ref()));
    }
    if let Some(paragraphs) = extract_by_scoring(&dom, opts.min_words) {
        return Some(build(paragraphs, ExtractionMethod::DomScoring, &meta, ld.as_ref()));
    }
    None
}

/// Cascade with the summary fallback (stage 4): always returns an
/// article, `method = SummaryOnly` when extraction found too little.
pub fn extract_or_summary(html: &str, summary: &str, opts: &ExtractOptions) -> ExtractedArticle {
    if let Some(article) = extract_from_html(html, opts) {
        return article;
    }
    let dom = parse_dom(html);
    let meta = metadata(&dom);
    let paragraphs = split_plain_text(summary);
    build(paragraphs, ExtractionMethod::SummaryOnly, &meta, None)
}

/// Fetch one article page through the SSRF-guarded fetcher and run
/// the cascade. Errors are honest: fetch failure, non-HTML body, or
/// extraction below `min_words` (paywall/JS shell) all return `Err`
/// naming the cause; nothing is fabricated.
pub fn fetch_and_extract(
    url: &str,
    fetch_opts: &FetchOptions,
    extract_opts: &ExtractOptions,
) -> Result<ExtractedArticle, String> {
    let mut opts = fetch_opts.clone();
    opts.allow_html = true; // article pages are HTML by definition
    let resp = fetch_url(url, &opts)?;
    if resp.not_modified {
        return Err(format!("not modified (304) for {url}"));
    }
    let looks_html = resp.content_type.to_lowercase().contains("html")
        || resp.body.trim_start().starts_with('<');
    if !looks_html {
        return Err(format!(
            "non-HTML response for {url} (content-type {:?})",
            resp.content_type
        ));
    }
    let mut article = extract_from_html(&resp.body, extract_opts).ok_or_else(|| {
        format!(
            "no article text extracted from {url} (below {} words; paywall/JS shell?)",
            extract_opts.min_words
        )
    })?;
    // og:image is often relative; resolve against the final URL and
    // drop non-http image references.
    article.image_url = article.image_url.and_then(|image| {
        let resolved = crate::normalize::resolve_url(&resp.final_url, &image);
        (resolved.starts_with("http://") || resolved.starts_with("https://"))
            .then_some(resolved)
    });
    Ok(article)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FA_PARAS: &str = "<p>سیلاب شدید در ولایت هرات خسارات گسترده به بار آورد و دست کم دوازده نفر جان باختند. مقام های محلی گفتند که تیم های نجات به مناطق آسیب دیده اعزام شده اند.</p>\
        <p>باشندگان محل از کمبود آب آشامیدنی و مواد غذایی شکایت دارند و خواهان کمک فوری نهادهای امدادرسان شدند. اداره هواشناسی هشدار داده است که بارندگی ادامه خواهد یافت.</p>\
        <p>راه های مواصلاتی چندین ولسوالی قطع شده و رفت و آمد مردم با دشواری های زیادی روبرو است. حکومت محلی از توزیع کمک های اولیه به خانواده های آسیب دیده خبر داده است.</p>";

    #[test]
    fn json_ld_wins_cascade_fa() {
        let html = format!(
            r#"<html lang="fa"><head><title>عنوان صفحه</title>
            <script type="application/ld+json">{{"@context":"https://schema.org","@type":"NewsArticle",
            "headline":"سیلاب در هرات","author":{{"@type":"Person","name":"احمد"}},
            "datePublished":"2026-12-21T06:30:00+04:30",
            "articleBody":"سیلاب شدید در ولایت هرات خسارات گسترده به بار آورد و دست کم دوازده نفر جان باختند. مقام های محلی گفتند که تیم های نجات به مناطق آسیب دیده اعزام شده اند و راه های مواصلاتی چندین ولسوالی قطع شده است.\n\nباشندگان محل از کمبود آب آشامیدنی و مواد غذایی شکایت دارند و خواهان کمک فوری نهادهای امدادرسان شدند. اداره هواشناسی هشدار داده است که بارندگی در دو روز آینده ادامه خواهد یافت و مردم باید احتیاط کنند."}}</script>
            </head><body><article>{FA_PARAS}</article></body></html>"#
        );
        let art = extract_from_html(&html, &ExtractOptions::default()).unwrap();
        assert_eq!(art.method, ExtractionMethod::JsonLd);
        assert_eq!(art.title.as_deref(), Some("سیلاب در هرات"));
        assert_eq!(art.author.as_deref(), Some("احمد"));
        assert_eq!(art.language, "fa");
        assert!(art.word_count >= 40, "{}", art.word_count);
        assert_eq!(art.paragraphs.len(), 2);
    }

    #[test]
    fn malformed_json_ld_falls_through_to_dom() {
        let html = format!(
            r#"<html lang="fa"><head><script type="application/ld+json">{{broken json</script></head>
            <body><nav><p>منوی اصلی سایت خبرها ورزش اقتصاد فرهنگ</p></nav>
            <div class="story-content">{FA_PARAS}</div>
            <footer><p>همه حقوق محفوظ است برای خبرگزاری</p></footer></body></html>"#
        );
        let art = extract_from_html(&html, &ExtractOptions::default()).unwrap();
        assert_eq!(art.method, ExtractionMethod::DomScoring);
        assert!(art.text.contains("سیلاب شدید"));
        assert!(!art.text.contains("منوی اصلی"));
        assert!(!art.text.contains("همه حقوق"));
    }

    #[test]
    fn source_selector_beats_dom_scoring_ps() {
        let ps = "<p>په هرات ولایت کې سخت سیلاب راغلی دی او لږ تر لږه دولس کسان مړه شوي دي. ځایي چارواکي وایي چې د ژغورنې ډلې زیانمنو سیمو ته لېږل شوي دي.</p>\
            <p>اوسېدونکي د څښاک اوبو او خوړو له کمښت څخه شکایت کوي او له مرستندویه بنسټونو څخه د بیړنۍ مرستې غوښتنه کوي. د هوا پېژندنې اداره خبرداری ورکوي چې باران به دوام وکړي.</p>\
            <p>د څو ولسوالیو لارې تړل شوي دي او خلک له ډېرو ستونزو سره مخ دي. ځایي حکومت زیانمنو کورنیو ته د لومړنیو مرستو د وېش خبر ورکړی دی.</p>";
        let decoy = "<div class=\"article-content\"><p>دا یو بل خبر دی چې د کرکټ په اړه دی او لوبډلې خپله سیالي وګټله. مینه والو هرکلی وکړ او لوبغاړو وویل چې راتلونکې سیالۍ ته چمتووالی نیسي.</p>\
            <p>د کرکټ بورډ چارواکو له لوبډلې سره د ملاتړ ژمنه وکړه او ویې ویل چې ځوانو لوبغاړو ته به فرصت ورکړل شي. دا سیالي په کابل کې ترسره شوه.</p></div>";
        let html = format!(
            "<html lang=\"ps\"><body>{decoy}<div id=\"main-story\" class=\"ps-body\">{ps}</div></body></html>"
        );
        let opts = ExtractOptions { selectors: vec!["#main-story".into()], ..Default::default() };
        let art = extract_from_html(&html, &opts).unwrap();
        assert_eq!(art.method, ExtractionMethod::SourceSelector);
        assert!(art.text.contains("سیلاب"));
        assert!(!art.text.contains("کرکټ"));
        assert_eq!(art.language, "ps");
    }

    #[test]
    fn dom_scoring_en_excludes_sidebar_related_and_links() {
        let html = r#"<html lang="en"><head><title>Herat floods</title>
        <meta property="og:title" content="Herat floods kill twelve">
        <meta property="og:image" content="https://example.af/flood.jpg"></head><body>
        <header><nav><p>Home News Sport Economy Culture Weather</p></nav></header>
        <aside class="sidebar"><p>Most read stories from across Afghanistan today and yesterday</p>
        <p><a href="/a">Cricket team wins in Kabul stadium</a> <a href="/b">Dollar rate rises in Kabul market</a></p></aside>
        <article><h1>Herat floods kill twelve</h1>
        <p>Floods swept through Herat province on Monday killing at least twelve people and destroying hundreds of homes, local officials said in a statement.</p>
        <p>Rescue teams were dispatched to the worst hit districts where roads were cut off and drinking water ran short for thousands of families.</p>
        <p>The weather department warned that heavy rain would continue for two more days across western Afghanistan and urged people to stay away from rivers.</p>
        <div class="related"><p>Related stories about floods in other provinces of the country this year</p></div>
        <p>Share this story with your friends</p>
        </article>
        <footer><p>All rights reserved by the news agency</p></footer></body></html>"#;
        let art = extract_from_html(html, &ExtractOptions::default()).unwrap();
        assert_eq!(art.method, ExtractionMethod::DomScoring);
        assert_eq!(art.title.as_deref(), Some("Herat floods kill twelve"));
        assert_eq!(art.image_url.as_deref(), Some("https://example.af/flood.jpg"));
        assert_eq!(art.paragraphs.len(), 3, "{:?}", art.paragraphs);
        assert!(!art.text.contains("Cricket"));
        assert!(!art.text.contains("Related stories"));
        assert_eq!(art.language, "en");
    }

    #[test]
    fn bare_div_text_layout_and_summary_fallback() {
        // Older outlet: no <p>, bare div text.
        let html = format!(
            "<html lang=\"fa\"><body><div class=\"متن-خبر\">سیلاب شدید در ولایت هرات خسارات گسترده به بار آورد و دست کم دوازده نفر جان باختند. مقام های محلی گفتند که تیم های نجات به مناطق آسیب دیده اعزام شده اند و راه های مواصلاتی چندین ولسوالی قطع شده است. باشندگان محل خواهان کمک فوری شدند.</div></body></html>"
        );
        let art = extract_from_html(&html, &ExtractOptions::default()).unwrap();
        assert!(art.text.contains("سیلاب شدید"), "{art:?}");

        // JS shell: nothing to extract -> summary stands in, honestly.
        let shell = "<html><body><div id=\"app\"></div><script>render()</script></body></html>";
        assert!(extract_from_html(shell, &ExtractOptions::default()).is_none());
        let art = extract_or_summary(shell, "خلاصه خبر سیلاب در هرات", &ExtractOptions::default());
        assert_eq!(art.method, ExtractionMethod::SummaryOnly);
        assert!(art.text.contains("خلاصه"));
    }

    #[test]
    fn selector_subset_parsing_and_matching() {
        let html = r#"<div class="wrap"><article data-kind="news" id="a1"><p>متن اول خبر اینجاست</p></article>
        <article data-kind="sport"><p>متن ورزشی</p></article></div>"#;
        assert_eq!(select(html, "div.wrap > article#a1").len(), 1);
        assert_eq!(select(html, "article[data-kind='news']").len(), 1);
        assert_eq!(select(html, "[data-kind*='por']").len(), 1);
        assert_eq!(select(html, "div article").len(), 2);
        assert!(select(html, "div >> article").is_empty());
        assert!(parse_selector("").is_none());
        assert!(parse_selector("div[").is_none());
        assert!(parse_selector("div >").is_none());
    }

    #[test]
    fn entities_and_malformed_html_tolerated() {
        let html = "<html lang=fa><body><article><p>سیلاب در هرات &amp; بادغیس خسارت زد و مردم خواهان کمک شدند. مقام ها گفتند تیم نجات اعزام شده است و راه ها بسته است.\
            <p>باشندگان از کمبود آب شکایت دارند و خواهان کمک فوری نهادهای امدادرسان شدند. هواشناسی هشدار داده است که بارندگی ادامه می یابد و مردم احتیاط کنند.\
            </article></body>";
        let art = extract_from_html(html, &ExtractOptions::default()).unwrap();
        assert!(art.text.contains("هرات & بادغیس"), "{}", art.text);
        assert_eq!(art.paragraphs.len(), 2);
    }

    /// Live proof (opt-in): `NEWS_LIVE_URL=https://… cargo test -p
    /// unified-news -- --ignored live_extract --nocapture`.
    #[test]
    #[ignore]
    fn live_extract_real_article() {
        let url = std::env::var("NEWS_LIVE_URL").expect("set NEWS_LIVE_URL");
        let art = fetch_and_extract(&url, &FetchOptions::default(), &ExtractOptions::default())
            .expect("live extraction");
        println!(
            "live: method={} words={} lang={} title={:?}",
            art.method.as_str(),
            art.word_count,
            art.language,
            art.title
        );
        println!("first paragraph: {}", art.paragraphs.first().cloned().unwrap_or_default());
        assert!(art.word_count >= 30);
    }

    #[test]
    fn fetch_and_extract_over_local_http() {
        // End-to-end fetch+cascade proof on a real local HTTP server
        // (the ignored test above covers real publishers; fake-IP
        // proxy DNS is allowed narrowly since wave 14).
        use std::io::{Read, Write};
        let html = format!(
            "<html lang=\"fa\"><head><title>سیلاب هرات</title></head><body><article>{FA_PARAS}</article></body></html>"
        );
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                html.len(),
                html
            );
            stream.write_all(resp.as_bytes()).unwrap();
        });
        let opts = FetchOptions { allow_private: true, ..Default::default() };
        let art = fetch_and_extract(
            &format!("http://{addr}/story/1"),
            &opts,
            &ExtractOptions::default(),
        )
        .unwrap();
        server.join().unwrap();
        assert_eq!(art.method, ExtractionMethod::DomScoring);
        assert!(art.text.contains("سیلاب شدید"));
        assert_eq!(art.language, "fa");
    }

    #[test]
    fn embedded_next_data_and_subheads_and_near_dup() {
        let body = "Floods swept through Herat province on Monday killing at least twelve people and destroying hundreds of homes across several districts, local officials said. Rescue teams were dispatched to the worst hit areas where roads were cut off. The weather department warned that heavy rain would continue for two more days across western Afghanistan and urged residents to stay away from river banks and low lying areas near the Hari river.";
        let html = format!(
            r#"<html lang="en"><head><title>Herat floods</title>
            <script id="__NEXT_DATA__" type="application/json">{{"props":{{"pageProps":{{"article":{{"body":"{body}"}}}}}}}}</script>
            </head><body><div id="app"></div></body></html>"#
        );
        let art = extract_from_html(&html, &ExtractOptions::default()).unwrap();
        assert_eq!(art.method, ExtractionMethod::EmbeddedJson);
        assert!(art.text.contains("Floods swept"));
        assert!(quality_score(&art) > 0.3);

        // Subheads kept, near-duplicate paragraph dropped.
        let html = format!(
            "<html lang=\"en\"><body><article><h2>Rescue operation expands</h2>{}\
             <p>Floods swept through Herat province on Monday killing at least twelve people and destroying hundreds of homes, local officials said in a statement.</p>\
             <p>Floods swept through Herat province on Monday killing at least twelve people and destroying hundreds of homes, local officials said.</p>\
             </article></body></html>",
            "<p>Rescue teams were dispatched to the worst hit districts where roads were cut off and drinking water ran short for thousands of families in the area.</p>"
        );
        let art = extract_from_html(&html, &ExtractOptions::default()).unwrap();
        assert!(art.text.contains("Rescue operation expands"), "{}", art.text);
        assert_eq!(
            art.text.matches("destroying hundreds of homes").count(),
            1,
            "near-duplicate paragraph must be dropped: {}",
            art.text
        );
    }
}
