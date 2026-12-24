//! Wave 17 skills depth: summarized compatible equivalents for
//! the remaining editor/animation engine seeds, per the owner's
//! rule that a capability which cannot be added exactly is added
//! as a stronger compatible equivalent instead of staying empty.
//!
//! Converted here (15): editor-interop document authoring
//! (davinci-resolve, avid, vsdc), editing-pipeline planning
//! (oxframe frame-accurate cut list, picasso-suite selects
//! assembly), animation authoring (lottie-render Lottie document,
//! rive state-machine plan, tupitube, wick, enve, tahoma2d,
//! libresprite, anim-studio), eyes-index over supplied
//! detections, and vawe-render render planning.
//!
//! Honesty rule (unchanged): each descriptor states the native
//! equivalent and the remaining engine step; results carry
//! `rendered: false` / `launched: false`. No result claims an
//! editor opened the document, a frame was rendered, or speech
//! was recognised. Speech recognition/TTS (transcribe-cpp,
//! transcribe-fast, whisperx, musetalk, kokoro-tts), the generic
//! renderer (media.render), licence-gated remotion-render and
//! network ingest stay engine-driven and labelled as such.

use crate::native::{descriptor, round3};
use crate::{ClosureSkill, Port, PortType, Skill, SkillDescriptor, SkillError};
use serde_json::{json, Map, Value};
use std::sync::Arc;
use unified_engines::timeline::{
    edl_cmx3600, exposure_sheet, fcpxml, otio_json, sample_keyframes, sprite_sheet,
    timeline_offsets, total_duration_s, Clip, Easing,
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
fn a_f64(a: &Map<String, Value>, field: &str, default: f64) -> f64 {
    a.get(field).and_then(Value::as_f64).unwrap_or(default)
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
fn clips_from(a: &Map<String, Value>) -> Result<Vec<Clip>, SkillError> {
    let raw = items(a, &["clips", "segments", "items"])?;
    let mut out = Vec::new();
    for (i, c) in raw.iter().enumerate() {
        let name = c
            .get("name")
            .or_else(|| c.get("title"))
            .and_then(Value::as_str)
            .unwrap_or("Clip")
            .to_string();
        let name = if name == "Clip" {
            format!("Clip {}", i + 1)
        } else {
            name
        };
        let source = c
            .get("source")
            .or_else(|| c.get("path"))
            .and_then(Value::as_str)
            .unwrap_or("clip.mp4");
        let start = c.get("start_s").and_then(Value::as_f64).unwrap_or(0.0);
        let end = c
            .get("end_s")
            .and_then(Value::as_f64)
            .unwrap_or(start + c.get("duration_s").and_then(Value::as_f64).unwrap_or(0.0));
        out.push(
            Clip::new(&name, source, start, end)
                .map_err(|e| SkillError::invalid_input(e.message))?,
        );
    }
    Ok(out)
}
fn clip_rows(clips: &[Clip]) -> Vec<Value> {
    let offsets = timeline_offsets(clips);
    clips
        .iter()
        .enumerate()
        .map(|(i, c)| {
            json!({"index": i + 1, "name": c.name, "source": c.source,
                "start_s": round3(c.start_s), "end_s": round3(c.end_s),
                "duration_s": round3(c.duration_s()),
                "timeline_start_s": round3(offsets[i])})
        })
        .collect()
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

const INTEROP: &str = "media/editor-interop";
const EDITING: &str = "media/editing-pipeline";
const ANIM: &str = "media/animation-motion";
const SPEECH: &str = "media/speech-captions";
const CORE: &str = "media/core-engine";

fn example_clips() -> Value {
    json!({"title": "Shop Demo", "fps": 25, "clips": [
        {"name": "Intro", "source": "intro.mp4", "start_s": 0, "end_s": 4},
        {"name": "Main", "source": "main.mp4", "start_s": 10, "end_s": 25},
        {"name": "Outro", "source": "outro.mp4", "start_s": 0, "end_s": 3}]})
}

/// Ids converted from engine-driven seeds to native in wave 17.
/// `seed.rs` filters these (and the wave-12..16 lists) out of the
/// engine seed list.
pub const CONVERTED_TO_NATIVE_WAVE17: &[&str] = &[
    "media.davinci-resolve",
    "media.avid",
    "media.vsdc",
    "media.oxframe",
    "media.picasso-suite",
    "media.lottie-render",
    "media.rive",
    "media.tupitube",
    "media.wick",
    "media.enve",
    "media.tahoma2d",
    "media.libresprite",
    "media.anim-studio",
    "media.eyes-index",
    "media.vawe-render",
];

pub fn wave17_skills() -> Vec<Arc<dyn Skill>> {
    let mut v: Vec<Arc<dyn Skill>> = Vec::new();

    // -- editor-interop equivalents -------------------------------------
    v.push(skill(
        converted("media.davinci-resolve", "DaVinci Resolve conform package", INTEROP,
            "Native equivalent: author a Resolve conform package from args.clips - FCPXML + CMX3600 EDL + OTIO timeline + clip bin rows with timeline offsets. Launching Resolve, colour work and rendering stay engine steps.",
            &["media", "interop", "fcpxml", "edl", "otio"], example_clips()),
        |input| {
            let a = args(input)?;
            let clips = clips_from(a)?;
            let fps = a_f64(a, "fps", 25.0);
            let title = a_str(a, "title", "Timeline");
            Ok(authored("resolve-conform-package", json!({
                "fcpxml": fcpxml(title, &clips, fps,
                    a_f64(a, "width", 1920.0) as u32, a_f64(a, "height", 1080.0) as u32),
                "edl": edl_cmx3600(title, &clips, fps)
                    .map_err(|e| SkillError::invalid_input(e.message))?,
                "otio": otio_json(title, &clips, fps),
                "bin": clip_rows(&clips),
                "total_s": round3(total_duration_s(&clips))})))
        }));
    v.push(skill(
        converted("media.avid", "Avid bin and sequence authoring", INTEROP,
            "Native equivalent: author an Avid-style bin + sequence document and CMX3600 EDL from args.clips (source in/out, timeline position, handles). Launching Media Composer/rendering stays an engine step.",
            &["media", "interop", "edl", "bin"], example_clips()),
        |input| {
            let a = args(input)?;
            let clips = clips_from(a)?;
            let fps = a_f64(a, "fps", 25.0).clamp(1.0, 240.0);
            let handle = a_f64(a, "handle_s", 0.5).clamp(0.0, 10.0);
            let bin: Vec<Value> = clip_rows(&clips).into_iter().map(|mut row| {
                let start = row["start_s"].as_f64().unwrap_or(0.0);
                row["handle_in_s"] = json!(round3((start - handle).max(0.0)));
                row["handle_frames"] = json!((handle * fps).round() as u64);
                row
            }).collect();
            Ok(authored("avid-bin-sequence", json!({
                "sequence": {"name": a_str(a, "title", "Sequence"), "fps": fps,
                    "clips": bin, "total_s": round3(total_duration_s(&clips))},
                "edl": edl_cmx3600(a_str(a, "title", "Sequence"), &clips, fps)
                    .map_err(|e| SkillError::invalid_input(e.message))?})))
        }));
    v.push(skill(
        converted("media.vsdc", "VSDC project authoring", INTEROP,
            "Native equivalent: author a VSDC-shaped project document (scenes, objects on a timeline with in/out and offsets) from args.clips. Launching VSDC/rendering stays an engine step.",
            &["media", "interop", "project"], example_clips()),
        |input| {
            let a = args(input)?;
            let clips = clips_from(a)?;
            let offsets = timeline_offsets(&clips);
            Ok(authored("vsdc-project", json!({
                "project": {"name": a_str(a, "title", "Project"),
                    "width": a_f64(a, "width", 1920.0) as u32,
                    "height": a_f64(a, "height", 1080.0) as u32,
                    "fps": a_f64(a, "fps", 25.0),
                    "scenes": [{"name": "Scene 1", "objects":
                        clips.iter().enumerate().map(|(i, c)| json!({
                            "name": c.name, "source": c.source, "type": "video",
                            "in_s": round3(c.start_s), "out_s": round3(c.end_s),
                            "timeline_start_s": round3(offsets[i])}))
                        .collect::<Vec<_>>()} ]},
                "total_s": round3(total_duration_s(&clips))})))
        }));

    // -- editing-pipeline equivalents -----------------------------------
    v.push(skill(
        converted("media.oxframe", "Frame-accurate cut list", EDITING,
            "Native equivalent: frame-accurate cut list from args.clips at args.fps - source/record in/out frames, handles and total frames. Decoding/rendering stays an engine step.",
            &["media", "editing", "cut-list", "frames"], example_clips()),
        |input| {
            let a = args(input)?;
            let clips = clips_from(a)?;
            let fps = a_f64(a, "fps", 25.0).clamp(1.0, 240.0);
            let offsets = timeline_offsets(&clips);
            let rows: Vec<Value> = clips.iter().enumerate().map(|(i, c)| json!({
                "index": i + 1, "name": c.name, "source": c.source,
                "source_in_frame": (c.start_s * fps).round() as u64,
                "source_out_frame": (c.end_s * fps).round() as u64,
                "record_in_frame": (offsets[i] * fps).round() as u64,
                "record_out_frame": ((offsets[i] + c.duration_s()) * fps).round() as u64,
                "frames": (c.duration_s() * fps).round() as u64})).collect();
            Ok(authored("frame-cut-list", json!({"fps": fps, "cuts": rows,
                "total_frames": (total_duration_s(&clips) * fps).round() as u64,
                "total_s": round3(total_duration_s(&clips))})))
        }));
    v.push(skill(
        converted("media.picasso-suite", "Selects assembly plan", EDITING,
            "Native equivalent: selects assembly from args.clips carrying a score - keep clips at/above args.min_score (default 0.5), order by timeline, report kept/dropped and total. Decoding/rendering stays an engine step.",
            &["media", "editing", "selects", "assembly"],
            json!({"min_score": 0.5, "clips": [
                {"name": "A", "source": "a.mp4", "start_s": 0, "end_s": 6, "score": 0.9},
                {"name": "B", "source": "b.mp4", "start_s": 0, "end_s": 4, "score": 0.3},
                {"name": "C", "source": "c.mp4", "start_s": 2, "end_s": 9, "score": 0.7}]})),
        |input| {
            let a = args(input)?;
            let raw = items(a, &["clips", "selects", "items"])?;
            let min = a_f64(a, "min_score", 0.5).clamp(0.0, 1.0);
            let (mut kept, mut dropped) = (Vec::new(), Vec::new());
            let mut total = 0.0;
            for c in &raw {
                let score = c.get("score").and_then(Value::as_f64).unwrap_or(0.0);
                let dur = (c.get("end_s").and_then(Value::as_f64).unwrap_or(0.0)
                    - c.get("start_s").and_then(Value::as_f64).unwrap_or(0.0)).max(0.0);
                let row = json!({"name": c.get("name").and_then(Value::as_str).unwrap_or("Clip"),
                    "score": round3(score), "duration_s": round3(dur),
                    "timeline_start_s": round3(total)});
                if score >= min { total += dur; kept.push(row); } else { dropped.push(row); }
            }
            if kept.is_empty() {
                return Err(SkillError::invalid_input(
                    "no clip meets args.min_score; lower it or supply scored clips"));
            }
            Ok(authored("selects-assembly", json!({"min_score": min,
                "kept": kept, "dropped": dropped, "total_s": round3(total)})))
        }));

    // -- animation authoring equivalents --------------------------------
    v.push(skill(
        converted("media.lottie-render", "Lottie document authoring", ANIM,
            "Native equivalent: author a Lottie JSON document from args.keyframes [[frame,value]] (position track with easing handles) at args.fps/size. Rendering it to pixels stays an engine step.",
            &["media", "animation", "lottie"],
            json!({"name": "Badge", "fps": 30, "width": 512, "height": 512,
                   "keyframes": [[0, 0], [30, 120], [60, 40]]})),
        |input| {
            let a = args(input)?;
            let raw = items(a, &["keyframes"])?;
            let mut keys: Vec<Value> = Vec::new();
            let mut last = 0.0f64;
            for k in &raw {
                let arr = k.as_array().ok_or_else(|| SkillError::invalid_input(
                    "args.keyframes entries need [frame, value] pairs"))?;
                let (t, val) = (arr.first().and_then(Value::as_f64).unwrap_or(0.0),
                                arr.get(1).and_then(Value::as_f64).unwrap_or(0.0));
                last = last.max(t);
                keys.push(json!({"t": t, "s": [val, val, 0],
                    "i": {"x": [0.42], "y": [1]}, "o": {"x": [0.58], "y": [0]}}));
            }
            let fps = a_f64(a, "fps", 30.0).clamp(1.0, 240.0);
            Ok(authored("lottie-document", json!({
                "lottie": {"v": "5.7.4", "fr": fps, "ip": 0, "op": last,
                    "w": a_f64(a, "width", 512.0) as u32,
                    "h": a_f64(a, "height", 512.0) as u32,
                    "nm": a_str(a, "name", "Animation"), "ddd": 0, "assets": [],
                    "layers": [{"ddd": 0, "ind": 1, "ty": 4, "nm": "Track",
                        "ks": {"p": {"a": 1, "k": keys}}, "ip": 0, "op": last}]},
                "duration_s": round3(last / fps)})))
        }));
    v.push(skill(
        converted("media.rive", "Rive state-machine plan", ANIM,
            "Native equivalent: validate and author a Rive-shaped state-machine plan from args {states, transitions [{from,to,condition}], inputs} - unknown states/inputs are refused. Rendering/running it stays an engine step.",
            &["media", "animation", "rive", "state-machine"],
            json!({"states": ["idle", "hover", "pressed"], "inputs": ["hovered"],
                   "transitions": [{"from": "idle", "to": "hover", "condition": "hovered"},
                                   {"from": "hover", "to": "pressed", "condition": "hovered"}]})),
        |input| {
            let a = args(input)?;
            let states: Vec<String> = items(a, &["states"])?.iter()
                .filter_map(|s| s.as_str().map(str::to_string)).collect();
            if states.is_empty() {
                return Err(SkillError::invalid_input("args.states needs names"));
            }
            let inputs: Vec<String> = a.get("inputs").and_then(Value::as_array)
                .map(|v| v.iter().filter_map(|s| s.as_str().map(str::to_string)).collect())
                .unwrap_or_default();
            let mut transitions = Vec::new();
            for t in items(a, &["transitions"])? {
                let from = t.get("from").and_then(Value::as_str).unwrap_or("");
                let to = t.get("to").and_then(Value::as_str).unwrap_or("");
                let cond = t.get("condition").and_then(Value::as_str).unwrap_or("");
                if !states.iter().any(|s| s == from) || !states.iter().any(|s| s == to) {
                    return Err(SkillError::invalid_input(format!(
                        "transition {from}->{to} names an unknown state")));
                }
                if !cond.is_empty() && !inputs.iter().any(|i| i == cond) {
                    return Err(SkillError::invalid_input(format!(
                        "transition condition '{cond}' is not a declared input")));
                }
                transitions.push(json!({"from": from, "to": to, "condition": cond}));
            }
            Ok(authored("rive-state-machine", json!({"states": states,
                "inputs": inputs, "transitions": transitions,
                "entry_state": states[0]})))
        }));

    // Exposure-sheet equivalents (drawings held on ones/twos/threes).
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
                    let fps = a_f64(a, "fps", 24.0).clamp(1.0, 240.0);
                    let rows = exposure_sheet(drawings, hold, fps);
                    Ok(authored("exposure-sheet", json!({"family": $family,
                        "drawings": drawings, "hold_frames": hold, "fps": fps,
                        "total_frames": rows.last().map(|r| r.end_frame).unwrap_or(0),
                        "total_s": round3(rows.len() as f64 * hold as f64 / fps),
                        "rows": rows.iter().map(|r| json!({"drawing": r.drawing,
                            "start_frame": r.start_frame, "end_frame": r.end_frame,
                            "start_s": round3(r.start_s)})).collect::<Vec<_>>()})))
                }));
        };
    }
    exposure!("media.tupitube", "TupiTube exposure sheet",
        "Native equivalent: exposure sheet from args {drawings, hold_frames, fps} (TupiTube scene timing shape). Drawing/rendering stays an engine step.",
        "tupitube");
    exposure!("media.tahoma2d", "Tahoma2D xsheet timing",
        "Native equivalent: xsheet timing rows from args {drawings, hold_frames, fps} (Tahoma2D level/exposure shape). Drawing/rendering stays an engine step.",
        "tahoma2d-xsheet");

    v.push(skill(
        converted("media.wick", "Wick frame timeline authoring", ANIM,
            "Native equivalent: author a Wick-shaped frame timeline JSON (layers with frame spans) from args {layers: [{name, frames}], fps}. Drawing/rendering stays an engine step.",
            &["media", "animation", "timeline"],
            json!({"fps": 12, "layers": [{"name": "Background", "frames": 24},
                                         {"name": "Character", "frames": 24}]})),
        |input| {
            let a = args(input)?;
            let fps = a_f64(a, "fps", 12.0).clamp(1.0, 240.0);
            let mut layers = Vec::new();
            let mut total = 0usize;
            for l in items(a, &["layers"])? {
                let frames = l.get("frames").and_then(Value::as_f64).unwrap_or(0.0) as usize;
                if frames == 0 {
                    return Err(SkillError::invalid_input(
                        "each args.layers entry needs frames >= 1"));
                }
                total = total.max(frames);
                layers.push(json!({"name": l.get("name").and_then(Value::as_str)
                    .unwrap_or("Layer"), "frames": frames,
                    "duration_s": round3(frames as f64 / fps)}));
            }
            Ok(authored("wick-timeline", json!({"fps": fps, "layers": layers,
                "total_frames": total, "total_s": round3(total as f64 / fps)})))
        }));
    v.push(skill(
        converted("media.enve", "Enve property-track tween sampling", ANIM,
            "Native equivalent: sample named property tracks args.tracks {name: [[t,value]]} at args.sample_times_s with args.easing (Enve tween shape). Rendering stays an engine step.",
            &["media", "animation", "tween"],
            json!({"easing": "ease-in-out", "sample_times_s": [0, 0.5, 1],
                   "tracks": {"opacity": [[0, 0], [1, 100]], "scale": [[0, 50], [1, 100]]}})),
        |input| {
            let a = args(input)?;
            let tracks = a.get("tracks").and_then(Value::as_object)
                .ok_or_else(|| SkillError::invalid_input("args.tracks object is required"))?;
            let easing = Easing::parse(a_str(a, "easing", "linear"));
            let times: Vec<f64> = items(a, &["sample_times_s"])?.iter()
                .filter_map(Value::as_f64).collect();
            if times.is_empty() {
                return Err(SkillError::invalid_input("args.sample_times_s needs numbers"));
            }
            let mut sampled = Map::new();
            for (name, raw) in tracks {
                let pairs: Vec<(f64, f64)> = raw.as_array().map(|arr| arr.iter()
                    .filter_map(|p| p.as_array())
                    .filter_map(|p| Some((p.first()?.as_f64()?, p.get(1)?.as_f64()?)))
                    .collect()).unwrap_or_default();
                if pairs.is_empty() {
                    return Err(SkillError::invalid_input(format!(
                        "track '{name}' needs [[t, value]] pairs")));
                }
                sampled.insert(name.clone(), json!(times.iter().map(|t| json!({
                    "t_s": round3(*t),
                    "value": sample_keyframes(&pairs, *t, easing).map(round3)}))
                    .collect::<Vec<_>>()));
            }
            Ok(authored("property-track-samples", json!({
                "easing": a_str(a, "easing", "linear"), "tracks": sampled})))
        }));
    v.push(skill(
        converted("media.libresprite", "LibreSprite sprite-sheet layout", ANIM,
            "Native equivalent: sprite-sheet grid layout plus animation tag spans from args {frames, frame_width, frame_height, columns, padding, fps} (LibreSprite sheet shape). Drawing/exporting pixels stays an engine step.",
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
            Ok(authored("sprite-sheet", json!({"family": "libresprite",
                "sheet_width": w, "sheet_height": h, "frame_count": cells.len(),
                "duration_s": round3(cells.len() as f64 / fps),
                "tags": [{"name": "animation", "from": 0,
                          "to": cells.len().saturating_sub(1)}],
                "cells": cells.iter().map(|c| json!({"index": c.index,
                    "x": c.x, "y": c.y, "width": c.width, "height": c.height}))
                    .collect::<Vec<_>>()})))
        }));
    v.push(skill(
        converted("media.anim-studio", "Animation storyboard timing plan", ANIM,
            "Native equivalent: storyboard timing plan from args.shots [{name, duration_s}] at args.fps - per-shot frames, cumulative timing and total. Drawing/rendering stays an engine step.",
            &["media", "animation", "storyboard", "timing"],
            json!({"fps": 24, "shots": [{"name": "Opening", "duration_s": 2.5},
                                        {"name": "Chase", "duration_s": 4},
                                        {"name": "Close-up", "duration_s": 1.5}]})),
        |input| {
            let a = args(input)?;
            let fps = a_f64(a, "fps", 24.0).clamp(1.0, 240.0);
            let mut at = 0.0f64;
            let mut rows = Vec::new();
            for (i, s) in items(a, &["shots", "scenes", "items"])?.iter().enumerate() {
                let dur = s.get("duration_s").and_then(Value::as_f64).unwrap_or(0.0);
                if !(dur > 0.0) {
                    return Err(SkillError::invalid_input(
                        "each shot needs a positive duration_s"));
                }
                rows.push(json!({"index": i + 1,
                    "name": s.get("name").and_then(Value::as_str).unwrap_or("Shot"),
                    "start_s": round3(at), "duration_s": round3(dur),
                    "frames": (dur * fps).round() as u64}));
                at += dur;
            }
            Ok(authored("storyboard-timing", json!({"fps": fps, "shots": rows,
                "total_s": round3(at), "total_frames": (at * fps).round() as u64})))
        }));

    // -- supplied-data analysis / render planning equivalents -----------
    v.push(skill(
        converted("media.eyes-index", "Eye-detection index over supplied detections", SPEECH,
            "Native equivalent: index supplied eye/face detections args.detections [{t_s, x, y, w, h, confidence}] - filter by args.min_confidence, sort by time, summarise coverage and crop centres. Detecting eyes in pixels stays an engine step.",
            &["media", "detection", "index"],
            json!({"min_confidence": 0.6, "detections": [
                {"t_s": 1.0, "x": 100, "y": 80, "w": 40, "h": 24, "confidence": 0.92},
                {"t_s": 0.5, "x": 96, "y": 78, "w": 40, "h": 24, "confidence": 0.4},
                {"t_s": 2.0, "x": 110, "y": 84, "w": 40, "h": 24, "confidence": 0.88}]})),
        |input| {
            let a = args(input)?;
            let raw = items(a, &["detections", "items"])?;
            let min = a_f64(a, "min_confidence", 0.5).clamp(0.0, 1.0);
            let mut kept: Vec<Value> = raw.iter()
                .filter(|d| d.get("confidence").and_then(Value::as_f64)
                    .unwrap_or(0.0) >= min)
                .map(|d| {
                    let (x, y, w, h) = (
                        d.get("x").and_then(Value::as_f64).unwrap_or(0.0),
                        d.get("y").and_then(Value::as_f64).unwrap_or(0.0),
                        d.get("w").and_then(Value::as_f64).unwrap_or(0.0),
                        d.get("h").and_then(Value::as_f64).unwrap_or(0.0));
                    json!({"t_s": round3(d.get("t_s").and_then(Value::as_f64).unwrap_or(0.0)),
                        "confidence": round3(d.get("confidence")
                            .and_then(Value::as_f64).unwrap_or(0.0)),
                        "centre": [round3(x + w / 2.0), round3(y + h / 2.0)]})
                }).collect();
            kept.sort_by(|p, q| p["t_s"].as_f64().partial_cmp(&q["t_s"].as_f64())
                .unwrap_or(std::cmp::Ordering::Equal));
            Ok(authored("detection-index", json!({"min_confidence": min,
                "supplied": raw.len(), "kept": kept.len(),
                "dropped": raw.len() - kept.len(), "detections": kept,
                "detected": false})))
        }));
    v.push(skill(
        converted("media.vawe-render", "Render queue plan", CORE,
            "Native equivalent: render queue plan from args {width, height, fps, duration_s, codec} - frame count, bitrate/storage estimate (labelled heuristic) and segment split. Rendering pixels stays an engine step.",
            &["media", "render", "plan"],
            json!({"width": 1920, "height": 1080, "fps": 30, "duration_s": 120,
                   "codec": "h264", "segment_s": 30})),
        |input| {
            let a = args(input)?;
            let (w, h, fps) = (a_f64(a, "width", 1920.0).clamp(16.0, 16384.0),
                               a_f64(a, "height", 1080.0).clamp(16.0, 16384.0),
                               a_f64(a, "fps", 30.0).clamp(1.0, 240.0));
            let duration = a_f64(a, "duration_s", 0.0);
            if !(duration > 0.0) {
                return Err(SkillError::invalid_input("args.duration_s must be positive"));
            }
            let codec = a_str(a, "codec", "h264");
            let factor = match codec { "h265" | "hevc" => 0.08, "av1" => 0.06, _ => 0.15 };
            let kbps = w * h * fps * factor / 1000.0;
            let segment = a_f64(a, "segment_s", 30.0).clamp(1.0, 3600.0);
            Ok(authored("render-plan", json!({"codec": codec, "fps": fps,
                "frames": (duration * fps).round() as u64,
                "estimated_kbps_heuristic": round3(kbps),
                "estimated_size_mb": round3(kbps * duration / 8.0 / 1000.0),
                "segments": (duration / segment).ceil() as u64})))
        }));

    v
}
