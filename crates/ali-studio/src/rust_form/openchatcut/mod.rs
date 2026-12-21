//! Original Rust re-expression of the OpenChatCut conversational-edit
//! workflow shape, written from the project's public README only.
//!
//! OpenChatCut is licensed AGPL-3.0-or-later. No code, text, or asset
//! from it is copied here, and nothing from its repository was run,
//! installed, or imported. This is a re-expression of the workflow's
//! shape in Rust — not a port of OpenChatCut's code.
//!
//! Shape implemented:
//! - conversational edit session: begin -> propose ops on an isolated
//!   draft -> review -> apply (atomically, one undo step) / reject /
//!   discard; manual approval required unless the session is `auto`
//! - multitrack timeline (Timeline v0.2 shape): video/audio tracks,
//!   clips with source ranges, positions derived, never stored
//! - word-level transcript editing: cut by words, pause compression,
//!   linked captions; `transcribe()` is `Unsupported` (no engine)
//! - publishing: explicit confirmation required before submit
//! - AI generation (image/video/speech/music/SFX) and side-effect
//!   tools (export, project delete) are `Unsupported` inside a
//!   session, never called and never faked.

pub mod chat_edit;
pub mod publish;
pub mod timeline;
pub mod transcript;

// DEDUP (Agent W merge, round 5): the local `ErrorKind` enum and
// the `ChatError` struct (+ `Display` / `Error` impls) are DROPPED.
// Errors are the crate's single `driver_common::DriverError`. The
// local `TimeRangeMs` is also dropped for the shared
// `rust_form::TimeRangeMs` (same constructor rule; its `contains(ms)`
// maps onto the shared `contains_ms`). The local `ChatWord` is renamed
// `ChatWord`: it carries a `speaker` field the shared `ChatWord` does
// not have, the same precedent as `VeditWord` / `McWord` / `FwWord`
// / `BaoWord`. The multitrack `timeline` module is KEPT as-is: it is
// the module's own timeline shape (clips by id, `apply_op`), not a
// mirror of the crate's Timeline v0.2. This module is a
// re-expression of OpenChatCut's conversational-edit workflow shape
// in Rust, NOT a port of its code. OpenChatCut is AGPL-3.0-or-later:
// no code, text or asset from it is copied here.

use crate::driver_common::DriverError;
use crate::rust_form::Result;
/// One word of a word-level transcript.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ChatWord {
    pub text: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub speaker: Option<String>,
    pub is_filler: bool,
}

impl ChatWord {
    pub fn new(
        text: impl Into<String>,
        start_ms: u64,
        end_ms: u64,
        speaker: Option<String>,
        is_filler: bool,
    ) -> Result<Self> {
        if end_ms <= start_ms {
            return Err(DriverError::Input(format!(
                "word has empty or backwards range {start_ms}..{end_ms}"
            )));
        }
        Ok(Self {
            text: text.into(),
            start_ms,
            end_ms,
            speaker,
            is_filler,
        })
    }
}

/// Request for the `chatcut` CLI / MCP tool.
///
/// All inputs are caller-supplied: the edit ops, the word-level
/// transcript, the caption settings and the publish plan. `transcribe`
/// stays `Unsupported` (no speech model here); generation, export and
/// project deletion stay refused inside a session.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OpenChatCutRequest {
    pub session_id: String,
    #[serde(default)]
    pub auto: bool,
    pub ops: Vec<chat_edit::EditOp>,
    pub fps: i32,
    #[serde(default)]
    pub words: Vec<ChatWord>,
    #[serde(default)]
    pub max_pause_ms: u64,
    #[serde(default = "default_caption_words")]
    pub caption_max_words: usize,
    #[serde(default)]
    pub platform: Option<String>,
    #[serde(default)]
    pub publish_title: Option<String>,
    #[serde(default)]
    pub publish_confirmed: bool,
    /// Round 4 opt-in real render (default false = plan only).
    /// Caller media: `real_frames` or `real_clips` (+
    /// `real_transitions`) or a single `source_path` rendered
    /// whole; result carries measured `real_output`.
    #[serde(flatten)]
    pub real: crate::rust_form::real_render::RealRenderFields,
}

fn default_caption_words() -> usize {
    7
}

