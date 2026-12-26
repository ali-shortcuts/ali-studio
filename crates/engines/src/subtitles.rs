//! Native subtitle parsing/conversion (wave 15): SRT and WebVTT.
//!
//! Parsing, validation, time-shifting, plain-text extraction and
//! SRT <-> WebVTT conversion are pure text work and are native
//! Rust. Burning captions into video frames stays engine-driven
//! (FFmpeg libass); ASS styling is preserved as text lines inside
//! a cue, not interpreted here.

use crate::{EResult, EngineError};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cue {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

fn err(m: impl Into<String>) -> EngineError {
    EngineError::input(format!("subtitles: {}", m.into()))
}

/// Parse "HH:MM:SS,mmm" (SRT) or "[HH:]MM:SS.mmm" (WebVTT).
pub fn parse_timestamp(s: &str) -> EResult<u64> {
    let s = s.trim();
    let (hms, frac) = s
        .rsplit_once([',', '.'])
        .ok_or_else(|| err(format!("timestamp lacks milliseconds: {s}")))?;
    if frac.len() != 3 || !frac.chars().all(|c| c.is_ascii_digit()) {
        return Err(err(format!("bad millisecond part: {s}")));
    }
    let parts: Vec<&str> = hms.split(':').collect();
    let (h, m, sec) = match parts.as_slice() {
        [h, m, sec] => (*h, *m, *sec),
        [m, sec] => ("0", *m, *sec),
        _ => return Err(err(format!("bad timestamp: {s}"))),
    };
    let parse = |v: &str| -> EResult<u64> {
        // Digits only: u64::from_str would also accept a leading '+'.
        if v.is_empty() || !v.bytes().all(|b| b.is_ascii_digit()) {
            return Err(err(format!("bad timestamp number in {s}")));
        }
        v.parse::<u64>().map_err(|_| err(format!("bad timestamp number in {s}")))
    };
    let (h, m, sec) = (parse(h)?, parse(m)?, parse(sec)?);
    if m >= 60 || sec >= 60 {
        return Err(err(format!("minutes/seconds out of range: {s}")));
    }
    // Checked: an absurd hour count must be an error, not an
    // overflow panic (debug) or a wrapped small timestamp (release).
    let frac_ms = parse(frac)?;
    h.checked_mul(60)
        .and_then(|v| v.checked_add(m))
        .and_then(|v| v.checked_mul(60))
        .and_then(|v| v.checked_add(sec))
        .and_then(|v| v.checked_mul(1000))
        .and_then(|v| v.checked_add(frac_ms))
        .ok_or_else(|| err(format!("timestamp out of range: {s}")))
}

pub fn format_timestamp(ms: u64, vtt: bool) -> String {
    let (h, rem) = (ms / 3_600_000, ms % 3_600_000);
    let (m, rem) = (rem / 60_000, rem % 60_000);
    let (s, milli) = (rem / 1000, rem % 1000);
    let sep = if vtt { '.' } else { ',' };
    format!("{h:02}:{m:02}:{s:02}{sep}{milli:03}")
}

fn parse_cues(text: &str, vtt: bool) -> EResult<Vec<Cue>> {
    // A BOM is common in both SRT and WebVTT files; strip it once.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let all_lines: Vec<&str> = normalized.lines().collect();
    let mut start_at = 0usize;
    if vtt {
        // The signature is exactly "WEBVTT", optionally followed by
        // a space/tab and header text -- "WEBVTTXYZ" is not a header.
        let first = all_lines.first().copied().unwrap_or("");
        let signature_ok = first == "WEBVTT"
            || first.starts_with("WEBVTT ")
            || first.starts_with("WEBVTT\t");
        if !signature_ok {
            return Err(err("WebVTT input must start with WEBVTT header"));
        }
        start_at = 1;
        // Header metadata (Kind:/Language:/...) runs until the first
        // blank line. Only consume it when a blank line really ends
        // the header block, so a cue straight after the signature
        // (no blank line) is still parsed as a cue.
        let mut probe = start_at;
        while probe < all_lines.len() && !all_lines[probe].trim().is_empty() {
            probe += 1;
        }
        if probe > start_at
            && probe < all_lines.len()
            && !all_lines[start_at..probe].iter().any(|l| l.contains("-->"))
        {
            start_at = probe;
        }
    }
    let lines = all_lines[start_at..].iter().copied();
    let mut cues = Vec::new();
    let mut block: Vec<&str> = Vec::new();
    let flush = |block: &mut Vec<&str>, cues: &mut Vec<Cue>| -> EResult<()> {
        if block.is_empty() {
            return Ok(());
        }
        let joined = block.join("\n");
        block.clear();
        if vtt {
            // Metadata blocks: the keyword must be the whole first
            // line or be followed by space/tab, so a cue identifier
            // like "NOTEBOOK" or "STYLE-guide" stays a cue.
            let first = joined.lines().next().unwrap_or("");
            let is_metadata = ["NOTE", "STYLE", "REGION"].iter().any(|kw| {
                first == *kw
                    || first.starts_with(&format!("{kw} "))
                    || first.starts_with(&format!("{kw}\t"))
            });
            if is_metadata {
                return Ok(());
            }
        }
        let mut blines = joined.lines();
        let mut timing = None;
        let mut text_lines: Vec<&str> = Vec::new();
        let mut identifier_lines = 0usize;
        for line in blines.by_ref() {
            if line.contains("-->") {
                timing = Some(line.to_string());
                text_lines.extend(blines.by_ref());
                break;
            }
            // SRT numeric index / WebVTT cue identifier: at most one
            // leading non-timing line; more is a malformed block,
            // not silently dropped garbage.
            identifier_lines += 1;
            if identifier_lines > 1 {
                return Err(err(format!(
                    "cue block has more than one line before its timing line: {joined:?}"
                )));
            }
        }
        let timing = timing.ok_or_else(|| err(format!("cue block lacks timing line: {joined:?}")))?;
        let (start_s, rest) = timing
            .split_once("-->")
            .ok_or_else(|| err("bad timing line"))?;
        // WebVTT cue settings after the end time are ignored on
        // parse (and therefore not round-tripped; stated limit).
        let end_s = rest.split_whitespace().next().unwrap_or("");
        let start_ms = parse_timestamp(start_s)?;
        let end_ms = parse_timestamp(end_s)?;
        if end_ms <= start_ms {
            return Err(err(format!(
                "cue ends at or before it starts ({start_ms}..{end_ms} ms)"
            )));
        }
        let text = text_lines.join("\n").trim().to_string();
        if text.is_empty() {
            return Err(err("cue has no text"));
        }
        cues.push(Cue { start_ms, end_ms, text });
        Ok(())
    };
    for line in lines {
        if line.trim().is_empty() {
            flush(&mut block, &mut cues)?;
        } else {
            block.push(line);
        }
    }
    flush(&mut block, &mut cues)?;
    if cues.is_empty() {
        return Err(err("no cues found"));
    }
    Ok(cues)
}

pub fn parse_srt(text: &str) -> EResult<Vec<Cue>> {
    parse_cues(text, false)
}

pub fn parse_vtt(text: &str) -> EResult<Vec<Cue>> {
    parse_cues(text, true)
}

pub fn to_srt(cues: &[Cue]) -> String {
    let mut out = String::new();
    for (i, cue) in cues.iter().enumerate() {
        out.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            i + 1,
            format_timestamp(cue.start_ms, false),
            format_timestamp(cue.end_ms, false),
            cue.text
        ));
    }
    out
}

