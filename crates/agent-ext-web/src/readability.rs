//! Readability-style main-content extraction (clean-room scoring, inspired
//! by the general text-density idea — no code copied from any project).
//!
//! Strategy: strip boilerplate subtrees (nav/header/footer/aside/form and
//! class/id hints like "sidebar", "cookie", "popup"), then score candidate
//! containers (article/main/section/div/body) by paragraph text length,
//! sentence punctuation and heading presence, penalised by link density.
//! The best container's tokens are returned for Markdown conversion.
use serde::{Deserialize, Serialize};
use crate::html::{collapse_ws, plain_text, tokenize, Token};
use crate::markdown::tokens_to_markdown;
use crate::urlnorm::resolve;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractedPage {
    pub url: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub lang: Option<String>,
    pub author: Option<String>,
    pub published: Option<String>,
    pub headings: Vec<(u8, String)>,
    pub links: Vec<String>,
    pub markdown: String,
    pub text: String,
    pub word_count: usize,
    /// 0.0–1.0 heuristic confidence that main content was found.
    pub score: f64,
}

const BOILERPLATE_TAGS: &[&str] = &["nav", "header", "footer", "aside", "form", "button", "select", "textarea"];
const BOILERPLATE_HINTS: &[&str] = &[
    "sidebar", "cookie", "popup", "modal", "newsletter", "subscribe",
    "advert", "promo", "social-share", "share-buttons", "related-posts",
    "breadcrumb", "pagination", "site-footer", "site-header", "navbar",
    "menu", "banner", "paywall", "comment-form",
];
const CONTAINERS: &[&str] = &["article", "main", "section", "div", "body"];

fn is_boilerplate(tok: &Token) -> bool {
    let Token::Open { name, attrs, .. } = tok else { return false };
    if BOILERPLATE_TAGS.contains(&name.as_str()) { return true; }
    // Hidden content is not main content, even inside <article>:
    // `hidden`, aria-hidden and display/visibility:none subtrees are
    // how SEO spam and collapsed menus reach extractors.
    let hidden = attrs.iter().any(|(k, v)| {
        k == "hidden"
            || (k == "aria-hidden" && v.trim().eq_ignore_ascii_case("true"))
            || (k == "style" && {
                let st: String = v.to_ascii_lowercase().chars()
                    .filter(|c| !c.is_whitespace()).collect();
                st.contains("display:none") || st.contains("visibility:hidden")
            })
    });
    if hidden { return true; }
    if matches!(name.as_str(), "article" | "main") { return false; }
    let hint = attrs.iter()
        .filter(|(k, _)| k == "class" || k == "id" || k == "role")
        .map(|(_, v)| v.to_ascii_lowercase())
        .collect::<Vec<_>>().join(" ");
    if hint.contains("article") || hint.contains("content") || hint.contains("post-body") {
        return false;
    }
    BOILERPLATE_HINTS.iter().any(|h| hint.contains(h))
}

/// Remove boilerplate subtrees. Tracks every open element, not only
/// skipped ones: an unclosed boilerplate `<div>` inside `<article>`
/// ends when the article closes (as in a browser), instead of
/// swallowing the rest of the page.
fn strip_boilerplate(tokens: &[Token]) -> Vec<Token> {
    let mut out = Vec::new();
    // (tag name, this element is inside/at a skipped subtree)
    let mut stack: Vec<(String, bool)> = Vec::new();
    for tok in tokens {
        match tok {
            Token::Open { name, self_closing, .. } => {
                let skipped = stack.last().map(|(_, sk)| *sk).unwrap_or(false)
                    || is_boilerplate(tok);
                if !skipped { out.push(tok.clone()); }
                if !self_closing {
                    stack.push((name.clone(), skipped));
                }
            }
            Token::Close { name } => {
                if let Some(pos) = stack.iter().rposition(|(n, _)| n == name) {
                    let was_skipped = stack[pos].1;
                    stack.truncate(pos);
                    if !was_skipped { out.push(tok.clone()); }
                } else if !stack.last().map(|(_, sk)| *sk).unwrap_or(false) {
                    out.push(tok.clone());
                }
            }
            Token::Text(_) => {
                if !stack.last().map(|(_, sk)| *sk).unwrap_or(false) {
                    out.push(tok.clone());
                }
            }
        }
    }
    out
}

