//! Agent Tool Surface — OpenTake's capability-filtered MCP tools.
//!
//! OpenTake exposes Agent tools grouped as Read/Introspect, Timeline Edit,
//! Generate/Import, Library, and Resources, filtered at runtime so
//! unavailable media, generation, or provider capabilities fail closed
//! instead of being advertised. Its MCP server is authenticated (per-turn
//! loopback endpoint bound to the current project; the old unauthenticated
//! endpoint is disabled).
//!
//! This module re-expresses that shape: a `CapabilitySet` declares what
//! this runtime can actually do; `route_tool` maps each tool name onto an
//! `AliStudioOp` (an existing Ali Studio engine capability), a refusal, or
//! an input error for unknown tools. Generation and BYOK provider tools are
//! always refused — no keys, no provider, no model here.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// Ali Studio engine operations a tool can route to. These are names of
/// capabilities Ali Studio already has (probe/cut/concat/render/verify/
/// scene-detect/silence-trim/caption/overlay/loudness/export, timeline
/// edits, media library), not new implementations.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum AliStudioOp {
    Probe,
    Cut,
    Concat,
    Render,
    Verify,
    SceneDetect,
    SilenceTrim,
    Caption,
    Overlay,
    Loudness,
    Export,
    TimelineEdit,
    MediaLibrary,
    ProjectInfo,
}

/// What this runtime is actually capable of. A tool whose capability is
/// absent is refused as `Unsupported` — never advertised as available.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CapabilitySet {
    /// Local media + FFmpeg engine present.
    pub engine: bool,
    /// A speech model is installed (whisper). `false` here: none is.
    pub transcribe: bool,
    /// Semantic-search model assets installed (~1.5 GB). `false` here.
    pub semantic_search: bool,
    /// A BYOK provider key is configured. `false` here: none is.
    pub byok_provider: bool,
    /// The wgpu compositor is available. `false` here.
    pub compositor: bool,
    /// An authenticated agent session is paired for this project.
    pub authenticated_session: bool,
}

impl CapabilitySet {
    /// The honest capability set of this VM: engine only, no models, no
    /// keys, no compositor, no authenticated session.
    pub fn this_vm() -> Self {
        CapabilitySet {
            engine: true,
            ..Default::default()
        }
    }
}

/// The OpenTake MCP tool surface, grouped as in the README.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgentTool {
    // Read / Introspect
    GetTimeline,
    GetMedia,
    InspectMedia,
    SearchMedia,
    // Timeline Edit
    AddClips,
    SplitClip,
    SetClipProperties,
    SetKeyframes,
    RippleDeleteRanges,
    // Generate / Import
    GenerateVideo,
    GenerateImage,
    GenerateAudio,
    ImportMedia,
    // Library
    CreateFolder,
    MoveToFolder,
    RenameMedia,
    // Resources
    ModelsVideo,
    ModelsImage,
}

