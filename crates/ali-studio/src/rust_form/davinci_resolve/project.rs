//! DEDUP at merge: local error dropped for `DriverError`
//! (`Cancelled` is a unit variant; its message is not preserved)
//! and local `ReviewGate` dropped for shared `rust_form::ReviewGate`
//! (bar 8, max 3 rounds; score 0 recorded as axis 1, round-9
//! precedent; 3rd failed round is `Cancelled`). `Timeline` stays
//! module-local: millisecond single-track append/smart-insert model,
//! genuinely different from crate Timeline v0.2 (opentake precedent).
//! `ResolveProject` no longer derives `PartialEq` (shared gate has none).
//! The page model and project state machine.
//!
//! One project, eight specialised pages, one shared timeline. A page is
//! a view plus a toolset, never a copy; switching pages never loses work.
//! The Photo page exists in the enum so the list is complete, but every
//! Photo operation is refused — Ali Studio is a video tool.

use super::color::ColorNodeGraph;
use super::deliver::DeliverQueue;
use super::fairlight::FairlightMix;
use super::fusion::FusionGraph;
use crate::driver_common::DriverError;
use crate::rust_form::{AxisScore, Result, ReviewGate};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Media,
    Photo,
    Cut,
    Edit,
    Fusion,
    Color,
    Fairlight,
    Deliver,
}

impl Page {
    pub const ALL: [Page; 8] = [
        Page::Media,
        Page::Photo,
        Page::Cut,
        Page::Edit,
        Page::Fusion,
        Page::Color,
        Page::Fairlight,
        Page::Deliver,
    ];

