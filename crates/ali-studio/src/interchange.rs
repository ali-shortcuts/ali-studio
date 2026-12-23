//! Interchange round (2026-12-15): timeline + subtitle exchange
//! with other editors, real writers AND readers, round-trip tested.
//!
//! Formats: CMX3600 EDL, FCPXML (Final Cut Pro), XMEML (Premiere
//! Pro), expanded OTIO (markers / any transition kind / effects +
//! Ali Studio metadata; the older minimal subset in `lib.rs`
//! `to_otio_value` / `from_otio_json` is unchanged), CSV shot list,
//! and SRT / WebVTT / ASS subtitle conversion.
//!
//! Honesty rules, same as the rest of the crate:
//! - Nothing is silently dropped. Every field a format cannot
//!   express is named in the report's `warnings` (lossy, labelled),
//!   and the report travels with CLI/MCP/GUI output.
//! - Unknown/garbage input refuses `input` with the offending line
//!   or element named; a half-parsed timeline is never returned.
//! - Where a format has no standard field (EDL markers, CSV
//!   transitions, OTIO speed), we write a clearly-marked comment /
//!   column / metadata key that our own reader restores, and the
//!   warning says other tools will ignore it.
//!
//! Timeline model notes: clip position is derived. A transition
//! overlaps its neighbours by in_offset+out_offset, so the next
//! clip's record start is prev_end - (in+out). Placements below
//! compute record positions with that overlap subtracted, which is
//! what EDL/FCPXML/XMEML/CSV record timecodes mean.

use crate::{
    Clip, Marker, Project, RationalTime, TimeRange, Timeline, TimelineItem, Track, TrackKind,
    Transition, VideoError,
};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn input(msg: impl Into<String>) -> VideoError {
    VideoError::InvalidInput(msg.into())
}

/// Timeline formats this module reads/writes.
pub const TIMELINE_FORMATS: [&str; 5] = ["edl", "fcpxml", "xmeml", "otio", "csv"];
/// Subtitle formats this module converts between.
pub const SUBTITLE_FORMATS: [&str; 3] = ["srt", "vtt", "ass"];

#[derive(Debug, Clone, Serialize)]
pub struct InterchangeReport {
    pub format: String,
    /// "export" | "import" | "subtitle-convert"
    pub direction: String,
    pub path: String,
    pub project_name: String,
    pub clips: usize,
    pub tracks: usize,
    pub markers: usize,
    pub duration_s: f64,
    /// Every lossy / ignored / non-standard field, named.
    pub warnings: Vec<String>,
}

impl InterchangeReport {
    pub fn line(&self) -> String {
        format!(
            "{} {} {}: {:?} {} clip(s), {} track(s), {} marker(s), {:.3}s{}",
            self.direction,
            self.format,
            self.path,
            self.project_name,
            self.clips,
            self.tracks,
            self.markers,
            self.duration_s,
            if self.warnings.is_empty() {
                String::new()
            } else {
                format!(" ({} warning(s))", self.warnings.len())
            }
        )
    }
}

/// Detect a timeline/subtitle format from a path extension.
/// `.xml` is ambiguous (FCPXML vs XMEML) and returns None here;
/// import sniffs the content for `.xml`.
pub fn detect_format(path: &Path) -> Option<&'static str> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "edl" => Some("edl"),
        "fcpxml" => Some("fcpxml"),
        "xmeml" => Some("xmeml"),
        "otio" => Some("otio"),
        "csv" => Some("csv"),
        "srt" => Some("srt"),
        "vtt" => Some("vtt"),
        "ass" | "ssa" => Some("ass"),
        _ => None,
    }
}

fn normalize_format(fmt: &str, allowed: &[&str], what: &str) -> Result<String, VideoError> {
    let f = fmt.trim().to_ascii_lowercase();
    let f = match f.as_str() {
        "cmx3600" | "cmx" => "edl".to_string(),
        "fcp" | "finalcut" | "final-cut" => "fcpxml".to_string(),
        "premiere" | "fcp7" | "fcp7xml" => "xmeml".to_string(),
        "webvtt" => "vtt".to_string(),
        "ssa" => "ass".to_string(),
        "shotlist" | "shot-list" => "csv".to_string(),
        _ => f,
    };
    if allowed.contains(&f.as_str()) {
        Ok(f)
    } else {
        Err(input(format!(
            "unknown {what} format {fmt:?} (expected {})",
            allowed.join(" | ")
        )))
    }
}

// ---------------------------------------------------------------------------
// Placements: derived record positions with transition overlap
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct PlacedClip {
    track: usize,
    clip: Clip,
    /// Record (timeline) start frame.
    record_start: i64,
    /// Effective record duration frames (source / speed).
    record_duration: i64,
    /// Transition into this clip: (kind, total frames, in_offset, out_offset).
    transition_in: Option<(String, i64, i64, i64)>,
}

#[derive(Debug, Clone)]
struct PlacedGap {
    track: usize,
    record_start: i64,
    duration: i64,
}

fn placements(timeline: &Timeline) -> (Vec<PlacedClip>, Vec<PlacedGap>, i64) {
    let mut clips = Vec::new();
    let mut gaps = Vec::new();
    let mut total = 0i64;
    for (ti, track) in timeline.tracks.iter().enumerate() {
        let mut cursor = 0i64;
        let mut pending: Option<(String, i64, i64, i64)> = None;
        for item in &track.items {
            match item {
                TimelineItem::Clip(c) => {
                    let dur = c.duration_frames().max(0);
                    clips.push(PlacedClip {
                        track: ti,
                        clip: c.clone(),
                        record_start: cursor,
                        record_duration: dur,
                        transition_in: pending.take(),
                    });
                    cursor += dur;
                }
                TimelineItem::Gap { duration } => {
                    let dur = duration.value.max(0);
                    gaps.push(PlacedGap {
                        track: ti,
                        record_start: cursor,
                        duration: dur,
                    });
                    cursor += dur;
                    pending = None;
                }
                TimelineItem::Transition(t) => {
                    let total_t = (t.in_offset.value + t.out_offset.value).max(0);
                    // Overlap: the next clip starts total_t frames
                    // before this cursor (the previous clip's end).
                    cursor = (cursor - total_t).max(0);
                    pending = Some((
                        t.kind.clone(),
                        total_t,
                        t.in_offset.value.max(0),
                        t.out_offset.value.max(0),
                    ));
                }
            }
        }
        total = total.max(cursor);
    }
    (clips, gaps, total)
}

fn timeline_duration_s(timeline: &Timeline) -> f64 {
    let (_, _, total) = placements(timeline);
    if timeline.fps > 0 {
        total as f64 / timeline.fps as f64
    } else {
        0.0
    }
}

/// Lossy-field warnings shared by the non-OTIO writers. `format`
/// names what the target cannot express; OTIO-expanded carries
/// these in metadata instead, so it does not call this.
fn lossy_warnings(project: &Project, format: &str) -> Vec<String> {
    let mut w = Vec::new();
    let tl = &project.timeline;
    if !project.sequences.is_empty() {
        w.push(format!(
            "{} nested sequence(s) not expressible in {format}; sequence clips export as their source path (render the sequence first for a faithful exchange)",
            project.sequences.len()
        ));
    }
    for track in &tl.tracks {
        if track.kind == TrackKind::Adjustment && !track.items.is_empty() {
            w.push(format!(
                "adjustment track {:?} exports as a plain video track in {format}; its effects do not apply to the composite below there",
                track.name
            ));
        }
        if track.locked {
            w.push(format!("track {:?} locked state not expressible in {format}", track.name));
        }
        if track.muted || track.solo || track.hidden {
            w.push(format!(
                "track {:?} muted/solo/hidden state not expressible in {format} (clips still exported)",
                track.name
            ));
        }
        if track.volume_db != 0.0 || track.pan != 0.0 {
            w.push(format!(
                "track {:?} mixer volume_db={} pan={} not expressible in {format}",
                track.name, track.volume_db, track.pan
            ));
        }
        for item in &track.items {
            if let TimelineItem::Clip(c) = item {
                if c.mask.is_some() {
                    w.push(format!("clip {:?} mask not expressible in {format}", c.name));
                }
                if let Some(g) = &c.group {
                    w.push(format!("clip {:?} editor group {g:?} not expressible in {format}", c.name));
                }
                if c.sequence_ref.is_some() {
                    w.push(format!(
                        "clip {:?} is a nested-sequence reference; {format} carries only its source path",
                        c.name
                    ));
                }
            }
        }
    }
    w
}

// ---------------------------------------------------------------------------
// Small text helpers: timecode, XML, CSV
// ---------------------------------------------------------------------------

/// Non-drop-frame timecode HH:MM:SS:FF at `fps`.
pub fn frames_to_timecode(frames: i64, fps: i32) -> String {
    let fps = fps.max(1) as i64;
    let f = frames.max(0);
    let (h, m, s, ff) = (
        f / (fps * 3600),
        (f / (fps * 60)) % 60,
        (f / fps) % 60,
        f % fps,
    );
    format!("{h:02}:{m:02}:{s:02}:{ff:02}")
}

pub fn timecode_to_frames(tc: &str, fps: i32) -> Result<i64, VideoError> {
    let parts: Vec<&str> = tc.trim().split([':', ';']).collect();
    if parts.len() != 4 {
        return Err(input(format!("bad timecode {tc:?} (expected HH:MM:SS:FF)")));
    }
    let mut nums = [0i64; 4];
    for (i, p) in parts.iter().enumerate() {
        nums[i] = p
            .trim()
            .parse()
            .map_err(|_| input(format!("bad timecode {tc:?}")))?;
    }
    let fps = fps.max(1) as i64;
    if nums[1] >= 60 || nums[2] >= 60 || nums[3] >= fps {
        return Err(input(format!(
            "timecode {tc:?} component out of range at {fps} fps"
        )));
    }
    Ok(((nums[0] * 60 + nums[1]) * 60 + nums[2]) * fps + nums[3])
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

/// Minimal XML tokenizer: enough for FCPXML/XMEML interchange files
/// (elements, attributes, text, comments, PI, doctype). Not a
/// general XML parser: no namespaces/DTD entities beyond the five
/// predefined ones; unknown entities pass through literally.
#[derive(Debug, Clone, PartialEq)]
enum XmlTok {
    Start {
        name: String,
        attrs: BTreeMap<String, String>,
        self_closing: bool,
    },
    End {
        name: String,
    },
    Text(String),
}

/// Hardening caps: deeply nested XML would overflow the stack in
/// recursive tree walks / Drop; token floods exhaust memory.
const MAX_XML_DEPTH: usize = 128;
const MAX_XML_TOKENS: usize = 2_000_000;

fn xml_tokenize(text: &str) -> Result<Vec<XmlTok>, VideoError> {
    let bytes = text.as_bytes();
    let mut toks = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            if text[i..].starts_with("<!--") {
                let end = text[i..]
                    .find("-->")
                    .ok_or_else(|| input("XML: unterminated comment"))?;
                i += end + 3;
                continue;
            }
            if text[i..].starts_with("<?") || text[i..].starts_with("<!") {
                let end = text[i..]
                    .find('>')
                    .ok_or_else(|| input("XML: unterminated declaration"))?;
                i += end + 1;
                continue;
            }
            let end = find_tag_end(text, i)?;
            let inner = &text[i + 1..end];
            if let Some(name) = inner.strip_prefix('/') {
                toks.push(XmlTok::End {
                    name: name.trim().to_string(),
                });
            } else {
                let self_closing = inner.trim_end().ends_with('/');
                let inner = inner.trim_end().trim_end_matches('/');
                let (name, attrs) = parse_tag(inner)?;
                toks.push(XmlTok::Start {
                    name,
                    attrs,
                    self_closing,
                });
            }
            i = end + 1;
        } else {
            let next = text[i..].find('<').map(|p| i + p).unwrap_or(bytes.len());
            let raw = &text[i..next];
            if !raw.trim().is_empty() {
                toks.push(XmlTok::Text(xml_unescape(raw.trim())));
            }
            i = next;
        }
        if toks.len() > MAX_XML_TOKENS {
            return Err(input(format!(
                "XML: over {MAX_XML_TOKENS} tokens — refusing (parser cap)"
            )));
        }
    }
    Ok(toks)
}

fn find_tag_end(text: &str, start: usize) -> Result<usize, VideoError> {
    let bytes = text.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = start + 1;
    while i < bytes.len() {
        match (quote, bytes[i]) {
            (Some(q), b) if b == q => quote = None,
            (None, b'"') | (None, b'\'') => quote = Some(bytes[i]),
            (None, b'>') => return Ok(i),
            _ => {}
        }
        i += 1;
    }
    Err(input("XML: unterminated tag"))
}

fn parse_tag(inner: &str) -> Result<(String, BTreeMap<String, String>), VideoError> {
    let inner = inner.trim();
    let mut split = inner.splitn(2, char::is_whitespace);
    let name = split.next().unwrap_or("").to_string();
    if name.is_empty() {
        return Err(input("XML: empty tag name"));
    }
    let rest = split.next().unwrap_or("");
    let mut attrs = BTreeMap::new();
    let chars: Vec<char> = rest.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        let start = i;
        while i < chars.len() && chars[i] != '=' && !chars[i].is_whitespace() {
            i += 1;
        }
        let key: String = chars[start..i].iter().collect();
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        if i >= chars.len() || chars[i] != '=' {
            // Valueless attribute: keep as empty, never guess.
            if !key.is_empty() {
                attrs.insert(key, String::new());
            }
            continue;
        }
        i += 1; // '='
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        if i >= chars.len() || (chars[i] != '"' && chars[i] != '\'') {
            return Err(input(format!("XML: attribute {key:?} value not quoted")));
        }
        let q = chars[i];
        i += 1;
        let start = i;
        while i < chars.len() && chars[i] != q {
            i += 1;
        }
        if i >= chars.len() {
            return Err(input(format!("XML: attribute {key:?} unterminated")));
        }
        let value: String = chars[start..i].iter().collect();
        i += 1;
        attrs.insert(key, xml_unescape(&value));
    }
    Ok((name, attrs))
}

fn csv_escape(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_string()
    }
}

/// RFC-4180-ish CSV row parser (quoted fields, doubled quotes).
fn csv_parse(text: &str) -> Result<Vec<Vec<String>>, VideoError> {
    let mut rows = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut chars = text.chars().peekable();
    let mut in_quotes = false;
    let mut field_started = false;
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(c);
            }
        } else {
            match c {
                '"' if !field_started => {
                    in_quotes = true;
                    field_started = true;
                }
                ',' => {
                    row.push(std::mem::take(&mut field));
                    field_started = false;
                }
                '\n' => {
                    row.push(std::mem::take(&mut field));
                    field_started = false;
                    if row.iter().any(|f| !f.trim().is_empty()) {
                        rows.push(std::mem::take(&mut row));
                    } else {
                        row.clear();
                    }
                }
                '\r' => {}
                _ => {
                    field.push(c);
                    field_started = true;
                }
            }
        }
    }
    if in_quotes {
        return Err(input("CSV: unterminated quoted field"));
    }
    if field_started || !field.is_empty() || !row.is_empty() {
        row.push(field);
        if row.iter().any(|f| !f.trim().is_empty()) {
            rows.push(row);
        }
    }
    Ok(rows)
}

