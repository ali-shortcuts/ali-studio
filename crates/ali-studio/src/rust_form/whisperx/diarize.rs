//! Speaker diarization, in WhisperX's shape.
//!
//! Upstream (README, read only): diarization uses pyannote-audio's
//! `speaker-diarization-community-1` model, licensed CC-BY-4.0 by
//! pyannoteAI. Enabling it requires a Hugging Face read token
//! (`--hf_token`) AND accepting that model's user agreement. No token
//! was requested here and none is stored anywhere in this form.
//!
//! WhisperX assigns speakers with `assign_word_speakers`: each word gets
//! the speaker whose diarization segment overlaps it most. Overlapping
//! speech is a known weakness upstream ("not handled particularly well"),
//! so this form flags a word overlapped by two speakers as ambiguous
//! rather than guessing.

use super::Segment;
use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// One diarization segment: a speaker speaking over [start_ms, end_ms).
/// Supplied by the caller from a real diarization pass; never invented.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DiarSegment {
    pub start_ms: u64,
    pub end_ms: u64,
    pub speaker: String,
}

impl DiarSegment {
    pub fn new(start_ms: u64, end_ms: u64, speaker: &str) -> Result<Self> {
        if end_ms <= start_ms || speaker.is_empty() {
            return Err(DriverError::Input(
                "diarization segment needs a non-empty range and speaker label".to_string(),
            ));
        }
        Ok(DiarSegment { start_ms, end_ms, speaker: speaker.to_string() })
    }

    fn overlap_ms(&self, start_ms: u64, end_ms: u64) -> u64 {
        let s = self.start_ms.max(start_ms);
        let e = self.end_ms.min(end_ms);
        if e > s { e - s } else { 0 }
    }
}

/// The diarization gate: token + agreement. Both must be present; the
/// token itself is never stored in this form — the caller holds it and
/// only passes `token_present: true` after supplying it to the real
/// pipeline elsewhere.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DiarizationGate {
    pub token_present: bool,
    pub agreement_accepted: bool,
}

impl DiarizationGate {
    /// Diarization is allowed only with a token AND the accepted
    /// agreement (pyannote speaker-diarization-community-1, CC-BY-4.0).
    pub fn check(&self) -> Result<()> {
        if !self.token_present || !self.agreement_accepted {
            return Err(DriverError::Unsupported(
                "diarization needs a Hugging Face token and the accepted pyannote agreement (no token is stored here)".to_string(),
            ));
        }
        Ok(())
    }
}

/// Assign a speaker to every timed word in the segments, from
/// caller-supplied diarization segments. Rules:
/// - Words without timing cannot be assigned (no overlap to measure) —
///   they keep `speaker: None`.
/// - The speaker with the largest overlap wins; a tie (two speakers
///   overlapping the same word equally, i.e. overlapping speech) leaves
///   the word unassigned — upstream diarization is "far from perfect"
///   and overlapping speech is not handled well, so we do not guess.
/// - Diarization segments must be sorted and non-overlapping per
///   speaker is NOT required (turns can interleave), but two segments
///   for the SAME speaker may not overlap.
pub fn assign_word_speakers(segments: &[Segment], diar: &[DiarSegment], gate: &DiarizationGate) -> Result<Vec<Segment>> {
    gate.check()?;
    for (i, d) in diar.iter().enumerate() {
        for other in diar.iter().skip(i + 1) {
            if other.speaker == d.speaker && other.start_ms < d.end_ms && d.start_ms < other.end_ms {
                return Err(DriverError::Input(format!(
                    "two diarization segments for speaker {:?} overlap",
                    d.speaker
                )));
            }
        }
    }
    let mut out = Vec::with_capacity(segments.len());
    for seg in segments {
        let mut seg = seg.clone();
        for word in seg.words.iter_mut() {
            let (Some(s), Some(e)) = (word.start_ms, word.end_ms) else { continue };
            let mut best: Option<(&DiarSegment, u64)> = None;
            let mut tie = false;
            for d in diar {
                let ov = d.overlap_ms(s, e);
                if ov == 0 {
                    continue;
                }
                match best {
                    None => best = Some((d, ov)),
                    Some((_, best_ov)) if ov > best_ov => {
                        best = Some((d, ov));
                        tie = false;
                    }
                    Some((_, best_ov)) if ov == best_ov => tie = true,
                    _ => {}
                }
            }
            if !tie {
                if let Some((d, _)) = best {
                    word.speaker = Some(d.speaker.clone());
                }
            }
        }
        out.push(seg);
    }
    Ok(out)
}

/// List the distinct speakers in diarization order of first appearance.
pub fn speakers(diar: &[DiarSegment]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for d in diar {
        if !out.contains(&d.speaker) {
            out.push(d.speaker.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::Word;

    fn gate() -> DiarizationGate {
        DiarizationGate { token_present: true, agreement_accepted: true }
    }

    #[test]
    fn gate_refuses_without_token_or_agreement() {
        assert_eq!(DiarizationGate { token_present: false, agreement_accepted: true }.check().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(DiarizationGate { token_present: true, agreement_accepted: false }.check().unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn assigns_speaker_by_largest_overlap() {
        let seg = Segment {
            start_ms: 0,
            end_ms: 3000,
            text: "hello world".into(),
            words: vec![Word::timed("hello", 100, 900), Word::timed("world", 1000, 1800)],
            language: "en".into(),
        };
        let diar = vec![
            DiarSegment::new(0, 1200, "SPEAKER_00").unwrap(),
            DiarSegment::new(1200, 3000, "SPEAKER_01").unwrap(),
        ];
        let out = assign_word_speakers(&[seg], &diar, &gate()).unwrap();
        assert_eq!(out[0].words[0].speaker.as_deref(), Some("SPEAKER_00"));
        assert_eq!(out[0].words[1].speaker.as_deref(), Some("SPEAKER_01"));
    }

    #[test]
    fn overlapping_speech_tie_leaves_word_unassigned() {
        let seg = Segment {
            start_ms: 0,
            end_ms: 2000,
            text: "hello".into(),
            words: vec![Word::timed("hello", 500, 1500)],
            language: "en".into(),
        };
        let diar = vec![
            DiarSegment::new(0, 1000, "SPEAKER_00").unwrap(),
            DiarSegment::new(1000, 2000, "SPEAKER_01").unwrap(),
        ];
        let out = assign_word_speakers(&[seg], &diar, &gate()).unwrap();
        assert!(out[0].words[0].speaker.is_none(), "equal overlap must not be guessed");
    }

    #[test]
    fn untimed_words_get_no_speaker() {
        let seg = Segment::new(0, 2000, "hello world", "en").unwrap();
        let diar = vec![DiarSegment::new(0, 2000, "SPEAKER_00").unwrap()];
        let out = assign_word_speakers(&[seg], &diar, &gate()).unwrap();
        assert!(out[0].words.is_empty());
    }

    #[test]
    fn speakers_lists_in_first_appearance_order() {
        let diar = vec![
            DiarSegment::new(0, 1000, "SPEAKER_01").unwrap(),
            DiarSegment::new(1000, 2000, "SPEAKER_00").unwrap(),
            DiarSegment::new(2000, 3000, "SPEAKER_01").unwrap(),
        ];
        assert_eq!(speakers(&diar), vec!["SPEAKER_01", "SPEAKER_00"]);
    }
}
