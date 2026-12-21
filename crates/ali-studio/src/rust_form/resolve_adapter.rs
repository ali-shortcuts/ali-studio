//! Rust-form adapter for `davinci-resolve-mcp` (samuelgursky, MIT, v5.7.13).
//!
//! **This is an original Rust re-expression, not a port of the repo's code.**
//! No Python/JS from the repo was run, imported, copied, or executed here
//! (the cloned content failed an execution-risk check in this environment,
//! so it was only read with plain file viewing). The tool *shapes* below
//! were taken from the repo's README + the compound-tool function names
//! in `src/server.py` (37 tools) and the advanced-server tool list in
//! the README (18 tools).
//!
//! Design: every Resolve MCP call is classified into one of three routes:
//! * `AliStudio` — the call maps onto something Ali Studio v0.1 already
//!   has (Timeline v0.2, VideoEngine probe/cut/concat/render/verify,
//!   scene-detect, silence-trim, caption, overlay, loudness, export,
//!   MCP server). The adapter returns a concrete `AliStudioOp` the
//!   engine can execute; it never invents a Resolve result.
//! * `ResolveOnly` — the call can only be served by a live DaVinci
//!   Resolve Studio 18.5+ over its scripting API. Resolve is NOT
//!   installed here, is paid, and was NOT installed by this task.
//!   These calls are refused as `Unsupported` with an explicit reason.
//! * `Unsupported` — Ali Studio has no engine for it yet (grade/Fusion/
//!   Fairlight/transcribe), even in Rust form. Refused honestly.
//!
//! DEDUP (Agent S merge): the work dir's `ErrorKind` / `AdapterError`
//! and its whole Timeline v0.2 mirror (`RationalTime`, `TimeRange`,
//! `Clip`, `TimelineItem`, `Track`, `TrackKind`, `Marker`, `Timeline`)
//! are gone — errors are the crate's single `driver_common::DriverError`
//! and the timeline types are the crate's real Timeline v0.2 in
//! `lib.rs` (the adapter never depended on them until merge).

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use std::collections::BTreeMap;

// ---------------------------------------------------------------------------
// Resolve tool inventory (from README + src/server.py, read-only)
// ---------------------------------------------------------------------------

/// The 37 compound MCP tools of the live server (`src/server.py`).
/// Each is `tool(action, params)`; the full granular server has 390
/// one-tool-per-method tools, which are NOT enumerated here — the
/// compound surface is the supported one.
pub const COMPOUND_TOOLS: [&str; 37] = [
    "setup",
    "resolve_control",
    "layout_presets",
    "render_presets",
    "project_manager",
    "project_manager_folders",
    "project_manager_cloud",
    "project_manager_database",
    "project_settings",
    "render",
    "media_storage",
    "media_pool",
    "folder",
    "media_pool_item",
    "media_pool_item_markers",
    "media_analysis",
    "timeline_versioning",
    "edit_engine",
    "timeline",
    "timeline_markers",
    "timeline_frame",
    "timeline_ai",
    "timeline_item",
    "timeline_item_markers",
    "timeline_item_fusion",
    "timeline_item_color",
    "timeline_item_takes",
    "gallery",
    "gallery_stills",
    "graph",
    "color_group",
    "fusion_comp",
    "fuse_plugin",
    "lut",
    "dctl",
    "script_plugin",
    "knowledge",
];

/// The 18 tools of the optional offline advanced server
/// (`resolve-advanced`, Node, file-based .drp/.drt/.drx editing,
/// no Resolve running). Listed in the README.
pub const ADVANCED_TOOLS: [&str; 18] = [
    "drp",
    "drt",
    "drx",
    "offline_ref",
    "conform",
    "color_trace",
    "fusion",
    "audio_plan",
    "fairlight",
    "audio",
    "project_read",
    "project_db",
    "pipeline",
    "capabilities",
    "deliverable",
    "media",
    "editorial",
    "provenance",
];

