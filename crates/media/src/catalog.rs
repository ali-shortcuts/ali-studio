//! Categorised, searchable catalogue of Ali Studio's 179 MCP tools,
//! plus the genuinely callable native (in-process, synchronous) slice
//! of the `ali_studio` public API.
//!
//! Honesty boundary: the catalogue is native —
//! `ali_studio::mcp::tools_list()` and `ali_studio::mcp::TOOL_NAMES`
//! are public — and per-tool *dispatch* is native too, through the
//! public embeddable API in the ali-studio crate
//! (`mcp::dispatch_tool` / `mcp::dispatch_tool_blocking` /
//! `mcp::is_dispatchable_tool`), consumed as
//! [`crate::dispatch_media_tool`]. Every one of the 179 names routes
//! to the same dispatch arm the Ali Studio MCP stdio server uses;
//! the blocking stdio server loop (`mcp::run_stdio_server`) is still
//! deliberately not wrapped, as it would hijack this process's
//! stdin/stdout. Dispatchable means routed in-process — an
//! individual tool can still refuse at runtime (missing
//! ffmpeg/external tool, invalid input, unsupported option), and
//! that refusal is its real result. See [`dispatch_status`].
//!
//! Note on shape: `tools_list()` returns a bare JSON array of tool
//! objects; the `{"tools": [...]}` wrapping happens only inside the
//! private message handler. [`tool_entries`] accepts both shapes.

use serde_json::{json, Value};
use std::collections::BTreeMap;

/// One catalogue entry, normalised from `tools_list()`.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolEntry {
    /// Wire name, e.g. `ali-studio/caption`.
    pub name: String,
    /// Bare name, e.g. `caption`.
    pub short_name: String,
    pub description: String,
    /// Family from [`categorize`], e.g. `core-engine`.
    pub family: &'static str,
    /// First hyphen segment of the short name, e.g. `transcribe`
    /// for `transcribe-fast` (the whole name when unhyphenated).
    pub prefix: String,
    /// `inputSchema.required` field names.
    pub required: Vec<String>,
    /// `inputSchema.properties` keys, sorted.
    pub properties: Vec<String>,
}

/// Family labels. Every one of the current 179 tools lands in a real
/// family; `other` exists only so a future upstream tool is labelled
/// honestly instead of silently mis-filed.
pub mod family {
    pub const CORE_ENGINE: &str = "core-engine";
    pub const EDITING_PIPELINE: &str = "editing-pipeline";
    pub const ANIMATION_MOTION: &str = "animation-motion";
    pub const SPEECH_CAPTIONS: &str = "speech-captions";
    pub const EDITOR_INTEROP: &str = "editor-interop";
    pub const EFFECTS_COLOR_AUDIO: &str = "effects-color-audio";
    pub const MEDIA_MANAGEMENT: &str = "media-management";
    pub const CONTENT_GENERATOR: &str = "content-generator";
    pub const OTHER: &str = "other";
}

