//! Minimal tolerant HTML tokenizer (clean-room). Not a spec-complete DOM:
//! enough structure for readability scoring and Markdown conversion.
//! Script/style/noscript/template/svg content is dropped at tokenize time.

#[derive(Debug, Clone, PartialEq)]
pub enum Token {
    Open { name: String, attrs: Vec<(String, String)>, self_closing: bool },
    Close { name: String },
    Text(String),
}

impl Token {
    pub fn attr<'a>(&'a self, key: &str) -> Option<&'a str> {
        match self {
            Token::Open { attrs, .. } => attrs.iter()
                .find(|(k, _)| k == key).map(|(_, v)| v.as_str()),
            _ => None,
        }
    }
}

const RAW_DROP: &[&str] = &["script", "style", "noscript", "template", "svg", "iframe", "object"];
pub const VOID: &[&str] = &["br","hr","img","input","meta","link","area","base","col","embed","source","track","wbr"];

pub fn decode_entities(s: &str) -> String {
    if !s.contains('&') { return s.to_string(); }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let Some(semi) = tail.find(';').filter(|&j| j <= 32) else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let entity = &tail[1..semi];
        let decoded: Option<String> = match entity {
            "amp" => Some("&".into()), "lt" => Some("<".into()),
            "gt" => Some(">".into()), "quot" => Some("\"".into()),
            "apos" | "#39" => Some("'".into()), "nbsp" => Some(" ".into()),
            "mdash" => Some("\u{2014}".into()), "ndash" => Some("\u{2013}".into()),
            "hellip" => Some("\u{2026}".into()),
            "lsquo" => Some("\u{2018}".into()), "rsquo" => Some("\u{2019}".into()),
            "ldquo" => Some("\u{201C}".into()), "rdquo" => Some("\u{201D}".into()),
            "copy" => Some("\u{00A9}".into()), "reg" => Some("\u{00AE}".into()),
            "trade" => Some("\u{2122}".into()), "deg" => Some("\u{00B0}".into()),
            "plusmn" => Some("\u{00B1}".into()), "times" => Some("\u{00D7}".into()),
            "divide" => Some("\u{00F7}".into()), "laquo" => Some("\u{00AB}".into()),
            "raquo" => Some("\u{00BB}".into()), "cent" => Some("\u{00A2}".into()),
            "pound" => Some("\u{00A3}".into()), "yen" => Some("\u{00A5}".into()),
            "euro" => Some("\u{20AC}".into()), "sect" => Some("\u{00A7}".into()),
            "para" => Some("\u{00B6}".into()), "middot" => Some("\u{00B7}".into()),
            "bull" => Some("\u{2022}".into()), "micro" => Some("\u{00B5}".into()),
            "iexcl" => Some("\u{00A1}".into()), "iquest" => Some("\u{00BF}".into()),
            "szlig" => Some("\u{00DF}".into()), "agrave" => Some("\u{00E0}".into()),
            "eacute" => Some("\u{00E9}".into()), "ccedil" => Some("\u{00E7}".into()),
            "ntilde" => Some("\u{00F1}".into()), "uuml" => Some("\u{00FC}".into()),
            "ouml" => Some("\u{00F6}".into()), "auml" => Some("\u{00E4}".into()),
            _ => {
                // Numeric references: leading zeros are allowed, and
                // 0 / surrogates / out-of-range become U+FFFD (HTML
                // rule) instead of a NUL byte or literal markup.
                let num = entity.strip_prefix("#x").or_else(|| entity.strip_prefix("#X"))
                    .and_then(|h| {
                        let h = h.trim_start_matches('0');
                        if h.is_empty() { Some(0) }
                        else if h.len() > 6 { Some(0x110000) }
                        else { u32::from_str_radix(h, 16).ok() }
                    })
                    .or_else(|| entity.strip_prefix('#').and_then(|d| {
                        if !d.chars().all(|c| c.is_ascii_digit()) || d.is_empty() {
                            return None;
                        }
                        let d = d.trim_start_matches('0');
                        if d.is_empty() { Some(0) }
                        else if d.len() > 7 { Some(0x110000) }
                        else { d.parse().ok() }
                    }));
                num.map(|n| {
                    if n == 0 { "\u{fffd}".to_string() }
                    else {
                        char::from_u32(n).map(|c| c.to_string())
                            .unwrap_or_else(|| "\u{fffd}".to_string())
                    }
                })
            }
        };
        match decoded {
            Some(d) => { out.push_str(&d); rest = &tail[semi + 1..]; }
            None => { out.push('&'); rest = &tail[1..]; }
        }
    }
    out.push_str(rest);
    out
}