    /// Professional working order (a recommendation, not a lock):
    /// correct -> grade -> audio -> effects -> export.
    pub const RECOMMENDED_ORDER: [Page; 7] = [
        Page::Media,
        Page::Cut,
        Page::Edit,
        Page::Color,
        Page::Fairlight,
        Page::Fusion,
        Page::Deliver,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Page::Media => "media",
            Page::Photo => "photo",
            Page::Cut => "cut",
            Page::Edit => "edit",
            Page::Fusion => "fusion",
            Page::Color => "color",
            Page::Fairlight => "fairlight",
            Page::Deliver => "deliver",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipKind {
    Video,
    Audio,
    Image,
}

/// Media-pool clip: metadata only, never the bytes.
#[derive(Debug, Clone, PartialEq)]
pub struct MediaClip {
    pub name: String,
    pub duration_ms: u64,
    pub kind: ClipKind,
    pub tags: Vec<String>,
    pub metadata: Vec<(String, String)>,
}

impl MediaClip {
    pub fn new(name: impl Into<String>, duration_ms: u64, kind: ClipKind) -> Self {
        Self { name: name.into(), duration_ms, kind, tags: Vec::new(), metadata: Vec::new() }
    }
    pub fn with_tag(mut self, tag: impl Into<String>) -> Self {
        self.tags.push(tag.into());
        self
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MediaBin {
    pub name: String,
    /// Clip names held in this bin (organisation only).
    pub clips: Vec<String>,
}

/// A bin defined by a metadata filter instead of a fixed list.
#[derive(Debug, Clone, PartialEq)]
pub struct SmartBin {
    pub name: String,
    pub tag_filter: Option<String>,
    pub kind_filter: Option<ClipKind>,
}

impl SmartBin {
    pub fn matching<'a>(&self, clips: &'a [MediaClip]) -> Vec<&'a str> {
        clips
            .iter()
            .filter(|clip| {
                self.tag_filter.as_ref().map_or(true, |tag| clip.tags.iter().any(|t| t == tag))
                    && self.kind_filter.map_or(true, |kind| clip.kind == kind)
            })
            .map(|clip| clip.name.as_str())
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct MediaPool {
    pub clips: Vec<MediaClip>,
    pub bins: Vec<MediaBin>,
    pub smart_bins: Vec<SmartBin>,
}

impl MediaPool {
    pub fn add_clip(&mut self, clip: MediaClip) -> Result<()> {
        if clip.name.trim().is_empty() {
            return Err(DriverError::Input("media clip name is empty".to_string()));
        }
        if clip.duration_ms == 0 {
            return Err(DriverError::Input(format!("media clip '{}' has zero duration", clip.name)));
        }
        if self.clips.iter().any(|c| c.name == clip.name) {
            return Err(DriverError::Input(format!("media clip '{}' is already in the pool", clip.name)));
        }
        self.clips.push(clip);
        Ok(())
    }

    pub fn get(&self, name: &str) -> Option<&MediaClip> {
        self.clips.iter().find(|c| c.name == name)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransitionKind {
    Cut,
    CrossDissolve { overlap_ms: u64 },
    Wipe,
    Push,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TimelineClip {
    pub name: String,
    pub start_ms: u64,
    pub duration_ms: u64,
    /// Only 1.0 renders in Ali Studio today; anything else is refused.
    pub speed: f64,
    /// Transition into this clip from the previous one.
    pub transition_in: TransitionKind,
}

impl TimelineClip {
    pub fn end_ms(&self) -> u64 {
        self.start_ms + self.duration_ms
    }
}

/// The single shared timeline: one video track, one audio track.
/// Multi-track render and multicam are refused, never silently flattened.
#[derive(Debug, Clone, PartialEq)]
pub struct Timeline {
    pub clips: Vec<TimelineClip>,
    pub video_tracks: u32,
    pub audio_tracks: u32,
}

impl Default for Timeline {
    fn default() -> Self {
        Self { clips: Vec::new(), video_tracks: 1, audio_tracks: 1 }
    }
}

impl Timeline {
    pub fn duration_ms(&self) -> u64 {
        self.clips.iter().map(|c| c.end_ms()).max().unwrap_or(0)
    }

    pub fn set_video_tracks(&mut self, tracks: u32) -> Result<()> {
        if tracks > 1 {
            return Err(DriverError::Unsupported(format!(
                "multi-track video render ({tracks} tracks) is unsupported: the engine renders one video track"
            )));
        }
        if tracks == 0 {
            return Err(DriverError::Input("a timeline needs at least one video track".to_string()));
        }
        self.video_tracks = tracks;
        Ok(())
    }

    fn check_clip(name: &str, duration_ms: u64, speed: f64, transition: TransitionKind) -> Result<u64> {
        if duration_ms == 0 {
            return Err(DriverError::Input(format!("timeline clip '{name}' has zero duration")));
        }
        if (speed - 1.0).abs() > f64::EPSILON {
            return Err(DriverError::Unsupported(format!(
                "clip '{name}' speed {speed} is unsupported: only speed 1.0 renders"
            )));
        }
        match transition {
            TransitionKind::Cut => Ok(0),
            TransitionKind::CrossDissolve { overlap_ms } => {
                if overlap_ms >= duration_ms {
                    return Err(DriverError::Input(format!(
                        "cross-dissolve overlap {overlap_ms} ms must be shorter than clip '{name}' ({duration_ms} ms)"
                    )));
                }
                Ok(overlap_ms)
            }
            TransitionKind::Wipe | TransitionKind::Push => Err(DriverError::Unsupported(format!(
                "transition into '{name}' is unsupported: only cut and cross_dissolve render"
            ))),
        }
    }

    /// Cut-page Append: place the clip after the current end (a
    /// cross-dissolve overlap pulls it earlier by the overlap).
    pub fn append(
        &mut self,
        name: impl Into<String>,
        duration_ms: u64,
        speed: f64,
        transition_in: TransitionKind,
    ) -> Result<u64> {
        let name = name.into();
        let overlap = Self::check_clip(&name, duration_ms, speed, transition_in)?;
        let start = self.duration_ms().saturating_sub(overlap);
        self.clips.push(TimelineClip { name, start_ms: start, duration_ms, speed, transition_in });
        Ok(start)
    }

    /// Cut-page Smart Insert: insert at the playhead, rippling later
    /// clips later by the inserted duration.
    pub fn smart_insert(
        &mut self,
        at_ms: u64,
        name: impl Into<String>,
        duration_ms: u64,
        speed: f64,
    ) -> Result<()> {
        let name = name.into();
        Self::check_clip(&name, duration_ms, speed, TransitionKind::Cut)?;
        if at_ms > self.duration_ms() {
            return Err(DriverError::Input(format!(
                "smart insert at {at_ms} ms is past the timeline end ({} ms); use append",
                self.duration_ms()
            )));
        }
        for clip in &mut self.clips {
            if clip.start_ms >= at_ms {
                clip.start_ms += duration_ms;
            }
        }
        self.clips.push(TimelineClip {
            name,
            start_ms: at_ms,
            duration_ms,
            speed,
            transition_in: TransitionKind::Cut,
        });
        self.clips.sort_by_key(|c| c.start_ms);
        Ok(())
    }

    pub fn multicam(&self) -> Result<()> {
        Err(DriverError::Unsupported("multicam editing/render is unsupported: one video track only".to_string()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectState {
    Empty,
    MediaImported,
    Edited,
    Colored,
    Mixed,
    Reviewed,
    Delivered,
    Cancelled,
}

impl ProjectState {
    pub fn as_str(self) -> &'static str {
        match self {
            ProjectState::Empty => "empty",
            ProjectState::MediaImported => "media_imported",
            ProjectState::Edited => "edited",
            ProjectState::Colored => "colored",
            ProjectState::Mixed => "mixed",
            ProjectState::Reviewed => "reviewed",
            ProjectState::Delivered => "delivered",
            ProjectState::Cancelled => "cancelled",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ResolveProject {
    pub name: String,
    pub page: Page,
    pub state: ProjectState,
    pub timeline: Timeline,
    pub media: MediaPool,
    pub color: ColorNodeGraph,
    pub audio: FairlightMix,
    pub fusion: FusionGraph,
    pub deliver: DeliverQueue,
    /// Shared review gate (bar 8/10, max 3 rounds).
    pub review: ReviewGate,
}

impl ResolveProject {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            page: Page::Media,
            state: ProjectState::Empty,
            timeline: Timeline::default(),
            media: MediaPool::default(),
            color: ColorNodeGraph::new(),
            audio: FairlightMix::default(),
            fusion: FusionGraph::new(),
            deliver: DeliverQueue::new(),
            review: ReviewGate::default(),
        }
    }

    fn require(&self, allowed: &[ProjectState], action: &str) -> Result<()> {
        if self.state == ProjectState::Cancelled {
            // Cancelled is a unit variant; the action name is not preserved.
            return Err(DriverError::Cancelled);
        }
        if allowed.contains(&self.state) {
            Ok(())
        } else {
            Err(DriverError::Input(format!(
                "cannot {action} in state '{}'; expected one of: {}",
                self.state.as_str(),
                allowed.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
            )))
        }
    }

    /// Switching pages never loses work: the timeline and every page's
    /// plan stay exactly as they were. Photo is refused outright.
    pub fn switch_page(&mut self, page: Page) -> Result<()> {
        if page == Page::Photo {
            return Err(DriverError::Unsupported(
                "the Photo page is out of scope: Ali Studio is a video tool".to_string(),
            ));
        }
        self.page = page;
        Ok(())
    }

    pub fn photo_operation(&self, operation: &str) -> Result<()> {
        Err(DriverError::Unsupported(format!(
            "Photo page operation '{operation}' is unsupported: Ali Studio is a video tool"
        )))
    }

    pub fn import_media(&mut self, clip: MediaClip) -> Result<()> {
        self.require(&[ProjectState::Empty, ProjectState::MediaImported], "import media")?;
        self.media.add_clip(clip)?;
        self.page = Page::Media;
        self.state = ProjectState::MediaImported;
        Ok(())
    }

    /// Append an imported clip to the shared timeline (Cut/Edit pages).
    pub fn append_clip(
        &mut self,
        clip_name: &str,
        speed: f64,
        transition_in: TransitionKind,
    ) -> Result<u64> {
        self.require(&[ProjectState::MediaImported, ProjectState::Edited], "edit the timeline")?;
        let duration = self
            .media
            .get(clip_name)
            .ok_or_else(|| DriverError::Input(format!("clip '{clip_name}' is not in the media pool")))?
            .duration_ms;
        let start = self.timeline.append(clip_name, duration, speed, transition_in)?;
        self.page = Page::Edit;
        self.state = ProjectState::Edited;
        Ok(start)
    }

    pub fn set_color_graph(&mut self, graph: ColorNodeGraph) -> Result<Vec<String>> {
        self.require(&[ProjectState::Edited, ProjectState::Colored], "grade")?;
        let warnings = graph.validate()?;
        self.color = graph;
        self.page = Page::Color;
        self.state = ProjectState::Colored;
        Ok(warnings)
    }

    pub fn set_fairlight_mix(&mut self, mix: FairlightMix) -> Result<Vec<String>> {
        self.require(&[ProjectState::Colored, ProjectState::Mixed], "mix audio")?;
        let warnings = mix.validate()?;
        self.audio = mix;
        self.page = Page::Fairlight;
        self.state = ProjectState::Mixed;
        Ok(warnings)
    }

    /// True once a review round reached the 8/10 bar.
    pub fn review_passed(&self) -> bool {
        self.review.passed()
    }

    /// True after 3 failed review rounds (the project is cancelled).
    pub fn review_cancelled(&self) -> bool {
        self.review.rounds_used >= self.review.max_rounds && !self.review.passed()
    }

    /// Submit a review score on the shared gate, preserving the work
    /// dir's semantics: score > 10 is `Input` (checked first), a
    /// submit after cancellation is `Cancelled`, after a pass is
    /// `Input`, a score of 0 is recorded as axis 1 (shared axes are
    /// 1..=10; still below bar 8), and the 3rd failed round is
    /// `Cancelled` (unit variant; message not preserved).
    fn submit_review(&mut self, score: u32) -> Result<bool> {
        if score > 10 {
            return Err(DriverError::Input(format!(
                "review score {score} is above the 0-10 scale"
            )));
        }
        if self.review_cancelled() {
            return Err(DriverError::Cancelled);
        }
        if self.review.passed() {
            return Err(DriverError::Input("review gate already passed".to_string()));
        }
        let passed = self
            .review
            .record_round(vec![AxisScore::new("overall", (score.max(1)) as u8)?])?;
        if !passed && self.review_cancelled() {
            return Err(DriverError::Cancelled);
        }
        Ok(passed)
    }

    /// Submit a review score. `Ok(true)` = passed, `Ok(false)` = failed
    /// round (revise and resubmit), 3rd failure cancels the project.
    pub fn review(&mut self, score: u32) -> Result<bool> {
        self.require(&[ProjectState::Mixed], "review")?;
        match self.submit_review(score) {
            Ok(true) => {
                self.state = ProjectState::Reviewed;
                Ok(true)
            }
            Ok(false) => Ok(false),
            Err(err) => {
                if matches!(err, DriverError::Cancelled) {
                    self.state = ProjectState::Cancelled;
                }
                Err(err)
            }
        }
    }

    /// Deliver: every queued job must verify from a measured duration.
    pub fn deliver(&mut self) -> Result<Vec<String>> {
        self.require(&[ProjectState::Reviewed], "deliver")?;
        let receipts = self.deliver.verify_all()?;
        self.page = Page::Deliver;
        self.state = ProjectState::Delivered;
        Ok(receipts)
    }

    // ---- Refusal table (all Unsupported, named) ----

    pub fn render(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "rendering a grade/Fusion comp/timeline from this shape is unsupported: plans only, no compositor or colour engine".to_string(),
        ))
    }

    pub fn transcribe(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "transcription/text-based editing is a Studio Neural Engine feature and unsupported (no weights)".to_string(),
        ))
    }

    pub fn neural_engine(&self, feature: &str) -> Result<()> {
        Err(DriverError::Unsupported(format!(
            "Neural Engine feature '{feature}' (Magic Mask, Smart Reframe, Super Scale, Voice Isolation, scene-cut detection…) is Studio-only and unsupported"
        )))
    }

    pub fn noise_reduction(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "temporal/spatial noise reduction, motion blur and de-flicker are Studio-only and unsupported".to_string(),
        ))
    }

    pub fn hdr(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "HDR grading/delivery (PQ/HLG, Dolby Vision, HDR10+) is Studio-only; Ali Studio is SDR".to_string(),
        ))
    }

    pub fn scripting(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "Resolve Python/external scripting is Studio-only and unsupported; Ali Studio has its own MCP server — do not confuse the two".to_string(),
        ))
    }

    pub fn import_project_file(&self, path: &str) -> Result<()> {
        Err(DriverError::Unsupported(format!(
            "importing Resolve project file '{path}' (.drp) is unsupported: proprietary format, no reader may be built"
        )))
    }

    pub fn collaboration(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "multi-user collaboration / Blackmagic Cloud is unsupported: needs an account and Studio".to_string(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::color::ColorNodeGraph;
    use super::super::deliver::{DeliverJob, DeliverPreset};

    fn edited_project() -> ResolveProject {
        let mut p = ResolveProject::new("demo");
        p.import_media(MediaClip::new("a.mp4", 2000, ClipKind::Video).with_tag("hero")).unwrap();
        p.import_media(MediaClip::new("b.mp4", 2000, ClipKind::Video)).unwrap();
        p.append_clip("a.mp4", 1.0, TransitionKind::Cut).unwrap();
        p.append_clip("b.mp4", 1.0, TransitionKind::CrossDissolve { overlap_ms: 500 }).unwrap();
        p
    }

    #[test]
    fn eight_pages_photo_refused() {
        assert_eq!(Page::ALL.len(), 8);
        let mut p = ResolveProject::new("x");
        for page in Page::RECOMMENDED_ORDER {
            p.switch_page(page).unwrap();
            assert_eq!(p.page, page);
        }
        assert_eq!(p.switch_page(Page::Photo).unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(p.photo_operation("grade still").unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn switching_pages_never_loses_work() {
        let mut p = edited_project();
        let duration = p.timeline.duration_ms();
        p.switch_page(Page::Color).unwrap();
        p.switch_page(Page::Fairlight).unwrap();
        p.switch_page(Page::Edit).unwrap();
        assert_eq!(p.timeline.duration_ms(), duration);
        assert_eq!(p.timeline.clips.len(), 2);
    }

    #[test]
    fn cross_dissolve_subtracts_overlap() {
        let p = edited_project();
        assert_eq!(p.timeline.duration_ms(), 3500);
        assert_eq!(p.state, ProjectState::Edited);
    }

    #[test]
    fn smart_bin_filters_by_tag_and_kind() {
        let mut pool = MediaPool::default();
        pool.add_clip(MediaClip::new("a.mp4", 1000, ClipKind::Video).with_tag("hero")).unwrap();
        pool.add_clip(MediaClip::new("b.wav", 1000, ClipKind::Audio).with_tag("hero")).unwrap();
        let bin = SmartBin {
            name: "Hero video".to_string(),
            tag_filter: Some("hero".to_string()),
            kind_filter: Some(ClipKind::Video),
        };
        assert_eq!(bin.matching(&pool.clips), vec!["a.mp4"]);
    }

    #[test]
    fn smart_insert_ripples_later_clips() {
        let mut t = Timeline::default();
        t.append("a", 2000, 1.0, TransitionKind::Cut).unwrap();
        t.append("b", 2000, 1.0, TransitionKind::Cut).unwrap();
        t.smart_insert(2000, "insert", 1000, 1.0).unwrap();
        assert_eq!(t.duration_ms(), 5000);
        assert_eq!(t.clips[2].name, "b");
        assert_eq!(t.clips[2].start_ms, 3000);
    }

    #[test]
    fn engine_limits_are_unsupported() {
        let mut t = Timeline::default();
        assert_eq!(t.set_video_tracks(2).unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(t.append("a", 1000, 2.0, TransitionKind::Cut).unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(t.append("a", 1000, 1.0, TransitionKind::Wipe).unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(t.multicam().unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn full_state_machine_to_delivered() {
        let mut p = edited_project();
        p.set_color_graph(ColorNodeGraph::starter_tree()).unwrap();
        assert_eq!(p.state, ProjectState::Colored);
        p.set_fairlight_mix(FairlightMix::default()).unwrap();
        assert_eq!(p.state, ProjectState::Mixed);
        assert!(!p.review(6).unwrap());
        assert_eq!(p.state, ProjectState::Mixed);
        assert!(p.review(9).unwrap());
        assert_eq!(p.state, ProjectState::Reviewed);
        p.deliver
            .add_job(DeliverJob {
                preset: DeliverPreset::Reels,
                output: "reels.mp4".to_string(),
                expected_duration_ms: 3500,
                measured_duration_ms: Some(3543),
            })
            .unwrap();
        let receipts = p.deliver().unwrap();
        assert_eq!(receipts.len(), 1);
        assert_eq!(p.state, ProjectState::Delivered);
        assert_eq!(p.page, Page::Deliver);
    }

    #[test]
    fn empty_grade_is_legal() {
        let mut p = edited_project();
        assert!(p.set_color_graph(ColorNodeGraph::new()).unwrap().is_empty());
        assert_eq!(p.state, ProjectState::Colored);
    }

    #[test]
    fn third_failed_review_cancels() {
        let mut p = edited_project();
        p.set_color_graph(ColorNodeGraph::new()).unwrap();
        p.set_fairlight_mix(FairlightMix::default()).unwrap();
        assert!(!p.review(5).unwrap());
        assert!(!p.review(6).unwrap());
        assert_eq!(p.review(7).unwrap_err().mcp_kind(), "cancelled");
        assert_eq!(p.state, ProjectState::Cancelled);
        assert_eq!(p.deliver().unwrap_err().mcp_kind(), "cancelled");
    }

    #[test]
    fn out_of_order_transitions_are_input_errors() {
        let mut p = ResolveProject::new("x");
        assert_eq!(p.set_color_graph(ColorNodeGraph::new()).unwrap_err().mcp_kind(), "input");
        assert_eq!(p.review(9).unwrap_err().mcp_kind(), "input");
        assert_eq!(p.deliver().unwrap_err().mcp_kind(), "input");
        assert_eq!(p.append_clip("missing.mp4", 1.0, TransitionKind::Cut).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn unmeasured_delivery_is_not_claimed() {
        let mut p = edited_project();
        p.set_color_graph(ColorNodeGraph::new()).unwrap();
        p.set_fairlight_mix(FairlightMix::default()).unwrap();
        p.review(8).unwrap();
        p.deliver
            .add_job(DeliverJob {
                preset: DeliverPreset::Master,
                output: "master.mp4".to_string(),
                expected_duration_ms: 3500,
                measured_duration_ms: None,
            })
            .unwrap();
        assert_eq!(p.deliver().unwrap_err().mcp_kind(), "not_measured");
        assert_eq!(p.state, ProjectState::Reviewed);
    }

    #[test]
    fn refusal_table_is_all_unsupported() {
        let p = ResolveProject::new("x");
        for result in [
            p.render(),
            p.transcribe(),
            p.neural_engine("Magic Mask"),
            p.noise_reduction(),
            p.hdr(),
            p.scripting(),
            p.import_project_file("project.drp"),
            p.collaboration(),
        ] {
            assert_eq!(result.unwrap_err().mcp_kind(), "unsupported");
        }
    }
}
