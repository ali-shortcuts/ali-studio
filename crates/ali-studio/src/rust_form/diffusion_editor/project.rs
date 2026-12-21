//! Project model: stage → scenes → elements, and the project lifecycle.
//!
//! Mirrors the Diffusion Studio document shape: the root is a `<stage>`
//! holding one `<scene>` per frame you cut in; every element carries an
//! `id` and explicit `start` / `end` in seconds. All positioning is
//! explicit (x, y, width, height in pixels). This is a data model only —
//! no JSX is parsed or emitted here.

use crate::rust_form::diffusion_editor::Outcome;

/// What kind of element a node is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElementKind {
    Video,
    Image,
    Text,
    Audio,
    Caption,
    Rect,
    Ellipse,
    Group,
    Html,
    AdjustmentLayer,
}

/// One element of a scene: an `id`, a kind, explicit timing and geometry.
#[derive(Debug, Clone, PartialEq)]
pub struct Element {
    pub id: String,
    pub kind: ElementKind,
    /// Source path / library path / URL / asset id, if any.
    pub src: Option<String>,
    pub start_s: f64,
    pub end_s: f64,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    /// Opacity 0.0–1.0; 0.0 means the node never draws.
    pub opacity: f64,
    /// True when the element is hidden by the author.
    pub hidden: bool,
    /// True when the element's source failed to load.
    pub source_failed: bool,
    /// Text content for Text/Caption elements.
    pub text: Option<String>,
}

impl Element {
    pub fn new(id: &str, kind: ElementKind, start_s: f64, end_s: f64) -> Self {
        Element {
            id: id.to_string(),
            kind,
            src: None,
            start_s,
            end_s,
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
            opacity: 1.0,
            hidden: false,
            source_failed: false,
            text: None,
        }
    }

    /// Duration in seconds; negative when end precedes start.
    pub fn duration_s(&self) -> f64 {
        self.end_s - self.start_s
    }

    /// Whether this element draws any pixels in the given window.
    pub fn draws_pixels(&self) -> bool {
        if self.hidden || self.opacity <= 0.0 || self.duration_s() <= 0.0 {
            return false;
        }
        matches!(
            self.kind,
            ElementKind::Video
                | ElementKind::Image
                | ElementKind::Html
                | ElementKind::Text
                | ElementKind::Caption
                | ElementKind::Rect
                | ElementKind::Ellipse
        )
    }
}

/// One scene: the clipped, playable frame and the timeline its children
/// sit on. A scene is the unit an export renders.
#[derive(Debug, Clone, PartialEq)]
pub struct Scene {
    pub id: String,
    pub name: String,
    pub width: u32,
    pub height: u32,
    /// Workarea start/end in seconds; None means the full span.
    pub workarea: Option<(f64, f64)>,
    pub elements: Vec<Element>,
}

impl Scene {
    pub fn new(id: &str, name: &str, width: u32, height: u32) -> Self {
        Scene {
            id: id.to_string(),
            name: name.to_string(),
            width,
            height,
            workarea: None,
            elements: Vec::new(),
        }
    }

    /// Span the scene plays over: the workarea, else the elements' span.
    pub fn span_s(&self) -> (f64, f64) {
        if let Some(w) = self.workarea {
            return w;
        }
        let start = self
            .elements
            .iter()
            .map(|e| e.start_s)
            .fold(f64::INFINITY, f64::min);
        let end = self
            .elements
            .iter()
            .map(|e| e.end_s)
            .fold(f64::NEG_INFINITY, f64::max);
        if start.is_infinite() || end.is_infinite() {
            (0.0, 0.0)
        } else {
            (start, end)
        }
    }

    /// Find an element by `id` (the write-back key).
    pub fn find_mut(&mut self, id: &str) -> Option<&mut Element> {
        self.elements.iter_mut().find(|e| e.id == id)
    }
}