/// Domain workflow prompts (slash prompts / skills), from AGENTS.md.
pub const WORKFLOWS: [&str; 8] = [
    "color_grade_workflow",
    "timeline_edit_workflow",
    "conform_workflow",
    "delivery_workflow",
    "fusion_workflow",
    "audio_workflow",
    "media_pool_workflow",
    "analyze_media",
];

pub fn is_known_tool(name: &str) -> bool {
    COMPOUND_TOOLS.contains(&name) || ADVANCED_TOOLS.contains(&name)
}

// ---------------------------------------------------------------------------
// Routing
// ---------------------------------------------------------------------------

/// An Ali Studio operation a Resolve call maps onto. These are the
/// operations the real `VideoEngine` already implements (or, for
/// `TimelineList`/`ProjectInfo`, pure in-memory timeline/project reads).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AliStudioOp {
    /// Read the timeline: clips, positions, duration, markers.
    TimelineList,
    /// Add/list/delete markers (Timeline.markers).
    TimelineMarkers,
    /// Cut / ripple-insert / replace-source-range -> VideoEngine::cut.
    Cut,
    /// Concat / append-to-timeline -> VideoEngine::concat.
    Concat,
    /// Render the timeline / a render job -> VideoEngine::render.
    Render,
    /// Delivery export presets (reels/shorts/tiktok) -> VideoEngine::export.
    Export,
    /// Probe / inspect a source file -> VideoEngine::inspect.
    Inspect,
    /// Verify a rendered file -> VideoEngine::verify.
    Verify,
    /// Scene detection -> VideoEngine::scene_detect.
    SceneDetect,
    /// Silence trim -> VideoEngine::silence_trim.
    SilenceTrim,
    /// SRT caption burn/mux -> VideoEngine::caption.
    Caption,
    /// Text overlay -> VideoEngine::overlay.
    Overlay,
    /// Loudness measure/normalise -> VideoEngine::loudness.
    Loudness,
    /// Read-only project info (name, timeline, settings subset).
    ProjectInfo,
    /// Create a new empty Ali Studio project/timeline.
    ProjectCreate,
    /// Return the adapter's own tool/capability list.
    Capabilities,
}

/// The routing decision for one Resolve MCP call.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Route {
    /// Execute as this Ali Studio operation.
    AliStudio(AliStudioOp),
    /// Can only be served by a live Resolve Studio. Refused.
    ResolveOnly { reason: String },
    /// No Ali Studio engine exists for this yet. Refused.
    Unsupported { reason: String },
}

pub const RESOLVE_NOT_INSTALLED: &str = "DaVinci Resolve Studio 18.5+ is not installed in this VM, is paid software, and was not installed by this task; no Resolve scripting API is reachable";

fn resolve_only(action: &str) -> Route {
    Route::ResolveOnly {
        reason: format!("{RESOLVE_NOT_INSTALLED}; Resolve call {action} cannot be served"),
    }
}

fn unsupported(reason: &str) -> Route {
    Route::Unsupported {
        reason: reason.to_string(),
    }
}

