//! take-one, in Rust form.
//!
//! Original state machine, written from the high-level workflow
//! summary in `~/workspace/ali-studio/work/per-tool/take-one/
//! INSTALL-REPORT.md` §4–§6 only. No SKILL.md text is copied, no
//! repo script is run, and the name/logo restriction is respected:
//! this module is called `take_one` (the workflow shape), it is
//! never branded as the original product.
//!
//! Shape of the original workflow (7 steps):
//!   brief -> look -> pitch -> storyboard -> build (+ stills gate)
//!   -> review (fresh reviewer, bar 8/10, max 3 rounds) -> render -> deliver
//!
//! Ali Studio mapping (tools that already exist in the merged crate):
//!   brief/look/pitch/storyboard  -> data only (this module)
//!   build (frames)               -> HTML scene, pure function of time
//!                                  (HyperFrames Lane A, when unblocked)
//!   stills gate                  -> Ali Studio `verify` / frame check
//!   review                       -> `ReviewGate` (rust_form::ReviewGate)
//!   render                       -> Ali Studio multi-clip `render`
//!                                  + `caption` (SRT) + `loudness`
//!   deliver                      -> MP4 + post copy + score + flaws
//!
//! Deliberately NOT in this module: any paid service (see
//! `rust_form::PaidService`), any image/video/audio/music generation,
//! any real-product capture (that needs the owner to log in
//! themselves), and the macOS-only cut-out helper.
//!
//! DEDUP (Agent S merge): Q's `paid::ToolError` is gone — errors are
//! the crate's single `driver_common::DriverError`; `TimeRangeMs`,
//! `AxisScore`, `ReviewGate` and `PaidService` are the shared types
//! in `rust_form/mod.rs`. This module is a re-expression of the
//! workflow's shape in Rust, NOT a port of the original tool's code.

use crate::driver_common::DriverError;
use crate::rust_form::{AxisScore, PaidService, Result, ReviewGate, TimeRangeMs};

/// Aspect / length contract fixed by the brief: where the film
/// posts sets the length and aspect. Only the shapes Ali Studio
/// can render are allowed here; anything else is refused, not guessed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilmFormat {
    /// 1920x1080, landscape.
    Landscape1080p,
    /// 1080x1920, vertical short.
    Vertical1080x1920,
    /// 1080x1080, square.
    Square1080,
}

impl FilmFormat {
    pub fn dimensions(&self) -> (u32, u32) {
        match self {
            FilmFormat::Landscape1080p => (1920, 1080),
            FilmFormat::Vertical1080x1920 => (1080, 1920),
            FilmFormat::Square1080 => (1080, 1080),
        }
    }
}

/// The brief: one takeaway sentence, audience, format, and whether
/// this is a brand/product film (which then requires a brand pack
/// built from real assets, and a claim check against the product's
/// own site — both recorded as required flags, never auto-filled).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Brief {
    pub one_line: String,
    pub takeaway: String,
    pub audience: String,
    pub format: FilmFormat,
    pub is_brand_film: bool,
    /// Brand pack present (real fonts, computed colours, exact logo
    /// paths, brand lines). Required when `is_brand_film` is true.
    pub brand_pack_present: bool,
    /// Every feature/number/claim checked against the product site.
    pub claims_checked: bool,
}

impl Brief {
    pub fn validate(&self) -> Result<()> {
        if self.one_line.trim().is_empty() {
            return Err(DriverError::Input("brief needs a one-line request".into()));
        }
        if self.takeaway.trim().is_empty() {
            return Err(DriverError::Input(
                "brief needs one takeaway sentence".into(),
            ));
        }
        if self.is_brand_film && !self.brand_pack_present {
            return Err(DriverError::Input(
                "brand/product film requires a brand pack from real assets".into(),
            ));
        }
        if self.is_brand_film && !self.claims_checked {
            return Err(DriverError::Input(
                "brand/product film requires every claim checked against the product site".into(),
            ));
        }
        Ok(())
    }
}

