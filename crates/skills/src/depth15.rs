//! Wave 15 skills depth: more engine-driven seeds converted to
//! native where the named job is honestly a pure function over
//! caller-supplied data, plus new hand-written native skills.
//!
//! Converted here: content-generator planning (promo, montage,
//! tutorial, sports, meme, tour, event, news rundown, education,
//! gaming, cooking, fitness, intro/outro, music-video, interview,
//! travel-vlog, presentation, kids-story, ad-product, documentary,
//! language, shop-live, sermon, code-tutorial, finance, health,
//! event-promo, music-practice), effects math/authoring
//! (color-audio, vfx stack, photo plan, restore, video360,
//! tracker, green-screen, hdr, object-remove), uncut-edit keep
//! intervals, docscan corner geometry, live-stream ladder/rundown,
//! and Telegram/orchestration list, status-transition and memory
//! operations over supplied records.
//!
//! Honesty rule (same as waves 12-14): every converted descriptor
//! states what is computed natively and what remains an engine
//! step. Rendering, recording, speech recognition/TTS, external
//! editors and clone tools, browser/network/account work and
//! stored-state reads stay engine-driven and labelled as such;
//! plans emitted here carry `rendered: false` / `stored: false` /
//! `persisted: false` where that distinction matters. No result
//! claims pixels were rendered, audio was recorded, a message was
//! sent or a record was persisted.
//!
//! Clean-room note: SVG, ffmpeg filter strings and JSON manifests
//! are public formats implemented from scratch; no third-party
//! code, templates or assets are bundled.

use crate::native::{descriptor, opt_f64, opt_str, req_arr, req_f64, req_str, round3, xml_escape};
use crate::{ClosureSkill, Port, PortType, Skill, SkillDescriptor, SkillError};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashSet};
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
fn timecode(seconds: f64) -> String {
    let s = seconds.max(0.0).floor() as u64;
    format!("{:02}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
}

/// First present array among `fields`, cloned; error names them.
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

/// Display title of a string item or an object item.
fn item_title(v: &Value, fallback: &str) -> String {
    if let Some(s) = v.as_str() {
        return s.to_string();
    }
    for f in ["title", "name", "text", "label", "step", "question"] {
        if let Some(s) = v.get(f).and_then(Value::as_str) {
            if !s.trim().is_empty() {
                return s.to_string();
            }
        }
    }
    fallback.to_string()
}
fn titles(items: &[Value]) -> Vec<String> {
    items
        .iter()
        .enumerate()
        .map(|(i, v)| item_title(v, &format!("Part {}", i + 1)))
        .collect()
}

/// Timed sections: `target` seconds split by `weights` (equal when
/// weights are missing/short/non-positive), chronological.
fn sections(names: &[String], weights: &[f64], target: f64) -> Value {
    let target = target.clamp(1.0, 86400.0);
    let ws: Vec<f64> = (0..names.len())
        .map(|i| weights.get(i).copied().filter(|w| *w > 0.0).unwrap_or(1.0))
        .collect();
    let total_w: f64 = ws.iter().sum();
    let mut start = 0.0;
    let out: Vec<Value> = names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let dur = target * ws[i] / total_w;
            let sec = json!({"index": i + 1, "title": name,
                "start_s": round3(start), "end_s": round3(start + dur),
                "duration_s": round3(dur), "start_tc": timecode(start)});
            start += dur;
            sec
        })
        .collect();
    Value::Array(out)
}

/// Standard honest plan result: computed sections plus the
/// domain-specific `extra` object, explicitly not rendered.
fn plan(kind: &str, title: &str, secs: Value, target: f64, extra: Value) -> Value {
    let mut result = Map::new();
    result.insert("kind".into(), json!(kind));
    result.insert("title".into(), json!(title));
    result.insert("sections".into(), secs);
    result.insert("section_count".into(), json!(result["sections"].as_array().map(|a| a.len()).unwrap_or(0)));
    result.insert("total_s".into(), json!(round3(target.clamp(1.0, 86400.0))));
    result.insert("rendered".into(), json!(false));
    result.insert(
        "engine_step".into(),
        json!("Rendering, recording and publishing stay engine steps; this native skill only computes the plan from supplied data."),
    );
    if let Value::Object(extra) = extra {
        for (k, v) in extra {
            result.insert(k, v);
        }
    }
    json!({ "result": Value::Object(result) })
}

fn weights_from(items: &[Value], field: &str) -> Vec<f64> {
    items.iter().map(|v| obj_f64(v, field, 0.0)).collect()
}

/// Ids converted from engine-driven seeds to native in wave 15.
/// `seed.rs` filters these (and the wave-12/13/14 lists) out of
/// the engine seed list.
pub const CONVERTED_TO_NATIVE_WAVE15: &[&str] = &[
    // media/content-generator planning (28).
    "media.promo-film",
    "media.montage",
    "media.tutorial",
    "media.sports",
    "media.meme",
    "media.tour",
    "media.event",
    "media.news",
    "media.education",
    "media.gaming",
    "media.cooking",
    "media.fitness",
    "media.intro-outro",
    "media.music-video",
    "media.interview",
    "media.travel-vlog",
    "media.presentation",
    "media.kids-story",
    "media.ad-product",
    "media.documentary",
    "media.language",
    "media.shop-live",
    "media.sermon",
    "media.code-tutorial",
    "media.finance",
    "media.health",
    "media.event-promo",
    "media.music-practice",
    // media/effects-color-audio math and authoring (9).
    "media.color-audio",
    "media.vfx",
    "media.photo",
    "media.restore",
    "media.video360",
    "media.tracker",
    "media.green-screen",
    "media.hdr",
    "media.object-remove",
    // editing / media-management pure functions (3).
    "media.uncut-edit",
    "media.docscan",
    "media.live-stream",
    // telegram / orchestration over supplied records (5).
    "telegram.scam-review-list",
    "telegram.reporting-list",
    "telegram.reporting-set-status",
    "orchestration.memory-remember",
    "orchestration.memory-recall",
];

const CONTENT: &str = "media/content-generator";
const EFFECTS: &str = "media/effects-color-audio";

