//! A motlab review note, as stored in `selection.json`.
//!
//! In the viewer you mark what to change on the frame itself — a click, a
//! box, a pencil stroke, or a time range — with a note on each. The agent
//! reads the notes from `selection.json` and works through them by number.
//! Notes are numbered, so a fix can be checked against the note it answers.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// What the note marks on the frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum NoteKind {
    /// One click on one point of one frame.
    Point,
    /// A dragged box on one frame.
    Box,
    /// A pencil stroke on one frame.
    Stroke,
    /// A time range across frames.
    Range,
}

/// One numbered review note from `selection.json`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ReviewNote {
    /// 1-based number, in the order the notes were left.
    pub id: u32,
    /// Index of the scene the note is on.
    pub scene_idx: usize,
    /// Time in seconds the note is pinned to.
    pub time_s: f64,
    pub kind: NoteKind,
    /// The note text. Empty text is refused: a note with nothing to fix
    /// is not a note.
    pub text: String,
    /// Whether the agent has addressed this note.
    pub addressed: bool,
}

impl ReviewNote {
    pub fn new(
        id: u32,
        scene_idx: usize,
        time_s: f64,
        kind: NoteKind,
        text: impl Into<String>,
    ) -> Result<Self> {
        let text = text.into();
        if text.trim().is_empty() {
            return Err(DriverError::Input(
                "review note text must not be empty".to_string(),
            ));
        }
        if time_s < 0.0 {
            return Err(DriverError::Input(
                "review note time must be >= 0".to_string(),
            ));
        }
        Ok(Self {
            id,
            scene_idx,
            time_s,
            kind,
            text,
            addressed: false,
        })
    }
}

/// The whole `selection.json`: the notes for one project, in order.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Selection {
    pub notes: Vec<ReviewNote>,
}

impl Selection {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a note. Ids must be unique and sequential from 1.
    pub fn add(&mut self, note: ReviewNote) -> Result<()> {
        if note.id as usize != self.notes.len() + 1 {
            return Err(DriverError::Input(format!(
                "note id {} is not the next sequential id {}",
                note.id,
                self.notes.len() + 1
            )));
        }
        self.notes.push(note);
        Ok(())
    }

    pub fn unaddressed(&self) -> Vec<&ReviewNote> {
        self.notes.iter().filter(|n| !n.addressed).collect()
    }

    pub fn all_addressed(&self) -> bool {
        !self.notes.is_empty() && self.notes.iter().all(|n| n.addressed)
    }
}

/// The review gate: a project is delivered only when every note is
/// addressed, with at most 3 revision rounds (same bar as the other
/// Rust-form workflows in Ali Studio).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewGate {
    pub max_rounds: u32,
    pub rounds_used: u32,
}

impl ReviewGate {
    pub fn new() -> Self {
        Self {
            max_rounds: 3,
            rounds_used: 0,
        }
    }

    /// One revision round spent. A 4th round is refused.
    pub fn spend_round(&mut self) -> Result<()> {
        if self.rounds_used >= self.max_rounds {
            return Err(DriverError::Input(format!(
                "review rounds exhausted: {} of {} used",
                self.rounds_used, self.max_rounds
            )));
        }
        self.rounds_used += 1;
        Ok(())
    }

    pub fn passed(&self, selection: &Selection) -> bool {
        selection.all_addressed()
    }
}

impl Default for ReviewGate {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_are_sequential_and_numbered() {
        let mut sel = Selection::new();
        assert!(sel
            .add(ReviewNote::new(1, 0, 1.2, NoteKind::Box, "logo too small").unwrap())
            .is_ok());
        assert!(sel
            .add(ReviewNote::new(3, 0, 2.0, NoteKind::Point, "skip").unwrap())
            .is_err());
        assert!(sel
            .add(ReviewNote::new(2, 1, 0.5, NoteKind::Range, "cut this pause").unwrap())
            .is_ok());
        assert_eq!(sel.unaddressed().len(), 2);
        assert!(!sel.all_addressed());
    }

    #[test]
    fn empty_note_text_refused() {
        assert!(ReviewNote::new(1, 0, 0.0, NoteKind::Point, "   ").is_err());
    }

    #[test]
    fn gate_allows_three_rounds_then_refuses() {
        let mut gate = ReviewGate::new();
        assert!(gate.spend_round().is_ok());
        assert!(gate.spend_round().is_ok());
        assert!(gate.spend_round().is_ok());
        assert!(gate.spend_round().is_err());
    }

    #[test]
    fn gate_passes_only_when_all_notes_addressed() {
        let mut sel = Selection::new();
        sel.add(ReviewNote::new(1, 0, 1.0, NoteKind::Point, "fix").unwrap())
            .unwrap();
        let gate = ReviewGate::new();
        assert!(!gate.passed(&sel));
        sel.notes[0].addressed = true;
        assert!(gate.passed(&sel));
    }
}
