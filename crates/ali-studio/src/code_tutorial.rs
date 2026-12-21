//! Multi-round-20 Round BF: code tutorial, native Rust.
//! Caller code and caller terminal lines only — nothing is
//! executed, fetched, or invented. Syntax highlighting is a
//! small deterministic tokenizer (keywords/strings/numbers/
//! comments), labelled as simple highlighting, not a parser.

use crate::raster::{check_canvas, encode_rgba, Canvas};
use crate::render_util::{inp, probe_media, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TerminalLine {
    pub text: String,
    /// command | output | error | success
    #[serde(default)]
    pub kind: String,
    /// Extra pause before this line appears (ms).
    #[serde(default)]
    pub delay_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodeTutorialRequest {
    /// typing | highlight | terminal | full
    pub action: String,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub title: String,
    /// Caller language label (rust|python|js|go|... any label).
    #[serde(default)]
    pub language: String,
    /// Caller code text (never executed).
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub terminal: Vec<TerminalLine>,
    /// 1-based lines emphasised in highlight/full.
    #[serde(default)]
    pub highlight_lines: Vec<u32>,
    /// Characters per second for typing (0 = fit duration).
    #[serde(default)]
    pub typing_cps: f64,
    /// midnight | light | contrast
    #[serde(default)]
    pub style: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub fps: u32,
}

impl Default for CodeTutorialRequest {
    fn default() -> Self {
        Self {
            action: "full".into(), output: String::new(), title: String::new(),
            language: String::new(), code: String::new(), terminal: Vec::new(),
            highlight_lines: Vec::new(), typing_cps: 0.0, style: String::new(),
            width: 0, height: 0, duration_ms: 0, fps: 0,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CodeTutorialResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub lines: u32,
    pub chars: u32,
    pub terminal_lines: u32,
    pub language: String,
    pub style: String,
    pub verified: bool,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind { Plain, Keyword, Str, Number, Comment, Type }

const KEYWORDS: &[&str] = &[
    "fn", "let", "mut", "pub", "struct", "enum", "impl", "trait", "for", "while",
    "if", "else", "match", "return", "use", "mod", "const", "static", "async",
    "await", "move", "ref", "in", "loop", "break", "continue", "where", "type",
    "def", "class", "import", "from", "print", "None", "True", "False", "lambda",
    "function", "var", "new", "this", "export", "default", "extends", "switch",
    "case", "try", "catch", "throw", "throws", "void", "int", "float", "double",
    "bool", "boolean", "char", "public", "private", "protected", "final",
    "package", "go", "defer", "select", "interface", "map", "chan", "range",
    "val", "fun", "object", "when", "is", "as", "null", "true", "false", "nil",
    "self", "Self", "super", "yield", "with", "pass", "raise", "global",
];

/// Deterministic simple tokenizer: (text, kind) spans covering
/// the whole line. Strings/comments win over keywords inside.
pub fn tokenize(line: &str) -> Vec<(String, TokenKind)> {
    let chars: Vec<char> = line.chars().collect();
    let mut out: Vec<(String, TokenKind)> = Vec::new();
    let push = |s: String, k: TokenKind, out: &mut Vec<(String, TokenKind)>| {
        if s.is_empty() { return; }
        if let Some(last) = out.last_mut() {
            if last.1 == k { last.0.push_str(&s); return; }
        }
        out.push((s, k));
    };
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        // Comments: // or # (but not inside strings, handled by order).
        if (c == '/' && chars.get(i + 1) == Some(&'/')) || c == '#' {
            let s: String = chars[i..].iter().collect();
            push(s, TokenKind::Comment, &mut out);
            break;
        }
        if c == '"' || c == '\'' || c == '`' {
            let q = c;
            let mut j = i + 1;
            while j < chars.len() {
                if chars[j] == '\\' { j += 2; continue; }
                if chars[j] == q { j += 1; break; }
                j += 1;
            }
            let s: String = chars[i..j.min(chars.len())].iter().collect();
            push(s, TokenKind::Str, &mut out);
            i = j;
            continue;
        }
        if c.is_ascii_digit() {
            let mut j = i;
            while j < chars.len()
                && (chars[j].is_ascii_alphanumeric() || chars[j] == '.' || chars[j] == '_') {
                j += 1;
            }
            let s: String = chars[i..j].iter().collect();
            push(s, TokenKind::Number, &mut out);
            i = j;
            continue;
        }
        if c.is_alphabetic() || c == '_' {
            let mut j = i;
            while j < chars.len() && (chars[j].is_alphanumeric() || chars[j] == '_') {
                j += 1;
            }
            let s: String = chars[i..j].iter().collect();
            let kind = if KEYWORDS.contains(&s.as_str()) {
                TokenKind::Keyword
            } else if s.chars().next().map(|c| c.is_uppercase()).unwrap_or(false) {
                TokenKind::Type
            } else {
                TokenKind::Plain
            };
            push(s, kind, &mut out);
            i = j;
            continue;
        }
        push(c.to_string(), TokenKind::Plain, &mut out);
        i += 1;
    }
    out
}

/// Characters visible at `ms` for a typing segment of `seg_ms`.
pub fn revealed_chars(total: usize, ms: u64, seg_ms: u64, cps: f64) -> usize {
    if seg_ms == 0 { return total; }
    if cps > 0.0 {
        return ((ms as f64 / 1000.0 * cps) as usize).min(total);
    }
    // Fit: finish typing at 85% of the segment, then hold.
    let frac = (ms as f64 / (seg_ms as f64 * 0.85)).clamp(0.0, 1.0);
    ((total as f64 * frac) as usize).min(total)
}

struct Style {
    bg: [u8; 4], panel: [u8; 3], ink: [u8; 3], muted: [u8; 3],
    keyword: [u8; 3], string: [u8; 3], number: [u8; 3], comment: [u8; 3],
    typ: [u8; 3], accent: [u8; 3], highlight: [u8; 3],
}

fn style_colors(style: &str) -> Result<Style> {
    Ok(match style {
        "" | "midnight" => Style {
            bg: [16, 20, 32, 255], panel: [24, 30, 46], ink: [232, 238, 250],
            muted: [140, 155, 180], keyword: [255, 150, 200], string: [160, 230, 170],
            number: [255, 195, 110], comment: [110, 125, 150], typ: [130, 210, 255],
            accent: [90, 220, 190], highlight: [52, 62, 92],
        },
        "light" => Style {
            bg: [246, 248, 252, 255], panel: [255, 255, 255], ink: [30, 38, 56],
            muted: [115, 128, 150], keyword: [190, 30, 110], string: [20, 130, 60],
            number: [200, 110, 10], comment: [130, 140, 160], typ: [20, 100, 200],
            accent: [0, 150, 130], highlight: [255, 240, 190],
        },
        "contrast" => Style {
            bg: [0, 0, 0, 255], panel: [12, 12, 16], ink: [255, 255, 255],
            muted: [190, 190, 200], keyword: [255, 255, 0], string: [0, 255, 140],
            number: [255, 170, 0], comment: [170, 170, 190], typ: [0, 220, 255],
            accent: [255, 80, 200], highlight: [70, 70, 20],
        },
        other => return Err(inp(format!("unknown style {other:?} (midnight|light|contrast)"))),
    })
}

fn token_color(st: &Style, k: TokenKind) -> [u8; 3] {
    match k {
        TokenKind::Plain => st.ink,
        TokenKind::Keyword => st.keyword,
        TokenKind::Str => st.string,
        TokenKind::Number => st.number,
        TokenKind::Comment => st.comment,
        TokenKind::Type => st.typ,
    }
}

/// Draw one code line left-aligned at x, vertically centred y.
fn draw_code_line(cv: &mut Canvas, st: &Style, line: &str, x: f32, y: f32, size: f32) -> f32 {
    let mut cx = x;
    for (text, kind) in tokenize(line) {
        let w = cv.text_width(&text, size);
        cv.text(&text, cx + w / 2.0, y, size, token_color(st, kind));
        cx += w;
    }
    cx
}

pub fn run_code_tutorial(req: &CodeTutorialRequest) -> Result<CodeTutorialResult> {
    let action = req.action.as_str();
    if !matches!(action, "typing" | "highlight" | "terminal" | "full") {
        return Err(inp(format!(
            "unknown code-tutorial action {action:?} (typing|highlight|terminal|full)")));
    }
    if req.output.trim().is_empty() {
        return Err(inp("code-tutorial needs output"));
    }
    let code_lines: Vec<String> = req.code.replace('\r', "").lines().map(|s| s.to_string()).collect();
    if code_lines.len() > 200 || req.code.chars().count() > 40_000 {
        return Err(inp("code-tutorial caps: 200 lines / 40000 chars"));
    }
    if req.terminal.len() > 100 {
        return Err(inp("code-tutorial caps: terminal 100 lines"));
    }
    for t in &req.terminal {
        if !matches!(t.kind.as_str(), "" | "command" | "output" | "error" | "success") {
            return Err(inp(format!(
                "unknown terminal kind {:?} (command|output|error|success)", t.kind)));
        }
    }
    match action {
        "typing" | "highlight" if code_lines.is_empty() => {
            return Err(inp("code-tutorial typing/highlight needs caller code (nothing is executed or invented)"));
        }
        "terminal" if req.terminal.is_empty() => {
            return Err(inp("code-tutorial terminal needs terminal[] caller lines (nothing is executed)"));
        }
        "full" if code_lines.is_empty() && req.terminal.is_empty() => {
            return Err(inp("code-tutorial full needs code or terminal[]"));
        }
        _ => {}
    }
    if req.typing_cps < 0.0 || req.typing_cps > 500.0 || !req.typing_cps.is_finite() {
        return Err(inp("typing_cps outside 0..=500"));
    }
    let style_name = if req.style.is_empty() { "midnight" } else { &req.style };
    let st = style_colors(style_name)?;

    let show_code = matches!(action, "typing" | "highlight" | "full") && !code_lines.is_empty();
    let show_term = matches!(action, "terminal" | "full") && !req.terminal.is_empty();
    let code_ms = if show_code { 7000 } else { 0 };
    // Terminal line appearance times (cumulative, min 500ms apart).
    let term_times: Vec<u64> = {
        let mut v = Vec::new();
        let mut t = 400u64;
        for line in &req.terminal {
            t += line.delay_ms;
            v.push(t);
            t += if line.kind == "command" { 900 } else { 550 };
        }
        v
    };
    let term_ms = if show_term {
        term_times.last().copied().unwrap_or(0) + 1800
    } else { 0 };
    let planned = if req.duration_ms > 0 {
        req.duration_ms
    } else {
        (code_ms + term_ms).max(4000)
    };
    let (w, h, duration_ms, fps) = check_canvas(
        if req.width == 0 { 1280 } else { req.width },
        if req.height == 0 { 720 } else { req.height },
        planned.max(500),
        if req.fps == 0 { 30 } else { req.fps },
    )?;
    let frames = (duration_ms * fps as u64 / 1000).max(1) as u32;
    // Scale segments if caller fixed a shorter duration.
    let scale = if code_ms + term_ms > 0 {
        duration_ms as f64 / (code_ms + term_ms) as f64
    } else { 1.0 };
    let code_seg = (code_ms as f64 * scale) as u64;

    let total_chars: usize = code_lines.iter().map(|l| l.chars().count() + 1).sum();
    let title = req.title.clone();
    let language = req.language.clone();
    let terminal = req.terminal.clone();
    let highlight: Vec<u32> = req.highlight_lines.clone();
    let cps = req.typing_cps;
    let typing = action == "typing" || action == "full";
    let output = PathBuf::from(&req.output);
    encode_rgba(&output, w, h, fps, frames, false, "", None, |frame| {
        let ms = frame as u64 * 1000 / fps as u64;
        let mut cv = Canvas::new(w, h, st.bg);
        let (fw, fh) = (w as f32, h as f32);
        let in_code = show_code && (ms < code_seg || !show_term);
        // Window chrome.
        cv.rounded_rect(fw * 0.04, fh * 0.05, fw * 0.96, fh * 0.95, 18.0, st.panel, 1.0);
        for (i, c) in [[255, 95, 86], [255, 190, 60], [60, 210, 110]].iter().enumerate() {
            cv.disc(fw * (0.075 + 0.032 * i as f32), fh * 0.105, fh * 0.016, *c, 1.0);
        }
        let head = if !title.trim().is_empty() {
            title.clone()
        } else if in_code {
            if language.trim().is_empty() { "code".into() } else { format!("main.{}", language.trim()) }
        } else {
            "terminal".into()
        };
        cv.text(&head, fw / 2.0, fh * 0.105, (fh * 0.04).clamp(18.0, 56.0), st.muted);
        if in_code {
            if !language.trim().is_empty() {
                cv.rounded_rect(fw * 0.84, fh * 0.075, fw * 0.945, fh * 0.135, 10.0, st.accent, 0.9);
                cv.text(language.trim(), fw * 0.892, fh * 0.105, (fh * 0.042).clamp(18.0, 56.0), [10, 16, 24]);
            }
            let n = code_lines.len().max(1);
            let size = ((fh * 0.78) / (n as f32 * 1.45)).clamp(13.0, fh * 0.052);
            let line_h = size * 1.45;
            let top = fh * 0.17;
            let revealed = if typing {
                revealed_chars(total_chars, ms, code_seg, cps)
            } else {
                total_chars
            };
            let mut budget = revealed;
            let mut cursor: Option<(f32, f32)> = None;
            for (i, line) in code_lines.iter().enumerate() {
                let y = top + line_h * (i as f32 + 0.5);
                if y > fh * 0.93 { break; }
                let lno = (i + 1) as u32;
                if highlight.contains(&lno) {
                    cv.rect(fw * 0.055, y - line_h * 0.48, fw * 0.945, y + line_h * 0.48, st.highlight, 0.85);
                    cv.rect(fw * 0.055, y - line_h * 0.48, fw * 0.062, y + line_h * 0.48, st.accent, 1.0);
                }
                let num = format!("{}", lno);
                cv.text(&num, fw * 0.095, y, size * 0.85, st.muted);
                let line_chars = line.chars().count();
                let show = budget.min(line_chars);
                let partial: String = line.chars().take(show).collect();
                let end_x = draw_code_line(&mut cv, &st, &partial, fw * 0.13, y, size);
                if budget <= line_chars {
                    cursor = Some((end_x + size * 0.15, y));
                    // Still draw remaining line numbers faintly.
                    for (j, _) in code_lines.iter().enumerate().skip(i + 1) {
                        let y2 = top + line_h * (j as f32 + 0.5);
                        if y2 > fh * 0.93 { break; }
                        cv.text(&format!("{}", j + 1), fw * 0.095, y2, size * 0.85, st.muted);
                    }
                    break;
                }
                budget -= line_chars + 1;
            }
            if typing {
                if let Some((cx, cy)) = cursor {
                    if (ms / 500) % 2 == 0 {
                        cv.rect(cx, cy - size * 0.55, cx + size * 0.14, cy + size * 0.55, st.accent, 1.0);
                    }
                }
            }
        } else {
            // Terminal replay.
            let tms = ((ms - code_seg) as f64 / scale.max(0.01)) as u64;
            let size = (fh * 0.042).clamp(16.0, 58.0);
            let line_h = size * 1.5;
            let top = fh * 0.18;
            let mut last_y = top;
            let mut shown = 0usize;
            for (i, line) in terminal.iter().enumerate() {
                if tms < term_times[i] { break; }
                shown += 1;
                let y = top + line_h * (i as f32 + 0.5);
                if y > fh * 0.92 { break; }
                last_y = y;
                let (prefix, color) = match line.kind.as_str() {
                    "command" => ("$ ", st.accent),
                    "error" => ("! ", [255, 105, 105]),
                    "success" => ("+ ", [110, 230, 150]),
                    _ => ("  ", st.ink),
                };
                let text = format!("{prefix}{}", line.text);
                let tw = cv.text_width(&text, size);
                cv.text(&text, fw * 0.08 + tw / 2.0, y, size,
                        if line.kind == "command" { st.ink } else { color });
                if line.kind == "command" {
                    let pw = cv.text_width("$ ", size);
                    cv.text("$ ", fw * 0.08 + pw / 2.0, y, size, st.accent);
                }
            }
            if (ms / 500) % 2 == 0 {
                let cy = if shown == 0 { top + line_h * 0.5 } else { last_y + line_h };
                if cy < fh * 0.93 {
                    cv.rect(fw * 0.08, cy - size * 0.5, fw * 0.08 + size * 0.55, cy + size * 0.5, st.accent, 0.9);
                }
            }
        }
        cv.px
    })?;

    let info = probe_media(&output)?;
    Ok(CodeTutorialResult {
        action: action.into(),
        output: output.display().to_string(),
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        frames,
        lines: code_lines.len() as u32,
        chars: total_chars as u32,
        terminal_lines: req.terminal.len() as u32,
        language: req.language.clone(),
        style: style_name.into(),
        verified: info.width == w && info.height == h
            && (info.duration_ms as i64 - duration_ms as i64).abs() <= 700,
        notes: vec![
            "caller code/terminal lines only; nothing is executed".into(),
            "highlighting is a simple deterministic tokenizer, not a language parser".into(),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizer_and_reveal_and_refusals() {
        let toks = tokenize("let x = \"fn // not comment\"; // real");
        assert!(toks.iter().any(|(s, k)| s == "let" && *k == TokenKind::Keyword));
        assert!(toks.iter().any(|(s, k)| s.contains("not comment") && *k == TokenKind::Str));
        assert!(toks.iter().any(|(s, k)| s == "// real" && *k == TokenKind::Comment));
        let toks = tokenize("value = 42.5 + Count");
        assert!(toks.iter().any(|(s, k)| s == "42.5" && *k == TokenKind::Number));
        assert!(toks.iter().any(|(s, k)| s == "Count" && *k == TokenKind::Type));
        // Spans cover the line exactly.
        let line = "fn main() { println!(\"hi\"); }";
        let joined: String = tokenize(line).iter().map(|(s, _)| s.as_str()).collect();
        assert_eq!(joined, line);
        assert_eq!(revealed_chars(100, 0, 7000, 0.0), 0);
        assert_eq!(revealed_chars(100, 7000, 7000, 0.0), 100);
        assert_eq!(revealed_chars(100, 1000, 7000, 20.0), 20);
        for req in [
            CodeTutorialRequest { action: "typing".into(), output: "o.mp4".into(), ..Default::default() },
            CodeTutorialRequest { action: "terminal".into(), output: "o.mp4".into(), ..Default::default() },
            CodeTutorialRequest { action: "bogus".into(), output: "o.mp4".into(), ..Default::default() },
            CodeTutorialRequest {
                action: "terminal".into(), output: "o.mp4".into(),
                terminal: vec![TerminalLine { text: "x".into(), kind: "shout".into(), delay_ms: 0 }],
                ..Default::default()
            },
        ] {
            assert!(run_code_tutorial(&req).is_err());
        }
    }
}
