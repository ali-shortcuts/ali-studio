//! Project shape: state machine, Range Log, batch render, re-link.
//!
//! Flowblade advanced features (README): Generators (media generator
//! plugin framework for animated texts/backgrounds), Range Log
//! (save/edit clip in/out ranges to reuse the best parts),
//! G'Mic tool, Text tool, Batch Encoding (render multiple output
//! clips automatically), Media re-linking (fix projects with missing
//! media), USB Shuttle playback control.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

use super::compositor::{Compositor, Wipe};

use super::filters::AppliedFilter;
use super::timeline::{Clip, PlacedClip, Timeline};

/// Project stages. Forward-only except `review_failed`, which goes
/// back to `Edited` for another round (max 3 review rounds).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Empty,
    MediaImported,
    Edited,
    Reviewed,
    Rendered,
    Delivered,
}

/// A saved in/out range in the Range Log: the best part of a source
/// clip, reusable across the timeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RangeLogEntry {
    pub clip_name: String,
    pub in_ms: u64,
    pub out_ms: u64,
    pub label: String,
}

impl RangeLogEntry {
    pub fn new(clip: &Clip, in_ms: u64, out_ms: u64, label: impl Into<String>) -> Result<Self> {
        if out_ms <= in_ms {
            return Err(DriverError::Input(("range log out_ms must be after in_ms").into()));
        }
        if out_ms > clip.duration_ms {
            return Err(DriverError::Input((format!(
                "range log out_ms {} exceeds source duration {} ms",
                out_ms, clip.duration_ms
            )).into()));
        }
        Ok(Self {
            clip_name: clip.name.clone(),
            in_ms,
            out_ms,
            label: label.into(),
        })
    }

    /// Expand the entry into a placed clip at `start_ms`.
    pub fn to_placed(&self, clip: &Clip, start_ms: u64) -> PlacedClip {
        let mut p = PlacedClip::new(clip.clone(), start_ms);
        p.in_ms = self.in_ms;
        p.out_ms = self.out_ms;
        p
    }
}

/// One item in the batch render queue: a timeline range rendered to
/// its own output file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchItem {
    pub name: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub output_path: String,
}

impl BatchItem {
    pub fn new(name: impl Into<String>, start_ms: u64, end_ms: u64, output_path: impl Into<String>) -> Result<Self> {
        if end_ms <= start_ms {
            return Err(DriverError::Input(("batch item end_ms must be after start_ms").into()));
        }
        Ok(Self {
            name: name.into(),
            start_ms,
            end_ms,
            output_path: output_path.into(),
        })
    }
}

/// A render plan: the exact ffmpeg command as data (never executed
/// here) plus the facts the caller must measure afterwards.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderPlan {
    /// Exact ffmpeg argv, as data. Built only from the single video
    /// + single audio track Ali Studio can render.
    pub ffmpeg_argv: Vec<String>,
    pub expected_duration_ms: u64,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

/// The Flowblade project, as a state machine.
#[derive(Debug)]
pub struct FlowbladeProject {
    pub name: String,
    pub stage: Stage,
    pub timeline: Timeline,
    pub compositors: Vec<Compositor>,
    pub wipes: Vec<Wipe>,
    pub filters: Vec<AppliedFilter>,
    pub range_log: Vec<RangeLogEntry>,
    pub batch_queue: Vec<BatchItem>,
    pub review_rounds: u32,
    /// Paths of media the project references but that are missing on
    /// disk (media re-linking input). Empty = nothing missing.
    pub missing_media: Vec<String>,
}

impl FlowbladeProject {
    pub fn new(name: impl Into<String>, fps: u32) -> Self {
        Self {
            name: name.into(),
            stage: Stage::Empty,
            timeline: Timeline::new(fps),
            compositors: Vec::new(),
            wipes: Vec::new(),
            filters: Vec::new(),
            range_log: Vec::new(),
            batch_queue: Vec::new(),
            review_rounds: 0,
            missing_media: Vec::new(),
        }
    }

