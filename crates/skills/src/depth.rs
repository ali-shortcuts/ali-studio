//! Wave 12 skills depth: hand-written native skills beyond the
//! wave-11 set, plus engine-driven seeds converted to native
//! where the work is a pure function that this crate can really
//! do standalone (planning, validation, ranking, text/data
//! transforms, WAV/PPM/BMP processing via `unified-engines`).
//!
//! Conversion honesty rule: a seed is converted only when the
//! native implementation below performs the named job for its
//! documented `args` contract. Anything needing a browser,
//! network, account, stored state, an external editor, or pixel
//! rendering stays engine-driven and descriptor-only until its
//! adapter is bound. Converted skills keep their wave-11 id and
//! the `args` -> `result` port shape, so existing pipelines keep
//! working; their descriptor now says native because they are.

use crate::native::{
    base64_decode, base64_encode, cues_from_value, cues_to_value, descriptor, fmt_srt_time,
    fmt_vtt_time, opt_f64, opt_str, req_arr, req_f64, req_str, round3, sentences, word_count,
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
/// out, native and tested.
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
        json!({"args": example_args}),
    )
}

fn args<'a>(input: &'a Value) -> Result<&'a Map<String, Value>, SkillError> {
    input
        .get("args")
        .and_then(Value::as_object)
        .ok_or_else(|| SkillError::invalid_input("missing object input 'args'"))
}

fn arg_str<'a>(a: &'a Map<String, Value>, field: &str) -> Result<&'a str, SkillError> {
    a.get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| SkillError::invalid_input(format!("args missing string '{field}'")))
}

fn arg_arr<'a>(a: &'a Map<String, Value>, field: &str) -> Result<&'a Vec<Value>, SkillError> {
    a.get(field)
        .and_then(Value::as_array)
        .ok_or_else(|| SkillError::invalid_input(format!("args missing array '{field}'")))
}

fn arg_f64(a: &Map<String, Value>, field: &str, default: f64) -> f64 {
    a.get(field).and_then(Value::as_f64).unwrap_or(default)
}

fn numbers(v: &Value) -> Result<Vec<f64>, SkillError> {
    let arr = v
        .as_array()
        .ok_or_else(|| SkillError::invalid_input("expected an array of numbers"))?;
    let out: Vec<f64> = arr.iter().filter_map(Value::as_f64).collect();
    if out.len() != arr.len() || out.is_empty() {
        return Err(SkillError::invalid_input("expected a non-empty array of numbers"));
    }
    Ok(out)
}

