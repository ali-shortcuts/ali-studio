//! Media section (Ali Studio role) — native: Ali Studio's own Rust core
//! is linked in-process as a path-dependency crate, not shelled out to.
//! Its MCP tool catalogue, doctor, and per-tool dispatch are exposed
//! through the unified tool registry. Dispatch goes through the public
//! embeddable API in the ali-studio crate
//! (`ali_studio::mcp::dispatch_tool_blocking`), which routes every one
//! of the 179 catalogue names to the same dispatch arm the Ali Studio
//! MCP stdio server uses — no stdio hijack, no re-implementation.
//!
//! Wave 7: `caption`, `loudness`, `scene-detect` and
//! `silence-trim` — formerly dependent on external Python
//! scripts/venvs — are implemented natively in this crate
//! ([`caption`], [`native`]) over the system ffmpeg, and `ingest`
//! ([`ingest`]) orchestrates a user-installed yt-dlp. Those five
//! names are intercepted in [`dispatch_media_tool`] before the
//! Ali Studio arms; every other name (including the
//! licence-gated `remotion-render`) routes as before.
//!
//! Honesty boundary: dispatchable means *routed natively in-process*.
//! An individual tool can still refuse at runtime (missing ffmpeg or
//! external tool, invalid input, unsupported option); that structured
//! refusal is returned as-is, never disguised as success.
pub mod agent_video;
pub mod caption;
pub mod catalog;
pub mod ingest;
pub mod native;
pub mod native_ops;
pub mod options;
pub mod qc;
pub mod recipes;
pub mod studio_api;
pub mod studio_assets;
pub mod studio_gallery;
pub mod studio_native;
pub mod studio_poster;
pub mod studio_project;
pub mod studio_qc;
pub mod studio_recipes;
pub mod studio_queue;
pub mod studio_render;
pub mod studio_request;
pub mod studio_subtitle;
pub mod studio_tts;
pub mod subtitle_pipeline;
pub mod traceability;
pub mod wave18;
pub mod wave18_specs;
pub mod wave16;
pub mod wave19;
pub mod wave20;

use serde_json::{json, Value};

/// Names of Ali Studio's MCP tools, read natively from its own catalogue.
pub fn media_tool_names() -> Vec<String> {
    let list = ali_studio::mcp::tools_list();
    let arr = list.as_array().cloned()
        .or_else(|| list["tools"].as_array().cloned())
        .unwrap_or_default();
    arr.iter().filter_map(|t| t["name"].as_str().map(|s| s.to_string())).collect()
}

pub fn media_tools_catalogue() -> Value {
    let list = ali_studio::mcp::tools_list();
    if list.is_array() {
        json!({"tools": list})
    } else {
        list
    }
}

/// How many catalogue tools are routed by the native dispatch API.
/// Read from Ali Studio core itself, not assumed: every name in
/// `TOOL_NAMES` is checked against `is_dispatchable_tool`.
pub fn media_dispatchable_count() -> usize {
    ali_studio::mcp::TOOL_NAMES
        .iter()
        .filter(|name| ali_studio::mcp::is_dispatchable_tool(name))
        .count()
}

/// Dispatch one Ali Studio media tool by name, natively in-process.
/// `name` may be bare (`"probe"`) or wire form (`"ali-studio/probe"`);
/// `args` is the tool's arguments object exactly as in an MCP
/// `tools/call` (flat fields, or `spec` / `spec_file` for rust-form
/// tools). On failure returns the structured error as JSON:
/// `{"error": {"kind": ..., "message": ...}, "tool": ...}` with the
/// same `kind` vocabulary as Ali Studio's MCP server.
/// Tools implemented natively in this crate (wave 7): the four that
/// used to depend on external Python scripts/venvs, plus `ingest`.
/// They take precedence over the Ali Studio dispatch arms of the
/// same name, so no Python script/venv is consulted for them.
/// `remotion-render` is NOT in this list: it stays licence-gated
/// in Ali Studio core.
pub const NATIVE_TOOLS: &[&str] = &[
    "caption",
    "loudness",
    "scene-detect",
    "silence-trim",
    "ingest",
    "subtitle-pipeline",
];

