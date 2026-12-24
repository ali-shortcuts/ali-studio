//! Multi-round-8 Round X: education pack, native Rust.
//! Quiz with countdown + answer reveal, flashcards with flip
//! animation, lesson chapter cards, and a printable worksheet
//! HTML export (questions + writing lines + separate answer
//! key). All questions/answers caller-supplied — nothing
//! invented, no weights.

use crate::meme::wrap_text;
use crate::raster::{check_canvas, ease_in_out, ease_out, encode_rgba, Canvas};
use crate::render_util::{inp, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct QuizQuestion {
    pub question: String,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub correct_index: usize,
    #[serde(default)]
    pub explanation: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Flashcard {
    pub front: String,
    #[serde(default)]
    pub back: String,
    #[serde(default)]
    pub hint: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LessonChapter {
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EducationRequest {
    /// quiz | flashcard | chapters | worksheet | full
    pub action: String,
    #[serde(default)]
    pub output: String,
    /// Optional worksheet HTML written alongside `full`.
    #[serde(default)]
    pub worksheet_output: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub questions: Vec<QuizQuestion>,
    #[serde(default)]
    pub cards: Vec<Flashcard>,
    #[serde(default)]
    pub chapters: Vec<LessonChapter>,
    /// Countdown seconds per quiz question (default 5).
    #[serde(default)]
    pub countdown_s: u64,
    /// classroom | playful | minimal
    #[serde(default)]
    pub style: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub fps: u32,
    #[serde(default)]
    pub audio_path: Option<String>,
    #[serde(default)]
    pub fa_digits: bool,
}

impl Default for EducationRequest {
    fn default() -> Self {
        Self {
            action: "full".into(),
            output: String::new(),
            worksheet_output: None,
            title: String::new(),
            subject: String::new(),
            questions: Vec::new(),
            cards: Vec::new(),
            chapters: Vec::new(),
            countdown_s: 0,
            style: String::new(),
            width: 0,
            height: 0,
            fps: 0,
            audio_path: None,
            fa_digits: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EducationResult {
    pub action: String,
    pub output: String,
    pub worksheet_output: Option<String>,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub questions: u32,
    pub cards: u32,
    pub chapters: u32,
    pub style: String,
    pub verified: bool,
    pub notes: Vec<String>,
}

struct Style {
    bg: [u8; 4],
    panel: [u8; 3],
    ink: [u8; 3],
    accent: [u8; 3],
    good: [u8; 3],
}

fn style_colors(style: &str) -> Result<Style> {
    Ok(match style {
        "" | "classroom" => Style {
            bg: [18, 30, 28, 255],
            panel: [28, 44, 40],
            ink: [244, 250, 246],
            accent: [250, 190, 60],
            good: [60, 200, 120],
        },
        "playful" => Style {
            bg: [30, 22, 58, 255],
            panel: [48, 38, 86],
            ink: [255, 250, 240],
            accent: [255, 140, 90],
            good: [80, 220, 160],
        },
        "minimal" => Style {
            bg: [246, 247, 249, 255],
            panel: [255, 255, 255],
            ink: [28, 32, 40],
            accent: [40, 110, 220],
            good: [30, 160, 90],
        },
        other => {
            return Err(inp(format!(
                "unknown style {other:?} (classroom|playful|minimal)"
            )))
        }
    })
}

/// Per-question timeline: read 1.2s + countdown + reveal 2.2s.
pub fn quiz_question_ms(countdown_s: u64) -> u64 {
    1200 + countdown_s.max(1) * 1000 + 2200
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Printable worksheet HTML: questions, options, writing lines,
/// then a separate answer-key section (page-break before it).
pub fn worksheet_html(req: &EducationRequest) -> String {
    let title = if req.title.trim().is_empty() { "Worksheet" } else { &req.title };
    let mut h = String::new();
    h.push_str("<!DOCTYPE html>\n<html lang=\"en\" dir=\"auto\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><meta name=\"color-scheme\" content=\"light\">\n");
    h.push_str(&format!("<title>{}</title>\n", html_escape(title)));
    // Printable worksheet stays light (paper), AA text on white.
    h.push_str("<style>*{box-sizing:border-box}body{font-family:Inter,'Segoe UI',system-ui,-apple-system,Roboto,Arial,sans-serif;max-width:800px;margin:40px auto;padding:0 24px;line-height:1.7;color:#18203a;background:#fff}h1{text-align:center;letter-spacing:-.02em}.subject{text-align:center;color:#46537c}.q{margin:28px 0;padding:18px 20px;border:1px solid #a8b4d4;border-radius:14px}.opts{margin:8px 0 8px 24px}.box{display:inline-block;width:15px;height:15px;border:2px solid #46537c;border-radius:4px;vertical-align:-2px;margin-inline-end:8px}.line{border-bottom:1.5px solid #6d7ca6;height:34px}.key{page-break-before:always}.empty{color:#46537c;border:1.5px dashed #6d7ca6;border-radius:14px;padding:28px;text-align:center}@media print{body{margin:0}.q{border-color:#999}}@media (prefers-reduced-motion:reduce){*{transition:none!important;animation:none!important}}</style></head><body>\n");
    h.push_str(&format!("<h1>{}</h1>\n", html_escape(title)));
    if !req.subject.trim().is_empty() {
        h.push_str(&format!("<p class=\"subject\">{}</p>\n", html_escape(&req.subject)));
    }
    h.push_str("<p>Name: ______________________ &nbsp; Date: ______________________</p>\n");
    for (i, q) in req.questions.iter().enumerate() {
        h.push_str(&format!("<div class=\"q\"><p><b>{}.</b> {}</p>\n", i + 1, html_escape(&q.question)));
        if q.options.is_empty() {
            h.push_str("<div class=\"line\"></div><div class=\"line\"></div>\n");
        } else {
            h.push_str("<div class=\"opts\">\n");
            for (j, o) in q.options.iter().enumerate() {
                let letter = (b'A' + (j as u8).min(25)) as char;
                h.push_str(&format!("<p><span class=\"box\" aria-hidden=\"true\"></span>{letter}) {}</p>\n", html_escape(o)));
            }
            h.push_str("</div>\n");
        }
        h.push_str("</div>\n");
    }
    for (i, c) in req.cards.iter().enumerate() {
        h.push_str(&format!(
            "<div class=\"q\"><p><b>Card {}.</b> {}</p><div class=\"line\"></div></div>\n",
            i + 1,
            html_escape(&c.front)
        ));
    }
    if !req.chapters.is_empty() {
        h.push_str("<h2>Lesson chapters</h2><ol>\n");
        for c in &req.chapters {
            h.push_str(&format!(
                "<li>{} {}</li>\n",
                html_escape(&c.title),
                if c.description.trim().is_empty() {
                    String::new()
                } else {
                    format!("— {}", html_escape(&c.description))
                }
            ));
        }
        h.push_str("</ol>\n");
    }
    if req.questions.is_empty() && req.cards.is_empty() && req.chapters.is_empty() {
        h.push_str("<p class=\"empty\">No questions, cards or chapters in this worksheet yet.</p>\n");
    }
    h.push_str("<div class=\"key\"><h2>Answer key</h2><ol>\n");
    for q in &req.questions {
        let ans = q.options.get(q.correct_index).cloned().unwrap_or_default();
        let letter = (b'A' + (q.correct_index as u8).min(25)) as char;
        h.push_str(&format!(
            "<li>{letter}) {}{}</li>\n",
            html_escape(&ans),
            if q.explanation.trim().is_empty() {
                String::new()
            } else {
                format!(" — {}", html_escape(&q.explanation))
            }
        ));
    }
    for c in &req.cards {
        h.push_str(&format!("<li>{} → {}</li>\n", html_escape(&c.front), html_escape(&c.back)));
    }
    h.push_str("</ol></div>\n</body></html>\n");
    h
}

fn draw_wrapped(cv: &mut Canvas, text: &str, cx: f32, cy: f32, size: f32, max_w: f32, color: [u8; 3]) {
    let lines = wrap_text(cv, text, size, max_w);
    let lh = size * 1.25;
    let start = cy - lh * (lines.len().saturating_sub(1)) as f32 / 2.0;
    for (i, line) in lines.iter().enumerate() {
        cv.text(line, cx, start + i as f32 * lh, size, color);
    }
}

pub fn run_education(req: &EducationRequest) -> Result<EducationResult> {
    let action = req.action.as_str();
    if !matches!(action, "quiz" | "flashcard" | "chapters" | "worksheet" | "full") {
        return Err(inp(format!(
            "unknown education action {action:?} (quiz|flashcard|chapters|worksheet|full)"
        )));
    }
    if req.output.trim().is_empty() {
        return Err(inp("education needs output"));
    }
    let style_name = if req.style.is_empty() { "classroom" } else { &req.style };
    let st = style_colors(style_name)?;
    if req.questions.len() > 32 || req.cards.len() > 64 || req.chapters.len() > 32 {
        return Err(inp("education caps: questions 32, cards 64, chapters 32"));
    }
    for q in &req.questions {
        if q.question.trim().is_empty() {
            return Err(inp("quiz question text empty"));
        }
        if q.options.len() < 2 {
            return Err(inp(format!("quiz {:?} needs at least 2 options", q.question)));
        }
        if q.correct_index >= q.options.len() {
            return Err(inp(format!(
                "quiz {:?} correct_index {} outside {} options",
                q.question,
                q.correct_index,
                q.options.len()
            )));
        }
    }
    let want_quiz = matches!(action, "quiz" | "full");
    let want_cards = matches!(action, "flashcard" | "full");
    let want_chapters = matches!(action, "chapters" | "full");
    if want_quiz && req.questions.is_empty() {
        return Err(inp("education quiz/full needs questions[] (caller)"));
    }
    if action == "flashcard" && req.cards.is_empty() {
        return Err(inp("education flashcard needs cards[] (caller)"));
    }
    if action == "chapters" && req.chapters.is_empty() {
        return Err(inp("education chapters needs chapters[] (caller)"));
    }
    if action == "worksheet" && req.questions.is_empty() && req.cards.is_empty() {
        return Err(inp("education worksheet needs questions[] or cards[]"));
    }
    let output = PathBuf::from(&req.output);
    if action == "worksheet" {
        if !req.output.to_ascii_lowercase().ends_with(".html") {
            return Err(inp("education worksheet output must be .html"));
        }
        let html = worksheet_html(req);
        if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(|e| inp(format!("create dir: {e}")))?;
        }
        std::fs::write(&output, &html).map_err(|e| inp(format!("write worksheet: {e}")))?;
        let back = std::fs::read_to_string(&output).unwrap_or_default();
        return Ok(EducationResult {
            action: action.into(),
            output: req.output.clone(),
            questions: req.questions.len() as u32,
            cards: req.cards.len() as u32,
            chapters: req.chapters.len() as u32,
            style: style_name.into(),
            verified: back.contains("Answer key") && back.len() == html.len(),
            notes: vec!["printable worksheet HTML with separate answer-key page".into()],
            ..Default::default()
        });
    }
    let countdown_s = if req.countdown_s == 0 { 5 } else { req.countdown_s.min(30) };
    let quiz_ms = if want_quiz {
        req.questions.len() as u64 * quiz_question_ms(countdown_s)
    } else {
        0
    };
    let card_ms_each = 3600u64;
    let cards_ms = if want_cards { req.cards.len() as u64 * card_ms_each } else { 0 };
    let chapter_ms_each = 2800u64;
    let chapters_ms = if want_chapters {
        req.chapters.len() as u64 * chapter_ms_each
    } else {
        0
    };
    let intro_ms = if req.title.trim().is_empty() { 0 } else { 1800 };
    let total_ms = intro_ms + chapters_ms + quiz_ms + cards_ms;
    if total_ms == 0 {
        return Err(inp("education full needs chapters, questions or cards"));
    }
    let (w, h, duration_ms, fps) = check_canvas(
        if req.width == 0 { 1280 } else { req.width },
        if req.height == 0 { 720 } else { req.height },
        total_ms,
        if req.fps == 0 { 30 } else { req.fps },
    )?;
    let frames = (duration_ms * fps as u64 / 1000).max(1) as u32;
    let audio = req
        .audio_path
        .clone()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from);
    if let Some(a) = &audio {
        if !a.exists() {
            return Err(inp(format!("audio {} not found", a.display())));
        }
    }
    let title = req.title.clone();
    let subject = req.subject.clone();
    let questions = req.questions.clone();
    let cards = req.cards.clone();
    let chapters = req.chapters.clone();
    let fa = req.fa_digits;
    let num = move |n: u64| -> String {
        let s = n.to_string();
        if fa {
            crate::dataviz::fa_digits(&s)
        } else {
            s
        }
    };
    encode_rgba(
        &output, w, h, fps, frames, false, "",
        audio.as_deref(),
        |frame| {
            let ms = frame as u64 * 1000 / fps as u64;
            let mut cv = Canvas::new(w, h, st.bg);
            let (fw, fh) = (w as f32, h as f32);
            // Header band.
            cv.rect(0.0, 0.0, fw, fh * 0.09, st.panel, 1.0);
            cv.rect(0.0, fh * 0.09, fw, fh * 0.09 + 4.0, st.accent, 1.0);
            if !title.trim().is_empty() {
                let hs = (fh * 0.045).clamp(18.0, 46.0);
                let tw = cv.text_width(&title, hs);
                cv.text(&title, fw * 0.04 + tw / 2.0, fh * 0.045, hs, st.ink);
            }
            if ms < intro_ms {
                let p = ease_out((ms as f64 / 900.0).min(1.0)) as f32;
                let size = (fh * 0.09).clamp(30.0, 92.0);
                cv.text(&title, fw / 2.0, fh * (0.44 - 0.03 * (1.0 - p)), size, st.ink);
                cv.line(fw * 0.42, fh * 0.54, fw * 0.58, fh * 0.54, 5.0, st.accent, p);
                if !subject.trim().is_empty() {
                    cv.text(&subject, fw / 2.0, fh * 0.63, size * 0.5, st.accent);
                }
            } else if ms < intro_ms + chapters_ms {
                let local = ms - intro_ms;
                let idx = ((local / chapter_ms_each) as usize).min(chapters.len() - 1);
                let prog = (local % chapter_ms_each) as f64 / chapter_ms_each as f64;
                let ch = &chapters[idx];
                let size = (fh * 0.075).clamp(26.0, 78.0);
                let badge = format!("{} / {}", num(idx as u64 + 1), num(chapters.len() as u64));
                cv.disc(fw / 2.0, fh * 0.30, size * 0.95, st.accent, 1.0);
                cv.text(&badge, fw / 2.0, fh * 0.30, size * 0.62, [20, 20, 20]);
                let slide = ease_out((prog * 3.0).min(1.0)) as f32;
                draw_wrapped(&mut cv, &ch.title, fw / 2.0, fh * (0.52 + 0.04 * (1.0 - slide)), size, fw * 0.84, st.ink);
                if !ch.description.trim().is_empty() {
                    draw_wrapped(&mut cv, &ch.description, fw / 2.0, fh * 0.68, size * 0.52, fw * 0.8, st.ink);
                }
                // Chapter progress segments.
                let seg_w = fw * 0.8 / chapters.len() as f32;
                for i in 0..chapters.len() {
                    let x0 = fw * 0.1 + i as f32 * seg_w;
                    cv.rounded_rect(x0, fh * 0.88, x0 + seg_w - 8.0, fh * 0.88 + 8.0, 4.0, st.ink, 0.3);
                    let fill = if i < idx { 1.0 } else if i == idx { prog as f32 } else { 0.0 };
                    if fill > 0.0 {
                        cv.rounded_rect(x0, fh * 0.88, x0 + (seg_w - 8.0) * fill, fh * 0.88 + 8.0, 4.0, st.accent, 1.0);
                    }
                }
            } else if ms < intro_ms + chapters_ms + quiz_ms {
                let local = ms - intro_ms - chapters_ms;
                let qms = quiz_question_ms(countdown_s);
                let idx = ((local / qms) as usize).min(questions.len() - 1);
                let qlocal = local - idx as u64 * qms;
                let q = &questions[idx];
                let size = (fh * 0.058).clamp(22.0, 60.0);
                let counter = format!("{} / {}", num(idx as u64 + 1), num(questions.len() as u64));
                cv.text(&counter, fw * 0.93, fh * 0.045, size * 0.7, st.accent);
                draw_wrapped(&mut cv, &q.question, fw / 2.0, fh * 0.24, size, fw * 0.88, st.ink);
                let reveal_at = 1200 + countdown_s * 1000;
                let revealed = qlocal >= reveal_at;
                // Options grid 2 columns.
                let cols = 2usize;
                let rows = q.options.len().div_ceil(cols);
                let grid_y = fh * 0.40;
                let cell_h = (fh * 0.42 / rows as f32).min(fh * 0.16);
                for (i, opt) in q.options.iter().enumerate() {
                    let col = (i % cols) as f32;
                    let row = (i / cols) as f32;
                    let x0 = fw * (0.06 + col * 0.46);
                    let x1 = x0 + fw * 0.42;
                    let y0 = grid_y + row * (cell_h + 14.0);
                    let y1 = y0 + cell_h;
                    let appear = ease_out(((qlocal as f64 / 700.0) - i as f64 * 0.15).clamp(0.0, 1.0)) as f32;
                    let is_correct = i == q.correct_index;
                    let (fill, alpha) = if revealed && is_correct {
                        (st.good, 0.95)
                    } else if revealed {
                        (st.panel, 0.45)
                    } else {
                        (st.panel, 0.95)
                    };
                    cv.rounded_rect(x0, y0, x1, y1, 16.0, fill, alpha * appear);
                    let letter = ((b'A' + (i as u8).min(25)) as char).to_string();
                    cv.disc(x0 + cell_h * 0.5, (y0 + y1) / 2.0, cell_h * 0.32, st.accent, appear);
                    cv.text(&letter, x0 + cell_h * 0.5, (y0 + y1) / 2.0, cell_h * 0.42, [20, 20, 20]);
                    let os = (cell_h * 0.42).clamp(16.0, 44.0);
                    draw_wrapped(&mut cv, opt, (x0 + x1) / 2.0 + cell_h * 0.3, (y0 + y1) / 2.0, os, fw * 0.32, st.ink);
                    if revealed && is_correct {
                        cv.text("✓", x1 - cell_h * 0.45, (y0 + y1) / 2.0, cell_h * 0.55, [255, 255, 255]);
                    }
                }
                if !revealed && qlocal >= 1200 {
                    // Countdown ring + number.
                    let remain = countdown_s as f64 - (qlocal - 1200) as f64 / 1000.0;
                    let frac = (remain / countdown_s as f64).clamp(0.0, 1.0);
                    let cx = fw / 2.0;
                    let cy = fh * 0.90;
                    let r = fh * 0.055;
                    cv.ring(cx, cy, r, 7.0, st.ink, 0.3);
                    // Arc approximated by dots along the circle.
                    let steps = 48;
                    for i in 0..steps {
                        let a = i as f64 / steps as f64;
                        if a > frac {
                            break;
                        }
                        let ang = -std::f64::consts::FRAC_PI_2 + a * std::f64::consts::TAU;
                        cv.disc(
                            cx + (ang.cos() as f32) * r,
                            cy + (ang.sin() as f32) * r,
                            5.0,
                            st.accent,
                            1.0,
                        );
                    }
                    cv.text(&num(remain.ceil() as u64), cx, cy, r * 0.95, st.ink);
                }
                if revealed && !q.explanation.trim().is_empty() {
                    draw_wrapped(&mut cv, &q.explanation, fw / 2.0, fh * 0.92, size * 0.62, fw * 0.88, st.accent);
                }
            } else {
                let local = ms - intro_ms - chapters_ms - quiz_ms;
                let idx = ((local / card_ms_each) as usize).min(cards.len() - 1);
                let clocal = local - idx as u64 * card_ms_each;
                let card = &cards[idx];
                // Flip: front 0..1.6s, flip 1.6..2.1s, back after.
                let flip = ease_in_out(((clocal as f64 - 1600.0) / 500.0).clamp(0.0, 1.0));
                let scale_x = (1.0 - 2.0 * flip).abs() as f32;
                let show_back = flip > 0.5;
                let card_w = fw * 0.62 * scale_x.max(0.04);
                let card_h = fh * 0.56;
                let x0 = fw / 2.0 - card_w / 2.0;
                let y0 = fh * 0.22;
                cv.rounded_rect(x0, y0, x0 + card_w, y0 + card_h, 24.0, st.panel, 1.0);
                cv.rect(x0, y0, x0 + card_w, y0 + 10.0, if show_back { st.good } else { st.accent }, 1.0);
                if scale_x > 0.35 {
                    let size = (fh * 0.07).clamp(24.0, 72.0);
                    let text = if show_back { &card.back } else { &card.front };
                    draw_wrapped(&mut cv, text, fw / 2.0, fh * 0.50, size, card_w * 0.86, st.ink);
                    if !show_back && !card.hint.trim().is_empty() {
                        draw_wrapped(&mut cv, &card.hint, fw / 2.0, fh * 0.70, size * 0.5, card_w * 0.86, st.accent);
                    }
                }
                let counter = format!("{} / {}", num(idx as u64 + 1), num(cards.len() as u64));
                cv.text(&counter, fw / 2.0, fh * 0.88, fh * 0.04, st.accent);
            }
            cv.px
        },
    )?;
    let mut worksheet_out = None;
    if let Some(ws) = req.worksheet_output.clone().filter(|s| !s.trim().is_empty()) {
        let html = worksheet_html(req);
        let p = PathBuf::from(&ws);
        if let Some(parent) = p.parent().filter(|x| !x.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(|e| inp(format!("create dir: {e}")))?;
        }
        std::fs::write(&p, html).map_err(|e| inp(format!("write worksheet: {e}")))?;
        worksheet_out = Some(ws);
    }
    let info = crate::render_util::probe_media(&output)?;
    Ok(EducationResult {
        action: action.into(),
        output: output.display().to_string(),
        worksheet_output: worksheet_out,
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        frames,
        questions: req.questions.len() as u32,
        cards: req.cards.len() as u32,
        chapters: req.chapters.len() as u32,
        style: style_name.into(),
        verified: info.width == w
            && info.height == h
            && (info.duration_ms as i64 - duration_ms as i64).abs() <= 700,
        notes: vec![
            "caller questions/cards/chapters only, never invented".into(),
            format!(
                "timeline intro {intro_ms}ms + chapters {chapters_ms}ms + quiz {quiz_ms}ms + cards {cards_ms}ms"
            ),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiz_timing_worksheet_and_refusals() {
        assert_eq!(quiz_question_ms(5), 8400);
        let req = EducationRequest {
            action: "worksheet".into(),
            output: "w.html".into(),
            title: "Math <b>".into(),
            questions: vec![QuizQuestion {
                question: "2+2?".into(),
                options: vec!["3".into(), "4".into()],
                correct_index: 1,
                explanation: "sum".into(),
            }],
            ..Default::default()
        };
        let html = worksheet_html(&req);
        assert!(html.contains("Answer key"));
        assert!(html.contains("Math &lt;b&gt;"));
        assert!(html.contains("B) 4"));
        let bad = EducationRequest {
            action: "quiz".into(),
            output: "o.mp4".into(),
            questions: vec![QuizQuestion {
                question: "q".into(),
                options: vec!["a".into(), "b".into()],
                correct_index: 5,
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(run_education(&bad).is_err());
        let bad = EducationRequest { action: "flashcard".into(), output: "o.mp4".into(), ..Default::default() };
        assert!(run_education(&bad).is_err());
    }
}