fn fnv_hex(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Ids converted from engine-driven seeds to native in wave 12.
/// `seed.rs` filters these out of the engine seed list.
pub const CONVERTED_TO_NATIVE: &[&str] = &[
    "media.export-otio",
    "media.subtitle-edit",
    "media.rank-clips",
    "media.transcript-edit",
    "media.declarative-edit",
    "media.motion-plan",
    "media.storyline",
    "media.qc",
    "media.privacy",
    "media.archive",
    "media.library",
    "media.cache",
    "media.batch",
    "media.presets",
    "media.templates",
    "media.encoders",
    "media.settings",
    "media.review",
    "media.color-match",
    "media.interchange",
    "media.pipeline",
    "media.social",
    "media.verify",
    "media.concat-project",
    "media.lossless-cut",
    "media.subtitle-pipeline",
    "news.parse",
    "orchestration.verify",
    "telegram.automation-dry-run",
];

const SAMPLE_CUES_JSON: &str = r#"[{"start":0,"end":2,"text":"Welcome to the channel"},{"start":2.2,"end":5,"text":"Today we build a small shop database step by step"}]"#;

fn sample_cues() -> Value {
    serde_json::from_str(SAMPLE_CUES_JSON).unwrap()
}

/// The converted seeds, implemented natively.
pub fn converted_skills() -> Vec<Arc<dyn Skill>> {
    let mut v: Vec<Arc<dyn Skill>> = Vec::new();

    v.push(skill(
        converted("media.export-otio", "Export OTIO timeline", "media/core-engine",
            "Native: build an OpenTimelineIO JSON timeline from args.clips [{name, start_s, duration_s, source?}] at args.fps (default 30). File writing stays with the caller.",
            &["media", "otio", "timeline", "export"],
            json!({"fps": 30, "clips": [{"name": "intro", "start_s": 0, "duration_s": 5, "source": "intro.mp4"},
                                        {"name": "main", "start_s": 5, "duration_s": 20, "source": "main.mp4"}]})),
        |input| {
            let a = args(input)?;
            let fps = arg_f64(a, "fps", 30.0);
            if fps <= 0.0 {
                return Err(SkillError::invalid_input("fps must be positive"));
            }
            let clips = arg_arr(a, "clips")?;
            if clips.is_empty() {
                return Err(SkillError::invalid_input("clips must not be empty"));
            }
            let rt = |seconds: f64| json!({"OTIO_SCHEMA": "RationalTime.1",
                "rate": fps, "value": (seconds * fps).round()});
            let children: Vec<Value> = clips.iter().map(|c| {
                let start = c.get("start_s").and_then(Value::as_f64).unwrap_or(0.0);
                let duration = c.get("duration_s").and_then(Value::as_f64).unwrap_or(0.0);
                json!({"OTIO_SCHEMA": "Clip.2",
                    "name": c.get("name").and_then(Value::as_str).unwrap_or("clip"),
                    "source_range": {"OTIO_SCHEMA": "TimeRange.1",
                        "start_time": rt(start), "duration": rt(duration)},
                    "media_reference": {"OTIO_SCHEMA": "ExternalReference.1",
                        "target_url": c.get("source").and_then(Value::as_str).unwrap_or("")}})
            }).collect();
            Ok(json!({"result": {"OTIO_SCHEMA": "Timeline.1", "name": "unified-timeline",
                "tracks": {"OTIO_SCHEMA": "Stack.1", "children": [
                    {"OTIO_SCHEMA": "Track.1", "kind": "Video", "children": children}]}}}))
        },
    ));

    v.push(skill(
        converted("media.subtitle-edit", "Edit subtitles", "media/speech-captions",
            "Native: apply cue edit operations from args.ops [{op: shift|scale|trim|uppercase|lowercase, value?}] to args.cues and return edited cues plus SRT.",
            &["media", "subtitle", "caption", "edit"],
            json!({"cues": sample_cues(), "ops": [{"op": "shift", "value": 0.5}]})),
        |input| {
            let a = args(input)?;
            let mut cues = cues_from_value(a.get("cues").unwrap_or(&Value::Null))?;
            for op in arg_arr(a, "ops")? {
                let name = op.get("op").and_then(Value::as_str).unwrap_or("");
                let value = op.get("value").and_then(Value::as_f64).unwrap_or(0.0);
                match name {
                    "shift" => cues = cues.into_iter()
                        .map(|(s, e, t)| ((s + value).max(0.0), (e + value).max(0.05), t))
                        .filter(|(s, e, _)| e > s).collect(),
                    "scale" => {
                        if value <= 0.0 {
                            return Err(SkillError::invalid_input("scale value must be positive"));
                        }
                        cues = cues.into_iter().map(|(s, e, t)| (s * value, e * value, t)).collect();
                    }
                    "trim" => cues.retain(|(s, _, _)| *s >= value),
                    "uppercase" => cues = cues.into_iter()
                        .map(|(s, e, t)| (s, e, t.to_uppercase())).collect(),
                    "lowercase" => cues = cues.into_iter()
                        .map(|(s, e, t)| (s, e, t.to_lowercase())).collect(),
                    other => return Err(SkillError::invalid_input(
                        format!("unknown subtitle op '{other}'"))),
                }
            }
            let mut srt = String::new();
            for (i, (s, e, t)) in cues.iter().enumerate() {
                srt.push_str(&format!("{}\n{} --> {}\n{}\n\n", i + 1,
                    fmt_srt_time(*s), fmt_srt_time(*e), t));
            }
            Ok(json!({"result": {"cues": cues_to_value(&cues), "srt": srt, "cue_count": cues.len()}}))
        },
    ));

    v.push(skill(
        converted("media.rank-clips", "Rank clips", "media/editing-pipeline",
            "Native: score args.clips [{id, hook, energy, clarity, duration_s}] (0..1 metrics) with args.weights and return a ranked list with reasons. No video is decoded.",
            &["media", "clips", "rank", "shorts"],
            json!({"clips": [{"id": "a", "hook": 0.9, "energy": 0.8, "clarity": 0.7, "duration_s": 30},
                             {"id": "b", "hook": 0.4, "energy": 0.5, "clarity": 0.9, "duration_s": 90}]})),
        |input| {
            let a = args(input)?;
            let weights = a.get("weights").and_then(Value::as_object);
            let w = |key: &str, default: f64| weights
                .and_then(|m| m.get(key)).and_then(Value::as_f64).unwrap_or(default);
            let (wh, we, wc) = (w("hook", 0.5), w("energy", 0.3), w("clarity", 0.2));
            let mut ranked: Vec<Value> = arg_arr(a, "clips")?.iter().map(|c| {
                let get = |k: &str| c.get(k).and_then(Value::as_f64).unwrap_or(0.0).clamp(0.0, 1.0);
                let duration = c.get("duration_s").and_then(Value::as_f64).unwrap_or(0.0);
                // Short-form sweet spot: full credit 15..60 s, fading outside.
                let duration_score = if (15.0..=60.0).contains(&duration) { 1.0 }
                    else if duration < 15.0 { (duration / 15.0).max(0.0) }
                    else { (60.0 / duration).max(0.0) };
                let score = wh * get("hook") + we * get("energy") + wc * get("clarity");
                let score = score * (0.7 + 0.3 * duration_score);
                json!({"id": c.get("id").cloned().unwrap_or(Value::Null),
                    "score": round3(score), "duration_score": round3(duration_score)})
            }).collect();
            if ranked.is_empty() {
                return Err(SkillError::invalid_input("clips must not be empty"));
            }
            ranked.sort_by(|x, y| y["score"].as_f64().partial_cmp(&x["score"].as_f64())
                .unwrap_or(std::cmp::Ordering::Equal));
            Ok(json!({"result": {"ranked": ranked}}))
        },
    ));

    v.push(skill(
        converted("media.transcript-edit", "Transcript edit plan", "media/editing-pipeline",
            "Native: from args.words [{start,end,text}] and args.delete_ranges [{start,end}] compute the keep segments and edited transcript text (text-based editing plan; rendering stays engine-driven).",
            &["media", "transcript", "edit", "cut"],
            json!({"words": [{"start":0,"end":0.5,"text":"Welcome"},{"start":0.6,"end":1.0,"text":"um"},
                             {"start":1.1,"end":1.6,"text":"today"}],
                   "delete_ranges": [{"start":0.6,"end":1.0}]})),
        |input| {
            let a = args(input)?;
            let words = cues_from_value(a.get("words").unwrap_or(&Value::Null))?;
            let deletes: Vec<(f64, f64)> = a.get("delete_ranges")
                .and_then(Value::as_array).map(|arr| arr.iter().filter_map(|r| {
                    Some((r.get("start")?.as_f64()?, r.get("end")?.as_f64()?))
                }).collect()).unwrap_or_default();
            let kept: Vec<&(f64, f64, String)> = words.iter()
                .filter(|(s, e, _)| !deletes.iter().any(|(ds, de)| s < de && e > ds))
                .collect();
            let mut segments: Vec<Value> = Vec::new();
            for (s, e, _) in &kept {
                match segments.last_mut() {
                    Some(last) if (*s - last["end"].as_f64().unwrap()) <= 0.35 => {
                        last["end"] = json!(round3(*e));
                    }
                    _ => segments.push(json!({"start": round3(*s), "end": round3(*e)})),
                }
            }
            let text = kept.iter().map(|(_, _, t)| t.as_str()).collect::<Vec<_>>().join(" ");
            Ok(json!({"result": {"keep_segments": segments, "edited_text": text,
                "kept_words": kept.len(), "removed_words": words.len() - kept.len()}}))
        },
    ));

    v.push(skill(
        converted("media.declarative-edit", "Declarative edit validation", "media/editing-pipeline",
            "Native: validate and normalize an edit decision list args.edits [{source, in_s, out_s, track?}]: rejects overlaps on a track, reports gaps and total duration.",
            &["media", "edl", "edit", "validate"],
            json!({"edits": [{"source": "a.mp4", "in_s": 0, "out_s": 5},
                             {"source": "b.mp4", "in_s": 5, "out_s": 12}]})),
        |input| {
            let a = args(input)?;
            let mut edits: Vec<(f64, f64, String, String)> = Vec::new();
            for e in arg_arr(a, "edits")? {
                let start = e.get("in_s").and_then(Value::as_f64)
                    .ok_or_else(|| SkillError::invalid_input("each edit needs in_s"))?;
                let end = e.get("out_s").and_then(Value::as_f64)
                    .ok_or_else(|| SkillError::invalid_input("each edit needs out_s"))?;
                if end <= start {
                    return Err(SkillError::invalid_input("edit out_s must exceed in_s"));
                }
                edits.push((start, end,
                    e.get("source").and_then(Value::as_str).unwrap_or("").to_string(),
                    e.get("track").and_then(Value::as_str).unwrap_or("v1").to_string()));
            }
            if edits.is_empty() {
                return Err(SkillError::invalid_input("edits must not be empty"));
            }
            edits.sort_by(|x, y| x.3.cmp(&y.3)
                .then(x.0.partial_cmp(&y.0).unwrap_or(std::cmp::Ordering::Equal)));
            let mut problems = Vec::new();
            let mut gaps = Vec::new();
            for pair in edits.windows(2) {
                let (prev, next) = (&pair[0], &pair[1]);
                if prev.3 != next.3 {
                    continue;
                }
                if next.0 < prev.1 {
                    problems.push(format!("overlap on track {}: {} ends {} but {} starts {}",
                        prev.3, prev.2, prev.1, next.2, next.0));
                } else if next.0 > prev.1 {
                    gaps.push(json!({"track": prev.3, "from_s": round3(prev.1),
                        "to_s": round3(next.0)}));
                }
            }
            let total: f64 = edits.iter().map(|(s, e, _, _)| e - s).sum();
            Ok(json!({"result": {"valid": problems.is_empty(), "problems": problems,
                "gaps": gaps, "total_duration_s": round3(total), "edit_count": edits.len()}}))
        },
    ));

    v.push(skill(
        converted("media.motion-plan", "Camera motion plan", "media/animation-motion",
            "Native: assign a deterministic camera move (static, pan, zoom-in, zoom-out, tilt) with from/to scale to each of args.scenes [{narration?, visual?, duration_s?}], honouring args.style (calm|dynamic).",
            &["media", "motion", "camera", "plan"],
            json!({"style": "calm", "scenes": [{"visual": "shop front", "duration_s": 5},
                                               {"visual": "ledger close-up", "duration_s": 6}]})),
        |input| {
            let a = args(input)?;
            let dynamic = a.get("style").and_then(Value::as_str) == Some("dynamic");
            let moves: &[(&str, f64, f64)] = if dynamic {
                &[("zoom-in", 1.0, 1.25), ("pan-left", 1.15, 1.15),
                  ("zoom-out", 1.25, 1.0), ("pan-right", 1.15, 1.15), ("tilt-up", 1.1, 1.1)]
            } else {
                &[("static", 1.0, 1.0), ("zoom-in", 1.0, 1.08),
                  ("pan-right", 1.05, 1.05), ("zoom-out", 1.08, 1.0)]
            };
            let plan: Vec<Value> = arg_arr(a, "scenes")?.iter().enumerate().map(|(i, s)| {
                let (name, from, to) = moves[i % moves.len()];
                json!({"scene": i + 1, "move": name, "from_scale": from, "to_scale": to,
                    "duration_s": s.get("duration_s").and_then(Value::as_f64).unwrap_or(4.0),
                    "visual": s.get("visual").cloned().unwrap_or(Value::Null)})
            }).collect();
            if plan.is_empty() {
                return Err(SkillError::invalid_input("scenes must not be empty"));
            }
            Ok(json!({"result": {"style": if dynamic { "dynamic" } else { "calm" }, "plan": plan}}))
        },
    ));

    v.push(skill(
        converted("media.storyline", "Storyline ordering", "media/editing-pipeline",
            "Native: order args.scenes [{id, role?}] into a story arc (hook, setup, build, climax, resolution, call-to-action); scenes without a role keep input order in the build section.",
            &["media", "story", "scene", "order"],
            json!({"scenes": [{"id": "payoff", "role": "resolution"}, {"id": "open", "role": "hook"},
                              {"id": "steps"}]})),
        |input| {
            let a = args(input)?;
            let order = ["hook", "setup", "build", "climax", "resolution", "call-to-action"];
            let mut scenes: Vec<(usize, usize, Value)> = arg_arr(a, "scenes")?.iter()
                .enumerate().map(|(i, s)| {
                    let role = s.get("role").and_then(Value::as_str).unwrap_or("build");
                    let rank = order.iter().position(|r| *r == role).unwrap_or(2);
                    (rank, i, json!({"id": s.get("id").cloned().unwrap_or(json!(i + 1)),
                        "role": order[rank]}))
                }).collect();
            if scenes.is_empty() {
                return Err(SkillError::invalid_input("scenes must not be empty"));
            }
            scenes.sort_by_key(|(rank, i, _)| (*rank, *i));
            let ordered: Vec<Value> = scenes.into_iter().map(|(_, _, s)| s).collect();
            Ok(json!({"result": {"ordered": ordered}}))
        },
    ));


    v.push(skill(
        converted("media.qc", "Media QC checks", "media/media-management",
            "Native: run QC rules over args.metadata {width,height,fps,duration_s,video_codec,audio_codec,loudness_lufs?,has_captions?} against args.platform (youtube|shorts|tiktok|generic) and report pass/fail per rule. Metadata comes from the caller; probing stays engine-driven.",
            &["media", "qc", "check", "platform"],
            json!({"platform": "youtube", "metadata": {"width": 1920, "height": 1080, "fps": 30,
                "duration_s": 240, "video_codec": "h264", "audio_codec": "aac",
                "loudness_lufs": -14.2, "has_captions": true}})),
        |input| {
            let a = args(input)?;
            let m = a.get("metadata").and_then(Value::as_object)
                .ok_or_else(|| SkillError::invalid_input("args missing object 'metadata'"))?;
            let platform = a.get("platform").and_then(Value::as_str).unwrap_or("generic");
            let (want_w, want_h, max_dur, target_lufs) = match platform {
                "shorts" | "tiktok" => (1080.0, 1920.0, 180.0, -14.0),
                "youtube" => (1920.0, 1080.0, 43200.0, -14.0),
                _ => (1280.0, 720.0, 43200.0, -16.0),
            };
            let get = |k: &str| m.get(k).and_then(Value::as_f64).unwrap_or(0.0);
            let mut checks = Vec::new();
            let mut check = |name: &str, pass: bool, detail: String| {
                checks.push(json!({"check": name, "pass": pass, "detail": detail}));
            };
            check("resolution", get("width") >= want_w && get("height") >= want_h,
                format!("{}x{} vs at least {want_w}x{want_h}", get("width"), get("height")));
            check("duration", get("duration_s") > 0.0 && get("duration_s") <= max_dur,
                format!("{}s, platform max {max_dur}s", get("duration_s")));
            check("frame_rate", (12.0..=60.0).contains(&get("fps")),
                format!("{} fps", get("fps")));
            let vcodec = m.get("video_codec").and_then(Value::as_str).unwrap_or("");
            check("video_codec", ["h264", "hevc", "av1", "vp9"].contains(&vcodec),
                format!("codec {vcodec}"));
            if let Some(lufs) = m.get("loudness_lufs").and_then(Value::as_f64) {
                check("loudness", (lufs - target_lufs).abs() <= 1.5,
                    format!("{lufs} LUFS vs target {target_lufs}"));
            }
            check("captions", m.get("has_captions").and_then(Value::as_bool).unwrap_or(false),
                "caption track present".to_string());
            let passed = checks.iter().filter(|c| c["pass"] == json!(true)).count();
            Ok(json!({"result": {"platform": platform, "passed": passed,
                "total": checks.len(), "checks": checks}}))
        },
    ));

    v.push(skill(
        converted("media.privacy", "Privacy metadata plan", "media/media-management",
            "Native: inspect args.metadata keys and values for privacy risks (GPS, device serial, author, location, timestamps) and return the strip plan. Stripping itself is an engine step; nothing is hidden about that.",
            &["media", "privacy", "metadata"],
            json!({"metadata": {"title": "Shop tour", "gps_latitude": 34.5, "author": "Ali",
                                "creation_time": "2026-12-22T10:00:00Z"}})),
        |input| {
            let a = args(input)?;
            let m = a.get("metadata").and_then(Value::as_object)
                .ok_or_else(|| SkillError::invalid_input("args missing object 'metadata'"))?;
            let risky = ["gps", "latitude", "longitude", "location", "serial", "device",
                         "author", "artist", "owner", "phone", "email", "creation_time",
                         "date_time", "make", "model"];
            let mut strip = Vec::new();
            let mut keep = Vec::new();
            for key in m.keys() {
                let lower = key.to_lowercase();
                if risky.iter().any(|r| lower.contains(r)) {
                    strip.push(key.clone());
                } else {
                    keep.push(key.clone());
                }
            }
            Ok(json!({"result": {"strip_fields": strip, "keep_fields": keep,
                "risk_level": if strip.is_empty() { "low" } else { "review" },
                "note": "plan only; apply with the media engine metadata strip step"}}))
        },
    ));

    v.push(skill(
        converted("media.archive", "Archive manifest", "media/media-management",
            "Native: build an archive manifest from args.files [{path, size_bytes, modified?}]: totals, grouping by extension, and a deterministic manifest fingerprint.",
            &["media", "archive", "manifest"],
            json!({"files": [{"path": "a.mp4", "size_bytes": 1000000},
                             {"path": "b.srt", "size_bytes": 2000},
                             {"path": "c.mp4", "size_bytes": 500000}]})),
        |input| {
            let a = args(input)?;
            let files = arg_arr(a, "files")?;
            if files.is_empty() {
                return Err(SkillError::invalid_input("files must not be empty"));
            }
            let mut total: u64 = 0;
            let mut by_ext: BTreeMap<String, (usize, u64)> = BTreeMap::new();
            let mut fingerprint_input = String::new();
            for f in files {
                let path = f.get("path").and_then(Value::as_str).unwrap_or("");
                let size = f.get("size_bytes").and_then(Value::as_u64).unwrap_or(0);
                total += size;
                let ext = path.rsplit('.').next().unwrap_or("").to_lowercase();
                let entry = by_ext.entry(ext).or_insert((0, 0));
                entry.0 += 1;
                entry.1 += size;
                fingerprint_input.push_str(&format!("{path}:{size};"));
            }
            let groups: Vec<Value> = by_ext.iter().map(|(ext, (count, bytes))|
                json!({"extension": ext, "files": count, "bytes": bytes})).collect();
            Ok(json!({"result": {"file_count": files.len(), "total_bytes": total,
                "total_mb": round3(total as f64 / 1_000_000.0), "by_extension": groups,
                "manifest_fingerprint": fnv_hex(&fingerprint_input)}}))
        },
    ));

    v.push(skill(
        converted("media.library", "Library search", "media/media-management",
            "Native: ranked keyword search over args.items [{id, title, tags?}] for args.query (exact, prefix, substring ranking like the skill registry).",
            &["media", "library", "search"],
            json!({"query": "shop database", "items": [
                {"id": "1", "title": "Shop database basics", "tags": ["excel"]},
                {"id": "2", "title": "Cooking show", "tags": ["food"]}]})),
        |input| {
            let a = args(input)?;
            let query = arg_str(a, "query")?.to_lowercase();
            let tokens: Vec<&str> = query.split_whitespace().collect();
            let mut hits: Vec<(u8, usize, Value)> = Vec::new();
            for (i, item) in arg_arr(a, "items")?.iter().enumerate() {
                let title = item.get("title").and_then(Value::as_str).unwrap_or("");
                let tags = item.get("tags").and_then(Value::as_array)
                    .map(|t| t.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" "))
                    .unwrap_or_default();
                let haystack = format!("{} {}", title.to_lowercase(), tags.to_lowercase());
                if !tokens.iter().all(|t| haystack.contains(t)) {
                    continue;
                }
                let rank = if title.to_lowercase() == query { 0 }
                    else if title.to_lowercase().starts_with(&query) { 1 } else { 2 };
                hits.push((rank, i, item.clone()));
            }
            hits.sort_by_key(|(rank, i, _)| (*rank, *i));
            let results: Vec<Value> = hits.into_iter().map(|(_, _, item)| item).collect();
            Ok(json!({"result": {"query": query, "count": results.len(), "results": results}}))
        },
    ));

    v.push(skill(
        converted("media.cache", "Cache key", "media/media-management",
            "Native: deterministic cache key for args.inputs (any JSON) plus args.namespace, with the canonical form shown so invalidation is auditable.",
            &["media", "cache", "key"],
            json!({"namespace": "render", "inputs": {"preset": "1080p", "fps": 30}})),
        |input| {
            let a = args(input)?;
            let namespace = a.get("namespace").and_then(Value::as_str).unwrap_or("default");
            let inputs = a.get("inputs").cloned().unwrap_or(Value::Null);
            if inputs.is_null() {
                return Err(SkillError::invalid_input("args missing 'inputs'"));
            }
            // Canonical JSON: serde_json maps are key-sorted (BTreeMap
            // backing) when preserve_order is off, which is our build.
            let canonical = inputs.to_string();
            Ok(json!({"result": {"namespace": namespace,
                "cache_key": format!("{namespace}:{}", fnv_hex(&canonical)),
                "canonical_inputs": canonical}}))
        },
    ));

    v.push(skill(
        converted("media.batch", "Batch job expansion", "media/core-engine",
            "Native: expand args.template (object with {variant} placeholders in string values) over args.variants into a concrete job list with ids.",
            &["media", "batch", "jobs"],
            json!({"template": {"input": "{variant}.mp4", "preset": "1080p"},
                   "variants": ["intro", "main"]})),
        |input| {
            let a = args(input)?;
            let template = a.get("template").cloned()
                .ok_or_else(|| SkillError::invalid_input("args missing 'template'"))?;
            let variants = arg_arr(a, "variants")?;
            if variants.is_empty() {
                return Err(SkillError::invalid_input("variants must not be empty"));
            }
            fn substitute(value: &Value, variant: &str) -> Value {
                match value {
                    Value::String(s) => json!(s.replace("{variant}", variant)),
                    Value::Array(items) =>
                        Value::Array(items.iter().map(|i| substitute(i, variant)).collect()),
                    Value::Object(map) => Value::Object(map.iter()
                        .map(|(k, v)| (k.clone(), substitute(v, variant))).collect()),
                    other => other.clone(),
                }
            }
            let jobs: Vec<Value> = variants.iter().enumerate().map(|(i, variant)| {
                let name = variant.as_str().unwrap_or("");
                json!({"job": i + 1, "variant": name, "params": substitute(&template, name)})
            }).collect();
            Ok(json!({"result": {"job_count": jobs.len(), "jobs": jobs}}))
        },
    ));

    v.push(skill(
        converted("media.presets", "Export presets", "media/media-management",
            "Native: export preset table. args.platform (youtube|youtube-shorts|tiktok|instagram-reels|podcast|archive) returns dimensions, fps, codecs and bitrate guidance; omit for the full list.",
            &["media", "preset", "export", "platform"],
            json!({"platform": "youtube-shorts"})),
        |input| {
            let a = args(input)?;
            let table: &[(&str, u32, u32, u32, &str, &str, u32)] = &[
                ("youtube", 1920, 1080, 30, "h264", "aac", 12000),
                ("youtube-shorts", 1080, 1920, 30, "h264", "aac", 12000),
                ("tiktok", 1080, 1920, 30, "h264", "aac", 10000),
                ("instagram-reels", 1080, 1920, 30, "h264", "aac", 10000),
                ("podcast", 0, 0, 0, "none", "aac", 192),
                ("archive", 3840, 2160, 30, "hevc", "aac", 40000),
            ];
            let to_json = |row: &(&str, u32, u32, u32, &str, &str, u32)| json!({
                "platform": row.0, "width": row.1, "height": row.2, "fps": row.3,
                "video_codec": row.4, "audio_codec": row.5, "video_kbps": row.6});
            match a.get("platform").and_then(Value::as_str) {
                Some(platform) => {
                    let row = table.iter().find(|r| r.0 == platform)
                        .ok_or_else(|| SkillError::invalid_input(
                            format!("unknown platform '{platform}'")))?;
                    Ok(json!({"result": {"preset": to_json(row)}}))
                }
                None => Ok(json!({"result": {"presets":
                    table.iter().map(to_json).collect::<Vec<_>>()}})),
            }
        },
    ));

    v.push(skill(
        converted("media.templates", "Project templates", "media/media-management",
            "Native: project template structure for args.kind (tutorial|shorts|podcast|news|product): sections with purpose and target share of runtime.",
            &["media", "template", "project"],
            json!({"kind": "tutorial"})),
        |input| {
            let a = args(input)?;
            let kind = arg_str(a, "kind")?;
            let sections: &[(&str, &str, f64)] = match kind {
                "tutorial" => &[("hook", "promise the result", 0.05),
                    ("setup", "what is needed", 0.1), ("steps", "the work, step by step", 0.65),
                    ("recap", "repeat the key points", 0.15), ("cta", "next video", 0.05)],
                "shorts" => &[("hook", "first two seconds decide", 0.1),
                    ("payoff", "the point, fast", 0.8), ("loop", "end that loops to start", 0.1)],
                "podcast" => &[("intro", "show and guest", 0.05),
                    ("conversation", "main discussion", 0.85), ("outro", "links and thanks", 0.1)],
                "news" => &[("headline", "the fact first", 0.15),
                    ("detail", "who what where when", 0.6), ("context", "why it matters", 0.25)],
                "product" => &[("problem", "the pain", 0.2), ("demo", "show it working", 0.55),
                    ("proof", "results", 0.15), ("offer", "price and call to action", 0.1)],
                other => return Err(SkillError::invalid_input(
                    format!("unknown template kind '{other}'"))),
            };
            let out: Vec<Value> = sections.iter().map(|(name, purpose, share)|
                json!({"section": name, "purpose": purpose, "runtime_share": share})).collect();
            Ok(json!({"result": {"kind": kind, "sections": out}}))
        },
    ));

    v.push(skill(
        converted("media.encoders", "Encoder compatibility", "media/media-management",
            "Native: check args.container + args.video_codec + args.audio_codec compatibility and recommend the safe combination when the request is invalid.",
            &["media", "encoder", "codec", "container"],
            json!({"container": "mp4", "video_codec": "h264", "audio_codec": "aac"})),
        |input| {
            let a = args(input)?;
            let container = arg_str(a, "container")?;
            let video = arg_str(a, "video_codec")?;
            let audio = arg_str(a, "audio_codec")?;
            let (videos, audios): (&[&str], &[&str]) = match container {
                "mp4" | "mov" => (&["h264", "hevc", "av1", "mpeg4"], &["aac", "mp3", "alac"]),
                "mkv" => (&["h264", "hevc", "av1", "vp9", "mpeg4"], &["aac", "opus", "flac", "mp3"]),
                "webm" => (&["vp9", "av1"], &["opus", "vorbis"]),
                "mp3" => (&["none"], &["mp3"]),
                "wav" => (&["none"], &["pcm", "float"]),
                other => return Err(SkillError::invalid_input(
                    format!("unknown container '{other}'"))),
            };
            let video_ok = videos.contains(&video);
            let audio_ok = audios.contains(&audio);
            Ok(json!({"result": {"container": container, "compatible": video_ok && audio_ok,
                "video_ok": video_ok, "audio_ok": audio_ok,
                "supported_video": videos, "supported_audio": audios}}))
        },
    ));

    v.push(skill(
        converted("media.settings", "Render settings validation", "media/media-management",
            "Native: validate and normalize args.settings {width,height,fps,crf,preset,audio_kbps}: even dimensions, sane ranges, defaults filled, problems listed.",
            &["media", "settings", "render", "validate"],
            json!({"settings": {"width": 1919, "height": 1080, "fps": 30, "crf": 20}})),
        |input| {
            let a = args(input)?;
            let s = a.get("settings").and_then(Value::as_object)
                .ok_or_else(|| SkillError::invalid_input("args missing object 'settings'"))?;
            let mut problems = Vec::new();
            let mut dim = |key: &str, default: f64| {
                let value = s.get(key).and_then(Value::as_f64).unwrap_or(default);
                if value <= 0.0 {
                    problems.push(format!("{key} must be positive"));
                    return default as i64;
                }
                let even = (value as i64) & !1;
                if even != value as i64 {
                    problems.push(format!("{key} {value} rounded down to even {even} for chroma subsampling"));
                }
                even.max(2)
            };
            let width = dim("width", 1920.0);
            let height = dim("height", 1080.0);
            let fps = s.get("fps").and_then(Value::as_f64).unwrap_or(30.0);
            if !(1.0..=240.0).contains(&fps) {
                problems.push(format!("fps {fps} outside 1..=240"));
            }
            let crf = s.get("crf").and_then(Value::as_f64).unwrap_or(20.0);
            if !(0.0..=51.0).contains(&crf) {
                problems.push(format!("crf {crf} outside 0..=51"));
            }
            let preset = s.get("preset").and_then(Value::as_str).unwrap_or("medium");
            if !["ultrafast", "fast", "medium", "slow", "veryslow"].contains(&preset) {
                problems.push(format!("unknown encoder preset '{preset}'"));
            }
            Ok(json!({"result": {"valid": problems.is_empty(), "problems": problems,
                "normalized": {"width": width, "height": height, "fps": fps, "crf": crf,
                    "preset": preset,
                    "audio_kbps": s.get("audio_kbps").and_then(Value::as_f64).unwrap_or(160.0)}}}))
        },
    ));

    v.push(skill(
        converted("media.review", "Review summary", "media/media-management",
            "Native: summarize args.comments [{time_s, author, text, resolved?}]: open/resolved counts, density per minute over args.duration_s, and unresolved list sorted by time.",
            &["media", "review", "comments"],
            json!({"duration_s": 240, "comments": [
                {"time_s": 12, "author": "Ali", "text": "caption typo", "resolved": false},
                {"time_s": 60, "author": "Ali", "text": "good", "resolved": true}]})),
        |input| {
            let a = args(input)?;
            let comments = arg_arr(a, "comments")?;
            let duration = arg_f64(a, "duration_s", 0.0);
            let mut open: Vec<Value> = comments.iter()
                .filter(|c| !c.get("resolved").and_then(Value::as_bool).unwrap_or(false))
                .cloned().collect();
            open.sort_by(|x, y| x["time_s"].as_f64().partial_cmp(&y["time_s"].as_f64())
                .unwrap_or(std::cmp::Ordering::Equal));
            Ok(json!({"result": {"total": comments.len(), "open": open.len(),
                "resolved": comments.len() - open.len(),
                "comments_per_minute": if duration > 0.0 {
                    round3(comments.len() as f64 / (duration / 60.0)) } else { 0.0 },
                "open_comments": open}}))
        },
    ));

    v.push(skill(
        converted("media.color-match", "Colour match correction", "media/effects-color-audio",
            "Native: from args.source_rgb and args.target_rgb average colours compute per-channel gain and an ffmpeg colorbalance/eq correction filter.",
            &["media", "color", "match", "grade"],
            json!({"source_rgb": [120, 110, 100], "target_rgb": [128, 128, 128]})),
        |input| {
            let a = args(input)?;
            let source = numbers(a.get("source_rgb").unwrap_or(&Value::Null))?;
            let target = numbers(a.get("target_rgb").unwrap_or(&Value::Null))?;
            if source.len() != 3 || target.len() != 3 {
                return Err(SkillError::invalid_input("source_rgb and target_rgb need 3 values"));
            }
            let gains: Vec<f64> = (0..3).map(|i| {
                if source[i] <= 0.0 { 1.0 } else { (target[i] / source[i]).clamp(0.5, 2.0) }
            }).collect();
            let shift = |g: f64| round3(((g - 1.0) * 0.5).clamp(-1.0, 1.0));
            Ok(json!({"result": {"channel_gains": gains.iter().map(|g| round3(*g)).collect::<Vec<_>>(),
                "filter_graph": format!("colorbalance=rs={}:gs={}:bs={}",
                    shift(gains[0]), shift(gains[1]), shift(gains[2]))}}))
        },
    ));

    v.push(skill(
        converted("media.interchange", "Interchange format plan", "media/editor-interop",
            "Native: plan a timeline interchange from args.from to args.to (otio|fcpxml|premiere-xml|edl|aaf): direct support, what survives (cuts, transitions, effects, audio), and loss warnings. Conversion itself stays with the editor/engine tools.",
            &["media", "interchange", "otio", "edl", "xml"],
            json!({"from": "otio", "to": "edl"})),
        |input| {
            let a = args(input)?;
            let from = arg_str(a, "from")?;
            let to = arg_str(a, "to")?;
            let known = ["otio", "fcpxml", "premiere-xml", "edl", "aaf"];
            if !known.contains(&from) || !known.contains(&to) {
                return Err(SkillError::invalid_input(
                    format!("formats must be one of {}", known.join(", "))));
            }
            // Fidelity score per target format: what the format can carry.
            let fidelity = |f: &str| match f {
                "otio" => (true, true, true, true),
                "fcpxml" | "premiere-xml" => (true, true, false, true),
                "aaf" => (true, false, false, true),
                _ => (true, false, false, false), // edl: cuts only, one track
            };
            let (cuts, transitions, effects, audio) = fidelity(to);
            let mut warnings = Vec::new();
            if !transitions { warnings.push("transitions are dropped or baked as cuts"); }
            if !effects { warnings.push("effects/colour do not survive; re-apply in the target"); }
            if !audio { warnings.push("audio layout is flattened"); }
            if from == to { warnings.push("same format: no conversion needed"); }
            Ok(json!({"result": {"from": from, "to": to,
                "carries": {"cuts": cuts, "transitions": transitions,
                            "effects": effects, "audio": audio},
                "warnings": warnings}}))
        },
    ));

    v.push(skill(
        converted("media.pipeline", "Media pipeline plan", "media/core-engine",
            "Native: validate args.stages [{id, depends_on?}] as a DAG and return the execution order; cycles and unknown dependencies are reported, nothing runs.",
            &["media", "pipeline", "dag", "plan"],
            json!({"stages": [{"id": "ingest"}, {"id": "caption", "depends_on": ["ingest"]},
                              {"id": "render", "depends_on": ["caption"]}]})),
        |input| {
            let a = args(input)?;
            let stages = arg_arr(a, "stages")?;
            let mut deps: HashMap<String, Vec<String>> = HashMap::new();
            for s in stages {
                let id = s.get("id").and_then(Value::as_str)
                    .ok_or_else(|| SkillError::invalid_input("each stage needs an id"))?;
                let depends: Vec<String> = s.get("depends_on").and_then(Value::as_array)
                    .map(|arr| arr.iter().filter_map(Value::as_str).map(|x| x.to_string()).collect())
                    .unwrap_or_default();
                if deps.insert(id.to_string(), depends).is_some() {
                    return Err(SkillError::invalid_input(format!("duplicate stage '{id}'")));
                }
            }
            for (id, depends) in &deps {
                for dep in depends {
                    if !deps.contains_key(dep) {
                        return Err(SkillError::invalid_input(
                            format!("stage '{id}' depends on unknown stage '{dep}'")));
                    }
                }
            }
            let mut order: Vec<String> = Vec::new();
            let mut done: HashSet<String> = HashSet::new();
            while order.len() < deps.len() {
                let ready: Vec<String> = stages.iter()
                    .filter_map(|s| s.get("id").and_then(Value::as_str))
                    .filter(|id| !done.contains(*id)
                        && deps[*id].iter().all(|d| done.contains(d)))
                    .map(|id| id.to_string()).collect();
                if ready.is_empty() {
                    return Err(SkillError::invalid_input("pipeline stages contain a cycle"));
                }
                for id in ready {
                    done.insert(id.clone());
                    order.push(id);
                }
            }
            Ok(json!({"result": {"order": order, "stage_count": deps.len()}}))
        },
    ));

    v.push(skill(
        converted("media.social", "Social platform spec check", "media/media-management",
            "Native: check args {platform, width, height, duration_s, caption_chars?} against platform specs (youtube|shorts|tiktok|reels|x) including safe-zone margins.",
            &["media", "social", "platform", "spec"],
            json!({"platform": "shorts", "width": 1080, "height": 1920,
                   "duration_s": 45, "caption_chars": 120})),
        |input| {
            let a = args(input)?;
            let platform = arg_str(a, "platform")?;
            let (w, h, max_dur, caption_limit) = match platform {
                "youtube" => (1920.0, 1080.0, 43200.0, 5000),
                "shorts" => (1080.0, 1920.0, 180.0, 100),
                "tiktok" => (1080.0, 1920.0, 600.0, 2200),
                "reels" => (1080.0, 1920.0, 180.0, 2200),
                "x" => (1280.0, 720.0, 140.0, 280),
                other => return Err(SkillError::invalid_input(
                    format!("unknown platform '{other}'"))),
            };
            let width = arg_f64(a, "width", 0.0);
            let height = arg_f64(a, "height", 0.0);
            let duration = arg_f64(a, "duration_s", 0.0);
            let caption_chars = arg_f64(a, "caption_chars", 0.0) as i64;
            let aspect_ok = height > 0.0 && (width / height - w / h).abs() < 0.02;
            Ok(json!({"result": {"platform": platform,
                "spec": {"width": w, "height": h, "max_duration_s": max_dur,
                         "caption_limit": caption_limit,
                         "safe_zone_px": {"top": (h * 0.08) as i64, "bottom": (h * 0.18) as i64,
                                          "left": (w * 0.05) as i64, "right": (w * 0.12) as i64}},
                "aspect_ok": aspect_ok,
                "duration_ok": duration > 0.0 && duration <= max_dur,
                "caption_ok": caption_chars <= caption_limit}}))
        },
    ));

    v.push(skill(
        converted("media.verify", "Verify output metadata", "media/core-engine",
            "Native: verify args.actual metadata against args.expected {width?,height?,duration_s?,tolerance_s?,video_codec?,audio_codec?} field by field.",
            &["media", "verify", "metadata", "qc"],
            json!({"expected": {"width": 1920, "height": 1080, "duration_s": 240, "video_codec": "h264"},
                   "actual": {"width": 1920, "height": 1080, "duration_s": 239.8, "video_codec": "h264"}})),
        |input| {
            let a = args(input)?;
            let expected = a.get("expected").and_then(Value::as_object)
                .ok_or_else(|| SkillError::invalid_input("args missing object 'expected'"))?;
            let actual = a.get("actual").and_then(Value::as_object)
                .ok_or_else(|| SkillError::invalid_input("args missing object 'actual'"))?;
            let tolerance = expected.get("tolerance_s").and_then(Value::as_f64).unwrap_or(1.0);
            let mut checks = Vec::new();
            for (key, want) in expected {
                if key == "tolerance_s" {
                    continue;
                }
                let got = actual.get(key).cloned().unwrap_or(Value::Null);
                let pass = match (want.as_f64(), got.as_f64()) {
                    (Some(w), Some(g)) if key == "duration_s" => (w - g).abs() <= tolerance,
                    _ => *want == got,
                };
                checks.push(json!({"field": key, "expected": want, "actual": got, "pass": pass}));
            }
            let passed = checks.iter().filter(|c| c["pass"] == json!(true)).count();
            Ok(json!({"result": {"verified": passed == checks.len() && !checks.is_empty(),
                "passed": passed, "total": checks.len(), "checks": checks}}))
        },
    ));

    v.push(skill(
        converted("media.concat-project", "Concat project check", "media/core-engine",
            "Native: check args.clips [{path,width,height,fps,video_codec,audio_codec}] for stream-copy concat compatibility and emit the ffmpeg concat list; mismatches say re-encode is required (engine step).",
            &["media", "concat", "project"],
            json!({"clips": [
                {"path": "a.mp4", "width": 1920, "height": 1080, "fps": 30, "video_codec": "h264", "audio_codec": "aac"},
                {"path": "b.mp4", "width": 1920, "height": 1080, "fps": 30, "video_codec": "h264", "audio_codec": "aac"}]})),
        |input| {
            let a = args(input)?;
            let clips = arg_arr(a, "clips")?;
            if clips.len() < 2 {
                return Err(SkillError::invalid_input("concat needs at least two clips"));
            }
            let first = &clips[0];
            let mut mismatches = Vec::new();
            for clip in &clips[1..] {
                for key in ["width", "height", "fps", "video_codec", "audio_codec"] {
                    if clip.get(key) != first.get(key) {
                        mismatches.push(format!("{} differs on {key}",
                            clip.get("path").and_then(Value::as_str).unwrap_or("clip")));
                    }
                }
            }
            let list: String = clips.iter().map(|c| format!("file '{}'\n",
                c.get("path").and_then(Value::as_str).unwrap_or("")
                    .replace('\'', "'\\''"))).collect();
            Ok(json!({"result": {"stream_copy_compatible": mismatches.is_empty(),
                "mismatches": mismatches, "concat_list": list,
                "note": if mismatches.is_empty() {
                    "stream-copy concat can run in the ffmpeg engine" } else {
                    "re-encode concat required in the ffmpeg engine" }}}))
        },
    ));

    v.push(skill(
        converted("media.lossless-cut", "Lossless cut plan", "media/core-engine",
            "Native: snap args.cuts [{start_s,end_s}] to args.keyframes (seconds) for lossless stream-copy cutting and report how far each cut moved; cutting itself is an engine step.",
            &["media", "cut", "lossless", "keyframe"],
            json!({"keyframes": [0, 4, 8, 12], "cuts": [{"start_s": 4.6, "end_s": 11.4}]})),
        |input| {
            let a = args(input)?;
            let keyframes = numbers(a.get("keyframes").unwrap_or(&Value::Null))?;
            let snap_down = |t: f64| keyframes.iter().copied()
                .filter(|k| *k <= t).fold(0.0, f64::max);
            let snap_up = |t: f64| keyframes.iter().copied()
                .filter(|k| *k >= t).fold(f64::INFINITY, f64::min);
            let mut plan = Vec::new();
            for cut in arg_arr(a, "cuts")? {
                let start = cut.get("start_s").and_then(Value::as_f64)
                    .ok_or_else(|| SkillError::invalid_input("each cut needs start_s"))?;
                let end = cut.get("end_s").and_then(Value::as_f64)
                    .ok_or_else(|| SkillError::invalid_input("each cut needs end_s"))?;
                if end <= start {
                    return Err(SkillError::invalid_input("cut end_s must exceed start_s"));
                }
                let snapped_start = snap_down(start);
                let snapped_end = snap_up(end);
                plan.push(json!({"requested_start_s": start, "requested_end_s": end,
                    "snapped_start_s": round3(snapped_start),
                    "snapped_end_s": if snapped_end.is_finite() { json!(round3(snapped_end)) } else { Value::Null },
                    "start_moved_s": round3(start - snapped_start)}));
            }
            if plan.is_empty() {
                return Err(SkillError::invalid_input("cuts must not be empty"));
            }
            Ok(json!({"result": {"plan": plan,
                "note": "stream-copy cutting runs in the ffmpeg engine"}}))
        },
    ));

    v.push(skill(
        converted("media.subtitle-pipeline", "Subtitle pipeline (native reflow)", "media/media-management",
            "Native: reflow args.cues to args.max_cps (default 20) with min/max duration and gap, emitting cues plus SRT, WebVTT and ASS documents. Voice dubbing is not part of this native step and stays engine-driven.",
            &["media", "subtitle", "pipeline", "caption"],
            json!({"cues": sample_cues(), "max_cps": 17})),
        |input| {
            let a = args(input)?;
            let max_cps = arg_f64(a, "max_cps", 20.0).max(1.0);
            let min_dur = arg_f64(a, "min_duration_s", 1.0);
            let max_dur = arg_f64(a, "max_duration_s", 6.0).max(min_dur);
            let gap = arg_f64(a, "min_gap_s", 0.08);
            let cues = cues_from_value(a.get("cues").unwrap_or(&Value::Null))?;
            let mut adjusted: Vec<(f64, f64, String)> = Vec::new();
            let mut cursor = 0.0;
            for (start, _end, text) in cues {
                let start = start.max(cursor);
                let needed = text.chars().count() as f64 / max_cps;
                let end = start + needed.clamp(min_dur, max_dur);
                cursor = end + gap;
                adjusted.push((start, end, text));
            }
            let mut srt = String::new();
            let mut vtt = String::from("WEBVTT\n\n");
            let mut ass = String::from(
                "[Script Info]\nScriptType: v4.00+\nPlayResX: 1920\nPlayResY: 1080\n\n\
                 [V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
                 Style: Default,Arial,48,&H00FFFFFF,&H000000FF,&H00000000,&H64000000,0,0,0,0,100,100,0,0,1,2,0,2,40,40,40,1\n\n\
                 [Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n");
            for (i, (s, e, t)) in adjusted.iter().enumerate() {
                srt.push_str(&format!("{}\n{} --> {}\n{}\n\n", i + 1,
                    fmt_srt_time(*s), fmt_srt_time(*e), t));
                vtt.push_str(&format!("{} --> {}\n{}\n\n",
                    fmt_vtt_time(*s), fmt_vtt_time(*e), t));
                ass.push_str(&format!("Dialogue: 0,{},{},Default,,0,0,0,,{}\n",
                    fmt_vtt_time(*s), fmt_vtt_time(*e), t.replace('{', "\\{")));
            }
            Ok(json!({"result": {"cues": cues_to_value(&adjusted), "srt": srt,
                "vtt": vtt, "ass": ass, "cue_count": adjusted.len()}}))
        },
    ));

    v.push(skill(
        converted("news.parse", "Parse news feed", "news",
            "Native: parse args.xml (RSS 2.0 or Atom) into items [{title, link, published, summary}] with entity decoding. Fetching stays engine-driven (news.fetch).",
            &["news", "feed", "parse", "rss", "atom"],
            json!({"xml": "<rss><channel><item><title>Road opens</title><link>https://example.test/a</link><pubDate>Mon, 22 Dec 2026</pubDate><description>Traffic flows again.</description></item></channel></rss>"})),
        |input| {
            let a = args(input)?;
            let xml = arg_str(a, "xml")?;
            let decode = |s: &str| s
                .replace("<![CDATA[", "").replace("]]>", "")
                .replace("&lt;", "<").replace("&gt;", ">")
                .replace("&quot;", "\"").replace("&apos;", "'")
                .replace("&amp;", "&").trim().to_string();
            let tag = |block: &str, name: &str| -> String {
                let open = format!("<{name}");
                let Some(start) = block.find(&open) else { return String::new() };
                let Some(gt) = block[start..].find('>') else { return String::new() };
                let content_start = start + gt + 1;
                let close = format!("</{name}>");
                match block[content_start..].find(&close) {
                    Some(end) => decode(&block[content_start..content_start + end]),
                    None => String::new(),
                }
            };
            let mut items = Vec::new();
            for (open, close) in [("<item", "</item>"), ("<entry", "</entry>")] {
                let mut rest = xml;
                while let Some(start) = rest.find(open) {
                    let Some(end) = rest[start..].find(close) else { break };
                    let block = &rest[start..start + end];
                    let mut link = tag(block, "link");
                    if link.is_empty() {
                        // Atom: <link href="..."/>
                        if let Some(href) = block.find("href=\"") {
                            let after = &block[href + 6..];
                            if let Some(quote) = after.find('"') {
                                link = decode(&after[..quote]);
                            }
                        }
                    }
                    let published = {
                        let p = tag(block, "pubDate");
                        if p.is_empty() { tag(block, "published") } else { p }
                    };
                    let summary = {
                        let s = tag(block, "description");
                        if s.is_empty() { tag(block, "summary") } else { s }
                    };
                    items.push(json!({"title": tag(block, "title"), "link": link,
                        "published": published, "summary": summary}));
                    rest = &rest[start + end + close.len()..];
                }
                if !items.is_empty() {
                    break;
                }
            }
            if items.is_empty() {
                return Err(SkillError::invalid_input("no RSS items or Atom entries found"));
            }
            Ok(json!({"result": {"item_count": items.len(), "items": items}}))
        },
    ));

    v.push(skill(
        converted("orchestration.verify", "Orchestration verify", "orchestration",
            "Native: verify args.value against args.criteria [{path, op, expected}] with ops eq|ne|gt|gte|lt|lte|contains|exists; path is dotted (a.b.0). Returns per-criterion verdicts.",
            &["orchestration", "verify", "criteria"],
            json!({"value": {"render": {"width": 1920, "codec": "h264"}},
                   "criteria": [{"path": "render.width", "op": "gte", "expected": 1280},
                                {"path": "render.codec", "op": "eq", "expected": "h264"}]})),
        |input| {
            let a = args(input)?;
            let value = a.get("value").cloned().unwrap_or(Value::Null);
            let mut checks = Vec::new();
            for criterion in arg_arr(a, "criteria")? {
                let path = criterion.get("path").and_then(Value::as_str).unwrap_or("");
                let op = criterion.get("op").and_then(Value::as_str).unwrap_or("eq");
                let expected = criterion.get("expected").cloned().unwrap_or(Value::Null);
                let mut actual = &value;
                let mut found = true;
                for part in path.split('.').filter(|p| !p.is_empty()) {
                    match actual {
                        Value::Object(map) => match map.get(part) {
                            Some(next) => actual = next,
                            None => { found = false; break; }
                        },
                        Value::Array(items) => match part.parse::<usize>()
                            .ok().and_then(|i| items.get(i)) {
                            Some(next) => actual = next,
                            None => { found = false; break; }
                        },
                        _ => { found = false; break; }
                    }
                }
                let pass = match op {
                    "exists" => found,
                    "eq" => found && *actual == expected,
                    "ne" => found && *actual != expected,
                    "gt" | "gte" | "lt" | "lte" => {
                        match (actual.as_f64(), expected.as_f64()) {
                            (Some(x), Some(y)) => match op {
                                "gt" => x > y, "gte" => x >= y,
                                "lt" => x < y, _ => x <= y,
                            },
                            _ => false,
                        }
                    }
                    "contains" => match (actual.as_str(), expected.as_str()) {
                        (Some(x), Some(y)) => x.contains(y),
                        _ => actual.as_array()
                            .map(|items| items.contains(&expected)).unwrap_or(false),
                    },
                    other => return Err(SkillError::invalid_input(
                        format!("unknown verify op '{other}'"))),
                };
                checks.push(json!({"path": path, "op": op, "expected": expected,
                    "actual": if found { actual.clone() } else { Value::Null }, "pass": pass}));
            }
            if checks.is_empty() {
                return Err(SkillError::invalid_input("criteria must not be empty"));
            }
            let passed = checks.iter().filter(|c| c["pass"] == json!(true)).count();
            Ok(json!({"result": {"verified": passed == checks.len(),
                "passed": passed, "total": checks.len(), "checks": checks}}))
        },
    ));

    v.push(skill(
        converted("telegram.automation-dry-run", "Telegram automation dry run", "telegram",
            "Native: dry-run args.rules [{name, contains?, regex_free_pattern?, action}] against args.text; reports which rules would fire. Sends nothing and touches no Telegram account.",
            &["telegram", "automation", "dry-run", "rules"],
            json!({"text": "Buy followers cheap, message me",
                   "rules": [{"name": "spam-offer", "contains": "buy followers", "action": "flag-for-review"},
                             {"name": "greeting", "contains": "hello", "action": "welcome"}]})),
        |input| {
            let a = args(input)?;
            let text = arg_str(a, "text")?.to_lowercase();
            let mut fired = Vec::new();
            let mut checked = 0usize;
            for rule in arg_arr(a, "rules")? {
                checked += 1;
                let name = rule.get("name").and_then(Value::as_str).unwrap_or("rule");
                let action = rule.get("action").and_then(Value::as_str).unwrap_or("flag-for-review");
                let contains = rule.get("contains").and_then(Value::as_str)
                    .map(|s| s.to_lowercase());
                let all_of: Vec<String> = rule.get("all_of").and_then(Value::as_array)
                    .map(|arr| arr.iter().filter_map(Value::as_str)
                        .map(|s| s.to_lowercase()).collect()).unwrap_or_default();
                let matched = contains.as_ref().map(|c| text.contains(c.as_str()))
                    .unwrap_or(false)
                    || (!all_of.is_empty() && all_of.iter().all(|c| text.contains(c.as_str())));
                if matched {
                    fired.push(json!({"rule": name, "action": action,
                        "would_send": false, "note": "dry run only"}));
                }
            }
            Ok(json!({"result": {"rules_checked": checked, "fired": fired,
                "sent": false}}))
        },
    ));

    v
}

// ---------------------------------------------------------------------------
// New hand-written native skills (wave 12)
// ---------------------------------------------------------------------------

const STOPWORDS: &[&str] = &[
    "the", "a", "an", "and", "or", "of", "to", "in", "is", "it", "for", "on", "with",
    "as", "at", "by", "this", "that", "you", "your", "we", "are", "be", "how", "what",
    "from", "will", "can", "all", "one", "our", "out", "now", "get", "has", "have",
];

fn syllables(word: &str) -> usize {
    let mut count = 0;
    let mut prev_vowel = false;
    for ch in word.chars().filter(|c| c.is_ascii_alphabetic()) {
        let vowel = "aeiouy".contains(ch.to_ascii_lowercase());
        if vowel && !prev_vowel {
            count += 1;
        }
        prev_vowel = vowel;
    }
    if word.ends_with('e') && count > 1 {
        count -= 1;
    }
    count.max(1)
}

pub(crate) fn hex_color(rgb: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])
}