/// Route one Resolve MCP call (`tool`, `action`) to Ali Studio.
///
/// Unknown tools are an `Input` error, never a guessed route.
/// Actions are matched on the compound tool's documented action names
/// where known; unrecognised actions on a *routable* tool fall back to
/// that tool's default Ali Studio operation, and unrecognised actions
/// on a Resolve-only tool are refused as Resolve-only.
pub fn route(tool: &str, action: &str) -> Result<Route> {
    if !is_known_tool(tool) {
        return Err(DriverError::Input(format!("unknown Resolve tool: {tool}")));
    }
    let route = match tool {
        // --- Connection / setup: only a live Resolve can answer. ---
        "setup" | "resolve_control" => resolve_only(action),
        // --- Project lifecycle: read/create map; the rest needs Resolve. ---
        "project_manager" => match action {
            "list" | "get" | "get_current" | "info" | "state" => {
                Route::AliStudio(AliStudioOp::ProjectInfo)
            }
            "create" | "new" => Route::AliStudio(AliStudioOp::ProjectCreate),
            _ => resolve_only(action),
        },
        "project_manager_folders" | "project_manager_cloud"
        | "project_manager_database" => resolve_only(action),
        "project_settings" => match action {
            "get" | "list" | "read" => Route::AliStudio(AliStudioOp::ProjectInfo),
            _ => resolve_only(action),
        },
        // --- Media pool: listing/inspecting sources maps to probe. ---
        "media_storage" | "media_pool" | "folder" => match action {
            "list" | "get" | "info" | "probe" | "inspect" | "append_to_timeline" => {
                Route::AliStudio(AliStudioOp::Inspect)
            }
            "import" | "add" => Route::AliStudio(AliStudioOp::Inspect),
            _ => resolve_only(action),
        },
        "media_pool_item" => match action {
            "get" | "info" | "probe" | "inspect" | "list_markers" => {
                Route::AliStudio(AliStudioOp::Inspect)
            }
            _ => resolve_only(action),
        },
        "media_pool_item_markers" => Route::AliStudio(AliStudioOp::TimelineMarkers),
        // --- Analysis: only the source-safe, file-based parts map. ---
        "media_analysis" => match action {
            "capabilities" | "install_guidance" => {
                Route::AliStudio(AliStudioOp::Capabilities)
            }
            "analyze_project" | "analyze_sequence" => {
                Route::AliStudio(AliStudioOp::SceneDetect)
            }
            "analyze_clip" | "probe" => Route::AliStudio(AliStudioOp::Inspect),
            _ => unsupported("media_analysis action needs transcription/visual analysis or Resolve writeback, which Ali Studio does not have"),
        },
        // --- Timeline: the core of the adapter. ---
        "timeline" => match action {
            "list" | "get" | "get_current" | "info" | "state" | "get_track_count"
            | "import_timeline_checked" | "import_from_drp" => {
                Route::AliStudio(AliStudioOp::TimelineList)
            }
            "apply_cuts" | "ripple_insert" | "replace_source_range" | "delete_track"
            | "trim" | "split" | "cut" => Route::AliStudio(AliStudioOp::Cut),
            "append" | "concat" | "append_to_timeline" => {
                Route::AliStudio(AliStudioOp::Concat)
            }
            "render" | "export" => Route::AliStudio(AliStudioOp::Render),
            _ => Route::AliStudio(AliStudioOp::TimelineList),
        },
        "timeline_markers" => Route::AliStudio(AliStudioOp::TimelineMarkers),
        "timeline_frame" => Route::AliStudio(AliStudioOp::Inspect),
        "timeline_versioning" => {
            unsupported("timeline versioning is not implemented in Ali Studio v0.1")
        }
        "edit_engine" => match action {
            "apply_cuts" | "ripple_insert" | "replace_source_range" => {
                Route::AliStudio(AliStudioOp::Cut)
            }
            _ => Route::AliStudio(AliStudioOp::TimelineList),
        },
        // --- AI / takes / transcription: no engine in Ali Studio. ---
        "timeline_ai" => unsupported(
            "timeline_ai needs a transcription/AI engine; Ali Studio transcribe is Unsupported (no Whisper/WhisperX weights)",
        ),
        "timeline_item_takes" => {
            unsupported("take selection needs a transcript; Ali Studio transcribe is Unsupported")
        }
        // --- Timeline items: read/property edits map; grade/Fusion do not. ---
        "timeline_item" => match action {
            "get" | "list" | "info" | "probe" | "get_property" | "set_property"
            | "enable" | "disable" | "set_enabled" => {
                Route::AliStudio(AliStudioOp::TimelineList)
            }
            "cut" | "trim" | "split" => Route::AliStudio(AliStudioOp::Cut),
            _ => Route::AliStudio(AliStudioOp::TimelineList),
        },
        "timeline_item_markers" => Route::AliStudio(AliStudioOp::TimelineMarkers),
        "timeline_item_fusion" | "fusion_comp" | "fuse_plugin" | "graph" => {
            unsupported("Fusion / node-graph work needs a Fusion engine; Ali Studio has none")
        }
        "timeline_item_color" | "color_group" | "lut" | "dctl" | "gallery"
        | "gallery_stills" => {
            unsupported("grading / LUT / DCTL / Gallery work needs a colour engine; Ali Studio has none in v0.1")
        }
        "script_plugin" => {
            unsupported("Resolve script plugins run inside Resolve; no Resolve is installed")
        }
        // --- Render / delivery. ---
        "render" => Route::AliStudio(AliStudioOp::Render),
        "render_presets" | "layout_presets" => match action {
            "list" | "get" => Route::AliStudio(AliStudioOp::Capabilities),
            _ => resolve_only(action),
        },
        // --- Knowledge: the adapter's own docs/capabilities. ---
        "knowledge" => Route::AliStudio(AliStudioOp::Capabilities),
        // --- Advanced (offline, file-based) tools. ---
        "project_read" => Route::AliStudio(AliStudioOp::ProjectInfo),
        "capabilities" => Route::AliStudio(AliStudioOp::Capabilities),
        "deliverable" => Route::AliStudio(AliStudioOp::Export),
        "editorial" => Route::AliStudio(AliStudioOp::TimelineList),
        "media" => Route::AliStudio(AliStudioOp::Inspect),
        "drp" | "drt" => {
            unsupported("Resolve .drp/.drt project files need a Resolve project reader; Ali Studio reads OTIO JSON and its own project JSON only")
        }
        "drx" | "color_trace" => {
            unsupported("Resolve .drx grades need a colour engine; Ali Studio has none in v0.1")
        }
        "conform" => {
            unsupported("conform/relink QC against a Resolve reference needs a Resolve project reader")
        }
        "fusion" => {
            unsupported("Fusion composition files need a Fusion engine; Ali Studio has none")
        }
        "audio_plan" | "fairlight" | "audio" => {
            unsupported("Fairlight bus routing / audio planning needs an audio engine beyond loudness; Ali Studio has loudness only")
        }
        "project_db" | "pipeline" | "provenance" | "offline_ref" => {
            unsupported("Resolve project-DB / pipeline / provenance work needs a Resolve project reader; Ali Studio has none")
        }
        _ => return Err(DriverError::Input(format!("unhandled known tool: {tool}"))),
    };
    Ok(route)
}

