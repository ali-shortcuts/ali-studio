//! Workflow state machine: Empty -> FramesAdded -> Tagged ->
//! Reviewed (shared `ReviewGate`, bar 8/10, max 3 rounds, 3rd
//! failure -> Cancelled) -> ExportPlanned (shared export preset via
//! `tools::export::lookup_preset`, ffmpeg command as data, never
//! executed) -> Delivered (caller-supplied measured duration only,
//! ±150 ms, unmeasured -> `NotMeasured`).

use super::sprite::SpriteClip;
use super::{MAX_REVIEW_ROUNDS, REVIEW_BAR};
use crate::driver_common::DriverError;
use crate::rust_form::{AxisScore, Result, ReviewGate};
use crate::tools::export::Preset;

/// Export plan (data only; nothing is rendered here). The preset is
/// the shared `tools::export::Preset` (dedup: the work dir's local
/// `ExportPreset` enum is dropped).
#[derive(Debug, Clone, PartialEq)]
pub struct ExportPlan {
    pub preset: Preset,
    pub width: u32,
    pub height: u32,
    pub loudness_lufs: f64,
    pub duration_ms: u64,
    pub fps: f64,
    /// Pixel art is upscaled nearest-neighbour — a render-plan note.
    pub scaling: &'static str,
    /// Exact ffmpeg command as data; recorded, never executed here.
    pub ffmpeg_command: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum State {
    Empty,
    FramesAdded,
    Tagged,
    Reviewed,
    ExportPlanned,
    Delivered,
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct Workflow {
    state: State,
    clip: Option<SpriteClip>,
    gate: ReviewGate,
    plan: Option<ExportPlan>,
}

impl Default for Workflow {
    fn default() -> Self {
        Self::new()
    }
}

impl Workflow {
    pub fn new() -> Self {
        Self {
            state: State::Empty,
            clip: None,
            gate: ReviewGate::new(REVIEW_BAR, MAX_REVIEW_ROUNDS)
                .expect("bar 8, max 3 are valid"),
            plan: None,
        }
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn review_rounds(&self) -> u8 {
        self.gate.rounds_used
    }

    fn expect(&self, want: State, action: &str) -> Result<()> {
        if self.state == want {
            Ok(())
        } else {
            Err(DriverError::Input(format!(
                "{action} requires state {want:?}, currently {:?}",
                self.state
            )))
        }
    }

    pub fn add_frames(&mut self, clip: SpriteClip) -> Result<()> {
        self.expect(State::Empty, "add_frames")?;
        clip.validate()?;
        self.clip = Some(clip);
        self.state = State::FramesAdded;
        Ok(())
    }

    /// Tagging step: tags/slices already ride on the clip as data;
    /// this confirms the named-animation structure (may be empty).
    pub fn confirm_tags(&mut self) -> Result<()> {
        self.expect(State::FramesAdded, "confirm_tags")?;
        self.clip.as_ref().expect("clip set").validate()?;
        self.state = State::Tagged;
        Ok(())
    }

    /// Review bar 8/10, max 3 rounds; 3rd failed round -> Cancelled.
    /// Runs on the shared `ReviewGate`: a score of 0 is recorded as
    /// axis 1 (shared axes are 1..=10, still below bar 8).
    /// `DriverError::Cancelled` is a unit variant, so the cancelled
    /// message is not preserved.
    pub fn review(&mut self, score: u8) -> Result<bool> {
        self.expect(State::Tagged, "review")?;
        if score > 10 {
            return Err(DriverError::Input("review score must be 0..=10".into()));
        }
        let passed = match self
            .gate
            .record_round(vec![AxisScore::new("overall", score.max(1))?])
        {
            Ok(passed) => passed,
            // The shared gate refuses a round past the cap as
            // Unsupported; here that is a cancellation.
            Err(_) => {
                self.state = State::Cancelled;
                return Err(DriverError::Cancelled);
            }
        };
        if passed {
            self.state = State::Reviewed;
            Ok(true)
        } else if self.gate.rounds_used >= MAX_REVIEW_ROUNDS {
            self.state = State::Cancelled;
            Err(DriverError::Cancelled)
        } else {
            Ok(false)
        }
    }

    pub fn plan_export(&mut self, preset: Preset) -> Result<ExportPlan> {
        self.expect(State::Reviewed, "plan_export")?;
        let clip = self.clip.as_ref().expect("clip set");
        let duration_ms = clip.total_duration_ms();
        let cap_ms = (preset.duration_cap_s * 1000.0) as u64;
        if duration_ms > cap_ms {
            return Err(DriverError::Input(format!(
                "sprite duration {duration_ms} ms exceeds {} cap {cap_ms} ms",
                preset.name
            )));
        }
        let plan = ExportPlan {
            preset,
            width: preset.width,
            height: preset.height,
            loudness_lufs: -14.0,
            duration_ms,
            fps: clip.fps(),
            scaling: "nearest-neighbour",
            ffmpeg_command: format!(
                "ffmpeg -framerate {:.3} -i {}-frame-%04d.png -vf scale={}:{}:flags=neighbor -c:v libx264 {}.mp4",
                clip.fps(),
                clip.name,
                preset.width,
                preset.height,
                clip.name
            ),
        };
        self.plan = Some(plan.clone());
        self.state = State::ExportPlanned;
        Ok(plan)
    }

    /// Delivered only from a caller-supplied measured duration
    /// (±150 ms); unmeasured -> `NotMeasured`, never faked.
    pub fn deliver(&mut self, measured_ms: Option<u64>) -> Result<()> {
        self.expect(State::ExportPlanned, "deliver")?;
        let planned = self.plan.as_ref().expect("plan set").duration_ms;
        let measured = measured_ms.ok_or_else(|| {
            DriverError::NotMeasured("delivery requires a measured duration".into())
        })?;
        if measured.abs_diff(planned) > 150 {
            return Err(DriverError::NotMeasured(format!(
                "measured {measured} ms vs planned {planned} ms exceeds ±150 ms"
            )));
        }
        self.state = State::Delivered;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::sprite::{ColorMode, PlayDirection, Slice, SpriteFrame, Tag};
    use super::*;
    use crate::tools::export::lookup_preset;

    fn hero() -> SpriteClip {
        SpriteClip {
            name: "hero".into(),
            width: 32,
            height: 32,
            color_mode: ColorMode::Indexed,
            palette: Some(vec![[0, 0, 0], [255, 255, 255]]),
            frames: vec![
                SpriteFrame::new("hero-0001.png", 100),
                SpriteFrame::new("hero-0002.png", 100),
                SpriteFrame::new("hero-0003.png", 200),
                SpriteFrame::new("hero-0002.png", 100),
            ],
            tags: vec![
                Tag { name: "idle".into(), from_frame: 1, to_frame: 2, direction: PlayDirection::PingPong },
                Tag { name: "walk".into(), from_frame: 2, to_frame: 4, direction: PlayDirection::Forward },
            ],
            slices: vec![Slice { name: "hitbox".into(), x: 4, y: 4, width: 24, height: 28 }],
        }
    }

    #[test]
    fn workflow_happy_path_and_delivery_measurement() {
        let mut w = Workflow::new();
        w.add_frames(hero()).unwrap();
        w.confirm_tags().unwrap();
        assert!(!w.review(6).unwrap());
        assert!(w.review(9).unwrap());
        assert_eq!(w.review_rounds(), 2);
        let plan = w.plan_export(lookup_preset("reels").unwrap()).unwrap();
        assert_eq!(plan.duration_ms, 500);
        assert_eq!((plan.width, plan.height), (1080, 1920));
        assert_eq!(plan.scaling, "nearest-neighbour");
        assert_eq!(w.deliver(None).unwrap_err().mcp_kind(), "not_measured");
        assert_eq!(w.deliver(Some(900)).unwrap_err().mcp_kind(), "not_measured");
        w.deliver(Some(540)).unwrap();
        assert_eq!(w.state(), State::Delivered);
    }

    #[test]
    fn review_third_failure_cancels() {
        let mut w = Workflow::new();
        w.add_frames(hero()).unwrap();
        w.confirm_tags().unwrap();
        assert!(!w.review(5).unwrap());
        assert!(!w.review(7).unwrap());
        assert_eq!(w.review(7).unwrap_err().mcp_kind(), "cancelled");
        assert_eq!(w.state(), State::Cancelled);
    }

    #[test]
    fn out_of_order_and_preset_cap() {
        let mut w = Workflow::new();
        assert_eq!(w.confirm_tags().unwrap_err().mcp_kind(), "input");
        let mut c = hero();
        c.frames = vec![SpriteFrame::new("long.png", 120_000)];
        c.tags.clear();
        w.add_frames(c).unwrap();
        w.confirm_tags().unwrap();
        assert!(w.review(10).unwrap());
        assert_eq!(
            w.plan_export(lookup_preset("reels").unwrap()).unwrap_err().mcp_kind(),
            "input"
        );
        w.plan_export(lookup_preset("shorts").unwrap()).unwrap();
    }
}