/// Categorise a bare tool name by family. Explicit sets cover the
/// known catalogue (editor adapters and domain generators have no
/// tell-tale prefix); keyword/prefix rules catch future tools of an
/// obvious kind before falling back to `other`.
pub fn categorize(short_name: &str) -> &'static str {
    use family::*;
    match short_name {
        // The original engine tools plus project render/OTIO export.
        "probe" | "cut" | "concat" | "overlay" | "loudness" | "export" | "scene-detect"
        | "silence-trim" | "verify" | "render" | "export-otio" | "lossless-cut"
        | "concat-project" | "pipeline" | "batch" | "export-farm" => CORE_ENGINE,

        // Speech, transcription and captioning.
        "caption" | "autosubs" | "subtitle-edit" | "whisperx" | "musetalk" | "kokoro-tts"
        | "eyes-index" => SPEECH_CAPTIONS,
        _ if short_name.starts_with("transcribe") => SPEECH_CAPTIONS,

        // Adapters/bridges to external editors and NLEs.
        "resolve-adapter" | "davinci-resolve" | "shotcut" | "kdenlive" | "olive" | "natron"
        | "blender-vse" | "obs" | "openshot" | "flowblade" | "pitivi" | "vsdc" | "avid"
        | "opentake" | "opencut" | "interchange" => EDITOR_INTEROP,

        // Animation, motion graphics and drawn/2D-3D authoring.
        "motion-skills" | "motion-plan" | "motion" | "frame-motion" | "openmotion"
        | "vector-motion" | "draw-anim" | "anim-studio" | "html-anim" | "gsap-timeline"
        | "lottie-author" | "lottie-render" | "threejs" | "scene-3d" | "manim" | "animejs"
        | "rive" | "hyperframes" | "remotion-render" | "vawe-render" | "explainer-canvas"
        | "whiteboard" | "stickman" | "grease-pencil" | "krita-animation" | "opentoonz"
        | "synfig" | "pencil2d" | "tupitube" | "wick" | "enve" | "glaxnimate" | "tahoma2d"
        | "aseprite" | "piskel" | "libresprite" | "kinetograph" | "motlab" | "stopmotion"
        | "comic" | "dataviz" | "map-route" | "weather-cards" => ANIMATION_MOTION,

        // Effects, colour, audio processing and restoration.
        "decorate" | "color-audio" | "color-match" | "grade" | "vfx" | "audio-synth"
        | "photo" | "restore" | "repair" | "video360" | "tracker" | "object-remove"
        | "green-screen" | "virtual-bg" | "hdr" | "retime" | "scale" | "visualizer"
        | "diffusion-editor" | "node-graph" | "script" => EFFECTS_COLOR_AUDIO,

        // Library, settings, QC and project housekeeping.
        "ingest" | "media" | "templates" | "presets" | "encoders" | "settings" | "plugins" | "review"
        | "cache" | "capture" | "smart-local" | "social" | "qc" | "archive" | "privacy"
        | "library" | "docscan" | "family-archive" => MEDIA_MANAGEMENT,

        // Domain content generators (a finished video for one use case).
        "shorts" | "promo-film" | "thumbnail" | "montage" | "podcast" | "tutorial"
        | "lyric-video" | "sports" | "meme" | "tour" | "event" | "event-promo" | "news"
        | "education" | "gaming" | "cooking" | "fitness" | "intro-outro" | "timelapse"
        | "music-video" | "interview" | "travel-vlog" | "audiobook" | "live-stream"
        | "presentation" | "kids-story" | "ad-product" | "product-spin" | "documentary"
        | "music-practice" | "language" | "shop-live" | "sermon" | "security-cam"
        | "karaoke-party" | "code-tutorial" | "finance" | "health" => CONTENT_GENERATOR,

        // Remaining rust-form editing pipelines, plus prefix rules for
        // future tools of the same shape.
        "transcript-edit" | "talking-head" | "take-one" | "herk-edit" | "uncut-edit"
        | "declarative-edit" | "yap-studio" | "vedit-edit" | "ripclips" | "explainroo"
        | "makemyclip" | "rank-clips" | "chatcut" | "hypit-clone" | "baocut" | "storyline"
        | "pireel" | "oxframe" | "picasso-suite" => EDITING_PIPELINE,
        _ if short_name.ends_with("-edit") || short_name.ends_with("-cut") => EDITING_PIPELINE,
        _ if short_name.contains("anim") || short_name.contains("motion") => ANIMATION_MOTION,
        _ if short_name.contains("caption") || short_name.contains("subtitle") => {
            SPEECH_CAPTIONS
        }
        _ => OTHER,
    }
}

/// First hyphen segment of a bare tool name (`transcribe-fast` ->
/// `transcribe`; `probe` -> `probe`).
pub fn tool_prefix(short_name: &str) -> &str {
    short_name.split('-').next().unwrap_or(short_name)
}

fn entries_from(list: &Value) -> Vec<ToolEntry> {
    // tools_list() is a bare array; tolerate the {"tools": [...]}
    // wire wrapping too, so a future upstream shape change degrades
    // to still-working instead of an empty catalogue.
    let arr = list
        .as_array()
        .or_else(|| list.get("tools").and_then(Value::as_array));
    let Some(arr) = arr else { return Vec::new() };
    arr.iter()
        .filter_map(|t| {
            let name = t.get("name")?.as_str()?.to_string();
            let short_name = name
                .strip_prefix("ali-studio/")
                .unwrap_or(&name)
                .to_string();
            let schema = t.get("inputSchema");
            let required = schema
                .and_then(|s| s.get("required"))
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let mut properties: Vec<String> = schema
                .and_then(|s| s.get("properties"))
                .and_then(Value::as_object)
                .map(|o| o.keys().cloned().collect())
                .unwrap_or_default();
            properties.sort();
            Some(ToolEntry {
                family: categorize(&short_name),
                prefix: tool_prefix(&short_name).to_string(),
                description: t
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                name,
                short_name,
                required,
                properties,
            })
        })
        .collect()
}

/// All catalogue entries, read natively from Ali Studio core.
pub fn tool_entries() -> Vec<ToolEntry> {
    entries_from(&ali_studio::mcp::tools_list())
}