/// One spoken line, timed first — the pitch is built on timed lines,
/// not on pictures. `transcribe` is never a source here: lines are
/// written by the owner/agent, never invented by a caption tool.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TimedLine {
    pub text: String,
    pub range: TimeRangeMs,
}

/// One shot in the storyboard.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Shot {
    pub id: String,
    pub range: TimeRangeMs,
    pub on_screen_words: String,
    pub transition: Transition,
    /// The still for this beat passed the stills gate.
    #[serde(default)]
    pub still_approved: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Transition {
    Cut,
    CrossDissolve,
    /// Anything else is refused at storyboard time, not guessed.
    /// Ali Studio's render currently refuses transitions other than
    /// cross-dissolve; see MERGE-REPORT-2.
    Other,
}

/// The state machine. Each transition validates its preconditions;
/// skipping a gate is a compile-time / runtime error, not a warning.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub enum TakeOneState {
    /// Nothing yet: waiting for the one-line request.
    Start,
    Briefed,
    LookChosen,
    Pitched,
    Storyboarded,
    /// Build is running; stills gate not yet passed.
    Building,
    /// Every beat's still approved, text/plate audits clean.
    StillsPassed,
    /// Fresh review passed (bar 8/10, max 3 rounds).
    Reviewed,
    Rendered,
    Delivered,
}

#[derive(Debug)]
pub struct TakeOneFilm {
    pub brief: Option<Brief>,
    pub look: Option<String>,
    pub lines: Vec<TimedLine>,
    pub shots: Vec<Shot>,
    pub state: TakeOneState,
    pub review: ReviewGate,
    /// Paid services requested anywhere along the way: recorded and
    /// refused, so the refusal is auditable.
    pub refused_paid: Vec<PaidService>,
}

impl TakeOneFilm {
    pub fn new() -> Result<Self> {
        Ok(Self {
            brief: None,
            look: None,
            lines: Vec::new(),
            shots: Vec::new(),
            state: TakeOneState::Start,
            review: ReviewGate::new(8, 3)?,
            refused_paid: Vec::new(),
        })
    }

    /// Step 1: brief. Also records the run-vs-stages question
    /// (run to a finished first take, or work in stages) as data.
    pub fn brief(&mut self, brief: Brief, _run_to_finish: bool) -> Result<()> {
        if self.state != TakeOneState::Start {
            return Err(DriverError::Input("brief is only valid from Start".into()));
        }
        brief.validate()?;
        self.brief = Some(brief);
        self.state = TakeOneState::Briefed;
        Ok(())
    }

    /// Step 2: look. Brand films take the brand look; otherwise the
    /// caller picks a look by name (2–3 options offered upstream).
    /// A look name is data, not code: no style file is loaded here.
    pub fn choose_look(&mut self, look: &str) -> Result<()> {
        if self.state != TakeOneState::Briefed {
            return Err(DriverError::Input(
                "look is only valid after the brief".into(),
            ));
        }
        if look.trim().is_empty() {
            return Err(DriverError::Input("look name must not be empty".into()));
        }
        self.look = Some(look.to_string());
        self.state = TakeOneState::LookChosen;
        Ok(())
    }

    /// Step 3: pitch — timed spoken lines first, then the storyboard
    /// table. Lines must be non-overlapping and in order.
    pub fn pitch(&mut self, lines: Vec<TimedLine>) -> Result<()> {
        if self.state != TakeOneState::LookChosen {
            return Err(DriverError::Input(
                "pitch is only valid after the look".into(),
            ));
        }
        if lines.is_empty() {
            return Err(DriverError::Input(
                "pitch needs at least one timed spoken line".into(),
            ));
        }
        for w in lines.windows(2) {
            if w[1].range.start_ms < w[0].range.end_ms {
                return Err(DriverError::Input(
                    "timed spoken lines must not overlap".into(),
                ));
            }
        }
        self.lines = lines;
        self.state = TakeOneState::Pitched;
        Ok(())
    }

