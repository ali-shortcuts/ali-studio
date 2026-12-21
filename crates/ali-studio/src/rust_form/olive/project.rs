//! Olive project state machine: import → edit → composite → review → export.
//!
//! Mirrors Olive's working shape: a media pool, a multitrack timeline, a
//! node graph per clip, audio mixing, and an export (Deliver) step. Review
//! uses Olive's own discipline: a quality bar of 8/10, at most 3 rounds.


use crate::driver_common::DriverError;
use crate::rust_form::{AxisScore, Result, ReviewGate};

use super::nodes::NodeGraph;
use super::timeline::Timeline;

/// Project lifecycle stages, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ProjectStage {
    Empty,
    MediaImported,
    Edited,
    Composited,
    Reviewed,
    Exported,
    Delivered,
}

/// One audio track's mix settings (plan data only; real mixing is done by
/// Ali Studio's audio-track mixing, one track at a time).
#[derive(Debug, Clone, PartialEq)]
pub struct AudioTrackMix {
    pub track_id: u32,
    /// Linear gain 0.0..=1.0.
    pub volume: f32,
    /// Stereo pan -1.0 (left) ..= 1.0 (right).
    pub pan: f32,
    /// VST plugin names requested. Real VST processing is Unsupported.
    pub vst_plugins: Vec<String>,
}

impl AudioTrackMix {
    pub fn new(track_id: u32, volume: f32, pan: f32) -> Result<Self> {
        if !(0.0..=1.0).contains(&volume) {
            return Err(DriverError::Input("volume must be 0.0..=1.0".into()));
        }
        if !(-1.0..=1.0).contains(&pan) {
            return Err(DriverError::Input("pan must be -1.0..=1.0".into()));
        }
        Ok(Self {
            track_id,
            volume,
            pan,
            vst_plugins: Vec::new(),
        })
    }

    pub fn with_vst(mut self, plugin: impl Into<String>) -> Self {
        self.vst_plugins.push(plugin.into());
        self
    }

    /// VST processing is refused: no VST host exists here.
    pub fn apply_vst(&self) -> Result<()> {
        if self.vst_plugins.is_empty() {
            return Ok(());
        }
        Err(DriverError::Unsupported(format!(
            "VST plugins {:?} need a VST host; not available here",
            self.vst_plugins
        )))
    }
}

/// Export (Deliver) plan: an exact ffmpeg command as data, never executed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportPlan {
    /// Preset caps enforced by Ali Studio: reels 90 s, shorts 180 s,
    /// TikTok 600 s.
    pub preset: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub duration_ms: u64,
    pub ffmpeg_command: String,
}

impl ExportPlan {
    pub fn preset_caps(preset: &str) -> Option<(u32, u32, u64)> {
        match preset {
            "reels" => Some((1080, 1920, 90_000)),
            "shorts" => Some((1080, 1920, 180_000)),
            "tiktok" => Some((1080, 1920, 600_000)),
            _ => None,
        }
    }
}

/// An Olive-shaped project.
#[derive(Debug, Default)]
pub struct OliveProject {
    pub stage: Option<ProjectStage>,
    pub timeline: Timeline,
    /// One node graph per clip id.
    pub graphs: Vec<(u32, NodeGraph)>,
    pub audio_mixes: Vec<AudioTrackMix>,
    pub gate: ReviewGate,
    pub export: Option<ExportPlan>,
    /// Loudness target, Ali Studio default.
    pub loudness_lufs: f32,
}

impl OliveProject {
    pub fn new() -> Self {
        Self {
            stage: Some(ProjectStage::Empty),
            loudness_lufs: -14.0,
            gate: ReviewGate::new(8, 3).expect("bar 8, max 3 are valid"),
            ..Default::default()
        }
    }

    fn stage(&self) -> ProjectStage {
        self.stage.unwrap_or(ProjectStage::Empty)
    }

    fn require(&self, min: ProjectStage, op: &str) -> Result<()> {
        if self.stage() < min {
            return Err(DriverError::Input(format!(
                "{op} requires stage {min:?}, current stage is {:?}",
                self.stage()
            )));
        }
        Ok(())
    }