fn rt(frames: i64, fps: i32) -> RationalTime {
    RationalTime {
        value: frames,
        rate: fps,
    }
}

fn clip_from_parts(
    name: String,
    source: PathBuf,
    source_start_f: i64,
    source_duration_f: i64,
    fps: i32,
) -> Clip {
    Clip {
        name,
        source,
        source_range: TimeRange {
            start: rt(source_start_f.max(0), fps),
            duration: rt(source_duration_f.max(0), fps),
        },
        ..Default::default()
    }
}

/// Rebuild track items from record placements (reader side):
/// sorts by record start, inserts gaps, and turns an overlap with
/// the previous clip into a transition (kind from `transition_in`
/// when the format carried one, else cross_dissolve).
fn items_from_placements(
    mut placed: Vec<PlacedClip>,
    fps: i32,
    warnings: &mut Vec<String>,
    track_name: &str,
) -> Vec<TimelineItem> {
    placed.sort_by_key(|p| p.record_start);
    let mut items = Vec::new();
    let mut cursor = 0i64;
    for p in placed {
        if p.record_start > cursor {
            items.push(TimelineItem::Gap {
                duration: rt(p.record_start - cursor, fps),
            });
            cursor = p.record_start;
        } else if p.record_start < cursor {
            let overlap = cursor - p.record_start;
            let (kind, in_off, out_off) = match &p.transition_in {
                Some((k, _total, i, o)) => (k.clone(), *i, *o),
                None => {
                    warnings.push(format!(
                        "track {track_name:?}: clip {:?} overlaps previous by {overlap} frame(s) with no transition named; imported as cross_dissolve",
                        p.clip.name
                    ));
                    ("cross_dissolve".to_string(), overlap / 2, overlap - overlap / 2)
                }
            };
            // Normalise offsets to the measured overlap.
            let (in_off, out_off) = if in_off + out_off == overlap {
                (in_off, out_off)
            } else {
                (overlap / 2, overlap - overlap / 2)
            };
            items.push(TimelineItem::Transition(Transition {
                kind,
                in_offset: rt(in_off, fps),
                out_offset: rt(out_off, fps),
            }));
            cursor = p.record_start;
        }
        cursor += p.record_duration;
        items.push(TimelineItem::Clip(p.clip));
    }
    items
}

fn write_output(path: &Path, text: &str) -> Result<(), VideoError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    std::fs::write(path, text)?;
    Ok(())
}

fn read_input(path: &Path, what: &str) -> Result<String, VideoError> {
    crate::driver_common::read_text_capped(
        path,
        crate::driver_common::CAP_PROJECT,
        what,
    )
    .map_err(|e| input(e.message()))
}

// ---------------------------------------------------------------------------
// CMX3600 EDL
// ---------------------------------------------------------------------------

fn edl_reel(source: &Path, used: &mut BTreeMap<String, String>) -> String {
    // CMX3600 reel: <=8 chars, uppercase alphanumerics.
    let stem = source
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "CLIP".to_string());
    let mut reel: String = stem
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .take(8)
        .collect();
    if reel.is_empty() {
        reel = "CLIP".to_string();
    }
    // Distinct sources sharing an 8-char reel get a numeric suffix;
    // the full path rides in the SOURCE FILE comment regardless.
    let src = source.to_string_lossy().into_owned();
    if let Some(existing) = used.get(&reel) {
        if existing != &src {
            for n in 2..100 {
                let cand = format!("{}{}", &reel[..reel.len().min(6)], n);
                if !used.contains_key(&cand) {
                    reel = cand;
                    break;
                }
            }
        }
    }
    used.insert(reel.clone(), src);
    reel
}

fn edl_channel(track: &Track, video_idx: usize, audio_idx: usize) -> String {
    match track.kind {
        TrackKind::Video | TrackKind::Adjustment => {
            if video_idx == 0 {
                "V".to_string()
            } else {
                format!("V{}", video_idx + 1)
            }
        }
        TrackKind::Audio => {
            if audio_idx == 0 {
                "A".to_string()
            } else {
                format!("A{}", audio_idx + 1)
            }
        }
    }
}

fn write_edl(project: &Project) -> (String, Vec<String>) {
    let tl = &project.timeline;
    let fps = tl.fps.max(1);
    let mut warnings = lossy_warnings(project, "EDL");
    warnings.push(
        "EDL: markers/effects/disabled state ride in '* ' comment lines (Ali Studio / Resolve style); tools that strip comments lose them"
            .to_string(),
    );
    let (clips, gaps, _total) = placements(tl);
    // Channel per track.
    let (mut vi, mut ai) = (0usize, 0usize);
    let mut channels: Vec<String> = Vec::new();
    for track in &tl.tracks {
        channels.push(edl_channel(track, vi, ai));
        match track.kind {
            TrackKind::Audio => ai += 1,
            _ => vi += 1,
        }
    }
    if vi > 1 {
        warnings.push(format!(
            "EDL: {vi} video tracks exported as V/V2/... channels; classic CMX3600 readers may only honour V"
        ));
    }
    // Events: clips + gaps (BL), sorted by record start then track.
    #[derive(Clone)]
    enum Ev {
        Clip(PlacedClip),
        Gap(PlacedGap),
    }
    let mut events: Vec<(i64, usize, Ev)> = Vec::new();
    for c in clips {
        events.push((c.record_start, c.track, Ev::Clip(c)));
    }
    for g in gaps {
        if g.duration > 0 {
            events.push((g.record_start, g.track, Ev::Gap(g)));
        }
    }
    events.sort_by_key(|(start, track, _)| (*start, *track));

    let title: String = project
        .name
        .chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect();
    let mut out = format!("TITLE: {title}\nFCM: NON-DROP FRAME\n\n");
    let mut reels: BTreeMap<String, String> = BTreeMap::new();
    for (n, (_start, track_idx, ev)) in events.iter().enumerate() {
        let num = n + 1;
        let channel = &channels[*track_idx];
        match ev {
            Ev::Gap(g) => {
                out.push_str(&format!(
                    "{num:03}  BL       {channel:<8} C        {} {} {} {}\n",
                    frames_to_timecode(0, fps),
                    frames_to_timecode(g.duration, fps),
                    frames_to_timecode(g.record_start, fps),
                    frames_to_timecode(g.record_start + g.duration, fps),
                ));
            }
            Ev::Clip(p) => {
                let c = &p.clip;
                let reel = edl_reel(&c.source, &mut reels);
                let src_in = c.source_range.start.value;
                let src_out = src_in + c.source_range.duration.value;
                let (trans, trans_dur) = match &p.transition_in {
                    Some((kind, total, _, _)) => {
                        let code = match kind.as_str() {
                            "cross_dissolve" | "dissolve" | "fade_black" => {
                                if kind == "fade_black" {
                                    warnings.push(format!(
                                        "EDL: fade_black into {:?} exported as dissolve D (CMX3600 has no fade-to-black event here)",
                                        c.name
                                    ));
                                }
                                "D".to_string()
                            }
                            "wipe" | "slide" => "W001".to_string(),
                            other => {
                                warnings.push(format!(
                                    "EDL: transition {other:?} into {:?} exported as dissolve D (kind kept in comment)",
                                    c.name
                                ));
                                "D".to_string()
                            }
                        };
                        (code, *total)
                    }
                    None => ("C".to_string(), 0),
                };
                if trans == "C" {
                    out.push_str(&format!(
                        "{num:03}  {reel:<8} {channel:<8} C        {} {} {} {}\n",
                        frames_to_timecode(src_in, fps),
                        frames_to_timecode(src_out, fps),
                        frames_to_timecode(p.record_start, fps),
                        frames_to_timecode(p.record_start + p.record_duration, fps),
                    ));
                } else {
                    out.push_str(&format!(
                        "{num:03}  {reel:<8} {channel:<8} {trans:<8} {trans_dur:03} {} {} {} {}\n",
                        frames_to_timecode(src_in, fps),
                        frames_to_timecode(src_out, fps),
                        frames_to_timecode(p.record_start, fps),
                        frames_to_timecode(p.record_start + p.record_duration, fps),
                    ));
                }
                if (c.speed - 1.0).abs() > 1e-9 {
                    // CMX3600 motion effect: M2 <reel> <play fps> <src in>.
                    out.push_str(&format!(
                        "M2   {reel:<8} {:>7.1} {}\n",
                        fps as f64 * c.speed,
                        frames_to_timecode(src_in, fps)
                    ));
                }
                out.push_str(&format!("* FROM CLIP NAME: {}\n", c.name.replace('\n', " ")));
                out.push_str(&format!(
                    "* SOURCE FILE: {}\n",
                    c.source.to_string_lossy()
                ));
                if let Some((kind, _, i, o)) = &p.transition_in {
                    out.push_str(&format!("* TRANSITION: {kind} in={i} out={o}\n"));
                }
                if !c.effects.is_empty() {
                    out.push_str(&format!("* EFFECTS: {}\n", c.effects.join(",")));
                }
                if !c.enabled {
                    out.push_str("* DISABLED\n");
                }
            }
        }
    }
    for m in &tl.markers {
        out.push_str(&format!(
            "* MARKER {} {}\n",
            frames_to_timecode(m.time.value, fps),
            m.comment.replace('\n', " ")
        ));
    }
    (out, warnings)
}

fn read_edl(text: &str, fps_hint: i32) -> Result<(Project, Vec<String>), VideoError> {
    let mut warnings = Vec::new();
    let mut title = "edl-import".to_string();
    let fps = if fps_hint > 0 { fps_hint } else { 30 };
    // channel -> placed clips
    let mut by_channel: BTreeMap<String, Vec<PlacedClip>> = BTreeMap::new();
    let mut channel_order: Vec<String> = Vec::new();
    let mut markers: Vec<Marker> = Vec::new();
    // Pending comment metadata for the most recent event.
    let mut last: Option<(String, usize)> = None; // (channel, index in its vec)
    let mut saw_event = false;
    for (lineno, raw) in text.lines().enumerate() {
        let line = raw.trim_end();
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(t) = trimmed.strip_prefix("TITLE:") {
            title = t.trim().to_string();
            continue;
        }
        if trimmed.starts_with("FCM:") {
            if trimmed.to_ascii_uppercase().contains("DROP") && !trimmed.to_ascii_uppercase().contains("NON-DROP") {
                warnings.push(
                    "EDL: drop-frame timecode declared; frames imported as non-drop (record positions may drift on long timelines)"
                        .to_string(),
                );
            }
            continue;
        }
        if let Some(comment) = trimmed.strip_prefix('*') {
            let comment = comment.trim();
            if let Some(rest) = comment.strip_prefix("MARKER ") {
                let mut it = rest.splitn(2, ' ');
                let tc = it.next().unwrap_or("");
                let frame = timecode_to_frames(tc, fps)
                    .map_err(|e| input(format!("EDL line {}: {e}", lineno + 1)))?;
                markers.push(Marker {
                    time: rt(frame, fps),
                    comment: it.next().unwrap_or("").trim().to_string(),
                });
                continue;
            }
            let Some((channel, idx)) = last.clone() else {
                continue;
            };
            let Some(placed) = by_channel.get_mut(&channel).and_then(|v| v.get_mut(idx)) else {
                continue;
            };
            if let Some(name) = comment.strip_prefix("FROM CLIP NAME:") {
                placed.clip.name = name.trim().to_string();
            } else if let Some(src) = comment.strip_prefix("SOURCE FILE:") {
                placed.clip.source = PathBuf::from(src.trim());
            } else if let Some(fx) = comment.strip_prefix("EFFECTS:") {
                placed.clip.effects = fx
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
            } else if comment == "DISABLED" {
                placed.clip.enabled = false;
            } else if let Some(tr) = comment.strip_prefix("TRANSITION:") {
                // "kind in=N out=M"
                let mut kind = String::new();
                let (mut i_off, mut o_off) = (0i64, 0i64);
                for tok in tr.split_whitespace() {
                    if let Some(v) = tok.strip_prefix("in=") {
                        i_off = v.parse().unwrap_or(0);
                    } else if let Some(v) = tok.strip_prefix("out=") {
                        o_off = v.parse().unwrap_or(0);
                    } else if kind.is_empty() {
                        kind = tok.to_string();
                    }
                }
                if !kind.is_empty() {
                    let total = i_off + o_off;
                    placed.transition_in = Some((kind, total, i_off, o_off));
                }
            }
            continue;
        }
        if trimmed.starts_with("M2") {
            // Motion effect for the previous event: M2 reel fps src-in.
            let fields: Vec<&str> = trimmed.split_whitespace().collect();
            if fields.len() >= 3 {
                if let (Some((channel, idx)), Ok(play_fps)) =
                    (last.clone(), fields[2].parse::<f64>())
                {
                    if play_fps > 0.0 {
                        if let Some(placed) =
                            by_channel.get_mut(&channel).and_then(|v| v.get_mut(idx))
                        {
                            placed.clip.speed = play_fps / fps as f64;
                        }
                    }
                }
            }
            continue;
        }
        // Event line: num reel channel transition [dur] src-in src-out rec-in rec-out
        let fields: Vec<&str> = trimmed.split_whitespace().collect();
        if fields.len() < 8 || fields[0].parse::<u32>().is_err() {
            return Err(input(format!(
                "EDL line {}: not an event/comment line: {trimmed:?}",
                lineno + 1
            )));
        }
        saw_event = true;
        let reel = fields[1].to_string();
        let channel = fields[2].to_string();
        let trans = fields[3].to_ascii_uppercase();
        let (trans_dur, tc) = if trans == "C" {
            (0i64, &fields[4..8])
        } else {
            if fields.len() < 9 {
                return Err(input(format!(
                    "EDL line {}: transition event missing duration/timecodes",
                    lineno + 1
                )));
            }
            let d: i64 = fields[4].parse().map_err(|_| {
                input(format!("EDL line {}: bad transition duration {:?}", lineno + 1, fields[4]))
            })?;
            (d, &fields[5..9])
        };
        let parse_tc = |s: &str| {
            timecode_to_frames(s, fps)
                .map_err(|e| input(format!("EDL line {}: {e}", lineno + 1)))
        };
        let (src_in, src_out, rec_in, rec_out) =
            (parse_tc(tc[0])?, parse_tc(tc[1])?, parse_tc(tc[2])?, parse_tc(tc[3])?);
        if rec_out <= rec_in {
            return Err(input(format!(
                "EDL line {}: record out not after record in",
                lineno + 1
            )));
        }
        if !channel_order.contains(&channel) {
            channel_order.push(channel.clone());
        }
        let entry = by_channel.entry(channel.clone()).or_default();
        if reel == "BL" || reel == "BLACK" {
            // Black/gap event: represented by the record gap itself.
            last = None;
            continue;
        }
        let transition_in = if trans == "C" {
            None
        } else {
            let kind = if trans.starts_with('W') {
                "wipe"
            } else {
                "cross_dissolve"
            };
            Some((
                kind.to_string(),
                trans_dur,
                trans_dur / 2,
                trans_dur - trans_dur / 2,
            ))
        };
        let mut clip = clip_from_parts(
            reel.clone(),
            PathBuf::from(&reel),
            src_in,
            (src_out - src_in).max(0),
            fps,
        );
        // Speed from record vs source duration when they disagree
        // (M2 line, when present, overrides below).
        let rec_dur = rec_out - rec_in;
        let src_dur = (src_out - src_in).max(0);
        if rec_dur > 0 && src_dur > 0 && (src_dur - rec_dur).abs() > 1 {
            clip.speed = src_dur as f64 / rec_dur as f64;
        }
        entry.push(PlacedClip {
            track: 0,
            clip,
            record_start: rec_in,
            record_duration: rec_dur,
            transition_in,
        });
        last = Some((channel, entry.len() - 1));
    }
    if !saw_event {
        return Err(input("EDL: no event lines found"));
    }
    let mut tracks = Vec::new();
    for channel in &channel_order {
        let placed = by_channel.remove(channel).unwrap_or_default();
        let kind = if channel.starts_with('A') {
            TrackKind::Audio
        } else {
            TrackKind::Video
        };
        let items = items_from_placements(placed, fps, &mut warnings, channel);
        tracks.push(Track {
            kind,
            name: channel.clone(),
            items,
            ..Default::default()
        });
    }
    if tracks.iter().all(|t| t.items.is_empty()) {
        return Err(input("EDL: events produced no clips"));
    }
    Ok((
        Project {
            name: title,
            timeline: Timeline {
                fps,
                tracks,
                markers,
            },
            ..Default::default()
        },
        warnings,
    ))
}

