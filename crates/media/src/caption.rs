//! Native `caption` tool: ASS subtitle generation in Rust plus
//! mux/burn through the system ffmpeg (libass). Replaces the former
//! external `caption.py` script dependency (research
//! `docs/research/media-patterns.md` ranked #1).
//!
//! Cue sources, in priority order: `cues`/`segments` array
//! (`{start,end,text}` in seconds or `{start_ms,end_ms,text}`),
//! `words` array (word timings grouped into cues), or an `srt`
//! file (SRT or WebVTT content). Cue text is carried verbatim —
//! never rewritten or translated; only line reflow for display
//! (<= 2 lines, soft 42-char wrap) and ASS escaping are applied.
//!
//! Modes: `ass` (write the .ass only; no input video needed),
//! `mux` (subtitle stream into the output container), `burn`
//! (libass renders the generated ASS into the picture). Mux/burn
//! also write the generated ASS beside the output (`ass_output`
//! overrides, `write_ass:false` suppresses) so the exact styling
//! that was applied stays inspectable. RTL scripts (fa/ps/ar/ur/he)
//! are detected and reported; text is passed through in logical
//! order for libass shaping — never manually reversed.

use crate::native::{
    arg_bool, arg_f64, arg_str, err, prepare_output, probe, req_input, round3, run_ffmpeg,
    NResult,
};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq)]
pub struct Cue {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

fn parse_timestamp(s: &str) -> Option<f64> {
    // "00:01:02,500" / "00:01:02.500" / "01:02.500" / "62.5".
    // Strict clock fields: digits only (no sign, exponent, inf/NaN),
    // seconds < 60, and minutes < 60 when an hour field is present
    // (WebVTT allows minutes past 59 in the mm:ss form).
    let s = s.trim().replace(',', ".");
    if s.is_empty()
        || !s.chars().all(|c| c.is_ascii_digit() || c == ':' || c == '.')
    {
        return None;
    }
    let parts: Vec<&str> = s.split(':').collect();
    let int_part = |p: &str| -> Option<f64> {
        if p.is_empty() || !p.chars().all(|c| c.is_ascii_digit()) {
            None
        } else {
            p.parse().ok()
        }
    };
    let sec_part = |p: &str| -> Option<f64> {
        if !p.chars().next().is_some_and(|c| c.is_ascii_digit())
            || p.matches('.').count() > 1
        {
            return None;
        }
        p.parse::<f64>().ok().filter(|v| v.is_finite() && *v < 60.0)
    };
    match parts.len() {
        1 => {
            let v: f64 = s.parse().ok()?;
            v.is_finite().then_some(v)
        }
        2 => Some(int_part(parts[0])? * 60.0 + sec_part(parts[1])?),
        3 => {
            let m = int_part(parts[1])?;
            if m >= 60.0 {
                return None;
            }
            Some(int_part(parts[0])? * 3600.0 + m * 60.0 + sec_part(parts[2])?)
        }
        _ => None,
    }
}

fn parse_timing_line(line: &str) -> Option<(f64, f64)> {
    let mut it = line.split("-->");
    let start = it.next().and_then(parse_timestamp)?;
    let end = it
        .next()
        .and_then(|s| s.split_whitespace().next())
        .and_then(parse_timestamp)?;
    Some((start, end))
}

/// Parse SRT or WebVTT text into cues. Index/header lines and VTT
/// cue settings are tolerated; timing lines are the anchor.
pub fn parse_srt(text: &str) -> Vec<Cue> {
    let lines: Vec<&str> = text.lines().collect();
    let mut cues = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i].trim();
        // WebVTT metadata blocks are not cues, even when a comment
        // line inside one happens to look like a timing line.
        if line == "STYLE"
            || line == "REGION"
            || line == "NOTE"
            || line.starts_with("NOTE ")
            || line.starts_with("NOTE\t")
        {
            while i < lines.len() && !lines[i].trim().is_empty() {
                i += 1;
            }
            continue;
        }
        let Some((start, end)) = parse_timing_line(line) else {
            i += 1;
            continue;
        };
        i += 1;
        let mut body: Vec<String> = Vec::new();
        while i < lines.len() {
            let next = lines[i].trim();
            if next.is_empty() {
                break;
            }
            // A missing blank line between cues must not swallow the
            // next cue (its index and/or timing line) into this body.
            if parse_timing_line(next).is_some() {
                break;
            }
            if next.parse::<u32>().is_ok()
                && lines.get(i + 1).is_some_and(|l| parse_timing_line(l.trim()).is_some())
            {
                break;
            }
            body.push(next.to_string());
            i += 1;
        }
        let text = body.join("\n").trim().to_string();
        if !text.is_empty() && end > start {
            cues.push(Cue { start, end, text });
        }
    }
    cues
}

