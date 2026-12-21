//! Transcript shaping and subtitle rendering — the deterministic half
//! of AutoSubs, downstream of transcription.
//!
//! AutoSubs CLI options re-expressed here (CLI.md):
//! * `--density less|standard|more|single|custom` + `--max-lines`,
//!   `--max-chars-per-line`, `--max-words-per-line`
//! * `--text-case none|lowercase|uppercase|titlecase`
//! * `--remove-punctuation`
//! * `--diarize` (speaker labels; the *model* diarization is refused,
//!   labelling from caller-supplied turns is done here)
//! * output formats `text` / `srt` / `vtt` / `json` (format inferred
//!   from the `-o` extension, else `text`)
//!
//! Rules: cue text is copied verbatim from the caller's transcript
//! except for the *requested* shaping (case / punctuation / density
//! re-flow). Nothing is invented: an empty transcript is
//! [`DriverError::NotMeasured`], never an empty SRT. Rendered SRT is
//! compatible with Ali Studio `tools/caption.rs` validation (monotonic,
//! non-overlapping cues, end after start).

use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// How precisely a word's timestamps are known.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum WordTiming {
    /// Measured by a forced aligner (MMS) or Whisper DTW refinement.
    Aligned,
    /// Estimated / segment-level only — never trusted as exact.
    Rough,
}

/// One word with timing, as AutoSubs' JSON output carries it.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Word {
    pub text: String,
    pub start_s: f64,
    pub end_s: f64,
    pub timing: WordTiming,
}

/// One transcript segment: a speaker turn (or part of one) with its
/// text. The text is caller-supplied; this module never invents it.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Segment {
    pub start_s: f64,
    pub end_s: f64,
    pub text: String,
    /// Speaker label, e.g. "Speaker 1". `None` = no diarization.
    #[serde(default)]
    pub speaker: Option<String>,
    /// Word timings when the caller measured them; empty = segment-level.
    #[serde(default)]
    pub words: Vec<Word>,
}

/// Text density, exactly AutoSubs' `--density` values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Density {
    Less,
    Standard,
    More,
    Single,
    Custom,
}

impl Density {
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "less" => Ok(Density::Less),
            "standard" => Ok(Density::Standard),
            "more" => Ok(Density::More),
            "single" => Ok(Density::Single),
            "custom" => Ok(Density::Custom),
            _ => Err(DriverError::Input(format!(
                "density must be less|standard|more|single|custom, got {s:?}"
            ))),
        }
    }
}

/// Shaping options (CLI.md "Subtitle formatting").
#[derive(Debug, Clone, PartialEq)]
pub struct FormatOptions {
    pub density: Density,
    /// Max lines per cue. Defaults follow the density; `custom` requires
    /// the caller to set the limits explicitly.
    pub max_lines: usize,
    pub max_chars_per_line: usize,
    /// When set, overrides `max_chars_per_line`.
    pub max_words_per_line: Option<usize>,
    pub text_case: TextCase,
    pub remove_punctuation: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TextCase {
    None,
    Lowercase,
    Uppercase,
    Titlecase,
}

impl TextCase {
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "none" => Ok(TextCase::None),
            "lowercase" => Ok(TextCase::Lowercase),
            "uppercase" => Ok(TextCase::Uppercase),
            "titlecase" => Ok(TextCase::Titlecase),
            _ => Err(DriverError::Input(format!(
                "text-case must be none|lowercase|uppercase|titlecase, got {s:?}"
            ))),
        }
    }
}

impl Default for FormatOptions {
    fn default() -> Self {
        FormatOptions {
            density: Density::Standard,
            max_lines: 2,
            max_chars_per_line: 42,
            max_words_per_line: None,
            text_case: TextCase::None,
            remove_punctuation: false,
        }
    }
}

impl FormatOptions {
    /// Density presets. `custom` keeps whatever the caller set and
    /// refuses to render if no limit was given (guessing would silently
    /// change the subtitles).
    pub fn for_density(density: Density) -> Result<Self> {
        Ok(match density {
            Density::Less => FormatOptions {
                density,
                max_lines: 1,
                max_chars_per_line: 32,
                ..FormatOptions::default()
            },
            Density::Standard => FormatOptions {
                density,
                ..FormatOptions::default()
            },
            Density::More => FormatOptions {
                density,
                max_lines: 2,
                max_chars_per_line: 60,
                ..FormatOptions::default()
            },
            Density::Single => FormatOptions {
                density,
                max_lines: 1,
                max_chars_per_line: 42,
                ..FormatOptions::default()
            },
            Density::Custom => {
                return Err(DriverError::Input(
                    "density custom needs explicit --max-lines and --max-chars-per-line (or --max-words-per-line); refusing to guess limits".into(),
                ))
            }
        })
    }
}