pub fn dispatch_media_tool(name: &str, args: &Value) -> Result<Value, Value> {
    let bare = name.strip_prefix("ali-studio/").unwrap_or(name);
    // Wave 20: the remaining 2/179 execute through the engines
    // bridge (detect/validate/plan/supervised run/verified SRT)
    // for flat args; spec/spec_file shapes keep the ali-studio arm.
    if matches!(bare, "transcribe-cpp" | "transcribe-fast")
        && args.get("spec").is_none()
        && args.get("spec_file").is_none()
    {
        return wave20::dispatch_wave20(bare, args).map_err(|e| {
            json!({"tool": name, "error": e["error"].clone()})
        });
    }
    let native_result = match bare {
        "caption" => Some(caption::caption(args)),
        "loudness" => Some(native::loudness(args)),
        "scene-detect" => Some(native::scene_detect(args)),
        "silence-trim" => Some(native::silence_trim(args)),
        "ingest" => Some(ingest::ingest(args)),
        "subtitle-pipeline" => Some(subtitle_pipeline::subtitle_pipeline(args)),
        _ => None,
    };
    if let Some(result) = native_result {
        return result.map_err(|e| {
            json!({
                "tool": name,
                "error": {
                    "kind": e["kind"].clone(),
                    "message": e["message"].clone(),
                },
            })
        });
    }
    ali_studio::mcp::dispatch_tool_blocking(name, args).map_err(|e| {
        json!({
            "tool": name,
            "error": {
                "kind": ali_studio::mcp::error_kind(&e),
                "message": e.to_string(),
            },
        })
    })
}

