//! Wave 18 skills depth: the last 18 descriptor-only seeds
//! converted to native tested skills as summarized, stronger
//! compatible equivalents (owner rule, 2026-12-23: where exact
//! addition is incompatible, build the most compatible stronger
//! equivalent instead of leaving the capability empty).
//!
//! Honesty rule (unchanged, now load-bearing): every skill here
//! computes a real native core over caller-supplied data --
//! selection, validation, planning, parsing, scoring, document
//! authoring -- and its result carries explicit flags for the
//! engine step it did NOT perform (`network_performed: false`,
//! `rendered: false`, `recognized: false`, `sent: false`, ...).
//! No result claims a download happened, speech was recognised or
//! synthesised, a model answered, a host was scanned, or a chat
//! was contacted. The live engine step stays with the owning
//! section adapter; these native cores are what the agent can run
//! and verify standalone before/after that step.
//!
//! Converted (18): media.ingest, media.transcribe-cpp,
//! media.remotion-render, media.transcribe-fast, media.musetalk,
//! media.whisperx, media.kokoro-tts, media.render, gateway.chat,
//! gateway.models, website.chat, website.sites,
//! website.snapshot, news.fetch, scanner.scan, telegram.status,
//! telegram.chats, core.status. After this wave the default
//! registry has zero descriptor-only skills.

use crate::native::{descriptor, fmt_srt_time, fmt_vtt_time, round3, sentences};
use crate::{ClosureSkill, Port, PortType, Skill, SkillDescriptor, SkillError};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::sync::Arc;

fn skill(
    d: SkillDescriptor,
    f: impl Fn(&Value) -> Result<Value, SkillError> + Send + Sync + 'static,
) -> Arc<dyn Skill> {
    Arc::new(ClosureSkill::new(d, f))
}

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
        vec![Port::req(
            "args",
            PortType::Json,
            "Arguments object (documented in the description)",
        )],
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
fn req_str<'a>(a: &'a Map<String, Value>, field: &str) -> Result<&'a str, SkillError> {
    a.get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| SkillError::invalid_input(format!("args.{field} must be a non-empty string")))
}
fn a_f64(a: &Map<String, Value>, field: &str, default: f64) -> f64 {
    a.get(field).and_then(Value::as_f64).unwrap_or(default)
}
fn a_bool(a: &Map<String, Value>, field: &str, default: bool) -> bool {
    a.get(field).and_then(Value::as_bool).unwrap_or(default)
}
fn a_arr<'a>(a: &'a Map<String, Value>, field: &str) -> &'a [Value] {
    a.get(field).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}
fn items(a: &Map<String, Value>, fields: &[&str]) -> Result<Vec<Value>, SkillError> {
    for f in fields {
        if let Some(v) = a.get(*f).and_then(Value::as_array) {
            if !v.is_empty() {
                return Ok(v.clone());
            }
        }
    }
    Err(SkillError::invalid_input(format!(
        "args needs a non-empty array in one of: {}",
        fields.join(", ")
    )))
}

/// Standard honest result envelope: computed native core plus the
/// explicit not-performed flags for the remaining engine step.
fn native(kind: &str, engine_step: &str, extra: Value) -> Value {
    let mut result = Map::new();
    result.insert("kind".into(), json!(kind));
    result.insert("native_core".into(), json!(true));
    result.insert("engine_step".into(), json!(engine_step));
    if let Value::Object(extra) = extra {
        for (k, v) in extra {
            result.insert(k, v);
        }
    }
    json!({ "result": Value::Object(result) })
}

fn slug(text: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            out.extend(ch.to_lowercase());
            dash = false;
        } else if !out.is_empty() && !dash {
            out.push('-');
            dash = true;
        }
    }
    out.trim_matches('-').chars().take(80).collect()
}

/// Split an http(s) URL into (scheme, host, path). Rejects other
/// schemes, embedded credentials, and empty hosts: an ingest/fetch
/// plan must never smuggle a credential or a local scheme.
fn parse_http_url(url: &str) -> Result<(String, String, String), SkillError> {
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| SkillError::invalid_input("url must be an absolute http(s) URL"))?;
    if scheme != "http" && scheme != "https" {
        return Err(SkillError::invalid_input(format!(
            "url scheme '{scheme}' refused: only http/https"
        )));
    }
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if authority.contains('@') {
        return Err(SkillError::invalid_input(
            "url with embedded credentials refused",
        ));
    }
    let host = authority.split(':').next().unwrap_or("").to_lowercase();
    if host.is_empty() || host.contains(char::is_whitespace) {
        return Err(SkillError::invalid_input("url host is empty or invalid"));
    }
    Ok((scheme.to_string(), host, path.to_string()))
}

fn is_private_host(host: &str) -> bool {
    if host == "localhost" || host.ends_with(".local") || host == "::1" {
        return true;
    }
    let parts: Vec<u8> = host.split('.').filter_map(|p| p.parse().ok()).collect();
    if parts.len() == 4 {
        return parts[0] == 10
            || parts[0] == 127
            || (parts[0] == 192 && parts[1] == 168)
            || (parts[0] == 172 && (16..=31).contains(&parts[1]))
            || (parts[0] == 169 && parts[1] == 254);
    }
    false
}

/// Timed segment rows shared by the speech skills: supplied
/// `{start_s|start, end_s|end, text, confidence?, speaker?}`.
struct Segment {
    start: f64,
    end: f64,
    text: String,
    confidence: Option<f64>,
    speaker: Option<String>,
}

fn segments_from(a: &Map<String, Value>) -> Result<Vec<Segment>, SkillError> {
    let raw = items(a, &["segments", "cues", "words"])?;
    let mut out = Vec::new();
    for (i, s) in raw.iter().enumerate() {
        let start = s
            .get("start_s")
            .or_else(|| s.get("start"))
            .and_then(Value::as_f64);
        let end = s.get("end_s").or_else(|| s.get("end")).and_then(Value::as_f64);
        let text = s
            .get("text")
            .or_else(|| s.get("word"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        match (start, end) {
            (Some(start), Some(end)) if end > start && start >= 0.0 && !text.is_empty() => {
                out.push(Segment {
                    start,
                    end,
                    text,
                    confidence: s.get("confidence").and_then(Value::as_f64),
                    speaker: s
                        .get("speaker")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                });
            }
            _ => {
                return Err(SkillError::invalid_input(format!(
                    "segment {i} needs 0 <= start_s < end_s and non-empty text"
                )))
            }
        }
    }
    out.sort_by(|x, y| x.start.total_cmp(&y.start));
    Ok(out)
}

fn segment_rows(segments: &[Segment]) -> Vec<Value> {
    segments
        .iter()
        .map(|s| {
            json!({"start_s": round3(s.start), "end_s": round3(s.end),
                   "duration_s": round3(s.end - s.start), "text": s.text,
                   "confidence": s.confidence.map(round3),
                   "speaker": s.speaker})
        })
        .collect()
}

fn srt_of(segments: &[Segment]) -> String {
    let mut out = String::new();
    for (i, s) in segments.iter().enumerate() {
        out.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            i + 1,
            fmt_srt_time(s.start),
            fmt_srt_time(s.end),
            s.text
        ));
    }
    out
}

fn vtt_of(segments: &[Segment]) -> String {
    let mut out = String::from("WEBVTT\n\n");
    for s in segments {
        out.push_str(&format!(
            "{} --> {}\n{}\n\n",
            fmt_vtt_time(s.start),
            fmt_vtt_time(s.end),
            s.text
        ));
    }
    out
}