impl AgentTool {
    pub fn name(&self) -> &'static str {
        match self {
            AgentTool::GetTimeline => "get_timeline",
            AgentTool::GetMedia => "get_media",
            AgentTool::InspectMedia => "inspect_media",
            AgentTool::SearchMedia => "search_media",
            AgentTool::AddClips => "add_clips",
            AgentTool::SplitClip => "split_clip",
            AgentTool::SetClipProperties => "set_clip_properties",
            AgentTool::SetKeyframes => "set_keyframes",
            AgentTool::RippleDeleteRanges => "ripple_delete_ranges",
            AgentTool::GenerateVideo => "generate_video",
            AgentTool::GenerateImage => "generate_image",
            AgentTool::GenerateAudio => "generate_audio",
            AgentTool::ImportMedia => "import_media",
            AgentTool::CreateFolder => "create_folder",
            AgentTool::MoveToFolder => "move_to_folder",
            AgentTool::RenameMedia => "rename_media",
            AgentTool::ModelsVideo => "models/video",
            AgentTool::ModelsImage => "models/image",
        }
    }

    pub fn group(&self) -> &'static str {
        match self {
            AgentTool::GetTimeline
            | AgentTool::GetMedia
            | AgentTool::InspectMedia
            | AgentTool::SearchMedia => "read",
            AgentTool::AddClips
            | AgentTool::SplitClip
            | AgentTool::SetClipProperties
            | AgentTool::SetKeyframes
            | AgentTool::RippleDeleteRanges => "timeline_edit",
            AgentTool::GenerateVideo
            | AgentTool::GenerateImage
            | AgentTool::GenerateAudio
            | AgentTool::ImportMedia => "generate_import",
            AgentTool::CreateFolder | AgentTool::MoveToFolder | AgentTool::RenameMedia => "library",
            AgentTool::ModelsVideo | AgentTool::ModelsImage => "resources",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "get_timeline" => AgentTool::GetTimeline,
            "get_media" => AgentTool::GetMedia,
            "inspect_media" => AgentTool::InspectMedia,
            "search_media" => AgentTool::SearchMedia,
            "add_clips" => AgentTool::AddClips,
            "split_clip" => AgentTool::SplitClip,
            "set_clip_properties" => AgentTool::SetClipProperties,
            "set_keyframes" => AgentTool::SetKeyframes,
            "ripple_delete_ranges" => AgentTool::RippleDeleteRanges,
            "generate_video" => AgentTool::GenerateVideo,
            "generate_image" => AgentTool::GenerateImage,
            "generate_audio" => AgentTool::GenerateAudio,
            "import_media" => AgentTool::ImportMedia,
            "create_folder" => AgentTool::CreateFolder,
            "move_to_folder" => AgentTool::MoveToFolder,
            "rename_media" => AgentTool::RenameMedia,
            "models/video" => AgentTool::ModelsVideo,
            "models/image" => AgentTool::ModelsImage,
            _ => return None,
        })
    }

    pub fn all() -> Vec<AgentTool> {
        vec![
            AgentTool::GetTimeline,
            AgentTool::GetMedia,
            AgentTool::InspectMedia,
            AgentTool::SearchMedia,
            AgentTool::AddClips,
            AgentTool::SplitClip,
            AgentTool::SetClipProperties,
            AgentTool::SetKeyframes,
            AgentTool::RippleDeleteRanges,
            AgentTool::GenerateVideo,
            AgentTool::GenerateImage,
            AgentTool::GenerateAudio,
            AgentTool::ImportMedia,
            AgentTool::CreateFolder,
            AgentTool::MoveToFolder,
            AgentTool::RenameMedia,
            AgentTool::ModelsVideo,
            AgentTool::ModelsImage,
        ]
    }
}

/// Outcome of routing one tool call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Routed {
    /// The tool maps onto an Ali Studio engine operation.
    AliStudio(AliStudioOp),
    /// The tool is refused honestly, with the reason.
    Refused { kind: &'static str, reason: String },
}