    /// Import media into the pool (caller-supplied file list). Advances to
    /// MediaImported.
    pub fn import_media(&mut self, files: &[&str]) -> Result<()> {
        if files.is_empty() {
            return Err(DriverError::Input("no media files supplied".into()));
        }
        self.stage = Some(ProjectStage::MediaImported);
        Ok(())
    }

    /// Mark editing done. The timeline must contain at least one clip.
    pub fn finish_edit(&mut self) -> Result<()> {
        self.require(ProjectStage::MediaImported, "finish_edit")?;
        if self.timeline.clips.is_empty() {
            return Err(DriverError::Input(
                "timeline has no clips; nothing to finish".into(),
            ));
        }
        if self.timeline.clips.iter().any(|c| c.speed != 1.0) {
            return Err(DriverError::Unsupported(
                "speed != 1.0 is refused by Ali Studio's render path".into(),
            ));
        }
        self.stage = Some(ProjectStage::Edited);
        Ok(())
    }

    /// Attach a validated node graph to a clip and mark compositing done.
    /// Graphs that do not fit the flat subset are refused as Unsupported.
    pub fn attach_graph(&mut self, clip_id: u32, graph: NodeGraph) -> Result<()> {
        self.require(ProjectStage::Edited, "attach_graph")?;
        self.timeline.clip(clip_id)?;
        graph.flat_subset()?;
        self.graphs.retain(|(id, _)| *id != clip_id);
        self.graphs.push((clip_id, graph));
        self.stage = Some(ProjectStage::Composited);
        Ok(())
    }

    /// Skip compositing (no node graphs) and go straight to review.
    pub fn skip_composite(&mut self) -> Result<()> {
        self.require(ProjectStage::Edited, "skip_composite")?;
        self.stage = Some(ProjectStage::Composited);
        Ok(())
    }

    /// One review round against the 8/10 bar.
    pub fn review(&mut self, score: u8) -> Result<bool> {
        self.require(ProjectStage::Composited, "review")?;
        if score > 10 {
            return Err(DriverError::Input(
                ("review score must be 0..=10").into(),
            ));
        }
        let axis = AxisScore::new("review", score.max(1))?;
        let passed = self.gate.record_round(vec![axis])?;
        if !passed && self.gate.rounds_used >= self.gate.max_rounds {
            return Err(DriverError::Cancelled);
        }
        if passed {
            self.stage = Some(ProjectStage::Reviewed);
        }
        Ok(passed)
    }

    /// Build the export plan. Refuses over-cap durations and unknown presets.
    pub fn plan_export(&mut self, preset: &str) -> Result<ExportPlan> {
        self.require(ProjectStage::Reviewed, "plan_export")?;
        let (w, h, cap_ms) = ExportPlan::preset_caps(preset).ok_or_else(|| {
            DriverError::Input(format!("unknown preset {preset} (reels/shorts/tiktok)"))
        })?;
        let duration = self.timeline.duration_ms();
        if duration == 0 {
            return Err(DriverError::Input("timeline is empty".into()));
        }
        if duration > cap_ms {
            return Err(DriverError::Input(format!(
                "duration {duration} ms exceeds {preset} cap {cap_ms} ms"
            )));
        }
        for mix in &self.audio_mixes {
            mix.apply_vst()?;
        }
        let plan = ExportPlan {
            preset: preset.to_string(),
            width: w,
            height: h,
            fps: 30,
            duration_ms: duration,
            ffmpeg_command: format!(
                "ffmpeg -i <timeline> -vf scale={w}:{h} -r 30 -c:v libx264 -c:a aac -b:a 192k out.mp4"
            ),
        };
        self.export = Some(plan.clone());
        self.stage = Some(ProjectStage::Exported);
        Ok(plan)
    }