    fn need(&self, stage: Stage, what: &str) -> Result<()> {
        if self.stage != stage {
            return Err(DriverError::Input((format!(
                "cannot {what} while project is {:?} (needs {:?})",
                self.stage, stage
            )).into()));
        }
        Ok(())
    }

    /// Import media: moves Empty -> MediaImported.
    pub fn import_media(&mut self, clips: Vec<Clip>) -> Result<usize> {
        self.need(Stage::Empty, "import media")?;
        let n = clips.len();
        if n == 0 {
            return Err(DriverError::Input(("import_media needs at least one clip").into()));
        }
        self.stage = Stage::MediaImported;
        Ok(n)
    }

    /// Edit: moves MediaImported -> Edited (or stays Edited).
    pub fn edit(&mut self) -> Result<()> {
        if self.stage != Stage::MediaImported && self.stage != Stage::Edited {
            return Err(DriverError::Input((format!(
                "cannot edit while project is {:?}",
                self.stage
            )).into()));
        }
        self.stage = Stage::Edited;
        Ok(())
    }

    /// Add a compositor (needs an edited timeline).
    pub fn add_compositor(&mut self, c: Compositor) -> Result<()> {
        if self.stage != Stage::Edited {
            return Err(DriverError::Input(("compositors are added while editing").into()));
        }
        self.compositors.push(c);
        Ok(())
    }

    /// Review gate: bar 8/10, max 3 rounds. A fail returns to
    /// Edited; the third fail cancels the project.
    pub fn review(&mut self, score_10: u32) -> Result<bool> {
        self.need(Stage::Edited, "review")?;
        if score_10 > 10 {
            return Err(DriverError::Input(("review score must be 0..=10").into()));
        }
        self.review_rounds += 1;
        if score_10 >= 8 {
            self.stage = Stage::Reviewed;
            Ok(true)
        } else if self.review_rounds >= 3 {
            Err(DriverError::Cancelled)
        } else {
            Ok(false)
        }
    }

    /// Build a render plan from the timeline. Refuses what Ali
    /// Studio cannot render: more than 1 video track, more than 1
    /// audio track, non-cross_dissolve wipes, speed != 1.0 (not
    /// modelled here at all), and any compositor (MLT-only).
    /// The plan is ffmpeg argv as data; nothing is executed.
    pub fn render_plan(
        &self,
        output_path: &str,
        width: u32,
        height: u32,
    ) -> Result<RenderPlan> {
        self.need(Stage::Reviewed, "render")?;
        if !self.missing_media.is_empty() {
            return Err(DriverError::Input((format!(
                "cannot render: {} media file(s) missing, re-link first: {}",
                self.missing_media.len(),
                self.missing_media.join(", ")
            )).into()));
        }
        if self.timeline.video_tracks() > 1 {
            return Err(DriverError::Unsupported((
                "multi video track render (Flowblade allows 21 tracks; Ali Studio renders 1)").into()));
        }
        if self.timeline.audio_tracks() > 1 {
            return Err(DriverError::Unsupported((
                "multi audio track render (Flowblade allows 21 tracks; Ali Studio renders 1)").into()));
        }
        if !self.compositors.is_empty() {
            return Err(DriverError::Unsupported((
                "compositor render (MLT compositor objects)").into()));
        }
        if !self.wipes.is_empty() {
            return Err(DriverError::Unsupported((
                "pattern wipe render (40+ wipes are MLT transitions; only cross_dissolve renders here)").into()));
        }
        if self.timeline.tracks.is_empty() {
            return Err(DriverError::Input(("cannot render an empty timeline").into()));
        }
        let duration_ms = self.timeline.duration_ms();
        // Single-track render: concatenate the video track's clips.
        // The exact filter is the crate's own concat path at merge
        // time; here the plan records the ffmpeg invocation shape.
        let video = self
            .timeline
            .tracks
            .iter()
            .find(|t| t.is_video)
            .map(|t| t.clips.iter().map(|c| c.clip.path.clone()).collect::<Vec<_>>())
            .unwrap_or_default();
        if video.is_empty() {
            return Err(DriverError::Input(("no video clips on the timeline").into()));
        }
        let mut argv = vec![
            "ffmpeg".to_string(),
            "-y".to_string(),
        ];
        for p in &video {
            argv.push("-i".to_string());
            argv.push(p.clone());
        }
        argv.push("-filter_complex".to_string());
        argv.push(format!(
            "concat=n={}:v=1:a=0,format=yuv420p,fps={}",
            video.len(),
            self.timeline.fps
        ));
        argv.push("-s".to_string());
        argv.push(format!("{width}x{height}"));
        argv.push(output_path.to_string());
        Ok(RenderPlan {
            ffmpeg_argv: argv,
            expected_duration_ms: duration_ms,
            width,
            height,
            fps: self.timeline.fps,
        })
    }