fn mean_confidence(segments: &[Segment]) -> Option<f64> {
    let vals: Vec<f64> = segments.iter().filter_map(|s| s.confidence).collect();
    if vals.is_empty() {
        None
    } else {
        Some(round3(vals.iter().sum::<f64>() / vals.len() as f64))
    }
}

/// Website-model site ids, mirroring the MCP surface
/// (`WEBSITE_SITE_IDS` in the unified binary): update together.
pub const WEBSITE_SITE_IDS: &[&str] = &[
    "duckai", "gemma", "deepseek", "g4f", "askai", "t3-chat", "infinall", "arena",
];

/// Ids converted from engine-driven seeds to native in wave 18.
/// `seed.rs` filters these (and the wave-12..17 lists) out of the
/// engine seed list; after this wave no descriptor-only seed
/// remains in the default registry.
pub const CONVERTED_TO_NATIVE_WAVE18: &[&str] = &[
    "media.ingest",
    "media.transcribe-cpp",
    "media.remotion-render",
    "media.transcribe-fast",
    "media.musetalk",
    "media.whisperx",
    "media.kokoro-tts",
    "media.render",
    "gateway.chat",
    "gateway.models",
    "website.chat",
    "website.sites",
    "website.snapshot",
    "news.fetch",
    "scanner.scan",
    "telegram.status",
    "telegram.chats",
    "core.status",
];

const SPEECH: &str = "media/speech-captions";

fn example_segments() -> Value {
    json!({"language": "en", "segments": [
        {"start_s": 0.0, "end_s": 2.0, "text": "Welcome to the shop", "confidence": 0.96, "speaker": "A"},
        {"start_s": 2.2, "end_s": 5.0, "text": "Today we count the stock", "confidence": 0.88, "speaker": "A"},
        {"start_s": 5.4, "end_s": 7.0, "text": "um noise", "confidence": 0.31, "speaker": "B"}]})
}