fn parse_hex_color(text: &str) -> Result<[u8; 3], SkillError> {
    let cleaned = text.trim().trim_start_matches('#');
    if cleaned.len() != 6 || !cleaned.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(SkillError::invalid_input(format!("bad hex colour '{text}'")));
    }
    let value = u32::from_str_radix(cleaned, 16).unwrap();
    Ok([((value >> 16) & 0xff) as u8, ((value >> 8) & 0xff) as u8, (value & 0xff) as u8])
}

fn relative_luminance(rgb: [u8; 3]) -> f64 {
    let channel = |c: u8| {
        let c = c as f64 / 255.0;
        if c <= 0.03928 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * channel(rgb[0]) + 0.7152 * channel(rgb[1]) + 0.0722 * channel(rgb[2])
}

const WAV_EXAMPLE_B64: &str = "UklGRmQBAABXQVZFZm10IBAAAAABAAEAQB8AAIA+AAACABAAZGF0YUABAAAAAK0VyygVN90+NT8UOFIqjxcCAjrsx9j3yYzBgsD7xjHUlub8+9oRnSXuNPw9tj/oOUAtPxsFBhbwCNw6zIzCIcBExVnR8+L79/UNSiKRMt089z+AOwEw1B4CCgP0bd+xzsrDAcDKw7HObd8D9AIK1B4BMIA79z/dPJEySiL1Dfv38+JZ0UTFIcCMwjrMCNwW8AUGPxtALeg5tj/8Pe40nSXaEfz7luYx1PvGgsCMwffJx9g67AICjxdSKhQ4NT/dPhU3yyitFQAAU+o11+vII8HLwOzHrtVx6P79xhM5Jwk2dD5+PwU5zytqGQQEJu5j2hLLBMJKwBjGwNLB5Pv56g/4I8YzdD3fP7w6py4NHQUIC/K23W/NI8MJwIDE/88s4f71/QuTIE8xNjz/PzY8TzGTIP0L/vUs4f/PgMQJwA==";
const PPM_EXAMPLE_B64: &str = "UDYKNCAyCjI1NQr/AAAA/wAAAP////8AAACAgID//wAA//8=";

/// All wave-12 hand-written native skills (converted seeds are in
/// [`converted_skills`]).
pub fn depth_skills() -> Vec<Arc<dyn Skill>> {
    let mut v: Vec<Arc<dyn Skill>> = Vec::new();

    // -- text analysis ------------------------------------------------------
    v.push(skill(
        descriptor("text.readability", "Readability scores", "text",
            "Flesch reading ease and Flesch-Kincaid grade for narration or article text.",
            vec![Port::req("text", PortType::Text, "Input text")],
            vec![Port::req("scores", PortType::Json, "Readability scores")],
            &["text", "readability", "script"],
            json!({"text": "The shop opens early. We count the money and write every sale in the book."})),
        |input| {
            let text = req_str(input, "text")?;
            let words: Vec<&str> = text.split_whitespace().collect();
            let sentence_count = sentences(text).len().max(1);
            if words.is_empty() {
                return Err(SkillError::invalid_input("text must not be empty"));
            }
            let syllable_count: usize = words.iter().map(|w| syllables(w)).sum();
            let words_per_sentence = words.len() as f64 / sentence_count as f64;
            let syllables_per_word = syllable_count as f64 / words.len() as f64;
            let flesch = 206.835 - 1.015 * words_per_sentence - 84.6 * syllables_per_word;
            let grade = 0.39 * words_per_sentence + 11.8 * syllables_per_word - 15.59;
            Ok(json!({"scores": {"words": words.len(), "sentences": sentence_count,
                "flesch_reading_ease": round3(flesch),
                "flesch_kincaid_grade": round3(grade.max(0.0))}}))
        },
    ));

    v.push(skill(
        descriptor("text.keywords", "Keyword extraction", "text",
            "Extract ranked keywords by term frequency, stopwords removed.",
            vec![Port::req("text", PortType::Text, "Input text"),
                 Port::opt("limit", PortType::Number, "Max keywords (default 10)")],
            vec![Port::req("keywords", PortType::Json, "Ranked {word, count}")],
            &["text", "keywords", "seo", "publish"],
            json!({"text": "A shop database tracks shop sales. The database makes sales reports easy for the shop."})),
        |input| {
            let text = req_str(input, "text")?.to_lowercase();
            let limit = opt_f64(input, "limit", 10.0).max(1.0) as usize;
            let mut counts: HashMap<String, usize> = HashMap::new();
            for word in text.split(|c: char| !c.is_alphanumeric()) {
                if word.len() >= 3 && !STOPWORDS.contains(&word) {
                    *counts.entry(word.to_string()).or_insert(0) += 1;
                }
            }
            let mut ranked: Vec<(String, usize)> = counts.into_iter().collect();
            ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            let keywords: Vec<Value> = ranked.into_iter().take(limit)
                .map(|(word, count)| json!({"word": word, "count": count})).collect();
            Ok(json!({"keywords": keywords}))
        },
    ));

    v.push(skill(
        descriptor("text.summarize", "Extractive summary", "text",
            "Pick the highest-scoring sentences (keyword overlap) in original order.",
            vec![Port::req("text", PortType::Text, "Input text"),
                 Port::opt("sentences", PortType::Number, "Sentences to keep (default 3)")],
            vec![Port::req("summary", PortType::Text, "Summary text"),
                 Port::req("kept", PortType::Json, "Kept sentence indexes")],
            &["text", "summary", "script"],
            json!({"text": "Cats sleep all day. The shop database tracks every sale in the shop. Rain fell on the road. A good database makes shop reports fast and clear. Birds sang outside.", "sentences": 2})),
        |input| {
            let text = req_str(input, "text")?;
            let keep = opt_f64(input, "sentences", 3.0).max(1.0) as usize;
            let parts = sentences(text);
            if parts.is_empty() {
                return Err(SkillError::invalid_input("text has no sentences"));
            }
            let mut freq: HashMap<String, usize> = HashMap::new();
            for word in text.to_lowercase().split(|c: char| !c.is_alphanumeric()) {
                if word.len() >= 3 && !STOPWORDS.contains(&word) {
                    *freq.entry(word.to_string()).or_insert(0) += 1;
                }
            }
            let mut scored: Vec<(usize, f64)> = parts.iter().enumerate().map(|(i, s)| {
                let score: usize = s.to_lowercase()
                    .split(|c: char| !c.is_alphanumeric())
                    .map(|w| freq.get(w).copied().unwrap_or(0)).sum();
                (i, score as f64 / word_count(s).max(1) as f64)
            }).collect();
            scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
            let mut kept: Vec<usize> = scored.into_iter().take(keep.min(parts.len()))
                .map(|(i, _)| i).collect();
            kept.sort_unstable();
            let summary = kept.iter().map(|i| parts[*i].as_str())
                .collect::<Vec<_>>().join(". ");
            Ok(json!({"summary": format!("{summary}."), "kept": kept}))
        },
    ));

    v.push(skill(
        descriptor("text.diff", "Line diff", "text",
            "Unified-style line diff (LCS based) between two texts.",
            vec![Port::req("before", PortType::Text, "Original text"),
                 Port::req("after", PortType::Text, "New text")],
            vec![Port::req("diff", PortType::Text, "Diff lines with +/-/space prefixes"),
                 Port::req("stats", PortType::Json, "Added/removed counts")],
            &["text", "diff", "edit"],
            json!({"before": "intro\nsteps\noutro", "after": "intro\nsteps\nrecap\noutro"})),
        |input| {
            let before: Vec<&str> = req_str(input, "before")?.lines().collect();
            let after: Vec<&str> = req_str(input, "after")?.lines().collect();
            let (n, m) = (before.len(), after.len());
            let mut lcs = vec![vec![0usize; m + 1]; n + 1];
            for i in (0..n).rev() {
                for j in (0..m).rev() {
                    lcs[i][j] = if before[i] == after[j] {
                        lcs[i + 1][j + 1] + 1
                    } else {
                        lcs[i + 1][j].max(lcs[i][j + 1])
                    };
                }
            }
            let mut lines = Vec::new();
            let (mut added, mut removed) = (0usize, 0usize);
            let (mut i, mut j) = (0usize, 0usize);
            while i < n && j < m {
                if before[i] == after[j] {
                    lines.push(format!("  {}", before[i]));
                    i += 1; j += 1;
                } else if lcs[i + 1][j] >= lcs[i][j + 1] {
                    lines.push(format!("- {}", before[i]));
                    removed += 1; i += 1;
                } else {
                    lines.push(format!("+ {}", after[j]));
                    added += 1; j += 1;
                }
            }
            while i < n { lines.push(format!("- {}", before[i])); removed += 1; i += 1; }
            while j < m { lines.push(format!("+ {}", after[j])); added += 1; j += 1; }
            Ok(json!({"diff": lines.join("\n"),
                "stats": {"added": added, "removed": removed}}))
        },
    ));

    v.push(skill(
        descriptor("text.similarity", "Text similarity", "text",
            "Levenshtein distance and normalized similarity between two strings.",
            vec![Port::req("a", PortType::Text, "First string"),
                 Port::req("b", PortType::Text, "Second string")],
            vec![Port::req("distance", PortType::Number, "Edit distance"),
                 Port::req("similarity", PortType::Number, "0..1 similarity")],
            &["text", "similarity", "dedupe"],
            json!({"a": "shop database", "b": "shop databases"})),
        |input| {
            let a: Vec<char> = req_str(input, "a")?.chars().collect();
            let b: Vec<char> = req_str(input, "b")?.chars().collect();
            let mut prev: Vec<usize> = (0..=b.len()).collect();
            for i in 1..=a.len() {
                let mut cur = vec![i];
                for j in 1..=b.len() {
                    cur.push((prev[j] + 1).min(cur[j - 1] + 1)
                        .min(prev[j - 1] + usize::from(a[i - 1] != b[j - 1])));
                }
                prev = cur;
            }
            let distance = prev[b.len()];
            let longest = a.len().max(b.len()).max(1);
            Ok(json!({"distance": distance,
                "similarity": round3(1.0 - distance as f64 / longest as f64)}))
        },
    ));

    v.push(skill(
        descriptor("text.dedupe-lines", "Dedupe lines", "text",
            "Remove duplicate lines, keeping first occurrence order.",
            vec![Port::req("text", PortType::Text, "Input text")],
            vec![Port::req("text", PortType::Text, "Deduped text"),
                 Port::req("removed", PortType::Number, "Lines removed")],
            &["text", "dedupe", "clean"],
            json!({"text": "tea\nsugar\ntea\nrice\nsugar"})),
        |input| {
            let text = req_str(input, "text")?;
            let mut seen = HashSet::new();
            let mut kept = Vec::new();
            let mut removed = 0usize;
            for line in text.lines() {
                if seen.insert(line.to_string()) {
                    kept.push(line);
                } else {
                    removed += 1;
                }
            }
            Ok(json!({"text": kept.join("\n"), "removed": removed}))
        },
    ));

    // -- data ---------------------------------------------------------------
    v.push(skill(
        descriptor("data.json-path", "JSON path query", "data",
            "Read a dotted path (a.b.0) from a JSON value; missing paths report found=false.",
            vec![Port::req("value", PortType::Json, "JSON value"),
                 Port::req("path", PortType::Text, "Dotted path")],
            vec![Port::req("found", PortType::Bool, "Path exists"),
                 Port::req("result", PortType::Json, "Value at path or null")],
            &["json", "data", "query"],
            json!({"value": {"render": {"width": 1920}}, "path": "render.width"})),
        |input| {
            let path = req_str(input, "path")?;
            let mut current = input.get("value").cloned().unwrap_or(Value::Null);
            for part in path.split('.').filter(|p| !p.is_empty()) {
                let next = match &current {
                    Value::Object(map) => map.get(part).cloned(),
                    Value::Array(items) => part.parse::<usize>().ok()
                        .and_then(|i| items.get(i)).cloned(),
                    _ => None,
                };
                match next {
                    Some(value) => current = value,
                    None => return Ok(json!({"found": false, "result": Value::Null})),
                }
            }
            Ok(json!({"found": true, "result": current}))
        },
    ));

    v.push(skill(
        descriptor("data.json-flatten", "Flatten JSON", "data",
            "Flatten nested JSON into dotted-path leaf entries.",
            vec![Port::req("value", PortType::Json, "JSON value")],
            vec![Port::req("flat", PortType::Json, "Dotted path to leaf value")],
            &["json", "data", "flatten"],
            json!({"value": {"a": {"b": 1}, "c": [2, 3]}})),
        |input| {
            fn walk(value: &Value, prefix: &str, out: &mut Map<String, Value>) {
                match value {
                    Value::Object(map) if !map.is_empty() => {
                        for (key, child) in map {
                            let path = if prefix.is_empty() { key.clone() }
                                else { format!("{prefix}.{key}") };
                            walk(child, &path, out);
                        }
                    }
                    Value::Array(items) if !items.is_empty() => {
                        for (i, child) in items.iter().enumerate() {
                            walk(child, &format!("{prefix}.{i}"), out);
                        }
                    }
                    leaf => { out.insert(prefix.to_string(), leaf.clone()); }
                }
            }
            let mut flat = Map::new();
            walk(input.get("value").unwrap_or(&Value::Null), "", &mut flat);
            Ok(json!({"flat": Value::Object(flat)}))
        },
    ));

    v.push(skill(
        descriptor("data.json-merge", "Deep merge JSON", "data",
            "Deep-merge two JSON objects; the second wins on conflicts.",
            vec![Port::req("base", PortType::Json, "Base object"),
                 Port::req("overlay", PortType::Json, "Overlay object")],
            vec![Port::req("merged", PortType::Json, "Merged object")],
            &["json", "data", "merge", "config"],
            json!({"base": {"a": 1, "b": {"x": 1, "y": 2}}, "overlay": {"b": {"y": 3}}})),
        |input| {
            fn merge(base: &Value, overlay: &Value) -> Value {
                match (base, overlay) {
                    (Value::Object(a), Value::Object(b)) => {
                        let mut out = a.clone();
                        for (key, value) in b {
                            let merged = match out.get(key) {
                                Some(existing) => merge(existing, value),
                                None => value.clone(),
                            };
                            out.insert(key.clone(), merged);
                        }
                        Value::Object(out)
                    }
                    (_, overlay) => overlay.clone(),
                }
            }
            let base = input.get("base").cloned().unwrap_or(Value::Null);
            let overlay = input.get("overlay").cloned().unwrap_or(Value::Null);
            Ok(json!({"merged": merge(&base, &overlay)}))
        },
    ));

    v.push(skill(
        descriptor("data.json-schema-infer", "Infer JSON schema", "data",
            "Infer a JSON-Schema-shaped description (types, required keys, item types) from a sample value.",
            vec![Port::req("value", PortType::Json, "Sample JSON value")],
            vec![Port::req("schema", PortType::Json, "Inferred schema")],
            &["json", "data", "schema"],
            json!({"value": {"title": "Shop", "price": 120, "tags": ["a", "b"]}})),
        |input| {
            fn infer(value: &Value) -> Value {
                match value {
                    Value::Null => json!({"type": "null"}),
                    Value::Bool(_) => json!({"type": "boolean"}),
                    Value::Number(n) => json!({"type": if n.is_i64() || n.is_u64() {
                        "integer" } else { "number" }}),
                    Value::String(_) => json!({"type": "string"}),
                    Value::Array(items) => json!({"type": "array",
                        "items": items.first().map(infer).unwrap_or(json!({}))}),
                    Value::Object(map) => {
                        let properties: Map<String, Value> = map.iter()
                            .map(|(k, v)| (k.clone(), infer(v))).collect();
                        json!({"type": "object", "properties": properties,
                            "required": map.keys().collect::<Vec<_>>()})
                    }
                }
            }
            Ok(json!({"schema": infer(input.get("value").unwrap_or(&Value::Null))}))
        },
    ));

    v.push(skill(
        descriptor("data.csv-stats", "CSV column statistics", "data",
            "Per-column numeric statistics (count, min, max, mean) for CSV text with a header row.",
            vec![Port::req("text", PortType::Text, "CSV text")],
            vec![Port::req("columns", PortType::Json, "Column statistics")],
            &["csv", "data", "stats"],
            json!({"text": "item,price,qty\nTea,120,2\nSugar,80,5\nRice,200,1\n"})),
        |input| {
            let text = req_str(input, "text")?;
            let mut lines = text.lines().filter(|l| !l.trim().is_empty());
            let header: Vec<String> = lines.next()
                .ok_or_else(|| SkillError::invalid_input("CSV needs a header row"))?
                .split(',').map(|h| h.trim().to_string()).collect();
            let mut columns: Vec<Vec<f64>> = vec![Vec::new(); header.len()];
            let mut rows = 0usize;
            for line in lines {
                rows += 1;
                for (i, cell) in line.split(',').enumerate() {
                    if let Ok(n) = cell.trim().parse::<f64>() {
                        if let Some(column) = columns.get_mut(i) {
                            column.push(n);
                        }
                    }
                }
            }
            let out: Vec<Value> = header.iter().zip(columns.iter()).map(|(name, values)| {
                if values.is_empty() {
                    json!({"column": name, "numeric_count": 0})
                } else {
                    let sum: f64 = values.iter().sum();
                    json!({"column": name, "numeric_count": values.len(),
                        "min": values.iter().copied().fold(f64::INFINITY, f64::min),
                        "max": values.iter().copied().fold(f64::NEG_INFINITY, f64::max),
                        "mean": round3(sum / values.len() as f64), "sum": round3(sum)})
                }
            }).collect();
            Ok(json!({"columns": out, "rows": rows}))
        },
    ));

    v.push(skill(
        descriptor("data.markdown-table-parse", "Parse Markdown table", "data",
            "Parse a Markdown table into headers and row objects.",
            vec![Port::req("text", PortType::Text, "Markdown table")],
            vec![Port::req("headers", PortType::Json, "Header strings"),
                 Port::req("rows", PortType::Json, "Row objects")],
            &["markdown", "data", "table", "parse"],
            json!({"text": "| Item | Price |\n| --- | --- |\n| Tea | 120 |\n| Sugar | 80 |"})),
        |input| {
            let text = req_str(input, "text")?;
            let parse_row = |line: &str| -> Vec<String> {
                line.trim().trim_matches('|').split('|')
                    .map(|c| c.trim().to_string()).collect()
            };
            let mut lines = text.lines().filter(|l| l.contains('|'));
            let headers = parse_row(lines.next()
                .ok_or_else(|| SkillError::invalid_input("no Markdown table found"))?);
            let mut rows = Vec::new();
            for line in lines {
                let cells = parse_row(line);
                if cells.iter().all(|c| c.chars().all(|ch| ch == '-' || ch == ':')) {
                    continue;
                }
                let mut obj = Map::new();
                for (i, header) in headers.iter().enumerate() {
                    let cell = cells.get(i).cloned().unwrap_or_default();
                    let value = cell.parse::<f64>().map(|n| json!(n))
                        .unwrap_or_else(|_| json!(cell));
                    obj.insert(header.clone(), value);
                }
                rows.push(Value::Object(obj));
            }
            Ok(json!({"headers": headers, "rows": rows}))
        },
    ));

    // -- statistics ---------------------------------------------------------
    v.push(skill(
        descriptor("stats.summary", "Descriptive statistics", "data/stats",
            "Mean, median, mode-ish quartiles, standard deviation, min and max of a number list.",
            vec![Port::req("values", PortType::Json, "Array of numbers")],
            vec![Port::req("stats", PortType::Json, "Summary statistics")],
            &["stats", "data", "numbers"],
            json!({"values": [4, 8, 15, 16, 23, 42]})),
        |input| {
            let mut values = numbers(input.get("values").unwrap_or(&Value::Null))?;
            values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let n = values.len() as f64;
            let mean = values.iter().sum::<f64>() / n;
            let variance = values.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / n;
            let percentile = |p: f64| {
                let rank = p * (n - 1.0);
                let lo = rank.floor() as usize;
                let hi = (lo + 1).min(values.len() - 1);
                values[lo] + (values[hi] - values[lo]) * (rank - lo as f64)
            };
            Ok(json!({"stats": {"count": values.len(), "mean": round3(mean),
                "median": round3(percentile(0.5)), "q1": round3(percentile(0.25)),
                "q3": round3(percentile(0.75)), "stddev": round3(variance.sqrt()),
                "min": values[0], "max": values[values.len() - 1],
                "sum": round3(values.iter().sum())}}))
        },
    ));

    v.push(skill(
        descriptor("stats.regression", "Linear regression", "data/stats",
            "Least-squares line fit y = slope*x + intercept with R-squared for paired points.",
            vec![Port::req("points", PortType::Json, "Array of [x, y] pairs")],
            vec![Port::req("fit", PortType::Json, "Slope, intercept, R-squared")],
            &["stats", "regression", "trend"],
            json!({"points": [[1, 3], [2, 5], [3, 7], [4, 9]]})),
        |input| {
            let points = req_arr(input, "points")?;
            let pairs: Vec<(f64, f64)> = points.iter().filter_map(|p| {
                let arr = p.as_array()?;
                Some((arr.first()?.as_f64()?, arr.get(1)?.as_f64()?))
            }).collect();
            if pairs.len() < 2 {
                return Err(SkillError::invalid_input("need at least two [x, y] points"));
            }
            let n = pairs.len() as f64;
            let mean_x = pairs.iter().map(|p| p.0).sum::<f64>() / n;
            let mean_y = pairs.iter().map(|p| p.1).sum::<f64>() / n;
            let sxy: f64 = pairs.iter().map(|p| (p.0 - mean_x) * (p.1 - mean_y)).sum();
            let sxx: f64 = pairs.iter().map(|p| (p.0 - mean_x).powi(2)).sum();
            if sxx == 0.0 {
                return Err(SkillError::invalid_input("x values must vary"));
            }
            let slope = sxy / sxx;
            let intercept = mean_y - slope * mean_x;
            let ss_tot: f64 = pairs.iter().map(|p| (p.1 - mean_y).powi(2)).sum();
            let ss_res: f64 = pairs.iter()
                .map(|p| (p.1 - (slope * p.0 + intercept)).powi(2)).sum();
            let r2 = if ss_tot == 0.0 { 1.0 } else { 1.0 - ss_res / ss_tot };
            Ok(json!({"fit": {"slope": round3(slope), "intercept": round3(intercept),
                "r_squared": round3(r2), "points": pairs.len()}}))
        },
    ));

    v.push(skill(
        descriptor("stats.moving-average", "Moving average", "data/stats",
            "Simple moving average series with a window size.",
            vec![Port::req("values", PortType::Json, "Array of numbers"),
                 Port::opt("window", PortType::Number, "Window size (default 3)")],
            vec![Port::req("averages", PortType::Json, "Moving averages")],
            &["stats", "trend", "series"],
            json!({"values": [10, 12, 14, 13, 16, 18], "window": 3})),
        |input| {
            let values = numbers(input.get("values").unwrap_or(&Value::Null))?;
            let window = (opt_f64(input, "window", 3.0) as usize).max(1);
            if window > values.len() {
                return Err(SkillError::invalid_input("window exceeds series length"));
            }
            let averages: Vec<Value> = values.windows(window)
                .map(|w| json!(round3(w.iter().sum::<f64>() / window as f64))).collect();
            Ok(json!({"averages": averages}))
        },
    ));

    v.push(skill(
        descriptor("stats.outliers", "Outlier detection", "data/stats",
            "Flag outliers by the IQR fence method (1.5 x IQR beyond quartiles).",
            vec![Port::req("values", PortType::Json, "Array of numbers")],
            vec![Port::req("result", PortType::Json, "Fences and outlier values with indexes")],
            &["stats", "outliers", "qc"],
            json!({"values": [10, 11, 12, 11, 10, 12, 95]})),
        |input| {
            let values = numbers(input.get("values").unwrap_or(&Value::Null))?;
            let mut sorted = values.clone();
            sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let percentile = |p: f64| {
                let rank = p * (sorted.len() - 1) as f64;
                let lo = rank.floor() as usize;
                let hi = (lo + 1).min(sorted.len() - 1);
                sorted[lo] + (sorted[hi] - sorted[lo]) * (rank - lo as f64)
            };
            let (q1, q3) = (percentile(0.25), percentile(0.75));
            let iqr = q3 - q1;
            let (low, high) = (q1 - 1.5 * iqr, q3 + 1.5 * iqr);
            let outliers: Vec<Value> = values.iter().enumerate()
                .filter(|(_, x)| **x < low || **x > high)
                .map(|(i, x)| json!({"index": i, "value": x})).collect();
            Ok(json!({"result": {"q1": round3(q1), "q3": round3(q3),
                "low_fence": round3(low), "high_fence": round3(high),
                "outliers": outliers}}))
        },
    ));

    // -- colour -------------------------------------------------------------
    v.push(skill(
        descriptor("color.convert", "Colour conversion", "media/effects-color-audio",
            "Convert a hex colour to RGB, HSL and HSV.",
            vec![Port::req("hex", PortType::Text, "Hex colour like #175CD3")],
            vec![Port::req("color", PortType::Json, "RGB/HSL/HSV values")],
            &["color", "convert", "design"],
            json!({"hex": "#175CD3"})),
        |input| {
            let rgb = parse_hex_color(req_str(input, "hex")?)?;
            let (r, g, b) = (rgb[0] as f64 / 255.0, rgb[1] as f64 / 255.0, rgb[2] as f64 / 255.0);
            let max = r.max(g).max(b);
            let min = r.min(g).min(b);
            let delta = max - min;
            let hue = if delta == 0.0 { 0.0 }
                else if max == r { 60.0 * (((g - b) / delta) % 6.0) }
                else if max == g { 60.0 * ((b - r) / delta + 2.0) }
                else { 60.0 * ((r - g) / delta + 4.0) };
            let hue = ((hue % 360.0) + 360.0) % 360.0;
            let lightness = (max + min) / 2.0;
            let saturation = if delta == 0.0 { 0.0 }
                else { delta / (1.0 - (2.0 * lightness - 1.0).abs()) };
            let hsv_saturation = if max == 0.0 { 0.0 } else { delta / max };
            Ok(json!({"color": {"hex": hex_color(rgb), "rgb": rgb,
                "hsl": [round3(hue), round3(saturation * 100.0), round3(lightness * 100.0)],
                "hsv": [round3(hue), round3(hsv_saturation * 100.0), round3(max * 100.0)]}}))
        },
    ));

    v.push(skill(
        descriptor("color.contrast", "WCAG contrast ratio", "media/effects-color-audio",
            "WCAG contrast ratio between foreground and background hex colours, with AA/AAA verdicts.",
            vec![Port::req("foreground", PortType::Text, "Foreground hex"),
                 Port::req("background", PortType::Text, "Background hex")],
            vec![Port::req("contrast", PortType::Json, "Ratio and verdicts")],
            &["color", "contrast", "accessibility", "caption"],
            json!({"foreground": "#FFFFFF", "background": "#101828"})),
        |input| {
            let fg = relative_luminance(parse_hex_color(req_str(input, "foreground")?)?);
            let bg = relative_luminance(parse_hex_color(req_str(input, "background")?)?);
            let ratio = (fg.max(bg) + 0.05) / (fg.min(bg) + 0.05);
            Ok(json!({"contrast": {"ratio": round3(ratio),
                "aa_normal": ratio >= 4.5, "aa_large": ratio >= 3.0,
                "aaa_normal": ratio >= 7.0}}))
        },
    ));

    v.push(skill(
        descriptor("color.mix", "Mix colours", "media/effects-color-audio",
            "Blend two hex colours by a ratio (0 = first, 1 = second).",
            vec![Port::req("a", PortType::Text, "First hex colour"),
                 Port::req("b", PortType::Text, "Second hex colour"),
                 Port::opt("ratio", PortType::Number, "Blend ratio (default 0.5)")],
            vec![Port::req("hex", PortType::Text, "Mixed hex colour")],
            &["color", "mix", "design"],
            json!({"a": "#000000", "b": "#FFFFFF", "ratio": 0.25})),
        |input| {
            let a = parse_hex_color(req_str(input, "a")?)?;
            let b = parse_hex_color(req_str(input, "b")?)?;
            let ratio = opt_f64(input, "ratio", 0.5).clamp(0.0, 1.0);
            let mixed = [0, 1, 2].map(|i|
                (a[i] as f64 + (b[i] as f64 - a[i] as f64) * ratio).round() as u8);
            Ok(json!({"hex": hex_color(mixed)}))
        },
    ));

    // -- time ---------------------------------------------------------------
    v.push(skill(
        descriptor("time.duration-parse", "Parse duration", "timing",
            "Parse durations like 1h30m, 90s, 2:30 or 1:02:03 into seconds.",
            vec![Port::req("text", PortType::Text, "Duration text")],
            vec![Port::req("seconds", PortType::Number, "Total seconds")],
            &["time", "duration", "parse"],
            json!({"text": "1h30m"})),
        |input| {
            let text = req_str(input, "text")?.trim().to_lowercase();
            let seconds = if text.contains(':') {
                let parts: Vec<&str> = text.split(':').collect();
                let mut total = 0.0;
                for part in &parts {
                    total = total * 60.0 + part.parse::<f64>()
                        .map_err(|_| SkillError::invalid_input("bad duration"))?;
                }
                total
            } else {
                let mut total = 0.0;
                let mut number = String::new();
                let mut seen = false;
                for ch in text.chars() {
                    if ch.is_ascii_digit() || ch == '.' {
                        number.push(ch);
                    } else if ch.is_whitespace() {
                        continue;
                    } else {
                        let value: f64 = number.parse()
                            .map_err(|_| SkillError::invalid_input("bad duration"))?;
                        number.clear();
                        seen = true;
                        total += match ch {
                            'h' => value * 3600.0,
                            'm' => value * 60.0,
                            's' => value,
                            other => return Err(SkillError::invalid_input(
                                format!("unknown duration unit '{other}'"))),
                        };
                    }
                }
                if !number.is_empty() {
                    total += number.parse::<f64>()
                        .map_err(|_| SkillError::invalid_input("bad duration"))?;
                    seen = true;
                }
                if !seen {
                    return Err(SkillError::invalid_input("empty duration"));
                }
                total
            };
            Ok(json!({"seconds": round3(seconds)}))
        },
    ));

    v.push(skill(
        descriptor("time.duration-format", "Format duration", "timing",
            "Format seconds as H:MM:SS, MM:SS and a human phrase.",
            vec![Port::req("seconds", PortType::Number, "Seconds")],
            vec![Port::req("formatted", PortType::Json, "Formatted forms")],
            &["time", "duration", "format"],
            json!({"seconds": 3725})),
        |input| {
            let total = req_f64(input, "seconds")?.max(0.0).round() as u64;
            let (h, m, s) = (total / 3600, (total / 60) % 60, total % 60);
            Ok(json!({"formatted": {
                "h_mm_ss": format!("{h}:{m:02}:{s:02}"),
                "mm_ss": format!("{:02}:{s:02}", total / 60),
                "human": format!("{}h {}m {}s", h, m, s)}}))
        },
    ));

    v.push(skill(
        descriptor("time.timecode", "Timecode conversion", "timing",
            "Convert between frame count and HH:MM:SS:FF timecode at a frame rate (non-drop-frame).",
            vec![Port::opt("frames", PortType::Number, "Frame count"),
                 Port::opt("timecode", PortType::Text, "HH:MM:SS:FF timecode"),
                 Port::opt("fps", PortType::Number, "Frame rate (default 30)")],
            vec![Port::req("result", PortType::Json, "Converted values")],
            &["time", "timecode", "frames", "editing"],
            json!({"frames": 54321, "fps": 30})),
        |input| {
            let fps = opt_f64(input, "fps", 30.0);
            if fps <= 0.0 {
                return Err(SkillError::invalid_input("fps must be positive"));
            }
            let frames = if let Some(tc) = input.get("timecode").and_then(Value::as_str) {
                let parts: Vec<&str> = tc.split(':').collect();
                if parts.len() != 4 {
                    return Err(SkillError::invalid_input("timecode must be HH:MM:SS:FF"));
                }
                let n: Vec<f64> = parts.iter()
                    .map(|p| p.parse::<f64>().map_err(|_| SkillError::invalid_input("bad timecode")))
                    .collect::<Result<_, _>>()?;
                ((n[0] * 3600.0 + n[1] * 60.0 + n[2]) * fps + n[3]).round() as u64
            } else {
                opt_f64(input, "frames", 0.0).max(0.0).round() as u64
            };
            let fps_u = fps.round() as u64;
            let total_seconds = frames / fps_u.max(1);
            Ok(json!({"result": {"frames": frames,
                "timecode": format!("{:02}:{:02}:{:02}:{:02}",
                    total_seconds / 3600, (total_seconds / 60) % 60,
                    total_seconds % 60, frames % fps_u.max(1)),
                "seconds": round3(frames as f64 / fps)}}))
        },
    ));

    v.push(skill(
        descriptor("time.schedule-slots", "Schedule slots", "timing",
            "Generate evenly spaced posting/schedule slots from a start minute-of-day, count and interval, wrapping past midnight with day offsets.",
            vec![Port::req("start", PortType::Text, "Start HH:MM"),
                 Port::opt("count", PortType::Number, "Slots (default 4)"),
                 Port::opt("interval_minutes", PortType::Number, "Interval (default 180)")],
            vec![Port::req("slots", PortType::Json, "Slots with day offsets")],
            &["time", "schedule", "publish"],
            json!({"start": "09:00", "count": 4, "interval_minutes": 240})),
        |input| {
            let start = req_str(input, "start")?;
            let parts: Vec<&str> = start.split(':').collect();
            if parts.len() != 2 {
                return Err(SkillError::invalid_input("start must be HH:MM"));
            }
            let base: i64 = parts[0].parse::<i64>().map_err(|_| SkillError::invalid_input("bad start"))? * 60
                + parts[1].parse::<i64>().map_err(|_| SkillError::invalid_input("bad start"))?;
            let count = opt_f64(input, "count", 4.0).max(1.0) as i64;
            let interval = opt_f64(input, "interval_minutes", 180.0) as i64;
            let slots: Vec<Value> = (0..count).map(|i| {
                let minute = base + i * interval;
                json!({"day_offset": minute.div_euclid(1440),
                    "time": format!("{:02}:{:02}", minute.rem_euclid(1440) / 60,
                        minute.rem_euclid(1440) % 60)})
            }).collect();
            Ok(json!({"slots": slots}))
        },
    ));

    // -- subtitles depth ------------------------------------------------------
    v.push(skill(
        descriptor("subtitle.merge-cues", "Merge short cues", "media/speech-captions",
            "Merge neighbouring cues separated by tiny gaps up to a max length and duration.",
            vec![Port::req("cues", PortType::Cues, "Cues"),
                 Port::opt("max_gap_s", PortType::Number, "Max gap to merge (default 0.3)"),
                 Port::opt("max_chars", PortType::Number, "Max merged length (default 84)")],
            vec![Port::req("cues", PortType::Cues, "Merged cues")],
            &["subtitle", "caption", "merge"],
            json!({"cues": [{"start":0,"end":1,"text":"Welcome"},{"start":1.1,"end":2,"text":"back everyone"}]})),
        |input| {
            let cues = cues_from_value(input.get("cues").unwrap_or(&Value::Null))?;
            let max_gap = opt_f64(input, "max_gap_s", 0.3);
            let max_chars = opt_f64(input, "max_chars", 84.0) as usize;
            let mut merged: Vec<(f64, f64, String)> = Vec::new();
            for (s, e, t) in cues {
                match merged.last_mut() {
                    Some(cur) if s - cur.1 <= max_gap
                        && cur.2.chars().count() + 1 + t.chars().count() <= max_chars
                        && e - cur.0 <= 7.0 => {
                        cur.1 = e;
                        cur.2.push(' ');
                        cur.2.push_str(&t);
                    }
                    _ => merged.push((s, e, t)),
                }
            }
            Ok(json!({"cues": cues_to_value(&merged)}))
        },
    ));

    v.push(skill(
        descriptor("subtitle.split-long", "Split long cues", "media/speech-captions",
            "Split cues longer than a character limit into timed parts at word boundaries.",
            vec![Port::req("cues", PortType::Cues, "Cues"),
                 Port::opt("max_chars", PortType::Number, "Max characters per cue (default 42)")],
            vec![Port::req("cues", PortType::Cues, "Split cues")],
            &["subtitle", "caption", "split"],
            json!({"cues": sample_cues(), "max_chars": 24})),
        |input| {
            let cues = cues_from_value(input.get("cues").unwrap_or(&Value::Null))?;
            let max_chars = (opt_f64(input, "max_chars", 42.0) as usize).max(8);
            let mut out: Vec<(f64, f64, String)> = Vec::new();
            for (s, e, t) in cues {
                if t.chars().count() <= max_chars {
                    out.push((s, e, t));
                    continue;
                }
                let mut chunks: Vec<String> = Vec::new();
                let mut cur = String::new();
                for word in t.split_whitespace() {
                    if !cur.is_empty() && cur.chars().count() + 1 + word.chars().count() > max_chars {
                        chunks.push(std::mem::take(&mut cur));
                    }
                    if !cur.is_empty() { cur.push(' '); }
                    cur.push_str(word);
                }
                if !cur.is_empty() { chunks.push(cur); }
                let total_chars: usize = chunks.iter().map(|c| c.chars().count()).sum();
                let mut cursor = s;
                for (i, chunk) in chunks.iter().enumerate() {
                    let share = chunk.chars().count() as f64 / total_chars.max(1) as f64;
                    let end = if i == chunks.len() - 1 { e } else { cursor + (e - s) * share };
                    out.push((cursor, end, chunk.clone()));
                    cursor = end;
                }
            }
            Ok(json!({"cues": cues_to_value(&out)}))
        },
    ));

    v.push(skill(
        descriptor("subtitle.repair-overlaps", "Repair cue overlaps", "media/speech-captions",
            "Fix overlapping cues by trimming ends to the next start minus a minimum gap, dropping cues that collapse.",
            vec![Port::req("cues", PortType::Cues, "Cues"),
                 Port::opt("min_gap_s", PortType::Number, "Minimum gap (default 0.04)")],
            vec![Port::req("cues", PortType::Cues, "Repaired cues"),
                 Port::req("repaired", PortType::Number, "Cues changed or dropped")],
            &["subtitle", "caption", "repair", "qc"],
            json!({"cues": [{"start":0,"end":3,"text":"First line"},{"start":2,"end":4,"text":"Second line"}]})),
        |input| {
            let mut cues = cues_from_value(input.get("cues").unwrap_or(&Value::Null))?;
            let min_gap = opt_f64(input, "min_gap_s", 0.04);
            let mut repaired = 0usize;
            for i in 0..cues.len().saturating_sub(1) {
                let next_start = cues[i + 1].0;
                if cues[i].1 > next_start - min_gap {
                    cues[i].1 = next_start - min_gap;
                    repaired += 1;
                }
            }
            let before = cues.len();
            cues.retain(|(s, e, _)| e - s >= 0.2);
            repaired += before - cues.len();
            Ok(json!({"cues": cues_to_value(&cues), "repaired": repaired}))
        },
    ));

    v.push(skill(
        descriptor("subtitle.karaoke-ass", "Karaoke ASS from word timings", "media/speech-captions",
            "Build ASS dialogue lines with \\k karaoke timing tags from word timings, chunked per line.",
            vec![Port::req("words", PortType::Json, "Word timings [{start,end,text}]"),
                 Port::opt("words_per_line", PortType::Number, "Words per line (default 6)")],
            vec![Port::req("ass", PortType::Text, "ASS document"),
                 Port::req("lines", PortType::Number, "Dialogue lines")],
            &["subtitle", "karaoke", "ass", "lyric"],
            json!({"words": [{"start":0,"end":0.5,"text":"Welcome"},{"start":0.5,"end":1,"text":"to"},
                             {"start":1,"end":1.5,"text":"the"},{"start":1.5,"end":2,"text":"shop"}]})),
        |input| {
            let words = cues_from_value(input.get("words").unwrap_or(&Value::Null))?;
            let per_line = (opt_f64(input, "words_per_line", 6.0) as usize).max(1);
            let mut ass = String::from(
                "[Script Info]\nScriptType: v4.00+\nPlayResX: 1920\nPlayResY: 1080\n\n\
                 [V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
                 Style: Karaoke,Arial,56,&H0000FFFF,&H00FFFFFF,&H00000000,&H64000000,1,0,0,0,100,100,0,0,1,2,0,2,40,40,60,1\n\n\
                 [Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n");
            let mut lines = 0usize;
            for chunk in words.chunks(per_line) {
                let start = chunk.first().map(|w| w.0).unwrap_or(0.0);
                let end = chunk.last().map(|w| w.1).unwrap_or(0.0);
                let text: Vec<String> = chunk.iter().map(|(s, e, t)| {
                    let centiseconds = ((e - s) * 100.0).round().max(1.0) as i64;
                    format!("{{\\k{centiseconds}}}{}", t.replace('{', "\\{"))
                }).collect();
                ass.push_str(&format!("Dialogue: 0,{},{},Karaoke,,0,0,0,,{}\n",
                    fmt_vtt_time(start), fmt_vtt_time(end), text.join(" ")));
                lines += 1;
            }
            Ok(json!({"ass": ass, "lines": lines}))
        },
    ));

    v.push(skill(
        descriptor("subtitle.gap-stats", "Cue gap statistics", "media/speech-captions",
            "Gap distribution between cues: overlaps, tight gaps and long pauses.",
            vec![Port::req("cues", PortType::Cues, "Cues")],
            vec![Port::req("stats", PortType::Json, "Gap statistics")],
            &["subtitle", "caption", "qc", "timing"],
            json!({"cues": sample_cues()})),
        |input| {
            let cues = cues_from_value(input.get("cues").unwrap_or(&Value::Null))?;
            let gaps: Vec<f64> = cues.windows(2).map(|p| p[1].0 - p[0].1).collect();
            let overlaps = gaps.iter().filter(|g| **g < 0.0).count();
            let tight = gaps.iter().filter(|g| **g >= 0.0 && **g < 0.08).count();
            let pauses = gaps.iter().filter(|g| **g > 2.0).count();
            Ok(json!({"stats": {"cue_count": cues.len(), "gaps": gaps.len(),
                "overlaps": overlaps, "tight_gaps": tight, "long_pauses": pauses,
                "mean_gap_s": if gaps.is_empty() { 0.0 }
                    else { round3(gaps.iter().sum::<f64>() / gaps.len() as f64) }}}))
        },
    ));

    // -- audio / image native processing (via unified-engines) --------------
    v.push(skill(
        descriptor("audio.db-convert", "Decibel conversion", "media/effects-color-audio",
            "Convert between linear amplitude, dBFS gain and percentage.",
            vec![Port::opt("db", PortType::Number, "Gain in dB"),
                 Port::opt("linear", PortType::Number, "Linear amplitude")],
            vec![Port::req("result", PortType::Json, "Converted values")],
            &["audio", "db", "gain"],
            json!({"db": -6})),
        |input| {
            let (db, linear) = if let Some(db) = input.get("db").and_then(Value::as_f64) {
                (db, 10f64.powf(db / 20.0))
            } else if let Some(linear) = input.get("linear").and_then(Value::as_f64) {
                if linear <= 0.0 {
                    return Err(SkillError::invalid_input("linear amplitude must be positive"));
                }
                (20.0 * linear.log10(), linear)
            } else {
                return Err(SkillError::invalid_input("provide db or linear"));
            };
            Ok(json!({"result": {"db": round3(db), "linear": round3(linear),
                "percent": round3(linear * 100.0)}}))
        },
    ));

    v.push(skill(
        descriptor("audio.pan-law", "Stereo pan law gains", "media/effects-color-audio",
            "Left/right gains for a pan position under constant-power law, plus the ffmpeg pan filter.",
            vec![Port::req("pan", PortType::Number, "Pan -1 (left) to 1 (right)")],
            vec![Port::req("result", PortType::Json, "Channel gains and filter")],
            &["audio", "pan", "stereo", "ffmpeg"],
            json!({"pan": -0.5})),
        |input| {
            let pan = req_f64(input, "pan")?.clamp(-1.0, 1.0);
            let angle = (pan + 1.0) * std::f64::consts::FRAC_PI_4;
            let (left, right) = (angle.cos(), angle.sin());
            Ok(json!({"result": {"pan": pan, "left_gain": round3(left),
                "right_gain": round3(right),
                "filter_graph": format!("pan=stereo|c0={}*c0|c1={}*c0",
                    round3(left), round3(right))}}))
        },
    ));

    v.push(skill(
        descriptor("audio.bpm-delay", "Tempo-synced delay times", "media/effects-color-audio",
            "Delay times in milliseconds for note values at a tempo, for echo/reverb planning.",
            vec![Port::req("bpm", PortType::Number, "Tempo in beats per minute")],
            vec![Port::req("delays", PortType::Json, "Note value to milliseconds")],
            &["audio", "bpm", "delay", "music"],
            json!({"bpm": 120})),
        |input| {
            let bpm = req_f64(input, "bpm")?;
            if bpm <= 0.0 {
                return Err(SkillError::invalid_input("bpm must be positive"));
            }
            let quarter = 60_000.0 / bpm;
            Ok(json!({"delays": {"whole_ms": round3(quarter * 4.0),
                "half_ms": round3(quarter * 2.0), "quarter_ms": round3(quarter),
                "dotted_eighth_ms": round3(quarter * 0.75),
                "eighth_ms": round3(quarter / 2.0),
                "sixteenth_ms": round3(quarter / 4.0),
                "quarter_triplet_ms": round3(quarter * 2.0 / 3.0)}}))
        },
    ));

    v.push(skill(
        descriptor("audio.note-frequency", "Note frequency", "media/effects-color-audio",
            "Frequency of a MIDI note number (69 = A4 440 Hz) and its note name.",
            vec![Port::req("midi", PortType::Number, "MIDI note 0..127")],
            vec![Port::req("result", PortType::Json, "Frequency and name")],
            &["audio", "music", "note", "frequency"],
            json!({"midi": 69})),
        |input| {
            let midi = req_f64(input, "midi")?.round() as i64;
            if !(0..=127).contains(&midi) {
                return Err(SkillError::invalid_input("midi note must be 0..127"));
            }
            let names = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
            let frequency = 440.0 * 2f64.powf((midi - 69) as f64 / 12.0);
            Ok(json!({"result": {"midi": midi, "frequency_hz": round3(frequency),
                "name": format!("{}{}", names[(midi % 12) as usize], midi / 12 - 1)}}))
        },
    ));

    v.push(skill(
        descriptor("audio.wav-analyze", "Analyse WAV natively", "media/effects-color-audio",
            "Native Rust WAV analysis (no ffmpeg): peak, RMS dBFS, silence segments and waveform peaks from base64 WAV bytes. Compressed audio is refused honestly.",
            vec![Port::req("wav_base64", PortType::Text, "Base64 WAV file"),
                 Port::opt("buckets", PortType::Number, "Waveform buckets (default 32)")],
            vec![Port::req("analysis", PortType::Json, "WAV analysis")],
            &["audio", "wav", "analyze", "waveform", "native"],
            json!({"wav_base64": WAV_EXAMPLE_B64, "buckets": 8})),
        |input| {
            let bytes = base64_decode(req_str(input, "wav_base64")?)
                .ok_or_else(|| SkillError::invalid_input("malformed base64"))?;
            let wav = unified_engines::wav::parse_wav(&bytes)
                .map_err(|e| SkillError::invalid_input(e.message))?;
            let buckets = opt_f64(input, "buckets", 32.0) as usize;
            let analysis = unified_engines::wav::analyze(&wav, buckets, -50.0, 0.3);
            Ok(json!({"analysis": serde_json::to_value(&analysis).unwrap_or(Value::Null),
                "execution": "native Rust (unified-engines wav), no ffmpeg"}))
        },
    ));

    v.push(skill(
        descriptor("audio.wav-edit", "Edit WAV natively", "media/effects-color-audio",
            "Native Rust WAV editing (no ffmpeg): trim, gain, fade and peak-normalize base64 WAV, returning base64 PCM16 WAV. LUFS loudness stays engine-driven.",
            vec![Port::req("wav_base64", PortType::Text, "Base64 WAV file"),
                 Port::opt("trim_start_s", PortType::Number, "Trim start seconds"),
                 Port::opt("trim_end_s", PortType::Number, "Trim end seconds"),
                 Port::opt("gain_db", PortType::Number, "Gain dB"),
                 Port::opt("normalize_peak_db", PortType::Number, "Peak-normalize target dBFS")],
            vec![Port::req("wav_base64", PortType::Text, "Edited base64 WAV"),
                 Port::req("report", PortType::Json, "What was applied")],
            &["audio", "wav", "trim", "normalize", "native"],
            json!({"wav_base64": WAV_EXAMPLE_B64, "normalize_peak_db": -1})),
        |input| {
            let bytes = base64_decode(req_str(input, "wav_base64")?)
                .ok_or_else(|| SkillError::invalid_input("malformed base64"))?;
            let mut wav = unified_engines::wav::parse_wav(&bytes)
                .map_err(|e| SkillError::invalid_input(e.message))?;
            let mut applied = Vec::new();
            if input.get("trim_start_s").is_some() || input.get("trim_end_s").is_some() {
                let start = opt_f64(input, "trim_start_s", 0.0);
                let end = opt_f64(input, "trim_end_s", wav.duration_s());
                wav = unified_engines::wav::trim(&wav, start, end)
                    .map_err(|e| SkillError::invalid_input(e.message))?;
                applied.push(format!("trim {start}..{end}s"));
            }
            if let Some(db) = input.get("gain_db").and_then(Value::as_f64) {
                let (out, clamped) = unified_engines::wav::gain_db(&wav, db);
                wav = out;
                applied.push(format!("gain {db} dB ({clamped} samples clamped)"));
            }
            if let Some(target) = input.get("normalize_peak_db").and_then(Value::as_f64) {
                let (out, applied_db) = unified_engines::wav::normalize_peak(&wav, target)
                    .map_err(|e| SkillError::invalid_input(e.message))?;
                wav = out;
                applied.push(format!("peak-normalize to {target} dBFS ({applied_db} dB applied)"));
            }
            let encoded = unified_engines::wav::encode_wav_pcm16(&wav);
            Ok(json!({"wav_base64": base64_encode(&encoded),
                "report": {"applied": applied, "duration_s": round3(wav.duration_s()),
                    "sample_rate": wav.sample_rate, "channels": wav.channels,
                    "execution": "native Rust (unified-engines wav), no ffmpeg"}}))
        },
    ));

    v.push(skill(
        descriptor("image.analyze-native", "Analyse image natively", "media/content-generator",
            "Native Rust PPM/BMP analysis (no ffmpeg): dimensions, mean colour and format from base64 bytes. JPEG/PNG are refused honestly as engine-driven.",
            vec![Port::req("image_base64", PortType::Text, "Base64 PPM or BMP image")],
            vec![Port::req("analysis", PortType::Json, "Image analysis")],
            &["image", "analyze", "ppm", "bmp", "native"],
            json!({"image_base64": PPM_EXAMPLE_B64})),
        |input| {
            let bytes = base64_decode(req_str(input, "image_base64")?)
                .ok_or_else(|| SkillError::invalid_input("malformed base64"))?;
            let format = unified_engines::image::detect_format(&bytes).unwrap_or("unknown");
            let image = unified_engines::image::parse_image(&bytes)
                .map_err(|e| SkillError::invalid_input(e.message))?;
            Ok(json!({"analysis": {"format": format, "width": image.width,
                "height": image.height, "mean_color": hex_color(image.mean_color()),
                "execution": "native Rust (unified-engines image), no ffmpeg"}}))
        },
    ));

    v.push(skill(
        descriptor("image.thumbnail-native", "Thumbnail image natively", "media/content-generator",
            "Native Rust thumbnail for PPM/BMP images (bilinear, aspect preserved, never upscaled), returned as base64 PPM. Video frame thumbnails stay engine-driven.",
            vec![Port::req("image_base64", PortType::Text, "Base64 PPM or BMP image"),
                 Port::opt("max_width", PortType::Number, "Max width (default 320)"),
                 Port::opt("max_height", PortType::Number, "Max height (default 320)")],
            vec![Port::req("image_base64", PortType::Text, "Base64 PPM thumbnail"),
                 Port::req("report", PortType::Json, "Output dimensions")],
            &["image", "thumbnail", "resize", "native"],
            json!({"image_base64": PPM_EXAMPLE_B64, "max_width": 2, "max_height": 2})),
        |input| {
            let bytes = base64_decode(req_str(input, "image_base64")?)
                .ok_or_else(|| SkillError::invalid_input("malformed base64"))?;
            let image = unified_engines::image::parse_image(&bytes)
                .map_err(|e| SkillError::invalid_input(e.message))?;
            let thumb = unified_engines::image::thumbnail(&image,
                opt_f64(input, "max_width", 320.0) as u32,
                opt_f64(input, "max_height", 320.0) as u32)
                .map_err(|e| SkillError::invalid_input(e.message))?;
            Ok(json!({"image_base64": base64_encode(
                    &unified_engines::image::encode_ppm(&thumb)),
                "report": {"width": thumb.width, "height": thumb.height,
                    "format": "ppm",
                    "execution": "native Rust (unified-engines image), no ffmpeg"}}))
        },
    ));

    v.push(skill(
        descriptor("image.edit-native", "Edit image natively", "media/content-generator",
            "Native Rust PPM/BMP editing: crop, flip, rotate90, grayscale, brightness/contrast and resize, returned as base64 PPM.",
            vec![Port::req("image_base64", PortType::Text, "Base64 PPM or BMP image"),
                 Port::opt("op", PortType::Text, "grayscale|flip-horizontal|flip-vertical|rotate90|adjust|resize (default grayscale)"),
                 Port::opt("width", PortType::Number, "Resize width"),
                 Port::opt("height", PortType::Number, "Resize height")],
            vec![Port::req("image_base64", PortType::Text, "Base64 PPM result"),
                 Port::req("report", PortType::Json, "Output dimensions")],
            &["image", "edit", "crop", "grayscale", "native"],
            json!({"image_base64": PPM_EXAMPLE_B64, "op": "grayscale"})),
        |input| {
            use unified_engines::image as img;
            let bytes = base64_decode(req_str(input, "image_base64")?)
                .ok_or_else(|| SkillError::invalid_input("malformed base64"))?;
            let image = img::parse_image(&bytes)
                .map_err(|e| SkillError::invalid_input(e.message))?;
            let op = opt_str(input, "op", "grayscale");
            let out = match op {
                "grayscale" => img::grayscale(&image),
                "flip-horizontal" => img::flip_horizontal(&image),
                "flip-vertical" => img::flip_vertical(&image),
                "rotate90" => img::rotate90(&image),
                "adjust" => img::adjust(&image,
                    opt_f64(input, "brightness", 0.0), opt_f64(input, "contrast", 1.0)),
                "resize" => img::resize(&image,
                    opt_f64(input, "width", image.width as f64) as u32,
                    opt_f64(input, "height", image.height as f64) as u32,
                    img::ResizeMode::Bilinear)
                    .map_err(|e| SkillError::invalid_input(e.message))?,
                other => return Err(SkillError::invalid_input(
                    format!("unknown image op '{other}'"))),
            };
            Ok(json!({"image_base64": base64_encode(&img::encode_ppm(&out)),
                "report": {"op": op, "width": out.width, "height": out.height,
                    "format": "ppm",
                    "execution": "native Rust (unified-engines image), no ffmpeg"}}))
        },
    ));

    // -- video planning depth -------------------------------------------------
    v.push(skill(
        descriptor("video.safe-area", "Safe area calculator", "media/core-engine",
            "Title/action safe rectangles and platform UI danger zones for a canvas size.",
            vec![Port::req("width", PortType::Number, "Canvas width"),
                 Port::req("height", PortType::Number, "Canvas height")],
            vec![Port::req("areas", PortType::Json, "Safe rectangles")],
            &["video", "safe-area", "layout", "platform"],
            json!({"width": 1080, "height": 1920})),
        |input| {
            let w = req_f64(input, "width")?;
            let h = req_f64(input, "height")?;
            if w <= 0.0 || h <= 0.0 {
                return Err(SkillError::invalid_input("width and height must be positive"));
            }
            let rect = |mx: f64, my: f64| json!({
                "x": (w * mx).round(), "y": (h * my).round(),
                "width": (w * (1.0 - 2.0 * mx)).round(),
                "height": (h * (1.0 - 2.0 * my)).round()});
            Ok(json!({"areas": {"action_safe_3_5pct": rect(0.035, 0.035),
                "title_safe_5pct": rect(0.05, 0.05),
                "vertical_ui_danger": {"top_px": (h * 0.08).round(),
                    "bottom_px": (h * 0.18).round(), "right_px": (w * 0.12).round()}}}))
        },
    ));

    v.push(skill(
        descriptor("video.crop-rect-calc", "Crop rectangle calculator", "media/core-engine",
            "Largest target-aspect crop rectangle inside a source frame at an anchor, with the ffmpeg crop filter.",
            vec![Port::req("source_width", PortType::Number, "Source width"),
                 Port::req("source_height", PortType::Number, "Source height"),
                 Port::req("aspect_w", PortType::Number, "Target aspect width"),
                 Port::req("aspect_h", PortType::Number, "Target aspect height"),
                 Port::opt("anchor", PortType::Text, "center|top|bottom|left|right (default center)")],
            vec![Port::req("rect", PortType::Json, "Crop rectangle"),
                 Port::req("filter_graph", PortType::FilterGraph, "ffmpeg crop filter")],
            &["video", "crop", "aspect", "ffmpeg"],
            json!({"source_width": 1920, "source_height": 1080, "aspect_w": 9, "aspect_h": 16})),
        |input| {
            let (sw, sh) = (req_f64(input, "source_width")?, req_f64(input, "source_height")?);
            let (aw, ah) = (req_f64(input, "aspect_w")?, req_f64(input, "aspect_h")?);
            if sw <= 0.0 || sh <= 0.0 || aw <= 0.0 || ah <= 0.0 {
                return Err(SkillError::invalid_input("dimensions and aspect must be positive"));
            }
            let target = aw / ah;
            let (mut w, mut h) = if sw / sh > target { (sh * target, sh) } else { (sw, sw / target) };
            w = (w as i64 & !1) as f64;
            h = (h as i64 & !1) as f64;
            let anchor = opt_str(input, "anchor", "center");
            let x = match anchor { "left" => 0.0, "right" => sw - w, _ => (sw - w) / 2.0 };
            let y = match anchor { "top" => 0.0, "bottom" => sh - h, _ => (sh - h) / 2.0 };
            Ok(json!({"rect": {"x": x.round(), "y": y.round(), "width": w, "height": h},
                "filter_graph": format!("crop={}:{}:{}:{},setsar=1",
                    w as i64, h as i64, x.round() as i64, y.round() as i64)}))
        },
    ));

    v.push(skill(
        descriptor("video.gop-plan", "GOP / keyframe plan", "media/core-engine",
            "Keyframe interval plan for streaming or editing: GOP frames, keyframe times and encoder arguments.",
            vec![Port::req("fps", PortType::Number, "Frames per second"),
                 Port::opt("gop_seconds", PortType::Number, "Seconds between keyframes (default 2)"),
                 Port::opt("duration_s", PortType::Number, "Duration for keyframe list")],
            vec![Port::req("plan", PortType::Json, "GOP plan")],
            &["video", "gop", "keyframe", "streaming"],
            json!({"fps": 30, "gop_seconds": 2, "duration_s": 12})),
        |input| {
            let fps = req_f64(input, "fps")?;
            let gop_seconds = opt_f64(input, "gop_seconds", 2.0);
            if fps <= 0.0 || gop_seconds <= 0.0 {
                return Err(SkillError::invalid_input("fps and gop_seconds must be positive"));
            }
            let gop_frames = (fps * gop_seconds).round() as i64;
            let duration = opt_f64(input, "duration_s", 0.0);
            let mut times = Vec::new();
            let mut t = 0.0;
            while duration > 0.0 && t < duration && times.len() < 1000 {
                times.push(json!(round3(t)));
                t += gop_seconds;
            }
            Ok(json!({"plan": {"gop_frames": gop_frames, "gop_seconds": gop_seconds,
                "keyframe_times_s": times,
                "encoder_args": ["-g", gop_frames.to_string(),
                    "-keyint_min", gop_frames.to_string(), "-sc_threshold", "0".to_string()]}}))
        },
    ));

    v.push(skill(
        descriptor("video.frame-cadence", "Frame rate cadence plan", "media/core-engine",
            "Plan a frame-rate conversion: ratio, duplicated/dropped pattern summary and the ffmpeg fps filter.",
            vec![Port::req("from_fps", PortType::Number, "Source fps"),
                 Port::req("to_fps", PortType::Number, "Target fps")],
            vec![Port::req("plan", PortType::Json, "Cadence plan")],
            &["video", "fps", "cadence", "ffmpeg"],
            json!({"from_fps": 24, "to_fps": 30})),
        |input| {
            let from = req_f64(input, "from_fps")?;
            let to = req_f64(input, "to_fps")?;
            if from <= 0.0 || to <= 0.0 {
                return Err(SkillError::invalid_input("frame rates must be positive"));
            }
            fn gcd(a: u64, b: u64) -> u64 { if b == 0 { a } else { gcd(b, a % b) } }
            let (from_i, to_i) = ((from * 1000.0).round() as u64, (to * 1000.0).round() as u64);
            let g = gcd(from_i, to_i).max(1);
            Ok(json!({"plan": {"from_fps": from, "to_fps": to,
                "ratio": format!("{}:{}", to_i / g, from_i / g),
                "mode": if to > from { "duplicate frames" }
                    else if to < from { "drop frames" } else { "unchanged" },
                "filter_graph": format!("fps={to}")}}))
        },
    ));

    v.push(skill(
        descriptor("video.shutter-plan", "Shutter angle plan", "media/core-engine",
            "Shutter speed from frame rate and shutter angle (180-degree rule) for natural motion blur.",
            vec![Port::req("fps", PortType::Number, "Frames per second"),
                 Port::opt("angle", PortType::Number, "Shutter angle degrees (default 180)")],
            vec![Port::req("plan", PortType::Json, "Shutter plan")],
            &["video", "shutter", "camera"],
            json!({"fps": 25, "angle": 180})),
        |input| {
            let fps = req_f64(input, "fps")?;
            let angle = opt_f64(input, "angle", 180.0);
            if fps <= 0.0 || angle <= 0.0 || angle > 360.0 {
                return Err(SkillError::invalid_input("fps positive and angle within 1..=360"));
            }
            let exposure_s = angle / 360.0 / fps;
            Ok(json!({"plan": {"fps": fps, "angle": angle,
                "exposure_seconds": round3(exposure_s),
                "shutter_speed": format!("1/{}", (1.0 / exposure_s).round() as i64)}}))
        },
    ));

    // -- animation ------------------------------------------------------------
    v.push(skill(
        descriptor("animation.easing-sample", "Sample easing curve", "media/animation-motion",
            "Sample an easing curve (linear, quad/cubic in/out/in-out, sine, back, elastic, bounce) into timed keyframe values.",
            vec![Port::req("easing", PortType::Text, "Easing name"),
                 Port::opt("duration_s", PortType::Number, "Duration seconds (default 1)"),
                 Port::opt("steps", PortType::Number, "Samples (default 13)")],
            vec![Port::req("keyframes", PortType::Json, "Timed {time_s, value} samples")],
            &["animation", "easing", "keyframe", "motion"],
            json!({"easing": "cubic-out", "duration_s": 0.8, "steps": 9})),
        |input| {
            let easing = req_str(input, "easing")?;
            let duration = opt_f64(input, "duration_s", 1.0).max(0.01);
            let steps = (opt_f64(input, "steps", 13.0) as usize).clamp(2, 1000);
            let mut keyframes = Vec::new();
            for i in 0..steps {
                let t = i as f64 / (steps - 1) as f64;
                let value = ease(easing, t)
                    .ok_or_else(|| SkillError::invalid_input(
                        format!("unknown easing '{easing}'")))?;
                keyframes.push(json!({"time_s": round3(t * duration),
                    "value": round3(value)}));
            }
            Ok(json!({"keyframes": keyframes}))
        },
    ));

    v.push(skill(
        descriptor("animation.keyframe-interpolate", "Interpolate keyframes", "media/animation-motion",
            "Interpolate a value between keyframes [{time_s, value}] at a query time, with optional easing per segment.",
            vec![Port::req("keyframes", PortType::Json, "Keyframes [{time_s, value}]"),
                 Port::req("time_s", PortType::Number, "Query time seconds"),
                 Port::opt("easing", PortType::Text, "Segment easing (default linear)")],
            vec![Port::req("value", PortType::Number, "Interpolated value")],
            &["animation", "keyframe", "interpolate", "motion"],
            json!({"keyframes": [{"time_s": 0, "value": 0}, {"time_s": 2, "value": 100}],
                   "time_s": 1, "easing": "cubic-in-out"})),
        |input| {
            let frames = req_arr(input, "keyframes")?;
            let mut points: Vec<(f64, f64)> = frames.iter().filter_map(|f| {
                Some((f.get("time_s")?.as_f64()?, f.get("value")?.as_f64()?))
            }).collect();
            if points.len() < 2 {
                return Err(SkillError::invalid_input("need at least two keyframes"));
            }
            points.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
            let time = req_f64(input, "time_s")?;
            let easing = opt_str(input, "easing", "linear");
            let value = if time <= points[0].0 {
                points[0].1
            } else if time >= points[points.len() - 1].0 {
                points[points.len() - 1].1
            } else {
                let pair = points.windows(2)
                    .find(|p| time >= p[0].0 && time <= p[1].0).unwrap();
                let local = (time - pair[0].0) / (pair[1].0 - pair[0].0);
                let eased = ease(easing, local)
                    .ok_or_else(|| SkillError::invalid_input(
                        format!("unknown easing '{easing}'")))?;
                pair[0].1 + (pair[1].1 - pair[0].1) * eased
            };
            Ok(json!({"value": round3(value)}))
        },
    ));

    v.push(skill(
        descriptor("animation.spring-sample", "Sample spring motion", "media/animation-motion",
            "Simulate a damped spring (stiffness, damping, mass) from 0 to 1 and sample it, reporting overshoot and settle time.",
            vec![Port::opt("stiffness", PortType::Number, "Spring stiffness (default 120)"),
                 Port::opt("damping", PortType::Number, "Damping (default 14)"),
                 Port::opt("mass", PortType::Number, "Mass (default 1)"),
                 Port::opt("duration_s", PortType::Number, "Simulation seconds (default 2)")],
            vec![Port::req("samples", PortType::Json, "Timed samples"),
                 Port::req("report", PortType::Json, "Overshoot and settle time")],
            &["animation", "spring", "physics", "motion"],
            json!({"stiffness": 170, "damping": 12, "mass": 1, "duration_s": 2})),
        |input| {
            let (samples, report) = spring_samples(
                opt_f64(input, "stiffness", 120.0),
                opt_f64(input, "damping", 14.0),
                opt_f64(input, "mass", 1.0),
                opt_f64(input, "duration_s", 2.0), 25);
            Ok(json!({"samples": samples, "report": report}))
        },
    ));

    // -- pipeline depth ---------------------------------------------------------
    v.push(skill(
        descriptor("pipeline.pacing-analysis", "Scene pacing analysis", "pipeline/timing",
            "Analyse scene durations: total, mean, variance, scenes that are too short or too long for retention.",
            vec![Port::req("scenes", PortType::Scenes, "Scenes with duration_s")],
            vec![Port::req("analysis", PortType::Json, "Pacing analysis")],
            &["pipeline", "pacing", "scene", "retention"],
            json!({"scenes": [{"duration_s": 4}, {"duration_s": 18}, {"duration_s": 5}, {"duration_s": 6}]})),
        |input| {
            let scenes = req_arr(input, "scenes")?;
            let durations: Vec<f64> = scenes.iter()
                .filter_map(|s| s.get("duration_s").and_then(Value::as_f64)).collect();
            if durations.is_empty() {
                return Err(SkillError::invalid_input("scenes need duration_s values"));
            }
            let total: f64 = durations.iter().sum();
            let mean = total / durations.len() as f64;
            let variance = durations.iter().map(|d| (d - mean).powi(2)).sum::<f64>()
                / durations.len() as f64;
            let flags: Vec<Value> = durations.iter().enumerate()
                .filter(|(_, d)| **d < 2.0 || **d > 12.0)
                .map(|(i, d)| json!({"scene": i + 1, "duration_s": d,
                    "issue": if *d < 2.0 { "too short to read" } else { "long scene, retention risk" }}))
                .collect();
            Ok(json!({"analysis": {"scene_count": durations.len(),
                "total_s": round3(total), "mean_s": round3(mean),
                "stddev_s": round3(variance.sqrt()), "flags": flags}}))
        },
    ));

    v.push(skill(
        descriptor("pipeline.title-score", "Video title scoring", "pipeline/publish",
            "Score a video title for length, curiosity, numbers, power words and keyword front-loading.",
            vec![Port::req("title", PortType::Text, "Title text"),
                 Port::opt("keyword", PortType::Text, "Main keyword")],
            vec![Port::req("score", PortType::Json, "Score 0..100 with reasons")],
            &["pipeline", "title", "publish", "seo"],
            json!({"title": "Build a Shop Database in Excel in 10 Minutes", "keyword": "shop database"})),
        |input| {
            let title = req_str(input, "title")?;
            let mut score = 0i64;
            let mut reasons = Vec::new();
            let chars = title.chars().count();
            if (30..=60).contains(&chars) { score += 30; reasons.push("good length"); }
            else if chars < 30 { score += 15; reasons.push("short title"); }
            else { score += 10; reasons.push("long title may truncate"); }
            if title.chars().any(|c| c.is_ascii_digit()) {
                score += 20; reasons.push("contains a number");
            }
            let lower = title.to_lowercase();
            let power = ["how", "build", "easy", "fast", "free", "best", "step",
                         "guide", "learn", "complete", "simple"];
            let hits = power.iter().filter(|w| lower.contains(*w)).count();
            score += (hits as i64 * 10).min(30);
            if hits > 0 { reasons.push("power words present"); }
            if let Some(keyword) = input.get("keyword").and_then(Value::as_str) {
                if lower.starts_with(&keyword.to_lowercase()) {
                    score += 20; reasons.push("keyword front-loaded");
                } else if lower.contains(&keyword.to_lowercase()) {
                    score += 10; reasons.push("keyword present");
                }
            }
            Ok(json!({"score": {"score": score.min(100), "characters": chars,
                "words": word_count(title), "reasons": reasons}}))
        },
    ));

    v.push(skill(
        descriptor("pipeline.thumbnail-text-score", "Thumbnail text scoring", "pipeline/publish",
            "Score thumbnail headline text: word count, length and readability at small sizes.",
            vec![Port::req("text", PortType::Text, "Thumbnail headline")],
            vec![Port::req("score", PortType::Json, "Score 0..100 with advice")],
            &["pipeline", "thumbnail", "publish"],
            json!({"text": "SHOP DATABASE"})),
        |input| {
            let text = req_str(input, "text")?;
            let words = word_count(text);
            let chars = text.chars().count();
            let mut score = 100i64;
            let mut advice = Vec::new();
            if words > 4 { score -= (words as i64 - 4) * 12; advice.push("use at most 4 words"); }
            if chars > 24 { score -= 20; advice.push("shorten for mobile readability"); }
            if words == 0 { score = 0; advice.push("empty headline"); }
            Ok(json!({"score": {"score": score.clamp(0, 100), "words": words,
                "characters": chars, "advice": advice}}))
        },
    ));

    v.push(skill(
        descriptor("pipeline.asset-dedupe", "Asset deduplication", "pipeline/assets",
            "Deduplicate an asset manifest by source/query, keeping first use and reporting shared assets.",
            vec![Port::req("assets", PortType::Json, "Assets [{id?, source?|query?}]")],
            vec![Port::req("result", PortType::Json, "Unique assets and duplicates")],
            &["pipeline", "assets", "dedupe"],
            json!({"assets": [{"source": "shop.mp4"}, {"source": "ledger.mp4"}, {"source": "shop.mp4"}]})),
        |input| {
            let assets = req_arr(input, "assets")?;
            let mut seen: HashMap<String, usize> = HashMap::new();
            let mut unique = Vec::new();
            let mut duplicates = Vec::new();
            for (i, asset) in assets.iter().enumerate() {
                let key = asset.get("source").and_then(Value::as_str)
                    .or_else(|| asset.get("query").and_then(Value::as_str))
                    .unwrap_or("").to_string();
                if key.is_empty() || !seen.contains_key(&key) {
                    seen.insert(key, i);
                    unique.push(asset.clone());
                } else {
                    duplicates.push(json!({"index": i, "key": key,
                        "first_index": seen[&key]}));
                }
            }
            Ok(json!({"result": {"unique": unique, "duplicates": duplicates,
                "saved": duplicates.len()}}))
        },
    ));

    v.push(skill(
        descriptor("pipeline.scene-continuity-check", "Scene continuity check", "pipeline/scene",
            "Check scenes for continuity problems: missing narration/visual, repeated visuals, duration jumps.",
            vec![Port::req("scenes", PortType::Scenes, "Scenes with narration, visual, duration_s")],
            vec![Port::req("report", PortType::Json, "Problems found")],
            &["pipeline", "scene", "continuity", "qc"],
            json!({"scenes": [
                {"narration": "Welcome", "visual": "shop front", "duration_s": 4},
                {"narration": "", "visual": "shop front", "duration_s": 20}]})),
        |input| {
            let scenes = req_arr(input, "scenes")?;
            let mut problems = Vec::new();
            let mut previous_visual = "";
            let mut previous_duration = 0.0f64;
            for (i, scene) in scenes.iter().enumerate() {
                let narration = scene.get("narration").and_then(Value::as_str).unwrap_or("");
                let visual = scene.get("visual").and_then(Value::as_str).unwrap_or("");
                let duration = scene.get("duration_s").and_then(Value::as_f64).unwrap_or(0.0);
                if narration.trim().is_empty() {
                    problems.push(json!({"scene": i + 1, "issue": "missing narration"}));
                }
                if visual.trim().is_empty() {
                    problems.push(json!({"scene": i + 1, "issue": "missing visual"}));
                } else if visual == previous_visual {
                    problems.push(json!({"scene": i + 1, "issue": "same visual as previous scene"}));
                }
                if previous_duration > 0.0 && duration > previous_duration * 3.0 {
                    problems.push(json!({"scene": i + 1,
                        "issue": "duration jumps more than 3x from previous scene"}));
                }
                previous_visual = visual;
                previous_duration = duration;
            }
            Ok(json!({"report": {"scene_count": scenes.len(),
                "problem_count": problems.len(), "problems": problems}}))
        },
    ));

    // -- news / telegram / scanner / gateway / orchestration / core ----------
    v.push(skill(
        descriptor("news.headline-score", "Headline scoring", "news",
            "Score a news headline for length, specificity (numbers, named entities) and clickbait signals.",
            vec![Port::req("headline", PortType::Text, "Headline text")],
            vec![Port::req("score", PortType::Json, "Score with signals")],
            &["news", "headline", "score"],
            json!({"headline": "Kabul road reopens after 3 days of snow"})),
        |input| {
            let headline = req_str(input, "headline")?;
            let words = word_count(headline);
            let mut score = 50i64;
            let mut signals = Vec::new();
            if (5..=14).contains(&words) { score += 20; signals.push("good length"); }
            if headline.chars().any(|c| c.is_ascii_digit()) {
                score += 15; signals.push("specific number");
            }
            let capitalized = headline.split_whitespace().skip(1)
                .filter(|w| w.chars().next().map(|c| c.is_uppercase()).unwrap_or(false)).count();
            if capitalized > 0 { score += 10; signals.push("named entity"); }
            let lower = headline.to_lowercase();
            for bait in ["you won't believe", "shocking", "amazing", "must see", "!!!"] {
                if lower.contains(bait) {
                    score -= 25;
                    signals.push("clickbait signal");
                    break;
                }
            }
            Ok(json!({"score": {"score": score.clamp(0, 100), "words": words,
                "signals": signals}}))
        },
    ));

    v.push(skill(
        descriptor("news.dedupe-headlines", "Dedupe headlines", "news",
            "Remove near-duplicate headlines by token overlap (Jaccard) above a threshold.",
            vec![Port::req("headlines", PortType::Json, "Array of headline strings"),
                 Port::opt("threshold", PortType::Number, "Jaccard threshold (default 0.6)")],
            vec![Port::req("result", PortType::Json, "Kept headlines and removed duplicates")],
            &["news", "dedupe", "headlines"],
            json!({"headlines": ["Road reopens in Kabul", "Kabul road reopens today",
                                 "Markets rise in Herat"]})),
        |input| {
            let headlines = req_arr(input, "headlines")?;
            let threshold = opt_f64(input, "threshold", 0.6);
            let token_set = |text: &str| -> HashSet<String> {
                text.to_lowercase().split(|c: char| !c.is_alphanumeric())
                    .filter(|w| w.len() >= 3).map(|w| w.to_string()).collect()
            };
            let mut kept: Vec<(String, HashSet<String>)> = Vec::new();
            let mut removed = Vec::new();
            for headline in headlines.iter().filter_map(Value::as_str) {
                let tokens = token_set(headline);
                let duplicate = kept.iter().any(|(_, other)| {
                    let intersection = tokens.intersection(other).count() as f64;
                    let union = tokens.union(other).count().max(1) as f64;
                    intersection / union >= threshold
                });
                if duplicate {
                    removed.push(headline.to_string());
                } else {
                    kept.push((headline.to_string(), tokens));
                }
            }
            Ok(json!({"result": {"kept": kept.iter().map(|(h, _)| h.clone()).collect::<Vec<_>>(),
                "removed": removed}}))
        },
    ));

    v.push(skill(
        descriptor("telegram.scam-score", "Scam pattern scoring", "telegram",
            "Heuristic scam-pattern score for a message in own chats (investment promises, urgency, off-platform contact, crypto doubling). For human review only; it never reports or bans anyone.",
            vec![Port::req("text", PortType::Text, "Message text")],
            vec![Port::req("score", PortType::Json, "Score, matched patterns, review advice")],
            &["telegram", "scam", "safety", "review"],
            json!({"text": "Guaranteed profit! Double your bitcoin in 24 hours, message me on WhatsApp now"})),
        |input| {
            let text = req_str(input, "text")?.to_lowercase();
            let patterns: &[(&str, i64)] = &[
                ("guaranteed profit", 30), ("double your", 30), ("risk free", 20),
                ("risk-free", 20), ("investment opportunity", 15), ("crypto", 10),
                ("bitcoin", 10), ("whatsapp", 15), ("telegram me", 10),
                ("urgent", 10), ("act now", 15), ("limited time", 10),
                ("send money", 25), ("gift card", 20), ("verify your account", 20),
                ("password", 15), ("free money", 25),
            ];
            let mut score = 0i64;
            let mut matched = Vec::new();
            for (pattern, weight) in patterns {
                if text.contains(pattern) {
                    score += weight;
                    matched.push(*pattern);
                }
            }
            let score = score.min(100);
            Ok(json!({"score": {"score": score, "matched_patterns": matched,
                "advice": if score >= 50 { "flag for human review" }
                    else if score >= 25 { "watch" } else { "no strong scam pattern" },
                "note": "heuristic only; a human decides, reporting uses official Telegram routes"}}))
        },
    ));

    v.push(skill(
        descriptor("telegram.template-render", "Message template render", "telegram",
            "Render a message template with {name} placeholders from variables; missing variables are reported, never silently blanked.",
            vec![Port::req("template", PortType::Text, "Template with {placeholders}"),
                 Port::req("variables", PortType::Json, "Variable values")],
            vec![Port::req("text", PortType::Text, "Rendered message"),
                 Port::req("missing", PortType::Json, "Missing variable names")],
            &["telegram", "template", "message"],
            json!({"template": "Hello {name}, your order {order} is ready",
                   "variables": {"name": "Ali", "order": "A-12"}})),
        |input| {
            let template = req_str(input, "template")?;
            let variables = input.get("variables").and_then(Value::as_object)
                .ok_or_else(|| SkillError::invalid_input("variables must be an object"))?;
            let mut out = String::new();
            let mut missing = Vec::new();
            let mut rest = template;
            while let Some(open) = rest.find('{') {
                out.push_str(&rest[..open]);
                let Some(close) = rest[open..].find('}') else {
                    out.push_str(&rest[open..]);
                    rest = "";
                    break;
                };
                let name = &rest[open + 1..open + close];
                match variables.get(name) {
                    Some(Value::String(s)) => out.push_str(s),
                    Some(other) => out.push_str(&other.to_string()),
                    None => {
                        missing.push(name.to_string());
                        out.push_str(&format!("{{{name}}}"));
                    }
                }
                rest = &rest[open + close + 1..];
            }
            out.push_str(rest);
            Ok(json!({"text": out, "missing": missing}))
        },
    ));

    v.push(skill(
        descriptor("telegram.schedule-plan", "Telegram posting schedule", "telegram",
            "Plan posting times across a day window for a channel: count, window and minimum spacing, avoiding overnight hours.",
            vec![Port::opt("posts", PortType::Number, "Posts per day (default 4)"),
                 Port::opt("start_hour", PortType::Number, "Window start hour (default 8)"),
                 Port::opt("end_hour", PortType::Number, "Window end hour (default 22)")],
            vec![Port::req("plan", PortType::Json, "Posting times")],
            &["telegram", "schedule", "channel"],
            json!({"posts": 4, "start_hour": 8, "end_hour": 22})),
        |input| {
            let posts = opt_f64(input, "posts", 4.0).max(1.0) as i64;
            let start = opt_f64(input, "start_hour", 8.0);
            let end = opt_f64(input, "end_hour", 22.0);
            if end <= start {
                return Err(SkillError::invalid_input("end_hour must exceed start_hour"));
            }
            let step = if posts == 1 { 0.0 } else { (end - start) / (posts - 1) as f64 };
            let times: Vec<Value> = (0..posts).map(|i| {
                let minute = ((start + step * i as f64) * 60.0).round() as i64;
                json!(format!("{:02}:{:02}", minute / 60, minute % 60))
            }).collect();
            Ok(json!({"plan": {"posts": posts, "times": times,
                "spacing_hours": round3(step)}}))
        },
    ));

    v.push(skill(
        descriptor("scanner.cidr", "CIDR subnet calculator", "scanner",
            "Network address, broadcast, host range and host count for an IPv4 CIDR. Pure calculation; scanning stays engine-driven.",
            vec![Port::req("cidr", PortType::Text, "IPv4 CIDR like 192.168.1.0/24")],
            vec![Port::req("result", PortType::Json, "Subnet details")],
            &["scanner", "network", "cidr", "ip"],
            json!({"cidr": "192.168.1.10/24"})),
        |input| {
            let cidr = req_str(input, "cidr")?;
            let (ip_text, prefix_text) = cidr.split_once('/')
                .ok_or_else(|| SkillError::invalid_input("cidr must look like 192.168.1.0/24"))?;
            let prefix: u32 = prefix_text.parse()
                .map_err(|_| SkillError::invalid_input("bad prefix length"))?;
            if prefix > 32 {
                return Err(SkillError::invalid_input("prefix length must be 0..32"));
            }
            let octets: Vec<u32> = ip_text.split('.')
                .map(|p| p.parse::<u32>().map_err(|_| SkillError::invalid_input("bad IPv4 address")))
                .collect::<Result<_, _>>()?;
            if octets.len() != 4 || octets.iter().any(|o| *o > 255) {
                return Err(SkillError::invalid_input("bad IPv4 address"));
            }
            let ip = (octets[0] << 24) | (octets[1] << 16) | (octets[2] << 8) | octets[3];
            let mask: u32 = if prefix == 0 { 0 } else { u32::MAX << (32 - prefix) };
            let network = ip & mask;
            let broadcast = network | !mask;
            let fmt = |v: u32| format!("{}.{}.{}.{}",
                v >> 24, (v >> 16) & 0xff, (v >> 8) & 0xff, v & 0xff);
            let hosts = if prefix >= 31 { 0 } else { (1u64 << (32 - prefix)) - 2 };
            Ok(json!({"result": {"network": fmt(network), "broadcast": fmt(broadcast),
                "netmask": fmt(mask), "prefix": prefix, "usable_hosts": hosts,
                "first_host": if hosts > 0 { json!(fmt(network + 1)) } else { Value::Null },
                "last_host": if hosts > 0 { json!(fmt(broadcast - 1)) } else { Value::Null }}}))
        },
    ));

    v.push(skill(
        descriptor("scanner.port-service", "Port service lookup", "scanner",
            "Well-known service name and risk note for a TCP/UDP port number.",
            vec![Port::req("port", PortType::Number, "Port number")],
            vec![Port::req("result", PortType::Json, "Service details")],
            &["scanner", "port", "network", "service"],
            json!({"port": 443})),
        |input| {
            let port = req_f64(input, "port")?.round() as i64;
            if !(0..=65535).contains(&port) {
                return Err(SkillError::invalid_input("port must be 0..65535"));
            }
            let (service, note) = match port {
                21 => ("ftp", "plaintext credentials; prefer sftp"),
                22 => ("ssh", "key authentication recommended"),
                23 => ("telnet", "plaintext; disable"),
                25 => ("smtp", "mail submission/relay"),
                53 => ("dns", "name resolution"),
                80 => ("http", "plaintext web; prefer https"),
                110 => ("pop3", "mail retrieval, prefer TLS variant"),
                143 => ("imap", "mail access, prefer TLS variant"),
                443 => ("https", "TLS web"),
                993 => ("imaps", "IMAP over TLS"),
                995 => ("pop3s", "POP3 over TLS"),
                3306 => ("mysql", "database; never expose publicly"),
                3389 => ("rdp", "remote desktop; restrict source addresses"),
                5432 => ("postgresql", "database; never expose publicly"),
                6379 => ("redis", "cache; never expose publicly"),
                8080 => ("http-alt", "alternate web / proxy"),
                8443 => ("https-alt", "alternate TLS web"),
                27017 => ("mongodb", "database; never expose publicly"),
                _ if port < 1024 => ("well-known (unlisted)", "system port range"),
                _ if port < 49152 => ("registered (unlisted)", "registered port range"),
                _ => ("dynamic/private", "ephemeral port range"),
            };
            Ok(json!({"result": {"port": port, "service": service, "note": note}}))
        },
    ));

    v.push(skill(
        descriptor("gateway.token-estimate", "Token estimate", "gateway",
            "Estimate token count for text (word/character heuristic, labelled as an estimate, not a tokenizer).",
            vec![Port::req("text", PortType::Text, "Input text")],
            vec![Port::req("estimate", PortType::Json, "Token estimate")],
            &["gateway", "tokens", "model", "cost"],
            json!({"text": "Build a small shop database step by step with clear tables."})),
        |input| {
            let text = req_str(input, "text")?;
            let chars = text.chars().count();
            let words = word_count(text);
            // Heuristic blend: ~4 chars/token for English prose,
            // ~1.33 tokens/word; report the range honestly.
            let by_chars = chars as f64 / 4.0;
            let by_words = words as f64 * 1.33;
            Ok(json!({"estimate": {"characters": chars, "words": words,
                "tokens_low": by_chars.min(by_words).ceil(),
                "tokens_high": by_chars.max(by_words).ceil(),
                "note": "heuristic estimate; exact counts need the provider tokenizer"}}))
        },
    ));

    v.push(skill(
        descriptor("gateway.cost-estimate", "Model cost estimate", "gateway",
            "Estimate request cost from input/output tokens and per-million prices supplied by the caller.",
            vec![Port::req("input_tokens", PortType::Number, "Input tokens"),
                 Port::req("output_tokens", PortType::Number, "Output tokens"),
                 Port::req("input_price_per_million", PortType::Number, "Input price per 1M tokens"),
                 Port::req("output_price_per_million", PortType::Number, "Output price per 1M tokens")],
            vec![Port::req("estimate", PortType::Json, "Cost breakdown")],
            &["gateway", "cost", "model", "tokens"],
            json!({"input_tokens": 2000, "output_tokens": 800,
                   "input_price_per_million": 0.5, "output_price_per_million": 1.5})),
        |input| {
            let input_cost = req_f64(input, "input_tokens")? / 1_000_000.0
                * req_f64(input, "input_price_per_million")?;
            let output_cost = req_f64(input, "output_tokens")? / 1_000_000.0
                * req_f64(input, "output_price_per_million")?;
            Ok(json!({"estimate": {"input_cost": round3(input_cost * 1000.0) / 1000.0,
                "output_cost": round3(output_cost * 1000.0) / 1000.0,
                "total_cost": round3((input_cost + output_cost) * 1000.0) / 1000.0,
                "currency": "as supplied in prices"}}))
        },
    ));

    v.push(skill(
        descriptor("gateway.context-budget", "Context budget allocation", "gateway",
            "Split a model context window between system, history, documents and reply reserve.",
            vec![Port::req("context_tokens", PortType::Number, "Context window tokens"),
                 Port::opt("reply_reserve", PortType::Number, "Reply reserve tokens (default 2000)")],
            vec![Port::req("budget", PortType::Json, "Token budget split")],
            &["gateway", "context", "tokens", "model"],
            json!({"context_tokens": 128000, "reply_reserve": 4000})),
        |input| {
            let context = req_f64(input, "context_tokens")?;
            let reply = opt_f64(input, "reply_reserve", 2000.0);
            if context <= reply || context <= 0.0 {
                return Err(SkillError::invalid_input(
                    "context must exceed the reply reserve"));
            }
            let usable = context - reply;
            Ok(json!({"budget": {"context_tokens": context, "reply_reserve": reply,
                "system": (usable * 0.05).round(), "history": (usable * 0.35).round(),
                "documents": (usable * 0.55).round(), "safety_margin": (usable * 0.05).round()}}))
        },
    ));

    v.push(skill(
        descriptor("gateway.route-decide", "Model route decision", "gateway",
            "Pure routing decision over caller-supplied candidates [{name, context_tokens, cost_per_million, quality, available}] given needs; the gateway itself still executes the chat.",
            vec![Port::req("candidates", PortType::Json, "Candidate models"),
                 Port::req("need_tokens", PortType::Number, "Tokens needed"),
                 Port::opt("min_quality", PortType::Number, "Minimum quality 0..1 (default 0)")],
            vec![Port::req("decision", PortType::Json, "Chosen model and reasons")],
            &["gateway", "routing", "model"],
            json!({"need_tokens": 8000, "candidates": [
                {"name": "small", "context_tokens": 32000, "cost_per_million": 0.2, "quality": 0.7, "available": true},
                {"name": "large", "context_tokens": 200000, "cost_per_million": 3.0, "quality": 0.95, "available": true}]})),
        |input| {
            let candidates = req_arr(input, "candidates")?;
            let need = req_f64(input, "need_tokens")?;
            let min_quality = opt_f64(input, "min_quality", 0.0);
            let mut eligible: Vec<&Value> = candidates.iter().filter(|c| {
                c.get("available").and_then(Value::as_bool).unwrap_or(true)
                    && c.get("context_tokens").and_then(Value::as_f64).unwrap_or(0.0) >= need
                    && c.get("quality").and_then(Value::as_f64).unwrap_or(0.0) >= min_quality
            }).collect();
            if eligible.is_empty() {
                return Err(SkillError::invalid_input(
                    "no candidate fits the context and quality needs"));
            }
            // Cheapest first, quality breaks ties.
            eligible.sort_by(|a, b| {
                let cost = |c: &Value| c.get("cost_per_million").and_then(Value::as_f64).unwrap_or(f64::MAX);
                cost(a).partial_cmp(&cost(b)).unwrap_or(std::cmp::Ordering::Equal)
            });
            let chosen = eligible[0];
            Ok(json!({"decision": {"model": chosen.get("name").cloned().unwrap_or(Value::Null),
                "eligible": eligible.len(),
                "reason": "cheapest available candidate fitting context and quality needs"}}))
        },
    ));

    v.push(skill(
        descriptor("orchestration.memory-rank", "Memory recall ranking", "orchestration",
            "Rank caller-supplied memory facts [{id, text, age_days?}] for a query by token overlap with recency decay. Stored-memory access stays with the orchestration section.",
            vec![Port::req("query", PortType::Text, "Recall query"),
                 Port::req("facts", PortType::Json, "Facts to rank")],
            vec![Port::req("ranked", PortType::Json, "Ranked facts with scores")],
            &["orchestration", "memory", "recall", "rank"],
            json!({"query": "shop database version", "facts": [
                {"id": "1", "text": "OMNIX stays v0.1 until proven", "age_days": 1},
                {"id": "2", "text": "Shop database uses Excel tables", "age_days": 3}]})),
        |input| {
            let query = req_str(input, "query")?.to_lowercase();
            let tokens: Vec<&str> = query.split_whitespace().collect();
            let mut ranked: Vec<Value> = req_arr(input, "facts")?.iter().map(|fact| {
                let text = fact.get("text").and_then(Value::as_str).unwrap_or("").to_lowercase();
                let hits = tokens.iter().filter(|t| text.contains(*t)).count() as f64;
                let age = fact.get("age_days").and_then(Value::as_f64).unwrap_or(0.0);
                let score = hits / tokens.len().max(1) as f64 / (1.0 + age / 30.0);
                json!({"id": fact.get("id").cloned().unwrap_or(Value::Null),
                    "score": round3(score)})
            }).collect();
            ranked.sort_by(|a, b| b["score"].as_f64().partial_cmp(&a["score"].as_f64())
                .unwrap_or(std::cmp::Ordering::Equal));
            Ok(json!({"ranked": ranked}))
        },
    ));

    v.push(skill(
        descriptor("orchestration.critical-path", "Critical path", "orchestration",
            "Longest path through a task DAG [{id, duration, depends_on?}]: earliest finish per task and the critical chain.",
            vec![Port::req("tasks", PortType::Json, "Tasks with durations and dependencies")],
            vec![Port::req("result", PortType::Json, "Critical path and total duration")],
            &["orchestration", "dag", "planning", "critical-path"],
            json!({"tasks": [{"id": "script", "duration": 2},
                             {"id": "scenes", "duration": 3, "depends_on": ["script"]},
                             {"id": "render", "duration": 10, "depends_on": ["scenes"]},
                             {"id": "thumbnail", "duration": 1, "depends_on": ["script"]}]})),
        |input| {
            let tasks = req_arr(input, "tasks")?;
            let mut duration: HashMap<String, f64> = HashMap::new();
            let mut deps: HashMap<String, Vec<String>> = HashMap::new();
            for task in tasks {
                let id = task.get("id").and_then(Value::as_str)
                    .ok_or_else(|| SkillError::invalid_input("each task needs an id"))?;
                duration.insert(id.to_string(),
                    task.get("duration").and_then(Value::as_f64).unwrap_or(0.0));
                deps.insert(id.to_string(), task.get("depends_on")
                    .and_then(Value::as_array)
                    .map(|arr| arr.iter().filter_map(Value::as_str)
                        .map(|s| s.to_string()).collect()).unwrap_or_default());
            }
            fn finish(id: &str, duration: &HashMap<String, f64>,
                      deps: &HashMap<String, Vec<String>>,
                      memo: &mut HashMap<String, f64>, visiting: &mut HashSet<String>)
                      -> Result<f64, SkillError> {
                if let Some(done) = memo.get(id) {
                    return Ok(*done);
                }
                if !visiting.insert(id.to_string()) {
                    return Err(SkillError::invalid_input("task graph contains a cycle"));
                }
                let mut start = 0.0f64;
                for dep in deps.get(id).cloned().unwrap_or_default() {
                    if !duration.contains_key(&dep) {
                        return Err(SkillError::invalid_input(
                            format!("task '{id}' depends on unknown task '{dep}'")));
                    }
                    start = start.max(finish(&dep, duration, deps, memo, visiting)?);
                }
                visiting.remove(id);
                let done = start + duration[id];
                memo.insert(id.to_string(), done);
                Ok(done)
            }
            let mut memo = HashMap::new();
            let mut finishes = Vec::new();
            for id in duration.keys() {
                let done = finish(id, &duration, &deps, &mut memo, &mut HashSet::new())?;
                finishes.push((id.clone(), done));
            }
            finishes.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
            let (last, total) = finishes.first().cloned()
                .ok_or_else(|| SkillError::invalid_input("tasks must not be empty"))?;
            // Walk back through the dependency that determined each start.
            let mut chain = vec![last.clone()];
            let mut current = last;
            loop {
                let next = deps.get(&current).and_then(|ds| ds.iter()
                    .max_by(|a, b| memo[*a].partial_cmp(&memo[*b])
                        .unwrap_or(std::cmp::Ordering::Equal)).cloned());
                match next {
                    Some(dep) => { chain.push(dep.clone()); current = dep; }
                    None => break,
                }
            }
            chain.reverse();
            Ok(json!({"result": {"total_duration": round3(total),
                "critical_path": chain}}))
        },
    ));

    v.push(skill(
        descriptor("orchestration.retry-plan", "Retry backoff plan", "orchestration",
            "Exponential backoff delays with cap and deterministic jitter for a retry policy.",
            vec![Port::opt("base_ms", PortType::Number, "Base delay ms (default 500)"),
                 Port::opt("multiplier", PortType::Number, "Growth multiplier (default 2)"),
                 Port::opt("max_ms", PortType::Number, "Cap ms (default 30000)"),
                 Port::opt("attempts", PortType::Number, "Attempts (default 5)")],
            vec![Port::req("plan", PortType::Json, "Delay per attempt")],
            &["orchestration", "retry", "backoff", "reliability"],
            json!({"base_ms": 500, "multiplier": 2, "max_ms": 8000, "attempts": 5})),
        |input| {
            let (delays, total) = retry_delays(
                opt_f64(input, "base_ms", 500.0), opt_f64(input, "multiplier", 2.0),
                opt_f64(input, "max_ms", 30000.0),
                opt_f64(input, "attempts", 5.0) as usize, true);
            Ok(json!({"plan": {"delays_ms": delays, "total_wait_ms": total}}))
        },
    ));

    v.push(skill(
        descriptor("core.version-compare", "Version comparison", "core",
            "Compare two dotted version numbers (two-number product versions included).",
            vec![Port::req("a", PortType::Text, "First version"),
                 Port::req("b", PortType::Text, "Second version")],
            vec![Port::req("result", PortType::Json, "Comparison verdict")],
            &["core", "version", "compare"],
            json!({"a": "0.1", "b": "0.2"})),
        |input| {
            let parse = |text: &str| -> Result<Vec<u64>, SkillError> {
                text.trim().trim_start_matches('v').split('.')
                    .map(|p| p.parse::<u64>()
                        .map_err(|_| SkillError::invalid_input("bad version number")))
                    .collect()
            };
            let a = parse(req_str(input, "a")?)?;
            let b = parse(req_str(input, "b")?)?;
            let len = a.len().max(b.len());
            let mut ordering = "equal";
            for i in 0..len {
                let (x, y) = (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0));
                if x != y {
                    ordering = if x < y { "a is older" } else { "a is newer" };
                    break;
                }
            }
            Ok(json!({"result": {"ordering": ordering,
                "newer": match ordering { "a is older" => "b", "a is newer" => "a", _ => "equal" }}}))
        },
    ));

    v.push(skill(
        descriptor("core.config-validate", "Config validation", "core",
            "Validate a config object against required keys and expected JSON types {key: type}.",
            vec![Port::req("config", PortType::Json, "Config object"),
                 Port::req("required", PortType::Json, "Required key to type map")],
            vec![Port::req("report", PortType::Json, "Validation report")],
            &["core", "config", "validate"],
            json!({"config": {"port": 8080, "host": "localhost"},
                   "required": {"port": "number", "host": "string", "debug": "boolean"}})),
        |input| {
            let config = input.get("config").and_then(Value::as_object)
                .ok_or_else(|| SkillError::invalid_input("config must be an object"))?;
            let required = input.get("required").and_then(Value::as_object)
                .ok_or_else(|| SkillError::invalid_input("required must be an object"))?;
            let type_of = |value: &Value| match value {
                Value::Null => "null", Value::Bool(_) => "boolean",
                Value::Number(_) => "number", Value::String(_) => "string",
                Value::Array(_) => "array", Value::Object(_) => "object",
            };
            let mut problems = Vec::new();
            for (key, expected) in required {
                let expected = expected.as_str().unwrap_or("");
                match config.get(key) {
                    None => problems.push(format!("missing required key '{key}'")),
                    Some(value) if type_of(value) != expected => problems.push(
                        format!("key '{key}' is {} but should be {expected}", type_of(value))),
                    _ => {}
                }
            }
            Ok(json!({"report": {"valid": problems.is_empty(), "problems": problems}}))
        },
    ));

    // -- music / layout ---------------------------------------------------------
    v.push(skill(
        descriptor("music.scale", "Musical scale", "media/effects-color-audio",
            "Notes and frequencies of a scale (major, minor, dorian, pentatonic, blues, harmonic-minor) from a root MIDI note.",
            vec![Port::opt("root_midi", PortType::Number, "Root MIDI note (default 60 = C4)"),
                 Port::opt("scale", PortType::Text, "Scale name (default major)")],
            vec![Port::req("result", PortType::Json, "Scale notes")],
            &["music", "scale", "audio", "theory"],
            json!({"root_midi": 60, "scale": "pentatonic"})),
        |input| {
            let root = opt_f64(input, "root_midi", 60.0).round() as i64;
            let scale = opt_str(input, "scale", "major");
            let notes = scale_notes(root, scale)
                .ok_or_else(|| SkillError::invalid_input(
                    format!("unknown scale '{scale}'")))?;
            Ok(json!({"result": {"root_midi": root, "scale": scale, "notes": notes}}))
        },
    ));

    v.push(skill(
        descriptor("music.chord", "Chord notes", "media/effects-color-audio",
            "Notes and frequencies of a chord quality (major, minor, dim, aug, maj7, min7, dom7, sus4) from a root MIDI note.",
            vec![Port::opt("root_midi", PortType::Number, "Root MIDI note (default 60)"),
                 Port::opt("quality", PortType::Text, "Chord quality (default major)")],
            vec![Port::req("result", PortType::Json, "Chord notes")],
            &["music", "chord", "audio", "theory"],
            json!({"root_midi": 57, "quality": "min7"})),
        |input| {
            let root = opt_f64(input, "root_midi", 60.0).round() as i64;
            let quality = opt_str(input, "quality", "major");
            let notes = chord_notes(root, quality)
                .ok_or_else(|| SkillError::invalid_input(
                    format!("unknown chord quality '{quality}'")))?;
            Ok(json!({"result": {"root_midi": root, "quality": quality, "notes": notes}}))
        },
    ));

    v.push(skill(
        descriptor("layout.grid-rects", "Grid layout rectangles", "media/content-generator",
            "Compute cell rectangles for a grid layout inside a canvas with margins and gaps (storyboards, contact sheets, dashboards).",
            vec![Port::req("width", PortType::Number, "Canvas width"),
                 Port::req("height", PortType::Number, "Canvas height"),
                 Port::req("columns", PortType::Number, "Columns"),
                 Port::req("rows", PortType::Number, "Rows"),
                 Port::opt("gap", PortType::Number, "Gap px (default 16)"),
                 Port::opt("margin", PortType::Number, "Margin px (default 24)")],
            vec![Port::req("cells", PortType::Json, "Cell rectangles")],
            &["layout", "grid", "storyboard", "design"],
            json!({"width": 1920, "height": 1080, "columns": 3, "rows": 2})),
        |input| {
            let cells = grid_cells(
                req_f64(input, "width")?, req_f64(input, "height")?,
                req_f64(input, "columns")? as usize, req_f64(input, "rows")? as usize,
                opt_f64(input, "gap", 16.0), opt_f64(input, "margin", 24.0));
            if cells.is_empty() {
                return Err(SkillError::invalid_input("grid does not fit the canvas"));
            }
            Ok(json!({"cells": cells}))
        },
    ));

    v
}

// -- shared computation helpers (also used by variant families) -------------

pub(crate) fn ease(name: &str, t: f64) -> Option<f64> {
    let t = t.clamp(0.0, 1.0);
    Some(match name {
        "linear" => t,
        "quad-in" => t * t,
        "quad-out" => 1.0 - (1.0 - t).powi(2),
        "quad-in-out" => if t < 0.5 { 2.0 * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(2) / 2.0 },
        "cubic-in" => t.powi(3),
        "cubic-out" => 1.0 - (1.0 - t).powi(3),
        "cubic-in-out" => if t < 0.5 { 4.0 * t.powi(3) }
            else { 1.0 - (-2.0 * t + 2.0).powi(3) / 2.0 },
        "sine-in" => 1.0 - (t * std::f64::consts::FRAC_PI_2).cos(),
        "sine-out" => (t * std::f64::consts::FRAC_PI_2).sin(),
        "sine-in-out" => -((std::f64::consts::PI * t).cos() - 1.0) / 2.0,
        "back-out" => {
            let c = 1.70158;
            1.0 + (c + 1.0) * (t - 1.0).powi(3) + c * (t - 1.0).powi(2)
        }
        "elastic-out" => {
            if t == 0.0 || t == 1.0 { t } else {
                2f64.powf(-10.0 * t)
                    * ((t * 10.0 - 0.75) * (2.0 * std::f64::consts::PI / 3.0)).sin() + 1.0
            }
        }
        "bounce-out" => {
            let (n, d) = (7.5625, 2.75);
            if t < 1.0 / d { n * t * t }
            else if t < 2.0 / d { let u = t - 1.5 / d; n * u * u + 0.75 }
            else if t < 2.5 / d { let u = t - 2.25 / d; n * u * u + 0.9375 }
            else { let u = t - 2.625 / d; n * u * u + 0.984375 }
        }
        _ => return None,
    })
}

pub(crate) fn spring_samples(
    stiffness: f64, damping: f64, mass: f64, duration_s: f64, sample_count: usize,
) -> (Vec<Value>, Value) {
    let (k, c, m) = (stiffness.max(1.0), damping.max(0.0), mass.max(0.01));
    let duration = duration_s.clamp(0.1, 10.0);
    let dt = 1.0 / 480.0;
    let steps = (duration / dt) as usize;
    let (mut x, mut velocity) = (0.0f64, 0.0f64);
    let mut peak = 0.0f64;
    let mut settle_time = duration;
    let mut settled = false;
    let mut samples = Vec::new();
    let sample_every = (steps / sample_count.max(2)).max(1);
    for step in 0..=steps {
        let time = step as f64 * dt;
        if step % sample_every == 0 || step == steps {
            samples.push(json!({"time_s": round3(time), "value": round3(x)}));
        }
        peak = peak.max(x);
        if !settled && time > 0.05 && (x - 1.0).abs() < 0.01 && velocity.abs() < 0.05 {
            settle_time = time;
            settled = true;
        }
        // Semi-implicit Euler integration of m*x'' = -k*(x-1) - c*x'.
        let acceleration = (-k * (x - 1.0) - c * velocity) / m;
        velocity += acceleration * dt;
        x += velocity * dt;
    }
    (samples, json!({"stiffness": k, "damping": c, "mass": m,
        "overshoot": round3((peak - 1.0).max(0.0)),
        "settle_time_s": round3(settle_time), "settled": settled}))
}

pub(crate) fn retry_delays(
    base_ms: f64, multiplier: f64, max_ms: f64, attempts: usize, jitter: bool,
) -> (Vec<Value>, f64) {
    let attempts = attempts.clamp(1, 20);
    let mut delays = Vec::new();
    let mut total = 0.0;
    for attempt in 0..attempts {
        let raw = (base_ms * multiplier.powi(attempt as i32)).min(max_ms);
        // Deterministic pseudo-jitter (+/-10%) so plans are reproducible.
        let factor = if jitter {
            1.0 + (((attempt as u64 * 2654435761) % 21) as f64 - 10.0) / 100.0
        } else {
            1.0
        };
        let delay = (raw * factor).round();
        total += delay;
        delays.push(json!(delay));
    }
    (delays, total)
}

const NOTE_NAMES: &[&str] = &["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];

fn note_json(midi: i64) -> Value {
    json!({"midi": midi,
        "name": format!("{}{}", NOTE_NAMES[((midi % 12) + 12) as usize % 12], midi / 12 - 1),
        "frequency_hz": round3(440.0 * 2f64.powf((midi - 69) as f64 / 12.0))})
}

pub(crate) fn scale_notes(root: i64, scale: &str) -> Option<Vec<Value>> {
    let intervals: &[i64] = match scale {
        "major" => &[0, 2, 4, 5, 7, 9, 11, 12],
        "minor" => &[0, 2, 3, 5, 7, 8, 10, 12],
        "dorian" => &[0, 2, 3, 5, 7, 9, 10, 12],
        "pentatonic" => &[0, 2, 4, 7, 9, 12],
        "blues" => &[0, 3, 5, 6, 7, 10, 12],
        "harmonic-minor" => &[0, 2, 3, 5, 7, 8, 11, 12],
        _ => return None,
    };
    Some(intervals.iter().map(|i| note_json(root + i)).collect())
}

pub(crate) fn chord_notes(root: i64, quality: &str) -> Option<Vec<Value>> {
    let intervals: &[i64] = match quality {
        "major" => &[0, 4, 7],
        "minor" => &[0, 3, 7],
        "dim" => &[0, 3, 6],
        "aug" => &[0, 4, 8],
        "maj7" => &[0, 4, 7, 11],
        "min7" => &[0, 3, 7, 10],
        "dom7" => &[0, 4, 7, 10],
        "sus4" => &[0, 5, 7],
        _ => return None,
    };
    Some(intervals.iter().map(|i| note_json(root + i)).collect())
}

pub(crate) fn grid_cells(
    width: f64, height: f64, columns: usize, rows: usize, gap: f64, margin: f64,
) -> Vec<Value> {
    if columns == 0 || rows == 0 || width <= 0.0 || height <= 0.0 {
        return Vec::new();
    }
    let cell_w = (width - 2.0 * margin - gap * (columns - 1) as f64) / columns as f64;
    let cell_h = (height - 2.0 * margin - gap * (rows - 1) as f64) / rows as f64;
    if cell_w <= 0.0 || cell_h <= 0.0 {
        return Vec::new();
    }
    let mut cells = Vec::new();
    for row in 0..rows {
        for col in 0..columns {
            cells.push(json!({"row": row, "column": col,
                "x": round3(margin + col as f64 * (cell_w + gap)),
                "y": round3(margin + row as f64 * (cell_h + gap)),
                "width": round3(cell_w), "height": round3(cell_h)}));
        }
    }
    cells
}

/// Every wave-12 native skill: converted seeds + new hand-written.
pub fn wave12_skills() -> Vec<Arc<dyn Skill>> {
    let mut out = converted_skills();
    out.extend(depth_skills());
    out
}