// ---------------------------------------------------------------------------
// Dispatch: a Resolve call in, a routed plan or an honest refusal out
// ---------------------------------------------------------------------------

/// One incoming Resolve MCP call. Params are plain key/value strings —
/// the adapter never parses Resolve's Python objects.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ResolveCall {
    pub tool: String,
    pub action: String,
    #[serde(default)]
    pub params: BTreeMap<String, String>,
    /// Round 4: real execution stays refused — DaVinci Resolve
    /// is an external app, not installed and never called; the
    /// adapter routes only. Default false = routing plan.
    #[serde(default)]
    pub execute_real: bool,
}

impl ResolveCall {
    pub fn new(tool: impl Into<String>, action: impl Into<String>) -> Self {
        Self {
            tool: tool.into(),
            action: action.into(),
            params: BTreeMap::new(),
            execute_real: false,
        }
    }
    pub fn with(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.params.insert(key.into(), value.into());
        self
    }
}

/// What the adapter returns for a call.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Dispatch {
    /// Route to this Ali Studio operation, with the call's params
    /// carried through for the engine to validate.
    Routed {
        op: AliStudioOp,
        params: BTreeMap<String, String>,
    },
    /// Refused honestly: no Resolve, no engine, no faked result.
    Refused { kind: String, reason: String },
}

