//! Editing DNA: a measured style spec of a video, and a reference-vs-edit
//! comparison. Metrics are computed ONLY from caller-supplied measurements
//! (shots, caption spans, words, loudness); with no data the result is
//! `NotMeasured`, never guessed.
//!
//! Eyes' DNA metrics (README example): cuts per minute, median shot,
//! shots under 1 s, cuts in the first 3 s, words per caption, captions in
//! ALL CAPS, words per minute, loudness in LUFS. On-screen text splits into
//! captions vs other overlays by the documented rule: a span whose words
//! overlap the spoken words by >= 60% and has <= 10 tokens is a caption.

use super::index::{Shot, TextSpan};
use crate::driver_common::DriverError;
use crate::rust_form::{Result, Word};

/// Measured editing style of one video.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EditingDna {
    pub cuts_per_minute: f64,
    pub median_shot_ms: f64,
    pub shots_under_1s_pct: f64,
    pub cuts_first_3s: usize,
    pub words_per_caption: f64,
    pub caps_pct: f64,
    pub words_per_minute: f64,
    pub loudness_lufs: f64,
}

/// Compute DNA from measurements. `duration_ms` is the video length.
/// `caption_spans` are the spans already classified as captions.
pub fn compute_dna(
    shots: &[Shot],
    caption_spans: &[TextSpan],
    words: &[Word],
    duration_ms: u64,
    loudness_lufs: f64,
) -> Result<EditingDna> {
    if shots.is_empty() || duration_ms == 0 {
        return Err(DriverError::NotMeasured("DNA needs at least one shot and a non-zero duration".to_string()));
    }
    let duration_min = duration_ms as f64 / 60_000.0;
    let cuts = shots.len().saturating_sub(1) as f64;
    let mut lens: Vec<u64> = shots.iter().map(|s| s.len_ms()).collect();
    lens.sort_unstable();
    let median_shot_ms = lens[lens.len() / 2] as f64;
    let under_1s = lens.iter().filter(|&&l| l < 1000).count() as f64;
    let cuts_first_3s = shots
        .iter()
        .filter(|s| s.start_ms > 0 && s.start_ms < 3000)
        .count();
    let (words_in_captions, caps_words) = caption_stats(caption_spans);
    let words_per_caption = if caption_spans.is_empty() {
        0.0
    } else {
        words_in_captions as f64 / caption_spans.len() as f64
    };
    let caps_pct = if words_in_captions == 0 {
        0.0
    } else {
        caps_words as f64 / words_in_captions as f64 * 100.0
    };
    Ok(EditingDna {
        cuts_per_minute: cuts / duration_min,
        median_shot_ms,
        shots_under_1s_pct: under_1s / lens.len() as f64 * 100.0,
        cuts_first_3s,
        words_per_caption,
        caps_pct,
        words_per_minute: words.len() as f64 / duration_min,
        loudness_lufs,
    })
}

fn caption_stats(spans: &[TextSpan]) -> (usize, usize) {
    let mut total = 0usize;
    let mut caps = 0usize;
    for span in spans {
        for token in span.text.split_whitespace() {
            total += 1;
            let letters: String = token.chars().filter(|c| c.is_alphabetic()).collect();
            if !letters.is_empty() && letters.chars().all(|c| c.is_uppercase()) {
                caps += 1;
            }
        }
    }
    (total, caps)
}

/// Split on-screen text into captions and other overlays, by the documented
/// rule: words overlap the spoken words by >= 60% AND <= 10 tokens.
/// `spoken_words` are the words said in the overlapping time window.
pub fn split_captions(
    spans: &[TextSpan],
    spoken: &[Word],
) -> (Vec<TextSpan>, Vec<TextSpan>) {
    let mut captions = Vec::new();
    let mut overlays = Vec::new();
    for span in spans {
        let tokens: Vec<&str> = span.text.split_whitespace().collect();
        if tokens.is_empty() {
            continue;
        }
        let spoken_set: Vec<String> = spoken
            .iter()
            .filter(|w| w.end_ms >= span.range.start_ms.saturating_sub(1000)
                && w.start_ms <= span.range.end_ms + 1000)
            .map(|w| w.text.to_lowercase())
            .collect();
        let overlap = tokens
            .iter()
            .filter(|t| spoken_set.iter().any(|s| s == &t.to_lowercase()))
            .count() as f64
            / tokens.len() as f64;
        if overlap >= 0.6 && tokens.len() <= 10 {
            captions.push(span.clone());
        } else {
            overlays.push(span.clone());
        }
    }
    (captions, overlays)
}