/// Tool count per family (only families present in the catalogue).
pub fn family_counts() -> BTreeMap<&'static str, usize> {
    let mut counts = BTreeMap::new();
    for e in tool_entries() {
        *counts.entry(e.family).or_insert(0) += 1;
    }
    counts
}

/// Tool count per name prefix (first hyphen segment).
pub fn prefix_counts() -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for e in tool_entries() {
        *counts.entry(e.prefix).or_insert(0) += 1;
    }
    counts
}

/// Entries in one family, in catalogue order.
pub fn tools_in_family(family: &str) -> Vec<ToolEntry> {
    tool_entries()
        .into_iter()
        .filter(|e| e.family == family)
        .collect()
}

/// One entry by bare (`caption`) or wire (`ali-studio/caption`) name.
pub fn tool_detail(name: &str) -> Option<ToolEntry> {
    let short = name.strip_prefix("ali-studio/").unwrap_or(name);
    tool_entries().into_iter().find(|e| e.short_name == short)
}

/// Keyword search over name, family and description. Every
/// whitespace-separated token must match (AND); matching is
/// case-insensitive substring. Ranked: exact name, then name prefix,
/// then name substring, then description-only; catalogue order breaks
/// ties. An empty query returns the whole catalogue.
pub fn search_tools(query: &str) -> Vec<ToolEntry> {
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(|t| t.to_lowercase())
        .collect();
    let mut hits: Vec<(u8, usize, ToolEntry)> = Vec::new();
    for (idx, e) in tool_entries().into_iter().enumerate() {
        if tokens.is_empty() {
            hits.push((3, idx, e));
            continue;
        }
        let name = e.short_name.to_lowercase();
        let haystack = format!("{} {} {}", name, e.family, e.description.to_lowercase());
        if !tokens.iter().all(|t| haystack.contains(t.as_str())) {
            continue;
        }
        let rank = if tokens.iter().any(|t| *t == name) {
            0
        } else if tokens.iter().any(|t| name.starts_with(t.as_str())) {
            1
        } else if tokens.iter().any(|t| name.contains(t.as_str())) {
            2
        } else {
            3
        };
        hits.push((rank, idx, e));
    }
    hits.sort_by_key(|(rank, idx, _)| (*rank, *idx));
    hits.into_iter().map(|(_, _, e)| e).collect()
}

fn entry_json(e: &ToolEntry) -> Value {
    json!({
        "name": e.name,
        "short_name": e.short_name,
        "family": e.family,
        "prefix": e.prefix,
        "description": e.description,
        "required": e.required,
        "properties": e.properties,
        // Honest per-tool state, read from ali-studio core itself:
        // catalogued natively and dispatchable by name in-process.
        "dispatchable_by_name": ali_studio::mcp::is_dispatchable_tool(&e.name),
    })
}

/// Whole-catalogue summary as JSON for the unified tool registry.
pub fn catalog_summary() -> Value {
    let entries = tool_entries();
    json!({
        "section": "media",
        "engine": "ali-studio core (native Rust crate, in-process)",
        "product": ali_studio::PRODUCT_NAME,
        "version": ali_studio::VERSION,
        "mcp_protocol": ali_studio::mcp::PROTOCOL_VERSION,
        "tool_count": entries.len(),
        "families": family_counts(),
        "tools": entries.iter().map(entry_json).collect::<Vec<_>>(),
        "dispatch": dispatch_status(),
        "native_tools": crate::NATIVE_TOOLS,
        "native_note": "caption/loudness/scene-detect/silence-trim implemented natively in unified-media (Rust + system ffmpeg, no Python); ingest is a native extra tool orchestrating user-installed yt-dlp; the 179 count above is Ali Studio's catalogue (ingest is not in it)", 
    })
}

/// What is natively callable, stated plainly. Counts are read from
/// ali-studio core (`is_dispatchable_tool` over `TOOL_NAMES`), not
/// assumed.
pub fn dispatch_status() -> Value {
    json!({
        "catalogue_native": true,
        "doctor_native": true,
        "per_tool_dispatch_by_name": true,
        "dispatchable_count": crate::media_dispatchable_count(),
        "tool_count": ali_studio::mcp::TOOL_NAMES.len(),
        "dispatch_api": "ali_studio::mcp::dispatch_tool_blocking (sync) / dispatch_tool (async), consumed as unified_media::dispatch_media_tool",
        "public_but_not_wrapped": "ali_studio::mcp::run_stdio_server is pub but is a blocking stdio JSON-RPC server loop, not an embeddable call; dispatch_tool reaches the same arms without it",
        "runtime_refusals": "dispatchable means routed natively in-process; individual tools may still refuse at runtime (missing ffmpeg/external tool, invalid input, unsupported option) with a structured {kind, message} error",
    })
}