/// Result of an openchatcut run.
#[derive(Debug, Clone, serde::Serialize)]
pub struct OpenChatCutResult {
    pub session_state: chat_edit::SessionState,
    pub applied_ops: usize,
    pub timeline_duration_ms: u64,
    /// Ops the timeline honestly refused (`Unsupported`, e.g.
    /// transitions and captions — recorded, not fatal, as in the
    /// work-dir demo).
    pub timeline_refused: Vec<String>,
    pub words_kept: usize,
    pub kept_intervals: Vec<crate::rust_form::TimeRangeMs>,
    pub captions: Vec<transcript::Caption>,
    pub publish_receipt: Option<String>,
    pub delivered: bool,
    /// Round 4: measured real render, present only when
    /// `execute_real` rendered caller media.
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

pub fn run_openchatcut(req: OpenChatCutRequest) -> Result<OpenChatCutResult> {
    // Round 4 execute_real: caller media rendered for real;
    // default plan unchanged.
    let real_output = req.real.execute("chatcut")?;
    use chat_edit::{ApprovalMode, EditSession};
    use timeline::{ProjectTimeline, TrackKind};
    use transcript::Transcript;
    let approval = if req.auto {
        ApprovalMode::Auto
    } else {
        ApprovalMode::Manual
    };
    let mut session = EditSession::begin(&req.session_id, approval);
    for op in &req.ops {
        session.propose(op.clone())?;
    }
    session.review()?;
    session.apply()?;
    // Generation and export stay refused inside a session.
    let _ = session.generate("video").unwrap_err();
    let _ = session.export().unwrap_err();
    // `undo_last_apply` resets the session state to SessionBegun,
    // so the Applied state is captured BEFORE it is called.
    let was_applied = session.state == chat_edit::SessionState::Applied;
    let mut timeline = ProjectTimeline::new(req.fps)?;
    timeline.add_track(TrackKind::Video);
    timeline.add_track(TrackKind::Audio);
    let applied = session.undo_last_apply()?;
    let applied_ops = applied.len();
    let mut timeline_refused = Vec::new();
    for op in &applied {
        match timeline.apply_op(op) {
            Ok(()) => {}
            // Transitions / captions are timeline metadata here:
            // refused, recorded, never faked — as in the demo.
            Err(e) if e.mcp_kind() == "unsupported" => {
                timeline_refused.push(format!("{op:?}: {}", e.message()));
            }
            Err(e) => return Err(e),
        }
    }
    let timeline_duration_ms = timeline.duration_ms();
    // `cut_fillers` returns a NEW transcript; `compress_pauses`
    // returns the kept intervals. Neither mutates in place.
    let transcript = Transcript::new(req.words)?;
    let cleaned = transcript.cut_fillers();
    let kept_intervals = cleaned.compress_pauses(req.max_pause_ms);
    let words_kept = cleaned.words.len();
    let captions = cleaned.captions(req.caption_max_words)?;
    let publish_receipt = match (&req.platform, &req.publish_title) {
        (Some(platform), Some(title)) => {
            let platform = match platform.as_str() {
                "youtube" => publish::Platform::YouTube,
                "tiktok" => publish::Platform::TikTok,
                "instagram" => publish::Platform::Instagram,
                "linkedin" => publish::Platform::LinkedIn,
                "facebook" => publish::Platform::Facebook,
                "x" => publish::Platform::X,
                "threads" => publish::Platform::Threads,
                "pinterest" => publish::Platform::Pinterest,
                "bluesky" => publish::Platform::Bluesky,
                other => {
                    return Err(DriverError::Input(format!(
                        "unknown publish platform {other:?}; known: youtube, tiktok, instagram, linkedin, facebook, x, threads, pinterest, bluesky"
                    )))
                }
            };
            let mut plan = publish::PublishPlan::new(platform, title)?;
            if req.publish_confirmed {
                plan.confirm();
            }
            Some(plan.submit()?)
        }
        _ => None,
    };
    Ok(OpenChatCutResult {
            real_output,
        session_state: session.state,
        applied_ops,
        timeline_duration_ms,
        timeline_refused,
        words_kept,
        kept_intervals,
        captions,
        publish_receipt,
        delivered: was_applied,
    })
}
