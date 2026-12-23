//! Hand-written native skills: coded in this crate, run with no
//! external engine, network, or ffmpeg binary. Includes the
//! OpenMontage-style video pipeline stages (script -> scene
//! breakdown -> asset plan -> voice plan -> caption track -> render
//! manifest -> QC / publish metadata) as native Rust skills with
//! typed ports, so "go make a video" composes into a real plan,
//! caption track, and render manifest. Rendering pixels stays with
//! the media engine; these skills never claim to have rendered.

use crate::{
    ClosureSkill, ExecutionKind, Port, PortType, Skill, SkillDescriptor, SkillError,
    SKILLS_VERSION,
};
use serde_json::{json, Value};
use std::sync::Arc;

// -- shared helpers (also used by variants) --------------------------------

pub(crate) fn descriptor(
    id: &str,
    name: &str,
    category: &str,
    description: &str,
    inputs: Vec<Port>,
    outputs: Vec<Port>,
    tags: &[&str],
    example_input: Value,
) -> SkillDescriptor {
    SkillDescriptor {
        id: id.into(),
        name: name.into(),
        category: category.into(),
        description: description.into(),
        inputs,
        outputs,
        tags: tags.iter().map(|t| t.to_string()).collect(),
        version: SKILLS_VERSION.into(),
        execution: ExecutionKind::Native,
        tested: true,
        variant_family: None,
        example_input: Some(example_input),
    }
}

pub(crate) fn req_str<'a>(input: &'a Value, field: &str) -> Result<&'a str, SkillError> {
    input
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| SkillError::invalid_input(format!("missing string input '{field}'")))
}

pub(crate) fn opt_str<'a>(input: &'a Value, field: &str, default: &'a str) -> &'a str {
    input.get(field).and_then(Value::as_str).unwrap_or(default)
}

pub(crate) fn req_f64(input: &Value, field: &str) -> Result<f64, SkillError> {
    input
        .get(field)
        .and_then(Value::as_f64)
        .ok_or_else(|| SkillError::invalid_input(format!("missing number input '{field}'")))
}

pub(crate) fn opt_f64(input: &Value, field: &str, default: f64) -> f64 {
    input.get(field).and_then(Value::as_f64).unwrap_or(default)
}

pub(crate) fn req_arr<'a>(input: &'a Value, field: &str) -> Result<&'a Vec<Value>, SkillError> {
    input
        .get(field)
        .and_then(Value::as_array)
        .ok_or_else(|| SkillError::invalid_input(format!("missing array input '{field}'")))
}

pub(crate) fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

pub(crate) fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Parse cues from a JSON array of `{start,end,text}` (seconds).
pub(crate) fn cues_from_value(v: &Value) -> Result<Vec<(f64, f64, String)>, SkillError> {
    let arr = v
        .as_array()
        .ok_or_else(|| SkillError::invalid_input("cues must be an array"))?;
    let mut cues = Vec::new();
    for c in arr {
        let start = c.get("start").and_then(Value::as_f64);
        let end = c.get("end").and_then(Value::as_f64);
        let text = c.get("text").and_then(Value::as_str).unwrap_or("").trim().to_string();
        match (start, end) {
            (Some(s), Some(e)) if e > s && !text.is_empty() => cues.push((s, e, text)),
            _ => {
                return Err(SkillError::invalid_input(
                    "each cue needs start < end (seconds) and non-empty text",
                ))
            }
        }
    }
    cues.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    Ok(cues)
}

pub(crate) fn cues_to_value(cues: &[(f64, f64, String)]) -> Value {
    Value::Array(
        cues.iter()
            .map(|(s, e, t)| json!({"start": round3(*s), "end": round3(*e), "text": t}))
            .collect(),
    )
}

pub(crate) fn fmt_srt_time(seconds: f64) -> String {
    let ms = (seconds.max(0.0) * 1000.0).round() as u64;
    format!(
        "{:02}:{:02}:{:02},{:03}",
        ms / 3_600_000,
        (ms / 60_000) % 60,
        (ms / 1000) % 60,
        ms % 1000
    )
}

pub(crate) fn fmt_vtt_time(seconds: f64) -> String {
    fmt_srt_time(seconds).replace(',', ".")
}

fn parse_timestamp(s: &str) -> Option<f64> {
    let s = s.trim().replace(',', ".");
    let parts: Vec<&str> = s.split(':').collect();
    match parts.len() {
        1 => s.parse().ok(),
        2 => Some(parts[0].parse::<f64>().ok()? * 60.0 + parts[1].parse::<f64>().ok()?),
        3 => Some(
            parts[0].parse::<f64>().ok()? * 3600.0
                + parts[1].parse::<f64>().ok()? * 60.0
                + parts[2].parse::<f64>().ok()?,
        ),
        _ => None,
    }
}

/// Parse SRT/WebVTT text into cues (timing lines are the anchor).
pub(crate) fn parse_srt(text: &str) -> Vec<(f64, f64, String)> {
    let mut cues = Vec::new();
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let line = line.trim();
        if !line.contains("-->") {
            continue;
        }
        let mut it = line.split("-->");
        let (Some(start), Some(end)) = (
            it.next().and_then(parse_timestamp),
            it.next().and_then(|s| s.split_whitespace().next()).and_then(parse_timestamp),
        ) else {
            continue;
        };
        let mut body = Vec::new();
        while let Some(next) = lines.peek() {
            if next.trim().is_empty() {
                break;
            }
            body.push(lines.next().unwrap().trim().to_string());
        }
        let text = body.join("\n").trim().to_string();
        if !text.is_empty() && end > start {
            cues.push((start, end, text));
        }
    }
    cues
}

pub(crate) fn word_count(text: &str) -> usize {
    text.split_whitespace().count()
}

pub(crate) fn sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for ch in text.chars() {
        cur.push(ch);
        if matches!(ch, '.' | '!' | '?' | '\n') {
            let s = cur.trim().trim_end_matches(['.', '!', '?']).trim().to_string();
            if !s.is_empty() {
                out.push(s);
            }
            cur.clear();
        }
    }
    let s = cur.trim().to_string();
    if !s.is_empty() {
        out.push(s);
    }
    out
}

type SkillFn = Box<dyn Fn(&Value) -> Result<Value, SkillError> + Send + Sync>;

fn skill(d: SkillDescriptor, f: impl Fn(&Value) -> Result<Value, SkillError> + Send + Sync + 'static) -> Arc<dyn Skill> {
    Arc::new(ClosureSkill::new(d, f))
}

const SAMPLE_CUES: &str = r#"[{"start":0,"end":2,"text":"Welcome to the channel"},{"start":2.2,"end":5,"text":"Today we build a small shop database step by step"}]"#;

fn sample_cues() -> Value {
    serde_json::from_str(SAMPLE_CUES).unwrap()
}