pub fn wave18_skills() -> Vec<Arc<dyn Skill>> {
    let mut v: Vec<Arc<dyn Skill>> = Vec::new();

    // -- media.ingest: validated download plan + format selection --
    v.push(skill(
        converted("media.ingest", "Ingest plan and format selection", "media/media-management",
            "Native equivalent: validate args.url (http/https only, credentials and private hosts refused unless args.allow_private), select the best format from supplied args.formats under args.max_height / args.max_bytes / args.prefer_codec, and author the yt-dlp argv + output filename. Downloading stays the media engine step: downloaded/network_performed are false.",
            &["media", "ingest", "download-plan", "yt-dlp"],
            json!({"url": "https://videos.example.com/watch?v=shop-tour", "title": "Shop Tour!",
                   "max_height": 720,
                   "formats": [
                       {"id": "18", "height": 360, "ext": "mp4", "vcodec": "avc1", "filesize": 9000000},
                       {"id": "22", "height": 720, "ext": "mp4", "vcodec": "avc1", "filesize": 24000000},
                       {"id": "137", "height": 1080, "ext": "mp4", "vcodec": "avc1", "filesize": 60000000}]})),
        |input| {
            let a = args(input)?;
            let url = req_str(a, "url")?;
            let (scheme, host, _path) = parse_http_url(url)?;
            if is_private_host(&host) && !a_bool(a, "allow_private", false) {
                return Err(SkillError::invalid_input(format!(
                    "host '{host}' is private/loopback; pass allow_private=true only for your own local source"
                )));
            }
            let max_height = a_f64(a, "max_height", 1080.0);
            let max_bytes = a.get("max_bytes").and_then(Value::as_f64);
            let prefer = a_str(a, "prefer_codec", "");
            let mut candidates: Vec<Value> = a_arr(a, "formats")
                .iter()
                .filter(|f| f.get("height").and_then(Value::as_f64).unwrap_or(0.0) <= max_height)
                .filter(|f| match (max_bytes, f.get("filesize").and_then(Value::as_f64)) {
                    (Some(cap), Some(size)) => size <= cap,
                    _ => true,
                })
                .cloned()
                .collect();
            // Best = tallest, then preferred codec, then smallest file.
            candidates.sort_by(|x, y| {
                let hx = x.get("height").and_then(Value::as_f64).unwrap_or(0.0);
                let hy = y.get("height").and_then(Value::as_f64).unwrap_or(0.0);
                hy.total_cmp(&hx)
                    .then_with(|| {
                        let px = !prefer.is_empty()
                            && x.get("vcodec").and_then(Value::as_str).unwrap_or("").starts_with(prefer);
                        let py = !prefer.is_empty()
                            && y.get("vcodec").and_then(Value::as_str).unwrap_or("").starts_with(prefer);
                        py.cmp(&px)
                    })
                    .then_with(|| {
                        let sx = x.get("filesize").and_then(Value::as_f64).unwrap_or(f64::MAX);
                        let sy = y.get("filesize").and_then(Value::as_f64).unwrap_or(f64::MAX);
                        sx.total_cmp(&sy)
                    })
            });
            let chosen = candidates.first().cloned();
            let title = a_str(a, "title", "ingest");
            let ext = chosen
                .as_ref()
                .and_then(|f| f.get("ext"))
                .and_then(Value::as_str)
                .unwrap_or("mp4");
            let filename = format!("{}.{}", slug(title), ext);
            let format_id = chosen
                .as_ref()
                .and_then(|f| f.get("id"))
                .and_then(Value::as_str)
                .unwrap_or("best")
                .to_string();
            Ok(native("ingest-plan",
                "Fetching bytes over the network (yt-dlp in the media section) is the engine step; this native skill only validates, selects and plans.",
                json!({"downloaded": false, "network_performed": false,
                       "scheme": scheme, "host": host, "url": url,
                       "chosen_format": chosen, "candidate_count": candidates.len(),
                       "output_filename": filename,
                       "argv": ["yt-dlp", "--no-playlist", "-f", format_id,
                                "-o", filename, url]})))
        }));

    // -- speech recognition cores over supplied segments -----------
    v.push(skill(
        converted("media.transcribe-cpp", "Transcript post-processing (whisper.cpp shape)", SPEECH,
            "Native equivalent: post-process supplied whisper.cpp-shaped args.segments - confidence floor (args.min_confidence, default 0.5), merge neighbours closer than args.merge_gap_s (default 0.4), emit transcript text + SRT + WebVTT + stats. Recognising audio stays the engine step: recognized is false.",
            &["media", "transcribe", "whisper", "subtitles"], example_segments()),
        |input| {
            let a = args(input)?;
            let floor = a_f64(a, "min_confidence", 0.5).clamp(0.0, 1.0);
            let gap = a_f64(a, "merge_gap_s", 0.4).max(0.0);
            let all = segments_from(a)?;
            let kept: Vec<Segment> = all
                .into_iter()
                .filter(|s| s.confidence.map(|c| c >= floor).unwrap_or(true))
                .collect();
            let dropped = segments_from(a)?.len() - kept.len();
            let mut merged: Vec<Segment> = Vec::new();
            for seg in kept {
                match merged.last_mut() {
                    Some(last) if seg.start - last.end <= gap && seg.speaker == last.speaker => {
                        last.end = seg.end;
                        last.text = format!("{} {}", last.text, seg.text);
                        last.confidence = match (last.confidence, seg.confidence) {
                            (Some(x), Some(y)) => Some((x + y) / 2.0),
                            (x, y) => x.or(y),
                        };
                    }
                    _ => merged.push(seg),
                }
            }
            Ok(native("transcript-postprocess",
                "Speech recognition itself (whisper.cpp over audio) is the engine step; segments here are caller-supplied.",
                json!({"recognized": false, "language": a_str(a, "language", "und"),
                       "segments": segment_rows(&merged), "dropped_low_confidence": dropped,
                       "transcript": merged.iter().map(|s| s.text.as_str()).collect::<Vec<_>>().join(" "),
                       "srt": srt_of(&merged), "vtt": vtt_of(&merged),
                       "mean_confidence": mean_confidence(&merged),
                       "duration_s": merged.last().map(|s| round3(s.end)).unwrap_or(0.0)})))
        }));

    v.push(skill(
        converted("media.transcribe-fast", "Fast transcript chunking and stats", SPEECH,
            "Native equivalent: chunk supplied args.segments into caption-sized cues (args.max_chars default 84, args.max_cue_s default 6) by splitting long segments proportionally, with words-per-minute and coverage stats. Recognition stays the engine step: recognized is false.",
            &["media", "transcribe", "captions", "chunking"], example_segments()),
        |input| {
            let a = args(input)?;
            let max_chars = (a_f64(a, "max_chars", 84.0) as usize).clamp(10, 500);
            let max_cue = a_f64(a, "max_cue_s", 6.0).clamp(0.5, 60.0);
            let segments = segments_from(a)?;
            let mut cues: Vec<Segment> = Vec::new();
            for seg in &segments {
                let words: Vec<&str> = seg.text.split_whitespace().collect();
                let total_chars = seg.text.chars().count().max(1) as f64;
                let mut chunk: Vec<&str> = Vec::new();
                let mut chunk_chars = 0usize;
                let mut consumed = 0usize; // chars already placed
                let span = seg.end - seg.start;
                let flush = |chunk: &mut Vec<&str>, consumed: &mut usize, cues: &mut Vec<Segment>| {
                    if chunk.is_empty() {
                        return;
                    }
                    let text = chunk.join(" ");
                    let n = text.chars().count();
                    let start = seg.start + span * (*consumed as f64 / total_chars);
                    let end = seg.start + span * ((*consumed + n) as f64 / total_chars);
                    cues.push(Segment {
                        start,
                        end: end.max(start + 0.1),
                        text,
                        confidence: seg.confidence,
                        speaker: seg.speaker.clone(),
                    });
                    *consumed += n + 1;
                    chunk.clear();
                };
                for word in words {
                    let add = word.chars().count() + usize::from(!chunk.is_empty());
                    let est_s = span * ((chunk_chars + add) as f64 / total_chars);
                    if !chunk.is_empty() && (chunk_chars + add > max_chars || est_s > max_cue) {
                        flush(&mut chunk, &mut consumed, &mut cues);
                        chunk_chars = 0;
                    }
                    chunk_chars += word.chars().count() + usize::from(!chunk.is_empty());
                    chunk.push(word);
                }
                flush(&mut chunk, &mut consumed, &mut cues);
            }
            let speech_s: f64 = segments.iter().map(|s| s.end - s.start).sum();
            let words: usize = segments.iter().map(|s| s.text.split_whitespace().count()).sum();
            Ok(native("transcript-chunking",
                "Fast recognition over audio is the engine step; segments here are caller-supplied.",
                json!({"recognized": false, "cues": segment_rows(&cues),
                       "cue_count": cues.len(), "srt": srt_of(&cues),
                       "speech_s": round3(speech_s), "words": words,
                       "words_per_minute": if speech_s > 0.0 { round3(words as f64 * 60.0 / speech_s) } else { 0.0 },
                       "mean_confidence": mean_confidence(&segments)})))
        }));

    v.push(skill(
        converted("media.whisperx", "Word alignment and diarization summary", SPEECH,
            "Native equivalent: align supplied args.words (or segments) into speaker turns, per-speaker talk time/share, overlap detection and an SRT with speaker labels. Forced alignment and diarization over audio stay engine steps: recognized/diarized are false.",
            &["media", "whisperx", "diarization", "alignment"], example_segments()),
        |input| {
            let a = args(input)?;
            let segments = segments_from(a)?;
            let mut turns: Vec<Value> = Vec::new();
            let mut talk: BTreeMap<String, f64> = BTreeMap::new();
            let mut overlaps = 0usize;
            for (i, seg) in segments.iter().enumerate() {
                let speaker = seg.speaker.clone().unwrap_or_else(|| "SPEAKER_00".into());
                *talk.entry(speaker.clone()).or_default() += seg.end - seg.start;
                if i > 0 && seg.start < segments[i - 1].end {
                    overlaps += 1;
                }
                match turns.last_mut() {
                    Some(last) if last["speaker"].as_str() == Some(speaker.as_str())
                        && seg.start - last["end_s"].as_f64().unwrap_or(0.0) <= 0.5 =>
                    {
                        last["end_s"] = json!(round3(seg.end));
                        let prev = last["text"].as_str().unwrap_or("").to_string();
                        last["text"] = json!(format!("{prev} {}", seg.text));
                    }
                    _ => turns.push(json!({"speaker": speaker, "start_s": round3(seg.start),
                                            "end_s": round3(seg.end), "text": seg.text})),
                }
            }
            let total: f64 = talk.values().sum();
            let speakers: Vec<Value> = talk
                .iter()
                .map(|(name, secs)| {
                    json!({"speaker": name, "talk_s": round3(*secs),
                           "share": if total > 0.0 { round3(secs / total) } else { 0.0 }})
                })
                .collect();
            let labelled: Vec<Segment> = segments
                .iter()
                .map(|s| Segment {
                    start: s.start,
                    end: s.end,
                    text: format!("[{}] {}", s.speaker.as_deref().unwrap_or("SPEAKER_00"), s.text),
                    confidence: s.confidence,
                    speaker: s.speaker.clone(),
                })
                .collect();
            Ok(native("alignment-diarization-summary",
                "Forced alignment and speaker diarization over audio are engine steps; timings/speakers here are caller-supplied.",
                json!({"recognized": false, "diarized": false, "turns": turns,
                       "speakers": speakers, "overlap_count": overlaps,
                       "srt": srt_of(&labelled),
                       "mean_confidence": mean_confidence(&segments)})))
        }));

    // -- musetalk / kokoro: speech synthesis planning --------------
    v.push(skill(
        converted("media.musetalk", "Lip-sync viseme timeline plan", SPEECH,
            "Native equivalent: build a frame-accurate viseme/mouth-openness timeline from supplied timed args.segments at args.fps (default 25), with per-frame openness samples for the talking-head compositor. Face synthesis/rendering stays the engine step: rendered/synthesized are false.",
            &["media", "musetalk", "lip-sync", "viseme"], example_segments()),
        |input| {
            let a = args(input)?;
            let fps = a_f64(a, "fps", 25.0).clamp(1.0, 120.0);
            let segments = segments_from(a)?;
            // Vowel-heavy text opens the mouth more; a deterministic
            // proxy curve, labelled as a plan, not a measurement.
            let openness = |text: &str| -> f64 {
                let letters: Vec<char> = text.chars().filter(|c| c.is_ascii_alphabetic()).collect();
                if letters.is_empty() {
                    return 0.0;
                }
                let vowels = letters
                    .iter()
                    .filter(|c| "aeiouAEIOU".contains(**c))
                    .count();
                (0.25 + 0.75 * (vowels as f64 / letters.len() as f64) * 2.0).min(1.0)
            };
            let mut frames: Vec<Value> = Vec::new();
            for seg in &segments {
                let open = openness(&seg.text);
                let first = (seg.start * fps).floor() as u64;
                let last = (seg.end * fps).ceil() as u64;
                for frame in first..last {
                    let t = frame as f64 / fps;
                    // Ease in/out at segment edges.
                    let edge = ((t - seg.start) / 0.12).min((seg.end - t) / 0.12).clamp(0.0, 1.0);
                    frames.push(json!({"frame": frame, "t_s": round3(t),
                                       "mouth_open": round3(open * edge),
                                       "viseme": if open * edge > 0.66 { "open" }
                                                 else if open * edge > 0.33 { "mid" } else { "closed" }}));
                }
            }
            let duration = segments.last().map(|s| s.end).unwrap_or(0.0);
            Ok(native("lip-sync-plan",
                "Talking-head synthesis and compositing are engine steps; this is the timing/viseme plan only.",
                json!({"rendered": false, "synthesized": false, "fps": fps,
                       "duration_s": round3(duration),
                       "total_frames": (duration * fps).ceil() as u64,
                       "frames": frames})))
        }));

    v.push(skill(
        converted("media.kokoro-tts", "TTS narration plan (Kokoro shape)", SPEECH,
            "Native equivalent: plan Kokoro-shaped synthesis from args.text - sentence chunking under args.max_chars (default 240), SSML document, per-chunk duration estimate at args.words_per_minute (default 150) and voice/speed validation. Audio synthesis stays the engine step: synthesized is false, audio is null.",
            &["media", "tts", "kokoro", "narration", "ssml"],
            json!({"text": "Welcome to the shop. Today we count the stock and check the totals. Then we print the daily report for the owner.",
                   "voice": "af_heart", "speed": 1.0, "max_chars": 60})),
        |input| {
            let a = args(input)?;
            let text = req_str(a, "text")?;
            let voice = a_str(a, "voice", "af_heart");
            if voice.is_empty()
                || !voice.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
            {
                return Err(SkillError::invalid_input(
                    "args.voice must be a lowercase voice id like af_heart",
                ));
            }
            let speed = a_f64(a, "speed", 1.0);
            if !(0.5..=2.0).contains(&speed) {
                return Err(SkillError::invalid_input("args.speed must be within 0.5..=2.0"));
            }
            let max_chars = (a_f64(a, "max_chars", 240.0) as usize).clamp(20, 2000);
            let wpm = a_f64(a, "words_per_minute", 150.0).clamp(60.0, 300.0) * speed;
            let mut chunks: Vec<String> = Vec::new();
            for sentence in sentences(text) {
                // Hard-split over-long sentences on word boundaries.
                let mut rest = sentence.as_str();
                while rest.chars().count() > max_chars {
                    // Byte index just past the max_chars-th char.
                    // The no-space fallback must be this boundary,
                    // not `max_chars` bytes, which lands inside a
                    // multibyte char and panics on split_at.
                    let window_end = rest
                        .char_indices()
                        .nth(max_chars)
                        .map(|(i, _)| i)
                        .unwrap_or(rest.len());
                    let cut = rest[..window_end]
                        .rfind(' ')
                        .filter(|&at| at > 0)
                        .unwrap_or(window_end);
                    let (head, tail) = rest.split_at(cut);
                    chunks.push(head.trim().to_string());
                    rest = tail.trim_start();
                }
                if !rest.trim().is_empty() {
                    chunks.push(rest.trim().to_string());
                }
            }
            let mut at = 0.0f64;
            let rows: Vec<Value> = chunks
                .iter()
                .map(|chunk| {
                    let words = chunk.split_whitespace().count() as f64;
                    let dur = words * 60.0 / wpm + 0.25; // sentence pause
                    let row = json!({"text": chunk, "chars": chunk.chars().count(),
                                     "start_s": round3(at), "duration_s": round3(dur)});
                    at += dur;
                    row
                })
                .collect();
            let ssml = format!(
                "<speak><voice name=\"{voice}\"><prosody rate=\"{}%\">{}</prosody></voice></speak>",
                (speed * 100.0).round() as i64,
                chunks
                    .iter()
                    .map(|c| c.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;"))
                    .collect::<Vec<_>>()
                    .join(" <break time=\"250ms\"/> ")
            );
            Ok(native("tts-plan",
                "Waveform synthesis (Kokoro model) is the engine step; this native skill plans chunks, timing and SSML only.",
                json!({"synthesized": false, "audio": null, "voice": voice,
                       "speed": speed, "chunks": rows, "chunk_count": chunks.len(),
                       "estimated_duration_s": round3(at), "ssml": ssml})))
        }));

    // -- remotion / render: composition + render planning ----------
    v.push(skill(
        converted("media.remotion-render", "Remotion composition authoring", "media/animation-motion",
            "Native equivalent: author a Remotion-shaped composition document from args.scenes (durationInFrames from args.fps, per-scene Sequence ranges, props) plus the render argv. Remotion is licence-gated and rendering stays an engine step: rendered/launched are false.",
            &["media", "remotion", "composition", "react"],
            json!({"title": "Shop Promo", "fps": 30, "width": 1080, "height": 1920,
                   "scenes": [{"name": "Hook", "duration_s": 2, "text": "Fresh stock daily"},
                              {"name": "Offer", "duration_s": 3, "text": "Best prices in town"}]})),
        |input| {
            let a = args(input)?;
            let scenes = items(a, &["scenes"])?;
            let fps = a_f64(a, "fps", 30.0).clamp(1.0, 120.0);
            let mut at = 0u64;
            let mut sequences: Vec<Value> = Vec::new();
            for (i, scene) in scenes.iter().enumerate() {
                let dur_s = scene.get("duration_s").and_then(Value::as_f64).unwrap_or(0.0);
                if dur_s <= 0.0 {
                    return Err(SkillError::invalid_input(format!(
                        "scene {i} needs duration_s > 0"
                    )));
                }
                let frames = (dur_s * fps).round() as u64;
                sequences.push(json!({
                    "name": scene.get("name").and_then(Value::as_str).unwrap_or("Scene"),
                    "from": at, "durationInFrames": frames,
                    "props": {"text": scene.get("text").and_then(Value::as_str).unwrap_or("")}}));
                at += frames;
            }
            let title = a_str(a, "title", "Composition");
            let comp_id = slug(title);
            Ok(native("remotion-composition",
                "Rendering with Remotion (licence-gated) is the engine step; this native skill authors the composition document only.",
                json!({"rendered": false, "launched": false,
                       "composition": {"id": comp_id, "fps": fps,
                           "width": a_f64(a, "width", 1920.0) as u64,
                           "height": a_f64(a, "height", 1080.0) as u64,
                           "durationInFrames": at, "sequences": sequences},
                       "duration_s": round3(at as f64 / fps),
                       "argv": ["npx", "remotion", "render", comp_id,
                                format!("{comp_id}.mp4")]})))
        }));

    v.push(skill(
        converted("media.render", "Render plan and filter graph", "media/core-engine",
            "Native equivalent: build the ffmpeg render plan from supplied args.clips - concat filter graph, argv, total duration and bitrate/size estimate for args.preset (draft/standard/high). Encoding pixels stays the engine step: rendered is false.",
            &["media", "render", "ffmpeg", "filter-graph"],
            json!({"preset": "standard", "width": 1280, "height": 720, "fps": 25,
                   "clips": [{"source": "intro.mp4", "start_s": 0, "end_s": 4},
                             {"source": "main.mp4", "start_s": 10, "end_s": 25}]})),
        |input| {
            let a = args(input)?;
            let clips = items(a, &["clips", "segments"])?;
            let preset = a_str(a, "preset", "standard");
            let (crf, kbps) = match preset {
                "draft" => (28, 1500),
                "standard" => (23, 4500),
                "high" => (18, 9000),
                other => {
                    return Err(SkillError::invalid_input(format!(
                        "args.preset '{other}' unknown: draft, standard or high"
                    )))
                }
            };
            let width = a_f64(a, "width", 1920.0) as u64;
            let height = a_f64(a, "height", 1080.0) as u64;
            let fps = a_f64(a, "fps", 25.0).clamp(1.0, 120.0);
            let mut argv: Vec<String> = vec!["ffmpeg".into(), "-y".into()];
            let mut graph_parts: Vec<String> = Vec::new();
            let mut concat_inputs = String::new();
            let mut total = 0.0f64;
            for (i, clip) in clips.iter().enumerate() {
                let source = clip
                    .get("source")
                    .or_else(|| clip.get("path"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| SkillError::invalid_input(format!("clip {i} needs source")))?;
                let start = clip.get("start_s").and_then(Value::as_f64).unwrap_or(0.0);
                let end = clip.get("end_s").and_then(Value::as_f64).unwrap_or(start);
                if end <= start {
                    return Err(SkillError::invalid_input(format!(
                        "clip {i} needs end_s > start_s"
                    )));
                }
                total += end - start;
                argv.push("-ss".into());
                argv.push(format!("{start}"));
                argv.push("-to".into());
                argv.push(format!("{end}"));
                argv.push("-i".into());
                argv.push(source.to_string());
                graph_parts.push(format!(
                    "[{i}:v]scale={width}:{height}:force_original_aspect_ratio=decrease,\
                     pad={width}:{height}:(ow-iw)/2:(oh-ih)/2,fps={fps},setsar=1[v{i}];\
                     [{i}:a]aresample=48000[a{i}]"
                ));
                concat_inputs.push_str(&format!("[v{i}][a{i}]"));
            }
            let graph = format!(
                "{};{}concat=n={}:v=1:a=1[vout][aout]",
                graph_parts.join(";"),
                concat_inputs,
                clips.len()
            );
            let output = a_str(a, "output", "render.mp4").to_string();
            argv.extend([
                "-filter_complex".into(), graph.clone(),
                "-map".into(), "[vout]".into(), "-map".into(), "[aout]".into(),
                "-c:v".into(), "libx264".into(), "-crf".into(), crf.to_string(),
                "-c:a".into(), "aac".into(), output.clone(),
            ]);
            Ok(native("render-plan",
                "Encoding with ffmpeg is the engine step; this native skill builds and validates the plan only.",
                json!({"rendered": false, "preset": preset, "crf": crf,
                       "filter_graph": graph, "argv": argv, "output": output,
                       "total_duration_s": round3(total),
                       "estimated_bytes": (total * kbps as f64 * 1000.0 / 8.0) as u64,
                       "estimate_basis": "preset bitrate heuristic, not a measured encode"})))
        }));

    // -- gateway ----------------------------------------------------
    v.push(skill(
        converted("gateway.chat", "Gateway chat routing and request authoring", "gateway",
            "Native equivalent: route a chat request over supplied args.models (capability args.needs, health, cost) and author the OpenAI-shaped request payload with a token/cost budget estimate; a supplied args.response is validated and its text/usage extracted. Sending stays the gateway engine step: sent is false.",
            &["gateway", "chat", "routing", "model"],
            json!({"prompt": "Summarise the daily sales", "needs": ["chat"],
                   "max_cost_micro_usd": 5000,
                   "models": [
                       {"id": "fast-small", "capabilities": ["chat"], "healthy": true,
                        "input_micro_usd_per_1k": 100, "output_micro_usd_per_1k": 200},
                       {"id": "deep-large", "capabilities": ["chat", "reasoning"], "healthy": true,
                        "input_micro_usd_per_1k": 900, "output_micro_usd_per_1k": 1800}]})),
        |input| {
            let a = args(input)?;
            let prompt = req_str(a, "prompt")?;
            let needs: Vec<&str> = a_arr(a, "needs").iter().filter_map(Value::as_str).collect();
            let max_cost = a.get("max_cost_micro_usd").and_then(Value::as_f64);
            let est_in = (prompt.chars().count() as f64 / 4.0).ceil().max(1.0);
            let est_out = a_f64(a, "max_tokens", 512.0).clamp(1.0, 200_000.0);
            let mut ranked: Vec<(f64, Value)> = Vec::new();
            for model in a_arr(a, "models") {
                let caps: Vec<&str> = model
                    .get("capabilities")
                    .and_then(Value::as_array)
                    .map(|c| c.iter().filter_map(Value::as_str).collect())
                    .unwrap_or_default();
                if !needs.iter().all(|n| caps.contains(n)) {
                    continue;
                }
                if !model.get("healthy").and_then(Value::as_bool).unwrap_or(true) {
                    continue;
                }
                let cost = est_in / 1000.0
                    * model.get("input_micro_usd_per_1k").and_then(Value::as_f64).unwrap_or(0.0)
                    + est_out / 1000.0
                        * model.get("output_micro_usd_per_1k").and_then(Value::as_f64).unwrap_or(0.0);
                if max_cost.map(|cap| cost <= cap).unwrap_or(true) {
                    ranked.push((cost, model.clone()));
                }
            }
            ranked.sort_by(|x, y| x.0.total_cmp(&y.0));
            let chosen = ranked.first().map(|(_, m)| m.clone());
            let model_id = chosen
                .as_ref()
                .and_then(|m| m.get("id"))
                .and_then(Value::as_str)
                .map(str::to_string);
            // Optional supplied response: validate + extract, never invent.
            let response = a.get("response").map(|r| {
                let text = r
                    .pointer("/choices/0/message/content")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                json!({"valid": !text.is_empty(), "text": text,
                       "usage": r.get("usage").cloned().unwrap_or(json!(null)),
                       "finish_reason": r.pointer("/choices/0/finish_reason").cloned().unwrap_or(json!(null))})
            });
            Ok(native("gateway-chat-plan",
                "Sending the request through the gateway to a provider is the engine step; routing, payload and budget here are native.",
                json!({"sent": false, "network_performed": false,
                       "chosen_model": model_id,
                       "routable": model_id.is_some(),
                       "candidates": ranked.iter().map(|(cost, m)| json!({
                           "id": m.get("id"), "estimated_cost_micro_usd": cost.round() as u64}))
                           .collect::<Vec<_>>(),
                       "estimated_input_tokens": est_in as u64,
                       "request": {"model": model_id, "max_tokens": est_out as u64,
                                   "messages": [{"role": "user", "content": prompt}]},
                       "response": response})))
        }));

    v.push(skill(
        converted("gateway.models", "Gateway model catalogue normalisation", "gateway",
            "Native equivalent: normalise a supplied args.models catalogue - dedupe by id, capability/health filtering (args.capability, args.healthy_only), cost sort and counts. Listing live providers stays the gateway engine step: listed_live is false.",
            &["gateway", "models", "catalogue"],
            json!({"capability": "chat",
                   "models": [
                       {"id": "fast-small", "capabilities": ["chat"], "healthy": true, "input_micro_usd_per_1k": 100},
                       {"id": "fast-small", "capabilities": ["chat"], "healthy": true, "input_micro_usd_per_1k": 100},
                       {"id": "vision-pro", "capabilities": ["chat", "vision"], "healthy": false, "input_micro_usd_per_1k": 700},
                       {"id": "deep-large", "capabilities": ["chat", "reasoning"], "healthy": true, "input_micro_usd_per_1k": 900}]})),
        |input| {
            let a = args(input)?;
            let capability = a.get("capability").and_then(Value::as_str);
            let healthy_only = a_bool(a, "healthy_only", false);
            let mut seen = std::collections::BTreeSet::new();
            let mut models: Vec<Value> = Vec::new();
            let mut duplicates = 0usize;
            for model in a_arr(a, "models") {
                let Some(id) = model.get("id").and_then(Value::as_str) else {
                    continue;
                };
                if !seen.insert(id.to_string()) {
                    duplicates += 1;
                    continue;
                }
                let caps: Vec<&str> = model
                    .get("capabilities")
                    .and_then(Value::as_array)
                    .map(|c| c.iter().filter_map(Value::as_str).collect())
                    .unwrap_or_default();
                if capability.map(|c| !caps.contains(&c)).unwrap_or(false) {
                    continue;
                }
                let healthy = model.get("healthy").and_then(Value::as_bool).unwrap_or(true);
                if healthy_only && !healthy {
                    continue;
                }
                models.push(json!({"id": id, "capabilities": caps, "healthy": healthy,
                    "input_micro_usd_per_1k": model.get("input_micro_usd_per_1k").cloned().unwrap_or(json!(null))}));
            }
            models.sort_by(|x, y| {
                let cx = x["input_micro_usd_per_1k"].as_f64().unwrap_or(f64::MAX);
                let cy = y["input_micro_usd_per_1k"].as_f64().unwrap_or(f64::MAX);
                cx.total_cmp(&cy)
            });
            Ok(native("gateway-model-catalogue",
                "Querying live providers for their model lists is the gateway engine step; this normalises a supplied catalogue.",
                json!({"listed_live": false, "network_performed": false,
                       "models": models, "count": models.len(),
                       "duplicates_removed": duplicates,
                       "healthy": models.iter().filter(|m| m["healthy"].as_bool().unwrap_or(false)).count()})))
        }));

    // -- website ----------------------------------------------------
    v.push(skill(
        converted("website.sites", "Website model site catalogue", "website",
            "Native equivalent: the eight website-model sites with caller-supplied state overlay (args.states: site -> mapped/signed_in/healthy), dispatchability counts and fail-closed labelling for unknown state. Probing the live browser stays the website engine step: probed_live is false.",
            &["website", "sites", "catalogue"],
            json!({"states": {"duckai": {"mapped": true, "signed_in": false, "healthy": true},
                              "arena": {"mapped": true, "signed_in": true, "healthy": true}}})),
        |input| {
            let a = args(input)?;
            let states = a.get("states").and_then(Value::as_object);
            let mut sites: Vec<Value> = Vec::new();
            let mut dispatchable = 0usize;
            for id in WEBSITE_SITE_IDS {
                let state = states.and_then(|s| s.get(*id));
                let mapped = state.and_then(|s| s.get("mapped")).and_then(Value::as_bool);
                let signed_in = state.and_then(|s| s.get("signed_in")).and_then(Value::as_bool);
                let healthy = state.and_then(|s| s.get("healthy")).and_then(Value::as_bool);
                // Fail closed: only a known mapped+healthy site is
                // dispatchable; unknown state never dispatches.
                let can = mapped == Some(true) && healthy == Some(true);
                if can {
                    dispatchable += 1;
                }
                sites.push(json!({"id": id, "mapped": mapped, "signed_in": signed_in,
                                  "healthy": healthy, "dispatchable": can,
                                  "state_known": state.is_some()}));
            }
            Ok(native("website-site-catalogue",
                "Probing the one already-open browser for live sign-in state is the website engine step.",
                json!({"probed_live": false, "sites": sites,
                       "total": WEBSITE_SITE_IDS.len(), "dispatchable": dispatchable,
                       "one_browser_rule": "one already-open browser, one tab per site, never a second browser"})))
        }));

    v.push(skill(
        converted("website.chat", "Website chat dispatch plan", "website",
            "Native equivalent: validate args.site against the eight known sites, apply fail-closed state rules from supplied args.state (unmapped/unhealthy/login-required refuse with a named reason), and author the one-browser tab dispatch plan for args.prompt. Sending in the browser stays the website engine step: sent is false, and a site refusal is never retried blindly.",
            &["website", "chat", "dispatch-plan"],
            json!({"site": "duckai", "prompt": "Draft a short shop announcement",
                   "state": {"mapped": true, "signed_in": false, "healthy": true, "login_required": false}})),
        |input| {
            let a = args(input)?;
            let site = req_str(a, "site")?;
            if !WEBSITE_SITE_IDS.contains(&site) {
                return Err(SkillError::invalid_input(format!(
                    "unknown website site '{site}': one of {}",
                    WEBSITE_SITE_IDS.join(", ")
                )));
            }
            let prompt = req_str(a, "prompt")?;
            let state = a.get("state");
            let flag = |name: &str| {
                state.and_then(|s| s.get(name)).and_then(Value::as_bool)
            };
            let refusal = if flag("mapped") != Some(true) {
                Some("site_unmapped_fail_closed")
            } else if flag("healthy") != Some(true) {
                Some("site_unhealthy_fail_closed")
            } else if flag("login_required") == Some(true) && flag("signed_in") != Some(true) {
                Some("login_required_human_sign_in")
            } else {
                None
            };
            Ok(native("website-chat-plan",
                "Typing into the site tab and reading its reply is the website engine step, in the one already-open browser.",
                json!({"sent": false, "network_performed": false, "site": site,
                       "dispatchable": refusal.is_none(), "refusal_reason": refusal,
                       "plan": {"browser": "already-open", "tab": site,
                                "prompt_chars": prompt.chars().count(),
                                "send_once": true,
                                "on_site_refusal": "record exact refusal, fail fast, never resend or bypass verification"}})))
        }));

    v.push(skill(
        converted("website.snapshot", "Accessibility snapshot analysis", "website",
            "Native equivalent: analyse a supplied accessibility-tree snapshot (args.nodes: role/name/value) - role counts, interactive elements, visible text extraction with password values redacted, truncation at args.max_nodes. Capturing the live tab stays the website engine step: captured_live is false.",
            &["website", "snapshot", "accessibility", "mapping"],
            json!({"site": "duckai", "nodes": [
                {"role": "textbox", "name": "Ask anything", "value": ""},
                {"role": "button", "name": "Send"},
                {"role": "textbox", "name": "Password", "value": "hunter2", "input_type": "password"},
                {"role": "paragraph", "name": "Welcome back"}]})),
        |input| {
            let a = args(input)?;
            let nodes = items(a, &["nodes"])?;
            let max_nodes = (a_f64(a, "max_nodes", 500.0) as usize).clamp(1, 100_000);
            let mut roles: BTreeMap<String, usize> = BTreeMap::new();
            let mut interactive: Vec<Value> = Vec::new();
            let mut texts: Vec<String> = Vec::new();
            let mut redacted = 0usize;
            for node in nodes.iter().take(max_nodes) {
                let role = node.get("role").and_then(Value::as_str).unwrap_or("generic");
                *roles.entry(role.to_string()).or_default() += 1;
                let name = node.get("name").and_then(Value::as_str).unwrap_or("");
                let is_password = node.get("input_type").and_then(Value::as_str) == Some("password")
                    || name.to_lowercase().contains("password");
                if is_password
                    && node.get("value").and_then(Value::as_str).map(|s| !s.is_empty()).unwrap_or(false)
                {
                    redacted += 1;
                }
                if matches!(role, "button" | "link" | "textbox" | "checkbox" | "combobox" | "menuitem") {
                    interactive.push(json!({"role": role, "name": name,
                        "value": if is_password { json!("[redacted]") }
                                 else { node.get("value").cloned().unwrap_or(json!(null)) }}));
                }
                if matches!(role, "paragraph" | "heading" | "text") && !name.is_empty() {
                    texts.push(name.to_string());
                }
            }
            Ok(native("snapshot-analysis",
                "Capturing the accessibility tree from the live tab is the website engine step; nodes here are caller-supplied.",
                json!({"captured_live": false, "site": a_str(a, "site", "unknown"),
                       "node_count": nodes.len().min(max_nodes),
                       "truncated": nodes.len() > max_nodes,
                       "roles": roles, "interactive": interactive,
                       "visible_text": texts.join("\n"), "values_redacted": redacted})))
        }));

    // -- news.fetch -------------------------------------------------
    v.push(skill(
        converted("news.fetch", "News feed fetch plan and document parse", "news",
            "Native equivalent: validate args.url (http/https, private hosts refused unless args.allow_private), author the fetch plan, and when args.document (RSS/Atom XML) is supplied parse + keyword-classify + dedupe its items natively. Fetching over the network stays the news engine step: fetched/network_performed are false.",
            &["news", "feed", "fetch", "rss", "atom"],
            json!({"url": "https://news.example.com/feed.xml",
                   "document": "<rss><channel><item><title>Gold prices rise in Kabul</title><link>https://news.example.com/1</link><pubDate>Wed, 23 Dec 2026 08:00:00 GMT</pubDate></item><item><title>Gold prices rise in Kabul</title><link>https://news.example.com/1</link></item><item><title>Football team wins friendly</title><link>https://news.example.com/2</link></item></channel></rss>"})),
        |input| {
            let a = args(input)?;
            let url = req_str(a, "url")?;
            let (_scheme, host, _path) = parse_http_url(url)?;
            if is_private_host(&host) && !a_bool(a, "allow_private", false) {
                return Err(SkillError::invalid_input(format!(
                    "host '{host}' is private/loopback; pass allow_private=true only for your own local feed"
                )));
            }
            let tag_text = |block: &str, tags: &[&str]| -> String {
                for tag in tags {
                    if let Some(start) = block.find(&format!("<{tag}")) {
                        if let Some(gt) = block[start..].find('>') {
                            let rest = &block[start + gt + 1..];
                            if let Some(end) = rest.find(&format!("</{tag}>")) {
                                return rest[..end]
                                    .trim()
                                    .trim_start_matches("<![CDATA[")
                                    .trim_end_matches("]]>")
                                    .trim()
                                    .to_string();
                            }
                        }
                    }
                }
                String::new()
            };
            let classify = |title: &str| -> &'static str {
                let t = title.to_lowercase();
                if ["gold", "price", "market", "trade", "bank", "currency"]
                    .iter().any(|k| t.contains(k)) {
                    "economy"
                } else if ["football", "cricket", "match", "team", "sport"]
                    .iter().any(|k| t.contains(k)) {
                    "sport"
                } else if ["rain", "snow", "weather", "flood", "drought"]
                    .iter().any(|k| t.contains(k)) {
                    "weather"
                } else if ["school", "university", "student", "exam"]
                    .iter().any(|k| t.contains(k)) {
                    "education"
                } else {
                    "general"
                }
            };
            let mut parsed_items: Vec<Value> = Vec::new();
            let mut duplicates = 0usize;
            if let Some(document) = a.get("document").and_then(Value::as_str) {
                let mut seen = std::collections::BTreeSet::new();
                for block in document.split("<item").skip(1).chain(document.split("<entry").skip(1)) {
                    let title = tag_text(block, &["title"]);
                    if title.is_empty() {
                        continue;
                    }
                    let link = {
                        let plain = tag_text(block, &["link"]);
                        if !plain.is_empty() {
                            plain
                        } else {
                            // Atom: <link href="..."/>
                            block
                                .find("href=\"")
                                .and_then(|i| block[i + 6..].find('"').map(|j| block[i + 6..i + 6 + j].to_string()))
                                .unwrap_or_default()
                        }
                    };
                    let key = format!("{}|{}", title.to_lowercase(), link);
                    if !seen.insert(key) {
                        duplicates += 1;
                        continue;
                    }
                    parsed_items.push(json!({
                        "title": title, "link": link,
                        "published": tag_text(block, &["pubDate", "published", "updated"]),
                        "category": classify(&title)}));
                }
            }
            Ok(native("news-fetch-plan",
                "Fetching the feed over the network is the news engine step; parsing/classifying a supplied document is native.",
                json!({"fetched": false, "network_performed": false, "url": url, "host": host,
                       "plan": {"method": "GET", "accept": "application/rss+xml, application/atom+xml",
                                "timeout_s": a_f64(a, "timeout_s", 15.0).clamp(1.0, 120.0),
                                "max_bytes": 2_000_000},
                       "document_supplied": a.get("document").is_some(),
                       "items": parsed_items, "item_count": parsed_items.len(),
                       "duplicates_removed": duplicates})))
        }));

    // -- scanner.scan -----------------------------------------------
    v.push(skill(
        converted("scanner.scan", "Port scan plan and finding triage", "scanner",
            "Native equivalent: validate args.target and args.ports (bounded, deduped), author the probe plan, and triage supplied args.probe_results (open ports/services) into severity-ranked findings with remediation. Probing the network stays the scanner engine step: scanned/network_performed are false, and only targets you own or are authorised to test may be probed.",
            &["scanner", "ports", "triage", "security"],
            json!({"target": "shop.example.com", "ports": [22, 80, 443, 3306, 443],
                   "probe_results": [
                       {"port": 22, "open": true, "service": "ssh"},
                       {"port": 443, "open": true, "service": "https"},
                       {"port": 3306, "open": true, "service": "mysql"}]})),
        |input| {
            let a = args(input)?;
            let target = req_str(a, "target")?;
            if target.contains(char::is_whitespace)
                || target.contains('/')
                || target.contains('@')
            {
                return Err(SkillError::invalid_input(
                    "args.target must be a bare hostname or IP, no scheme/path/credentials",
                ));
            }
            let mut ports: Vec<u64> = a_arr(a, "ports")
                .iter()
                .filter_map(Value::as_u64)
                .filter(|p| (1..=65535).contains(p))
                .collect();
            if ports.is_empty() {
                ports = vec![22, 80, 443];
            }
            ports.sort_unstable();
            ports.dedup();
            if ports.len() > 1024 {
                return Err(SkillError::invalid_input(
                    "args.ports capped at 1024 per scan plan",
                ));
            }
            let risk = |port: u64, service: &str| -> (&'static str, &'static str) {
                match (port, service) {
                    (23, _) | (_, "telnet") => ("critical", "Disable telnet; use SSH with key auth."),
                    (3306, _) | (5432, _) | (27017, _) | (6379, _) =>
                        ("high", "Database port exposed: bind to localhost or firewall to app hosts only."),
                    (3389, _) | (5900, _) =>
                        ("high", "Remote desktop exposed: put behind VPN and require MFA."),
                    (21, _) | (_, "ftp") => ("medium", "Replace FTP with SFTP; credentials travel in clear text."),
                    (22, _) | (_, "ssh") => ("medium", "SSH exposed: key-only auth, fail2ban, consider a non-standard port."),
                    (80, _) | (_, "http") => ("low", "Plain HTTP: redirect to HTTPS and enable HSTS."),
                    (443, _) | (_, "https") => ("info", "HTTPS expected; verify certificate and TLS versions."),
                    _ => ("low", "Review whether this service must be reachable from the network."),
                }
            };
            let mut findings: Vec<Value> = Vec::new();
            for result in a_arr(a, "probe_results") {
                if result.get("open").and_then(Value::as_bool) != Some(true) {
                    continue;
                }
                let port = result.get("port").and_then(Value::as_u64).unwrap_or(0);
                let service = result.get("service").and_then(Value::as_str).unwrap_or("unknown");
                let (severity, remediation) = risk(port, service);
                findings.push(json!({"port": port, "service": service,
                                     "severity": severity, "remediation": remediation}));
            }
            let rank = |s: &str| match s {
                "critical" => 0, "high" => 1, "medium" => 2, "low" => 3, _ => 4,
            };
            findings.sort_by_key(|f| rank(f["severity"].as_str().unwrap_or("info")));
            Ok(native("scan-plan-triage",
                "Probing ports over the network is the scanner engine step; planning and triage of supplied results are native.",
                json!({"scanned": false, "network_performed": false, "target": target,
                       "ports": ports, "port_count": ports.len(),
                       "findings": findings, "finding_count": findings.len(),
                       "authorisation_note": "Probe only hosts you own or are authorised to test."})))
        }));

    // -- telegram ---------------------------------------------------
    v.push(skill(
        converted("telegram.status", "Telegram section status summary", "telegram",
            "Native equivalent: summarise supplied Telegram section state (args.bot_username, args.token_configured boolean, args.chats) into a health verdict with counts; a token value is never accepted or echoed. Talking to the Bot API stays the telegram engine step: connected_live is false.",
            &["telegram", "status", "bot"],
            json!({"bot_username": "ali_shop_bot", "token_configured": true,
                   "chats": [{"id": 1, "type": "channel", "members": 1200},
                             {"id": 2, "type": "group", "members": 85}]})),
        |input| {
            let a = args(input)?;
            if a.contains_key("token") || a.contains_key("bot_token") {
                return Err(SkillError::invalid_input(
                    "never pass a bot token as a skill argument; pass token_configured: true/false only",
                ));
            }
            let chats = a_arr(a, "chats");
            let members: u64 = chats
                .iter()
                .filter_map(|c| c.get("members").and_then(Value::as_u64))
                .sum();
            let token_configured = a_bool(a, "token_configured", false);
            let username = a_str(a, "bot_username", "");
            let verdict = if !token_configured {
                "not_configured"
            } else if username.is_empty() {
                "configured_unverified"
            } else if chats.is_empty() {
                "configured_no_chats"
            } else {
                "ready"
            };
            Ok(native("telegram-status-summary",
                "Bot API calls (getMe, chat admin checks) are the telegram engine step; this summarises supplied state.",
                json!({"connected_live": false, "network_performed": false,
                       "bot_username": if username.is_empty() { json!(null) } else { json!(username) },
                       "token_configured": token_configured,
                       "chat_count": chats.len(), "total_members": members,
                       "verdict": verdict,
                       "scope": "own chats only, Bot API only"})))
        }));

    v.push(skill(
        converted("telegram.chats", "Telegram chat registry listing", "telegram",
            "Native equivalent: normalise, filter (args.type, args.query), sort and paginate (args.offset/args.limit) a supplied args.chats registry with per-type counts. Listing live Bot API chats stays the telegram engine step: listed_live is false.",
            &["telegram", "chats", "registry"],
            json!({"limit": 2, "chats": [
                {"id": 3, "title": "Shop News", "type": "channel", "members": 1200},
                {"id": 1, "title": "Family Group", "type": "group", "members": 12},
                {"id": 2, "title": "Shop Support", "type": "group", "members": 85}]})),
        |input| {
            let a = args(input)?;
            let type_filter = a.get("type").and_then(Value::as_str);
            let query = a_str(a, "query", "").to_lowercase();
            let mut by_type: BTreeMap<String, usize> = BTreeMap::new();
            let mut chats: Vec<Value> = Vec::new();
            for chat in a_arr(a, "chats") {
                let kind = chat.get("type").and_then(Value::as_str).unwrap_or("unknown");
                *by_type.entry(kind.to_string()).or_default() += 1;
                if type_filter.map(|t| t != kind).unwrap_or(false) {
                    continue;
                }
                let title = chat.get("title").and_then(Value::as_str).unwrap_or("");
                if !query.is_empty() && !title.to_lowercase().contains(&query) {
                    continue;
                }
                chats.push(json!({"id": chat.get("id").cloned().unwrap_or(json!(null)),
                                  "title": title, "type": kind,
                                  "members": chat.get("members").and_then(Value::as_u64).unwrap_or(0)}));
            }
            chats.sort_by(|x, y| {
                y["members"].as_u64().unwrap_or(0).cmp(&x["members"].as_u64().unwrap_or(0))
            });
            let total = chats.len();
            let offset = (a_f64(a, "offset", 0.0) as usize).min(total);
            let limit = (a_f64(a, "limit", 50.0) as usize).clamp(1, 500);
            let page: Vec<Value> = chats.into_iter().skip(offset).take(limit).collect();
            Ok(native("telegram-chat-registry",
                "Reading the live chat list from the Bot API/store is the telegram engine step; this shapes a supplied registry.",
                json!({"listed_live": false, "network_performed": false,
                       "chats": page, "returned": page.len(), "total_matching": total,
                       "offset": offset, "limit": limit, "by_type": by_type})))
        }));

    // -- core.status ------------------------------------------------
    v.push(skill(
        converted("core.status", "Unified status aggregation", "core",
            "Native equivalent: aggregate supplied section health (args.sections: name -> ok/degraded/down or {status, detail}) and monitor counts (args.monitor_open, args.monitor_regressed) into one verdict with the worst sections named. Reading live section state stays the core engine step: probed_live is false.",
            &["core", "status", "health", "monitor"],
            json!({"sections": {"gateway": "ok", "media": "ok", "website": "degraded",
                                "telegram": {"status": "ok"}, "scanner": "down"},
                   "monitor_open": 3, "monitor_regressed": 1})),
        |input| {
            let a = args(input)?;
            let sections = a
                .get("sections")
                .and_then(Value::as_object)
                .ok_or_else(|| SkillError::invalid_input("args.sections object required"))?;
            if sections.is_empty() {
                return Err(SkillError::invalid_input("args.sections must not be empty"));
            }
            let rank = |s: &str| match s {
                "ok" => 0, "degraded" => 1, "down" => 2, _ => 3,
            };
            let mut rows: Vec<Value> = Vec::new();
            let (mut ok, mut degraded, mut down, mut unknown) = (0, 0, 0, 0);
            for (name, value) in sections {
                let status = value
                    .as_str()
                    .or_else(|| value.get("status").and_then(Value::as_str))
                    .unwrap_or("unknown")
                    .to_lowercase();
                match status.as_str() {
                    "ok" => ok += 1,
                    "degraded" => degraded += 1,
                    "down" => down += 1,
                    _ => unknown += 1,
                }
                rows.push(json!({"section": name, "status": status}));
            }
            rows.sort_by_key(|r| std::cmp::Reverse(rank(r["status"].as_str().unwrap_or("unknown"))));
            let verdict = if down > 0 {
                "down"
            } else if degraded > 0 || unknown > 0 {
                "degraded"
            } else {
                "ok"
            };
            Ok(native("unified-status-summary",
                "Probing live sections/config/monitor is the core engine step; this aggregates supplied health.",
                json!({"probed_live": false, "verdict": verdict, "sections": rows,
                       "counts": {"ok": ok, "degraded": degraded, "down": down, "unknown": unknown},
                       "monitor_open": a.get("monitor_open").and_then(Value::as_u64).unwrap_or(0),
                       "monitor_regressed": a.get("monitor_regressed").and_then(Value::as_u64).unwrap_or(0)})))
        }));

    v
}