pub fn to_vtt(cues: &[Cue]) -> String {
    let mut out = String::from("WEBVTT\n\n");
    for cue in cues {
        out.push_str(&format!(
            "{} --> {}\n{}\n\n",
            format_timestamp(cue.start_ms, true),
            format_timestamp(cue.end_ms, true),
            cue.text
        ));
    }
    out
}

/// Shift every cue by `delta_ms` (negative allowed, clamped at 0;
/// cues shifted entirely before 0 are dropped and counted).
pub fn shift(cues: &[Cue], delta_ms: i64) -> (Vec<Cue>, usize) {
    let mut out = Vec::new();
    let mut dropped = 0;
    for cue in cues {
        // i128: cue times near u64::MAX and extreme deltas must not
        // wrap (as i64 cast) or overflow-panic.
        let mut start = cue.start_ms as i128 + delta_ms as i128;
        let mut end = cue.end_ms as i128 + delta_ms as i128;
        if end <= 0 {
            dropped += 1;
            continue;
        }
        if end > u64::MAX as i128 {
            // Anchor at the representable end, preserving duration.
            start -= end - u64::MAX as i128;
            end = u64::MAX as i128;
        }
        out.push(Cue {
            start_ms: start.max(0) as u64,
            end_ms: end as u64,
            text: cue.text.clone(),
        });
    }
    (out, dropped)
}