/// The wave-15 converted seeds, implemented natively.
pub fn converted_skills_wave15() -> Vec<Arc<dyn Skill>> {
    let mut v: Vec<Arc<dyn Skill>> = Vec::new();

    // -- content-generator planning ---------------------------------------
    v.push(skill(
        converted("media.promo-film", "Promo film plan", CONTENT,
            "Native: promo structure from args {title, product, benefits[], call_to_action, target_seconds}: hook in the first 3 seconds, benefit sections, CTA placement at 80% and at the end, aspect variants. Filming/rendering stays an engine step.",
            &["media", "promo", "plan"],
            json!({"title": "Shop Database Promo", "product": "OMNIX", "benefits": ["Build tables fast", "See sales totals", "Works in Excel"], "call_to_action": "Try it today", "target_seconds": 60})),
        |input| {
            let a = args(input)?;
            let benefits = items(a, &["benefits", "points"])?;
            let target = a_f64(a, "target_seconds", 60.0);
            let mut names = vec![format!("Hook: {}", a_str(a, "product", "the product"))];
            names.extend(titles(&benefits));
            names.push(format!("Call to action: {}", a_str(a, "call_to_action", "Learn more")));
            let mut weights = vec![3.0];
            weights.extend(benefits.iter().map(|_| (target - 9.0).max(3.0) / benefits.len() as f64));
            weights.push(6.0);
            Ok(plan("promo-film", a_str(a, "title", "Promo"), sections(&names, &weights, target), target,
                json!({"hook_end_s": 3.0, "cta_first_at_s": round3(target * 0.8),
                       "aspects": ["16:9", "9:16", "1:1"]})))
        }));

    v.push(skill(
        converted("media.montage", "Montage selection plan", CONTENT,
            "Native: order caller-supplied args.clips [{title,start_s,end_s,energy}] by energy arc (build, peak, settle) within args.max_total_s, with transition points. Cutting/rendering stays an engine step.",
            &["media", "montage", "selection"],
            json!({"title": "Trip Montage", "max_total_s": 45, "clips": [
                {"title": "Arrival", "start_s": 0, "end_s": 20, "energy": 0.4},
                {"title": "Summit", "start_s": 100, "end_s": 130, "energy": 0.95},
                {"title": "Sunset", "start_s": 200, "end_s": 225, "energy": 0.3}]})),
        |input| {
            let a = args(input)?;
            let clips = items(a, &["clips", "segments"])?;
            let max_total = a_f64(a, "max_total_s", 120.0).clamp(1.0, 3600.0);
            let mut parsed: Vec<(String, f64, f64, f64)> = clips.iter().filter_map(|c| {
                let (s, e) = (obj_f64(c, "start_s", -1.0), obj_f64(c, "end_s", -1.0));
                (e > s && s >= 0.0).then(|| (item_title(c, "Clip"), s, e, obj_f64(c, "energy", 0.5).clamp(0.0, 1.0)))
            }).collect();
            if parsed.is_empty() {
                return Err(SkillError::invalid_input("args.clips needs valid start_s < end_s"));
            }
            // Energy arc: ascending to the peak clip, then descending.
            parsed.sort_by(|x, y| x.3.partial_cmp(&y.3).unwrap_or(std::cmp::Ordering::Equal));
            let peak = parsed.pop().unwrap();
            let (mut rising, mut falling): (Vec<_>, Vec<_>) = (Vec::new(), Vec::new());
            for (i, clip) in parsed.into_iter().enumerate() {
                if i % 2 == 0 { rising.push(clip) } else { falling.push(clip) }
            }
            falling.reverse();
            let mut ordered = rising;
            ordered.push(peak);
            ordered.extend(falling);
            let mut total = 0.0;
            let mut chosen = Vec::new();
            for (title, s, e, energy) in ordered {
                let dur = (e - s).min(max_total - total);
                if dur <= 0.0 { break; }
                chosen.push(json!({"title": title, "start_s": round3(s),
                    "end_s": round3(s + dur), "duration_s": round3(dur),
                    "energy": round3(energy), "timeline_start_s": round3(total)}));
                total += dur;
            }
            Ok(json!({"result": {"kind": "montage", "title": a_str(a, "title", "Montage"),
                "clips": chosen, "clip_count": chosen.len(), "total_s": round3(total),
                "rendered": false,
                "engine_step": "Cutting and rendering stay engine steps."}}))
        }));

    v.push(skill(
        converted("media.tutorial", "Tutorial chapter plan", CONTENT,
            "Native: tutorial chapters from args {title, steps[], materials[], target_seconds} with a materials intro and a recap, per-step time by step length. Recording/rendering stays an engine step.",
            &["media", "tutorial", "chapters"],
            json!({"title": "Build a Shop Database", "steps": ["Plan the tables", "Enter products", "Record sales", "Make a totals report"], "materials": ["Excel", "Product list"], "target_seconds": 480})),
        |input| {
            let a = args(input)?;
            let steps = items(a, &["steps", "points"])?;
            let target = a_f64(a, "target_seconds", 300.0);
            let names = titles(&steps);
            let weights: Vec<f64> = names.iter().map(|n| (n.split_whitespace().count() as f64).max(1.0)).collect();
            let materials: Vec<String> = a.get("materials").and_then(Value::as_array)
                .map(|m| titles(m)).unwrap_or_default();
            Ok(plan("tutorial", a_str(a, "title", "Tutorial"), sections(&names, &weights, target), target,
                json!({"materials": materials, "recap_at_s": round3(target * 0.92),
                       "chapter_count": names.len()})))
        }));

    v.push(skill(
        converted("media.sports", "Sports highlights plan", CONTENT,
            "Native: rank caller-supplied args.plays [{title,start_s,end_s,score}] into a highlights rundown with a score-bug line from args {home, away, home_score, away_score}. Rendering stays an engine step.",
            &["media", "sports", "highlights"],
            json!({"title": "Match Highlights", "home": "Kabul", "away": "Herat", "home_score": 2, "away_score": 1, "plays": [
                {"title": "Opening goal", "start_s": 600, "end_s": 640, "score": 0.9},
                {"title": "Near miss", "start_s": 1500, "end_s": 1525, "score": 0.5},
                {"title": "Winning goal", "start_s": 3200, "end_s": 3250, "score": 1.0}]})),
        |input| {
            let a = args(input)?;
            let plays = items(a, &["plays", "segments"])?;
            let mut parsed: Vec<(String, f64, f64, f64)> = plays.iter().filter_map(|p| {
                let (s, e) = (obj_f64(p, "start_s", -1.0), obj_f64(p, "end_s", -1.0));
                (e > s && s >= 0.0).then(|| (item_title(p, "Play"), s, e, obj_f64(p, "score", 0.0)))
            }).collect();
            if parsed.is_empty() {
                return Err(SkillError::invalid_input("args.plays needs valid start_s < end_s"));
            }
            // Best play last (climax), the rest chronological.
            parsed.sort_by(|x, y| x.1.partial_cmp(&y.1).unwrap_or(std::cmp::Ordering::Equal));
            let best = parsed.iter().enumerate()
                .max_by(|x, y| x.1.3.partial_cmp(&y.1.3).unwrap_or(std::cmp::Ordering::Equal))
                .map(|(i, _)| i).unwrap_or(0);
            let climax = parsed.remove(best);
            parsed.push(climax);
            let total: f64 = parsed.iter().map(|p| p.2 - p.1).sum();
            let names: Vec<String> = parsed.iter().map(|p| p.0.clone()).collect();
            let weights: Vec<f64> = parsed.iter().map(|p| p.2 - p.1).collect();
            Ok(plan("sports-highlights", a_str(a, "title", "Highlights"),
                sections(&names, &weights, total), total,
                json!({"score_bug": format!("{} {} - {} {}",
                        a_str(a, "home", "Home"), a_f64(a, "home_score", 0.0) as i64,
                        a_f64(a, "away_score", 0.0) as i64, a_str(a, "away", "Away")),
                       "climax": names.last().cloned().unwrap_or_default()})))
        }));

    v.push(skill(
        converted("media.meme", "Meme caption layout", CONTENT,
            "Native: meme caption layout from args {top_text, bottom_text, width, height}: fitted font sizes, caption band rects and an SVG. Raster rendering stays an engine step.",
            &["media", "meme", "svg"],
            json!({"top_text": "When the database works", "bottom_text": "First try", "width": 1080, "height": 1080})),
        |input| {
            let a = args(input)?;
            let (w, h) = (a_f64(a, "width", 1080.0).clamp(64.0, 8192.0),
                          a_f64(a, "height", 1080.0).clamp(64.0, 8192.0));
            let fit = |text: &str| -> f64 {
                let chars = text.chars().count().max(1) as f64;
                (w * 0.92 / (chars * 0.62)).clamp(12.0, h * 0.14)
            };
            let (top, bottom) = (a_str(a, "top_text", ""), a_str(a, "bottom_text", ""));
            if top.is_empty() && bottom.is_empty() {
                return Err(SkillError::invalid_input("args needs top_text or bottom_text"));
            }
            let (top_size, bottom_size) = (fit(top), fit(bottom));
            let svg = format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w:.0}\" height=\"{h:.0}\" viewBox=\"0 0 {w:.0} {h:.0}\">\
                 <rect width=\"{w:.0}\" height=\"{h:.0}\" fill=\"#111827\"/>\
                 <text x=\"{:.0}\" y=\"{:.0}\" font-family=\"Arial\" font-weight=\"bold\" font-size=\"{top_size:.0}\" fill=\"#ffffff\" text-anchor=\"middle\">{}</text>\
                 <text x=\"{:.0}\" y=\"{:.0}\" font-family=\"Arial\" font-weight=\"bold\" font-size=\"{bottom_size:.0}\" fill=\"#ffffff\" text-anchor=\"middle\">{}</text></svg>",
                w / 2.0, top_size * 1.3, xml_escape(&top.to_uppercase()),
                w / 2.0, h - bottom_size * 0.5, xml_escape(&bottom.to_uppercase()));
            Ok(json!({"result": {"kind": "meme", "svg": svg, "width": w, "height": h,
                "top_font_px": round3(top_size), "bottom_font_px": round3(bottom_size),
                "rendered": false}}))
        }));

    v.push(skill(
        converted("media.tour", "Tour route plan", CONTENT,
            "Native: tour plan from args {title, stops [{name, dwell_minutes, distance_km_from_previous}], speed_kmh}: travel legs, dwell sections and total distance/time. Filming/rendering stays an engine step.",
            &["media", "tour", "route"],
            json!({"title": "Kabul Day Tour", "speed_kmh": 30, "stops": [
                {"name": "Old City", "dwell_minutes": 45, "distance_km_from_previous": 0},
                {"name": "Museum", "dwell_minutes": 60, "distance_km_from_previous": 6},
                {"name": "Gardens", "dwell_minutes": 40, "distance_km_from_previous": 9}]})),
        |input| {
            let a = args(input)?;
            let stops = items(a, &["stops", "points"])?;
            let speed = a_f64(a, "speed_kmh", 40.0).clamp(1.0, 300.0);
            let mut total_km = 0.0;
            let mut total_min = 0.0;
            let legs: Vec<Value> = stops.iter().map(|s| {
                let km = obj_f64(s, "distance_km_from_previous", 0.0).max(0.0);
                let dwell = obj_f64(s, "dwell_minutes", 30.0).max(0.0);
                let travel = km / speed * 60.0;
                total_km += km;
                total_min += travel + dwell;
                json!({"name": item_title(s, "Stop"), "distance_km": round3(km),
                       "travel_minutes": round3(travel), "dwell_minutes": round3(dwell)})
            }).collect();
            let names = titles(&stops);
            let weights = weights_from(&stops, "dwell_minutes");
            Ok(plan("tour", a_str(a, "title", "Tour"), sections(&names, &weights, total_min * 60.0),
                total_min * 60.0,
                json!({"legs": legs, "total_km": round3(total_km),
                       "total_minutes": round3(total_min)})))
        }));

    v.push(skill(
        converted("media.event", "Event rundown plan", CONTENT,
            "Native: event rundown from args {title, agenda [{title, minutes, speaker}]}: timed sections, speaker list and overrun buffer. Live production/rendering stays an engine step.",
            &["media", "event", "rundown"],
            json!({"title": "Shop Owners Meetup", "agenda": [
                {"title": "Welcome", "minutes": 10, "speaker": "Ali"},
                {"title": "Database demo", "minutes": 30, "speaker": "Sara"},
                {"title": "Questions", "minutes": 20, "speaker": "Ali"}]})),
        |input| {
            let a = args(input)?;
            let agenda = items(a, &["agenda", "items"])?;
            let minutes: Vec<f64> = agenda.iter().map(|i| obj_f64(i, "minutes", 15.0).max(1.0)).collect();
            let total_min: f64 = minutes.iter().sum();
            let mut speakers: Vec<String> = Vec::new();
            for i in &agenda {
                let s = obj_str(i, "speaker", "");
                if !s.is_empty() && !speakers.iter().any(|x| x == s) {
                    speakers.push(s.to_string());
                }
            }
            Ok(plan("event-rundown", a_str(a, "title", "Event"),
                sections(&titles(&agenda), &minutes, total_min * 60.0), total_min * 60.0,
                json!({"speakers": speakers, "total_minutes": round3(total_min),
                       "overrun_buffer_minutes": round3(total_min * 0.1)})))
        }));

    v.push(skill(
        converted("media.news", "News programme rundown", CONTENT,
            "Native: news rundown from args {title, stories [{headline, priority, seconds}]} ordered by priority with ticker text and lower-third lines. Broadcast/rendering stays an engine step. (Feed parsing is news.parse; fetching stays engine-driven.)",
            &["media", "news", "rundown"],
            json!({"title": "Evening News", "stories": [
                {"headline": "Road reopened", "priority": 2, "seconds": 60},
                {"headline": "Bridge opens", "priority": 1, "seconds": 90},
                {"headline": "Weather", "priority": 3, "seconds": 45}]})),
        |input| {
            let a = args(input)?;
            let mut stories = items(a, &["stories", "items"])?;
            stories.sort_by(|x, y| {
                obj_f64(x, "priority", 99.0).partial_cmp(&obj_f64(y, "priority", 99.0))
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            let names = titles(&stories);
            let weights: Vec<f64> = stories.iter().map(|s| obj_f64(s, "seconds", 60.0).max(5.0)).collect();
            let total: f64 = weights.iter().sum();
            Ok(plan("news-rundown", a_str(a, "title", "News"),
                sections(&names, &weights, total), total,
                json!({"ticker": names.join("  |  "),
                       "lead_story": names.first().cloned().unwrap_or_default()})))
        }));

    v.push(skill(
        converted("media.education", "Lesson plan", CONTENT,
            "Native: lesson plan from args {title, objectives[], topics[], target_seconds}: objective sections, a check-for-understanding point and a summary. Recording/rendering stays an engine step.",
            &["media", "education", "lesson"],
            json!({"title": "Fractions Lesson", "objectives": ["Name parts of a fraction", "Add fractions"], "topics": ["What is a fraction", "Common denominators", "Practice"], "target_seconds": 900})),
        |input| {
            let a = args(input)?;
            let topics = items(a, &["topics", "points"])?;
            let target = a_f64(a, "target_seconds", 600.0);
            let objectives: Vec<String> = a.get("objectives").and_then(Value::as_array)
                .map(|o| titles(o)).unwrap_or_default();
            Ok(plan("lesson", a_str(a, "title", "Lesson"),
                sections(&titles(&topics), &[], target), target,
                json!({"objectives": objectives,
                       "check_at_s": round3(target * 0.7),
                       "summary_at_s": round3(target * 0.9)})))
        }));

    v.push(skill(
        converted("media.gaming", "Gaming highlights plan", CONTENT,
            "Native: gaming video plan from args {title, moments [{title,start_s,end_s,intensity}], target_seconds}: intensity-ranked moments as chapters. Capture/rendering stays an engine step.",
            &["media", "gaming", "highlights"],
            json!({"title": "Boss Fight", "target_seconds": 300, "moments": [
                {"title": "First attempt", "start_s": 0, "end_s": 120, "intensity": 0.4},
                {"title": "Near win", "start_s": 400, "end_s": 480, "intensity": 0.8},
                {"title": "Victory", "start_s": 700, "end_s": 760, "intensity": 1.0}]})),
        |input| {
            let a = args(input)?;
            let moments = items(a, &["moments", "segments"])?;
            let target = a_f64(a, "target_seconds", 300.0);
            let weights: Vec<f64> = moments.iter()
                .map(|m| (obj_f64(m, "end_s", 0.0) - obj_f64(m, "start_s", 0.0)).max(1.0)
                    * (0.5 + obj_f64(m, "intensity", 0.5).clamp(0.0, 1.0)))
                .collect();
            let peak = moments.iter().enumerate()
                .max_by(|x, y| obj_f64(x.1, "intensity", 0.0)
                    .partial_cmp(&obj_f64(y.1, "intensity", 0.0))
                    .unwrap_or(std::cmp::Ordering::Equal))
                .map(|(_, m)| item_title(m, "Peak")).unwrap_or_default();
            Ok(plan("gaming-highlights", a_str(a, "title", "Gaming"),
                sections(&titles(&moments), &weights, target), target,
                json!({"peak_moment": peak})))
        }));

    v.push(skill(
        converted("media.cooking", "Cooking video plan", CONTENT,
            "Native: cooking plan from args {title, ingredients [{name, amount, unit}], steps[], servings, base_servings}: scaled ingredient amounts and timed steps. Filming/rendering stays an engine step.",
            &["media", "cooking", "recipe"],
            json!({"title": "Qabuli Palaw", "servings": 8, "base_servings": 4,
                "ingredients": [{"name": "Rice", "amount": 500, "unit": "g"},
                                {"name": "Carrots", "amount": 300, "unit": "g"}],
                "steps": ["Wash rice", "Fry carrots", "Steam together"] ,
                "target_seconds": 600})),
        |input| {
            let a = args(input)?;
            let steps = items(a, &["steps", "points"])?;
            let factor = (a_f64(a, "servings", 4.0) / a_f64(a, "base_servings", 4.0).max(0.5))
                .clamp(0.05, 50.0);
            let scaled: Vec<Value> = a.get("ingredients").and_then(Value::as_array)
                .map(|ings| ings.iter().map(|i| json!({
                    "name": item_title(i, "Ingredient"),
                    "amount": round3(obj_f64(i, "amount", 0.0) * factor),
                    "unit": obj_str(i, "unit", "")})).collect())
                .unwrap_or_default();
            let target = a_f64(a, "target_seconds", 600.0);
            Ok(plan("cooking", a_str(a, "title", "Cooking"),
                sections(&titles(&steps), &[], target), target,
                json!({"scaled_ingredients": scaled, "scale_factor": round3(factor)})))
        }));

    v.push(skill(
        converted("media.fitness", "Workout video plan", CONTENT,
            "Native: workout plan from args {title, exercises [{name, sets, reps, seconds_per_rep, rest_s}], body_weight_kg}: work/rest timeline and a rough energy estimate. Filming/rendering stays an engine step; the estimate is not medical advice.",
            &["media", "fitness", "workout"],
            json!({"title": "Morning Workout", "body_weight_kg": 70, "exercises": [
                {"name": "Squats", "sets": 3, "reps": 12, "seconds_per_rep": 2, "rest_s": 45},
                {"name": "Push-ups", "sets": 3, "reps": 10, "seconds_per_rep": 2, "rest_s": 45}]})),
        |input| {
            let a = args(input)?;
            let exercises = items(a, &["exercises", "items"])?;
            let mut names = Vec::new();
            let mut weights = Vec::new();
            let mut work_s = 0.0;
            for e in &exercises {
                let sets = obj_f64(e, "sets", 1.0).max(1.0);
                let work = sets * obj_f64(e, "reps", 10.0).max(1.0)
                    * obj_f64(e, "seconds_per_rep", 2.0).max(0.1);
                let rest = (sets - 1.0).max(0.0) * obj_f64(e, "rest_s", 30.0).max(0.0);
                work_s += work;
                names.push(item_title(e, "Exercise"));
                weights.push(work + rest);
            }
            let total: f64 = weights.iter().sum();
            // Rough MET ~6 estimate, labelled as an estimate.
            let kcal = 6.0 * a_f64(a, "body_weight_kg", 70.0).clamp(20.0, 300.0) * (work_s / 3600.0);
            Ok(plan("workout", a_str(a, "title", "Workout"),
                sections(&names, &weights, total), total,
                json!({"work_s": round3(work_s), "estimated_kcal": round3(kcal),
                       "estimate_note": "Rough MET-based estimate, not medical advice."})))
        }));

    v.push(skill(
        converted("media.intro-outro", "Intro and outro plan", CONTENT,
            "Native: intro/outro keyframe plan from args {channel, intro_seconds, outro_seconds, fps}: logo reveal, title and subscribe-card keyframes. Rendering stays an engine step.",
            &["media", "intro", "outro"],
            json!({"channel": "Ali Studio", "intro_seconds": 4, "outro_seconds": 8, "fps": 30})),
        |input| {
            let a = args(input)?;
            let intro = a_f64(a, "intro_seconds", 4.0).clamp(0.5, 30.0);
            let outro = a_f64(a, "outro_seconds", 8.0).clamp(0.5, 60.0);
            let fps = a_f64(a, "fps", 30.0).clamp(1.0, 240.0);
            let keyframes = json!([
                {"at_s": 0.0, "frame": 0, "event": "logo fade in"},
                {"at_s": round3(intro * 0.5), "frame": (intro * 0.5 * fps).round() as i64, "event": "channel name reveal"},
                {"at_s": round3(intro), "frame": (intro * fps).round() as i64, "event": "intro end"},
                {"at_s": round3(intro + outro * 0.5), "frame": ((intro + outro * 0.5) * fps).round() as i64, "event": "subscribe card"}]);
            Ok(plan("intro-outro", a_str(a, "channel", "Channel"),
                sections(&["Intro".to_string(), "Outro".to_string()], &[intro, outro], intro + outro),
                intro + outro,
                json!({"keyframes": keyframes, "fps": fps})))
        }));

    v.push(skill(
        converted("media.music-video", "Music video beat-cut plan", CONTENT,
            "Native: beat-cut plan from args {title, bpm, duration_s, beats_per_cut}: cut times on the beat grid and section markers every 16 beats. Rendering stays an engine step.",
            &["media", "music-video", "beats"],
            json!({"title": "Song Video", "bpm": 120, "duration_s": 32, "beats_per_cut": 4})),
        |input| {
            let a = args(input)?;
            let bpm = a_f64(a, "bpm", 120.0).clamp(20.0, 300.0);
            let duration = a_f64(a, "duration_s", 60.0).clamp(1.0, 3600.0);
            let per_cut = a_f64(a, "beats_per_cut", 4.0).clamp(1.0, 64.0);
            let beat_s = 60.0 / bpm;
            let cut_every = beat_s * per_cut;
            let mut cuts = Vec::new();
            let mut t = cut_every;
            while t < duration && cuts.len() < 10000 {
                cuts.push(round3(t));
                t += cut_every;
            }
            Ok(json!({"result": {"kind": "music-video", "title": a_str(a, "title", "Music Video"),
                "beat_s": round3(beat_s), "cut_every_s": round3(cut_every),
                "cut_times_s": cuts, "cut_count": cuts.len(),
                "total_s": round3(duration), "rendered": false,
                "engine_step": "Rendering stays an engine step."}}))
        }));

    v.push(skill(
        converted("media.interview", "Interview plan", CONTENT,
            "Native: interview plan from args {title, guest, questions[], minutes_per_question}: question sections with follow-up slots. Recording/rendering stays an engine step.",
            &["media", "interview", "questions"],
            json!({"title": "Founder Interview", "guest": "Sara", "minutes_per_question": 4,
                "questions": ["How did you start?", "What was hardest?", "What next?"]})),
        |input| {
            let a = args(input)?;
            let questions = items(a, &["questions", "points"])?;
            let per = a_f64(a, "minutes_per_question", 4.0).clamp(0.5, 60.0);
            let total = per * questions.len() as f64 * 60.0;
            Ok(plan("interview", a_str(a, "title", "Interview"),
                sections(&titles(&questions), &[], total), total,
                json!({"guest": a_str(a, "guest", ""), "question_count": questions.len(),
                       "follow_up_slots": questions.len()})))
        }));

    v.push(skill(
        converted("media.travel-vlog", "Travel vlog plan", CONTENT,
            "Native: travel vlog plan from args {title, days [{title, highlights[]}]}: day sections with highlight lists. Filming/rendering stays an engine step.",
            &["media", "travel", "vlog"],
            json!({"title": "Herat Trip", "days": [
                {"title": "Arrival", "highlights": ["Old town", "Citadel"]},
                {"title": "Markets", "highlights": ["Bazaar", "Tea house"]}],
                "target_seconds": 720})),
        |input| {
            let a = args(input)?;
            let days = items(a, &["days", "items"])?;
            let target = a_f64(a, "target_seconds", 600.0);
            let weights: Vec<f64> = days.iter().map(|d| {
                d.get("highlights").and_then(Value::as_array).map(|h| h.len() as f64).unwrap_or(1.0).max(1.0)
            }).collect();
            let highlights: Vec<Value> = days.iter().map(|d| json!({
                "day": item_title(d, "Day"),
                "highlights": d.get("highlights").and_then(Value::as_array).map(|h| titles(h)).unwrap_or_default()
            })).collect();
            Ok(plan("travel-vlog", a_str(a, "title", "Travel Vlog"),
                sections(&titles(&days), &weights, target), target,
                json!({"days": highlights})))
        }));

    v.push(skill(
        converted("media.presentation", "Presentation timing plan", CONTENT,
            "Native: presentation plan from args {title, slides [{title, words}], words_per_minute}: per-slide speaking time and total. Rendering stays an engine step.",
            &["media", "presentation", "slides"],
            json!({"title": "Quarterly Report", "words_per_minute": 130, "slides": [
                {"title": "Sales", "words": 130}, {"title": "Costs", "words": 65},
                {"title": "Plan", "words": 195}]})),
        |input| {
            let a = args(input)?;
            let slides = items(a, &["slides", "items"])?;
            let wpm = a_f64(a, "words_per_minute", 130.0).clamp(40.0, 300.0);
            let weights: Vec<f64> = slides.iter()
                .map(|s| (obj_f64(s, "words", 100.0).max(1.0) / wpm * 60.0).max(5.0)).collect();
            let total: f64 = weights.iter().sum();
            Ok(plan("presentation", a_str(a, "title", "Presentation"),
                sections(&titles(&slides), &weights, total), total,
                json!({"slide_count": slides.len(), "words_per_minute": wpm})))
        }));

    v.push(skill(
        converted("media.kids-story", "Kids story plan", CONTENT,
            "Native: kids story plan from args {title, scenes [{title, text}], words_per_minute}: narration timing per scene from word counts. Illustration/voice/rendering stay engine steps.",
            &["media", "kids", "story"],
            json!({"title": "The Brave Kite", "words_per_minute": 90, "scenes": [
                {"title": "Morning", "text": "The little kite woke up early and saw the blue sky"},
                {"title": "Flight", "text": "It flew over the river and waved at the birds below"}]})),
        |input| {
            let a = args(input)?;
            let scenes = items(a, &["scenes", "items"])?;
            let wpm = a_f64(a, "words_per_minute", 90.0).clamp(30.0, 200.0);
            let weights: Vec<f64> = scenes.iter().map(|s| {
                let words = obj_str(s, "text", "").split_whitespace().count() as f64;
                (words.max(1.0) / wpm * 60.0).max(3.0)
            }).collect();
            let total: f64 = weights.iter().sum();
            Ok(plan("kids-story", a_str(a, "title", "Story"),
                sections(&titles(&scenes), &weights, total), total,
                json!({"scene_count": scenes.len()})))
        }));

    v.push(skill(
        converted("media.ad-product", "Product ad cutdown plan", CONTENT,
            "Native: product ad plan from args {product, claims[], price}: 6/15/30-second cutdown structures with claim order and price reveal timing. Filming/rendering stays an engine step.",
            &["media", "ad", "product"],
            json!({"product": "Solar Lamp", "claims": ["Charges in daylight", "Lasts all night", "Water resistant"], "price": "499 AFN"})),
        |input| {
            let a = args(input)?;
            let claims = items(a, &["claims", "points"])?;
            let names = titles(&claims);
            let cutdowns: Vec<Value> = [6.0, 15.0, 30.0].iter().map(|dur| {
                let used = if *dur <= 6.0 { 1 } else if *dur <= 15.0 { 2.min(names.len()) } else { names.len() };
                json!({"duration_s": dur, "claims_used": names[..used].to_vec(),
                       "price_reveal_at_s": round3(dur * 0.75)})
            }).collect();
            Ok(plan("product-ad", a_str(a, "product", "Product"),
                sections(&names, &[], 30.0), 30.0,
                json!({"cutdowns": cutdowns, "price": a_str(a, "price", "")})))
        }));

    v.push(skill(
        converted("media.documentary", "Documentary act plan", CONTENT,
            "Native: three-act documentary plan from args {title, topics[], target_seconds}: act allocation (25/50/25) with topics distributed across acts. Filming/rendering stays an engine step.",
            &["media", "documentary", "acts"],
            json!({"title": "River People", "topics": ["The river", "Fishing life", "Drought", "New wells", "Hope"], "target_seconds": 1800})),
        |input| {
            let a = args(input)?;
            let topics = items(a, &["topics", "points"])?;
            let target = a_f64(a, "target_seconds", 1800.0);
            let names = titles(&topics);
            let n = names.len();
            let act_of = |i: usize| -> u8 {
                let frac = (i as f64 + 0.5) / n as f64;
                if frac < 0.25 { 1 } else if frac < 0.75 { 2 } else { 3 }
            };
            let acts: Vec<Value> = names.iter().enumerate()
                .map(|(i, name)| json!({"topic": name, "act": act_of(i)})).collect();
            Ok(plan("documentary", a_str(a, "title", "Documentary"),
                sections(&["Act 1: Setup".to_string(), "Act 2: Conflict".to_string(),
                           "Act 3: Resolution".to_string()], &[25.0, 50.0, 25.0], target), target,
                json!({"topic_acts": acts})))
        }));

    v.push(skill(
        converted("media.language", "Language lesson drill plan", CONTENT,
            "Native: vocabulary drill schedule from args {title, words [{word, meaning}]}: spaced review intervals (1/3/7/16 days) and drill sections. Voice/rendering stay engine steps.",
            &["media", "language", "vocabulary"],
            json!({"title": "Dari Words 1", "words": [
                {"word": "ketab", "meaning": "book"}, {"word": "ab", "meaning": "water"},
                {"word": "nan", "meaning": "bread"}]})),
        |input| {
            let a = args(input)?;
            let words = items(a, &["words", "items"])?;
            let drills: Vec<Value> = words.iter().map(|w| json!({
                "word": obj_str(w, "word", &item_title(w, "word")),
                "meaning": obj_str(w, "meaning", ""),
                "review_after_days": [1, 3, 7, 16]})).collect();
            let names: Vec<String> = words.iter()
                .map(|w| obj_str(w, "word", "word").to_string()).collect();
            Ok(plan("language-lesson", a_str(a, "title", "Language Lesson"),
                sections(&names, &[], words.len() as f64 * 30.0), words.len() as f64 * 30.0,
                json!({"drills": drills, "word_count": words.len()})))
        }));

    v.push(skill(
        converted("media.shop-live", "Shop live-sale rundown", CONTENT,
            "Native: live-sale rundown from args {title, products [{name, price, stock}], minutes_per_product}: product order (low stock first for urgency), price callouts. Streaming/selling stay engine steps; nothing is sold here.",
            &["media", "shop", "live"],
            json!({"title": "Friday Sale", "minutes_per_product": 5, "products": [
                {"name": "Lamp", "price": 499, "stock": 20},
                {"name": "Kettle", "price": 899, "stock": 3},
                {"name": "Blanket", "price": 650, "stock": 12}]})),
        |input| {
            let a = args(input)?;
            let mut products = items(a, &["products", "items"])?;
            products.sort_by(|x, y| obj_f64(x, "stock", 999.0)
                .partial_cmp(&obj_f64(y, "stock", 999.0)).unwrap_or(std::cmp::Ordering::Equal));
            let per = a_f64(a, "minutes_per_product", 5.0).clamp(0.5, 60.0);
            let total = per * products.len() as f64 * 60.0;
            let callouts: Vec<Value> = products.iter().map(|p| json!({
                "name": item_title(p, "Product"), "price": obj_f64(p, "price", 0.0),
                "stock": obj_f64(p, "stock", 0.0)})).collect();
            let revenue_if_sold_out: f64 = products.iter()
                .map(|p| obj_f64(p, "price", 0.0) * obj_f64(p, "stock", 0.0)).sum();
            Ok(plan("shop-live", a_str(a, "title", "Live Sale"),
                sections(&titles(&products), &[], total), total,
                json!({"products": callouts, "sold": false,
                       "revenue_if_sold_out": round3(revenue_if_sold_out)})))
        }));

    v.push(skill(
        converted("media.sermon", "Sermon outline plan", CONTENT,
            "Native: sermon/talk outline timing from args {title, points[], target_seconds}: opening, point sections and closing allocation. Recording/rendering stays an engine step.",
            &["media", "sermon", "outline"],
            json!({"title": "Patience", "points": ["What patience is", "Examples", "Daily practice"], "target_seconds": 1500})),
        |input| {
            let a = args(input)?;
            let points = items(a, &["points", "items"])?;
            let target = a_f64(a, "target_seconds", 1200.0);
            let mut names = vec!["Opening".to_string()];
            names.extend(titles(&points));
            names.push("Closing".to_string());
            let mut weights = vec![10.0];
            weights.extend(points.iter().map(|_| 80.0 / points.len() as f64));
            weights.push(10.0);
            Ok(plan("sermon-outline", a_str(a, "title", "Talk"),
                sections(&names, &weights, target), target,
                json!({"point_count": points.len()})))
        }));

    v.push(skill(
        converted("media.code-tutorial", "Code tutorial plan", CONTENT,
            "Native: code tutorial plan from args {title, steps [{title, lines}], target_seconds}: chapters weighted by code size with checkpoint markers. Screen recording/rendering stays an engine step.",
            &["media", "code", "tutorial"],
            json!({"title": "Rust Basics", "target_seconds": 900, "steps": [
                {"title": "Hello world", "lines": 5}, {"title": "Variables", "lines": 20},
                {"title": "Functions", "lines": 35}]})),
        |input| {
            let a = args(input)?;
            let steps = items(a, &["steps", "items"])?;
            let target = a_f64(a, "target_seconds", 600.0);
            let weights: Vec<f64> = steps.iter()
                .map(|s| obj_f64(s, "lines", 10.0).max(1.0)).collect();
            let total_lines: f64 = weights.iter().sum();
            Ok(plan("code-tutorial", a_str(a, "title", "Code Tutorial"),
                sections(&titles(&steps), &weights, target), target,
                json!({"total_lines": total_lines, "checkpoints": steps.len()})))
        }));

    v.push(skill(
        converted("media.finance", "Finance explainer plan", CONTENT,
            "Native: finance explainer plan from args {title, principal, annual_rate_percent, years, topics[]}: compound-growth scenario table and topic sections. This is arithmetic on supplied numbers, not financial advice; rendering stays an engine step.",
            &["media", "finance", "explainer"],
            json!({"title": "Saving Basics", "principal": 10000, "annual_rate_percent": 5,
                "years": 3, "topics": ["Why save", "Compound growth", "Risks"],
                "target_seconds": 600})),
        |input| {
            let a = args(input)?;
            let topics = items(a, &["topics", "points"])?;
            let principal = a_f64(a, "principal", 0.0);
            let rate = a_f64(a, "annual_rate_percent", 0.0) / 100.0;
            let years = a_f64(a, "years", 1.0).clamp(0.0, 100.0) as u32;
            let table: Vec<Value> = (0..=years).map(|y| json!({
                "year": y, "value": round3(principal * (1.0 + rate).powi(y as i32))})).collect();
            let target = a_f64(a, "target_seconds", 600.0);
            Ok(plan("finance-explainer", a_str(a, "title", "Finance"),
                sections(&titles(&topics), &[], target), target,
                json!({"scenario_table": table,
                       "note": "Arithmetic on supplied numbers, not financial advice."})))
        }));

    v.push(skill(
        converted("media.health", "Health routine plan", CONTENT,
            "Native: daily-routine video plan from args {title, habits [{name, minutes}]}: timed habit sections and total. This is a schedule of supplied habits, not medical advice; filming/rendering stays an engine step.",
            &["media", "health", "routine"],
            json!({"title": "Healthy Morning", "habits": [
                {"name": "Walk", "minutes": 20}, {"name": "Stretch", "minutes": 10},
                {"name": "Breakfast", "minutes": 15}]})),
        |input| {
            let a = args(input)?;
            let habits = items(a, &["habits", "items"])?;
            let weights: Vec<f64> = habits.iter()
                .map(|h| obj_f64(h, "minutes", 10.0).max(1.0)).collect();
            let total_min: f64 = weights.iter().sum();
            Ok(plan("health-routine", a_str(a, "title", "Routine"),
                sections(&titles(&habits), &weights, total_min * 60.0), total_min * 60.0,
                json!({"total_minutes": round3(total_min),
                       "note": "Schedule of supplied habits, not medical advice."})))
        }));

    v.push(skill(
        converted("media.event-promo", "Event promo countdown plan", CONTENT,
            "Native: event promo plan from args {title, event_date, days_until, highlights[]}: countdown post milestones (30/14/7/3/1/0 days) that are still ahead, plus highlight sections. Publishing/rendering stay engine steps.",
            &["media", "event", "promo"],
            json!({"title": "Book Fair", "event_date": "2027-01-15", "days_until": 20,
                "highlights": ["Local authors", "Kids corner"], "target_seconds": 45})),
        |input| {
            let a = args(input)?;
            let highlights = items(a, &["highlights", "points"])?;
            let days_until = a_f64(a, "days_until", 0.0).max(0.0);
            let milestones: Vec<Value> = [30.0, 14.0, 7.0, 3.0, 1.0, 0.0].iter()
                .filter(|d| **d <= days_until)
                .map(|d| json!({"days_before": d,
                    "label": if *d == 0.0 { "Event day".to_string() }
                             else { format!("{d:.0} days to go") }}))
                .collect();
            let target = a_f64(a, "target_seconds", 45.0);
            Ok(plan("event-promo", a_str(a, "title", "Event"),
                sections(&titles(&highlights), &[], target), target,
                json!({"event_date": a_str(a, "event_date", ""),
                       "countdown_milestones": milestones})))
        }));

    v.push(skill(
        converted("media.music-practice", "Music practice plan", CONTENT,
            "Native: practice plan from args {title, exercises [{name, minutes}], start_bpm, target_bpm}: metronome ramp across sessions and timed exercises. Recording/rendering stays an engine step.",
            &["media", "music", "practice"],
            json!({"title": "Piano Practice", "start_bpm": 60, "target_bpm": 100,
                "exercises": [{"name": "Scales", "minutes": 10},
                              {"name": "Piece", "minutes": 20}]})),
        |input| {
            let a = args(input)?;
            let exercises = items(a, &["exercises", "items"])?;
            let start = a_f64(a, "start_bpm", 60.0).clamp(20.0, 300.0);
            let target_bpm = a_f64(a, "target_bpm", start).clamp(20.0, 300.0);
            let ramp: Vec<Value> = (0..5).map(|i| json!({
                "session": i + 1,
                "bpm": round3(start + (target_bpm - start) * i as f64 / 4.0)})).collect();
            let weights: Vec<f64> = exercises.iter()
                .map(|e| obj_f64(e, "minutes", 10.0).max(1.0)).collect();
            let total_min: f64 = weights.iter().sum();
            Ok(plan("music-practice", a_str(a, "title", "Practice"),
                sections(&titles(&exercises), &weights, total_min * 60.0), total_min * 60.0,
                json!({"metronome_ramp": ramp})))
        }));

    v.extend(converted_effects_wave15());
    v
}

// -- effects / editing / media-management conversions ----------------------

fn converted_effects_wave15() -> Vec<Arc<dyn Skill>> {
    let mut v: Vec<Arc<dyn Skill>> = Vec::new();

    v.push(skill(
        converted("media.color-audio", "Color and audio finish plan", EFFECTS,
            "Native: combined finish plan from args {brightness, contrast, saturation, measured_lufs, target_lufs, true_peak_db}: eq filter plus loudness gain capped by true-peak headroom. Applying it to pixels/audio stays an engine step.",
            &["media", "color", "audio", "loudness"],
            json!({"brightness": 0.05, "contrast": 1.1, "saturation": 1.2,
                "measured_lufs": -23, "target_lufs": -14, "true_peak_db": -6})),
        |input| {
            let a = args(input)?;
            let gain_wanted = a_f64(a, "target_lufs", -14.0) - a_f64(a, "measured_lufs", -23.0);
            let headroom = -1.0 - a_f64(a, "true_peak_db", -3.0);
            let gain = gain_wanted.min(headroom.max(0.0));
            Ok(json!({"result": {"kind": "color-audio",
                "video_filter": format!("eq=brightness={:.3}:contrast={:.3}:saturation={:.3}",
                    a_f64(a, "brightness", 0.0).clamp(-1.0, 1.0),
                    a_f64(a, "contrast", 1.0).clamp(0.0, 3.0),
                    a_f64(a, "saturation", 1.0).clamp(0.0, 3.0)),
                "audio_gain_db": round3(gain),
                "gain_limited_by_peak": gain < gain_wanted,
                "rendered": false}}))
        }));

    v.push(skill(
        converted("media.vfx", "VFX stack plan", EFFECTS,
            "Native: VFX stack from args {effects [{name, strength}]} mapped to an ffmpeg filter chain with a relative render-cost estimate. Rendering pixels stays an engine step.",
            &["media", "vfx", "filter"],
            json!({"effects": [{"name": "blur", "strength": 0.5},
                               {"name": "vignette", "strength": 0.8},
                               {"name": "grain", "strength": 0.3}]})),
        |input| {
            let a = args(input)?;
            let effects = items(a, &["effects", "items"])?;
            let mut filters = Vec::new();
            let mut cost = 0.0;
            for e in &effects {
                let s = obj_f64(e, "strength", 0.5).clamp(0.0, 1.0);
                let (filter, c) = match obj_str(e, "name", "") {
                    "blur" => (format!("gblur=sigma={:.1}", s * 20.0), 3.0),
                    "sharpen" => (format!("unsharp=5:5:{:.2}", s * 2.0), 2.0),
                    "vignette" => (format!("vignette=angle={:.3}", 0.3 + s * 0.9), 1.0),
                    "grain" => (format!("noise=alls={:.0}:allf=t", s * 60.0), 1.5),
                    "glow" => (format!("gblur=sigma={:.1},blend=all_mode=screen:all_opacity={s:.2}", 5.0 + s * 15.0), 4.0),
                    other => return Err(SkillError::invalid_input(format!(
                        "unknown vfx effect '{other}' (blur, sharpen, vignette, grain, glow)"))),
                };
                cost += c * (0.5 + s);
                filters.push(filter);
            }
            Ok(json!({"result": {"kind": "vfx", "filter_graph": filters.join(","),
                "effect_count": effects.len(), "relative_render_cost": round3(cost),
                "rendered": false}}))
        }));

    v.push(skill(
        converted("media.photo", "Photo edit plan", EFFECTS,
            "Native: photo edit plan from args {width, height, target_aspect_w, target_aspect_h, exposure_ev, straighten_deg}: centre-crop rect for the target aspect and an eq/rotate filter. Pixel editing stays an engine step.",
            &["media", "photo", "crop"],
            json!({"width": 4000, "height": 3000, "target_aspect_w": 16,
                "target_aspect_h": 9, "exposure_ev": 0.5, "straighten_deg": 1.5})),
        |input| {
            let a = args(input)?;
            let (w, h) = (a_f64(a, "width", 0.0), a_f64(a, "height", 0.0));
            if w < 1.0 || h < 1.0 {
                return Err(SkillError::invalid_input("args.width/height must be positive"));
            }
            let aspect = a_f64(a, "target_aspect_w", 16.0).max(1.0)
                / a_f64(a, "target_aspect_h", 9.0).max(1.0);
            let (crop_w, crop_h) = if w / h > aspect { (h * aspect, h) } else { (w, w / aspect) };
            Ok(json!({"result": {"kind": "photo",
                "crop": {"x": round3((w - crop_w) / 2.0), "y": round3((h - crop_h) / 2.0),
                         "width": round3(crop_w), "height": round3(crop_h)},
                "filter_graph": format!("crop={crop_w:.0}:{crop_h:.0}:{:.0}:{:.0},eq=brightness={:.3},rotate={:.4}",
                    (w - crop_w) / 2.0, (h - crop_h) / 2.0,
                    (a_f64(a, "exposure_ev", 0.0) * 0.12).clamp(-1.0, 1.0),
                    a_f64(a, "straighten_deg", 0.0).to_radians()),
                "rendered": false}}))
        }));

    v.push(skill(
        converted("media.restore", "Restoration filter plan", EFFECTS,
            "Native: restoration plan from args defect scores 0..1 {noise, blur, scratches, faded}: denoise/sharpen/eq filter strengths scaled by each score. Pixel restoration stays an engine step.",
            &["media", "restore", "filter"],
            json!({"noise": 0.7, "blur": 0.4, "scratches": 0.2, "faded": 0.6})),
        |input| {
            let a = args(input)?;
            let score = |f: &str| a_f64(a, f, 0.0).clamp(0.0, 1.0);
            let mut filters = Vec::new();
            if score("noise") > 0.05 {
                filters.push(format!("hqdn3d={:.1}:{:.1}:{:.1}:{:.1}",
                    score("noise") * 8.0, score("noise") * 6.0,
                    score("noise") * 12.0, score("noise") * 9.0));
            }
            if score("scratches") > 0.05 {
                filters.push(format!("removegrain=m0={:.0}", 1.0 + score("scratches") * 20.0));
            }
            if score("blur") > 0.05 {
                filters.push(format!("unsharp=5:5:{:.2}", score("blur") * 1.8));
            }
            if score("faded") > 0.05 {
                filters.push(format!("eq=contrast={:.3}:saturation={:.3}",
                    1.0 + score("faded") * 0.4, 1.0 + score("faded") * 0.5));
            }
            if filters.is_empty() {
                filters.push("null".to_string());
            }
            Ok(json!({"result": {"kind": "restore", "filter_graph": filters.join(","),
                "defects": {"noise": score("noise"), "blur": score("blur"),
                            "scratches": score("scratches"), "faded": score("faded")},
                "rendered": false}}))
        }));

    v.push(skill(
        converted("media.video360", "360 video viewport plan", EFFECTS,
            "Native: 360 viewport plan from args {yaw_deg, pitch_deg, fov_deg, out_width, out_height}: normalized angles and a v360 filter string. Rendering stays an engine step.",
            &["media", "video360", "v360"],
            json!({"yaw_deg": 370, "pitch_deg": 10, "fov_deg": 90,
                "out_width": 1920, "out_height": 1080})),
        |input| {
            let a = args(input)?;
            let yaw = ((a_f64(a, "yaw_deg", 0.0) + 180.0).rem_euclid(360.0)) - 180.0;
            let pitch = a_f64(a, "pitch_deg", 0.0).clamp(-90.0, 90.0);
            let fov = a_f64(a, "fov_deg", 90.0).clamp(20.0, 170.0);
            let (w, h) = (a_f64(a, "out_width", 1920.0).clamp(16.0, 16384.0) as i64,
                          a_f64(a, "out_height", 1080.0).clamp(16.0, 16384.0) as i64);
            Ok(json!({"result": {"kind": "video360", "yaw_deg": round3(yaw),
                "pitch_deg": round3(pitch), "fov_deg": round3(fov),
                "filter_graph": format!(
                    "v360=input=equirect:output=flat:yaw={yaw:.1}:pitch={pitch:.1}:h_fov={fov:.1}:w={w}:h={h}"),
                "rendered": false}}))
        }));

    v.push(skill(
        converted("media.tracker", "Track smoothing and interpolation", EFFECTS,
            "Native: smooth and resample caller-supplied args.points [{t,x,y}] with a moving average (args.window) onto a regular args.step_s grid, with per-point velocity. Pixel tracking stays an engine step; this works on supplied points only.",
            &["media", "tracker", "points"],
            json!({"window": 3, "step_s": 1, "points": [
                {"t": 0, "x": 100, "y": 200}, {"t": 1, "x": 130, "y": 205},
                {"t": 2, "x": 155, "y": 215}, {"t": 3, "x": 190, "y": 220}]})),
        |input| {
            let a = args(input)?;
            let points = items(a, &["points", "items"])?;
            let mut pts: Vec<(f64, f64, f64)> = points.iter()
                .map(|p| (obj_f64(p, "t", 0.0), obj_f64(p, "x", 0.0), obj_f64(p, "y", 0.0)))
                .collect();
            pts.sort_by(|x, y| x.0.partial_cmp(&y.0).unwrap_or(std::cmp::Ordering::Equal));
            if pts.len() < 2 {
                return Err(SkillError::invalid_input("args.points needs at least 2 points"));
            }
            let window = (a_f64(a, "window", 3.0) as usize).clamp(1, 21);
            let half = window / 2;
            let smoothed: Vec<(f64, f64, f64)> = pts.iter().enumerate().map(|(i, p)| {
                let lo = i.saturating_sub(half);
                let hi = (i + half + 1).min(pts.len());
                let n = (hi - lo) as f64;
                (p.0,
                 pts[lo..hi].iter().map(|q| q.1).sum::<f64>() / n,
                 pts[lo..hi].iter().map(|q| q.2).sum::<f64>() / n)
            }).collect();
            let step = a_f64(a, "step_s", 1.0).clamp(0.01, 3600.0);
            let (t0, t1) = (smoothed[0].0, smoothed[smoothed.len() - 1].0);
            let mut out = Vec::new();
            let mut t = t0;
            while t <= t1 + 1e-9 && out.len() < 10000 {
                let seg = smoothed.windows(2).find(|w| t >= w[0].0 && t <= w[1].0);
                let (x, y) = match seg {
                    Some(w) if w[1].0 > w[0].0 => {
                        let f = (t - w[0].0) / (w[1].0 - w[0].0);
                        (w[0].1 + f * (w[1].1 - w[0].1), w[0].2 + f * (w[1].2 - w[0].2))
                    }
                    _ => (smoothed[smoothed.len() - 1].1, smoothed[smoothed.len() - 1].2),
                };
                out.push((t, x, y));
                t += step;
            }
            let track: Vec<Value> = out.iter().enumerate().map(|(i, p)| {
                let vel = if i == 0 { 0.0 } else {
                    let q = out[i - 1];
                    ((p.1 - q.1).powi(2) + (p.2 - q.2).powi(2)).sqrt() / step
                };
                json!({"t": round3(p.0), "x": round3(p.1), "y": round3(p.2),
                       "velocity_px_s": round3(vel)})
            }).collect();
            Ok(json!({"result": {"kind": "tracker", "track": track,
                "point_count": track.len(), "rendered": false}}))
        }));

    v.push(skill(
        converted("media.green-screen", "Green-screen key plan", EFFECTS,
            "Native: chroma-key plan from args {key_color hex, similarity, blend, spill}: chromakey filter plus a despill strength. Compositing pixels stays an engine step.",
            &["media", "green-screen", "chromakey"],
            json!({"key_color": "#00b140", "similarity": 0.12, "blend": 0.05, "spill": 0.6})),
        |input| {
            let a = args(input)?;
            let color = a_str(a, "key_color", "#00ff00").trim_start_matches('#');
            if color.len() != 6 || !color.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err(SkillError::invalid_input("args.key_color must be #rrggbb"));
            }
            let similarity = a_f64(a, "similarity", 0.1).clamp(0.01, 1.0);
            let blend = a_f64(a, "blend", 0.0).clamp(0.0, 1.0);
            Ok(json!({"result": {"kind": "green-screen",
                "filter_graph": format!("chromakey=0x{color}:{similarity:.3}:{blend:.3}"),
                "despill_strength": round3(a_f64(a, "spill", 0.5).clamp(0.0, 1.0)),
                "rendered": false}}))
        }));

    v.push(skill(
        converted("media.hdr", "HDR tone-map plan", EFFECTS,
            "Native: HDR-to-SDR tone-map plan from args {peak_nits, target_nits, algorithm}: zscale/tonemap filter with the computed exposure ratio. Rendering stays an engine step.",
            &["media", "hdr", "tonemap"],
            json!({"peak_nits": 1000, "target_nits": 100, "algorithm": "hable"})),
        |input| {
            let a = args(input)?;
            let peak = a_f64(a, "peak_nits", 1000.0).clamp(100.0, 10000.0);
            let target = a_f64(a, "target_nits", 100.0).clamp(50.0, 1000.0);
            let algo = a_str(a, "algorithm", "hable");
            if !["hable", "reinhard", "mobius", "clip"].contains(&algo) {
                return Err(SkillError::invalid_input(
                    "args.algorithm must be hable, reinhard, mobius or clip"));
            }
            Ok(json!({"result": {"kind": "hdr", "peak_nits": peak, "target_nits": target,
                "exposure_ratio": round3(target / peak),
                "filter_graph": format!(
                    "zscale=t=linear:npl={peak:.0},format=gbrpf32le,zscale=p=bt709,tonemap={algo}:desat=0,zscale=t=bt709:m=bt709:r=tv,format=yuv420p"),
                "rendered": false}}))
        }));

    v.push(skill(
        converted("media.object-remove", "Object removal mask plan", EFFECTS,
            "Native: removal mask plan from args {width, height, rects [{x,y,w,h}], expand_px}: clamped expanded rects, coverage percent and delogo filters. Inpainting pixels stays an engine step.",
            &["media", "object-remove", "mask"],
            json!({"width": 1920, "height": 1080, "expand_px": 8, "rects": [
                {"x": 1500, "y": 60, "w": 300, "h": 90},
                {"x": 40, "y": 950, "w": 220, "h": 80}]})),
        |input| {
            let a = args(input)?;
            let (w, h) = (a_f64(a, "width", 0.0), a_f64(a, "height", 0.0));
            if w < 1.0 || h < 1.0 {
                return Err(SkillError::invalid_input("args.width/height must be positive"));
            }
            let rects = items(a, &["rects", "items"])?;
            let expand = a_f64(a, "expand_px", 0.0).clamp(0.0, 200.0);
            let mut filters = Vec::new();
            let mut area = 0.0;
            let mut out = Vec::new();
            for r in &rects {
                let x = (obj_f64(r, "x", 0.0) - expand).clamp(0.0, w - 1.0);
                let y = (obj_f64(r, "y", 0.0) - expand).clamp(0.0, h - 1.0);
                let rw = (obj_f64(r, "w", 0.0) + 2.0 * expand).clamp(1.0, w - x);
                let rh = (obj_f64(r, "h", 0.0) + 2.0 * expand).clamp(1.0, h - y);
                area += rw * rh;
                filters.push(format!("delogo=x={x:.0}:y={y:.0}:w={rw:.0}:h={rh:.0}"));
                out.push(json!({"x": round3(x), "y": round3(y),
                                "w": round3(rw), "h": round3(rh)}));
            }
            Ok(json!({"result": {"kind": "object-remove", "rects": out,
                "coverage_percent": round3(area / (w * h) * 100.0),
                "filter_graph": filters.join(","), "rendered": false}}))
        }));

    v.push(skill(
        converted("media.uncut-edit", "Uncut keep-interval plan", "media/editing-pipeline",
            "Native: keep-interval plan from args {duration_s, silences [{start_s,end_s}], padding_s}: merged silences removed, kept segments and removed total. Cutting/rendering stays an engine step.",
            &["media", "uncut", "silence"],
            json!({"duration_s": 120, "padding_s": 0.25, "silences": [
                {"start_s": 10, "end_s": 14}, {"start_s": 13, "end_s": 18},
                {"start_s": 60, "end_s": 63}]})),
        |input| {
            let a = args(input)?;
            let duration = a_f64(a, "duration_s", 0.0);
            if duration <= 0.0 {
                return Err(SkillError::invalid_input("args.duration_s must be positive"));
            }
            let padding = a_f64(a, "padding_s", 0.0).clamp(0.0, 5.0);
            let mut silences: Vec<(f64, f64)> = a_arr(a, "silences")?.iter()
                .filter_map(|s| {
                    let (start, end) = (obj_f64(s, "start_s", -1.0), obj_f64(s, "end_s", -1.0));
                    (end > start).then(|| ((start + padding).clamp(0.0, duration),
                                           (end - padding).clamp(0.0, duration)))
                })
                .filter(|(s, e)| e > s)
                .collect();
            silences.sort_by(|x, y| x.0.partial_cmp(&y.0).unwrap_or(std::cmp::Ordering::Equal));
            let mut merged: Vec<(f64, f64)> = Vec::new();
            for (s, e) in silences {
                match merged.last_mut() {
                    Some(last) if s <= last.1 => last.1 = last.1.max(e),
                    _ => merged.push((s, e)),
                }
            }
            let mut keep = Vec::new();
            let mut cursor = 0.0;
            for (s, e) in &merged {
                if *s > cursor {
                    keep.push(json!({"start_s": round3(cursor), "end_s": round3(*s),
                                     "duration_s": round3(s - cursor)}));
                }
                cursor = cursor.max(*e);
            }
            if cursor < duration {
                keep.push(json!({"start_s": round3(cursor), "end_s": round3(duration),
                                 "duration_s": round3(duration - cursor)}));
            }
            let kept: f64 = keep.iter().map(|k| obj_f64(k, "duration_s", 0.0)).sum();
            Ok(json!({"result": {"kind": "uncut-edit", "keep": keep,
                "kept_s": round3(kept), "removed_s": round3(duration - kept),
                "rendered": false}}))
        }));

    v.push(skill(
        converted("media.docscan", "Document scan geometry", "media/media-management",
            "Native: document geometry from args.corners [{x,y} x4 in any order]: ordered corners, output size from edge lengths, aspect and straightening angle. Warping pixels stays an engine step.",
            &["media", "docscan", "geometry"],
            json!({"corners": [{"x": 110, "y": 90}, {"x": 890, "y": 70},
                               {"x": 920, "y": 640}, {"x": 90, "y": 660}]})),
        |input| {
            let a = args(input)?;
            let corners = a_arr(a, "corners")?;
            if corners.len() != 4 {
                return Err(SkillError::invalid_input("args.corners needs exactly 4 points"));
            }
            let pts: Vec<(f64, f64)> = corners.iter()
                .map(|c| (obj_f64(c, "x", 0.0), obj_f64(c, "y", 0.0))).collect();
            // Order: top-left (min x+y), bottom-right (max x+y),
            // top-right (max x-y), bottom-left (min x-y).
            let pick = |key: &dyn Fn(&(f64, f64)) -> f64, want_max: bool| -> (f64, f64) {
                pts.iter().copied().reduce(|best, p| {
                    if (key(&p) > key(&best)) == want_max { p } else { best }
                }).unwrap()
            };
            let tl = pick(&|p| p.0 + p.1, false);
            let br = pick(&|p| p.0 + p.1, true);
            let tr = pick(&|p| p.0 - p.1, true);
            let bl = pick(&|p| p.0 - p.1, false);
            let dist = |p: (f64, f64), q: (f64, f64)| ((p.0 - q.0).powi(2) + (p.1 - q.1).powi(2)).sqrt();
            let out_w = dist(tl, tr).max(dist(bl, br));
            let out_h = dist(tl, bl).max(dist(tr, br));
            let angle = (tr.1 - tl.1).atan2(tr.0 - tl.0).to_degrees();
            let corner_json = |p: (f64, f64)| json!({"x": round3(p.0), "y": round3(p.1)});
            Ok(json!({"result": {"kind": "docscan",
                "ordered_corners": [corner_json(tl), corner_json(tr),
                                    corner_json(br), corner_json(bl)],
                "output_width": round3(out_w), "output_height": round3(out_h),
                "aspect": round3(out_w / out_h.max(1.0)),
                "straighten_deg": round3(angle), "rendered": false}}))
        }));

    v.push(skill(
        converted("media.live-stream", "Live stream ladder and rundown", CONTENT,
            "Native: stream plan from args {title, upload_mbps, segments[], target_seconds}: bitrate ladder that fits the uplink with headroom, plus a timed rundown. Streaming itself stays an engine step; nothing is broadcast here.",
            &["media", "live-stream", "bitrate"],
            json!({"title": "Weekly Live", "upload_mbps": 12,
                "segments": ["Intro", "Demo", "Questions"], "target_seconds": 3600})),
        |input| {
            let a = args(input)?;
            let segments = items(a, &["segments", "points"])?;
            let upload = a_f64(a, "upload_mbps", 0.0);
            if upload <= 0.0 {
                return Err(SkillError::invalid_input("args.upload_mbps must be positive"));
            }
            let budget = upload * 0.75;
            let ladder: Vec<Value> = [(1080, 6.0), (720, 3.0), (480, 1.5), (360, 0.8)]
                .iter()
                .filter(|(_, mbps)| *mbps <= budget)
                .map(|(height, mbps)| json!({"height": height, "video_mbps": mbps,
                    "audio_kbps": 128}))
                .collect();
            if ladder.is_empty() {
                return Err(SkillError::invalid_input(
                    "upload too slow for even a 360p ladder rung with headroom"));
            }
            let target = a_f64(a, "target_seconds", 3600.0);
            Ok(plan("live-stream", a_str(a, "title", "Live Stream"),
                sections(&titles(&segments), &[], target), target,
                json!({"bitrate_ladder": ladder, "uplink_budget_mbps": round3(budget),
                       "broadcast": false})))
        }));

    // -- telegram / orchestration over supplied records --------------------
    v.push(skill(
        converted("telegram.scam-review-list", "Scam review list (supplied records)", "telegram",
            "Native: filter and rank caller-supplied args.candidates [{id, score, reason, reviewed}] at or above args.min_score (default 0.5), unreviewed first. Reading stored Telegram state stays engine-driven; nothing is fetched or sent here.",
            &["telegram", "scam", "review"],
            json!({"min_score": 0.5, "candidates": [
                {"id": "a", "score": 0.9, "reason": "impersonation", "reviewed": false},
                {"id": "b", "score": 0.3, "reason": "spam", "reviewed": false},
                {"id": "c", "score": 0.7, "reason": "fake prize", "reviewed": true}]})),
        |input| {
            let a = args(input)?;
            let candidates = items(a, &["candidates", "items"])?;
            let min_score = a_f64(a, "min_score", 0.5).clamp(0.0, 1.0);
            let mut kept: Vec<Value> = candidates.iter()
                .filter(|c| obj_f64(c, "score", 0.0) >= min_score)
                .cloned().collect();
            kept.sort_by(|x, y| {
                let rx = x.get("reviewed").and_then(Value::as_bool).unwrap_or(false);
                let ry = y.get("reviewed").and_then(Value::as_bool).unwrap_or(false);
                rx.cmp(&ry).then(obj_f64(y, "score", 0.0)
                    .partial_cmp(&obj_f64(x, "score", 0.0))
                    .unwrap_or(std::cmp::Ordering::Equal))
            });
            Ok(json!({"result": {"candidates": kept, "count": kept.len(),
                "min_score": min_score, "fetched": false}}))
        }));

    v.push(skill(
        converted("telegram.reporting-list", "Scammer report list (supplied records)", "telegram",
            "Native: summarize caller-supplied args.reports [{id, subject, status}] with optional args.status filter and per-status counts. Reading stored reports stays engine-driven; nothing is fetched here.",
            &["telegram", "reporting", "list"],
            json!({"reports": [
                {"id": "r1", "subject": "@fake1", "status": "submitted"},
                {"id": "r2", "subject": "@fake2", "status": "draft"},
                {"id": "r3", "subject": "@fake3", "status": "submitted"}]})),
        |input| {
            let a = args(input)?;
            let reports = items(a, &["reports", "items"])?;
            let filter = a_str(a, "status", "");
            let mut by_status: BTreeMap<String, usize> = BTreeMap::new();
            for r in &reports {
                *by_status.entry(obj_str(r, "status", "unknown").to_string()).or_insert(0) += 1;
            }
            let kept: Vec<Value> = reports.iter()
                .filter(|r| filter.is_empty() || obj_str(r, "status", "") == filter)
                .cloned().collect();
            Ok(json!({"result": {"reports": kept, "count": kept.len(),
                "by_status": by_status, "fetched": false}}))
        }));

    v.push(skill(
        converted("telegram.reporting-set-status", "Scammer report status transition", "telegram",
            "Native: validate a report status transition on a caller-supplied args.report {id, status} to args.new_status (draft -> ready -> submitted -> actioned/closed, any -> closed) and return the updated record. Persisting it stays an engine step; persisted is false here.",
            &["telegram", "reporting", "status"],
            json!({"report": {"id": "r1", "subject": "@fake", "status": "ready"},
                "new_status": "submitted"})),
        |input| {
            let a = args(input)?;
            let report = a.get("report").cloned()
                .ok_or_else(|| SkillError::invalid_input("args missing object 'report'"))?;
            let from = obj_str(&report, "status", "").to_string();
            let to = a_str(a, "new_status", "");
            let allowed: &[&str] = match from.as_str() {
                "draft" => &["ready", "closed"],
                "ready" => &["submitted", "draft", "closed"],
                "submitted" => &["actioned", "closed"],
                "actioned" => &["closed"],
                "closed" => &[],
                _ => return Err(SkillError::invalid_input(format!(
                    "unknown current status '{from}'"))),
            };
            if !allowed.contains(&to) {
                return Err(SkillError::invalid_input(format!(
                    "transition {from} -> {to} is not allowed (allowed: {})",
                    allowed.join(", "))));
            }
            let mut updated = report;
            updated["status"] = json!(to);
            Ok(json!({"result": {"report": updated, "from": from, "to": to,
                "persisted": false}}))
        }));

    v.push(skill(
        converted("orchestration.memory-remember", "Memory remember (supplied records)", "orchestration",
            "Native: merge args.fact {text, tags[]} into caller-supplied args.memories, de-duplicated by normalized text, returning the updated list. Storing it stays an engine step; stored is false here.",
            &["orchestration", "memory", "remember"],
            json!({"memories": [{"text": "Shop opens at 8", "tags": ["shop"]}],
                "fact": {"text": "Supplier delivers on Mondays", "tags": ["supplier"]}})),
        |input| {
            let a = args(input)?;
            let fact = a.get("fact").cloned()
                .ok_or_else(|| SkillError::invalid_input("args missing object 'fact'"))?;
            let text = obj_str(&fact, "text", "").trim().to_string();
            if text.is_empty() {
                return Err(SkillError::invalid_input("args.fact.text must be non-empty"));
            }
            let mut memories: Vec<Value> = a.get("memories").and_then(Value::as_array)
                .cloned().unwrap_or_default();
            let norm = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
            let duplicate = memories.iter()
                .any(|m| norm(obj_str(m, "text", "")) == norm(&text));
            if !duplicate {
                memories.push(fact);
            }
            Ok(json!({"result": {"memories": memories, "count": memories.len(),
                "duplicate": duplicate, "stored": false}}))
        }));

    v.push(skill(
        converted("orchestration.memory-recall", "Memory recall (supplied records)", "orchestration",
            "Native: rank caller-supplied args.memories [{text, tags[]}] against args.query by token overlap in text and tags. Reading stored memory stays engine-driven; nothing is fetched here.",
            &["orchestration", "memory", "recall"],
            json!({"query": "supplier monday",
                "memories": [{"text": "Shop opens at 8", "tags": ["shop"]},
                             {"text": "Supplier delivers on Mondays", "tags": ["supplier"]}]})),
        |input| {
            let a = args(input)?;
            let memories = items(a, &["memories", "items"])?;
            let query = a_str(a, "query", "").to_lowercase();
            let tokens: Vec<&str> = query.split_whitespace().collect();
            if tokens.is_empty() {
                return Err(SkillError::invalid_input("args.query must be non-empty"));
            }
            let mut scored: Vec<(usize, Value)> = memories.iter().map(|m| {
                let hay = format!("{} {}", obj_str(m, "text", ""),
                    m.get("tags").and_then(Value::as_array)
                        .map(|t| titles(t).join(" ")).unwrap_or_default()).to_lowercase();
                let score = tokens.iter().filter(|t| hay.contains(**t)).count();
                (score, m.clone())
            }).filter(|(score, _)| *score > 0).collect();
            scored.sort_by(|x, y| y.0.cmp(&x.0));
            let hits: Vec<Value> = scored.into_iter()
                .map(|(score, m)| json!({"memory": m, "matched_tokens": score}))
                .collect();
            Ok(json!({"result": {"hits": hits, "count": hits.len(), "fetched": false}}))
        }));

    v
}