/// The project root: a `<stage>` holding scenes.
#[derive(Debug, Clone, PartialEq)]
pub struct Stage {
    pub background: String,
    pub scenes: Vec<Scene>,
}

impl Stage {
    pub fn new() -> Self {
        Stage {
            background: "#161616".to_string(),
            scenes: Vec::new(),
        }
    }
}

impl Default for Stage {
    fn default() -> Self {
        Self::new()
    }
}

/// Lifecycle of a Diffusion Studio project as Ali Studio drives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectState {
    Empty,
    Opened,
    Edited,
    Checked,
    Exported,
    Delivered,
}

/// A project: stage + lifecycle + review gate (bar 8/10, max 3 rounds,
/// the Ali Studio convention for agent edits).
#[derive(Debug)]
pub struct DsProject {
    pub stage: Stage,
    pub state: ProjectState,
    pub review_rounds: u32,
    pub review_score: Option<u8>,
}

impl DsProject {
    pub fn new() -> Self {
        DsProject {
            stage: Stage::new(),
            state: ProjectState::Empty,
            review_rounds: 0,
            review_score: None,
        }
    }

    /// `diffusion open <dir>`: a folder of JSX becomes the project.
    pub fn open(&mut self, scenes: Vec<Scene>) -> Outcome {
        if self.state != ProjectState::Empty {
            return Outcome::Input("project already open");
        }
        if scenes.is_empty() {
            return Outcome::Input("project folder has no scenes");
        }
        self.stage.scenes = scenes;
        self.state = ProjectState::Opened;
        Outcome::Ok
    }

    /// Edit an element by `id` — the write-back: a trim / move / retype
    /// lands as a prop on the element that authored it.
    pub fn edit_element(&mut self, scene_id: &str, element_id: &str, start_s: f64, end_s: f64) -> Outcome {
        if !matches!(self.state, ProjectState::Opened | ProjectState::Edited | ProjectState::Checked) {
            return Outcome::Input("project is not open");
        }
        if end_s <= start_s {
            return Outcome::Input("end must be after start");
        }
        let Some(scene) = self.stage.scenes.iter_mut().find(|s| s.id == scene_id) else {
            return Outcome::Input("unknown scene id");
        };
        let Some(el) = scene.find_mut(element_id) else {
            return Outcome::Input("unknown element id");
        };
        el.start_s = start_s;
        el.end_s = end_s;
        self.state = ProjectState::Edited;
        Outcome::Ok
    }

    /// `diffusion check`: structural analysis of every scene (see
    /// `timeline::check_scene`). Marks the project Checked.
    pub fn check(&mut self) -> Vec<crate::rust_form::diffusion_editor::timeline::CheckReport> {
        let reports: Vec<_> = self
            .stage
            .scenes
            .iter()
            .map(crate::rust_form::diffusion_editor::timeline::check_scene)
            .collect();
        self.state = ProjectState::Checked;
        reports
    }

    /// Review gate: bar 8/10, max 3 rounds; a third fail cancels.
    pub fn review(&mut self, score: u8) -> Outcome {
        if !matches!(self.state, ProjectState::Edited | ProjectState::Checked) {
            return Outcome::Input("nothing to review");
        }
        self.review_rounds += 1;
        self.review_score = Some(score);
        if score >= 8 {
            Outcome::Ok
        } else if self.review_rounds >= 3 {
            Outcome::Input("review failed 3 rounds; cancelled")
        } else {
            Outcome::Input("review below bar 8/10; revise and re-review")
        }
    }

    /// Mark the project exported (the render itself is `ExportPlan`).
    pub fn mark_exported(&mut self) -> Outcome {
        if self.state != ProjectState::Checked {
            return Outcome::Input("check the project before export");
        }
        if let Some(score) = self.review_score {
            if score < 8 {
                return Outcome::Input("review score below bar 8/10");
            }
        }
        self.state = ProjectState::Exported;
        Outcome::Ok
    }

