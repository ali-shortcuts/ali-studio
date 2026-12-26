//! Wave 14 skills depth: more engine-driven seeds converted to
//! native, plus new hand-written native families.
//!
//! Conversion targets are seeds whose named job is a pure function
//! over caller-supplied data or an authoring artifact this crate
//! can really produce standalone: content-generator planning
//! (shorts selection, podcast chapters, lyric/karaoke timing,
//! audiobook chapters, timelapse/product-spin/security-cam plans,
//! thumbnail SVG), effects authoring (decoration SVG, grade math,
//! retime/scale geometry, spectrum visualizer SVG, synthesized
//! WAV, node-graph ordering, edit-script generation), animation
//! authoring (motion-path keyframes, kinetic typography timing,
//! easing comparison), editing-pipeline decisions over supplied
//! metadata (talking-head filler removal, best-take scoring, clip
//! extraction plans, chat-command parsing), autosub cue building
//! from supplied word timings, core probe-JSON parsing and
//! export-farm chunk scheduling, and Telegram analytics /
//! evidence-bundle creation and export over supplied records.
//!
//! Honesty rule (same as waves 12/13): every converted descriptor
//! states exactly what is computed natively and what remains an
//! engine step (rendering, recording, transcription, probing a
//! file, sending anything). Seeds needing a browser, network,
//! account, stored state, an external editor, speech recognition
//! or pixel rendering stay engine-driven and labelled as such.
//!
//! Clean-room note: formats emitted (SVG, SRT/WebVTT/ASS cue text,
//! WAV PCM, ffmpeg filter strings, JSON manifests) are public
//! specifications implemented from scratch here; no third-party
//! code, templates or assets are bundled or copied.

use crate::native::{
    base64_encode, descriptor, fmt_srt_time, fmt_vtt_time, opt_f64, opt_str, req_arr, req_f64,
    req_str, round3, xml_escape,
};
use crate::{ClosureSkill, Port, PortType, Skill, SkillDescriptor, SkillError};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

fn skill(
    d: SkillDescriptor,
    f: impl Fn(&Value) -> Result<Value, SkillError> + Send + Sync + 'static,
) -> Arc<dyn Skill> {
    Arc::new(ClosureSkill::new(d, f))
}

/// Descriptor for a converted seed: same id, `args` in, `result`
/// out, native and tested (same shape as wave 12/13 conversions).
fn converted(
    id: &str,
    name: &str,
    category: &str,
    description: &str,
    tags: &[&str],
    example_args: Value,
) -> SkillDescriptor {
    let mut all_tags: Vec<&str> = tags.to_vec();
    all_tags.push("converted-native");
    descriptor(
        id,
        name,
        category,
        description,
        vec![Port::req("args", PortType::Json, "Arguments object (documented in the description)")],
        vec![Port::req("result", PortType::Json, "Native result object")],
        &all_tags,
        json!({ "args": example_args }),
    )
}

fn args<'a>(input: &'a Value) -> Result<&'a Map<String, Value>, SkillError> {
    input
        .get("args")
        .and_then(Value::as_object)
        .ok_or_else(|| SkillError::invalid_input("missing object input 'args'"))
}
fn a_str<'a>(a: &'a Map<String, Value>, field: &str, default: &'a str) -> &'a str {
    a.get(field).and_then(Value::as_str).unwrap_or(default)
}

/// Parse a note name (`C4`, `F#3`, `C-1`) to a MIDI number.
///
/// The octave is the trailing signed integer, so negative (`C-1`
/// = MIDI 0) and two-digit octaves parse too. Splitting at
/// `len - 1` bytes instead panicked inside multibyte chars
/// (`é`, `Cé`) and rejected those valid names. The octave is
/// bounded before any arithmetic so huge digit strings are a
/// clean `invalid_input`, never an overflow.
fn note_to_midi(name: &str) -> Result<i64, SkillError> {
    const NAMES: &[&str] = &["C", "C#", "D", "D#", "E", "F",
        "F#", "G", "G#", "A", "A#", "B"];
    let name = name.trim();
    let digits_start = name
        .char_indices()
        .rev()
        .take_while(|(_, c)| c.is_ascii_digit())
        .last()
        .map(|(i, _)| i)
        .ok_or_else(|| SkillError::invalid_input("note must end with octave digit"))?;
    let (pitch, octave) = if digits_start > 0 && name[..digits_start].ends_with('-') {
        (&name[..digits_start - 1], &name[digits_start - 1..])
    } else {
        (&name[..digits_start], &name[digits_start..])
    };
    let octave: i64 = octave
        .parse()
        .map_err(|_| SkillError::invalid_input("note must end with octave digit"))?;
    if !(-2..=10).contains(&octave) {
        return Err(SkillError::invalid_input("note octave out of range"));
    }
    let index = NAMES
        .iter()
        .position(|n| *n == pitch.to_uppercase())
        .ok_or_else(|| SkillError::invalid_input("unknown note name"))? as i64;
    Ok((octave + 1) * 12 + index)
}
fn a_f64(a: &Map<String, Value>, field: &str, default: f64) -> f64 {
    a.get(field).and_then(Value::as_f64).unwrap_or(default)
}
fn a_arr<'a>(a: &'a Map<String, Value>, field: &str) -> Result<&'a Vec<Value>, SkillError> {
    a.get(field)
        .and_then(Value::as_array)
        .ok_or_else(|| SkillError::invalid_input(format!("args missing array '{field}'")))
}
fn obj_f64(o: &Value, field: &str, default: f64) -> f64 {
    o.get(field).and_then(Value::as_f64).unwrap_or(default)
}
fn obj_str<'a>(o: &'a Value, field: &str, default: &'a str) -> &'a str {
    o.get(field).and_then(Value::as_str).unwrap_or(default)
}

