//! Project state machine — the OpenTake editing session shape.
//!
//! Media in → analyse (genre + context signal) → edit (command-based,
//! undoable, rule-checked) → review (gate, max 3 rounds) → export → deliver.
//! Steps never run out of order; a failed review sends the project back to
//! editing; generation and transcription are refused as `Unsupported` when
//! requested (no provider, no model).

use super::{
    agent_tools::{route_tool, AgentTool, CapabilitySet, Routed},
    context_signal::{ContextSignal, Genre, GenreEvidence, Rule, RuleEvidence},
    export::{ExportFormat, ExportPlan},
    timeline::{Clip, EditCommand, Editor, Timeline},
    workflow_plugin::{Activation, PluginGenre, WorkflowPlugin},
};
use crate::driver_common::DriverError;
use crate::rust_form::{AxisScore, Result, ReviewGate};

/// Project lifecycle state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProjectState {
    Idle,
    MediaImported,
    Analysed,
    Edited,
    Reviewed,
    Exported,
    Delivered,
}

impl ProjectState {
    pub fn as_str(&self) -> &'static str {
        match self {
            ProjectState::Idle => "idle",
            ProjectState::MediaImported => "media-imported",
            ProjectState::Analysed => "analysed",
            ProjectState::Edited => "edited",
            ProjectState::Reviewed => "reviewed",
            ProjectState::Exported => "exported",
            ProjectState::Delivered => "delivered",
        }
    }
}

/// An OpenTake-shaped project session.
#[derive(Debug)]
pub struct OpenTakeProject {
    pub name: String,
    pub state: ProjectState,
    pub timeline: Timeline,
    pub genre: Option<Genre>,
    pub context_signal: ContextSignal,
    pub review_gate: ReviewGate,
    pub export_plan: Option<ExportPlan>,
    caps: CapabilitySet,
    editor: Option<Editor>,
}

impl OpenTakeProject {
    pub fn new(name: impl Into<String>, timeline: Timeline, caps: CapabilitySet) -> Self {
        OpenTakeProject {
            name: name.into(),
            state: ProjectState::Idle,
            timeline,
            genre: None,
            context_signal: ContextSignal::new(),
            review_gate: ReviewGate::new(8, 3).unwrap(),
            export_plan: None,
            caps,
            editor: None,
        }
    }

    fn require(&self, state: ProjectState) -> Result<()> {
        if self.state != state {
            return Err(DriverError::Input(format!(
                "project is {} but this step needs {}",
                self.state.as_str(),
                state.as_str()
            )));
        }
        Ok(())
    }

    /// Import media: caller-supplied clips are recorded on the timeline.
    /// (No media is read here — the caller supplies the clip list.)
    pub fn import_media(&mut self, clips: Vec<(u32, Clip)>) -> Result<()> {
        self.require(ProjectState::Idle)?;
        let mut editor = Editor::new(self.timeline.clone());
        for (track, clip) in clips {
            editor.apply(EditCommand::AddClip { track, clip })?;
        }
        self.timeline = editor.timeline.clone();
        self.editor = Some(editor);
        self.state = ProjectState::MediaImported;
        Ok(())
    }

    /// Analyse: detect the genre from caller-supplied evidence and build
    /// the context signal. Genre detection that cannot be measured is
    /// refused as `NotMeasured`, never guessed.
    pub fn analyse(&mut self, evidence: &GenreEvidence) -> Result<Genre> {
        self.require(ProjectState::MediaImported)?;
        let genre = evidence.detect_genre()?;
        self.genre = Some(genre);
        self.context_signal = ContextSignal::new().with_genre(genre);
        self.state = ProjectState::Analysed;
        Ok(genre)
    }