/// Native doctor lines from Ali Studio core (ffmpeg etc. checks).
pub fn media_doctor() -> Value {
    json!({
        "section": "media",
        "engine": "ali-studio core (native Rust crate, in-process)",
        "tool_count": media_tool_names().len(),
        "dispatchable_count": media_dispatchable_count(),
        "doctor": ali_studio::doctor::doctor_lines(),
        "native_tools": NATIVE_TOOLS,
        "native_note": "caption/loudness/scene-detect/silence-trim are native Rust over the system ffmpeg (no Python scripts/venvs); ingest orchestrates a user-installed yt-dlp only and refuses clearly when absent; subtitle-pipeline does cue reflow/CPS, gateway-or-Argos translation and atempo/duck/loudnorm dubbing (fa/ps first, no non-commercial defaults, missing tools refused clearly); remotion-render stays licence-gated",
        "wave19": wave19::wave19_doctor(),
        "wave20": wave20::wave20_doctor(),
        "agent_video": agent_video::agent_video_doctor(),
        "options": options::options_summary(),
        "studio": {
            "templates": studio_gallery::gallery().len(),
            "caption_styles": studio_subtitle::all_caption_styles().len(),
            "presets": studio_render::all_presets().len(),
            "tts": studio_tts::tts_status(),
            "native_ops": "scene timing, weighted subtitle cues + quality grade, karaoke timing, speech fit, tone, synthesized music beds, smoothed sidechain ducking, audio pad/trim/fade/normalize/mix, SHA-256 dedup, gradient previews/posters, thumbnail frame scoring, caption-band analysis, render preflight (studio_native/studio_poster)",
            "music_beds": crate::studio_native::MusicBed::all().iter().map(|b| b.id()).collect::<Vec<_>>(),
            "poster_variants": crate::studio_poster::all_poster_variants().len(),
            "request_planner": "natural request -> template/preset/captions/music/project plan with reasons (deterministic native rules, not a language model; studio_request)",
            "recipes": studio_recipes::all_recipes().len(),
            "qc_checks": studio_qc::qc_check_ids().len(),
            "recipes_qc_note": "depth recipes compose template/preset/captions/music/poster/QC profile with native-vs-engine step labels (studio_recipes); QC gates measure container/captions/audio/frame/project with unproven never passing (studio_qc); Blender not used (absent, unproven)",
            "engine_ops": "ffmpeg video encode/concat/title text/caption burn-in/soft mux/poster frame extraction/user-music decode; local TTS engine for speech synthesis",
            "wave15": {
                "native_ops": native_ops::native_op_count(),
                "engine_ops_labelled": native_ops::engine_op_count(),
                "op_registry": native_ops::OP_REGISTRY,
                "qc_checks": qc::qc_check_count(),
                "recipes": recipes::all_recipes().iter().map(|r| &r.id).collect::<Vec<_>>(),
                "note": "native_ops converts feasible ffmpeg/ffprobe calls to pure Rust (WAV ops, RGB image ops, wav/png/ppm/mp4-box probe, SRT retime); codec encode/decode, libass caption rasterisation, speech synthesis and atempo stay labelled engines; qc is native-only; recipes run end to end with QC attached",
            },
            "wave16": {
                "templates": studio_render::all_templates().len(),
                "presets": studio_render::all_presets().len(),
                "caption_styles": studio_subtitle::all_caption_styles().len(),
                "native_ops_total": native_ops::native_op_count(),
                "engine_ops_labelled": native_ops::engine_op_count(),
                "qc_checks_total": qc::qc_check_count() + wave16::qc16_check_count(),
                "qc16_checks": wave16::qc16_check_count(),
                "recipes": recipes::all_recipes().iter().map(|r| &r.id).collect::<Vec<_>>(),
                "note": "wave16 adds native biquad EQ/de-ess/stereo width/true-peak approx/loudness range/waveform peaks/band energies/pitch/onsets/fade curves, image saturation/hue/vignette/histeq/Sobel/palette/smart-crop/border/tint, VTT+ASS caption parse/lint/audience profiles/drift fit/cue split, gif/bmp/jpeg/webp/flac/mp3/ogg header probe, 6 templates, 3 presets, 3 caption styles, 24 QC checks and 6 recipes (4 native + 2 render); true-peak and loudness figures are labelled approximations/estimates, codec encode/decode, libass rasterisation and speech stay labelled engines",
            },
        },
        "traceability": traceability::traceability_summary(),
        "wave18": wave18::wave18_summary(),
        "yt_dlp_present": native::find_on_path("yt-dlp").is_some(),
        "ffmpeg_present": native::find_on_path("ffmpeg").is_some(),
        "dispatch_note": "catalogue, doctor and per-tool dispatch are native in-process via ali_studio::mcp::dispatch_tool_blocking; individual tools may still refuse at runtime (missing ffmpeg/external tool, invalid input, unsupported option)"
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalogue_is_real() {
        let names = media_tool_names();
        assert!(names.len() > 50, "expected Ali Studio tool catalogue, got {}", names.len());
    }

    #[test]
    fn every_catalogue_tool_is_dispatchable() {
        assert_eq!(media_tool_names().len(), 179);
        assert_eq!(media_dispatchable_count(), 179);
        for name in media_tool_names() {
            assert!(ali_studio::mcp::is_dispatchable_tool(&name), "{name}");
        }
    }

    #[test]
    fn dispatch_runs_real_tools_natively() {
        // Several real tools through the unified media crate, using
        // caller-supplied temp paths so nothing touches real user
        // settings/plugins and no ffmpeg is needed for these arms.
        let dir = std::env::temp_dir().join(format!(
            "unified-media-dispatch-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let dir_s = dir.to_string_lossy().into_owned();

        let r = dispatch_media_tool(
            "ali-studio/templates",
            &json!({ "action": "list", "dir": dir_s }),
        )
        .expect("templates dispatch");
        assert_eq!(r["tool"], "ali-studio/templates");
        assert_eq!(r["status"], "ok");

        let settings_path = dir.join("settings.json").to_string_lossy().into_owned();
        let r = dispatch_media_tool(
            "settings",
            &json!({ "action": "path", "settings_path": settings_path }),
        )
        .expect("settings dispatch");
        assert_eq!(r["result"]["path"], settings_path);

        let presets_path = dir.join("presets.json").to_string_lossy().into_owned();
        let r = dispatch_media_tool(
            "ali-studio/presets",
            &json!({ "action": "list", "presets_path": presets_path }),
        )
        .expect("presets dispatch");
        assert_eq!(r["tool"], "ali-studio/presets");
        assert_eq!(r["status"], "ok");

        let r = dispatch_media_tool(
            "ali-studio/plugins",
            &json!({ "action": "list", "plugins_dir": dir_s }),
        )
        .expect("plugins dispatch");
        assert_eq!(r["tool"], "ali-studio/plugins");
        assert_eq!(r["status"], "ok");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dispatch_unknown_tool_is_structured_error() {
        let err = dispatch_media_tool("ali-studio/nope", &json!({})).unwrap_err();
        assert_eq!(err["error"]["kind"], "unsupported");
        assert!(err["error"]["message"]
            .as_str()
            .unwrap()
            .contains("unknown tool"));
    }

    #[test]
    fn native_tools_dispatch_without_python() {
        // The four formerly Python-gated tools + ingest route to the
        // native implementations: missing input is a structured
        // `input` error from our code, never `missing_tool` for a
        // Python script/venv.
        for tool in NATIVE_TOOLS {
            let err = dispatch_media_tool(&format!("ali-studio/{tool}"), &json!({}))
                .unwrap_err();
            assert_eq!(err["error"]["kind"], "input", "{tool}: {err}");
        }
        // Ingest with an explicitly absent yt-dlp refuses clearly.
        let err = dispatch_media_tool(
            "ingest",
            &json!({"url": "https://example.com/v", "yt_dlp_path": "/nonexistent/yt-dlp"}),
        )
        .unwrap_err();
        assert_eq!(err["error"]["kind"], "missing_tool");
        assert!(media_doctor()["native_tools"].as_array().unwrap().len() == 6);
    }

    #[test]
    fn dispatch_invalid_input_is_structured_error() {
        // probe with no input must refuse as `input`, proving the call
        // reached the real probe arm's argument validation.
        let err = dispatch_media_tool("ali-studio/probe", &json!({})).unwrap_err();
        assert_eq!(err["error"]["kind"], "input");
    }
}