// ---------------------------------------------------------------------------
// Tiny XML tree (for FCPXML / XMEML readers)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
struct XmlNode {
    name: String,
    attrs: BTreeMap<String, String>,
    children: Vec<XmlNode>,
    text: String,
}

impl XmlNode {
    fn attr(&self, key: &str) -> Option<&str> {
        self.attrs.get(key).map(|s| s.as_str())
    }
    fn child(&self, name: &str) -> Option<&XmlNode> {
        self.children.iter().find(|c| c.name == name)
    }
    fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a XmlNode> + 'a {
        self.children.iter().filter(move |c| c.name == name)
    }
    fn find_all<'a>(&'a self, name: &'a str, out: &mut Vec<&'a XmlNode>) {
        if self.name == name {
            out.push(self);
        }
        for c in &self.children {
            c.find_all(name, out);
        }
    }
    fn text_trim(&self) -> &str {
        self.text.trim()
    }
}

fn xml_tree(text: &str, what: &str) -> Result<XmlNode, VideoError> {
    let toks = xml_tokenize(text)?;
    let mut stack: Vec<XmlNode> = vec![XmlNode {
        name: "#root".to_string(),
        ..Default::default()
    }];
    for tok in toks {
        match tok {
            XmlTok::Start {
                name,
                attrs,
                self_closing,
            } => {
                let node = XmlNode {
                    name,
                    attrs,
                    children: Vec::new(),
                    text: String::new(),
                };
                if self_closing {
                    stack.last_mut().unwrap().children.push(node);
                } else {
                    if stack.len() > MAX_XML_DEPTH {
                        return Err(input(format!(
                            "{what}: XML nesting over {MAX_XML_DEPTH} levels — refusing (parser cap)"
                        )));
                    }
                    stack.push(node);
                }
            }
            XmlTok::End { name } => {
                if stack.len() <= 1 {
                    return Err(input(format!("{what}: closing </{name}> with no open element")));
                }
                let node = stack.pop().unwrap();
                if node.name != name {
                    return Err(input(format!(
                        "{what}: mismatched </{name}> for open <{}>",
                        node.name
                    )));
                }
                stack.last_mut().unwrap().children.push(node);
            }
            XmlTok::Text(t) => {
                let top = stack.last_mut().unwrap();
                if !top.text.is_empty() {
                    top.text.push(' ');
                }
                top.text.push_str(&t);
            }
        }
    }
    if stack.len() != 1 {
        return Err(input(format!(
            "{what}: unclosed element <{}>",
            stack.last().unwrap().name
        )));
    }
    let root = stack.pop().unwrap();
    root.children
        .into_iter()
        .next()
        .ok_or_else(|| input(format!("{what}: no root element")))
}

fn gcd(a: i64, b: i64) -> i64 {
    let (mut a, mut b) = (a.abs(), b.abs());
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a.max(1)
}

/// FCPXML rational seconds for a frame count: "5s" or "150/30s" reduced.
fn fcpx_time(frames: i64, fps: i32) -> String {
    let fps = fps.max(1) as i64;
    if frames % fps == 0 {
        format!("{}s", frames / fps)
    } else {
        let g = gcd(frames, fps);
        format!("{}/{}s", frames / g, fps / g)
    }
}

fn fcpx_parse_time(s: &str, fps: i32) -> Result<i64, VideoError> {
    let s = s.trim().trim_end_matches('s');
    let seconds = if let Some((n, d)) = s.split_once('/') {
        let n: f64 = n.parse().map_err(|_| input(format!("bad FCPXML time {s:?}")))?;
        let d: f64 = d.parse().map_err(|_| input(format!("bad FCPXML time {s:?}")))?;
        if d == 0.0 {
            return Err(input(format!("bad FCPXML time {s:?} (zero denominator)")));
        }
        n / d
    } else {
        s.parse::<f64>()
            .map_err(|_| input(format!("bad FCPXML time {s:?}")))?
    };
    Ok((seconds * fps.max(1) as f64).round() as i64)
}

fn file_url(path: &Path) -> String {
    let s = path.to_string_lossy().replace('\\', "/");
    if s.starts_with('/') {
        format!("file://{}", s.replace(' ', "%20"))
    } else {
        // Relative paths stay relative-ish; FCP wants absolute file
        // URLs, so this is labelled in the export warnings.
        format!("file:///{}", s.replace(' ', "%20"))
    }
}

fn path_from_file_url(url: &str) -> PathBuf {
    let s = url
        .strip_prefix("file://localhost")
        .or_else(|| url.strip_prefix("file://"))
        .unwrap_or(url);
    PathBuf::from(s.replace("%20", " "))
}

// ---------------------------------------------------------------------------
// FCPXML (Final Cut Pro)
// ---------------------------------------------------------------------------

fn write_fcpxml(project: &Project) -> (String, Vec<String>) {
    let tl = &project.timeline;
    let fps = tl.fps.max(1);
    let mut warnings = lossy_warnings(project, "FCPXML");
    let (clips, gaps, total) = placements(tl);
    // Primary spine = first video track; everything else connected.
    let primary = tl
        .tracks
        .iter()
        .position(|t| t.kind == TrackKind::Video)
        .unwrap_or(usize::MAX);
    // Assets: one per distinct source.
    let mut asset_ids: BTreeMap<String, String> = BTreeMap::new();
    let mut assets_xml = String::new();
    let mut next_id = 2usize;
    for p in &clips {
        let src = p.clip.source.to_string_lossy().into_owned();
        if asset_ids.contains_key(&src) {
            continue;
        }
        let id = format!("r{next_id}");
        next_id += 1;
        asset_ids.insert(src.clone(), id.clone());
        let avail_end = p
            .clip
            .available_range
            .map(|r| r.end().value)
            .unwrap_or_else(|| p.clip.source_range.end().value);
        if !p.clip.source.is_absolute() {
            warnings.push(format!(
                "FCPXML: source {src:?} is relative; FCP expects absolute file URLs — relink on import"
            ));
        }
        let has_audio = if tl.tracks[p.track].kind == TrackKind::Audio {
            "0"
        } else {
            "1"
        };
        assets_xml.push_str(&format!(
            "    <asset id=\"{id}\" name=\"{}\" start=\"0s\" duration=\"{}\" hasVideo=\"1\" hasAudio=\"{has_audio}\" format=\"r1\">\n      <media-rep kind=\"original-media\" src=\"{}\"/>\n    </asset>\n",
            xml_escape(&p.clip.name),
            fcpx_time(avail_end.max(0), fps),
            xml_escape(&file_url(&p.clip.source)),
        ));
    }
    let effect_id = format!("r{next_id}");

    // Spine elements in order: primary clips + gaps + transitions.
    #[derive(Clone)]
    enum Spine {
        Clip(PlacedClip),
        Gap(i64, i64), // start, duration
        Transition(String, i64, i64), // kind, offset, duration
    }
    let mut spine: Vec<Spine> = Vec::new();
    if primary != usize::MAX {
        let mut cursor = 0i64;
        for item in &tl.tracks[primary].items {
            match item {
                TimelineItem::Clip(c) => {
                    let p = clips
                        .iter()
                        .find(|p| p.track == primary && p.record_start == cursor && p.clip.name == c.name)
                        .cloned()
                        .unwrap_or(PlacedClip {
                            track: primary,
                            clip: c.clone(),
                            record_start: cursor,
                            record_duration: c.duration_frames().max(0),
                            transition_in: None,
                        });
                    cursor += p.record_duration;
                    spine.push(Spine::Clip(p));
                }
                TimelineItem::Gap { duration } => {
                    spine.push(Spine::Gap(cursor, duration.value.max(0)));
                    cursor += duration.value.max(0);
                }
                TimelineItem::Transition(t) => {
                    let total_t = (t.in_offset.value + t.out_offset.value).max(0);
                    let offset = (cursor - t.in_offset.value.max(0)).max(0);
                    spine.push(Spine::Transition(t.kind.clone(), offset, total_t));
                    cursor = (cursor - total_t).max(0);
                }
            }
        }
    }
    if spine.is_empty() {
        spine.push(Spine::Gap(0, total.max(0)));
    }
    let spine_start = |s: &Spine| -> i64 {
        match s {
            Spine::Clip(p) => p.record_start,
            Spine::Gap(start, _) => *start,
            Spine::Transition(_, offset, _) => *offset,
        }
    };
    let spine_dur = |s: &Spine| -> i64 {
        match s {
            Spine::Clip(p) => p.record_duration,
            Spine::Gap(_, d) => *d,
            Spine::Transition(_, _, d) => *d,
        }
    };

    // Connected clips grouped under the spine element containing
    // their start (else the first spine element).
    let mut lane_of_track: BTreeMap<usize, i32> = BTreeMap::new();
    let (mut v_lane, mut a_lane) = (0i32, 0i32);
    for (ti, track) in tl.tracks.iter().enumerate() {
        if ti == primary {
            continue;
        }
        let lane = match track.kind {
            TrackKind::Audio => {
                a_lane -= 1;
                a_lane
            }
            _ => {
                v_lane += 1;
                v_lane
            }
        };
        lane_of_track.insert(ti, lane);
    }
    let mut connected: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    for p in clips.iter().filter(|p| p.track != primary) {
        let parent = spine
            .iter()
            .position(|s| {
                !matches!(s, Spine::Transition(..))
                    && p.record_start >= spine_start(s)
                    && p.record_start < spine_start(s) + spine_dur(s).max(1)
            })
            .unwrap_or(0);
        let offset = p.record_start - spine_start(&spine[parent]);
        if offset < 0 || offset >= spine_dur(&spine[parent]).max(1) {
            warnings.push(format!(
                "FCPXML: connected clip {:?} starts outside its spine parent; FCP may reposition it",
                p.clip.name
            ));
        }
        let lane = lane_of_track[&p.track];
        let xml = fcpx_clip_xml(p, &asset_ids, fps, Some((lane, offset)), 10);
        connected.entry(parent).or_default().push(xml);
    }

    let mut spine_xml = String::new();
    for (idx, s) in spine.iter().enumerate() {
        match s {
            Spine::Clip(p) => {
                let mut xml = fcpx_clip_xml(p, &asset_ids, fps, None, 8);
                if let Some(kids) = connected.get(&idx) {
                    // Insert connected clips before the closing tag.
                    if let Some(pos) = xml.rfind("</asset-clip>") {
                        let mut joined = String::new();
                        for k in kids {
                            joined.push_str(k);
                        }
                        xml.insert_str(pos, &joined);
                    }
                }
                spine_xml.push_str(&xml);
            }
            Spine::Gap(start, dur) => {
                spine_xml.push_str(&format!(
                    "        <gap name=\"Gap\" offset=\"{}\" duration=\"{}\">\n",
                    fcpx_time(*start, fps),
                    fcpx_time(*dur, fps)
                ));
                if let Some(kids) = connected.get(&idx) {
                    for k in kids {
                        spine_xml.push_str(k);
                    }
                }
                spine_xml.push_str("        </gap>\n");
            }
            Spine::Transition(kind, offset, dur) => {
                let name = match kind.as_str() {
                    "cross_dissolve" | "dissolve" => "Cross Dissolve",
                    "fade_black" => "Fade to Color",
                    "wipe" | "slide" => "Wipe",
                    other => {
                        warnings.push(format!(
                            "FCPXML: transition {other:?} exported as Cross Dissolve (kind kept in note)"
                        ));
                        "Cross Dissolve"
                    }
                };
                spine_xml.push_str(&format!(
                    "        <transition name=\"{name}\" offset=\"{}\" duration=\"{}\">\n          <filter-video ref=\"{effect_id}\" name=\"{name}\"/>\n          <note>ali-studio transition kind: {}</note>\n        </transition>\n",
                    fcpx_time(*offset, fps),
                    fcpx_time(*dur, fps),
                    xml_escape(kind),
                ));
            }
        }
    }
    // Markers: children of a leading gap are not schema; FCPXML
    // markers live on clips. Attach to the spine via a marker on
    // the first element is wrong too — use <marker> inside the
    // sequence's spine gap trick: a zero-duration gap at 0 is also
    // wrong. Honest approach: markers as <marker> children of the
    // first asset-clip/gap with start relative to it (FCP shows
    // them on that clip), warned.
    if !tl.markers.is_empty() {
        warnings.push(
            "FCPXML: timeline markers attach to the first spine clip (FCPXML has no sequence-level markers); positions preserved"
                .to_string(),
        );
        let mut marker_xml = String::new();
        let base = spine_start(&spine[0]);
        for m in &tl.markers {
            marker_xml.push_str(&format!(
                "          <marker start=\"{}\" duration=\"{}\" value=\"{}\"/>\n",
                fcpx_time((m.time.value - base).max(0), fps),
                fcpx_time(1, fps),
                xml_escape(&m.comment),
            ));
        }
        if let Some(pos) = spine_xml.find("</asset-clip>").or_else(|| spine_xml.find("</gap>")) {
            spine_xml.insert_str(pos, &marker_xml);
        }
    }
    let _ = gaps;
    let out = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE fcpxml>\n<fcpxml version=\"1.10\">\n  <resources>\n    <format id=\"r1\" name=\"AliStudioFormat\" frameDuration=\"{}\" width=\"1920\" height=\"1080\"/>\n{assets_xml}    <effect id=\"{effect_id}\" name=\"Cross Dissolve\" uid=\"FFVideoTransitionCrossDissolve\"/>\n  </resources>\n  <library>\n    <event name=\"Ali Studio\">\n      <project name=\"{}\">\n        <sequence format=\"r1\" duration=\"{}\" tcStart=\"0s\" tcFormat=\"NDF\">\n          <spine>\n{spine_xml}          </spine>\n        </sequence>\n      </project>\n    </event>\n  </library>\n</fcpxml>\n",
        fcpx_time(1, fps),
        xml_escape(&project.name),
        fcpx_time(total.max(0), fps),
    );
    (out, warnings)
}