fn parse_attrs(s: &str) -> Vec<(String, String)> {
    let mut attrs = Vec::new();
    let bytes: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_whitespace() || bytes[i] == '/') { i += 1; }
        if i >= bytes.len() { break; }
        let start = i;
        while i < bytes.len() && !bytes[i].is_whitespace() && bytes[i] != '=' && bytes[i] != '/' { i += 1; }
        let name: String = bytes[start..i].iter().collect::<String>().to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_whitespace() { i += 1; }
        let mut value = String::new();
        if i < bytes.len() && bytes[i] == '=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_whitespace() { i += 1; }
            if i < bytes.len() && (bytes[i] == '"' || bytes[i] == '\'') {
                let quote = bytes[i];
                i += 1;
                let vstart = i;
                while i < bytes.len() && bytes[i] != quote { i += 1; }
                value = bytes[vstart..i].iter().collect();
                if i < bytes.len() { i += 1; }
            } else {
                let vstart = i;
                while i < bytes.len() && !bytes[i].is_whitespace() { i += 1; }
                value = bytes[vstart..i].iter().collect();
            }
        }
        if !name.is_empty() { attrs.push((name, decode_entities(&value))); }
    }
    attrs
}

pub fn tokenize(html: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut rest = html;
    let mut drop_depth: Option<(String, usize)> = None;
    while !rest.is_empty() {
        if let Some((tag, depth)) = &drop_depth {
            // Nested same-tag content (`<template><template>..</template>
            // SECRET</template>`) must stay dropped: count opens of the
            // same tag before the close instead of ending at the first
            // close tag and leaking the remainder as text.
            let lower = rest.to_ascii_lowercase();
            // Tag-name boundary required: `<scriptx>` inside a script
            // is not a nested script, and `</scriptx>` does not end
            // one. Counting prefix matches dropped the rest of the
            // page (or leaked script text) on such content.
            let boundary = |hay: &str, pat: &str, from: usize| -> Option<usize> {
                let mut at = from;
                while let Some(rel) = hay[at..].find(pat) {
                    let i = at + rel;
                    let after = hay[i + pat.len()..].chars().next();
                    if after.map(|c| c.is_whitespace() || c == '/' || c == '>')
                        .unwrap_or(true)
                    {
                        return Some(i);
                    }
                    at = i + pat.len();
                }
                None
            };
            let close = format!("</{}", tag);
            let open = format!("<{}", tag);
            match boundary(&lower, &close, 0) {
                Some(i) => {
                    let mut nested = 0;
                    let mut at = 0;
                    while let Some(j) = boundary(&lower[..i], &open, at) {
                        nested += 1;
                        at = j + open.len();
                    }
                    let after = &rest[i..];
                    let end = after.find('>').map(|j| j + 1).unwrap_or(after.len());
                    rest = &after[end..];
                    let depth = depth + nested;
                    drop_depth = if depth <= 1 { None } else { Some((tag.clone(), depth - 1)) };
                }
                None => break,
            }
            continue;
        }
        if rest.starts_with("<!--") {
            match rest.find("-->") {
                Some(i) => { rest = &rest[i + 3..]; continue; }
                None => break,
            }
        }
        // '<' only opens markup when followed by a letter, '/', '!'
        // or '?'; in prose (`x < y and y > z`) it is literal text and
        // must not swallow everything up to the next '>' as a tag.
        let opens_markup = rest.strip_prefix('<')
            .and_then(|r| r.chars().next())
            .map(|c| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?'))
            .unwrap_or(false);
        if opens_markup {
            let after_lt = &rest[1..];
            // Find '>' respecting quoted attribute values. A quote
            // only opens a value right after '='; an apostrophe in an
            // unquoted value (`title=it's`) must not swallow the
            // rest of the document.
            let mut quote: Option<char> = None;
            let mut prev_non_ws = '\0';
            let mut end = None;
            for (i, c) in after_lt.char_indices() {
                match quote {
                    Some(q) if c == q => quote = None,
                    Some(_) => {}
                    None if (c == '"' || c == '\'') && prev_non_ws == '=' => {
                        quote = Some(c)
                    }
                    None if c == '>' => { end = Some(i); break; }
                    None => {}
                }
                if !c.is_whitespace() { prev_non_ws = c; }
            }
            let Some(end) = end else { break };
            let inner = after_lt[..end].trim();
            rest = &after_lt[end + 1..];
            if inner.starts_with('!') || inner.starts_with('?') { continue; }
            if let Some(name) = inner.strip_prefix('/') {
                let name = name.trim().split_whitespace().next().unwrap_or("")
                    .to_ascii_lowercase();
                if !name.is_empty() { tokens.push(Token::Close { name }); }
                continue;
            }
            let self_closing = inner.ends_with('/');
            let inner = inner.strip_suffix('/').unwrap_or(inner).trim_end();
            let (name, attr_str) = match inner.find(char::is_whitespace) {
                Some(i) => (&inner[..i], &inner[i..]),
                None => (inner, ""),
            };
            let name = name.to_ascii_lowercase();
            if name.is_empty() || !name.chars().next().unwrap().is_ascii_alphabetic() { continue; }
            // Raw-drop elements are never self-closing in HTML:
            // `<script/>` still swallows everything to `</script>`
            // in a browser, so honouring the slash leaked script
            // text into extracted content.
            if RAW_DROP.contains(&name.as_str()) {
                drop_depth = Some((name, 1));
                continue;
            }
            tokens.push(Token::Open {
                self_closing: self_closing || VOID.contains(&name.as_str()),
                attrs: parse_attrs(attr_str),
                name,
            });
        } else {
            // Start the search past a literal leading '<' so the run
            // is not empty and the '<' itself is kept as text.
            let from = if rest.starts_with('<') { 1 } else { 0 };
            let end = rest[from..].find('<').map(|i| from + i)
                .unwrap_or(rest.len());
            let text = decode_entities(&rest[..end]);
            if !text.is_empty() { tokens.push(Token::Text(text)); }
            rest = &rest[end..];
        }
    }
    tokens
}

/// Collapse runs of whitespace to single spaces and trim.
pub fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Visible text of a token slice (block tags become spaces).
pub fn plain_text(tokens: &[Token]) -> String {
    let mut out = String::new();
    for t in tokens {
        match t {
            Token::Text(s) => { out.push_str(s); out.push(' '); }
            Token::Open { name, .. } | Token::Close { name }
                if matches!(name.as_str(), "p"|"div"|"li"|"br"|"tr"|"h1"|"h2"|"h3"|"h4"|"h5"|"h6"|"article"|"section") =>
            { out.push('\n'); }
            _ => {}
        }
    }
    out.lines().map(collapse_ws).filter(|l| !l.is_empty())
        .collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn drops_script_and_decodes_entities() {
        let toks = tokenize("<p>Tom &amp; Jerry &#8212; ok</p><script>alert('<p>')</script><p>two</p>");
        assert_eq!(plain_text(&toks), "Tom & Jerry \u{2014} ok\ntwo");
    }
    #[test]
    fn raw_drop_self_closing_and_nested_do_not_leak() {
        let toks = tokenize("<p>keep</p><script/>SECRET</script><p>also</p>");
        assert_eq!(plain_text(&toks), "keep\nalso");
        let toks = tokenize("<template><template>x</template>SECRET</template><p>keep</p>");
        assert_eq!(plain_text(&toks), "keep");
    }
    #[test]
    fn attrs_quoted_with_gt() {
        let toks = tokenize("<a href=\"/x?a=1>b\" title='hi'>link</a>");
        assert_eq!(toks[0].attr("href"), Some("/x?a=1>b"));
        assert_eq!(toks[0].attr("title"), Some("hi"));
    }
}
