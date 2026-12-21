//! Routing of the 18 Diffusion Studio tools (`packages/dapi`) onto
//! Ali Studio operations.
//!
//! The tools are one catalog, reachable as MCP tools (the app serves
//! Streamable HTTP at `http://127.0.0.1:3274/mcp`) and as `diffusion`
//! CLI commands (`dapi` alias). Every tool runs inside the app, so the
//! app has to be running. Ali Studio has no running Diffusion Studio
//! app, so anything that needs the app is `Unsupported` here; the
//! routing records exactly what each tool maps to and why.

use crate::rust_form::diffusion_editor::Outcome;

/// What an Ali Studio operation a Diffusion Studio tool maps to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AliStudioOp {
    /// `ali-studio inspect` / probe: container + codec metadata.
    Inspect,
    /// Frame check from measured frames (Lane A capture / verify shape).
    FrameCheck,
    /// Structural analysis (`timeline::check_scene`).
    StructuralCheck,
    /// Export plan (`export::ExportPlan`).
    Export,
    /// Caption work from a caller-supplied transcript (SRT only).
    Caption,
    /// Silence / filler removal over a caller-supplied transcript.
    SilenceTrim,
    /// Loudness to −14 LUFS.
    Loudness,
}

/// Where a tool goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// Maps to an Ali Studio operation.
    To(AliStudioOp),
    /// Cannot run here; the reason is the honest refusal.
    Refused(Outcome),
}

/// Route one of the 18 dapi tools by name (MCP name = CLI command).
pub fn route_tool(name: &str) -> Route {
    match name {
        // Project loop — needs the running app.
        "open" => Route::Refused(Outcome::Unsupported("needs the running Diffusion Studio app")),
        "context" => Route::Refused(Outcome::Unsupported("needs the running Diffusion Studio app")),
        "window" | "screenshot" | "logs" => {
            Route::Refused(Outcome::Unsupported("needs the running Diffusion Studio app"))
        }
        "report" => Route::Refused(Outcome::Unsupported("needs the running Diffusion Studio app and gh")),
        // Inspection: probe maps cleanly; frame tools map to the
        // frame-check shape (measured frames only, never invented).
        "probe" => Route::To(AliStudioOp::Inspect),
        "grab" | "filmstrip" | "capture" => Route::To(AliStudioOp::FrameCheck),
        "waveform" => Route::To(AliStudioOp::SilenceTrim),
        "check" => Route::To(AliStudioOp::StructuralCheck),
        "export" => Route::To(AliStudioOp::Export),
        // Transcription needs a speech model; Ali Studio has no weights.
        "transcribe" => Route::Refused(Outcome::Unsupported("no speech model weights here")),
        // Multimodal model: not available here.
        "listen" => Route::Refused(Outcome::Unsupported("needs a multimodal model")),
        // Paid credits / cloud models (images, video, music, speech,
        // upscaling; Pro models such as Veo 3.1).
        "generate" | "job" => {
            Route::Refused(Outcome::Unsupported("paid credits / cloud generation"))
        }
        // SAM 2.1 segmentation weights.
        "segment" => Route::Refused(Outcome::Unsupported("needs SAM 2.1 weights")),
        // Font discovery needs network (Google Fonts / local families).
        "fonts" => Route::Refused(Outcome::Unsupported("needs network font discovery")),
        _ => Route::Refused(Outcome::Input("unknown Diffusion Studio tool")),
    }
}

/// The 18 tools in the dapi catalog, in the order the tool reference
/// lists them.
pub const ALL_TOOLS: [&str; 18] = [
    "open", "context", "capture", "check", "export", "probe", "grab", "transcribe",
    "filmstrip", "waveform", "listen", "generate", "job", "logs", "screenshot", "window",
    "fonts", "report",
];

/// Count how many of the 18 tools route to Ali Studio operations.
pub fn routed_count() -> (usize, usize) {
    let routed = ALL_TOOLS
        .iter()
        .filter(|t| matches!(route_tool(t), Route::To(_)))
        .count();
    (routed, ALL_TOOLS.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_18_tools_have_a_route() {
        for tool in ALL_TOOLS {
            let r = route_tool(tool);
            assert_ne!(r, Route::Refused(Outcome::Input("unknown Diffusion Studio tool")), "{tool}");
        }
    }

    #[test]
    fn routed_tools_are_seven() {
        // probe, grab, filmstrip, capture, waveform, check, export.
        assert_eq!(routed_count(), (7, 18));
    }

    #[test]
    fn probe_maps_to_inspect_and_export_to_export() {
        assert_eq!(route_tool("probe"), Route::To(AliStudioOp::Inspect));
        assert_eq!(route_tool("export"), Route::To(AliStudioOp::Export));
        assert_eq!(route_tool("check"), Route::To(AliStudioOp::StructuralCheck));
    }

    #[test]
    fn paid_and_model_tools_refused() {
        assert_eq!(
            route_tool("generate"),
            Route::Refused(Outcome::Unsupported("paid credits / cloud generation"))
        );
        assert_eq!(
            route_tool("transcribe"),
            Route::Refused(Outcome::Unsupported("no speech model weights here"))
        );
        assert_eq!(
            route_tool("listen"),
            Route::Refused(Outcome::Unsupported("needs a multimodal model"))
        );
        assert_eq!(
            route_tool("segment"),
            Route::Refused(Outcome::Unsupported("needs SAM 2.1 weights"))
        );
    }

    #[test]
    fn unknown_tool_is_input_error() {
        assert_eq!(
            route_tool("teleport"),
            Route::Refused(Outcome::Input("unknown Diffusion Studio tool"))
        );
    }
}