    /// Step 3a/3b: storyboard — one shot per beat. Unknown transitions
    /// are refused here, before any build.
    pub fn storyboard(&mut self, shots: Vec<Shot>) -> Result<()> {
        if self.state != TakeOneState::Pitched {
            return Err(DriverError::Input(
                "storyboard is only valid after the pitch".into(),
            ));
        }
        if shots.is_empty() {
            return Err(DriverError::Input(
                "storyboard needs at least one shot".into(),
            ));
        }
        if shots.iter().any(|s| s.transition == Transition::Other) {
            return Err(DriverError::Unsupported(
                "unknown transition type is refused, never guessed".into(),
            ));
        }
        self.shots = shots;
        self.state = TakeOneState::Storyboarded;
        Ok(())
    }

    /// Step 4: build. The stills gate is a separate step (below):
    /// no full export until every beat's still is right.
    pub fn start_build(&mut self) -> Result<()> {
        if self.state != TakeOneState::Storyboarded {
            return Err(DriverError::Input(
                "build is only valid after the storyboard".into(),
            ));
        }
        self.state = TakeOneState::Building;
        Ok(())
    }

    /// Stills gate: approve one still per shot. All shots must be
    /// approved, and text/plate audits must be clean (`audits_clean`).
    pub fn stills_gate(&mut self, approved_shot_ids: &[&str], audits_clean: bool) -> Result<()> {
        if self.state != TakeOneState::Building {
            return Err(DriverError::Input(
                "stills gate is only valid while building".into(),
            ));
        }
        if !audits_clean {
            return Err(DriverError::Input(
                "text/plate audits must be clean before the stills gate passes".into(),
            ));
        }
        for shot in &mut self.shots {
            shot.still_approved = approved_shot_ids.contains(&shot.id.as_str());
        }
        if self.shots.iter().any(|s| !s.still_approved) {
            return Err(DriverError::Input(
                "every storyboard beat's still must be approved before full export".into(),
            ));
        }
        self.state = TakeOneState::StillsPassed;
        Ok(())
    }

    /// Step 5: fresh review. The reviewer scores each axis 1–10;
    /// the gate is the shared `ReviewGate` (bar 8, max 3 rounds).
    pub fn review_round(&mut self, scores: Vec<AxisScore>) -> Result<bool> {
        if self.state != TakeOneState::StillsPassed && self.state != TakeOneState::Reviewed {
            return Err(DriverError::Input(
                "review is only valid after the stills gate".into(),
            ));
        }
        let passed = self.review.record_round(scores)?;
        if passed {
            self.state = TakeOneState::Reviewed;
        }
        Ok(passed)
    }

    /// Step 6: render. Only valid after a passed review. The actual
    /// MP4 is produced by Ali Studio's render (multi-clip render +
    /// caption + loudness); this module only records the gate.
    pub fn render(&mut self) -> Result<()> {
        if self.state != TakeOneState::Reviewed {
            return Err(DriverError::Input(
                "render is only valid after a passed fresh review".into(),
            ));
        }
        self.state = TakeOneState::Rendered;
        Ok(())
    }

    /// Step 7: deliver. Post copy and the honest note (what was one
    /// prompt vs. hand-tweaked) are data supplied by the caller.
    pub fn deliver(&mut self, _post_copy: &str) -> Result<()> {
        if self.state != TakeOneState::Rendered {
            return Err(DriverError::Input(
                "deliver is only valid after render".into(),
            ));
        }
        self.state = TakeOneState::Delivered;
        Ok(())
    }

    /// Any paid service requested mid-workflow: recorded and refused.
    pub fn request_paid(&mut self, svc: PaidService) -> DriverError {
        let err = svc.refuse();
        self.refused_paid.push(svc);
        err
    }

    pub fn total_ms(&self) -> u64 {
        self.shots.iter().map(|s| s.range.duration_ms()).sum()
    }
}

