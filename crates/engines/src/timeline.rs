//! Native timeline / interchange authoring and measurement
//! analysis (wave 16).
//!
//! Everything here is a pure function over caller-supplied data:
//! clip lists, frame-change scores, audio level samples, keyframes.
//! It authors interchange documents (CMX3600 EDL, OTIO-shaped JSON,
//! MLT XML, FCPXML, OBS scene-collection JSON, Blender VSE Python)
//! from scratch - public format shapes, no third-party code or
//! templates - and computes interval/scene/silence/tween/sprite
//! math. It does **not** decode, render, launch an editor, or claim
//! any external program accepted the document; opening/rendering
//! stays with the labelled engine or editor.

use crate::{EResult, EngineError};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub name: String,
    pub source: String,
    pub start_s: f64,
    pub end_s: f64,
}

impl Clip {
    pub fn new(name: &str, source: &str, start_s: f64, end_s: f64) -> EResult<Self> {
        if name.trim().is_empty() || source.trim().is_empty() {
            return Err(EngineError::input("clip needs a name and a source"));
        }
        if !(start_s >= 0.0) || !(end_s > start_s) || !end_s.is_finite() {
            return Err(EngineError::input(format!(
                "clip '{name}' needs finite 0 <= start_s < end_s"
            )));
        }
        Ok(Clip { name: name.into(), source: source.into(), start_s, end_s })
    }
    pub fn duration_s(&self) -> f64 {
        self.end_s - self.start_s
    }
}

pub fn total_duration_s(clips: &[Clip]) -> f64 {
    clips.iter().map(Clip::duration_s).sum()
}

/// Timeline start offset of each clip when laid end to end.
pub fn timeline_offsets(clips: &[Clip]) -> Vec<f64> {
    let mut at = 0.0;
    clips
        .iter()
        .map(|c| {
            let here = at;
            at += c.duration_s();
            here
        })
        .collect()
}

