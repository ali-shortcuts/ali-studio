//! HTML -> Markdown conversion (clean-room). Links/images are resolved
//! against the page URL; non-http(s) targets are rendered as plain text.
use crate::html::{collapse_ws, tokenize, Token};
use crate::urlnorm::resolve;

pub(crate) fn escape_md(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        // '<'/'>' included: page text like `&lt;img onerror=...&gt;`
        // must stay text in the report, not become live HTML when
        // the Markdown is rendered. '|' keeps table cells intact,
        // '~'/'!' block strikethrough fences and image syntax.
        if matches!(c, '\\' | '`' | '*' | '_' | '[' | ']' | '#'
                       | '<' | '>' | '|' | '~' | '!') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Escape a line-start sequence that Markdown would read as structure
/// (list item, quote, setext/rule) when it is really prose.
fn escape_line_start(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(c @ ('-' | '+' | '>' | '=')) => format!("\\{c}{}", chars.as_str()),
        Some(c) if c.is_ascii_digit() => {
            let digits: usize = text.chars().take_while(|c| c.is_ascii_digit()).count();
            let after = &text[digits..];
            if after.starts_with(". ") || after.starts_with(") ") {
                format!("{}\\{}{}", &text[..digits], &after[..1], &after[1..])
            } else {
                text.to_string()
            }
        }
        _ => text.to_string(),
    }
}

/// A link destination must not contain a bare unbalanced ')' (it would
/// end the Markdown link early) or angle brackets; percent-encode them.
fn md_dest(url: &str) -> String {
    url.replace('(', "%28").replace(')', "%29")
        .replace('<', "%3C").replace('>', "%3E").replace('"', "%22")
}

fn longest_backtick_run(s: &str) -> usize {
    let mut best = 0;
    let mut cur = 0;
    for c in s.chars() {
        if c == '`' { cur += 1; best = best.max(cur); } else { cur = 0; }
    }
    best
}

struct Ctx<'a> {
    base: &'a str,
    out: String,
    list_stack: Vec<Option<(i64, i64)>>, // None = bullet, Some((counter, step))
    /// Buffered <pre> content: the fence length depends on the longest
    /// backtick run inside, so it can only be chosen at the close tag.
    pre_buf: Option<String>,
    /// Buffered inline <code> content, same reason for its delimiter.
    code_buf: Option<String>,
    link_stack: Vec<Option<String>>,
    table_row: Vec<String>,
    in_table: bool,
    table_rows: usize,
    cell: Option<String>,
    /// A closing inline marker (** / ` / ](url)) was just emitted, so
    /// following text with leading whitespace needs its space back
    /// (the marker itself must not get one after an opening marker).
    just_closed_inline: bool,
    /// Open <strong>/<em> counts, so unclosed inline markup is closed
    /// at EOF instead of bolding/italicising the rest of the report.
    strong_open: usize,
    em_open: usize,
}

