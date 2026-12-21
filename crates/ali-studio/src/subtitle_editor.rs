//! Multi-round-10 Round AB: subtitle editor, native Rust.
//! Cue list editing on the canonical interchange SubCue:
//! split/merge/shift/retime/fix-overlaps/set-text/delete/insert,
//! validation (overlap, reading speed fa/en, line length),
//! waveform-onset snap (deterministic RMS edges, no model),
//! basic fa/en spellcheck (small embedded wordlists + caller
//! dictionary, suggestions by edit distance — labelled basic),
//! and caller-dictionary translation (phrase then word;
//! untranslated words reported, never invented). Parsing and
//! writing reuse interchange srt/vtt/ass. No weights, no AI.

use crate::interchange::{parse_subtitles, write_subtitles, SubCue};
use crate::render_util::{inp, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EditOp {
    /// shift|split|merge|set-text|delete|insert|retime|fix-overlaps
    pub kind: String,
    /// Cue index; -1 = all cues (shift/retime).
    #[serde(default = "minus_one")]
    pub index: i64,
    #[serde(default)]
    pub at_ms: u64,
    #[serde(default)]
    pub delta_ms: i64,
    /// retime factor (0 = 1.0).
    #[serde(default)]
    pub factor: f64,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub start_ms: u64,
    #[serde(default)]
    pub end_ms: u64,
}
fn minus_one() -> i64 { -1 }

impl Default for EditOp {
    fn default() -> Self {
        Self {
            kind: String::new(), index: -1, at_ms: 0, delta_ms: 0,
            factor: 0.0, text: String::new(), start_ms: 0, end_ms: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubtitleEditRequest {
    /// check|edit|spellcheck|translate|snap|export
    pub action: String,
    /// Input subtitle file (.srt/.vtt/.ass). Or inline cues.
    #[serde(default)]
    pub input: Option<String>,
    #[serde(default)]
    pub cues: Vec<SubCue>,
    /// Output subtitle file; format from extension.
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub ops: Vec<EditOp>,
    /// Caller dictionary: known words (spellcheck) and
    /// source->target phrases/words (translate).
    #[serde(default)]
    pub dictionary: BTreeMap<String, String>,
    /// fa|en|auto (default auto).
    #[serde(default)]
    pub language: String,
    /// snap: media file whose waveform onsets cues snap to.
    #[serde(default)]
    pub media_path: Option<String>,
    /// snap window ms (0 = 300).
    #[serde(default)]
    pub snap_window_ms: u64,
}

impl Default for SubtitleEditRequest {
    fn default() -> Self {
        Self {
            action: "check".into(), input: None, cues: Vec::new(),
            output: String::new(), ops: Vec::new(),
            dictionary: BTreeMap::new(), language: String::new(),
            media_path: None, snap_window_ms: 0,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CueIssue {
    pub index: usize,
    pub kind: String,
    pub detail: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SpellIssue {
    pub index: usize,
    pub word: String,
    pub suggestions: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SubtitleEditResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub cues_in: usize,
    pub cues_out: usize,
    pub cues: Vec<SubCue>,
    pub issues: Vec<CueIssue>,
    pub spell_issues: Vec<SpellIssue>,
    pub untranslated: Vec<String>,
    pub snapped: usize,
    pub language: String,
    pub verified: bool,
    pub notes: Vec<String>,
}

// ---------------------------------------------------------------- pure ops

fn sort_cues(cues: &mut [SubCue]) {
    cues.sort_by_key(|c| (c.start_ms, c.end_ms));
}

/// Split cue `index` at `at_ms` (must lie strictly inside).
/// Text splits at the word nearest the time fraction.
pub fn split_cue(cues: &mut Vec<SubCue>, index: usize, at_ms: u64) -> Result<()> {
    let cue = cues.get(index).cloned()
        .ok_or_else(|| inp(format!("subtitle-edit: split index {index} out of range ({} cues)", cues.len())))?;
    if at_ms <= cue.start_ms || at_ms >= cue.end_ms {
        return Err(inp(format!(
            "subtitle-edit: split at {at_ms}ms is not inside cue {index} ({}..{}ms)",
            cue.start_ms, cue.end_ms)));
    }
    let frac = (at_ms - cue.start_ms) as f64 / (cue.end_ms - cue.start_ms) as f64;
    let words: Vec<&str> = cue.text.split_whitespace().collect();
    let cut = if words.len() > 1 {
        ((words.len() as f64 * frac).round() as usize).clamp(1, words.len() - 1)
    } else { words.len() };
    let (a, b) = if words.is_empty() {
        (cue.text.clone(), String::new())
    } else {
        (words[..cut].join(" "), words[cut..].join(" "))
    };
    cues[index] = SubCue { start_ms: cue.start_ms, end_ms: at_ms, text: a, style: cue.style.clone() };
    cues.insert(index + 1, SubCue { start_ms: at_ms, end_ms: cue.end_ms, text: b, style: cue.style });
    Ok(())
}

/// Merge cue `index` with the next cue.
pub fn merge_cues(cues: &mut Vec<SubCue>, index: usize) -> Result<()> {
    if index + 1 >= cues.len() {
        return Err(inp(format!("subtitle-edit: merge index {index} has no next cue ({} cues)", cues.len())));
    }
    let next = cues.remove(index + 1);
    let cur = &mut cues[index];
    cur.end_ms = cur.end_ms.max(next.end_ms);
    if !next.text.trim().is_empty() {
        if !cur.text.trim().is_empty() { cur.text.push(' '); }
        cur.text.push_str(next.text.trim());
    }
    Ok(())
}

/// Shift one cue (index >= 0) or all cues (index < 0) by delta.
pub fn shift_cues(cues: &mut [SubCue], index: i64, delta_ms: i64) {
    for (i, c) in cues.iter_mut().enumerate() {
        if index >= 0 && i != index as usize { continue; }
        c.start_ms = (c.start_ms as i64 + delta_ms).max(0) as u64;
        c.end_ms = (c.end_ms as i64 + delta_ms).max(c.start_ms as i64 + 1) as u64;
    }
}

/// Scale all cue times by factor (fps conversion / retime).
pub fn retime_cues(cues: &mut [SubCue], factor: f64) -> Result<()> {
    if !(0.1..=10.0).contains(&factor) {
        return Err(inp(format!("subtitle-edit: retime factor {factor} outside 0.1..=10")));
    }
    for c in cues.iter_mut() {
        c.start_ms = (c.start_ms as f64 * factor).round() as u64;
        c.end_ms = ((c.end_ms as f64 * factor).round() as u64).max(c.start_ms + 1);
    }
    Ok(())
}

/// Clamp each cue end to the next cue start (min 100ms kept).
pub fn fix_overlaps(cues: &mut [SubCue]) -> usize {
    sort_cues(cues);
    let mut fixed = 0;
    for i in 0..cues.len().saturating_sub(1) {
        let next_start = cues[i + 1].start_ms;
        if cues[i].end_ms > next_start {
            cues[i].end_ms = next_start.max(cues[i].start_ms + 100).min(cues[i].end_ms);
            if cues[i].end_ms > next_start { cues[i].end_ms = next_start; }
            fixed += 1;
        }
    }
    fixed
}

pub fn apply_op(cues: &mut Vec<SubCue>, op: &EditOp) -> Result<()> {
    match op.kind.as_str() {
        "shift" => { shift_cues(cues, op.index, op.delta_ms); Ok(()) }
        "split" => {
            if op.index < 0 { return Err(inp("subtitle-edit: split needs an index")); }
            split_cue(cues, op.index as usize, op.at_ms)
        }
        "merge" => {
            if op.index < 0 { return Err(inp("subtitle-edit: merge needs an index")); }
            merge_cues(cues, op.index as usize)
        }
        "set-text" => {
            let c = cues.get_mut(op.index.max(0) as usize)
                .ok_or_else(|| inp(format!("subtitle-edit: set-text index {} out of range", op.index)))?;
            c.text = op.text.clone();
            Ok(())
        }
        "delete" => {
            if op.index < 0 || op.index as usize >= cues.len() {
                return Err(inp(format!("subtitle-edit: delete index {} out of range", op.index)));
            }
            cues.remove(op.index as usize);
            Ok(())
        }
        "insert" => {
            if op.end_ms <= op.start_ms {
                return Err(inp("subtitle-edit: insert needs end_ms > start_ms"));
            }
            cues.push(SubCue { start_ms: op.start_ms, end_ms: op.end_ms, text: op.text.clone(), style: None });
            sort_cues(cues);
            Ok(())
        }
        "retime" => retime_cues(cues, if op.factor == 0.0 { 1.0 } else { op.factor }),
        "fix-overlaps" => { fix_overlaps(cues); Ok(()) }
        other => Err(inp(format!(
            "subtitle-edit: unknown op {other:?} (shift|split|merge|set-text|delete|insert|retime|fix-overlaps)"))),
    }
}

/// Validation issues: overlap, order, empty, short, reading
/// speed (fa 15 / en 20 chars-per-second rules of thumb,
/// labelled), long lines, tiny gaps.
pub fn validate_cues(cues: &[SubCue], lang: &str) -> Vec<CueIssue> {
    let mut issues = Vec::new();
    let cps_limit = if lang == "fa" { 15.0 } else { 20.0 };
    for (i, c) in cues.iter().enumerate() {
        let mut push = |kind: &str, detail: String| issues.push(CueIssue { index: i, kind: kind.into(), detail });
        if c.end_ms <= c.start_ms {
            push("bad-range", format!("end {}ms <= start {}ms", c.end_ms, c.start_ms));
            continue;
        }
        if c.text.trim().is_empty() { push("empty", "cue text is empty".into()); }
        let dur = c.end_ms - c.start_ms;
        if dur < 400 { push("too-short", format!("duration {dur}ms < 400ms")); }
        let chars = c.text.chars().filter(|ch| !ch.is_whitespace()).count();
        let cps = chars as f64 / (dur as f64 / 1000.0);
        if cps > cps_limit {
            push("reading-speed", format!("{cps:.1} chars/s > {cps_limit:.0} ({lang} rule of thumb)"));
        }
        for line in c.text.lines() {
            if line.chars().count() > 42 {
                push("long-line", format!("line {} chars > 42", line.chars().count()));
                break;
            }
        }
        if i + 1 < cues.len() {
            let n = &cues[i + 1];
            if n.start_ms < c.start_ms {
                push("out-of-order", format!("next cue starts {}ms before this cue", c.start_ms - n.start_ms));
            } else if n.start_ms < c.end_ms {
                push("overlap", format!("overlaps next cue by {}ms", c.end_ms - n.start_ms));
            } else if n.start_ms - c.end_ms < 80 && n.start_ms > c.end_ms {
                push("tiny-gap", format!("gap to next cue {}ms < 80ms", n.start_ms - c.end_ms));
            }
        }
    }
    issues
}

// ---------------------------------------------------------------- spellcheck

fn normalize_word(w: &str) -> String {
    w.chars().map(|c| match c {
        'ي' => 'ی', 'ك' => 'ک', 'ة' => 'ه', 'ؤ' => 'و',
        'إ' | 'أ' => 'ا', '\u{0640}' => '\0',
        c => c,
    }).filter(|c| *c != '\0').collect::<String>().to_lowercase()
}

fn tokens(text: &str) -> Vec<String> {
    text.split(|c: char| !(c.is_alphabetic() || c == '\u{200c}' || c == '\''))
        .filter(|t| t.chars().count() > 1)
        .map(|t| t.trim_matches('\'').to_string())
        .filter(|t| !t.is_empty())
        .collect()
}

fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i];
        for j in 1..=b.len() {
            cur.push((prev[j] + 1).min(cur[j - 1] + 1)
                .min(prev[j - 1] + usize::from(a[i - 1] != b[j - 1])));
        }
        prev = cur;
    }
    prev[b.len()]
}

/// Basic spellcheck: embedded common-word lists + caller
/// dictionary keys. Unknown words get edit-distance <=2
/// suggestions. Capitalised en words (names) are skipped.
pub fn spellcheck_cues(
    cues: &[SubCue], lang: &str, dictionary: &BTreeMap<String, String>,
) -> Vec<SpellIssue> {
    let mut known: BTreeSet<String> = BTreeSet::new();
    if lang != "en" { known.extend(FA_WORDS.split_whitespace().map(normalize_word)); }
    if lang != "fa" { known.extend(EN_WORDS.split_whitespace().map(normalize_word)); }
    known.extend(dictionary.keys().map(|k| normalize_word(k)));
    known.extend(dictionary.values().flat_map(|v| tokens(v)).map(|t| normalize_word(&t)));
    let mut out = Vec::new();
    for (i, cue) in cues.iter().enumerate() {
        for tok in tokens(&cue.text) {
            if tok.chars().next().is_some_and(|c| c.is_uppercase()) && lang != "fa" { continue; }
            let norm = normalize_word(&tok);
            if known.contains(&norm) { continue; }
            let mut sugg: Vec<(usize, String)> = known.iter()
                .filter(|k| (k.chars().count() as i64 - norm.chars().count() as i64).abs() <= 2)
                .map(|k| (edit_distance(&norm, k), k.clone()))
                .filter(|(d, _)| *d <= 2)
                .collect();
            sugg.sort();
            out.push(SpellIssue {
                index: i, word: tok,
                suggestions: sugg.into_iter().take(3).map(|(_, k)| k).collect(),
            });
        }
    }
    out
}

/// Caller-dictionary translation: longest phrase first, then
/// word by word. Untranslated tokens are reported.
pub fn translate_cues(
    cues: &mut [SubCue], dictionary: &BTreeMap<String, String>,
) -> Vec<String> {
    let mut phrases: Vec<(&String, &String)> = dictionary.iter().collect();
    phrases.sort_by_key(|(k, _)| std::cmp::Reverse(k.chars().count()));
    // Words already in the target language (dictionary values)
    // are not "untranslated".
    let target_words: BTreeSet<String> = dictionary.values()
        .flat_map(|v| tokens(v)).map(|t| normalize_word(&t)).collect();
    let mut untranslated: BTreeSet<String> = BTreeSet::new();
    for cue in cues.iter_mut() {
        let mut text = cue.text.clone();
        for (src, dst) in &phrases {
            if src.contains(char::is_whitespace) {
                text = text.replace(src.as_str(), dst.as_str());
            }
        }
        let mut rebuilt = String::new();
        let mut word = String::new();
        let flush = |word: &mut String, rebuilt: &mut String, untranslated: &mut BTreeSet<String>| {
            if word.is_empty() { return; }
            let key = word.clone();
            let lower = key.to_lowercase();
            if let Some(dst) = dictionary.get(&key).or_else(|| dictionary.get(&lower)) {
                rebuilt.push_str(dst);
            } else {
                if key.chars().count() > 1 && !target_words.contains(&normalize_word(&key)) {
                    untranslated.insert(key.clone());
                }
                rebuilt.push_str(&key);
            }
            word.clear();
        };
        for ch in text.chars() {
            if ch.is_alphabetic() || ch == '\u{200c}' {
                word.push(ch);
            } else {
                flush(&mut word, &mut rebuilt, &mut untranslated);
                rebuilt.push(ch);
            }
        }
        flush(&mut word, &mut rebuilt, &mut untranslated);
        cue.text = rebuilt;
    }
    untranslated.into_iter().collect()
}

// ---------------------------------------------------------------- snap

/// Speech onsets/offsets from RMS buckets: rising/falling
/// edges across an adaptive threshold. Deterministic.
pub fn onsets_from_rms(rms: &[f32], duration_ms: u64) -> (Vec<u64>, Vec<u64>) {
    if rms.is_empty() || duration_ms == 0 { return (Vec::new(), Vec::new()); }
    let mut sorted: Vec<f32> = rms.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median = sorted[sorted.len() / 2];
    let peak = sorted[sorted.len() - 1];
    let threshold = (median + 0.25 * (peak - median)).max(0.02);
    let bucket_ms = duration_ms as f64 / rms.len() as f64;
    let (mut onsets, mut offsets) = (Vec::new(), Vec::new());
    let mut above = rms[0] >= threshold;
    if above { onsets.push(0); }
    for i in 1..rms.len() {
        let now = rms[i] >= threshold;
        if now && !above { onsets.push((i as f64 * bucket_ms).round() as u64); }
        if !now && above { offsets.push((i as f64 * bucket_ms).round() as u64); }
        above = now;
    }
    if above { offsets.push(duration_ms); }
    (onsets, offsets)
}

/// Snap cue starts to nearest onset and ends to nearest
/// offset, each within `window_ms`. Returns cues changed.
pub fn snap_cues(cues: &mut [SubCue], onsets: &[u64], offsets: &[u64], window_ms: u64) -> usize {
    let nearest = |points: &[u64], t: u64| -> Option<u64> {
        points.iter().copied()
            .filter(|p| p.abs_diff(t) <= window_ms)
            .min_by_key(|p| p.abs_diff(t))
    };
    let mut changed = 0;
    for c in cues.iter_mut() {
        let mut touched = false;
        if let Some(s) = nearest(onsets, c.start_ms) {
            if s != c.start_ms && s < c.end_ms { c.start_ms = s; touched = true; }
        }
        if let Some(e) = nearest(offsets, c.end_ms) {
            if e != c.end_ms && e > c.start_ms { c.end_ms = e; touched = true; }
        }
        if touched { changed += 1; }
    }
    changed
}

// ---------------------------------------------------------------- runner

fn load_cues(req: &SubtitleEditRequest) -> Result<(Vec<SubCue>, Vec<String>)> {
    if !req.cues.is_empty() {
        return Ok((req.cues.clone(), vec!["inline cues".into()]));
    }
    let input = req.input.as_deref().filter(|s| !s.trim().is_empty())
        .ok_or_else(|| inp("subtitle-edit: input subtitle file or inline cues required"))?;
    let path = Path::new(input);
    if !path.is_file() {
        return Err(inp(format!("subtitle-edit: input not found: {input}")));
    }
    let text = std::fs::read_to_string(path)
        .map_err(|e| inp(format!("subtitle-edit: read {input}: {e}")))?;
    let fmt = path.extension().and_then(|e| e.to_str()).unwrap_or("srt").to_lowercase();
    let (cues, warnings) = parse_subtitles(&text, &fmt)
        .map_err(|e| inp(format!("subtitle-edit: parse {input}: {e}")))?;
    if cues.is_empty() {
        return Err(inp(format!("subtitle-edit: no cues parsed from {input}")));
    }
    Ok((cues, warnings))
}

pub fn run_subtitle_edit(req: &SubtitleEditRequest) -> Result<SubtitleEditResult> {
    let action = req.action.as_str();
    if !matches!(action, "check" | "edit" | "spellcheck" | "translate" | "snap" | "export") {
        return Err(inp(format!(
            "subtitle-edit: unknown action {action:?} (check|edit|spellcheck|translate|snap|export)")));
    }
    let (mut cues, mut notes) = load_cues(req)?;
    let cues_in = cues.len();
    let lang = match req.language.as_str() {
        "fa" | "en" => req.language.clone(),
        "" | "auto" => {
            let text: String = cues.iter().map(|c| c.text.as_str()).collect();
            crate::qc::detect_caption_lang(&text, "auto")
        }
        other => return Err(inp(format!("subtitle-edit: unknown language {other:?} (fa|en|auto)"))),
    };
    let mut spell_issues = Vec::new();
    let mut untranslated = Vec::new();
    let mut snapped = 0usize;
    match action {
        "edit" => {
            if req.ops.is_empty() {
                return Err(inp("subtitle-edit: edit needs at least one op"));
            }
            for op in &req.ops { apply_op(&mut cues, op)?; }
            sort_cues(&mut cues);
            notes.push(format!("applied {} op(s)", req.ops.len()));
        }
        "spellcheck" => {
            spell_issues = spellcheck_cues(&cues, &lang, &req.dictionary);
            notes.push("basic embedded fa/en wordlists + caller dictionary; suggestions by edit distance".into());
        }
        "translate" => {
            if req.dictionary.is_empty() {
                return Err(inp("subtitle-edit: translate needs a caller dictionary (no model, nothing invented)"));
            }
            untranslated = translate_cues(&mut cues, &req.dictionary);
            notes.push(format!("caller-dictionary translation; {} untranslated word(s) kept as-is", untranslated.len()));
        }
        "snap" => {
            let media = req.media_path.as_deref().filter(|s| !s.trim().is_empty())
                .ok_or_else(|| inp("subtitle-edit: snap needs media_path for waveform onsets"))?;
            let wave = crate::media::waveform_peaks(Path::new(media), 2000)
                .map_err(|e| inp(format!("subtitle-edit: waveform {media}: {e}")))?;
            let (onsets, offsets) = onsets_from_rms(&wave.rms, wave.duration_ms);
            if onsets.is_empty() {
                return Err(crate::driver_common::DriverError::NotMeasured(
                    "subtitle-edit: no speech onsets measured in media (silent?)".into()));
            }
            let window = if req.snap_window_ms == 0 { 300 } else { req.snap_window_ms };
            snapped = snap_cues(&mut cues, &onsets, &offsets, window);
            notes.push(format!(
                "snapped {snapped} cue(s) to {} measured onset(s), window {window}ms (RMS edges, deterministic)",
                onsets.len()));
        }
        _ => {}
    }
    let issues = validate_cues(&cues, &lang);
    let mut verified = issues.iter().all(|i| i.kind != "bad-range" && i.kind != "overlap");
    if !req.output.trim().is_empty() {
        let out = Path::new(&req.output);
        if let Some(input) = &req.input {
            crate::driver_common::check_input_output(Path::new(input), out)?;
        }
        let fmt = out.extension().and_then(|e| e.to_str()).unwrap_or("srt").to_lowercase();
        let (text, warnings) = write_subtitles(&cues, &fmt)
            .map_err(|e| inp(format!("subtitle-edit: write {}: {e}", req.output)))?;
        notes.extend(warnings);
        if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)
                .map_err(|e| inp(format!("subtitle-edit: output dir: {e}")))?;
        }
        std::fs::write(out, &text)
            .map_err(|e| inp(format!("subtitle-edit: write {}: {e}", req.output)))?;
        // Verify by re-parsing what was written.
        let (back, _) = parse_subtitles(&text, &fmt)
            .map_err(|e| inp(format!("subtitle-edit: re-parse written file: {e}")))?;
        verified = back.len() == cues.len()
            && back.iter().zip(&cues).all(|(a, b)| a.start_ms.abs_diff(b.start_ms) <= 10);
        notes.push(format!("wrote {} ({fmt}), re-parsed {} cues", req.output, back.len()));
    } else if action == "export" {
        return Err(inp("subtitle-edit: export needs output path (.srt/.vtt/.ass)"));
    }
    Ok(SubtitleEditResult {
        action: action.into(),
        output: req.output.clone(),
        width: 0, height: 0,
        duration_ms: cues.iter().map(|c| c.end_ms).max().unwrap_or(0),
        cues_in,
        cues_out: cues.len(),
        cues,
        issues,
        spell_issues,
        untranslated,
        snapped,
        language: lang,
        verified,
        notes,
    })
}

// Basic common-word lists (labelled basic; caller dictionary
// extends them). Not a full dictionary.
const EN_WORDS: &str = "the of and a to in is you that it he was for on are as with his they i at be this have from or one had by word but not what all were we when your can said there use an each which she do how their if will up other about out many then them these so some her would make like him into time has look two more write go see number no way could people my than first water been call who oil its now find long down day did get come made may part over new sound take only little work know place year live me back give most very after thing our just name good sentence man think say great where help through much before line right too mean old any same tell boy follow came want show also around form three small set put end does another well large must big even such because turn here why ask went men read need land different home us move try kind hand picture again change off play spell air away animal house point page letter mother answer found study still learn should world high every near add food between own below country plant last school father keep tree never start city earth eye light thought head under story saw left few while along might close something seem next hard open example begin life always those both paper together got group often run hello world welcome today video channel subscribe thanks please yes no ok good morning night friend friends family love happy new year time day people way man woman child world life hand part place case week company system program question work government number point home water room mother area money story fact month lot right study book eye job word business issue side kind head house service friend father power hour game line end member law car city community name team minute idea body information back parent face others level office door health person art war history party result change morning reason research girl moment air teacher force education";
const FA_WORDS: &str = "و در به از که این را با است برای آن یک می شود شده بود خواهد کرد کند کنند شده است هست هستند بود بودند باشد باشند نیست نمی شود شد می کنم می کنی می کند می کنیم می کنید می کنند کردم کردی کردیم کردید کردند دارم داری دارد داریم دارید دارند داشتم سلام دنیا خوش آمدید امروز ویدیو کانال ممنون لطفا بله نه خوب صبح شب دوست دوستان خانواده عشق خوشحال جدید سال زمان روز مردم راه مرد زن بچه جهان زندگی دست بخش جا هفته شرکت سیستم برنامه سوال کار دولت شماره نکته خانه آب اتاق مادر منطقه پول داستان ماه خیلی درست مطالعه کتاب چشم شغل کلمه تجارت موضوع سمت نوع سر خدمت پدر قدرت ساعت بازی خط پایان عضو قانون ماشین شهر جامعه نام تیم دقیقه ایده بدن اطلاعات برگشت والدین صورت دیگران سطح دفتر در سلامت شخص هنر جنگ تاریخ حزب نتیجه تغییر صبح دلیل تحقیق دختر لحظه هوا معلم نیرو آموزش علی استودیو فیلم تدوین زیرنویس صدا تصویر رنگ نور حرکت دوربین صحنه گفتگو آموزش یادگیری زبان فارسی دری افغانستان کابل هرات مزار قندهار جلال آباد غزنی بامیان بدخشان تخار کندز بلخ ننگرهار هلمند فراه نیمروز بادغیس فاریاب جوزجان سرپل سمنگان بغلان پروان کاپیسا پنجشیر لوگر پکتیا پکتیکا خوست لغمان کنر نورستان دایکندی ارزگان زابل غور میدان وردک این آن چه چرا چگونه کی کجا کدام چقدر چند همه هر هیچ بعضی دیگر همان همین اول دوم سوم آخر قبل بعد حالا امروز فردا دیروز امشب امسال همیشه هرگز گاهی شاید باید می خواهم می خواهی می خواهد خواستن توانستن دانستن گفتن دیدن آمدن رفتن گرفتن دادن خوردن نوشیدن خوابیدن نشستن ایستادن دویدن خندیدن گریه کردن فکر کردن باور داشتن دوست داشتن زندگی کردن کار کردن بازی کردن خواندن نوشتن شنیدن حرف زدن نگاه کردن";

#[cfg(test)]
mod tests {
    use super::*;

    fn cue(s: u64, e: u64, t: &str) -> SubCue {
        SubCue { start_ms: s, end_ms: e, text: t.into(), style: None }
    }

    #[test]
    fn split_merge_shift_retime() {
        let mut cues = vec![cue(0, 4000, "hello brave new world"), cue(5000, 7000, "second")];
        split_cue(&mut cues, 0, 2000).unwrap();
        assert_eq!(cues.len(), 3);
        assert_eq!(cues[0].text, "hello brave");
        assert_eq!(cues[1].text, "new world");
        assert!(split_cue(&mut cues, 0, 2000).is_err());
        merge_cues(&mut cues, 0).unwrap();
        assert_eq!(cues[0].text, "hello brave new world");
        shift_cues(&mut cues, -1, 500);
        assert_eq!(cues[0].start_ms, 500);
        shift_cues(&mut cues, 1, -1000);
        assert_eq!(cues[1].start_ms, 4500);
        retime_cues(&mut cues, 0.5).unwrap();
        assert_eq!(cues[0].end_ms, 2250);
        assert!(retime_cues(&mut cues, 20.0).is_err());
    }

    #[test]
    fn validate_and_fix_overlaps() {
        let mut cues = vec![cue(0, 3000, "one"), cue(2000, 4000, "two")];
        let issues = validate_cues(&cues, "en");
        assert!(issues.iter().any(|i| i.kind == "overlap"));
        assert_eq!(fix_overlaps(&mut cues), 1);
        assert_eq!(cues[0].end_ms, 2000);
        let fast = vec![cue(0, 500, "this is a very fast subtitle line here")];
        assert!(validate_cues(&fast, "en").iter().any(|i| i.kind == "reading-speed"));
    }

    #[test]
    fn spellcheck_and_translate() {
        let cues = vec![cue(0, 2000, "helo world"), cue(2000, 4000, "سلام دنیا")];
        let issues = spellcheck_cues(&cues, "auto", &BTreeMap::new());
        assert!(issues.iter().any(|i| i.word == "helo"
            && i.suggestions.iter().any(|s| s == "hello")));
        assert!(!issues.iter().any(|i| i.word == "سلام"));
        let mut cues2 = vec![cue(0, 2000, "hello world friend")];
        let mut dict = BTreeMap::new();
        dict.insert("hello world".to_string(), "سلام دنیا".to_string());
        let un = translate_cues(&mut cues2, &dict);
        assert_eq!(cues2[0].text, "سلام دنیا friend");
        assert_eq!(un, vec!["friend".to_string()]);
    }

    #[test]
    fn snap_to_onsets() {
        // 10s, silence 0-2s, speech 2-5s, silence, speech 7-9s.
        let mut rms = vec![0.001f32; 100];
        for r in &mut rms[20..50] { *r = 0.5; }
        for r in &mut rms[70..90] { *r = 0.5; }
        let (onsets, offsets) = onsets_from_rms(&rms, 10_000);
        assert_eq!(onsets, vec![2000, 7000]);
        assert_eq!(offsets, vec![5000, 9000]);
        let mut cues = vec![cue(1850, 5150, "a"), cue(4000, 4500, "far")];
        assert_eq!(snap_cues(&mut cues, &onsets, &offsets, 300), 1);
        assert_eq!((cues[0].start_ms, cues[0].end_ms), (2000, 5000));
    }

    #[test]
    fn run_edit_export_roundtrip() {
        let dir = std::env::temp_dir().join("ali-sub-edit-test");
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("out.vtt");
        let req = SubtitleEditRequest {
            action: "edit".into(),
            cues: vec![cue(0, 2000, "hello"), cue(3000, 5000, "world")],
            output: out.to_string_lossy().into_owned(),
            ops: vec![EditOp { kind: "shift".into(), index: -1, delta_ms: 250, ..Default::default() }],
            ..Default::default()
        };
        let r = run_subtitle_edit(&req).unwrap();
        assert!(r.verified);
        assert_eq!(r.cues[0].start_ms, 250);
        assert!(std::fs::read_to_string(&out).unwrap().contains("WEBVTT"));
        let bad = SubtitleEditRequest { action: "bogus".into(), cues: vec![cue(0, 1, "x")], ..Default::default() };
        assert!(run_subtitle_edit(&bad).is_err());
        let nodict = SubtitleEditRequest { action: "translate".into(), cues: vec![cue(0, 1, "x")], ..Default::default() };
        assert!(run_subtitle_edit(&nodict).is_err());
    }
}
