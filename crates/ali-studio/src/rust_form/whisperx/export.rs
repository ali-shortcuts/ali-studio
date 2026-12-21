//! Export of a word-timed transcript: SRT, VTT, and JSON.
//!
//! WhisperX's CLI supports `--highlight_words True` to visualise word
//! timings in the .srt file. That highlighting is only meaningful when
//! words actually have timings; with `--no_align` (segment-level only)
//! the output is plain segment cues and every cue is `timing: "rough"`.
//! This form never fabricates per-word timings for export.

use super::Segment;
use crate::driver_common::DriverError;
use crate::rust_form::Result;

fn fmt_srt_time(ms: u64) -> String {
    format!("{:02}:{:02}:{:02},{:03}", ms / 3_600_000, (ms / 60_000) % 60, (ms / 1_000) % 60, ms % 1_000)
}

fn fmt_vtt_time(ms: u64) -> String {
    format!("{:02}:{:02}:{:02}.{:03}", ms / 3_600_000, (ms / 60_000) % 60, (ms / 1_000) % 60, ms % 1_000)
}

/// Render segments as SRT. With `highlight_words` and word timings
/// present, each word is wrapped in `<font color>`-free plain markers
/// `[start-end]` — the timing is data, not styling; a real player maps
/// it. Without word timings, plain segment cues are emitted.
pub fn to_srt(segments: &[Segment], highlight_words: bool) -> String {
    let mut out = String::new();
    for (i, seg) in segments.iter().enumerate() {
        out.push_str(&format!("{}\n{} --> {}\n", i + 1, fmt_srt_time(seg.start_ms), fmt_srt_time(seg.end_ms)));
        if highlight_words && seg.timing() == "word" {
            let words: Vec<String> = seg
                .words
                .iter()
                .map(|w| match (w.start_ms, w.end_ms) {
                    (Some(s), Some(e)) => format!("{}[{}-{}]", w.text, s, e),
                    _ => w.text.clone(),
                })
                .collect();
            out.push_str(&words.join(" "));
        } else {
            out.push_str(&seg.text);
        }
        if let Some(sp) = seg.words.iter().find_map(|w| w.speaker.clone()) {
            out.push_str(&format!(" ({})", sp));
        }
        out.push_str("\n\n");
    }
    out
}

/// Render segments as WebVTT.
pub fn to_vtt(segments: &[Segment]) -> String {
    let mut out = String::from("WEBVTT\n\n");
    for seg in segments {
        out.push_str(&format!("{} --> {}\n{}\n\n", fmt_vtt_time(seg.start_ms), fmt_vtt_time(seg.end_ms), seg.text));
    }
    out
}

/// Render segments as JSON (one object per segment, with per-word
/// timings only when measured). `timing` is always stated explicitly.
pub fn to_json(segments: &[Segment]) -> String {
    let mut out = String::from("{\"segments\": [");
    for (i, seg) in segments.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&format!(
            "{{\"start_ms\": {}, \"end_ms\": {}, \"language\": \"{}\", \"timing\": \"{}\", \"text\": \"{}\"",
            seg.start_ms, seg.end_ms, seg.language, seg.timing(), seg.text.replace('"', "\\\"")
        ));
        out.push_str(", \"words\": [");
        for (j, w) in seg.words.iter().enumerate() {
            if j > 0 {
                out.push(',');
            }
            match (w.start_ms, w.end_ms) {
                (Some(s), Some(e)) => out.push_str(&format!(
                    "{{\"text\": \"{}\", \"start_ms\": {}, \"end_ms\": {}}}",
                    w.text.replace('"', "\\\""),
                    s,
                    e
                )),
                _ => out.push_str(&format!("{{\"text\": \"{}\", \"start_ms\": null, \"end_ms\": null}}", w.text.replace('"', "\\\""))),
            }
        }
        out.push_str("]}");
    }
    out.push_str("]}");
    out
}

/// Validate that a transcript is safe to hand to Ali Studio's caption
/// path: every segment must have non-empty text and in-range timing.
/// Returns the number of segments validated.
pub fn validate_for_captions(segments: &[Segment]) -> Result<usize> {
    for seg in segments {
        if seg.text.trim().is_empty() || seg.end_ms <= seg.start_ms {
            return Err(DriverError::Input(
                "segment has empty text or an empty time range".to_string(),
            ));
        }
    }
    Ok(segments.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::Word;

    fn aligned_seg() -> Segment {
        Segment {
            start_ms: 0,
            end_ms: 2000,
            text: "hello world".into(),
            words: vec![Word::timed("hello", 100, 900), Word::timed("world", 1000, 1800)],
            language: "en".into(),
        }
    }

    #[test]
    fn srt_renders_cues_with_word_timings() {
        let srt = to_srt(&[aligned_seg()], true);
        assert!(srt.starts_with("1\n00:00:00,000 --> 00:00:02,000\n"));
        assert!(srt.contains("hello[100-900]"));
        assert!(srt.contains("world[1000-1800]"));
    }

    #[test]
    fn srt_without_highlight_is_plain_text() {
        let srt = to_srt(&[aligned_seg()], false);
        assert!(srt.contains("hello world"));
        assert!(!srt.contains("[100-900]"));
    }

    #[test]
    fn vtt_has_header_and_cues() {
        let vtt = to_vtt(&[aligned_seg()]);
        assert!(vtt.starts_with("WEBVTT\n\n"));
        assert!(vtt.contains("00:00:00.000 --> 00:00:02.000"));
    }

    #[test]
    fn json_states_timing_explicitly() {
        let json = to_json(&[aligned_seg()]);
        assert!(json.contains("\"timing\": \"word\""));
        assert!(json.contains("\"start_ms\": 100"));
        let rough = Segment::new(0, 2000, "hello world", "en").unwrap();
        assert!(to_json(&[rough]).contains("\"timing\": \"rough\""));
    }

    #[test]
    fn validate_rejects_empty_text() {
        let bad = Segment::new(0, 2000, "   ", "en").unwrap();
        assert_eq!(validate_for_captions(&[bad]).unwrap_err().mcp_kind(), "input");
    }
}