/// All hand-written native skills.
pub fn native_skills() -> Vec<Arc<dyn Skill>> {
    let mut v: Vec<Arc<dyn Skill>> = Vec::new();

    // -- text -------------------------------------------------------------
    v.push(skill(
        descriptor("text.slugify", "Slugify text", "text",
            "Turn text into a lowercase hyphen slug for file names and URLs.",
            vec![Port::req("text", PortType::Text, "Input text")],
            vec![Port::req("slug", PortType::Text, "Hyphen slug")],
            &["text", "filename", "url"],
            json!({"text": "My New Video: Part 1!"})),
        |input| {
            let text = req_str(input, "text")?;
            let mut slug = String::new();
            let mut last_dash = true;
            for ch in text.chars() {
                if ch.is_ascii_alphanumeric() {
                    slug.push(ch.to_ascii_lowercase());
                    last_dash = false;
                } else if !last_dash {
                    slug.push('-');
                    last_dash = true;
                }
            }
            Ok(json!({"slug": slug.trim_matches('-')}))
        },
    ));

    v.push(skill(
        descriptor("text.word-stats", "Word statistics", "text",
            "Count words, characters, sentences and estimate reading and speaking time.",
            vec![Port::req("text", PortType::Text, "Input text"),
                 Port::opt("wpm", PortType::Number, "Speaking words per minute (default 150)")],
            vec![Port::req("stats", PortType::Json, "Counts and time estimates")],
            &["text", "narration", "timing"],
            json!({"text": "Hello world. This is a short script for a video."})),
        |input| {
            let text = req_str(input, "text")?;
            let wpm = opt_f64(input, "wpm", 150.0).max(1.0);
            let words = word_count(text);
            Ok(json!({"stats": {
                "words": words,
                "characters": text.chars().count(),
                "sentences": sentences(text).len(),
                "reading_seconds": round3(words as f64 / 200.0 * 60.0),
                "speaking_seconds": round3(words as f64 / wpm * 60.0),
            }}))
        },
    ));

    v.push(skill(
        descriptor("text.wrap", "Wrap text to width", "text",
            "Greedy word wrap to a maximum line width (caption and title layout).",
            vec![Port::req("text", PortType::Text, "Input text"),
                 Port::opt("width", PortType::Number, "Max characters per line (default 42)")],
            vec![Port::req("lines", PortType::Json, "Wrapped lines"),
                 Port::req("text", PortType::Text, "Lines joined with newlines")],
            &["text", "caption", "layout"],
            json!({"text": "Today we build a small shop database step by step together", "width": 24})),
        |input| {
            let text = req_str(input, "text")?;
            let width = opt_f64(input, "width", 42.0).max(4.0) as usize;
            let mut lines: Vec<String> = Vec::new();
            let mut cur = String::new();
            for word in text.split_whitespace() {
                if !cur.is_empty() && cur.chars().count() + 1 + word.chars().count() > width {
                    lines.push(std::mem::take(&mut cur));
                }
                if !cur.is_empty() {
                    cur.push(' ');
                }
                cur.push_str(word);
            }
            if !cur.is_empty() {
                lines.push(cur);
            }
            Ok(json!({"lines": lines, "text": lines.join("\n")}))
        },
    ));

    v.push(skill(
        descriptor("text.title-case", "Title case", "text",
            "Capitalize the first letter of each word for titles and headings.",
            vec![Port::req("text", PortType::Text, "Input text")],
            vec![Port::req("text", PortType::Text, "Title-cased text")],
            &["text", "title"],
            json!({"text": "how to build a shop database"})),
        |input| {
            let text = req_str(input, "text")?;
            let out: Vec<String> = text
                .split_whitespace()
                .map(|w| {
                    let mut chars = w.chars();
                    match chars.next() {
                        Some(first) => {
                            first.to_uppercase().collect::<String>()
                                + &chars.as_str().to_lowercase()
                        }
                        None => String::new(),
                    }
                })
                .collect();
            Ok(json!({"text": out.join(" ")}))
        },
    ));

    v.push(skill(
        descriptor("text.sentence-split", "Split into sentences", "text",
            "Split narration text into sentences for scene breakdown.",
            vec![Port::req("text", PortType::Text, "Input text")],
            vec![Port::req("sentences", PortType::Json, "Sentence strings")],
            &["text", "script", "scene"],
            json!({"text": "Welcome back. Today we build a database. It is easy!"})),
        |input| Ok(json!({"sentences": sentences(req_str(input, "text")?)})),
    ));

    v.push(skill(
        descriptor("text.hashtags", "Hashtags from keywords", "text",
            "Build a hashtag line from keywords for publish metadata.",
            vec![Port::req("keywords", PortType::Json, "Array of keyword strings")],
            vec![Port::req("hashtags", PortType::Text, "Space-separated hashtags")],
            &["text", "publish", "social"],
            json!({"keywords": ["shop database", "excel tutorial"]})),
        |input| {
            let keywords = req_arr(input, "keywords")?;
            let tags: Vec<String> = keywords
                .iter()
                .filter_map(Value::as_str)
                .map(|k| {
                    let cleaned: String =
                        k.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
                    format!("#{cleaned}")
                })
                .filter(|t| t.len() > 1)
                .collect();
            Ok(json!({"hashtags": tags.join(" ")}))
        },
    ));

    // -- subtitles ----------------------------------------------------------
    v.push(skill(
        descriptor("subtitle.srt-parse", "Parse SRT/WebVTT", "media/speech-captions",
            "Parse SRT or WebVTT subtitle text into timed cues.",
            vec![Port::req("text", PortType::Text, "SRT or WebVTT content")],
            vec![Port::req("cues", PortType::Cues, "Parsed cues")],
            &["subtitle", "srt", "vtt", "caption"],
            json!({"text": "1\n00:00:00,000 --> 00:00:02,000\nWelcome\n\n2\n00:00:02,200 --> 00:00:05,000\nToday we build\n"})),
        |input| {
            let cues = parse_srt(req_str(input, "text")?);
            if cues.is_empty() {
                return Err(SkillError::invalid_input("no cues found in subtitle text"));
            }
            Ok(json!({"cues": cues_to_value(&cues)}))
        },
    ));

    v.push(skill(
        descriptor("subtitle.srt-format", "Format SRT", "media/speech-captions",
            "Format timed cues as an SRT subtitle document.",
            vec![Port::req("cues", PortType::Cues, "Cues to format")],
            vec![Port::req("text", PortType::Text, "SRT document")],
            &["subtitle", "srt", "caption"],
            json!({"cues": sample_cues()})),
        |input| {
            let cues = cues_from_value(input.get("cues").unwrap_or(&Value::Null))?;
            let mut out = String::new();
            for (i, (s, e, t)) in cues.iter().enumerate() {
                out.push_str(&format!(
                    "{}\n{} --> {}\n{}\n\n",
                    i + 1,
                    fmt_srt_time(*s),
                    fmt_srt_time(*e),
                    t
                ));
            }
            Ok(json!({"text": out}))
        },
    ));

    v.push(skill(
        descriptor("subtitle.vtt-format", "Format WebVTT", "media/speech-captions",
            "Format timed cues as a WebVTT subtitle document.",
            vec![Port::req("cues", PortType::Cues, "Cues to format")],
            vec![Port::req("text", PortType::Text, "WebVTT document")],
            &["subtitle", "vtt", "caption"],
            json!({"cues": sample_cues()})),
        |input| {
            let cues = cues_from_value(input.get("cues").unwrap_or(&Value::Null))?;
            let mut out = String::from("WEBVTT\n\n");
            for (s, e, t) in &cues {
                out.push_str(&format!("{} --> {}\n{}\n\n", fmt_vtt_time(*s), fmt_vtt_time(*e), t));
            }
            Ok(json!({"text": out}))
        },
    ));

    v.push(skill(
        descriptor("subtitle.ass-build", "Build ASS subtitles", "media/speech-captions",
            "Build a styled ASS subtitle document from cues (libass-ready, no ffmpeg needed to author).",
            vec![Port::req("cues", PortType::Cues, "Cues to style"),
                 Port::opt("style", PortType::Text, "ASS Style line body; a readable default is used otherwise"),
                 Port::opt("play_res_x", PortType::Number, "PlayResX (default 1920)"),
                 Port::opt("play_res_y", PortType::Number, "PlayResY (default 1080)")],
            vec![Port::req("ass", PortType::Text, "ASS document"),
                 Port::req("cue_count", PortType::Number, "Number of dialogue lines")],
            &["subtitle", "ass", "caption", "style"],
            json!({"cues": sample_cues()})),
        |input| {
            let cues = cues_from_value(input.get("cues").unwrap_or(&Value::Null))?;
            let style = opt_str(input, "style",
                "Default,Arial,48,&H00FFFFFF,&H000000FF,&H00000000,&H64000000,0,0,0,0,100,100,0,0,1,2,0,2,40,40,40,1");
            let res_x = opt_f64(input, "play_res_x", 1920.0) as i64;
            let res_y = opt_f64(input, "play_res_y", 1080.0) as i64;
            let mut ass = format!(
                "[Script Info]\nScriptType: v4.00+\nPlayResX: {res_x}\nPlayResY: {res_y}\n\n\
                 [V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
                 Style: {style}\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n"
            );
            for (s, e, t) in &cues {
                let text = t.replace('{', "\\{").replace('\n', "\\N");
                ass.push_str(&format!(
                    "Dialogue: 0,{},{},Default,,0,0,0,,{}\n",
                    fmt_vtt_time(*s),
                    fmt_vtt_time(*e),
                    text
                ));
            }
            Ok(json!({"ass": ass, "cue_count": cues.len()}))
        },
    ));

    v.push(skill(
        descriptor("subtitle.cue-shift", "Shift cue timing", "media/speech-captions",
            "Shift every cue by a fixed offset in seconds (sync fix).",
            vec![Port::req("cues", PortType::Cues, "Cues"),
                 Port::req("offset_s", PortType::Number, "Offset seconds, may be negative")],
            vec![Port::req("cues", PortType::Cues, "Shifted cues")],
            &["subtitle", "timing", "sync"],
            json!({"cues": sample_cues(), "offset_s": 1.5})),
        |input| {
            let offset = req_f64(input, "offset_s")?;
            let cues: Vec<(f64, f64, String)> =
                cues_from_value(input.get("cues").unwrap_or(&Value::Null))?
                    .into_iter()
                    .map(|(s, e, t)| ((s + offset).max(0.0), (e + offset).max(0.05), t))
                    .filter(|(s, e, _)| e > s)
                    .collect();
            Ok(json!({"cues": cues_to_value(&cues)}))
        },
    ));

    v.push(skill(
        descriptor("subtitle.cue-scale", "Scale cue timing", "media/speech-captions",
            "Scale cue times by a factor (frame-rate drift fix, e.g. 23.976 to 25).",
            vec![Port::req("cues", PortType::Cues, "Cues"),
                 Port::req("factor", PortType::Number, "Time scale factor")],
            vec![Port::req("cues", PortType::Cues, "Scaled cues")],
            &["subtitle", "timing", "sync"],
            json!({"cues": sample_cues(), "factor": 1.0427})),
        |input| {
            let factor = req_f64(input, "factor")?;
            if factor <= 0.0 {
                return Err(SkillError::invalid_input("factor must be positive"));
            }
            let cues: Vec<(f64, f64, String)> =
                cues_from_value(input.get("cues").unwrap_or(&Value::Null))?
                    .into_iter()
                    .map(|(s, e, t)| (s * factor, e * factor, t))
                    .collect();
            Ok(json!({"cues": cues_to_value(&cues)}))
        },
    ));

    v.push(skill(
        descriptor("subtitle.cue-stats", "Cue readability stats", "media/speech-captions",
            "Characters-per-second per cue plus violations over a readability limit.",
            vec![Port::req("cues", PortType::Cues, "Cues"),
                 Port::opt("max_cps", PortType::Number, "Readability limit (default 20)")],
            vec![Port::req("stats", PortType::Json, "Per-cue CPS and violations")],
            &["subtitle", "caption", "qc"],
            json!({"cues": sample_cues(), "max_cps": 20})),
        |input| {
            let max_cps = opt_f64(input, "max_cps", 20.0);
            let cues = cues_from_value(input.get("cues").unwrap_or(&Value::Null))?;
            let per: Vec<Value> = cues
                .iter()
                .map(|(s, e, t)| {
                    let cps = t.chars().count() as f64 / (e - s);
                    json!({"start": round3(*s), "cps": round3(cps), "over_limit": cps > max_cps})
                })
                .collect();
            let violations = per.iter().filter(|c| c["over_limit"] == json!(true)).count();
            Ok(json!({"stats": {"cue_count": cues.len(), "max_cps": max_cps,
                                "violations": violations, "per_cue": per}}))
        },
    ));

    v.push(skill(
        descriptor("subtitle.words-to-cues", "Word timings to cues", "media/speech-captions",
            "Group word timings into display cues (gap, length and duration breaks).",
            vec![Port::req("words", PortType::Json, "Array of {start,end,text} word timings")],
            vec![Port::req("cues", PortType::Cues, "Grouped cues")],
            &["subtitle", "caption", "transcribe"],
            json!({"words": [
                {"start":0,"end":0.4,"text":"Welcome"},{"start":0.5,"end":0.9,"text":"back"},
                {"start":1.0,"end":1.4,"text":"everyone"},{"start":2.5,"end":2.9,"text":"Today"}
            ]})),
        |input| {
            let words = cues_from_value(input.get("words").unwrap_or(&Value::Null))?;
            let mut cues: Vec<(f64, f64, String)> = Vec::new();
            for (s, e, t) in words {
                match cues.last_mut() {
                    Some(cur)
                        if s - cur.1 <= 0.6
                            && cur.2.chars().count() + 1 + t.chars().count() <= 42
                            && e - cur.0 <= 4.0 =>
                    {
                        cur.1 = e;
                        cur.2.push(' ');
                        cur.2.push_str(&t);
                    }
                    _ => cues.push((s, e, t)),
                }
            }
            Ok(json!({"cues": cues_to_value(&cues)}))
        },
    ));

    // -- timing / analysis primitives ---------------------------------------
    v.push(skill(
        descriptor("timing.allocate-scenes", "Allocate scene timing", "pipeline/timing",
            "Give each scene a start/end from narration length at a speaking rate, or scale to a total duration.",
            vec![Port::req("scenes", PortType::Scenes, "Scenes with narration text"),
                 Port::opt("wpm", PortType::Number, "Speaking rate (default 150)"),
                 Port::opt("total_s", PortType::Number, "Scale all scenes to this total seconds")],
            vec![Port::req("scenes", PortType::Scenes, "Scenes with start/end/duration_s"),
                 Port::req("total_s", PortType::Number, "Total duration seconds")],
            &["timing", "scene", "pipeline"],
            json!({"scenes": [{"narration": "Welcome to the channel today"},
                              {"narration": "We build a small shop database together step by step"}]})),
        |input| {
            let scenes = req_arr(input, "scenes")?;
            let wpm = opt_f64(input, "wpm", 150.0).max(1.0);
            let mut durations: Vec<f64> = scenes
                .iter()
                .map(|s| {
                    let words = s
                        .get("narration")
                        .and_then(Value::as_str)
                        .map(word_count)
                        .unwrap_or(0)
                        .max(3);
                    (words as f64 / wpm * 60.0).max(1.5)
                })
                .collect();
            if let Some(total) = input.get("total_s").and_then(Value::as_f64) {
                let sum: f64 = durations.iter().sum();
                if sum > 0.0 && total > 0.0 {
                    for d in &mut durations {
                        *d *= total / sum;
                    }
                }
            }
            let mut cursor = 0.0;
            let out: Vec<Value> = scenes
                .iter()
                .zip(durations.iter())
                .map(|(s, d)| {
                    let mut obj = s.as_object().cloned().unwrap_or_default();
                    obj.insert("start".into(), json!(round3(cursor)));
                    obj.insert("end".into(), json!(round3(cursor + d)));
                    obj.insert("duration_s".into(), json!(round3(*d)));
                    cursor += d;
                    Value::Object(obj)
                })
                .collect();
            Ok(json!({"scenes": out, "total_s": round3(cursor)}))
        },
    ));

    v.push(skill(
        descriptor("timing.silence-segments", "Silence segments from levels", "media/effects-color-audio",
            "Find silence segments in a per-interval loudness level series (dB) under a threshold.",
            vec![Port::req("levels_db", PortType::Json, "Array of dB levels, one per interval"),
                 Port::opt("interval_s", PortType::Number, "Seconds per level (default 0.5)"),
                 Port::opt("threshold_db", PortType::Number, "Silence threshold dB (default -40)"),
                 Port::opt("min_s", PortType::Number, "Minimum silence seconds (default 0.8)")],
            vec![Port::req("segments", PortType::Json, "Silence {start,end} segments")],
            &["audio", "silence", "timing"],
            json!({"levels_db": [-12,-10,-55,-58,-60,-11,-9,-52,-55,-13]})),
        |input| {
            let levels = req_arr(input, "levels_db")?;
            let interval = opt_f64(input, "interval_s", 0.5).max(0.01);
            let threshold = opt_f64(input, "threshold_db", -40.0);
            let min_s = opt_f64(input, "min_s", 0.8);
            let mut segments = Vec::new();
            let mut start: Option<usize> = None;
            for (i, level) in levels.iter().enumerate() {
                let quiet = level.as_f64().map(|l| l <= threshold).unwrap_or(false);
                match (quiet, start) {
                    (true, None) => start = Some(i),
                    (false, Some(s)) => {
                        if (i - s) as f64 * interval >= min_s {
                            segments.push(json!({"start": round3(s as f64 * interval),
                                                 "end": round3(i as f64 * interval)}));
                        }
                        start = None;
                    }
                    _ => {}
                }
            }
            if let Some(s) = start {
                if (levels.len() - s) as f64 * interval >= min_s {
                    segments.push(json!({"start": round3(s as f64 * interval),
                                         "end": round3(levels.len() as f64 * interval)}));
                }
            }
            Ok(json!({"segments": segments}))
        },
    ));

    v.push(skill(
        descriptor("timing.scene-cuts", "Scene cuts from scores", "media/core-engine",
            "Pick scene-cut times from per-frame change scores over a threshold with a minimum gap.",
            vec![Port::req("scores", PortType::Json, "Array of {time, score} frame change scores"),
                 Port::opt("threshold", PortType::Number, "Cut threshold (default 0.4)"),
                 Port::opt("min_gap_s", PortType::Number, "Minimum seconds between cuts (default 2)")],
            vec![Port::req("cuts", PortType::Json, "Cut times in seconds")],
            &["scene", "detect", "timing"],
            json!({"scores": [{"time":1,"score":0.1},{"time":3,"score":0.9},
                              {"time":3.5,"score":0.8},{"time":8,"score":0.7}]})),
        |input| {
            let scores = req_arr(input, "scores")?;
            let threshold = opt_f64(input, "threshold", 0.4);
            let min_gap = opt_f64(input, "min_gap_s", 2.0);
            let mut cuts: Vec<f64> = Vec::new();
            for s in scores {
                let (Some(time), Some(score)) =
                    (s.get("time").and_then(Value::as_f64), s.get("score").and_then(Value::as_f64))
                else {
                    continue;
                };
                if score >= threshold
                    && cuts.last().map(|last| time - last >= min_gap).unwrap_or(true)
                {
                    cuts.push(round3(time));
                }
            }
            Ok(json!({"cuts": cuts}))
        },
    ));

    v.push(skill(
        descriptor("timing.chapters", "Chapter markers", "pipeline/timing",
            "Format chapter markers (YouTube-style timestamps) from titled segments.",
            vec![Port::req("chapters", PortType::Json, "Array of {start, title}")],
            vec![Port::req("text", PortType::Text, "Chapter lines"),
                 Port::req("ffmetadata", PortType::Text, "ffmetadata chapter block")],
            &["chapters", "publish", "timing"],
            json!({"chapters": [{"start":0,"title":"Intro"},{"start":95,"title":"Build the database"}]})),
        |input| {
            let chapters = req_arr(input, "chapters")?;
            let mut lines = Vec::new();
            let mut meta = String::from(";FFMETADATA1\n");
            for (i, c) in chapters.iter().enumerate() {
                let start = c.get("start").and_then(Value::as_f64).unwrap_or(0.0);
                let title = c.get("title").and_then(Value::as_str).unwrap_or("Chapter");
                let end = chapters
                    .get(i + 1)
                    .and_then(|n| n.get("start"))
                    .and_then(Value::as_f64)
                    .unwrap_or(start + 60.0);
                let total = start as u64;
                lines.push(format!("{:02}:{:02} {}", total / 60, total % 60, title));
                meta.push_str(&format!(
                    "[CHAPTER]\nTIMEBASE=1/1000\nSTART={}\nEND={}\ntitle={}\n",
                    (start * 1000.0) as u64,
                    (end * 1000.0) as u64,
                    title
                ));
            }
            Ok(json!({"text": lines.join("\n"), "ffmetadata": meta}))
        },
    ));

    v.push(skill(
        descriptor("timing.keyframes", "Keyframe times", "media/core-engine",
            "Evenly spaced keyframe/thumbnail candidate times inside a duration.",
            vec![Port::req("duration_s", PortType::Number, "Media duration seconds"),
                 Port::opt("interval_s", PortType::Number, "Interval seconds (default 10)")],
            vec![Port::req("times", PortType::Json, "Keyframe times")],
            &["timing", "thumbnail", "keyframes"],
            json!({"duration_s": 95, "interval_s": 15})),
        |input| {
            let duration = req_f64(input, "duration_s")?;
            let interval = opt_f64(input, "interval_s", 10.0).max(0.1);
            let mut times = Vec::new();
            let mut t = interval / 2.0;
            while t < duration {
                times.push(json!(round3(t)));
                t += interval;
            }
            Ok(json!({"times": times}))
        },
    ));

    // -- video planning -------------------------------------------------------
    v.push(skill(
        descriptor("video.aspect-ratio", "Aspect ratio", "media/core-engine",
            "Reduced aspect ratio and orientation for a width/height pair.",
            vec![Port::req("width", PortType::Number, "Width pixels"),
                 Port::req("height", PortType::Number, "Height pixels")],
            vec![Port::req("ratio", PortType::Text, "Reduced ratio like 16:9"),
                 Port::req("orientation", PortType::Text, "landscape, portrait or square")],
            &["video", "aspect", "resolution"],
            json!({"width": 1920, "height": 1080})),
        |input| {
            let w = req_f64(input, "width")? as u64;
            let h = req_f64(input, "height")? as u64;
            if w == 0 || h == 0 {
                return Err(SkillError::invalid_input("width and height must be positive"));
            }
            fn gcd(a: u64, b: u64) -> u64 {
                if b == 0 { a } else { gcd(b, a % b) }
            }
            let g = gcd(w, h);
            Ok(json!({
                "ratio": format!("{}:{}", w / g, h / g),
                "orientation": if w > h { "landscape" } else if h > w { "portrait" } else { "square" },
            }))
        },
    ));

    v.push(skill(
        descriptor("video.bitrate-estimate", "Bitrate estimate", "media/core-engine",
            "Recommended video/audio bitrates for a resolution, fps and quality target.",
            vec![Port::req("width", PortType::Number, "Width pixels"),
                 Port::req("height", PortType::Number, "Height pixels"),
                 Port::opt("fps", PortType::Number, "Frames per second (default 30)"),
                 Port::opt("quality", PortType::Text, "low, medium or high (default medium)")],
            vec![Port::req("estimate", PortType::Json, "Bitrates in kbps")],
            &["video", "bitrate", "export"],
            json!({"width": 1920, "height": 1080, "fps": 30, "quality": "high"})),
        |input| {
            let pixels = req_f64(input, "width")? * req_f64(input, "height")?;
            let fps = opt_f64(input, "fps", 30.0);
            let bpp = match opt_str(input, "quality", "medium") {
                "low" => 0.05,
                "high" => 0.15,
                _ => 0.09,
            };
            let video_kbps = (pixels * fps * bpp / 1000.0).round();
            Ok(json!({"estimate": {"video_kbps": video_kbps, "audio_kbps": 160,
                                   "total_kbps": video_kbps + 160.0}}))
        },
    ));

    v.push(skill(
        descriptor("video.file-size-estimate", "File size estimate", "media/core-engine",
            "Estimated output size from total bitrate and duration.",
            vec![Port::req("total_kbps", PortType::Number, "Total bitrate kbps"),
                 Port::req("duration_s", PortType::Number, "Duration seconds")],
            vec![Port::req("size_mb", PortType::Number, "Estimated megabytes"),
                 Port::req("size_bytes", PortType::Number, "Estimated bytes")],
            &["video", "export", "size"],
            json!({"total_kbps": 8000, "duration_s": 600})),
        |input| {
            let bytes = req_f64(input, "total_kbps")? * 1000.0 / 8.0 * req_f64(input, "duration_s")?;
            Ok(json!({"size_bytes": bytes.round(), "size_mb": round3(bytes / 1_000_000.0)}))
        },
    ));

    v.push(skill(
        descriptor("video.filter-chain", "Join ffmpeg filter chain", "media/core-engine",
            "Validate and join ffmpeg video filters into one filter chain string.",
            vec![Port::req("filters", PortType::Json, "Array of filter strings")],
            vec![Port::req("filter_graph", PortType::FilterGraph, "Joined filter chain")],
            &["ffmpeg", "filter", "video"],
            json!({"filters": ["scale=1920:1080", "fps=30", "format=yuv420p"]})),
        |input| {
            let filters = req_arr(input, "filters")?;
            let mut parts = Vec::new();
            for f in filters {
                let f = f.as_str().ok_or_else(|| {
                    SkillError::invalid_input("filters must be strings")
                })?;
                if f.contains([';', '[', ']']) || f.trim().is_empty() {
                    return Err(SkillError::invalid_input(format!(
                        "filter '{f}' is not a single chain element"
                    )));
                }
                parts.push(f.trim().to_string());
            }
            if parts.is_empty() {
                return Err(SkillError::invalid_input("at least one filter is required"));
            }
            Ok(json!({"filter_graph": parts.join(",")}))
        },
    ));

    v.push(skill(
        descriptor("video.render-plan", "Render plan (ffmpeg argv)", "pipeline/render",
            "Build an ffmpeg render plan: argv array plus a shell-quoted command. Plans only; the media engine executes.",
            vec![Port::req("input", PortType::MediaPath, "Input media path"),
                 Port::req("output", PortType::MediaPath, "Output media path"),
                 Port::opt("filter_graph", PortType::FilterGraph, "Video filter chain"),
                 Port::opt("audio_filter", PortType::Text, "Audio filter chain"),
                 Port::opt("video_codec", PortType::Text, "Video codec (default libx264)"),
                 Port::opt("crf", PortType::Number, "CRF quality (default 20)"),
                 Port::opt("preset", PortType::Text, "Encoder preset (default medium)")],
            vec![Port::req("render_plan", PortType::RenderPlan, "argv, command, inputs and output")],
            &["render", "ffmpeg", "pipeline", "export"],
            json!({"input": "input.mp4", "output": "output.mp4",
                   "filter_graph": "scale=1920:1080,fps=30,format=yuv420p"})),
        |input| {
            let input_path = req_str(input, "input")?;
            let output_path = req_str(input, "output")?;
            let mut argv: Vec<String> = vec![
                "ffmpeg".into(), "-y".into(), "-i".into(), input_path.into(),
            ];
            if let Some(fg) = input.get("filter_graph").and_then(Value::as_str) {
                argv.push("-vf".into());
                argv.push(fg.into());
            }
            if let Some(af) = input.get("audio_filter").and_then(Value::as_str) {
                argv.push("-af".into());
                argv.push(af.into());
            }
            argv.push("-c:v".into());
            argv.push(opt_str(input, "video_codec", "libx264").into());
            argv.push("-crf".into());
            argv.push(format!("{}", opt_f64(input, "crf", 20.0) as i64));
            argv.push("-preset".into());
            argv.push(opt_str(input, "preset", "medium").into());
            argv.push("-c:a".into());
            argv.push("aac".into());
            argv.push("-movflags".into());
            argv.push("+faststart".into());
            argv.push(output_path.into());
            let command = argv
                .iter()
                .map(|a| {
                    if a.chars().all(|c| c.is_ascii_alphanumeric() || "-_./:=,+%".contains(c)) {
                        a.clone()
                    } else {
                        format!("'{}'", a.replace('\'', "'\\''"))
                    }
                })
                .collect::<Vec<_>>()
                .join(" ");
            Ok(json!({"render_plan": {
                "argv": argv, "command": command,
                "input": input_path, "output": output_path,
                "executed": false,
                "note": "plan only; run through the media engine to render",
            }}))
        },
    ));

    v.push(skill(
        descriptor("video.concat-list", "Concat demuxer list", "media/core-engine",
            "Build an ffmpeg concat-demuxer file list from clip paths.",
            vec![Port::req("clips", PortType::Json, "Array of clip paths")],
            vec![Port::req("text", PortType::Text, "Concat list content")],
            &["ffmpeg", "concat", "video"],
            json!({"clips": ["scene-01.mp4", "scene-02.mp4"]})),
        |input| {
            let clips = req_arr(input, "clips")?;
            let mut out = String::new();
            for clip in clips {
                let clip = clip.as_str().ok_or_else(|| {
                    SkillError::invalid_input("clips must be path strings")
                })?;
                out.push_str(&format!("file '{}'\n", clip.replace('\'', "'\\''")));
            }
            if out.is_empty() {
                return Err(SkillError::invalid_input("at least one clip is required"));
            }
            Ok(json!({"text": out}))
        },
    ));

    v.push(skill(
        descriptor("video.xfade-plan", "Crossfade transition plan", "media/editing-pipeline",
            "Build an xfade filter_complex chain joining clips with transitions at computed offsets.",
            vec![Port::req("durations_s", PortType::Json, "Clip durations in seconds"),
                 Port::opt("transition", PortType::Text, "xfade transition name (default fade)"),
                 Port::opt("transition_s", PortType::Number, "Transition seconds (default 0.5)")],
            vec![Port::req("filter_graph", PortType::FilterGraph, "filter_complex graph"),
                 Port::req("total_s", PortType::Number, "Total duration after transitions")],
            &["ffmpeg", "transition", "xfade", "editing"],
            json!({"durations_s": [5, 6, 4], "transition": "fade", "transition_s": 0.5})),
        |input| {
            let durations: Vec<f64> = req_arr(input, "durations_s")?
                .iter()
                .filter_map(Value::as_f64)
                .collect();
            if durations.len() < 2 {
                return Err(SkillError::invalid_input("at least two clip durations are required"));
            }
            let transition = opt_str(input, "transition", "fade");
            let td = opt_f64(input, "transition_s", 0.5);
            let mut graph = String::new();
            let mut offset = durations[0] - td;
            let mut label = "0:v".to_string();
            for i in 1..durations.len() {
                let out_label = if i == durations.len() - 1 {
                    "vout".to_string()
                } else {
                    format!("vx{i}")
                };
                graph.push_str(&format!(
                    "[{label}][{i}:v]xfade=transition={transition}:duration={td}:offset={}[{out_label}];",
                    round3(offset)
                ));
                offset += durations[i] - td;
                label = out_label;
            }
            let total: f64 = durations.iter().sum::<f64>() - td * (durations.len() - 1) as f64;
            Ok(json!({"filter_graph": graph.trim_end_matches(';'), "total_s": round3(total)}))
        },
    ));

    v.push(skill(
        descriptor("audio.atempo-chain", "Tempo change chain", "media/effects-color-audio",
            "Build an atempo filter chain for any speed factor (each stage stays within 0.5-2.0).",
            vec![Port::req("factor", PortType::Number, "Speed factor, e.g. 1.5 or 0.75")],
            vec![Port::req("filter_graph", PortType::FilterGraph, "atempo chain")],
            &["audio", "tempo", "speed", "ffmpeg"],
            json!({"factor": 3.0})),
        |input| {
            let mut factor = req_f64(input, "factor")?;
            if factor <= 0.0 {
                return Err(SkillError::invalid_input("factor must be positive"));
            }
            let mut stages = Vec::new();
            while factor > 2.0 {
                stages.push("atempo=2.0".to_string());
                factor /= 2.0;
            }
            while factor < 0.5 {
                stages.push("atempo=0.5".to_string());
                factor /= 0.5;
            }
            stages.push(format!("atempo={}", round3(factor)));
            Ok(json!({"filter_graph": stages.join(",")}))
        },
    ));

    v.push(skill(
        descriptor("audio.fade-plan", "Audio fade plan", "media/effects-color-audio",
            "Build afade in/out filters for a clip duration.",
            vec![Port::req("duration_s", PortType::Number, "Clip duration seconds"),
                 Port::opt("fade_in_s", PortType::Number, "Fade-in seconds (default 0.5)"),
                 Port::opt("fade_out_s", PortType::Number, "Fade-out seconds (default 1)")],
            vec![Port::req("filter_graph", PortType::FilterGraph, "afade chain")],
            &["audio", "fade", "ffmpeg"],
            json!({"duration_s": 60, "fade_in_s": 0.5, "fade_out_s": 2})),
        |input| {
            let duration = req_f64(input, "duration_s")?;
            let fade_in = opt_f64(input, "fade_in_s", 0.5);
            let fade_out = opt_f64(input, "fade_out_s", 1.0);
            if fade_in + fade_out > duration {
                return Err(SkillError::invalid_input("fades exceed clip duration"));
            }
            Ok(json!({"filter_graph": format!(
                "afade=t=in:st=0:d={},afade=t=out:st={}:d={}",
                round3(fade_in),
                round3(duration - fade_out),
                round3(fade_out)
            )}))
        },
    ));

    v.push(skill(
        descriptor("media.thumbnail-svg", "Thumbnail SVG", "media/content-generator",
            "Generate a bold thumbnail/title-card SVG with wrapped headline text.",
            vec![Port::req("title", PortType::Text, "Headline text"),
                 Port::opt("width", PortType::Number, "Canvas width (default 1280)"),
                 Port::opt("height", PortType::Number, "Canvas height (default 720)"),
                 Port::opt("background", PortType::Text, "Background color (default #101828)"),
                 Port::opt("foreground", PortType::Text, "Text color (default #FFFFFF)")],
            vec![Port::req("svg", PortType::Svg, "SVG document")],
            &["thumbnail", "title", "svg", "social"],
            json!({"title": "Build a Shop Database in Excel"})),
        |input| {
            let title = req_str(input, "title")?;
            let width = opt_f64(input, "width", 1280.0) as i64;
            let height = opt_f64(input, "height", 720.0) as i64;
            let bg = opt_str(input, "background", "#101828");
            let fg = opt_str(input, "foreground", "#FFFFFF");
            let words: Vec<&str> = title.split_whitespace().collect();
            let mut lines: Vec<String> = Vec::new();
            let mut cur = String::new();
            for word in words {
                if !cur.is_empty() && cur.chars().count() + 1 + word.chars().count() > 18 {
                    lines.push(std::mem::take(&mut cur));
                }
                if !cur.is_empty() {
                    cur.push(' ');
                }
                cur.push_str(word);
            }
            if !cur.is_empty() {
                lines.push(cur);
            }
            let font = 84;
            let start_y = height / 2 - (lines.len() as i64 * font) / 2 + font / 2;
            let mut tspans = String::new();
            for (i, line) in lines.iter().enumerate() {
                tspans.push_str(&format!(
                    "<tspan x=\"{}\" y=\"{}\">{}</tspan>",
                    width / 2,
                    start_y + i as i64 * (font + 16),
                    xml_escape(line)
                ));
            }
            Ok(json!({"svg": format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\" viewBox=\"0 0 {width} {height}\">\
                 <rect width=\"{width}\" height=\"{height}\" fill=\"{bg}\"/>\
                 <text font-family=\"Arial, sans-serif\" font-size=\"{font}\" font-weight=\"bold\" fill=\"{fg}\" text-anchor=\"middle\">{tspans}</text></svg>"
            )}))
        },
    ));

    // -- OpenMontage-style pipeline stages ------------------------------------
    v.push(skill(
        descriptor("pipeline.script-outline", "Script outline", "pipeline/script",
            "Turn a topic into a structured video script outline (hook, sections, recap, call to action) sized to a target duration.",
            vec![Port::req("topic", PortType::Text, "Video topic"),
                 Port::opt("audience", PortType::Text, "Target audience"),
                 Port::opt("target_seconds", PortType::Number, "Target duration (default 180)"),
                 Port::opt("points", PortType::Json, "Main points to cover, as strings")],
            vec![Port::req("script", PortType::Script, "Script sections with narration drafts"),
                 Port::req("estimated_seconds", PortType::Number, "Estimated spoken duration")],
            &["pipeline", "script", "video", "openmontage"],
            json!({"topic": "building a shop database in Excel",
                   "points": ["plan the tables", "enter products", "record sales", "see totals"],
                   "target_seconds": 240})),
        |input| {
            let topic = req_str(input, "topic")?;
            let audience = opt_str(input, "audience", "beginners");
            let target = opt_f64(input, "target_seconds", 180.0);
            let points: Vec<String> = input
                .get("points")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(|s| s.to_string()).collect())
                .filter(|p: &Vec<String>| !p.is_empty())
                .unwrap_or_else(|| {
                    vec![
                        format!("what {topic} is and why it matters"),
                        format!("the step-by-step way to do {topic}"),
                        "common mistakes and how to avoid them".to_string(),
                    ]
                });
            let mut sections = vec![json!({
                "kind": "hook", "title": "Hook",
                "narration": format!(
                    "If you want {topic} without the confusion, stay with me. \
                     In the next few minutes I will show {audience} exactly how it works, step by step."
                ),
            })];
            for (i, point) in points.iter().enumerate() {
                sections.push(json!({
                    "kind": "section",
                    "title": format!("Part {}: {}", i + 1, point),
                    "narration": format!(
                        "Now, {point}. Watch closely, because this is the part that makes \
                         everything else easy. Take it one small step at a time and check \
                         your result before moving on."
                    ),
                }));
            }
            sections.push(json!({
                "kind": "recap", "title": "Recap",
                "narration": format!(
                    "So that is {topic}: {}. Try it yourself today, and tell me in the \
                     comments where you got stuck.",
                    points.join(", ")
                ),
            }));
            let words: usize = sections
                .iter()
                .filter_map(|s| s.get("narration").and_then(Value::as_str))
                .map(word_count)
                .sum();
            Ok(json!({
                "script": {"topic": topic, "audience": audience,
                           "target_seconds": target, "sections": sections},
                "estimated_seconds": round3(words as f64 / 150.0 * 60.0),
            }))
        },
    ));

    v.push(skill(
        descriptor("pipeline.scene-breakdown", "Scene breakdown", "pipeline/scene",
            "Break a script into timed scenes, each with narration, a visual description and an asset search query.",
            vec![Port::req("script", PortType::Script, "Script object from pipeline.script-outline"),
                 Port::opt("wpm", PortType::Number, "Speaking rate (default 150)")],
            vec![Port::req("scenes", PortType::Scenes, "Timed scenes"),
                 Port::req("total_s", PortType::Number, "Total duration seconds")],
            &["pipeline", "scene", "storyboard", "openmontage"],
            json!({"script": {"topic": "shop database", "sections": [
                {"kind":"hook","title":"Hook","narration":"Welcome. Today we build a shop database."},
                {"kind":"section","title":"Tables","narration":"First we plan the product and sales tables carefully."}
            ]}})),
        |input| {
            let script = input
                .get("script")
                .ok_or_else(|| SkillError::invalid_input("missing script input"))?;
            let sections = script
                .get("sections")
                .and_then(Value::as_array)
                .ok_or_else(|| SkillError::invalid_input("script.sections must be an array"))?;
            let topic = script.get("topic").and_then(Value::as_str).unwrap_or("the topic");
            let wpm = opt_f64(input, "wpm", 150.0).max(1.0);
            let mut scenes = Vec::new();
            let mut cursor = 0.0;
            for section in sections {
                let narration =
                    section.get("narration").and_then(Value::as_str).unwrap_or("");
                let title = section.get("title").and_then(Value::as_str).unwrap_or("Scene");
                for sentence in sentences(narration) {
                    let duration = (word_count(&sentence) as f64 / wpm * 60.0).max(1.5);
                    scenes.push(json!({
                        "index": scenes.len() + 1,
                        "section": title,
                        "narration": sentence,
                        "visual": format!("{title}: clear visual for {topic}"),
                        "asset_query": format!("{topic} {title}"),
                        "start": round3(cursor),
                        "end": round3(cursor + duration),
                        "duration_s": round3(duration),
                    }));
                    cursor += duration;
                }
            }
            if scenes.is_empty() {
                return Err(SkillError::invalid_input("script produced no scenes"));
            }
            Ok(json!({"scenes": scenes, "total_s": round3(cursor)}))
        },
    ));

    v.push(skill(
        descriptor("pipeline.asset-plan", "Asset plan", "pipeline/assets",
            "Plan the assets each scene needs (visual, voice, music bed, captions) as a manifest with search queries and file names.",
            vec![Port::req("scenes", PortType::Scenes, "Timed scenes")],
            vec![Port::req("asset_manifest", PortType::AssetManifest, "Per-scene asset manifest")],
            &["pipeline", "assets", "manifest", "openmontage"],
            json!({"scenes": [{"index":1,"narration":"Welcome","visual":"shop counter",
                               "asset_query":"small shop counter","start":0,"end":3}]})),
        |input| {
            let scenes = req_arr(input, "scenes")?;
            let assets: Vec<Value> = scenes
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    let n = i + 1;
                    json!({
                        "scene": n,
                        "visual": {
                            "kind": "broll_or_screen",
                            "query": s.get("asset_query").and_then(Value::as_str).unwrap_or(""),
                            "description": s.get("visual").and_then(Value::as_str).unwrap_or(""),
                            "file": format!("assets/scene-{n:02}.mp4"),
                            "status": "needed",
                        },
                        "voice": {
                            "kind": "tts_or_recorded",
                            "text": s.get("narration").and_then(Value::as_str).unwrap_or(""),
                            "file": format!("assets/scene-{n:02}.wav"),
                            "status": "needed",
                        },
                    })
                })
                .collect();
            Ok(json!({"asset_manifest": {
                "scene_count": scenes.len(),
                "assets": assets,
                "music": {"kind": "background_bed", "file": "assets/music.mp3",
                          "status": "needed", "duck_under_voice_db": -18},
                "captions": {"kind": "ass", "file": "captions.ass", "status": "planned"},
            }}))
        },
    ));

    v.push(skill(
        descriptor("pipeline.voice-plan", "Voice plan", "pipeline/assets",
            "Split scene narration into TTS/recording segments with per-segment timing targets.",
            vec![Port::req("scenes", PortType::Scenes, "Timed scenes")],
            vec![Port::req("segments", PortType::Json, "Voice segments")],
            &["pipeline", "voice", "tts", "openmontage"],
            json!({"scenes": [{"index":1,"narration":"Welcome to the channel","start":0,"end":2.4}]})),
        |input| {
            let scenes = req_arr(input, "scenes")?;
            let segments: Vec<Value> = scenes
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    json!({
                        "scene": i + 1,
                        "text": s.get("narration").and_then(Value::as_str).unwrap_or(""),
                        "target_start": s.get("start").cloned().unwrap_or(json!(0)),
                        "target_end": s.get("end").cloned().unwrap_or(json!(0)),
                        "file": format!("assets/scene-{:02}.wav", i + 1),
                    })
                })
                .collect();
            Ok(json!({"segments": segments}))
        },
    ));

    v.push(skill(
        descriptor("pipeline.caption-track", "Caption track from scenes", "pipeline/caption",
            "Build a caption track (cues plus ASS document) directly from timed scenes.",
            vec![Port::req("scenes", PortType::Scenes, "Timed scenes with narration"),
                 Port::opt("style", PortType::Text, "ASS Style line body")],
            vec![Port::req("caption_track", PortType::CaptionTrack, "Cues and ASS document"),
                 Port::req("cues", PortType::Cues, "Caption cues")],
            &["pipeline", "caption", "subtitle", "openmontage"],
            json!({"scenes": [{"narration":"Welcome to the channel","start":0,"end":2.4},
                              {"narration":"Today we build a shop database","start":2.4,"end":5.6}]})),
        |input| {
            let scenes = req_arr(input, "scenes")?;
            let mut cues: Vec<(f64, f64, String)> = Vec::new();
            for s in scenes {
                let text = s.get("narration").and_then(Value::as_str).unwrap_or("").trim();
                let start = s.get("start").and_then(Value::as_f64).unwrap_or(0.0);
                let end = s.get("end").and_then(Value::as_f64).unwrap_or(start + 2.0);
                if !text.is_empty() && end > start {
                    cues.push((start, end, text.to_string()));
                }
            }
            if cues.is_empty() {
                return Err(SkillError::invalid_input("scenes carry no timed narration"));
            }
            let style = opt_str(input, "style",
                "Default,Arial,48,&H00FFFFFF,&H000000FF,&H00000000,&H64000000,0,0,0,0,100,100,0,0,1,2,0,2,40,40,40,1");
            let mut ass = format!(
                "[Script Info]\nScriptType: v4.00+\nPlayResX: 1920\nPlayResY: 1080\n\n[V4+ Styles]\n\
                 Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
                 Style: {style}\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n"
            );
            for (s, e, t) in &cues {
                ass.push_str(&format!(
                    "Dialogue: 0,{},{},Default,,0,0,0,,{}\n",
                    fmt_vtt_time(*s),
                    fmt_vtt_time(*e),
                    t.replace('{', "\\{")
                ));
            }
            Ok(json!({
                "caption_track": {"cues": cues_to_value(&cues), "ass": ass, "file": "captions.ass"},
                "cues": cues_to_value(&cues),
            }))
        },
    ));

    v.push(skill(
        descriptor("pipeline.render-manifest", "Render manifest", "pipeline/render",
            "Assemble scenes, asset manifest and caption track into one render manifest with an ffmpeg plan. Manifest only; rendering is the media engine's job.",
            vec![Port::req("scenes", PortType::Scenes, "Timed scenes"),
                 Port::req("asset_manifest", PortType::AssetManifest, "Asset manifest"),
                 Port::req("caption_track", PortType::CaptionTrack, "Caption track"),
                 Port::opt("output", PortType::MediaPath, "Output file (default output.mp4)"),
                 Port::opt("width", PortType::Number, "Output width (default 1920)"),
                 Port::opt("height", PortType::Number, "Output height (default 1080)"),
                 Port::opt("fps", PortType::Number, "Output fps (default 30)")],
            vec![Port::req("render_manifest", PortType::Json, "Full render manifest"),
                 Port::req("render_plan", PortType::RenderPlan, "ffmpeg plan for the assembled timeline")],
            &["pipeline", "render", "manifest", "openmontage"],
            json!({"scenes": [{"index":1,"start":0,"end":3}],
                   "asset_manifest": {"scene_count": 1},
                   "caption_track": {"file": "captions.ass", "cues": []}})),
        |input| {
            let scenes = req_arr(input, "scenes")?;
            let output = opt_str(input, "output", "output.mp4");
            let width = opt_f64(input, "width", 1920.0) as i64;
            let height = opt_f64(input, "height", 1080.0) as i64;
            let fps = opt_f64(input, "fps", 30.0) as i64;
            let total = scenes
                .iter()
                .filter_map(|s| s.get("end").and_then(Value::as_f64))
                .fold(0.0f64, f64::max);
            let filter_graph = format!(
                "scale={width}:{height}:force_original_aspect_ratio=decrease,\
                 pad={width}:{height}:(ow-iw)/2:(oh-ih)/2,fps={fps},format=yuv420p,\
                 subtitles=captions.ass"
            );
            let manifest = json!({
                "output": output,
                "width": width, "height": height, "fps": fps,
                "scene_count": scenes.len(),
                "total_s": round3(total),
                "scenes": scenes,
                "asset_manifest": input.get("asset_manifest").cloned().unwrap_or(Value::Null),
                "caption_track": input.get("caption_track").cloned().unwrap_or(Value::Null),
                "rendered": false,
                "note": "manifest and plan only; the media engine renders the file",
            });
            Ok(json!({
                "render_manifest": manifest,
                "render_plan": {
                    "argv": ["ffmpeg", "-y", "-f", "concat", "-safe", "0", "-i", "clips.txt",
                             "-vf", filter_graph, "-c:v", "libx264", "-crf", "20",
                             "-preset", "medium", "-c:a", "aac", "-movflags", "+faststart", output],
                    "filter_graph": filter_graph,
                    "output": output,
                    "executed": false,
                },
            }))
        },
    ));

    v.push(skill(
        descriptor("pipeline.qc-checklist", "QC checklist", "pipeline/qc",
            "Check a render manifest for gaps: missing assets, untimed scenes, caption coverage, duration sanity.",
            vec![Port::req("render_manifest", PortType::Json, "Render manifest")],
            vec![Port::req("qc", PortType::Json, "Checks with pass/fail and notes")],
            &["pipeline", "qc", "verify", "openmontage"],
            json!({"render_manifest": {"scene_count": 2, "total_s": 12,
                   "scenes": [{"start":0,"end":6},{"start":6,"end":12}],
                   "caption_track": {"cues": [{"start":0,"end":6,"text":"Hi"}]}}})),
        |input| {
            let manifest = input
                .get("render_manifest")
                .ok_or_else(|| SkillError::invalid_input("missing render_manifest"))?;
            let scenes = manifest.get("scenes").and_then(Value::as_array);
            let scene_count = scenes.map(|s| s.len()).unwrap_or(0);
            let untimed = scenes
                .map(|ss| {
                    ss.iter()
                        .filter(|s| {
                            s.get("start").and_then(Value::as_f64).is_none()
                                || s.get("end").and_then(Value::as_f64).is_none()
                        })
                        .count()
                })
                .unwrap_or(0);
            let cue_count = manifest
                .get("caption_track")
                .and_then(|c| c.get("cues"))
                .and_then(Value::as_array)
                .map(|c| c.len())
                .unwrap_or(0);
            let total = manifest.get("total_s").and_then(Value::as_f64).unwrap_or(0.0);
            let checks = vec![
                json!({"check": "has_scenes", "pass": scene_count > 0,
                       "note": format!("{scene_count} scene(s)")}),
                json!({"check": "scenes_timed", "pass": untimed == 0,
                       "note": format!("{untimed} untimed scene(s)")}),
                json!({"check": "captions_present", "pass": cue_count > 0,
                       "note": format!("{cue_count} caption cue(s)")}),
                json!({"check": "duration_sane", "pass": total > 0.0 && total < 14_400.0,
                       "note": format!("total {total}s")}),
                json!({"check": "not_yet_rendered_is_labelled",
                       "pass": manifest.get("rendered") == Some(&json!(false))
                               || manifest.get("rendered") == Some(&json!(true)),
                       "note": "rendered flag present"}),
            ];
            let passed = checks.iter().filter(|c| c["pass"] == json!(true)).count();
            Ok(json!({"qc": {"passed": passed, "total": checks.len(), "checks": checks}}))
        },
    ));

    v.push(skill(
        descriptor("pipeline.publish-metadata", "Publish metadata", "pipeline/publish",
            "Title options, description draft and tags for publishing a finished video.",
            vec![Port::req("topic", PortType::Text, "Video topic"),
                 Port::opt("points", PortType::Json, "Main points covered")],
            vec![Port::req("metadata", PortType::Json, "Titles, description, tags")],
            &["pipeline", "publish", "metadata", "seo"],
            json!({"topic": "building a shop database in Excel",
                   "points": ["plan the tables", "record sales"]})),
        |input| {
            let topic = req_str(input, "topic")?;
            let points: Vec<String> = input
                .get("points")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(|s| s.to_string()).collect())
                .unwrap_or_default();
            let title_topic = {
                let mut chars = topic.chars();
                match chars.next() {
                    Some(f) => f.to_uppercase().collect::<String>() + chars.as_str(),
                    None => String::new(),
                }
            };
            let tags: Vec<String> = topic
                .split_whitespace()
                .filter(|w| w.len() > 2)
                .map(|w| w.to_lowercase())
                .collect();
            Ok(json!({"metadata": {
                "title_options": [
                    title_topic.clone(),
                    format!("{title_topic} - Step by Step"),
                    format!("How to Start {topic} (Beginner Guide)"),
                ],
                "description": format!(
                    "In this video: {topic}.{}\n\nTell me in the comments where you got stuck.",
                    if points.is_empty() {
                        String::new()
                    } else {
                        format!("\n\nCovered:\n{}", points.iter().map(|p| format!("- {p}")).collect::<Vec<_>>().join("\n"))
                    }
                ),
                "tags": tags,
            }}))
        },
    ));

    v.push(skill(
        descriptor("pipeline.storyboard-svg", "Storyboard SVG", "pipeline/scene",
            "Render scenes as a storyboard contact sheet SVG (one panel per scene with timing).",
            vec![Port::req("scenes", PortType::Scenes, "Timed scenes")],
            vec![Port::req("svg", PortType::Svg, "Storyboard SVG")],
            &["pipeline", "storyboard", "scene", "svg"],
            json!({"scenes": [{"index":1,"section":"Hook","narration":"Welcome","start":0,"end":3},
                              {"index":2,"section":"Tables","narration":"Plan tables","start":3,"end":7}]})),
        |input| {
            let scenes = req_arr(input, "scenes")?;
            let cols = 3i64;
            let panel_w = 420i64;
            let panel_h = 260i64;
            let rows = (scenes.len() as i64 + cols - 1) / cols;
            let mut panels = String::new();
            for (i, s) in scenes.iter().enumerate() {
                let x = (i as i64 % cols) * panel_w + 10;
                let y = (i as i64 / cols) * panel_h + 10;
                let title = s.get("section").and_then(Value::as_str).unwrap_or("Scene");
                let narration = s.get("narration").and_then(Value::as_str).unwrap_or("");
                let start = s.get("start").and_then(Value::as_f64).unwrap_or(0.0);
                let end = s.get("end").and_then(Value::as_f64).unwrap_or(0.0);
                let short: String = narration.chars().take(64).collect();
                panels.push_str(&format!(
                    "<g><rect x=\"{x}\" y=\"{y}\" width=\"400\" height=\"240\" fill=\"#1D2939\" rx=\"12\"/>\
                     <text x=\"{}\" y=\"{}\" font-family=\"Arial\" font-size=\"26\" fill=\"#FFFFFF\">{} {}</text>\
                     <text x=\"{}\" y=\"{}\" font-family=\"Arial\" font-size=\"20\" fill=\"#D0D5DD\">{}s - {}s</text>\
                     <text x=\"{}\" y=\"{}\" font-family=\"Arial\" font-size=\"20\" fill=\"#EAECF0\">{}</text></g>",
                    x + 20, y + 44, i + 1, xml_escape(title),
                    x + 20, y + 84, round3(start), round3(end),
                    x + 20, y + 130, xml_escape(&short),
                ));
            }
            Ok(json!({"svg": format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}\" height=\"{}\" viewBox=\"0 0 {} {}\">{}</svg>",
                cols * panel_w + 20, rows * panel_h + 20,
                cols * panel_w + 20, rows * panel_h + 20, panels
            )}))
        },
    ));

    // -- data / utility -------------------------------------------------------
    v.push(skill(
        descriptor("data.json-format", "Format JSON", "data",
            "Pretty-print a JSON value with two-space indent.",
            vec![Port::req("value", PortType::Json, "JSON value")],
            vec![Port::req("text", PortType::Text, "Pretty JSON")],
            &["json", "data", "format"],
            json!({"value": {"a": 1, "b": [2, 3]}})),
        |input| {
            let value = input.get("value").cloned().unwrap_or(Value::Null);
            Ok(json!({"text": serde_json::to_string_pretty(&value).unwrap_or_default()}))
        },
    ));

    v.push(skill(
        descriptor("data.json-minify", "Minify JSON text", "data",
            "Parse JSON text and re-emit it compactly; invalid JSON is refused with the parse error.",
            vec![Port::req("text", PortType::Text, "JSON text")],
            vec![Port::req("text", PortType::Text, "Compact JSON")],
            &["json", "data"],
            json!({"text": "{ \"a\" : 1, \"b\" : [ 2, 3 ] }"})),
        |input| {
            let text = req_str(input, "text")?;
            let value: Value = serde_json::from_str(text)
                .map_err(|e| SkillError::invalid_input(format!("invalid JSON: {e}")))?;
            Ok(json!({"text": value.to_string()}))
        },
    ));

    v.push(skill(
        descriptor("data.csv-to-json", "CSV to JSON", "data",
            "Parse simple CSV (header row, comma separated, quoted fields) into row objects.",
            vec![Port::req("text", PortType::Text, "CSV text")],
            vec![Port::req("rows", PortType::Json, "Array of row objects")],
            &["csv", "data", "table"],
            json!({"text": "name,price\nTea,120\nSugar,80\n"})),
        |input| {
            let text = req_str(input, "text")?;
            let mut lines = text.lines().filter(|l| !l.trim().is_empty());
            let header: Vec<String> = lines
                .next()
                .ok_or_else(|| SkillError::invalid_input("CSV needs a header row"))?
                .split(',')
                .map(|h| h.trim().trim_matches('"').to_string())
                .collect();
            let rows: Vec<Value> = lines
                .map(|line| {
                    let cells: Vec<&str> = line.split(',').collect();
                    let mut obj = serde_json::Map::new();
                    for (i, key) in header.iter().enumerate() {
                        let cell = cells.get(i).map(|c| c.trim().trim_matches('"')).unwrap_or("");
                        let value = cell
                            .parse::<f64>()
                            .map(|n| json!(n))
                            .unwrap_or_else(|_| json!(cell));
                        obj.insert(key.clone(), value);
                    }
                    Value::Object(obj)
                })
                .collect();
            Ok(json!({"rows": rows}))
        },
    ));

    v.push(skill(
        descriptor("data.markdown-table", "Markdown table", "data",
            "Build a Markdown table from headers and rows.",
            vec![Port::req("headers", PortType::Json, "Header strings"),
                 Port::req("rows", PortType::Json, "Array of row arrays")],
            vec![Port::req("text", PortType::Text, "Markdown table")],
            &["markdown", "data", "table"],
            json!({"headers": ["Item", "Price"], "rows": [["Tea", 120], ["Sugar", 80]]})),
        |input| {
            let headers = req_arr(input, "headers")?;
            let rows = req_arr(input, "rows")?;
            let cell = |v: &Value| match v {
                Value::String(s) => s.replace('|', "\\|"),
                other => other.to_string(),
            };
            let mut out = format!(
                "| {} |\n| {} |\n",
                headers.iter().map(&cell).collect::<Vec<_>>().join(" | "),
                headers.iter().map(|_| "---").collect::<Vec<_>>().join(" | ")
            );
            for row in rows {
                if let Some(cells) = row.as_array() {
                    out.push_str(&format!(
                        "| {} |\n",
                        cells.iter().map(&cell).collect::<Vec<_>>().join(" | ")
                    ));
                }
            }
            Ok(json!({"text": out}))
        },
    ));

    v.push(skill(
        descriptor("data.base64-encode", "Base64 encode", "data",
            "Base64-encode text (standard alphabet, with padding).",
            vec![Port::req("text", PortType::Text, "Input text")],
            vec![Port::req("text", PortType::Text, "Base64 text")],
            &["base64", "data", "encode"],
            json!({"text": "hello skills"})),
        |input| Ok(json!({"text": base64_encode(req_str(input, "text")?.as_bytes())})),
    ));

    v.push(skill(
        descriptor("data.base64-decode", "Base64 decode", "data",
            "Decode base64 text back to UTF-8; malformed input is refused.",
            vec![Port::req("text", PortType::Text, "Base64 text")],
            vec![Port::req("text", PortType::Text, "Decoded text")],
            &["base64", "data", "decode"],
            json!({"text": "aGVsbG8gc2tpbGxz"})),
        |input| {
            let bytes = base64_decode(req_str(input, "text")?)
                .ok_or_else(|| SkillError::invalid_input("malformed base64"))?;
            let text = String::from_utf8(bytes)
                .map_err(|_| SkillError::invalid_input("decoded bytes are not UTF-8"))?;
            Ok(json!({"text": text}))
        },
    ));

    v.push(skill(
        descriptor("data.url-encode", "URL encode", "data",
            "Percent-encode text for a URL query component.",
            vec![Port::req("text", PortType::Text, "Input text")],
            vec![Port::req("text", PortType::Text, "Encoded text")],
            &["url", "data", "encode"],
            json!({"text": "shop database & sales"})),
        |input| {
            let mut out = String::new();
            for b in req_str(input, "text")?.bytes() {
                if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
                    out.push(b as char);
                } else {
                    out.push_str(&format!("%{b:02X}"));
                }
            }
            Ok(json!({"text": out}))
        },
    ));

    v.push(skill(
        descriptor("data.fnv-hash", "FNV-1a hash", "data",
            "FNV-1a 64-bit hash of text as hex. Fast fingerprint only, not cryptographic.",
            vec![Port::req("text", PortType::Text, "Input text")],
            vec![Port::req("hash", PortType::Text, "16 hex digits")],
            &["hash", "data", "fingerprint"],
            json!({"text": "unified skills"})),
        |input| {
            let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
            for b in req_str(input, "text")?.bytes() {
                hash ^= b as u64;
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
            Ok(json!({"hash": format!("{hash:016x}")}))
        },
    ));

    v.push(skill(
        descriptor("data.filename-sanitize", "Sanitize file name", "data",
            "Make a safe file name: strip path separators and reserved characters, keep the extension.",
            vec![Port::req("name", PortType::Text, "Proposed file name")],
            vec![Port::req("name", PortType::Text, "Safe file name")],
            &["filename", "data", "path"],
            json!({"name": "My Video: Part 1/2?.mp4"})),
        |input| {
            let name = req_str(input, "name")?;
            let cleaned: String = name
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                        c
                    } else {
                        '-'
                    }
                })
                .collect();
            let cleaned = cleaned.trim_matches(['-', '.']).to_string();
            if cleaned.is_empty() {
                return Err(SkillError::invalid_input("file name is empty after sanitizing"));
            }
            Ok(json!({"name": cleaned}))
        },
    ));

    v.push(skill(
        descriptor("orchestration.verify-criteria", "Verify criteria", "orchestration",
            "Check a result text against criteria (contains:, not-contains:, min-length:) - the native twin of orchestration_verify.",
            vec![Port::req("result", PortType::Text, "Result text to check"),
                 Port::req("criteria", PortType::Json, "Criterion strings")],
            vec![Port::req("verdict", PortType::Json, "Pass/fail per criterion")],
            &["verify", "orchestration", "qc"],
            json!({"result": "database built with 12 tables",
                   "criteria": ["contains:database", "min-length:10", "not-contains:error"]})),
        |input| {
            let result = req_str(input, "result")?;
            let criteria = req_arr(input, "criteria")?;
            let checks: Vec<Value> = criteria
                .iter()
                .filter_map(Value::as_str)
                .map(|c| {
                    let pass = if let Some(needle) = c.strip_prefix("contains:") {
                        result.contains(needle)
                    } else if let Some(needle) = c.strip_prefix("not-contains:") {
                        !result.contains(needle)
                    } else if let Some(n) = c.strip_prefix("min-length:") {
                        n.parse::<usize>().map(|n| result.chars().count() >= n).unwrap_or(false)
                    } else {
                        result.contains(c)
                    };
                    json!({"criterion": c, "pass": pass})
                })
                .collect();
            let all_pass = checks.iter().all(|c| c["pass"] == json!(true));
            Ok(json!({"verdict": {"pass": all_pass, "checks": checks}}))
        },
    ));

    v
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub(crate) fn base64_encode(data: &[u8]) -> String {
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        out.push(B64[(b[0] >> 2) as usize] as char);
        out.push(B64[(((b[0] & 3) << 4) | (b[1] >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 {
            B64[(((b[1] & 15) << 2) | (b[2] >> 6)) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 { B64[(b[2] & 63) as usize] as char } else { '=' });
    }
    out
}

pub(crate) fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let clean: Vec<u8> = text.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if clean.len() % 4 != 0 {
        return None;
    }
    let val = |b: u8| -> Option<u32> {
        match b {
            b'A'..=b'Z' => Some((b - b'A') as u32),
            b'a'..=b'z' => Some((b - b'a' + 26) as u32),
            b'0'..=b'9' => Some((b - b'0' + 52) as u32),
            b'+' => Some(62),
            b'/' => Some(63),
            b'=' => Some(0),
            _ => None,
        }
    };
    let mut out = Vec::new();
    for chunk in clean.chunks(4) {
        let n = (val(chunk[0])? << 18)
            | (val(chunk[1])? << 12)
            | (val(chunk[2])? << 6)
            | val(chunk[3])?;
        out.push((n >> 16) as u8);
        if chunk[2] != b'=' {
            out.push((n >> 8) as u8);
        }
        if chunk[3] != b'=' {
            out.push(n as u8);
        }
    }
    Some(out)
}

// Keep the SkillFn alias referenced for future native registrations.
#[allow(dead_code)]
fn _assert_skill_fn(_: SkillFn) {}
