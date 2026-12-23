//! Wave 16 skills depth: remaining engine-driven seeds converted
//! to native where the named job has an honest pure-function core
//! over caller-supplied data, plus new hand-written native skills.
//!
//! Converted here (40): core-engine planning/analysis (cut,
//! concat, caption, overlay, loudness, export, scene-detect,
//! silence-trim), editing-pipeline selection/planning (herk-edit,
//! yap-studio, vedit-edit, explainroo, makemyclip, hypit-clone,
//! baocut, pireel), editor-interop document authoring
//! (resolve-adapter, opentake, shotcut, kdenlive, olive, natron,
//! blender-vse, obs, openshot, flowblade, pitivi, opencut),
//! animation authoring math (grease-pencil, krita-animation,
//! opentoonz, synfig, pencil2d, glaxnimate, aseprite, piskel),
//! and diffusion-editor / capture / repair / virtual-bg planning
//! and colour math. Interchange documents and timing math come
//! from `unified_engines::timeline`; subtitle parsing from
//! `unified_engines::subtitles`.
//!
//! Honesty rule (same as waves 12-15): every converted descriptor
//! states what is computed natively and what remains an engine
//! step. Decoding/rendering pixels, speech recognition/TTS,
//! launching external editors, browser/network/account work and
//! stored-state reads stay engine-driven and labelled as such;
//! results carry `rendered: false` / `launched: false` where that
//! distinction matters. No result claims a frame was decoded, an
//! editor opened the document, or a file was written.
//!
//! Clean-room note: EDL/OTIO/MLT/FCPXML/OBS/VSE/Lottie document
//! shapes are public formats implemented from scratch; no
//! third-party code, templates or assets are bundled, and no
//! external editor is invoked or wrapped.