fn score_slice(tokens: &[Token]) -> f64 {
    let mut text_len = 0usize;
    let mut link_len = 0usize;
    let mut paragraphs = 0usize;
    let mut sentences = 0usize;
    let mut in_link = 0usize;
    let mut in_p = false;
    let mut p_len = 0usize;
    for tok in tokens {
        match tok {
            Token::Open { name, .. } => match name.as_str() {
                "a" => in_link += 1,
                "p" => { in_p = true; p_len = 0; }
                "h1" | "h2" | "h3" => text_len += 40,
                _ => {}
            },
            Token::Close { name } => match name.as_str() {
                "a" => in_link = in_link.saturating_sub(1),
                "p" => {
                    in_p = false;
                    if p_len >= 80 { paragraphs += 1; }
                }
                _ => {}
            },
            Token::Text(s) => {
                let n = collapse_ws(s).chars().count();
                text_len += n;
                if in_link > 0 { link_len += n; }
                if in_p { p_len += n; }
                sentences += s.matches(['.', '!', '?', '\u{061F}']).count();
            }
        }
    }
    if text_len == 0 { return 0.0; }
    let link_density = link_len as f64 / text_len as f64;
    let base = (text_len as f64).ln() * 10.0
        + paragraphs as f64 * 25.0
        + (sentences.min(50)) as f64 * 2.0;
    base * (1.0 - link_density).powi(2)
}