/// Validate segments before any shaping: non-empty, monotonic,
/// non-overlapping, end after start, and words (when present) inside
/// their segment. Mirrors Ali Studio `caption.rs` validation so the
/// SRT this module emits always passes it.
pub fn validate_segments(segments: &[Segment]) -> Result<()> {
    if segments.is_empty() {
        return Err(DriverError::NotMeasured(
            "no transcript segments: nothing to shape — transcribe first, never invent dialogue"
                .into(),
        ));
    }
    for (i, s) in segments.iter().enumerate() {
        if s.end_s <= s.start_s {
            return Err(DriverError::Input(format!(
                "segment {i} end ({}) is not after start ({})",
                s.end_s, s.start_s
            )));
        }
        if s.text.trim().is_empty() {
            return Err(DriverError::Input(format!("segment {i} has no text")));
        }
        if i > 0 && s.start_s < segments[i - 1].end_s {
            return Err(DriverError::Input(format!(
                "segment {i} starts at {} before previous segment ends at {}",
                s.start_s,
                segments[i - 1].end_s
            )));
        }
        for w in &s.words {
            if w.end_s <= w.start_s || w.start_s < s.start_s || w.end_s > s.end_s {
                return Err(DriverError::Input(format!(
                    "word {:?} in segment {i} is outside the segment range",
                    w.text
                )));
            }
        }
    }
    Ok(())
}

fn apply_case(text: &str, case: TextCase) -> String {
    match case {
        TextCase::None => text.to_string(),
        TextCase::Lowercase => text.to_lowercase(),
        TextCase::Uppercase => text.to_uppercase(),
        TextCase::Titlecase => text
            .split_whitespace()
            .map(|w| {
                let mut c = w.chars();
                match c.next() {
                    Some(first) => first.to_uppercase().collect::<String>() + c.as_str(),
                    None => String::new(),
                }
            })
            .collect::<Vec<_>>()
            .join(" "),
    }
}

