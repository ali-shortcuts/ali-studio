//! Subtitles: Kdenlive's subtitling shape.
//!
//! Kdenlive creates subtitles from AI-supported speech-to-text (Whisper,
//! offline) and lets them be edited on the timeline. Here there is no
//! speech model and no weights are downloaded, so `transcribe()` is
//! always `Unsupported`; subtitle lines come only from a caller-supplied
//! transcript, and every line keeps `timing: "rough"` unless the caller
//! supplies measured word timings.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// One subtitle line on the timeline.
#[derive(Debug, Clone, PartialEq)]
pub struct SubtitleLine {
    pub start_ms: u32,
    pub end_ms: u32,
    pub text: String,
    /// "rough" unless the caller supplied measured word timings.
    pub timing: &'static str,
}

impl SubtitleLine {
    pub fn new(start_ms: u32, end_ms: u32, text: &str, timing_measured: bool) -> Result<Self> {
        if end_ms <= start_ms {
            return Err(DriverError::Input("subtitle line must have a non-empty range".to_string()));
        }
        if text.trim().is_empty() {
            return Err(DriverError::Input("subtitle text must not be empty".to_string()));
        }
        Ok(Self {
            start_ms,
            end_ms,
            text: text.to_string(),
            timing: if timing_measured { "measured" } else { "rough" },
        })
    }
}

/// A subtitle track: ordered, non-overlapping lines.
#[derive(Debug, Clone, Default)]
pub struct SubtitleTrack {
    pub lines: Vec<SubtitleLine>,
}

impl SubtitleTrack {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a line; overlapping lines are refused (Kdenlive keeps one
    /// subtitle visible at a time per track).
    pub fn add(&mut self, line: SubtitleLine) -> Result<()> {
        for existing in &self.lines {
            if line.start_ms < existing.end_ms && line.end_ms > existing.start_ms {
                return Err(DriverError::Input(format!(
                    "subtitle {}..{} overlaps {}..{}",
                    line.start_ms, line.end_ms, existing.start_ms, existing.end_ms
                )));
            }
        }
        self.lines.push(line);
        self.lines.sort_by_key(|l| l.start_ms);
        Ok(())
    }

    /// Render as SRT text (compatible with Ali Studio `tools/caption.rs`).
    pub fn to_srt(&self) -> String {
        let mut out = String::new();
        for (i, line) in self.lines.iter().enumerate() {
            out.push_str(&format!(
                "{}\n{} --> {}\n{}\n\n",
                i + 1,
                srt_time(line.start_ms),
                srt_time(line.end_ms),
                line.text
            ));
        }
        out
    }
}

fn srt_time(ms: u32) -> String {
    let h = ms / 3_600_000;
    let m = (ms % 3_600_000) / 60_000;
    let s = (ms % 60_000) / 1000;
    let rest = ms % 1000;
    format!("{h:02}:{m:02}:{s:02},{rest:03}")
}

/// Speech-to-text. Kdenlive runs Whisper offline; this environment has no
/// Whisper weights, so transcription is refused — never faked.
pub fn transcribe() -> Result<Vec<SubtitleLine>> {
    Err(DriverError::Unsupported(
        "transcribe needs a Whisper model; no weights are downloaded here".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srt_round_trip_shape() {
        let mut track = SubtitleTrack::new();
        track.add(SubtitleLine::new(1000, 2500, "\u{633}\u{644}\u{627}\u{645}", false).unwrap()).unwrap();
        track.add(SubtitleLine::new(3000, 4500, "\u{62e}\u{62f}\u{627}\u{62d}\u{627}\u{641}\u{638}", false).unwrap()).unwrap();
        let srt = track.to_srt();
        assert!(srt.contains("00:00:01,000 --> 00:00:02,500"));
        assert!(srt.contains("\u{633}\u{644}\u{627}\u{645}"));
        assert_eq!(track.lines[0].timing, "rough");
    }

    #[test]
    fn measured_timing_flag() {
        let line = SubtitleLine::new(0, 1000, "hi", true).unwrap();
        assert_eq!(line.timing, "measured");
    }

    #[test]
    fn overlapping_subtitles_refused() {
        let mut track = SubtitleTrack::new();
        track.add(SubtitleLine::new(0, 2000, "a", false).unwrap()).unwrap();
        assert!(track.add(SubtitleLine::new(1500, 3000, "b", false).unwrap()).is_err());
    }

    #[test]
    fn empty_text_and_range_refused() {
        assert!(SubtitleLine::new(0, 0, "a", false).is_err());
        assert!(SubtitleLine::new(0, 1000, "  ", false).is_err());
    }

    #[test]
    fn transcribe_is_unsupported() {
        assert!(matches!(transcribe(), Err(DriverError::Unsupported(_))));
    }
}
