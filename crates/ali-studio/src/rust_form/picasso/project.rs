//! The eight-page suite as a state machine.
//!
//! Picasso Suite organises its tools across eight pages in Resolve's
//! order: Media, Photo, Cut, Edit, Fusion, Color, Fairlight, Deliver.
//! A project walks the pages in order; any page can be revisited, but
//! Deliver requires the edit, colour and audio stages to have been
//! visited. Every change is a command and is logged for undo, mirroring
//! the README's no-panic rule.

use super::deliver::{Preset, RenderJob, RenderQueue};
use super::timeline::Timeline;
use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// The eight pages, in Resolve's order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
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
    pub fn name(&self) -> &'static str {
        match self {
            Page::Media => "Media",
            Page::Photo => "Photo",
            Page::Cut => "Cut",
            Page::Edit => "Edit",
            Page::Fusion => "Fusion",
            Page::Color => "Color",
            Page::Fairlight => "Fairlight",
            Page::Deliver => "Deliver",
        }
    }

    /// Pages in order.
    pub fn all() -> [Page; 8] {
        [
            Page::Media,
            Page::Photo,
            Page::Cut,
            Page::Edit,
            Page::Fusion,
            Page::Color,
            Page::Fairlight,
            Page::Deliver,
        ]
    }
}

/// Delivery receipt: what Deliver produced, from caller-supplied
/// measurements only (a render is verified by the engine, never assumed).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DeliveryReceipt {
    pub preset_name: String,
    pub duration_ms: u64,
    pub frames: u64,
    pub output: String,
    pub verified: bool,
}

/// One project walking the eight pages.
#[derive(Debug)]
pub struct PicassoProject {
    pub name: String,
    pub timeline: Timeline,
    pub current: Page,
    /// Pages visited at least once, in visit order.
    pub visited: Vec<Page>,
    /// Command log (every change is a command).
    pub commands: Vec<String>,
    pub queue: RenderQueue,
}

impl PicassoProject {
    pub fn new(name: &str, timeline: Timeline) -> Result<Self> {
        if name.is_empty() {
            return Err(DriverError::Input(
                "project name must not be empty".to_string(),
            ));
        }
        Ok(PicassoProject {
            name: name.to_string(),
            timeline,
            current: Page::Media,
            visited: vec![Page::Media],
            commands: Vec::new(),
            queue: RenderQueue::new(),
        })
    }

    /// Move to a page. Forward jumps are allowed only to the next
    /// unvisited page in order (the suite walks forward); any visited page
    /// can be revisited freely.
    pub fn go_to(&mut self, page: Page) -> Result<()> {
        if self.visited.contains(&page) {
            self.current = page;
            return Ok(());
        }
        let next_unvisited = Page::all().into_iter().find(|p| !self.visited.contains(p));
        match next_unvisited {
            Some(next) if next == page => {
                self.visited.push(page);
                self.current = page;
                Ok(())
            }
            Some(next) => Err(DriverError::Input(format!(
                "cannot jump to {} before visiting {}",
                page.name(),
                next.name()
            ))),
            None => {
                self.current = page;
                Ok(())
            }
        }
    }

    pub fn has_visited(&self, page: Page) -> bool {
        self.visited.contains(&page)
    }

    /// Record a change as a command (the undo log). Empty commands refused.
    pub fn record_command(&mut self, command: &str) -> Result<()> {
        if command.trim().is_empty() {
            return Err(DriverError::Input("command must not be empty".to_string()));
        }
        self.commands.push(command.to_string());
        Ok(())
    }

    /// Undo the last recorded command (log only; timeline undo lives in
    /// [`Timeline::undo`]).
    pub fn undo_command(&mut self) -> Option<String> {
        self.commands.pop()
    }

    /// Enqueue a render job. Requires the Edit page visited (there must be
    /// an edit to deliver) and a non-empty timeline.
    pub fn enqueue_render(&mut self, preset: Preset, output: &str) -> Result<()> {
        if !self.has_visited(Page::Edit) {
            return Err(DriverError::Input(
                "cannot deliver before the Edit page has been visited".to_string(),
            ));
        }
        let job = RenderJob::new(preset, self.timeline.duration_ms(), output)?;
        self.queue.enqueue(job);
        Ok(())
    }