fn fcpx_clip_xml(
    p: &PlacedClip,
    asset_ids: &BTreeMap<String, String>,
    fps: i32,
    lane_offset: Option<(i32, i64)>,
    indent: usize,
) -> String {
    let c = &p.clip;
    let pad = " ".repeat(indent);
    let ref_id = asset_ids
        .get(&c.source.to_string_lossy().into_owned())
        .cloned()
        .unwrap_or_else(|| "r2".to_string());
    let (lane_attr, offset_frames) = match lane_offset {
        Some((lane, offset)) => (format!(" lane=\"{lane}\""), offset),
        None => (String::new(), p.record_start),
    };
    let enabled = if c.enabled { "" } else { " enabled=\"0\"" };
    let mut xml = format!(
        "{pad}<asset-clip ref=\"{ref_id}\"{lane_attr} offset=\"{}\" name=\"{}\" start=\"{}\" duration=\"{}\"{enabled}>\n",
        fcpx_time(offset_frames, fps),
        xml_escape(&c.name),
        fcpx_time(c.source_range.start.value, fps),
        fcpx_time(p.record_duration, fps),
    );
    if (c.speed - 1.0).abs() > 1e-9 {
        // Linear timeMap: record duration -> source duration.
        xml.push_str(&format!(
            "{pad}  <timeMap><timept time=\"0s\" value=\"0s\"/><timept time=\"{}\" value=\"{}\"/></timeMap>\n",
            fcpx_time(p.record_duration, fps),
            fcpx_time(c.source_range.duration.value, fps),
        ));
    }
    for fx in &c.effects {
        xml.push_str(&format!(
            "{pad}  <filter-video name=\"{}\"/>\n",
            xml_escape(fx)
        ));
    }
    if let Some((kind, _, _, _)) = &p.transition_in {
        if lane_offset.is_some() {
            xml.push_str(&format!(
                "{pad}  <note>ali-studio transition-in: {}</note>\n",
                xml_escape(kind)
            ));
        }
    }
    xml.push_str(&format!("{pad}</asset-clip>\n"));
    xml
}

fn read_fcpxml(text: &str) -> Result<(Project, Vec<String>), VideoError> {
    let root = xml_tree(text, "FCPXML")?;
    if root.name != "fcpxml" {
        return Err(input(format!(
            "FCPXML: root element <{}> is not <fcpxml>",
            root.name
        )));
    }
    let mut warnings = Vec::new();
    // Frame duration -> fps.
    let mut fps = 30i32;
    let mut formats: Vec<&XmlNode> = Vec::new();
    root.find_all("format", &mut formats);
    if let Some(f) = formats.first() {
        if let Some(fd) = f.attr("frameDuration") {
            // "1/30s" -> 30 fps; "1001/30000s" -> 29.97 -> 30 (labelled).
            let frames = fcpx_parse_time(fd, 1_000_000)?;
            if frames > 0 {
                let exact = 1_000_000.0 / frames as f64;
                fps = exact.round() as i32;
                if (exact - fps as f64).abs() > 0.01 {
                    warnings.push(format!(
                        "FCPXML: frameDuration {fd:?} is {exact:.3} fps; timeline imported at {fps} fps (frame positions rounded)"
                    ));
                }
            }
        }
    }
    // Assets.
    let mut assets: BTreeMap<String, (String, PathBuf)> = BTreeMap::new();
    let mut asset_nodes: Vec<&XmlNode> = Vec::new();
    root.find_all("asset", &mut asset_nodes);
    for a in asset_nodes {
        let id = a.attr("id").unwrap_or("").to_string();
        let name = a.attr("name").unwrap_or("clip").to_string();
        let src = a
            .child("media-rep")
            .and_then(|m| m.attr("src"))
            .map(path_from_file_url)
            .unwrap_or_else(|| PathBuf::from(&name));
        assets.insert(id, (name, src));
    }
    // Sequence + spine.
    let mut sequences: Vec<&XmlNode> = Vec::new();
    root.find_all("sequence", &mut sequences);
    let sequence = sequences
        .first()
        .ok_or_else(|| input("FCPXML: no <sequence> found"))?;
    let mut projects: Vec<&XmlNode> = Vec::new();
    root.find_all("project", &mut projects);
    let name = projects
        .first()
        .and_then(|p| p.attr("name"))
        .unwrap_or("fcpxml-import")
        .to_string();
    let spine = sequence
        .child("spine")
        .ok_or_else(|| input("FCPXML: sequence has no <spine>"))?;

    // lane -> placed clips; lane 0 = primary video.
    let mut by_lane: BTreeMap<i32, Vec<PlacedClip>> = BTreeMap::new();
    let mut markers: Vec<Marker> = Vec::new();
    let mut pending_transition: Option<(String, i64, i64, i64)> = None;

    fn parse_asset_clip(
        node: &XmlNode,
        assets: &BTreeMap<String, (String, PathBuf)>,
        fps: i32,
        record_start: i64,
        warnings: &mut Vec<String>,
    ) -> Result<PlacedClip, VideoError> {
        let ref_id = node.attr("ref").unwrap_or("");
        let (asset_name, source) = assets
            .get(ref_id)
            .cloned()
            .unwrap_or_else(|| (ref_id.to_string(), PathBuf::from(ref_id)));
        let name = node.attr("name").unwrap_or(&asset_name).to_string();
        let start = node
            .attr("start")
            .map(|s| fcpx_parse_time(s, fps))
            .transpose()?
            .unwrap_or(0);
        let duration = node
            .attr("duration")
            .map(|s| fcpx_parse_time(s, fps))
            .transpose()?
            .ok_or_else(|| input(format!("FCPXML: asset-clip {name:?} has no duration")))?;
        // Speed from linear timeMap when present.
        let mut speed = 1.0f64;
        let mut source_duration = duration;
        if let Some(tm) = node.child("timeMap") {
            let pts: Vec<&XmlNode> = tm.children_named("timept").collect();
            if pts.len() >= 2 {
                let rec = fcpx_parse_time(pts[pts.len() - 1].attr("time").unwrap_or("0s"), fps)?;
                let src = fcpx_parse_time(pts[pts.len() - 1].attr("value").unwrap_or("0s"), fps)?;
                if rec > 0 && src > 0 {
                    speed = src as f64 / rec as f64;
                    source_duration = src;
                }
            } else {
                warnings.push(format!(
                    "FCPXML: clip {name:?} timeMap is not a simple linear ramp; imported at speed 1.0"
                ));
            }
        }
        let mut clip = clip_from_parts(name, source, start, source_duration, fps);
        clip.speed = speed;
        clip.enabled = node.attr("enabled") != Some("0");
        clip.effects = node
            .children_named("filter-video")
            .filter_map(|f| f.attr("name").map(|s| s.to_string()))
            .collect();
        Ok(PlacedClip {
            track: 0,
            clip,
            record_start,
            record_duration: duration,
            transition_in: None,
        })
    }

    // Walk spine children; connected clips nest inside spine items.
    let mut spine_cursor = 0i64;
    for child in &spine.children {
        match child.name.as_str() {
            "asset-clip" | "gap" | "clip" => {
                let offset = child
                    .attr("offset")
                    .map(|s| fcpx_parse_time(s, fps))
                    .transpose()?
                    .unwrap_or(spine_cursor);
                let duration = child
                    .attr("duration")
                    .map(|s| fcpx_parse_time(s, fps))
                    .transpose()?
                    .unwrap_or(0);
                if child.name != "gap" {
                    let mut placed =
                        parse_asset_clip(child, &assets, fps, offset, &mut warnings)?;
                    placed.transition_in = pending_transition.take();
                    by_lane.entry(0).or_default().push(placed);
                } else {
                    pending_transition = None;
                }
                // Connected clips + markers nested inside.
                for kid in &child.children {
                    match kid.name.as_str() {
                        "asset-clip" | "clip" => {
                            let lane: i32 = kid
                                .attr("lane")
                                .and_then(|s| s.parse().ok())
                                .unwrap_or(1);
                            let rel = kid
                                .attr("offset")
                                .map(|s| fcpx_parse_time(s, fps))
                                .transpose()?
                                .unwrap_or(0);
                            let placed = parse_asset_clip(
                                kid,
                                &assets,
                                fps,
                                offset + rel,
                                &mut warnings,
                            )?;
                            by_lane.entry(lane).or_default().push(placed);
                        }
                        "marker" => {} // collected recursively below
                        _ => {}
                    }
                }
                // Markers may nest inside connected clips too
                // (writer attaches them to the first spine element);
                // their start is relative to that element's offset.
                let mut marker_nodes: Vec<&XmlNode> = Vec::new();
                child.find_all("marker", &mut marker_nodes);
                for kid in marker_nodes {
                    let rel = kid
                        .attr("start")
                        .map(|s| fcpx_parse_time(s, fps))
                        .transpose()?
                        .unwrap_or(0);
                    markers.push(Marker {
                        time: rt(offset + rel, fps),
                        comment: kid.attr("value").unwrap_or("").to_string(),
                    });
                }
                spine_cursor = offset + duration;
            }
            "transition" => {
                let duration = child
                    .attr("duration")
                    .map(|s| fcpx_parse_time(s, fps))
                    .transpose()?
                    .unwrap_or(0);
                let note = child
                    .child("note")
                    .map(|n| n.text_trim().to_string())
                    .unwrap_or_default();
                let kind = note
                    .strip_prefix("ali-studio transition kind:")
                    .map(|s| s.trim().to_string())
                    .unwrap_or_else(|| {
                        match child.attr("name").unwrap_or("") {
                            "Fade to Color" => "fade_black".to_string(),
                            "Wipe" => "wipe".to_string(),
                            _ => "cross_dissolve".to_string(),
                        }
                    });
                pending_transition = Some((
                    kind,
                    duration,
                    duration / 2,
                    duration - duration / 2,
                ));
                // Spine cursor: next clip overlaps by the transition.
                spine_cursor = (spine_cursor - duration).max(0);
            }
            other => {
                warnings.push(format!(
                    "FCPXML: spine element <{other}> not imported (unsupported element, named not dropped silently)"
                ));
            }
        }
    }
    if by_lane.values().all(|v| v.is_empty()) {
        return Err(input("FCPXML: spine produced no clips"));
    }
    // Lanes: 0 primary video, positive video, negative audio.
    let mut tracks = Vec::new();
    let mut lanes: Vec<i32> = by_lane.keys().cloned().collect();
    lanes.sort_by_key(|l| if *l >= 0 { (0, *l) } else { (1, -*l) });
    for lane in lanes {
        let placed = by_lane.remove(&lane).unwrap_or_default();
        if placed.is_empty() {
            continue;
        }
        let (kind, tname) = if lane < 0 {
            (TrackKind::Audio, format!("A{}", -lane))
        } else if lane == 0 {
            (TrackKind::Video, "V1".to_string())
        } else {
            (TrackKind::Video, format!("V{}", lane + 1))
        };
        let items = items_from_placements(placed, fps, &mut warnings, &tname);
        tracks.push(Track {
            kind,
            name: tname,
            items,
            ..Default::default()
        });
    }
    Ok((
        Project {
            name,
            timeline: Timeline {
                fps,
                tracks,
                markers,
            },
            ..Default::default()
        },
        warnings,
    ))
}

// ---------------------------------------------------------------------------
// XMEML (Premiere Pro / Final Cut Pro 7 XML)
// ---------------------------------------------------------------------------

fn write_xmeml(project: &Project) -> (String, Vec<String>) {
    let tl = &project.timeline;
    let fps = tl.fps.max(1);
    let mut warnings = lossy_warnings(project, "XMEML");
    let (clips, _gaps, total) = placements(tl);
    // File definitions: one per distinct source, defined on first use.
    let mut file_ids: BTreeMap<String, String> = BTreeMap::new();
    let mut file_defined: std::collections::BTreeSet<String> = Default::default();
    for p in &clips {
        let src = p.clip.source.to_string_lossy().into_owned();
        if !file_ids.contains_key(&src) {
            let id = format!("file-{}", file_ids.len() + 1);
            file_ids.insert(src, id);
        }
        if !p.clip.source.is_absolute() {
            warnings.push(format!(
                "XMEML: source {:?} is relative; Premiere expects absolute pathurls — relink on import",
                p.clip.source
            ));
        }
    }
    warnings.dedup();

    let rate_xml = format!(
        "<rate><timebase>{fps}</timebase><ntsc>FALSE</ntsc></rate>"
    );
    let mut clip_counter = 0usize;
    let mut track_xml = |track_idx: usize,
                         file_defined: &mut std::collections::BTreeSet<String>,
                         clip_counter: &mut usize|
     -> String {
        let mut out = String::from("        <track>\n");
        let mut track_clips: Vec<&PlacedClip> =
            clips.iter().filter(|p| p.track == track_idx).collect();
        track_clips.sort_by_key(|p| p.record_start);
        for p in track_clips {
            let c = &p.clip;
            if let Some((kind, total_t, _, _)) = &p.transition_in {
                let (name, effect_id) = match kind.as_str() {
                    "wipe" | "slide" => ("Wipe", "Wipe"),
                    "fade_black" => ("Dip to Black", "Dip to Black"),
                    "cross_dissolve" | "dissolve" => ("Cross Dissolve", "Cross Dissolve"),
                    other => {
                        warnings.push(format!(
                            "XMEML: transition {other:?} into {:?} exported as Cross Dissolve (kind kept in comment)",
                            c.name
                        ));
                        ("Cross Dissolve", "Cross Dissolve")
                    }
                };
                out.push_str(&format!(
                    "          <transitionitem>\n            <start>{}</start>\n            <end>{}</end>\n            <alignment>center</alignment>\n            <effect>\n              <name>{name}</name>\n              <effectid>{effect_id}</effectid>\n              <effecttype>transition</effecttype>\n              <mediatype>video</mediatype>\n            </effect>\n            <!-- ali-studio transition kind: {} -->\n          </transitionitem>\n",
                    p.record_start,
                    p.record_start + total_t,
                    xml_escape(kind),
                ));
            }
            *clip_counter += 1;
            let src = c.source.to_string_lossy().into_owned();
            let file_id = file_ids.get(&src).cloned().unwrap_or_default();
            let file_xml = if file_defined.insert(file_id.clone()) {
                let avail = c
                    .available_range
                    .map(|r| r.duration.value)
                    .unwrap_or_else(|| c.source_range.end().value);
                format!(
                    "            <file id=\"{file_id}\">\n              <name>{}</name>\n              <pathurl>{}</pathurl>\n              {rate_xml}\n              <duration>{avail}</duration>\n            </file>\n",
                    xml_escape(
                        &c.source
                            .file_name()
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_else(|| c.name.clone())
                    ),
                    xml_escape(&file_url(&c.source)),
                )
            } else {
                format!("            <file id=\"{file_id}\"/>\n")
            };
            let mut filters = String::new();
            for fx in &c.effects {
                filters.push_str(&format!(
                    "            <filter>\n              <effect>\n                <name>{}</name>\n                <effectid>{}</effectid>\n                <effecttype>filter</effecttype>\n              </effect>\n            </filter>\n",
                    xml_escape(fx),
                    xml_escape(fx),
                ));
            }
            if (c.speed - 1.0).abs() > 1e-9 {
                filters.push_str(&format!(
                    "            <filter>\n              <effect>\n                <name>Time Remap</name>\n                <effectid>timeremap</effectid>\n                <effecttype>motion</effecttype>\n                <parameter>\n                  <parameterid>variablespeed</parameterid>\n                  <name>variablespeed</name>\n                  <value>{:.3}</value>\n                </parameter>\n              </effect>\n            </filter>\n",
                    c.speed * 100.0
                ));
            }
            out.push_str(&format!(
                "          <clipitem id=\"clipitem-{}\">\n            <name>{}</name>\n            <duration>{}</duration>\n            {rate_xml}\n            <start>{}</start>\n            <end>{}</end>\n            <in>{}</in>\n            <out>{}</out>\n            <enabled>{}</enabled>\n{file_xml}{filters}          </clipitem>\n",
                clip_counter,
                xml_escape(&c.name),
                c.source_range.duration.value,
                p.record_start,
                p.record_start + p.record_duration,
                c.source_range.start.value,
                c.source_range.end().value,
                if c.enabled { "TRUE" } else { "FALSE" },
            ));
        }
        out.push_str("        </track>\n");
        out
    };

    let mut video_tracks = String::new();
    let mut audio_tracks = String::new();
    for (ti, track) in tl.tracks.iter().enumerate() {
        if track.items.is_empty() {
            continue;
        }
        let xml = track_xml(ti, &mut file_defined, &mut clip_counter);
        match track.kind {
            TrackKind::Audio => audio_tracks.push_str(&xml),
            _ => video_tracks.push_str(&xml),
        }
    }
    let mut markers_xml = String::new();
    for m in &tl.markers {
        markers_xml.push_str(&format!(
            "      <marker>\n        <name>{}</name>\n        <comment>{}</comment>\n        <in>{}</in>\n        <out>{}</out>\n      </marker>\n",
            xml_escape(&m.comment),
            xml_escape(&m.comment),
            m.time.value,
            m.time.value,
        ));
    }
    let out = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE xmeml>\n<xmeml version=\"5\">\n  <sequence id=\"sequence-1\">\n    <name>{}</name>\n    <duration>{total}</duration>\n    {rate_xml}\n    <media>\n      <video>\n        <format>\n          <samplecharacteristics>\n            {rate_xml}\n            <width>1920</width>\n            <height>1080</height>\n          </samplecharacteristics>\n        </format>\n{video_tracks}      </video>\n      <audio>\n{audio_tracks}      </audio>\n    </media>\n{markers_xml}  </sequence>\n</xmeml>\n",
        xml_escape(&project.name),
    );
    (out, warnings)
}