    /// Verify delivery from caller-supplied measured durations only.
    /// Missing measurements are `NotMeasured`, never guessed.
    pub fn verify(&self, measured: Option<&[(u64, u64)]>) -> Result<bool> {
        self.require(ProjectStage::Exported, "verify")?;
        let measured = measured.ok_or_else(|| {
            DriverError::NotMeasured("no measured durations supplied".into())
        })?;
        let plan = self.export.as_ref().unwrap();
        let found = measured
            .iter()
            .find(|(dur, _)| *dur == plan.duration_ms);
        match found {
            Some((_, frames)) => {
                let expected_frames = plan.duration_ms * u64::from(plan.fps) / 1000;
                Ok((*frames as i64 - expected_frames as i64).abs() <= 2)
            }
            None => Err(DriverError::NotMeasured(format!(
                "no measurement for planned duration {} ms",
                plan.duration_ms
            ))),
        }
    }

    /// Deliver. Only after a verified export.
    pub fn deliver(&mut self, verified: bool) -> Result<()> {
        self.require(ProjectStage::Exported, "deliver")?;
        if !verified {
            return Err(DriverError::Input(
                "cannot deliver an unverified export".into(),
            ));
        }
        self.stage = Some(ProjectStage::Delivered);
        Ok(())
    }