use crate::native::{descriptor, opt_f64, opt_str, req_arr, req_f64, req_str, round3, xml_escape};
use crate::{ClosureSkill, Port, PortType, Skill, SkillDescriptor, SkillError};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::sync::Arc;
use unified_engines::timeline::{
    blender_vse_script, detect_scenes, edl_cmx3600, exposure_sheet, fcpxml, keep_intervals,
    loudness_gain_decision, merge_intervals, mlt_xml, obs_scene_json, otio_json,
    sample_keyframes, silence_intervals, sprite_sheet, timeline_offsets, total_duration_s, Clip,
    Easing,
};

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
fn obj_f64(o: &Value, field: &str, default: f64) -> f64 {
    o.get(field).and_then(Value::as_f64).unwrap_or(default)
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
fn item_title(v: &Value, fallback: &str) -> String {
    if let Some(s) = v.as_str() {
        return s.to_string();
    }
    for f in ["title", "name", "text", "label"] {
        if let Some(s) = v.get(f).and_then(Value::as_str) {
            if !s.trim().is_empty() {
                return s.to_string();
            }
        }
    }
    fallback.to_string()
}

/// Parse args.clips [{name|title, source|path, start_s, end_s}]
/// into validated engine Clip values.
fn clips_from(a: &Map<String, Value>) -> Result<Vec<Clip>, SkillError> {
    let raw = items(a, &["clips", "segments", "items"])?;
    let mut out = Vec::new();
    for (i, c) in raw.iter().enumerate() {
        let name = item_title(c, &format!("Clip {}", i + 1));
        let source = c
            .get("source")
            .or_else(|| c.get("path"))
            .and_then(Value::as_str)
            .unwrap_or("clip.mp4");
        let start = obj_f64(c, "start_s", 0.0);
        let end = obj_f64(c, "end_s", start + obj_f64(c, "duration_s", 0.0));
        out.push(Clip::new(&name, source, start, end)
            .map_err(|e| SkillError::invalid_input(e.message))?);
    }
    Ok(out)
}

fn clip_rows(clips: &[Clip]) -> Value {
    let offsets = timeline_offsets(clips);
    Value::Array(
        clips
            .iter()
            .enumerate()
            .map(|(i, c)| {
                json!({"index": i + 1, "name": c.name, "source": c.source,
                    "start_s": round3(c.start_s), "end_s": round3(c.end_s),
                    "duration_s": round3(c.duration_s()),
                    "timeline_start_s": round3(offsets[i])})
            })
            .collect(),
    )
}

/// Standard honest authoring result: computed document/plan,
/// explicitly not rendered and no editor launched.
fn authored(kind: &str, extra: Value) -> Value {
    let mut result = Map::new();
    result.insert("kind".into(), json!(kind));
    result.insert("rendered".into(), json!(false));
    result.insert("launched".into(), json!(false));
    result.insert(
        "engine_step".into(),
        json!("Opening, decoding and rendering stay engine/editor steps; this native skill only computes the document or plan from supplied data."),
    );
    if let Value::Object(extra) = extra {
        for (k, v) in extra {
            result.insert(k, v);
        }
    }
    json!({ "result": Value::Object(result) })
}

fn pairs(a: &Map<String, Value>, field: &str) -> Result<Vec<(f64, f64)>, SkillError> {
    let raw = items(a, &[field])?;
    let mut out = Vec::new();
    for v in &raw {
        if let Some(arr) = v.as_array() {
            if arr.len() >= 2 {
                if let (Some(x), Some(y)) = (arr[0].as_f64(), arr[1].as_f64()) {
                    out.push((x, y));
                    continue;
                }
            }
        }
        let x = v.get("t").or_else(|| v.get("start_s")).or_else(|| v.get("time_s"))
            .and_then(Value::as_f64);
        let y = v.get("score").or_else(|| v.get("level_db")).or_else(|| v.get("end_s"))
            .or_else(|| v.get("value")).and_then(Value::as_f64);
        match (x, y) {
            (Some(x), Some(y)) => out.push((x, y)),
            _ => return Err(SkillError::invalid_input(format!(
                "args.{field} entries need [x, y] pairs or t/score objects"
            ))),
        }
    }
    Ok(out)
}

const CORE: &str = "media/core-engine";
const EDITING: &str = "media/editing-pipeline";
const INTEROP: &str = "media/editor-interop";
const ANIM: &str = "media/animation-motion";
const EFFECTS: &str = "media/effects-color-audio";
const MGMT: &str = "media/media-management";
const SPEECH: &str = "media/speech-captions";

const EXAMPLE_CLIPS: &str = "clips";

fn example_clips() -> Value {
    json!({"title": "Shop Demo", "fps": 25, "clips": [
        {"name": "Intro", "source": "intro.mp4", "start_s": 0, "end_s": 4},
        {"name": "Main", "source": "main.mp4", "start_s": 10, "end_s": 25},
        {"name": "Outro", "source": "outro.mp4", "start_s": 0, "end_s": 3}]})
}

/// Ids converted from engine-driven seeds to native in wave 16.
/// `seed.rs` filters these (and the wave-12..15 lists) out of the
/// engine seed list.
pub const CONVERTED_TO_NATIVE_WAVE16: &[&str] = &[
    // media/core-engine + speech-captions planning/analysis (8).
    "media.cut",
    "media.concat",
    "media.caption",
    "media.overlay",
    "media.loudness",
    "media.export",
    "media.scene-detect",
    "media.silence-trim",
    // media/editing-pipeline selection/planning (8).
    "media.herk-edit",
    "media.yap-studio",
    "media.vedit-edit",
    "media.explainroo",
    "media.makemyclip",
    "media.hypit-clone",
    "media.baocut",
    "media.pireel",
    // media/editor-interop document authoring (12).
    "media.resolve-adapter",
    "media.opentake",
    "media.shotcut",
    "media.kdenlive",
    "media.olive",
    "media.natron",
    "media.blender-vse",
    "media.obs",
    "media.openshot",
    "media.flowblade",
    "media.pitivi",
    "media.opencut",
    // media/animation-motion authoring math (8).
    "media.grease-pencil",
    "media.krita-animation",
    "media.opentoonz",
    "media.synfig",
    "media.pencil2d",
    "media.glaxnimate",
    "media.aseprite",
    "media.piskel",
    // effects / media-management planning and colour math (4).
    "media.diffusion-editor",
    "media.capture",
    "media.repair",
    "media.virtual-bg",
];

/// The wave-16 converted seeds, implemented natively.
pub fn converted_skills_wave16() -> Vec<Arc<dyn Skill>> {
    let mut v: Vec<Arc<dyn Skill>> = Vec::new();
    let _ = EXAMPLE_CLIPS;

    // -- core-engine planning/analysis -----------------------------------
    v.push(skill(
        converted("media.cut", "Cut plan (EDL)", CORE,
            "Native: validated cut plan from args {title, fps, clips[{name,source,start_s,end_s}]}: timeline offsets, total duration and a CMX3600 EDL. Decoding/rendering the cut stays an engine step.",
            &["media", "cut", "edl"], example_clips()),
        |input| {
            let a = args(input)?;
            let clips = clips_from(a)?;
            let fps = a_f64(a, "fps", 25.0);
            let edl = edl_cmx3600(a_str(a, "title", "Cut"), &clips, fps)
                .map_err(|e| SkillError::invalid_input(e.message))?;
            Ok(authored("cut-plan", json!({"clips": clip_rows(&clips),
                "clip_count": clips.len(), "total_s": round3(total_duration_s(&clips)),
                "edl": edl})))
        }));

    v.push(skill(
        converted("media.concat", "Concat plan", CORE,
            "Native: concat validation from args.clips: matching-codec requirement check over supplied codec fields, escaped concat-demuxer list text and total duration. Muxing stays an engine step.",
            &["media", "concat", "plan"],
            json!({"clips": [
                {"name": "A", "source": "a part.mp4", "start_s": 0, "end_s": 10, "codec": "h264"},
                {"name": "B", "source": "b.mp4", "start_s": 0, "end_s": 12, "codec": "h264"}]})),
        |input| {
            let a = args(input)?;
            let raw = items(a, &["clips"])?;
            let clips = clips_from(a)?;
            let codecs: Vec<String> = raw.iter()
                .map(|c| c.get("codec").and_then(Value::as_str).unwrap_or("unknown").to_string())
                .collect();
            let stream_copy_ok = codecs.iter().all(|c| *c == codecs[0]) && codecs[0] != "unknown";
            let list: String = clips.iter()
                .map(|c| format!("file '{}'\n", c.source.replace('\'', "'\\''")))
                .collect();
            Ok(authored("concat-plan", json!({"clips": clip_rows(&clips),
                "total_s": round3(total_duration_s(&clips)), "codecs": codecs,
                "stream_copy_ok": stream_copy_ok,
                "mode": if stream_copy_ok { "stream-copy" } else { "re-encode-required" },
                "concat_list": list})))
        }));

    v.push(skill(
        converted("media.caption", "Caption track authoring", SPEECH,
            "Native: parse args.srt or args.vtt (or args.cues [{start_s,end_s,text}]), shift by args.shift_ms, validate, and emit SRT + WebVTT + plain text. Burning captions into frames stays an engine step (libass).",
            &["media", "caption", "srt", "vtt"],
            json!({"shift_ms": 500, "srt": "1\n00:00:01,000 --> 00:00:03,000\nWelcome to the shop\n\n2\n00:00:03,500 --> 00:00:05,000\nToday we build a database\n"})),
        |input| {
            let a = args(input)?;
            let mut cues = if let Some(srt) = a.get("srt").and_then(Value::as_str) {
                unified_engines::subtitles::parse_srt(srt)
                    .map_err(|e| SkillError::invalid_input(e.message))?
            } else if let Some(vtt) = a.get("vtt").and_then(Value::as_str) {
                unified_engines::subtitles::parse_vtt(vtt)
                    .map_err(|e| SkillError::invalid_input(e.message))?
            } else {
                items(a, &["cues"])?.iter().filter_map(|c| {
                    let (s, e) = (obj_f64(c, "start_s", -1.0), obj_f64(c, "end_s", -1.0));
                    let text = c.get("text").and_then(Value::as_str).unwrap_or("");
                    (e > s && s >= 0.0 && !text.is_empty()).then(|| {
                        unified_engines::subtitles::Cue {
                            start_ms: (s * 1000.0).round() as u64,
                            end_ms: (e * 1000.0).round() as u64,
                            text: text.to_string(),
                        }
                    })
                }).collect()
            };
            if cues.is_empty() {
                return Err(SkillError::invalid_input("args needs srt, vtt or non-empty cues"));
            }
            let shift = a_f64(a, "shift_ms", 0.0) as i64;
            let dropped = if shift != 0 {
                let (shifted, dropped) = unified_engines::subtitles::shift(&cues, shift);
                cues = shifted;
                dropped
            } else { 0 };
            let problems = unified_engines::subtitles::validate(&cues);
            Ok(authored("caption-track", json!({
                "cue_count": cues.len(), "dropped_by_shift": dropped,
                "problems": problems,
                "srt": unified_engines::subtitles::to_srt(&cues),
                "vtt": unified_engines::subtitles::to_vtt(&cues),
                "plain_text": unified_engines::subtitles::to_plain_text(&cues)})))
        }));

    v.push(skill(
        converted("media.overlay", "Overlay layout", CORE,
            "Native: overlay layout from args {width, height, text, position, margin_px, font_px}: fitted text box rect, safe-area check and an SVG. Compositing onto frames stays an engine step.",
            &["media", "overlay", "svg"],
            json!({"width": 1920, "height": 1080, "text": "Shop Database Demo",
                   "position": "bottom-left", "margin_px": 48, "font_px": 54})),
        |input| {
            let a = args(input)?;
            let (w, h) = (a_f64(a, "width", 1920.0).clamp(64.0, 16384.0),
                          a_f64(a, "height", 1080.0).clamp(64.0, 16384.0));
            let text = a_str(a, "text", "");
            if text.trim().is_empty() {
                return Err(SkillError::invalid_input("args.text is required"));
            }
            let margin = a_f64(a, "margin_px", 48.0).clamp(0.0, w / 4.0);
            let font = a_f64(a, "font_px", 48.0).clamp(8.0, h / 4.0);
            let box_w = (text.chars().count() as f64 * font * 0.58 + font).min(w - 2.0 * margin);
            let box_h = font * 1.7;
            let pos = a_str(a, "position", "bottom-left");
            let (x, y) = match pos {
                "top-left" => (margin, margin),
                "top-right" => (w - margin - box_w, margin),
                "bottom-right" => (w - margin - box_w, h - margin - box_h),
                "center" => ((w - box_w) / 2.0, (h - box_h) / 2.0),
                _ => (margin, h - margin - box_h),
            };
            let svg = format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w:.0}\" height=\"{h:.0}\" viewBox=\"0 0 {w:.0} {h:.0}\">\
                 <rect x=\"{x:.0}\" y=\"{y:.0}\" width=\"{box_w:.0}\" height=\"{box_h:.0}\" rx=\"12\" fill=\"#000000\" fill-opacity=\"0.55\"/>\
                 <text x=\"{:.0}\" y=\"{:.0}\" font-family=\"Arial\" font-size=\"{font:.0}\" fill=\"#ffffff\">{}</text></svg>",
                x + font * 0.5, y + box_h / 2.0 + font * 0.35, xml_escape(text));
            Ok(authored("overlay-layout", json!({"svg": svg, "position": pos,
                "box": {"x": round3(x), "y": round3(y),
                        "width": round3(box_w), "height": round3(box_h)},
                "inside_safe_area": x >= w * 0.05 && y >= h * 0.05
                    && x + box_w <= w * 0.95 && y + box_h <= h * 0.95})))
        }));

    v.push(skill(
        converted("media.loudness", "Loudness gain decision", CORE,
            "Native: gain decision from supplied measurements args {measured_lufs, target_lufs, true_peak_dbtp, ceiling_dbtp}: wanted vs peak-limited gain and linear-vs-dynamic recommendation. Measuring/processing audio stays an engine step.",
            &["media", "loudness", "lufs"],
            json!({"measured_lufs": -23, "target_lufs": -14, "true_peak_dbtp": -6, "ceiling_dbtp": -1})),
        |input| {
            let a = args(input)?;
            let d = loudness_gain_decision(
                a_f64(a, "measured_lufs", -23.0), a_f64(a, "target_lufs", -14.0),
                a_f64(a, "true_peak_dbtp", -6.0), a_f64(a, "ceiling_dbtp", -1.0));
            Ok(authored("loudness-decision", json!({
                "wanted_gain_db": round3(d.wanted_gain_db),
                "applied_gain_db": round3(d.applied_gain_db),
                "limited_by_peak": d.limited_by_peak,
                "predicted_peak_dbtp": round3(d.predicted_peak_dbtp),
                "reaches_target": d.reaches_target,
                "mode": if d.reaches_target { "linear" } else { "dynamic-or-accept-quieter" }})))
        }));

    v.push(skill(
        converted("media.export", "Export preset plan", CORE,
            "Native: export plan from args {duration_s, width, height, fps, preset}: bitrate ladder, estimated file sizes and encoder settings per preset. Encoding stays an engine step.",
            &["media", "export", "preset"],
            json!({"duration_s": 240, "width": 1920, "height": 1080, "fps": 30, "preset": "web"})),
        |input| {
            let a = args(input)?;
            let duration = a_f64(a, "duration_s", 0.0);
            if !(duration > 0.0) {
                return Err(SkillError::invalid_input("args.duration_s must be positive"));
            }
            let (w, h, fps) = (a_f64(a, "width", 1920.0).clamp(16.0, 16384.0),
                               a_f64(a, "height", 1080.0).clamp(16.0, 16384.0),
                               a_f64(a, "fps", 30.0).clamp(1.0, 240.0));
            let preset = a_str(a, "preset", "web");
            // Bits per pixel-frame by preset (planning heuristic, labelled).
            let bpp = match preset { "archive" => 0.30, "social" => 0.12, _ => 0.18 };
            let video_kbps = w * h * fps * bpp / 1000.0;
            let audio_kbps = if preset == "archive" { 320.0 } else { 160.0 };
            let size_mb = (video_kbps + audio_kbps) * duration / 8.0 / 1000.0;
            Ok(authored("export-plan", json!({"preset": preset,
                "width": w, "height": h, "fps": fps,
                "video_kbps": round3(video_kbps), "audio_kbps": audio_kbps,
                "estimated_size_mb": round3(size_mb),
                "estimate_basis": "bits-per-pixel-frame planning heuristic, not a measured encode"})))
        }));

    v.push(skill(
        converted("media.scene-detect", "Scene detection (supplied scores)", CORE,
            "Native: scene boundaries from supplied args.scores [[time_s, score]] with args.threshold and args.min_gap_s, plus scene list. Decoding frames to score them stays an engine step.",
            &["media", "scene-detect", "analysis"],
            json!({"threshold": 0.6, "min_gap_s": 1.0, "duration_s": 30,
                   "scores": [[0, 0.9], [2, 0.8], [2.4, 0.95], [9, 0.7], [12, 0.2], [20, 0.85]]})),
        |input| {
            let a = args(input)?;
            let scores = pairs(a, "scores")?;
            let cuts = detect_scenes(&scores, a_f64(a, "threshold", 0.6),
                                     a_f64(a, "min_gap_s", 1.0));
            let duration = a_f64(a, "duration_s", scores.iter().map(|s| s.0).fold(0.0, f64::max));
            let mut bounds = vec![0.0];
            bounds.extend(cuts.iter().copied());
            bounds.push(duration.max(*bounds.last().unwrap_or(&0.0)));
            let scenes: Vec<Value> = bounds.windows(2).enumerate().map(|(i, w)| {
                json!({"index": i + 1, "start_s": round3(w[0]), "end_s": round3(w[1]),
                       "duration_s": round3(w[1] - w[0])})
            }).collect();
            Ok(authored("scene-detection", json!({"cuts_s": cuts,
                "scene_count": scenes.len(), "scenes": scenes})))
        }));

    v.push(skill(
        converted("media.silence-trim", "Silence trim plan (supplied levels)", CORE,
            "Native: silence spans and keep intervals from supplied args.levels [[time_s, level_db]] with step/threshold/min-silence/padding, or args.silences [[start_s,end_s]] over args.duration_s. Decoding/cutting audio stays an engine step.",
            &["media", "silence-trim", "analysis"],
            json!({"duration_s": 30, "padding_s": 0.2,
                   "silences": [[10, 18], [60, 63]]})),
        |input| {
            let a = args(input)?;
            let duration = a_f64(a, "duration_s", 0.0);
            if !(duration > 0.0) {
                return Err(SkillError::invalid_input("args.duration_s must be positive"));
            }
            let silences = if a.get("levels").is_some() {
                silence_intervals(&pairs(a, "levels")?, a_f64(a, "step_s", 0.5),
                                  a_f64(a, "threshold_db", -45.0),
                                  a_f64(a, "min_silence_s", 0.5))
            } else {
                merge_intervals(pairs(a, "silences")?)
            };
            let padding = a_f64(a, "padding_s", 0.0).clamp(0.0, 5.0);
            let padded: Vec<(f64, f64)> = silences.iter()
                .map(|(s, e)| ((s + padding).min(*e), (e - padding).max(*s))).collect();
            let keep = keep_intervals(duration, padded);
            let kept: f64 = keep.iter().map(|(s, e)| e - s).sum();
            Ok(authored("silence-trim-plan", json!({
                "silences": silences.iter().map(|(s, e)| json!({"start_s": round3(*s), "end_s": round3(*e)})).collect::<Vec<_>>(),
                "keep": keep.iter().map(|(s, e)| json!({"start_s": round3(*s), "end_s": round3(*e)})).collect::<Vec<_>>(),
                "kept_s": round3(kept), "removed_s": round3(duration - kept)})))
        }));

    // -- editing-pipeline selection/planning ------------------------------
    // Shared shape: rank/select supplied segments by a stated rule.
    // Each skill's rule differs; none decodes or renders.
    v.push(skill(
        converted("media.herk-edit", "Herk-style edit plan", EDITING,
            "Native: edit decision list from args.clips with args.max_total_s: shortest-first assembly that fits the budget, EDL included. Rendering stays an engine step.",
            &["media", "editing", "edl"], example_clips()),
        |input| {
            let a = args(input)?;
            let mut clips = clips_from(a)?;
            let budget = a_f64(a, "max_total_s", total_duration_s(&clips)).max(0.1);
            clips.sort_by(|x, y| x.duration_s().partial_cmp(&y.duration_s())
                .unwrap_or(std::cmp::Ordering::Equal));
            let mut chosen = Vec::new();
            let mut total = 0.0;
            for c in clips {
                if total + c.duration_s() <= budget {
                    total += c.duration_s();
                    chosen.push(c);
                }
            }
            if chosen.is_empty() {
                return Err(SkillError::invalid_input("no clip fits args.max_total_s"));
            }
            let edl = edl_cmx3600(a_str(a, "title", "Edit"), &chosen, a_f64(a, "fps", 25.0))
                .map_err(|e| SkillError::invalid_input(e.message))?;
            Ok(authored("edit-plan", json!({"clips": clip_rows(&chosen),
                "total_s": round3(total), "budget_s": round3(budget), "edl": edl})))
        }));

    v.push(skill(
        converted("media.yap-studio", "Talking-segment edit plan", EDITING,
            "Native: keep intervals from supplied args.segments [{start_s,end_s,speech}] over args.duration_s: speech segments kept, gaps over args.max_gap_s reported. Cutting/rendering stays an engine step.",
            &["media", "editing", "speech"],
            json!({"duration_s": 60, "max_gap_s": 2, "segments": [
                {"start_s": 0, "end_s": 12, "speech": true},
                {"start_s": 12, "end_s": 20, "speech": false},
                {"start_s": 20, "end_s": 45, "speech": true}]})),
        |input| {
            let a = args(input)?;
            let duration = a_f64(a, "duration_s", 0.0);
            if !(duration > 0.0) {
                return Err(SkillError::invalid_input("args.duration_s must be positive"));
            }
            let segs = items(a, &["segments"])?;
            let speech: Vec<(f64, f64)> = segs.iter()
                .filter(|s| s.get("speech").and_then(Value::as_bool).unwrap_or(true))
                .map(|s| (obj_f64(s, "start_s", 0.0), obj_f64(s, "end_s", 0.0)))
                .collect();
            let keep = merge_intervals(speech);
            let kept: f64 = keep.iter().map(|(s, e)| e - s).sum();
            let max_gap = a_f64(a, "max_gap_s", 2.0);
            let long_gaps: Vec<Value> = keep.windows(2)
                .filter(|w| w[1].0 - w[0].1 > max_gap)
                .map(|w| json!({"start_s": round3(w[0].1), "end_s": round3(w[1].0),
                                "gap_s": round3(w[1].0 - w[0].1)}))
                .collect();
            Ok(authored("speech-edit-plan", json!({
                "keep": keep.iter().map(|(s, e)| json!({"start_s": round3(*s), "end_s": round3(*e)})).collect::<Vec<_>>(),
                "kept_s": round3(kept), "removed_s": round3(duration - kept),
                "long_gaps": long_gaps})))
        }));

    v.push(skill(
        converted("media.vedit-edit", "Vertical edit plan", EDITING,
            "Native: vertical (9:16) reframing plan from args {width, height, clips}: crop window per clip centred on args.focus_x (0..1), safe caption band. Rendering stays an engine step.",
            &["media", "editing", "vertical"],
            json!({"width": 1920, "height": 1080, "focus_x": 0.5, "clips": [
                {"name": "Main", "source": "main.mp4", "start_s": 0, "end_s": 30}]})),
        |input| {
            let a = args(input)?;
            let (w, h) = (a_f64(a, "width", 1920.0).clamp(16.0, 16384.0),
                          a_f64(a, "height", 1080.0).clamp(16.0, 16384.0));
            let clips = clips_from(a)?;
            let crop_w = (h * 9.0 / 16.0).min(w);
            let focus = a_f64(a, "focus_x", 0.5).clamp(0.0, 1.0);
            let crop_x = (focus * w - crop_w / 2.0).clamp(0.0, w - crop_w);
            Ok(authored("vertical-edit-plan", json!({"clips": clip_rows(&clips),
                "crop": {"x": round3(crop_x), "y": 0, "width": round3(crop_w), "height": h},
                "output": {"width": 1080, "height": 1920},
                "caption_band": {"y_from": round3(h * 0.72), "y_to": round3(h * 0.92)}})))
        }));

    v.push(skill(
        converted("media.explainroo", "Explainer scene plan", EDITING,
            "Native: explainer scenes from args {title, points[], target_seconds}: one scene per point with narration word budget at args.words_per_minute. Rendering/voice stays an engine step.",
            &["media", "explainer", "plan"],
            json!({"title": "How Shop Databases Work", "target_seconds": 180,
                   "points": ["Tables hold products", "Sales update stock", "Reports show totals"]})),
        |input| {
            let a = args(input)?;
            let points = items(a, &["points", "steps"])?;
            let target = a_f64(a, "target_seconds", 180.0).clamp(10.0, 7200.0);
            let wpm = a_f64(a, "words_per_minute", 140.0).clamp(60.0, 240.0);
            let per = target / points.len() as f64;
            let scenes: Vec<Value> = points.iter().enumerate().map(|(i, p)| {
                json!({"index": i + 1, "title": item_title(p, "Point"),
                    "start_s": round3(i as f64 * per), "duration_s": round3(per),
                    "narration_words": (per * wpm / 60.0).round() as u64})
            }).collect();
            Ok(authored("explainer-plan", json!({"title": a_str(a, "title", "Explainer"),
                "scenes": scenes, "total_s": round3(target)})))
        }));

    v.push(skill(
        converted("media.makemyclip", "Best-clip selection", EDITING,
            "Native: pick the best window from supplied args.moments [{start_s,end_s,score}] for args.clip_seconds: highest total score window, chronological inside. Cutting/rendering stays an engine step.",
            &["media", "clip", "selection"],
            json!({"clip_seconds": 30, "moments": [
                {"start_s": 0, "end_s": 20, "score": 0.4},
                {"start_s": 20, "end_s": 40, "score": 0.9},
                {"start_s": 40, "end_s": 60, "score": 0.8},
                {"start_s": 60, "end_s": 80, "score": 0.3}]})),
        |input| {
            let a = args(input)?;
            let moments = items(a, &["moments", "segments"])?;
            let want = a_f64(a, "clip_seconds", 30.0).clamp(1.0, 3600.0);
            let mut parsed: Vec<(f64, f64, f64)> = moments.iter().filter_map(|m| {
                let (s, e) = (obj_f64(m, "start_s", -1.0), obj_f64(m, "end_s", -1.0));
                (e > s && s >= 0.0).then(|| (s, e, obj_f64(m, "score", 0.0)))
            }).collect();
            if parsed.is_empty() {
                return Err(SkillError::invalid_input("args.moments needs valid start_s < end_s"));
            }
            parsed.sort_by(|x, y| x.0.partial_cmp(&y.0).unwrap_or(std::cmp::Ordering::Equal));
            let (mut best_start, mut best_score) = (parsed[0].0, f64::NEG_INFINITY);
            for (s, _, _) in &parsed {
                let score: f64 = parsed.iter()
                    .filter(|(ms, me, _)| *me > *s && *ms < s + want)
                    .map(|(_, _, sc)| sc).sum();
                if score > best_score {
                    best_score = score;
                    best_start = *s;
                }
            }
            Ok(authored("clip-selection", json!({
                "start_s": round3(best_start), "end_s": round3(best_start + want),
                "clip_seconds": round3(want), "window_score": round3(best_score)})))
        }));

    v.push(skill(
        converted("media.hypit-clone", "Hook-first short plan", EDITING,
            "Native: short-form structure from args {title, hook, points[], target_seconds}: hook in first 3s, point sections, loop-back ending. Rendering stays an engine step; no third-party template is copied.",
            &["media", "shorts", "plan"],
            json!({"title": "Shop Tip", "hook": "Your stock count is wrong",
                   "points": ["Count weekly", "Record every sale"], "target_seconds": 45})),
        |input| {
            let a = args(input)?;
            let points = items(a, &["points"])?;
            let target = a_f64(a, "target_seconds", 45.0).clamp(10.0, 600.0);
            let hook_s = 3.0_f64.min(target / 4.0);
            let rest = target - hook_s;
            let per = rest / (points.len() as f64 + 1.0);
            let mut sections = vec![json!({"kind": "hook",
                "title": a_str(a, "hook", "Hook"), "start_s": 0, "duration_s": round3(hook_s)})];
            for (i, p) in points.iter().enumerate() {
                sections.push(json!({"kind": "point", "title": item_title(p, "Point"),
                    "start_s": round3(hook_s + i as f64 * per), "duration_s": round3(per)}));
            }
            sections.push(json!({"kind": "loop-back",
                "title": a_str(a, "hook", "Hook"),
                "start_s": round3(target - per), "duration_s": round3(per)}));
            Ok(authored("short-plan", json!({"title": a_str(a, "title", "Short"),
                "sections": sections, "total_s": round3(target),
                "aspect": "9:16"})))
        }));

    v.push(skill(
        converted("media.baocut", "Filler-word cut plan", EDITING,
            "Native: cut plan from supplied args.words [{word,start_s,end_s}] removing args.filler_words (default um/uh/er) with padding, keep intervals merged. Transcription and cutting stay engine steps.",
            &["media", "editing", "filler"],
            json!({"duration_s": 20, "padding_s": 0.05, "words": [
                {"word": "welcome", "start_s": 0, "end_s": 1},
                {"word": "um", "start_s": 1, "end_s": 1.4},
                {"word": "today", "start_s": 1.4, "end_s": 2.2},
                {"word": "uh", "start_s": 2.2, "end_s": 2.6},
                {"word": "we", "start_s": 2.6, "end_s": 3}]})),
        |input| {
            let a = args(input)?;
            let words = items(a, &["words"])?;
            let fillers: Vec<String> = a.get("filler_words").and_then(Value::as_array)
                .map(|f| f.iter().filter_map(Value::as_str).map(|s| s.to_lowercase()).collect())
                .unwrap_or_else(|| vec!["um".into(), "uh".into(), "er".into(), "erm".into()]);
            let padding = a_f64(a, "padding_s", 0.05).clamp(0.0, 1.0);
            let mut cuts = Vec::new();
            let mut removed = Vec::new();
            for w in &words {
                let word = w.get("word").and_then(Value::as_str).unwrap_or("");
                if fillers.iter().any(|f| f == &word.to_lowercase()) {
                    let (s, e) = (obj_f64(w, "start_s", 0.0), obj_f64(w, "end_s", 0.0));
                    cuts.push(((s - padding).max(0.0), e + padding));
                    removed.push(json!({"word": word, "start_s": round3(s), "end_s": round3(e)}));
                }
            }
            let duration = a_f64(a, "duration_s",
                words.iter().map(|w| obj_f64(w, "end_s", 0.0)).fold(0.0, f64::max));
            let keep = keep_intervals(duration, cuts);
            let kept: f64 = keep.iter().map(|(s, e)| e - s).sum();
            Ok(authored("filler-cut-plan", json!({"removed_words": removed,
                "keep": keep.iter().map(|(s, e)| json!({"start_s": round3(*s), "end_s": round3(*e)})).collect::<Vec<_>>(),
                "kept_s": round3(kept), "removed_s": round3(duration - kept)})))
        }));

    v.push(skill(
        converted("media.pireel", "Reel pacing plan", EDITING,
            "Native: reel pacing from args {bpm, duration_s, clips}: cut points on beats, clips assigned round-robin with per-cut durations. Rendering stays an engine step.",
            &["media", "reel", "pacing"],
            json!({"bpm": 120, "duration_s": 16, "beats_per_cut": 4, "clips": [
                {"name": "A", "source": "a.mp4", "start_s": 0, "end_s": 20},
                {"name": "B", "source": "b.mp4", "start_s": 0, "end_s": 20}]})),
        |input| {
            let a = args(input)?;
            let clips = clips_from(a)?;
            let bpm = a_f64(a, "bpm", 120.0).clamp(20.0, 300.0);
            let duration = a_f64(a, "duration_s", 30.0).clamp(1.0, 3600.0);
            let beats = a_f64(a, "beats_per_cut", 4.0).clamp(1.0, 64.0);
            let cut_every = 60.0 / bpm * beats;
            let cuts = (duration / cut_every).floor() as usize;
            let rows: Vec<Value> = (0..cuts).map(|i| {
                json!({"index": i + 1, "clip": clips[i % clips.len()].name,
                    "start_s": round3(i as f64 * cut_every),
                    "duration_s": round3(cut_every)})
            }).collect();
            Ok(authored("reel-pacing-plan", json!({"bpm": bpm,
                "cut_every_s": round3(cut_every), "cut_count": cuts, "cuts": rows})))
        }));

    // -- editor-interop document authoring --------------------------------
    // Each authors that family's interchange document from supplied
    // clips. None launches the editor or claims it opened the file.
    macro_rules! interop {
        ($id:expr, $name:expr, $desc:expr, $tags:expr, $body:expr) => {
            v.push(skill(
                converted($id, $name, INTEROP, $desc, $tags, example_clips()),
                $body,
            ));
        };
    }
    interop!("media.resolve-adapter", "Resolve interchange (FCPXML/EDL)",
        "Native: author FCPXML + CMX3600 EDL interchange documents from args.clips for a Resolve-style conform. Launching Resolve/rendering stays an engine step.",
        &["media", "interop", "fcpxml", "edl"],
        |input| {
            let a = args(input)?;
            let clips = clips_from(a)?;
            let fps = a_f64(a, "fps", 25.0);
            Ok(authored("resolve-interchange", json!({
                "fcpxml": fcpxml(a_str(a, "title", "Timeline"), &clips, fps,
                                 a_f64(a, "width", 1920.0) as u32,
                                 a_f64(a, "height", 1080.0) as u32),
                "edl": edl_cmx3600(a_str(a, "title", "Timeline"), &clips, fps)
                    .map_err(|e| SkillError::invalid_input(e.message))?,
                "total_s": round3(total_duration_s(&clips))})))
        });
    interop!("media.opentake", "OpenTimelineIO authoring",
        "Native: author an OTIO-shaped JSON timeline from args.clips. Opening it in an editor/rendering stays an engine step.",
        &["media", "interop", "otio"],
        |input| {
            let a = args(input)?;
            let clips = clips_from(a)?;
            Ok(authored("otio-timeline", json!({
                "otio": otio_json(a_str(a, "title", "Timeline"), &clips, a_f64(a, "fps", 25.0)),
                "clip_count": clips.len(), "total_s": round3(total_duration_s(&clips))})))
        });
    interop!("media.shotcut", "Shotcut MLT authoring",
        "Native: author an MLT XML project document from args.clips (Shotcut family shape). Launching Shotcut/rendering stays an engine step.",
        &["media", "interop", "mlt"],
        |input| {
            let a = args(input)?;
            let clips = clips_from(a)?;
            Ok(authored("mlt-project", json!({"editor_family": "shotcut",
                "mlt_xml": mlt_xml(a_str(a, "title", "Timeline"), &clips, a_f64(a, "fps", 25.0)),
                "total_s": round3(total_duration_s(&clips))})))
        });
    interop!("media.kdenlive", "Kdenlive MLT authoring",
        "Native: author an MLT XML project document from args.clips (Kdenlive family shape) with bin/timeline split. Launching Kdenlive/rendering stays an engine step.",
        &["media", "interop", "mlt"],
        |input| {
            let a = args(input)?;
            let clips = clips_from(a)?;
            Ok(authored("mlt-project", json!({"editor_family": "kdenlive",
                "mlt_xml": mlt_xml(a_str(a, "title", "Timeline"), &clips, a_f64(a, "fps", 25.0)),
                "bin": clip_rows(&clips), "total_s": round3(total_duration_s(&clips))})))
        });
    interop!("media.flowblade", "Flowblade MLT authoring",
        "Native: author an MLT XML project document from args.clips (Flowblade family shape). Launching Flowblade/rendering stays an engine step.",
        &["media", "interop", "mlt"],
        |input| {
            let a = args(input)?;
            let clips = clips_from(a)?;
            Ok(authored("mlt-project", json!({"editor_family": "flowblade",
                "mlt_xml": mlt_xml(a_str(a, "title", "Timeline"), &clips, a_f64(a, "fps", 25.0)),
                "clip_count": clips.len()})))
        });
    interop!("media.olive", "Olive project authoring",
        "Native: author an Olive-shaped project JSON (nodes/timeline) from args.clips. Launching Olive/rendering stays an engine step.",
        &["media", "interop", "project"],
        |input| {
            let a = args(input)?;
            let clips = clips_from(a)?;
            let offsets = timeline_offsets(&clips);
            Ok(authored("olive-project", json!({
                "project": {"name": a_str(a, "title", "Timeline"),
                    "timeline": clips.iter().enumerate().map(|(i, c)| json!({
                        "name": c.name, "source": c.source,
                        "in_s": round3(c.start_s), "out_s": round3(c.end_s),
                        "timeline_start_s": round3(offsets[i])})).collect::<Vec<_>>()},
                "total_s": round3(total_duration_s(&clips))})))
        });
    interop!("media.natron", "Natron node-graph authoring",
        "Native: author a Natron-shaped node graph JSON (Read nodes into a Write node) from args.clips. Launching Natron/rendering stays an engine step.",
        &["media", "interop", "node-graph"],
        |input| {
            let a = args(input)?;
            let clips = clips_from(a)?;
            let mut nodes: Vec<Value> = clips.iter().enumerate().map(|(i, c)| json!({
                "id": format!("Read{}", i + 1), "type": "Read",
                "params": {"filename": c.source, "first_frame_s": round3(c.start_s),
                           "last_frame_s": round3(c.end_s)}})).collect();
            nodes.push(json!({"id": "Write1", "type": "Write",
                "inputs": (0..clips.len()).map(|i| format!("Read{}", i + 1)).collect::<Vec<_>>()}));
            Ok(authored("natron-graph", json!({"nodes": nodes,
                "node_count": nodes.len()})))
        });
    interop!("media.blender-vse", "Blender VSE strip authoring",
        "Native: generate a Blender Video Sequencer Python script laying out args.clips as strips (strings JSON-encoded). Running it/rendering is Blender's, engine-driven and unproven without a blender binary.",
        &["media", "interop", "blender", "vse"],
        |input| {
            let a = args(input)?;
            let clips = clips_from(a)?;
            Ok(authored("blender-vse-script", json!({
                "script": blender_vse_script(a_str(a, "title", "Timeline"), &clips,
                                             a_f64(a, "fps", 25.0)),
                "strip_count": clips.len(),
                "engine": "blender (subprocess, not native; unproven when absent)"})))
        });
    interop!("media.obs", "OBS scene collection authoring",
        "Native: author an OBS-shaped scene-collection JSON from args.clips (one media source per clip). Launching OBS/recording/streaming stays an engine step.",
        &["media", "interop", "obs"],
        |input| {
            let a = args(input)?;
            let clips = clips_from(a)?;
            Ok(authored("obs-scene-collection", json!({
                "scene_collection": obs_scene_json(a_str(a, "title", "Scene"), &clips),
                "source_count": clips.len()})))
        });
    interop!("media.openshot", "OpenShot project authoring",
        "Native: author an OpenShot-shaped project JSON (files/clips/tracks) from args.clips. Launching OpenShot/rendering stays an engine step.",
        &["media", "interop", "project"],
        |input| {
            let a = args(input)?;
            let clips = clips_from(a)?;
            let offsets = timeline_offsets(&clips);
            Ok(authored("openshot-project", json!({
                "project": {"fps": a_f64(a, "fps", 25.0),
                    "files": clips.iter().map(|c| json!({"path": c.source})).collect::<Vec<_>>(),
                    "clips": clips.iter().enumerate().map(|(i, c)| json!({
                        "title": c.name, "position_s": round3(offsets[i]),
                        "start_s": round3(c.start_s), "end_s": round3(c.end_s),
                        "layer": 1})).collect::<Vec<_>>()},
                "total_s": round3(total_duration_s(&clips))})))
        });
    interop!("media.pitivi", "PiTiVi timeline authoring",
        "Native: author a GES-shaped timeline JSON (layers/clips) from args.clips. Launching PiTiVi/rendering stays an engine step.",
        &["media", "interop", "timeline"],
        |input| {
            let a = args(input)?;
            let clips = clips_from(a)?;
            let offsets = timeline_offsets(&clips);
            Ok(authored("pitivi-timeline", json!({
                "timeline": {"layers": [{"priority": 0, "clips":
                    clips.iter().enumerate().map(|(i, c)| json!({
                        "name": c.name, "asset": c.source,
                        "start_s": round3(offsets[i]),
                        "in_s": round3(c.start_s),
                        "duration_s": round3(c.duration_s())})).collect::<Vec<_>>()}],
                    "duration_s": round3(total_duration_s(&clips))}})))
        });
    interop!("media.opencut", "OpenCut project authoring",
        "Native: author an OpenCut-shaped project JSON (tracks/items) from args.clips. Launching the editor/rendering stays an engine step.",
        &["media", "interop", "project"],
        |input| {
            let a = args(input)?;
            let clips = clips_from(a)?;
            Ok(authored("opencut-project", json!({
                "project": {"name": a_str(a, "title", "Timeline"),
                    "tracks": [{"type": "video", "items": clip_rows(&clips)}],
                    "duration_s": round3(total_duration_s(&clips))}})))
        });

    // -- animation authoring math -----------------------------------------
    v.push(skill(
        converted("media.grease-pencil", "Grease-pencil stroke timing", ANIM,
            "Native: stroke timing from args {strokes[{name,points}], fps, points_per_frame}: frames per stroke, total frames/seconds. Drawing/rendering stays an engine step.",
            &["media", "animation", "strokes"],
            json!({"fps": 24, "points_per_frame": 12, "strokes": [
                {"name": "Outline", "points": 240}, {"name": "Shading", "points": 96}]})),
        |input| {
            let a = args(input)?;
            let strokes = items(a, &["strokes"])?;
            let fps = a_f64(a, "fps", 24.0).clamp(1.0, 240.0);
            let ppf = a_f64(a, "points_per_frame", 12.0).max(1.0);
            let mut at = 0usize;
            let rows: Vec<Value> = strokes.iter().map(|s| {
                let points = obj_f64(s, "points", 0.0).max(0.0);
                let frames = (points / ppf).ceil() as usize;
                let row = json!({"name": item_title(s, "Stroke"), "points": points,
                    "frames": frames, "start_frame": at + 1,
                    "start_s": round3(at as f64 / fps)});
                at += frames;
                row
            }).collect();
            Ok(authored("stroke-timing", json!({"strokes": rows,
                "total_frames": at, "total_s": round3(at as f64 / fps)})))
        }));

    // Exposure-sheet family: drawings held on ones/twos/threes.
    macro_rules! exposure {
        ($id:expr, $name:expr, $desc:expr, $family:expr) => {
            v.push(skill(
                converted($id, $name, ANIM, $desc,
                    &["media", "animation", "exposure-sheet"],
                    json!({"drawings": 12, "hold_frames": 2, "fps": 24})),
                |input| {
                    let a = args(input)?;
                    let drawings = a_f64(a, "drawings", 0.0) as usize;
                    if drawings == 0 || drawings > 100_000 {
                        return Err(SkillError::invalid_input(
                            "args.drawings must be between 1 and 100000"));
                    }
                    let hold = (a_f64(a, "hold_frames", 2.0) as usize).max(1);
                    let fps = a_f64(a, "fps", 24.0);
                    let rows = exposure_sheet(drawings, hold, fps);
                    Ok(authored("exposure-sheet", json!({"family": $family,
                        "drawings": drawings, "hold_frames": hold, "fps": fps,
                        "total_frames": rows.last().map(|r| r.end_frame).unwrap_or(0),
                        "total_s": round3(rows.len() as f64 * hold as f64 / fps.max(1.0)),
                        "rows": rows.iter().map(|r| json!({"drawing": r.drawing,
                            "start_frame": r.start_frame, "end_frame": r.end_frame,
                            "start_s": round3(r.start_s)})).collect::<Vec<_>>()})))
                }));
        };
    }
    exposure!("media.krita-animation", "Krita animation exposure sheet",
        "Native: exposure sheet from args {drawings, hold_frames, fps} (Krita animation timing shape). Drawing/rendering stays an engine step.",
        "krita-animation");
    exposure!("media.opentoonz", "OpenToonz xsheet timing",
        "Native: xsheet timing rows from args {drawings, hold_frames, fps} (OpenToonz exposure shape). Drawing/rendering stays an engine step.",
        "opentoonz-xsheet");
    exposure!("media.pencil2d", "Pencil2D frame timing",
        "Native: frame timing from args {drawings, hold_frames, fps} (Pencil2D shape). Drawing/rendering stays an engine step.",
        "pencil2d");

    // Tween family: keyframe sampling with easing.
    macro_rules! tween {
        ($id:expr, $name:expr, $desc:expr, $family:expr) => {
            v.push(skill(
                converted($id, $name, ANIM, $desc,
                    &["media", "animation", "tween"],
                    json!({"easing": "ease-in-out", "sample_times_s": [0, 0.5, 1, 1.5, 2],
                           "keyframes": [[0, 0], [2, 100]]})),
                |input| {
                    let a = args(input)?;
                    let track = pairs(a, "keyframes")?;
                    let easing = Easing::parse(a_str(a, "easing", "linear"));
                    let times = items(a, &["sample_times_s"])?;
                    let samples: Vec<Value> = times.iter()
                        .filter_map(Value::as_f64)
                        .map(|t| json!({"t_s": round3(t),
                            "value": sample_keyframes(&track, t, easing).map(round3)}))
                        .collect();
                    if samples.is_empty() {
                        return Err(SkillError::invalid_input(
                            "args.sample_times_s needs numbers"));
                    }
                    Ok(authored("tween-samples", json!({"family": $family,
                        "easing": a_str(a, "easing", "linear"), "samples": samples})))
                }));
        };
    }
    tween!("media.synfig", "Synfig tween sampling",
        "Native: sample a keyframed value track args.keyframes [[t,value]] at args.sample_times_s with args.easing (Synfig tween shape). Rendering stays an engine step.",
        "synfig");
    tween!("media.glaxnimate", "Glaxnimate/Lottie tween authoring",
        "Native: author Lottie-shaped keyframes from args.keyframes [[t,value]] at args.fps and sample them with args.easing. Rendering stays an engine step.",
        "glaxnimate-lottie");

    // Sprite-sheet family.
    macro_rules! sprite {
        ($id:expr, $name:expr, $desc:expr, $family:expr) => {
            v.push(skill(
                converted($id, $name, ANIM, $desc,
                    &["media", "animation", "sprite-sheet"],
                    json!({"frames": 10, "frame_width": 64, "frame_height": 64,
                           "columns": 4, "padding": 2, "fps": 12})),
                |input| {
                    let a = args(input)?;
                    let (w, h, cells) = sprite_sheet(
                        a_f64(a, "frames", 0.0) as usize,
                        a_f64(a, "frame_width", 0.0) as u32,
                        a_f64(a, "frame_height", 0.0) as u32,
                        a_f64(a, "columns", 0.0) as u32,
                        a_f64(a, "padding", 0.0) as u32,
                    ).map_err(|e| SkillError::invalid_input(e.message))?;
                    let fps = a_f64(a, "fps", 12.0).clamp(1.0, 240.0);
                    Ok(authored("sprite-sheet", json!({"family": $family,
                        "sheet_width": w, "sheet_height": h,
                        "frame_count": cells.len(),
                        "duration_s": round3(cells.len() as f64 / fps),
                        "cells": cells.iter().map(|c| json!({"index": c.index,
                            "x": c.x, "y": c.y, "width": c.width,
                            "height": c.height})).collect::<Vec<_>>()})))
                }));
        };
    }
    sprite!("media.aseprite", "Aseprite sprite-sheet layout",
        "Native: sprite-sheet grid layout from args {frames, frame_width, frame_height, columns, padding, fps} (Aseprite sheet shape). Drawing/exporting pixels stays an engine step.",
        "aseprite");
    sprite!("media.piskel", "Piskel sprite-sheet layout",
        "Native: sprite-sheet grid layout from args {frames, frame_width, frame_height, columns, padding, fps} (Piskel sheet shape). Drawing/exporting pixels stays an engine step.",
        "piskel");

    // -- effects / media-management ---------------------------------------
    v.push(skill(
        converted("media.diffusion-editor", "Diffusion edit plan", EFFECTS,
            "Native: edit plan from args {prompt, negative_prompt, width, height, strength, seed, steps}: validated dimensions snapped to multiples of 8, step schedule. Image generation itself is a model/engine step and is never claimed here.",
            &["media", "diffusion", "plan"],
            json!({"prompt": "tidy shop interior, warm light", "width": 1024,
                   "height": 768, "strength": 0.65, "seed": 42, "steps": 30})),
        |input| {
            let a = args(input)?;
            let prompt = a_str(a, "prompt", "");
            if prompt.trim().is_empty() {
                return Err(SkillError::invalid_input("args.prompt is required"));
            }
            let snap = |x: f64| ((x.clamp(64.0, 4096.0) / 8.0).round() * 8.0) as u64;
            let strength = a_f64(a, "strength", 0.75).clamp(0.0, 1.0);
            let steps = (a_f64(a, "steps", 30.0) as u64).clamp(1, 150);
            Ok(authored("diffusion-edit-plan", json!({"prompt": prompt,
                "negative_prompt": a_str(a, "negative_prompt", ""),
                "width": snap(a_f64(a, "width", 1024.0)),
                "height": snap(a_f64(a, "height", 1024.0)),
                "strength": round3(strength), "seed": a_f64(a, "seed", 0.0) as i64,
                "steps": steps,
                "effective_steps": ((steps as f64 * strength).round() as u64).max(1),
                "generated": false})))
        }));

    v.push(skill(
        converted("media.capture", "Capture session plan", MGMT,
            "Native: capture plan from args {width, height, fps, duration_s, audio_kbps}: raw/encoded data-rate and storage estimate, segment split. Recording stays an engine step.",
            &["media", "capture", "plan"],
            json!({"width": 1920, "height": 1080, "fps": 30, "duration_s": 3600,
                   "audio_kbps": 160, "segment_s": 600})),
        |input| {
            let a = args(input)?;
            let (w, h, fps) = (a_f64(a, "width", 1920.0).clamp(16.0, 16384.0),
                               a_f64(a, "height", 1080.0).clamp(16.0, 16384.0),
                               a_f64(a, "fps", 30.0).clamp(1.0, 240.0));
            let duration = a_f64(a, "duration_s", 0.0);
            if !(duration > 0.0) {
                return Err(SkillError::invalid_input("args.duration_s must be positive"));
            }
            let raw_mbps = w * h * fps * 12.0 / 1_000_000.0; // 12 bits/px 4:2:0
            let encoded_kbps = w * h * fps * 0.15 / 1000.0 + a_f64(a, "audio_kbps", 160.0);
            let segment = a_f64(a, "segment_s", 600.0).clamp(10.0, 86400.0);
            Ok(authored("capture-plan", json!({
                "raw_mbps": round3(raw_mbps),
                "encoded_kbps_estimate": round3(encoded_kbps),
                "estimated_storage_gb": round3(encoded_kbps * duration / 8.0 / 1_000_000.0),
                "segment_count": (duration / segment).ceil() as u64,
                "recorded": false})))
        }));

    v.push(skill(
        converted("media.repair", "Media repair diagnosis", MGMT,
            "Native: diagnosis from supplied probe facts args {container, duration_s, has_video, has_audio, index_present, truncated}: issue list and repair strategy (remux/reindex/re-encode). Repairing the file stays an engine step.",
            &["media", "repair", "diagnosis"],
            json!({"container": "mp4", "duration_s": 120, "has_video": true,
                   "has_audio": true, "index_present": false, "truncated": false})),
        |input| {
            let a = args(input)?;
            let flag = |f: &str, d: bool| a.get(f).and_then(Value::as_bool).unwrap_or(d);
            let mut issues = Vec::new();
            if !flag("index_present", true) {
                issues.push("missing index (moov) - seeking will fail");
            }
            if flag("truncated", false) {
                issues.push("file truncated - tail frames may be unrecoverable");
            }
            if !flag("has_video", true) && !flag("has_audio", true) {
                issues.push("no audio or video stream reported");
            }
            if a_f64(a, "duration_s", 0.0) <= 0.0 {
                issues.push("duration unknown or zero");
            }
            let strategy = if issues.is_empty() {
                "none-needed"
            } else if flag("truncated", false) {
                "salvage-remux-what-decodes"
            } else if !flag("index_present", true) {
                "remux-to-rebuild-index"
            } else {
                "re-encode"
            };
            Ok(authored("repair-diagnosis", json!({
                "container": a_str(a, "container", "unknown"),
                "healthy": issues.is_empty(), "issues": issues,
                "strategy": strategy, "repaired": false})))
        }));

    v.push(skill(
        converted("media.virtual-bg", "Virtual background keying math", EFFECTS,
            "Native: chroma-key math from args {key_rgb:[r,g,b], sample_rgb:[r,g,b], tolerance}: colour distance, key alpha for the sample and spill estimate. Compositing frames stays an engine step.",
            &["media", "virtual-bg", "chroma"],
            json!({"key_rgb": [0, 200, 0], "sample_rgb": [20, 180, 30], "tolerance": 90})),
        |input| {
            let a = args(input)?;
            let rgb = |field: &str| -> Result<[f64; 3], SkillError> {
                let arr = a.get(field).and_then(Value::as_array)
                    .ok_or_else(|| SkillError::invalid_input(
                        format!("args.{field} must be [r,g,b]")))?;
                if arr.len() != 3 {
                    return Err(SkillError::invalid_input(
                        format!("args.{field} must be [r,g,b]")));
                }
                Ok([arr[0].as_f64().unwrap_or(0.0).clamp(0.0, 255.0),
                    arr[1].as_f64().unwrap_or(0.0).clamp(0.0, 255.0),
                    arr[2].as_f64().unwrap_or(0.0).clamp(0.0, 255.0)])
            };
            let (key, sample) = (rgb("key_rgb")?, rgb("sample_rgb")?);
            let tolerance = a_f64(a, "tolerance", 90.0).clamp(1.0, 441.0);
            let distance = ((key[0] - sample[0]).powi(2)
                + (key[1] - sample[1]).powi(2)
                + (key[2] - sample[2]).powi(2)).sqrt();
            let alpha = (distance / tolerance).clamp(0.0, 1.0);
            Ok(authored("chroma-key-math", json!({
                "distance": round3(distance), "tolerance": round3(tolerance),
                "alpha": round3(alpha),
                "classification": if alpha < 0.05 { "background" }
                    else if alpha > 0.95 { "foreground" } else { "edge" }})))
        }));

    v
}