impl Ctx<'_> {
    fn blank_line(&mut self) {
        if self.cell.is_some() { return; }
        while self.out.ends_with(' ') { self.out.pop(); }
        if !self.out.is_empty() && !self.out.ends_with("\n\n") {
            if self.out.ends_with('\n') { self.out.push('\n'); }
            else { self.out.push_str("\n\n"); }
        }
    }
    /// Inline markup goes into the open table cell when there is one,
    /// not into the page output (which used to corrupt both).
    fn push_raw(&mut self, s: &str) {
        match &mut self.cell {
            Some(cell) => cell.push_str(s),
            None => self.out.push_str(s),
        }
    }
    fn push_text(&mut self, raw: &str) {
        if let Some(buf) = &mut self.pre_buf {
            buf.push_str(raw);
            return;
        }
        if let Some(buf) = &mut self.code_buf {
            buf.push_str(raw);
            return;
        }
        if self.cell.is_some() {
            let text = collapse_ws(raw);
            let cell = self.cell.as_mut().unwrap();
            if text.is_empty() {
                if !cell.is_empty() && !cell.ends_with(' ') { cell.push(' '); }
                return;
            }
            let leading_ws = raw.chars().next().map(|c| c.is_whitespace()).unwrap_or(false);
            let trailing_ws = raw.chars().last().map(|c| c.is_whitespace()).unwrap_or(false);
            if leading_ws && !cell.is_empty()
                && (self.just_closed_inline || !cell.ends_with([' ', '[', '*', '`']))
            {
                cell.push(' ');
            }
            cell.push_str(&escape_md(&text));
            if trailing_ws { cell.push(' '); }
            self.just_closed_inline = false;
            return;
        }
        let text = collapse_ws(raw);
        if text.is_empty() {
            if !self.out.ends_with([' ', '\n']) && !self.out.is_empty() { self.out.push(' '); }
            return;
        }
        let leading_ws = raw.chars().next().map(|c| c.is_whitespace()).unwrap_or(false);
        let trailing_ws = raw.chars().last().map(|c| c.is_whitespace()).unwrap_or(false);
        let starts_punct = text.starts_with([',', '.', '!', '?', ';', ':', ')', ']']);
        if leading_ws && !starts_punct && !self.out.is_empty()
            && (self.just_closed_inline
                || !self.out.ends_with([' ', '\n', '(', '[', '*', '`']))
        {
            self.out.push(' ');
        }
        self.just_closed_inline = false;
        let at_line_start = self.out.is_empty() || self.out.ends_with('\n');
        let escaped = escape_md(&text);
        if at_line_start {
            self.out.push_str(&escape_line_start(&escaped));
        } else {
            self.out.push_str(&escaped);
        }
        if trailing_ws && !self.out.ends_with([' ', '\n']) {
            self.out.push(' ');
        }
    }
    fn flush_pre(&mut self) {
        let Some(content) = self.pre_buf.take() else { return };
        // Browsers strip one leading newline of <pre> content.
        let content = content.strip_prefix('\n').unwrap_or(&content).to_string();
        if self.cell.is_some() {
            let flat = escape_md(&collapse_ws(&content));
            self.push_raw(&flat);
            return;
        }
        let fence = "`".repeat((longest_backtick_run(&content) + 1).max(3));
        self.blank_line();
        self.out.push_str(&fence);
        self.out.push('\n');
        self.out.push_str(&content);
        if !content.ends_with('\n') { self.out.push('\n'); }
        self.out.push_str(&fence);
        self.blank_line();
    }
    fn flush_code(&mut self) {
        let Some(content) = self.code_buf.take() else { return };
        let content = collapse_ws(&content);
        let delim = "`".repeat(longest_backtick_run(&content) + 1);
        let pad = if content.starts_with('`') || content.ends_with('`') { " " } else { "" };
        self.push_raw(&format!("{delim}{pad}{content}{pad}{delim}"));
        self.just_closed_inline = true;
    }
    fn flush_cell(&mut self) {
        if !self.in_table {
            // A stray </td> outside a table must not seed the next
            // table's first row.
            self.cell = None;
            return;
        }
        if let Some(cell) = self.cell.take() {
            let cell = collapse_ws(&cell);
            let mut out = String::with_capacity(cell.len());
            let mut backslashes = 0usize;
            for c in cell.chars() {
                if c == '|' && backslashes % 2 == 0 { out.push('\\'); }
                out.push(c);
                backslashes = if c == '\\' { backslashes + 1 } else { 0 };
            }
            self.table_row.push(out);
        }
    }
    fn flush_row(&mut self) {
        self.flush_cell();
        if self.in_table && !self.table_row.is_empty() {
            self.out.push_str(&format!("| {} |\n", self.table_row.join(" | ")));
            self.table_rows += 1;
            if self.table_rows == 1 {
                let sep = vec!["---"; self.table_row.len()].join(" | ");
                self.out.push_str(&format!("| {} |\n", sep));
            }
            self.table_row.clear();
        }
    }
}

pub fn html_to_markdown(html: &str, base_url: &str) -> String {
    tokens_to_markdown(&tokenize(html), base_url)
}