/// Find the best-scoring container slice; falls back to everything.
/// Prefer the smallest container keeping >=85% of the best score:
/// tighter extraction, less boilerplate. (Previously that preference
/// never applied against the whole-page incumbent, so any extra text
/// outside the article kept the whole page as the "article".)
fn best_container(tokens: &[Token]) -> (usize, usize, f64) {
    let whole = score_slice(tokens);
    let mut candidates: Vec<(usize, usize, f64)> = Vec::new();
    let mut stack: Vec<(String, usize)> = Vec::new();
    for (i, tok) in tokens.iter().enumerate() {
        match tok {
            Token::Open { name, self_closing, .. } => {
                if !self_closing {
                    stack.push((name.clone(), i));
                }
            }
            Token::Close { name } => {
                if let Some(pos) = stack.iter().rposition(|(n, _)| n == name) {
                    let (n, start) = stack[pos].clone();
                    stack.truncate(pos);
                    if CONTAINERS.contains(&n.as_str()) && n != "body" {
                        let s = score_slice(&tokens[start..=i]);
                        if s > 0.0 {
                            candidates.push((start, i + 1, s));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    let best_score = candidates.iter().map(|c| c.2)
        .fold(whole, f64::max);
    if best_score <= 0.0 {
        return (0, tokens.len(), whole);
    }
    let chosen = candidates.into_iter()
        .filter(|c| c.2 >= best_score * 0.85)
        .min_by_key(|c| c.1 - c.0);
    match chosen {
        Some(c) => c,
        None => (0, tokens.len(), whole),
    }
}

fn meta_content(tokens: &[Token], keys: &[&str]) -> Option<String> {
    for tok in tokens {
        if let Token::Open { name, .. } = tok {
            if name == "meta" {
                let key = tok.attr("name").or_else(|| tok.attr("property")).unwrap_or("");
                if keys.contains(&key.to_ascii_lowercase().as_str()) {
                    if let Some(c) = tok.attr("content") {
                        let c = collapse_ws(c);
                        if !c.is_empty() { return Some(c); }
                    }
                }
            }
        }
    }
    None
}

pub fn extract(html: &str, url: &str) -> ExtractedPage {
    let tokens = tokenize(html);
    // <base href> re-roots every relative link/image on the page;
    // resolving against the page URL instead points them elsewhere.
    let base_url: String = tokens.iter()
        .find_map(|t| match t {
            Token::Open { name, .. } if name == "base" => {
                t.attr("href").and_then(|h| resolve(url, h))
            }
            _ => None,
        })
        .unwrap_or_else(|| url.to_string());
    let mut title: Option<String> = None;
    let mut lang: Option<String> = None;
    let mut headings = Vec::new();
    let mut links = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        match &tokens[i] {
            Token::Open { name, .. } if name == "title" => {
                // First non-empty title wins, collected across any
                // nested markup; an empty <title></title> must not
                // block the og:title / h1 fallbacks.
                if title.is_none() {
                    let mut text = String::new();
                    let mut j = i + 1;
                    while j < tokens.len() {
                        match &tokens[j] {
                            Token::Text(t) => text.push_str(t),
                            Token::Close { name } if name == "title" => break,
                            Token::Open { name, .. }
                                if matches!(name.as_str(), "body" | "article" | "main") =>
                            {
                                break;
                            }
                            _ => {}
                        }
                        j += 1;
                    }
                    let text = collapse_ws(&text);
                    if !text.is_empty() { title = Some(text); }
                }
            }
            Token::Open { name, .. } if name == "html" => {
                if lang.is_none() {
                    lang = tokens[i].attr("lang")
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                }
            }
            Token::Open { name, .. }
                if matches!(name.as_str(), "h1"|"h2"|"h3"|"h4"|"h5"|"h6") =>
            {
                let level = name[1..].parse::<u8>().unwrap_or(1);
                let mut j = i + 1;
                let mut text = String::new();
                while j < tokens.len() {
                    match &tokens[j] {
                        Token::Text(s) => text.push_str(s),
                        Token::Close { name: n } if n == name => break,
                        _ => {}
                    }
                    j += 1;
                }
                let text = collapse_ws(&text);
                if !text.is_empty() { headings.push((level, text)); }
            }
            Token::Open { name, .. } if name == "a" => {
                if let Some(href) = tokens[i].attr("href")
                    .and_then(|h| resolve(&base_url, h))
                {
                    if !links.contains(&href) { links.push(href); }
                }
            }
            _ => {}
        }
        i += 1;
    }
    if title.is_none() {
        title = meta_content(&tokens, &["og:title", "twitter:title"])
            .or_else(|| headings.iter().find(|(l, _)| *l == 1).map(|(_, t)| t.clone()));
    }

    let cleaned = strip_boilerplate(&tokens);
    let (start, end, raw_score) = best_container(&cleaned);
    let chosen = &cleaned[start..end];
    let text = plain_text(chosen);
    let word_count = text.split_whitespace().count();
    // Saturating confidence: ~150 words of scored prose => ~0.8.
    let score = (raw_score / (raw_score + 60.0)).clamp(0.0, 1.0);

    ExtractedPage {
        url: url.to_string(),
        title,
        description: meta_content(&tokens, &["description", "og:description"]),
        lang,
        author: meta_content(&tokens, &["author", "article:author"]),
        published: meta_content(&tokens, &["article:published_time", "date", "pubdate"]),
        headings,
        links,
        markdown: tokens_to_markdown(chosen, &base_url),
        text,
        word_count,
        score,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const PAGE: &str = r#"<!DOCTYPE html><html lang="en"><head>
      <title>Deep Sea Mining Report</title>
      <meta name="description" content="A report on deep sea mining.">
      <meta name="author" content="A. Researcher"></head><body>
      <header class="site-header"><nav><a href="/">Home</a><a href="/news">News</a></nav></header>
      <div class="sidebar"><p>Subscribe to our newsletter for daily updates and offers!</p></div>
      <article><h1>Deep Sea Mining Report</h1>
      <p>Deep sea mining involves extracting minerals from the ocean floor, often at depths
      greater than two hundred metres. Supporters argue it could supply metals needed for
      batteries, while critics warn about damage to fragile ecosystems that recover slowly.</p>
      <p>Regulators are drafting rules that would require environmental impact studies before
      any commercial licence is granted. Several countries have called for a moratorium until
      the science is clearer, and companies say they can operate with minimal disturbance.</p>
      <p>See the <a href="/sources">source list</a> for details.</p></article>
      <footer><p>Copyright 2026 Example News. All rights reserved.</p></footer>
      </body></html>"#;
    #[test]
    fn extracts_article_not_boilerplate() {
        let page = extract(PAGE, "https://ex.com/report");
        assert_eq!(page.title.as_deref(), Some("Deep Sea Mining Report"));
        assert_eq!(page.author.as_deref(), Some("A. Researcher"));
        assert_eq!(page.lang.as_deref(), Some("en"));
        assert!(page.text.contains("ocean floor"), "{}", page.text);
        assert!(!page.text.contains("Subscribe"), "{}", page.text);
        assert!(!page.text.contains("Copyright"), "{}", page.text);
        assert!(page.markdown.contains("[source list](https://ex.com/sources)"));
        assert!(page.word_count > 60);
        assert!(page.score > 0.5, "score={}", page.score);
        assert!(page.links.contains(&"https://ex.com/sources".to_string()));
    }
    #[test]
    fn empty_page_scores_zero() {
        let page = extract("<html><body></body></html>", "https://ex.com/");
        assert_eq!(page.word_count, 0);
        assert_eq!(page.score, 0.0);
    }
}