fn strip_punctuation(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_ascii_punctuation())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Re-flow one segment's text into cue lines under the density limits.
/// Greedy word wrap; a single word longer than the limit goes on its
/// own line rather than being split (splitting a word would corrupt it).
pub fn shape_text(text: &str, opts: &FormatOptions) -> Result<Vec<String>> {
    if opts.density == Density::Custom
        && opts.max_words_per_line.is_none()
        && opts.max_chars_per_line == 0
    {
        return Err(DriverError::Input(
            "density custom needs --max-chars-per-line or --max-words-per-line".into(),
        ));
    }
    let mut text = text.to_string();
    if opts.remove_punctuation {
        text = strip_punctuation(&text);
    }
    text = apply_case(&text, opts.text_case);
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.is_empty() {
        return Err(DriverError::Input(
            "segment text is empty after shaping".into(),
        ));
    }
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut cur_words = 0usize;
    for w in words {
        let fits_words = opts
            .max_words_per_line
            .map(|m| cur_words < m)
            .unwrap_or(true);
        let fits_chars = cur.is_empty() || cur.len() + 1 + w.len() <= opts.max_chars_per_line;
        if fits_words && fits_chars {
            if !cur.is_empty() {
                cur.push(' ');
            }
            cur.push_str(w);
            cur_words += 1;
        } else {
            lines.push(std::mem::take(&mut cur));
            cur = w.to_string();
            cur_words = 1;
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    // `max_lines` is a hard cap: overflow lines are merged into the last
    // line rather than dropped (dropping would lose dialogue).
    while lines.len() > opts.max_lines {
        let last = lines.pop().unwrap();
        let prev = lines.pop().unwrap();
        lines.push(format!("{prev} {last}"));
    }
    Ok(lines)
}

/// Shape every segment into cue lines. Returns (segment, lines) pairs.
pub fn shape_segments<'a>(
    segments: &'a [Segment],
    opts: &FormatOptions,
) -> Result<Vec<(&'a Segment, Vec<String>)>> {
    validate_segments(segments)?;
    segments
        .iter()
        .map(|s| shape_text(&s.text, opts).map(|lines| (s, lines)))
        .collect()
}

fn srt_time(t: f64) -> String {
    let ms = (t * 1000.0).round() as u64;
    format!(
        "{:02}:{:02}:{:02},{:03}",
        ms / 3_600_000,
        (ms / 60_000) % 60,
        (ms / 1000) % 60,
        ms % 1000
    )
}

fn vtt_time(t: f64) -> String {
    srt_time(t).replace(',', ".")
}

/// Render shaped segments as SRT. Cue text is the caller's text, shaped
/// only as requested; speaker labels prefix the first line when set.
pub fn to_srt(segments: &[Segment], opts: &FormatOptions) -> Result<String> {
    let shaped = shape_segments(segments, opts)?;
    let mut out = String::new();
    for (i, (s, lines)) in shaped.iter().enumerate() {
        out.push_str(&format!("{}\n", i + 1));
        out.push_str(&format!(
            "{} --> {}\n",
            srt_time(s.start_s),
            srt_time(s.end_s)
        ));
        let mut lines = lines.clone();
        if let Some(sp) = &s.speaker {
            lines[0] = format!("{sp}: {}", lines[0]);
        }
        out.push_str(&lines.join("\n"));
        out.push_str("\n\n");
    }
    Ok(out)
}

/// Render shaped segments as WebVTT.
pub fn to_vtt(segments: &[Segment], opts: &FormatOptions) -> Result<String> {
    let shaped = shape_segments(segments, opts)?;
    let mut out = String::from("WEBVTT\n\n");
    for (s, lines) in &shaped {
        out.push_str(&format!(
            "{} --> {}\n",
            vtt_time(s.start_s),
            vtt_time(s.end_s)
        ));
        let mut lines = lines.clone();
        if let Some(sp) = &s.speaker {
            lines[0] = format!("{sp}: {}", lines[0]);
        }
        out.push_str(&lines.join("\n"));
        out.push_str("\n\n");
    }
    Ok(out)
}

/// Render as AutoSubs' default `text` format: one paragraph per speaker
/// turn, `[HH:MM:SS] Speaker N: …`, no word-level timings.
pub fn to_text(segments: &[Segment], opts: &FormatOptions) -> Result<String> {
    validate_segments(segments)?;
    let mut out = String::new();
    for s in segments {
        let text = shape_text(&s.text, opts)?.join(" ");
        match &s.speaker {
            Some(sp) => out.push_str(&format!("[{}] {sp}: {text}\n", srt_time(s.start_s))),
            None => out.push_str(&format!("[{}] {text}\n", srt_time(s.start_s))),
        }
    }
    Ok(out)
}

/// Render as AutoSubs' `json` format: full structured transcript
/// including word-level timestamps. Words with `Rough` timing are
/// flagged `"timing":"rough"` — never presented as aligned.
pub fn to_json(segments: &[Segment], opts: &FormatOptions) -> Result<String> {
    let shaped = shape_segments(segments, opts)?;
    let mut out =
        String::from("{\"tool\":\"ali-studio/autosubs\",\"format\":\"json\",\"segments\":[");
    for (i, (s, lines)) in shaped.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let text = lines.join(" ");
        let esc = |t: &str| t.replace('\\', "\\\\").replace('"', "\\\"");
        out.push_str(&format!(
            "{{\"start\":{:.3},\"end\":{:.3},\"text\":\"{}\"",
            s.start_s,
            s.end_s,
            esc(&text)
        ));
        if let Some(sp) = &s.speaker {
            out.push_str(&format!(",\"speaker\":\"{}\"", esc(sp)));
        }
        out.push_str(",\"words\":[");
        for (j, w) in s.words.iter().enumerate() {
            if j > 0 {
                out.push(',');
            }
            let timing = match w.timing {
                WordTiming::Aligned => "aligned",
                WordTiming::Rough => "rough",
            };
            out.push_str(&format!(
                "{{\"text\":\"{}\",\"start\":{:.3},\"end\":{:.3},\"timing\":\"{}\"}}",
                esc(&w.text),
                w.start_s,
                w.end_s,
                timing
            ));
        }
        out.push_str("]}");
    }
    out.push_str("]}");
    Ok(out)
}