    /// Deliver: only from Exported, and only with a measured duration.
    pub fn deliver(&mut self, measured_duration_s: Option<f64>) -> Outcome {
        if self.state != ProjectState::Exported {
            return Outcome::Input("export before delivery");
        }
        match measured_duration_s {
            None => Outcome::NotMeasured,
            Some(d) if d <= 0.0 => Outcome::Input("measured duration must be positive"),
            Some(_) => {
                self.state = ProjectState::Delivered;
                Outcome::Ok
            }
        }
    }
}

impl Default for DsProject {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene() -> Scene {
        let mut s = Scene::new("intro", "Intro", 1920, 1080);
        let mut v = Element::new("clip1", ElementKind::Video, 0.0, 6.0);
        v.src = Some("b-roll/drone.mp4".to_string());
        v.width = 1920.0;
        v.height = 1080.0;
        s.elements.push(v);
        let mut t = Element::new("title1", ElementKind::Text, 1.0, 5.0);
        t.text = Some("Hello".to_string());
        s.elements.push(t);
        s
    }

    #[test]
    fn open_edit_check_review_export_deliver() {
        let mut p = DsProject::new();
        assert_eq!(p.open(vec![scene()]), Outcome::Ok);
        assert_eq!(p.edit_element("intro", "clip1", 0.0, 5.0), Outcome::Ok);
        assert_eq!(p.state, ProjectState::Edited);
        let reports = p.check();
        assert_eq!(reports.len(), 1);
        assert!(reports[0].issues.is_empty());
        assert_eq!(p.review(9), Outcome::Ok);
        assert_eq!(p.mark_exported(), Outcome::Ok);
        assert_eq!(p.deliver(None), Outcome::NotMeasured);
        assert_eq!(p.deliver(Some(5.0)), Outcome::Ok);
        assert_eq!(p.state, ProjectState::Delivered);
    }

    #[test]
    fn open_rejects_empty_project() {
        let mut p = DsProject::new();
        assert_eq!(p.open(vec![]), Outcome::Input("project folder has no scenes"));
    }

    #[test]
    fn edit_unknown_ids_refused() {
        let mut p = DsProject::new();
        p.open(vec![scene()]);
        assert_eq!(
            p.edit_element("intro", "nope", 0.0, 1.0),
            Outcome::Input("unknown element id")
        );
        assert_eq!(
            p.edit_element("nope", "clip1", 0.0, 1.0),
            Outcome::Input("unknown scene id")
        );
        assert_eq!(
            p.edit_element("intro", "clip1", 5.0, 5.0),
            Outcome::Input("end must be after start")
        );
    }

    #[test]
    fn review_fails_three_rounds() {
        let mut p = DsProject::new();
        p.open(vec![scene()]);
        p.edit_element("intro", "clip1", 0.0, 5.0);
        assert_eq!(p.review(5), Outcome::Input("review below bar 8/10; revise and re-review"));
        assert_eq!(p.review(6), Outcome::Input("review below bar 8/10; revise and re-review"));
        assert_eq!(p.review(7), Outcome::Input("review failed 3 rounds; cancelled"));
    }

    #[test]
    fn hidden_and_transparent_elements_draw_nothing() {
        let mut e = Element::new("x", ElementKind::Video, 0.0, 2.0);
        assert!(e.draws_pixels());
        e.opacity = 0.0;
        assert!(!e.draws_pixels());
        e.opacity = 1.0;
        e.hidden = true;
        assert!(!e.draws_pixels());
        e.hidden = false;
        assert!(e.draws_pixels());
        let a = Element::new("a", ElementKind::Audio, 0.0, 2.0);
        assert!(!a.draws_pixels());
    }

    #[test]
    fn scene_span_uses_workarea_when_set() {
        let mut s = scene();
        assert_eq!(s.span_s(), (0.0, 6.0));
        s.workarea = Some((1.0, 5.0));
        assert_eq!(s.span_s(), (1.0, 5.0));
    }
}