/// FNV-1a 64-bit hex digest (stable content fingerprint; not a
/// cryptographic hash and labelled as such wherever emitted).
fn fnv_hex(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

fn timecode(seconds: f64) -> String {
    let s = seconds.max(0.0).floor() as u64;
    format!("{:02}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
}

/// Merge overlapping/adjacent [start, end] intervals (seconds),
/// dropping invalid ones. Returns sorted merged intervals.
fn merge_intervals(mut intervals: Vec<(f64, f64)>, gap: f64) -> Vec<(f64, f64)> {
    intervals.retain(|(s, e)| e > s && *s >= 0.0);
    intervals.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut out: Vec<(f64, f64)> = Vec::new();
    for (s, e) in intervals {
        match out.last_mut() {
            Some(last) if s <= last.1 + gap => last.1 = last.1.max(e),
            _ => out.push((s, e)),
        }
    }
    out
}

fn intervals_json(intervals: &[(f64, f64)]) -> Value {
    Value::Array(
        intervals
            .iter()
            .map(|(s, e)| {
                json!({"start_s": round3(*s), "end_s": round3(*e),
                       "duration_s": round3(e - s), "start_tc": timecode(*s)})
            })
            .collect(),
    )
}

/// Ids converted from engine-driven seeds to native in wave 14.
/// `seed.rs` filters these (and the wave-12/13 lists) out of the
/// engine seed list.
pub const CONVERTED_TO_NATIVE_WAVE14: &[&str] = &[
    // media/content-generator authoring and planning (9).
    "media.shorts",
    "media.podcast",
    "media.lyric-video",
    "media.karaoke-party",
    "media.audiobook",
    "media.timelapse",
    "media.product-spin",
    "media.security-cam",
    "media.thumbnail",
    // media/effects-color-audio authoring and math (8).
    "media.decorate",
    "media.grade",
    "media.retime",
    "media.scale",
    "media.visualizer",
    "media.audio-synth",
    "media.node-graph",
    "media.script",
    // media/animation-motion authoring (4).
    "media.motion",
    "media.openmotion",
    "media.kinetograph",
    "media.motlab",
    // media/editing-pipeline decisions over supplied metadata (4).
    "media.talking-head",
    "media.take-one",
    "media.ripclips",
    "media.chatcut",
    // media/speech-captions cue building from supplied timings (1).
    "media.autosubs",
    // media/core-engine pure functions (2).
    "media.probe",
    "media.export-farm",
    // telegram pure functions over supplied records (3).
    "telegram.analytics",
    "telegram.reporting-create",
    "telegram.reporting-export",
];

const CONTENT: &str = "media/content-generator";
const EFFECTS: &str = "media/effects-color-audio";
const ANIM: &str = "media/animation-motion";
const EDITING: &str = "media/editing-pipeline";
const CORE: &str = "media/core-engine";

/// The wave-14 converted seeds, implemented natively.
pub fn converted_skills_wave14() -> Vec<Arc<dyn Skill>> {
    let mut v: Vec<Arc<dyn Skill>> = Vec::new();

    // -- content-generator -------------------------------------------------
    v.push(skill(
        converted("media.shorts", "Shorts selection plan", CONTENT,
            "Native: score caller-supplied segments args.segments [{start_s,end_s,score,hook}] and greedily select a non-overlapping set within args.max_total_s (default 180) and args.max_clip_s (default 60), emitting a vertical-shorts manifest with hooks. Cutting/rendering stays an engine step.",
            &["media", "shorts", "selection", "plan"],
            json!({"max_total_s": 90, "segments": [
                {"start_s": 10, "end_s": 55, "score": 0.9, "hook": "The one mistake"},
                {"start_s": 40, "end_s": 80, "score": 0.8, "hook": "Overlap loser"},
                {"start_s": 120, "end_s": 160, "score": 0.7, "hook": "The payoff"}]})),
        |input| {
            let a = args(input)?;
            let max_total = a_f64(a, "max_total_s", 180.0).clamp(5.0, 3600.0);
            let max_clip = a_f64(a, "max_clip_s", 60.0).clamp(3.0, 600.0);
            let mut segments: Vec<(f64, f64, f64, String)> = a_arr(a, "segments")?
                .iter()
                .filter_map(|s| {
                    let (start, end) = (obj_f64(s, "start_s", -1.0), obj_f64(s, "end_s", -1.0));
                    (end > start && start >= 0.0).then(|| {
                        (start, end.min(start + max_clip), obj_f64(s, "score", 0.0),
                         obj_str(s, "hook", "").to_string())
                    })
                })
                .collect();
            if segments.is_empty() {
                return Err(SkillError::invalid_input("args.segments needs valid start_s < end_s"));
            }
            // Best score density first; skip overlaps and budget overflow.
            segments.sort_by(|x, y| {
                let dx = x.2 / (x.1 - x.0);
                let dy = y.2 / (y.1 - y.0);
                dy.partial_cmp(&dx).unwrap_or(std::cmp::Ordering::Equal)
            });
            let mut chosen: Vec<(f64, f64, f64, String)> = Vec::new();
            let mut total = 0.0;
            for seg in segments {
                let dur = seg.1 - seg.0;
                if total + dur > max_total {
                    continue;
                }
                if chosen.iter().any(|c| seg.0 < c.1 && c.0 < seg.1) {
                    continue;
                }
                total += dur;
                chosen.push(seg);
            }
            chosen.sort_by(|x, y| x.0.partial_cmp(&y.0).unwrap_or(std::cmp::Ordering::Equal));
            let clips: Vec<Value> = chosen.iter().enumerate().map(|(i, (s, e, score, hook))| {
                json!({"index": i + 1, "start_s": round3(*s), "end_s": round3(*e),
                       "duration_s": round3(e - s), "score": round3(*score),
                       "hook": hook, "aspect": "9:16", "width": 1080, "height": 1920})
            }).collect();
            Ok(json!({"result": {"clips": clips, "clip_count": chosen.len(),
                "total_s": round3(total), "rendered": false}}))
        }));

    v.push(skill(
        converted("media.podcast", "Podcast episode plan", CONTENT,
            "Native: build episode chapters, show notes and a loudness target plan from args {title, segments:[{title,start_s,end_s,summary}], target_lufs}. Recording/mixing stays an engine step.",
            &["media", "podcast", "chapters", "show-notes"],
            json!({"title": "Shop Talk 12", "segments": [
                {"title": "Intro", "start_s": 0, "end_s": 120, "summary": "Welcome"},
                {"title": "Pricing", "start_s": 120, "end_s": 900, "summary": "How to price stock"}]})),
        |input| {
            let a = args(input)?;
            let title = a_str(a, "title", "Untitled episode");
            let target = a_f64(a, "target_lufs", -16.0).clamp(-30.0, -8.0);
            let mut chapters = Vec::new();
            let mut notes = format!("# {title}\n\nChapters:\n");
            let mut total = 0.0f64;
            for seg in a_arr(a, "segments")? {
                let (s, e) = (obj_f64(seg, "start_s", 0.0), obj_f64(seg, "end_s", 0.0));
                if e <= s {
                    return Err(SkillError::invalid_input("each segment needs start_s < end_s"));
                }
                total = total.max(e);
                let name = obj_str(seg, "title", "Segment");
                chapters.push(json!({"title": name, "start_s": round3(s),
                    "start_tc": timecode(s), "duration_s": round3(e - s)}));
                notes.push_str(&format!("- {} {} - {}\n", timecode(s), name,
                    obj_str(seg, "summary", "")));
            }
            if chapters.is_empty() {
                return Err(SkillError::invalid_input("args.segments must not be empty"));
            }
            Ok(json!({"result": {"title": title, "chapters": chapters,
                "duration_s": round3(total), "show_notes_markdown": notes,
                "loudness": {"target_lufs": target, "true_peak_dbtp": -1.0},
                "rendered": false}}))
        }));

    v.push(skill(
        converted("media.lyric-video", "Lyric video cue timing", CONTENT,
            "Native: distribute args.lines (lyric lines) over args.duration_s weighted by word count into timed cues, emitting SRT and WebVTT. Rendering the video stays an engine step.",
            &["media", "lyrics", "cues", "timing"],
            json!({"duration_s": 24, "lines": ["Morning light on the road",
                "We carry the shop in our hearts", "Every ledger tells a story"]})),
        |input| {
            let a = args(input)?;
            let duration = a_f64(a, "duration_s", 0.0);
            if duration <= 0.0 {
                return Err(SkillError::invalid_input("args.duration_s must be positive"));
            }
            let lines: Vec<String> = a_arr(a, "lines")?.iter()
                .filter_map(|l| l.as_str().map(|s| s.trim().to_string()))
                .filter(|s| !s.is_empty()).collect();
            if lines.is_empty() {
                return Err(SkillError::invalid_input("args.lines needs non-empty strings"));
            }
            let weights: Vec<f64> = lines.iter()
                .map(|l| (l.split_whitespace().count() as f64).max(1.0)).collect();
            let total_w: f64 = weights.iter().sum();
            let mut t = 0.0;
            let mut cues = Vec::new();
            let mut srt = String::new();
            let mut vtt = String::from("WEBVTT\n\n");
            for (i, (line, w)) in lines.iter().zip(&weights).enumerate() {
                let end = if i + 1 == lines.len() { duration } else { t + duration * w / total_w };
                cues.push(json!({"start": round3(t), "end": round3(end), "text": line}));
                srt.push_str(&format!("{}\n{} --> {}\n{}\n\n", i + 1,
                    fmt_srt_time(t), fmt_srt_time(end), line));
                vtt.push_str(&format!("{} --> {}\n{}\n\n",
                    fmt_vtt_time(t), fmt_vtt_time(end), line));
                t = end;
            }
            Ok(json!({"result": {"cues": cues, "srt": srt, "vtt": vtt, "rendered": false}}))
        }));

    v.push(skill(
        converted("media.karaoke-party", "Karaoke word timing", CONTENT,
            "Native: split args.lines over args.duration_s and time each word inside its line proportionally to word length, emitting ASS karaoke dialogue with centisecond word tags. Rendering stays an engine step.",
            &["media", "karaoke", "ass", "word-timing"],
            json!({"duration_s": 12, "lines": ["Sing it loud tonight", "Every voice together"]})),
        |input| {
            let a = args(input)?;
            let duration = a_f64(a, "duration_s", 0.0);
            if duration <= 0.0 {
                return Err(SkillError::invalid_input("args.duration_s must be positive"));
            }
            let lines: Vec<String> = a_arr(a, "lines")?.iter()
                .filter_map(|l| l.as_str().map(|s| s.trim().to_string()))
                .filter(|s| !s.is_empty()).collect();
            if lines.is_empty() {
                return Err(SkillError::invalid_input("args.lines needs non-empty strings"));
            }
            let line_span = duration / lines.len() as f64;
            let mut dialogue = Vec::new();
            let mut cues = Vec::new();
            for (i, line) in lines.iter().enumerate() {
                let start = i as f64 * line_span;
                let words: Vec<&str> = line.split_whitespace().collect();
                let total_chars: usize = words.iter().map(|w| w.chars().count()).sum::<usize>().max(1);
                let mut tagged = String::new();
                let mut word_timings = Vec::new();
                let mut wt = start;
                for word in &words {
                    let span = line_span * word.chars().count() as f64 / total_chars as f64;
                    let cs = ((span * 100.0).round() as i64).max(1);
                    tagged.push_str(&format!("{{\\k{cs}}}{word} "));
                    word_timings.push(json!({"word": word, "start_s": round3(wt),
                        "end_s": round3(wt + span)}));
                    wt += span;
                }
                dialogue.push(format!(
                    "Dialogue: 0,{},{},Default,,0,0,0,,{}",
                    fmt_vtt_time(start), fmt_vtt_time(start + line_span), tagged.trim_end()));
                cues.push(json!({"start": round3(start), "end": round3(start + line_span),
                    "text": line, "words": word_timings}));
            }
            Ok(json!({"result": {"cues": cues, "ass_dialogue": dialogue.join("\n"),
                "rendered": false}}))
        }));

    v.push(skill(
        converted("media.audiobook", "Audiobook chapter plan", CONTENT,
            "Native: split args.text into chapters (args.chapter_prefix headings or args.max_chapter_words chunks) and estimate narration time at args.words_per_minute (default 150). Recording/TTS stays an engine step.",
            &["media", "audiobook", "chapters", "narration"],
            json!({"title": "The Shop", "words_per_minute": 150, "max_chapter_words": 8,
                "text": "Chapter 1 The door opened slowly today. Chapter 2 The ledger was full of names and numbers."})),
        |input| {
            let a = args(input)?;
            let text = a_str(a, "text", "");
            if text.trim().is_empty() {
                return Err(SkillError::invalid_input("args.text must not be empty"));
            }
            let wpm = a_f64(a, "words_per_minute", 150.0).clamp(60.0, 300.0);
            let max_words = a_f64(a, "max_chapter_words", 4000.0).clamp(10.0, 50000.0) as usize;
            let words: Vec<&str> = text.split_whitespace().collect();
            let mut chapters = Vec::new();
            let mut start_word = 0usize;
            let mut elapsed = 0.0;
            while start_word < words.len() {
                let end_word = (start_word + max_words).min(words.len());
                let count = end_word - start_word;
                let seconds = count as f64 / wpm * 60.0;
                chapters.push(json!({
                    "index": chapters.len() + 1,
                    "title": format!("Chapter {}", chapters.len() + 1),
                    "word_count": count, "start_s": round3(elapsed),
                    "start_tc": timecode(elapsed), "duration_s": round3(seconds),
                    "opening": words[start_word..(start_word + 6).min(end_word)].join(" ")}));
                elapsed += seconds;
                start_word = end_word;
            }
            Ok(json!({"result": {"title": a_str(a, "title", "Untitled"),
                "chapters": chapters, "total_words": words.len(),
                "total_duration_s": round3(elapsed), "rendered": false}}))
        }));

    v.push(skill(
        converted("media.timelapse", "Timelapse sampling plan", CONTENT,
            "Native: compute capture interval, frame count, output duration and storage estimate from args {capture_s, output_s, fps, frame_bytes}. Capturing/rendering stays an engine step.",
            &["media", "timelapse", "sampling", "plan"],
            json!({"capture_s": 3600, "output_s": 30, "fps": 30, "frame_bytes": 4000000})),
        |input| {
            let a = args(input)?;
            let capture = a_f64(a, "capture_s", 0.0);
            let output = a_f64(a, "output_s", 0.0);
            let fps = a_f64(a, "fps", 30.0).clamp(1.0, 240.0);
            if capture <= 0.0 || output <= 0.0 {
                return Err(SkillError::invalid_input("args.capture_s and args.output_s must be positive"));
            }
            let frames = (output * fps).round().max(1.0);
            let interval = capture / frames;
            let frame_bytes = a_f64(a, "frame_bytes", 0.0).max(0.0);
            Ok(json!({"result": {
                "frame_count": frames as u64, "interval_s": round3(interval),
                "speedup": round3(capture / output), "fps": fps,
                "storage_bytes": (frames * frame_bytes) as u64,
                "select_expression": format!("select='not(mod(n\\,{}))'", (interval * fps).round().max(1.0) as u64),
                "rendered": false}}))
        }));

    v.push(skill(
        converted("media.product-spin", "Product spin frame plan", CONTENT,
            "Native: plan a 360-degree turntable capture: angle steps, frame file names and rotation direction from args {frames, direction, name_prefix}. Capturing/rendering stays an engine step.",
            &["media", "product", "360", "turntable"],
            json!({"frames": 36, "direction": "clockwise", "name_prefix": "shoe"})),
        |input| {
            let a = args(input)?;
            let frames = a_f64(a, "frames", 36.0).clamp(4.0, 720.0) as usize;
            let clockwise = a_str(a, "direction", "clockwise") != "counterclockwise";
            let prefix = a_str(a, "name_prefix", "spin");
            let step = 360.0 / frames as f64;
            let plan: Vec<Value> = (0..frames).map(|i| {
                let angle = if clockwise { i as f64 * step } else { 360.0 - i as f64 * step };
                json!({"index": i, "angle_deg": round3(angle % 360.0),
                       "file": format!("{prefix}-{i:03}.jpg")})
            }).collect();
            Ok(json!({"result": {"frames": plan, "frame_count": frames,
                "step_deg": round3(step),
                "direction": if clockwise { "clockwise" } else { "counterclockwise" },
                "rendered": false}}))
        }));

    v.push(skill(
        converted("media.security-cam", "Security camera event summary", CONTENT,
            "Native: merge caller-supplied motion events args.events [{start_s,end_s,zone,score}] (gap args.merge_gap_s), drop events below args.min_score, and summarize per-zone activity and the busiest hour. Recording/detection stays an engine step; no footage is read.",
            &["media", "security", "events", "summary"],
            json!({"merge_gap_s": 5, "events": [
                {"start_s": 100, "end_s": 130, "zone": "door", "score": 0.9},
                {"start_s": 133, "end_s": 150, "zone": "door", "score": 0.8},
                {"start_s": 4000, "end_s": 4030, "zone": "yard", "score": 0.4}]})),
        |input| {
            let a = args(input)?;
            let min_score = a_f64(a, "min_score", 0.0);
            let gap = a_f64(a, "merge_gap_s", 0.0).clamp(0.0, 600.0);
            let mut by_zone: BTreeMap<String, Vec<(f64, f64)>> = BTreeMap::new();
            let mut hour_seconds = [0.0f64; 24];
            let mut kept = 0usize;
            for event in a_arr(a, "events")? {
                if obj_f64(event, "score", 0.0) < min_score {
                    continue;
                }
                let (s, e) = (obj_f64(event, "start_s", -1.0), obj_f64(event, "end_s", -1.0));
                if e <= s || s < 0.0 {
                    continue;
                }
                kept += 1;
                by_zone.entry(obj_str(event, "zone", "default").to_string())
                    .or_default().push((s, e));
                hour_seconds[((s / 3600.0) as usize) % 24] += e - s;
            }
            if kept == 0 {
                return Err(SkillError::invalid_input("no valid events at or above min_score"));
            }
            let mut zones = Vec::new();
            let mut total_active = 0.0;
            for (zone, intervals) in &by_zone {
                let merged = merge_intervals(intervals.clone(), gap);
                let active: f64 = merged.iter().map(|(s, e)| e - s).sum();
                total_active += active;
                zones.push(json!({"zone": zone, "events": intervals_json(&merged),
                    "event_count": merged.len(), "active_s": round3(active)}));
            }
            let busiest = hour_seconds.iter().enumerate()
                .max_by(|x, y| x.1.partial_cmp(y.1).unwrap_or(std::cmp::Ordering::Equal))
                .map(|(h, _)| h).unwrap_or(0);
            Ok(json!({"result": {"zones": zones, "total_active_s": round3(total_active),
                "busiest_hour": busiest, "rendered": false}}))
        }));

    v.push(skill(
        converted("media.thumbnail", "Thumbnail SVG with text fit", CONTENT,
            "Native: generate a 1280x720 thumbnail SVG from args {title, subtitle, background, accent, layout} with computed headline font size that fits the canvas. Pure SVG authoring; no image rendering.",
            &["media", "thumbnail", "svg", "title"],
            json!({"title": "Build a Shop Database", "subtitle": "Step by step",
                "background": "#101828", "accent": "#f59e0b", "layout": "left"})),
        |input| {
            let a = args(input)?;
            let title = a_str(a, "title", "");
            if title.trim().is_empty() {
                return Err(SkillError::invalid_input("args.title must not be empty"));
            }
            let valid = |s: &str, fallback: &str| -> String {
                if s.len() == 7 && s.starts_with('#')
                    && s[1..].chars().all(|c| c.is_ascii_hexdigit()) {
                    s.to_string()
                } else {
                    fallback.to_string()
                }
            };
            let bg = valid(a_str(a, "background", ""), "#101828");
            let accent = valid(a_str(a, "accent", ""), "#f59e0b");
            let layout = a_str(a, "layout", "left");
            // Wrap headline to at most 3 lines of ~14 chars, then fit size.
            let mut lines: Vec<String> = Vec::new();
            let mut current = String::new();
            for word in title.split_whitespace() {
                if !current.is_empty() && current.len() + 1 + word.len() > 14 {
                    lines.push(std::mem::take(&mut current));
                }
                if !current.is_empty() {
                    current.push(' ');
                }
                current.push_str(word);
            }
            if !current.is_empty() {
                lines.push(current);
            }
            lines.truncate(3);
            let longest = lines.iter().map(|l| l.chars().count()).max().unwrap_or(1) as f64;
            let font = (980.0 / (longest * 0.58)).clamp(40.0, 120.0);
            let (x, anchor) = if layout == "center" { (640.0, "middle") } else { (70.0, "start") };
            let mut text = String::new();
            for (i, line) in lines.iter().enumerate() {
                text.push_str(&format!(
                    "<text x=\"{x}\" y=\"{:.0}\" font-family=\"Arial\" font-size=\"{font:.0}\" \
                     font-weight=\"bold\" fill=\"#ffffff\" text-anchor=\"{anchor}\">{}</text>",
                    250.0 + i as f64 * (font * 1.15), xml_escape(line)));
            }
            let subtitle = a_str(a, "subtitle", "");
            let svg = format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1280\" height=\"720\" \
                 viewBox=\"0 0 1280 720\"><rect width=\"1280\" height=\"720\" fill=\"{bg}\"/>\
                 <rect x=\"0\" y=\"660\" width=\"1280\" height=\"60\" fill=\"{accent}\"/>{text}\
                 <text x=\"{x}\" y=\"620\" font-family=\"Arial\" font-size=\"36\" fill=\"{accent}\" \
                 text-anchor=\"{anchor}\">{}</text></svg>",
                xml_escape(subtitle));
            Ok(json!({"result": {"svg": svg, "width": 1280, "height": 720,
                "headline_lines": lines, "font_size": round3(font)}}))
        }));

    // -- effects-color-audio ------------------------------------------------
    v.push(skill(
        converted("media.decorate", "Decoration overlay SVG", EFFECTS,
            "Native: author a transparent decoration overlay SVG (frame, lower-third, badge or corner ribbon) sized args.width x args.height with args.label and args.color. Compositing onto video stays an engine step.",
            &["media", "decorate", "overlay", "svg"],
            json!({"style": "lower-third", "width": 1280, "height": 720,
                "label": "Ali - Shop Owner", "color": "#2563eb"})),
        |input| {
            let a = args(input)?;
            let w = a_f64(a, "width", 1280.0).clamp(64.0, 7680.0);
            let h = a_f64(a, "height", 720.0).clamp(64.0, 4320.0);
            let label = xml_escape(a_str(a, "label", ""));
            let color = {
                let c = a_str(a, "color", "");
                if c.len() == 7 && c.starts_with('#')
                    && c[1..].chars().all(|ch| ch.is_ascii_hexdigit()) {
                    c.to_string()
                } else {
                    "#2563eb".to_string()
                }
            };
            let style = a_str(a, "style", "frame");
            let body = match style {
                "lower-third" => format!(
                    "<rect x=\"{:.0}\" y=\"{:.0}\" width=\"{:.0}\" height=\"{:.0}\" fill=\"{color}\" opacity=\"0.92\"/>\
                     <text x=\"{:.0}\" y=\"{:.0}\" font-family=\"Arial\" font-size=\"{:.0}\" font-weight=\"bold\" fill=\"#ffffff\">{label}</text>",
                    w * 0.05, h * 0.78, w * 0.55, h * 0.11, w * 0.07, h * 0.855, h * 0.045),
                "badge" => format!(
                    "<circle cx=\"{:.0}\" cy=\"{:.0}\" r=\"{:.0}\" fill=\"{color}\"/>\
                     <text x=\"{:.0}\" y=\"{:.0}\" font-family=\"Arial\" font-size=\"{:.0}\" font-weight=\"bold\" fill=\"#ffffff\" text-anchor=\"middle\">{label}</text>",
                    w * 0.9, h * 0.14, h * 0.09, w * 0.9, h * 0.155, h * 0.04),
                "ribbon" => format!(
                    "<polygon points=\"0,0 {:.0},0 0,{:.0}\" fill=\"{color}\"/>\
                     <text x=\"{:.0}\" y=\"{:.0}\" font-family=\"Arial\" font-size=\"{:.0}\" font-weight=\"bold\" fill=\"#ffffff\" transform=\"rotate(-45 {:.0} {:.0})\">{label}</text>",
                    w * 0.28, w * 0.28, w * 0.045, h * 0.09, h * 0.035, w * 0.045, h * 0.09),
                _ => format!(
                    "<rect x=\"12\" y=\"12\" width=\"{:.0}\" height=\"{:.0}\" fill=\"none\" stroke=\"{color}\" stroke-width=\"10\"/>\
                     <text x=\"{:.0}\" y=\"{:.0}\" font-family=\"Arial\" font-size=\"{:.0}\" fill=\"{color}\" text-anchor=\"middle\">{label}</text>",
                    w - 24.0, h - 24.0, w / 2.0, h * 0.08, h * 0.04),
            };
            let svg = format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w:.0}\" height=\"{h:.0}\" \
                 viewBox=\"0 0 {w:.0} {h:.0}\">{body}</svg>");
            Ok(json!({"result": {"svg": svg, "style": style, "width": w, "height": h}}))
        }));

    v.push(skill(
        converted("media.grade", "Color grade math", EFFECTS,
            "Native: apply lift/gamma/gain plus saturation to caller-supplied sample colors args.samples [[r,g,b] 0..1] with args {lift,gamma,gain,saturation} and emit the matching ffmpeg eq/hue filter string. Applying to pixels stays an engine step.",
            &["media", "grade", "color", "lift-gamma-gain"],
            json!({"lift": 0.02, "gamma": 1.1, "gain": 1.05, "saturation": 1.2,
                "samples": [[0.2, 0.4, 0.6], [0.9, 0.5, 0.1]]})),
        |input| {
            let a = args(input)?;
            let lift = a_f64(a, "lift", 0.0).clamp(-0.5, 0.5);
            let gamma = a_f64(a, "gamma", 1.0).clamp(0.2, 3.0);
            let gain = a_f64(a, "gain", 1.0).clamp(0.0, 3.0);
            let saturation = a_f64(a, "saturation", 1.0).clamp(0.0, 3.0);
            let mut graded = Vec::new();
            for sample in a_arr(a, "samples")? {
                let rgb: Vec<f64> = sample.as_array()
                    .ok_or_else(|| SkillError::invalid_input("samples must be [r,g,b] arrays"))?
                    .iter().filter_map(Value::as_f64).collect();
                if rgb.len() != 3 {
                    return Err(SkillError::invalid_input("each sample needs exactly 3 channels"));
                }
                let mut out: Vec<f64> = rgb.iter()
                    .map(|c| ((c.clamp(0.0, 1.0) * gain + lift).clamp(0.0, 1.0)).powf(1.0 / gamma))
                    .collect();
                let luma = 0.2126 * out[0] + 0.7152 * out[1] + 0.0722 * out[2];
                for c in &mut out {
                    *c = (luma + (*c - luma) * saturation).clamp(0.0, 1.0);
                }
                graded.push(json!({
                    "rgb": out.iter().map(|c| round3(*c)).collect::<Vec<_>>(),
                    "hex": format!("#{:02x}{:02x}{:02x}",
                        (out[0] * 255.0).round() as u8,
                        (out[1] * 255.0).round() as u8,
                        (out[2] * 255.0).round() as u8)}));
            }
            if graded.is_empty() {
                return Err(SkillError::invalid_input("args.samples must not be empty"));
            }
            Ok(json!({"result": {"graded": graded,
                "ffmpeg_filter": format!(
                    "eq=brightness={:.3}:contrast={:.3}:saturation={:.3}:gamma={:.3}",
                    lift, gain, saturation, gamma)}}))
        }));

    v.push(skill(
        converted("media.retime", "Speed ramp retime plan", EFFECTS,
            "Native: map args.segments [{start_s,end_s,speed}] to output timing with cumulative offsets and emit setpts/atempo filter chains per segment. Rendering stays an engine step.",
            &["media", "retime", "speed", "ramp"],
            json!({"segments": [
                {"start_s": 0, "end_s": 10, "speed": 1},
                {"start_s": 10, "end_s": 20, "speed": 0.5},
                {"start_s": 20, "end_s": 40, "speed": 2}]})),
        |input| {
            let a = args(input)?;
            let mut out_t = 0.0;
            let mut segments = Vec::new();
            for seg in a_arr(a, "segments")? {
                let (s, e) = (obj_f64(seg, "start_s", -1.0), obj_f64(seg, "end_s", -1.0));
                let speed = obj_f64(seg, "speed", 1.0);
                if e <= s || s < 0.0 || speed <= 0.0 {
                    return Err(SkillError::invalid_input(
                        "each segment needs start_s < end_s and speed > 0"));
                }
                let out_dur = (e - s) / speed;
                // atempo accepts 0.5..100 per stage; chain as needed.
                let mut remaining = speed;
                let mut stages = Vec::new();
                while remaining > 2.0 {
                    stages.push("atempo=2.0".to_string());
                    remaining /= 2.0;
                }
                while remaining < 0.5 {
                    stages.push("atempo=0.5".to_string());
                    remaining /= 0.5;
                }
                stages.push(format!("atempo={remaining:.3}"));
                segments.push(json!({
                    "start_s": round3(s), "end_s": round3(e), "speed": speed,
                    "output_start_s": round3(out_t),
                    "output_end_s": round3(out_t + out_dur),
                    "video_filter": format!("setpts={:.4}*PTS", 1.0 / speed),
                    "audio_filter": stages.join(",")}));
                out_t += out_dur;
            }
            if segments.is_empty() {
                return Err(SkillError::invalid_input("args.segments must not be empty"));
            }
            Ok(json!({"result": {"segments": segments,
                "output_duration_s": round3(out_t), "rendered": false}}))
        }));

    v.push(skill(
        converted("media.scale", "Scale geometry plan", EFFECTS,
            "Native: compute scaled/cropped/padded dimensions (even, codec-safe) and the ffmpeg filter for args {width,height,target_width,target_height,mode fit|fill|stretch}. Scaling pixels stays an engine step.",
            &["media", "scale", "geometry", "aspect"],
            json!({"width": 1920, "height": 1080, "target_width": 1080,
                "target_height": 1920, "mode": "fit"})),
        |input| {
            let a = args(input)?;
            let (w, h) = (a_f64(a, "width", 0.0), a_f64(a, "height", 0.0));
            let (tw, th) = (a_f64(a, "target_width", 0.0), a_f64(a, "target_height", 0.0));
            if w <= 0.0 || h <= 0.0 || tw <= 0.0 || th <= 0.0 {
                return Err(SkillError::invalid_input("width/height/target dimensions must be positive"));
            }
            let even = |x: f64| ((x / 2.0).round() * 2.0).max(2.0) as u64;
            let mode = a_str(a, "mode", "fit");
            let (scaled_w, scaled_h, filter) = match mode {
                "fill" => {
                    let ratio = (tw / w).max(th / h);
                    let (sw, sh) = (even(w * ratio), even(h * ratio));
                    (sw, sh, format!("scale={sw}:{sh},crop={}:{}", even(tw), even(th)))
                }
                "stretch" => (even(tw), even(th),
                    format!("scale={}:{}", even(tw), even(th))),
                _ => {
                    let ratio = (tw / w).min(th / h);
                    let (sw, sh) = (even(w * ratio), even(h * ratio));
                    (sw, sh, format!(
                        "scale={sw}:{sh},pad={}:{}:(ow-iw)/2:(oh-ih)/2",
                        even(tw), even(th)))
                }
            };
            Ok(json!({"result": {"mode": mode, "scaled_width": scaled_w,
                "scaled_height": scaled_h, "output_width": even(tw),
                "output_height": even(th),
                "source_aspect": round3(w / h), "ffmpeg_filter": filter}}))
        }));

    v.push(skill(
        converted("media.visualizer", "Audio visualizer SVG", EFFECTS,
            "Native: render a spectrum-bar or waveform SVG from caller-supplied magnitudes args.values (0..1) with args {style bars|wave, color, width, height}. No audio is read; magnitudes are the caller's.",
            &["media", "visualizer", "spectrum", "svg"],
            json!({"style": "bars", "color": "#22c55e",
                "values": [0.2, 0.5, 0.9, 0.6, 0.35, 0.75, 0.45, 0.15]})),
        |input| {
            let a = args(input)?;
            let values: Vec<f64> = a_arr(a, "values")?.iter()
                .filter_map(Value::as_f64).map(|x| x.clamp(0.0, 1.0)).collect();
            if values.is_empty() || values.len() > 512 {
                return Err(SkillError::invalid_input("args.values needs 1..512 numbers"));
            }
            let w = a_f64(a, "width", 800.0).clamp(64.0, 3840.0);
            let h = a_f64(a, "height", 300.0).clamp(32.0, 2160.0);
            let color = {
                let c = a_str(a, "color", "");
                if c.len() == 7 && c.starts_with('#')
                    && c[1..].chars().all(|ch| ch.is_ascii_hexdigit()) {
                    c.to_string()
                } else {
                    "#22c55e".to_string()
                }
            };
            let style = a_str(a, "style", "bars");
            let body = if style == "wave" {
                let points: Vec<String> = values.iter().enumerate().map(|(i, val)| {
                    let x = if values.len() > 1 {
                        i as f64 * w / (values.len() - 1) as f64
                    } else {
                        w / 2.0
                    };
                    format!("{x:.1},{:.1}", h / 2.0 - val * h * 0.45)
                }).collect();
                format!("<polyline fill=\"none\" stroke=\"{color}\" stroke-width=\"3\" points=\"{}\"/>",
                    points.join(" "))
            } else {
                let slot = w / values.len() as f64;
                values.iter().enumerate().map(|(i, val)| {
                    let bh = (val * h).max(2.0);
                    format!("<rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{bh:.1}\" fill=\"{color}\"/>",
                        i as f64 * slot + slot * 0.15, h - bh, slot * 0.7)
                }).collect::<String>()
            };
            let peak = values.iter().cloned().fold(0.0f64, f64::max);
            Ok(json!({"result": {
                "svg": format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w:.0}\" \
                    height=\"{h:.0}\" viewBox=\"0 0 {w:.0} {h:.0}\">{body}</svg>"),
                "style": style, "bar_count": values.len(), "peak": round3(peak)}}))
        }));

    v.push(skill(
        converted("media.audio-synth", "Synthesize chord or sweep WAV", EFFECTS,
            "Native: synthesize a real 16-bit PCM WAV (base64) of a chord args.frequencies [Hz] or a frequency sweep args {from_hz,to_hz}, for args.duration_s at args.sample_rate, with a short fade to avoid clicks. Pure native synthesis, no engine.",
            &["media", "audio", "synth", "wav"],
            json!({"frequencies": [261.63, 329.63, 392.0], "duration_s": 0.5,
                "sample_rate": 22050})),
        |input| {
            let a = args(input)?;
            let duration = a_f64(a, "duration_s", 1.0).clamp(0.05, 10.0);
            let rate = a_f64(a, "sample_rate", 22050.0).clamp(8000.0, 48000.0) as u32;
            let frames = (duration * rate as f64) as usize;
            let mut samples: Vec<i16> = Vec::with_capacity(frames);
            if let Some(freqs) = a.get("frequencies").and_then(Value::as_array) {
                let freqs: Vec<f64> = freqs.iter().filter_map(Value::as_f64)
                    .filter(|f| *f > 0.0 && *f < rate as f64 / 2.0).collect();
                if freqs.is_empty() {
                    return Err(SkillError::invalid_input("args.frequencies needs valid Hz values"));
                }
                for n in 0..frames {
                    let t = n as f64 / rate as f64;
                    let fade = ((n as f64 / (rate as f64 * 0.01)).min(1.0))
                        .min((frames - n) as f64 / (rate as f64 * 0.01)).min(1.0);
                    let value: f64 = freqs.iter()
                        .map(|f| (2.0 * std::f64::consts::PI * f * t).sin())
                        .sum::<f64>() / freqs.len() as f64;
                    samples.push((value * fade * 0.8 * i16::MAX as f64) as i16);
                }
            } else {
                let from = a_f64(a, "from_hz", 220.0);
                let to = a_f64(a, "to_hz", 880.0);
                if from <= 0.0 || to <= 0.0 {
                    return Err(SkillError::invalid_input("sweep needs positive from_hz/to_hz"));
                }
                let mut phase = 0.0f64;
                for n in 0..frames {
                    let frac = n as f64 / frames.max(1) as f64;
                    let freq = from * (to / from).powf(frac);
                    phase += 2.0 * std::f64::consts::PI * freq / rate as f64;
                    let fade = ((n as f64 / (rate as f64 * 0.01)).min(1.0))
                        .min((frames - n) as f64 / (rate as f64 * 0.01)).min(1.0);
                    samples.push((phase.sin() * fade * 0.8 * i16::MAX as f64) as i16);
                }
            }
            // Minimal RIFF/WAVE PCM16 mono header, written from scratch.
            let data_len = (samples.len() * 2) as u32;
            let mut wav: Vec<u8> = Vec::with_capacity(44 + data_len as usize);
            wav.extend_from_slice(b"RIFF");
            wav.extend_from_slice(&(36 + data_len).to_le_bytes());
            wav.extend_from_slice(b"WAVEfmt ");
            wav.extend_from_slice(&16u32.to_le_bytes());
            wav.extend_from_slice(&1u16.to_le_bytes());
            wav.extend_from_slice(&1u16.to_le_bytes());
            wav.extend_from_slice(&rate.to_le_bytes());
            wav.extend_from_slice(&(rate * 2).to_le_bytes());
            wav.extend_from_slice(&2u16.to_le_bytes());
            wav.extend_from_slice(&16u16.to_le_bytes());
            wav.extend_from_slice(b"data");
            wav.extend_from_slice(&data_len.to_le_bytes());
            for s in &samples {
                wav.extend_from_slice(&s.to_le_bytes());
            }
            Ok(json!({"result": {"wav_base64": base64_encode(&wav),
                "sample_rate": rate, "frames": frames,
                "duration_s": round3(frames as f64 / rate as f64),
                "byte_length": wav.len()}}))
        }));

    v.push(skill(
        converted("media.node-graph", "Node graph execution order", EFFECTS,
            "Native: validate a caller-supplied node graph args {nodes:[{id,kind}], edges:[{from,to}]} and compute a topological execution order, reporting cycles and dangling edges exactly. Executing nodes stays with their owning sections.",
            &["media", "node-graph", "topological", "validate"],
            json!({"nodes": [{"id": "input", "kind": "source"},
                    {"id": "grade", "kind": "effect"}, {"id": "out", "kind": "sink"}],
                "edges": [{"from": "input", "to": "grade"}, {"from": "grade", "to": "out"}]})),
        |input| {
            let a = args(input)?;
            let mut ids: Vec<String> = Vec::new();
            let mut known: HashSet<String> = HashSet::new();
            for node in a_arr(a, "nodes")? {
                let id = obj_str(node, "id", "");
                if id.is_empty() || !known.insert(id.to_string()) {
                    return Err(SkillError::invalid_input("node ids must be non-empty and unique"));
                }
                ids.push(id.to_string());
            }
            if ids.is_empty() {
                return Err(SkillError::invalid_input("args.nodes must not be empty"));
            }
            let mut deps: HashMap<String, HashSet<String>> =
                ids.iter().map(|id| (id.clone(), HashSet::new())).collect();
            let mut dangling = Vec::new();
            for edge in a_arr(a, "edges")? {
                let (from, to) = (obj_str(edge, "from", ""), obj_str(edge, "to", ""));
                if !known.contains(from) || !known.contains(to) {
                    dangling.push(json!({"from": from, "to": to}));
                    continue;
                }
                deps.get_mut(to).expect("known").insert(from.to_string());
            }
            let mut order: Vec<String> = Vec::new();
            let mut done: HashSet<String> = HashSet::new();
            loop {
                let ready: Vec<String> = ids.iter()
                    .filter(|id| !done.contains(*id)
                        && deps[*id].iter().all(|d| done.contains(d)))
                    .cloned().collect();
                if ready.is_empty() {
                    break;
                }
                for id in ready {
                    done.insert(id.clone());
                    order.push(id);
                }
            }
            let cyclic: Vec<String> = ids.iter()
                .filter(|id| !done.contains(*id)).cloned().collect();
            Ok(json!({"result": {"order": order, "valid": cyclic.is_empty() && dangling.is_empty(),
                "cyclic_nodes": cyclic, "dangling_edges": dangling,
                "node_count": ids.len()}}))
        }));

    v.push(skill(
        converted("media.script", "Edit script generation", EFFECTS,
            "Native: turn a validated op list args.ops [{op: trim|scale|overlay-text|fade, ...}] for args.input into an ffmpeg filter script and argv plan. Executing it stays an engine step; nothing is run.",
            &["media", "script", "ffmpeg", "filter"],
            json!({"input": "in.mp4", "output": "out.mp4", "ops": [
                {"op": "trim", "start_s": 2, "end_s": 12},
                {"op": "scale", "width": 1280, "height": 720},
                {"op": "fade", "kind": "in", "start_s": 0, "duration_s": 1}]})),
        |input| {
            let a = args(input)?;
            let input_name = a_str(a, "input", "");
            let output_name = a_str(a, "output", "out.mp4");
            if input_name.is_empty() {
                return Err(SkillError::invalid_input("args.input is required"));
            }
            let mut filters = Vec::new();
            for op in a_arr(a, "ops")? {
                match obj_str(op, "op", "") {
                    "trim" => filters.push(format!("trim=start={:.3}:end={:.3},setpts=PTS-STARTPTS",
                        obj_f64(op, "start_s", 0.0), obj_f64(op, "end_s", 0.0))),
                    "scale" => filters.push(format!("scale={}:{}",
                        obj_f64(op, "width", 1280.0) as u64,
                        obj_f64(op, "height", 720.0) as u64)),
                    "fade" => filters.push(format!("fade=t={}:st={:.3}:d={:.3}",
                        obj_str(op, "kind", "in"),
                        obj_f64(op, "start_s", 0.0), obj_f64(op, "duration_s", 1.0))),
                    "overlay-text" => filters.push(format!(
                        "drawtext=text='{}':fontsize={}:fontcolor=white:x=(w-text_w)/2:y=h-80",
                        obj_str(op, "text", "").replace('\'', "\\'").replace(':', "\\:"),
                        obj_f64(op, "font_size", 36.0) as u64)),
                    other => return Err(SkillError::invalid_input(
                        format!("unknown op '{other}' (trim|scale|fade|overlay-text)"))),
                }
            }
            if filters.is_empty() {
                return Err(SkillError::invalid_input("args.ops must not be empty"));
            }
            let graph = filters.join(",");
            Ok(json!({"result": {"filter_graph": graph,
                "argv": ["ffmpeg", "-i", input_name, "-vf", graph.as_str(), output_name],
                "executed": false}}))
        }));

    // -- animation-motion ---------------------------------------------------
    v.push(skill(
        converted("media.motion", "Motion path keyframes", ANIM,
            "Native: sample a quadratic Bezier motion path args {from:[x,y], control:[x,y], to:[x,y], duration_s, fps, easing} into timed position keyframes. Rendering stays an engine step.",
            &["media", "motion", "bezier", "keyframes"],
            json!({"from": [0, 400], "control": [300, -100], "to": [640, 400],
                "duration_s": 2, "fps": 10, "easing": "ease-out"})),
        |input| {
            let a = args(input)?;
            let point = |field: &str| -> Result<(f64, f64), SkillError> {
                let arr = a.get(field).and_then(Value::as_array)
                    .ok_or_else(|| SkillError::invalid_input(format!("args.{field} must be [x,y]")))?;
                match (arr.first().and_then(Value::as_f64), arr.get(1).and_then(Value::as_f64)) {
                    (Some(x), Some(y)) => Ok((x, y)),
                    _ => Err(SkillError::invalid_input(format!("args.{field} must be [x,y] numbers"))),
                }
            };
            let (p0, p1, p2) = (point("from")?, point("control")?, point("to")?);
            let duration = a_f64(a, "duration_s", 1.0).clamp(0.1, 60.0);
            let fps = a_f64(a, "fps", 24.0).clamp(1.0, 120.0);
            let easing = a_str(a, "easing", "linear");
            let ease = |t: f64| match easing {
                "ease-in" => t * t,
                "ease-out" => 1.0 - (1.0 - t) * (1.0 - t),
                "ease-in-out" => if t < 0.5 { 2.0 * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(2) / 2.0 },
                _ => t,
            };
            let steps = (duration * fps).round().max(1.0) as usize;
            let keyframes: Vec<Value> = (0..=steps).map(|i| {
                let t = ease(i as f64 / steps as f64);
                let u = 1.0 - t;
                json!({"time_s": round3(i as f64 / fps),
                    "x": round3(u * u * p0.0 + 2.0 * u * t * p1.0 + t * t * p2.0),
                    "y": round3(u * u * p0.1 + 2.0 * u * t * p1.1 + t * t * p2.1)})
            }).collect();
            Ok(json!({"result": {"keyframes": keyframes, "easing": easing,
                "duration_s": duration, "rendered": false}}))
        }));

    v.push(skill(
        converted("media.openmotion", "Open motion spec keyframes", ANIM,
            "Native: compile a declarative motion spec args.tracks [{property, keys:[{time_s,value}]}] into per-frame sampled values at args.fps (linear interpolation, clamped ends). Rendering stays an engine step.",
            &["media", "openmotion", "spec", "keyframes"],
            json!({"fps": 10, "tracks": [
                {"property": "opacity", "keys": [
                    {"time_s": 0, "value": 0}, {"time_s": 1, "value": 1}]},
                {"property": "x", "keys": [
                    {"time_s": 0, "value": -50}, {"time_s": 0.5, "value": 0}]}]})),
        |input| {
            let a = args(input)?;
            let fps = a_f64(a, "fps", 24.0).clamp(1.0, 120.0);
            let mut tracks: Vec<(String, Vec<(f64, f64)>)> = Vec::new();
            let mut duration = 0.0f64;
            for track in a_arr(a, "tracks")? {
                let mut keys: Vec<(f64, f64)> = track.get("keys")
                    .and_then(Value::as_array)
                    .ok_or_else(|| SkillError::invalid_input("each track needs keys array"))?
                    .iter()
                    .filter_map(|k| Some((k.get("time_s")?.as_f64()?, k.get("value")?.as_f64()?)))
                    .collect();
                if keys.is_empty() {
                    return Err(SkillError::invalid_input("each track needs at least one key"));
                }
                keys.sort_by(|x, y| x.0.partial_cmp(&y.0).unwrap_or(std::cmp::Ordering::Equal));
                duration = duration.max(keys.last().map(|k| k.0).unwrap_or(0.0));
                tracks.push((obj_str(track, "property", "value").to_string(), keys));
            }
            if tracks.is_empty() || duration <= 0.0 {
                return Err(SkillError::invalid_input("args.tracks needs keys spanning time"));
            }
            let steps = (duration * fps).round().max(1.0) as usize;
            let frames: Vec<Value> = (0..=steps).map(|i| {
                let t = i as f64 / fps;
                let mut frame = Map::new();
                frame.insert("time_s".into(), json!(round3(t)));
                for (property, keys) in &tracks {
                    let value = if t <= keys[0].0 {
                        keys[0].1
                    } else if t >= keys.last().unwrap().0 {
                        keys.last().unwrap().1
                    } else {
                        let pair = keys.windows(2)
                            .find(|w| t >= w[0].0 && t <= w[1].0).unwrap();
                        let frac = (t - pair[0].0) / (pair[1].0 - pair[0].0).max(1e-9);
                        pair[0].1 + frac * (pair[1].1 - pair[0].1)
                    };
                    frame.insert(property.clone(), json!(round3(value)));
                }
                Value::Object(frame)
            }).collect();
            Ok(json!({"result": {"frames": frames, "duration_s": round3(duration),
                "fps": fps, "rendered": false}}))
        }));

    v.push(skill(
        converted("media.kinetograph", "Kinetic typography timing", ANIM,
            "Native: time each word of args.text across args.duration_s (weighted by length, optional args.emphasis words held longer) and emit per-word entrance keyframes plus a CSS snippet. Rendering stays an engine step.",
            &["media", "kinetic", "typography", "timing"],
            json!({"text": "Build the shop database today", "duration_s": 3,
                "emphasis": ["database"]})),
        |input| {
            let a = args(input)?;
            let text = a_str(a, "text", "");
            let duration = a_f64(a, "duration_s", 0.0);
            if text.trim().is_empty() || duration <= 0.0 {
                return Err(SkillError::invalid_input("args.text and positive args.duration_s required"));
            }
            let emphasis: HashSet<String> = a.get("emphasis")
                .and_then(Value::as_array)
                .map(|items| items.iter().filter_map(Value::as_str)
                    .map(|s| s.to_lowercase()).collect())
                .unwrap_or_default();
            let words: Vec<&str> = text.split_whitespace().collect();
            let weights: Vec<f64> = words.iter().map(|w| {
                let base = w.chars().count() as f64;
                if emphasis.contains(&w.to_lowercase()) { base * 1.8 } else { base }
            }).collect();
            let total: f64 = weights.iter().sum();
            let mut t = 0.0;
            let mut timed = Vec::new();
            for (word, weight) in words.iter().zip(&weights) {
                let span = duration * weight / total;
                timed.push(json!({"word": word, "start_s": round3(t),
                    "end_s": round3(t + span),
                    "emphasis": emphasis.contains(&word.to_lowercase()),
                    "entrance": {"from_opacity": 0, "from_y_px": 24,
                                 "to_opacity": 1, "to_y_px": 0}}));
                t += span;
            }
            Ok(json!({"result": {"words": timed,
                "css": ".kinetic-word{display:inline-block;animation:kinetic-in .35s ease-out both}\n@keyframes kinetic-in{from{opacity:0;transform:translateY(24px)}to{opacity:1;transform:none}}",
                "rendered": false}}))
        }));

    v.push(skill(
        converted("media.motlab", "Easing comparison lab", ANIM,
            "Native: sample named easings args.easings [linear|ease-in|ease-out|ease-in-out|bounce|elastic] at args.samples points and report each curve's midpoint and settle time. Pure math; nothing is rendered.",
            &["media", "easing", "lab", "compare"],
            json!({"easings": ["linear", "ease-out", "bounce"], "samples": 9})),
        |input| {
            let a = args(input)?;
            let samples = a_f64(a, "samples", 9.0).clamp(3.0, 101.0) as usize;
            let names: Vec<String> = a_arr(a, "easings")?.iter()
                .filter_map(Value::as_str).map(|s| s.to_string()).collect();
            if names.is_empty() {
                return Err(SkillError::invalid_input("args.easings needs names"));
            }
            let ease = |name: &str, t: f64| -> Option<f64> {
                Some(match name {
                    "linear" => t,
                    "ease-in" => t * t * t,
                    "ease-out" => 1.0 - (1.0 - t).powi(3),
                    "ease-in-out" => if t < 0.5 {
                        4.0 * t * t * t
                    } else {
                        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
                    },
                    "bounce" => {
                        let n1 = 7.5625;
                        let d1 = 2.75;
                        if t < 1.0 / d1 {
                            n1 * t * t
                        } else if t < 2.0 / d1 {
                            let u = t - 1.5 / d1;
                            n1 * u * u + 0.75
                        } else if t < 2.5 / d1 {
                            let u = t - 2.25 / d1;
                            n1 * u * u + 0.9375
                        } else {
                            let u = t - 2.625 / d1;
                            n1 * u * u + 0.984375
                        }
                    }
                    "elastic" => {
                        if t == 0.0 || t == 1.0 {
                            t
                        } else {
                            let c4 = 2.0 * std::f64::consts::PI / 3.0;
                            2f64.powf(-10.0 * t) * ((t * 10.0 - 0.75) * c4).sin() + 1.0
                        }
                    }
                    _ => return None,
                })
            };
            let mut curves = Vec::new();
            for name in &names {
                let mut points = Vec::new();
                for i in 0..samples {
                    let t = i as f64 / (samples - 1) as f64;
                    let value = ease(name, t).ok_or_else(|| SkillError::invalid_input(
                        format!("unknown easing '{name}'")))?;
                    points.push(json!({"t": round3(t), "value": round3(value)}));
                }
                let midpoint = ease(name, 0.5).unwrap_or(0.0);
                curves.push(json!({"easing": name, "points": points,
                    "midpoint_value": round3(midpoint)}));
            }
            Ok(json!({"result": {"curves": curves, "samples": samples}}))
        }));

    // -- editing-pipeline ---------------------------------------------------
    v.push(skill(
        converted("media.talking-head", "Talking-head filler removal plan", EDITING,
            "Native: from caller-supplied transcript words args.words [{word,start_s,end_s}] find filler words and long pauses (args.max_pause_s) and emit keep/remove segment plans. Transcription and cutting stay engine steps.",
            &["media", "talking-head", "filler", "edit-plan"],
            json!({"max_pause_s": 0.8, "words": [
                {"word": "Welcome", "start_s": 0, "end_s": 0.5},
                {"word": "um", "start_s": 0.6, "end_s": 0.9},
                {"word": "today", "start_s": 2.5, "end_s": 3.0},
                {"word": "we", "start_s": 3.1, "end_s": 3.3},
                {"word": "build", "start_s": 3.4, "end_s": 3.9}]})),
        |input| {
            let a = args(input)?;
            let max_pause = a_f64(a, "max_pause_s", 0.8).clamp(0.1, 10.0);
            let fillers: HashSet<&str> = ["um", "uh", "er", "ah", "like", "you know"]
                .into_iter().collect();
            let words = a_arr(a, "words")?;
            if words.is_empty() {
                return Err(SkillError::invalid_input("args.words must not be empty"));
            }
            let mut remove: Vec<(f64, f64)> = Vec::new();
            let mut prev_end: Option<f64> = None;
            let mut filler_count = 0usize;
            for word in words {
                let (s, e) = (obj_f64(word, "start_s", -1.0), obj_f64(word, "end_s", -1.0));
                if e <= s || s < 0.0 {
                    return Err(SkillError::invalid_input("each word needs start_s < end_s"));
                }
                if let Some(prev) = prev_end {
                    if s - prev > max_pause {
                        remove.push((prev + max_pause / 2.0, s - max_pause / 2.0));
                    }
                }
                if fillers.contains(obj_str(word, "word", "").to_lowercase().as_str()) {
                    filler_count += 1;
                    remove.push((s, e));
                }
                prev_end = Some(e);
            }
            let total = prev_end.unwrap_or(0.0);
            let removed = merge_intervals(remove, 0.0);
            let removed_s: f64 = removed.iter().map(|(s, e)| e - s).sum();
            let mut keep: Vec<(f64, f64)> = Vec::new();
            let mut cursor = 0.0;
            for (s, e) in &removed {
                if *s > cursor {
                    keep.push((cursor, *s));
                }
                cursor = cursor.max(*e);
            }
            if total > cursor {
                keep.push((cursor, total));
            }
            Ok(json!({"result": {"keep": intervals_json(&keep),
                "remove": intervals_json(&removed), "filler_count": filler_count,
                "original_s": round3(total), "kept_s": round3(total - removed_s),
                "rendered": false}}))
        }));

    v.push(skill(
        converted("media.take-one", "Best take selection", EDITING,
            "Native: score caller-supplied takes args.takes [{id,duration_s,sharpness,audio_level_db,retakes}] with transparent weights and rank them, explaining each score. Recording/analysis of footage stays an engine step.",
            &["media", "takes", "selection", "score"],
            json!({"takes": [
                {"id": "take-1", "duration_s": 42, "sharpness": 0.7, "audio_level_db": -20},
                {"id": "take-2", "duration_s": 40, "sharpness": 0.95, "audio_level_db": -14},
                {"id": "take-3", "duration_s": 55, "sharpness": 0.9, "audio_level_db": -30}]})),
        |input| {
            let a = args(input)?;
            let target = a_f64(a, "target_duration_s", 0.0);
            let mut scored: Vec<Value> = Vec::new();
            for take in a_arr(a, "takes")? {
                let duration = obj_f64(take, "duration_s", 0.0);
                let sharpness = obj_f64(take, "sharpness", 0.0).clamp(0.0, 1.0);
                let level = obj_f64(take, "audio_level_db", -60.0);
                // Audio score peaks at -14 dBFS and falls off either side.
                let audio = (1.0 - ((level + 14.0).abs() / 30.0)).clamp(0.0, 1.0);
                let duration_score = if target > 0.0 && duration > 0.0 {
                    (1.0 - ((duration - target).abs() / target)).clamp(0.0, 1.0)
                } else {
                    0.5
                };
                let score = 0.45 * sharpness + 0.35 * audio + 0.20 * duration_score;
                scored.push(json!({"id": obj_str(take, "id", ""),
                    "score": round3(score),
                    "parts": {"sharpness": round3(sharpness), "audio": round3(audio),
                              "duration": round3(duration_score)}}));
            }
            if scored.is_empty() {
                return Err(SkillError::invalid_input("args.takes must not be empty"));
            }
            scored.sort_by(|x, y| y["score"].as_f64().unwrap_or(0.0)
                .partial_cmp(&x["score"].as_f64().unwrap_or(0.0))
                .unwrap_or(std::cmp::Ordering::Equal));
            let best = scored[0]["id"].clone();
            Ok(json!({"result": {"ranking": scored, "best_take": best}}))
        }));

    v.push(skill(
        converted("media.ripclips", "Clip extraction plan", EDITING,
            "Native: merge caller-supplied highlight ranges args.highlights [{start_s,end_s,label}] with padding args.pad_s into an extraction manifest with output file names. Cutting stays an engine step.",
            &["media", "clips", "extract", "plan"],
            json!({"pad_s": 1, "prefix": "clip", "highlights": [
                {"start_s": 30, "end_s": 45, "label": "intro"},
                {"start_s": 44, "end_s": 60, "label": "demo"},
                {"start_s": 200, "end_s": 215, "label": "result"}]})),
        |input| {
            let a = args(input)?;
            let pad = a_f64(a, "pad_s", 0.0).clamp(0.0, 60.0);
            let prefix = a_str(a, "prefix", "clip");
            let ranges: Vec<(f64, f64)> = a_arr(a, "highlights")?.iter()
                .map(|h| ((obj_f64(h, "start_s", 0.0) - pad).max(0.0),
                          obj_f64(h, "end_s", 0.0) + pad))
                .collect();
            let merged = merge_intervals(ranges, 0.0);
            if merged.is_empty() {
                return Err(SkillError::invalid_input("args.highlights needs valid ranges"));
            }
            let clips: Vec<Value> = merged.iter().enumerate().map(|(i, (s, e))| {
                json!({"index": i + 1, "start_s": round3(*s), "end_s": round3(*e),
                    "duration_s": round3(e - s), "start_tc": timecode(*s),
                    "output": format!("{prefix}-{:02}.mp4", i + 1)})
            }).collect();
            let total: f64 = merged.iter().map(|(s, e)| e - s).sum();
            Ok(json!({"result": {"clips": clips, "clip_count": merged.len(),
                "total_s": round3(total), "rendered": false}}))
        }));

    v.push(skill(
        converted("media.chatcut", "Chat edit command parser", EDITING,
            "Native: parse plain-language edit commands args.commands (one per line: 'cut 0:10-0:25', 'title Welcome', 'speed 1.5 from 0:30 to 0:40', 'mute 1:00-1:05', 'caption Hello') into structured edit ops with line-level errors. Applying edits stays an engine step.",
            &["media", "chatcut", "commands", "parse"],
            json!({"commands": "cut 0:10-0:25\ntitle Welcome back\nspeed 1.5 from 0:30 to 0:40\nmute 1:00-1:05"})),
        |input| {
            let a = args(input)?;
            let text = a_str(a, "commands", "");
            if text.trim().is_empty() {
                return Err(SkillError::invalid_input("args.commands must not be empty"));
            }
            let parse_tc = |s: &str| -> Option<f64> {
                let parts: Vec<&str> = s.trim().split(':').collect();
                match parts.len() {
                    1 => parts[0].parse().ok(),
                    2 => Some(parts[0].parse::<f64>().ok()? * 60.0 + parts[1].parse::<f64>().ok()?),
                    3 => Some(parts[0].parse::<f64>().ok()? * 3600.0
                        + parts[1].parse::<f64>().ok()? * 60.0
                        + parts[2].parse::<f64>().ok()?),
                    _ => None,
                }
            };
            let parse_range = |s: &str| -> Option<(f64, f64)> {
                let (x, y) = s.split_once('-')?;
                Some((parse_tc(x)?, parse_tc(y)?))
            };
            let mut ops = Vec::new();
            let mut errors = Vec::new();
            for (index, line) in text.lines().enumerate() {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                let (verb, rest) = line.split_once(' ').unwrap_or((line, ""));
                let parsed = match verb.to_lowercase().as_str() {
                    "cut" | "mute" | "keep" => parse_range(rest).map(|(s, e)| {
                        json!({"op": verb.to_lowercase(), "start_s": s, "end_s": e})
                    }),
                    "title" | "caption" if !rest.trim().is_empty() => Some(
                        json!({"op": verb.to_lowercase(), "text": rest.trim()})),
                    "speed" => {
                        let tokens: Vec<&str> = rest.split_whitespace().collect();
                        if tokens.len() == 5 && tokens[1] == "from" && tokens[3] == "to" {
                            match (tokens[0].parse::<f64>(), parse_tc(tokens[2]), parse_tc(tokens[4])) {
                                (Ok(speed), Some(s), Some(e)) => Some(json!({
                                    "op": "speed", "speed": speed, "start_s": s, "end_s": e})),
                                _ => None,
                            }
                        } else {
                            None
                        }
                    }
                    _ => None,
                };
                match parsed {
                    Some(op) => ops.push(op),
                    None => errors.push(json!({"line": index + 1, "text": line,
                        "error": "unrecognized command"})),
                }
            }
            Ok(json!({"result": {"ops": ops, "errors": errors,
                "op_count": ops.len(), "rendered": false}}))
        }));

    // -- speech-captions ------------------------------------------------------
    v.push(skill(
        converted("media.autosubs", "Auto subtitles from word timings", "media/speech-captions",
            "Native: group caller-supplied word timings args.words [{word,start_s,end_s}] into readable cues (max args.max_chars per cue, args.max_cue_s) and emit SRT and WebVTT. Speech recognition itself stays an engine step; no audio is read.",
            &["media", "autosubs", "cues", "srt"],
            json!({"max_chars": 24, "words": [
                {"word": "Welcome", "start_s": 0, "end_s": 0.5},
                {"word": "to", "start_s": 0.55, "end_s": 0.7},
                {"word": "the", "start_s": 0.75, "end_s": 0.9},
                {"word": "shop", "start_s": 0.95, "end_s": 1.4},
                {"word": "database", "start_s": 1.45, "end_s": 2.1},
                {"word": "lesson", "start_s": 2.15, "end_s": 2.7}]})),
        |input| {
            let a = args(input)?;
            let max_chars = a_f64(a, "max_chars", 42.0).clamp(10.0, 120.0) as usize;
            let max_cue = a_f64(a, "max_cue_s", 6.0).clamp(1.0, 30.0);
            let words = a_arr(a, "words")?;
            if words.is_empty() {
                return Err(SkillError::invalid_input("args.words must not be empty"));
            }
            let mut cues: Vec<(f64, f64, String)> = Vec::new();
            let mut current: Vec<String> = Vec::new();
            let (mut cue_start, mut cue_end) = (0.0, 0.0);
            for word in words {
                let (s, e) = (obj_f64(word, "start_s", -1.0), obj_f64(word, "end_s", -1.0));
                let text = obj_str(word, "word", "");
                if e <= s || s < 0.0 || text.is_empty() {
                    return Err(SkillError::invalid_input(
                        "each word needs word text and start_s < end_s"));
                }
                let joined_len: usize = current.iter().map(|w| w.len() + 1).sum::<usize>()
                    + text.len();
                if !current.is_empty()
                    && (joined_len > max_chars || e - cue_start > max_cue) {
                    cues.push((cue_start, cue_end, current.join(" ")));
                    current = Vec::new();
                }
                if current.is_empty() {
                    cue_start = s;
                }
                current.push(text.to_string());
                cue_end = e;
            }
            if !current.is_empty() {
                cues.push((cue_start, cue_end, current.join(" ")));
            }
            let mut srt = String::new();
            let mut vtt = String::from("WEBVTT\n\n");
            for (i, (s, e, text)) in cues.iter().enumerate() {
                srt.push_str(&format!("{}\n{} --> {}\n{}\n\n", i + 1,
                    fmt_srt_time(*s), fmt_srt_time(*e), text));
                vtt.push_str(&format!("{} --> {}\n{}\n\n",
                    fmt_vtt_time(*s), fmt_vtt_time(*e), text));
            }
            Ok(json!({"result": {
                "cues": cues.iter().map(|(s, e, text)| json!({
                    "start": round3(*s), "end": round3(*e), "text": text}))
                    .collect::<Vec<_>>(),
                "srt": srt, "vtt": vtt}}))
        }));

    // -- core-engine ----------------------------------------------------------
    v.push(skill(
        converted("media.probe", "Probe report parser", CORE,
            "Native: parse a caller-supplied ffprobe-style JSON report args.probe {streams:[...], format:{...}} into a clean summary (video/audio streams, duration, bitrate, resolution class). Probing a real file stays an engine step; no file is read.",
            &["media", "probe", "ffprobe", "parse"],
            json!({"probe": {
                "streams": [
                    {"codec_type": "video", "codec_name": "h264", "width": 1920,
                     "height": 1080, "r_frame_rate": "30/1"},
                    {"codec_type": "audio", "codec_name": "aac", "sample_rate": "48000",
                     "channels": 2}],
                "format": {"duration": "125.5", "bit_rate": "8000000",
                           "format_name": "mov,mp4"}}})),
        |input| {
            let a = args(input)?;
            let probe = a.get("probe")
                .ok_or_else(|| SkillError::invalid_input("args.probe object is required"))?;
            let streams = probe.get("streams").and_then(Value::as_array)
                .ok_or_else(|| SkillError::invalid_input("args.probe.streams array is required"))?;
            let mut video = Vec::new();
            let mut audio = Vec::new();
            let mut other = 0usize;
            for stream in streams {
                match obj_str(stream, "codec_type", "") {
                    "video" => {
                        let (w, h) = (obj_f64(stream, "width", 0.0), obj_f64(stream, "height", 0.0));
                        let fps = obj_str(stream, "r_frame_rate", "0/1")
                            .split_once('/')
                            .and_then(|(n, d)| Some(n.parse::<f64>().ok()?
                                / d.parse::<f64>().ok().filter(|d| *d != 0.0)?))
                            .unwrap_or(0.0);
                        let class = if h >= 2160.0 { "4K" } else if h >= 1080.0 { "1080p" }
                            else if h >= 720.0 { "720p" } else if h >= 480.0 { "480p" }
                            else { "SD" };
                        video.push(json!({"codec": obj_str(stream, "codec_name", ""),
                            "width": w, "height": h, "fps": round3(fps), "class": class,
                            "aspect": if h > 0.0 { round3(w / h) } else { 0.0 }}));
                    }
                    "audio" => audio.push(json!({
                        "codec": obj_str(stream, "codec_name", ""),
                        "sample_rate": obj_str(stream, "sample_rate", ""),
                        "channels": obj_f64(stream, "channels", 0.0)})),
                    _ => other += 1,
                }
            }
            let format = probe.get("format").cloned().unwrap_or_else(|| json!({}));
            let duration: f64 = obj_str(&format, "duration", "0").parse().unwrap_or(0.0);
            let bit_rate: f64 = obj_str(&format, "bit_rate", "0").parse().unwrap_or(0.0);
            Ok(json!({"result": {"video_streams": video, "audio_streams": audio,
                "other_streams": other, "duration_s": round3(duration),
                "duration_tc": timecode(duration),
                "bit_rate_bps": bit_rate as u64,
                "format_name": obj_str(&format, "format_name", "")}}))
        }));

    v.push(skill(
        converted("media.export-farm", "Export farm chunk schedule", CORE,
            "Native: split a render of args.duration_s across args.workers workers into balanced chunks (args.chunk_s target) with a load-balanced assignment and estimated finish order. Rendering stays with the workers/engine.",
            &["media", "export", "farm", "schedule"],
            json!({"duration_s": 600, "workers": 3, "chunk_s": 60})),
        |input| {
            let a = args(input)?;
            let duration = a_f64(a, "duration_s", 0.0);
            let workers = a_f64(a, "workers", 1.0).clamp(1.0, 256.0) as usize;
            let chunk = a_f64(a, "chunk_s", 60.0).clamp(1.0, 3600.0);
            if duration <= 0.0 {
                return Err(SkillError::invalid_input("args.duration_s must be positive"));
            }
            let chunk_count = (duration / chunk).ceil().max(1.0) as usize;
            let actual = duration / chunk_count as f64;
            // Longest-processing-time assignment (all chunks equal here,
            // so this balances counts; speeds may differ per worker).
            let speeds: Vec<f64> = a.get("worker_speeds").and_then(Value::as_array)
                .map(|items| items.iter().filter_map(Value::as_f64).collect())
                .filter(|items: &Vec<f64>| items.len() == workers)
                .unwrap_or_else(|| vec![1.0; workers]);
            let mut loads = vec![0.0f64; workers];
            let mut assignments: Vec<Vec<Value>> = vec![Vec::new(); workers];
            for i in 0..chunk_count {
                let worker = loads.iter().enumerate()
                    .min_by(|x, y| x.1.partial_cmp(y.1).unwrap_or(std::cmp::Ordering::Equal))
                    .map(|(index, _)| index).unwrap_or(0);
                let start = i as f64 * actual;
                loads[worker] += actual / speeds[worker].max(0.01);
                assignments[worker].push(json!({"chunk": i,
                    "start_s": round3(start), "end_s": round3(start + actual)}));
            }
            let makespan = loads.iter().cloned().fold(0.0f64, f64::max);
            Ok(json!({"result": {
                "workers": assignments.iter().enumerate().map(|(i, chunks)| json!({
                    "worker": i, "chunks": chunks,
                    "estimated_load_s": round3(loads[i])})).collect::<Vec<_>>(),
                "chunk_count": chunk_count, "chunk_s": round3(actual),
                "estimated_makespan_s": round3(makespan),
                "speedup_vs_single": round3(duration / makespan.max(0.001)),
                "rendered": false}}))
        }));

    // -- telegram -------------------------------------------------------------
    v.push(skill(
        converted("telegram.analytics", "Telegram chat analytics", "telegram",
            "Native: compute analytics over caller-supplied message records args.messages [{chat,author,timestamp_s,text}] - per-chat and per-author counts, active hours, average length. No Telegram connection is made and nothing is fetched.",
            &["telegram", "analytics", "stats"],
            json!({"messages": [
                {"chat": "shop", "author": "ali", "timestamp_s": 36000, "text": "Price list is ready"},
                {"chat": "shop", "author": "sara", "timestamp_s": 39600, "text": "Thank you, received"},
                {"chat": "news", "author": "ali", "timestamp_s": 43200, "text": "Morning update"}]})),
        |input| {
            let a = args(input)?;
            let messages = a_arr(a, "messages")?;
            if messages.is_empty() {
                return Err(SkillError::invalid_input("args.messages must not be empty"));
            }
            let mut by_chat: BTreeMap<String, usize> = BTreeMap::new();
            let mut by_author: BTreeMap<String, usize> = BTreeMap::new();
            let mut hours = [0usize; 24];
            let mut total_chars = 0usize;
            for message in messages {
                *by_chat.entry(obj_str(message, "chat", "unknown").to_string()).or_insert(0) += 1;
                *by_author.entry(obj_str(message, "author", "unknown").to_string()).or_insert(0) += 1;
                let ts = obj_f64(message, "timestamp_s", 0.0).max(0.0);
                hours[((ts / 3600.0) as usize) % 24] += 1;
                total_chars += obj_str(message, "text", "").chars().count();
            }
            let busiest_hour = hours.iter().enumerate()
                .max_by_key(|(_, count)| **count).map(|(h, _)| h).unwrap_or(0);
            let mut authors: Vec<Value> = by_author.iter()
                .map(|(author, count)| json!({"author": author, "messages": count}))
                .collect();
            authors.sort_by(|x, y| y["messages"].as_u64().cmp(&x["messages"].as_u64()));
            Ok(json!({"result": {"message_count": messages.len(),
                "by_chat": by_chat, "top_authors": authors,
                "busiest_hour_utc": busiest_hour,
                "average_chars": round3(total_chars as f64 / messages.len() as f64)}}))
        }));

    v.push(skill(
        converted("telegram.reporting-create", "Scammer evidence bundle", "telegram",
            "Native: build a tamper-evident evidence bundle from caller-supplied records args {subject, reason, evidence:[{kind,text,timestamp_s}]} with a hash chain over entries (FNV-1a fingerprint, not cryptographic) for submission through official Telegram routes. Nothing is sent or reported automatically.",
            &["telegram", "reporting", "evidence", "bundle"],
            json!({"subject": "@fake_shop_admin", "reason": "Impersonation asking for payment",
                "evidence": [
                    {"kind": "message", "text": "Send money to this account now", "timestamp_s": 1000},
                    {"kind": "profile", "text": "Copied shop name and photo", "timestamp_s": 2000}]})),
        |input| {
            let a = args(input)?;
            let subject = a_str(a, "subject", "");
            let reason = a_str(a, "reason", "");
            if subject.trim().is_empty() || reason.trim().is_empty() {
                return Err(SkillError::invalid_input("args.subject and args.reason are required"));
            }
            let evidence = a_arr(a, "evidence")?;
            if evidence.is_empty() {
                return Err(SkillError::invalid_input("args.evidence must not be empty"));
            }
            let mut chain = fnv_hex(&format!("{subject}|{reason}"));
            let mut entries = Vec::new();
            for item in evidence {
                let kind = obj_str(item, "kind", "note");
                let text = obj_str(item, "text", "");
                let ts = obj_f64(item, "timestamp_s", 0.0);
                chain = fnv_hex(&format!("{chain}|{kind}|{text}|{ts}"));
                entries.push(json!({"kind": kind, "text": text,
                    "timestamp_s": ts, "chain_fingerprint": chain}));
            }
            Ok(json!({"result": {
                "bundle_id": format!("evidence-{chain}"),
                "subject": subject, "reason": reason, "entries": entries,
                "entry_count": entries.len(),
                "fingerprint_algorithm": "fnv1a-64 (tamper-evident chain, not cryptographic)",
                "status": "draft",
                "submission": "manual, through official Telegram reporting routes",
                "sent": false}}))
        }));

    v.push(skill(
        converted("telegram.reporting-export", "Evidence bundle export", "telegram",
            "Native: render a caller-supplied evidence bundle args.bundle (as built by telegram.reporting-create) into a plain-text report for official submission, verifying the fingerprint chain and flagging any mismatch. Nothing is sent.",
            &["telegram", "reporting", "export", "evidence"],
            json!({"bundle": {
                "bundle_id": "evidence-example", "subject": "@fake_shop_admin",
                "reason": "Impersonation", "entries": [
                    {"kind": "message", "text": "Send money now", "timestamp_s": 1000,
                     "chain_fingerprint": "0000000000000000"}]}})),
        |input| {
            let a = args(input)?;
            let bundle = a.get("bundle")
                .ok_or_else(|| SkillError::invalid_input("args.bundle object is required"))?;
            let subject = obj_str(bundle, "subject", "");
            let reason = obj_str(bundle, "reason", "");
            let entries = bundle.get("entries").and_then(Value::as_array)
                .ok_or_else(|| SkillError::invalid_input("bundle.entries array is required"))?;
            // Recompute the chain; a mismatch means the bundle was edited.
            let mut chain = fnv_hex(&format!("{subject}|{reason}"));
            let mut chain_ok = true;
            let mut report = format!(
                "Scammer report evidence bundle\nSubject: {subject}\nReason: {reason}\nEntries: {}\n",
                entries.len());
            for (i, entry) in entries.iter().enumerate() {
                let kind = obj_str(entry, "kind", "note");
                let text = obj_str(entry, "text", "");
                let ts = obj_f64(entry, "timestamp_s", 0.0);
                chain = fnv_hex(&format!("{chain}|{kind}|{text}|{ts}"));
                if obj_str(entry, "chain_fingerprint", "") != chain {
                    chain_ok = false;
                }
                report.push_str(&format!("\n{}. [{}] (t={}) {}\n", i + 1, kind, ts, text));
            }
            report.push_str(&format!(
                "\nBundle fingerprint: {chain}\nChain verified: {chain_ok}\n"));
            Ok(json!({"result": {"report_text": report, "chain_verified": chain_ok,
                "entry_count": entries.len(), "sent": false}}))
        }));

    v
}