fn xml_escape(s: &str) -> String {
    // XML 1.0 forbids most C0 controls outright (escaping cannot
    // save them); replace them so the document stays parseable.
    let cleaned: String = s
        .chars()
        .map(|c| if (c as u32) < 0x20 && c != '\t' { ' ' } else { c })
        .collect();
    cleaned
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Flatten a string onto one line: CR is a line boundary in EDL
/// readers and in Python source, so a stray CR in a title/name
/// must never start a new record or statement.
fn one_line(s: &str) -> String {
    s.chars()
        .map(|c| if (c as u32) < 0x20 || c == '\u{7f}' { ' ' } else { c })
        .collect()
}

/// Frame rate usable for frame-based interchange: below 1fps the
/// rounded rate collapses to 0 (a `1/0s` FCPXML frameDuration,
/// `fps = 0` in Blender), so fall back to 25 like other bad rates.
fn frame_rate(fps: f64) -> f64 {
    if fps >= 1.0 && fps.is_finite() { fps } else { 25.0 }
}

/// HH:MM:SS:FF timecode at `fps` (non-drop-frame).
pub fn timecode(seconds: f64, fps: f64) -> String {
    let fps = frame_rate(fps);
    let total_frames = (seconds.max(0.0) * fps).round() as u64;
    let f = (total_frames as f64 % fps.round().max(1.0)) as u64;
    let total_s = total_frames as f64 / fps;
    let s = total_s.floor() as u64;
    format!("{:02}:{:02}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60, f)
}

/// CMX3600 EDL text for the clip list (video track V, cut edits).
pub fn edl_cmx3600(title: &str, clips: &[Clip], fps: f64) -> EResult<String> {
    if clips.is_empty() {
        return Err(EngineError::input("EDL needs at least one clip"));
    }
    let offsets = timeline_offsets(clips);
    let mut out = format!("TITLE: {}\nFCM: NON-DROP FRAME\n\n", one_line(title));
    for (i, clip) in clips.iter().enumerate() {
        let rec_in = offsets[i];
        let rec_out = rec_in + clip.duration_s();
        out.push_str(&format!(
            "{:03}  AX       V     C        {} {} {} {}\n* FROM CLIP NAME: {}\n* SOURCE FILE: {}\n",
            i + 1,
            timecode(clip.start_s, fps),
            timecode(clip.end_s, fps),
            timecode(rec_in, fps),
            timecode(rec_out, fps),
            one_line(&clip.name),
            one_line(&clip.source),
        ));
    }
    Ok(out)
}

/// OpenTimelineIO-shaped JSON (schema names/fields of the public
/// OTIO format; authored here, not via the OTIO library).
pub fn otio_json(title: &str, clips: &[Clip], fps: f64) -> Value {
    let rate = frame_rate(fps);
    let rt = |s: f64| json!({"OTIO_SCHEMA": "RationalTime.1",
        "rate": rate, "value": (s * rate).round()});
    json!({
        "OTIO_SCHEMA": "Timeline.1",
        "name": title,
        "tracks": {"OTIO_SCHEMA": "Stack.1", "name": "tracks", "children": [
            {"OTIO_SCHEMA": "Track.1", "name": "V1", "kind": "Video",
             "children": clips.iter().map(|c| json!({
                "OTIO_SCHEMA": "Clip.2", "name": c.name,
                "source_range": {"OTIO_SCHEMA": "TimeRange.1",
                    "start_time": rt(c.start_s),
                    "duration": rt(c.duration_s())},
                "media_reference": {"OTIO_SCHEMA": "ExternalReference.1",
                    "target_url": c.source}
             })).collect::<Vec<_>>()}
        ]}
    })
}

/// MLT XML playlist (the project shape Shotcut/Kdenlive/Flowblade
/// family tools read; authored, not rendered or opened here).
pub fn mlt_xml(title: &str, clips: &[Clip], fps: f64) -> String {
    let mut producers = String::new();
    let mut entries = String::new();
    for (i, c) in clips.iter().enumerate() {
        producers.push_str(&format!(
            "  <producer id=\"clip{i}\">\n    <property name=\"resource\">{}</property>\n    <property name=\"name\">{}</property>\n    <property name=\"length\">{}</property>\n  </producer>\n",
            xml_escape(&c.source),
            xml_escape(&c.name),
            timecode(c.end_s, fps)
        ));
        // MLT in/out are inclusive frame positions: the last
        // frame of a clip ending at end_s starts one frame earlier.
        let out_s = (c.end_s - 1.0 / frame_rate(fps)).max(c.start_s);
        entries.push_str(&format!(
            "    <entry producer=\"clip{i}\" in=\"{}\" out=\"{}\"/>\n",
            timecode(c.start_s, fps),
            timecode(out_s, fps)
        ));
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<mlt version=\"7\" title=\"{}\" profile=\"custom\">\n{producers}  <playlist id=\"main\">\n{entries}  </playlist>\n</mlt>\n",
        xml_escape(title)
    )
}

/// FCPXML 1.10-shaped document with one sequence/spine of clips.
pub fn fcpxml(title: &str, clips: &[Clip], fps: f64, width: u32, height: u32) -> String {
    let rate = frame_rate(fps);
    let (width, height) = (if width == 0 { 1920 } else { width }, if height == 0 { 1080 } else { height });
    let rat = |s: f64| format!("{}/{}s", (s * rate).round() as i64, rate.round() as i64);
    let offsets = timeline_offsets(clips);
    let mut assets = String::new();
    let mut spine = String::new();
    for (i, c) in clips.iter().enumerate() {
        assets.push_str(&format!(
            "    <asset id=\"a{i}\" name=\"{}\" src=\"{}\" start=\"0s\" duration=\"{}\" hasVideo=\"1\" format=\"r1\"/>\n",
            xml_escape(&c.name), xml_escape(&c.source), rat(c.end_s)
        ));
        spine.push_str(&format!(
            "            <asset-clip ref=\"a{i}\" offset=\"{}\" name=\"{}\" start=\"{}\" duration=\"{}\"/>\n",
            rat(offsets[i]), xml_escape(&c.name), rat(c.start_s), rat(c.duration_s())
        ));
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<fcpxml version=\"1.10\">\n  <resources>\n    <format id=\"r1\" frameDuration=\"1/{}s\" width=\"{width}\" height=\"{height}\"/>\n{assets}  </resources>\n  <library><event name=\"{}\"><project name=\"{}\">\n    <sequence format=\"r1\" duration=\"{}\"><spine>\n{spine}    </spine></sequence>\n  </project></event></library>\n</fcpxml>\n",
        rate.round() as i64,
        xml_escape(title),
        xml_escape(title),
        rat(total_duration_s(clips))
    )
}

/// OBS scene-collection-shaped JSON: one scene, one media source
/// per clip. Authored only; OBS is never launched here.
pub fn obs_scene_json(title: &str, clips: &[Clip]) -> Value {
    json!({
        "name": title,
        "current_scene": title,
        "sources": clips.iter().enumerate().map(|(i, c)| json!({
            "name": c.name,
            "id": "ffmpeg_source",
            "versioned_id": "ffmpeg_source",
            "settings": {"local_file": c.source, "is_local_file": true,
                         "start_s": c.start_s, "end_s": c.end_s},
            "mixers": 255, "enabled": i == 0
        })).collect::<Vec<_>>(),
        "scene_order": [{"name": title}]
    })
}

/// Blender Video Sequencer Python script that would build the
/// strip layout. Generated and returned as text; running it (and
/// any rendering) is Blender's, labelled engine-driven elsewhere.
/// User strings are JSON-encoded, never interpolated raw.
pub fn blender_vse_script(title: &str, clips: &[Clip], fps: f64) -> String {
    let rate = frame_rate(fps);
    let offsets = timeline_offsets(clips);
    let mut lines = vec![
        "import bpy, json".to_string(),
        format!("# {} - generated strip layout; rendering stays Blender's", one_line(title)),
        "scene = bpy.context.scene".to_string(),
        format!("scene.render.fps = {}", rate.round() as i64),
        "seq = scene.sequence_editor_create()".to_string(),
    ];
    for (i, c) in clips.iter().enumerate() {
        lines.push(format!(
            "strip = seq.sequences.new_movie(name={}, filepath={}, channel=1, frame_start={})",
            serde_json::to_string(&c.name).unwrap_or_else(|_| "\"clip\"".into()),
            serde_json::to_string(&c.source).unwrap_or_else(|_| "\"\"".into()),
            (offsets[i] * rate).round() as i64 + 1
        ));
        lines.push(format!(
            "strip.frame_offset_start = {}",
            (c.start_s * rate).round() as i64
        ));
        lines.push(format!(
            "strip.frame_final_duration = {}",
            ((c.duration_s() * rate).round() as i64).max(1)
        ));
        let _ = i;
    }
    lines.join("\n") + "\n"
}

// -- interval / measurement analysis ----------------------------------------

/// Merge overlapping or touching [start, end] intervals, sorted.
pub fn merge_intervals(mut intervals: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    // A reversed pair denotes the same span; normalise instead
    // of silently dropping it (a dropped remove-interval in
    // keep_intervals would keep footage meant to be cut).
    for (a, b) in intervals.iter_mut() {
        if b < a {
            std::mem::swap(a, b);
        }
    }
    intervals.retain(|(s, e)| e > s && s.is_finite() && e.is_finite());
    intervals.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut out: Vec<(f64, f64)> = Vec::new();
    for (s, e) in intervals {
        match out.last_mut() {
            Some(last) if s <= last.1 => last.1 = last.1.max(e),
            _ => out.push((s, e)),
        }
    }
    out
}

/// Complement of `remove` inside [0, duration]: the keep intervals.
pub fn keep_intervals(duration_s: f64, remove: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    if !(duration_s > 0.0) || !duration_s.is_finite() {
        return Vec::new();
    }
    let merged = merge_intervals(
        remove
            .into_iter()
            .map(|(s, e)| (s.clamp(0.0, duration_s), e.clamp(0.0, duration_s)))
            .collect(),
    );
    let mut out = Vec::new();
    let mut cursor = 0.0;
    for (s, e) in merged {
        if s > cursor {
            out.push((cursor, s));
        }
        cursor = cursor.max(e);
    }
    if cursor < duration_s {
        out.push((cursor, duration_s));
    }
    out
}

/// Scene boundaries from caller-supplied frame-change scores:
/// `(time_s, score)` samples; a boundary is a sample at/above
/// `threshold` at least `min_gap_s` after the previous boundary.
/// This analyses supplied measurements; decoding frames to get
/// scores stays an engine step.
pub fn detect_scenes(samples: &[(f64, f64)], threshold: f64, min_gap_s: f64) -> Vec<f64> {
    let mut sorted: Vec<(f64, f64)> =
        samples.iter().copied().filter(|(t, s)| t.is_finite() && s.is_finite()).collect();
    sorted.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut out = Vec::new();
    let mut last = f64::NEG_INFINITY;
    for (t, score) in sorted {
        if score >= threshold && t - last >= min_gap_s.max(0.0) && t > 0.0 {
            out.push(t);
            last = t;
        }
    }
    out
}

/// Silence spans from caller-supplied `(time_s, level_db)` samples
/// spaced `step_s` apart: runs below `threshold_db` lasting at
/// least `min_silence_s`. Measurement only; no audio is decoded.
pub fn silence_intervals(
    samples: &[(f64, f64)],
    step_s: f64,
    threshold_db: f64,
    min_silence_s: f64,
) -> Vec<(f64, f64)> {
    if !(step_s > 0.0) || !step_s.is_finite() {
        return Vec::new();
    }
    let mut sorted: Vec<(f64, f64)> =
        samples.iter().copied().filter(|(t, l)| t.is_finite() && l.is_finite()).collect();
    sorted.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut runs = Vec::new();
    let mut run_start: Option<f64> = None;
    let mut prev_t = 0.0;
    for (t, level) in &sorted {
        // A gap wider than the sample step means the span between
        // samples was never measured; it cannot extend a run.
        if run_start.is_some() && *t - prev_t > step_s * 1.5 {
            let start = run_start.take().unwrap();
            runs.push((start, prev_t + step_s));
        }
        if *level < threshold_db {
            if run_start.is_none() {
                run_start = Some(*t);
            }
        } else if let Some(start) = run_start.take() {
            runs.push((start, prev_t + step_s));
        }
        prev_t = *t;
    }
    if let Some(start) = run_start {
        runs.push((start, prev_t + step_s));
    }
    runs.into_iter().filter(|(s, e)| e - s >= min_silence_s.max(0.0)).collect()
}

/// Gain decision from supplied loudness measurements: wanted gain
/// to reach `target_lufs`, limited so true peak stays under
/// `ceiling_dbtp`. Measurement/processing stay engine work.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoudnessDecision {
    pub wanted_gain_db: f64,
    pub applied_gain_db: f64,
    pub limited_by_peak: bool,
    pub predicted_peak_dbtp: f64,
    pub reaches_target: bool,
}

pub fn loudness_gain_decision(
    measured_lufs: f64,
    target_lufs: f64,
    true_peak_dbtp: f64,
    ceiling_dbtp: f64,
) -> LoudnessDecision {
    if ![measured_lufs, target_lufs, true_peak_dbtp, ceiling_dbtp]
        .iter()
        .all(|v| v.is_finite())
    {
        // Never hand an engine a NaN/inf gain: apply nothing and
        // say the target is not reached.
        return LoudnessDecision {
            wanted_gain_db: 0.0,
            applied_gain_db: 0.0,
            limited_by_peak: false,
            predicted_peak_dbtp: if true_peak_dbtp.is_finite() {
                true_peak_dbtp
            } else if ceiling_dbtp.is_finite() {
                ceiling_dbtp
            } else {
                0.0
            },
            reaches_target: false,
        };
    }
    let wanted = target_lufs - measured_lufs;
    let headroom = ceiling_dbtp - true_peak_dbtp;
    let applied = wanted.min(headroom);
    LoudnessDecision {
        wanted_gain_db: wanted,
        applied_gain_db: applied,
        limited_by_peak: applied < wanted,
        predicted_peak_dbtp: true_peak_dbtp + applied,
        reaches_target: (applied - wanted).abs() < 1e-9,
    }
}

// -- animation timing / tween / sprite math ---------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Easing {
    Linear,
    EaseIn,
    EaseOut,
    EaseInOut,
    Hold,
}

