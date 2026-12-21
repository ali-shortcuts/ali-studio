//! Rust-form re-expression of motlab's video-as-code workflow shape.
//!
//! This is an ORIGINAL re-expression of the workflow's shape, written from
//! the high-level description of motlab (video as code: canvas scene pages
//! rendered frame by frame in headless Chrome with WebCodecs). It is NOT a
//! port of motlab's code and it copies no text from its SKILL.md files.
//!
//! Mapping onto Ali Studio Lane A: a motlab scene page IS the Lane A
//! contract — everything visible is a pure function of time `renderAt(t)`,
//! so the same page drives preview, stills and render. The Rust form keeps
//! that contract as data (`ScenePage`) and turns the project into a render
//! plan; the actual render is refused here because motlab itself is a
//! separate Node/Chrome engine, not vendored into Ali Studio. The real
//! render was proven separately with the published npm package
//! (`@motlab/cli` 1.0.0): 3 scenes, 9.000 s, 1920x1080@30, exit 0.

pub mod project;
pub mod review;
pub mod scene;

pub use project::{AudioCue, MotlabProject, ProjectSpec, ProjectState, RenderPlan, RenderScale};
pub use review::{NoteKind, ReviewGate, ReviewNote, Selection};
pub use scene::{FrameCheck, ScenePage};

// DEDUP (Agent W merge, round 5): the local `ErrorKind` enum, the
// `MotlabError` struct (+ `Display` / `Error` impls) and the local
// `Result<T>` alias are DROPPED. Errors are the crate's single
// `driver_common::DriverError`; `Result<T>` is the crate's
// `rust_form::Result`. The `review::ReviewGate` is KEPT: it is a
// notes-based gate (spend a round, all notes addressed), not the
// shared axis-scored gate. This module is a re-expression of
// motlab's video-as-code workflow shape in Rust (renderAt(t) scene
// pages = the Lane A seek contract), NOT a port of its code.

use crate::rust_form::Result;

/// Request for the `motlab` CLI / MCP tool.
///
/// The render plan is data: the actual encode is refused here
/// (motlab is a separate Node/Chrome engine, not vendored into Ali
/// Studio) — run the published `@motlab/cli` for a real render.
/// Depth maps, object mattes and beat detection are refused
/// (`Unsupported`): their models are not downloaded here.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MotlabRequest {
    pub spec: ProjectSpec,
    pub frame_check: FrameCheck,
    #[serde(default)]
    pub selection: Selection,
    pub version: String,
    /// Round 4 opt-in real render (default false = plan only).
    /// Caller media: `real_frames` or `real_clips` (+
    /// `real_transitions`) or a single `source_path` rendered
    /// whole; result carries measured `real_output`.
    #[serde(flatten)]
    pub real: crate::rust_form::real_render::RealRenderFields,
}

/// Result of a motlab run.
#[derive(Debug, Clone, serde::Serialize)]
pub struct MotlabResult {
    pub state: ProjectState,
    pub total_frames: u32,
    pub duration_s: f64,
    pub render_plan: RenderPlan,
    pub delivered: bool,
    /// Round 4: measured real render, present only when
    /// `execute_real` rendered caller media.
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

pub fn run_motlab(req: MotlabRequest) -> Result<MotlabResult> {
    // Round 4 execute_real: caller media rendered for real;
    // default plan unchanged.
    let real_output = req.real.execute("motlab")?;
    let mut project = MotlabProject::new(req.spec);
    project.brief()?;
    project.build_scenes()?;
    project.frame_check(req.frame_check.clone())?;
    project.review(req.selection)?;
    project.revise()?;
    project.frame_check(req.frame_check)?;
    let plan = project.render_plan(&req.version)?;
    project.deliver(&plan)?;
    Ok(MotlabResult {
            real_output,
        state: project.state,
        total_frames: project.spec.total_frames(),
        duration_s: project.spec.total_s(),
        render_plan: plan,
        delivered: project.state == ProjectState::Delivered,
    })
}

#[cfg(test)]
mod tests {
    use crate::driver_common::DriverError;

    #[test]
    fn error_display_names_kind() {
        // DEDUP (Agent W): the local error type is gone; the crate's
        // single DriverError carries the same seven MCP kinds.
        let e = DriverError::Unsupported("render needs the motlab engine".to_string());
        assert_eq!(e.mcp_kind(), "unsupported");
        assert!(e.to_string().contains("unsupported"));
    }
}