/// Request for a one-shot take-one run (CLI / VideoEngine wrapper).
/// All input is caller-supplied; no transcript is invented and no
/// paid service is called.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct TakeOneRequest {
    pub brief: Brief,
    pub look: String,
    pub lines: Vec<TimedLine>,
    pub shots: Vec<Shot>,
    #[serde(default)]
    pub approved_shot_ids: Vec<String>,
    #[serde(default = "default_true")]
    pub audits_clean: bool,
    #[serde(default)]
    pub scores: Vec<AxisScore>,
    #[serde(default)]
    pub post_copy: String,
    /// Optional paid service to request mid-workflow; it is recorded
    /// and refused (Unsupported), never called.
    #[serde(default)]
    pub request_paid: Option<String>,
    /// Round 4 opt-in real render (default false = plan only).
    /// Caller media: `real_frames` or `real_clips` (+
    /// `real_transitions`) or a single `source_path` rendered
    /// whole; result carries measured `real_output`.
    #[serde(flatten)]
    pub real: crate::rust_form::real_render::RealRenderFields,
}

fn default_true() -> bool {
    true
}

/// Result of a take-one run.
#[derive(Debug, Clone, serde::Serialize)]
pub struct TakeOneResult {
    pub state: TakeOneState,
    pub width: u32,
    pub height: u32,
    pub total_ms: u64,
    pub shot_count: usize,
    pub review_passed: bool,
    pub refused_paid: Vec<String>,
    /// Round 4: measured real render, present only when
    /// `execute_real` rendered caller media.
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

/// Run the whole take-one pipeline in order and return the delivery
/// record. The review round must pass (bar 8/10) or the run fails.
pub fn run_take_one(req: TakeOneRequest) -> Result<TakeOneResult> {
    // Round 4 execute_real: caller media rendered for real;
    // default plan unchanged.
    let real_output = req.real.execute("take-one")?;
    let mut f = TakeOneFilm::new()?;
    let (w, h) = req.brief.format.dimensions();
    f.brief(req.brief, true)?;
    f.choose_look(&req.look)?;
    f.pitch(req.lines)?;
    f.storyboard(req.shots)?;
    f.start_build()?;
    let approved: Vec<&str> = req.approved_shot_ids.iter().map(|s| s.as_str()).collect();
    f.stills_gate(&approved, req.audits_clean)?;
    // Scores are re-validated through AxisScore::new (1..=10) so a
    // JSON-supplied out-of-range score is an Input error, not a pass.
    let mut scores = Vec::new();
    for s in req.scores {
        scores.push(AxisScore::new(s.axis, s.score)?);
    }
    let passed = f.review_round(scores)?;
    if !passed {
        return Err(DriverError::Input(
            "take-one: fresh review did not reach bar 8/10 on every axis; render refused".into(),
        ));
    }
    if let Some(name) = req.request_paid {
        let svc = PaidService::from_name(&name);
        return Err(f.request_paid(svc));
    }
    f.render()?;
    f.deliver(&req.post_copy)?;
    let state = f.state.clone();
    let total_ms = f.total_ms();
    let shot_count = f.shots.len();
    let refused_paid = f
        .refused_paid
        .iter()
        .map(|s| s.name().to_string())
        .collect();
    Ok(TakeOneResult {
            real_output,
        state,
        width: w,
        height: h,
        total_ms,
        shot_count,
        review_passed: passed,
        refused_paid,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn brief() -> Brief {
        Brief {
            one_line: "a 30s explainer".into(),
            takeaway: "one clear idea".into(),
            audience: "creators".into(),
            format: FilmFormat::Landscape1080p,
            is_brand_film: false,
            brand_pack_present: false,
            claims_checked: false,
        }
    }

    fn full_film_to_review() -> TakeOneFilm {
        let mut f = TakeOneFilm::new().unwrap();
        f.brief(brief(), true).unwrap();
        f.choose_look("explainer").unwrap();
        f.pitch(vec![TimedLine {
            text: "hello".into(),
            range: TimeRangeMs::new(0, 2000).unwrap(),
        }])
        .unwrap();
        f.storyboard(vec![Shot {
            id: "s1".into(),
            range: TimeRangeMs::new(0, 2000).unwrap(),
            on_screen_words: "hello".into(),
            transition: Transition::Cut,
            still_approved: false,
        }])
        .unwrap();
        f.start_build().unwrap();
        f.stills_gate(&["s1"], true).unwrap();
        f
    }

    #[test]
    fn happy_path_reaches_delivered() {
        let mut f = full_film_to_review();
        assert_eq!(f.state, TakeOneState::StillsPassed);
        let passed = f
            .review_round(vec![
                AxisScore::new("hook", 9).unwrap(),
                AxisScore::new("readability", 8).unwrap(),
            ])
            .unwrap();
        assert!(passed);
        f.render().unwrap();
        f.deliver("post copy").unwrap();
        assert_eq!(f.state, TakeOneState::Delivered);
    }

    #[test]
    fn render_is_refused_before_review() {
        let mut f = full_film_to_review();
        assert!(f.render().is_err());
    }

    #[test]
    fn stills_gate_requires_every_beat() {
        // Build a fresh film and fail the gate by approving nothing.
        let mut g = TakeOneFilm::new().unwrap();
        g.brief(brief(), true).unwrap();
        g.choose_look("explainer").unwrap();
        g.pitch(vec![TimedLine {
            text: "hello".into(),
            range: TimeRangeMs::new(0, 2000).unwrap(),
        }])
        .unwrap();
        g.storyboard(vec![Shot {
            id: "s1".into(),
            range: TimeRangeMs::new(0, 2000).unwrap(),
            on_screen_words: "hello".into(),
            transition: Transition::Cut,
            still_approved: false,
        }])
        .unwrap();
        g.start_build().unwrap();
        assert!(g.stills_gate(&[], true).is_err());
        assert_eq!(g.state, TakeOneState::Building);
    }

    #[test]
    fn brand_film_requires_brand_pack_and_claim_check() {
        let mut b = brief();
        b.is_brand_film = true;
        assert!(b.validate().is_err());
        b.brand_pack_present = true;
        assert!(b.validate().is_err());
        b.claims_checked = true;
        assert!(b.validate().is_ok());
    }

    #[test]
    fn paid_requests_are_recorded_and_refused() {
        let mut f = TakeOneFilm::new().unwrap();
        let e = f.request_paid(PaidService::ElevenLabs);
        assert_eq!(e.mcp_kind(), "unsupported");
        assert_eq!(f.refused_paid, vec![PaidService::ElevenLabs]);
    }

    #[test]
    fn run_take_one_full_request() {
        let req = TakeOneRequest {
            real: Default::default(),
            brief: brief(),
            look: "explainer".into(),
            lines: vec![TimedLine {
                text: "hello".into(),
                range: TimeRangeMs::new(0, 2000).unwrap(),
            }],
            shots: vec![Shot {
                id: "s1".into(),
                range: TimeRangeMs::new(0, 2000).unwrap(),
                on_screen_words: "hello".into(),
                transition: Transition::Cut,
                still_approved: false,
            }],
            approved_shot_ids: vec!["s1".into()],
            audits_clean: true,
            scores: vec![
                AxisScore::new("hook", 9).unwrap(),
                AxisScore::new("readability", 8).unwrap(),
            ],
            post_copy: "post".into(),
            request_paid: None,
        };
        let r = run_take_one(req).unwrap();
        assert_eq!(r.state, TakeOneState::Delivered);
        assert_eq!(r.total_ms, 2000);
    }

    #[test]
    fn run_take_one_failing_review_is_an_error() {
        let mut req = TakeOneRequest {
            real: Default::default(),
            brief: brief(),
            look: "explainer".into(),
            lines: vec![TimedLine {
                text: "hello".into(),
                range: TimeRangeMs::new(0, 2000).unwrap(),
            }],
            shots: vec![Shot {
                id: "s1".into(),
                range: TimeRangeMs::new(0, 2000).unwrap(),
                on_screen_words: "hello".into(),
                transition: Transition::Cut,
                still_approved: false,
            }],
            approved_shot_ids: vec!["s1".into()],
            audits_clean: true,
            scores: vec![AxisScore::new("hook", 5).unwrap()],
            post_copy: String::new(),
            request_paid: None,
        };
        assert!(run_take_one(req.clone()).is_err());
        req.request_paid = Some("elevenlabs".into());
        req.scores = vec![AxisScore::new("hook", 9).unwrap()];
        assert_eq!(run_take_one(req).unwrap_err().mcp_kind(), "unsupported");
    }
}