impl Easing {
    pub fn parse(name: &str) -> Easing {
        match name {
            "ease-in" | "ease_in" => Easing::EaseIn,
            "ease-out" | "ease_out" => Easing::EaseOut,
            "ease-in-out" | "ease_in_out" => Easing::EaseInOut,
            "hold" | "step" => Easing::Hold,
            _ => Easing::Linear,
        }
    }
    pub fn apply(&self, t: f64) -> f64 {
        let t = if t.is_finite() { t.clamp(0.0, 1.0) } else { 0.0 };
        match self {
            Easing::Linear => t,
            Easing::EaseIn => t * t,
            Easing::EaseOut => 1.0 - (1.0 - t) * (1.0 - t),
            Easing::EaseInOut => {
                if t < 0.5 { 2.0 * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(2) / 2.0 }
            }
            Easing::Hold => 0.0,
        }
    }
}

/// Sample a keyframed value track `(time_s, value)` at `at_s`,
/// easing inside the surrounding segment. Outside the track the
/// end values hold.
pub fn sample_keyframes(track: &[(f64, f64)], at_s: f64, easing: Easing) -> Option<f64> {
    if track.is_empty() || !at_s.is_finite() {
        return None;
    }
    let mut pts: Vec<(f64, f64)> =
        track.iter().copied().filter(|(t, v)| t.is_finite() && v.is_finite()).collect();
    if pts.is_empty() {
        return None;
    }
    pts.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    if at_s < pts[0].0 {
        return Some(pts[0].1);
    }
    if at_s >= pts[pts.len() - 1].0 {
        return Some(pts[pts.len() - 1].1);
    }
    for pair in pts.windows(2) {
        let (t0, v0) = pair[0];
        let (t1, v1) = pair[1];
        // Half-open segment: at an exact keyframe instant the
        // segment starting there wins, so Hold steps apply from
        // their keyframe and a later duplicate time overrides.
        if at_s >= t0 && at_s < t1 && t1 > t0 {
            let local = easing.apply((at_s - t0) / (t1 - t0));
            return Some(v0 + (v1 - v0) * local);
        }
    }
    Some(pts[pts.len() - 1].1)
}