// ---------------------------------------------------------------------------
// Genuinely callable native functions (synchronous, in-process).
// ---------------------------------------------------------------------------

/// Product/version/protocol identity from Ali Studio core constants.
pub fn native_product() -> Value {
    json!({
        "product": ali_studio::PRODUCT_NAME,
        "version": ali_studio::VERSION,
        "mcp_protocol": ali_studio::mcp::PROTOCOL_VERSION,
        "tool_count": ali_studio::mcp::TOOL_NAMES.len(),
    })
}

/// Structured doctor report: every check with status/detail/fix, plus
/// the `ffmpeg_ok` flag that drives Ali Studio's CLI exit code.
/// Live probes shell out to ffmpeg/ffprobe (that is the doctor's job)
/// and write/remove one temp probe file.
pub fn native_doctor() -> Value {
    let (checks, ffmpeg_ok) = ali_studio::doctor::doctor_report();
    json!({
        "ffmpeg_ok": ffmpeg_ok,
        "checks": checks.iter().map(|c| json!({
            "name": c.name,
            "status": c.status.label(),
            "detail": c.detail,
            "fix": c.fix,
        })).collect::<Vec<_>>(),
    })
}

/// ffmpeg filters Ali Studio requires, with what breaks without each.
pub fn native_required_filters() -> Vec<(&'static str, &'static str)> {
    ali_studio::doctor::REQUIRED_FILTERS.to_vec()
}

/// Locate a program on this process's PATH (native `find_on_path`).
pub fn native_find_on_path(prog: &str) -> Option<std::path::PathBuf> {
    let path_var = std::env::var("PATH").unwrap_or_default();
    ali_studio::doctor::find_on_path(prog, &path_var)
}

/// Parse a time (`"1.5"`, `"mm:ss"`, `"hh:mm:ss"`) to seconds, using
/// Ali Studio's own parser so unified input matches its tools.
pub fn native_parse_time(text: &str) -> Option<f64> {
    ali_studio::mcp::parse_time_str(text)
}

/// Validate mixer settings and build the ffmpeg gain/pan filter
/// (`None` at unity/centre). Errors carry Ali Studio's MCP error kind.
pub fn native_mixer_filter(volume_db: f64, pan: f64) -> Result<Option<String>, Value> {
    ali_studio::validate_mixer(volume_db, pan, "mixer").map_err(|e| {
        json!({ "kind": ali_studio::mcp::error_kind(&e), "message": e.to_string() })
    })?;
    Ok(ali_studio::mixer_filter(volume_db, pan))
}

/// Frame-quantised time conversion via Ali Studio's `RationalTime`:
/// seconds at `fps`, optionally rescaled to `rescale_fps`.
pub fn native_rational_time(
    seconds: f64,
    fps: i32,
    rescale_fps: Option<i32>,
) -> Result<Value, String> {
    let t = ali_studio::RationalTime::from_seconds(seconds, fps).map_err(|e| e.to_string())?;
    let t = match rescale_fps {
        Some(rate) => t.rescale(rate).map_err(|e| e.to_string())?,
        None => t,
    };
    Ok(json!({ "value": t.value, "rate": t.rate, "seconds": t.seconds() }))
}