fn xmeml_int(node: &XmlNode, child: &str) -> Option<i64> {
    node.child(child)
        .and_then(|c| c.text_trim().parse::<i64>().ok())
}

fn read_xmeml(text: &str) -> Result<(Project, Vec<String>), VideoError> {
    let root = xml_tree(text, "XMEML")?;
    if root.name != "xmeml" {
        return Err(input(format!(
            "XMEML: root element <{}> is not <xmeml>",
            root.name
        )));
    }
    let mut warnings = Vec::new();
    let sequence = root
        .child("sequence")
        .ok_or_else(|| input("XMEML: no <sequence> found"))?;
    let name = sequence
        .child("name")
        .map(|n| n.text_trim().to_string())
        .unwrap_or_else(|| "xmeml-import".to_string());
    let fps = sequence
        .child("rate")
        .and_then(|r| xmeml_int(r, "timebase"))
        .filter(|f| *f > 0)
        .unwrap_or(30) as i32;
    let media = sequence
        .child("media")
        .ok_or_else(|| input("XMEML: sequence has no <media>"))?;

    // File id -> (name, path); definitions may appear on first use.
    let mut files: BTreeMap<String, (String, PathBuf)> = BTreeMap::new();
    let mut file_nodes: Vec<&XmlNode> = Vec::new();
    root.find_all("file", &mut file_nodes);
    for f in file_nodes {
        if let (Some(id), Some(url)) = (
            f.attr("id"),
            f.child("pathurl").map(|p| p.text_trim().to_string()),
        ) {
            let fname = f
                .child("name")
                .map(|n| n.text_trim().to_string())
                .unwrap_or_default();
            files.insert(id.to_string(), (fname, path_from_file_url(&url)));
        }
    }

    let mut tracks = Vec::new();
    for (section, kind, prefix) in [
        ("video", TrackKind::Video, "V"),
        ("audio", TrackKind::Audio, "A"),
    ] {
        let Some(sec) = media.child(section) else {
            continue;
        };
        for (ti, track_node) in sec.children_named("track").enumerate() {
            let tname = format!("{prefix}{}", ti + 1);
            let mut placed: Vec<PlacedClip> = Vec::new();
            let mut pending: Option<(String, i64, i64, i64)> = None;
            for item in &track_node.children {
                match item.name.as_str() {
                    "transitionitem" => {
                        let start = xmeml_int(item, "start").unwrap_or(0);
                        let end = xmeml_int(item, "end").unwrap_or(start);
                        let total_t = (end - start).max(0);
                        let effect_name = item
                            .child("effect")
                            .and_then(|e| e.child("name"))
                            .map(|n| n.text_trim().to_string())
                            .unwrap_or_default();
                        let kind = match effect_name.as_str() {
                            "Dip to Black" | "Fade to Black" => "fade_black",
                            "Wipe" | "Slide" => "wipe",
                            _ => "cross_dissolve",
                        };
                        pending = Some((
                            kind.to_string(),
                            total_t,
                            total_t / 2,
                            total_t - total_t / 2,
                        ));
                    }
                    "clipitem" => {
                        let cname = item
                            .child("name")
                            .map(|n| n.text_trim().to_string())
                            .unwrap_or_else(|| "clip".to_string());
                        let start = xmeml_int(item, "start").ok_or_else(|| {
                            input(format!("XMEML: clipitem {cname:?} has no <start>"))
                        })?;
                        let end = xmeml_int(item, "end").ok_or_else(|| {
                            input(format!("XMEML: clipitem {cname:?} has no <end>"))
                        })?;
                        let src_in = xmeml_int(item, "in").unwrap_or(0);
                        let src_out = xmeml_int(item, "out")
                            .unwrap_or(src_in + (end - start).max(0));
                        let file_id = item
                            .child("file")
                            .and_then(|f| f.attr("id"))
                            .unwrap_or("");
                        let source = files
                            .get(file_id)
                            .map(|(_, p)| p.clone())
                            .unwrap_or_else(|| PathBuf::from(&cname));
                        let mut clip = clip_from_parts(
                            cname,
                            source,
                            src_in,
                            (src_out - src_in).max(0),
                            fps,
                        );
                        clip.enabled = item
                            .child("enabled")
                            .map(|e| e.text_trim() != "FALSE")
                            .unwrap_or(true);
                        // Filters: effect names; timeremap -> speed.
                        for filter in item.children_named("filter") {
                            let Some(effect) = filter.child("effect") else {
                                continue;
                            };
                            let effect_id = effect
                                .child("effectid")
                                .map(|n| n.text_trim().to_string())
                                .unwrap_or_default();
                            if effect_id == "timeremap" {
                                for param in effect.children_named("parameter") {
                                    let pid = param
                                        .child("parameterid")
                                        .map(|n| n.text_trim().to_string())
                                        .unwrap_or_default();
                                    if pid == "variablespeed" {
                                        if let Some(v) = param
                                            .child("value")
                                            .and_then(|n| n.text_trim().parse::<f64>().ok())
                                        {
                                            if v > 0.0 {
                                                clip.speed = v / 100.0;
                                            }
                                        }
                                    }
                                }
                            } else if !effect_id.is_empty() {
                                clip.effects.push(effect_id);
                            }
                        }
                        placed.push(PlacedClip {
                            track: 0,
                            clip,
                            record_start: start,
                            record_duration: (end - start).max(0),
                            transition_in: pending.take(),
                        });
                    }
                    "generatoritem" => {
                        warnings.push(format!(
                            "XMEML: generatoritem on {tname} not imported (no media source; named, not dropped silently)"
                        ));
                    }
                    _ => {}
                }
            }
            if placed.is_empty() {
                continue;
            }
            let items = items_from_placements(placed, fps, &mut warnings, &tname);
            tracks.push(Track {
                kind,
                name: tname,
                items,
                ..Default::default()
            });
        }
    }
    if tracks.is_empty() {
        return Err(input("XMEML: no clipitems found"));
    }
    let mut markers = Vec::new();
    for m in sequence.children_named("marker") {
        if let Some(frame) = xmeml_int(m, "in") {
            let comment = m
                .child("comment")
                .map(|c| c.text_trim().to_string())
                .filter(|s| !s.is_empty())
                .or_else(|| m.child("name").map(|n| n.text_trim().to_string()))
                .unwrap_or_default();
            markers.push(Marker {
                time: rt(frame, fps),
                comment,
            });
        }
    }
    Ok((
        Project {
            name,
            timeline: Timeline {
                fps,
                tracks,
                markers,
            },
            ..Default::default()
        },
        warnings,
    ))
}

// ---------------------------------------------------------------------------
// Expanded OTIO (markers / any transition / effects / metadata)
// ---------------------------------------------------------------------------

fn otio_rt(t: RationalTime, fps: i32) -> serde_json::Value {
    let t = if t.rate == fps {
        t
    } else {
        t.rescale(fps).unwrap_or(t)
    };
    serde_json::json!({"OTIO_SCHEMA": "RationalTime.1", "rate": t.rate, "value": t.value})
}

fn otio_range(r: TimeRange, fps: i32) -> serde_json::Value {
    serde_json::json!({
        "OTIO_SCHEMA": "TimeRange.1",
        "start_time": otio_rt(r.start, fps),
        "duration": otio_rt(r.duration, fps),
    })
}

fn write_otio_expanded(project: &Project) -> (String, Vec<String>) {
    let tl = &project.timeline;
    let fps = tl.fps.max(1);
    let mut warnings = Vec::new();
    let mut track_jsons = Vec::new();
    for track in &tl.tracks {
        let mut children = Vec::new();
        for item in &track.items {
            match item {
                TimelineItem::Clip(c) => {
                    let mut media_ref = serde_json::json!({
                        "OTIO_SCHEMA": "ExternalReference.1",
                        "target_url": c.source.to_string_lossy(),
                    });
                    if let Some(ar) = &c.available_range {
                        media_ref["available_range"] = otio_range(*ar, fps);
                    }
                    let effects: Vec<serde_json::Value> = c
                        .effects
                        .iter()
                        .map(|e| {
                            serde_json::json!({
                                "OTIO_SCHEMA": "Effect.1",
                                "effect_name": e,
                                "metadata": {
                                    "ali_studio": {
                                        "real_effects": c.metadata.get("real_effects").cloned().unwrap_or(serde_json::Value::Null),
                                    }
                                }
                            })
                        })
                        .collect();
                    let mut metadata = c.metadata.clone();
                    metadata.insert(
                        "ali_studio".to_string(),
                        serde_json::json!({
                            "speed": c.speed,
                            "mask": c.mask,
                            "sequence_ref": c.sequence_ref,
                            "group": c.group,
                        }),
                    );
                    children.push(serde_json::json!({
                        "OTIO_SCHEMA": "Clip.2",
                        "name": c.name,
                        "source_range": otio_range(c.source_range, fps),
                        "media_references": {"DEFAULT_MEDIA": media_ref},
                        "enabled": c.enabled,
                        "effects": effects,
                        "metadata": metadata,
                    }));
                }
                TimelineItem::Gap { duration } => {
                    children.push(serde_json::json!({
                        "OTIO_SCHEMA": "Gap.1",
                        "source_range": otio_range(TimeRange { start: rt(0, fps), duration: *duration }, fps),
                    }));
                }
                TimelineItem::Transition(t) => {
                    let (ttype, name) = if t.kind == "cross_dissolve" {
                        ("SMPTE_Dissolve", "Cross Dissolve")
                    } else {
                        ("Custom", t.kind.as_str())
                    };
                    children.push(serde_json::json!({
                        "OTIO_SCHEMA": "Transition.1",
                        "name": name,
                        "transition_type": ttype,
                        "in_offset": otio_rt(t.in_offset, fps),
                        "out_offset": otio_rt(t.out_offset, fps),
                        "metadata": {"ali_studio": {"transition_kind": t.kind}},
                    }));
                }
            }
        }
        let kind = match track.kind {
            TrackKind::Audio => "Audio",
            _ => "Video",
        };
        track_jsons.push(serde_json::json!({
            "OTIO_SCHEMA": "Track.1",
            "kind": kind,
            "name": track.name,
            "children": children,
            "metadata": {"ali_studio": {
                "track_kind": format!("{:?}", track.kind),
                "locked": track.locked,
                "muted": track.muted,
                "solo": track.solo,
                "hidden": track.hidden,
                "volume_db": track.volume_db,
                "pan": track.pan,
            }},
        }));
    }
    let markers: Vec<serde_json::Value> = tl
        .markers
        .iter()
        .map(|m| {
            serde_json::json!({
                "OTIO_SCHEMA": "Marker.1",
                "name": m.comment,
                "marked_range": otio_range(TimeRange { start: m.time, duration: rt(0, fps) }, fps),
                "comment": m.comment,
                "metadata": {"ali_studio": {"comment": m.comment}},
            })
        })
        .collect();
    let mut timeline_metadata = serde_json::json!({
        "ali_studio": {
            "fps": fps,
            "expanded": true,
        }
    });
    if !project.sequences.is_empty() {
        // Nested sequences ride as serialized timelines in metadata:
        // standard OTIO readers ignore them, ours restores them.
        timeline_metadata["ali_studio"]["sequences"] =
            serde_json::to_value(&project.sequences).unwrap_or(serde_json::Value::Null);
        warnings.push(format!(
            "OTIO: {} nested sequence(s) carried in metadata.ali_studio.sequences; standard OTIO readers will ignore them",
            project.sequences.len()
        ));
    }
    let value = serde_json::json!({
        "OTIO_SCHEMA": "Timeline.1",
        "name": project.name,
        "tracks": {"OTIO_SCHEMA": "Stack.1", "children": track_jsons},
        "markers": markers,
        "metadata": timeline_metadata,
    });
    (
        serde_json::to_string_pretty(&value).unwrap_or_default(),
        warnings,
    )
}

fn otio_parse_rt(v: &serde_json::Value, fps: i32) -> Result<RationalTime, VideoError> {
    let rate = v
        .get("rate")
        .and_then(|r| r.as_i64())
        .ok_or_else(|| input("OTIO RationalTime: no rate"))?;
    let value = v
        .get("value")
        .and_then(|r| r.as_i64())
        .ok_or_else(|| input("OTIO RationalTime: no value"))?;
    if rate <= 0 {
        return Err(input(format!("OTIO RationalTime rate {rate} must be > 0")));
    }
    let t = RationalTime::new(value, rate as i32)?;
    if t.rate == fps {
        Ok(t)
    } else {
        t.rescale(fps)
    }
}