/// Per-metric verdict when comparing an edit against a reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Verdict {
    Match,
    Close,
    Off,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MetricVerdict {
    pub name: String,
    pub reference: f64,
    pub candidate: f64,
    pub verdict: Verdict,
}

fn verdict_rel(reference: f64, candidate: f64, close_tol: f64, off_tol: f64) -> Verdict {
    if reference == 0.0 {
        return if candidate == 0.0 { Verdict::Match } else { Verdict::Off };
    }
    let rel = (candidate - reference).abs() / reference.abs();
    if rel <= close_tol {
        Verdict::Match
    } else if rel <= off_tol {
        Verdict::Close
    } else {
        Verdict::Off
    }
}

fn verdict_abs(reference: f64, candidate: f64, close_tol: f64, off_tol: f64) -> Verdict {
    let diff = (candidate - reference).abs();
    if diff <= close_tol {
        Verdict::Match
    } else if diff <= off_tol {
        Verdict::Close
    } else {
        Verdict::Off
    }
}

/// Compare a candidate edit against a reference DNA, metric by metric.
pub fn compare(reference: &EditingDna, candidate: &EditingDna) -> Vec<MetricVerdict> {
    vec![
        MetricVerdict {
            name: "cuts_per_minute".to_string(),
            reference: reference.cuts_per_minute,
            candidate: candidate.cuts_per_minute,
            verdict: verdict_rel(reference.cuts_per_minute, candidate.cuts_per_minute, 0.15, 0.30),
        },
        MetricVerdict {
            name: "median_shot_ms".to_string(),
            reference: reference.median_shot_ms,
            candidate: candidate.median_shot_ms,
            verdict: verdict_rel(reference.median_shot_ms, candidate.median_shot_ms, 0.25, 0.50),
        },
        MetricVerdict {
            name: "shots_under_1s_pct".to_string(),
            reference: reference.shots_under_1s_pct,
            candidate: candidate.shots_under_1s_pct,
            verdict: verdict_abs(reference.shots_under_1s_pct, candidate.shots_under_1s_pct, 10.0, 20.0),
        },
        MetricVerdict {
            name: "words_per_caption".to_string(),
            reference: reference.words_per_caption,
            candidate: candidate.words_per_caption,
            verdict: verdict_abs(reference.words_per_caption, candidate.words_per_caption, 1.0, 2.0),
        },
        MetricVerdict {
            name: "caps_pct".to_string(),
            reference: reference.caps_pct,
            candidate: candidate.caps_pct,
            verdict: verdict_abs(reference.caps_pct, candidate.caps_pct, 10.0, 20.0),
        },
        MetricVerdict {
            name: "words_per_minute".to_string(),
            reference: reference.words_per_minute,
            candidate: candidate.words_per_minute,
            verdict: verdict_rel(reference.words_per_minute, candidate.words_per_minute, 0.10, 0.20),
        },
        MetricVerdict {
            name: "loudness_lufs".to_string(),
            reference: reference.loudness_lufs,
            candidate: candidate.loudness_lufs,
            verdict: verdict_abs(reference.loudness_lufs, candidate.loudness_lufs, 1.0, 2.0),
        },
    ]
}

/// A style note from viewing the sheets. Keys are the documented set:
/// hook, layout, typography, transitions, motion, b-roll, grade, sound.
pub const NOTE_KEYS: [&str; 8] = [
    "hook", "layout", "typography", "transitions", "motion", "b-roll", "grade", "sound",
];