fn cue_from_json(v: &Value) -> Option<Cue> {
    let text = v.get("text").and_then(Value::as_str)?.trim().to_string();
    if text.is_empty() {
        return None;
    }
    let start = v
        .get("start")
        .or_else(|| v.get("start_s"))
        .and_then(Value::as_f64)
        .or_else(|| v.get("start_ms").and_then(Value::as_f64).map(|ms| ms / 1000.0))?;
    let end = v
        .get("end")
        .or_else(|| v.get("end_s"))
        .and_then(Value::as_f64)
        .or_else(|| v.get("end_ms").and_then(Value::as_f64).map(|ms| ms / 1000.0))?;
    if start.is_finite() && end.is_finite() && start >= 0.0 && end > start {
        Some(Cue { start, end, text })
    } else {
        None
    }
}

/// Group word timings into display cues: break on a >0.6 s gap,
/// 42 chars, or 4 s of speech — whichever comes first.
fn cues_from_words(words: &[Value]) -> Vec<Cue> {
    let mut words: Vec<Cue> = words.iter().filter_map(cue_from_json).collect();
    // ASR word lists are normally chronological, but an out-of-order
    // or overlapping word must not merge into a cue whose end moves
    // backwards past its start.
    words.sort_by(|a, b| {
        a.start
            .partial_cmp(&b.start)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.end.partial_cmp(&b.end).unwrap_or(std::cmp::Ordering::Equal))
    });
    let mut cues = Vec::new();
    let mut cur: Option<Cue> = None;
    for word in words {
        match cur.as_mut() {
            None => cur = Some(word),
            Some(c) => {
                let gap = word.start - c.end;
                if gap > 0.6 || c.text.chars().count() + 1 + word.text.chars().count() > 42
                    || word.end - c.start > 4.0
                {
                    cues.push(c.clone());
                    *c = word;
                } else {
                    c.text.push(' ');
                    c.text.push_str(&word.text);
                    c.end = c.end.max(word.end);
                }
            }
        }
    }
    if let Some(c) = cur {
        cues.push(c);
    }
    cues
}

pub(crate) fn collect_cues(args: &Value) -> Result<(Vec<Cue>, &'static str), Value> {
    for key in ["cues", "segments"] {
        if let Some(v) = args.get(key) {
            let Some(arr) = v.as_array() else {
                return Err(err("input", format!("{key} must be an array of cues")));
            };
            let cues: Vec<Cue> = arr.iter().filter_map(cue_from_json).collect();
            if cues.is_empty() {
                return Err(err("input", format!("{key} given but no valid cue (need start/end/text with end>start)")));
            }
            return Ok((cues, if key == "cues" { "cues" } else { "segments" }));
        }
    }
    if let Some(v) = args.get("words") {
        let Some(arr) = v.as_array() else {
            return Err(err("input", "words must be an array of word timings"));
        };
        let cues = cues_from_words(arr);
        if cues.is_empty() {
            return Err(err("input", "words given but no valid word timing"));
        }
        return Ok((cues, "words"));
    }
    if let Some(srt) = arg_str(args, &["srt", "subtitle", "subtitles", "srt_path"]) {
        let text = std::fs::read_to_string(srt)
            .map_err(|e| err("input", format!("cannot read subtitle file {srt}: {e}")))?;
        let cues = parse_srt(&text);
        if cues.is_empty() {
            return Err(err("input", format!("no cues parsed from subtitle file {srt}")));
        }
        return Ok((cues, "srt"));
    }
    Err(err(
        "input",
        "caption needs one cue source: cues/segments array, words array, or srt file",
    ))
}