pub fn tokens_to_markdown(tokens: &[Token], base_url: &str) -> String {
    let mut ctx = Ctx { base: base_url, out: String::new(), list_stack: Vec::new(),
        pre_buf: None, code_buf: None, link_stack: Vec::new(), table_row: Vec::new(),
        in_table: false, table_rows: 0, cell: None, just_closed_inline: false,
        strong_open: 0, em_open: 0 };
    for (tok_idx, tok) in tokens.iter().enumerate() {
        // Inside <pre>/<code>, markup is literal text: only the
        // matching close tag ends the buffer.
        if ctx.pre_buf.is_some() {
            match tok {
                Token::Text(s) => ctx.push_text(s),
                Token::Close { name } if name == "pre" => ctx.flush_pre(),
                _ => {}
            }
            continue;
        }
        if ctx.code_buf.is_some() {
            match tok {
                Token::Text(s) => ctx.push_text(s),
                Token::Close { name } if name == "code" => ctx.flush_code(),
                _ => {}
            }
            continue;
        }
        match tok {
            Token::Text(s) => ctx.push_text(s),
            Token::Open { name, self_closing, .. } => {
                match name.as_str() {
                    "h1"|"h2"|"h3"|"h4"|"h5"|"h6" => {
                        if ctx.cell.is_some() {
                            ctx.push_raw(" ");
                        } else {
                            ctx.blank_line();
                            let level = name[1..].parse::<usize>().unwrap_or(1);
                            ctx.out.push_str(&"#".repeat(level));
                            ctx.out.push(' ');
                        }
                    }
                    "p" | "div" | "article" | "section" | "main" | "figure" | "figcaption" => ctx.blank_line(),
                    "br" => {
                        if ctx.cell.is_some() { ctx.push_raw(" "); }
                        else { ctx.out.push_str("  \n"); }
                    }
                    "hr" => {
                        if ctx.cell.is_some() { ctx.push_raw(" --- "); }
                        else {
                            ctx.blank_line();
                            ctx.out.push_str("---");
                            ctx.blank_line();
                        }
                    }
                    "strong" | "b" => {
                        ctx.push_raw("**");
                        ctx.strong_open += 1;
                        ctx.just_closed_inline = false;
                    }
                    "em" | "i" => {
                        ctx.push_raw("*");
                        ctx.em_open += 1;
                        ctx.just_closed_inline = false;
                    }
                    "code" => ctx.code_buf = Some(String::new()),
                    "pre" => ctx.pre_buf = Some(String::new()),
                    "blockquote" => {
                        if ctx.cell.is_some() { ctx.push_raw(" "); }
                        else { ctx.blank_line(); ctx.out.push_str("> "); }
                    }
                    "ul" => { ctx.blank_line(); ctx.list_stack.push(None); }
                    "ol" => {
                        ctx.blank_line();
                        // <ol start="5"> continues numbering at 5;
                        // reversed counts down, starting at the item
                        // count when no start is given.
                        let reversed = tok.attr("reversed").is_some();
                        let step: i64 = if reversed { -1 } else { 1 };
                        let start = tok.attr("start")
                            .and_then(|v| v.trim().parse::<i64>().ok())
                            .unwrap_or_else(|| {
                                if !reversed { return 1; }
                                let mut depth = 0usize;
                                let mut count = 0i64;
                                for t in &tokens[tok_idx + 1..] {
                                    match t {
                                        Token::Open { name, .. }
                                            if matches!(name.as_str(), "ol" | "ul") =>
                                        {
                                            depth += 1;
                                        }
                                        Token::Close { name }
                                            if matches!(name.as_str(), "ol" | "ul") =>
                                        {
                                            if depth == 0 { break; }
                                            depth -= 1;
                                        }
                                        Token::Open { name, .. }
                                            if name == "li" && depth == 0 =>
                                        {
                                            count += 1;
                                        }
                                        _ => {}
                                    }
                                }
                                count.max(1)
                            });
                        ctx.list_stack.push(Some((start.saturating_sub(step), step)));
                    }
                    "li" => {
                        let value = tok.attr("value")
                            .and_then(|v| v.trim().parse::<i64>().ok());
                        let marker = match ctx.list_stack.last_mut() {
                            Some(Some((n, step))) => {
                                *n = value.unwrap_or_else(|| n.saturating_add(*step));
                                format!("{}. ", n)
                            }
                            _ => "- ".to_string(),
                        };
                        if ctx.cell.is_some() {
                            ctx.push_raw(&marker);
                        } else {
                            if !ctx.out.ends_with('\n') && !ctx.out.is_empty() {
                                ctx.out.push('\n');
                            }
                            let indent = "  ".repeat(
                                ctx.list_stack.len().saturating_sub(1));
                            ctx.out.push_str(&format!("{indent}{marker}"));
                        }
                    }
                    "a" => {
                        let href = tok.attr("href").and_then(|h| resolve(ctx.base, h));
                        if href.is_some() { ctx.push_raw("["); }
                        ctx.link_stack.push(href);
                        ctx.just_closed_inline = false;
                    }
                    "img" => {
                        if let Some(src) = tok.attr("src").and_then(|s| resolve(ctx.base, s)) {
                            let alt = collapse_ws(tok.attr("alt").unwrap_or(""));
                            let img = format!("![{}]({})", escape_md(&alt), md_dest(&src));
                            ctx.push_raw(&img);
                            ctx.just_closed_inline = true;
                        }
                    }
                    "table" if ctx.cell.is_none() => {
                        if ctx.in_table { ctx.flush_row(); }
                        ctx.blank_line(); ctx.in_table = true; ctx.table_rows = 0;
                    }
                    // Implicit closes: <td>a<td>b and <tr>..<tr> are
                    // how real tables are often written.
                    "tr" if ctx.in_table => ctx.flush_row(),
                    "td" | "th" if ctx.in_table => {
                        ctx.flush_cell();
                        ctx.cell = Some(String::new());
                    }
                    _ => {}
                }
                let _ = self_closing;
            }
            Token::Close { name } => {
                match name.as_str() {
                    "h1"|"h2"|"h3"|"h4"|"h5"|"h6" | "p" | "div" | "article"
                    | "section" | "main" | "figure" | "figcaption" | "blockquote" => ctx.blank_line(),
                    "strong" | "b" => {
                        if ctx.strong_open > 0 {
                            ctx.strong_open -= 1;
                            ctx.push_raw("**");
                            ctx.just_closed_inline = true;
                        }
                    }
                    "em" | "i" => {
                        if ctx.em_open > 0 {
                            ctx.em_open -= 1;
                            ctx.push_raw("*");
                            ctx.just_closed_inline = true;
                        }
                    }
                    "ul" | "ol" => { ctx.list_stack.pop(); ctx.blank_line(); }
                    "a" => {
                        if let Some(Some(href)) = ctx.link_stack.pop() {
                            ctx.push_raw(&format!("]({})", md_dest(&href)));
                            ctx.just_closed_inline = true;
                        }
                    }
                    "td" | "th" => ctx.flush_cell(),
                    "tr" => ctx.flush_row(),
                    "table" => {
                        ctx.flush_row();
                        ctx.in_table = false;
                        ctx.blank_line();
                    }
                    _ => {}
                }
            }
        }
    }
    // Unclosed <pre>/<code> at EOF still carries its content.
    ctx.flush_pre();
    ctx.flush_code();
    // Close unclosed inline markup / links / table at EOF instead of
    // losing the table row or letting **/[ run to the end of the
    // report. Link closes first (it opened inside the strong), then
    // em/strong markers, then the pending table row.
    // Attach closers to the last text, not after the blank line a
    // closing block tag already emitted.
    if ctx.cell.is_none()
        && (!ctx.link_stack.is_empty() || ctx.em_open > 0 || ctx.strong_open > 0)
    {
        while ctx.out.ends_with([' ', '\n']) { ctx.out.pop(); }
    }
    while let Some(link) = ctx.link_stack.pop() {
        if let Some(href) = link {
            ctx.push_raw(&format!("]({})", md_dest(&href)));
        }
    }
    while ctx.em_open > 0 { ctx.em_open -= 1; ctx.push_raw("*"); }
    while ctx.strong_open > 0 { ctx.strong_open -= 1; ctx.push_raw("**"); }
    if ctx.in_table {
        ctx.flush_row();
        ctx.in_table = false;
    }
    // Tidy: no trailing spaces, at most one blank line, single trailing
    // \n — but fenced code is verbatim: blank lines and trailing spaces
    // inside it are content, not layout.
    let mut lines: Vec<String> = Vec::new();
    let mut fence: Option<usize> = None;
    for line in ctx.out.lines() {
        let trimmed = line.trim();
        let backticks = trimmed.chars().take_while(|c| *c == '`').count();
        let is_fence_line = backticks >= 3 && trimmed[backticks..].trim().is_empty();
        match fence {
            Some(open_len) => {
                lines.push(line.to_string());
                if is_fence_line && backticks >= open_len { fence = None; }
            }
            None if is_fence_line => {
                fence = Some(backticks);
                lines.push(trimmed.to_string());
            }
            None => {
                let line = line.trim_end().to_string();
                if line.is_empty()
                    && lines.last().map(|l: &String| l.is_empty()).unwrap_or(true)
                {
                    continue;
                }
                lines.push(line);
            }
        }
    }
    while lines.last().map(|l| l.is_empty()).unwrap_or(false) { lines.pop(); }
    if lines.is_empty() { String::new() } else { format!("{}\n", lines.join("\n")) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn converts_core_constructs() {
        let html = "<h1>Title</h1><p>Hello <strong>world</strong>, see \
                    <a href=\"/docs\">docs</a> and <a href=\"javascript:x()\">bad</a>.</p>\
                    <ul><li>one</li><li>two</li></ul><ol><li>first</li></ol>\
                    <pre>let x = 1;\nlet y = 2;</pre>\
                    <table><tr><th>A</th><th>B</th></tr><tr><td>1</td><td>2</td></tr></table>\
                    <img src=\"pic.png\" alt=\"A pic\">";
        let md = html_to_markdown(html, "https://ex.com/page");
        assert!(md.contains("# Title"), "{}", md);
        assert!(md.contains("Hello **world**"), "{}", md);
        assert!(md.contains("[docs](https://ex.com/docs)"), "{}", md);
        assert!(!md.contains("javascript:"), "{}", md);
        assert!(md.contains("- one") && md.contains("1. first"), "{}", md);
        assert!(md.contains("```\nlet x = 1;"), "{}", md);
        assert!(md.contains("| A | B |") && md.contains("| 1 | 2 |"), "{}", md);
        assert!(md.contains("![A pic](https://ex.com/pic.png)"), "{}", md);
    }
    #[test]
    fn pre_fence_and_inline_code_survive_backticks() {
        // Regression: a ``` line inside <pre> closed the fence early
        // (rest of the code became prose), blank lines inside code
        // were collapsed by the tidy pass, and a backtick inside
        // inline <code> ended the code span.
        let html = "<pre>before\n```\ninside\n\n\nafter</pre>\
                    <p>use <code>a`b</code> here</p>";
        let md = html_to_markdown(html, "https://ex.com/");
        assert!(md.contains("````\nbefore\n```\ninside\n\n\nafter\n````"), "{}", md);
        assert!(md.contains("``a`b``"), "{}", md);
    }
    #[test]
    fn table_cell_inline_markup_and_ol_start_and_paren_link() {
        // Regression: link/strong markup inside a table cell was
        // written to the page output instead of the cell, <ol start>
        // was ignored, and an unbalanced ')' in a link destination
        // terminated the Markdown link early.
        let html = "<table><tr><th>Name</th></tr>\
                    <tr><td><strong><a href=\"/a_)b\">go</a></strong></td></tr></table>\
                    <ol start=\"5\"><li>five</li><li>six</li></ol>";
        let md = html_to_markdown(html, "https://ex.com/");
        assert!(md.contains("| **[go](https://ex.com/a_%29b)** |"), "{}", md);
        assert!(md.contains("5. five") && md.contains("6. six"), "{}", md);
    }
}
