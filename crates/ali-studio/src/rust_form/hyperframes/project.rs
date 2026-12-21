//! The HyperFrames production loop, as a state machine.
//!
//! From the README: "The skills teach agents the HyperFrames
//! production loop: plan the video, write valid HTML, wire seekable
//! animations, add media, lint, preview, and render." Plus the
//! review discipline the other Rust-form modules share (bar 8/10,
//! max 3 rounds — the same gate frame-motion, take-one and the rest
//! use). This state machine enforces the loop order; it produces
//! plans, never media — the render itself is `render::RenderPlan`.

use super::composition::Composition;
use super::lint::{lint_adapters, lint_composition, lint_passes, Finding};
use super::render::RenderPlan;
use super::seek::SeekAdapter;
use crate::driver_common::DriverError;
use crate::rust_form::Result;
use std::path::PathBuf;

/// Project stage, in loop order. A stage can only be entered from the
/// previous one — lint cannot run before a composition exists, render
/// cannot run before lint passes and frames are checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Planned,
    Composed,
    LintPassed,
    Previewed,
    FrameChecked,
    Rendered,
    Delivered,
}

/// One review round's scores (1..=10 per axis), supplied by the caller
/// from measured frames. The gate never reports a pass it did not earn.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Review {
    pub hook: u8,
    pub readability: u8,
    pub motion_quality: u8,
    pub continuity: u8,
    pub rhythm: u8,
    pub originality: u8,
    pub ending: u8,
}

impl Review {
    pub fn passed(&self) -> bool {
        self.hook >= 8
            && self.readability >= 8
            && self.motion_quality >= 8
            && self.continuity >= 8
            && self.rhythm >= 8
            && self.originality >= 8
            && self.ending >= 8
    }
}

/// One HyperFrames project: brief -> composition -> lint -> preview ->
/// frame check -> review -> render plan -> deliver.
#[derive(Debug)]
pub struct HyperframesProject {
    pub brief: String,
    pub stage: Stage,
    pub composition: Option<Composition>,
    pub adapters: Vec<SeekAdapter>,
    pub findings: Vec<Finding>,
    /// Caller-supplied frame hashes, one per checked frame time.
    /// verify() only compares hashes the caller measured.
    pub frame_hashes: Vec<(f64, String)>,
    pub review_rounds: u8,
    pub render_plan: Option<RenderPlan>,
}

impl HyperframesProject {
    pub fn new(brief: impl Into<String>) -> Result<Self> {
        let brief = brief.into();
        if brief.trim().is_empty() {
            return Err(DriverError::Input("brief must not be empty".to_string()));
        }
        Ok(Self {
            brief,
            stage: Stage::Planned,
            composition: None,
            adapters: Vec::new(),
            findings: Vec::new(),
            frame_hashes: Vec::new(),
            review_rounds: 0,
            render_plan: None,
        })
    }

    fn require(&self, stage: Stage, what: &str) -> Result<()> {
        if self.stage != stage {
            return Err(DriverError::Input(format!(
                "cannot {what} from stage {:?} (needs {:?})",
                self.stage, stage
            )));
        }
        Ok(())
    }

    /// Write the composition HTML (as data) and bind seek adapters.
    /// Allowed from Planned (first compose) and from Composed (rework
    /// after a failed review round, which returns the project here).
    pub fn compose(&mut self, comp: Composition, adapters: Vec<SeekAdapter>) -> Result<()> {
        if self.stage != Stage::Planned && self.stage != Stage::Composed {
            return Err(DriverError::Input(format!(
                "cannot compose from stage {:?} (needs Planned or Composed)",
                self.stage
            )));
        }
        self.composition = Some(comp);
        self.adapters = adapters;
        self.stage = Stage::Composed;
        Ok(())
    }

