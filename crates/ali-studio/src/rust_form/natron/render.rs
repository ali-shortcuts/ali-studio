//! The render plan: headless batch rendering of a frame range, as data.
//!
//! Natron can run without a GUI (`Natron -w <project> <first> <last>`)
//! for batch rendering on a farm. Here the plan is data: the frame
//! range, the Write target, and the exact ffmpeg command that muxes the
//! rendered image sequence into the final clip with Ali Studio's FFmpeg
//! engine. No pixels are rendered by this crate — the 32-bit float
//! linear pipeline, OpenColorIO, and GPU rendering stay `Unsupported`.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

use super::project::NatronProject;


/// Where the Write node puts its frames.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteTarget {
    /// An image sequence, e.g. `out_%04d.png`.
    ImageSequence { pattern: String },
    /// A single video file written directly by the Write node.
    VideoFile { path: String },
}

/// A render plan for one Natron project: frame range + write target +
/// the ffmpeg mux command (as data, never executed here).
#[derive(Debug, Clone)]
pub struct RenderPlan {
    pub project_name: String,
    pub first_frame: u32,
    pub last_frame: u32,
    pub frame_count: u64,
    pub fps: f64,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    /// Proxy rendering (lower resolution) — Natron supports it; the
    /// plan records the factor so the caller can honour it.
    pub proxy_factor: u32,
    pub target: WriteTarget,
}

impl RenderPlan {
    pub fn new(project: &NatronProject, target: WriteTarget) -> Result<Self> {
        match &target {
            WriteTarget::ImageSequence { pattern } => {
                if !pattern.contains("%0") || !pattern.contains('d') {
                    return Err(DriverError::Input(format!(
                        "image sequence pattern '{pattern}' needs a %04d-style frame placeholder"
                    )));
                }
            }
            WriteTarget::VideoFile { path } => {
                if path.trim().is_empty() {
                    return Err(DriverError::Input(
                        "video output path must not be empty".into(),
                    ));
                }
            }
        }
        Ok(RenderPlan {
            project_name: project.name.clone(),
            first_frame: project.first_frame,
            last_frame: project.last_frame,
            frame_count: project.frame_count(),
            fps: project.fps.0,
            width: project.width,
            height: project.height,
            duration_ms: project.duration_ms(),
            proxy_factor: 1,
            target,
        })
    }

    /// Proxy rendering at half / quarter resolution. Factor must be 1, 2,
    /// or 4; anything else is refused.
    pub fn with_proxy(mut self, factor: u32) -> Result<Self> {
        if !matches!(factor, 1 | 2 | 4) {
            return Err(DriverError::Input(format!(
                "proxy factor {factor} not supported (1, 2, or 4)"
            )));
        }
        self.proxy_factor = factor;
        Ok(self)
    }

    /// The ffmpeg command (as data) that muxes the rendered image
    /// sequence into the final clip at -14 LUFS-ready settings. Only
    /// valid for an image-sequence target.
    pub fn mux_command(&self) -> Result<String> {
        match &self.target {
            WriteTarget::ImageSequence { pattern } => Ok(format!(
                "ffmpeg -framerate {} -i {} -c:v libx264 -pix_fmt yuv420p -r {} {}",
                self.fps, pattern, self.fps, "comp.mp4"
            )),
            WriteTarget::VideoFile { .. } => Err(DriverError::Input(
                "mux_command only applies to an image-sequence target".into(),
            )),
        }
    }

    /// The headless Natron command this plan corresponds to (as data —
    /// Natron is not installed here, so it is never executed).
    pub fn natron_command(&self) -> String {
        format!(
            "Natron -w {}.ntp {} {}",
            self.project_name, self.first_frame, self.last_frame
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust_form::natron::graph::{Node, NodeKind};
    use crate::rust_form::natron::project::NatronProject;

    fn reviewed_project() -> NatronProject {
        let mut p = NatronProject::new("shot01", 25.0, 1280, 720, 10, 59).unwrap();
        p.import_media("read", "plate.mp4").unwrap();
        p.add_node(Node::new("grade", NodeKind::Grade)).unwrap();
        p.connect("read", "grade", 0).unwrap();
        p.finish_graph("out_%04d.png").unwrap();
        p.review(9, vec![]).unwrap();
        p
    }

    #[test]
    fn plan_counts_and_mux_command() {
        let mut p = reviewed_project();
        let plan = p
            .render_plan(WriteTarget::ImageSequence {
                pattern: "out_%04d.png".into(),
            })
            .unwrap();
        assert_eq!(plan.frame_count, 50);
        assert_eq!(plan.duration_ms, 2000);
        assert!(plan
            .mux_command()
            .unwrap()
            .contains("-framerate 25 -i out_%04d.png"));
        assert_eq!(plan.natron_command(), "Natron -w shot01.ntp 10 59");
    }

    #[test]
    fn bad_sequence_pattern_refused() {
        let mut p = reviewed_project();
        assert!(matches!(
            p.render_plan(WriteTarget::ImageSequence {
                pattern: "out.png".into()
            }),
            Err(DriverError::Input(_))
        ));
    }

    #[test]
    fn proxy_factors() {
        let mut p = reviewed_project();
        let plan = p
            .render_plan(WriteTarget::ImageSequence {
                pattern: "out_%04d.png".into(),
            })
            .unwrap()
            .with_proxy(2)
            .unwrap();
        assert_eq!(plan.proxy_factor, 2);
        assert!(plan.with_proxy(3).is_err());
    }

    #[test]
    fn mux_command_refused_for_video_target() {
        let mut p = reviewed_project();
        let plan = p
            .render_plan(WriteTarget::VideoFile {
                path: "out.mp4".into(),
            })
            .unwrap();
        assert!(matches!(plan.mux_command(), Err(DriverError::Input(_))));
    }
}