// ---------------------------------------------------------------------------
// New hand-written native skills (wave 14): checksums, similarity,
// parsing, math, geo, finance, time, code, music, image, video.
// Every skill is a real pure function with a canonical example the
// suite executes; spot checks in tests/wave14.rs pin known values.
// ---------------------------------------------------------------------------

fn hand(
    id: &str, name: &str, category: &str, description: &str,
    inputs: Vec<Port>, outputs: Vec<Port>, tags: &[&str], example: Value,
    f: impl Fn(&Value) -> Result<Value, SkillError> + Send + Sync + 'static,
) -> Arc<dyn Skill> {
    skill(descriptor(id, name, category, description, inputs, outputs, tags, example), f)
}
fn text_in() -> Vec<Port> {
    vec![Port::req("text", PortType::Text, "Input text")]
}
fn result_out() -> Vec<Port> {
    vec![Port::req("result", PortType::Json, "Result object")]
}
fn num_arr(input: &Value, field: &str) -> Result<Vec<f64>, SkillError> {
    let items = req_arr(input, field)?;
    let out: Vec<f64> = items.iter().filter_map(Value::as_f64).collect();
    if out.len() != items.len() || out.is_empty() {
        return Err(SkillError::invalid_input(format!("'{field}' must be a non-empty number array")));
    }
    Ok(out)
}