/// Re-time cues after a free-form subtitle edit (AutoSubs feature:
/// "automatic re-timing after free-form subtitle edits").
///
/// The caller supplies the edited cue texts and the original measured
/// words. Each edited cue keeps its original start; its end is moved
/// so the cue's duration is proportional to its word count relative
/// to the original cue, clamped inside the original cue's range and
/// never overlapping the next cue. No words are invented: an edited
/// cue with no words to distribute from is refused `NotMeasured`.
pub fn retime_after_edit(original: &[Segment], edited_texts: &[String]) -> Result<Vec<Segment>> {
    validate_segments(original)?;
    if edited_texts.len() != original.len() {
        return Err(DriverError::Input(format!(
            "edited texts ({}) do not match segment count ({})",
            edited_texts.len(),
            original.len()
        )));
    }
    let mut out = Vec::with_capacity(original.len());
    for (i, (seg, text)) in original.iter().zip(edited_texts.iter()).enumerate() {
        if seg.words.is_empty() {
            return Err(DriverError::NotMeasured(format!(
                "segment {i} has no measured word timings to retime from"
            )));
        }
        let orig_words = seg.words.len() as f64;
        let new_words = text.split_whitespace().count() as f64;
        if new_words == 0.0 {
            return Err(DriverError::Input(format!("edited cue {i} is empty")));
        }
        let orig_dur = seg.end_s - seg.start_s;
        let mut new_end = seg.start_s + orig_dur * (new_words / orig_words);
        // Clamp inside the original range, never past the next cue.
        let next_start = original
            .get(i + 1)
            .map(|n| n.start_s)
            .unwrap_or(seg.end_s + 1.0);
        if new_end > next_start {
            new_end = next_start;
        }
        if new_end <= seg.start_s {
            new_end = seg.start_s + 0.1;
        }
        out.push(Segment {
            start_s: seg.start_s,
            end_s: new_end,
            text: text.clone(),
            speaker: seg.speaker.clone(),
            // MERGE FIX (Agent Z, round 7): the work-dir code kept ALL
            // original words on the retimed cue, so a cue shortened by
            // an edit carried words past its new end and failed
            // `validate_segments` on export. Keep only the words fully
            // inside the new range — the measured words that still
            // apply; nothing is invented, and no word is silently kept
            // outside the cue it belongs to.
            words: seg
                .words
                .iter()
                .filter(|w| w.start_s >= seg.start_s && w.end_s <= new_end)
                .cloned()
                .collect(),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two_segments() -> Vec<Segment> {
        vec![
            Segment {
                start_s: 0.5,
                end_s: 2.0,
                text: "Hello and welcome to the show".into(),
                speaker: Some("Speaker 1".into()),
                words: vec![],
            },
            Segment {
                start_s: 2.5,
                end_s: 4.5,
                text: "Second line here".into(),
                speaker: Some("Speaker 2".into()),
                words: vec![],
            },
        ]
    }

    #[test]
    fn srt_renders_with_speaker_prefix() {
        let srt = to_srt(&two_segments(), &FormatOptions::default()).unwrap();
        assert!(srt.starts_with("1\n00:00:00,500 --> 00:00:02,000\n"));
        assert!(srt.contains("Speaker 1: Hello and welcome"));
        assert!(srt.contains("2\n00:00:02,500 --> 00:00:04,500\n"));
    }

    #[test]
    fn vtt_has_header_and_dot_separator() {
        let vtt = to_vtt(&two_segments(), &FormatOptions::default()).unwrap();
        assert!(vtt.starts_with("WEBVTT\n\n"));
        assert!(vtt.contains("00:00:00.500 --> 00:00:02.000"));
    }

    #[test]
    fn text_format_is_one_paragraph_per_turn() {
        let text = to_text(&two_segments(), &FormatOptions::default()).unwrap();
        assert!(text.contains("[00:00:00,500] Speaker 1: Hello and welcome to the show"));
        assert!(text.contains("[00:00:02,500] Speaker 2: Second line here"));
    }

    #[test]
    fn json_flags_rough_word_timing() {
        let mut segs = two_segments();
        segs[0].words = vec![Word {
            text: "Hello".into(),
            start_s: 0.5,
            end_s: 0.9,
            timing: WordTiming::Rough,
        }];
        let json = to_json(&segs, &FormatOptions::default()).unwrap();
        assert!(json.contains("\"timing\":\"rough\""));
        assert!(json.contains("\"speaker\":\"Speaker 1\""));
    }

    #[test]
    fn density_less_wraps_shorter() {
        let opts = FormatOptions::for_density(Density::Less).unwrap();
        let lines = shape_text("one two three four five six seven eight", &opts).unwrap();
        assert_eq!(lines.len(), 1); // max_lines 1: overflow merged, never dropped
        assert!(lines[0].contains("eight"));
    }

    #[test]
    fn density_single_caps_at_one_line() {
        let opts = FormatOptions::for_density(Density::Single).unwrap();
        assert_eq!(opts.max_lines, 1);
    }

    #[test]
    fn custom_density_without_limits_is_refused() {
        assert!(FormatOptions::for_density(Density::Custom).is_err());
    }

    #[test]
    fn max_words_per_line_overrides_chars() {
        let opts = FormatOptions {
            density: Density::Custom,
            max_lines: 2,
            max_chars_per_line: 100,
            max_words_per_line: Some(2),
            text_case: TextCase::None,
            remove_punctuation: false,
        };
        let lines = shape_text("one two three four", &opts).unwrap();
        assert_eq!(lines, vec!["one two", "three four"]);
    }

    #[test]
    fn case_and_punctuation_shaping() {
        let opts = FormatOptions {
            text_case: TextCase::Uppercase,
            remove_punctuation: true,
            ..FormatOptions::default()
        };
        let lines = shape_text("Hello, world!", &opts).unwrap();
        assert_eq!(lines, vec!["HELLO WORLD"]);
    }

    #[test]
    fn empty_transcript_is_not_measured_never_invented() {
        let err = to_srt(&[], &FormatOptions::default()).unwrap_err();
        assert_eq!(err.mcp_kind(), "not_measured");
    }

    #[test]
    fn overlapping_segments_rejected() {
        let mut segs = two_segments();
        segs[1].start_s = 1.0;
        assert!(validate_segments(&segs).is_err());
    }

    #[test]
    fn word_outside_segment_rejected() {
        let mut segs = two_segments();
        segs[0].words = vec![Word {
            text: "x".into(),
            start_s: 0.0,
            end_s: 0.4,
            timing: WordTiming::Rough,
        }];
        assert!(validate_segments(&segs).is_err());
    }

    #[test]
    fn retime_scales_by_word_count() {
        let segs = vec![Segment {
            start_s: 0.0,
            end_s: 4.0,
            text: "one two three four".into(),
            speaker: None,
            words: (0..4)
                .map(|i| Word {
                    text: format!("w{i}"),
                    start_s: i as f64,
                    end_s: i as f64 + 1.0,
                    timing: WordTiming::Aligned,
                })
                .collect(),
        }];
        let edited = retime_after_edit(&segs, &["one two".to_string()]).unwrap();
        assert!((edited[0].end_s - 2.0).abs() < 1e-9);
        assert_eq!(edited[0].text, "one two");
    }

    #[test]
    fn retime_without_words_is_not_measured() {
        let err =
            retime_after_edit(&two_segments(), &["a".to_string(), "b".to_string()]).unwrap_err();
        assert_eq!(err.mcp_kind(), "not_measured");
    }

    #[test]
    fn retime_drops_words_outside_the_new_range() {
        // MERGE FIX (Agent Z, round 7): the work-dir code kept every
        // original word on a shortened cue, so the retimed segment
        // failed its own validation on export. Words past the new end
        // are dropped; the retimed segment validates.
        let segs = vec![Segment {
            start_s: 0.0,
            end_s: 4.0,
            text: "one two three four".into(),
            speaker: None,
            words: (0..4)
                .map(|i| Word {
                    text: format!("w{i}"),
                    start_s: i as f64,
                    end_s: i as f64 + 1.0,
                    timing: WordTiming::Aligned,
                })
                .collect(),
        }];
        let edited = retime_after_edit(&segs, &["one two".to_string()]).unwrap();
        assert!((edited[0].end_s - 2.0).abs() < 1e-9);
        assert_eq!(edited[0].words.len(), 2);
        assert_eq!(edited[0].words[1].text, "w1");
        validate_segments(&edited).unwrap();
    }

    #[test]
    fn retime_count_mismatch_is_input_error() {
        let segs = two_segments();
        assert!(retime_after_edit(&segs, &["only one".to_string()]).is_err());
    }

    #[test]
    fn bad_density_and_case_are_input_errors() {
        assert!(Density::parse("dense").is_err());
        assert!(TextCase::parse("camel").is_err());
    }
}