fn otio_parse_range(v: &serde_json::Value, fps: i32) -> Result<TimeRange, VideoError> {
    let start = v
        .get("start_time")
        .ok_or_else(|| input("OTIO TimeRange: no start_time"))?;
    let duration = v
        .get("duration")
        .ok_or_else(|| input("OTIO TimeRange: no duration"))?;
    TimeRange::new(otio_parse_rt(start, fps)?, otio_parse_rt(duration, fps)?)
}

fn read_otio_expanded(text: &str) -> Result<(Project, Vec<String>), VideoError> {
    let v: serde_json::Value =
        serde_json::from_str(text).map_err(|e| input(format!("invalid OTIO JSON: {e}")))?;
    let schema = v.get("OTIO_SCHEMA").and_then(|s| s.as_str()).unwrap_or("");
    if !schema.starts_with("Timeline") {
        return Err(input(format!(
            "OTIO import expects a Timeline object, got schema {schema:?}"
        )));
    }
    let mut warnings = Vec::new();
    let name = v
        .get("name")
        .and_then(|n| n.as_str())
        .unwrap_or("otio-import")
        .to_string();
    let ali = v
        .get("metadata")
        .and_then(|m| m.get("ali_studio"))
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let fps = ali
        .get("fps")
        .and_then(|f| f.as_i64())
        .filter(|f| *f > 0)
        .unwrap_or(30) as i32;
    let stack_children = v
        .get("tracks")
        .and_then(|t| t.get("children"))
        .and_then(|c| c.as_array())
        .ok_or_else(|| input("OTIO Timeline.tracks: no children array"))?;
    let mut tracks = Vec::new();
    for track_node in stack_children {
        let tschema = track_node
            .get("OTIO_SCHEMA")
            .and_then(|s| s.as_str())
            .unwrap_or("");
        if !tschema.starts_with("Track") {
            warnings.push(format!(
                "OTIO: tracks child schema {tschema:?} not imported (named, not dropped silently)"
            ));
            continue;
        }
        let track_ali = track_node
            .get("metadata")
            .and_then(|m| m.get("ali_studio"))
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        let kind = match track_ali.get("track_kind").and_then(|k| k.as_str()) {
            Some("Audio") => TrackKind::Audio,
            Some("Adjustment") => TrackKind::Adjustment,
            Some("Video") => TrackKind::Video,
            _ => match track_node.get("kind").and_then(|k| k.as_str()) {
                Some("Audio") => TrackKind::Audio,
                _ => TrackKind::Video,
            },
        };
        let mut track = Track {
            kind,
            name: track_node
                .get("name")
                .and_then(|n| n.as_str())
                .unwrap_or("")
                .to_string(),
            items: Vec::new(),
            locked: track_ali.get("locked").and_then(|b| b.as_bool()).unwrap_or(false),
            muted: track_ali.get("muted").and_then(|b| b.as_bool()).unwrap_or(false),
            solo: track_ali.get("solo").and_then(|b| b.as_bool()).unwrap_or(false),
            hidden: track_ali.get("hidden").and_then(|b| b.as_bool()).unwrap_or(false),
            volume_db: track_ali.get("volume_db").and_then(|n| n.as_f64()).unwrap_or(0.0),
            pan: track_ali.get("pan").and_then(|n| n.as_f64()).unwrap_or(0.0),
        };
        let children = track_node
            .get("children")
            .and_then(|c| c.as_array())
            .cloned()
            .unwrap_or_default();
        for child in &children {
            let cschema = child
                .get("OTIO_SCHEMA")
                .and_then(|s| s.as_str())
                .unwrap_or("");
            if cschema.starts_with("Clip") {
                let cname = child
                    .get("name")
                    .and_then(|n| n.as_str())
                    .unwrap_or("clip")
                    .to_string();
                let media_ref = child
                    .get("media_references")
                    .and_then(|m| m.get("DEFAULT_MEDIA"))
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);
                let target = media_ref
                    .get("target_url")
                    .and_then(|u| u.as_str())
                    .unwrap_or("");
                let source = PathBuf::from(
                    target.strip_prefix("file://").unwrap_or(target),
                );
                let available_range = media_ref
                    .get("available_range")
                    .filter(|r| !r.is_null())
                    .map(|r| otio_parse_range(r, fps))
                    .transpose()?;
                let source_range = match child.get("source_range").filter(|r| !r.is_null()) {
                    Some(r) => otio_parse_range(r, fps)?,
                    None => match &available_range {
                        Some(ar) => TimeRange::new(rt(0, fps), ar.duration)?,
                        None => {
                            return Err(input(format!(
                                "OTIO Clip {cname:?}: no source_range and no available_range — duration unknown, import rejected"
                            )))
                        }
                    },
                };
                let metadata = child
                    .get("metadata")
                    .and_then(|m| m.as_object())
                    .cloned()
                    .unwrap_or_default();
                let clip_ali = metadata
                    .get("ali_studio")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);
                let effects = child
                    .get("effects")
                    .and_then(|e| e.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|e| {
                                e.get("effect_name")
                                    .and_then(|n| n.as_str())
                                    .map(|s| s.to_string())
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let mut clip = Clip {
                    name: cname,
                    source,
                    source_range,
                    available_range,
                    speed: clip_ali
                        .get("speed")
                        .and_then(|n| n.as_f64())
                        .filter(|s| *s > 0.0)
                        .unwrap_or(1.0),
                    enabled: child
                        .get("enabled")
                        .and_then(|b| b.as_bool())
                        .unwrap_or(true),
                    effects,
                    metadata,
                    mask: clip_ali
                        .get("mask")
                        .filter(|m| !m.is_null())
                        .and_then(|m| serde_json::from_value(m.clone()).ok()),
                    sequence_ref: clip_ali
                        .get("sequence_ref")
                        .and_then(|s| s.as_str())
                        .map(|s| s.to_string()),
                    group: clip_ali
                        .get("group")
                        .and_then(|s| s.as_str())
                        .map(|s| s.to_string()),
                };
                // real_effects metadata restored from effect metadata
                // when the clip metadata copy is absent.
                if !clip.metadata.contains_key("real_effects") {
                    if let Some(re) = child
                        .get("effects")
                        .and_then(|e| e.as_array())
                        .and_then(|arr| arr.first())
                        .and_then(|e| e.get("metadata"))
                        .and_then(|m| m.get("ali_studio"))
                        .and_then(|a| a.get("real_effects"))
                        .filter(|v| !v.is_null())
                    {
                        clip.metadata.insert("real_effects".to_string(), re.clone());
                    }
                }
                track.items.push(TimelineItem::Clip(clip));
            } else if cschema.starts_with("Gap") {
                let range = child
                    .get("source_range")
                    .ok_or_else(|| input("OTIO Gap with no source_range — rejected"))?;
                let tr = otio_parse_range(range, fps)?;
                track.items.push(TimelineItem::Gap {
                    duration: tr.duration,
                });
            } else if cschema.starts_with("Transition") {
                let kind = child
                    .get("metadata")
                    .and_then(|m| m.get("ali_studio"))
                    .and_then(|a| a.get("transition_kind"))
                    .and_then(|k| k.as_str())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| {
                        match child.get("transition_type").and_then(|t| t.as_str()) {
                            Some("SMPTE_Dissolve") | Some("CrossDissolve") => {
                                "cross_dissolve".to_string()
                            }
                            Some(other) => {
                                warnings.push(format!(
                                    "OTIO: transition_type {other:?} has no ali_studio kind; imported as cross_dissolve"
                                ));
                                "cross_dissolve".to_string()
                            }
                            None => "cross_dissolve".to_string(),
                        }
                    });
                let in_offset = child
                    .get("in_offset")
                    .map(|o| otio_parse_rt(o, fps))
                    .transpose()?
                    .unwrap_or(rt(0, fps));
                let out_offset = child
                    .get("out_offset")
                    .map(|o| otio_parse_rt(o, fps))
                    .transpose()?
                    .unwrap_or(rt(0, fps));
                track.items.push(TimelineItem::Transition(Transition {
                    kind,
                    in_offset,
                    out_offset,
                }));
            } else {
                warnings.push(format!(
                    "OTIO: track child schema {cschema:?} not imported (named, not dropped silently)"
                ));
            }
        }
        tracks.push(track);
    }
    if tracks.iter().all(|t| t.items.is_empty()) {
        return Err(input("OTIO import produced no clips"));
    }
    let mut markers = Vec::new();
    if let Some(arr) = v.get("markers").and_then(|m| m.as_array()) {
        for m in arr {
            if let Some(range) = m.get("marked_range") {
                let tr = otio_parse_range(range, fps)?;
                markers.push(Marker {
                    time: tr.start,
                    comment: m
                        .get("comment")
                        .and_then(|c| c.as_str())
                        .or_else(|| m.get("name").and_then(|n| n.as_str()))
                        .unwrap_or("")
                        .to_string(),
                });
            }
        }
    }
    let sequences: std::collections::BTreeMap<String, Timeline> = ali
        .get("sequences")
        .filter(|s| !s.is_null())
        .and_then(|s| serde_json::from_value(s.clone()).ok())
        .unwrap_or_default();
    Ok((
        Project {
            name,
            timeline: Timeline {
                fps,
                tracks,
                markers,
            },
            sequences,
        },
        warnings,
    ))
}

// ---------------------------------------------------------------------------
// CSV shot list
// ---------------------------------------------------------------------------

const CSV_HEADER: [&str; 15] = [
    "type",
    "track",
    "kind",
    "clip",
    "source",
    "timeline_start_s",
    "timeline_end_s",
    "source_in_s",
    "source_out_s",
    "duration_s",
    "speed",
    "enabled",
    "effects",
    "transition_in",
    "comment",
];