    /// Run lint over the composition and its adapters. Errors block.
    pub fn lint(&mut self) -> Result<&[Finding]> {
        self.require(Stage::Composed, "lint")?;
        let comp = self.composition.as_ref().unwrap();
        let mut findings = lint_composition(comp);
        findings.extend(lint_adapters(&self.adapters));
        let passes = lint_passes(&findings);
        self.findings = findings;
        if !passes {
            return Err(DriverError::Input(
                "lint failed: see findings (errors block the project)".to_string(),
            ));
        }
        self.stage = Stage::LintPassed;
        Ok(&self.findings)
    }

    /// Preview: the composition plays as-is in the browser. Here it is
    /// a recorded step — no browser is launched by this module.
    pub fn preview(&mut self) -> Result<()> {
        self.require(Stage::LintPassed, "preview")?;
        self.stage = Stage::Previewed;
        Ok(())
    }

    /// Frame check: the caller supplies measured frame hashes
    /// (time -> hash, e.g. from Lane A screenshots). A frame is only
    /// "checked" when a hash was measured; unmeasured frames are
    /// `NotMeasured`, never assumed good.
    pub fn frame_check(&mut self, hashes: Vec<(f64, String)>) -> Result<()> {
        self.require(Stage::Previewed, "frame check")?;
        if hashes.is_empty() {
            return Err(DriverError::NotMeasured(
                "frame check needs at least one measured frame hash".to_string(),
            ));
        }
        let comp = self.composition.as_ref().unwrap();
        for (t, _) in &hashes {
            if *t < 0.0 || *t >= comp.duration_s {
                return Err(DriverError::Input(format!(
                    "frame check time {t} is outside composition 0..{}s",
                    comp.duration_s
                )));
            }
        }
        self.frame_hashes = hashes;
        self.stage = Stage::FrameChecked;
        Ok(())
    }

    /// Review round (bar 8/10 on all 7 axes, max 3 rounds). A failed
    /// round returns to Composed so the composition can be reworked.
    pub fn review(&mut self, review: Review) -> Result<bool> {
        self.require(Stage::FrameChecked, "review")?;
        if self.review_rounds >= 3 {
            return Err(DriverError::Unsupported(
                "review rounds exhausted: 3/3 used; the project is cancelled, not delivered".to_string(),
            ));
        }
        self.review_rounds += 1;
        if review.passed() {
            Ok(true)
        } else {
            self.stage = Stage::Composed;
            Ok(false)
        }
    }

    /// Build the local render plan (Lane A). The plan itself is data;
    /// running it is `render::render`.
    pub fn plan_render(&mut self, html: PathBuf, out: PathBuf, fps: u32) -> Result<()> {
        self.require(Stage::FrameChecked, "plan render")?;
        let comp = self.composition.as_ref().unwrap();
        self.render_plan = Some(RenderPlan::new(comp, html, out, fps)?);
        self.stage = Stage::Rendered;
        Ok(())
    }