pub(crate) fn is_rtl_text(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(c as u32,
            0x0590..=0x05FF   // Hebrew
            | 0x0600..=0x06FF // Arabic (fa/ps/ar/ur)
            | 0x0750..=0x077F
            | 0x08A0..=0x08FF
            | 0xFB50..=0xFDFF
            | 0xFE70..=0xFEFF)
    })
}

/// Soft-wrap one cue to <= 2 lines of ~42 chars for display. Short
/// cues and explicit line breaks are left alone; a cue that cannot
/// fit in two lines keeps its text (warning recorded by caller via
/// CPS/length checks) rather than dropping words.
fn reflow(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.contains('\n') || flat.chars().count() <= 42 {
        return text.trim().to_string();
    }
    let words: Vec<&str> = flat.split(' ').collect();
    let total: usize = flat.chars().count();
    let mut best = 1usize;
    let mut best_diff = usize::MAX;
    let mut acc = 0usize;
    for (i, w) in words.iter().enumerate().take(words.len().saturating_sub(1)) {
        acc += w.chars().count() + 1;
        let diff = (total as i64 - 2 * acc as i64).unsigned_abs() as usize;
        if diff < best_diff {
            best_diff = diff;
            best = i + 1;
        }
    }
    format!("{}\n{}", words[..best].join(" "), words[best..].join(" "))
}

fn ass_time(t: f64) -> String {
    let cs = (t.max(0.0) * 100.0).round() as u64;
    format!(
        "{}:{:02}:{:02}.{:02}",
        cs / 360_000,
        (cs / 6_000) % 60,
        (cs / 100) % 60,
        cs % 100
    )
}

/// `#RRGGBB` (or bare `RRGGBB`) -> ASS `&HAABBGGRR`.
fn ass_color(hex: &str, alpha: u8) -> Option<String> {
    let h = hex.trim().trim_start_matches('#');
    if h.len() != 6 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let (r, g, b) = (&h[0..2], &h[2..4], &h[4..6]);
    Some(format!("&H{alpha:02X}{b}{g}{r}").to_uppercase())
}

fn ass_escape(text: &str) -> String {
    // Normalise CR/CRLF to line breaks first: a raw CR inside a
    // Dialogue line can be read as a line break by ASS parsers and
    // would let cue text inject whole extra Dialogue lines. Other
    // control characters are not displayable; they become spaces.
    let normalised = text.replace("\r\n", "\n").replace('\r', "\n");
    normalised
        .replace('\\', "\\\\")
        .replace('{', "\\{")
        .replace('}', "\\}")
        .chars()
        .map(|c| if c.is_control() && c != '\n' { ' ' } else { c })
        .collect::<String>()
        .replace('\n', "\\N")
}

/// ASS colour field (`&HAABBGGRR`): keep only the characters that
/// can legally appear, so a hand-built style cannot inject fields.
fn ass_colour_field(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '&')
        .collect();
    if cleaned.is_empty() {
        "&H00FFFFFF".to_string()
    } else {
        cleaned
    }
}