    /// Deliver: requires Edit, Color and Fairlight visited, at least one
    /// queued job, and a caller-supplied verification flag. The receipt
    /// records `verified` exactly as measured — never assumed true.
    pub fn deliver(&self, verified: bool) -> Result<DeliveryReceipt> {
        for page in [Page::Edit, Page::Color, Page::Fairlight] {
            if !self.has_visited(page) {
                return Err(DriverError::Input(format!(
                    "cannot deliver before the {} page has been visited",
                    page.name()
                )));
            }
        }
        let job = self
            .queue
            .jobs
            .first()
            .ok_or_else(|| DriverError::Input("render queue is empty".to_string()))?;
        Ok(DeliveryReceipt {
            preset_name: job.preset.name.clone(),
            duration_ms: job.timeline_duration_ms,
            frames: job.timeline_duration_ms * u64::from(job.preset.fps) / 1000,
            output: job.output.clone(),
            verified,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::timeline::{Clip, TrackKind};
    use super::*;

    fn project() -> PicassoProject {
        let mut tl = Timeline::new(30, 1920, 1080).unwrap();
        let v = tl.add_track(TrackKind::Video, "V1");
        tl.add_clip(v, Clip::new("a", "a.mp4", 0, 8000).unwrap())
            .unwrap();
        PicassoProject::new("demo", tl).unwrap()
    }

    #[test]
    fn pages_walk_in_order() {
        assert_eq!(Page::all().len(), 8);
        assert_eq!(Page::Media.name(), "Media");
        assert_eq!(Page::Deliver.name(), "Deliver");
    }

    #[test]
    fn go_to_enforces_forward_order_but_allows_revisit() {
        let mut p = project();
        assert!(p.go_to(Page::Edit).is_err()); // Photo, Cut first
        p.go_to(Page::Photo).unwrap();
        p.go_to(Page::Cut).unwrap();
        p.go_to(Page::Edit).unwrap();
        p.go_to(Page::Media).unwrap(); // revisit is free
        assert_eq!(p.current, Page::Media);
    }

    #[test]
    fn new_rejects_empty_name() {
        let tl = Timeline::new(30, 1920, 1080).unwrap();
        assert!(PicassoProject::new("", tl).is_err());
    }

    #[test]
    fn command_log_undo() {
        let mut p = project();
        assert!(p.record_command("").is_err());
        p.record_command("blade a at 1500").unwrap();
        p.record_command("ripple delete b").unwrap();
        assert_eq!(p.undo_command().as_deref(), Some("ripple delete b"));
        assert_eq!(p.commands.len(), 1);
        assert_eq!(p.undo_command().as_deref(), Some("blade a at 1500"));
        assert!(p.undo_command().is_none());
    }

    #[test]
    fn enqueue_needs_edit_page_and_nonempty_timeline() {
        let mut p = project();
        assert!(p.enqueue_render(Preset::reels(), "out.mp4").is_err());
        p.go_to(Page::Photo).unwrap();
        p.go_to(Page::Cut).unwrap();
        p.go_to(Page::Edit).unwrap();
        p.enqueue_render(Preset::reels(), "out.mp4").unwrap();
        assert_eq!(p.queue.jobs.len(), 1);
    }

    #[test]
    fn deliver_needs_color_fairlight_queue_and_reports_verification() {
        let mut p = project();
        for page in [
            Page::Photo,
            Page::Cut,
            Page::Edit,
            Page::Fusion,
            Page::Color,
            Page::Fairlight,
        ] {
            p.go_to(page).unwrap();
        }
        assert!(p.deliver(true).is_err()); // empty queue
        p.enqueue_render(Preset::reels(), "out.mp4").unwrap();
        let receipt = p.deliver(false).unwrap();
        assert_eq!(receipt.preset_name, "reels");
        assert_eq!(receipt.duration_ms, 8000);
        assert_eq!(receipt.frames, 240);
        assert!(!receipt.verified);
        let receipt = p.deliver(true).unwrap();
        assert!(receipt.verified);
    }

    #[test]
    fn deliver_refuses_before_color_and_fairlight() {
        let mut p = project();
        for page in [Page::Photo, Page::Cut, Page::Edit] {
            p.go_to(page).unwrap();
        }
        p.enqueue_render(Preset::reels(), "out.mp4").unwrap();
        assert!(p.deliver(true).is_err());
    }
}
