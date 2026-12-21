//! Conversational edit session: the OpenChatCut loop in Rust shape.
//!
//! Describe the goal -> agent reads the project -> proposes verifiable
//! edits on an isolated draft -> review -> apply / reject / discard.
//! Changes reach the live timeline only through `apply()`, and a whole
//! applied session commits as ONE undo step. Generation, export, and
//! project deletion are side-effect tools: they stay unavailable inside
//! a session, because a rejected proposal could not roll them back.

use crate::driver_common::DriverError;
use crate::rust_form::{Result, TimeRangeMs};

/// Transition kinds the timeline knows. Anything else is refused with
/// `Input` — never silently mapped to a "close enough" transition.
pub const KNOWN_TRANSITIONS: &[&str] = &["cross_dissolve", "wipe", "fade_black", "glitch"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ApprovalMode {
    /// A human reviews the draft inside the project before anything lands.
    Manual,
    /// Review applies the complete draft immediately.
    Auto,
}

/// One undoable edit operation, proposed on the draft.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum EditOp {
    AddClip {
        track: usize,
        source: String,
        range: TimeRangeMs,
    },
    TrimClip {
        clip_id: usize,
        range: TimeRangeMs,
    },
    SplitClip {
        clip_id: usize,
        at_ms: u64,
    },
    MoveClip {
        clip_id: usize,
        to_track: usize,
        to_ms: u64,
    },
    AddTransition {
        clip_id: usize,
        kind: String,
    },
    AddCaption {
        range: TimeRangeMs,
        text: String,
    },
    AddAudio {
        track: usize,
        source: String,
        range: TimeRangeMs,
    },
    SetMarker {
        at_ms: u64,
        label: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum SessionState {
    Idle,
    SessionBegun,
    DraftBuilt,
    Reviewed,
    Applied,
    Rejected,
    Discarded,
}

/// One conversational edit session over an isolated draft.
#[derive(Debug)]
pub struct EditSession {
    pub id: String,
    pub approval: ApprovalMode,
    pub state: SessionState,
    /// Ops proposed so far; the live timeline is untouched while these
    /// sit here.
    pub draft: Vec<EditOp>,
    /// Each applied session is one undo step.
    pub undo_stack: Vec<Vec<EditOp>>,
}

impl EditSession {
    pub fn begin(id: impl Into<String>, approval: ApprovalMode) -> Self {
        Self {
            id: id.into(),
            approval,
            state: SessionState::SessionBegun,
            draft: Vec::new(),
            undo_stack: Vec::new(),
        }
    }

    fn require_open(&self) -> Result<()> {
        match self.state {
            SessionState::SessionBegun | SessionState::DraftBuilt => Ok(()),
            _ => Err(DriverError::Input(format!(
                "session {} is {:?}: no more proposals accepted",
                self.id, self.state
            ))),
        }
    }

    /// Validate one op. A transition kind that is not known is refused
    /// here, before it can reach the draft.
    fn validate(op: &EditOp) -> Result<()> {
        if let EditOp::AddTransition { kind, .. } = op {
            if !KNOWN_TRANSITIONS.contains(&kind.as_str()) {
                return Err(DriverError::Input(format!(
                    "unknown transition kind {kind:?}; known: {KNOWN_TRANSITIONS:?}"
                )));
            }
        }
        if let EditOp::AddCaption { text, .. } = op {
            if text.trim().is_empty() {
                return Err(DriverError::Input(
                    "caption text must not be empty".to_string(),
                ));
            }
        }
        Ok(())
    }

    /// Propose one edit on the draft. The live timeline does not change.
    pub fn propose(&mut self, op: EditOp) -> Result<()> {
        self.require_open()?;
        Self::validate(&op)?;
        self.draft.push(op);
        self.state = SessionState::DraftBuilt;
        Ok(())
    }

    /// Review the draft. A manual session must pass through here before
    /// anything can be applied; an empty draft has nothing to review.
    pub fn review(&mut self) -> Result<&[EditOp]> {
        if self.state != SessionState::DraftBuilt {
            return Err(DriverError::Input(format!(
                "session {} is {:?}: nothing to review",
                self.id, self.state
            )));
        }
        if self.draft.is_empty() {
            return Err(DriverError::Input(
                "draft is empty: nothing to review".to_string(),
            ));
        }
        self.state = SessionState::Reviewed;
        Ok(&self.draft)
    }

    /// Apply the draft. Manual sessions apply only from `Reviewed`;
    /// auto sessions may apply straight from the draft. The whole
    /// session lands as one undo step.
    pub fn apply(&mut self) -> Result<()> {
        match (self.approval, self.state) {
            (ApprovalMode::Manual, SessionState::Reviewed) => {}
            (ApprovalMode::Auto, SessionState::DraftBuilt)
            | (ApprovalMode::Auto, SessionState::Reviewed) => {}
            _ => {
                return Err(DriverError::Input(format!(
                    "session {} ({:?}) in state {:?} cannot be applied; \
                     manual sessions need review first",
                    self.id, self.approval, self.state
                )))
            }
        }
        let applied = std::mem::take(&mut self.draft);
        self.undo_stack.push(applied);
        self.state = SessionState::Applied;
        Ok(())
    }

    /// Reject the draft after review. The live timeline is untouched.
    pub fn reject(&mut self) -> Result<()> {
        if self.state != SessionState::Reviewed {
            return Err(DriverError::Input(format!(
                "session {} is {:?}: only a reviewed draft can be rejected",
                self.id, self.state
            )));
        }
        self.draft.clear();
        self.state = SessionState::Rejected;
        Ok(())
    }

    /// Discard the session before review. A stale auto session returns
    /// an error instead of falling back to manual approval — the caller
    /// must discard it explicitly and start a new one.
    pub fn discard(&mut self) -> Result<()> {
        match self.state {
            SessionState::SessionBegun | SessionState::DraftBuilt | SessionState::Reviewed => {
                self.draft.clear();
                self.state = SessionState::Discarded;
                Ok(())
            }
            _ => Err(DriverError::Input(format!(
                "session {} is {:?}: cannot be discarded",
                self.id, self.state
            ))),
        }
    }

    /// Undo the last applied session (one undo step = one whole session).
    pub fn undo_last_apply(&mut self) -> Result<Vec<EditOp>> {
        match self.undo_stack.pop() {
            Some(batch) => {
                self.state = SessionState::SessionBegun;
                Ok(batch)
            }
            None => Err(DriverError::Input(
                "nothing applied yet: undo stack empty".to_string(),
            )),
        }
    }

    /// AI generation (image / video / speech / music / SFX) is a
    /// side-effect tool: unavailable inside an edit session.
    pub fn generate(&self, _kind: &str) -> Result<()> {
        Err(DriverError::Unsupported(
            "generation is a side-effect tool and is unavailable inside an edit session"
                .to_string(),
        ))
    }

    /// Export is a side-effect tool: unavailable inside an edit session.
    pub fn export(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "export is a side-effect tool and is unavailable inside an edit session".to_string(),
        ))
    }

    /// Project deletion is a side-effect tool: unavailable inside a session.
    pub fn delete_project(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "project deletion is a side-effect tool and is unavailable inside an edit session"
                .to_string(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(a: u64, b: u64) -> TimeRangeMs {
        TimeRangeMs::new(a, b).unwrap()
    }

    #[test]
    fn manual_session_full_loop() {
        let mut s = EditSession::begin("s1", ApprovalMode::Manual);
        s.propose(EditOp::AddClip {
            track: 0,
            source: "a.mp4".into(),
            range: range(0, 5000),
        })
        .unwrap();
        s.propose(EditOp::AddTransition {
            clip_id: 0,
            kind: "glitch".into(),
        })
        .unwrap();
        // Manual apply without review is refused.
        assert_eq!(s.apply().unwrap_err().mcp_kind(), "input");
        let draft = s.review().unwrap();
        assert_eq!(draft.len(), 2);
        s.apply().unwrap();
        assert_eq!(s.state, SessionState::Applied);
        assert_eq!(s.undo_stack.len(), 1);
        assert_eq!(s.undo_stack[0].len(), 2);
    }

    #[test]
    fn auto_session_applies_without_review() {
        let mut s = EditSession::begin("s2", ApprovalMode::Auto);
        s.propose(EditOp::SetMarker {
            at_ms: 8000,
            label: "hook".into(),
        })
        .unwrap();
        s.apply().unwrap();
        assert_eq!(s.state, SessionState::Applied);
    }

    #[test]
    fn reject_clears_draft_and_keeps_timeline_untouched() {
        let mut s = EditSession::begin("s3", ApprovalMode::Manual);
        s.propose(EditOp::AddCaption {
            range: range(0, 2000),
            text: "hello".into(),
        })
        .unwrap();
        s.review().unwrap();
        s.reject().unwrap();
        assert_eq!(s.state, SessionState::Rejected);
        assert!(s.draft.is_empty());
        assert!(s.undo_stack.is_empty());
    }

    #[test]
    fn discard_before_review() {
        let mut s = EditSession::begin("s4", ApprovalMode::Manual);
        s.propose(EditOp::SetMarker {
            at_ms: 1000,
            label: "x".into(),
        })
        .unwrap();
        s.discard().unwrap();
        assert_eq!(s.state, SessionState::Discarded);
        assert!(s.draft.is_empty());
    }

    #[test]
    fn unknown_transition_is_refused_never_guessed() {
        let mut s = EditSession::begin("s5", ApprovalMode::Manual);
        let err = s
            .propose(EditOp::AddTransition {
                clip_id: 0,
                kind: "star_wipe_9000".into(),
            })
            .unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
        assert!(s.draft.is_empty());
    }

    #[test]
    fn empty_caption_and_empty_draft_refused() {
        let mut s = EditSession::begin("s6", ApprovalMode::Manual);
        assert_eq!(
            s.propose(EditOp::AddCaption {
                range: range(0, 1000),
                text: "   ".into(),
            })
            .unwrap_err()
            .mcp_kind(),
            "input"
        );
        assert_eq!(s.review().unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn side_effect_tools_refused_inside_session() {
        let s = EditSession::begin("s7", ApprovalMode::Manual);
        assert_eq!(s.generate("video").unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(s.export().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(s.delete_project().unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn undo_rolls_back_one_whole_session() {
        let mut s = EditSession::begin("s8", ApprovalMode::Auto);
        s.propose(EditOp::AddClip {
            track: 0,
            source: "a.mp4".into(),
            range: range(0, 3000),
        })
        .unwrap();
        s.apply().unwrap();
        let batch = s.undo_last_apply().unwrap();
        assert_eq!(batch.len(), 1);
        assert_eq!(s.state, SessionState::SessionBegun);
        assert_eq!(s.undo_last_apply().unwrap_err().mcp_kind(), "input");
    }
}