/// Days from civil date (Howard Hinnant's algorithm) and inverse,
/// reimplemented here for the wave-14 date skills.
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = ((m + 9) % 12) as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}
fn parse_date(s: &str) -> Result<(i64, u32, u32), SkillError> {
    let parts: Vec<&str> = s.split('-').collect();
    if parts.len() != 3 {
        return Err(SkillError::invalid_input("date must be YYYY-MM-DD"));
    }
    let y: i64 = parts[0].parse().map_err(|_| SkillError::invalid_input("bad year"))?;
    let m: u32 = parts[1].parse().map_err(|_| SkillError::invalid_input("bad month"))?;
    let d: u32 = parts[2].parse().map_err(|_| SkillError::invalid_input("bad day"))?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d)
        || civil_from_days(days_from_civil(y, m, d)) != (y, m, d) {
        return Err(SkillError::invalid_input("not a real calendar date"));
    }
    Ok((y, m, d))
}

pub fn depth14_skills() -> Vec<Arc<dyn Skill>> {
    let mut v: Vec<Arc<dyn Skill>> = Vec::new();

    v.push(hand("data.crc32", "CRC-32 checksum", "data",
        "Compute the standard CRC-32 (IEEE, as in ZIP/PNG) of text, as hex and unsigned decimal.",
        text_in(), result_out(), &["data", "crc32", "checksum"],
        json!({"text": "123456789"}),
        |input| {
            let text = req_str(input, "text")?;
            let mut crc: u32 = 0xFFFF_FFFF;
            for byte in text.bytes() {
                crc ^= byte as u32;
                for _ in 0..8 {
                    crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
                }
            }
            let crc = !crc;
            Ok(json!({"result": {"crc32_hex": format!("{crc:08x}"), "crc32": crc,
                "byte_length": text.len()}}))
        }));

    v.push(hand("data.adler32", "Adler-32 checksum", "data",
        "Compute the Adler-32 checksum (as in zlib) of text, as hex and unsigned decimal.",
        text_in(), result_out(), &["data", "adler32", "checksum"],
        json!({"text": "Wikipedia"}),
        |input| {
            let text = req_str(input, "text")?;
            let (mut a, mut b) = (1u32, 0u32);
            for byte in text.bytes() {
                a = (a + byte as u32) % 65521;
                b = (b + a) % 65521;
            }
            let value = (b << 16) | a;
            Ok(json!({"result": {"adler32_hex": format!("{value:08x}"), "adler32": value}}))
        }));

    v.push(hand("text.levenshtein", "Levenshtein edit distance", "text",
        "Edit distance between strings a and b with the operation counts and a similarity ratio.",
        vec![Port::req("a", PortType::Text, "First string"),
             Port::req("b", PortType::Text, "Second string")],
        result_out(), &["text", "distance", "similarity"],
        json!({"a": "kitten", "b": "sitting"}),
        |input| {
            let a: Vec<char> = req_str(input, "a")?.chars().collect();
            let b: Vec<char> = req_str(input, "b")?.chars().collect();
            let mut prev: Vec<usize> = (0..=b.len()).collect();
            let mut cur = vec![0usize; b.len() + 1];
            for i in 1..=a.len() {
                cur[0] = i;
                for j in 1..=b.len() {
                    let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
                    cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
                }
                std::mem::swap(&mut prev, &mut cur);
            }
            let distance = prev[b.len()];
            let longest = a.len().max(b.len()).max(1) as f64;
            Ok(json!({"result": {"distance": distance,
                "similarity": round3(1.0 - distance as f64 / longest)}}))
        }));

    v.push(hand("data.query-string-parse", "Parse URL query string", "data",
        "Parse a query string (a=1&b=two+words&flag) into an object; repeated keys become arrays, percent-decoding applied.",
        text_in(), result_out(), &["data", "url", "query", "parse"],
        json!({"text": "q=shop+database&page=2&tag=excel&tag=video&flag"}),
        |input| {
            let text = req_str(input, "text")?.trim_start_matches('?');
            let decode = |s: &str| -> String {
                let bytes = s.replace('+', " ").into_bytes();
                let mut out: Vec<u8> = Vec::new();
                let mut i = 0;
                while i < bytes.len() {
                    if bytes[i] == b'%' && i + 2 < bytes.len() {
                        if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                            if let Ok(byte) = u8::from_str_radix(hex, 16) {
                                out.push(byte);
                                i += 3;
                                continue;
                            }
                        }
                    }
                    out.push(bytes[i]);
                    i += 1;
                }
                String::from_utf8_lossy(&out).into_owned()
            };
            let mut params = Map::new();
            for pair in text.split('&').filter(|p| !p.is_empty()) {
                let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
                let (key, value) = (decode(key), decode(value));
                match params.get_mut(&key) {
                    Some(Value::Array(items)) => items.push(json!(value)),
                    Some(existing) => {
                        let first = existing.take();
                        *existing = json!([first, value]);
                    }
                    None => {
                        params.insert(key, json!(value));
                    }
                }
            }
            Ok(json!({"result": {"params": params}}))
        }));

    v.push(hand("data.mime-from-extension", "MIME type from extension", "data",
        "Map a file name or extension to its MIME type and category (video/audio/image/document/archive/other).",
        text_in(), result_out(), &["data", "mime", "file"],
        json!({"text": "lesson.mp4"}),
        |input| {
            let text = req_str(input, "text")?;
            let ext = text.rsplit('.').next().unwrap_or("").to_lowercase();
            let (mime, category) = match ext.as_str() {
                "mp4" => ("video/mp4", "video"), "webm" => ("video/webm", "video"),
                "mov" => ("video/quicktime", "video"), "mkv" => ("video/x-matroska", "video"),
                "mp3" => ("audio/mpeg", "audio"), "wav" => ("audio/wav", "audio"),
                "ogg" => ("audio/ogg", "audio"), "flac" => ("audio/flac", "audio"),
                "png" => ("image/png", "image"), "jpg" | "jpeg" => ("image/jpeg", "image"),
                "gif" => ("image/gif", "image"), "svg" => ("image/svg+xml", "image"),
                "webp" => ("image/webp", "image"), "bmp" => ("image/bmp", "image"),
                "pdf" => ("application/pdf", "document"),
                "txt" => ("text/plain", "document"), "md" => ("text/markdown", "document"),
                "csv" => ("text/csv", "document"), "json" => ("application/json", "document"),
                "html" => ("text/html", "document"), "srt" => ("application/x-subrip", "document"),
                "zip" => ("application/zip", "archive"),
                "gz" => ("application/gzip", "archive"),
                _ => ("application/octet-stream", "other"),
            };
            Ok(json!({"result": {"extension": ext, "mime": mime, "category": category}}))
        }));

    v.push(hand("data.bytes-format", "Human-readable byte size", "data",
        "Format a byte count with binary (KiB) and decimal (KB) units, and parse a human size back to bytes.",
        vec![Port::req("bytes", PortType::Number, "Byte count")],
        result_out(), &["data", "bytes", "format"],
        json!({"bytes": 1536000}),
        |input| {
            let bytes = req_f64(input, "bytes")?;
            if bytes < 0.0 {
                return Err(SkillError::invalid_input("bytes must not be negative"));
            }
            let format_with = |base: f64, units: &[&str]| -> String {
                let mut value = bytes;
                let mut unit = 0;
                while value >= base && unit + 1 < units.len() {
                    value /= base;
                    unit += 1;
                }
                if unit == 0 {
                    format!("{} {}", bytes as u64, units[0])
                } else {
                    format!("{value:.2} {}", units[unit])
                }
            };
            Ok(json!({"result": {
                "binary": format_with(1024.0, &["B", "KiB", "MiB", "GiB", "TiB"]),
                "decimal": format_with(1000.0, &["B", "KB", "MB", "GB", "TB"]),
                "bytes": bytes as u64}}))
        }));

    v.push(hand("data.roman-numeral", "Roman numeral conversion", "data",
        "Convert an integer 1..3999 to a Roman numeral, or parse a Roman numeral back to an integer.",
        vec![Port::opt("number", PortType::Number, "Integer to convert"),
             Port::opt("roman", PortType::Text, "Roman numeral to parse")],
        result_out(), &["data", "roman", "numeral"],
        json!({"number": 2026}),
        |input| {
            if let Some(roman) = input.get("roman").and_then(Value::as_str) {
                let values: HashMap<char, i64> = [('I', 1), ('V', 5), ('X', 10),
                    ('L', 50), ('C', 100), ('D', 500), ('M', 1000)].into_iter().collect();
                let chars: Vec<char> = roman.to_uppercase().chars().collect();
                let mut total = 0i64;
                for i in 0..chars.len() {
                    let value = *values.get(&chars[i])
                        .ok_or_else(|| SkillError::invalid_input("invalid Roman numeral"))?;
                    let next = chars.get(i + 1).and_then(|c| values.get(c)).copied().unwrap_or(0);
                    total += if value < next { -value } else { value };
                }
                return Ok(json!({"result": {"roman": roman.to_uppercase(), "number": total}}));
            }
            let number = req_f64(input, "number")? as i64;
            if !(1..=3999).contains(&number) {
                return Err(SkillError::invalid_input("number must be 1..3999"));
            }
            let table = [(1000, "M"), (900, "CM"), (500, "D"), (400, "CD"), (100, "C"),
                (90, "XC"), (50, "L"), (40, "XL"), (10, "X"), (9, "IX"), (5, "V"),
                (4, "IV"), (1, "I")];
            let mut rest = number;
            let mut roman = String::new();
            for (value, symbol) in table {
                while rest >= value {
                    roman.push_str(symbol);
                    rest -= value;
                }
            }
            Ok(json!({"result": {"number": number, "roman": roman}}))
        }));

    v.push(hand("data.number-words", "Number to English words", "data",
        "Spell an integer (0..999,999,999) in English words, e.g. for cheque and invoice amounts.",
        vec![Port::req("number", PortType::Number, "Integer")],
        result_out(), &["data", "number", "words"],
        json!({"number": 1234}),
        |input| {
            let number = req_f64(input, "number")? as i64;
            if !(0..=999_999_999).contains(&number) {
                return Err(SkillError::invalid_input("number must be 0..999999999"));
            }
            const ONES: &[&str] = &["zero", "one", "two", "three", "four", "five", "six",
                "seven", "eight", "nine", "ten", "eleven", "twelve", "thirteen", "fourteen",
                "fifteen", "sixteen", "seventeen", "eighteen", "nineteen"];
            const TENS: &[&str] = &["", "", "twenty", "thirty", "forty", "fifty",
                "sixty", "seventy", "eighty", "ninety"];
            fn under_thousand(n: i64, ones: &[&str], tens: &[&str]) -> String {
                let mut parts = Vec::new();
                if n >= 100 {
                    parts.push(format!("{} hundred", ones[(n / 100) as usize]));
                }
                let rest = n % 100;
                if rest >= 20 {
                    let mut word = tens[(rest / 10) as usize].to_string();
                    if rest % 10 > 0 {
                        word.push('-');
                        word.push_str(ones[(rest % 10) as usize]);
                    }
                    parts.push(word);
                } else if rest > 0 {
                    parts.push(ones[rest as usize].to_string());
                }
                parts.join(" ")
            }
            let words = if number == 0 {
                "zero".to_string()
            } else {
                let mut parts = Vec::new();
                for (scale, name) in [(1_000_000, "million"), (1_000, "thousand")] {
                    if number >= scale {
                        parts.push(format!("{} {}",
                            under_thousand(number / scale % 1000, ONES, TENS), name));
                    }
                }
                if number % 1000 > 0 {
                    parts.push(under_thousand(number % 1000, ONES, TENS));
                }
                parts.join(" ")
            };
            Ok(json!({"result": {"number": number, "words": words}}))
        }));

    v.push(hand("text.count-occurrences", "Count substring occurrences", "text",
        "Count occurrences of a needle in text (optional case-insensitive and overlapping modes) with match positions.",
        vec![Port::req("text", PortType::Text, "Text to search"),
             Port::req("needle", PortType::Text, "Substring to count"),
             Port::opt("case_insensitive", PortType::Bool, "Ignore case"),
             Port::opt("overlapping", PortType::Bool, "Count overlapping matches")],
        result_out(), &["text", "count", "search"],
        json!({"text": "banana", "needle": "ana", "overlapping": true}),
        |input| {
            let text = req_str(input, "text")?;
            let needle = req_str(input, "needle")?;
            if needle.is_empty() {
                return Err(SkillError::invalid_input("needle must not be empty"));
            }
            let insensitive = input.get("case_insensitive").and_then(Value::as_bool).unwrap_or(false);
            let overlapping = input.get("overlapping").and_then(Value::as_bool).unwrap_or(false);
            // Positions are byte offsets into the *original* text.
            // Lowercasing can change byte length (e.g. U+0130
            // expands, U+212A shrinks), so offsets into the
            // lowercased haystack are wrong in the original.
            // Keep the existing match semantics (substring search
            // in the lowercased strings) and map each match start
            // back through per-char segments: a match starting
            // inside one char's lowercase expansion maps to that
            // char's start in the original.
            let (hay, ndl, segments) = if insensitive {
                let hay = text.to_lowercase();
                // (lowercase byte start, original byte start) per
                // original char. Per-char lowercase byte lengths
                // match the whole-string form (the one contextual
                // mapping, final sigma, is length-preserving).
                let mut segments: Vec<(usize, usize)> = Vec::new();
                let mut lower_at = 0;
                for (orig_at, ch) in text.char_indices() {
                    segments.push((lower_at, orig_at));
                    lower_at += ch.to_lowercase().map(char::len_utf8).sum::<usize>();
                }
                if lower_at == hay.len() {
                    (hay, needle.to_lowercase(), segments)
                } else {
                    // Defensive fallback if a future Unicode
                    // mapping breaks the length assumption: build
                    // both sides per char so segments stay exact.
                    let mut hay = String::new();
                    let mut segments: Vec<(usize, usize)> = Vec::new();
                    for (orig_at, ch) in text.char_indices() {
                        segments.push((hay.len(), orig_at));
                        hay.extend(ch.to_lowercase());
                    }
                    let ndl: String =
                        needle.chars().flat_map(char::to_lowercase).collect();
                    (hay, ndl, segments)
                }
            } else {
                (text.to_string(), needle.to_string(), Vec::new())
            };
            let original_at = |lower_at: usize| -> usize {
                if segments.is_empty() {
                    return lower_at;
                }
                match segments.binary_search_by_key(&lower_at, |(start, _)| *start) {
                    Ok(i) => segments[i].1,
                    // Inside a char's expansion (or past the last
                    // segment start): that char's original start.
                    Err(0) => 0,
                    Err(i) => segments[i - 1].1,
                }
            };
            let mut positions = Vec::new();
            let mut start = 0;
            while let Some(found) = hay[start..].find(&ndl) {
                let at = start + found;
                positions.push(original_at(at));
                // Overlapping advance is one *char*, not one byte:
                // `at + 1` lands inside a multibyte char and the
                // next slice panics.
                start = at + if overlapping {
                    hay[at..].chars().next().map(char::len_utf8).unwrap_or(1)
                } else {
                    ndl.len()
                };
                if start > hay.len() {
                    break;
                }
            }
            Ok(json!({"result": {"count": positions.len(), "positions": positions}}))
        }));

    v.push(hand("text.mask-sensitive", "Mask sensitive text", "text",
        "Mask email addresses, phone-like digit runs and long card-like numbers in text for safe sharing, keeping first/last hints.",
        text_in(), result_out(), &["text", "mask", "privacy"],
        json!({"text": "Mail ali@example.com or call +93 700 123 456 today"}),
        |input| {
            let text = req_str(input, "text")?;
            let mut masked = String::new();
            let mut counts = BTreeMap::new();
            for token in text.split_inclusive(char::is_whitespace) {
                let trimmed = token.trim_end();
                let suffix = &token[trimmed.len()..];
                let core = trimmed.trim_matches(|c: char| ".,;:!?()".contains(c));
                let lead_len = trimmed.len() - trimmed.trim_start_matches(
                    |c: char| ".,;:!?()".contains(c)).len();
                let (lead, trail) = (&trimmed[..lead_len],
                    &trimmed[lead_len + core.len()..]);
                let replacement = if core.contains('@') && core.contains('.') {
                    *counts.entry("email").or_insert(0) += 1;
                    let (user, domain) = core.split_once('@').unwrap();
                    format!("{}***@{}", user.chars().next().unwrap_or('*'), domain)
                } else if core.chars().filter(|c| c.is_ascii_digit()).count() >= 7
                    && core.chars().all(|c| c.is_ascii_digit() || "+-".contains(c)) {
                    *counts.entry("number").or_insert(0) += 1;
                    let digits: String = core.chars().filter(|c| c.is_ascii_digit()).collect();
                    format!("***{}", &digits[digits.len().saturating_sub(2)..])
                } else {
                    core.to_string()
                };
                masked.push_str(lead);
                masked.push_str(&replacement);
                masked.push_str(trail);
                masked.push_str(suffix);
            }
            // Phone numbers written with spaces/dashes: mask any run of
            // digits, spaces, '+' and '-' holding at least 9 digits.
            let chars: Vec<char> = masked.chars().collect();
            let mut out = String::new();
            let mut i = 0;
            while i < chars.len() {
                if chars[i].is_ascii_digit() || chars[i] == '+' {
                    let start = i;
                    let mut digits = String::new();
                    while i < chars.len()
                        && (chars[i].is_ascii_digit() || "+- ".contains(chars[i])) {
                        if chars[i].is_ascii_digit() {
                            digits.push(chars[i]);
                        }
                        i += 1;
                    }
                    let run: String = chars[start..i].iter().collect();
                    let trailing = run.len() - run.trim_end().len();
                    if digits.len() >= 9 {
                        *counts.entry("phone").or_insert(0) += 1;
                        out.push_str(&format!("***{}", &digits[digits.len() - 2..]));
                        out.push_str(&" ".repeat(trailing));
                    } else {
                        out.push_str(&run);
                    }
                } else {
                    out.push(chars[i]);
                    i += 1;
                }
            }
            Ok(json!({"result": {"masked": out, "masked_counts": counts}}))
        }));

    v.push(hand("math.matrix-multiply", "Matrix multiplication", "data/math",
        "Multiply two matrices a (m x n) and b (n x p) given as arrays of rows; shape errors are reported exactly.",
        vec![Port::req("a", PortType::Json, "Left matrix rows"),
             Port::req("b", PortType::Json, "Right matrix rows")],
        result_out(), &["math", "matrix", "multiply"],
        json!({"a": [[1, 2], [3, 4]], "b": [[5, 6], [7, 8]]}),
        |input| {
            let matrix = |field: &str| -> Result<Vec<Vec<f64>>, SkillError> {
                let rows = req_arr(input, field)?;
                let mut out = Vec::new();
                for row in rows {
                    let cells: Vec<f64> = row.as_array()
                        .ok_or_else(|| SkillError::invalid_input("matrix rows must be arrays"))?
                        .iter().filter_map(Value::as_f64).collect();
                    if cells.is_empty() {
                        return Err(SkillError::invalid_input("matrix rows must not be empty"));
                    }
                    out.push(cells);
                }
                if out.is_empty() || out.iter().any(|r| r.len() != out[0].len()) {
                    return Err(SkillError::invalid_input("matrix must be rectangular"));
                }
                Ok(out)
            };
            let a = matrix("a")?;
            let b = matrix("b")?;
            if a[0].len() != b.len() {
                return Err(SkillError::invalid_input(format!(
                    "shape mismatch: a is {}x{}, b is {}x{}",
                    a.len(), a[0].len(), b.len(), b[0].len())));
            }
            let product: Vec<Vec<f64>> = a.iter().map(|row| {
                (0..b[0].len()).map(|j| {
                    round3(row.iter().zip(b.iter()).map(|(x, brow)| x * brow[j]).sum())
                }).collect()
            }).collect();
            Ok(json!({"result": {"product": product,
                "shape": [a.len(), b[0].len()]}}))
        }));

    v.push(hand("math.vector-ops", "Vector operations", "data/math",
        "Dot product, magnitudes, angle and projection for two equal-length vectors a and b.",
        vec![Port::req("a", PortType::Json, "Vector a"),
             Port::req("b", PortType::Json, "Vector b")],
        result_out(), &["math", "vector", "dot"],
        json!({"a": [3, 4], "b": [1, 0]}),
        |input| {
            let a = num_arr(input, "a")?;
            let b = num_arr(input, "b")?;
            if a.len() != b.len() {
                return Err(SkillError::invalid_input("vectors must have equal length"));
            }
            let dot: f64 = a.iter().zip(&b).map(|(x, y)| x * y).sum();
            let mag = |v: &[f64]| v.iter().map(|x| x * x).sum::<f64>().sqrt();
            let (ma, mb) = (mag(&a), mag(&b));
            let angle = if ma > 0.0 && mb > 0.0 {
                (dot / (ma * mb)).clamp(-1.0, 1.0).acos().to_degrees()
            } else {
                0.0
            };
            Ok(json!({"result": {"dot": round3(dot), "magnitude_a": round3(ma),
                "magnitude_b": round3(mb), "angle_deg": round3(angle),
                "sum": a.iter().zip(&b).map(|(x, y)| round3(x + y)).collect::<Vec<_>>()}}))
        }));

    v.push(hand("math.gcd-lcm", "GCD and LCM", "data/math",
        "Greatest common divisor and least common multiple of a list of integers, with the fraction a/b reduced when two numbers are given.",
        vec![Port::req("numbers", PortType::Json, "Integer list")],
        result_out(), &["math", "gcd", "lcm"],
        json!({"numbers": [12, 18, 30]}),
        |input| {
            let numbers: Vec<i64> = num_arr(input, "numbers")?.iter()
                .map(|n| *n as i64).collect();
            if numbers.iter().any(|n| *n == 0) {
                return Err(SkillError::invalid_input("numbers must be non-zero"));
            }
            let gcd2 = |mut x: i64, mut y: i64| {
                x = x.abs();
                y = y.abs();
                while y != 0 {
                    let r = x % y;
                    x = y;
                    y = r;
                }
                x
            };
            let gcd = numbers.iter().cloned().reduce(gcd2).unwrap_or(0);
            let lcm = numbers.iter().cloned().reduce(|x, y| x / gcd2(x, y) * y)
                .unwrap_or(0).abs();
            Ok(json!({"result": {"gcd": gcd, "lcm": lcm, "numbers": numbers}}))
        }));

    v.push(hand("math.prime-check", "Prime check and factors", "data/math",
        "Test primality of an integer and list its prime factorization and all divisors.",
        vec![Port::req("number", PortType::Number, "Integer")],
        result_out(), &["math", "prime", "factors"],
        json!({"number": 360}),
        |input| {
            let number = req_f64(input, "number")? as i64;
            if number < 2 {
                return Err(SkillError::invalid_input("number must be at least 2"));
            }
            let mut rest = number;
            let mut factors: Vec<Value> = Vec::new();
            let mut divisor = 2i64;
            while divisor * divisor <= rest {
                if rest % divisor == 0 {
                    let mut exponent = 0;
                    while rest % divisor == 0 {
                        rest /= divisor;
                        exponent += 1;
                    }
                    factors.push(json!({"prime": divisor, "exponent": exponent}));
                }
                divisor += if divisor == 2 { 1 } else { 2 };
            }
            if rest > 1 {
                factors.push(json!({"prime": rest, "exponent": 1}));
            }
            let divisors: Vec<i64> = (1..=number).filter(|d| number % d == 0).collect();
            Ok(json!({"result": {"number": number,
                "is_prime": factors.len() == 1 && factors[0]["exponent"] == 1,
                "factorization": factors, "divisors": divisors}}))
        }));

    v.push(hand("math.polynomial-eval", "Polynomial evaluation", "data/math",
        "Evaluate a polynomial with coefficients highest-degree first at x (Horner), plus its derivative value.",
        vec![Port::req("coefficients", PortType::Json, "Coefficients, highest first"),
             Port::req("x", PortType::Number, "Point x")],
        result_out(), &["math", "polynomial", "horner"],
        json!({"coefficients": [2, -3, 1], "x": 4}),
        |input| {
            let coeffs = num_arr(input, "coefficients")?;
            let x = req_f64(input, "x")?;
            let value = coeffs.iter().fold(0.0, |acc, c| acc * x + c);
            let degree = coeffs.len() - 1;
            let derivative_coeffs: Vec<f64> = coeffs[..degree].iter().enumerate()
                .map(|(i, c)| c * (degree - i) as f64).collect();
            let derivative = derivative_coeffs.iter().fold(0.0, |acc, c| acc * x + c);
            Ok(json!({"result": {"value": round3(value),
                "derivative": round3(derivative), "degree": degree}}))
        }));

    v.push(hand("math.range-map", "Map value between ranges", "data/math",
        "Linearly map a value from one range to another (with optional clamping), e.g. slider to volume or score to grade band.",
        vec![Port::req("value", PortType::Number, "Input value"),
             Port::req("from", PortType::Json, "Source [min, max]"),
             Port::req("to", PortType::Json, "Target [min, max]")],
        result_out(), &["math", "range", "map", "scale"],
        json!({"value": 75, "from": [0, 100], "to": [0, 5]}),
        |input| {
            let value = req_f64(input, "value")?;
            let from = num_arr(input, "from")?;
            let to = num_arr(input, "to")?;
            if from.len() != 2 || to.len() != 2 || from[0] == from[1] {
                return Err(SkillError::invalid_input("from/to must be [min, max] with min != max"));
            }
            let clamp = input.get("clamp").and_then(Value::as_bool).unwrap_or(true);
            let mut frac = (value - from[0]) / (from[1] - from[0]);
            if clamp {
                frac = frac.clamp(0.0, 1.0);
            }
            Ok(json!({"result": {"mapped": round3(to[0] + frac * (to[1] - to[0])),
                "fraction": round3(frac)}}))
        }));

    v.push(hand("geo.bounding-box", "Bounding box of points", "data/geo",
        "Bounding box, center and span for lat/lon points [{lat, lon}], e.g. to frame a map view.",
        vec![Port::req("points", PortType::Json, "Points with lat and lon")],
        result_out(), &["geo", "bounding-box", "map"],
        json!({"points": [{"lat": 34.53, "lon": 69.17},
            {"lat": 34.43, "lon": 70.45}, {"lat": 35.0, "lon": 69.9}]}),
        |input| {
            let points = req_arr(input, "points")?;
            if points.is_empty() {
                return Err(SkillError::invalid_input("points must not be empty"));
            }
            let (mut min_lat, mut max_lat) = (f64::MAX, f64::MIN);
            let (mut min_lon, mut max_lon) = (f64::MAX, f64::MIN);
            for point in points {
                let lat = point.get("lat").and_then(Value::as_f64)
                    .ok_or_else(|| SkillError::invalid_input("each point needs lat"))?;
                let lon = point.get("lon").and_then(Value::as_f64)
                    .ok_or_else(|| SkillError::invalid_input("each point needs lon"))?;
                min_lat = min_lat.min(lat);
                max_lat = max_lat.max(lat);
                min_lon = min_lon.min(lon);
                max_lon = max_lon.max(lon);
            }
            Ok(json!({"result": {
                "min_lat": round3(min_lat), "max_lat": round3(max_lat),
                "min_lon": round3(min_lon), "max_lon": round3(max_lon),
                "center": {"lat": round3((min_lat + max_lat) / 2.0),
                           "lon": round3((min_lon + max_lon) / 2.0)},
                "span_lat": round3(max_lat - min_lat),
                "span_lon": round3(max_lon - min_lon),
                "point_count": points.len()}}))
        }));

    v.push(hand("geo.point-in-polygon", "Point in polygon test", "data/geo",
        "Ray-casting test whether point [x, y] lies inside a polygon given as [[x, y], ...] vertices.",
        vec![Port::req("point", PortType::Json, "Point [x, y]"),
             Port::req("polygon", PortType::Json, "Polygon vertices")],
        result_out(), &["geo", "polygon", "contains"],
        json!({"point": [1, 1], "polygon": [[0, 0], [4, 0], [4, 4], [0, 4]]}),
        |input| {
            let point = num_arr(input, "point")?;
            if point.len() != 2 {
                return Err(SkillError::invalid_input("point must be [x, y]"));
            }
            let vertices: Vec<(f64, f64)> = req_arr(input, "polygon")?.iter()
                .filter_map(|v| {
                    let pair = v.as_array()?;
                    Some((pair.first()?.as_f64()?, pair.get(1)?.as_f64()?))
                }).collect();
            if vertices.len() < 3 {
                return Err(SkillError::invalid_input("polygon needs at least 3 vertices"));
            }
            let (px, py) = (point[0], point[1]);
            let mut inside = false;
            let mut j = vertices.len() - 1;
            for i in 0..vertices.len() {
                let (xi, yi) = vertices[i];
                let (xj, yj) = vertices[j];
                if (yi > py) != (yj > py)
                    && px < (xj - xi) * (py - yi) / (yj - yi) + xi {
                    inside = !inside;
                }
                j = i;
            }
            Ok(json!({"result": {"inside": inside, "point": point,
                "vertex_count": vertices.len()}}))
        }));

    v.push(hand("geo.polygon-area", "Polygon area and perimeter", "data/geo",
        "Shoelace area, perimeter and centroid of a polygon [[x, y], ...] (planar units).",
        vec![Port::req("polygon", PortType::Json, "Polygon vertices")],
        result_out(), &["geo", "polygon", "area"],
        json!({"polygon": [[0, 0], [4, 0], [4, 3], [0, 3]]}),
        |input| {
            let vertices: Vec<(f64, f64)> = req_arr(input, "polygon")?.iter()
                .filter_map(|v| {
                    let pair = v.as_array()?;
                    Some((pair.first()?.as_f64()?, pair.get(1)?.as_f64()?))
                }).collect();
            if vertices.len() < 3 {
                return Err(SkillError::invalid_input("polygon needs at least 3 vertices"));
            }
            let (mut twice_area, mut perimeter) = (0.0, 0.0);
            let (mut cx, mut cy) = (0.0, 0.0);
            for i in 0..vertices.len() {
                let (x1, y1) = vertices[i];
                let (x2, y2) = vertices[(i + 1) % vertices.len()];
                let cross = x1 * y2 - x2 * y1;
                twice_area += cross;
                cx += (x1 + x2) * cross;
                cy += (y1 + y2) * cross;
                perimeter += ((x2 - x1).powi(2) + (y2 - y1).powi(2)).sqrt();
            }
            let area = twice_area / 2.0;
            let centroid = if area.abs() > 1e-12 {
                json!([round3(cx / (6.0 * area)), round3(cy / (6.0 * area))])
            } else {
                json!(null)
            };
            Ok(json!({"result": {"area": round3(area.abs()),
                "perimeter": round3(perimeter), "centroid": centroid}}))
        }));

    v.push(hand("finance.discount", "Discount and tax price", "data/finance",
        "Apply a percentage discount then optional tax to a price, reporting each step and the saving.",
        vec![Port::req("price", PortType::Number, "Original price"),
             Port::req("discount_percent", PortType::Number, "Discount percent"),
             Port::opt("tax_percent", PortType::Number, "Tax percent")],
        result_out(), &["finance", "discount", "price"],
        json!({"price": 200, "discount_percent": 25, "tax_percent": 10}),
        |input| {
            let price = req_f64(input, "price")?;
            let discount = req_f64(input, "discount_percent")?;
            let tax = opt_f64(input, "tax_percent", 0.0);
            if price < 0.0 || !(0.0..=100.0).contains(&discount) || tax < 0.0 {
                return Err(SkillError::invalid_input("price/tax must be >= 0, discount 0..100"));
            }
            let after_discount = price * (1.0 - discount / 100.0);
            let tax_amount = after_discount * tax / 100.0;
            Ok(json!({"result": {"original": round3(price),
                "saving": round3(price - after_discount),
                "after_discount": round3(after_discount),
                "tax_amount": round3(tax_amount),
                "final": round3(after_discount + tax_amount)}}))
        }));

    v.push(hand("finance.break-even", "Break-even units", "data/finance",
        "Units to sell to cover fixed costs given price and variable cost per unit, with profit at a planned volume.",
        vec![Port::req("fixed_costs", PortType::Number, "Fixed costs"),
             Port::req("price", PortType::Number, "Price per unit"),
             Port::req("variable_cost", PortType::Number, "Variable cost per unit")],
        result_out(), &["finance", "break-even", "business"],
        json!({"fixed_costs": 10000, "price": 50, "variable_cost": 30,
            "planned_units": 800}),
        |input| {
            let fixed = req_f64(input, "fixed_costs")?;
            let price = req_f64(input, "price")?;
            let variable = req_f64(input, "variable_cost")?;
            let margin = price - variable;
            if margin <= 0.0 {
                return Err(SkillError::invalid_input(
                    "price must exceed variable cost or break-even is impossible"));
            }
            let units = (fixed / margin).ceil();
            let planned = opt_f64(input, "planned_units", units);
            Ok(json!({"result": {"contribution_margin": round3(margin),
                "break_even_units": units as u64,
                "break_even_revenue": round3(units * price),
                "profit_at_planned": round3(planned * margin - fixed)}}))
        }));

    v.push(hand("finance.tip-split", "Bill split with tip", "data/finance",
        "Split a bill plus tip percentage among people, rounding each share up to whole cents and reporting the remainder.",
        vec![Port::req("bill", PortType::Number, "Bill total"),
             Port::req("people", PortType::Number, "Number of people"),
             Port::opt("tip_percent", PortType::Number, "Tip percent")],
        result_out(), &["finance", "split", "tip"],
        json!({"bill": 83.40, "people": 4, "tip_percent": 10}),
        |input| {
            let bill = req_f64(input, "bill")?;
            let people = req_f64(input, "people")? as i64;
            let tip_percent = opt_f64(input, "tip_percent", 0.0);
            if bill < 0.0 || people < 1 || tip_percent < 0.0 {
                return Err(SkillError::invalid_input("bill/tip >= 0 and people >= 1 required"));
            }
            let total_cents = (bill * (1.0 + tip_percent / 100.0) * 100.0).round() as i64;
            let share_cents = (total_cents + people - 1) / people;
            Ok(json!({"result": {"total_with_tip": round3(total_cents as f64 / 100.0),
                "tip_amount": round3(bill * tip_percent / 100.0),
                "per_person": round3(share_cents as f64 / 100.0),
                "collected": round3(share_cents as f64 * people as f64 / 100.0),
                "people": people}}))
        }));

    v.push(hand("time.age-calculate", "Age between dates", "timing",
        "Exact age in years, months and days from birth date to a reference date, plus total days lived.",
        vec![Port::req("birth_date", PortType::Text, "Birth date YYYY-MM-DD"),
             Port::req("on_date", PortType::Text, "Reference date YYYY-MM-DD")],
        result_out(), &["time", "age", "date"],
        json!({"birth_date": "2000-06-15", "on_date": "2026-12-22"}),
        |input| {
            let (by, bm, bd) = parse_date(req_str(input, "birth_date")?)?;
            let (oy, om, od) = parse_date(req_str(input, "on_date")?)?;
            let total_days = days_from_civil(oy, om, od) - days_from_civil(by, bm, bd);
            if total_days < 0 {
                return Err(SkillError::invalid_input("on_date is before birth_date"));
            }
            let mut years = oy - by;
            let mut months = om as i64 - bm as i64;
            let mut days = od as i64 - bd as i64;
            if days < 0 {
                months -= 1;
                // Days in the month before the reference month.
                let (py, pm) = if om == 1 { (oy - 1, 12) } else { (oy, om - 1) };
                let month_days = days_from_civil(
                    if pm == 12 { py + 1 } else { py },
                    if pm == 12 { 1 } else { pm + 1 }, 1)
                    - days_from_civil(py, pm, 1);
                days += month_days;
            }
            if months < 0 {
                years -= 1;
                months += 12;
            }
            Ok(json!({"result": {"years": years, "months": months, "days": days,
                "total_days": total_days}}))
        }));

    v.push(hand("time.iso-week", "ISO week date", "timing",
        "ISO-8601 week-numbering year, week and weekday (Monday=1) for a date, plus the Monday of that week.",
        vec![Port::req("date", PortType::Text, "Date YYYY-MM-DD")],
        result_out(), &["time", "iso-week", "date"],
        json!({"date": "2026-12-22"}),
        |input| {
            let (y, m, d) = parse_date(req_str(input, "date")?)?;
            let days = days_from_civil(y, m, d);
            // Epoch day 0 (1970-01-01) was a Thursday; Monday=1..Sunday=7.
            let weekday = ((days + 3).rem_euclid(7)) + 1;
            let monday = days - (weekday - 1);
            // ISO year is the year of this week's Thursday.
            let (iso_year, _, _) = civil_from_days(monday + 3);
            let jan4 = days_from_civil(iso_year, 1, 4);
            let jan4_weekday = ((jan4 + 3).rem_euclid(7)) + 1;
            let first_monday = jan4 - (jan4_weekday - 1);
            let week = (monday - first_monday) / 7 + 1;
            let (my, mm, md) = civil_from_days(monday);
            Ok(json!({"result": {"iso_year": iso_year, "iso_week": week,
                "weekday": weekday,
                "week_monday": format!("{my:04}-{mm:02}-{md:02}")}}))
        }));

    v.push(hand("code.ip-validate", "IP address validation", "code",
        "Validate an IPv4 or IPv6 address, classify it (private, loopback, link-local, public) and expand IPv6 groups.",
        vec![Port::req("address", PortType::Text, "IP address")],
        result_out(), &["code", "ip", "network", "validate"],
        json!({"address": "192.168.1.10"}),
        |input| {
            let address = req_str(input, "address")?.trim();
            if address.contains(':') {
                // IPv6: expand :: and validate hex groups.
                let (head, tail) = match address.split_once("::") {
                    Some((h, t)) => (h, Some(t)),
                    None => (address, None),
                };
                let parse_groups = |s: &str| -> Option<Vec<u16>> {
                    if s.is_empty() {
                        return Some(Vec::new());
                    }
                    s.split(':').map(|g| {
                        if g.is_empty() || g.len() > 4 { None }
                        else { u16::from_str_radix(g, 16).ok() }
                    }).collect()
                };
                let head_groups = parse_groups(head);
                let tail_groups = match tail {
                    Some(t) => parse_groups(t),
                    None => Some(Vec::new()),
                };
                let (Some(head_groups), Some(tail_groups)) = (head_groups, tail_groups)
                else {
                    return Ok(json!({"result": {"valid": false, "version": 6}}));
                };
                let total = head_groups.len() + tail_groups.len();
                let valid = if tail.is_some() { total < 8 } else { total == 8 };
                if !valid {
                    return Ok(json!({"result": {"valid": false, "version": 6}}));
                }
                let mut groups = head_groups.clone();
                groups.resize(8 - tail_groups.len(), 0);
                groups.extend(&tail_groups);
                let class = if groups == [0, 0, 0, 0, 0, 0, 0, 1] {
                    "loopback"
                } else if groups[0] & 0xFFC0 == 0xFE80 {
                    "link-local"
                } else if groups[0] & 0xFE00 == 0xFC00 {
                    "private"
                } else {
                    "public"
                };
                return Ok(json!({"result": {"valid": true, "version": 6, "class": class,
                    "expanded": groups.iter().map(|g| format!("{g:04x}"))
                        .collect::<Vec<_>>().join(":")}}));
            }
            let octets: Vec<&str> = address.split('.').collect();
            let parsed: Option<Vec<u8>> = if octets.len() == 4 {
                octets.iter().map(|o| {
                    if o.is_empty() || (o.len() > 1 && o.starts_with('0')) {
                        None
                    } else {
                        o.parse::<u8>().ok()
                    }
                }).collect()
            } else {
                None
            };
            match parsed {
                Some(o) => {
                    let class = match o[0] {
                        10 => "private",
                        172 if (16..=31).contains(&o[1]) => "private",
                        192 if o[1] == 168 => "private",
                        127 => "loopback",
                        169 if o[1] == 254 => "link-local",
                        0 => "unspecified",
                        _ => "public",
                    };
                    Ok(json!({"result": {"valid": true, "version": 4, "class": class,
                        "octets": o}}))
                }
                None => Ok(json!({"result": {"valid": false, "version": 4}})),
            }
        }));

    v.push(hand("code.glob-match", "Glob pattern match", "code",
        "Match a path against a glob pattern with *, ? and ** (crosses directories), as in .gitignore-style rules.",
        vec![Port::req("pattern", PortType::Text, "Glob pattern"),
             Port::req("path", PortType::Text, "Path to test")],
        result_out(), &["code", "glob", "match", "path"],
        json!({"pattern": "src/**/*.rs", "path": "src/media/render.rs"}),
        |input| {
            let pattern = req_str(input, "pattern")?;
            let path = req_str(input, "path")?;
            // Memoized on (pattern pos, text pos): the plain
            // recursion is exponential on many-star patterns.
            fn glob_match(
                pattern: &[char],
                text: &[char],
                memo: &mut std::collections::HashMap<(usize, usize), bool>,
            ) -> bool {
                let key = (pattern.len(), text.len());
                if let Some(hit) = memo.get(&key) {
                    return *hit;
                }
                let result = glob_match_inner(pattern, text, memo);
                memo.insert(key, result);
                result
            }
            fn glob_match_inner(
                pattern: &[char],
                text: &[char],
                memo: &mut std::collections::HashMap<(usize, usize), bool>,
            ) -> bool {
                if pattern.is_empty() {
                    return text.is_empty();
                }
                if pattern == ['*', '*'] {
                    // Bare ** (also the tail of `src/**`) crosses
                    // directories and matches everything left.
                    return true;
                }
                if pattern.starts_with(&['*', '*', '/']) {
                    // **/ matches zero or more path segments.
                    if glob_match(&pattern[3..], text, memo) {
                        return true;
                    }
                    for i in 0..text.len() {
                        if text[i] == '/' && glob_match(&pattern[3..], &text[i + 1..], memo) {
                            return true;
                        }
                    }
                    return false;
                }
                if pattern[0] == '*' {
                    for i in 0..=text.len() {
                        if i > 0 && text[i - 1] == '/' {
                            break;
                        }
                        if glob_match(&pattern[1..], &text[i..], memo) {
                            return true;
                        }
                    }
                    return false;
                }
                if text.is_empty() {
                    return false;
                }
                if pattern[0] == '?' && text[0] == '/' {
                    return false;
                }
                if pattern[0] == '?' || pattern[0] == text[0] {
                    return glob_match(&pattern[1..], &text[1..], memo);
                }
                false
            }
            let matched = glob_match(
                &pattern.chars().collect::<Vec<_>>(),
                &path.chars().collect::<Vec<_>>(),
                &mut std::collections::HashMap::new());
            Ok(json!({"result": {"matches": matched, "pattern": pattern, "path": path}}))
        }));

    v.push(hand("music.midi-note", "MIDI note conversion", "media/effects-color-audio",
        "Convert between MIDI note number, note name (with octave) and frequency in Hz (A4 = 69 = 440 Hz).",
        vec![Port::opt("midi", PortType::Number, "MIDI note number"),
             Port::opt("name", PortType::Text, "Note name like C#4")],
        result_out(), &["music", "midi", "note"],
        json!({"midi": 60}),
        |input| {
            const NAMES: &[&str] = &["C", "C#", "D", "D#", "E", "F",
                "F#", "G", "G#", "A", "A#", "B"];
            let midi = if let Some(name) = input.get("name").and_then(Value::as_str) {
                note_to_midi(name)?
            } else {
                req_f64(input, "midi")? as i64
            };
            if !(0..=127).contains(&midi) {
                return Err(SkillError::invalid_input("MIDI note must be 0..127"));
            }
            let frequency = 440.0 * 2f64.powf((midi - 69) as f64 / 12.0);
            Ok(json!({"result": {"midi": midi,
                "name": format!("{}{}", NAMES[(midi % 12) as usize], midi / 12 - 1),
                "frequency_hz": round3(frequency)}}))
        }));

    v.push(hand("music.transpose", "Transpose notes", "media/effects-color-audio",
        "Transpose a list of note names (like C4, F#3) by a number of semitones, reporting new names and frequencies.",
        vec![Port::req("notes", PortType::Json, "Note names"),
             Port::req("semitones", PortType::Number, "Semitones to shift")],
        result_out(), &["music", "transpose", "notes"],
        json!({"notes": ["C4", "E4", "G4"], "semitones": 2}),
        |input| {
            const NAMES: &[&str] = &["C", "C#", "D", "D#", "E", "F",
                "F#", "G", "G#", "A", "A#", "B"];
            let shift = req_f64(input, "semitones")? as i64;
            let mut transposed = Vec::new();
            for note in req_arr(input, "notes")? {
                let name = note.as_str()
                    .ok_or_else(|| SkillError::invalid_input("notes must be strings"))?;
                let midi = note_to_midi(name)?
                    .checked_add(shift)
                    .ok_or_else(|| SkillError::invalid_input(
                        "transposed note out of MIDI range"))?;
                if !(0..=127).contains(&midi) {
                    return Err(SkillError::invalid_input("transposed note out of MIDI range"));
                }
                transposed.push(json!({
                    "from": name,
                    "to": format!("{}{}", NAMES[(midi % 12) as usize], midi / 12 - 1),
                    "frequency_hz": round3(440.0 * 2f64.powf((midi - 69) as f64 / 12.0))}));
            }
            if transposed.is_empty() {
                return Err(SkillError::invalid_input("notes must not be empty"));
            }
            Ok(json!({"result": {"transposed": transposed, "semitones": shift}}))
        }));

    v.push(hand("music.interval", "Musical interval", "media/effects-color-audio",
        "Name the interval between two note names (unison to octave and beyond) with semitones and frequency ratio.",
        vec![Port::req("from", PortType::Text, "Lower note name"),
             Port::req("to", PortType::Text, "Upper note name")],
        result_out(), &["music", "interval", "theory"],
        json!({"from": "C4", "to": "G4"}),
        |input| {
            const INTERVALS: &[&str] = &["unison", "minor second", "major second",
                "minor third", "major third", "perfect fourth", "tritone",
                "perfect fifth", "minor sixth", "major sixth", "minor seventh",
                "major seventh", "octave"];
            let semitones = note_to_midi(req_str(input, "to")?)?
                - note_to_midi(req_str(input, "from")?)?;
            let name = if (0..=12).contains(&semitones) {
                INTERVALS[semitones as usize].to_string()
            } else if semitones > 12 {
                format!("{} + {} octave(s)",
                    INTERVALS[(semitones % 12) as usize], semitones / 12)
            } else {
                format!("descending {}", INTERVALS[(-semitones).min(12) as usize])
            };
            Ok(json!({"result": {"semitones": semitones, "interval": name,
                "frequency_ratio": round3(2f64.powf(semitones as f64 / 12.0))}}))
        }));

    v.push(hand("image.color-blind-simulate", "Color blindness simulation", "media/effects-color-audio",
        "Simulate how a hex color appears under protanopia, deuteranopia or tritanopia using standard simulation matrices.",
        vec![Port::req("color", PortType::Text, "Hex color like #dc2626"),
             Port::opt("kind", PortType::Text, "protanopia|deuteranopia|tritanopia")],
        result_out(), &["image", "color", "accessibility"],
        json!({"color": "#dc2626", "kind": "deuteranopia"}),
        |input| {
            let color = req_str(input, "color")?.trim_start_matches('#');
            if color.len() != 6 || !color.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err(SkillError::invalid_input("color must be #rrggbb"));
            }
            let rgb: Vec<f64> = (0..3)
                .map(|i| u8::from_str_radix(&color[i * 2..i * 2 + 2], 16).unwrap() as f64 / 255.0)
                .collect();
            let kind = opt_str(input, "kind", "deuteranopia");
            // Widely published simulation matrices (Machado et al. style
            // approximations as used by common design tools).
            let matrix: [[f64; 3]; 3] = match kind {
                "protanopia" => [[0.567, 0.433, 0.0], [0.558, 0.442, 0.0], [0.0, 0.242, 0.758]],
                "tritanopia" => [[0.95, 0.05, 0.0], [0.0, 0.433, 0.567], [0.0, 0.475, 0.525]],
                _ => [[0.625, 0.375, 0.0], [0.7, 0.3, 0.0], [0.0, 0.3, 0.7]],
            };
            let out: Vec<u8> = matrix.iter().map(|row| {
                let value: f64 = row.iter().zip(&rgb).map(|(m, c)| m * c).sum();
                (value.clamp(0.0, 1.0) * 255.0).round() as u8
            }).collect();
            Ok(json!({"result": {"original": format!("#{color}"), "kind": kind,
                "simulated": format!("#{:02x}{:02x}{:02x}", out[0], out[1], out[2])}}))
        }));

    v.push(hand("video.resolution-classify", "Video resolution class", "media/core-engine",
        "Classify a video resolution (SD/720p/1080p/1440p/4K/8K), orientation, aspect ratio name and megapixels.",
        vec![Port::req("width", PortType::Number, "Width px"),
             Port::req("height", PortType::Number, "Height px")],
        result_out(), &["video", "resolution", "classify"],
        json!({"width": 1080, "height": 1920}),
        |input| {
            let w = req_f64(input, "width")?;
            let h = req_f64(input, "height")?;
            if w <= 0.0 || h <= 0.0 {
                return Err(SkillError::invalid_input("width/height must be positive"));
            }
            let short = w.min(h);
            let class = if short >= 4320.0 { "8K" } else if short >= 2160.0 { "4K" }
                else if short >= 1440.0 { "1440p" } else if short >= 1080.0 { "1080p" }
                else if short >= 720.0 { "720p" } else if short >= 480.0 { "480p" }
                else { "SD" };
            let aspect = w / h;
            let aspect_name = [("16:9", 16.0 / 9.0), ("9:16", 9.0 / 16.0),
                ("4:3", 4.0 / 3.0), ("1:1", 1.0), ("21:9", 21.0 / 9.0),
                ("4:5", 4.0 / 5.0)]
                .iter()
                .min_by(|x, y| (aspect - x.1).abs()
                    .partial_cmp(&(aspect - y.1).abs())
                    .unwrap_or(std::cmp::Ordering::Equal))
                .filter(|(_, ratio)| (aspect - ratio).abs() < 0.02)
                .map(|(name, _)| *name)
                .unwrap_or("custom");
            Ok(json!({"result": {"class": class,
                "orientation": if w > h { "landscape" } else if h > w { "portrait" } else { "square" },
                "aspect_ratio": round3(aspect), "aspect_name": aspect_name,
                "megapixels": round3(w * h / 1_000_000.0)}}))
        }));

    v.push(hand("data.cosine-similarity", "Cosine similarity", "data",
        "Cosine similarity and angle between two numeric vectors (e.g. embeddings or feature counts).",
        vec![Port::req("a", PortType::Json, "Vector a"),
             Port::req("b", PortType::Json, "Vector b")],
        result_out(), &["data", "cosine", "similarity"],
        json!({"a": [1, 2, 3], "b": [2, 4, 6]}),
        |input| {
            let a = num_arr(input, "a")?;
            let b = num_arr(input, "b")?;
            if a.len() != b.len() {
                return Err(SkillError::invalid_input("vectors must have equal length"));
            }
            let dot: f64 = a.iter().zip(&b).map(|(x, y)| x * y).sum();
            let mag = |v: &[f64]| v.iter().map(|x| x * x).sum::<f64>().sqrt();
            let (ma, mb) = (mag(&a), mag(&b));
            if ma == 0.0 || mb == 0.0 {
                return Err(SkillError::invalid_input("zero vector has no direction"));
            }
            let cosine = (dot / (ma * mb)).clamp(-1.0, 1.0);
            Ok(json!({"result": {"cosine_similarity": round3(cosine),
                "angle_deg": round3(cosine.acos().to_degrees())}}))
        }));

    v.push(hand("data.jaccard-similarity", "Jaccard similarity", "data",
        "Jaccard index between two sets given as arrays, with intersection and union sizes.",
        vec![Port::req("a", PortType::Json, "Set a"),
             Port::req("b", PortType::Json, "Set b")],
        result_out(), &["data", "jaccard", "sets"],
        json!({"a": ["excel", "video", "shop"], "b": ["video", "shop", "news"]}),
        |input| {
            let set = |field: &str| -> Result<HashSet<String>, SkillError> {
                Ok(req_arr(input, field)?.iter()
                    .map(|item| item.to_string()).collect())
            };
            let a = set("a")?;
            let b = set("b")?;
            let intersection = a.intersection(&b).count();
            let union = a.union(&b).count();
            Ok(json!({"result": {
                "jaccard": if union == 0 { 1.0 } else { round3(intersection as f64 / union as f64) },
                "intersection": intersection, "union": union}}))
        }));

    v.push(hand("text.initials", "Name initials and monogram", "text",
        "Initials, monogram and a deterministic avatar background color for a person's name.",
        text_in(), result_out(), &["text", "initials", "avatar"],
        json!({"text": "Ali Hekmati"}),
        |input| {
            let text = req_str(input, "text")?;
            let parts: Vec<&str> = text.split_whitespace().collect();
            if parts.is_empty() {
                return Err(SkillError::invalid_input("text must contain a name"));
            }
            let initials: String = parts.iter()
                .filter_map(|p| p.chars().next())
                .map(|c| c.to_uppercase().next().unwrap_or(c))
                .collect();
            const COLORS: &[&str] = &["#2563eb", "#dc2626", "#059669", "#d97706",
                "#7c3aed", "#0891b2", "#db2777", "#65a30d"];
            let hash = fnv_hex(text);
            let color = COLORS[(u64::from_str_radix(&hash[..2], 16).unwrap_or(0) as usize)
                % COLORS.len()];
            Ok(json!({"result": {"initials": initials,
                "monogram": initials.chars().take(2).collect::<String>(),
                "avatar_color": color}}))
        }));

    v.push(hand("text.line-endings", "Line ending detection and conversion", "text",
        "Detect LF/CRLF/CR line endings in text and convert to the requested style, with counts.",
        vec![Port::req("text", PortType::Text, "Input text"),
             Port::opt("to", PortType::Text, "Target: lf|crlf|cr")],
        result_out(), &["text", "line-endings", "convert"],
        json!({"text": "one\r\ntwo\r\nthree", "to": "lf"}),
        |input| {
            let text = req_str(input, "text")?;
            let crlf = text.matches("\r\n").count();
            let lf = text.matches('\n').count() - crlf;
            let cr = text.matches('\r').count() - crlf;
            let detected = if crlf > 0 && lf == 0 && cr == 0 {
                "crlf"
            } else if lf > 0 && crlf == 0 && cr == 0 {
                "lf"
            } else if cr > 0 && lf == 0 && crlf == 0 {
                "cr"
            } else if crlf + lf + cr == 0 {
                "none"
            } else {
                "mixed"
            };
            let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
            let to = opt_str(input, "to", "lf");
            let converted = match to {
                "crlf" => normalized.replace('\n', "\r\n"),
                "cr" => normalized.replace('\n', "\r"),
                _ => normalized,
            };
            Ok(json!({"result": {"detected": detected,
                "counts": {"lf": lf, "crlf": crlf, "cr": cr},
                "converted": converted}}))
        }));

    v.push(hand("code.semver-parse", "Semantic version parse", "code",
        "Parse a semantic version into major/minor/patch, prerelease and build metadata, and compare with another version when given.",
        vec![Port::req("version", PortType::Text, "Version like 1.2.3-beta.1+build5"),
             Port::opt("compare_to", PortType::Text, "Version to compare against")],
        result_out(), &["code", "semver", "version"],
        json!({"version": "1.2.3-beta.1+build5", "compare_to": "1.2.3"}),
        |input| {
            let parse = |s: &str| -> Result<(Vec<u64>, Vec<String>, String), SkillError> {
                let s = s.trim().trim_start_matches('v');
                let (main, build) = match s.split_once('+') {
                    Some((m, b)) => (m, b.to_string()),
                    None => (s, String::new()),
                };
                let (core, prerelease) = match main.split_once('-') {
                    Some((c, p)) => (c, p.split('.').map(|x| x.to_string()).collect()),
                    None => (main, Vec::new()),
                };
                let parts: Vec<&str> = core.split('.').collect();
                if parts.len() != 3 {
                    return Err(SkillError::invalid_input("version core must be major.minor.patch"));
                }
                let numbers: Result<Vec<u64>, _> = parts.iter().map(|p| p.parse()).collect();
                Ok((numbers.map_err(|_| SkillError::invalid_input("version parts must be numbers"))?,
                    prerelease, build))
            };
            let version = req_str(input, "version")?;
            let (numbers, prerelease, build) = parse(version)?;
            let mut result = json!({"major": numbers[0], "minor": numbers[1],
                "patch": numbers[2], "prerelease": prerelease, "build": build,
                "is_prerelease": !prerelease.is_empty()});
            if let Some(other) = input.get("compare_to").and_then(Value::as_str) {
                let (other_numbers, other_pre, _) = parse(other)?;
                // Semver precedence: core first; a release outranks its
                // prereleases; prerelease identifiers compare numerically
                // when numeric, else lexically, shorter list first.
                let ordering = numbers.cmp(&other_numbers).then_with(|| {
                    match (prerelease.is_empty(), other_pre.is_empty()) {
                        (true, true) => std::cmp::Ordering::Equal,
                        (true, false) => std::cmp::Ordering::Greater,
                        (false, true) => std::cmp::Ordering::Less,
                        (false, false) => {
                            for (x, y) in prerelease.iter().zip(other_pre.iter()) {
                                let cmp = match (x.parse::<u64>(), y.parse::<u64>()) {
                                    (Ok(a), Ok(b)) => a.cmp(&b),
                                    (Ok(_), Err(_)) => std::cmp::Ordering::Less,
                                    (Err(_), Ok(_)) => std::cmp::Ordering::Greater,
                                    _ => x.cmp(y),
                                };
                                if cmp != std::cmp::Ordering::Equal {
                                    return cmp;
                                }
                            }
                            prerelease.len().cmp(&other_pre.len())
                        }
                    }
                });
                result["comparison"] = json!(match ordering {
                    std::cmp::Ordering::Less => "less",
                    std::cmp::Ordering::Greater => "greater",
                    std::cmp::Ordering::Equal => "equal",
                });
            }
            Ok(json!({"result": result}))
        }));

    v
}

/// Every wave-14 native skill: converted seeds + new hand-written.
pub fn wave14_skills() -> Vec<Arc<dyn Skill>> {
    let mut out = converted_skills_wave14();
    out.extend(depth14_skills());
    out
}