fn write_csv(project: &Project) -> (String, Vec<String>) {
    let tl = &project.timeline;
    let fps = tl.fps.max(1) as f64;
    let mut warnings = lossy_warnings(project, "CSV shot list");
    warnings.push(
        "CSV: shot list is a flat table; gaps are implicit (timeline start/end), transitions ride in the transition_in column"
            .to_string(),
    );
    let (clips, _gaps, _total) = placements(tl);
    let mut rows: Vec<(i64, usize, Vec<String>)> = Vec::new();
    for p in &clips {
        let c = &p.clip;
        let track = &tl.tracks[p.track];
        let transition = match &p.transition_in {
            Some((kind, total, i, o)) => format!("{kind}:{total}:{i}:{o}"),
            None => String::new(),
        };
        rows.push((
            p.record_start,
            p.track,
            vec![
                "clip".to_string(),
                track.name.clone(),
                format!("{:?}", track.kind).to_ascii_lowercase(),
                c.name.clone(),
                c.source.to_string_lossy().into_owned(),
                format!("{:.3}", p.record_start as f64 / fps),
                format!("{:.3}", (p.record_start + p.record_duration) as f64 / fps),
                format!("{:.3}", c.source_range.start.value as f64 / fps),
                format!("{:.3}", c.source_range.end().value as f64 / fps),
                format!("{:.3}", p.record_duration as f64 / fps),
                format!("{}", c.speed),
                if c.enabled { "true" } else { "false" }.to_string(),
                c.effects.join(";"),
                transition,
                String::new(),
            ],
        ));
    }
    for m in &tl.markers {
        rows.push((
            m.time.value,
            usize::MAX,
            vec![
                "marker".to_string(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                format!("{:.3}", m.time.value as f64 / fps),
                format!("{:.3}", m.time.value as f64 / fps),
                String::new(),
                String::new(),
                "0.000".to_string(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                m.comment.clone(),
            ],
        ));
    }
    rows.sort_by_key(|(start, track, _)| (*start, *track));
    let mut out = format!("# ali-studio shot list fps={} project={}\n", tl.fps, project.name.replace('\n', " "));
    out.push_str(&CSV_HEADER.join(","));
    out.push('\n');
    for (_, _, row) in rows {
        out.push_str(
            &row.iter()
                .map(|f| csv_escape(f))
                .collect::<Vec<_>>()
                .join(","),
        );
        out.push('\n');
    }
    (out, warnings)
}

fn read_csv(text: &str) -> Result<(Project, Vec<String>), VideoError> {
    let mut warnings = Vec::new();
    let mut fps = 30i32;
    let mut name = "csv-import".to_string();
    let mut body = String::new();
    for line in text.lines() {
        if let Some(comment) = line.strip_prefix('#') {
            for tok in comment.split_whitespace() {
                if let Some(v) = tok.strip_prefix("fps=") {
                    if let Ok(f) = v.parse::<i32>() {
                        if f > 0 {
                            fps = f;
                        }
                    }
                }
            }
            if let Some(pos) = comment.find("project=") {
                name = comment[pos + "project=".len()..].trim().to_string();
            }
            continue;
        }
        body.push_str(line);
        body.push('\n');
    }
    let rows = csv_parse(&body)?;
    if rows.is_empty() {
        return Err(input("CSV shot list: no rows"));
    }
    let header: Vec<String> = rows[0].iter().map(|h| h.trim().to_ascii_lowercase()).collect();
    let col = |name: &str| header.iter().position(|h| h == name);
    let (Some(c_type), Some(c_track), Some(c_clip), Some(c_source), Some(c_start)) = (
        col("type"),
        col("track"),
        col("clip"),
        col("source"),
        col("timeline_start_s"),
    ) else {
        return Err(input(format!(
            "CSV shot list: header must contain type,track,clip,source,timeline_start_s (got {:?})",
            rows[0]
        )));
    };
    let get = |row: &[String], idx: Option<usize>| -> String {
        idx.and_then(|i| row.get(i)).cloned().unwrap_or_default()
    };
    let secs_to_frames = |s: &str, what: &str| -> Result<i64, VideoError> {
        let v: f64 = s
            .trim()
            .parse()
            .map_err(|_| input(format!("CSV: bad {what} seconds {s:?}")))?;
        Ok((v * fps as f64).round() as i64)
    };
    // track name -> (kind, placed clips), preserving first-seen order.
    let mut order: Vec<String> = Vec::new();
    let mut by_track: BTreeMap<String, (TrackKind, Vec<PlacedClip>)> = BTreeMap::new();
    let mut markers = Vec::new();
    for (ri, row) in rows.iter().enumerate().skip(1) {
        let row_type = get(row, Some(c_type)).trim().to_ascii_lowercase();
        let start_f = secs_to_frames(&get(row, Some(c_start)), "timeline_start_s")
            .map_err(|e| input(format!("CSV row {}: {e}", ri + 1)))?;
        if row_type == "marker" {
            markers.push(Marker {
                time: rt(start_f, fps),
                comment: get(row, col("comment")),
            });
            continue;
        }
        if row_type != "clip" && !row_type.is_empty() {
            warnings.push(format!(
                "CSV row {}: unknown type {row_type:?} skipped (named, not dropped silently)",
                ri + 1
            ));
            continue;
        }
        let track_name = {
            let t = get(row, Some(c_track));
            if t.trim().is_empty() {
                "V1".to_string()
            } else {
                t
            }
        };
        let kind = match get(row, col("kind")).trim().to_ascii_lowercase().as_str() {
            "audio" => TrackKind::Audio,
            "adjustment" => TrackKind::Adjustment,
            _ => TrackKind::Video,
        };
        let end_f = secs_to_frames(&get(row, col("timeline_end_s")), "timeline_end_s")
            .unwrap_or(start_f);
        let src_in = secs_to_frames(&get(row, col("source_in_s")), "source_in_s").unwrap_or(0);
        let src_out = secs_to_frames(&get(row, col("source_out_s")), "source_out_s")
            .unwrap_or(src_in + (end_f - start_f).max(0));
        let speed: f64 = get(row, col("speed")).trim().parse().unwrap_or(1.0);
        let mut clip = clip_from_parts(
            get(row, Some(c_clip)),
            PathBuf::from(get(row, Some(c_source))),
            src_in,
            (src_out - src_in).max(0),
            fps,
        );
        if speed > 0.0 {
            clip.speed = speed;
        }
        clip.enabled = get(row, col("enabled")).trim() != "false";
        clip.effects = get(row, col("effects"))
            .split(';')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let transition_in = {
            let t = get(row, col("transition_in"));
            let parts: Vec<&str> = t.split(':').collect();
            if parts.len() == 4 {
                let total: i64 = parts[1].parse().unwrap_or(0);
                let i_off: i64 = parts[2].parse().unwrap_or(total / 2);
                let o_off: i64 = parts[3].parse().unwrap_or(total - total / 2);
                Some((parts[0].to_string(), total, i_off, o_off))
            } else {
                None
            }
        };
        if !order.contains(&track_name) {
            order.push(track_name.clone());
        }
        by_track
            .entry(track_name)
            .or_insert_with(|| (kind, Vec::new()))
            .1
            .push(PlacedClip {
                track: 0,
                clip,
                record_start: start_f,
                record_duration: (end_f - start_f).max(0),
                transition_in,
            });
    }
    if by_track.values().all(|(_, v)| v.is_empty()) {
        return Err(input("CSV shot list: no clip rows"));
    }
    let mut tracks = Vec::new();
    for track_name in order {
        let (kind, placed) = by_track.remove(&track_name).unwrap();
        let items = items_from_placements(placed, fps, &mut warnings, &track_name);
        tracks.push(Track {
            kind,
            name: track_name,
            items,
            ..Default::default()
        });
    }
    Ok((
        Project {
            name,
            timeline: Timeline {
                fps,
                tracks,
                markers,
            },
            ..Default::default()
        },
        warnings,
    ))
}

// ---------------------------------------------------------------------------
// Subtitles: SRT / WebVTT / ASS conversion
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SubCue {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
    /// ASS style name when the source carried one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
}

fn parse_hms_ms(s: &str, sep: char) -> Result<u64, VideoError> {
    // HH:MM:SS<sep>mmm or MM:SS<sep>mmm
    let s = s.trim();
    let (hms, ms) = s
        .rsplit_once(sep)
        .ok_or_else(|| input(format!("bad subtitle timestamp {s:?}")))?;
    // Hardening: ms part must be ASCII digits (byte-slicing a
    // multi-byte char panicked — found by mutated-input tests),
    // and all arithmetic is checked (huge hour fields overflowed).
    let ms_raw = ms.trim();
    if ms_raw.is_empty() || !ms_raw.chars().all(|c| c.is_ascii_digit()) {
        return Err(input(format!("bad subtitle timestamp {s:?}")));
    }
    let mut m = ms_raw.to_string();
    while m.len() < 3 {
        m.push('0');
    }
    let ms: u64 = m[..3]
        .parse()
        .map_err(|_| input(format!("bad subtitle timestamp {s:?}")))?;
    let parts: Vec<&str> = hms.split(':').collect();
    let nums: Result<Vec<u64>, _> = parts.iter().map(|p| p.trim().parse::<u64>()).collect();
    let nums = nums.map_err(|_| input(format!("bad subtitle timestamp {s:?}")))?;
    let secs = match nums.len() {
        3 => nums[0]
            .checked_mul(3600)
            .and_then(|h| h.checked_add(nums[1].checked_mul(60)?))
            .and_then(|h| h.checked_add(nums[2])),
        2 => nums[0]
            .checked_mul(60)
            .and_then(|m| m.checked_add(nums[1])),
        _ => return Err(input(format!("bad subtitle timestamp {s:?}"))),
    }
    .ok_or_else(|| input(format!("subtitle timestamp {s:?} out of range")))?;
    secs.checked_mul(1000)
        .and_then(|v| v.checked_add(ms))
        .ok_or_else(|| input(format!("subtitle timestamp {s:?} out of range")))
}

fn fmt_srt_time(ms: u64) -> String {
    format!(
        "{:02}:{:02}:{:02},{:03}",
        ms / 3_600_000,
        (ms / 60_000) % 60,
        (ms / 1000) % 60,
        ms % 1000
    )
}

fn fmt_vtt_time(ms: u64) -> String {
    fmt_srt_time(ms).replace(',', ".")
}

fn fmt_ass_time(ms: u64) -> String {
    // ASS centiseconds: sub-10ms precision is lost (labelled).
    format!(
        "{}:{:02}:{:02}.{:02}",
        ms / 3_600_000,
        (ms / 60_000) % 60,
        (ms / 1000) % 60,
        (ms % 1000) / 10
    )
}

fn validate_cues(cues: &[SubCue], format: &str) -> Result<(), VideoError> {
    if cues.is_empty() {
        return Err(input(format!("{format}: no cues found")));
    }
    for (i, c) in cues.iter().enumerate() {
        if c.end_ms <= c.start_ms {
            return Err(input(format!(
                "{format}: cue {} end {}ms is not after start {}ms",
                i + 1,
                c.end_ms,
                c.start_ms
            )));
        }
        if c.text.trim().is_empty() {
            return Err(input(format!("{format}: cue {} has no text", i + 1)));
        }
    }
    Ok(())
}

fn parse_srt_subs(text: &str) -> Result<(Vec<SubCue>, Vec<String>), VideoError> {
    let mut cues = Vec::new();
    let mut warnings = Vec::new();
    for block in text.replace("\r\n", "\n").split("\n\n") {
        let block = block.trim_matches('\n');
        if block.trim().is_empty() {
            continue;
        }
        let mut lines = block.lines();
        let mut first = lines.next().unwrap_or("").trim().to_string();
        if first.chars().all(|c| c.is_ascii_digit()) && !first.is_empty() {
            first = lines.next().unwrap_or("").trim().to_string();
        }
        let (a, b) = first
            .split_once("-->")
            .ok_or_else(|| input(format!("SRT: cue block has no '-->' line: {first:?}")))?;
        // SRT timing line may carry position settings after end time.
        let b_time = b.split_whitespace().next().unwrap_or("");
        if b.split_whitespace().count() > 1 {
            warnings.push("SRT: cue position settings dropped on conversion".to_string());
        }
        let text: Vec<&str> = lines.collect();
        cues.push(SubCue {
            start_ms: parse_hms_ms(a, ',').or_else(|_| parse_hms_ms(a, '.'))?,
            end_ms: parse_hms_ms(b_time, ',').or_else(|_| parse_hms_ms(b_time, '.'))?,
            text: text.join("\n"),
            style: None,
        });
    }
    validate_cues(&cues, "SRT")?;
    warnings.dedup();
    Ok((cues, warnings))
}

fn strip_vtt_tags(text: &str) -> (String, bool) {
    let mut out = String::new();
    let mut in_tag = false;
    let mut stripped = false;
    for c in text.chars() {
        match c {
            '<' => {
                in_tag = true;
                stripped = true;
            }
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    (out, stripped)
}

fn parse_vtt_subs(text: &str) -> Result<(Vec<SubCue>, Vec<String>), VideoError> {
    let normalized = text.replace("\r\n", "\n");
    let mut warnings = Vec::new();
    let mut cues = Vec::new();
    let mut blocks = normalized.split("\n\n");
    let header = blocks.next().unwrap_or("");
    if !header.trim_start_matches('\u{feff}').starts_with("WEBVTT") {
        return Err(input("WebVTT: file does not start with WEBVTT header"));
    }
    let mut stripped_tags = false;
    let mut dropped_settings = false;
    for block in blocks {
        let block = block.trim_matches('\n');
        if block.trim().is_empty() {
            continue;
        }
        let first_line = block.lines().next().unwrap_or("").trim();
        if first_line.starts_with("NOTE") || first_line == "STYLE" || first_line == "REGION" {
            warnings.push(format!(
                "WebVTT: {first_line} block dropped on conversion (no equivalent in SRT/ASS cue list)"
            ));
            continue;
        }
        let mut lines = block.lines();
        let mut timing = lines.next().unwrap_or("").trim().to_string();
        if !timing.contains("-->") {
            // Cue identifier line.
            timing = lines.next().unwrap_or("").trim().to_string();
        }
        let (a, b) = timing
            .split_once("-->")
            .ok_or_else(|| input(format!("WebVTT: cue block has no '-->' line: {timing:?}")))?;
        let b_time = b.split_whitespace().next().unwrap_or("");
        if b.split_whitespace().count() > 1 {
            dropped_settings = true;
        }
        let raw_text: Vec<&str> = lines.collect();
        let (clean, stripped) = strip_vtt_tags(&raw_text.join("\n"));
        stripped_tags |= stripped;
        cues.push(SubCue {
            start_ms: parse_hms_ms(a, '.')?,
            end_ms: parse_hms_ms(b_time, '.')?,
            text: clean
                .replace("&amp;", "&")
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&nbsp;", " "),
            style: None,
        });
    }
    if stripped_tags {
        warnings.push(
            "WebVTT: inline tags (<b>, <i>, <c...>, timestamps) stripped; plain text kept"
                .to_string(),
        );
    }
    if dropped_settings {
        warnings.push("WebVTT: cue settings (position/align) dropped on conversion".to_string());
    }
    validate_cues(&cues, "WebVTT")?;
    Ok((cues, warnings))
}

fn parse_ass_subs(text: &str) -> Result<(Vec<SubCue>, Vec<String>), VideoError> {
    let mut warnings = Vec::new();
    let mut cues = Vec::new();
    let mut format_fields: Vec<String> = vec![
        "Layer".into(),
        "Start".into(),
        "End".into(),
        "Style".into(),
        "Name".into(),
        "MarginL".into(),
        "MarginR".into(),
        "MarginV".into(),
        "Effect".into(),
        "Text".into(),
    ];
    let mut in_events = false;
    let mut stripped_overrides = false;
    let mut styles_seen: std::collections::BTreeSet<String> = Default::default();
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            in_events = line.eq_ignore_ascii_case("[Events]");
            continue;
        }
        if !in_events {
            continue;
        }
        if let Some(fmt) = line.strip_prefix("Format:") {
            format_fields = fmt.split(',').map(|s| s.trim().to_string()).collect();
            continue;
        }
        let Some(dialogue) = line.strip_prefix("Dialogue:") else {
            continue;
        };
        // Split into format_fields.len() parts; Text may contain commas.
        let n = format_fields.len();
        let mut parts: Vec<String> = Vec::new();
        let mut rest = dialogue.trim_start().to_string();
        for _ in 0..n.saturating_sub(1) {
            match rest.find(',') {
                Some(pos) => {
                    parts.push(rest[..pos].trim().to_string());
                    rest = rest[pos + 1..].to_string();
                }
                None => break,
            }
        }
        parts.push(rest);
        let field = |name: &str| -> String {
            format_fields
                .iter()
                .position(|f| f.eq_ignore_ascii_case(name))
                .and_then(|i| parts.get(i).cloned())
                .unwrap_or_default()
        };
        let start = field("Start");
        let end = field("End");
        let style = field("Style");
        if !style.is_empty() && style != "Default" {
            styles_seen.insert(style.clone());
        }
        let raw_text = field("Text");
        // Strip override blocks {...} (karaoke \k, positioning, etc).
        let mut clean = String::new();
        let mut depth = 0i32;
        for c in raw_text.chars() {
            match c {
                '{' => {
                    depth += 1;
                    stripped_overrides = true;
                }
                '}' => depth = (depth - 1).max(0),
                _ if depth == 0 => clean.push(c),
                _ => {}
            }
        }
        let clean = clean.replace("\\N", "\n").replace("\\n", "\n").replace("\\h", " ");
        cues.push(SubCue {
            start_ms: parse_hms_ms(&start, '.')?,
            end_ms: parse_hms_ms(&end, '.')?,
            text: clean.trim().to_string(),
            style: if style.is_empty() {
                None
            } else {
                Some(style)
            },
        });
    }
    if stripped_overrides {
        warnings.push(
            "ASS: override tags ({\\k karaoke, positioning, colours}) stripped; plain text + timing kept"
                .to_string(),
        );
    }
    if !styles_seen.is_empty() {
        warnings.push(format!(
            "ASS: {} non-Default style(s) ({}) have no SRT/WebVTT equivalent; style names kept only when writing ASS",
            styles_seen.len(),
            styles_seen.into_iter().collect::<Vec<_>>().join(", ")
        ));
    }
    validate_cues(&cues, "ASS")?;
    Ok((cues, warnings))
}

fn write_srt_subs(cues: &[SubCue]) -> String {
    let mut out = String::new();
    for (i, c) in cues.iter().enumerate() {
        out.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            i + 1,
            fmt_srt_time(c.start_ms),
            fmt_srt_time(c.end_ms),
            c.text.trim()
        ));
    }
    out
}

fn write_vtt_subs(cues: &[SubCue]) -> String {
    let mut out = String::from("WEBVTT\n\n");
    for c in cues {
        let text = c
            .text
            .trim()
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        out.push_str(&format!(
            "{} --> {}\n{}\n\n",
            fmt_vtt_time(c.start_ms),
            fmt_vtt_time(c.end_ms),
            text
        ));
    }
    out
}