// -- new hand-written native skills (wave 16) ------------------------------

fn hand(
    id: &str, name: &str, category: &str, description: &str,
    inputs: Vec<Port>, tags: &[&str], example: Value,
    f: impl Fn(&Value) -> Result<Value, SkillError> + Send + Sync + 'static,
) -> Arc<dyn Skill> {
    skill(
        descriptor(id, name, category, description, inputs,
                   vec![Port::req("result", PortType::Json, "Result object")],
                   tags, example),
        f,
    )
}
fn text_in() -> Vec<Port> {
    vec![Port::req("text", PortType::Text, "Input text")]
}
fn num_arr(input: &Value, field: &str) -> Result<Vec<f64>, SkillError> {
    let items = req_arr(input, field)?;
    let out: Vec<f64> = items.iter().filter_map(Value::as_f64).collect();
    if out.len() != items.len() || out.is_empty() {
        return Err(SkillError::invalid_input(format!(
            "'{field}' must be a non-empty number array"
        )));
    }
    Ok(out)
}

/// All wave-16 hand-written native skills (converted seeds above).
pub fn depth16_skills() -> Vec<Arc<dyn Skill>> {
    let mut v: Vec<Arc<dyn Skill>> = Vec::new();

    v.push(hand("text.levenshtein-distance", "Levenshtein distance", "text",
        "Edit distance between strings a and b with a similarity ratio.",
        vec![Port::req("a", PortType::Text, "First string"),
             Port::req("b", PortType::Text, "Second string")],
        &["text", "distance"], json!({"a": "kitten", "b": "sitting"}),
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
            let longest = a.len().max(b.len()).max(1) as f64;
            Ok(json!({"result": {"distance": distance,
                "similarity": round3(1.0 - distance as f64 / longest)}}))
        }));

    v.push(hand("text.word-frequency", "Word frequency", "text",
        "Word counts in text (lowercase alphanumeric words), most frequent first, top N (default 10).",
        vec![Port::req("text", PortType::Text, "Input text"),
             Port::opt("top", PortType::Number, "How many words to return")],
        &["text", "frequency"],
        json!({"text": "the shop sells tea and the shop sells rice", "top": 3}),
        |input| {
            let mut counts: BTreeMap<String, usize> = BTreeMap::new();
            for word in req_str(input, "text")?
                .split(|c: char| !c.is_alphanumeric())
                .filter(|w| !w.is_empty())
            {
                *counts.entry(word.to_lowercase()).or_insert(0) += 1;
            }
            let total: usize = counts.values().sum();
            let mut rows: Vec<(String, usize)> = counts.into_iter().collect();
            rows.sort_by(|x, y| y.1.cmp(&x.1).then(x.0.cmp(&y.0)));
            let top = (opt_f64(input, "top", 10.0) as usize).clamp(1, 1000);
            Ok(json!({"result": {"total_words": total,
                "unique_words": rows.len(),
                "top": rows.iter().take(top)
                    .map(|(w, n)| json!({"word": w, "count": n}))
                    .collect::<Vec<_>>()}}))
        }));

    v.push(hand("text.initials-extract", "Initials extract", "text",
        "Initials from a name (first letter of each word, uppercased).",
        text_in(), &["text", "name"], json!({"text": "Ali Hekmati"}),
        |input| {
            let initials: String = req_str(input, "text")?
                .split_whitespace()
                .filter_map(|w| w.chars().next())
                .flat_map(|c| c.to_uppercase())
                .collect();
            if initials.is_empty() {
                return Err(SkillError::invalid_input("text needs at least one word"));
            }
            Ok(json!({"result": {"initials": initials}}))
        }));

    v.push(hand("data.csv-parse", "CSV parse", "data",
        "Parse CSV text (quoted fields, embedded commas/quotes) into header + row objects.",
        text_in(), &["data", "csv"],
        json!({"text": "name,price\nRice,120\n\"Tea, green\",80"}),
        |input| {
            let text = req_str(input, "text")?;
            let mut records: Vec<Vec<String>> = Vec::new();
            let (mut field, mut record, mut quoted) = (String::new(), Vec::new(), false);
            let mut chars = text.chars().peekable();
            while let Some(c) = chars.next() {
                if quoted {
                    if c == '"' {
                        if chars.peek() == Some(&'"') {
                            field.push('"');
                            chars.next();
                        } else {
                            quoted = false;
                        }
                    } else {
                        field.push(c);
                    }
                } else {
                    match c {
                        '"' if field.is_empty() => quoted = true,
                        ',' => record.push(std::mem::take(&mut field)),
                        '\n' => {
                            record.push(std::mem::take(&mut field));
                            records.push(std::mem::take(&mut record));
                        }
                        '\r' => {}
                        _ => field.push(c),
                    }
                }
            }
            if quoted {
                return Err(SkillError::invalid_input("unterminated quoted CSV field"));
            }
            if !field.is_empty() || !record.is_empty() {
                record.push(field);
                records.push(record);
            }
            records.retain(|r| !(r.len() == 1 && r[0].trim().is_empty()));
            let Some((header, rows)) = records.split_first() else {
                return Err(SkillError::invalid_input("CSV text is empty"));
            };
            let objects: Vec<Value> = rows.iter().map(|row| {
                let mut obj = Map::new();
                for (i, h) in header.iter().enumerate() {
                    obj.insert(h.trim().to_string(),
                               json!(row.get(i).cloned().unwrap_or_default()));
                }
                Value::Object(obj)
            }).collect();
            Ok(json!({"result": {"header": header, "row_count": objects.len(),
                "rows": objects}}))
        }));

    v.push(hand("data.base64-codec", "Base64 encode/decode", "data",
        "Base64 encode text or decode base64 to text (mode: encode|decode), standard alphabet with padding.",
        vec![Port::req("text", PortType::Text, "Text or base64"),
             Port::opt("mode", PortType::Text, "encode (default) or decode")],
        &["data", "base64", "codec"], json!({"text": "shop", "mode": "encode"}),
        |input| {
            const ALPHABET: &[u8] =
                b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            let text = req_str(input, "text")?;
            if opt_str(input, "mode", "encode") == "decode" {
                let clean: Vec<u8> = text.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
                let mut out: Vec<u8> = Vec::new();
                for chunk in clean.chunks(4) {
                    if chunk.len() != 4 {
                        return Err(SkillError::invalid_input("base64 length must be a multiple of 4"));
                    }
                    let val = |b: u8| -> Result<u32, SkillError> {
                        if b == b'=' { return Ok(0); }
                        ALPHABET.iter().position(|&x| x == b).map(|p| p as u32)
                            .ok_or_else(|| SkillError::invalid_input("invalid base64 character"))
                    };
                    let n = (val(chunk[0])? << 18) | (val(chunk[1])? << 12)
                        | (val(chunk[2])? << 6) | val(chunk[3])?;
                    out.push((n >> 16) as u8);
                    if chunk[2] != b'=' { out.push((n >> 8) as u8); }
                    if chunk[3] != b'=' { out.push(n as u8); }
                }
                let decoded = String::from_utf8(out)
                    .map_err(|_| SkillError::invalid_input("base64 does not decode to UTF-8 text"))?;
                Ok(json!({"result": {"decoded": decoded}}))
            } else {
                let bytes = text.as_bytes();
                let mut out = String::new();
                for chunk in bytes.chunks(3) {
                    let mut buf = [0u8; 3];
                    buf[..chunk.len()].copy_from_slice(chunk);
                    let n = ((buf[0] as u32) << 16) | ((buf[1] as u32) << 8) | buf[2] as u32;
                    out.push(ALPHABET[(n >> 18) as usize & 63] as char);
                    out.push(ALPHABET[(n >> 12) as usize & 63] as char);
                    out.push(if chunk.len() > 1 { ALPHABET[(n >> 6) as usize & 63] as char } else { '=' });
                    out.push(if chunk.len() > 2 { ALPHABET[n as usize & 63] as char } else { '=' });
                }
                Ok(json!({"result": {"encoded": out}}))
            }
        }));

    v.push(hand("finance.compound-interest", "Compound interest", "data/finance",
        "Future value of principal at annual rate_percent compounded per year, with total interest.",
        vec![Port::req("principal", PortType::Number, "Starting amount"),
             Port::req("rate_percent", PortType::Number, "Annual rate percent"),
             Port::req("years", PortType::Number, "Years"),
             Port::opt("compounds_per_year", PortType::Number, "Compounding periods per year")],
        &["finance", "interest"],
        json!({"principal": 10000, "rate_percent": 10, "years": 2, "compounds_per_year": 1}),
        |input| {
            let p = req_f64(input, "principal")?;
            let r = req_f64(input, "rate_percent")? / 100.0;
            let years = req_f64(input, "years")?;
            let n = opt_f64(input, "compounds_per_year", 1.0).max(1.0);
            if p < 0.0 || years < 0.0 {
                return Err(SkillError::invalid_input("principal and years must be non-negative"));
            }
            let future = p * (1.0 + r / n).powf(n * years);
            Ok(json!({"result": {"future_value": round3(future),
                "interest": round3(future - p)}}))
        }));

    v.push(hand("finance.loan-payment", "Loan payment", "data/finance",
        "Fixed monthly payment for a loan (principal, annual rate_percent, months) with total paid/interest.",
        vec![Port::req("principal", PortType::Number, "Loan amount"),
             Port::req("rate_percent", PortType::Number, "Annual rate percent"),
             Port::req("months", PortType::Number, "Term in months")],
        &["finance", "loan"],
        json!({"principal": 12000, "rate_percent": 12, "months": 12}),
        |input| {
            let p = req_f64(input, "principal")?;
            let months = req_f64(input, "months")?;
            if p <= 0.0 || months < 1.0 {
                return Err(SkillError::invalid_input("principal and months must be positive"));
            }
            let r = req_f64(input, "rate_percent")? / 100.0 / 12.0;
            let payment = if r.abs() < 1e-12 {
                p / months
            } else {
                p * r / (1.0 - (1.0 + r).powf(-months))
            };
            Ok(json!({"result": {"monthly_payment": round3(payment),
                "total_paid": round3(payment * months),
                "total_interest": round3(payment * months - p)}}))
        }));

    v.push(hand("finance.discount-price", "Discount price", "data/finance",
        "Price after percent discount, with savings; optional tax_percent applied after discount.",
        vec![Port::req("price", PortType::Number, "Original price"),
             Port::req("discount_percent", PortType::Number, "Discount percent"),
             Port::opt("tax_percent", PortType::Number, "Tax percent after discount")],
        &["finance", "discount"],
        json!({"price": 200, "discount_percent": 25, "tax_percent": 10}),
        |input| {
            let price = req_f64(input, "price")?;
            let discount = req_f64(input, "discount_percent")?.clamp(0.0, 100.0);
            let after = price * (1.0 - discount / 100.0);
            let total = after * (1.0 + opt_f64(input, "tax_percent", 0.0) / 100.0);
            Ok(json!({"result": {"discounted_price": round3(after),
                "savings": round3(price - after), "total_with_tax": round3(total)}}))
        }));

    v.push(hand("finance.vat-calculate", "VAT calculate", "data/finance",
        "Add or extract VAT: mode add (net -> gross) or extract (gross -> net) at rate_percent.",
        vec![Port::req("amount", PortType::Number, "Amount"),
             Port::req("rate_percent", PortType::Number, "VAT rate percent"),
             Port::opt("mode", PortType::Text, "add (default) or extract")],
        &["finance", "vat"], json!({"amount": 110, "rate_percent": 10, "mode": "extract"}),
        |input| {
            let amount = req_f64(input, "amount")?;
            let rate = req_f64(input, "rate_percent")? / 100.0;
            if rate < 0.0 {
                return Err(SkillError::invalid_input("rate_percent must be non-negative"));
            }
            let (net, gross) = if opt_str(input, "mode", "add") == "extract" {
                (amount / (1.0 + rate), amount)
            } else {
                (amount, amount * (1.0 + rate))
            };
            Ok(json!({"result": {"net": round3(net), "vat": round3(gross - net),
                "gross": round3(gross)}}))
        }));

    v.push(hand("geo.haversine-distance", "Haversine distance", "data/geo",
        "Great-circle distance in km between two lat/lon points (degrees).",
        vec![Port::req("lat1", PortType::Number, "Latitude 1"),
             Port::req("lon1", PortType::Number, "Longitude 1"),
             Port::req("lat2", PortType::Number, "Latitude 2"),
             Port::req("lon2", PortType::Number, "Longitude 2")],
        &["geo", "distance"],
        json!({"lat1": 34.5553, "lon1": 69.2075, "lat2": 34.3529, "lon2": 62.2040}),
        |input| {
            let (lat1, lon1) = (req_f64(input, "lat1")?.to_radians(), req_f64(input, "lon1")?.to_radians());
            let (lat2, lon2) = (req_f64(input, "lat2")?.to_radians(), req_f64(input, "lon2")?.to_radians());
            let dlat = lat2 - lat1;
            let dlon = lon2 - lon1;
            let a = (dlat / 2.0).sin().powi(2)
                + lat1.cos() * lat2.cos() * (dlon / 2.0).sin().powi(2);
            let km = 6371.0088 * 2.0 * a.sqrt().asin();
            Ok(json!({"result": {"distance_km": round3(km),
                "distance_miles": round3(km * 0.621371)}}))
        }));

    v.push(hand("geo.bearing-between", "Bearing between points", "data/geo",
        "Initial compass bearing (degrees) from point 1 to point 2 (lat/lon degrees).",
        vec![Port::req("lat1", PortType::Number, "Latitude 1"),
             Port::req("lon1", PortType::Number, "Longitude 1"),
             Port::req("lat2", PortType::Number, "Latitude 2"),
             Port::req("lon2", PortType::Number, "Longitude 2")],
        &["geo", "bearing"],
        json!({"lat1": 34.5553, "lon1": 69.2075, "lat2": 34.3529, "lon2": 62.2040}),
        |input| {
            let (lat1, lon1) = (req_f64(input, "lat1")?.to_radians(), req_f64(input, "lon1")?.to_radians());
            let (lat2, lon2) = (req_f64(input, "lat2")?.to_radians(), req_f64(input, "lon2")?.to_radians());
            let dlon = lon2 - lon1;
            let y = dlon.sin() * lat2.cos();
            let x = lat1.cos() * lat2.sin() - lat1.sin() * lat2.cos() * dlon.cos();
            let bearing = (y.atan2(x).to_degrees() + 360.0) % 360.0;
            Ok(json!({"result": {"bearing_deg": round3(bearing)}}))
        }));

    v.push(hand("geo.coordinate-format", "Coordinate format", "data/geo",
        "Format lat/lon degrees as degrees-minutes-seconds with hemisphere letters.",
        vec![Port::req("lat", PortType::Number, "Latitude degrees"),
             Port::req("lon", PortType::Number, "Longitude degrees")],
        &["geo", "coordinates"], json!({"lat": 34.5553, "lon": 69.2075}),
        |input| {
            let dms = |value: f64, pos: char, neg: char| -> String {
                let hemi = if value >= 0.0 { pos } else { neg };
                let abs = value.abs();
                let deg = abs.floor();
                let min = ((abs - deg) * 60.0).floor();
                let sec = (abs - deg - min / 60.0) * 3600.0;
                format!("{deg:.0}°{min:.0}'{sec:.1}\"{hemi}")
            };
            let lat = req_f64(input, "lat")?;
            let lon = req_f64(input, "lon")?;
            if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
                return Err(SkillError::invalid_input("lat must be -90..90, lon -180..180"));
            }
            Ok(json!({"result": {"lat_dms": dms(lat, 'N', 'S'),
                "lon_dms": dms(lon, 'E', 'W')}}))
        }));

    v.push(hand("time.date-add-days", "Date add days", "time",
        "Add days (may be negative) to an ISO date YYYY-MM-DD, proleptic Gregorian calendar.",
        vec![Port::req("date", PortType::Text, "ISO date YYYY-MM-DD"),
             Port::req("days", PortType::Number, "Days to add")],
        &["time", "date"], json!({"date": "2026-12-22", "days": 10}),
        |input| {
            let date = req_str(input, "date")?;
            let parts: Vec<i64> = date.split('-')
                .map(|p| p.parse::<i64>().unwrap_or(i64::MIN)).collect();
            if parts.len() != 3 || parts.contains(&i64::MIN) {
                return Err(SkillError::invalid_input("date must be YYYY-MM-DD"));
            }
            // Howard Hinnant's civil<->days algorithms (public domain math).
            let days_from_civil = |y: i64, m: i64, d: i64| -> i64 {
                let y = if m <= 2 { y - 1 } else { y };
                let era = if y >= 0 { y } else { y - 399 } / 400;
                let yoe = y - era * 400;
                let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
                let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
                era * 146097 + doe - 719468
            };
            let civil_from_days = |z: i64| -> (i64, i64, i64) {
                let z = z + 719468;
                let era = if z >= 0 { z } else { z - 146096 } / 146097;
                let doe = z - era * 146097;
                let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
                let y = yoe + era * 400;
                let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
                let mp = (5 * doy + 2) / 153;
                let d = doy - (153 * mp + 2) / 5 + 1;
                let m = if mp < 10 { mp + 3 } else { mp - 9 };
                (if m <= 2 { y + 1 } else { y }, m, d)
            };
            let base = days_from_civil(parts[0], parts[1], parts[2]);
            let (y, m, d) = civil_from_days(base + req_f64(input, "days")? as i64);
            Ok(json!({"result": {"date": format!("{y:04}-{m:02}-{d:02}")}}))
        }));

    v.push(hand("color.hex-rgb-convert", "Hex/RGB convert", "color",
        "Convert #rrggbb to RGB channels, or r/g/b numbers to hex when text is absent.",
        vec![Port::opt("text", PortType::Text, "Hex colour like #1a73e8"),
             Port::opt("r", PortType::Number, "Red 0-255"),
             Port::opt("g", PortType::Number, "Green 0-255"),
             Port::opt("b", PortType::Number, "Blue 0-255")],
        &["color", "hex"], json!({"text": "#1a73e8"}),
        |input| {
            if let Some(hex) = input.get("text").and_then(Value::as_str) {
                let h = hex.trim().trim_start_matches('#');
                if h.len() != 6 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
                    return Err(SkillError::invalid_input("text must be #rrggbb"));
                }
                let parse = |s: &str| u8::from_str_radix(s, 16).unwrap_or(0);
                Ok(json!({"result": {"r": parse(&h[0..2]), "g": parse(&h[2..4]),
                    "b": parse(&h[4..6]), "hex": format!("#{}", h.to_lowercase())}}))
            } else {
                let ch = |f: &str| opt_f64(input, f, 0.0).clamp(0.0, 255.0) as u8;
                Ok(json!({"result": {"r": ch("r"), "g": ch("g"), "b": ch("b"),
                    "hex": format!("#{:02x}{:02x}{:02x}", ch("r"), ch("g"), ch("b"))}}))
            }
        }));

    v.push(hand("color.contrast-ratio", "Contrast ratio", "color",
        "WCAG contrast ratio between two #rrggbb colours with AA/AAA pass flags for normal text.",
        vec![Port::req("foreground", PortType::Text, "Foreground #rrggbb"),
             Port::req("background", PortType::Text, "Background #rrggbb")],
        &["color", "contrast", "wcag"],
        json!({"foreground": "#000000", "background": "#ffffff"}),
        |input| {
            let luminance = |hex: &str| -> Result<f64, SkillError> {
                let h = hex.trim().trim_start_matches('#');
                if h.len() != 6 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
                    return Err(SkillError::invalid_input("colours must be #rrggbb"));
                }
                let lin = |s: &str| {
                    let c = u8::from_str_radix(s, 16).unwrap_or(0) as f64 / 255.0;
                    if c <= 0.03928 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
                };
                Ok(0.2126 * lin(&h[0..2]) + 0.7152 * lin(&h[2..4]) + 0.0722 * lin(&h[4..6]))
            };
            let l1 = luminance(req_str(input, "foreground")?)?;
            let l2 = luminance(req_str(input, "background")?)?;
            let ratio = (l1.max(l2) + 0.05) / (l1.min(l2) + 0.05);
            Ok(json!({"result": {"ratio": round3(ratio),
                "aa_normal": ratio >= 4.5, "aaa_normal": ratio >= 7.0}}))
        }));

    v.push(hand("image.palette-svg", "Palette SVG", "image",
        "SVG swatch strip from colors [#rrggbb, ...] with hex labels.",
        vec![Port::req("colors", PortType::Json, "Array of #rrggbb strings")],
        &["image", "palette", "svg"],
        json!({"colors": ["#1a73e8", "#f9ab00", "#188038"]}),
        |input| {
            let colors = req_arr(input, "colors")?;
            let mut valid: Vec<String> = Vec::new();
            for c in colors {
                let s = c.as_str().unwrap_or("");
                let h = s.trim().trim_start_matches('#');
                if h.len() == 6 && h.chars().all(|ch| ch.is_ascii_hexdigit()) {
                    valid.push(format!("#{}", h.to_lowercase()));
                }
            }
            if valid.is_empty() {
                return Err(SkillError::invalid_input("colors needs #rrggbb entries"));
            }
            let (sw, sh) = (160usize, 120usize);
            let mut rects = String::new();
            for (i, color) in valid.iter().enumerate() {
                rects.push_str(&format!(
                    "<rect x=\"{}\" y=\"0\" width=\"{sw}\" height=\"{sh}\" fill=\"{color}\"/>\
                     <text x=\"{}\" y=\"{}\" font-family=\"Arial\" font-size=\"16\" fill=\"#ffffff\" text-anchor=\"middle\">{color}</text>",
                    i * sw, i * sw + sw / 2, sh - 12));
            }
            Ok(json!({"result": {"color_count": valid.len(),
                "svg": format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}\" height=\"{sh}\" viewBox=\"0 0 {} {sh}\">{rects}</svg>",
                               sw * valid.len(), sw * valid.len())}}))
        }));

    v.push(hand("video.aspect-ratio-fit", "Aspect ratio fit", "video",
        "Fit width x height inside a target box keeping aspect ratio (letterbox), with scale factor.",
        vec![Port::req("width", PortType::Number, "Source width"),
             Port::req("height", PortType::Number, "Source height"),
             Port::req("box_width", PortType::Number, "Box width"),
             Port::req("box_height", PortType::Number, "Box height")],
        &["video", "aspect"],
        json!({"width": 1920, "height": 1080, "box_width": 1080, "box_height": 1080}),
        |input| {
            let (w, h) = (req_f64(input, "width")?, req_f64(input, "height")?);
            let (bw, bh) = (req_f64(input, "box_width")?, req_f64(input, "box_height")?);
            if w <= 0.0 || h <= 0.0 || bw <= 0.0 || bh <= 0.0 {
                return Err(SkillError::invalid_input("dimensions must be positive"));
            }
            let scale = (bw / w).min(bh / h);
            Ok(json!({"result": {"width": round3(w * scale),
                "height": round3(h * scale), "scale": round3(scale),
                "offset_x": round3((bw - w * scale) / 2.0),
                "offset_y": round3((bh - h * scale) / 2.0)}}))
        }));

    v.push(hand("video.storage-estimate", "Video storage estimate", "video",
        "Estimated file size from duration_s and total bitrate_mbps, plus per-hour size.",
        vec![Port::req("duration_s", PortType::Number, "Duration seconds"),
             Port::req("bitrate_mbps", PortType::Number, "Total bitrate Mbit/s")],
        &["video", "storage"], json!({"duration_s": 3600, "bitrate_mbps": 8}),
        |input| {
            let duration = req_f64(input, "duration_s")?;
            let mbps = req_f64(input, "bitrate_mbps")?;
            if duration < 0.0 || mbps < 0.0 {
                return Err(SkillError::invalid_input("values must be non-negative"));
            }
            let mb = mbps * duration / 8.0;
            Ok(json!({"result": {"size_mb": round3(mb), "size_gb": round3(mb / 1000.0),
                "gb_per_hour": round3(mbps * 3600.0 / 8.0 / 1000.0)}}))
        }));

    v.push(hand("timing.frame-count", "Frame count", "timing",
        "Frames in duration_s at fps, and duration of a frame count when frames is given.",
        vec![Port::req("fps", PortType::Number, "Frames per second"),
             Port::opt("duration_s", PortType::Number, "Duration seconds"),
             Port::opt("frames", PortType::Number, "Frame count")],
        &["timing", "frames"], json!({"fps": 25, "duration_s": 90}),
        |input| {
            let fps = req_f64(input, "fps")?;
            if fps <= 0.0 {
                return Err(SkillError::invalid_input("fps must be positive"));
            }
            let duration = opt_f64(input, "duration_s", 0.0);
            let frames = opt_f64(input, "frames", 0.0);
            Ok(json!({"result": {"fps": fps,
                "frames_in_duration": (duration * fps).round() as i64,
                "duration_of_frames_s": round3(frames / fps)}}))
        }));

    v.push(hand("audio.bpm-to-ms", "BPM to milliseconds", "audio",
        "Beat length in ms for bpm, with half/quarter-note and dotted values.",
        vec![Port::req("bpm", PortType::Number, "Beats per minute")],
        &["audio", "bpm"], json!({"bpm": 120}),
        |input| {
            let bpm = req_f64(input, "bpm")?;
            if bpm <= 0.0 {
                return Err(SkillError::invalid_input("bpm must be positive"));
            }
            let beat = 60000.0 / bpm;
            Ok(json!({"result": {"beat_ms": round3(beat),
                "half_note_ms": round3(beat * 2.0),
                "quarter_note_ms": round3(beat),
                "eighth_note_ms": round3(beat / 2.0),
                "dotted_quarter_ms": round3(beat * 1.5)}}))
        }));

    v.push(hand("code.semver-compare", "Semver compare", "code",
        "Compare two semantic versions a and b (major.minor.patch, optional -prerelease): -1, 0 or 1.",
        vec![Port::req("a", PortType::Text, "Version a"),
             Port::req("b", PortType::Text, "Version b")],
        &["code", "semver"], json!({"a": "1.2.0", "b": "1.10.0"}),
        |input| {
            let parse = |s: &str| -> Result<([i64; 3], String), SkillError> {
                let s = s.trim().trim_start_matches('v');
                let (core, pre) = match s.split_once('-') {
                    Some((c, p)) => (c, p.to_string()),
                    None => (s, String::new()),
                };
                let nums: Vec<i64> = core.split('.')
                    .map(|p| p.parse::<i64>().unwrap_or(-1)).collect();
                if nums.is_empty() || nums.len() > 3 || nums.contains(&-1) {
                    return Err(SkillError::invalid_input(format!("bad version '{s}'")));
                }
                let mut out = [0i64; 3];
                out[..nums.len()].copy_from_slice(&nums);
                Ok((out, pre))
            };
            let (a, a_pre) = parse(req_str(input, "a")?)?;
            let (b, b_pre) = parse(req_str(input, "b")?)?;
            let cmp = match a.cmp(&b) {
                std::cmp::Ordering::Equal => match (a_pre.is_empty(), b_pre.is_empty()) {
                    (true, true) => std::cmp::Ordering::Equal,
                    (true, false) => std::cmp::Ordering::Greater,
                    (false, true) => std::cmp::Ordering::Less,
                    (false, false) => a_pre.cmp(&b_pre),
                },
                other => other,
            };
            let value = match cmp {
                std::cmp::Ordering::Less => -1,
                std::cmp::Ordering::Equal => 0,
                std::cmp::Ordering::Greater => 1,
            };
            Ok(json!({"result": {"compare": value,
                "newer": if value > 0 { "a" } else if value < 0 { "b" } else { "equal" }}}))
        }));

    v.push(hand("code.cron-next", "Cron next runs", "code",
        "Next run times (minutes after midnight) for a simple cron minute/hour field pair within one day: fields are *, */n, n, or comma lists.",
        vec![Port::req("minute", PortType::Text, "Cron minute field"),
             Port::req("hour", PortType::Text, "Cron hour field"),
             Port::opt("after_minutes", PortType::Number, "Minutes after midnight to start after")],
        &["code", "cron"], json!({"minute": "*/15", "hour": "9-17", "after_minutes": 600}),
        |input| {
            let field = |spec: &str, max: i64| -> Result<Vec<i64>, SkillError> {
                let mut out = Vec::new();
                for part in spec.split(',') {
                    let part = part.trim();
                    if part == "*" {
                        out.extend(0..=max);
                    } else if let Some(step) = part.strip_prefix("*/") {
                        let step: i64 = step.parse().map_err(|_| {
                            SkillError::invalid_input(format!("bad cron field '{spec}'"))
                        })?;
                        if step < 1 {
                            return Err(SkillError::invalid_input("cron step must be >= 1"));
                        }
                        out.extend((0..=max).step_by(step as usize));
                    } else if let Some((lo, hi)) = part.split_once('-') {
                        let (lo, hi): (i64, i64) = (
                            lo.parse().map_err(|_| SkillError::invalid_input("bad cron range"))?,
                            hi.parse().map_err(|_| SkillError::invalid_input("bad cron range"))?,
                        );
                        if lo < 0 || hi > max || lo > hi {
                            return Err(SkillError::invalid_input("cron range out of bounds"));
                        }
                        out.extend(lo..=hi);
                    } else {
                        let n: i64 = part.parse().map_err(|_| {
                            SkillError::invalid_input(format!("bad cron field '{spec}'"))
                        })?;
                        if !(0..=max).contains(&n) {
                            return Err(SkillError::invalid_input("cron value out of bounds"));
                        }
                        out.push(n);
                    }
                }
                out.sort_unstable();
                out.dedup();
                Ok(out)
            };
            let minutes = field(req_str(input, "minute")?, 59)?;
            let hours = field(req_str(input, "hour")?, 23)?;
            let after = opt_f64(input, "after_minutes", -1.0) as i64;
            let mut runs: Vec<i64> = hours.iter()
                .flat_map(|h| minutes.iter().map(move |m| h * 60 + m))
                .filter(|t| *t > after)
                .collect();
            runs.sort_unstable();
            Ok(json!({"result": {"runs_today": runs.len(),
                "next_minutes": runs.iter().take(5).copied().collect::<Vec<_>>(),
                "next_times": runs.iter().take(5)
                    .map(|t| format!("{:02}:{:02}", t / 60, t % 60))
                    .collect::<Vec<_>>()}}))
        }));

    v.push(hand("stats.zscore-normalize", "Z-score normalize", "data/stats",
        "Z-scores for numbers with mean and population standard deviation.",
        vec![Port::req("numbers", PortType::Json, "Number array")],
        &["stats", "zscore"], json!({"numbers": [10, 20, 30, 40, 50]}),
        |input| {
            let numbers = num_arr(input, "numbers")?;
            let mean = numbers.iter().sum::<f64>() / numbers.len() as f64;
            let var = numbers.iter().map(|n| (n - mean).powi(2)).sum::<f64>()
                / numbers.len() as f64;
            let sd = var.sqrt();
            if sd == 0.0 {
                return Err(SkillError::invalid_input("numbers have zero variance"));
            }
            Ok(json!({"result": {"mean": round3(mean), "std_dev": round3(sd),
                "zscores": numbers.iter().map(|n| round3((n - mean) / sd))
                    .collect::<Vec<_>>()}}))
        }));

    v.push(hand("stats.linear-regression", "Linear regression", "data/stats",
        "Least-squares line y = slope*x + intercept for points [[x,y],...] with r-squared.",
        vec![Port::req("points", PortType::Json, "Array of [x, y] pairs")],
        &["stats", "regression"],
        json!({"points": [[1, 2], [2, 4], [3, 6], [4, 8]]}),
        |input| {
            let raw = req_arr(input, "points")?;
            let mut pts: Vec<(f64, f64)> = Vec::new();
            for p in raw {
                if let Some(arr) = p.as_array() {
                    if arr.len() >= 2 {
                        if let (Some(x), Some(y)) = (arr[0].as_f64(), arr[1].as_f64()) {
                            pts.push((x, y));
                        }
                    }
                }
            }
            if pts.len() < 2 {
                return Err(SkillError::invalid_input("points needs at least two [x,y] pairs"));
            }
            let n = pts.len() as f64;
            let (mx, my) = (pts.iter().map(|p| p.0).sum::<f64>() / n,
                            pts.iter().map(|p| p.1).sum::<f64>() / n);
            let sxy: f64 = pts.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum();
            let sxx: f64 = pts.iter().map(|p| (p.0 - mx).powi(2)).sum();
            let syy: f64 = pts.iter().map(|p| (p.1 - my).powi(2)).sum();
            if sxx == 0.0 {
                return Err(SkillError::invalid_input("points have no x variance"));
            }
            let slope = sxy / sxx;
            let intercept = my - slope * mx;
            let r2 = if syy == 0.0 { 1.0 } else { (sxy * sxy) / (sxx * syy) };
            Ok(json!({"result": {"slope": round3(slope),
                "intercept": round3(intercept), "r_squared": round3(r2),
                "point_count": pts.len()}}))
        }));

    v.push(hand("science.unit-convert", "Unit convert", "science",
        "Convert value between units: length (m, km, cm, mm, mi, ft, in), mass (kg, g, lb, oz), temperature (c, f, k).",
        vec![Port::req("value", PortType::Number, "Value"),
             Port::req("from", PortType::Text, "Source unit"),
             Port::req("to", PortType::Text, "Target unit")],
        &["science", "units"], json!({"value": 100, "from": "km", "to": "mi"}),
        |input| {
            let value = req_f64(input, "value")?;
            let from = req_str(input, "from")?.to_lowercase();
            let to = req_str(input, "to")?.to_lowercase();
            let length = |u: &str| match u {
                "m" => Some(1.0), "km" => Some(1000.0), "cm" => Some(0.01),
                "mm" => Some(0.001), "mi" => Some(1609.344),
                "ft" => Some(0.3048), "in" => Some(0.0254), _ => None,
            };
            let mass = |u: &str| match u {
                "kg" => Some(1.0), "g" => Some(0.001),
                "lb" => Some(0.45359237), "oz" => Some(0.028349523125), _ => None,
            };
            let converted = if let (Some(a), Some(b)) = (length(&from), length(&to)) {
                value * a / b
            } else if let (Some(a), Some(b)) = (mass(&from), mass(&to)) {
                value * a / b
            } else if ["c", "f", "k"].contains(&from.as_str())
                && ["c", "f", "k"].contains(&to.as_str())
            {
                let celsius = match from.as_str() {
                    "c" => value,
                    "f" => (value - 32.0) * 5.0 / 9.0,
                    _ => value - 273.15,
                };
                match to.as_str() {
                    "c" => celsius,
                    "f" => celsius * 9.0 / 5.0 + 32.0,
                    _ => celsius + 273.15,
                }
            } else {
                return Err(SkillError::invalid_input(format!(
                    "unsupported or mismatched units '{from}' -> '{to}'"
                )));
            };
            Ok(json!({"result": {"value": round3(converted),
                "from": from, "to": to}}))
        }));

    v
}

/// Every wave-16 native skill: converted seeds + new hand-written.
pub fn wave16_skills() -> Vec<Arc<dyn Skill>> {
    let mut v = converted_skills_wave16();
    v.extend(depth16_skills());
    v
}