/// Route one tool by name against a capability set. Unknown tools are an
/// `Input` error, never a guessed route. Tools that need an authenticated
/// session are refused when no session is paired (OpenTake's old
/// unauthenticated endpoint stays disabled).
pub fn route_tool(name: &str, caps: &CapabilitySet) -> Result<Routed> {
    let tool = AgentTool::from_name(name)
        .ok_or_else(|| DriverError::Input(format!("unknown tool: {name}")))?;
    Ok(match tool {
        AgentTool::GetTimeline => Routed::AliStudio(AliStudioOp::ProjectInfo),
        AgentTool::GetMedia | AgentTool::InspectMedia => {
            if caps.engine {
                Routed::AliStudio(AliStudioOp::Probe)
            } else {
                Routed::Refused {
                    kind: "missing_tool",
                    reason: "no media engine in this runtime".to_string(),
                }
            }
        }
        AgentTool::SearchMedia => {
            if caps.semantic_search {
                Routed::AliStudio(AliStudioOp::MediaLibrary)
            } else {
                Routed::Refused {
                    kind: "unsupported",
                    reason: "semantic search needs ~1.5 GB model assets, not installed".to_string(),
                }
            }
        }
        AgentTool::AddClips
        | AgentTool::SplitClip
        | AgentTool::SetClipProperties
        | AgentTool::SetKeyframes
        | AgentTool::RippleDeleteRanges => {
            if !caps.authenticated_session {
                Routed::Refused {
                    kind: "cancelled",
                    reason: "timeline edits need an authenticated agent session (unauthenticated endpoint disabled)".to_string(),
                }
            } else if caps.engine {
                Routed::AliStudio(AliStudioOp::TimelineEdit)
            } else {
                Routed::Refused {
                    kind: "missing_tool",
                    reason: "no media engine in this runtime".to_string(),
                }
            }
        }
        AgentTool::GenerateVideo | AgentTool::GenerateImage | AgentTool::GenerateAudio => {
            Routed::Refused {
                kind: "unsupported",
                reason: "AI generation needs a BYOK provider key; none is configured".to_string(),
            }
        }
        AgentTool::ImportMedia => {
            if caps.engine {
                Routed::AliStudio(AliStudioOp::MediaLibrary)
            } else {
                Routed::Refused {
                    kind: "missing_tool",
                    reason: "no media engine in this runtime".to_string(),
                }
            }
        }
        AgentTool::CreateFolder | AgentTool::MoveToFolder | AgentTool::RenameMedia => {
            Routed::AliStudio(AliStudioOp::MediaLibrary)
        }
        AgentTool::ModelsVideo | AgentTool::ModelsImage => Routed::Refused {
            kind: "unsupported",
            reason: "no generation models are installed in this runtime".to_string(),
        },
    })
}

/// The tools this capability set can actually advertise (fail-closed:
/// unavailable tools are not listed).
pub fn advertised_tools(caps: &CapabilitySet) -> Vec<AgentTool> {
    AgentTool::all()
        .into_iter()
        .filter(|t| matches!(route_tool(t.name(), caps), Ok(Routed::AliStudio(_))))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_tools_named() {
        assert_eq!(AgentTool::all().len(), 18);
        for t in AgentTool::all() {
            assert_eq!(AgentTool::from_name(t.name()), Some(t));
        }
    }

    #[test]
    fn unknown_tool_is_input_error() {
        assert_eq!(
            route_tool("delete_everything", &CapabilitySet::this_vm())
                .unwrap_err()
                .mcp_kind(),
            "input"
        );
    }

    #[test]
    fn this_vm_routes() {
        let caps = CapabilitySet::this_vm();
        assert_eq!(
            route_tool("get_timeline", &caps).unwrap(),
            Routed::AliStudio(AliStudioOp::ProjectInfo)
        );
        assert_eq!(
            route_tool("inspect_media", &caps).unwrap(),
            Routed::AliStudio(AliStudioOp::Probe)
        );
        // Generation always refused, no keys here.
        assert!(matches!(
            route_tool("generate_video", &caps).unwrap(),
            Routed::Refused {
                kind: "unsupported",
                ..
            }
        ));
        // Semantic search needs the model assets.
        assert!(matches!(
            route_tool("search_media", &caps).unwrap(),
            Routed::Refused {
                kind: "unsupported",
                ..
            }
        ));
    }

    #[test]
    fn timeline_edit_needs_auth_session() {
        let caps = CapabilitySet::this_vm();
        assert!(matches!(
            route_tool("split_clip", &caps).unwrap(),
            Routed::Refused {
                kind: "cancelled",
                ..
            }
        ));
        let mut authed = CapabilitySet::this_vm();
        authed.authenticated_session = true;
        assert_eq!(
            route_tool("split_clip", &authed).unwrap(),
            Routed::AliStudio(AliStudioOp::TimelineEdit)
        );
    }

    #[test]
    fn advertised_tools_fail_closed() {
        let caps = CapabilitySet::this_vm();
        let names: Vec<&str> = advertised_tools(&caps).iter().map(|t| t.name()).collect();
        assert!(!names.contains(&"generate_video"));
        assert!(!names.contains(&"search_media"));
        assert!(!names.contains(&"split_clip"));
        assert!(names.contains(&"get_timeline"));
        assert!(names.contains(&"inspect_media"));
        assert!(names.contains(&"create_folder"));
    }
}