    /// Apply one undoable edit command, rule-checked against the evidence
    /// at the cut position when the command is a split.
    pub fn edit(&mut self, cmd: EditCommand, rule_evidence: Option<&RuleEvidence>) -> Result<()> {
        if self.state != ProjectState::Analysed && self.state != ProjectState::Edited {
            return Err(DriverError::Input(format!(
                "project is {} but editing needs analysed or edited",
                self.state.as_str()
            )));
        }
        // Timeline edits need an authenticated session (fail-closed, as in
        // OpenTake's MCP surface).
        if !self.caps.authenticated_session {
            return Err(DriverError::Cancelled); // timeline edits need an authenticated agent session (message not preserved: Cancelled is a unit variant)
        }
        if let EditCommand::SplitClip { at_ms, .. } = &cmd {
            if let Some(ev) = rule_evidence {
                let outcome = super::context_signal::check_rule(Rule::BreathingPoint, *at_ms, ev);
                if matches!(outcome, super::context_signal::RuleOutcome::Fail(_)) {
                    return Err(DriverError::Input(format!(
                        "split at {at_ms} ms fails the breathing-point rule"
                    )));
                }
                self.context_signal
                    .check_rules(*at_ms, ev, &[Rule::BreathingPoint]);
            }
        }
        let editor = self
            .editor
            .as_mut()
            .ok_or_else(|| DriverError::Input("no editor".to_string()))?;
        editor.apply(cmd)?;
        self.timeline = editor.timeline.clone();
        self.state = ProjectState::Edited;
        Ok(())
    }

    /// Undo the last edit command.
    pub fn undo(&mut self) -> Result<Option<EditCommand>> {
        if self.state != ProjectState::Edited {
            return Err(DriverError::Input(format!(
                "project is {} but undo needs edited",
                self.state.as_str()
            )));
        }
        let editor = self
            .editor
            .as_mut()
            .ok_or_else(|| DriverError::Input("no editor".to_string()))?;
        let undone = editor.undo()?;
        self.timeline = editor.timeline.clone();
        Ok(undone)
    }

    /// Activate a genre workflow plugin for this project.
    pub fn activate_plugin(&self, genre: PluginGenre) -> Activation {
        WorkflowPlugin::builtin(genre).activate()
    }

    /// Review: score the edit; a pass moves to Reviewed, a fail sends the
    /// project back to Edited (max 3 rounds).
    pub fn review(&mut self, scores: Vec<u8>) -> Result<bool> {
        self.require(ProjectState::Edited)?;
        let axis: Vec<AxisScore> = scores
            .iter()
            .enumerate()
            .map(|(i, s)| AxisScore::new(format!("axis {}", i + 1), *s))
            .collect::<Result<Vec<_>>>()?;
        self.review_gate.record_round(axis)?;
        let passed = self.review_gate.passed();
        self.state = if passed {
            ProjectState::Reviewed
        } else {
            ProjectState::Edited
        };
        Ok(passed)
    }

    /// Export: build the render plan. Interchange formats are refused
    /// (no writer yet).
    pub fn export(&mut self, format: ExportFormat, width: u32, height: u32) -> Result<ExportPlan> {
        self.require(ProjectState::Reviewed)?;
        let plan = ExportPlan::from_timeline(format, &self.timeline, width, height)?;
        self.export_plan = Some(plan.clone());
        self.state = ProjectState::Exported;
        Ok(plan)
    }

    /// Deliver: only after a successful export.
    pub fn deliver(&mut self) -> Result<()> {
        self.require(ProjectState::Exported)?;
        self.state = ProjectState::Delivered;
        Ok(())
    }

    /// Route one agent tool call through the capability-filtered surface.
    pub fn agent_tool(&self, name: &str) -> Result<Routed> {
        let _ = AgentTool::from_name(name);
        route_tool(name, &self.caps)
    }

