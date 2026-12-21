//! Conversational refinement — the FireRed-OpenStoryline shape.
//!
//! The original lets the user cut, swap, or resequence clips and
//! fine-tune visual details (color, font, stroke, position) purely by
//! natural-language prompts, with immediate results. Here the intent is
//! a typed `RefineOp`: only exact, known command shapes are accepted,
//! one at a time, each undoable and logged. An unknown or ambiguous
//! command is an `Input` error — it is never guessed, because a guessed
//! edit would silently change the user's video.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// One refinement operation, applied to a clip list.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RefineOp {
    /// Cut clip `clip` to [from_ms, to_ms) of its own timeline.
    CutClip {
        clip: usize,
        from_ms: u64,
        to_ms: u64,
    },
    /// Swap the positions of two clips.
    SwapClips { a: usize, b: usize },
    /// Move clip `clip` to position `to`.
    MoveClip { clip: usize, to: usize },
    /// Resequence the clips into exactly this order (a permutation).
    Resequence { order: Vec<usize> },
    /// Set the caption text of a clip.
    SetCaption { clip: usize, text: String },
    /// Set a text style (font/size/colour) of a clip.
    SetTextStyle {
        clip: usize,
        font: String,
        size_px: u32,
    },
}

/// Parse a natural-language refinement command into a typed op.
/// Only these exact shapes are accepted:
/// - "cut clip N from A to B"
/// - "swap clip A and clip B"
/// - "move clip N to M"
/// - "resequence 2 0 1"
/// - "caption clip N: <text>"
/// - "style clip N font <name> size <px>"
/// Anything else is `Input`, never guessed.
pub fn parse_intent(text: &str) -> Result<RefineOp> {
    let t = text.trim();
    let parts: Vec<&str> = t.split_whitespace().collect();
    let bad = || DriverError::Input(format!("unrecognised refinement command: {text:?}"));

    match parts.first().copied() {
        Some("cut") => {
            // cut clip N from A to B
            if parts.len() == 7 && parts[1] == "clip" && parts[3] == "from" && parts[5] == "to" {
                let clip = parts[2].parse().map_err(|_| bad())?;
                let from: u64 = parts[4].parse().map_err(|_| bad())?;
                let to: u64 = parts[6].parse().map_err(|_| bad())?;
                if to <= from {
                    return Err(DriverError::Input("cut end must be after cut start".into()));
                }
                Ok(RefineOp::CutClip {
                    clip,
                    from_ms: from,
                    to_ms: to,
                })
            } else {
                Err(bad())
            }
        }
        Some("swap") => {
            // swap clip A and clip B
            if parts.len() == 6 && parts[1] == "clip" && parts[3] == "and" && parts[4] == "clip" {
                let a: usize = parts[2].parse().map_err(|_| bad())?;
                let b: usize = parts[5].parse().map_err(|_| bad())?;
                Ok(RefineOp::SwapClips { a, b })
            } else {
                Err(bad())
            }
        }
        Some("move") => {
            // move clip N to M
            if parts.len() == 5 && parts[1] == "clip" && parts[3] == "to" {
                let clip: usize = parts[2].parse().map_err(|_| bad())?;
                let to: usize = parts[4].parse().map_err(|_| bad())?;
                Ok(RefineOp::MoveClip { clip, to })
            } else {
                Err(bad())
            }
        }
        Some("resequence") => {
            let mut order = Vec::new();
            for p in &parts[1..] {
                order.push(p.parse::<usize>().map_err(|_| bad())?);
            }
            if order.is_empty() {
                return Err(bad());
            }
            Ok(RefineOp::Resequence { order })
        }
        Some("caption") => {
            // caption clip N: <text>
            if parts.len() >= 4 && parts[1] == "clip" && parts[2].ends_with(':') {
                let clip: usize = parts[2].trim_end_matches(':').parse().map_err(|_| bad())?;
                let text = parts[3..].join(" ");
                if text.trim().is_empty() {
                    return Err(bad());
                }
                Ok(RefineOp::SetCaption { clip, text })
            } else {
                Err(bad())
            }
        }
        Some("style") => {
            // style clip N font <name> size <px>
            if parts.len() == 7 && parts[1] == "clip" && parts[3] == "font" && parts[5] == "size" {
                let clip: usize = parts[2].parse().map_err(|_| bad())?;
                let size_px: u32 = parts[6].parse().map_err(|_| bad())?;
                Ok(RefineOp::SetTextStyle {
                    clip,
                    font: parts[4].to_string(),
                    size_px,
                })
            } else {
                Err(bad())
            }
        }
        _ => Err(bad()),
    }
}

/// The clip list being refined, with an undoable op log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefineSession {
    /// Clip durations in ms, in current order.
    pub clips_ms: Vec<u64>,
    /// Captions per clip index.
    pub captions: Vec<Option<String>>,
    /// Applied ops, in order (each entry is undoable).
    pub log: Vec<RefineOp>,
    /// Snapshots of clips_ms before each op, for undo.
    snapshots: Vec<Vec<u64>>,
}

impl RefineSession {
    pub fn new(clips_ms: Vec<u64>) -> Result<Self> {
        if clips_ms.is_empty() {
            return Err(DriverError::Input("need at least one clip".into()));
        }
        let n = clips_ms.len();
        Ok(Self {
            clips_ms,
            captions: vec![None; n],
            log: Vec::new(),
            snapshots: Vec::new(),
        })
    }

    fn check_clip(&self, clip: usize) -> Result<()> {
        if clip >= self.clips_ms.len() {
            return Err(DriverError::Input(format!(
                "clip {clip} does not exist ({} clips)",
                self.clips_ms.len()
            )));
        }
        Ok(())
    }