// ---------------------------------------------------------------------------
// New hand-written native skills (wave 15): text codes, checksums and
// identifiers, math, statistics, finance, geo, time, code, media math.
// Every skill is a real pure function with a canonical example the
// suite executes; spot checks in tests/wave15.rs pin known values.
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
fn gcd(mut a: i64, mut b: i64) -> i64 {
    a = a.abs();
    b = b.abs();
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a.max(1)
}

/// All wave-15 hand-written native skills (converted seeds above).
pub fn depth15_skills() -> Vec<Arc<dyn Skill>> {
    let mut v: Vec<Arc<dyn Skill>> = Vec::new();

    v.push(hand("text.anagram-check", "Anagram check", "text",
        "Check whether strings a and b are anagrams (letters only, case-insensitive), with the shared letter counts.",
        vec![Port::req("a", PortType::Text, "First string"),
             Port::req("b", PortType::Text, "Second string")],
        result_out(), &["text", "anagram"],
        json!({"a": "listen", "b": "silent"}),
        |input| {
            let counts = |s: &str| -> BTreeMap<char, usize> {
                let mut m = BTreeMap::new();
                for c in s.chars().filter(|c| c.is_alphabetic()) {
                    *m.entry(c.to_lowercase().next().unwrap()).or_insert(0) += 1;
                }
                m
            };
            let (ca, cb) = (counts(req_str(input, "a")?), counts(req_str(input, "b")?));
            Ok(json!({"result": {"is_anagram": ca == cb && !ca.is_empty(),
                "letter_count": ca.values().sum::<usize>()}}))
        }));

    v.push(hand("text.palindrome-check", "Palindrome check", "text",
        "Check whether text reads the same forwards and backwards (alphanumeric only, case-insensitive).",
        text_in(), result_out(), &["text", "palindrome"],
        json!({"text": "A man, a plan, a canal: Panama"}),
        |input| {
            let cleaned: Vec<char> = req_str(input, "text")?.chars()
                .filter(|c| c.is_alphanumeric())
                .map(|c| c.to_lowercase().next().unwrap()).collect();
            let reversed: Vec<char> = cleaned.iter().rev().copied().collect();
            Ok(json!({"result": {"is_palindrome": cleaned == reversed && !cleaned.is_empty(),
                "cleaned": cleaned.iter().collect::<String>()}}))
        }));

    v.push(hand("text.morse-codec", "Morse code encode/decode", "text",
        "Encode text to Morse code or decode Morse (mode: encode|decode); letters a-z and digits 0-9, words separated by /.",
        vec![Port::req("text", PortType::Text, "Text or Morse code"),
             Port::opt("mode", PortType::Text, "encode (default) or decode")],
        result_out(), &["text", "morse", "codec"],
        json!({"text": "SOS shop", "mode": "encode"}),
        |input| {
            const TABLE: &[(char, &str)] = &[
                ('a', ".-"), ('b', "-..."), ('c', "-.-."), ('d', "-.."), ('e', "."),
                ('f', "..-."), ('g', "--."), ('h', "...."), ('i', ".."), ('j', ".---"),
                ('k', "-.-"), ('l', ".-.."), ('m', "--"), ('n', "-."), ('o', "---"),
                ('p', ".--."), ('q', "--.-"), ('r', ".-."), ('s', "..."), ('t', "-"),
                ('u', "..-"), ('v', "...-"), ('w', ".--"), ('x', "-..-"), ('y', "-.--"),
                ('z', "--.."), ('0', "-----"), ('1', ".----"), ('2', "..---"),
                ('3', "...--"), ('4', "....-"), ('5', "....."), ('6', "-...."),
                ('7', "--..."), ('8', "---.."), ('9', "----."),
            ];
            let text = req_str(input, "text")?;
            if opt_str(input, "mode", "encode") == "decode" {
                let mut out = String::new();
                for token in text.split_whitespace() {
                    if token == "/" {
                        out.push(' ');
                    } else if let Some((c, _)) = TABLE.iter().find(|(_, code)| *code == token) {
                        out.push(*c);
                    } else {
                        return Err(SkillError::invalid_input(format!("unknown Morse token '{token}'")));
                    }
                }
                Ok(json!({"result": {"decoded": out.trim()}}))
            } else {
                let mut words = Vec::new();
                for word in text.split_whitespace() {
                    let mut codes = Vec::new();
                    for c in word.chars() {
                        let lower = c.to_lowercase().next().unwrap();
                        match TABLE.iter().find(|(ch, _)| *ch == lower) {
                            Some((_, code)) => codes.push(*code),
                            None => return Err(SkillError::invalid_input(format!(
                                "character '{c}' has no Morse code here (a-z, 0-9)"))),
                        }
                    }
                    words.push(codes.join(" "));
                }
                Ok(json!({"result": {"morse": words.join(" / ")}}))
            }
        }));

    v.push(hand("text.caesar-cipher", "Caesar cipher", "text",
        "Shift letters by shift places (negative decodes); case preserved, other characters unchanged. A teaching cipher, not security.",
        vec![Port::req("text", PortType::Text, "Input text"),
             Port::req("shift", PortType::Number, "Shift amount")],
        result_out(), &["text", "caesar", "cipher"],
        json!({"text": "Hello, Shop!", "shift": 3}),
        |input| {
            let shift = req_f64(input, "shift")? as i64;
            let out: String = req_str(input, "text")?.chars().map(|c| {
                if c.is_ascii_lowercase() {
                    (((c as i64 - 'a' as i64 + shift).rem_euclid(26)) + 'a' as i64) as u8 as char
                } else if c.is_ascii_uppercase() {
                    (((c as i64 - 'A' as i64 + shift).rem_euclid(26)) + 'A' as i64) as u8 as char
                } else {
                    c
                }
            }).collect();
            Ok(json!({"result": {"ciphertext": out, "shift": shift.rem_euclid(26)}}))
        }));

    v.push(hand("text.syllable-count", "Syllable count estimate", "text",
        "Estimate syllables per word and total (vowel-group heuristic with silent-e handling); an estimate, labelled as such.",
        text_in(), result_out(), &["text", "syllables", "reading"],
        json!({"text": "The database is ready"}),
        |input| {
            let count_word = |word: &str| -> usize {
                let w: Vec<char> = word.to_lowercase().chars()
                    .filter(|c| c.is_ascii_alphabetic()).collect();
                if w.is_empty() {
                    return 0;
                }
                let is_vowel = |c: char| "aeiouy".contains(c);
                let mut groups = 0;
                let mut prev_vowel = false;
                for c in &w {
                    let vowel = is_vowel(*c);
                    if vowel && !prev_vowel {
                        groups += 1;
                    }
                    prev_vowel = vowel;
                }
                if w.last() == Some(&'e') && groups > 1
                    && !matches!(w.get(w.len().wrapping_sub(2)), Some('l')) {
                    groups -= 1;
                }
                groups.max(1)
            };
            let words: Vec<Value> = req_str(input, "text")?.split_whitespace()
                .map(|w| json!({"word": w, "syllables": count_word(w)})).collect();
            let total: usize = words.iter()
                .map(|w| w["syllables"].as_u64().unwrap_or(0) as usize).sum();
            Ok(json!({"result": {"words": words, "total_syllables": total,
                "estimate": true}}))
        }));

    v.push(hand("data.luhn-check", "Luhn check digit", "data",
        "Validate a digit string with the Luhn algorithm and compute the check digit for a payload. Validates format only; says nothing about an account.",
        text_in(), result_out(), &["data", "luhn", "checksum"],
        json!({"text": "4242424242424242"}),
        |input| {
            let digits: Vec<u32> = req_str(input, "text")?.chars()
                .filter(|c| !c.is_whitespace() && *c != '-')
                .map(|c| c.to_digit(10)
                    .ok_or_else(|| SkillError::invalid_input("text must be digits")))
                .collect::<Result<_, _>>()?;
            if digits.len() < 2 {
                return Err(SkillError::invalid_input("need at least 2 digits"));
            }
            let luhn_sum = |ds: &[u32], double_first_from_right: bool| -> u32 {
                ds.iter().rev().enumerate().map(|(i, d)| {
                    let double = (i % 2 == 1) != double_first_from_right;
                    if double {
                        let v = d * 2;
                        if v > 9 { v - 9 } else { v }
                    } else {
                        *d
                    }
                }).sum()
            };
            let valid = luhn_sum(&digits, false) % 10 == 0;
            let payload = &digits[..digits.len() - 1];
            let check = (10 - luhn_sum(payload, true) % 10) % 10;
            Ok(json!({"result": {"valid": valid, "digit_count": digits.len(),
                "expected_check_digit": check}}))
        }));

    v.push(hand("data.isbn-validate", "ISBN validate", "data",
        "Validate an ISBN-10 or ISBN-13 check digit (hyphens ignored).",
        text_in(), result_out(), &["data", "isbn", "validate"],
        json!({"text": "978-3-16-148410-0"}),
        |input| {
            let cleaned: String = req_str(input, "text")?.chars()
                .filter(|c| !c.is_whitespace() && *c != '-').collect();
            let valid = match cleaned.len() {
                10 => {
                    let mut sum = 0i64;
                    for (i, c) in cleaned.chars().enumerate() {
                        let d = if c == 'X' || c == 'x' {
                            if i != 9 { return Err(SkillError::invalid_input("X only as ISBN-10 check digit")); }
                            10
                        } else {
                            c.to_digit(10).ok_or_else(|| SkillError::invalid_input("ISBN must be digits"))? as i64
                        };
                        sum += d * (10 - i as i64);
                    }
                    sum % 11 == 0
                }
                13 => {
                    let mut sum = 0i64;
                    for (i, c) in cleaned.chars().enumerate() {
                        let d = c.to_digit(10)
                            .ok_or_else(|| SkillError::invalid_input("ISBN must be digits"))? as i64;
                        sum += if i % 2 == 0 { d } else { d * 3 };
                    }
                    sum % 10 == 0
                }
                _ => return Err(SkillError::invalid_input("ISBN must have 10 or 13 characters")),
            };
            Ok(json!({"result": {"valid": valid, "kind": format!("ISBN-{}", cleaned.len()),
                "normalized": cleaned}}))
        }));

    v.push(hand("data.iban-validate", "IBAN validate", "data",
        "Validate an IBAN structure and mod-97 check digits. Format validation only; says nothing about an account.",
        text_in(), result_out(), &["data", "iban", "validate"],
        json!({"text": "DE89 3704 0044 0532 0130 00"}),
        |input| {
            let cleaned: String = req_str(input, "text")?.chars()
                .filter(|c| !c.is_whitespace()).collect::<String>().to_uppercase();
            if cleaned.len() < 15 || cleaned.len() > 34
                || !cleaned[..2].chars().all(|c| c.is_ascii_alphabetic())
                || !cleaned[2..4].chars().all(|c| c.is_ascii_digit())
                || !cleaned.chars().all(|c| c.is_ascii_alphanumeric()) {
                return Err(SkillError::invalid_input("not IBAN-shaped (CC + 2 check digits + up to 30 alphanumerics)"));
            }
            let rearranged = format!("{}{}", &cleaned[4..], &cleaned[..4]);
            let mut remainder = 0i64;
            for c in rearranged.chars() {
                if c.is_ascii_digit() {
                    remainder = (remainder * 10 + c.to_digit(10).unwrap() as i64) % 97;
                } else {
                    let v = c as i64 - 'A' as i64 + 10;
                    remainder = (remainder * 100 + v) % 97;
                }
            }
            Ok(json!({"result": {"valid": remainder == 1,
                "country": &cleaned[..2], "length": cleaned.len()}}))
        }));

    v.push(hand("data.run-length-codec", "Run-length encode/decode", "data",
        "Run-length encode text as count+char pairs (mode encode) or decode that form back (mode decode).",
        vec![Port::req("text", PortType::Text, "Text or encoded form"),
             Port::opt("mode", PortType::Text, "encode (default) or decode")],
        result_out(), &["data", "rle", "codec"],
        json!({"text": "aaabbbbc", "mode": "encode"}),
        |input| {
            let text = req_str(input, "text")?;
            if opt_str(input, "mode", "encode") == "decode" {
                let mut out = String::new();
                let mut chars = text.chars().peekable();
                while let Some(c) = chars.next() {
                    if c.is_ascii_digit() {
                        let mut count = c.to_digit(10).unwrap() as usize;
                        while let Some(d) = chars.peek().and_then(|d| d.to_digit(10)) {
                            count = count * 10 + d as usize;
                            chars.next();
                        }
                        let ch = chars.next().ok_or_else(||
                            SkillError::invalid_input("count with no character after it"))?;
                        out.extend(std::iter::repeat(ch).take(count));
                    } else {
                        out.push(c);
                    }
                }
                Ok(json!({"result": {"decoded": out}}))
            } else {
                let mut out = String::new();
                let mut run: Option<(char, usize)> = None;
                for c in text.chars() {
                    match run {
                        Some((ch, n)) if ch == c => run = Some((ch, n + 1)),
                        Some((ch, n)) => {
                            out.push_str(&format!("{n}{ch}"));
                            run = Some((c, 1));
                        }
                        None => run = Some((c, 1)),
                    }
                }
                if let Some((ch, n)) = run {
                    out.push_str(&format!("{n}{ch}"));
                }
                Ok(json!({"result": {"encoded": out,
                    "original_length": text.chars().count()}}))
            }
        }));

    v.push(hand("data.delta-encode", "Delta encode/decode numbers", "data",
        "Delta-encode a number array (first value, then differences) or decode deltas back (mode decode).",
        vec![Port::req("numbers", PortType::Json, "Number array"),
             Port::opt("mode", PortType::Text, "encode (default) or decode")],
        result_out(), &["data", "delta", "codec"],
        json!({"numbers": [10, 13, 12, 20], "mode": "encode"}),
        |input| {
            let numbers = num_arr(input, "numbers")?;
            if opt_str(input, "mode", "encode") == "decode" {
                let mut out = Vec::new();
                let mut acc = 0.0;
                for n in &numbers {
                    acc += n;
                    out.push(round3(acc));
                }
                Ok(json!({"result": {"numbers": out}}))
            } else {
                let deltas: Vec<f64> = numbers.iter().enumerate().map(|(i, n)| {
                    round3(if i == 0 { *n } else { n - numbers[i - 1] })
                }).collect();
                Ok(json!({"result": {"deltas": deltas}}))
            }
        }));

    v.push(hand("data.binary-search", "Binary search", "data",
        "Binary-search a sorted number array for target; reports index or insertion point and comparison count. Input must be sorted ascending.",
        vec![Port::req("numbers", PortType::Json, "Sorted number array"),
             Port::req("target", PortType::Number, "Value to find")],
        result_out(), &["data", "search", "binary"],
        json!({"numbers": [2, 5, 8, 12, 16, 23, 38], "target": 23}),
        |input| {
            let numbers = num_arr(input, "numbers")?;
            if numbers.windows(2).any(|w| w[1] < w[0]) {
                return Err(SkillError::invalid_input("numbers must be sorted ascending"));
            }
            let target = req_f64(input, "target")?;
            let (mut lo, mut hi, mut comparisons) = (0usize, numbers.len(), 0usize);
            while lo < hi {
                let mid = (lo + hi) / 2;
                comparisons += 1;
                if numbers[mid] < target {
                    lo = mid + 1;
                } else if numbers[mid] > target {
                    hi = mid;
                } else {
                    return Ok(json!({"result": {"found": true, "index": mid,
                        "comparisons": comparisons}}));
                }
            }
            Ok(json!({"result": {"found": false, "insertion_point": lo,
                "comparisons": comparisons}}))
        }));

    v.push(hand("data.uuid-from-seed", "Deterministic UUID-shaped id from seed", "data",
        "Derive a stable UUID-shaped id from a seed string (FNV-1a based). Deterministic and labelled: it is NOT a random RFC 4122 UUID and must not be used where unpredictability matters.",
        text_in(), result_out(), &["data", "uuid", "id"],
        json!({"text": "shop-database-v01"}),
        |input| {
            let seed = req_str(input, "text")?;
            let mut bytes = [0u8; 16];
            for (i, byte) in bytes.iter_mut().enumerate() {
                let mut hash: u64 = 0xcbf2_9ce4_8422_2325 ^ (i as u64).wrapping_mul(0x9e37_79b9);
                for b in seed.bytes() {
                    hash ^= b as u64;
                    hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
                }
                *byte = (hash >> 32) as u8;
            }
            bytes[6] = (bytes[6] & 0x0f) | 0x50;
            bytes[8] = (bytes[8] & 0x3f) | 0x80;
            let hex: Vec<String> = bytes.iter().map(|b| format!("{b:02x}")).collect();
            let id = format!("{}-{}-{}-{}-{}",
                hex[0..4].join(""), hex[4..6].join(""), hex[6..8].join(""),
                hex[8..10].join(""), hex[10..16].join(""));
            Ok(json!({"result": {"id": id, "deterministic": true,
                "note": "Seed-derived, not a random RFC 4122 UUID."}}))
        }));

    v.push(hand("math.fraction-reduce", "Reduce fraction", "data/math",
        "Reduce numerator/denominator to lowest terms with decimal value and mixed-number form.",
        vec![Port::req("numerator", PortType::Number, "Numerator"),
             Port::req("denominator", PortType::Number, "Denominator (non-zero)")],
        result_out(), &["math", "fraction"],
        json!({"numerator": 18, "denominator": 24}),
        |input| {
            let n = req_f64(input, "numerator")? as i64;
            let d = req_f64(input, "denominator")? as i64;
            if d == 0 {
                return Err(SkillError::invalid_input("denominator must be non-zero"));
            }
            let g = gcd(n, d);
            let (mut rn, mut rd) = (n / g, d / g);
            if rd < 0 {
                rn = -rn;
                rd = -rd;
            }
            Ok(json!({"result": {"numerator": rn, "denominator": rd,
                "decimal": round3(rn as f64 / rd as f64),
                "whole": rn / rd, "remainder": rn % rd}}))
        }));

    v.push(hand("math.quadratic-solve", "Solve quadratic equation", "data/math",
        "Solve a*x^2 + b*x + c = 0 over the reals: discriminant and roots, or no real roots stated plainly.",
        vec![Port::req("a", PortType::Number, "Coefficient a"),
             Port::req("b", PortType::Number, "Coefficient b"),
             Port::req("c", PortType::Number, "Coefficient c")],
        result_out(), &["math", "quadratic", "algebra"],
        json!({"a": 1, "b": -5, "c": 6}),
        |input| {
            let (a, b, c) = (req_f64(input, "a")?, req_f64(input, "b")?, req_f64(input, "c")?);
            if a == 0.0 {
                return Err(SkillError::invalid_input("a must be non-zero for a quadratic"));
            }
            let disc = b * b - 4.0 * a * c;
            if disc < 0.0 {
                return Ok(json!({"result": {"discriminant": round3(disc),
                    "real_roots": [], "note": "No real roots."}}));
            }
            let root = disc.sqrt();
            let mut roots = vec![round3((-b - root) / (2.0 * a)), round3((-b + root) / (2.0 * a))];
            roots.dedup();
            Ok(json!({"result": {"discriminant": round3(disc), "real_roots": roots}}))
        }));

    v.push(hand("math.triangle-geometry", "Triangle geometry", "data/math",
        "Triangle from three side lengths: validity, perimeter, Heron area, angles in degrees and type (right/acute/obtuse, equilateral/isosceles/scalene).",
        vec![Port::req("a", PortType::Number, "Side a"),
             Port::req("b", PortType::Number, "Side b"),
             Port::req("c", PortType::Number, "Side c")],
        result_out(), &["math", "triangle", "geometry"],
        json!({"a": 3, "b": 4, "c": 5}),
        |input| {
            let (a, b, c) = (req_f64(input, "a")?, req_f64(input, "b")?, req_f64(input, "c")?);
            if a <= 0.0 || b <= 0.0 || c <= 0.0 || a + b <= c || a + c <= b || b + c <= a {
                return Err(SkillError::invalid_input("sides do not form a triangle"));
            }
            let s = (a + b + c) / 2.0;
            let area = (s * (s - a) * (s - b) * (s - c)).sqrt();
            let angle = |opp: f64, x: f64, y: f64| {
                ((x * x + y * y - opp * opp) / (2.0 * x * y)).clamp(-1.0, 1.0).acos().to_degrees()
            };
            let sides = [a, b, c];
            let longest = sides.iter().copied().fold(0.0f64, f64::max);
            let others: f64 = sides.iter().filter(|s| **s != longest).map(|s| s * s).sum();
            let angle_kind = if (longest * longest - others).abs() < 1e-9 {
                "right"
            } else if longest * longest < others {
                "acute"
            } else {
                "obtuse"
            };
            let side_kind = if a == b && b == c {
                "equilateral"
            } else if a == b || b == c || a == c {
                "isosceles"
            } else {
                "scalene"
            };
            Ok(json!({"result": {"perimeter": round3(a + b + c), "area": round3(area),
                "angles_deg": [round3(angle(a, b, c)), round3(angle(b, a, c)), round3(angle(c, a, b))],
                "angle_kind": angle_kind, "side_kind": side_kind}}))
        }));

    v.push(hand("math.circle-geometry", "Circle geometry", "data/math",
        "Circle from radius (or diameter): circumference, area, and sector area/arc for an optional angle in degrees.",
        vec![Port::req("radius", PortType::Number, "Radius"),
             Port::opt("angle_deg", PortType::Number, "Sector angle in degrees")],
        result_out(), &["math", "circle", "geometry"],
        json!({"radius": 7, "angle_deg": 90}),
        |input| {
            let r = req_f64(input, "radius")?;
            if r <= 0.0 {
                return Err(SkillError::invalid_input("radius must be positive"));
            }
            let angle = opt_f64(input, "angle_deg", 360.0).clamp(0.0, 360.0);
            Ok(json!({"result": {"diameter": round3(2.0 * r),
                "circumference": round3(2.0 * std::f64::consts::PI * r),
                "area": round3(std::f64::consts::PI * r * r),
                "sector_area": round3(std::f64::consts::PI * r * r * angle / 360.0),
                "arc_length": round3(2.0 * std::f64::consts::PI * r * angle / 360.0)}}))
        }));

    v.push(hand("math.fibonacci", "Fibonacci sequence", "data/math",
        "First n Fibonacci numbers (starting 0, 1) with their sum; n capped at 90 to stay exact in 64-bit integers.",
        vec![Port::req("n", PortType::Number, "How many terms (1..90)")],
        result_out(), &["math", "fibonacci", "sequence"],
        json!({"n": 10}),
        |input| {
            let n = req_f64(input, "n")? as i64;
            if !(1..=90).contains(&n) {
                return Err(SkillError::invalid_input("n must be between 1 and 90"));
            }
            let mut seq: Vec<u64> = Vec::new();
            let (mut a, mut b) = (0u64, 1u64);
            for _ in 0..n {
                seq.push(a);
                let next = a + b;
                a = b;
                b = next;
            }
            Ok(json!({"result": {"sequence": seq,
                "sum": seq.iter().sum::<u64>()}}))
        }));

    v.push(hand("math.combinatorics", "Permutations and combinations", "data/math",
        "Compute n! , permutations P(n,r) and combinations C(n,r) exactly in 64-bit integers (n capped at 20).",
        vec![Port::req("n", PortType::Number, "n (0..20)"),
             Port::req("r", PortType::Number, "r (0..n)")],
        result_out(), &["math", "combinatorics"],
        json!({"n": 10, "r": 3}),
        |input| {
            let n = req_f64(input, "n")? as i64;
            let r = req_f64(input, "r")? as i64;
            if !(0..=20).contains(&n) || r < 0 || r > n {
                return Err(SkillError::invalid_input("need 0 <= r <= n <= 20"));
            }
            let factorial = |k: i64| -> u64 { (1..=k).map(|i| i as u64).product::<u64>().max(1) };
            let perm = factorial(n) / factorial(n - r);
            let comb = perm / factorial(r);
            Ok(json!({"result": {"factorial_n": factorial(n),
                "permutations": perm, "combinations": comb}}))
        }));

    v.push(hand("stats.percentile", "Percentiles", "data/stats",
        "Percentile value (linear interpolation) for a number array at p (0..100), plus quartiles and median.",
        vec![Port::req("numbers", PortType::Json, "Number array"),
             Port::opt("p", PortType::Number, "Percentile 0..100 (default 90)")],
        result_out(), &["stats", "percentile"],
        json!({"numbers": [10, 20, 30, 40, 50, 60, 70, 80, 90, 100], "p": 90}),
        |input| {
            let mut numbers = num_arr(input, "numbers")?;
            numbers.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let percentile = |p: f64| -> f64 {
                if numbers.len() == 1 {
                    return numbers[0];
                }
                let rank = p / 100.0 * (numbers.len() - 1) as f64;
                let lo = rank.floor() as usize;
                let hi = (lo + 1).min(numbers.len() - 1);
                numbers[lo] + (rank - lo as f64) * (numbers[hi] - numbers[lo])
            };
            let p = opt_f64(input, "p", 90.0).clamp(0.0, 100.0);
            Ok(json!({"result": {"p": p, "value": round3(percentile(p)),
                "q1": round3(percentile(25.0)), "median": round3(percentile(50.0)),
                "q3": round3(percentile(75.0))}}))
        }));

    v.push(hand("stats.correlation", "Pearson correlation", "data/stats",
        "Pearson correlation coefficient between equal-length arrays x and y, with a plain-language strength label.",
        vec![Port::req("x", PortType::Json, "First number array"),
             Port::req("y", PortType::Json, "Second number array")],
        result_out(), &["stats", "correlation"],
        json!({"x": [1, 2, 3, 4, 5], "y": [2, 4, 5, 4, 5]}),
        |input| {
            let x = num_arr(input, "x")?;
            let y = num_arr(input, "y")?;
            if x.len() != y.len() || x.len() < 2 {
                return Err(SkillError::invalid_input("x and y must have equal length >= 2"));
            }
            let n = x.len() as f64;
            let (mx, my) = (x.iter().sum::<f64>() / n, y.iter().sum::<f64>() / n);
            let cov: f64 = x.iter().zip(&y).map(|(a, b)| (a - mx) * (b - my)).sum();
            let vx: f64 = x.iter().map(|a| (a - mx).powi(2)).sum();
            let vy: f64 = y.iter().map(|b| (b - my).powi(2)).sum();
            if vx == 0.0 || vy == 0.0 {
                return Err(SkillError::invalid_input("correlation undefined when an array is constant"));
            }
            let r = cov / (vx.sqrt() * vy.sqrt());
            let strength = match r.abs() {
                v if v >= 0.9 => "very strong",
                v if v >= 0.7 => "strong",
                v if v >= 0.4 => "moderate",
                v if v >= 0.1 => "weak",
                _ => "negligible",
            };
            Ok(json!({"result": {"r": round3(r), "strength": strength,
                "direction": if r >= 0.0 { "positive" } else { "negative" }}}))
        }));

    v.push(hand("stats.histogram-bins", "Histogram bins", "data/stats",
        "Bin a number array into equal-width histogram bins (count input, default 5) with bin edges and counts.",
        vec![Port::req("numbers", PortType::Json, "Number array"),
             Port::opt("bins", PortType::Number, "Bin count 1..50")],
        result_out(), &["stats", "histogram"],
        json!({"numbers": [1, 2, 2, 3, 4, 4, 4, 5, 9, 10], "bins": 5}),
        |input| {
            let numbers = num_arr(input, "numbers")?;
            let bins = (opt_f64(input, "bins", 5.0) as usize).clamp(1, 50);
            let min = numbers.iter().copied().fold(f64::INFINITY, f64::min);
            let max = numbers.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let width = if max > min { (max - min) / bins as f64 } else { 1.0 };
            let mut counts = vec![0usize; bins];
            for n in &numbers {
                let idx = (((n - min) / width) as usize).min(bins - 1);
                counts[idx] += 1;
            }
            let out: Vec<Value> = counts.iter().enumerate().map(|(i, count)| json!({
                "from": round3(min + width * i as f64),
                "to": round3(min + width * (i + 1) as f64),
                "count": count})).collect();
            Ok(json!({"result": {"bins": out, "min": round3(min), "max": round3(max)}}))
        }));

    v.push(hand("finance.tax-calculate", "Progressive tax calculate", "data/finance",
        "Progressive tax on income from supplied brackets [{up_to, rate_percent}] (last bracket may omit up_to); per-bracket breakdown. Arithmetic on supplied brackets, not tax advice.",
        vec![Port::req("income", PortType::Number, "Taxable income"),
             Port::req("brackets", PortType::Json, "Brackets [{up_to, rate_percent}]")],
        result_out(), &["finance", "tax"],
        json!({"income": 50000, "brackets": [
            {"up_to": 10000, "rate_percent": 0},
            {"up_to": 30000, "rate_percent": 10},
            {"rate_percent": 20}]}),
        |input| {
            let income = req_f64(input, "income")?.max(0.0);
            let brackets = req_arr(input, "brackets")?;
            if brackets.is_empty() {
                return Err(SkillError::invalid_input("brackets must be non-empty"));
            }
            let mut lower = 0.0;
            let mut tax = 0.0;
            let mut breakdown = Vec::new();
            for b in brackets {
                let upper = obj_f64(b, "up_to", f64::INFINITY);
                let rate = obj_f64(b, "rate_percent", 0.0).clamp(0.0, 100.0);
                let taxable = (income.min(upper) - lower).max(0.0);
                let owed = taxable * rate / 100.0;
                tax += owed;
                breakdown.push(json!({"from": round3(lower),
                    "to": if upper.is_finite() { json!(round3(upper)) } else { Value::Null },
                    "rate_percent": rate, "taxable": round3(taxable),
                    "tax": round3(owed)}));
                lower = upper;
                if income <= upper {
                    break;
                }
            }
            Ok(json!({"result": {"income": round3(income), "tax": round3(tax),
                "after_tax": round3(income - tax),
                "effective_rate_percent": if income > 0.0 { round3(tax / income * 100.0) } else { 0.0 },
                "breakdown": breakdown,
                "note": "Arithmetic on supplied brackets, not tax advice."}}))
        }));

    v.push(hand("finance.roi-calculate", "Return on investment", "data/finance",
        "ROI from initial and final value over years: total return percent and annualized return percent.",
        vec![Port::req("initial", PortType::Number, "Initial value"),
             Port::req("final", PortType::Number, "Final value"),
             Port::opt("years", PortType::Number, "Years held (default 1)")],
        result_out(), &["finance", "roi"],
        json!({"initial": 10000, "final": 12100, "years": 2}),
        |input| {
            let initial = req_f64(input, "initial")?;
            let final_value = req_f64(input, "final")?;
            let years = opt_f64(input, "years", 1.0);
            if initial <= 0.0 || years <= 0.0 {
                return Err(SkillError::invalid_input("initial and years must be positive"));
            }
            let total = (final_value - initial) / initial * 100.0;
            let annualized = if final_value > 0.0 {
                ((final_value / initial).powf(1.0 / years) - 1.0) * 100.0
            } else {
                -100.0
            };
            Ok(json!({"result": {"gain": round3(final_value - initial),
                "total_return_percent": round3(total),
                "annualized_percent": round3(annualized)}}))
        }));

    v.push(hand("finance.salary-convert", "Salary period convert", "data/finance",
        "Convert pay between hourly, daily, weekly, monthly and yearly from an amount and its period, assuming hours_per_week (default 40) and weeks_per_year (default 52).",
        vec![Port::req("amount", PortType::Number, "Pay amount"),
             Port::req("period", PortType::Text, "hourly|daily|weekly|monthly|yearly"),
             Port::opt("hours_per_week", PortType::Number, "Hours per week")],
        result_out(), &["finance", "salary"],
        json!({"amount": 60000, "period": "yearly", "hours_per_week": 40}),
        |input| {
            let amount = req_f64(input, "amount")?.max(0.0);
            let hours = opt_f64(input, "hours_per_week", 40.0).clamp(1.0, 168.0);
            let yearly = match opt_str(input, "period", "") {
                "hourly" => amount * hours * 52.0,
                "daily" => amount * 5.0 * 52.0,
                "weekly" => amount * 52.0,
                "monthly" => amount * 12.0,
                "yearly" => amount,
                other => return Err(SkillError::invalid_input(format!(
                    "period must be hourly, daily, weekly, monthly or yearly, not '{other}'"))),
            };
            Ok(json!({"result": {"yearly": round3(yearly),
                "monthly": round3(yearly / 12.0), "weekly": round3(yearly / 52.0),
                "daily": round3(yearly / 260.0),
                "hourly": round3(yearly / (hours * 52.0))}}))
        }));

    v.push(hand("geo.compass-direction", "Compass direction from bearing", "data/geo",
        "Convert a bearing in degrees to a 16-point compass direction (N, NNE, NE, ...) with the normalized bearing.",
        vec![Port::req("bearing_deg", PortType::Number, "Bearing in degrees")],
        result_out(), &["geo", "compass", "bearing"],
        json!({"bearing_deg": 225}),
        |input| {
            const POINTS: [&str; 16] = ["N", "NNE", "NE", "ENE", "E", "ESE", "SE", "SSE",
                "S", "SSW", "SW", "WSW", "W", "WNW", "NW", "NNW"];
            let bearing = req_f64(input, "bearing_deg")?.rem_euclid(360.0);
            let index = ((bearing / 22.5).round() as usize) % 16;
            Ok(json!({"result": {"bearing_deg": round3(bearing),
                "direction": POINTS[index]}}))
        }));

    v.push(hand("science.speed-distance-time", "Speed distance time", "data",
        "Solve speed = distance / time for whichever of speed_kmh, distance_km, time_hours is omitted; the other two are required.",
        vec![Port::opt("speed_kmh", PortType::Number, "Speed km/h"),
             Port::opt("distance_km", PortType::Number, "Distance km"),
             Port::opt("time_hours", PortType::Number, "Time hours")],
        result_out(), &["science", "speed", "distance"],
        json!({"distance_km": 150, "time_hours": 2.5}),
        |input| {
            let get = |f: &str| input.get(f).and_then(Value::as_f64);
            let (speed, distance, time) = match (get("speed_kmh"), get("distance_km"), get("time_hours")) {
                (None, Some(d), Some(t)) if t > 0.0 => (d / t, d, t),
                (Some(s), None, Some(t)) => (s, s * t, t),
                (Some(s), Some(d), None) if s > 0.0 => (s, d, d / s),
                _ => return Err(SkillError::invalid_input(
                    "supply exactly two of speed_kmh, distance_km, time_hours (positive)")),
            };
            Ok(json!({"result": {"speed_kmh": round3(speed),
                "speed_ms": round3(speed / 3.6),
                "distance_km": round3(distance), "time_hours": round3(time),
                "time_minutes": round3(time * 60.0)}}))
        }));

    v.push(hand("time.timezone-convert", "Fixed-offset timezone convert", "timing",
        "Convert HH:MM between fixed UTC offsets in minutes (no daylight-saving rules; offsets are supplied, so the caller owns DST). Reports day shift.",
        vec![Port::req("time", PortType::Text, "HH:MM"),
             Port::req("from_offset_minutes", PortType::Number, "Source UTC offset minutes"),
             Port::req("to_offset_minutes", PortType::Number, "Target UTC offset minutes")],
        result_out(), &["time", "timezone"],
        json!({"time": "09:00", "from_offset_minutes": 270, "to_offset_minutes": 60}),
        |input| {
            let time = req_str(input, "time")?;
            let parts: Vec<&str> = time.split(':').collect();
            if parts.len() != 2 {
                return Err(SkillError::invalid_input("time must be HH:MM"));
            }
            let h: i64 = parts[0].parse().map_err(|_| SkillError::invalid_input("bad hour"))?;
            let m: i64 = parts[1].parse().map_err(|_| SkillError::invalid_input("bad minute"))?;
            if !(0..24).contains(&h) || !(0..60).contains(&m) {
                return Err(SkillError::invalid_input("time out of range"));
            }
            let shift = req_f64(input, "to_offset_minutes")? as i64
                - req_f64(input, "from_offset_minutes")? as i64;
            let total = h * 60 + m + shift;
            let day_shift = total.div_euclid(1440);
            let wrapped = total.rem_euclid(1440);
            Ok(json!({"result": {"time": format!("{:02}:{:02}", wrapped / 60, wrapped % 60),
                "day_shift": day_shift,
                "note": "Fixed offsets only; no daylight-saving rules applied."}}))
        }));

    v.push(hand("time.lap-stats", "Lap time statistics", "timing",
        "Statistics over lap times in seconds: fastest, slowest, average, total and per-lap delta to the fastest.",
        vec![Port::req("laps_s", PortType::Json, "Lap times in seconds")],
        result_out(), &["time", "laps", "stats"],
        json!({"laps_s": [62.5, 60.1, 61.0, 59.8]}),
        |input| {
            let laps = num_arr(input, "laps_s")?;
            if laps.iter().any(|l| *l <= 0.0) {
                return Err(SkillError::invalid_input("lap times must be positive"));
            }
            let fastest = laps.iter().copied().fold(f64::INFINITY, f64::min);
            let slowest = laps.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let total: f64 = laps.iter().sum();
            Ok(json!({"result": {"lap_count": laps.len(),
                "fastest_s": round3(fastest), "slowest_s": round3(slowest),
                "average_s": round3(total / laps.len() as f64),
                "total_s": round3(total),
                "deltas_s": laps.iter().map(|l| round3(l - fastest)).collect::<Vec<_>>()}}))
        }));

    v.push(hand("code.brace-balance", "Bracket balance check", "code",
        "Check (), [] and {} balance and nesting in text, reporting the first mismatch position when unbalanced.",
        text_in(), result_out(), &["code", "brackets", "validate"],
        json!({"text": "fn main() { let xs = [1, 2]; }"}),
        |input| {
            let text = req_str(input, "text")?;
            let mut stack: Vec<(char, usize)> = Vec::new();
            let pairs = [('(', ')'), ('[', ']'), ('{', '}')];
            for (i, c) in text.chars().enumerate() {
                if pairs.iter().any(|(open, _)| *open == c) {
                    stack.push((c, i));
                } else if let Some((open, _)) = pairs.iter().find(|(_, close)| *close == c) {
                    match stack.pop() {
                        Some((top, _)) if top == *open => {}
                        _ => return Ok(json!({"result": {"balanced": false,
                            "error_at": i, "error": format!("unexpected '{c}'")}})),
                    }
                }
            }
            if let Some((open, at)) = stack.last() {
                return Ok(json!({"result": {"balanced": false,
                    "error_at": at, "error": format!("unclosed '{open}'")}}));
            }
            Ok(json!({"result": {"balanced": true, "max_depth_note": "nesting ok"}}))
        }));

    v.push(hand("code.markdown-link-extract", "Extract Markdown links", "code",
        "Extract [text](url) links and ![alt](url) images from Markdown text.",
        text_in(), result_out(), &["code", "markdown", "links"],
        json!({"text": "See [the guide](https://example.test/guide) and ![logo](logo.png)."}),
        |input| {
            let text = req_str(input, "text")?;
            let chars: Vec<char> = text.chars().collect();
            let mut links = Vec::new();
            let mut i = 0;
            while i < chars.len() {
                let is_image = chars[i] == '!' && chars.get(i + 1) == Some(&'[');
                let bracket = if is_image { i + 1 } else { i };
                if chars[bracket] == '[' {
                    if let Some(close) = (bracket + 1..chars.len()).find(|j| chars[*j] == ']') {
                        if chars.get(close + 1) == Some(&'(') {
                            if let Some(end) = (close + 2..chars.len()).find(|j| chars[*j] == ')') {
                                links.push(json!({
                                    "text": chars[bracket + 1..close].iter().collect::<String>(),
                                    "url": chars[close + 2..end].iter().collect::<String>(),
                                    "image": is_image}));
                                i = end + 1;
                                continue;
                            }
                        }
                    }
                }
                i += 1;
            }
            Ok(json!({"result": {"links": links, "count": links.len()}}))
        }));

    v.push(hand("audio.tempo-from-taps", "Tempo from tap times", "data",
        "Estimate BPM from tap timestamps in seconds (median interval), with tap count and interval spread.",
        vec![Port::req("taps_s", PortType::Json, "Tap timestamps in seconds")],
        result_out(), &["audio", "tempo", "bpm"],
        json!({"taps_s": [0.0, 0.5, 1.0, 1.5, 2.0]}),
        |input| {
            let mut taps = num_arr(input, "taps_s")?;
            if taps.len() < 2 {
                return Err(SkillError::invalid_input("need at least 2 taps"));
            }
            taps.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let mut intervals: Vec<f64> = taps.windows(2).map(|w| w[1] - w[0])
                .filter(|i| *i > 0.0).collect();
            if intervals.is_empty() {
                return Err(SkillError::invalid_input("tap times must increase"));
            }
            intervals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let median = intervals[intervals.len() / 2];
            Ok(json!({"result": {"bpm": round3(60.0 / median),
                "median_interval_s": round3(median), "tap_count": taps.len()}}))
        }));

    v.push(hand("video.resolution-scale", "Scale resolution keeping aspect", "data",
        "Scale width/height to a target width (or height) keeping aspect, rounded to even dimensions for video codecs.",
        vec![Port::req("width", PortType::Number, "Source width"),
             Port::req("height", PortType::Number, "Source height"),
             Port::opt("target_width", PortType::Number, "Target width"),
             Port::opt("target_height", PortType::Number, "Target height")],
        result_out(), &["video", "resolution", "scale"],
        json!({"width": 1920, "height": 1080, "target_width": 1280}),
        |input| {
            let (w, h) = (req_f64(input, "width")?, req_f64(input, "height")?);
            if w < 1.0 || h < 1.0 {
                return Err(SkillError::invalid_input("width/height must be positive"));
            }
            let even = |v: f64| -> i64 { (((v / 2.0).round() as i64) * 2).max(2) };
            let (out_w, out_h) = match (input.get("target_width").and_then(Value::as_f64),
                                        input.get("target_height").and_then(Value::as_f64)) {
                (Some(tw), _) if tw >= 2.0 => (even(tw), even(h * tw / w)),
                (_, Some(th)) if th >= 2.0 => (even(w * th / h), even(th)),
                _ => return Err(SkillError::invalid_input("supply target_width or target_height")),
            };
            Ok(json!({"result": {"width": out_w, "height": out_h,
                "aspect": round3(w / h),
                "scale_factor": round3(out_w as f64 / w)}}))
        }));

    v.push(hand("image.gradient-svg", "Gradient SVG", "data",
        "Computed linear-gradient SVG from two hex colors, an angle and a size, with optional label text.",
        vec![Port::opt("from_color", PortType::Text, "Start #rrggbb"),
             Port::opt("to_color", PortType::Text, "End #rrggbb"),
             Port::opt("angle_deg", PortType::Number, "Gradient angle"),
             Port::opt("label", PortType::Text, "Label text")],
        vec![Port::req("svg", PortType::Svg, "Gradient SVG"),
             Port::req("result", PortType::Json, "Gradient parameters")],
        &["image", "gradient", "svg"],
        json!({"from_color": "#0369a1", "to_color": "#7c3aed", "angle_deg": 45, "label": "Ali Studio"}),
        |input| {
            let hex = |field: &str, default: &str| -> Result<String, SkillError> {
                let raw = opt_str(input, field, default).trim_start_matches('#');
                if raw.len() == 6 && raw.chars().all(|c| c.is_ascii_hexdigit()) {
                    Ok(format!("#{raw}"))
                } else {
                    Err(SkillError::invalid_input(format!("{field} must be #rrggbb")))
                }
            };
            let from = hex("from_color", "#0369a1")?;
            let to = hex("to_color", "#7c3aed")?;
            let angle = opt_f64(input, "angle_deg", 45.0).rem_euclid(360.0);
            let rad = angle.to_radians();
            let (x2, y2) = (0.5 + 0.5 * rad.cos(), 0.5 + 0.5 * rad.sin());
            let label = opt_str(input, "label", "");
            let svg = format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1280\" height=\"720\" viewBox=\"0 0 1280 720\">\
                 <defs><linearGradient id=\"g\" x1=\"{:.3}\" y1=\"{:.3}\" x2=\"{x2:.3}\" y2=\"{y2:.3}\">\
                 <stop offset=\"0\" stop-color=\"{from}\"/><stop offset=\"1\" stop-color=\"{to}\"/>\
                 </linearGradient></defs><rect width=\"1280\" height=\"720\" fill=\"url(#g)\"/>\
                 <text x=\"640\" y=\"375\" font-family=\"Arial\" font-size=\"64\" font-weight=\"bold\" fill=\"#ffffff\" text-anchor=\"middle\">{}</text></svg>",
                1.0 - x2, 1.0 - y2, xml_escape(label));
            Ok(json!({"svg": svg, "result": {"from_color": from, "to_color": to,
                "angle_deg": round3(angle)}}))
        }));

    v.push(hand("color.palette-shades", "Color tints and shades", "data",
        "Tint (toward white) and shade (toward black) steps from a base #rrggbb color.",
        vec![Port::req("color", PortType::Text, "Base #rrggbb"),
             Port::opt("steps", PortType::Number, "Steps each way (default 4)")],
        result_out(), &["color", "palette", "shades"],
        json!({"color": "#0369a1", "steps": 4}),
        |input| {
            let raw = req_str(input, "color")?.trim_start_matches('#');
            if raw.len() != 6 || !raw.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err(SkillError::invalid_input("color must be #rrggbb"));
            }
            let rgb: Vec<f64> = (0..3).map(|i| {
                u8::from_str_radix(&raw[i * 2..i * 2 + 2], 16).unwrap() as f64
            }).collect();
            let steps = (opt_f64(input, "steps", 4.0) as usize).clamp(1, 10);
            let mix = |target: f64, f: f64| -> String {
                let parts: Vec<String> = rgb.iter()
                    .map(|c| format!("{:02x}", (c + (target - c) * f).round() as u8)).collect();
                format!("#{}", parts.join(""))
            };
            let tints: Vec<String> = (1..=steps)
                .map(|i| mix(255.0, i as f64 / (steps + 1) as f64)).collect();
            let shades: Vec<String> = (1..=steps)
                .map(|i| mix(0.0, i as f64 / (steps + 1) as f64)).collect();
            Ok(json!({"result": {"base": format!("#{raw}"), "tints": tints, "shades": shades}}))
        }));

    v.push(hand("timing.beat-cuts", "Beat cut times", "timing",
        "Cut times on a beat grid from bpm, duration and beats_per_cut, with bar markers every 4 beats.",
        vec![Port::req("bpm", PortType::Number, "Beats per minute"),
             Port::req("duration_s", PortType::Number, "Duration seconds"),
             Port::opt("beats_per_cut", PortType::Number, "Beats per cut (default 4)")],
        result_out(), &["timing", "beats", "cuts"],
        json!({"bpm": 120, "duration_s": 16, "beats_per_cut": 4}),
        |input| {
            let bpm = req_f64(input, "bpm")?.clamp(20.0, 300.0);
            let duration = req_f64(input, "duration_s")?.clamp(0.1, 86400.0);
            let per_cut = opt_f64(input, "beats_per_cut", 4.0).clamp(1.0, 64.0);
            let beat_s = 60.0 / bpm;
            let mut cuts = Vec::new();
            let mut t = beat_s * per_cut;
            while t < duration && cuts.len() < 10000 {
                cuts.push(round3(t));
                t += beat_s * per_cut;
            }
            Ok(json!({"result": {"beat_s": round3(beat_s), "cut_times_s": cuts,
                "cut_count": cuts.len(),
                "bar_s": round3(beat_s * 4.0)}}))
        }));

    v.push(hand("news.source-diversity", "News source diversity", "news",
        "Source diversity of supplied headlines [{source}]: per-source counts, share of the largest source and Shannon entropy in bits.",
        vec![Port::req("items", PortType::Json, "Items with a source field")],
        result_out(), &["news", "sources", "diversity"],
        json!({"items": [{"source": "A"}, {"source": "A"}, {"source": "B"}, {"source": "C"}]}),
        |input| {
            let items = req_arr(input, "items")?;
            if items.is_empty() {
                return Err(SkillError::invalid_input("items must be non-empty"));
            }
            let mut counts: BTreeMap<String, usize> = BTreeMap::new();
            for item in items {
                *counts.entry(obj_str(item, "source", "unknown").to_string()).or_insert(0) += 1;
            }
            let total = items.len() as f64;
            let entropy: f64 = counts.values().map(|c| {
                let p = *c as f64 / total;
                -p * p.log2()
            }).sum();
            let largest = counts.values().copied().max().unwrap_or(0) as f64 / total;
            Ok(json!({"result": {"by_source": counts, "source_count": counts.len(),
                "largest_share": round3(largest),
                "entropy_bits": round3(entropy)}}))
        }));

    let _ = HashSet::<String>::new(); // (kept imports honest across cfgs)
    v
}

/// Every wave-15 native skill: converted seeds + new hand-written.
pub fn wave15_skills() -> Vec<Arc<dyn Skill>> {
    let mut v = converted_skills_wave15();
    v.extend(depth15_skills());
    v
}