fn write_ass_subs(cues: &[SubCue]) -> (String, Vec<String>) {
    let mut warnings = Vec::new();
    if cues.iter().any(|c| c.start_ms % 10 != 0 || c.end_ms % 10 != 0) {
        warnings.push(
            "ASS: timestamps rounded to centiseconds (ASS has no millisecond precision)"
                .to_string(),
        );
    }
    // Styles present in the cues get a Style line each (default look;
    // the original ASS style definitions are not carried through
    // SRT/WebVTT, and this writer does not invent them silently).
    let mut styles: Vec<String> = vec!["Default".to_string()];
    for c in cues {
        if let Some(s) = &c.style {
            if !styles.contains(s) {
                styles.push(s.clone());
            }
        }
    }
    if styles.len() > 1 {
        warnings.push(
            "ASS: non-Default styles written with the default look (original style definitions not carried)"
                .to_string(),
        );
    }
    let mut out = String::from(
        "[Script Info]\nTitle: Ali Studio subtitles\nScriptType: v4.00+\nPlayResX: 1920\nPlayResY: 1080\nWrapStyle: 0\n\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n",
    );
    for style in &styles {
        // Style names come from parsed files: a comma/newline in
        // one would inject extra ASS fields/lines on write.
        let style: String = style
            .chars()
            .filter(|c| !matches!(c, ',' | '\n' | '\r' | '{' | '}'))
            .collect();
        let style = if style.trim().is_empty() { "Default".to_string() } else { style };
        out.push_str(&format!(
            "Style: {style},Liberation Sans,48,&H00FFFFFF,&H000000FF,&H00000000,&H80000000,0,0,0,0,100,100,0,0,1,2,1,2,40,40,36,1\n"
        ));
    }
    out.push_str("\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n");
    for c in cues {
        let text = c
            .text
            .trim()
            .replace('\\', "\\\\")
            .replace('{', "\\{")
            .replace('}', "\\}")
            .replace('\n', "\\N");
        out.push_str(&format!(
            "Dialogue: 0,{},{},{},,0,0,0,,{text}\n",
            fmt_ass_time(c.start_ms),
            fmt_ass_time(c.end_ms),
            c.style
                .as_deref()
                .unwrap_or("Default")
                .chars()
                .filter(|ch| !matches!(ch, ',' | '\n' | '\r' | '{' | '}'))
                .collect::<String>(),
        ));
    }
    (out, warnings)
}

pub fn parse_subtitles(
    text: &str,
    format: &str,
) -> Result<(Vec<SubCue>, Vec<String>), VideoError> {
    match normalize_format(format, &SUBTITLE_FORMATS, "subtitle")?.as_str() {
        "srt" => parse_srt_subs(text),
        "vtt" => parse_vtt_subs(text),
        _ => parse_ass_subs(text),
    }
}

pub fn write_subtitles(
    cues: &[SubCue],
    format: &str,
) -> Result<(String, Vec<String>), VideoError> {
    validate_cues(cues, "subtitles")?;
    match normalize_format(format, &SUBTITLE_FORMATS, "subtitle")?.as_str() {
        "srt" => Ok((write_srt_subs(cues), Vec::new())),
        "vtt" => Ok((write_vtt_subs(cues), Vec::new())),
        _ => Ok(write_ass_subs(cues)),
    }
}

/// Convert a subtitle file between SRT / WebVTT / ASS. Formats are
/// detected from extensions unless overridden. Lossy steps (tags,
/// styles, centisecond rounding) are named in the report warnings.
pub fn convert_subtitles(
    input_path: &Path,
    output: &Path,
    from: Option<&str>,
    to: Option<&str>,
) -> Result<InterchangeReport, VideoError> {
    let from_fmt = match from {
        Some(f) => normalize_format(f, &SUBTITLE_FORMATS, "subtitle")?,
        None => detect_format(input_path)
            .filter(|f| SUBTITLE_FORMATS.contains(f))
            .map(|f| f.to_string())
            .ok_or_else(|| {
                input(format!(
                    "cannot detect subtitle format from {}; pass --from srt|vtt|ass",
                    input_path.display()
                ))
            })?,
    };
    let to_fmt = match to {
        Some(f) => normalize_format(f, &SUBTITLE_FORMATS, "subtitle")?,
        None => detect_format(output)
            .filter(|f| SUBTITLE_FORMATS.contains(f))
            .map(|f| f.to_string())
            .ok_or_else(|| {
                input(format!(
                    "cannot detect subtitle format from {}; pass --to srt|vtt|ass",
                    output.display()
                ))
            })?,
    };
    let text = read_input(input_path, "subtitle file")?;
    let (cues, mut warnings) = parse_subtitles(&text, &from_fmt)?;
    let (out_text, write_warnings) = write_subtitles(&cues, &to_fmt)?;
    warnings.extend(write_warnings);
    write_output(output, &out_text)?;
    Ok(InterchangeReport {
        format: format!("{from_fmt}->{to_fmt}"),
        direction: "subtitle-convert".to_string(),
        path: output.display().to_string(),
        project_name: input_path.display().to_string(),
        clips: cues.len(),
        tracks: 0,
        markers: 0,
        duration_s: cues.last().map(|c| c.end_ms as f64 / 1000.0).unwrap_or(0.0),
        warnings,
    })
}

// ---------------------------------------------------------------------------
// Public timeline export / import
// ---------------------------------------------------------------------------

/// Export a project timeline to EDL / FCPXML / XMEML / expanded
/// OTIO / CSV shot list. Lossy fields are named in the report.
pub fn export_timeline(
    project: &Project,
    format: &str,
    output: &Path,
) -> Result<InterchangeReport, VideoError> {
    let format = normalize_format(format, &TIMELINE_FORMATS, "timeline")?;
    if project.timeline.fps <= 0 {
        return Err(input(format!(
            "project timeline fps {} must be > 0",
            project.timeline.fps
        )));
    }
    let (text, warnings) = match format.as_str() {
        "edl" => write_edl(project),
        "fcpxml" => write_fcpxml(project),
        "xmeml" => write_xmeml(project),
        "otio" => write_otio_expanded(project),
        _ => write_csv(project),
    };
    write_output(output, &text)?;
    Ok(InterchangeReport {
        format,
        direction: "export".to_string(),
        path: output.display().to_string(),
        project_name: project.name.clone(),
        clips: project.timeline.clip_count(),
        tracks: project.timeline.tracks.len(),
        markers: project.timeline.markers.len(),
        duration_s: timeline_duration_s(&project.timeline),
        warnings,
    })
}

/// Import a timeline from EDL / FCPXML / XMEML / OTIO / CSV.
/// Format detected from extension (`.xml` sniffed) unless given.
/// `fps` is used for EDL (which carries no frame rate); 0 = 30.
pub fn import_timeline(
    input_path: &Path,
    format: Option<&str>,
    fps: i32,
) -> Result<(Project, InterchangeReport), VideoError> {
    let text = read_input(input_path, "timeline file")?;
    let format = match format {
        Some(f) => normalize_format(f, &TIMELINE_FORMATS, "timeline")?,
        None => match detect_format(input_path) {
            Some(f) if TIMELINE_FORMATS.contains(&f) => f.to_string(),
            _ => {
                // Sniff .xml / extensionless content.
                let head = text.trim_start();
                if head.contains("<fcpxml") {
                    "fcpxml".to_string()
                } else if head.contains("<xmeml") {
                    "xmeml".to_string()
                } else if head.starts_with('{') && head.contains("OTIO_SCHEMA") {
                    "otio".to_string()
                } else if head.starts_with("TITLE:") {
                    "edl".to_string()
                } else {
                    return Err(input(format!(
                        "cannot detect timeline format from {}; pass --format edl|fcpxml|xmeml|otio|csv",
                        input_path.display()
                    )));
                }
            }
        },
    };
    let (project, warnings) = match format.as_str() {
        "edl" => read_edl(&text, fps)?,
        "fcpxml" => read_fcpxml(&text)?,
        "xmeml" => read_xmeml(&text)?,
        "otio" => read_otio_expanded(&text)?,
        _ => read_csv(&text)?,
    };
    let report = InterchangeReport {
        format,
        direction: "import".to_string(),
        path: input_path.display().to_string(),
        project_name: project.name.clone(),
        clips: project.timeline.clip_count(),
        tracks: project.timeline.tracks.len(),
        markers: project.timeline.markers.len(),
        duration_s: timeline_duration_s(&project.timeline),
        warnings,
    };
    Ok((project, report))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn demo_project() -> Project {
        let fps = 30;
        let clip = |name: &str, src: &str, start: i64, dur: i64| Clip {
            name: name.to_string(),
            source: PathBuf::from(src),
            source_range: TimeRange {
                start: rt(start, fps),
                duration: rt(dur, fps),
            },
            available_range: Some(TimeRange {
                start: rt(0, fps),
                duration: rt(600, fps),
            }),
            effects: vec!["eq".to_string()],
            ..Default::default()
        };
        let mut fast = clip("fast", "/media/fast.mp4", 0, 120);
        fast.speed = 2.0;
        Project {
            name: "Demo, \"quoted\"".to_string(),
            timeline: Timeline {
                fps,
                tracks: vec![
                    Track {
                        kind: TrackKind::Video,
                        name: "V1".to_string(),
                        items: vec![
                            TimelineItem::Clip(clip("opening", "/media/opening.mp4", 30, 90)),
                            TimelineItem::Transition(Transition {
                                kind: "cross_dissolve".to_string(),
                                in_offset: rt(8, fps),
                                out_offset: rt(7, fps),
                            }),
                            TimelineItem::Clip(clip("middle", "/media/middle.mp4", 0, 60)),
                            TimelineItem::Gap { duration: rt(30, fps) },
                            TimelineItem::Clip(fast),
                        ],
                        ..Default::default()
                    },
                    Track {
                        kind: TrackKind::Audio,
                        name: "A1".to_string(),
                        items: vec![TimelineItem::Clip(clip(
                            "music",
                            "/media/music.wav",
                            0,
                            210,
                        ))],
                        ..Default::default()
                    },
                ],
                markers: vec![
                    Marker {
                        time: rt(0, fps),
                        comment: "Intro".to_string(),
                    },
                    Marker {
                        time: rt(105, fps),
                        comment: "Middle, part".to_string(),
                    },
                ],
            },
            ..Default::default()
        }
    }

    fn assert_roundtrip(format: &str) {
        let project = demo_project();
        let dir = std::env::temp_dir().join(format!(
            "ali-interchange-test-{}-{format}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let ext = match format {
            "edl" => "edl",
            "fcpxml" => "fcpxml",
            "xmeml" => "xml",
            "otio" => "otio",
            _ => "csv",
        };
        let path = dir.join(format!("demo.{ext}"));
        let report = export_timeline(&project, format, &path).unwrap();
        assert_eq!(report.clips, 4, "{format} export clips");
        let (back, import_report) = import_timeline(&path, None, 30).unwrap();
        assert_eq!(import_report.clips, 4, "{format} import clips: {import_report:?}");
        assert_eq!(back.timeline.fps, 30, "{format} fps");
        assert_eq!(back.timeline.markers.len(), 2, "{format} markers");
        assert_eq!(back.timeline.markers[1].comment, "Middle, part", "{format} marker text");
        // First video track: opening, transition, middle, gap, fast.
        let v1 = &back.timeline.tracks[0];
        let names: Vec<String> = v1
            .items
            .iter()
            .map(|i| match i {
                TimelineItem::Clip(c) => c.name.clone(),
                TimelineItem::Gap { .. } => "GAP".to_string(),
                TimelineItem::Transition(t) => format!("TRANS:{}", t.kind),
            })
            .collect();
        assert_eq!(
            names,
            vec!["opening", "TRANS:cross_dissolve", "middle", "GAP", "fast"],
            "{format} V1 items"
        );
        let opening = match &v1.items[0] {
            TimelineItem::Clip(c) => c,
            _ => unreachable!(),
        };
        assert_eq!(opening.source, PathBuf::from("/media/opening.mp4"), "{format} source");
        assert_eq!(opening.source_range.start.value, 30, "{format} source in");
        assert_eq!(opening.source_range.duration.value, 90, "{format} source dur");
        assert_eq!(opening.effects, vec!["eq".to_string()], "{format} effects");
        let fast = match &v1.items[4] {
            TimelineItem::Clip(c) => c,
            _ => unreachable!(),
        };
        assert!(
            (fast.speed - 2.0).abs() < 0.01,
            "{format} speed {} != 2.0",
            fast.speed
        );
        // Audio track present.
        assert!(
            back.timeline
                .tracks
                .iter()
                .any(|t| t.kind == TrackKind::Audio && t.items.len() == 1),
            "{format} audio track"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn edl_roundtrip() {
        assert_roundtrip("edl");
    }

    #[test]
    fn fcpxml_roundtrip() {
        assert_roundtrip("fcpxml");
    }

    #[test]
    fn xmeml_roundtrip() {
        assert_roundtrip("xmeml");
    }

    #[test]
    fn otio_expanded_roundtrip() {
        assert_roundtrip("otio");
    }

    #[test]
    fn csv_roundtrip() {
        assert_roundtrip("csv");
    }

    #[test]
    fn garbage_refuses_input() {
        let dir = std::env::temp_dir().join(format!("ali-interchange-garbage-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, content) in [
            ("bad.edl", "hello world\n"),
            ("bad.fcpxml", "<html></html>"),
            ("bad.xml", "<xmeml><sequence></sequence></xmeml>"),
            ("bad.otio", "{\"OTIO_SCHEMA\": \"Timeline.1\"}"),
            ("bad.csv", "a,b,c\n1,2,3\n"),
        ] {
            let path = dir.join(name);
            std::fs::write(&path, content).unwrap();
            assert!(
                import_timeline(&path, None, 30).is_err(),
                "{name} must refuse"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn subtitle_conversions_roundtrip() {
        let srt = "1\n00:00:00,500 --> 00:00:02,000\nHello <world>\n\n2\n00:00:02,500 --> 00:00:04,250\nSecond line\ncontinues\n\n";
        let (cues, _) = parse_subtitles(srt, "srt").unwrap();
        assert_eq!(cues.len(), 2);
        let (vtt, _) = write_subtitles(&cues, "vtt").unwrap();
        assert!(vtt.starts_with("WEBVTT"));
        let (back, warnings) = parse_subtitles(&vtt, "vtt").unwrap();
        assert_eq!(back[0].start_ms, 500);
        assert_eq!(back[0].text, "Hello <world>");
        assert_eq!(back[1].end_ms, 4250);
        assert!(warnings.is_empty(), "{warnings:?}");
        let (ass, _) = write_subtitles(&cues, "ass").unwrap();
        assert!(ass.contains("[Events]"));
        let (back2, _) = parse_subtitles(&ass, "ass").unwrap();
        assert_eq!(back2.len(), 2);
        assert_eq!(back2[1].text, "Second line\ncontinues");
        // ASS override tags + style are named as lossy.
        let ass_in = "[Script Info]\nTitle: x\n\n[V4+ Styles]\nFormat: Name, Fontname\nStyle: Fancy,Arial\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:01.00,0:00:02.00,Fancy,,0,0,0,,{\\k50}Ka{\\k50}raoke\\Nnext\n";
        let (cues3, warnings3) = parse_subtitles(ass_in, "ass").unwrap();
        assert_eq!(cues3[0].text, "Karaoke\nnext");
        assert_eq!(cues3[0].style.as_deref(), Some("Fancy"));
        assert!(warnings3.iter().any(|w| w.contains("override")), "{warnings3:?}");
        assert!(warnings3.iter().any(|w| w.contains("Fancy")), "{warnings3:?}");
        // Garbage refuses.
        assert!(parse_subtitles("not subtitles", "srt").is_err());
        assert!(parse_subtitles("not subtitles", "vtt").is_err());
        assert!(parse_subtitles("not subtitles", "ass").is_err());
    }

    #[test]
    fn timecode_roundtrip() {
        for frames in [0, 1, 29, 30, 90, 30 * 3661 + 7] {
            let tc = frames_to_timecode(frames, 30);
            assert_eq!(timecode_to_frames(&tc, 30).unwrap(), frames, "{tc}");
        }
        assert!(timecode_to_frames("00:00:00:30", 30).is_err());
    }
}