#[derive(Debug, Clone, PartialEq)]
pub struct Note {
    pub key: String,
    pub text: String,
}

impl Note {
    pub fn new(key: impl Into<String>, text: impl Into<String>) -> Result<Self> {
        let key = key.into();
        if !NOTE_KEYS.contains(&key.as_str()) {
            return Err(DriverError::Input(format!(
                "unknown note key '{key}'; use one of: {}",
                NOTE_KEYS.join(", ")
            )));
        }
        Ok(Note { key, text: text.into() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust_form::TimeRangeMs;

    fn shots() -> Vec<Shot> {
        // 60 s video, 73 cuts -> 74 shots of ~810 ms (README example shape).
        (0..74)
            .map(|i| Shot { index: i, start_ms: i as u64 * 810, end_ms: (i as u64 + 1) * 810 })
            .collect()
    }

    #[test]
    fn dna_from_readme_example_shape() {
        let captions = vec![TextSpan {
            text: "HELLO WORLD THIS IS".into(),
            range: TimeRangeMs::new(0, 2000).unwrap(),
            centre: (0.5, 0.9),
        }];
        let words: Vec<Word> = (0..146)
            .map(|i| Word::new(i * 400, i * 400 + 300, "w").unwrap())
            .collect();
        let dna = compute_dna(&shots(), &captions, &words, 60_000, -16.6).unwrap();
        assert!((dna.cuts_per_minute - 73.0).abs() < 0.01);
        assert_eq!(dna.median_shot_ms, 810.0);
        assert!((dna.shots_under_1s_pct - 100.0).abs() < 0.01);
        assert_eq!(dna.words_per_caption, 4.0);
        assert!((dna.caps_pct - 100.0).abs() < 0.01);
        assert!((dna.words_per_minute - 146.0).abs() < 0.01);
        assert_eq!(dna.loudness_lufs, -16.6);
    }

    #[test]
    fn dna_empty_shots_not_measured() {
        let err = compute_dna(&[], &[], &[], 60_000, -16.0).unwrap_err();
        assert_eq!(err.mcp_kind(), "not_measured");
    }

    #[test]
    fn split_captions_rule() {
        let spoken = vec![
            Word::new(1000, 1500, "install").unwrap(),
            Word::new(1500, 1700, "the").unwrap(),
            Word::new(1700, 2000, "tool").unwrap(),
        ];
        let spans = vec![
            TextSpan { text: "install the tool".into(), range: TimeRangeMs::new(1000, 2500).unwrap(), centre: (0.5, 0.9) },
            TextSpan { text: "SALE 50% OFF TODAY ONLY".into(), range: TimeRangeMs::new(1000, 2500).unwrap(), centre: (0.5, 0.2) },
        ];
        let (captions, overlays) = split_captions(&spans, &spoken);
        assert_eq!(captions.len(), 1);
        assert_eq!(overlays.len(), 1);
    }

    #[test]
    fn compare_match_close_off() {
        let r = EditingDna {
            cuts_per_minute: 73.1, median_shot_ms: 570.0, shots_under_1s_pct: 77.0,
            cuts_first_3s: 3, words_per_caption: 5.0, caps_pct: 93.0,
            words_per_minute: 146.0, loudness_lufs: -16.6,
        };
        let mut c = r.clone();
        c.cuts_per_minute = 73.1;
        c.loudness_lufs = -14.0; // 2.6 LUFS off -> Off
        c.words_per_minute = 165.0; // ~13% off -> Close
        let verdicts = compare(&r, &c);
        let by_name = |n: &str| verdicts.iter().find(|v| v.name == n).unwrap().verdict;
        assert_eq!(by_name("cuts_per_minute"), Verdict::Match);
        assert_eq!(by_name("loudness_lufs"), Verdict::Off);
        assert_eq!(by_name("words_per_minute"), Verdict::Close);
    }

    #[test]
    fn note_key_validation() {
        assert!(Note::new("hook", "3-second hook").is_ok());
        assert!(Note::new("colour", "blue").is_err());
    }
}
