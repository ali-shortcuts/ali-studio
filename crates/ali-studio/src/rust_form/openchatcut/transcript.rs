//! Word-level transcript editing: cut by words, compress pauses,
//! and build linked captions. `Transcript::transcribe()` is
//! `Unsupported` — there is no speech engine or model weight here,
//! so a transcript is always caller-supplied, never invented.

use super::ChatWord as Word;
use crate::driver_common::DriverError;
use crate::rust_form::{Result, TimeRangeMs};

/// One caption line, linked to the words it covers.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Caption {
    pub range: TimeRangeMs,
    pub text: String,
}

/// A word-level transcript. Words must be sorted and non-overlapping.
#[derive(Debug, Clone)]
pub struct Transcript {
    pub words: Vec<Word>,
}

impl Transcript {
    pub fn new(words: Vec<Word>) -> Result<Self> {
        for pair in words.windows(2) {
            if pair[1].start_ms < pair[0].end_ms {
                return Err(DriverError::Input(
                    "transcript words must be sorted and non-overlapping".to_string(),
                ));
            }
        }
        Ok(Self { words })
    }

    /// There is no speech engine here. Callers supply the transcript.
    pub fn transcribe() -> Result<Self> {
        Err(DriverError::Unsupported(
            "transcribe: no Whisper/WhisperX engine or model weights in this VM".to_string(),
        ))
    }

    pub fn duration_ms(&self) -> u64 {
        self.words.last().map(|w| w.end_ms).unwrap_or(0)
    }

    /// Keep only the words fully inside one of the kept ranges.
    /// Words crossing a boundary are dropped, never half-kept.
    pub fn cut_words(&self, keep: &[TimeRangeMs]) -> Transcript {
        let words = self
            .words
            .iter()
            .filter(|w| {
                keep.iter()
                    .any(|r| w.start_ms >= r.start_ms && w.end_ms <= r.end_ms)
            })
            .cloned()
            .collect();
        Transcript { words }
    }

    /// Drop filler words (um / like / restarts marked as fillers).
    pub fn cut_fillers(&self) -> Transcript {
        Transcript {
            words: self
                .words
                .iter()
                .filter(|w| !w.is_filler)
                .cloned()
                .collect(),
        }
    }

    /// Compress pauses: return the kept intervals, where any gap
    /// between words longer than `max_pause_ms` is cut out.
    pub fn compress_pauses(&self, max_pause_ms: u64) -> Vec<TimeRangeMs> {
        let mut kept: Vec<TimeRangeMs> = Vec::new();
        let mut start: Option<u64> = None;
        let mut prev_end: Option<u64> = None;
        for w in &self.words {
            match (start, prev_end) {
                (None, _) => {
                    start = Some(w.start_ms);
                }
                (Some(_), Some(prev)) if w.start_ms - prev > max_pause_ms => {
                    kept.push(
                        TimeRangeMs::new(start.unwrap(), prev).expect("kept interval is non-empty"),
                    );
                    start = Some(w.start_ms);
                }
                _ => {}
            }
            prev_end = Some(w.end_ms);
        }
        if let (Some(s), Some(e)) = (start, prev_end) {
            kept.push(TimeRangeMs::new(s, e).expect("kept interval is non-empty"));
        }
        kept
    }

    /// Chunk words into caption lines of at most `max_words` words.
    /// A line never crosses a speaker change.
    pub fn captions(&self, max_words: usize) -> Result<Vec<Caption>> {
        if max_words == 0 {
            return Err(DriverError::Input(
                "max_words must be at least 1".to_string(),
            ));
        }
        let mut out: Vec<Caption> = Vec::new();
        let mut chunk: Vec<&Word> = Vec::new();
        let flush = |chunk: &mut Vec<&Word>, out: &mut Vec<Caption>| {
            if chunk.is_empty() {
                return;
            }
            let first = chunk.first().unwrap();
            let last = chunk.last().unwrap();
            out.push(Caption {
                range: TimeRangeMs::new(first.start_ms, last.end_ms)
                    .expect("caption range is non-empty"),
                text: chunk
                    .iter()
                    .map(|w| w.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" "),
            });
            chunk.clear();
        };
        for w in &self.words {
            if !chunk.is_empty()
                && (chunk.len() >= max_words || chunk.last().unwrap().speaker != w.speaker)
            {
                flush(&mut chunk, &mut out);
            }
            chunk.push(w);
        }
        flush(&mut chunk, &mut out);
        Ok(out)
    }

    pub fn speakers(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for w in &self.words {
            if let Some(s) = &w.speaker {
                if !out.contains(s) {
                    out.push(s.clone());
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(text: &str, s: u64, e: u64) -> Word {
        Word::new(text, s, e, Some("A".into()), false).unwrap()
    }

    fn sample() -> Transcript {
        Transcript::new(vec![
            w("hello", 0, 400),
            w("um", 500, 700),
            Word::new("world", 2000, 2400, Some("A".into()), false).unwrap(),
            Word::new("again", 2600, 3000, Some("B".into()), false).unwrap(),
        ])
        .unwrap()
    }

    #[test]
    fn transcribe_is_unsupported_never_faked() {
        assert_eq!(
            Transcript::transcribe().unwrap_err().mcp_kind(),
            "unsupported"
        );
    }

    #[test]
    fn overlapping_words_rejected() {
        let bad = vec![w("a", 0, 500), w("b", 400, 900)];
        assert_eq!(Transcript::new(bad).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn cut_words_keeps_only_fully_inside_words() {
        let t = sample();
        let kept = t.cut_words(&[TimeRangeMs::new(0, 1000).unwrap()]);
        assert_eq!(kept.words.len(), 2); // hello + um
        let kept2 = t.cut_words(&[TimeRangeMs::new(1900, 3100).unwrap()]);
        assert_eq!(kept2.words.len(), 2); // world + again
    }

    #[test]
    fn cut_fillers_removes_marked_words() {
        let mut words = sample().words;
        words[1] = Word::new("um", 500, 700, Some("A".into()), true).unwrap();
        let t = Transcript::new(words).unwrap();
        assert_eq!(t.cut_fillers().words.len(), 3);
    }

    #[test]
    fn pause_compression_cuts_long_gaps() {
        let t = sample();
        let kept = t.compress_pauses(500);
        // gap 700..2000 (1300 ms) is cut; gap 2400..2600 (200 ms) kept.
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0], TimeRangeMs::new(0, 700).unwrap());
        assert_eq!(kept[1], TimeRangeMs::new(2000, 3000).unwrap());
    }

    #[test]
    fn captions_chunk_and_split_on_speaker() {
        let t = sample();
        let caps = t.captions(10).unwrap();
        assert_eq!(caps.len(), 2); // speaker A, then speaker B
        assert_eq!(caps[0].text, "hello um world");
        assert_eq!(caps[1].text, "again");
        let caps2 = t.captions(2).unwrap();
        assert_eq!(caps2.len(), 3);
        assert_eq!(t.captions(0).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn speakers_listed_once() {
        assert_eq!(sample().speakers(), vec!["A".to_string(), "B".to_string()]);
    }
}