/// Hardware-encoder candidates and the configured preference. Pure
/// reads only — the probe-verified `choose_encoder` (which runs tiny
/// test encodes) is intentionally not wrapped as a cheap call.
pub fn native_encoder_info() -> Value {
    json!({
        "candidates": ali_studio::hwaccel::HW_CANDIDATES
            .iter()
            .map(|(name, what)| json!({ "name": name, "what": what }))
            .collect::<Vec<_>>(),
        "preference": ali_studio::hwaccel::preference(),
        "note": "listing is not proof a GPU encoder works; ali-studio probe-verifies with a tiny encode in doctor/encoders",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalogue_matches_upstream_tool_names() {
        let entries = tool_entries();
        assert_eq!(entries.len(), 179);
        assert_eq!(entries.len(), ali_studio::mcp::TOOL_NAMES.len());
        let upstream: std::collections::HashSet<&str> =
            ali_studio::mcp::TOOL_NAMES.iter().copied().collect();
        for entry in &entries {
            assert!(upstream.contains(entry.short_name.as_str()), "unknown tool {}", entry.short_name);
            assert_eq!(entry.name, format!("ali-studio/{}", entry.short_name));
            assert!(!entry.description.is_empty(), "{} has no description", entry.name);
        }
        let mut names: Vec<&str> = entries.iter().map(|e| e.short_name.as_str()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), 179, "tool names must be unique");
    }

    #[test]
    fn every_tool_is_categorised() {
        let counts = family_counts();
        assert_eq!(counts.values().sum::<usize>(), 179);
        assert_eq!(
            counts.get(family::OTHER).copied().unwrap_or(0),
            0,
            "uncategorised tools: {:?}",
            tools_in_family(family::OTHER)
                .iter()
                .map(|e| e.short_name.as_str())
                .collect::<Vec<_>>()
        );
        // The original engine tools are core; adapters are interop.
        assert_eq!(categorize("probe"), family::CORE_ENGINE);
        assert_eq!(categorize("caption"), family::SPEECH_CAPTIONS);
        assert_eq!(categorize("shotcut"), family::EDITOR_INTEROP);
        assert_eq!(categorize("podcast"), family::CONTENT_GENERATOR);
        // Prefix rules classify plausible future tools, not `other`.
        assert_eq!(categorize("transcribe-whisper"), family::SPEECH_CAPTIONS);
        assert_eq!(categorize("smart-edit"), family::EDITING_PIPELINE);
        assert_eq!(categorize("totally-unknown-thing"), family::OTHER);
        assert_eq!(prefix_counts().values().sum::<usize>(), 179);
        assert_eq!(tool_prefix("transcribe-fast"), "transcribe");
        assert_eq!(tool_prefix("probe"), "probe");
    }

    #[test]
    fn search_ranks_and_filters() {
        let hits = search_tools("caption");
        assert_eq!(hits.first().map(|e| e.short_name.as_str()), Some("caption"));
        assert!(hits.iter().all(|e| {
            e.short_name.contains("caption")
                || e.description.to_lowercase().contains("caption")
                || e.family.contains("caption")
        }));
        // Multi-token AND across name + description.
        let hits = search_tools("green screen");
        assert!(hits.iter().any(|e| e.short_name == "green-screen"));
        assert_eq!(search_tools("").len(), 179);
        assert!(search_tools("zzz-no-such-tool-zzz").is_empty());
        // Family search works through the family label.
        assert!(!search_tools("editor-interop").is_empty());
    }

    #[test]
    fn detail_accepts_bare_and_wire_names() {
        let bare = tool_detail("caption").expect("caption exists");
        let wire = tool_detail("ali-studio/caption").expect("wire name works");
        assert_eq!(bare, wire);
        assert!(bare.required.iter().any(|r| r == "input"));
        assert!(tool_detail("no-such-tool").is_none());
    }

    #[test]
    fn summary_is_honest_about_dispatch() {
        let s = catalog_summary();
        assert_eq!(s["tool_count"], 179);
        assert_eq!(s["dispatch"]["per_tool_dispatch_by_name"], true);
        assert_eq!(s["dispatch"]["dispatchable_count"], 179);
        assert_eq!(s["dispatch"]["catalogue_native"], true);
        // Every catalogue entry reports itself dispatchable by name.
        let tools = s["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 179);
        assert!(tools
            .iter()
            .all(|t| t["dispatchable_by_name"] == true));
        assert_eq!(native_product()["tool_count"], 179);
    }

    #[test]
    fn native_calls_are_real() {
        assert_eq!(native_parse_time("1:30"), Some(90.0));
        assert_eq!(native_parse_time("2.5"), Some(2.5));
        assert_eq!(native_parse_time("nonsense"), None);

        assert_eq!(native_mixer_filter(0.0, 0.0), Ok(None));
        assert!(native_mixer_filter(-6.0, 0.5).unwrap().is_some());
        let err = native_mixer_filter(99.0, 0.0).unwrap_err();
        assert_eq!(err["kind"], "input");

        let t = native_rational_time(1.5, 30, Some(60)).unwrap();
        assert_eq!(t["value"], 90);
        assert_eq!(t["rate"], 60);
        assert!(native_rational_time(-1.0, 30, None).is_err());

        assert!(native_required_filters()
            .iter()
            .any(|(name, _)| *name == "drawtext"));
        assert!(!native_encoder_info()["candidates"]
            .as_array()
            .unwrap()
            .is_empty());
    }

    #[test]
    fn doctor_report_is_structured() {
        // Do not assert ffmpeg presence — only that the native report
        // is real and structured on any machine.
        let d = native_doctor();
        let checks = d["checks"].as_array().expect("checks array");
        assert!(checks.len() > 3);
        assert!(checks.iter().all(|c| {
            matches!(c["status"].as_str(), Some("OK" | "WARN" | "FAIL"))
                && !c["name"].as_str().unwrap_or_default().is_empty()
        }));
        assert!(d["ffmpeg_ok"].is_boolean());
    }
}