/// Non-fatal quality problems, in cue order. Empty means clean.
pub fn validate(cues: &[Cue]) -> Vec<String> {
    let mut problems = Vec::new();
    for (i, cue) in cues.iter().enumerate() {
        if cue.end_ms <= cue.start_ms {
            problems.push(format!("cue {}: end not after start", i + 1));
        }
        if cue.text.trim().is_empty() {
            problems.push(format!("cue {}: empty text", i + 1));
        }
        if i > 0 {
            let prev = &cues[i - 1];
            if cue.start_ms < prev.start_ms {
                problems.push(format!("cue {}: starts before previous cue", i + 1));
            } else if cue.start_ms < prev.end_ms {
                problems.push(format!("cue {}: overlaps previous cue", i + 1));
            }
        }
        let chars = cue.text.chars().count() as f64;
        let seconds = (cue.end_ms.saturating_sub(cue.start_ms)) as f64 / 1000.0;
        if seconds > 0.0 && chars / seconds > 25.0 {
            problems.push(format!(
                "cue {}: {:.0} chars/sec is hard to read (>25)",
                i + 1,
                chars / seconds
            ));
        }
    }
    problems
}

/// Plain transcript: cue text only, one cue per paragraph.
pub fn to_plain_text(cues: &[Cue]) -> String {
    cues.iter()
        .map(|c| c.text.replace('\n', " "))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRT: &str = "1\n00:00:01,000 --> 00:00:03,500\nHello world\nsecond line\n\n\
                       2\n00:01:00,250 --> 00:01:02,000\nNext cue\n";

    #[test]
    fn srt_vtt_round_trip_and_shift() {
        let cues = parse_srt(SRT).unwrap();
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[0].start_ms, 1000);
        assert_eq!(cues[1].start_ms, 60_250);
        assert_eq!(parse_srt(&to_srt(&cues)).unwrap(), cues);
        assert_eq!(parse_vtt(&to_vtt(&cues)).unwrap(), cues);
        let (shifted, dropped) = shift(&cues, -2000);
        assert_eq!(dropped, 0);
        assert_eq!(shifted[0].start_ms, 0);
        let (_, dropped) = shift(&cues, -70_000);
        assert_eq!(dropped, 2);
        assert!(validate(&cues).is_empty());
        assert_eq!(to_plain_text(&cues), "Hello world second line\nNext cue");
    }

    #[test]
    fn vtt_notes_settings_and_errors() {
        let vtt = "WEBVTT\n\nNOTE a comment\n\ncue-1\n00:01.000 --> 00:03.000 align:center\nHi\n";
        let cues = parse_vtt(vtt).unwrap();
        assert_eq!(cues[0].start_ms, 1000);
        assert!(parse_vtt("no header").is_err());
        assert!(parse_srt("1\n00:00:02,000 --> 00:00:01,000\nBackwards\n").is_err());
        assert!(parse_timestamp("00:00:61,000").is_err());
        let overlapping = vec![
            Cue { start_ms: 0, end_ms: 5000, text: "a".into() },
            Cue { start_ms: 4000, end_ms: 6000, text: "b".into() },
        ];
        assert!(validate(&overlapping)[0].contains("overlaps"));
    }
}