/// One-line ASS field (font name, title): commas separate Style
/// fields and newlines separate records, so neither may survive.
fn ass_one_line(text: &str) -> String {
    text.chars()
        .map(|c| if c == ',' || c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

pub struct AssStyle {
    pub font: String,
    pub font_size: f64,
    pub primary: String,
    pub outline_color: String,
    pub bold: bool,
    pub alignment: i64,
    pub margin_v: i64,
    pub play_res_x: i64,
    pub play_res_y: i64,
}

impl Default for AssStyle {
    fn default() -> Self {
        AssStyle {
            font: "DejaVu Sans".into(),
            font_size: 28.0,
            primary: "&H00FFFFFF".into(),
            outline_color: "&H00000000".into(),
            bold: true,
            alignment: 2, // bottom-centre
            margin_v: 24,
            play_res_x: 1280,
            play_res_y: 720,
        }
    }
}

/// Render the ASS document. Pure function — unit-tested.
pub fn generate_ass(cues: &[Cue], style: &AssStyle, title: &str) -> String {
    let mut out = String::new();
    out.push_str("[Script Info]\n");
    out.push_str(&format!("Title: {}\n", ass_one_line(title)));
    out.push_str("ScriptType: v4.00+\nWrapStyle: 0\nScaledBorderAndShadow: yes\n");
    out.push_str(&format!(
        "PlayResX: {}\nPlayResY: {}\n\n",
        style.play_res_x.clamp(1, 16384),
        style.play_res_y.clamp(1, 16384)
    ));
    out.push_str("[V4+ Styles]\n");
    out.push_str("Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n");
    out.push_str(&format!(
        "Style: Default,{},{},{},{},{},&H64000000,{},0,0,0,100,100,0,0,1,2,1,{},{},{},{},1\n\n",
        {
            let f = ass_one_line(&style.font);
            if f.is_empty() { "DejaVu Sans".to_string() } else { f }
        },
        if style.font_size.is_finite() {
            style.font_size.clamp(1.0, 1000.0)
        } else {
            28.0
        },
        ass_colour_field(&style.primary),
        ass_colour_field(&style.primary),
        ass_colour_field(&style.outline_color),
        if style.bold { -1 } else { 0 },
        style.alignment.clamp(1, 9),
        24,
        24,
        style.margin_v.clamp(0, 10000),
    ));
    out.push_str("[Events]\n");
    out.push_str("Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n");
    for cue in cues {
        out.push_str(&format!(
            "Dialogue: 0,{},{},Default,,0,0,0,,{}\n",
            ass_time(cue.start),
            ass_time(cue.end),
            ass_escape(&reflow(&cue.text)),
        ));
    }
    out
}

fn style_from_args(args: &Value, width: Option<i64>, height: Option<i64>) -> Result<AssStyle, Value> {
    let mut st = AssStyle::default();
    if let (Some(w), Some(h)) = (width, height) {
        if w > 0 && h > 0 {
            st.play_res_x = w;
            st.play_res_y = h;
            // Keep captions proportional on small fixtures.
            st.font_size = ((h as f64) * 0.045).clamp(14.0, 54.0);
        }
    }
    if let Some(f) = arg_str(args, &["font", "font_name"]) {
        let f = ass_one_line(f);
        if f.is_empty() {
            return Err(err("input", "font must not be empty"));
        }
        st.font = f;
    }
    if let Some(v) = arg_f64(args, &["font_size", "size"]) {
        if !(8.0..=120.0).contains(&v) {
            return Err(err("input", "font_size out of range 8..120"));
        }
        st.font_size = v;
    }
    if let Some(c) = arg_str(args, &["color", "colour", "primary_color"]) {
        st.primary = ass_color(c, 0)
            .ok_or_else(|| err("input", format!("color must be #RRGGBB, got '{c}'")))?;
    }
    if let Some(c) = arg_str(args, &["outline_color"]) {
        st.outline_color = ass_color(c, 0)
            .ok_or_else(|| err("input", format!("outline_color must be #RRGGBB, got '{c}'")))?;
    }
    if let Some(b) = arg_bool(args, &["bold"]) {
        st.bold = b;
    }
    if let Some(pos) = arg_str(args, &["position"]) {
        st.alignment = match pos.to_lowercase().as_str() {
            "bottom" | "bottom-center" | "bottom-centre" => 2,
            "top" | "top-center" | "top-centre" => 8,
            "center" | "centre" | "middle" => 5,
            other => return Err(err("input", format!("unknown caption position '{other}' (bottom|top|center)"))),
        };
    }
    if let Some(v) = arg_f64(args, &["margin_v"]) {
        if !(0.0..=10000.0).contains(&v) {
            return Err(err("input", "margin_v out of range 0..10000"));
        }
        st.margin_v = v as i64;
    }
    Ok(st)
}

/// Escape a path for use inside an ffmpeg filter argument.
fn filter_path(p: &Path) -> String {
    p.to_string_lossy()
        .replace('\\', "\\\\")
        .replace(':', "\\:")
        .replace('\'', "\\'")
        .replace('[', "\\[")
        .replace(']', "\\]")
}

/// `caption` — see module docs. Modes: ass | mux | burn
/// (default: mux when input+output given, ass when only an
/// .ass output is given).
pub fn caption(args: &Value) -> NResult {
    let (mut cues, source) = collect_cues(args)?;
    cues.sort_by(|a, b| a.start.partial_cmp(&b.start).unwrap_or(std::cmp::Ordering::Equal));

    // Cue-quality warnings (reported, never silently "fixed" by
    // rewriting text): overlap, very short/long, reading speed.
    let mut warnings: Vec<String> = Vec::new();
    for (i, c) in cues.iter().enumerate() {
        let dur = c.end - c.start;
        let cps = c.text.chars().count() as f64 / dur.max(0.01);
        if dur < 0.4 {
            warnings.push(format!("cue {} shorter than 0.4s ({:.2}s)", i + 1, dur));
        }
        if cps > 25.0 {
            warnings.push(format!("cue {} reading speed {:.0} chars/s (>25)", i + 1, cps));
        }
        if let Some(next) = cues.get(i + 1) {
            if next.start < c.end {
                warnings.push(format!("cue {} overlaps cue {}", i + 1, i + 2));
            }
        }
    }
    let lang = arg_str(args, &["language", "lang"]);
    if let Some(lang) = lang {
        if lang.is_empty()
            || lang.len() > 16
            || !lang.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(err("input", format!("invalid language tag '{lang}'")));
        }
    }
    let lang_primary = lang
        .unwrap_or("")
        .split(['-', '_'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let rtl = cues.iter().any(|c| is_rtl_text(&c.text))
        || matches!(
            lang_primary.as_str(),
            "fa" | "ps" | "ar" | "ur" | "he" | "per" | "pus" | "ara"
        );

    let output_raw = arg_str(args, &["output"]).map(str::to_string);
    let mode = match arg_str(args, &["mode", "action"]) {
        Some(m) => m.to_lowercase(),
        None => match output_raw.as_deref() {
            Some(o) if o.to_lowercase().ends_with(".ass") => "ass".into(),
            _ => "mux".into(),
        },
    };
    if !matches!(mode.as_str(), "ass" | "mux" | "burn") {
        return Err(err("input", format!("unknown caption mode '{mode}' (ass|mux|burn)")));
    }

    let input = if mode == "ass" && arg_str(args, &["input", "source"]).is_none() {
        None
    } else {
        Some(req_input(args)?)
    };
    let info = match &input {
        Some(p) => Some(probe(args, p)?),
        None => None,
    };
    if let Some(info) = &info {
        if mode != "ass" && !info.has_video {
            return Err(err("input", "input has no video stream to caption"));
        }
    }
    let style = style_from_args(
        args,
        arg_f64(args, &["width"]).map(|v| v as i64).or(info.as_ref().and_then(|i| i.width)),
        arg_f64(args, &["height"]).map(|v| v as i64).or(info.as_ref().and_then(|i| i.height)),
    )?;
    let ass_doc = generate_ass(&cues, &style, "unified-media caption");

    let write_ass_sidecar = |args: &Value, default_path: PathBuf| -> Result<Option<PathBuf>, Value> {
        if arg_bool(args, &["write_ass"]).unwrap_or(true) == false
            && arg_str(args, &["ass_output"]).is_none()
        {
            return Ok(None);
        }
        let path = match arg_str(args, &["ass_output"]) {
            Some(_) => prepare_output(args, None, &["ass_output"])?,
            None => {
                let _ = &default_path;
                if default_path.exists()
                    && !arg_bool(args, &["overwrite"]).unwrap_or(false)
                {
                    return Err(err(
                        "input",
                        format!(
                            "ASS sidecar already exists (set overwrite:true or write_ass:false): {}",
                            default_path.display()
                        ),
                    ));
                }
                if let Some(parent) = default_path.parent() {
                    if !parent.as_os_str().is_empty() {
                        std::fs::create_dir_all(parent).map_err(|e| {
                            err("io", format!("cannot create {}: {e}", parent.display()))
                        })?;
                    }
                }
                default_path
            }
        };
        std::fs::write(&path, &ass_doc)
            .map_err(|e| err("io", format!("writing {}: {e}", path.display())))?;
        Ok(Some(path))
    };

    let base = json!({
        "tool": "ali-studio/caption",
        "status": "ok",
        "engine": "native-rust+ffmpeg",
        "mode": mode,
        "cue_source": source,
        "cues": cues.len(),
        "cue_text": "verbatim from source, never rewritten",
        "rtl_detected": rtl,
        "warnings": warnings,
        "style": {"font": style.font, "font_size": round3(style.font_size),
                  "alignment": style.alignment,
                  "play_res": [style.play_res_x, style.play_res_y]},
    });

    if mode == "ass" {
        let output = prepare_output(args, input.as_deref(), &["output"])?;
        std::fs::write(&output, &ass_doc)
            .map_err(|e| err("io", format!("writing {}: {e}", output.display())))?;
        let mut r = base;
        r["output"] = json!(output.to_string_lossy());
        r["output_bytes"] = json!(ass_doc.len());
        r["ass_output"] = json!(output.to_string_lossy());
        r["verified"] = json!(output.is_file() && ass_doc.contains("Dialogue:"));
        return Ok(r);
    }

    let input = input.expect("mux/burn require input");
    let output = prepare_output(args, Some(&input), &["output"])?;
    let ass_path = write_ass_sidecar(args, output.with_extension("ass"))?;
    // Burn needs an ASS file on disk even if the sidecar was declined.
    let (ass_for_ffmpeg, temp_ass) = match &ass_path {
        Some(p) => (p.clone(), false),
        None => {
            let tmp = output.with_extension("caption-tmp.ass");
            std::fs::write(&tmp, &ass_doc)
                .map_err(|e| err("io", format!("writing {}: {e}", tmp.display())))?;
            (tmp, true)
        }
    };

    let ext = output
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    let mut argv: Vec<String> = vec![
        "-hide_banner".into(), "-nostdin".into(), "-y".into(),
        "-i".into(), input.to_string_lossy().into_owned(),
    ];
    match mode.as_str() {
        "mux" => {
            // MP4/MOV carry mov_text; MKV/WebM carry ASS natively.
            let sub_codec = match ext.as_str() {
                "mkv" | "webm" => "ass",
                "mp4" | "mov" | "m4v" => "mov_text",
                other => {
                    if temp_ass {
                        let _ = std::fs::remove_file(&ass_for_ffmpeg);
                    }
                    return Err(err(
                        "input",
                        format!("mux output container '.{other}' not supported (mp4|mov|mkv|webm); use mode burn or ass"),
                    ));
                }
            };
            argv.extend([
                "-i".into(), ass_for_ffmpeg.to_string_lossy().into_owned(),
                "-map".into(), "0:v:0".into(),
                "-map".into(), "0:a?".into(),
                "-map".into(), "1:s:0".into(),
                "-c:v".into(), "copy".into(),
                "-c:a".into(), "copy".into(),
                "-c:s".into(), sub_codec.into(),
            ]);
            if let Some(lang) = arg_str(args, &["language", "lang"]) {
                argv.extend(["-metadata:s:s:0".into(), format!("language={lang}")]);
            }
        }
        _ => {
            // burn
            argv.extend([
                "-vf".into(), format!("ass=filename='{}'", filter_path(&ass_for_ffmpeg)),
                "-map".into(), "0:v:0".into(),
                "-map".into(), "0:a?".into(),
                "-c:v".into(), "libx264".into(),
                "-pix_fmt".into(), "yuv420p".into(),
                "-c:a".into(), "copy".into(),
            ]);
        }
    }
    argv.push(output.to_string_lossy().into_owned());
    let run = run_ffmpeg(args, &argv);
    if temp_ass {
        let _ = std::fs::remove_file(&ass_for_ffmpeg);
    }
    run?;

    let out_info = probe(args, &output)?;
    let verified = if mode == "mux" {
        out_info.has_subtitle
    } else {
        out_info.has_video
            && match (info.as_ref().and_then(|i| i.duration_s), out_info.duration_s) {
                (Some(a), Some(b)) => (a - b).abs() <= 0.35,
                _ => false,
            }
    };
    let mut r = base;
    r["input"] = json!(input.to_string_lossy());
    r["output"] = json!(output.to_string_lossy());
    r["output_bytes"] = json!(std::fs::metadata(&output).map(|m| m.len()).unwrap_or(0));
    r["ass_output"] = match &ass_path {
        Some(p) => json!(p.to_string_lossy()),
        None => Value::Null,
    };
    r["probe"] = json!({"duration_s": out_info.duration_s.map(round3),
                        "has_subtitle": out_info.has_subtitle,
                        "streams": out_info.streams});
    r["verified"] = json!(verified);
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srt_and_vtt_parse() {
        let srt = "1\n00:00:00,000 --> 00:00:02,500\nHello unified\n\n\
                   2\n00:00:05,000 --> 00:00:07,500\n\u{633}\u{644}\u{627}\u{645} \u{62f}\u{646}\u{6cc}\u{627}\n";
        let cues = parse_srt(srt);
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[0].end, 2.5);
        assert!(is_rtl_text(&cues[1].text));
        let vtt = "WEBVTT\n\n00:01.000 --> 00:03.000 align:start\nHi there\n";
        assert_eq!(parse_srt(vtt).len(), 1);
        assert!(parse_srt("no cues").is_empty());
    }

    #[test]
    fn ass_generation_escapes_and_reflows() {
        let cues = vec![
            Cue { start: 0.0, end: 2.5, text: "Hello {world} \\ test".into() },
            Cue {
                start: 3.0,
                end: 7.0,
                text: "This is a fairly long caption line that should wrap onto two lines".into(),
            },
        ];
        let doc = generate_ass(&cues, &AssStyle::default(), "t");
        assert!(doc.contains("[V4+ Styles]"));
        assert!(doc.contains("Dialogue: 0,0:00:00.00,0:00:02.50"));
        assert!(doc.contains("\\{world\\}"));
        assert!(doc.contains("\\N"), "long cue reflowed: {doc}");
        assert_eq!(ass_color("#FF8000", 0).unwrap(), "&H000080FF");
        assert!(ass_color("red", 0).is_none());
    }

    #[test]
    fn words_group_into_cues() {
        let words = vec![
            json!({"start_ms": 0, "end_ms": 400, "text": "Hello"}),
            json!({"start_ms": 450, "end_ms": 900, "text": "unified"}),
            json!({"start_ms": 3000, "end_ms": 3400, "text": "Again"}),
        ];
        let cues = cues_from_words(&words);
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[0].text, "Hello unified");
    }

    #[test]
    fn missing_cue_source_is_input_error() {
        let e = caption(&json!({"mode": "ass", "output": "/tmp/x.ass"})).unwrap_err();
        assert_eq!(e["kind"], "input");
    }
}
