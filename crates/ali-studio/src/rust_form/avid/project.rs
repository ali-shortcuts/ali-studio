//! Project state machine:
//! Empty → BinsBuilt → MediaLinked → SequenceEdited → Trimmed →
//! Reviewed (8/10, max 3 rounds) → ExportPlanned → Delivered.

use super::aaf::{validate_aaf_plan, AafExportPlan, ValidatedAafPlan};
use super::bins::{Bin, MasterClip};
use super::trim::{apply_trim, Sequence, TrackKind, TrimOp};
use super::MAX_REVIEW_ROUNDS;
use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::rust_form::{AxisScore, ReviewGate};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectStage {
    Empty,
    BinsBuilt,
    MediaLinked,
    SequenceEdited,
    Trimmed,
    Reviewed,
    ExportPlanned,
    Delivered,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryReceipt {
    pub sequence: String,
    pub expected_ms: u64,
    pub measured_ms: u64,
    pub clips: usize,
    pub referenced_media: usize,
}

#[derive(Debug, Default)]
pub struct AvidProject {
    stage: ProjectStage,
    bins: Vec<Bin>,
    sequence: Option<Sequence>,
    /// Shared review gate (bar 8, max 3 rounds); deduped against
    /// `crate::rust_form::ReviewGate` at merge — no local gate type.
    gate: ReviewGate,
    review_score: Option<u8>,
    aaf: Option<ValidatedAafPlan>,
}

impl Default for ProjectStage {
    fn default() -> Self {
        ProjectStage::Empty
    }
}

impl AvidProject {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn stage(&self) -> ProjectStage {
        self.stage
    }
    pub fn bins(&self) -> &[Bin] {
        &self.bins
    }
    pub fn sequence(&self) -> Option<&Sequence> {
        self.sequence.as_ref()
    }
    pub fn review_rounds(&self) -> u8 {
        self.gate.rounds_used
    }

    fn masters(&self) -> Vec<MasterClip> {
        self.bins
            .iter()
            .flat_map(|b| b.master_clips().cloned())
            .collect()
    }

    pub fn add_bin(&mut self, bin: Bin) -> Result<()> {
        match self.stage {
            ProjectStage::Empty | ProjectStage::BinsBuilt => {}
            s => {
                return Err(DriverError::Input(format!(
                    "cannot add bins in stage {s:?}"
                )))
            }
        }
        if self.bins.iter().any(|b| b.name == bin.name) {
            return Err(DriverError::Input(format!(
                "bin '{}' already exists",
                bin.name
            )));
        }
        self.bins.push(bin);
        self.stage = ProjectStage::BinsBuilt;
        Ok(())
    }

    /// Link step: bins must contain master clips and every subclip must
    /// fit inside its master. (Real AMA link/transcode is not run.)
    pub fn link_media(&mut self) -> Result<usize> {
        if self.stage != ProjectStage::BinsBuilt {
            return Err(DriverError::Input(format!(
                "link_media needs stage BinsBuilt, not {:?}",
                self.stage
            )));
        }
        let mut count = 0;
        for bin in &self.bins {
            bin.validate_subclips()?;
            count += bin.master_clips().count();
        }
        if count == 0 {
            return Err(DriverError::Input(
                "no master clips in any bin to link".into(),
            ));
        }
        self.stage = ProjectStage::MediaLinked;
        Ok(count)
    }

    pub fn set_sequence(&mut self, sequence: Sequence) -> Result<()> {
        match self.stage {
            ProjectStage::MediaLinked | ProjectStage::SequenceEdited => {}
            s => {
                return Err(DriverError::Input(format!(
                    "cannot set sequence in stage {s:?}"
                )))
            }
        }
        sequence.validate()?;
        let masters = self.masters();
        for track in sequence.video_tracks.iter().chain(&sequence.audio_tracks) {
            for c in &track.clips {
                if !masters.iter().any(|m| m.id == c.source) {
                    return Err(DriverError::Input(format!(
                        "sequence clip '{}' has no master clip in any bin",
                        c.source
                    )));
                }
            }
        }
        self.sequence = Some(sequence);
        self.stage = ProjectStage::SequenceEdited;
        Ok(())
    }

    pub fn apply_trim(
        &mut self,
        kind: TrackKind,
        track_index: usize,
        clip_index: usize,
        op: TrimOp,
        delta_ms: i64,
    ) -> Result<()> {
        match self.stage {
            ProjectStage::SequenceEdited | ProjectStage::Trimmed => {}
            s => return Err(DriverError::Input(format!("cannot trim in stage {s:?}"))),
        }
        let durations: BTreeMap<String, u64> = self
            .masters()
            .into_iter()
            .map(|m| (m.id, m.duration_ms))
            .collect();
        let sequence = self
            .sequence
            .as_mut()
            .expect("sequence set in these stages");
        let fps = sequence.fps;
        let tracks = match kind {
            TrackKind::Video => &mut sequence.video_tracks,
            TrackKind::Audio => &mut sequence.audio_tracks,
        };
        let track = tracks.get_mut(track_index).ok_or_else(|| {
            DriverError::Input(format!("{kind:?} track {track_index} out of range"))
        })?;
        apply_trim(track, fps, clip_index, op, delta_ms, &durations)?;
        self.stage = ProjectStage::Trimmed;
        Ok(())
    }

    /// Review gate: score ≥ 8/10 passes; 3 failed rounds → Cancelled.
    /// Returns the stage after this round.
    pub fn review(&mut self, score: u8) -> Result<ProjectStage> {
        match self.stage {
            ProjectStage::SequenceEdited | ProjectStage::Trimmed => {}
            s => return Err(DriverError::Input(format!("cannot review in stage {s:?}"))),
        }
        if score > 10 {
            return Err(DriverError::Input(format!(
                "review score {score} outside 0..=10"
            )));
        }
        // AxisScore is 1..=10; a 0 score records as 1 (still a fail).
        let passed = self
            .gate
            .record_round(vec![AxisScore::new("overall", score.max(1))?])?;
        self.review_score = Some(score);
        if passed {
            self.stage = ProjectStage::Reviewed;
        } else if self.gate.rounds_used >= MAX_REVIEW_ROUNDS {
            self.stage = ProjectStage::Cancelled;
            return Err(DriverError::Cancelled);
        }
        Ok(self.stage)
    }

    pub fn plan_aaf(&mut self, plan: &AafExportPlan) -> Result<&ValidatedAafPlan> {
        if self.stage != ProjectStage::Reviewed {
            return Err(DriverError::Input(format!(
                "AAF export plan needs a passed review first (stage {:?})",
                self.stage
            )));
        }
        let sequence = self.sequence.as_ref().expect("sequence set");
        let validated = validate_aaf_plan(plan, sequence, &self.masters())?;
        self.aaf = Some(validated);
        self.stage = ProjectStage::ExportPlanned;
        Ok(self.aaf.as_ref().unwrap())
    }

    /// Deliver only from a caller-supplied measured duration (±150 ms).
    pub fn deliver(&mut self, measured_ms: Option<u64>) -> Result<DeliveryReceipt> {
        if self.stage != ProjectStage::ExportPlanned {
            return Err(DriverError::Input(format!(
                "deliver needs stage ExportPlanned, not {:?}",
                self.stage
            )));
        }
        let measured = measured_ms.ok_or_else(|| {
            DriverError::NotMeasured("delivery needs a measured duration; none supplied".into())
        })?;
        let aaf = self.aaf.as_ref().expect("aaf planned");
        let expected = aaf.duration_ms;
        if measured.abs_diff(expected) > 150 {
            return Err(DriverError::Input(format!(
                "measured {measured} ms differs from sequence duration {expected} ms by more than 150 ms"
            )));
        }
        let receipt = DeliveryReceipt {
            sequence: aaf.sequence.clone(),
            expected_ms: expected,
            measured_ms: measured,
            clips: aaf.clips.len(),
            referenced_media: aaf.referenced_media.len(),
        };
        self.stage = ProjectStage::Delivered;
        Ok(receipt)
    }
}

// ---- Honest refusals (never faked) ----

pub fn transcribe() -> Result<()> {
    Err(DriverError::Unsupported(
        "transcribe: no speech model weights in this form".into(),
    ))
}
pub fn import_aaf() -> Result<()> {
    Err(DriverError::Unsupported(
        "AAF import is unsupported; only an export plan is modelled".into(),
    ))
}
pub fn multicam_edit() -> Result<()> {
    Err(DriverError::Unsupported(
        "multicam editing is unsupported; commit multicam first".into(),
    ))
}
pub fn symphony_grade() -> Result<()> {
    Err(DriverError::Unsupported(
        "Symphony colour grading is unsupported; no grading engine".into(),
    ))
}
pub fn timewarp() -> Result<()> {
    Err(DriverError::Unsupported(
        "TimeWarp/FluidMotion is unsupported; speed != 1.0".into(),
    ))
}
pub fn phrase_find() -> Result<()> {
    Err(DriverError::Unsupported(
        "PhraseFind AI / ScriptSync AI are proprietary paid features, unsupported".into(),
    ))
}
pub fn render_in_media_composer() -> Result<()> {
    Err(DriverError::Unsupported(
        "rendering inside Media Composer is unsupported; it is proprietary and not installed"
            .into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::super::bins::{BinItem, Subclip};
    use super::super::trim::{SeqClip, Track};
    use super::*;

    pub fn project_through_sequence() -> AvidProject {
        let mut p = AvidProject::new();
        let mut bin = Bin::new("Interviews").unwrap();
        bin.add(BinItem::MasterClip(
            MasterClip::new("a", "A", "a.mov", 10_000)
                .unwrap()
                .with_tape("T1"),
        ))
        .unwrap();
        bin.add(BinItem::MasterClip(
            MasterClip::new("b", "B", "b.mov", 10_000).unwrap(),
        ))
        .unwrap();
        bin.add(BinItem::Subclip(
            Subclip::new("A intro", "a", 1_000, 3_000).unwrap(),
        ))
        .unwrap();
        p.add_bin(bin).unwrap();
        assert_eq!(p.link_media().unwrap(), 2);
        let mut s = Sequence::new("Seq1", 25).unwrap();
        s.video_tracks.push(Track::new(vec![
            SeqClip::new("a", 1_000, 3_000, 0).unwrap(),
            SeqClip::new("b", 2_000, 4_000, 2_000).unwrap(),
        ]));
        s.audio_tracks.push(Track::new(
            vec![SeqClip::new("a", 1_000, 3_000, 0).unwrap()],
        ));
        p.set_sequence(s).unwrap();
        p
    }

    fn plan() -> AafExportPlan {
        AafExportPlan {
            sequence: "Seq1".into(),
            edit_protocol: true,
            include_all_tracks: true,
            handles_ms: 400,
            transcode: None,
            render_audio_effects: false,
        }
    }

    #[test]
    fn happy_path_to_delivered() {
        let mut p = project_through_sequence();
        p.apply_trim(TrackKind::Video, 0, 0, TrimOp::Roll, 400)
            .unwrap();
        assert_eq!(p.stage(), ProjectStage::Trimmed);
        assert_eq!(p.review(6).unwrap(), ProjectStage::Trimmed);
        assert_eq!(p.review(9).unwrap(), ProjectStage::Reviewed);
        let v = p.plan_aaf(&plan()).unwrap().clone();
        assert_eq!(v.duration_ms, 4_000);
        let r = p.deliver(Some(4_040)).unwrap();
        assert_eq!(r.clips, 3);
        assert_eq!(p.stage(), ProjectStage::Delivered);
    }
    #[test]
    fn review_three_failures_cancels() {
        let mut p = project_through_sequence();
        p.review(5).unwrap();
        p.review(6).unwrap();
        let e = p.review(7).unwrap_err();
        assert_eq!(e.mcp_kind(), "cancelled");
        assert_eq!(p.stage(), ProjectStage::Cancelled);
    }
    #[test]
    fn plan_before_review_and_deliver_unmeasured_refused() {
        let mut p = project_through_sequence();
        assert!(p.plan_aaf(&plan()).is_err());
        p.review(8).unwrap();
        p.plan_aaf(&plan()).unwrap();
        assert_eq!(p.deliver(None).unwrap_err().mcp_kind(), "not_measured");
        assert!(p.deliver(Some(9_000)).is_err());
    }
    #[test]
    fn sequence_with_unknown_source_is_input() {
        let mut p = AvidProject::new();
        let mut bin = Bin::new("B").unwrap();
        bin.add(BinItem::MasterClip(
            MasterClip::new("a", "A", "a.mov", 1_000).unwrap(),
        ))
        .unwrap();
        p.add_bin(bin).unwrap();
        p.link_media().unwrap();
        let mut s = Sequence::new("S", 25).unwrap();
        s.video_tracks
            .push(Track::new(vec![SeqClip::new("zzz", 0, 1_000, 0).unwrap()]));
        assert!(p.set_sequence(s).is_err());
    }
    #[test]
    fn refusals_are_unsupported() {
        for r in [
            transcribe(),
            import_aaf(),
            multicam_edit(),
            symphony_grade(),
            timewarp(),
            phrase_find(),
            render_in_media_composer(),
        ] {
            assert_eq!(r.unwrap_err().mcp_kind(), "unsupported");
        }
    }
}