    /// Apply one op. Out-of-range indices and non-permutation
    /// resequences are refused, never partially applied.
    pub fn apply(&mut self, op: RefineOp) -> Result<()> {
        match &op {
            RefineOp::CutClip {
                clip,
                from_ms,
                to_ms,
            } => {
                self.check_clip(*clip)?;
                if *to_ms > self.clips_ms[*clip] {
                    return Err(DriverError::Input(format!(
                        "cut ends at {to_ms}ms but clip {clip} is only {}ms",
                        self.clips_ms[*clip]
                    )));
                }
                self.snapshots.push(self.clips_ms.clone());
                self.clips_ms[*clip] = to_ms - from_ms;
            }
            RefineOp::SwapClips { a, b } => {
                self.check_clip(*a)?;
                self.check_clip(*b)?;
                self.snapshots.push(self.clips_ms.clone());
                self.clips_ms.swap(*a, *b);
            }
            RefineOp::MoveClip { clip, to } => {
                self.check_clip(*clip)?;
                if *to >= self.clips_ms.len() {
                    return Err(DriverError::Input(format!(
                        "move target {to} is past the last clip"
                    )));
                }
                self.snapshots.push(self.clips_ms.clone());
                let v = self.clips_ms.remove(*clip);
                self.clips_ms.insert(*to, v);
            }
            RefineOp::Resequence { order } => {
                if order.len() != self.clips_ms.len() {
                    return Err(DriverError::Input(
                        "resequence must list every clip exactly once".into(),
                    ));
                }
                let mut seen = order.clone();
                seen.sort_unstable();
                if seen != (0..self.clips_ms.len()).collect::<Vec<_>>() {
                    return Err(DriverError::Input(
                        "resequence must be a permutation of the clips".into(),
                    ));
                }
                self.snapshots.push(self.clips_ms.clone());
                self.clips_ms = order.iter().map(|&i| self.clips_ms[i]).collect();
            }
            RefineOp::SetCaption { clip, text } => {
                self.check_clip(*clip)?;
                self.snapshots.push(self.clips_ms.clone());
                self.captions[*clip] = Some(text.clone());
            }
            RefineOp::SetTextStyle { clip, .. } => {
                self.check_clip(*clip)?;
                self.snapshots.push(self.clips_ms.clone());
                // Style is recorded in the log; rendering it is the
                // overlay tool's job.
            }
        }
        self.log.push(op);
        Ok(())
    }

    /// Undo the last op. Nothing to undo is an error, not a silent no-op.
    pub fn undo(&mut self) -> Result<RefineOp> {
        let op = self
            .log
            .pop()
            .ok_or_else(|| DriverError::Input("nothing to undo".into()))?;
        let snap = self.snapshots.pop().unwrap_or_default();
        if !snap.is_empty() {
            self.clips_ms = snap;
        }
        Ok(op)
    }

    pub fn total_ms(&self) -> u64 {
        self.clips_ms.iter().sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_cut_swap_move() {
        assert_eq!(
            parse_intent("cut clip 1 from 500 to 2500").unwrap(),
            RefineOp::CutClip {
                clip: 1,
                from_ms: 500,
                to_ms: 2500
            }
        );
        assert_eq!(
            parse_intent("swap clip 0 and clip 2").unwrap(),
            RefineOp::SwapClips { a: 0, b: 2 }
        );
        assert_eq!(
            parse_intent("move clip 0 to 2").unwrap(),
            RefineOp::MoveClip { clip: 0, to: 2 }
        );
    }

    #[test]
    fn parse_caption_and_style() {
        assert_eq!(
            parse_intent("caption clip 0: hello world").unwrap(),
            RefineOp::SetCaption {
                clip: 0,
                text: "hello world".into()
            }
        );
        assert_eq!(
            parse_intent("style clip 1 font Inter size 48").unwrap(),
            RefineOp::SetTextStyle {
                clip: 1,
                font: "Inter".into(),
                size_px: 48
            }
        );
    }

    #[test]
    fn unknown_intent_is_never_guessed() {
        assert!(parse_intent("make it prettier").is_err());
        assert!(parse_intent("cut clip 1").is_err());
        assert!(parse_intent("").is_err());
    }

    #[test]
    fn apply_and_undo_round_trip() {
        let mut s = RefineSession::new(vec![5_000, 3_000, 2_000]).unwrap();
        s.apply(RefineOp::SwapClips { a: 0, b: 2 }).unwrap();
        assert_eq!(s.clips_ms, vec![2_000, 3_000, 5_000]);
        s.apply(RefineOp::CutClip {
            clip: 0,
            from_ms: 0,
            to_ms: 1_000,
        })
        .unwrap();
        assert_eq!(s.total_ms(), 9_000);
        s.undo().unwrap();
        assert_eq!(s.clips_ms, vec![2_000, 3_000, 5_000]);
        s.undo().unwrap();
        assert_eq!(s.clips_ms, vec![5_000, 3_000, 2_000]);
        assert!(s.undo().is_err());
    }

    #[test]
    fn bad_resequence_is_refused() {
        let mut s = RefineSession::new(vec![1_000, 2_000]).unwrap();
        assert!(s.apply(RefineOp::Resequence { order: vec![0, 0] }).is_err());
        assert!(s.apply(RefineOp::Resequence { order: vec![0] }).is_err());
        s.apply(RefineOp::Resequence { order: vec![1, 0] }).unwrap();
        assert_eq!(s.clips_ms, vec![2_000, 1_000]);
    }

    #[test]
    fn cut_past_clip_end_is_refused() {
        let mut s = RefineSession::new(vec![1_000]).unwrap();
        assert!(s
            .apply(RefineOp::CutClip {
                clip: 0,
                from_ms: 0,
                to_ms: 2_000
            })
            .is_err());
    }
}