    /// Transcribe: always refused — no speech model is installed.
    pub fn transcribe(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "transcribe needs a speech model (whisper.cpp / faster-whisper); none is installed"
                .to_string(),
        ))
    }

    /// Generate: always refused — no BYOK provider key is configured.
    pub fn generate(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "AI generation needs a BYOK provider key; none is configured".to_string(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::super::context_signal::{GenreEvidence, RuleEvidence};
    use super::super::timeline::Fps;
    use super::super::timeline::{Clip, ClipKind};
    use super::*;
    use crate::rust_form::TimeRangeMs;

    fn caps_authed() -> CapabilitySet {
        let mut c = CapabilitySet::this_vm();
        c.authenticated_session = true;
        c
    }

    fn project() -> OpenTakeProject {
        let mut tl = Timeline::new(Fps::new(30.0).unwrap());
        tl.add_track(ClipKind::Video);
        OpenTakeProject::new("demo", tl, caps_authed())
    }

    fn clip(id: &str, start: u64, end: u64) -> Clip {
        Clip::new(
            id,
            ClipKind::Video,
            format!("/tmp/{id}.mp4"),
            TimeRangeMs::new(start, end).unwrap(),
        )
    }

    fn evidence() -> GenreEvidence {
        GenreEvidence {
            speech_density: 0.9,
            speaker_count: Some(1),
            cuts_per_minute: Some(2.0),
            duration_ms: 120_000,
            single_static_camera: true,
        }
    }

    #[test]
    fn full_flow() {
        let mut p = project();
        p.import_media(vec![(0, clip("a", 0, 4000))]).unwrap();
        assert_eq!(p.state, ProjectState::MediaImported);
        let genre = p.analyse(&evidence()).unwrap();
        assert_eq!(genre, Genre::TalkingHead);
        let pauses = RuleEvidence {
            pauses: Some(vec![TimeRangeMs::new(1000, 2000).unwrap()]),
            ..Default::default()
        };
        p.edit(
            EditCommand::SplitClip {
                track: 0,
                at_ms: 1500,
            },
            Some(&pauses),
        )
        .unwrap();
        assert_eq!(p.timeline.track(0).unwrap().clips.len(), 2);
        assert!(p.review(vec![8, 9]).unwrap());
        let plan = p.export(ExportFormat::Mp4H264, 1920, 1080).unwrap();
        assert_eq!(plan.duration_ms, 4000);
        p.deliver().unwrap();
        assert_eq!(p.state, ProjectState::Delivered);
    }

    #[test]
    fn steps_out_of_order_refused() {
        let mut p = project();
        assert!(p.analyse(&evidence()).is_err());
        assert!(p.review(vec![9]).is_err());
        assert!(p.deliver().is_err());
    }

    #[test]
    fn split_off_breathing_point_refused() {
        let mut p = project();
        p.import_media(vec![(0, clip("a", 0, 4000))]).unwrap();
        p.analyse(&evidence()).unwrap();
        let pauses = RuleEvidence {
            pauses: Some(vec![TimeRangeMs::new(1000, 2000).unwrap()]),
            ..Default::default()
        };
        assert!(p
            .edit(
                EditCommand::SplitClip {
                    track: 0,
                    at_ms: 3000
                },
                Some(&pauses)
            )
            .is_err());
        assert_eq!(p.timeline.track(0).unwrap().clips.len(), 1);
    }

    #[test]
    fn failed_review_returns_to_edited() {
        let mut p = project();
        p.import_media(vec![(0, clip("a", 0, 4000))]).unwrap();
        p.analyse(&evidence()).unwrap();
        p.edit(
            EditCommand::SplitClip {
                track: 0,
                at_ms: 2000,
            },
            None,
        )
        .unwrap();
        assert!(!p.review(vec![5]).unwrap());
        assert_eq!(p.state, ProjectState::Edited);
    }

    #[test]
    fn unauthenticated_edit_refused() {
        let mut tl = Timeline::new(Fps::new(30.0).unwrap());
        tl.add_track(ClipKind::Video);
        let mut p = OpenTakeProject::new("demo", tl, CapabilitySet::this_vm());
        p.import_media(vec![(0, clip("a", 0, 4000))]).unwrap();
        p.analyse(&evidence()).unwrap();
        assert!(p
            .edit(
                EditCommand::SplitClip {
                    track: 0,
                    at_ms: 2000
                },
                None
            )
            .is_err());
    }

    #[test]
    fn transcribe_and_generate_refused() {
        let p = project();
        assert_eq!(p.transcribe().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(p.generate().unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn otio_export_refused() {
        let mut p = project();
        p.import_media(vec![(0, clip("a", 0, 4000))]).unwrap();
        p.analyse(&evidence()).unwrap();
        p.edit(
            EditCommand::SplitClip {
                track: 0,
                at_ms: 2000,
            },
            None,
        )
        .unwrap();
        p.review(vec![9]).unwrap();
        assert!(p.export(ExportFormat::Otio, 1920, 1080).is_err());
        assert_eq!(p.state, ProjectState::Reviewed);
    }

    #[test]
    fn agent_tool_routing() {
        let p = project();
        assert!(matches!(
            p.agent_tool("get_timeline").unwrap(),
            Routed::AliStudio(_)
        ));
        assert!(matches!(
            p.agent_tool("generate_video").unwrap(),
            Routed::Refused { .. }
        ));
        assert!(p.agent_tool("nope").is_err());
    }
}