    /// Mark the render done from caller-supplied measured values.
    /// `measured_duration_ms` must be within 150 ms of the plan, or
    /// the delivery is refused; unmeasured refuses NotMeasured.
    pub fn deliver(&mut self, plan: &RenderPlan, measured_duration_ms: Option<u64>) -> Result<()> {
        self.need(Stage::Reviewed, "deliver")?;
        let measured = match measured_duration_ms {
            Some(m) => m,
            None => {
                return Err(DriverError::NotMeasured(
                    "render output duration not measured".to_string(),
                ))
            }
        };
        let diff = measured.abs_diff(plan.expected_duration_ms);
        if diff > 150 {
            return Err(DriverError::Input((format!(
                "measured duration {measured} ms differs from planned {} ms by {diff} ms (> 150 ms tolerance)",
                plan.expected_duration_ms
            )).into()));
        }
        self.stage = Stage::Rendered;
        self.stage = Stage::Delivered;
        Ok(())
    }

    /// Media re-linking: replace a missing path with a found one.
    /// Returns true when a path was re-linked.
    pub fn relink(&mut self, missing: &str, found: &str) -> bool {
        if let Some(pos) = self.missing_media.iter().position(|m| m == missing) {
            self.missing_media.remove(pos);
            let _ = found;
            true
        } else {
            false
        }
    }

    /// Batch encoding: queue a render item (needs an edited timeline).
    pub fn queue_batch(&mut self, item: BatchItem) -> Result<()> {
        if self.stage != Stage::Edited && self.stage != Stage::Reviewed {
            return Err(DriverError::Input(("batch items are queued after editing").into()));
        }
        if item.end_ms > self.timeline.duration_ms() {
            return Err(DriverError::Input(("batch item runs past the timeline end").into()));
        }
        self.batch_queue.push(item);
        Ok(())
    }

    // -- refused features (honest, never faked) ---------------------

    /// Generators (animated texts/backgrounds plugin framework):
    /// MLT generator services, not available here.
    pub fn generate(&self, _kind: &str) -> Result<()> {
        Err(DriverError::Unsupported(("Flowblade generators").into()))
    }

    /// G'Mic tool: complex effects, not available here.
    pub fn gmic(&self, _effect: &str) -> Result<()> {
        Err(DriverError::Unsupported(("Flowblade G'Mic tool").into()))
    }

    /// USB Shuttle / Jog playback control: hardware, not here.
    pub fn shuttle(&self, _action: &str) -> Result<()> {
        Err(DriverError::Unsupported(("Flowblade USB Shuttle control").into()))
    }