    /// Deliver: only from Rendered, and only when the caller supplies
    /// a measured output duration that matches the plan within the
    /// Lane A tolerance. Unmeasured output is `NotMeasured`.
    pub fn deliver(&mut self, measured_s: Option<f64>) -> Result<()> {
        self.require(Stage::Rendered, "deliver")?;
        let plan = self.render_plan.as_ref().unwrap();
        match measured_s {
            None => Err(DriverError::NotMeasured(
                "deliver needs a measured output duration; nothing was verified".to_string(),
            )),
            Some(m) if super::render::duration_ok(plan.duration_s, m) => {
                self.stage = Stage::Delivered;
                Ok(())
            }
            Some(m) => Err(DriverError::NotMeasured(format!(
                "output measured {m:.3}s, expected {:.3}s: duration mismatch, not delivered",
                plan.duration_s
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::composition::{Clip, ClipKind};
    use super::super::seek::AdapterKind;

    fn comp() -> Composition {
        let mut c = Composition::new("launch", 1920, 1080, 6.0).unwrap();
        c.add_clip(
            Clip::new(ClipKind::Video, 0.0, 6.0, 0)
                .unwrap()
                .with_id("intro")
                .with_src("intro.mp4"),
        )
        .unwrap();
        c.add_clip(Clip::new(ClipKind::Text, 1.0, 4.0, 1).unwrap().with_id("title"))
            .unwrap();
        c
    }

    fn adapters() -> Vec<SeekAdapter> {
        vec![SeekAdapter::new(AdapterKind::Gsap).with_timeline("launch")]
    }

    fn good_review() -> Review {
        Review { hook: 9, readability: 9, motion_quality: 8, continuity: 8, rhythm: 9, originality: 8, ending: 8 }
    }

    fn to_frame_checked() -> HyperframesProject {
        let mut p = HyperframesProject::new("10-second product intro").unwrap();
        p.compose(comp(), adapters()).unwrap();
        p.lint().unwrap();
        p.preview().unwrap();
        p.frame_check(vec![(0.0, "a".into()), (3.0, "b".into()), (5.9, "c".into())])
            .unwrap();
        p
    }

    #[test]
    fn full_loop_delivers() {
        let mut p = to_frame_checked();
        assert!(p.review(good_review()).unwrap());
        p.plan_render(PathBuf::from("index.html"), PathBuf::from("out.mp4"), 30)
            .unwrap();
        assert!(p.deliver(Some(6.0)).is_ok());
        assert_eq!(p.stage, Stage::Delivered);
    }

    #[test]
    fn stages_enforce_order() {
        let mut p = HyperframesProject::new("x").unwrap();
        assert!(p.lint().is_err());
        assert!(p.preview().is_err());
        p.compose(comp(), adapters()).unwrap();
        assert!(p.preview().is_err()); // lint first
        assert!(p.deliver(Some(6.0)).is_err());
    }

    #[test]
    fn failed_review_returns_to_composed() {
        let mut p = to_frame_checked();
        let bad = Review { hook: 5, ..good_review() };
        assert!(!p.review(bad).unwrap());
        assert_eq!(p.stage, Stage::Composed);
        // Rework: compose again, lint, preview, frame check, review.
        p.compose(comp(), adapters()).unwrap();
        p.lint().unwrap();
        p.preview().unwrap();
        p.frame_check(vec![(1.0, "a".into())]).unwrap();
        assert!(p.review(good_review()).unwrap());
    }

    #[test]
    fn review_rounds_capped_at_three() {
        let mut p = to_frame_checked();
        let bad = Review { hook: 5, ..good_review() };
        for _ in 0..3 {
            assert!(!p.review(bad.clone()).unwrap());
            p.compose(comp(), adapters()).unwrap();
            p.lint().unwrap();
            p.preview().unwrap();
            p.frame_check(vec![(1.0, "a".into())]).unwrap();
        }
        assert_eq!(
            p.review(bad).unwrap_err().mcp_kind(), "unsupported"
        );
    }

    #[test]
    fn deliver_needs_measured_duration() {
        let mut p = to_frame_checked();
        p.review(good_review()).unwrap();
        p.plan_render(PathBuf::from("index.html"), PathBuf::from("out.mp4"), 30)
            .unwrap();
        assert_eq!(
            p.deliver(None).unwrap_err().mcp_kind(), "not_measured"
        );
        assert_eq!(
            p.deliver(Some(4.0)).unwrap_err().mcp_kind(), "not_measured"
        );
        assert!(p.deliver(Some(6.043)).is_ok()); // within 0.15 s tolerance
    }

    #[test]
    fn frame_check_needs_measured_hashes_in_range() {
        let mut p = HyperframesProject::new("x").unwrap();
        p.compose(comp(), adapters()).unwrap();
        p.lint().unwrap();
        p.preview().unwrap();
        assert!(p.frame_check(vec![]).is_err());
        assert!(p.frame_check(vec![(6.5, "a".into())]).is_err());
    }

    #[test]
    fn empty_brief_refused() {
        assert!(HyperframesProject::new("  ").is_err());
    }
}