/// Exposure-sheet rows for drawn animation: each drawing held for
/// `hold_frames` at `fps` ("on ones/twos/threes").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExposureRow {
    pub drawing: usize,
    pub start_frame: usize,
    pub end_frame: usize,
    pub start_s: f64,
    pub duration_s: f64,
}

pub fn exposure_sheet(drawings: usize, hold_frames: usize, fps: f64) -> Vec<ExposureRow> {
    let hold = hold_frames.max(1);
    let rate = if fps > 0.0 && fps.is_finite() { fps } else { 24.0 };
    (0..drawings)
        .map(|i| ExposureRow {
            drawing: i + 1,
            start_frame: i.saturating_mul(hold).saturating_add(1),
            end_frame: i.saturating_add(1).saturating_mul(hold),
            start_s: i as f64 * hold as f64 / rate,
            duration_s: hold as f64 / rate,
        })
        .collect()
}

/// Sprite-sheet grid layout: cell rects in row-major order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpriteCell {
    pub index: usize,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

pub fn sprite_sheet(
    frames: usize,
    frame_w: u32,
    frame_h: u32,
    columns: u32,
    padding: u32,
) -> EResult<(u32, u32, Vec<SpriteCell>)> {
    if frames == 0 || frame_w == 0 || frame_h == 0 || columns == 0 {
        return Err(EngineError::input(
            "sprite sheet needs frames, frame size and columns above zero",
        ));
    }
    // Checked wide math throughout: sheet dimensions past u32 are
    // an input error, never a panic or a wrapped small sheet.
    let frames_u32 = u32::try_from(frames)
        .map_err(|_| EngineError::input("sprite sheet frame count past u32"))?;
    let cols = u128::from(columns.min(frames_u32));
    let rows = u128::from(frames_u32).div_ceil(cols);
    let (fw, fh, pad) = (u128::from(frame_w), u128::from(frame_h), u128::from(padding));
    let sheet_w = u32::try_from(cols * fw + (cols + 1) * pad)
        .map_err(|_| EngineError::input("sprite sheet width past u32"))?;
    let sheet_h = u32::try_from(rows * fh + (rows + 1) * pad)
        .map_err(|_| EngineError::input("sprite sheet height past u32"))?;
    let cells = (0..frames)
        .map(|i| {
            let (col, row) = ((i as u128) % cols, (i as u128) / cols);
            SpriteCell {
                index: i,
                x: (pad + col * (fw + pad)) as u32,
                y: (pad + row * (fh + pad)) as u32,
                width: frame_w,
                height: frame_h,
            }
        })
        .collect();
    Ok((sheet_w, sheet_h, cells))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clips() -> Vec<Clip> {
        vec![
            Clip::new("Intro", "intro.mp4", 0.0, 4.0).unwrap(),
            Clip::new("Main & <demo>", "main.mp4", 10.0, 25.0).unwrap(),
        ]
    }

    #[test]
    fn interchange_documents_are_real_and_escaped() {
        let edl = edl_cmx3600("Demo", &clips(), 25.0).unwrap();
        assert!(edl.contains("001  AX"));
        assert!(edl.contains("00:00:10:00 00:00:25:00 00:00:04:00 00:00:19:00"), "{edl}");
        let otio = otio_json("Demo", &clips(), 25.0);
        assert_eq!(otio["tracks"]["children"][0]["children"][1]["name"], "Main & <demo>");
        assert_eq!(
            otio["tracks"]["children"][0]["children"][1]["source_range"]["duration"]["value"],
            375.0
        );
        let mlt = mlt_xml("Demo", &clips(), 25.0);
        assert!(mlt.contains("<playlist id=\"main\">") && mlt.contains("main.mp4"));
        let fcpxml = fcpxml("Demo", &clips(), 25.0, 1920, 1080);
        assert!(fcpxml.contains("Main &amp; &lt;demo&gt;"), "{fcpxml}");
        assert!(fcpxml.contains("duration=\"475/25s\""), "{fcpxml}");
        let obs = obs_scene_json("Demo", &clips());
        assert_eq!(obs["sources"][0]["settings"]["local_file"], "intro.mp4");
        let vse = blender_vse_script("Demo", &clips(), 25.0);
        assert!(vse.contains("new_movie") && vse.contains("\"Main & <demo>\""));
        assert!(Clip::new("x", "y.mp4", 5.0, 5.0).is_err());
        assert!(edl_cmx3600("x", &[], 25.0).is_err());
    }

    #[test]
    fn interval_scene_silence_and_loudness_math() {
        assert_eq!(merge_intervals(vec![(5.0, 8.0), (0.0, 6.0), (20.0, 21.0)]),
                   vec![(0.0, 8.0), (20.0, 21.0)]);
        assert_eq!(keep_intervals(30.0, vec![(10.0, 18.0), (60.0, 63.0)]),
                   vec![(0.0, 10.0), (18.0, 30.0)]);
        let scores = [(0.0, 0.9), (2.0, 0.8), (2.4, 0.95), (9.0, 0.7), (12.0, 0.2)];
        assert_eq!(detect_scenes(&scores, 0.6, 1.0), vec![2.0, 9.0]);
        let levels = [(0.0, -20.0), (0.5, -60.0), (1.0, -61.0), (1.5, -59.0), (2.0, -18.0)];
        assert_eq!(silence_intervals(&levels, 0.5, -45.0, 1.0), vec![(0.5, 2.0)]);
        let d = loudness_gain_decision(-23.0, -14.0, -6.0, -1.0);
        assert_eq!(d.wanted_gain_db, 9.0);
        assert_eq!(d.applied_gain_db, 5.0);
        assert!(d.limited_by_peak && !d.reaches_target);
        assert_eq!(d.predicted_peak_dbtp, -1.0);
    }

    #[test]
    fn tween_exposure_and_sprite_math() {
        let track = [(0.0, 0.0), (2.0, 100.0)];
        assert_eq!(sample_keyframes(&track, 1.0, Easing::Linear), Some(50.0));
        assert_eq!(sample_keyframes(&track, 1.0, Easing::EaseIn), Some(25.0));
        assert_eq!(sample_keyframes(&track, 5.0, Easing::Linear), Some(100.0));
        assert_eq!(sample_keyframes(&[], 0.0, Easing::Linear), None);
        let sheet = exposure_sheet(12, 2, 24.0);
        assert_eq!(sheet.len(), 12);
        assert_eq!(sheet[11].end_frame, 24);
        assert_eq!(sheet[11].start_s, 22.0 / 24.0);
        let (w, h, cells) = sprite_sheet(10, 64, 64, 4, 2).unwrap();
        assert_eq!((w, h), (266, 200));
        assert_eq!((cells[9].x, cells[9].y), (68, 134));
        assert!(sprite_sheet(0, 64, 64, 4, 0).is_err());
    }
}