pub fn dispatch(call: &ResolveCall) -> Result<Dispatch> {
    // Round 4: execute_real refused with named blocker.
    crate::rust_form::real_render::refuse_blocked(
        "resolve-adapter",
        call.execute_real,
        "DaVinci Resolve is an external app, not installed and never called; adapter routes only",
    )?;
    match route(&call.tool, &call.action)? {
        Route::AliStudio(op) => Ok(Dispatch::Routed {
            op,
            params: call.params.clone(),
        }),
        Route::ResolveOnly { reason } => Ok(Dispatch::Refused {
            kind: "unsupported".to_string(),
            reason,
        }),
        Route::Unsupported { reason } => Ok(Dispatch::Refused {
            kind: "unsupported".to_string(),
            reason,
        }),
    }
}

/// Human-readable capability report: which Resolve tools route to
/// Ali Studio, and which are refused (and why, in one line each).
pub fn capability_report() -> Vec<(String, String)> {
    let mut out = Vec::new();
    for tool in COMPOUND_TOOLS.iter().chain(ADVANCED_TOOLS.iter()) {
        // Probe with a neutral action; tools whose routing depends on
        // the action get the generic note.
        let note = match route(tool, "list") {
            Ok(Route::AliStudio(op)) => format!("routes to Ali Studio: {:?}", op),
            Ok(Route::ResolveOnly { .. }) => {
                "refused: needs a live DaVinci Resolve Studio".to_string()
            }
            Ok(Route::Unsupported { reason }) => format!("refused: {reason}"),
            Err(e) => format!("error: {e}"),
        };
        out.push((tool.to_string(), note));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Clip, RationalTime, TimeRange, Timeline};

    #[test]
    fn all_55_tools_are_known_and_routed() {
        assert_eq!(COMPOUND_TOOLS.len(), 37);
        assert_eq!(ADVANCED_TOOLS.len(), 18);
        for tool in COMPOUND_TOOLS.iter().chain(ADVANCED_TOOLS.iter()) {
            let r = route(tool, "list");
            assert!(
                r.is_ok(),
                "tool {tool} must route or refuse, not error: {:?}",
                r
            );
        }
    }

    #[test]
    fn unknown_tool_is_an_input_error_not_a_guess() {
        let e = route("resolve_magic", "list").unwrap_err();
        assert_eq!(e.mcp_kind(), "input");
    }

    #[test]
    fn timeline_routes_to_ali_studio() {
        assert_eq!(
            route("timeline", "list").unwrap(),
            Route::AliStudio(AliStudioOp::TimelineList)
        );
        assert_eq!(
            route("timeline", "apply_cuts").unwrap(),
            Route::AliStudio(AliStudioOp::Cut)
        );
        assert_eq!(
            route("timeline", "ripple_insert").unwrap(),
            Route::AliStudio(AliStudioOp::Cut)
        );
        assert_eq!(
            route("timeline_markers", "add").unwrap(),
            Route::AliStudio(AliStudioOp::TimelineMarkers)
        );
        assert_eq!(
            route("timeline_item", "get").unwrap(),
            Route::AliStudio(AliStudioOp::TimelineList)
        );
    }

    #[test]
    fn resolve_only_calls_are_refused() {
        match route("resolve_control", "ping").unwrap() {
            Route::ResolveOnly { reason } => {
                assert!(reason.contains("not installed"), "{reason}");
            }
            other => panic!("expected ResolveOnly, got {other:?}"),
        }
        match route("setup", "check").unwrap() {
            Route::ResolveOnly { .. } => {}
            other => panic!("expected ResolveOnly, got {other:?}"),
        }
        match route("project_manager_database", "list").unwrap() {
            Route::ResolveOnly { .. } => {}
            other => panic!("expected ResolveOnly, got {other:?}"),
        }
    }

    #[test]
    fn grade_fusion_and_ai_are_unsupported_not_faked() {
        for (tool, action) in [
            ("timeline_item_color", "apply_grade"),
            ("fusion_comp", "create"),
            ("color_group", "apply"),
            ("lut", "apply"),
            ("dctl", "apply"),
            ("timeline_ai", "transcribe"),
            ("timeline_item_takes", "select_best"),
            ("drx", "apply"),
            ("fusion", "create"),
            ("fairlight", "route"),
        ] {
            match route(tool, action).unwrap() {
                Route::Unsupported { .. } => {}
                other => panic!("{tool}/{action}: expected Unsupported, got {other:?}"),
            }
        }
    }

    #[test]
    fn render_media_and_project_read_route() {
        assert_eq!(
            route("render", "add_job").unwrap(),
            Route::AliStudio(AliStudioOp::Render)
        );
        assert_eq!(
            route("media_pool", "list").unwrap(),
            Route::AliStudio(AliStudioOp::Inspect)
        );
        assert_eq!(
            route("media_analysis", "capabilities").unwrap(),
            Route::AliStudio(AliStudioOp::Capabilities)
        );
        assert_eq!(
            route("project_read", "read").unwrap(),
            Route::AliStudio(AliStudioOp::ProjectInfo)
        );
        assert_eq!(
            route("deliverable", "qc").unwrap(),
            Route::AliStudio(AliStudioOp::Export)
        );
        assert_eq!(
            route("knowledge", "search").unwrap(),
            Route::AliStudio(AliStudioOp::Capabilities)
        );
    }

    #[test]
    fn dispatch_carries_params_and_refuses_honestly() {
        let call = ResolveCall::new("timeline", "apply_cuts")
            .with("timeline_id", "tl-1")
            .with("cuts", "10,20");
        match dispatch(&call).unwrap() {
            Dispatch::Routed { op, params } => {
                assert_eq!(op, AliStudioOp::Cut);
                assert_eq!(params.get("timeline_id").map(|s| s.as_str()), Some("tl-1"));
            }
            other => panic!("expected Routed, got {other:?}"),
        }
        let call = ResolveCall::new("timeline_item_color", "apply_grade");
        match dispatch(&call).unwrap() {
            Dispatch::Refused { kind, .. } => assert_eq!(kind, "unsupported"),
            other => panic!("expected Refused, got {other:?}"),
        }
    }

    #[test]
    fn timeline_v02_types_are_the_crates_own_not_a_mirror() {
        // The adapter's old Timeline mirror is gone: this test uses
        // the crate's real Timeline v0.2 types from lib.rs.
        let fps = 30;
        let t0 = RationalTime::new(0, fps).unwrap();
        let d = RationalTime::new(60, fps).unwrap();
        let clip = Clip {
            name: "a.mp4".to_string(),
            source: std::path::PathBuf::from("a.mp4"),
            source_range: TimeRange {
                start: t0,
                duration: d,
            },
            available_range: Some(TimeRange {
                start: t0,
                duration: d,
            }),
            speed: 1.0,
            enabled: true,
            effects: Vec::new(),
            metadata: serde_json::Map::new(),
         ..Default::default() };
        let tl = Timeline::single_track(fps, vec![clip]);
        assert_eq!(tl.clip_count(), 1);
        assert_eq!(tl.duration_frames(), 60);
        assert!((tl.duration_seconds() - 2.0).abs() < 1e-9);
        // Position is derived, never stored.
        assert_eq!(tl.tracks[0].item_position_frames(0), 0);
    }

    #[test]
    fn capability_report_covers_all_55_tools() {
        let report = capability_report();
        assert_eq!(report.len(), 55);
        let routed = report
            .iter()
            .filter(|(_, n)| n.starts_with("routes to"))
            .count();
        let refused = report.len() - routed;
        assert!(
            routed > 0 && refused > 0,
            "routed={routed} refused={refused}"
        );
    }
}