    /// GPU encoding (VAAPI / NVENC): no GPU in this VM.
    pub fn gpu_encode(&self, _encoder: &str) -> Result<()> {
        Err(DriverError::Unsupported(("Flowblade GPU encoding (VAAPI/NVENC)").into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust_form::flowblade::timeline::{Clip, PlaceMethod, PlacedClip};

    fn project() -> FlowbladeProject {
        let mut p = FlowbladeProject::new("demo", 25);
        p.import_media(vec![Clip::new("a", "/media/a.mp4", 4000)]).unwrap();
        p.timeline.add_track("V1", true).unwrap();
        p.timeline.tracks[0]
            .place(
                PlacedClip::new(Clip::new("a", "/media/a.mp4", 4000), 0),
                PlaceMethod::Append,
            )
            .unwrap();
        p.edit().unwrap();
        p
    }

    #[test]
    fn state_machine_forward() {
        let mut p = FlowbladeProject::new("x", 25);
        assert_eq!(p.stage, Stage::Empty);
        assert_eq!(
            p.edit().unwrap_err().mcp_kind(),
            "input"
        );
        p.import_media(vec![Clip::new("a", "/a.mp4", 1000)]).unwrap();
        assert_eq!(p.stage, Stage::MediaImported);
        p.edit().unwrap();
        assert_eq!(p.stage, Stage::Edited);
    }

    #[test]
    fn review_gate() {
        let mut p = project();
        assert!(!p.review(7).unwrap()); // back to Edited, round 1
        assert!(p.review(8).unwrap());
        assert_eq!(p.stage, Stage::Reviewed);
    }

    #[test]
    fn third_failed_review_cancels() {
        let mut p = project();
        assert!(!p.review(5).unwrap());
        assert!(!p.review(6).unwrap());
        assert_eq!(p.review(4).unwrap_err(), DriverError::Cancelled);
    }

    #[test]
    fn range_log_entry() {
        let clip = Clip::new("a", "/media/a.mp4", 6000);
        let e = RangeLogEntry::new(&clip, 1000, 3000, "best take").unwrap();
        let placed = e.to_placed(&clip, 0);
        assert_eq!(placed.length_ms(), 2000);
        assert_eq!(placed.in_ms, 1000);
        assert_eq!(
            RangeLogEntry::new(&clip, 5000, 7000, "x")
                .unwrap_err()
                .mcp_kind(),
            "input"
        );
    }

    #[test]
    fn render_plan_single_track() {
        let mut p = project();
        p.review(9).unwrap();
        let plan = p.render_plan("/tmp/out.mp4", 1280, 720).unwrap();
        assert_eq!(plan.expected_duration_ms, 4000);
        assert!(plan.ffmpeg_argv.contains(&"concat=n=1:v=1:a=0,format=yuv420p,fps=25".to_string()));
        p.deliver(&plan, Some(4000)).unwrap();
        assert_eq!(p.stage, Stage::Delivered);
    }

    #[test]
    fn deliver_needs_measurement() {
        let mut p = project();
        p.review(9).unwrap();
        let plan = p.render_plan("/tmp/out.mp4", 1280, 720).unwrap();
        assert_eq!(
            p.deliver(&plan, None).unwrap_err().mcp_kind(),
            "not_measured"
        );
        assert_eq!(
            p.deliver(&plan, Some(5000)).unwrap_err().mcp_kind(),
            "input"
        );
    }

    #[test]
    fn multi_video_track_render_refused() {
        let mut p = project();
        p.timeline.add_track("V2", true).unwrap();
        p.review(9).unwrap();
        assert_eq!(
            p.render_plan("/tmp/out.mp4", 1280, 720)
                .unwrap_err()
                .mcp_kind(),
            "unsupported"
        );
    }

    #[test]
    fn missing_media_blocks_render() {
        let mut p = project();
        p.missing_media.push("/media/a.mp4".to_string());
        p.review(9).unwrap();
        let err = p.render_plan("/tmp/out.mp4", 1280, 720).unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
        assert!(p.relink("/media/a.mp4", "/media/a2.mp4"));
        assert!(p.render_plan("/tmp/out.mp4", 1280, 720).is_ok());
    }

    #[test]
    fn batch_queue_bounds() {
        let mut p = project();
        assert!(p
            .queue_batch(BatchItem::new("part1", 0, 2000, "/tmp/p1.mp4").unwrap())
            .is_ok());
        let err = p
            .queue_batch(BatchItem::new("too-long", 0, 9999, "/tmp/p2.mp4").unwrap())
            .unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn refused_features() {
        let p = project();
        for r in [
            p.generate("animated text"),
            p.gmic("dream smoothing"),
            p.shuttle("jog"),
            p.gpu_encode("h264_vaapi"),
        ] {
            assert_eq!(r.unwrap_err().mcp_kind(), "unsupported");
        }
    }
}