    /// Transcription is refused: no speech model is available here.
    pub fn transcribe(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "transcribe needs Whisper weights; none are installed".into(),
        ))
    }

    /// Hardware-accelerated encode is refused: no GPU encoder here.
    pub fn hardware_encode(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "hardware acceleration needs a GPU encoder; not available here".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust_form::olive::nodes::{NodeGraph, NodeKind};
    use crate::rust_form::olive::timeline::{Clip, TimeRangeMs, TrackKind};

    fn edited_project() -> OliveProject {
        let mut p = OliveProject::new();
        p.import_media(&["a.mp4", "b.mp4"]).unwrap();
        let v = p.timeline.add_track(TrackKind::Video);
        p.timeline
            .add_clip(
                Clip::new(
                    0,
                    v,
                    "a.mp4",
                    TimeRangeMs::new(0, 4000).unwrap(),
                    TimeRangeMs::new(0, 4000).unwrap(),
                )
                .unwrap(),
            )
            .unwrap();
        p.timeline
            .add_clip(
                Clip::new(
                    0,
                    v,
                    "b.mp4",
                    TimeRangeMs::new(0, 4000).unwrap(),
                    TimeRangeMs::new(4000, 8000).unwrap(),
                )
                .unwrap(),
            )
            .unwrap();
        p.finish_edit().unwrap();
        p
    }

    fn graph_for_clip(clip_id: u32) -> NodeGraph {
        let mut g = NodeGraph::new();
        let input = g.add_node("clip", NodeKind::VideoInput { clip_id });
        let tf = g.add_node(
            "transform",
            NodeKind::Transform {
                x_px: 0.0,
                y_px: 0.0,
                scale: 1.0,
                rotation_deg: 0.0,
                opacity: 1.0,
            },
        );
        let out = g.add_node("out", NodeKind::Output);
        g.connect(input, tf, 0).unwrap();
        g.connect(tf, out, 0).unwrap();
        g
    }

    #[test]
    fn full_flow_delivers() {
        let mut p = edited_project();
        p.attach_graph(0, graph_for_clip(0)).unwrap();
        assert_eq!(p.review(9).unwrap(), true);
        let plan = p.plan_export("reels").unwrap();
        assert_eq!(plan.duration_ms, 8000);
        assert_eq!(plan.width, 1080);
        let ok = p.verify(Some(&[(8000, 240)])).unwrap();
        assert!(ok);
        p.deliver(true).unwrap();
        assert_eq!(p.stage(), ProjectStage::Delivered);
    }

    #[test]
    fn skip_composite_flow_delivers() {
        let mut p = edited_project();
        p.skip_composite().unwrap();
        assert_eq!(p.review(8).unwrap(), true);
        p.plan_export("shorts").unwrap();
        p.verify(Some(&[(8000, 240)])).unwrap();
        p.deliver(true).unwrap();
    }

    #[test]
    fn review_gate_three_failures_cancel() {
        let mut p = edited_project();
        p.skip_composite().unwrap();
        assert_eq!(p.review(5).unwrap(), false);
        assert_eq!(p.review(6).unwrap(), false);
        assert!(matches!(p.review(7), Err(DriverError::Cancelled)));
    }

    #[test]
    fn review_score_over_ten_refused() {
        let mut p = edited_project();
        p.skip_composite().unwrap();
        assert!(p.review(11).is_err());
    }

    #[test]
    fn edit_requires_media() {
        let mut p = OliveProject::new();
        assert!(p.finish_edit().is_err());
        assert!(p.import_media(&[]).is_err());
    }

    #[test]
    fn export_requires_review() {
        let mut p = edited_project();
        assert!(p.plan_export("reels").is_err());
    }

    #[test]
    fn over_cap_export_refused() {
        let mut p = OliveProject::new();
        p.import_media(&["long.mp4"]).unwrap();
        let v = p.timeline.add_track(TrackKind::Video);
        p.timeline
            .add_clip(
                Clip::new(
                    0,
                    v,
                    "long.mp4",
                    TimeRangeMs::new(0, 100_000).unwrap(),
                    TimeRangeMs::new(0, 100_000).unwrap(),
                )
                .unwrap(),
            )
            .unwrap();
        p.finish_edit().unwrap();
        p.skip_composite().unwrap();
        p.review(9).unwrap();
        assert!(p.plan_export("reels").is_err()); // 100 s > 90 s cap
        assert!(p.plan_export("tiktok").is_ok());
    }

    #[test]
    fn unknown_preset_refused() {
        let mut p = edited_project();
        p.skip_composite().unwrap();
        p.review(9).unwrap();
        assert!(p.plan_export("cinema").is_err());
    }

    #[test]
    fn verify_without_measurement_is_not_measured() {
        let mut p = edited_project();
        p.skip_composite().unwrap();
        p.review(9).unwrap();
        p.plan_export("reels").unwrap();
        assert!(matches!(p.verify(None), Err(DriverError::NotMeasured(_))));
        assert!(matches!(
            p.verify(Some(&[(7000, 210)])),
            Err(DriverError::NotMeasured(_))
        ));
    }

    #[test]
    fn deliver_requires_verified() {
        let mut p = edited_project();
        p.skip_composite().unwrap();
        p.review(9).unwrap();
        p.plan_export("reels").unwrap();
        assert!(p.deliver(false).is_err());
    }

    #[test]
    fn graph_with_blend_refused_at_attach() {
        let mut p = edited_project();
        let mut g = NodeGraph::new();
        let a = g.add_node("a", NodeKind::VideoInput { clip_id: 0 });
        let b = g.add_node("b", NodeKind::VideoInput { clip_id: 1 });
        let blend = g.add_node("blend", NodeKind::Blend { mode: "add".into() });
        let out = g.add_node("out", NodeKind::Output);
        g.connect(a, blend, 0).unwrap();
        g.connect(b, blend, 1).unwrap();
        g.connect(blend, out, 0).unwrap();
        assert!(matches!(
            p.attach_graph(0, g),
            Err(DriverError::Unsupported(_))
        ));
    }

    #[test]
    fn audio_mix_validation_and_vst_refusal() {
        assert!(AudioTrackMix::new(0, 1.5, 0.0).is_err());
        assert!(AudioTrackMix::new(0, 0.5, 2.0).is_err());
        let mix = AudioTrackMix::new(0, 0.5, 0.0).unwrap().with_vst("reverb");
        assert!(mix.apply_vst().is_err());
        let plain = AudioTrackMix::new(0, 0.5, 0.0).unwrap();
        assert!(plain.apply_vst().is_ok());
    }

    #[test]
    fn transcribe_and_hardware_encode_refused() {
        let p = OliveProject::new();
        assert!(matches!(p.transcribe(), Err(DriverError::Unsupported(_))));
        assert!(matches!(
            p.hardware_encode(),
            Err(DriverError::Unsupported(_))
        ));
    }
}
