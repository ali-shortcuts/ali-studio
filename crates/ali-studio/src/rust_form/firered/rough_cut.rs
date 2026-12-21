//! ASR-based rough cut for speech videos — the FireRed-OpenStoryline
//! skill shape.
//!
//! The original removes filler words, disfluencies and repeated
//! sentences from speech videos, with timestamp-aligned segmentation.
//! Here the transcript is caller-supplied (transcribe is `Unsupported`
//! in Ali Studio: no Whisper/WhisperX weights). The cut itself is
//! deterministic: kept intervals are the source minus filler words,
//! repeated words, and pauses longer than the threshold.

use crate::driver_common::DriverError;
use crate::rust_form::{Result, TimeRangeMs, Word};

/// Result of a rough cut: what stays, what was removed, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoughCut {
    pub kept: Vec<TimeRangeMs>,
    pub removed_fillers: Vec<Word>,
    pub removed_repeats: Vec<Word>,
    pub removed_pauses: Vec<TimeRangeMs>,
}

impl RoughCut {
    pub fn kept_ms(&self) -> u64 {
        self.kept.iter().map(|r| r.duration_ms()).sum()
    }
}

/// Cut fillers, repeats and long pauses out of a caller-supplied
/// transcript. `words` must be sorted by start time; an empty word list
/// is `NotMeasured` (there is no transcript to cut from, and none is
/// invented).
pub fn rough_cut(words: &[Word], source_duration_ms: u64, max_pause_ms: u64) -> Result<RoughCut> {
    if words.is_empty() {
        return Err(DriverError::NotMeasured(
            "rough cut needs a transcript: transcribe is unsupported, no words supplied".into(),
        ));
    }
    if source_duration_ms == 0 {
        return Err(DriverError::Input("source duration must be > 0".into()));
    }

    let mut removed_fillers = Vec::new();
    let mut removed_repeats = Vec::new();
    let mut removed_pauses = Vec::new();

    // Kept words are the ones that are neither filler nor repeat.
    let kept_words: Vec<&Word> = words
        .iter()
        .filter(|w| {
            if w.is_filler {
                removed_fillers.push((*w).clone());
                false
            } else if w.is_repeat {
                removed_repeats.push((*w).clone());
                false
            } else {
                true
            }
        })
        .collect();

    // One pass: extend the open interval while gaps stay short; a gap
    // longer than the threshold closes it and is recorded as removed.
    let mut kept: Vec<TimeRangeMs> = Vec::new();
    let mut open: Option<TimeRangeMs> = None;
    for w in &kept_words {
        match open {
            None => open = Some(TimeRangeMs::new(w.start_ms, w.end_ms).unwrap()),
            Some(cur) => {
                if w.start_ms > cur.end_ms && w.start_ms - cur.end_ms > max_pause_ms {
                    removed_pauses.push(TimeRangeMs::new(cur.end_ms, w.start_ms).unwrap());
                    kept.push(cur);
                    open = Some(TimeRangeMs::new(w.start_ms, w.end_ms).unwrap());
                } else {
                    open = Some(TimeRangeMs::new(cur.start_ms, cur.end_ms.max(w.end_ms)).unwrap());
                }
            }
        }
    }
    if let Some(cur) = open {
        kept.push(cur);
    }

    Ok(RoughCut {
        kept,
        removed_fillers,
        removed_repeats,
        removed_pauses,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str, start: u64, end: u64) -> Word {
        Word::new(start, end, text).unwrap()
    }

    #[test]
    fn empty_transcript_is_not_measured() {
        let err = rough_cut(&[], 10_000, 1_000).unwrap_err();
        assert_eq!(err.mcp_kind(), "not_measured");
    }

    #[test]
    fn filler_and_repeat_words_are_removed() {
        let mut um = word("um", 500, 800);
        um.is_filler = true;
        let mut again = word("again", 3_000, 3_400);
        again.is_repeat = true;
        let words = vec![
            um,
            word("hello", 1_000, 1_500),
            again,
            word("world", 4_000, 4_500),
        ];
        let cut = rough_cut(&words, 10_000, 1_000).unwrap();
        assert_eq!(cut.removed_fillers.len(), 1);
        assert_eq!(cut.removed_repeats.len(), 1);
        assert_eq!(cut.kept.len(), 2);
        assert_eq!(cut.kept_ms(), 1_000);
    }

    #[test]
    fn long_pause_is_removed_and_kept_intervals_split() {
        let words = vec![word("one", 0, 500), word("two", 5_000, 5_500)];
        let cut = rough_cut(&words, 10_000, 1_000).unwrap();
        assert_eq!(cut.removed_pauses.len(), 1);
        assert_eq!(cut.kept.len(), 2);
        assert_eq!(cut.kept_ms(), 1_000);
    }

    #[test]
    fn short_pause_stays_in_one_interval() {
        let words = vec![word("one", 0, 500), word("two", 900, 1_400)];
        let cut = rough_cut(&words, 10_000, 1_000).unwrap();
        assert!(cut.removed_pauses.is_empty());
        assert_eq!(cut.kept.len(), 1);
        assert_eq!(cut.kept_ms(), 1_400);
    }
}
