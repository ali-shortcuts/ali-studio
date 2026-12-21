//! Word-cut shape: `explainroo cut` re-expressed in Rust.
//!
//! Edit your own recording by its words: write one sentence a line with
//! the time of each word, delete words and long pauses, apply, and get a
//! new video with a short crossfade at every join so the cuts don't click.
//! Maps onto Ali Studio's `cut` + `concat` + `verify` tools.

use super::{ExplainrooError, Result, WordTiming};

/// One kept interval of the recording, in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct KeptInterval {
    pub start_ms: u64,
    pub end_ms: u64,
}

impl KeptInterval {
    pub fn duration_ms(&self) -> u64 {
        self.end_ms.saturating_sub(self.start_ms)
    }
}

/// A word-cut plan: which intervals survive, and the crossfade at joins.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct WordCut {
    /// Crossfade at every join, in ms (explainroo uses a short one).
    pub crossfade_ms: u64,
    pub kept: Vec<KeptInterval>,
}

impl WordCut {
    pub fn crossfade_ms() -> u64 {
        150
    }

    /// Build the kept intervals from word timings.
    ///
    /// * `deleted_words` — words the user deleted from the cut file.
    /// * `pause_cut_ms` — pauses longer than this are cut out.
    /// * `pad_before_ms` / `pad_after_ms` — padding kept around each word.
    pub fn from_words(
        words: &[WordTiming],
        deleted_words: &[usize],
        pause_cut_ms: u64,
        pad_before_ms: u64,
        pad_after_ms: u64,
    ) -> Result<Self> {
        if words.is_empty() {
            return Err(ExplainrooError::Input("no words to cut from".to_string()));
        }
        let mut kept: Vec<KeptInterval> = Vec::new();
        for (i, word) in words.iter().enumerate() {
            if deleted_words.contains(&i) {
                continue;
            }
            let start = word.start_ms.saturating_sub(pad_before_ms);
            let end = word.end_ms + pad_after_ms;
            // Cut the long pause before this word: start the interval
            // after the pause instead of at the previous word's end.
            if let Some(last) = kept.last_mut() {
                let gap = start.saturating_sub(last.end_ms);
                if gap >= pause_cut_ms {
                    // Gap stays out: start a fresh interval.
                    kept.push(KeptInterval {
                        start_ms: start,
                        end_ms: end,
                    });
                    continue;
                }
                // Short gap: merge into the running interval.
                last.end_ms = last.end_ms.max(end);
            } else {
                kept.push(KeptInterval {
                    start_ms: start,
                    end_ms: end,
                });
            }
        }
        if kept.is_empty() {
            return Err(ExplainrooError::Input(
                "word cut kept nothing: every word was deleted".to_string(),
            ));
        }
        Ok(Self {
            crossfade_ms: Self::crossfade_ms(),
            kept,
        })
    }

    pub fn total_kept_ms(&self) -> u64 {
        self.kept.iter().map(|k| k.duration_ms()).sum()
    }

    pub fn interval_count(&self) -> usize {
        self.kept.len()
    }
}

#[cfg(test)]
mod tests {
    use super::super::WordTiming;
    use super::*;

    fn words() -> Vec<WordTiming> {
        vec![
            WordTiming::new("Hello", 0, 400, "word").unwrap(),
            WordTiming::new("world", 500, 900, "word").unwrap(),
            WordTiming::new("this", 3000, 3300, "word").unwrap(),
            WordTiming::new("is", 3400, 3600, "word").unwrap(),
        ]
    }

    #[test]
    fn long_pause_splits_intervals() {
        let cut = WordCut::from_words(&words(), &[], 1500, 0, 0).unwrap();
        assert_eq!(cut.interval_count(), 2);
        // [0,900] merged (Hello + world, 100 ms gap kept) + [3000,3600] = 1500
        assert_eq!(cut.total_kept_ms(), 900 + 600);
        assert_eq!(cut.crossfade_ms, 150);
    }

    #[test]
    fn deleted_word_removed() {
        let cut = WordCut::from_words(&words(), &[1], 1500, 0, 0).unwrap();
        // Hello 400 + [3000,3600] 600 = 1000
        assert_eq!(cut.total_kept_ms(), 1000);
    }

    #[test]
    fn deleting_everything_refused() {
        let err = WordCut::from_words(&words(), &[0, 1, 2, 3], 1500, 0, 0).unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn empty_words_refused() {
        assert!(WordCut::from_words(&[], &[], 1500, 0, 0).is_err());
    }

    #[test]
    fn padding_kept() {
        let cut = WordCut::from_words(&words(), &[], 1500, 100, 100).unwrap();
        assert_eq!(cut.kept[0].start_ms, 0);
        assert_eq!(cut.kept[0].end_ms, 1000);
    }
}
