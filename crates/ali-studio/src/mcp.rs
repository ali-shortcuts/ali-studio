//! Minimal MCP server for Ali Studio (Agent N, 2026-12-02).
//!
//! JSON-RPC 2.0 over stdio, MCP protocol `2024-11-05` (the version the
//! draft schemas in `work/skills-port/mcp-tools.json` were written
//! against). No new crates: `serde_json` only, which is already a
//! dependency. The server is a thin dispatch layer — every tool call
//! invokes the existing `VideoEngine` methods already in this crate
//! (FFmpeg subprocess driver, scene/silence drivers, ffmpeg-skill
//! tool drivers). No ffmpeg logic is re-implemented here.
//!
//! Tools exposed (179): the original 10 from the draft schemas
//! (probe, cut, concat, caption, overlay, loudness, export,
//! scene-detect, silence-trim, verify) plus the 32 rust_form
//! pipelines merged by Agents R–W (shorts, transcript-edit,
//! talking-head, take-one, herk-edit, motion-skills, promo-film,
//! resolve-adapter, uncut-edit, declarative-edit, motion-plan,
//! yap-studio, transcribe-cpp, vawe-render, frame-motion,
//! remotion-render, thumbnail, explainer-canvas, vedit-edit,
//! ripclips, explainroo, makemyclip, rank-clips, html-anim,
//! transcribe-fast, montage, openmotion, chatcut, motlab,
//! hypit-clone, baocut, kinetograph) plus the 6 merged by Agent X
//! (storyline, pireel, gsap-timeline, opentake, lossless-cut,
//! oxframe) plus the 3 merged by Agent Z (concat-project,
//! picasso-suite, autosubs) plus the 5 merged by Agent AA
//! (lottie-author, stickman, musetalk, eyes-index, whisperx) plus
//! the engine tools added by Agent Y (render, export-otio) plus the
//! 6 merged by Agent AB (hyperframes, shotcut, kdenlive, motion,
//! lottie-render, threejs) plus the 7 merged by Agent AC (olive,
//! natron, blender-vse, obs, openshot, flowblade, pitivi) plus the
//! 5 merged by Agent AD (manim, animejs, rive, kokoro-tts,
//! diffusion-editor) — all under the `ali-studio/<name>` name, with
//! the bare name also accepted. OpenVideoGen has NO MCP tool:
//! generation is out of scope and must not be reachable from the
//! MCP server (CLI only, queue shape).
//!
//! Rust-form tools take their request as arguments: the request
//! fields flat, or one `spec` object, or `spec_file` (a path to a
//! JSON file holding the request). `spec_file` wins when given.
//! Each dispatches to the existing `VideoEngine` method — no ffmpeg
//! logic is re-implemented here, and no original tool's code is
//! ported: these are Rust-form re-expressions of workflow shapes.

//! Honesty rules, same as the CLI:
//! * caption `transcribe: true` is refused `unsupported` by the
//!   caption driver — no Whisper/Parakeet engine, no model weights,
//!   dialogue is never invented.
//! * overlay image/video PiP and chromakey are not implemented —
//!   refused `unsupported` (do not silently ignore them).
//! * export presets other than reels/shorts/tiktok are refused
//!   `unsupported` by the export driver.
//! * failures are returned as MCP `isError: true` content carrying
//!   the structured `{kind, message}` error (kinds from
//!   mcp-tools.json), never as invented output.
//!
//! Wire format: one JSON-RPC message per line on stdin/stdout.
//! Notifications (no `id`) get no response. `initialize` must be
//! the first request; anything before it (other than `ping`) gets
//! error -32002. Unknown methods get -32601, malformed JSON -32700.

use crate::tools::{
    caption::CaptionRequest, export::ExportRequest, loudness::LoudnessRequest,
    overlay::OverlayRequest,
};
use crate::{
    ffmpeg_skill_dir, CutRequest, FfmpegEngine, MediaInput, Project, VideoEngine, VideoError,
    VERSION,
};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// MCP protocol version this server speaks.
pub const PROTOCOL_VERSION: &str = "2024-11-05";

/// The 179 tool names (short form; the wire name is `ali-studio/<name>`).
/// The first 10 are the original engine tools; the rest are the
/// rust_form pipelines merged by Agents R–W, Agent X, Agent Z,
/// Agent AA, Agent AB, Agent AC and Agent AD, plus the engine tools
/// added by Agent Y (render, export-otio). OpenVideoGen is
/// deliberately absent: generation must not be reachable from MCP.
pub const TOOL_NAMES: [&str; 179] = [
    "probe",
    "cut",
    "concat",
    "caption",
    "overlay",
    "loudness",
    "export",
    "scene-detect",
    "silence-trim",
    "verify",
    "shorts",
    "transcript-edit",
    "talking-head",
    "take-one",
    "herk-edit",
    "motion-skills",
    "promo-film",
    "resolve-adapter",
    "uncut-edit",
    "declarative-edit",
    "motion-plan",
    "yap-studio",
    "transcribe-cpp",
    "vawe-render",
    "frame-motion",
    "remotion-render",
    "thumbnail",
    "explainer-canvas",
    "vedit-edit",
    "ripclips",
    "explainroo",
    "makemyclip",
    "rank-clips",
    "html-anim",
    "transcribe-fast",
    "montage",
    "openmotion",
    "chatcut",
    "motlab",
    "hypit-clone",
    "baocut",
    "kinetograph",
    "storyline",
    "pireel",
    "gsap-timeline",
    "opentake",
    "lossless-cut",
    "oxframe",
    "concat-project",
    "picasso-suite",
    "autosubs",
    "lottie-author",
    "stickman",
    "musetalk",
    "eyes-index",
    "whisperx",
    "hyperframes",
    "shotcut",
    "kdenlive",
    "olive",
    "natron",
    "blender-vse",
    "obs",
    "openshot",
    "flowblade",
    "pitivi",
    "motion",
    "lottie-render",
    "threejs",
    "manim",
    "animejs",
    "rive",
    "kokoro-tts",
    "diffusion-editor",
    "opencut",
    "render",
    "export-otio",
    "vsdc",
    "davinci-resolve",
    "avid",
    "grease-pencil",
    "krita-animation",
    "opentoonz",
    "synfig",
    "pencil2d",
    "tupitube",
    "wick",
    "enve",
    "glaxnimate",
    "tahoma2d",
    "aseprite",
    "piskel",
    "libresprite",
    "pipeline",
    "decorate",
    "batch",
    "media",
    "color-audio",
    "templates",
    "presets",
    "encoders",
    "settings",
    "plugins",
    "review",
    "cache",
    "interchange",
    "capture",
    "smart-local",
    "vector-motion",
    "scene-3d",
    "vfx",
    "audio-synth",
    "photo",
    "social",
    "qc",
    "archive",
    "draw-anim",
    "node-graph",
    "script",
    "grade",
    "restore",
    "video360",
    "tracker",
    "object-remove",
    "green-screen",
    "hdr",
    "retime",
    "scale",
    "podcast",
    "tutorial",
    "dataviz",
    "map-route",
    "lyric-video",
    "sports",
    "whiteboard",
    "meme",
    "tour",
    "event",
    "news",
    "education",
    "gaming",
    "cooking",
    "fitness",
    "subtitle-edit",
    "color-match",
    "export-farm",
    "privacy",
    "visualizer",
    "intro-outro",
    "stopmotion",
    "timelapse",
    "docscan",
    "music-video",
    "interview",
    "travel-vlog",
    "anim-studio",
    "comic",
    "audiobook",
    "live-stream",
    "repair",
    "library",
    "presentation",
    "kids-story",
    "ad-product",
    "documentary",
    "music-practice",
    "language",
    "shop-live",
    "sermon",
    "security-cam",
    "karaoke-party",
    "weather-cards",
    "family-archive",
    "code-tutorial",
    "finance",
    "health",
    "virtual-bg",
    "product-spin",
    "event-promo",
];

fn tool_wire_name(short: &str) -> String {
    format!("ali-studio/{short}")
}

fn short_name(name: &str) -> &str {
    name.strip_prefix("ali-studio/").unwrap_or(name)
}

/// Map a `VideoError` onto the MCP error kind from mcp-tools.json.
pub fn error_kind(e: &VideoError) -> &'static str {
    match e {
        VideoError::MissingTool(_) => "missing_tool",
        VideoError::InputNotFound(_) | VideoError::InvalidInput(_) => "input",
        VideoError::Timeout(_) => "timeout",
        VideoError::CutFailed(_)
        | VideoError::RenderFailed(_)
        | VideoError::ProbeFailed(_)
        | VideoError::VerifyFailed(_) => "ffmpeg_error",
        VideoError::Cancelled => "cancelled",
        VideoError::NotMeasured(_) => "not_measured",
        VideoError::Unsupported(_) => "unsupported",
        VideoError::EngineUnavailable(_) => "missing_tool",
        VideoError::Io(_) => "ffmpeg_error",
    }
}

fn error_content(e: &VideoError) -> Value {
    json!({
        "error": { "kind": error_kind(e), "message": e.to_string() },
    })
}

/// Parse a time value: plain seconds (`"1.5"`, `1.5`) or `mm:ss` /
/// `hh:mm:ss` (also SMPTE `hh:mm:ss:ff` — the frame part is dropped,
/// because the engine works in seconds).
pub fn parse_time(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => parse_time_str(s),
        _ => None,
    }
}

pub fn parse_time_str(s: &str) -> Option<f64> {
    let s = s.trim();
    if let Ok(x) = s.parse::<f64>() {
        return Some(x);
    }
    let parts: Vec<&str> = s.split(':').collect();
    let nums: Option<Vec<f64>> = parts
        .iter()
        .map(|p| p.parse::<f64>().ok())
        .collect();
    let nums = nums?;
    match nums.len() {
        2 => Some(nums[0] * 60.0 + nums[1]),
        3 => Some(nums[0] * 3600.0 + nums[1] * 60.0 + nums[2]),
        4 => Some(nums[0] * 3600.0 + nums[1] * 60.0 + nums[2]), // SMPTE frames dropped
        _ => None,
    }
}

fn arg<'a>(args: &'a Value, key: &str) -> Option<&'a Value> {
    args.get(key)
}

fn arg_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(|v| v.as_str())
}

fn arg_f64(args: &Value, key: &str) -> Option<f64> {
    args.get(key).and_then(parse_time)
}

fn arg_bool(args: &Value, key: &str, default: bool) -> bool {
    args.get(key).and_then(|v| v.as_bool()).unwrap_or(default)
}

fn arg_u64(args: &Value, key: &str, default: u64) -> u64 {
    args.get(key)
        .and_then(|v| v.as_u64())
        .unwrap_or(default)
}

/// Derive an output path next to the input: `<stem><suffix>.<ext>`.
/// Never the input path itself.
fn derive_output(input: &str, suffix: &str) -> PathBuf {
    let p = PathBuf::from(input);
    let stem = p
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "output".to_string());
    let ext = p
        .extension()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "mp4".to_string());
    let parent = p.parent().map(|x| x.to_path_buf()).unwrap_or_default();
    parent.join(format!("{stem}{suffix}.{ext}"))
}

fn required_input(args: &Value) -> Result<String, VideoError> {
    arg_str(args, "input")
        .map(|s| s.to_string())
        .ok_or_else(|| VideoError::InvalidInput("tool call needs \"input\" (string path)".into()))
}

fn timeout_secs(args: &Value, default: u64) -> u64 {
    arg_u64(args, "timeout_seconds", default)
}

/// Load the request JSON for a rust_form tool: `spec_file` (path to a
/// JSON file), `spec` (inline object), or the arguments object
/// itself. `spec_file` wins; the file is read as plain text, never
/// executed. `spec_file` / `spec` keys are ignored by serde when the
/// flat arguments are used as the request.
fn spec_json(args: &Value) -> Result<Value, VideoError> {
    if let Some(path) = arg_str(args, "spec_file") {
        let text = crate::driver_common::read_text_capped(
            std::path::Path::new(path),
            crate::driver_common::CAP_SPEC_JSON,
            "spec file",
        )
        .map_err(|e| VideoError::InvalidInput(e.message()))?;
        return serde_json::from_str(&text).map_err(|e| {
            VideoError::InvalidInput(format!("invalid JSON in spec file {path}: {e}"))
        });
    }
    if let Some(spec) = arg(args, "spec") {
        if spec.is_object() {
            return Ok(spec.clone());
        }
        return Err(VideoError::InvalidInput(
            "\"spec\" must be a JSON object (the tool's request fields)".into(),
        ));
    }
    Ok(args.clone())
}

/// Deserialize a rust_form request from the MCP arguments (see
/// `spec_json`). A missing/invalid field is an `input` error carrying
/// the serde message — the request is never guessed or defaulted
/// silently beyond what the request type itself declares.
fn spec_req<T: DeserializeOwned>(args: &Value) -> Result<T, VideoError> {
    let spec = spec_json(args)?;
    serde_json::from_value(spec)
        .map_err(|e| VideoError::InvalidInput(format!("invalid request: {e}")))
}

/// Wrap a rust_form result as the MCP tool result JSON.
fn rust_form_result<T: serde::Serialize>(tool: &str, r: &T) -> Result<Value, VideoError> {
    let v = serde_json::to_value(r).map_err(|e| {
        VideoError::RenderFailed(format!("cannot serialise {tool} result: {e}"))
    })?;
    Ok(json!({ "tool": tool_wire_name(tool), "status": "ok", "result": v }))
}

/// Load a Project for the render / export-otio tools (Agent Y):
/// `project_file` (path to a project.json) wins, else `spec_file` /
/// `spec` holding the project JSON object itself (same `spec_json`
/// rules as the rust_form tools). A missing/invalid project is an
/// `input` error — the project is never guessed.
fn project_from_args(args: &Value) -> Result<crate::Project, VideoError> {
    if let Some(path) = arg_str(args, "project_file") {
        return crate::Project::load_json(&PathBuf::from(path));
    }
    let spec = spec_json(args)?;
    serde_json::from_value(spec)
        .map_err(|e| VideoError::InvalidInput(format!("invalid project JSON: {e}")))
}

/// Default output path next to a project file: `<stem><suffix>.<ext>`.
/// Never the project file itself.
fn project_output_path(project_file: &str, suffix: &str, ext: &str) -> PathBuf {
    let p = PathBuf::from(project_file);
    let stem = p
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "output".to_string());
    let parent = p.parent().map(|x| x.to_path_buf()).unwrap_or_default();
    parent.join(format!("{stem}{suffix}.{ext}"))
}

/// The tool list returned by `tools/list`. Descriptions are the
/// one-liners from mcp-tools.json; inputSchemas are the same required
/// fields and key options, restated (the full draft is the source).
pub fn tools_list() -> Value {
    // The catalogue literal below is ~2,000 lines / 179 tools; in
    // debug builds its single stack frame exceeds the Windows
    // main-thread stack (~1 MB) and overflowed `media-tools` and
    // doctor on Windows CI. Build it once, on a thread with an
    // explicit large stack, and clone the cached value after.
    static CACHE: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
    CACHE
        .get_or_init(|| {
            std::thread::Builder::new()
                .name("tools-list-build".into())
                .stack_size(64 * 1024 * 1024)
                .spawn(build_tools_list)
                .expect("spawn tools-list builder")
                .join()
                .unwrap_or_else(|e| std::panic::resume_unwind(e))
        })
        .clone()
}

fn build_tools_list() -> Value {
    let tool = |name: &str, description: &str, schema: Value| {
        json!({
            "name": tool_wire_name(name),
            "description": description,
            "inputSchema": schema,
        })
    };
    let str_prop = |desc: &str| json!({ "type": "string", "description": desc });
    let input_prop = |desc: &str| json!({ "type": "string", "description": desc });
    let output_prop = json!({ "type": "string", "description": "Output path. If omitted, derived next to the input with a suffix; never the input path itself." });
    let timeout_prop =
        json!({ "type": "integer", "default": 1800, "minimum": 0, "description": "0 = no timeout." });
    let req = |fields: &[&str]| {
        json!({
            "type": "object",
            "properties": {},
            "required": fields,
        })
    };
    let schema = |props: Value, required: &[&str]| {
        let mut s = req(required);
        s["properties"] = props;
        s
    };
    // Rust-form tools (Agent V): arguments are the request fields
    // (flat), or `spec` (one inline object) / `spec_file` (path to a
    // JSON file holding the request). `spec`/`spec_file` are added to
    // every rust-form schema by this helper.
    let rf = |name: &str, description: &str, props: Value, required: &[&str]| {
        let mut p = match props {
            Value::Object(m) => m,
            _ => serde_json::Map::new(),
        };
        p.insert(
            "spec".into(),
            json!({ "type": "object", "description": "The request as one inline JSON object (alternative to flat fields)." }),
        );
        p.insert(
            "spec_file".into(),
            json!({ "type": "string", "description": "Path to a JSON file holding the request (alternative to flat fields / spec)." }),
        );
        tool(name, description, schema(Value::Object(p), required))
    };
    let arr_prop = |desc: &str| json!({ "type": "array", "description": desc });
    let obj_prop = |desc: &str| json!({ "type": "object", "description": desc });
    let num_prop = |desc: &str| json!({ "type": "number", "description": desc });
    let bool_prop = |desc: &str| json!({ "type": "boolean", "description": desc });
    json!([
        tool("probe", "Inspect a media file and return a compact JSON summary. Plan from real numbers, never assumptions.",
            schema(json!({
                "inputs": { "type": "array", "items": { "type": "string" }, "minItems": 1, "description": "Media file(s) to inspect." },
                "input": input_prop("Media file to inspect (alias for inputs[0])."),
                "timeout_seconds": timeout_prop.clone(),
            }), &["inputs"])),
        tool("cut", "Cut a clip or several segments out of a video. Lossless stream copy is preferred unless accurate=true; cuts snap to keyframes in copy mode.",
            schema(json!({
                "input": input_prop("Media file to cut."),
                "start": str_prop("Start time (seconds, mm:ss or hh:mm:ss)."),
                "end": str_prop("End time."),
                "accurate": { "type": "boolean", "default": false, "description": "Re-encode for frame-exact cuts. Default false = lossless keyframe snap." },
                "output": output_prop.clone(),
                "overwrite": { "type": "boolean", "default": false },
                "timeout_seconds": timeout_prop.clone(),
            }), &["input"])),
        tool("concat", "Join clips, normalising resolution, frame rate and audio layout so mismatched sources cut together.",
            schema(json!({
                "inputs": { "type": "array", "items": { "type": "string" }, "minItems": 2 },
                "output": output_prop.clone(),
                "overwrite": { "type": "boolean", "default": false },
                "timeout_seconds": timeout_prop.clone(),
            }), &["inputs"])),
        tool("caption", "Burn in captions from SRT/ASS/text, or mux them toggleable; optionally transcribe first. Cue text is burned as written — never rewrite or shorten it. transcribe=true is refused (no Whisper/Parakeet engine installed).",
            schema(json!({
                "input": input_prop("Media file."),
                "srt": { "type": "string", "description": "SRT path." },
                "text": { "type": "string", "description": "Cue text file." },
                "mode": { "type": "string", "default": "burn", "enum": ["burn", "mux"] },
                "transcribe": { "type": "boolean", "default": false, "description": "Requires a local engine (Whisper/Parakeet); currently missing — fails with kind missing_tool/unsupported if true, never invents dialogue." },
                "output": output_prop.clone(),
                "overwrite": { "type": "boolean", "default": false },
                "timeout_seconds": timeout_prop.clone(),
            }), &["input"])),
        tool("overlay", "Overlay an image or video (picture-in-picture), a watermark/logo, or chromakey a green screen. Text overlay only in v0.1 — image/video/chromakey are refused unsupported.",
            schema(json!({
                "input": input_prop("Media file."),
                "text": { "type": "string", "description": "Overlay text (the only mode implemented in v0.1)." },
                "image": { "type": "string", "description": "Logo/watermark image — NOT implemented, refused unsupported." },
                "video": { "type": "string", "description": "Picture-in-picture video — NOT implemented, refused unsupported." },
                "chromakey": { "type": "string", "description": "Hex colour — NOT implemented, refused unsupported." },
                "position": { "type": "string", "default": "bottom-right", "enum": ["top-left", "top-right", "bottom-left", "bottom-right", "center"] },
                "output": output_prop.clone(),
                "overwrite": { "type": "boolean", "default": false },
                "timeout_seconds": timeout_prop.clone(),
            }), &["input"])),
        tool("loudness", "Two-pass EBU R128 loudness normalisation (ffmpeg loudnorm), or measure only. Video is stream-copied.",
            schema(json!({
                "input": input_prop("Media file."),
                "measure_only": { "type": "boolean", "default": false },
                "target_lufs": { "type": "number", "default": -14, "description": "Common: -14 YouTube/Spotify, -16 Apple Podcasts, -23 EBU broadcast." },
                "true_peak_db": { "type": "number", "default": -1 },
                "output": output_prop.clone(),
                "overwrite": { "type": "boolean", "default": false },
                "timeout_seconds": timeout_prop.clone(),
            }), &["input"])),
        tool("export", "Export with delivery presets (native ffmpeg): reels/shorts/tiktok 1080x1920, youtube/x 1920x1080, square 1080x1080, portrait 1080x1350, gif 640x360@15, mp3/podcast/wav audio. Other presets are refused unsupported.",
            schema(json!({
                "input": input_prop("Media file."),
                "preset": { "type": "string", "default": "reels", "enum": ["reels", "shorts", "tiktok", "youtube", "square", "portrait", "gif", "mp3", "wav"] },
                "fit": { "type": "string", "enum": ["pad", "crop"] },
                "output": output_prop.clone(),
                "overwrite": { "type": "boolean", "default": false },
                "timeout_seconds": timeout_prop.clone(),
            }), &["input"])),
        tool("scene-detect", "Find scene changes and loud moments, propose highlight candidates so an agent can plan an edit without watching the whole file. Scenes are candidates, never forced cuts.",
            schema(json!({
                "input": input_prop("Media file."),
                "threshold": { "type": "number" },
                "timeout_seconds": timeout_prop.clone(),
            }), &["input"])),
        tool("silence-trim", "Remove silences / dead air (jump-cut editing) or just list them.",
            schema(json!({
                "input": input_prop("Media file."),
                "list_only": { "type": "boolean", "default": false },
                "output": output_prop.clone(),
                "overwrite": { "type": "boolean", "default": false },
                "timeout_seconds": timeout_prop.clone(),
            }), &["input"])),
        tool("verify", "Pre-delivery compliance check + output verification. Exit verified:false when anything FAILs.",
            schema(json!({
                "paths": { "type": "array", "items": { "type": "string" }, "minItems": 1, "description": "File(s) to verify." },
                "path": input_prop("File to verify (alias for paths[0])."),
                "max_duration_seconds": { "type": "number", "description": "Expected duration; the file fails verification if it differs by more than the tolerance." },
                "timeout_seconds": timeout_prop.clone(),
            }), &["paths"])),
        rf("shorts", "Generic shorts pipeline (Rust-form workflow shape, NOT a port of claude-shorts): caller-supplied transcript segments -> placeholder score -> vertical 9:16 crop -> export plan. Scoring is a deterministic placeholder, NOT AI scoring; transcribe refused unsupported.", json!({
                "segments": arr_prop("Caller-supplied transcript segments {start_ms, end_ms, text, speech_ms?}."),
                "src_w": num_prop("Source width in pixels."),
                "src_h": num_prop("Source height in pixels."),
                "preset": str_prop("Export preset: reels|shorts|tiktok|youtube|square|portrait|gif|webp|mp3|wav."),
                "take": num_prop("Takes to keep per segment."),
                "cue_count": num_prop("Caption cues per clip."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only)."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output file/dir (execute_real)."),
                "output_dir": str_prop("Output dir for multi-clip shapes (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
            }), &["segments", "src_w", "src_h", "preset", "take", "cue_count"]),
        rf("transcript-edit", "Transcript-based edit: caller-supplied transcript -> EDL -> cut plan -> captions -> render-length check, with session memory and cut-boundary self-evaluation. Transcribe and colour grading refused unsupported.", json!({
                "project": str_prop("Project name (session memory key)."),
                "duration_ms": num_prop("Source duration in milliseconds."),
                "segments": arr_prop("Caller-supplied transcript segments."),
                "keep": arr_prop("Segment indexes to keep."),
                "cue_count": num_prop("Caption cues to emit."),
                "rendered_ms": num_prop("Measured rendered length in ms, if any (self-evaluation needs it)."),
                "scene_cuts_ms": arr_prop("Scene-cut timestamps in ms, if any (self-evaluation needs them)."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only)."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output file/dir (execute_real)."),
                "output_dir": str_prop("Output dir for multi-clip shapes (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
            }), &["project", "duration_ms", "segments", "keep", "cue_count"]),
        rf("talking-head", "Talking-head -> vertical reel: best take per sentence -> style preset -> approval gate -> render plan. Render refuses until approved:true; transcribe, face-track placement and HyperFrames render refused unsupported.", json!({
                "src_w": num_prop("Source width in pixels."),
                "src_h": num_prop("Source height in pixels."),
                "words": arr_prop("Caller-supplied words {start_ms, end_ms, text}."),
                "takes": arr_prop("Take candidates {sentence_idx, start_ms, end_ms, word_count}."),
                "style": str_prop("Style preset (one of the 7 one-word presets)."),
                "approved": bool_prop("Approval gate: false refuses render."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only)."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output file/dir (execute_real)."),
                "output_dir": str_prop("Output dir for multi-clip shapes (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
            }), &["src_w", "src_h", "words", "takes", "style", "approved"]),
        rf("take-one", "Take-one film: brief -> look -> pitch -> storyboard -> build (+ stills gate) -> review (bar 8/10, max 3 rounds) -> render -> deliver. Paid services refused, never called.", json!({
                "brief": obj_prop("Film brief {title, goal, audience, ...}."),
                "look": str_prop("Visual look / style name."),
                "lines": arr_prop("Timed pitch lines."),
                "shots": arr_prop("Storyboard shots."),
                "approved_shot_ids": arr_prop("Shot ids approved for build."),
                "audits_clean": bool_prop("Whether the stills/text/plate audits are clean."),
                "scores": arr_prop("Review axis scores {axis, score}."),
                "post_copy": str_prop("Delivery copy."),
                "request_paid": str_prop("Paid service requested — always refused unsupported."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames or real_clips (+real_transitions) or source_path whole; result carries measured real_output."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output MP4 file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
                "real_frames": arr_prop("Caller frame stills [{path, duration_ms}] (execute_real)."),
                "real_clips": arr_prop("Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."),
                "real_transitions": arr_prop("Per-boundary transitions [{kind, duration_ms}] via xfade (execute_real)."),
                "audio_path": str_prop("Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."),
                "real_width": num_prop("Render width (execute_real)."),
                "real_height": num_prop("Render height (execute_real)."),
                "real_vertical": bool_prop("Render vertical 1080x1920 (execute_real)."),
                "real_effects": arr_prop("Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."),
            }), &["brief", "look", "lines", "shots"]),
        rf("herk-edit", "herk-edit-kit shape (4 steps from the inventory summary, NOT the 15 skills / 406 style cards): silence/mistake cut -> story plan -> motion scenes -> export. Word-timed mistake cutting without a transcript refused NotMeasured.", json!({
                "source_duration_ms": num_prop("Source duration in milliseconds."),
                "silence": arr_prop("Silence intervals {start_ms, end_ms}."),
                "words": arr_prop("Word segments with timing."),
                "cut_mistakes": bool_prop("Cut mistake words when a transcript is supplied."),
                "beats": arr_prop("Story beats."),
                "scenes": arr_prop("Motion scene specs."),
                "preset": str_prop("Export preset: reels|shorts|tiktok|youtube|square|portrait|gif|webp|mp3|wav."),
                "allow_long": bool_prop("Allow output longer than the preset cap."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames or real_clips (+real_transitions) or source_path whole; result carries measured real_output."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output MP4 file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
                "real_frames": arr_prop("Caller frame stills [{path, duration_ms}] (execute_real)."),
                "real_clips": arr_prop("Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."),
                "real_transitions": arr_prop("Per-boundary transitions [{kind, duration_ms}] via xfade (execute_real)."),
                "audio_path": str_prop("Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."),
                "real_width": num_prop("Render width (execute_real)."),
                "real_height": num_prop("Render height (execute_real)."),
                "real_vertical": bool_prop("Render vertical 1080x1920 (execute_real)."),
                "real_effects": arr_prop("Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."),
            }), &["source_duration_ms", "beats", "scenes", "preset"]),
        rf("motion-skills", "motion-skills hub shape: brief -> seekable HTML scene spec -> frame check -> render. Gated lanes (Remotion, Manim, talking-head generation, paid MCP) refused.", json!({
                "brief": str_prop("Motion brief."),
                "pack": str_prop("Skill pack name (one of the hub's 19 packs)."),
                "scene": obj_prop("Seekable scene spec (Lane A contract)."),
                "check": obj_prop("Frame check {expected_frames, measured_frames, ...}."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames or real_clips (+real_transitions) or source_path whole; result carries measured real_output."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output MP4 file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
                "real_frames": arr_prop("Caller frame stills [{path, duration_ms}] (execute_real)."),
                "real_clips": arr_prop("Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."),
                "real_transitions": arr_prop("Per-boundary transitions [{kind, duration_ms}] via xfade (execute_real)."),
                "audio_path": str_prop("Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."),
                "real_width": num_prop("Render width (execute_real)."),
                "real_height": num_prop("Render height (execute_real)."),
                "real_vertical": bool_prop("Render vertical 1080x1920 (execute_real)."),
                "real_effects": arr_prop("Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."),
            }), &["brief", "pack", "scene", "check"]),
        rf("promo-film", "Promo film: brief -> direction (3 concepts) -> plan-check -> scenes -> score brief -> critique (bar 8/10, max 3 rounds) -> render plan -> deliver. Score synthesis and HTML render refused unsupported.", json!({
                "brief": obj_prop("Film brief."),
                "direction": obj_prop("Direction with exactly 3 concepts."),
                "end_card_ms": num_prop("End-card length in milliseconds."),
                "scenes": arr_prop("Scene specs."),
                "score": obj_prop("Score brief {target_lufs, true_peak_db, ...}."),
                "review_scores": arr_prop("Review axis scores."),
                "copy_has_scene_counter": bool_prop("Whether the delivery copy carries a scene counter."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only)."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
            }), &["brief", "direction", "score"]),
        rf("resolve-adapter", "Route one DaVinci Resolve MCP call (55 known tools) to an Ali Studio operation or refuse it honestly. Resolve itself is NOT installed and is never called.", json!({
                "tool": str_prop("Resolve tool name, e.g. timeline, media_pool, render."),
                "action": str_prop("Action on that tool, e.g. list, create."),
                "params": obj_prop("String parameters for the call."),
                "execute_real": bool_prop("Real render refused unsupported with named blocker (weights/consent/licence/generation/external app); default false = plan only."),
            }), &["tool", "action"]),
        rf("uncut-edit", "Uncut edit: brief -> storyboard -> timeline (one undoable op per turn, locked cuts enforced) -> critic review -> render plan -> deliver. macOS-only parts and paid generators refused unsupported; transcribe refused.", json!({
                "brief": obj_prop("Edit brief."),
                "shots": arr_prop("Planned shots."),
                "ops": arr_prop("Edit ops (Trim/Split/Slip/Roll/Move/AddCaption/AddTransition), one undoable step each."),
                "locks": arr_prop("Locked ranges ops must not touch."),
                "review": obj_prop("Critic review {frames_checked, passed, notes}."),
                "review_page": bool_prop("Emit a review page."),
                "words": arr_prop("Caller-supplied words for transcript cuts."),
                "review_comments": arr_prop("Timecode-pinned review comments (treated as untrusted data)."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames or real_clips (+real_transitions) or source_path whole; result carries measured real_output."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output MP4 file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
                "real_frames": arr_prop("Caller frame stills [{path, duration_ms}] (execute_real)."),
                "real_clips": arr_prop("Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."),
                "real_transitions": arr_prop("Per-boundary transitions [{kind, duration_ms}] via xfade (execute_real)."),
                "audio_path": str_prop("Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."),
                "real_width": num_prop("Render width (execute_real)."),
                "real_height": num_prop("Render height (execute_real)."),
                "real_vertical": bool_prop("Render vertical 1080x1920 (execute_real)."),
                "real_effects": arr_prop("Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."),
            }), &["brief", "shots", "review"]),
        tool("declarative-edit", "Declarative JSON5 edit (editly's idea, Rust form): clips (video + title layers) -> per-clip render -> concat -> ffprobe verify. Runs real ffmpeg. Transitions, audio/image layers and speed != 1.0 refused.",
            schema(json!({
                "spec_file": str_prop("Path to the JSON5 spec file (preferred)."),
                "spec_text": str_prop("Inline JSON5 spec text (alternative to spec_file)."),
                "workdir": str_prop("Work dir for per-clip segments (default: declarative-work next to the spec file)."),
                "timeout_secs": num_prop("Per-ffmpeg-call timeout in seconds (default 300)."),
            }), &[])),
        rf("motion-plan", "Motion-design plan: brief -> computed plan -> quality check -> Lane A scene validation -> frame check. The skill's own render (Creator MCP, a remote hosted service) refused, never called.", json!({
                "brief": obj_prop("Motion brief {element, emotion, personality, ...}."),
                "screen_width_px": num_prop("Screen width in pixels."),
                "has_follow_through": bool_prop("Whether the motion has follow-through."),
                "scene": obj_prop("Scene spec (Lane A contract)."),
                "frame_check": obj_prop("Frame check, if measured."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames or real_clips (+real_transitions) or source_path whole; result carries measured real_output."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output MP4 file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
                "real_frames": arr_prop("Caller frame stills [{path, duration_ms}] (execute_real)."),
                "real_clips": arr_prop("Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."),
                "real_transitions": arr_prop("Per-boundary transitions [{kind, duration_ms}] via xfade (execute_real)."),
                "audio_path": str_prop("Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."),
                "real_width": num_prop("Render width (execute_real)."),
                "real_height": num_prop("Render height (execute_real)."),
                "real_vertical": bool_prop("Render vertical 1080x1920 (execute_real)."),
                "real_effects": arr_prop("Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."),
            }), &["brief", "screen_width_px", "scene"]),
        rf("yap-studio", "yap-studio talking-head: footage -> caller-supplied words -> story cut -> captions -> look -> cards -> phone review -> render plan -> verify -> deliver. Transcribe refused unsupported; cards need the HyperFrames lane.", json!({
                "name": str_prop("Project name."),
                "kind": obj_prop("Video kind: TalkingHead or Voiceover."),
                "shape": obj_prop("Shape: Vertical or Horizontal."),
                "takes": arr_prop("Raw take paths."),
                "words": arr_prop("Caller-supplied words {start_ms, end_ms, text}."),
                "srt_path": str_prop("Path to the SRT file for captions."),
                "look": str_prop("Look name."),
                "cards": arr_prop("Card specs (must fall inside kept intervals)."),
                "notes": arr_prop("Phone review notes (Cut this / Change this / Keep this)."),
                "taste_rules": arr_prop("Taste rules learned from approved notes."),
                "measurements": obj_prop("Render measurements for verify, if any."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames or real_clips (+real_transitions) or source_path whole; result carries measured real_output."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output MP4 file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
                "real_frames": arr_prop("Caller frame stills [{path, duration_ms}] (execute_real)."),
                "real_clips": arr_prop("Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."),
                "real_transitions": arr_prop("Per-boundary transitions [{kind, duration_ms}] via xfade (execute_real)."),
                "audio_path": str_prop("Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."),
                "real_width": num_prop("Render width (execute_real)."),
                "real_height": num_prop("Render height (execute_real)."),
                "real_vertical": bool_prop("Render vertical 1080x1920 (execute_real)."),
                "real_effects": arr_prop("Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."),
            }), &["name", "takes", "words", "srt_path", "look"]),
        rf("transcribe-cpp", "whisper.cpp draft transcription: ffmpeg 16 kHz mono WAV -> whisper-cli -> segments with word timings. Timing is DRAFT; Persian (fa) word timing UNPROVEN. The binary and model are never downloaded — a missing one is missing_tool.", json!({
                "input": str_prop("Audio/video input path."),
                "opts": obj_prop("Transcribe options {binary, model, language, split_on_word, threads, timeout_secs}."),
                "out_srt": str_prop("Output SRT path, if any."),
                "execute_real": bool_prop("Real render refused unsupported with named blocker (weights/consent/licence/generation/external app); default false = plan only."),
            }), &["input"]),
        rf("vawe-render", "vawe HTML-to-MP4 Lane A render: seek(t) HTML page -> headless-Chrome screenshots -> ffmpeg MP4, verified with ffprobe. Audio refused unsupported.", json!({
                "html": str_prop("Path to the seek(t) HTML scene."),
                "out": str_prop("Output MP4 path."),
                "duration_s": num_prop("Duration in seconds."),
                "fps": num_prop("Frames per second."),
                "width": num_prop("Width in pixels."),
                "height": num_prop("Height in pixels."),
            }), &["html", "out", "duration_s"]),
        rf("frame-motion", "frame-motion deterministic render shape: seek(t) scene -> render plan -> beat grid -> optional Lane A render. Motion blur, pops, loop and parallel refused.", json!({
                "html_path": str_prop("Path to the seek(t) HTML scene."),
                "preset": str_prop("Render preset."),
                "duration_s": num_prop("Duration in seconds."),
                "fps": num_prop("Frames per second."),
                "draft": bool_prop("Draft (half resolution) plan."),
                "seekable": bool_prop("Whether the scene is seekable."),
                "needs_network": bool_prop("Whether the scene fetches at render time (must be false)."),
                "assets_vendored": bool_prop("Whether assets are vendored locally."),
                "bpm": num_prop("Beat grid BPM, if any."),
                "render_out": str_prop("Output MP4 path for the optional Lane A render, if any."),
            }), &["html_path", "duration_s"]),
        rf("remotion-render", "Remotion Lane B render plan: licence gate (owner-declared eligibility) -> composition validation -> CLI probe -> plan. The plan's command is recorded, never executed here; no real Remotion render has run. Cloud renders, transitions, audio tracks and React execution refused.", json!({
                "composition": obj_prop("Remotion composition {id, width, height, fps, duration_in_frames, codec, project_dir}."),
                "eligibility": str_prop("Owner-declared licence eligibility, e.g. free-individual or company."),
                "company_license_key_present": bool_prop("Whether a Company Licence key is present."),
                "output": obj_prop("Lane B output (MediaFile path or Still)."),
                "execute_real": bool_prop("Real render refused unsupported with named blocker (weights/consent/licence/generation/external app); default false = plan only."),
            }), &["composition", "output"]),
        rf("thumbnail", "Thumbnail plans: playlist -> hero candidates -> pick -> thumbnail plans per video -> optional header-only compliance check. Real art providers refused unsupported; no network, no API key.", json!({
                "videos": arr_prop("Playlist videos {id, title, ...}."),
                "hero_video_id": str_prop("Video id to use as the style reference."),
                "candidates": num_prop("Hero candidates to generate."),
                "pick": num_prop("Candidate ordinal to pick."),
                "only": arr_prop("Optional [start, end] range to resume from."),
                "check_image_bytes": arr_prop("Image bytes for a header-only compliance check, if any."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only)."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
            }), &["videos", "hero_video_id"]),
        rf("explainer-canvas", "Explainer canvas: brief -> script -> scenes (seekable Lane A spec) -> frame check -> render plan -> deliver. Render and voice-over synthesis refused unsupported.", json!({
                "title": str_prop("Explainer title."),
                "audience": str_prop("Audience."),
                "duration_ms": num_prop("Duration in milliseconds."),
                "fps": num_prop("Frames per second."),
                "width": num_prop("Width in pixels."),
                "height": num_prop("Height in pixels."),
                "cues": arr_prop("Narration cues."),
                "scenes": arr_prop("Scene inputs."),
                "measured_frames": arr_prop("Measured frame counts, if any."),
                "review_scores": arr_prop("Review scores 0-10, if any."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames or real_clips (+real_transitions) or source_path whole; result carries measured real_output."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output MP4 file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
                "real_frames": arr_prop("Caller frame stills [{path, duration_ms}] (execute_real)."),
                "real_clips": arr_prop("Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."),
                "real_transitions": arr_prop("Per-boundary transitions [{kind, duration_ms}] via xfade (execute_real)."),
                "audio_path": str_prop("Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."),
                "real_width": num_prop("Render width (execute_real)."),
                "real_height": num_prop("Render height (execute_real)."),
                "real_vertical": bool_prop("Render vertical 1080x1920 (execute_real)."),
                "real_effects": arr_prop("Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."),
            }), &["title", "audience", "duration_ms", "fps", "width", "height"]),
        rf("vedit-edit", "vedit edit: transcript -> autocut -> EDL -> render plan -> verify -> optional shorts + thumbnail pick. Video overlays and face detection refused unsupported.", json!({
                "transcripts": arr_prop("Transcripts with word timing."),
                "preset": str_prop("Edit preset (shorts, podcast, tutorial, ...)."),
                "output_path": str_prop("Output path."),
                "autocut": bool_prop("Run autocut (fillers/flubs/long pauses out)."),
                "clips": arr_prop("Caller-supplied EDL clips (alternative to autocut)."),
                "shorts_moments": arr_prop("Shorts moments to cut."),
                "thumb_frames": arr_prop("Thumbnail frame scores."),
                "measured_duration_ms": num_prop("Measured render duration in ms, if any."),
                "measured_lufs": num_prop("Measured loudness in LUFS, if any."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames or real_clips (+real_transitions) or source_path whole; result carries measured real_output."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
                "real_frames": arr_prop("Caller frame stills [{path, duration_ms}] (execute_real)."),
                "real_clips": arr_prop("Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."),
                "real_transitions": arr_prop("Per-boundary transitions [{kind, duration_ms}] via xfade (execute_real)."),
                "audio_path": str_prop("Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."),
                "real_width": num_prop("Render width (execute_real)."),
                "real_height": num_prop("Render height (execute_real)."),
                "real_vertical": bool_prop("Render vertical 1080x1920 (execute_real)."),
                "real_effects": arr_prop("Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."),
            }), &["transcripts", "preset", "output_path"]),
        rf("ripclips", "ripclips shorts: transcript -> moments -> download plan -> cut clips -> centre-crop reframe -> burn captions. Face-track reframe refused unsupported; nothing is downloaded by this tool.", json!({
                "segments": arr_prop("Caller-supplied transcript segments."),
                "mode": obj_prop("Reframe mode: General or Podcast."),
                "caption_style_id": num_prop("Caption style id 1-8."),
                "max_moments": num_prop("Maximum moments to pick."),
                "url": str_prop("Source URL (recorded in the download plan only)."),
                "source_duration_ms": num_prop("Source duration in milliseconds."),
                "source_width": num_prop("Source width in pixels."),
                "source_height": num_prop("Source height in pixels."),
                "preset": str_prop("Export preset: reels|shorts|tiktok|youtube|square|portrait|gif|webp|mp3|wav."),
                "speaker_x": arr_prop("Optional [left_x, right_x] speaker positions for podcast mode."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames or real_clips (+real_transitions) or source_path whole; result carries measured real_output."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output MP4 file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
                "real_frames": arr_prop("Caller frame stills [{path, duration_ms}] (execute_real)."),
                "real_clips": arr_prop("Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."),
                "real_transitions": arr_prop("Per-boundary transitions [{kind, duration_ms}] via xfade (execute_real)."),
                "audio_path": str_prop("Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."),
                "real_width": num_prop("Render width (execute_real)."),
                "real_height": num_prop("Render height (execute_real)."),
                "real_vertical": bool_prop("Render vertical 1080x1920 (execute_real)."),
                "real_effects": arr_prop("Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."),
            }), &["segments", "url", "source_duration_ms", "source_width", "source_height"]),
        rf("explainroo", "explainroo explainer film: brief -> script -> voice plan -> scenes -> check -> stills -> render plan -> verify -> deliver. Voice synthesis, paid voices and Persian (fa) refused.", json!({
                "title": str_prop("Film title."),
                "language": str_prop("Language code (fa refused)."),
                "look": str_prop("Look name."),
                "size": str_prop("Size name."),
                "format": str_prop("Format (product-launch, narrated-explainer, vertical-short, product-ad)."),
                "target_seconds": num_prop("Target length in seconds, if any."),
                "script": arr_prop("Script lines."),
                "voice_provider": str_prop("Voice provider (synthesis refused unsupported)."),
                "narration_audio": str_prop("Narration audio path, if any."),
                "word_timings": arr_prop("Word timings."),
                "scenes": arr_prop("Scene inputs."),
                "layout": obj_prop("Layout check, if any."),
                "review_scores": arr_prop("Review scores 0-10."),
                "verify": obj_prop("Verify report, if any."),
                "word_cut": obj_prop("Word-cut input, if any."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames or real_clips (+real_transitions) or source_path whole; result carries measured real_output."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output MP4 file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
                "real_frames": arr_prop("Caller frame stills [{path, duration_ms}] (execute_real)."),
                "real_clips": arr_prop("Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."),
                "real_transitions": arr_prop("Per-boundary transitions [{kind, duration_ms}] via xfade (execute_real)."),
                "audio_path": str_prop("Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."),
                "real_width": num_prop("Render width (execute_real)."),
                "real_height": num_prop("Render height (execute_real)."),
                "real_vertical": bool_prop("Render vertical 1080x1920 (execute_real)."),
                "real_effects": arr_prop("Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."),
            }), &["title", "language", "look", "size", "script", "voice_provider", "scenes"]),
        rf("makemyclip", "makemyclip editor with undo/redo: media -> transcript -> silence / cut-words / retakes -> captions -> reframe -> loudness -> short -> check -> export. Transcribe refused unsupported; FCPXML export with a cover-fill reframe refused with the fix.", json!({
                "media": arr_prop("Media inputs {path}."),
                "clip_id": str_prop("Clip id, if any."),
                "transcript": obj_prop("Transcript, if any."),
                "silence_windows": arr_prop("Silence intervals {start_ms, end_ms}."),
                "silence_sensitivity": num_prop("Silence sensitivity."),
                "cut_words": arr_prop("Word index ranges to cut [[start, end], ...]."),
                "remove_retakes": bool_prop("Remove retakes."),
                "words_per_caption": num_prop("Words per caption, if any."),
                "reframe": obj_prop("Reframe input, if any."),
                "loudness_lufs": num_prop("Loudness target in LUFS, if any."),
                "short": obj_prop("Short input, if any."),
                "join_loud": arr_prop("Per-join loudness flags, if any."),
                "export_format": str_prop("Export format (mp4, FCPXML, ...)."),
                "export_stem": str_prop("Export file stem."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames or real_clips (+real_transitions) or source_path whole; result carries measured real_output."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output MP4 file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
                "real_frames": arr_prop("Caller frame stills [{path, duration_ms}] (execute_real)."),
                "real_clips": arr_prop("Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."),
                "real_transitions": arr_prop("Per-boundary transitions [{kind, duration_ms}] via xfade (execute_real)."),
                "audio_path": str_prop("Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."),
                "real_width": num_prop("Render width (execute_real)."),
                "real_height": num_prop("Render height (execute_real)."),
                "real_vertical": bool_prop("Render vertical 1080x1920 (execute_real)."),
                "real_effects": arr_prop("Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."),
            }), &["media"]),
        rf("rank-clips", "Local-only clip ranking: scene cuts + VAD-kept intervals -> deterministic local scores (score_source = \"local\", NOT LLM scores) -> snap to cuts -> selection. LLM ranking, transcribe and NLE export refused.", json!({
                "scene_cuts_ms": arr_prop("Scene-cut timestamps in ms."),
                "kept": arr_prop("VAD-kept intervals {start_ms, end_ms}."),
                "total_ms": num_prop("Total source length in milliseconds."),
                "profile": str_prop("Ranking profile (shorts, ...)."),
                "speech_density": arr_prop("Per-interval speech density 0.0-1.0."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only)."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output file/dir (execute_real)."),
                "output_dir": str_prop("Output dir for multi-clip shapes (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
            }), &["kept", "total_ms"]),
        rf("html-anim", "HTML animation job: one HTML file -> MP4 — scene (Lane A contract) -> verify (a motionless hold >= 2 s blocks render) -> export plan -> optional frame check -> deliver. The repo's Playwright export refused unsupported.", json!({
                "language": str_prop("Motion language (speed, pop, wipe, drift, rise, focus)."),
                "scene": obj_prop("Scene spec (Lane A contract)."),
                "aspect": str_prop("Aspect ratio (1:1, 4:5, 9:16)."),
                "fps": num_prop("Frames per second."),
                "longest_still_s": num_prop("Longest motionless hold in seconds."),
                "measured_duration_s": num_prop("Measured duration in seconds, if any."),
                "frame_check": obj_prop("Frame check, if measured."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames or real_clips (+real_transitions) or source_path whole; result carries measured real_output."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output MP4 file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
                "real_frames": arr_prop("Caller frame stills [{path, duration_ms}] (execute_real)."),
                "real_clips": arr_prop("Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."),
                "real_transitions": arr_prop("Per-boundary transitions [{kind, duration_ms}] via xfade (execute_real)."),
                "audio_path": str_prop("Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."),
                "real_width": num_prop("Render width (execute_real)."),
                "real_height": num_prop("Render height (execute_real)."),
                "real_vertical": bool_prop("Render vertical 1080x1920 (execute_real)."),
                "real_effects": arr_prop("Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."),
            }), &["scene"]),
        rf("transcribe-fast", "faster-whisper draft transcription: ffmpeg 16 kHz mono WAV -> python sidecar (CPU, int8) -> segments JSON -> SRT. Every segment timing: \"rough\" (decoder word timestamps, NOT WhisperX alignment). The model is a local path only, never downloaded.", json!({
                "input": str_prop("Audio/video input path."),
                "model": str_prop("Local model path (a directory or file; never downloaded)."),
                "lang": str_prop("Language code, if any."),
                "python": str_prop("Python binary for the sidecar, if any."),
                "sidecar": str_prop("Sidecar script path, if any."),
                "timeout_secs": num_prop("Timeout in seconds."),
                "out_srt": str_prop("Output SRT path, if any."),
                "execute_real": bool_prop("Real render refused unsupported with named blocker (weights/consent/licence/generation/external app); default false = plan only."),
            }), &["input", "model"]),
        rf("montage", "OpenMontage orchestration (Rust-form workflow shape, NOT a port of its AGPLv3 code): one pipeline -> locked render runtime -> budget -> deterministic provider selection -> decision log -> stages with human approvals -> tool routing -> pre-compose check -> post-render review -> publish. Paid / generation / cloud / avatar tools refused unsupported.", json!({
                "pipeline": str_prop("Pipeline name, e.g. clip-factory."),
                "runtime": str_prop("Render runtime: ffmpeg, remotion or hyperframes."),
                "budget_estimate_usd": num_prop("Budget estimate in USD."),
                "budget_reserve_usd": num_prop("Budget reserve in USD."),
                "budget_actual_usd": num_prop("Actual spend in USD."),
                "provider_candidates": arr_prop("Provider candidates [{name, score {task_fit, output_quality, control, reliability, cost_efficiency, latency, continuity}}]."),
                "provider_reason": str_prop("Reason for the provider decision, if any."),
                "decisions": arr_prop("Decision-log entries [{category, chosen, alternatives, reason}]."),
                "stages_before_compose": arr_prop("Stage steps before Compose [{stage, approve?, produced}]."),
                "route_tools": arr_prop("Tool names to route, e.g. scene_detect."),
                "stages_after_compose": arr_prop("Stage steps from Compose on [{stage, approve?, produced}]."),
                "pre_compose": { "type": "object", "description": "Pre-compose check {delivery_promise, still_fraction, slideshow_risk, renderer_present}." },
                "post_render": { "type": "object", "description": "Post-render review {duration_error_pct, frames_sampled, black_frames, silent, clipping, subtitles_present} (measured values only)." },
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only)."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
            }), &["pipeline", "runtime", "pre_compose", "post_render"]),
        rf("openmotion", "OpenMotion Motion.md recreate (Rust-form workflow shape, NOT a port of its code; licence Apache-2.0 per secondary sources only, NOT verified from the LICENSE file): caller-supplied shot breakdown -> brand kit -> seekable HTML scenes (Lane A) -> frame check (measured values only) -> review (bar 8/10, max 3 rounds) -> render plan -> deliver. Paid BYOK generation and Cloud MCP refused unsupported.", json!({
                "template_id": str_prop("Template id, if any (product-launch or vertical-short)."),
                "slug": str_prop("Project slug, if a template is used."),
                "reference_path": str_prop("Reference video path (analysis is caller-supplied, never read here)."),
                "reference_duration_ms": num_prop("Reference duration in ms."),
                "shots": arr_prop("Shots [{range {start_ms, end_ms}, description, transition_in: Cut|Fade|Slide|Zoom|Wipe}]."),
                "brand": { "type": "object", "description": "Brand kit {name, primary_hex, secondary_hex, font_family, logo_path?}." },
                "scenes": arr_prop("Shared SceneSpec scenes [{name, start_ms, end_ms, fps, html_path?, width?, height?}]."),
                "frame_check": { "type": "object", "description": "Frame check {expected_frames, measured_frames?, first_mid_last_differ?}." },
                "review_score": num_prop("Review round score 0-10 (bar 8)."),
                "aspect": str_prop("Aspect: 16:9, 9:16 or 1:1."),
                "fps": num_prop("Frames per second."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames or real_clips (+real_transitions) or source_path whole; result carries measured real_output."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output MP4 file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
                "real_frames": arr_prop("Caller frame stills [{path, duration_ms}] (execute_real)."),
                "real_clips": arr_prop("Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."),
                "real_transitions": arr_prop("Per-boundary transitions [{kind, duration_ms}] via xfade (execute_real)."),
                "audio_path": str_prop("Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."),
                "real_width": num_prop("Render width (execute_real)."),
                "real_height": num_prop("Render height (execute_real)."),
                "real_vertical": bool_prop("Render vertical 1080x1920 (execute_real)."),
                "real_effects": arr_prop("Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."),
            }), &["reference_path", "reference_duration_ms", "shots", "brand", "scenes", "frame_check", "review_score", "aspect", "fps"]),
        rf("chatcut", "OpenChatCut conversational edit (Rust-form workflow shape, NOT a port of its AGPL-3.0 code): begin session -> propose ops on an isolated draft -> review -> apply (one undo step) -> timeline -> transcript cut (fillers, pauses) -> captions -> publish plan (explicit confirmation first). Generation, export and project deletion refused inside a session; transcribe refused unsupported.", json!({
                "session_id": str_prop("Session id."),
                "auto": bool_prop("Auto-approve mode (review applies immediately)."),
                "ops": arr_prop("Edit ops [{AddClip {track, source, range}, AddTransition {clip_id, kind}, SetMarker {at_ms, label}, ...}]."),
                "fps": num_prop("Timeline fps."),
                "words": arr_prop("Caller-supplied words {text, start_ms, end_ms, speaker?, is_filler} (ChatWord: speaker is kept, unlike the shared Word)."),
                "max_pause_ms": num_prop("Pause threshold in ms for pause compression."),
                "caption_max_words": num_prop("Max words per caption line."),
                "platform": str_prop("Publish platform, if any: youtube, tiktok, instagram, linkedin, facebook, x, threads, pinterest, bluesky."),
                "publish_title": str_prop("Publish title, if any."),
                "publish_confirmed": bool_prop("Explicit publish confirmation (false refuses submit)."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames or real_clips (+real_transitions) or source_path whole; result carries measured real_output."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output MP4 file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
                "real_frames": arr_prop("Caller frame stills [{path, duration_ms}] (execute_real)."),
                "real_clips": arr_prop("Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."),
                "real_transitions": arr_prop("Per-boundary transitions [{kind, duration_ms}] via xfade (execute_real)."),
                "audio_path": str_prop("Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."),
                "real_width": num_prop("Render width (execute_real)."),
                "real_height": num_prop("Render height (execute_real)."),
                "real_vertical": bool_prop("Render vertical 1080x1920 (execute_real)."),
                "real_effects": arr_prop("Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."),
            }), &["session_id", "ops", "fps"]),
        rf("motlab", "Motlab video-as-code (Rust-form workflow shape, NOT a port of its code): brief -> canvas scene pages (renderAt(t)) -> frame check (measured values only) -> review notes -> revise -> render plan (MP4 or ProRes 4444 with alpha) -> deliver, versions side by side. Depth/matte models refused unsupported (not downloaded). Real render runs the published @motlab/cli, never vendored here.", json!({
                "spec": { "type": "object", "description": "Project spec {name, fps, scenes [{path, total_s, width, height}], audio [{file, start_s, volume}], scale: P720|P1080|P1440|P4k, qp}." },
                "frame_check": { "type": "object", "description": "Frame check {expected_frames, measured_frames?, expected_duration_s, measured_duration_s?}." },
                "selection": { "type": "object", "description": "Review selection {notes [{id, scene_idx, time_s, kind: Point|Box|Stroke, text, addressed}]}." },
                "version": str_prop("Version label for the render plan, e.g. v2."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames or real_clips (+real_transitions) or source_path whole; result carries measured real_output."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output MP4 file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
                "real_frames": arr_prop("Caller frame stills [{path, duration_ms}] (execute_real)."),
                "real_clips": arr_prop("Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."),
                "real_transitions": arr_prop("Per-boundary transitions [{kind, duration_ms}] via xfade (execute_real)."),
                "audio_path": str_prop("Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."),
                "real_width": num_prop("Render width (execute_real)."),
                "real_height": num_prop("Render height (execute_real)."),
                "real_vertical": bool_prop("Render vertical 1080x1920 (execute_real)."),
                "real_effects": arr_prop("Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."),
            }), &["spec", "frame_check", "version"]),
        rf("hypit-clone", "Hypit clone (Rust-form workflow shape, NOT a port of its modified-Apache-2.0 code): reference analysis -> brief -> word-anchored script -> storyboard -> variants by 8 transformation lenses -> render plan -> verify -> deliver. Face-swap / identity generation and copying reference footage refused unsupported; paid generation services refused, never called.", json!({
                "reference_duration_ms": num_prop("Reference duration in ms."),
                "words": arr_prop("Caller-supplied words {start_ms, end_ms, text}."),
                "events": arr_prop("Events [{kind: Reveal|Cut|Caption|Broll|Effect|Beat, at_ms, responds_to_word?, note}]."),
                "brief": { "type": "object", "description": "Brief {goal, audience, product, language, aspect: Vertical916|Square11|Landscape169}." },
                "script": arr_prop("Script lines [{text, words}]."),
                "scenes": arr_prop("Scenes [{name, kind: Aroll|Broll|MotionGraphics|..., start_ms, end_ms, anchored_words}]."),
                "variants": arr_prop("Variant requests [{name, transforms [{lens, from, to}], aspect}], if any."),
                "preset": str_prop("Export preset: reels|shorts|tiktok|youtube|square|portrait|gif|webp|mp3|wav."),
                "fps": num_prop("Frames per second."),
                "measurements": { "type": "object", "description": "Verify measurements {duration_ms?, loudness_lufs?, frames_rendered?} (measured values only)." },
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames or real_clips (+real_transitions) or source_path whole; result carries measured real_output."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output MP4 file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
                "real_frames": arr_prop("Caller frame stills [{path, duration_ms}] (execute_real)."),
                "real_clips": arr_prop("Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."),
                "real_transitions": arr_prop("Per-boundary transitions [{kind, duration_ms}] via xfade (execute_real)."),
                "audio_path": str_prop("Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."),
                "real_width": num_prop("Render width (execute_real)."),
                "real_height": num_prop("Render height (execute_real)."),
                "real_vertical": bool_prop("Render vertical 1080x1920 (execute_real)."),
                "real_effects": arr_prop("Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."),
            }), &["reference_duration_ms", "words", "events", "brief", "script", "scenes", "preset", "fps", "measurements"]),
        rf("baocut", "BaoCut edit (Rust-form workflow shape, NOT a port of its source-available Community License code): media -> transcript -> subtitles -> talking-head cut (fillers, pauses, retakes, false starts; original media untouched) -> style bundles -> approval review (max 3 rounds, decline goes back to Cut) -> export -> deliver, every edit one undoable step with a receipt. Transcribe and dub refused unsupported.", json!({
                "scope": str_prop("Scope of the edit, e.g. 'cut the talking head, add subtitles, export MP4'."),
                "source_duration_ms": num_prop("Source duration in ms."),
                "words": arr_prop("Caller-supplied words {text, range {start_ms, end_ms}, is_filler, is_restart} (BaoWord)."),
                "subtitles": arr_prop("Subtitle lines [{range, text, track: Original|Translated|Bilingual}]."),
                "cut_ops": arr_prop("Cut ops: RemoveFillers, {RemoveLongPauses {threshold_ms}}, RemoveRetakes."),
                "style_bundles": arr_prop("Style bundles [{contract: Baocut1|Hyperframes1, seekable, assets_vendored}]."),
                "template": str_prop("Template kind, if any: Explainer, ProductLaunch, Trailer, Tutorial, DataStory, TypographyMotion."),
                "review_approved": bool_prop("Human approval for the review gate."),
                "review_notes": arr_prop("Review notes, if any."),
                "export_kinds": arr_prop("Export kinds: Mp4, Srt, WebVtt, Transcript, AudioStems."),
                "receipt": { "type": "object", "description": "Delivery receipt {frames_checked, checks [[name, passed]], needs_human}." },
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames or real_clips (+real_transitions) or source_path whole; result carries measured real_output."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output MP4 file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
                "real_frames": arr_prop("Caller frame stills [{path, duration_ms}] (execute_real)."),
                "real_clips": arr_prop("Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."),
                "real_transitions": arr_prop("Per-boundary transitions [{kind, duration_ms}] via xfade (execute_real)."),
                "audio_path": str_prop("Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."),
                "real_width": num_prop("Render width (execute_real)."),
                "real_height": num_prop("Render height (execute_real)."),
                "real_vertical": bool_prop("Render vertical 1080x1920 (execute_real)."),
                "real_effects": arr_prop("Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."),
            }), &["scope", "source_duration_ms", "words", "subtitles", "cut_ops", "style_bundles", "review_approved", "export_kinds", "receipt"]),
        rf("kinetograph", "Kinetograph Lane K (Rust-form workflow shape, NOT a port of its code): third render lane — init -> select composition -> plan render (Remotion TSX or HyperFrames HTML through one engine, no browser, GPU compositor) -> verify from caller-supplied measurements -> deliver. Real render stays unsupported until the kinetograph binary is installed AND a GPU compositor is available; plans are commands as data, never executed.", json!({
                "project": { "type": "object", "description": "Project {name, kind: Tsx|Html, entry_path, width, height, fps, duration_frames, codec, props [[name, value]]}." },
                "composition_id": str_prop("Composition id to select."),
                "out_path": str_prop("Output path for the render plan."),
                "plugins": arr_prop("Plugin names to check (gsap/p5-brush refuse)."),
                "measured_seconds": num_prop("Caller-supplied measured render duration in seconds, if any."),
                "measured_frames": num_prop("Caller-supplied measured frame count, if any."),
                "full_decode_ok": bool_prop("Caller-supplied full-decode result, if any."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames or real_clips (+real_transitions) or source_path whole; result carries measured real_output."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output MP4 file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
                "real_frames": arr_prop("Caller frame stills [{path, duration_ms}] (execute_real)."),
                "real_clips": arr_prop("Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."),
                "real_transitions": arr_prop("Per-boundary transitions [{kind, duration_ms}] via xfade (execute_real)."),
                "audio_path": str_prop("Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."),
                "real_width": num_prop("Render width (execute_real)."),
                "real_height": num_prop("Render height (execute_real)."),
                "real_vertical": bool_prop("Render vertical 1080x1920 (execute_real)."),
                "real_effects": arr_prop("Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."),
            }), &["project", "composition_id", "out_path"]),
        rf("storyline", "FireRed-OpenStoryline intention-driven editing (Rust-form workflow shape, NOT a port of its code): intention -> caller-supplied media understanding -> script -> edit plan -> review gate -> render plan -> deliver, plus optional rough cut / skill / refine sections. LLM generation stays unsupported.", json!({
                "intention": { "type": "object", "description": "Intention {theme, style, mood, language}." },
                "source_duration_ms": num_prop("Source media duration in ms."),
                "analysis": { "type": "object", "description": "Caller-supplied MediaAnalysis {duration_ms, scenes [[start_ms, end_ms]], words} or null (run stops at NotMeasured)." },
                "script_lines": arr_prop("Script lines [{text, range {start_ms, end_ms}, beat}]."),
                "preset": str_prop("Export preset name, e.g. reels/shorts."),
                "review_scores": arr_prop("Review scores 0-10 (bar 8, max 3 rounds)."),
                "rough_cut_words": arr_prop("Optional caller-supplied words for the rough cut [{start_ms, end_ms, text, is_filler, is_repeat}]."),
                "rough_cut_max_pause_ms": num_prop("Optional max pause in ms for the rough cut."),
                "skill": { "type": "object", "description": "Optional skill {name, steps} to save and apply." },
                "refine_clips_ms": arr_prop("Optional refine clip durations in ms."),
                "refine_ops": arr_prop("Optional refine ops (CutClip/SwapClips/MoveClip/Resequence)."),
                "refine_intents": arr_prop("Optional refine intent strings parsed by parse_intent."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only)."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
            }), &["intention", "source_duration_ms", "script_lines", "preset", "review_scores"]),
        rf("pireel", "Pireel editor workbench (Rust-form workflow shape, NOT a port of its code; AGPL-3.0): import media -> caller-supplied transcript -> rough cut -> fillers -> captions -> graphics -> review -> export -> deliver. Transcribe stays unsupported; set_look, denoise_audio and export_nle stay unsupported.", json!({
                "source": str_prop("Source media path."),
                "source_duration_ms": num_prop("Source media duration in ms."),
                "segments": arr_prop("Caller-supplied transcript segments [{start_ms, end_ms, words [{start_ms, end_ms, text, is_filler}]}]."),
                "keep_ranges": arr_prop("Rough-cut keep ranges [{start_ms, end_ms}]."),
                "remove_fillers": bool_prop("Remove filler words after the rough cut."),
                "mask_words": arr_prop("Words to mask, if any."),
                "caption_style": str_prop("Caption style, if any."),
                "max_words_per_line": num_prop("Words per caption line, with caption_style."),
                "graphics": arr_prop("Graphic overlay texts, if any."),
                "beat_times_ms": arr_prop("Caller-supplied beat times in ms, if any."),
                "approved": bool_prop("Human approval for the review gate."),
                "preset": str_prop("Export preset: reels|shorts|tiktok|youtube|square|portrait|gif|webp|mp3|wav."),
                "tool_ids": arr_prop("Pireel registry tool ids to route, if any."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames or real_clips (+real_transitions) or source_path whole; result carries measured real_output."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output MP4 file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
                "real_frames": arr_prop("Caller frame stills [{path, duration_ms}] (execute_real)."),
                "real_clips": arr_prop("Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."),
                "real_transitions": arr_prop("Per-boundary transitions [{kind, duration_ms}] via xfade (execute_real)."),
                "audio_path": str_prop("Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."),
                "real_width": num_prop("Render width (execute_real)."),
                "real_height": num_prop("Render height (execute_real)."),
                "real_vertical": bool_prop("Render vertical 1080x1920 (execute_real)."),
                "real_effects": arr_prop("Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."),
            }), &["source", "source_duration_ms", "segments", "keep_ranges", "approved", "preset"]),
        rf("gsap-timeline", "GSAP-shaped timeline/tween/ease plan (Rust-form workflow shape, NOT a port of GSAP's code): tweens as pure functions of frame, rendered by Ali Studio's Lane A driver. The GSAP runtime itself is never vendored or executed (proprietary licence) — unsupported.", json!({
                "brief": str_prop("Motion brief naming the motion."),
                "fps": num_prop("Frames per second."),
                "width": num_prop("Scene width in px."),
                "height": num_prop("Scene height in px."),
                "out_path": str_prop("Output path for the render plan."),
                "tweens": arr_prop("Tweens [{property, from, to, duration_ms, ease, delay_ms, repeat, yoyo, repeat_delay_ms, at_s|label|at_end|after_end_s}]."),
                "labels": arr_prop("Timeline labels [{name, at_s|label|at_end|after_end_s}]."),
                "stagger": { "type": "object", "description": "Optional stagger {property, from, to, duration_ms, ease, base_name, count, step_s, at_s|label|at_end|after_end_s}." },
                "frames_checked": num_prop("Frames inspected against the seek contract (0 = NotMeasured)."),
                "sample": arr_prop("Values to sample [{property, frame}]."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames or real_clips (+real_transitions) or source_path whole; result carries measured real_output."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output MP4 file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
                "real_frames": arr_prop("Caller frame stills [{path, duration_ms}] (execute_real)."),
                "real_clips": arr_prop("Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."),
                "real_transitions": arr_prop("Per-boundary transitions [{kind, duration_ms}] via xfade (execute_real)."),
                "audio_path": str_prop("Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."),
                "real_width": num_prop("Render width (execute_real)."),
                "real_height": num_prop("Render height (execute_real)."),
                "real_vertical": bool_prop("Render vertical 1080x1920 (execute_real)."),
                "real_effects": arr_prop("Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."),
            }), &["brief", "fps", "width", "height", "out_path", "frames_checked"]),
        rf("opentake", "OpenTake project flow (Rust-form workflow shape, NOT a port of its code; GPL-3.0): import media -> analyse (genre from caller-supplied evidence) -> edit -> review -> export -> deliver, plus capability-filtered tool routing. Generation, transcription, semantic search and the wgpu compositor stay unsupported; timeline edits need an authenticated session.", json!({
                "name": str_prop("Project name."),
                "fps": num_prop("Frames per second."),
                "clips": arr_prop("Clips [{track, id, kind: video/audio/image/text/lottie, source_path, start_ms, end_ms}]; track numbers must be 0, 1, 2, ... in order."),
                "evidence": { "type": "object", "description": "GenreEvidence {speech_density 0..1, speaker_count, cuts_per_minute, duration_ms, single_static_camera}." },
                "edits": arr_prop("Edits [{kind: split/set_property/ripple_delete, track, at_ms, clip_id, property, value, range}]."),
                "rule_evidence": { "type": "object", "description": "Optional RuleEvidence {pauses, b_roll_ranges, face_on_screen, energy_peaks_ms} for rule checks." },
                "review_scores": arr_prop("Review scores 0-10 (bar 8, max 3 rounds)."),
                "export_format": str_prop("Export format: Mp4H264/ProRes4444/Edl/Otio/Fcpxml/Xmeml (interchange formats are refused)."),
                "width": num_prop("Export width in px."),
                "height": num_prop("Export height in px."),
                "plugin_genre": str_prop("Optional plugin genre: Review/Tutorial/Gaming/Wedding/TalkingHead."),
                "tool_names": arr_prop("Agent tool names to route, if any."),
                "authenticated": bool_prop("Whether an authenticated agent session is paired (timeline edits need it)."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames or real_clips (+real_transitions) or source_path whole; result carries measured real_output."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output MP4 file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
                "real_frames": arr_prop("Caller frame stills [{path, duration_ms}] (execute_real)."),
                "real_clips": arr_prop("Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."),
                "real_transitions": arr_prop("Per-boundary transitions [{kind, duration_ms}] via xfade (execute_real)."),
                "audio_path": str_prop("Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."),
                "real_width": num_prop("Render width (execute_real)."),
                "real_height": num_prop("Render height (execute_real)."),
                "real_vertical": bool_prop("Render vertical 1080x1920 (execute_real)."),
                "real_effects": arr_prop("Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."),
            }), &["name", "fps", "clips", "evidence", "review_scores", "export_format", "width", "height", "authenticated"]),
        rf("lossless-cut", "LosslessCut stream-copy cut plans (Rust-form workflow shape, NOT a port of its code; GPL-2.0): segments + keyframes -> stream-copy plans -> verify against measured durations. Smart cut and effects stay unsupported; nothing executes ffmpeg.", json!({
                "source": str_prop("Source media path."),
                "source_duration_ms": num_prop("Source media duration in ms."),
                "keyframes_ms": arr_prop("Keyframe timestamps in ms (caller-supplied, e.g. from ffprobe)."),
                "segments": arr_prop("Segments [{name, start_ms, end_ms, keep}]."),
                "overshoot_tolerance_ms": num_prop("Max start overshoot in ms before a segment is flagged needs_smart_cut."),
                "mode": str_prop("Cut mode: stream_copy (smart_cut is refused)."),
                "measured_durations_ms": arr_prop("Measured durations per kept plan in ms (null = NotMeasured)."),
                "snapshot_at_ms": num_prop("Optional snapshot time in ms."),
                "snapshot_output": str_prop("Optional snapshot output path."),
                "remux": { "type": "object", "description": "Optional remux plan {input, output_container, op: KeepAll/DropAudio/DropSubtitles/ExtractAudio/ExtractSubtitles}." },
                "effect": str_prop("Optional effect name (always refused as unsupported)."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames or real_clips (+real_transitions) or source_path whole; result carries measured real_output."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output MP4 file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
                "real_frames": arr_prop("Caller frame stills [{path, duration_ms}] (execute_real)."),
                "real_clips": arr_prop("Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."),
                "real_transitions": arr_prop("Per-boundary transitions [{kind, duration_ms}] via xfade (execute_real)."),
                "audio_path": str_prop("Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."),
                "real_width": num_prop("Render width (execute_real)."),
                "real_height": num_prop("Render height (execute_real)."),
                "real_vertical": bool_prop("Render vertical 1080x1920 (execute_real)."),
                "real_effects": arr_prop("Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."),
            }), &["source", "source_duration_ms", "keyframes_ms", "segments", "overshoot_tolerance_ms", "mode", "measured_durations_ms"]),
        rf("oxframe", "oxframe Lane C — the Rust-native render lane (Rust-form workflow shape, NOT a port of oxframe's code): brief -> script -> scenes (ordered steps, tweens as pure functions of frame) -> check -> render plan -> mark rendered (only with caller-supplied ffprobe measurements) -> verify -> deliver. The actual render, voice synthesis and GPU/3D render stay unsupported.", json!({
                "name": str_prop("Project name."),
                "scenes": arr_prop("Scenes [{width, height, fps, steps [Tween {property, tween {from, to, start_frame, end_frame, ease}} | Wait {frames} | Transition {name, frames}], voices [{text, words [[text, start_s, end_s]]}]}]."),
                "measured_frames": num_prop("Caller-supplied measured frame count, if any."),
                "measured_seconds": num_prop("Caller-supplied measured duration in seconds, if any."),
                "full_decode_ok": bool_prop("Caller-supplied full-decode result, if any."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames or real_clips (+real_transitions) or source_path whole; result carries measured real_output."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output MP4 file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
                "real_frames": arr_prop("Caller frame stills [{path, duration_ms}] (execute_real)."),
                "real_clips": arr_prop("Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."),
                "real_transitions": arr_prop("Per-boundary transitions [{kind, duration_ms}] via xfade (execute_real)."),
                "audio_path": str_prop("Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."),
                "real_width": num_prop("Render width (execute_real)."),
                "real_height": num_prop("Render height (execute_real)."),
                "real_vertical": bool_prop("Render vertical 1080x1920 (execute_real)."),
                "real_effects": arr_prop("Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."),
            }), &["name", "scenes"]),
        rf("concat-project", "Concat command-model workflow (Rust-form workflow shape, NOT a port of its code; AGPL-3.0-or-later): import clips -> validated commands (split/trim/ripple/merge, frame-boundary rule, keyframes) -> review -> render plan -> export -> deliver. Transcribe, TTS/voice cloning, background removal/chroma key, enhance/stabilize and voice isolation stay unsupported; speed != 1.0 and non-cross_dissolve transitions refuse the render plan. Plain `concat` is the engine multi-file concat tool.", json!({
                "name": str_prop("Project name."),
                "fps": num_prop("Timeline frame rate (1..=120)."),
                "clips": arr_prop("Clips [{id, source, start_ms, duration_ms, track, speed?, animations?, effects?, keyframes?, masks?, captions?}]."),
                "commands": arr_prop("Commands [{Split {clip_id, at_ms} | Trim {clip_id, new_start_ms, new_end_ms} | RippleTrim {clip_id, new_end_ms} | Merge {first_id, second_id} | MoveClip {clip_id, track, start_ms} | AddKeyframe {clip_id, track} | AddEffect {clip_id, effect} | AddTransition {clip_id, transition} | SetSpeed {clip_id, speed} | AddAnimation {clip_id, animation} | AddTitle {title} | AddCaptions {clip_id, captions}}]."),
                "review_score": num_prop("Optional review score 1..=10 (bar 8, max 3 rounds)."),
                "export": { "type": "object", "description": "Optional export plan {codec: H264/Hevc/Av1, width, height, fps, ten_bit, ffmpeg_command}." },
                "measured_ms": arr_prop("Measured durations per clip [[id, ms]] for deliver (empty = no deliver)."),
                "render_output": str_prop("Optional output path for the render plan."),
                "route_tool": str_prop("Optional representative tool id to route (e.g. split_clip)."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only)."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
            }), &["name", "fps", "clips"]),
        rf("picasso-suite", "Picasso Suite eight-page NLE (Rust-form workflow shape, NOT a port of its code; GPL-3.0-or-later): Media/Photo/Cut/Edit/Fusion/Color/Fairlight/Deliver, blade/trim/ripple/roll/slip/slide, grade and Fairlight mix as data, render queue, interchange plans. Real colour grading, real per-track mixing, .drp import and FCP XML / AAF / EDL export stay unsupported (OTIO is a plan); speed != 1.0 and multicam stay unsupported.", json!({
                "name": str_prop("Project name."),
                "fps": num_prop("Timeline frame rate (1..=120)."),
                "width": num_prop("Timeline picture width in px."),
                "height": num_prop("Timeline picture height in px."),
                "tracks": arr_prop("Tracks [{kind: video/audio, name, clips [{id, source, start_ms, duration_ms, source_in_ms}]}]."),
                "pages": arr_prop("Pages to walk in order (Media/Photo/Cut/Edit/Fusion/Color/Fairlight/Deliver)."),
                "blade": { "type": "object", "description": "Optional blade edit {track, clip_id, at_ms}." },
                "grade": { "type": "object", "description": "Optional grade plan {clip_id, nodes [{kind: serial/parallel/layer, name, lut?, qualifier?}]}." },
                "mix": { "type": "object", "description": "Optional bounce-mix plan {tracks [{name, volume_db}]}." },
                "preset": str_prop("Optional deliver preset: reels/shorts/tiktok/prores (needs output)."),
                "output": str_prop("Optional render output path."),
                "verified": bool_prop("Optional caller-measured verification for deliver."),
                "interchange": str_prop("Optional interchange export plan: otio/edl/fcpxml/aaf/drp."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames or real_clips (+real_transitions) or source_path whole; result carries measured real_output."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output MP4 file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
                "real_frames": arr_prop("Caller frame stills [{path, duration_ms}] (execute_real)."),
                "real_clips": arr_prop("Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."),
                "real_transitions": arr_prop("Per-boundary transitions [{kind, duration_ms}] via xfade (execute_real)."),
                "audio_path": str_prop("Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."),
                "real_width": num_prop("Render width (execute_real)."),
                "real_height": num_prop("Render height (execute_real)."),
                "real_vertical": bool_prop("Render vertical 1080x1920 (execute_real)."),
                "real_effects": arr_prop("Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."),
            }), &["name", "fps", "width", "height"]),
        rf("autosubs", "AutoSubs subtitle pipeline over a caller-supplied transcript (Rust-form workflow shape, NOT a port of its code; MIT): model selection from the published table -> transcript -> optional free-form edit (auto re-time) -> export SRT/VTT/JSON/text -> deliver. Transcribe, diarization, translation and send-to-editor stay unsupported (no model weights, no editor); MMS word alignment stays unsupported (CC BY-NC weights, never downloaded).", json!({
                "media": str_prop("Media path (recorded only; nothing is read)."),
                "model": str_prop("CLI --model name (e.g. small, parakeet); unknown names are refused."),
                "language": str_prop("Language code (e.g. fa, en, ru)."),
                "segments": arr_prop("Caller-supplied transcript segments [{start_s, end_s, text, speaker?, words? [{text, start_s, end_s, timing: aligned/rough}]}]."),
                "edits": arr_prop("Optional free-form edited cue texts (one per segment)."),
                "format": str_prop("Optional output format: text/srt/vtt/json (absent: inferred from output)."),
                "output": str_prop("Optional output path (absent: subs.srt)."),
                "density": str_prop("Optional subtitle density: less/standard/more/single/custom (custom needs explicit limits and is refused)."),
                "text_case": str_prop("Optional text case: none/lowercase/uppercase/titlecase."),
                "remove_punctuation": bool_prop("Optional: strip ASCII punctuation before shaping."),
                "route_language": str_prop("Optional language code to route through the model table."),
                "align": bool_prop("If true, call align_words() — always refused unsupported (MMS weights are CC BY-NC)."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only)."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
            }), &["media", "model", "language", "segments"]),
        rf("lottie-author", "Lottie authoring -> Lane A render (Rust-form workflow shape, NOT a port of diffusionstudio/lottie's code; MIT): validate the Lottie doc + scene spec -> scan the JSON for expressions / remote assets -> frame check on caller-measured frames -> review (bar 8/10) -> deliver -> export zip plan + Lane A render plan (light build only). Expressions are refused unsupported, remote assets input, unmeasured frames not_measured.", json!({
                "doc": { "type": "object", "description": "Lottie doc header {version, fps, in_point, out_point, width, height, layer_count}." },
                "scene": { "type": "object", "description": "Scene spec {project, scene, lottie_path, images [bare filenames], fonts [bare filenames]}." },
                "json_text": str_prop("Optional raw Lottie JSON text to scan for expressions / remote assets."),
                "measured_frames": num_prop("Optional caller-measured frame count from a probe render (absent: not_measured)."),
                "review_score": num_prop("Review score 0..=10; delivery needs >= 8."),
                "output": str_prop("Output path for the Lane A render plan."),
            "execute_real": {"type": "boolean", "description": "Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames (animation stills {path,duration_ms}) or real_clips ({source,start_ms,end_ms} + real_transitions {kind,duration_ms}, xfade) or source_path rendered whole; result carries real_output measured from file."}, "source_path": {"type": "string", "description": "Caller media path (execute_real)."}, "output_path": {"type": "string", "description": "Output MP4 file (execute_real)."}, "work_dir": {"type": "string", "description": "Scratch/output dir (execute_real)."}, "real_frames": {"type": "array", "description": "Caller frame stills [{path, duration_ms}] (execute_real)."}, "real_clips": {"type": "array", "description": "Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."}, "real_transitions": {"type": "array", "description": "Per-boundary transitions [{kind: cut|cross_dissolve|wipe|slide|fade_black, duration_ms}] via xfade (execute_real)."}, "audio_path": {"type": "string", "description": "Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."}, "real_width": {"type": "number", "description": "Render width (execute_real)."}, "real_height": {"type": "number", "description": "Render height (execute_real)."}, "real_vertical": {"type": "boolean", "description": "Render vertical 1080x1920 (execute_real)."}, "real_effects": {"type": "array", "description": "Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."}}), &["doc", "scene", "review_score", "output"]),
        rf("stickman", "Stickman video director (Rust-form workflow shape, NOT a port of kaomei/stickman-video-director's code; MIT): brief -> script (3-second hook first) -> storyboard (tiles the timeline exactly) -> approve -> Code Engine: 20 s sample, render plan (Lane A), review (bar 8/10 every axis, max 3 rounds), verify, deliver; Model Engine: deliver standalone per-scene prompts. Voiceover, image / video-model generation and the SFX library stay unsupported.", json!({
                "topic": str_prop("Video topic."),
                "style": str_prop("Style id: A1-A9 (Model Engine) or B1-B9 (Code Engine); B10 is not released."),
                "aspect": str_prop("Aspect: 16:9/landscape or 9:16/portrait."),
                "duration_ms": num_prop("Film duration in ms."),
                "fps": num_prop("Frame rate (24, 25, 30, 60)."),
                "voiceover": bool_prop("Voiceover wanted (engine refused unsupported)."),
                "captions": bool_prop("Captions wanted."),
                "sfx": bool_prop("SFX wanted (library refused unsupported)."),
                "script": arr_prop("Script lines [{text, start_ms, end_ms, is_hook}]; the first must be the 3-second hook at 0 ms."),
                "scenes": arr_prop("Storyboard scenes [{index, start_ms, end_ms, prompt, asset_plan}] tiling [0, duration_ms) exactly."),
                "review": { "type": "object", "description": "Review scores {hook, metaphor, pacing, captions, sound} (0..=10 each)." },
                "measured": { "type": "object", "description": "Caller-measured verify values {duration_ms, frames, loudness_lufs, peak_db, caption_words} (null = NotMeasured)." },
                "publishing": { "type": "object", "description": "Optional publishing kit {titles [exactly 5], description, tags, pinned_question, checklist}." },
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames or real_clips (+real_transitions) or source_path whole; result carries measured real_output."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output MP4 file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
                "real_frames": arr_prop("Caller frame stills [{path, duration_ms}] (execute_real)."),
                "real_clips": arr_prop("Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."),
                "real_transitions": arr_prop("Per-boundary transitions [{kind, duration_ms}] via xfade (execute_real)."),
                "audio_path": str_prop("Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."),
                "real_width": num_prop("Render width (execute_real)."),
                "real_height": num_prop("Render height (execute_real)."),
                "real_vertical": bool_prop("Render vertical 1080x1920 (execute_real)."),
                "real_effects": arr_prop("Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."),
            }), &["topic", "style", "aspect", "duration_ms", "fps", "script", "scenes", "review", "measured"]),
        rf("musetalk", "MuseTalk lip-sync (Rust-form workflow shape, NOT a port of TMElyralab/MuseTalk's code; MIT), Lane D (model-inference lane): consent hard gate first (a real person without valid written consent is refused cancelled) -> preprocess plan -> render plan (first-frame tuning) -> model pass (refused unsupported, recorded as a plan) -> sync check on caller-supplied measurements -> deliver. Inference, training, face detection and realtime stay unsupported; unmeasured sync is not_measured.", json!({
                "subject": str_prop("Subject: real (written consent mandatory) or synthetic."),
                "consent": { "type": "object", "description": "Optional written consent record {subject, audio_scope, date, written}." },
                "version": str_prop("Optional model version: v1 | v1.5 (absent: v1.5)."),
                "mode": str_prop("Optional render mode: normal | realtime (absent: normal; realtime refused)."),
                "video_path": str_prop("Input video path."),
                "audio_path": str_prop("New audio path."),
                "source_fps": num_prop("Source video fps, as measured (ffprobe)."),
                "source_sample_rate_hz": num_prop("Source audio sample rate in Hz, as measured."),
                "bbox_shift": num_prop("Mask shift controlling mouth openness (-20..=20)."),
                "discovered_range": arr_prop("Optional discovered usable bbox_shift range [lo, hi] (e.g. [-9, 9])."),
                "render_duration_ms": num_prop("Clip duration in ms for the render plan."),
                "preset": str_prop("Export preset: reels|shorts|tiktok|youtube|square|portrait|gif|webp|mp3|wav."),
                "sync_confidence": num_prop("Optional caller-measured SyncNet confidence (>= 3.0 to pass)."),
                "sync_av_offset_ms": num_prop("Optional caller-measured a/v offset in ms (within +/-40)."),
                "loudness_lufs": num_prop("Delivered loudness in LUFS (target -14)."),
                "execute_real": bool_prop("Real render refused unsupported with named blocker (weights/consent/licence/generation/external app); default false = plan only."),
            }), &["subject", "video_path", "audio_path", "source_fps", "source_sample_rate_hz", "bbox_shift", "render_duration_ms", "preset", "loudness_lufs"]),
        rf("eyes-index", "claude-eyes video indexer (Rust-form workflow shape, NOT a port of moritzkremb/claude-eyes' code; MIT): load a local file -> build the five tracks from caller-supplied measurements -> optional search (words said AND shown) -> editing DNA -> optional reference-vs-candidate comparison. Transcribe and OCR stay unsupported; URL indexing stays unsupported (yt-dlp invoke-only).", json!({
                "id": str_prop("Video id."),
                "path": str_prop("Local media path (URLs refused)."),
                "duration_ms": num_prop("Video duration in ms."),
                "scene_scores": arr_prop("Per-frame picture-change scores [[t_ms, score]] for pick_cuts."),
                "words_said": arr_prop("Caller-supplied transcript words [{start_ms, end_ms, text}]."),
                "words_shown": arr_prop("On-screen text spans [{text, range {start_ms, end_ms}, centre [x, y]}]."),
                "sound_color": { "type": "object", "description": "Sound + colour {loudness_lufs, silences [{start_ms, end_ms}], beat_bpm?, palette [hex]}." },
                "query": str_prop("Optional search query (words said AND shown)."),
                "reference_dna": { "type": "object", "description": "Optional reference DNA {cuts_per_minute, median_shot_ms, shots_under_1s_pct, cuts_first_3s, words_per_caption, caps_pct, words_per_minute, loudness_lufs}." },
                "execute_real": bool_prop("Real render refused unsupported with named blocker (weights/consent/licence/generation/external app); default false = plan only."),
            }), &["id", "path", "duration_ms", "scene_scores", "words_said", "words_shown", "sound_color"]),
        rf("whisperx", "WhisperX word-timestamp + diarization (Rust-form workflow shape, NOT a port of m-bain/whisperX's code; BSD-2-Clause): load audio -> VAD intervals (caller-measured) -> segments from a real ASR engine elsewhere -> forced alignment (or --no_align, segment-level rough timing) -> optional diarization (gated on token + agreement) -> deliver -> export SRT/VTT/JSON. transcribe stays unsupported (no engine, no weights); fa word timings are refused not_measured until the listed HF candidate is tested on real Persian speech.", json!({
                "audio_path": str_prop("Audio path."),
                "audio_duration_ms": num_prop("Audio duration in ms."),
                "language": str_prop("Language code (e.g. en, fa)."),
                "no_align": bool_prop("If true, skip forced alignment (segment-level rough timing only)."),
                "asr_model": str_prop("Optional ASR model name, recorded as data (absent: large-v2)."),
                "batch_size": num_prop("Optional batch size."),
                "interleaved_context": bool_prop("Optional --interleaved_context flag."),
                "vad": arr_prop("Caller-measured VAD speech intervals [{start_ms, end_ms}] (sorted, non-overlapping)."),
                "segments": arr_prop("Segments from a real ASR engine [{start_ms, end_ms, text, words? [{text, start_ms?, end_ms?, speaker?}], language}] inside one VAD interval."),
                "align_model": { "type": "object", "description": "Optional local alignment model {language, model_path, verified} — verified is the caller's attestation of a real test on real speech; Ali Studio never sets it." },
                "diarize": { "type": "object", "description": "Optional diarization {gate {token_present, agreement_accepted}, segments [{start_ms, end_ms, speaker}]}." },
                "export_format": str_prop("Export format: srt | vtt | json."),
                "execute_real": bool_prop("Real render refused unsupported with named blocker (weights/consent/licence/generation/external app); default false = plan only."),
            }), &["audio_path", "audio_duration_ms", "language", "vad", "segments", "export_format"]),
        rf("hyperframes", "HyperFrames HTML-to-video (Rust-form workflow shape, NOT a port of heygen-com/hyperframes' code; Apache-2.0): brief -> HTML composition with data-* timing -> seek adapters -> lint -> preview -> frame check -> review (7 axes, bar 8/10) -> Lane A render plan -> deliver. Wall-clock animation and render-time CDN fetches are refused by lint as input errors; cloud/Lambda render, Studio Pro and share stay unsupported.", json!({
                "brief": str_prop("Production brief."),
                "composition": { "type": "object", "description": "Composition {id, width, height, duration_s, clips [{kind, start_s, end_s, track, id?, src?, volume?}]}." },
                "adapters": arr_prop("Seek adapters [{kind (gsap|css|lottie|threejs|animejs|waapi|custom), timeline_id?, seekable, fetches_at_render}]."),
                "frame_hashes": arr_prop("Caller-measured frame hashes [[time_s, hash]]."),
                "review": { "type": "object", "description": "Review scores {hook, readability, motion_quality, continuity, rhythm, originality, ending} (1..=10 each)." },
                "design_tokens": { "type": "object", "description": "Optional frame.md design tokens {colors [hex], font_sizes_px, spacing_px, font_family}." },
                "skill": str_prop("Optional skill to route (/hyperframes, /media-use, ...)."),
                "block": str_prop("Optional README-named catalog block to add."),
                "html": str_prop("Composition HTML page for the Lane A render plan."),
                "out": str_prop("Output MP4 for the Lane A render plan."),
                "fps": num_prop("Render frame rate (1..=120)."),
                "measured_s": num_prop("Optional caller-measured output duration in seconds for delivery (absent: not_measured)."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames or real_clips (+real_transitions) or source_path whole; result carries measured real_output."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output MP4 file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
                "real_frames": arr_prop("Caller frame stills [{path, duration_ms}] (execute_real)."),
                "real_clips": arr_prop("Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."),
                "real_transitions": arr_prop("Per-boundary transitions [{kind, duration_ms}] via xfade (execute_real)."),
                "audio_path": str_prop("Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."),
                "real_width": num_prop("Render width (execute_real)."),
                "real_height": num_prop("Render height (execute_real)."),
                "real_vertical": bool_prop("Render vertical 1080x1920 (execute_real)."),
                "real_effects": arr_prop("Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."),
            }), &["brief", "composition", "review", "html", "out", "fps"]),
        rf("shotcut", "Shotcut editing (Rust-form workflow shape, NOT a port of mltframework/shotcut's code; GPL-3.0, original re-expression only): playlist -> multitrack timeline (edit verbs, filter catalog, keyframes as a pure function of time) -> cross-dissolve only -> review (bar 8/10, max 3 rounds) -> export plan (exact ffmpeg command as data) -> CMX3600 EDL -> verify -> deliver. Speed != 1.0, MLT render, GPU effects, wipes and multicam stay unsupported.", json!({
                "name": str_prop("Project name."),
                "fps": num_prop("Timeline frame rate (1..=120)."),
                "playlist": arr_prop("Media playlist [{name, path, duration_ms}]."),
                "tracks": arr_prop("Tracks to add [{kind (video|audio), name}]."),
                "appends": arr_prop("Clips to append [{track, clip {name, source, start_ms, length_ms}}]."),
                "filters": arr_prop("Filters to apply [{track, clip_index, filter {Video|Audio variant}}]."),
                "transitions": arr_prop("Transitions [{kind (CrossDissolve only renders), duration_ms, left_clip}]."),
                "keyframes": arr_prop("Keyframe track [{at_ms, value, easing (Linear|Smoothstep|Other)}]."),
                "keyframe_query_ms": num_prop("Optional frame to query the keyframe track at (ms)."),
                "review_scores": arr_prop("Review scores 0..=10; a pass needs >= 8 and ends the loop."),
                "export_preset": str_prop("Export preset: Reels | Shorts | TikTok | H264Hd | HevcHd | Av1Hd | ProRes422."),
                "export_output": str_prop("Output path for the export plan."),
                "measured": arr_prop("Caller-measured durations for verify [[key, ms]]."),
                "verify_key": str_prop("Optional key to verify against (e.g. \"export\")."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only)."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
            }), &["name", "fps", "export_preset", "export_output"]),
        rf("kdenlive", "Kdenlive editing (Rust-form workflow shape, NOT a port of KDE/kdenlive's code; GPL-3.0, original re-expression only): bin -> proxy plan -> multitrack timeline -> 3-point edit -> effects -> transitions -> SRT subtitles from a caller-supplied transcript -> review (bar 8/10, max 3 rounds) -> render plan -> verify -> deliver. Speed != 1.0, MLT render, wipes, multicam and transcribe stay unsupported (no weights).", json!({
                "name": str_prop("Project name."),
                "fps": num_prop("Timeline frame rate (1..=120)."),
                "bin": arr_prop("Media bin file paths (imported in order)."),
                "proxies": arr_prop("Proxy plans [{source, proxy_size [w, h], original_size [w, h]}]."),
                "tracks": arr_prop("Tracks to add [{kind (video|audio), name}]."),
                "edits": arr_prop("3-point edits [{track, edit {source, kind, source_in_ms, source_out_ms, timeline_at_ms, insert}}]."),
                "clips": arr_prop("Clips to place on the first track [{source, kind, source_in_ms, source_out_ms, timeline_start_ms}]."),
                "effects": arr_prop("Effects [{id, kind (video|audio|color|transform), params [{name, keyframes [[ms, value]]}]}]."),
                "transitions": arr_prop("Transitions [{kind (cross_dissolve|wipe|slide|luma_wipe|composite), start_ms, duration_ms}]."),
                "subtitles": arr_prop("Subtitle lines from a caller-supplied transcript [{start_ms, end_ms, text, timing_measured}]."),
                "review_scores": arr_prop("Review scores 0..=10; a pass needs >= 8 and ends the loop."),
                "export_preset": str_prop("Export preset: reels | shorts | tiktok | custom."),
                "measured_ms": num_prop("Optional caller-measured render duration in ms for delivery (absent: not_measured)."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only)."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
            }), &["name", "fps", "export_preset"]),
        rf("olive", "Olive editing (Rust-form workflow shape, NOT a port of olive-editor/olive's code; GPL-3.0, original re-expression only): media -> timeline -> razor / ripple / slide / slip -> node graph -> audio mix -> review (bar 8/10, max 3 rounds) -> export plan (ffmpeg command as data) -> verify -> deliver. The node graph renders only the flat subset (Read/Transform/Colour/Blend/Text/Watermark); audio and VST stay unsupported.", json!({
                "name": str_prop("Project name."),
                "fps": num_prop("Timeline frame rate (1..=120)."),
                "flow": arr_prop("Node-graph flow [{node_kind (video_input|generator|transform|colour|blend|text|watermark|output), tracks [{clip {name, duration_ms, opacity, scale, audio_gain_db, volume_db}}], audio_mixes [{name, volume_db}]}]."),
                "razor_at_ms": num_prop("Optional razor cut position in ms (creates a new clip id)."),
                "composite": { "type": "object", "description": "Optional composite node {input (node ids), kind (blend|watermark|output), opacity (0.0..=1.0, default 1.0), scale (default 1.0)}." },
                "review_scores": arr_prop("Review scores 0..=10; a pass needs >= 8 and ends the loop."),
                "export_preset": str_prop("Export preset: reels|shorts|tiktok|youtube|square|portrait|gif|webp|mp3|wav."),
                "export_output": str_prop("Output path for the export plan."),
                "measured_ms": num_prop("Optional caller-measured render duration in ms for delivery (absent: not_measured)."),
            "execute_real": {"type": "boolean", "description": "Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames (animation stills {path,duration_ms}) or real_clips ({source,start_ms,end_ms} + real_transitions {kind,duration_ms}, xfade) or source_path rendered whole; result carries real_output measured from file."}, "source_path": {"type": "string", "description": "Caller media path (execute_real)."}, "output_path": {"type": "string", "description": "Output MP4 file (execute_real)."}, "work_dir": {"type": "string", "description": "Scratch/output dir (execute_real)."}, "real_frames": {"type": "array", "description": "Caller frame stills [{path, duration_ms}] (execute_real)."}, "real_clips": {"type": "array", "description": "Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."}, "real_transitions": {"type": "array", "description": "Per-boundary transitions [{kind: cut|cross_dissolve|wipe|slide|fade_black, duration_ms}] via xfade (execute_real)."}, "audio_path": {"type": "string", "description": "Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."}, "real_width": {"type": "number", "description": "Render width (execute_real)."}, "real_height": {"type": "number", "description": "Render height (execute_real)."}, "real_vertical": {"type": "boolean", "description": "Render vertical 1080x1920 (execute_real)."}, "real_effects": {"type": "array", "description": "Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."}}), &["name", "fps", "flow", "export_preset", "export_output"]),
        rf("natron", "Natron compositing (Rust-form workflow shape, NOT a port of NatronGitHub/Natron's code; GPL-2.0, original re-expression only): node graph (Kahn topo order, exactly one Write node) -> keyframe curves (pure function of frame) -> review (bar 8/10, max 3 rounds) -> render plan (ffmpeg mux command as data, or headless Natron -w as data, never executed) -> deliver. OpenFx and keyer nodes stay unsupported.", json!({
                "name": str_prop("Project name."),
                "fps": num_prop("Compositor frame rate (1..=120)."),
                "nodes": arr_prop("Nodes [{kind (read|write|merge|transform|grade|keyer|blur|roto|tracker|text|time_offset|group|openfx:<name>), name}]."),
                "connects": arr_prop("Connections [{from, to, input_index}]."),
                "curves": arr_prop("Keyframe curves [{name, points [[frame, value]], interp (linear|smooth|constant)}]."),
                "curve_query": { "type": "object", "description": "Optional curve query {name, frame}." },
                "review_scores": arr_prop("Review scores 0..=10; a pass needs >= 8 and ends the loop."),
                "render_target": str_prop("Render target: image_sequence | video_file."),
                "render_output": str_prop("Output path for the render plan."),
                "frame_range": arr_prop("Frame range [first, last] (0..=120 fps)."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames or real_clips (+real_transitions) or source_path whole; result carries measured real_output."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output MP4 file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
                "real_frames": arr_prop("Caller frame stills [{path, duration_ms}] (execute_real)."),
                "real_clips": arr_prop("Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."),
                "real_transitions": arr_prop("Per-boundary transitions [{kind, duration_ms}] via xfade (execute_real)."),
                "audio_path": str_prop("Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."),
                "real_width": num_prop("Render width (execute_real)."),
                "real_height": num_prop("Render height (execute_real)."),
                "real_vertical": bool_prop("Render vertical 1080x1920 (execute_real)."),
                "real_effects": arr_prop("Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."),
            }), &["name", "fps", "nodes", "render_target", "render_output", "frame_range"]),
        rf("blender-vse", "Blender VSE editing (Rust-form workflow shape, NOT a port of Blender VSE's code; GPL-3.0, original re-expression only): strips on channels -> soft / hard cut -> effect strips routed (Cross -> cross_dissolve; Transform -> overlay; Text -> overlay drawtext; Color -> render colour clip; speed != 1.0 refused) -> proxy plan -> review (bar 8/10, max 3 rounds) -> render plan -> verify -> deliver.", json!({
                "name": str_prop("Project name."),
                "fps": num_prop("Timeline frame rate (24|25|30|50|60)."),
                "media": arr_prop("Media strips [{name, kind (video|audio|image|scene|text|effect|movie|sound), start_frame, length_frames, path, channel}]."),
                "cuts": arr_prop("Cuts [{strip_id, frame, hard}]."),
                "effects": arr_prop("Effect strips [{kind (cross|transform|text|color|gamma_cross|wipe|add|subtract|multiply|alpha_over|alpha_under|over_drop|glow|gaussian_blur|multicam|compositor|speed), start_frame, length_frames, channel, factor}]."),
                "proxies": arr_prop("Proxy plans [{strip_id, percent (25|50|100)}]."),
                "review_scores": arr_prop("Review scores 0..=10; a pass needs >= 8 and ends the loop."),
                "render": { "type": "object", "description": "Render settings {first_frame, last_frame, output, crf (18), audio_kbps (192)}." },
                "measured_ms": num_prop("Optional caller-measured render duration in ms for delivery (absent: not_measured)."),
            "execute_real": {"type": "boolean", "description": "Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames (animation stills {path,duration_ms}) or real_clips ({source,start_ms,end_ms} + real_transitions {kind,duration_ms}, xfade) or source_path rendered whole; result carries real_output measured from file."}, "source_path": {"type": "string", "description": "Caller media path (execute_real)."}, "output_path": {"type": "string", "description": "Output MP4 file (execute_real)."}, "work_dir": {"type": "string", "description": "Scratch/output dir (execute_real)."}, "real_frames": {"type": "array", "description": "Caller frame stills [{path, duration_ms}] (execute_real)."}, "real_clips": {"type": "array", "description": "Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."}, "real_transitions": {"type": "array", "description": "Per-boundary transitions [{kind: cut|cross_dissolve|wipe|slide|fade_black, duration_ms}] via xfade (execute_real)."}, "audio_path": {"type": "string", "description": "Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."}, "real_width": {"type": "number", "description": "Render width (execute_real)."}, "real_height": {"type": "number", "description": "Render height (execute_real)."}, "real_vertical": {"type": "boolean", "description": "Render vertical 1080x1920 (execute_real)."}, "real_effects": {"type": "array", "description": "Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."}}), &["name", "fps", "media", "render"]),
        rf("obs", "OBS Studio recording shape (Rust-form workflow shape, NOT a port of obsproject/obs-studio's code; GPL-2.0, original re-expression only): scene collection -> sources -> filter chain -> session (Studio Mode, preview, transition, hotkeys, replay buffer) -> recording plan -> verify -> stream plan recorded as refused. execute_real=true records ONE live-source scene (display/webcam/audio_in, or display+audio_in / webcam+audio_in) via Ali Studio's own ffmpeg capture (not OBS), consent-gated and duration-limited; file/composite scenes refuse unsupported (never mislabelled as a recording); streaming stays refused.", json!({
                "name": str_prop("Session name."),
                "canvas_width": num_prop("Canvas width in pixels."),
                "canvas_height": num_prop("Canvas height in pixels."),
                "scenes": arr_prop("Scenes [{name, sources [{name, kind (display|window|game|webcam|image|media|browser|text|colour|audio_in|audio_out|scene:<name>), full_frame, x, y, w, h, input, volume_db}]}]."),
                "video_filters": arr_prop("Video filters [{kind (chroma_key|color_correction|image_mask|crop_pad|scroll|sharpen|lut), ...}]."),
                "audio_filters": arr_prop("Audio filters [{kind (noise_suppression|noise_gate|gain|compressor|limiter|vst), ...}]."),
                "preview_scene": str_prop("Optional preview/program scene name."),
                "transition": { "type": "object", "description": "Transition {kind: cut|fade|swipe|slide|stinger|luma_wipe, ms}." },
                "hotkeys": arr_prop("Hotkeys [[keys, action], ...]."),
                "replay_buffer_s": num_prop("Optional replay buffer length in seconds."),
                "record": { "type": "object", "description": "Recording {output, duration_ms, fps, consent, device, audio_device}. execute_real requires duration_ms and consent=true (re-checked in core)." },
                "stream": { "type": "object", "description": "Optional stream plan {service, url} (always refused: streaming is unsupported)." },
                "measured_ms": num_prop("Optional caller-measured recording duration in ms for plan verification."),
                "execute_real": bool_prop("True = really capture the live-source program scene via ffmpeg (consent+duration in record); default false = plan only."),
            }), &["name", "canvas_width", "canvas_height", "scenes"]),
        rf("openshot", "OpenShot editing (Rust-form workflow shape, NOT a port of OpenShot's code; GPL-3.0, original re-expression only): media -> frame-accurate razor cuts -> curve-based keyframes (Bezier) -> effects -> titles + SRT subtitles -> review (bar 8/10, max 3 rounds) -> export plan (ffmpeg command as data) -> audio mix plan -> deliver. Speed != 1.0, chroma key, 3D animated titles and hardware encoding stay unsupported; transcribe stays unsupported (no weights).", json!({
                "name": str_prop("Project name."),
                "fps": num_prop("Timeline frame rate (1..=120)."),
                "media": arr_prop("Media to import [{source, duration_ms}]."),
                "clips": arr_prop("Clips [{track, source, start_ms, end_ms, source_in_ms, speed, rotation_deg, scale}]."),
                "splits": arr_prop("Razor cuts [{clip_id, at_ms}]."),
                "keyframes": arr_prop("Keyframe tracks [{name, points [[ms, value, interp (linear|smooth|bezier)]]}]."),
                "keyframe_query": { "type": "object", "description": "Optional keyframe query {track, at_ms}." },
                "transitions": arr_prop("Transitions [{kind (cross_dissolve|wipe|fade|iris|mask), from_clip, to_clip, duration_ms}]."),
                "effects": arr_prop("Effects [{kind (brightness|contrast|gamma|hue|saturation|greyscale|chroma_key|blur|sharpen|pixelate|wave), params [[name, value]]}]."),
                "titles": arr_prop("Titles [{kind (text|svg|scrolling_credits|animated_3d), text, start_ms, end_ms}]."),
                "subtitles": arr_prop("Subtitle lines [{start_ms, end_ms, text}]."),
                "review_scores": arr_prop("Review scores 0..=10; a pass needs >= 8 and ends the loop."),
                "export_preset": str_prop("Export preset: reels|shorts|tiktok|youtube|square|portrait|gif|webp|mp3|wav."),
                "export_output": str_prop("Output path for the export plan."),
                "music": { "type": "object", "description": "Optional music for the audio mix plan {path, volume}." },
                "measured_ms": num_prop("Optional caller-measured export duration in ms for delivery (absent: not_measured)."),
            "execute_real": {"type": "boolean", "description": "Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames (animation stills {path,duration_ms}) or real_clips ({source,start_ms,end_ms} + real_transitions {kind,duration_ms}, xfade) or source_path rendered whole; result carries real_output measured from file."}, "source_path": {"type": "string", "description": "Caller media path (execute_real)."}, "output_path": {"type": "string", "description": "Output MP4 file (execute_real)."}, "work_dir": {"type": "string", "description": "Scratch/output dir (execute_real)."}, "real_frames": {"type": "array", "description": "Caller frame stills [{path, duration_ms}] (execute_real)."}, "real_clips": {"type": "array", "description": "Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."}, "real_transitions": {"type": "array", "description": "Per-boundary transitions [{kind: cut|cross_dissolve|wipe|slide|fade_black, duration_ms}] via xfade (execute_real)."}, "audio_path": {"type": "string", "description": "Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."}, "real_width": {"type": "number", "description": "Render width (execute_real)."}, "real_height": {"type": "number", "description": "Render height (execute_real)."}, "real_vertical": {"type": "boolean", "description": "Render vertical 1080x1920 (execute_real)."}, "real_effects": {"type": "array", "description": "Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."}}), &["name", "fps", "export_preset", "export_output"]),
        rf("flowblade", "Flowblade editing (Rust-form workflow shape, NOT a port of jliljebl/flowblade's code; GPL-3.0, original re-expression only): insert editing (Insert / Overwrite / Append / Lift) -> Range Log -> compositors (19 blend modes) / wipes / filters (catalog as data) -> batch queue -> review (bar 8/10, max 3 rounds) -> render plan (ffmpeg argv as data, never executed) -> deliver. MLT render, GPU encoding, generators and G'Mic stay unsupported.", json!({
                "name": str_prop("Project name."),
                "fps": num_prop("Timeline frame rate."),
                "media": arr_prop("Media clips [{id, path, duration_ms}]."),
                "tracks": arr_prop("Tracks [{name, is_video}]."),
                "places": arr_prop("Clips to place [{track, clip_id, method (insert|overwrite|append|lift), start_ms}]."),
                "range_log": arr_prop("Range Log entries [{clip_id, in_ms, out_ms, label}]."),
                "compositors": arr_prop("Compositors [{source_track, target_track, start_ms, end_ms, blend, scale_keyframes [[ms, value]]}]."),
                "wipes": arr_prop("Pattern wipes [{id, duration_ms}]."),
                "filters": arr_prop("Filters [{family (image|audio), name, category, start_ms, end_ms}]."),
                "batch": arr_prop("Batch items [{name, start_ms, end_ms, output}]."),
                "review_scores": arr_prop("Review scores 0..=10; a pass needs >= 8 and ends the loop."),
                "render": { "type": "object", "description": "Render plan {output, width, height}." },
                "measured_ms": num_prop("Optional caller-measured render duration in ms for delivery (absent: not_measured)."),
            "execute_real": {"type": "boolean", "description": "Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames (animation stills {path,duration_ms}) or real_clips ({source,start_ms,end_ms} + real_transitions {kind,duration_ms}, xfade) or source_path rendered whole; result carries real_output measured from file."}, "source_path": {"type": "string", "description": "Caller media path (execute_real)."}, "output_path": {"type": "string", "description": "Output MP4 file (execute_real)."}, "work_dir": {"type": "string", "description": "Scratch/output dir (execute_real)."}, "real_frames": {"type": "array", "description": "Caller frame stills [{path, duration_ms}] (execute_real)."}, "real_clips": {"type": "array", "description": "Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."}, "real_transitions": {"type": "array", "description": "Per-boundary transitions [{kind: cut|cross_dissolve|wipe|slide|fade_black, duration_ms}] via xfade (execute_real)."}, "audio_path": {"type": "string", "description": "Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."}, "real_width": {"type": "number", "description": "Render width (execute_real)."}, "real_height": {"type": "number", "description": "Render height (execute_real)."}, "real_vertical": {"type": "boolean", "description": "Render vertical 1080x1920 (execute_real)."}, "real_effects": {"type": "array", "description": "Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."}}), &["name", "fps", "media", "render"]),
        rf("pitivi", "Pitivi editing (Rust-form workflow shape, NOT a port of Pitivi's code; LGPL-2.1, original re-expression only): media -> layers -> linked clips -> magnetic snap -> frame-exact split -> transitions (CrossDissolve only renders) -> titles -> Ken Burns -> audio curves -> review (bar 8/10, max 3 rounds) -> render preset -> render plan (steps as data) -> verify -> deliver. Object tracking, beat detection, auto-align, nested timelines and GES render stay unsupported.", json!({
                "name": str_prop("Project name."),
                "fps": num_prop("Timeline frame rate (e.g. 30.0)."),
                "media": arr_prop("Media paths for the library."),
                "layers": arr_prop("Layers [{id, kind (video|audio)}]."),
                "clips": arr_prop("Clips [{layer, id, kind (video|audio|solid_colour|image), source, start_ms, duration_ms, link_to}]."),
                "splits": arr_prop("Splits [{layer, clip_id, at_ms}]."),
                "ripple_trims": arr_prop("Ripple trims [{layer, clip_id, new_duration_ms}]."),
                "roll_trims": arr_prop("Roll trims [{layer, first_clip_id, delta_ms}]."),
                "transitions": arr_prop("Transitions [{layer, kind (cross_dissolve|smpte_wipe|other), duration_ms, from_clip, to_clip}]."),
                "titles": arr_prop("Titles [{id, text, start_ms, duration_ms}]."),
                "ken_burns": arr_prop("Ken Burns [{clip_id, start_scale, end_scale, duration_ms}]."),
                "audio_curves": arr_prop("Audio curves [{kind (fade_in|fade_out), clip_id, ms, end_ms}]."),
                "review_scores": arr_prop("Review scores 0..=10; a pass needs >= 8 and ends the loop."),
                "preset": str_prop("Render preset: reels | shorts | hd_1080p."),
                "measured_ms": num_prop("Optional caller-measured render duration in ms for delivery (absent: not_measured)."),
            "execute_real": {"type": "boolean", "description": "Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames (animation stills {path,duration_ms}) or real_clips ({source,start_ms,end_ms} + real_transitions {kind,duration_ms}, xfade) or source_path rendered whole; result carries real_output measured from file."}, "source_path": {"type": "string", "description": "Caller media path (execute_real)."}, "output_path": {"type": "string", "description": "Output MP4 file (execute_real)."}, "work_dir": {"type": "string", "description": "Scratch/output dir (execute_real)."}, "real_frames": {"type": "array", "description": "Caller frame stills [{path, duration_ms}] (execute_real)."}, "real_clips": {"type": "array", "description": "Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."}, "real_transitions": {"type": "array", "description": "Per-boundary transitions [{kind: cut|cross_dissolve|wipe|slide|fade_black, duration_ms}] via xfade (execute_real)."}, "audio_path": {"type": "string", "description": "Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."}, "real_width": {"type": "number", "description": "Render width (execute_real)."}, "real_height": {"type": "number", "description": "Render height (execute_real)."}, "real_vertical": {"type": "boolean", "description": "Render vertical 1080x1920 (execute_real)."}, "real_effects": {"type": "array", "description": "Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."}}), &["name", "fps", "preset"]),
        rf("motion", "Motion animation (Rust-form workflow shape, NOT a port of motiondivision/motion's code; MIT core): paused timeline, springs time-integrated at 240 Hz, seek contract controls.time = frame / fps -> frame check -> review (bar 8/10, max 3 rounds) -> render plan -> seek -> deliver. Wall-clock loops, Date.now(), unseeded randomness and network fetches at render time are refused input by SceneSpec validation; Motion+ stays unsupported.", json!({
                "brief": str_prop("Scene brief."),
                "scene": { "type": "object", "description": "Scene input {width, height, fps, duration_ms, source, assets [bare filenames]}." },
                "segments": arr_prop("Timeline segments [{subject, property, keyframes [{at_ms, value}], transition, at, stagger_ms, duration_ms}]."),
                "labels": arr_prop("Timeline labels [[name, at_s]]."),
                "duration_ms": num_prop("Optional explicit timeline duration (s); absent: computed."),
                "frames_checked": num_prop("Caller-measured frame count from a probe render."),
                "frames_differing": num_prop("Caller-measured count of differing frames."),
                "review_score": num_prop("Review score 0..=10 (pass needs >= 8)."),
                "seek_frame": num_prop("Optional frame to seek to (for the seek contract check)."),
            "execute_real": {"type": "boolean", "description": "Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames (animation stills {path,duration_ms}) or real_clips ({source,start_ms,end_ms} + real_transitions {kind,duration_ms}, xfade) or source_path rendered whole; result carries real_output measured from file."}, "source_path": {"type": "string", "description": "Caller media path (execute_real)."}, "output_path": {"type": "string", "description": "Output MP4 file (execute_real)."}, "work_dir": {"type": "string", "description": "Scratch/output dir (execute_real)."}, "real_frames": {"type": "array", "description": "Caller frame stills [{path, duration_ms}] (execute_real)."}, "real_clips": {"type": "array", "description": "Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."}, "real_transitions": {"type": "array", "description": "Per-boundary transitions [{kind: cut|cross_dissolve|wipe|slide|fade_black, duration_ms}] via xfade (execute_real)."}, "audio_path": {"type": "string", "description": "Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."}, "real_width": {"type": "number", "description": "Render width (execute_real)."}, "real_height": {"type": "number", "description": "Render height (execute_real)."}, "real_vertical": {"type": "boolean", "description": "Render vertical 1080x1920 (execute_real)."}, "real_effects": {"type": "array", "description": "Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."}}), &["brief", "scene", "segments", "frames_checked", "frames_differing", "review_score"]),
        rf("lottie-render", "Lottie player render (Rust-form workflow shape, NOT a port of airbnb/lottie-web's code; MIT): load a Lottie JSON -> seekable player (goToAndStop, light build only) -> frame check on caller-measured frames -> Lane A render plan -> review (bar 8/10, max 3 rounds) -> deliver. The full build is refused unsupported (it contains one eval(, the light build zero); expressions and remote assets are refused; a frame check whose measurements do not match the plan delivers nothing.", json!({
                "json_text": str_prop("Raw Lottie JSON text (scanned for expressions / remote assets)."),
                "renderer": str_prop("Renderer: svg | canvas | html."),
                "output": str_prop("Output path for the Lane A render plan."),
                "frame_pattern": str_prop("Frame file pattern for the render plan (e.g. \"frame_%04d.png\")."),
                "measured_frames": num_prop("Caller-measured frame count from a probe render."),
                "measured_duration_ms": num_prop("Caller-measured output duration in ms."),
                "review_score": num_prop("Review score 0..=10 (pass needs >= 8)."),
            "execute_real": {"type": "boolean", "description": "Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames (animation stills {path,duration_ms}) or real_clips ({source,start_ms,end_ms} + real_transitions {kind,duration_ms}, xfade) or source_path rendered whole; result carries real_output measured from file."}, "source_path": {"type": "string", "description": "Caller media path (execute_real)."}, "output_path": {"type": "string", "description": "Output MP4 file (execute_real)."}, "work_dir": {"type": "string", "description": "Scratch/output dir (execute_real)."}, "real_frames": {"type": "array", "description": "Caller frame stills [{path, duration_ms}] (execute_real)."}, "real_clips": {"type": "array", "description": "Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."}, "real_transitions": {"type": "array", "description": "Per-boundary transitions [{kind: cut|cross_dissolve|wipe|slide|fade_black, duration_ms}] via xfade (execute_real)."}, "audio_path": {"type": "string", "description": "Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."}, "real_width": {"type": "number", "description": "Render width (execute_real)."}, "real_height": {"type": "number", "description": "Render height (execute_real)."}, "real_vertical": {"type": "boolean", "description": "Render vertical 1080x1920 (execute_real)."}, "real_effects": {"type": "array", "description": "Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."}}), &["json_text", "renderer", "output", "frame_pattern", "measured_frames", "measured_duration_ms", "review_score"]),
        rf("threejs", "Three.js skills (Rust-form workflow shape, NOT a port of CloudAI-X/threejs-skills' code; MIT): 13 skills as data -> seekable scene spec (three@0.186, vendored locally) -> source scan for wall-clock patterns -> frame check on caller-measured frames -> Lane A render plan -> review (bar 8/10, max 3 rounds) -> deliver. The real WebGL2 render stays in the work dir (no GPU / SwiftShader here); the crate produces the plan only.", json!({
                "scene": { "type": "object", "description": "Scene input {name, duration_ms, fps, width, height, camera {kind, position, look_at}, lights, meshes, assets}." },
                "source": str_prop("Scene source text, scanned for wall-clock patterns."),
                "frame_check": { "type": "object", "description": "Frame check {expected_frames, actual_frames?, draw_calls?, triangles?, geometries?, textures?}." },
                "output": str_prop("Output path for the Lane A render plan."),
                "review_scores": arr_prop("Review scores 0..=10; a pass needs >= 8 and ends the loop."),
                "refusals": arr_prop("Refusals to record (e.g. \"live user\", \"WebGPU\")."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames or real_clips (+real_transitions) or source_path whole; result carries measured real_output."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output MP4 file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
                "real_frames": arr_prop("Caller frame stills [{path, duration_ms}] (execute_real)."),
                "real_clips": arr_prop("Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."),
                "real_transitions": arr_prop("Per-boundary transitions [{kind, duration_ms}] via xfade (execute_real)."),
                "audio_path": str_prop("Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."),
                "real_width": num_prop("Render width (execute_real)."),
                "real_height": num_prop("Render height (execute_real)."),
                "real_vertical": bool_prop("Render vertical 1080x1920 (execute_real)."),
                "real_effects": arr_prop("Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."),
            }), &["scene", "source", "frame_check", "output"]),
        rf("manim", "Manim Community Edition (Rust-form workflow shape, NOT a port of Manim's Python code; MIT): Scene -> construct (play / wait) -> review (bar 8/10, max 3 rounds) -> Lane A render plan (exact ffmpeg command as data) -> deliver, verified only from a caller-supplied measurement. Tex / MathTex and 3-D / OpenGL stay Unsupported (no TeX, no GPU here).", json!({
                "scene": { "type": "object", "description": "Scene {name, spec kinds (circle/square/rectangle/line/polygon/arrow/text/tex/mathtex/axes/valuetracker/group/threed), steps (create/fadein/fadeout/write/growfrompoint/growfromcenter/indicate/flash/rotate/transform/wait), quality (low|medium|high|production), renderer (cairo|opengl)}." },
                "output": str_prop("Output path for the Lane A render plan."),
                "review_scores": arr_prop("Review scores 0..=10; a pass needs >= 8 and ends the loop."),
                "measured_duration_ms": num_prop("Caller-measured output duration in ms (deliver needs this)."),
            "execute_real": {"type": "boolean", "description": "Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames (animation stills {path,duration_ms}) or real_clips ({source,start_ms,end_ms} + real_transitions {kind,duration_ms}, xfade) or source_path rendered whole; result carries real_output measured from file."}, "source_path": {"type": "string", "description": "Caller media path (execute_real)."}, "output_path": {"type": "string", "description": "Output MP4 file (execute_real)."}, "work_dir": {"type": "string", "description": "Scratch/output dir (execute_real)."}, "real_frames": {"type": "array", "description": "Caller frame stills [{path, duration_ms}] (execute_real)."}, "real_clips": {"type": "array", "description": "Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."}, "real_transitions": {"type": "array", "description": "Per-boundary transitions [{kind: cut|cross_dissolve|wipe|slide|fade_black, duration_ms}] via xfade (execute_real)."}, "audio_path": {"type": "string", "description": "Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."}, "real_width": {"type": "number", "description": "Render width (execute_real)."}, "real_height": {"type": "number", "description": "Render height (execute_real)."}, "real_vertical": {"type": "boolean", "description": "Render vertical 1080x1920 (execute_real)."}, "real_effects": {"type": "array", "description": "Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."}}), &["scene"]),
        rf("animejs", "Anime.js v5 (Rust-form workflow shape, NOT a port of juliangarnier/anime's code; MIT): tweens (31 easings, stagger, loops) on a timeline, every value a pure function of frame -> frame check -> Lane A render plan -> deliver. Wall-clock playback, draggable, scroll observers and live randomness stay Unsupported.", json!({
                "timeline": { "type": "object", "description": "Timeline {duration_ms, fps, width, height, tweens, labels, stagger}." },
                "probe": { "type": "object", "description": "Seek probe {target, property, at_frame} — one value read back from the plan." },
                "measured_frames": num_prop("Caller-measured frame count from a probe render."),
                "measured_duration_ms": num_prop("Caller-measured output duration in ms."),
                "review_scores": arr_prop("Review scores 0..=10; a pass needs >= 8 and ends the loop."),
            "execute_real": {"type": "boolean", "description": "Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames (animation stills {path,duration_ms}) or real_clips ({source,start_ms,end_ms} + real_transitions {kind,duration_ms}, xfade) or source_path rendered whole; result carries real_output measured from file."}, "source_path": {"type": "string", "description": "Caller media path (execute_real)."}, "output_path": {"type": "string", "description": "Output MP4 file (execute_real)."}, "work_dir": {"type": "string", "description": "Scratch/output dir (execute_real)."}, "real_frames": {"type": "array", "description": "Caller frame stills [{path, duration_ms}] (execute_real)."}, "real_clips": {"type": "array", "description": "Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."}, "real_transitions": {"type": "array", "description": "Per-boundary transitions [{kind: cut|cross_dissolve|wipe|slide|fade_black, duration_ms}] via xfade (execute_real)."}, "audio_path": {"type": "string", "description": "Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."}, "real_width": {"type": "number", "description": "Render width (execute_real)."}, "real_height": {"type": "number", "description": "Render height (execute_real)."}, "real_vertical": {"type": "boolean", "description": "Render vertical 1080x1920 (execute_real)."}, "real_effects": {"type": "array", "description": "Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."}}), &["timeline"]),
        rf("rive", "Rive runtime (Rust-form workflow shape, NOT a port of rive-app/rive-runtime's C++ code; MIT): artboard + state machine driven by an ahead-of-time input schedule, a pure function of frame -> frame check -> Lane A render plan -> review -> deliver. Live inputs, .riv decoding and GPU vector rendering stay Unsupported.", json!({
                "artboard": { "type": "object", "description": "Artboard {name, width, height, fps, states, transitions, inputs}." },
                "schedule": { "type": "array", "description": "Input schedule keyframes {at_ms, inputs {trigger|number|boolean}} — frozen ahead of time." },
                "output": str_prop("Output path for the Lane A render plan."),
                "review_scores": arr_prop("Review scores 0..=10; a pass needs >= 8 and ends the loop."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames or real_clips (+real_transitions) or source_path whole; result carries measured real_output."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output MP4 file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
                "real_frames": arr_prop("Caller frame stills [{path, duration_ms}] (execute_real)."),
                "real_clips": arr_prop("Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."),
                "real_transitions": arr_prop("Per-boundary transitions [{kind, duration_ms}] via xfade (execute_real)."),
                "audio_path": str_prop("Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."),
                "real_width": num_prop("Render width (execute_real)."),
                "real_height": num_prop("Render height (execute_real)."),
                "real_vertical": bool_prop("Render vertical 1080x1920 (execute_real)."),
                "real_effects": arr_prop("Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."),
            }), &["artboard", "schedule"]),
        rf("kokoro-tts", "Kokoro-82M (Rust-form workflow shape, NOT a port of hexgrad/kokoro's Python code; Apache-2.0 code + weights): text -> chunks -> synthesis plan -> audio plan (24 kHz mono, mix under video at -14 LUFS). synthesize() stays Unsupported (no ~325 MB weights downloaded, no model runs); Persian (fa) is refused Input (Kokoro has no fa language).", json!({
                "text": str_prop("Text to plan TTS for (blank lines split chunks)."),
                "lang": str_prop("Language code (e.g. \"en-us\", \"en-gb\", \"ja\"). \"fa\" is refused."),
                "voice": str_prop("Voice id, e.g. \"af_heart\"; must belong to the language."),
                "speed": num_prop("Speaking speed multiplier (default 1.0)."),
                "volume": num_prop("Volume 0..=1 (default 0.5)."),
                "measured_duration_ms": num_prop("Caller-measured audio duration in ms."),
                "execute_real": bool_prop("Real render refused unsupported with named blocker (weights/consent/licence/generation/external app); default false = plan only."),
            }), &["text"]),
        rf("diffusion-editor", "diffusionstudio/editor (Rust-form workflow shape, NOT a port of diffusionstudio/editor's code; MPL-2.0): open a JSX stage/scene project -> canvas write-back edits -> structural check -> review (bar 8/10, max 3 rounds) -> export plan (container-codec swap rules) -> deliver. The running app, transcribe, generate / job, listen, segment and fonts stay Unsupported.", json!({
                "scenes": { "type": "array", "description": "Scenes [{id, elements [{id, kind (video|image|text|audio|caption|rect|ellipse|group|html|adjustmentlayer), start_s, end_s}]}]." },
                "edits": { "type": "array", "description": "Edits [{scene_id, element_id, start_s, end_s}] — canvas write-back." },
                "route_tool": str_prop("Optional tool name to route (7 of 18 route to Ali Studio ops; the rest are refused)."),
                "export": { "type": "object", "description": "Export {container (Mp4|WebM|Mov), video_codec, audio_codec, width, height, fps, bitrate}." },
                "review_scores": arr_prop("Review scores 0..=10; a pass needs >= 8 and ends the loop."),
                "measured_duration_s": num_prop("Caller-measured output duration in seconds."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames or real_clips (+real_transitions) or source_path whole; result carries measured real_output."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output MP4 file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
                "real_frames": arr_prop("Caller frame stills [{path, duration_ms}] (execute_real)."),
                "real_clips": arr_prop("Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."),
                "real_transitions": arr_prop("Per-boundary transitions [{kind, duration_ms}] via xfade (execute_real)."),
                "audio_path": str_prop("Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."),
                "real_width": num_prop("Render width (execute_real)."),
                "real_height": num_prop("Render height (execute_real)."),
                "real_vertical": bool_prop("Render vertical 1080x1920 (execute_real)."),
                "real_effects": arr_prop("Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."),
            }), &["scenes"]),
        rf("opencut", "OpenCut (Rust-form workflow shape, NOT a port of OpenCut's code; MIT): project -> media import -> multitrack timeline edit (split/trim/ripple, text overlays, cross-dissolve transitions) -> review (bar 8/10, max 3 rounds) -> export plan (reels/shorts/tiktok) -> deliver. Plugins are declarations routed to Ali Studio ops or refused. Transcribe and AI generation (paid fal.ai) stay Unsupported; speed != 1.0 stays Unsupported; transitions render via xfade when execute_real.", json!({
                "name": str_prop("Project name."),
                "clips": { "type": "array", "description": "Video clips [{id, source, start_ms, end_ms}]." },
                "texts": { "type": "array", "description": "Text overlays [{text, start_ms, end_ms}]." },
                "transitions": { "type": "array", "description": "Transitions [{from, to, kind (cross_dissolve|wipe|fade_to_black|slide), duration_ms}] — cross_dissolve|wipe|fade_to_black|slide render via xfade when execute_real." },
                "split": { "type": "object", "description": "Split {clip_id, at_ms} — applied before ripple-trim." },
                "ripple_trim_end": { "type": "object", "description": "Ripple-trim {clip_id, new_end_ms} — shortens the clip and shifts later clips left." },
                "plugins": { "type": "array", "description": "Plugin declarations [{id, name, capabilities (timeline_edit|text|transition|export|transcribe|generate|colour_grade)}] — routed to Ali Studio ops or refused, never executed." },
                "review_score": num_prop("Review score 0..=10; a pass needs >= 8."),
                "preset": str_prop("Export preset: reels|shorts|tiktok|youtube|square|portrait|gif|webp|mp3|wav."),
                "measured_ms": num_prop("Caller-measured export duration in ms (absent: not_measured)."),
                "execute_real": bool_prop("Opt-in real render via ffmpeg (default false = plan only)."),
                "source_path": str_prop("Caller media path (execute_real)."),
                "output_path": str_prop("Output file (execute_real)."),
                "work_dir": str_prop("Scratch/output dir (execute_real)."),
            }), &["name", "clips", "review_score", "preset"]),
        rf("vsdc", "VSDC (Rust-form workflow shape, NOT a port of VSDC's code; proprietary): free-placement layered scene -> style -> review (bar 8/10, max 3 rounds) -> export plan (reels/shorts/tiktok) -> deliver. Rendering/compositing, chroma key, masking, tracking, stabilisation and transcribe stay Unsupported.", json!({"canvas": {"type": "object", "description": "Request field canvas (see demo spec)."}, "measured_ms": {"type": "number", "description": "Request field measured_ms (see demo spec)."}, "media_count": {"type": "number", "description": "Request field media_count (see demo spec)."}, "objects": {"type": "array", "description": "Request field objects (see demo spec)."}, "preset": {"type": "string", "description": "Request field preset (see demo spec)."}, "review_scores": {"type": "array", "description": "Request field review_scores (see demo spec)."}, "sample_frame": {"type": "number", "description": "Request field sample_frame (see demo spec)."}, "execute_real": {"type": "boolean", "description": "Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames (animation stills {path,duration_ms}) or real_clips ({source,start_ms,end_ms} + real_transitions {kind,duration_ms}, xfade) or source_path rendered whole; result carries real_output measured from file."}, "source_path": {"type": "string", "description": "Caller media path (execute_real)."}, "output_path": {"type": "string", "description": "Output MP4 file (execute_real)."}, "work_dir": {"type": "string", "description": "Scratch/output dir (execute_real)."}, "real_frames": {"type": "array", "description": "Caller frame stills [{path, duration_ms}] (execute_real)."}, "real_clips": {"type": "array", "description": "Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."}, "real_transitions": {"type": "array", "description": "Per-boundary transitions [{kind: cut|cross_dissolve|wipe|slide|fade_black, duration_ms}] via xfade (execute_real)."}, "audio_path": {"type": "string", "description": "Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."}, "real_width": {"type": "number", "description": "Render width (execute_real)."}, "real_height": {"type": "number", "description": "Render height (execute_real)."}, "real_vertical": {"type": "boolean", "description": "Render vertical 1080x1920 (execute_real)."}, "real_effects": {"type": "array", "description": "Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."}}), &[]),
        rf("davinci-resolve", "DaVinci Resolve application workflow (Rust-form workflow shape, NOT a port of Resolve's code; proprietary; beside resolve-adapter): pages media/photo/cut/edit/fusion/color/fairlight/deliver, colour node graph, Fusion graph, Fairlight mix plan, deliver queue -> review -> deliver. Rendering, Neural Engine tools, HDR, scripting, .drp import and transcribe stay Unsupported.", json!({"appends": {"type": "array", "description": "Request field appends (see demo spec)."}, "audio_tracks": {"type": "number", "description": "Request field audio_tracks (see demo spec)."}, "clips": {"type": "array", "description": "Request field clips (see demo spec)."}, "color": {"type": "string", "description": "Request field color (see demo spec)."}, "fusion": {"type": "array", "description": "Request field fusion (see demo spec)."}, "fusion_frame": {"type": "number", "description": "Request field fusion_frame (see demo spec)."}, "loudness_target_lufs": {"type": "number", "description": "Request field loudness_target_lufs (see demo spec)."}, "measured_ms": {"type": "number", "description": "Request field measured_ms (see demo spec)."}, "name": {"type": "string", "description": "Request field name (see demo spec)."}, "output": {"type": "string", "description": "Request field output (see demo spec)."}, "preset": {"type": "string", "description": "Request field preset (see demo spec)."}, "review_scores": {"type": "array", "description": "Request field review_scores (see demo spec)."}, "execute_real": {"type": "boolean", "description": "Opt-in real render via ffmpeg (default false = plan only)."}, "source_path": {"type": "string", "description": "Caller media path (execute_real)."}, "output_path": {"type": "string", "description": "Output file (execute_real)."}, "work_dir": {"type": "string", "description": "Scratch/output dir (execute_real)."}, "real_effects": {"type": "array", "description": "Validated render effects [{kind, ...params}] applied after the colour approximation (execute_real)."}, "color_approx": {"type": "boolean", "description": "Apply labelled ffmpeg approximation of the colour graph in execute_real (default true)."}}), &[]),
        rf("avid", "Avid Media Composer (Rust-form workflow shape, NOT a port; proprietary): bins/subclips -> sequence trim ops (ripple/roll/slip/slide) -> review -> AAF export plan -> deliver. Rendering, DNxHR/ProRes encode, multicam, plug-ins, AI search and transcribe stay Unsupported.", json!({"bin_name": {"type": "string", "description": "Request field bin_name (see demo spec)."}, "masters": {"type": "array", "description": "Request field masters (see demo spec)."}, "subclips": {"type": "array", "description": "Request field subclips (see demo spec)."}, "search_query": {"type": "string", "description": "Request field search_query (see demo spec)."}, "sequence_name": {"type": "string", "description": "Request field sequence_name (see demo spec)."}, "fps": {"type": "number", "description": "Request field fps (see demo spec)."}, "video_tracks": {"type": "array", "description": "Request field video_tracks (see demo spec)."}, "audio_tracks": {"type": "array", "description": "Request field audio_tracks (see demo spec)."}, "trim": {"type": "object", "description": "Request field trim (see demo spec)."}, "review_scores": {"type": "array", "description": "Request field review_scores (see demo spec)."}, "aaf": {"type": "object", "description": "Request field aaf (see demo spec)."}, "measured_ms": {"type": "number", "description": "Request field measured_ms (see demo spec)."}, "execute_real": {"type": "boolean", "description": "Run real engine stages (probe/scene-detect/silence-trim/caption-from-SRT/loudness/export/verify) on source_path instead of plan-only; delivery measured from exported file."}, "work_dir": {"type": "string", "description": "Scratch dir for real stage artifacts (execute_real)."}, "output_path": {"type": "string", "description": "Final export path (execute_real)."}, "srt_path": {"type": "string", "description": "Caller-supplied SRT for transcript/caption (execute_real)."}, "overlay_text": {"type": "string", "description": "Caller overlay text (execute_real)."}, "execute_real": {"type": "boolean", "description": "Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames (animation stills {path,duration_ms}) or real_clips ({source,start_ms,end_ms} + real_transitions {kind,duration_ms}, xfade) or source_path rendered whole; result carries real_output measured from file."}, "source_path": {"type": "string", "description": "Caller media path (execute_real)."}, "output_path": {"type": "string", "description": "Output MP4 file (execute_real)."}, "work_dir": {"type": "string", "description": "Scratch/output dir (execute_real)."}, "real_frames": {"type": "array", "description": "Caller frame stills [{path, duration_ms}] (execute_real)."}, "real_clips": {"type": "array", "description": "Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."}, "real_transitions": {"type": "array", "description": "Per-boundary transitions [{kind: cut|cross_dissolve|wipe|slide|fade_black, duration_ms}] via xfade (execute_real)."}, "audio_path": {"type": "string", "description": "Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."}, "real_width": {"type": "number", "description": "Render width (execute_real)."}, "real_height": {"type": "number", "description": "Render height (execute_real)."}, "real_vertical": {"type": "boolean", "description": "Render vertical 1080x1920 (execute_real)."}, "real_effects": {"type": "array", "description": "Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."}}), &[]),
        rf("grease-pencil", "Blender Grease Pencil (Rust-form workflow shape, NOT a port; GPL reference only): layers/drawings/strokes, hold keyframes, frame_state pure function of frame -> review -> export plan -> deliver. Rendering, .blend import/export, interpolation/morphing, modifiers and transcribe stay Unsupported.", json!({"end_frame": {"type": "number", "description": "Request field end_frame (see demo spec)."}, "fps": {"type": "number", "description": "Request field fps (see demo spec)."}, "height": {"type": "number", "description": "Request field height (see demo spec)."}, "layers": {"type": "array", "description": "Request field layers (see demo spec)."}, "materials": {"type": "array", "description": "Request field materials (see demo spec)."}, "measured_ms": {"type": "number", "description": "Request field measured_ms (see demo spec)."}, "name": {"type": "string", "description": "Request field name (see demo spec)."}, "preset": {"type": "string", "description": "Request field preset (see demo spec)."}, "review_scores": {"type": "array", "description": "Request field review_scores (see demo spec)."}, "sample_frames": {"type": "array", "description": "Request field sample_frames (see demo spec)."}, "start_frame": {"type": "number", "description": "Request field start_frame (see demo spec)."}, "width": {"type": "number", "description": "Request field width (see demo spec)."}, "execute_real": {"type": "boolean", "description": "Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames (animation stills {path,duration_ms}) or real_clips ({source,start_ms,end_ms} + real_transitions {kind,duration_ms}, xfade) or source_path rendered whole; result carries real_output measured from file."}, "source_path": {"type": "string", "description": "Caller media path (execute_real)."}, "output_path": {"type": "string", "description": "Output MP4 file (execute_real)."}, "work_dir": {"type": "string", "description": "Scratch/output dir (execute_real)."}, "real_frames": {"type": "array", "description": "Caller frame stills [{path, duration_ms}] (execute_real)."}, "real_clips": {"type": "array", "description": "Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."}, "real_transitions": {"type": "array", "description": "Per-boundary transitions [{kind: cut|cross_dissolve|wipe|slide|fade_black, duration_ms}] via xfade (execute_real)."}, "audio_path": {"type": "string", "description": "Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."}, "real_width": {"type": "number", "description": "Render width (execute_real)."}, "real_height": {"type": "number", "description": "Render height (execute_real)."}, "real_vertical": {"type": "boolean", "description": "Render vertical 1080x1920 (execute_real)."}, "real_effects": {"type": "array", "description": "Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."}}), &[]),
        rf("krita-animation", "Krita animation (Rust-form workflow shape, NOT a port; GPL reference only): storyboard -> animated layers/frame-sequence clip -> review -> render plan (PNG sequence first) -> deliver. Drawing/inbetweening, onion-skin rendering, .kra import, real encode and transcribe stay Unsupported.", json!({"name": {"type": "string", "description": "Request field name (see demo spec)."}, "width_px": {"type": "number", "description": "Request field width_px (see demo spec)."}, "height_px": {"type": "number", "description": "Request field height_px (see demo spec)."}, "fps": {"type": "number", "description": "Request field fps (see demo spec)."}, "clip_start_frame": {"type": "number", "description": "Request field clip_start_frame (see demo spec)."}, "clip_end_frame": {"type": "number", "description": "Request field clip_end_frame (see demo spec)."}, "background": {"type": "string", "description": "Request field background (see demo spec)."}, "storyboard": {"type": "array", "description": "Request field storyboard (see demo spec)."}, "layers": {"type": "array", "description": "Request field layers (see demo spec)."}, "onion_ghost_frame": {"type": "number", "description": "Request field onion_ghost_frame (see demo spec)."}, "curve": {"type": "object", "description": "Request field curve (see demo spec)."}, "curve_sample_frame": {"type": "number", "description": "Request field curve_sample_frame (see demo spec)."}, "review_scores": {"type": "array", "description": "Request field review_scores (see demo spec)."}, "render": {"type": "object", "description": "Request field render (see demo spec)."}, "memory_budget_bytes": {"type": "number", "description": "Request field memory_budget_bytes (see demo spec)."}, "execute_real": {"type": "boolean", "description": "Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames (animation stills {path,duration_ms}) or real_clips ({source,start_ms,end_ms} + real_transitions {kind,duration_ms}, xfade) or source_path rendered whole; result carries real_output measured from file."}, "source_path": {"type": "string", "description": "Caller media path (execute_real)."}, "output_path": {"type": "string", "description": "Output MP4 file (execute_real)."}, "work_dir": {"type": "string", "description": "Scratch/output dir (execute_real)."}, "real_frames": {"type": "array", "description": "Caller frame stills [{path, duration_ms}] (execute_real)."}, "real_clips": {"type": "array", "description": "Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."}, "real_transitions": {"type": "array", "description": "Per-boundary transitions [{kind: cut|cross_dissolve|wipe|slide|fade_black, duration_ms}] via xfade (execute_real)."}, "audio_path": {"type": "string", "description": "Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."}, "real_width": {"type": "number", "description": "Render width (execute_real)."}, "real_height": {"type": "number", "description": "Render height (execute_real)."}, "real_vertical": {"type": "boolean", "description": "Render vertical 1080x1920 (execute_real)."}, "real_effects": {"type": "array", "description": "Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."}}), &[]),
        rf("opentoonz", "OpenToonz (Rust-form workflow shape, NOT a port; BSD-3-Clause, thirdparty carve-outs): levels -> xsheet exposure table -> pegbars -> FX DAG plan -> review -> output plan -> deliver. Rendering, drawing/painting, .tnz/.pli/.tlv loading, FX execution and transcribe stay Unsupported.", json!({"name": {"type": "string", "description": "Request field name (see demo spec)."}, "fps": {"type": "number", "description": "Request field fps (see demo spec)."}, "frame_count": {"type": "number", "description": "Request field frame_count (see demo spec)."}, "camera": {"type": "object", "description": "Request field camera (see demo spec)."}, "columns": {"type": "array", "description": "Request field columns (see demo spec)."}, "pegbars": {"type": "array", "description": "Request field pegbars (see demo spec)."}, "fx_nodes": {"type": "array", "description": "Request field fx_nodes (see demo spec)."}, "fx_links": {"type": "array", "description": "Request field fx_links (see demo spec)."}, "review_score": {"type": "number", "description": "Request field review_score (see demo spec)."}, "output": {"type": "object", "description": "Request field output (see demo spec)."}, "supplied_drawings": {"type": "array", "description": "Request field supplied_drawings (see demo spec)."}, "check_frames": {"type": "array", "description": "Request field check_frames (see demo spec)."}, "execute_real": {"type": "boolean", "description": "Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames (animation stills {path,duration_ms}) or real_clips ({source,start_ms,end_ms} + real_transitions {kind,duration_ms}, xfade) or source_path rendered whole; result carries real_output measured from file."}, "source_path": {"type": "string", "description": "Caller media path (execute_real)."}, "output_path": {"type": "string", "description": "Output MP4 file (execute_real)."}, "work_dir": {"type": "string", "description": "Scratch/output dir (execute_real)."}, "real_frames": {"type": "array", "description": "Caller frame stills [{path, duration_ms}] (execute_real)."}, "real_clips": {"type": "array", "description": "Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."}, "real_transitions": {"type": "array", "description": "Per-boundary transitions [{kind: cut|cross_dissolve|wipe|slide|fade_black, duration_ms}] via xfade (execute_real)."}, "audio_path": {"type": "string", "description": "Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."}, "real_width": {"type": "number", "description": "Render width (execute_real)."}, "real_height": {"type": "number", "description": "Render height (execute_real)."}, "real_vertical": {"type": "boolean", "description": "Render vertical 1080x1920 (execute_real)."}, "real_effects": {"type": "array", "description": "Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."}}), &[]),
        rf("synfig", "Synfig Studio (Rust-form workflow shape, NOT a port; GPL reference only): canvas/layers/waypoints/skeleton as data, frame_state pure function -> review -> export plan (video/image-sequence/Lottie) -> deliver. Rendering, .sif/.sifz import, skeleton deformation and transcribe stay Unsupported.", json!({"duplicate_keyframe": {"type": "object", "description": "Request field duplicate_keyframe (see demo spec)."}, "duration_frames": {"type": "number", "description": "Request field duration_frames (see demo spec)."}, "export_target": {"type": "string", "description": "Request field export_target (see demo spec)."}, "fps": {"type": "number", "description": "Request field fps (see demo spec)."}, "height_px": {"type": "number", "description": "Request field height_px (see demo spec)."}, "import_sif": {"type": "string", "description": "Request field import_sif (see demo spec)."}, "keyframes": {"type": "array", "description": "Request field keyframes (see demo spec)."}, "layers": {"type": "array", "description": "Request field layers (see demo spec)."}, "measured_frames": {"type": "number", "description": "Request field measured_frames (see demo spec)."}, "name": {"type": "string", "description": "Request field name (see demo spec)."}, "render": {"type": "boolean", "description": "Request field render (see demo spec)."}, "review_scores": {"type": "array", "description": "Request field review_scores (see demo spec)."}, "sample_frames": {"type": "array", "description": "Request field sample_frames (see demo spec)."}, "skeleton": {"type": "object", "description": "Request field skeleton (see demo spec)."}, "width_px": {"type": "number", "description": "Request field width_px (see demo spec)."}, "execute_real": {"type": "boolean", "description": "Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames (animation stills {path,duration_ms}) or real_clips ({source,start_ms,end_ms} + real_transitions {kind,duration_ms}, xfade) or source_path rendered whole; result carries real_output measured from file."}, "source_path": {"type": "string", "description": "Caller media path (execute_real)."}, "output_path": {"type": "string", "description": "Output MP4 file (execute_real)."}, "work_dir": {"type": "string", "description": "Scratch/output dir (execute_real)."}, "real_frames": {"type": "array", "description": "Caller frame stills [{path, duration_ms}] (execute_real)."}, "real_clips": {"type": "array", "description": "Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."}, "real_transitions": {"type": "array", "description": "Per-boundary transitions [{kind: cut|cross_dissolve|wipe|slide|fade_black, duration_ms}] via xfade (execute_real)."}, "audio_path": {"type": "string", "description": "Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."}, "real_width": {"type": "number", "description": "Render width (execute_real)."}, "real_height": {"type": "number", "description": "Render height (execute_real)."}, "real_vertical": {"type": "boolean", "description": "Render vertical 1080x1920 (execute_real)."}, "real_effects": {"type": "array", "description": "Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."}}), &[]),
        rf("pencil2d", "Pencil2D (Rust-form workflow shape, NOT a port; GPL reference only): bitmap/vector/camera/sound layers, exposure keyframes, camera pure function -> review -> export plan -> deliver. Hand-drawn rendering, vector rasterisation, .pcl/.pclx import and transcribe stay Unsupported.", json!({"camera_field": {"type": "array", "description": "Request field camera_field (see demo spec)."}, "camera_keyframes": {"type": "array", "description": "Request field camera_keyframes (see demo spec)."}, "drawing_layers": {"type": "array", "description": "Request field drawing_layers (see demo spec)."}, "format": {"type": "string", "description": "Request field format (see demo spec)."}, "fps": {"type": "number", "description": "Request field fps (see demo spec)."}, "measured_ms": {"type": "number", "description": "Request field measured_ms (see demo spec)."}, "onion_skin": {"type": "object", "description": "Request field onion_skin (see demo spec)."}, "preset": {"type": "string", "description": "Request field preset (see demo spec)."}, "review_score": {"type": "number", "description": "Request field review_score (see demo spec)."}, "sample_frames": {"type": "array", "description": "Request field sample_frames (see demo spec)."}, "sound_clips": {"type": "array", "description": "Request field sound_clips (see demo spec)."}, "execute_real": {"type": "boolean", "description": "Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames (animation stills {path,duration_ms}) or real_clips ({source,start_ms,end_ms} + real_transitions {kind,duration_ms}, xfade) or source_path rendered whole; result carries real_output measured from file."}, "source_path": {"type": "string", "description": "Caller media path (execute_real)."}, "output_path": {"type": "string", "description": "Output MP4 file (execute_real)."}, "work_dir": {"type": "string", "description": "Scratch/output dir (execute_real)."}, "real_frames": {"type": "array", "description": "Caller frame stills [{path, duration_ms}] (execute_real)."}, "real_clips": {"type": "array", "description": "Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."}, "real_transitions": {"type": "array", "description": "Per-boundary transitions [{kind: cut|cross_dissolve|wipe|slide|fade_black, duration_ms}] via xfade (execute_real)."}, "audio_path": {"type": "string", "description": "Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."}, "real_width": {"type": "number", "description": "Render width (execute_real)."}, "real_height": {"type": "number", "description": "Render height (execute_real)."}, "real_vertical": {"type": "boolean", "description": "Render vertical 1080x1920 (execute_real)."}, "real_effects": {"type": "array", "description": "Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."}}), &[]),
        rf("tupitube", "TupiTube (Rust-form workflow shape, NOT a port; GPL reference only): scenes/layers/exposure sheet/tweens as data -> review -> export plan -> deliver. Drawing/rasterisation, rendering, project import, SWF export and transcribe stay Unsupported.", json!({"name": {"type": "string", "description": "Request field name (see demo spec)."}, "canvas": {"type": "object", "description": "Request field canvas (see demo spec)."}, "drawings": {"type": "array", "description": "Request field drawings (see demo spec)."}, "library_props": {"type": "array", "description": "Request field library_props (see demo spec)."}, "scenes": {"type": "array", "description": "Request field scenes (see demo spec)."}, "audio": {"type": "object", "description": "Request field audio (see demo spec)."}, "sample_frames": {"type": "array", "description": "Request field sample_frames (see demo spec)."}, "review_scores": {"type": "array", "description": "Request field review_scores (see demo spec)."}, "preset": {"type": "string", "description": "Request field preset (see demo spec)."}, "format": {"type": "string", "description": "Request field format (see demo spec)."}, "measured_ms": {"type": "number", "description": "Request field measured_ms (see demo spec)."}, "execute_real": {"type": "boolean", "description": "Run real engine stages (probe/scene-detect/silence-trim/caption-from-SRT/loudness/export/verify) on source_path instead of plan-only; delivery measured from exported file."}, "work_dir": {"type": "string", "description": "Scratch dir for real stage artifacts (execute_real)."}, "output_path": {"type": "string", "description": "Final export path (execute_real)."}, "srt_path": {"type": "string", "description": "Caller-supplied SRT for transcript/caption (execute_real)."}, "overlay_text": {"type": "string", "description": "Caller overlay text (execute_real)."}, "execute_real": {"type": "boolean", "description": "Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames (animation stills {path,duration_ms}) or real_clips ({source,start_ms,end_ms} + real_transitions {kind,duration_ms}, xfade) or source_path rendered whole; result carries real_output measured from file."}, "source_path": {"type": "string", "description": "Caller media path (execute_real)."}, "output_path": {"type": "string", "description": "Output MP4 file (execute_real)."}, "work_dir": {"type": "string", "description": "Scratch/output dir (execute_real)."}, "real_frames": {"type": "array", "description": "Caller frame stills [{path, duration_ms}] (execute_real)."}, "real_clips": {"type": "array", "description": "Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."}, "real_transitions": {"type": "array", "description": "Per-boundary transitions [{kind: cut|cross_dissolve|wipe|slide|fade_black, duration_ms}] via xfade (execute_real)."}, "audio_path": {"type": "string", "description": "Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."}, "real_width": {"type": "number", "description": "Render width (execute_real)."}, "real_height": {"type": "number", "description": "Render height (execute_real)."}, "real_vertical": {"type": "boolean", "description": "Render vertical 1080x1920 (execute_real)."}, "real_effects": {"type": "array", "description": "Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."}}), &[]),
        rf("wick", "Wick Editor (Rust-form workflow shape, NOT a port; GPL reference only): project/clips/timeline/frames/tweens as data, frame_state pure function -> review -> export plan -> deliver. Rendering, .wick import/export, scripts (no eval/JS engine) and transcribe stay Unsupported.", json!({"fps": {"type": "number", "description": "Request field fps (see demo spec)."}, "height": {"type": "number", "description": "Request field height (see demo spec)."}, "measured_ms": {"type": "number", "description": "Request field measured_ms (see demo spec)."}, "onion_skin_enabled": {"type": "boolean", "description": "Request field onion_skin_enabled (see demo spec)."}, "preset": {"type": "string", "description": "Request field preset (see demo spec)."}, "review_score": {"type": "number", "description": "Request field review_score (see demo spec)."}, "root": {"type": "object", "description": "Request field root (see demo spec)."}, "sample_frames": {"type": "array", "description": "Request field sample_frames (see demo spec)."}, "width": {"type": "number", "description": "Request field width (see demo spec)."}, "execute_real": {"type": "boolean", "description": "Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames (animation stills {path,duration_ms}) or real_clips ({source,start_ms,end_ms} + real_transitions {kind,duration_ms}, xfade) or source_path rendered whole; result carries real_output measured from file."}, "source_path": {"type": "string", "description": "Caller media path (execute_real)."}, "output_path": {"type": "string", "description": "Output MP4 file (execute_real)."}, "work_dir": {"type": "string", "description": "Scratch/output dir (execute_real)."}, "real_frames": {"type": "array", "description": "Caller frame stills [{path, duration_ms}] (execute_real)."}, "real_clips": {"type": "array", "description": "Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."}, "real_transitions": {"type": "array", "description": "Per-boundary transitions [{kind: cut|cross_dissolve|wipe|slide|fade_black, duration_ms}] via xfade (execute_real)."}, "audio_path": {"type": "string", "description": "Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."}, "real_width": {"type": "number", "description": "Render width (execute_real)."}, "real_height": {"type": "number", "description": "Render height (execute_real)."}, "real_vertical": {"type": "boolean", "description": "Render vertical 1080x1920 (execute_real)."}, "real_effects": {"type": "array", "description": "Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."}}), &[]),
        rf("enve", "Enve (Rust-form workflow shape, NOT a port; GPL reference only, archived upstream): multi-scene vector layers/keyframes as data -> review -> export plan -> deliver. Rendering, project import/export, GLSL shader execution and transcribe stay Unsupported.", json!({"execute_shader": {"type": "boolean", "description": "Request field execute_shader (see demo spec)."}, "fps": {"type": "number", "description": "Request field fps (see demo spec)."}, "measured_ms": {"type": "number", "description": "Request field measured_ms (see demo spec)."}, "name": {"type": "string", "description": "Request field name (see demo spec)."}, "preset": {"type": "string", "description": "Request field preset (see demo spec)."}, "review_scores": {"type": "array", "description": "Request field review_scores (see demo spec)."}, "sample_frame": {"type": "number", "description": "Request field sample_frame (see demo spec)."}, "sample_scene": {"type": "number", "description": "Request field sample_scene (see demo spec)."}, "scenes": {"type": "array", "description": "Request field scenes (see demo spec)."}, "execute_real": {"type": "boolean", "description": "Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames (animation stills {path,duration_ms}) or real_clips ({source,start_ms,end_ms} + real_transitions {kind,duration_ms}, xfade) or source_path rendered whole; result carries real_output measured from file."}, "source_path": {"type": "string", "description": "Caller media path (execute_real)."}, "output_path": {"type": "string", "description": "Output MP4 file (execute_real)."}, "work_dir": {"type": "string", "description": "Scratch/output dir (execute_real)."}, "real_frames": {"type": "array", "description": "Caller frame stills [{path, duration_ms}] (execute_real)."}, "real_clips": {"type": "array", "description": "Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."}, "real_transitions": {"type": "array", "description": "Per-boundary transitions [{kind: cut|cross_dissolve|wipe|slide|fade_black, duration_ms}] via xfade (execute_real)."}, "audio_path": {"type": "string", "description": "Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."}, "real_width": {"type": "number", "description": "Render width (execute_real)."}, "real_height": {"type": "number", "description": "Render height (execute_real)."}, "real_vertical": {"type": "boolean", "description": "Render vertical 1080x1920 (execute_real)."}, "real_effects": {"type": "array", "description": "Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."}}), &[]),
        rf("glaxnimate", "Glaxnimate (Rust-form workflow shape, NOT a port; GPL reference only): vector shapes/keyframes/precomps as data, Lottie bridge plan -> review -> deliver. Rendering, native JSON load/save, .aep import, image tracing, Python scripting and transcribe stay Unsupported.", json!({"duration_ms": {"type": "number", "description": "Request field duration_ms (see demo spec)."}, "export_kind": {"type": "string", "description": "Request field export_kind (see demo spec)."}, "fps": {"type": "number", "description": "Request field fps (see demo spec)."}, "height": {"type": "number", "description": "Request field height (see demo spec)."}, "layers": {"type": "array", "description": "Request field layers (see demo spec)."}, "measured_ms": {"type": "number", "description": "Request field measured_ms (see demo spec)."}, "name": {"type": "string", "description": "Request field name (see demo spec)."}, "operation": {"type": "string", "description": "Request field operation (see demo spec)."}, "preset": {"type": "string", "description": "Request field preset (see demo spec)."}, "review_scores": {"type": "array", "description": "Request field review_scores (see demo spec)."}, "sample_frames": {"type": "array", "description": "Request field sample_frames (see demo spec)."}, "width": {"type": "number", "description": "Request field width (see demo spec)."}, "execute_real": {"type": "boolean", "description": "Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames (animation stills {path,duration_ms}) or real_clips ({source,start_ms,end_ms} + real_transitions {kind,duration_ms}, xfade) or source_path rendered whole; result carries real_output measured from file."}, "source_path": {"type": "string", "description": "Caller media path (execute_real)."}, "output_path": {"type": "string", "description": "Output MP4 file (execute_real)."}, "work_dir": {"type": "string", "description": "Scratch/output dir (execute_real)."}, "real_frames": {"type": "array", "description": "Caller frame stills [{path, duration_ms}] (execute_real)."}, "real_clips": {"type": "array", "description": "Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."}, "real_transitions": {"type": "array", "description": "Per-boundary transitions [{kind: cut|cross_dissolve|wipe|slide|fade_black, duration_ms}] via xfade (execute_real)."}, "audio_path": {"type": "string", "description": "Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."}, "real_width": {"type": "number", "description": "Render width (execute_real)."}, "real_height": {"type": "number", "description": "Render height (execute_real)."}, "real_vertical": {"type": "boolean", "description": "Render vertical 1080x1920 (execute_real)."}, "real_effects": {"type": "array", "description": "Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."}}), &[]),
        rf("tahoma2d", "Tahoma2D (Rust-form workflow shape, NOT a port; BSD-3-Clause): shared OpenToonz xsheet core + stop-motion plan, MyPaint brush data, lipsync plan -> review -> output plan -> deliver. Rendering, capture, drawing/painting, .tnz loading and transcribe stay Unsupported.", json!({"name": {"type": "string", "description": "Request field name (see demo spec)."}, "fps": {"type": "number", "description": "Request field fps (see demo spec)."}, "frame_count": {"type": "number", "description": "Request field frame_count (see demo spec)."}, "canvas_width": {"type": "number", "description": "Request field canvas_width (see demo spec)."}, "canvas_height": {"type": "number", "description": "Request field canvas_height (see demo spec)."}, "columns": {"type": "array", "description": "Request field columns (see demo spec)."}, "pegbars": {"type": "array", "description": "Request field pegbars (see demo spec)."}, "fx_nodes": {"type": "array", "description": "Request field fx_nodes (see demo spec)."}, "fx_links": {"type": "array", "description": "Request field fx_links (see demo spec)."}, "stop_motion": {"type": "object", "description": "Request field stop_motion (see demo spec)."}, "lipsync": {"type": "object", "description": "Request field lipsync (see demo spec)."}, "brush_strokes": {"type": "array", "description": "Request field brush_strokes (see demo spec)."}, "review_score": {"type": "number", "description": "Request field review_score (see demo spec)."}, "output_format": {"type": "string", "description": "Request field output_format (see demo spec)."}, "supplied_drawings": {"type": "array", "description": "Request field supplied_drawings (see demo spec)."}, "check_frames": {"type": "array", "description": "Request field check_frames (see demo spec)."}, "execute_real": {"type": "boolean", "description": "Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames (animation stills {path,duration_ms}) or real_clips ({source,start_ms,end_ms} + real_transitions {kind,duration_ms}, xfade) or source_path rendered whole; result carries real_output measured from file."}, "source_path": {"type": "string", "description": "Caller media path (execute_real)."}, "output_path": {"type": "string", "description": "Output MP4 file (execute_real)."}, "work_dir": {"type": "string", "description": "Scratch/output dir (execute_real)."}, "real_frames": {"type": "array", "description": "Caller frame stills [{path, duration_ms}] (execute_real)."}, "real_clips": {"type": "array", "description": "Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."}, "real_transitions": {"type": "array", "description": "Per-boundary transitions [{kind: cut|cross_dissolve|wipe|slide|fade_black, duration_ms}] via xfade (execute_real)."}, "audio_path": {"type": "string", "description": "Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."}, "real_width": {"type": "number", "description": "Render width (execute_real)."}, "real_height": {"type": "number", "description": "Render height (execute_real)."}, "real_vertical": {"type": "boolean", "description": "Render vertical 1080x1920 (execute_real)."}, "real_effects": {"type": "array", "description": "Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."}}), &[]),
        rf("aseprite", "Aseprite (Rust-form workflow shape, NOT a port; proprietary EULA): sprite frames/tags/slices as data, frame_at pure function -> review -> export plan -> deliver. Drawing, .ase read/write, running the Aseprite CLI, Lua scripts and transcribe stay Unsupported.", json!({"color_mode": {"type": "string", "description": "Request field color_mode (see demo spec)."}, "frame_at_ms": {"type": "number", "description": "Request field frame_at_ms (see demo spec)."}, "frames": {"type": "array", "description": "Request field frames (see demo spec)."}, "height": {"type": "number", "description": "Request field height (see demo spec)."}, "measured_ms": {"type": "number", "description": "Request field measured_ms (see demo spec)."}, "name": {"type": "string", "description": "Request field name (see demo spec)."}, "palette": {"type": "array", "description": "Request field palette (see demo spec)."}, "preset": {"type": "string", "description": "Request field preset (see demo spec)."}, "review_scores": {"type": "array", "description": "Request field review_scores (see demo spec)."}, "slices": {"type": "array", "description": "Request field slices (see demo spec)."}, "tags": {"type": "array", "description": "Request field tags (see demo spec)."}, "width": {"type": "number", "description": "Request field width (see demo spec)."}, "execute_real": {"type": "boolean", "description": "Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames (animation stills {path,duration_ms}) or real_clips ({source,start_ms,end_ms} + real_transitions {kind,duration_ms}, xfade) or source_path rendered whole; result carries real_output measured from file."}, "source_path": {"type": "string", "description": "Caller media path (execute_real)."}, "output_path": {"type": "string", "description": "Output MP4 file (execute_real)."}, "work_dir": {"type": "string", "description": "Scratch/output dir (execute_real)."}, "real_frames": {"type": "array", "description": "Caller frame stills [{path, duration_ms}] (execute_real)."}, "real_clips": {"type": "array", "description": "Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."}, "real_transitions": {"type": "array", "description": "Per-boundary transitions [{kind: cut|cross_dissolve|wipe|slide|fade_black, duration_ms}] via xfade (execute_real)."}, "audio_path": {"type": "string", "description": "Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."}, "real_width": {"type": "number", "description": "Render width (execute_real)."}, "real_height": {"type": "number", "description": "Render height (execute_real)."}, "real_vertical": {"type": "boolean", "description": "Render vertical 1080x1920 (execute_real)."}, "real_effects": {"type": "array", "description": "Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."}}), &[]),
        rf("piskel", "Piskel (Rust-form workflow shape, NOT a port; Apache-2.0): sprite layers/frames as data, frame-sequence clip -> review -> export plan -> deliver. Pixel drawing/rasterisation, GIF encoding, spritesheet rendering, .piskel import/export and transcribe stay Unsupported.", json!({"title": {"type": "string", "description": "Request field title (see demo spec)."}, "description": {"type": "string", "description": "Request field description (see demo spec)."}, "width": {"type": "number", "description": "Request field width (see demo spec)."}, "height": {"type": "number", "description": "Request field height (see demo spec)."}, "fps": {"type": "number", "description": "Request field fps (see demo spec)."}, "onion_skin": {"type": "boolean", "description": "Request field onion_skin (see demo spec)."}, "layers": {"type": "array", "description": "Request field layers (see demo spec)."}, "preview_at_ms": {"type": "array", "description": "Request field preview_at_ms (see demo spec)."}, "review_scores": {"type": "array", "description": "Request field review_scores (see demo spec)."}, "export": {"type": "object", "description": "Request field export (see demo spec)."}, "measured_ms": {"type": "number", "description": "Request field measured_ms (see demo spec)."}, "execute_real": {"type": "boolean", "description": "Run real engine stages (probe/scene-detect/silence-trim/caption-from-SRT/loudness/export/verify) on source_path instead of plan-only; delivery measured from exported file."}, "work_dir": {"type": "string", "description": "Scratch dir for real stage artifacts (execute_real)."}, "output_path": {"type": "string", "description": "Final export path (execute_real)."}, "srt_path": {"type": "string", "description": "Caller-supplied SRT for transcript/caption (execute_real)."}, "overlay_text": {"type": "string", "description": "Caller overlay text (execute_real)."}, "execute_real": {"type": "boolean", "description": "Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames (animation stills {path,duration_ms}) or real_clips ({source,start_ms,end_ms} + real_transitions {kind,duration_ms}, xfade) or source_path rendered whole; result carries real_output measured from file."}, "source_path": {"type": "string", "description": "Caller media path (execute_real)."}, "output_path": {"type": "string", "description": "Output MP4 file (execute_real)."}, "work_dir": {"type": "string", "description": "Scratch/output dir (execute_real)."}, "real_frames": {"type": "array", "description": "Caller frame stills [{path, duration_ms}] (execute_real)."}, "real_clips": {"type": "array", "description": "Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."}, "real_transitions": {"type": "array", "description": "Per-boundary transitions [{kind: cut|cross_dissolve|wipe|slide|fade_black, duration_ms}] via xfade (execute_real)."}, "audio_path": {"type": "string", "description": "Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."}, "real_width": {"type": "number", "description": "Render width (execute_real)."}, "real_height": {"type": "number", "description": "Render height (execute_real)."}, "real_vertical": {"type": "boolean", "description": "Render vertical 1080x1920 (execute_real)."}, "real_effects": {"type": "array", "description": "Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."}}), &[]),
        rf("libresprite", "LibreSprite (Rust-form workflow shape, NOT a port; GPL reference only): sprite cel grid, per-frame durations, tags with direction -> review -> export plan -> deliver. Rendering, .ase import/export, pixel drawing, scripting and transcribe stay Unsupported.", json!({"name": {"type": "string", "description": "Request field name (see demo spec)."}, "canvas_width": {"type": "number", "description": "Request field canvas_width (see demo spec)."}, "canvas_height": {"type": "number", "description": "Request field canvas_height (see demo spec)."}, "colour_mode": {"type": "string", "description": "Request field colour_mode (see demo spec)."}, "fps_hint": {"type": "number", "description": "Request field fps_hint (see demo spec)."}, "frames_ms": {"type": "array", "description": "Request field frames_ms (see demo spec)."}, "layers": {"type": "array", "description": "Request field layers (see demo spec)."}, "tags": {"type": "array", "description": "Request field tags (see demo spec)."}, "palette": {"type": "array", "description": "Request field palette (see demo spec)."}, "sample_ms": {"type": "array", "description": "Request field sample_ms (see demo spec)."}, "tag_samples": {"type": "array", "description": "Request field tag_samples (see demo spec)."}, "review_score": {"type": "number", "description": "Request field review_score (see demo spec)."}, "preset": {"type": "string", "description": "Request field preset (see demo spec)."}, "upscale": {"type": "number", "description": "Request field upscale (see demo spec)."}, "sheet_columns": {"type": "number", "description": "Request field sheet_columns (see demo spec)."}, "measured_ms": {"type": "number", "description": "Request field measured_ms (see demo spec)."}, "execute_real": {"type": "boolean", "description": "Run real engine stages (probe/scene-detect/silence-trim/caption-from-SRT/loudness/export/verify) on source_path instead of plan-only; delivery measured from exported file."}, "work_dir": {"type": "string", "description": "Scratch dir for real stage artifacts (execute_real)."}, "output_path": {"type": "string", "description": "Final export path (execute_real)."}, "srt_path": {"type": "string", "description": "Caller-supplied SRT for transcript/caption (execute_real)."}, "overlay_text": {"type": "string", "description": "Caller overlay text (execute_real)."}, "execute_real": {"type": "boolean", "description": "Opt-in real render via ffmpeg (default false = plan only). Caller media: real_frames (animation stills {path,duration_ms}) or real_clips ({source,start_ms,end_ms} + real_transitions {kind,duration_ms}, xfade) or source_path rendered whole; result carries real_output measured from file."}, "source_path": {"type": "string", "description": "Caller media path (execute_real)."}, "output_path": {"type": "string", "description": "Output MP4 file (execute_real)."}, "work_dir": {"type": "string", "description": "Scratch/output dir (execute_real)."}, "real_frames": {"type": "array", "description": "Caller frame stills [{path, duration_ms}] (execute_real)."}, "real_clips": {"type": "array", "description": "Caller clip ranges [{source, start_ms, end_ms}] (execute_real)."}, "real_transitions": {"type": "array", "description": "Per-boundary transitions [{kind: cut|cross_dissolve|wipe|slide|fade_black, duration_ms}] via xfade (execute_real)."}, "audio_path": {"type": "string", "description": "Caller audio for frame sequences, loudnorm -14 LUFS (execute_real)."}, "real_width": {"type": "number", "description": "Render width (execute_real)."}, "real_height": {"type": "number", "description": "Render height (execute_real)."}, "real_vertical": {"type": "boolean", "description": "Render vertical 1080x1920 (execute_real)."}, "real_effects": {"type": "array", "description": "Validated render effects [{kind: eq|hue|blur|sharpen|vignette|chromakey(+background_path plate)|crop|zoom|fade_in|fade_out|volume|brightness_keyframes|zoom_keyframes|zoompan|opacity_keyframes|eq_bands|compressor|reverb|denoise, ...params}] (execute_real; unknown/out-of-range refused input)."}}), &[]),
        rf("pipeline", "Ali Studio smart pipeline (one unified tool, one smart pipeline): goal + measured inputs -> deterministic route() plan (labelled deterministic-rule decisions, no fake AI scoring) -> stage DAG with checkpoints/events -> review gate -> receipt. Judgement calls are agent decision requests; refused stages (transcription without weights, generation, paid services) stay Unsupported; delivery without measurement is NotMeasured.", json!({"goal": {"type": "string", "description": "Request field goal (see demo spec)."}, "preset": {"type": "string", "description": "Request field preset (see demo spec)."}, "source_path": {"type": "string", "description": "Request field source_path (see demo spec)."}, "duration_ms": {"type": "number", "description": "Request field duration_ms (see demo spec)."}, "width": {"type": "number", "description": "Request field width (see demo spec)."}, "height": {"type": "number", "description": "Request field height (see demo spec)."}, "fps": {"type": "number", "description": "Request field fps (see demo spec)."}, "speech_ratio_permille": {"type": "number", "description": "Request field speech_ratio_permille (see demo spec)."}, "scene_count": {"type": "number", "description": "Request field scene_count (see demo spec)."}, "has_transcript": {"type": "boolean", "description": "Request field has_transcript (see demo spec)."}, "transcript_words": {"type": "number", "description": "Request field transcript_words (see demo spec)."}, "transcribe_weights_available": {"type": "boolean", "description": "Request field transcribe_weights_available (see demo spec)."}, "has_music_track": {"type": "boolean", "description": "Request field has_music_track (see demo spec)."}, "review_rounds": {"type": "array", "description": "Request field review_rounds (see demo spec)."}, "measured_ms": {"type": "number", "description": "Request field measured_ms (see demo spec)."}, "execute_real": {"type": "boolean", "description": "Run real engine stages (probe/scene-detect/silence-trim/caption-from-SRT/loudness/export/verify) on source_path instead of plan-only; delivery measured from exported file."}, "work_dir": {"type": "string", "description": "Scratch dir for real stage artifacts (execute_real)."}, "output_path": {"type": "string", "description": "Final export path (execute_real)."}, "srt_path": {"type": "string", "description": "Caller-supplied SRT for transcript/caption (execute_real)."}, "overlay_text": {"type": "string", "description": "Caller overlay text (execute_real)."}}), &[]),
        rf("decorate", "Titles/subtitles/watermark/stabilize/speed-ramp stage over caller media: lower-third + intro/outro cards + animated text (drawtext fade/slide, caller font_path e.g. a fa/ps font file), watermark/logo overlay (position/opacity), SRT->ASS subtitle styles (outline|boxed|karaoke, libass burn or labelled drawtext fallback), stabilization (vidstab two-pass when available else deshake, labelled), speed-ramp keyframes (piecewise-constant segments). Result measured from file with applied[] labels; unknown/out-of-range refused input; transcribe never invented.",
            json!({
                "source_path": str_prop("Caller media path."),
                "output_path": str_prop("Output MP4 path (must differ from source)."),
                "work_dir": str_prop("Scratch dir for ASS/textfiles/transforms."),
                "titles": arr_prop("Titles [{kind: lower_third|intro|outro|animated_text, text, subtitle?, start_ms, duration_ms, animation: fade|slide|none, font_path?, font_size?, color?, background?}]."),
                "watermark": obj_prop("Watermark {path, position: top-left|top-right|bottom-left|bottom-right|center, opacity, width_frac, margin}."),
                "subtitles": obj_prop("Subtitles {srt_path? | cues?, style: outline|boxed|karaoke, font_name?, font_size?, primary_color?, words? (caller karaoke timings)}."),
                "stabilize": obj_prop("Stabilize {mode: auto|vidstab|deshake, smoothing?, shakiness?, accuracy?}."),
                "speed_ramp": arr_prop("Speed keyframes [{at_ms, speed 0.1..=10}] in source time."),
                "loudnorm": bool_prop("Loudnorm main audio to -14 LUFS (default true)."),
            }), &["source_path", "output_path"]),
        rf("batch", "Batch queue of pipeline jobs (persisted JSON queue file): action=run executes queued pipeline|shape|decorate|project jobs sequentially with resume (done skipped, status saved after every job, failed recorded with kind and queue continues); action=status reports counts; action=add appends one job {id, kind, spec|project_path}. Partial failure is reported in the summary, never as success.",
            json!({
                "queue_path": str_prop("Batch queue JSON file path."),
                "action": str_prop("run | status | add (default run)."),
                "retry_failed": bool_prop("Re-run failed jobs on action=run."),
                "job": obj_prop("Job to add on action=add: {id, kind: pipeline|shape|decorate|project, spec?, project_path?}."),
            }), &["queue_path"]),
        rf("media", "Media bin / waveform / markers-chapters / proxy / relink (media round, all measured via ffprobe/ffmpeg): action=import probes a file (+thumbnail PNG when thumb_dir given); action=waveform decodes audio to mono PCM in Rust and returns peak/RMS buckets + dBFS (no audio stream refuses unsupported); action=proxy generates a verified 540p editing proxy; action=chapters-youtube returns YouTube chapter text from .aliproject timeline markers; action=chapters-embed stream-copies markers into MP4 chapters and verifies via ffprobe; action=relink finds missing bin/clip files by name in a dir and updates the .aliproject. Nothing invented; missing files refuse input.",
            json!({
                "action": str_prop("import | waveform | proxy | chapters-youtube | chapters-embed | relink."),
                "path": str_prop("Media file (import/waveform/proxy) or input MP4 (chapters-embed)."),
                "thumb_dir": str_prop("Thumbnail output dir (import, optional)."),
                "buckets": { "type": "number", "description": "Waveform buckets 16..=4096 (default 256)." },
                "out_dir": str_prop("Proxy output dir (proxy)."),
                "project_path": str_prop(".aliproject path (chapters-*/relink)."),
                "output": str_prop("Output MP4 (chapters-embed, must differ from input)."),
                "dir": str_prop("Relink search directory (non-recursive)."),
            }), &["action"]),
        rf("color-audio", "Colour + audio round (measured via ffmpeg/ffprobe, no weights): action=lut-apply validates a caller .cube 3D LUT in Rust (size/row count/value range; 1D-only refuses unsupported) then applies ffmpeg lut3d tetrahedral with optional intensity blend; action=scopes renders histogram/waveform/vectorscope PNGs + signalstats averages for one frame; action=duck auto-ducks music under voice (sidechaincompress, music looped, loudness preset streaming -14 | podcast -16 | broadcast -23 LUFS, measured on output); action=voice-clean runs agate noise gate + deesser approximation (labelled) + loudnorm preset; action=multicam-sync aligns two recordings by waveform cross-correlation (offset_ms + correlation + ambiguity; uncorrelated refuses not_measured); action=multicam-render cuts between angles at switches [{at_ms, angle 0|1}] with reference audio; action=beats detects deterministic onset-flux beats (labelled, not a trained tracker) and optionally writes Beat cut markers into a .aliproject.",
            json!({
                "action": str_prop("lut-apply | scopes | duck | voice-clean | multicam-sync | multicam-render | beats."),
                "path": str_prop("Input media (lut-apply/scopes/voice-clean/beats) or voice track (duck)."),
                "cube_path": str_prop(".cube LUT file (lut-apply)."),
                "music_path": str_prop("Music track (duck)."),
                "reference_path": str_prop("Reference camera (multicam-*)."),
                "other_path": str_prop("Other camera (multicam-*)."),
                "output": str_prop("Output file (lut-apply/duck/voice-clean/multicam-render)."),
                "out_dir": str_prop("Scopes PNG output dir (scopes)."),
                "at_ms": { "type": "number", "description": "Frame time ms (scopes, default 0)." },
                "intensity": { "type": "number", "description": "LUT intensity 0..=1 (default 1)." },
                "loudness": str_prop("streaming|-14 | podcast|-16 | broadcast|-23 (duck/voice-clean/multicam-render)."),
                "music_gain_db": { "type": "number", "description": "Music gain before ducking dB (default -6)." },
                "ratio": { "type": "number", "description": "Ducking ratio 1..=20 (default 8)." },
                "gate_db": { "type": "number", "description": "Noise-gate threshold dBFS (default -45)." },
                "deess": { "type": "number", "description": "De-esser intensity 0..=1 (default 0.4)." },
                "switches": arr_prop("Angle switches [{at_ms, angle}] (multicam-render)."),
                "end_ms": { "type": "number", "description": "Edit end ms, reference clock (multicam-render)." },
                "min_interval_ms": { "type": "number", "description": "Minimum beat spacing ms (default 250)." },
                "project_path": str_prop(".aliproject to receive Beat markers (beats, optional)."),
            }), &["action"]),
        rf("templates", "Template library: action=list returns 6 built-in project templates (reels-hook, talking-head, product-promo, explainer, podcast-clip, travel-montage) plus user .alitemplate.json files in dir; action=new instantiates a template id or user file into an .aliproject at output (placeholder slots labelled, real media must replace them; optional source fills slot 1); action=save saves an .aliproject as a user template in dir (never silently overwrites).",
            json!({
                "action": str_prop("list | new | save."),
                "dir": str_prop("User template directory (list/save)."),
                "template": str_prop("Built-in id or .alitemplate.json path (new)."),
                "output": str_prop("Output .aliproject path (new)."),
                "name": str_prop("Project/template name (new/save)."),
                "source": str_prop("Real source media for slot 1 (new, optional)."),
                "project_path": str_prop(".aliproject to save as template (save)."),
                "description": str_prop("Template description (save)."),
            }), &["action"]),
        rf("presets", "User preset manager (effect+export bundles in one JSON file): action=list|show|save|delete|apply. A preset bundles export_preset, loudness_preset (streaming|podcast|broadcast), validated real_effects and optional decorate spec; save validates everything before writing; apply merges into a spec object (real_effects/real_decorate/preset/loudness_preset) leaving caller media fields untouched.",
            json!({
                "action": str_prop("list | show | save | delete | apply."),
                "presets_path": str_prop("Preset JSON file path."),
                "name": str_prop("Preset name (show/save/delete/apply)."),
                "preset": obj_prop("Preset object {name, export_preset, loudness_preset, effects, decorate} (save)."),
                "target_spec": obj_prop("Spec object to apply the preset to (apply)."),
            }), &["action", "presets_path"]),
        rf("settings", "User settings (~/.ali-studio/settings.json, ALI_STUDIO_SETTINGS overrides): action=get returns settings + path + existed (missing file = defaults, labelled); action=set with key+value validates and atomically saves one field (language fa|en, theme dark|light, accent amber|sky|green|violet|rose, ui_scale 0.75..=1.75, high_contrast, rtl_panels, encoder software|auto|nvenc|qsv|amf|videotoolbox, loudness_preset streaming|podcast|broadcast); action=path returns the settings file path. Corrupt file or bad value refuses input, never silently resets.",
            json!({
                "action": str_prop("get | set | path."),
                "key": str_prop("Field name (set)."),
                "value": str_prop("New value as string (set)."),
                "settings_path": str_prop("Settings file override (default ~/.ali-studio/settings.json)."),
            }), &["action"]),
        rf("plugins", "User plugins (JSON manifests in ~/.ali-studio/plugins, ALI_STUDIO_PLUGINS or plugins_dir overrides): action=list discovers manifests (invalid ones reported by name); action=consent returns the exact argv + warning that must be shown before running; action=run executes argv-only (NO shell) with timeout/output caps and REQUIRES consent=true; action=example writes the example probe-json plugin (never overwrites). Not an OS sandbox: plugins run with your user rights.",
            json!({
                "action": str_prop("list | consent | run | example."),
                "name": str_prop("Plugin name (consent/run)."),
                "args": obj_prop("Arg values object {name: value} (consent/run)."),
                "consent": bool_prop("Must be true for run, after showing the consent prompt."),
                "plugins_dir": str_prop("Plugin directory override."),
            }), &["action"]),
        rf("review", "Timecoded review comments stored in a .aliproject: action=list|add|resolve|reopen|reply|delete|export-html. add needs frame+author+text (end_frame optional); resolve/reopen/reply/delete need id; export-html writes a self-contained review sheet (output path). Comments are saved back atomically.",
            json!({
                "action": str_prop("list | add | resolve | reopen | reply | delete | export-html."),
                "project_file": str_prop("Path to the .aliproject file."),
                "frame": num_prop("Timeline frame to pin the comment to (add)."),
                "end_frame": num_prop("Optional range end frame (add)."),
                "author": str_prop("Comment/reply author."),
                "text": str_prop("Comment/reply text."),
                "id": str_prop("Comment id (resolve/reopen/reply/delete)."),
                "output": str_prop("Review sheet HTML output path (export-html)."),
            }), &["action", "project_file"]),
        rf("cache", "Disk cache for thumbnails/waveforms/scopes/preview frames/render/proxy (~/.ali-studio/cache, ALI_STUDIO_CACHE overrides root, =off disables; cap ALI_STUDIO_CACHE_CAP_MB default 512, LRU eviction): action=stats returns root/enabled/entries/bytes/cap + per-kind; action=clear removes all entries or one kind (thumbnails|waveforms|scopes|preview|render|proxy) and reports removed count/bytes; action=path returns the cache root. Keys are hash of source path+size+mtime+params, so edited media never serves stale entries.",
            json!({
                "action": str_prop("stats | clear | path."),
                "kind": str_prop("Cache kind to clear (clear; omit for all)."),
            }), &["action"]),
        rf("interchange", "Timeline/subtitle interchange with other editors: action=export writes a project (.aliproject or project.json) as CMX3600 EDL | FCPXML (Final Cut) | XMEML (Premiere) | expanded OTIO (markers/any transition/effects metadata) | CSV shot list; action=import reads those formats into an .aliproject (fps applies to EDL, default 30); action=subtitle-convert converts SRT/WebVTT/ASS. Format detected from extension unless format/from/to given (.xml sniffed). Every lossy field is named in the result warnings, never silently dropped; garbage input refuses input.",
            json!({
                "action": str_prop("export | import | subtitle-convert."),
                "input": str_prop("Input file (project for export, timeline/subtitle file otherwise)."),
                "output": str_prop("Output file path."),
                "format": str_prop("edl | fcpxml | xmeml | otio | csv (export/import; default from extension)."),
                "fps": num_prop("Frame rate for EDL import (default 30)."),
                "from": str_prop("Subtitle source format srt|vtt|ass (default from extension)."),
                "to": str_prop("Subtitle target format srt|vtt|ass (default from extension)."),
            }), &["action", "input", "output"]),
        rf("capture", "Live capture via Ali Studio's own ffmpeg input devices (not OBS): action=devices probes backends (x11grab/v4l2/pulse, gdigrab/dshow, avfoundation) and lists devices; action=plan returns the exact ffmpeg argv without running; action=record records screen|webcam|mic|screen_mic|webcam_mic for duration_ms to mp4/mkv, measured-verified. Record requires consent=true (re-checked in core; without it nothing runs). Wayland native screen capture is unsupported (portal/PipeWire is not an ffmpeg indev).",
            json!({
                "action": str_prop("devices | plan | record."),
                "kind": str_prop("screen | webcam | mic | screen_mic | webcam_mic (plan/record)."),
                "device": str_prop("Display/video device (':0', '/dev/video0', dshow name, avfoundation 'video:audio')."),
                "audio_device": str_prop("Microphone device."),
                "width": num_prop("Capture width (with height, even)."),
                "height": num_prop("Capture height (with width, even)."),
                "fps": num_prop("Frame rate 1..=120 (default 30)."),
                "duration_ms": num_prop("Bounded duration 100..=3600000 (plan/record)."),
                "output": str_prop("Output .mp4/.mkv (mic also .m4a/.wav)."),
                "consent": bool_prop("Explicit capture consent; record refuses without true."),
            }), &["action"]),
        rf("smart-local", "Deterministic local smart tools (NO AI model, no weights): action=contact-sheet tiles interval/scene thumbnails into one PNG with burned timestamps; action=duplicates finds duplicate/similar clips by 64-bit dHash perceptual hashes of sampled frames; action=auto-chapters picks chapter boundaries where a scene cut lands near a silence end; action=highlight scores segments by fixed weights (loudness RMS + scene-change density + caller face-box presence) and optionally renders the reel; action=filler-remove cuts filler words (en/fa lists) and over-long gaps from caller word timings (never invented). Every result is labelled deterministic.",
            json!({
                "action": str_prop("contact-sheet | duplicates | auto-chapters | highlight | filler-remove."),
                "source": str_prop("Input media file (all actions except duplicates)."),
                "output": str_prop("Output PNG/MP4 path (contact-sheet required; highlight/filler-remove optional render)."),
                "mode": str_prop("contact-sheet: interval | scenes."),
                "count": num_prop("contact-sheet interval thumbnails 1..=100 (default 12)."),
                "cols": num_prop("contact-sheet grid columns 0..=20 (0 = single-row strip, default 4)."),
                "thumb_width": num_prop("contact-sheet thumbnail width 64..=960 (default 320)."),
                "threshold": num_prop("Scene threshold 0.05..=0.95 (default 0.4); duplicates: max mean Hamming bits 0..=32 (default 10)."),
                "timestamps": bool_prop("contact-sheet: burn timestamps when a font is found (default true)."),
                "files": {"type": "array", "description": "duplicates: file paths (>=2)."},
                "samples": num_prop("duplicates: sampled frames per clip 1..=32 (default 5)."),
                "min_chapter_ms": num_prop("auto-chapters: minimum chapter length ms (default 30000)."),
                "target_ms": num_prop("highlight: reel target length ms (default 30000)."),
                "segment_ms": num_prop("highlight: segment length ms 1000..=60000 (default 5000)."),
                "face_boxes": {"type": "array", "description": "highlight: caller face boxes [{start_ms,end_ms,area_permille}] (no detector)."},
                "words": {"type": "array", "description": "filler-remove: caller word timings [{start_ms,end_ms,text}] (required, never invented)."},
                "pad_ms": num_prop("filler-remove: context kept around speech ms (default 80)."),
                "max_gap_ms": num_prop("filler-remove: cut inter-word gaps longer than this ms."),
                "remove_fillers": bool_prop("filler-remove: remove en/fa filler words (default true)."),
            }), &["action"]),
        rf("vector-motion", "Native Rust vector/motion renderer (no browser): action=svg renders an SVG subset (shapes/path/gradients/text/SMIL animate) to MP4 or PNG; action=lottie renders a Lottie JSON subset (shape/solid/null/text/precomp layers, animated transforms/paths/colours, bezier easing); action=text renders animated text with bundled Liberation Sans (Latin) + fa/ps shaping (caller font_path for fa/ps glyphs) (fade|slide|typewriter|pop|wave). Unsupported features are named in the result, never faked.",
            json!({
                "action": str_prop("svg | lottie | text."),
                "source": str_prop("Input .svg/.json file (svg/lottie)."),
                "text": str_prop("Text to animate (text action, fa/en)."),
                "output": str_prop("Output .mp4 or .png path."),
                "width": num_prop("Canvas width (default source)."),
                "height": num_prop("Canvas height (default from aspect)."),
                "fps": num_prop("Frame rate 1..=120 (default 30)."),
                "duration_ms": num_prop("MP4 duration ms (default source animation)."),
                "at_ms": num_prop("Single-frame time for PNG output."),
                "background": str_prop("Background colour e.g. #ffffff."),
                "frames_dir": str_prop("Also write frame_%04d.png sequence here."),
                "effect": str_prop("Text effect fade|slide|typewriter|pop|wave|none."),
                "color": str_prop("Text colour."),
                "font_size": num_prop("Text size px (default auto-fit)."),
                "font_path": str_prop("Caller font file (default bundled Liberation Sans)."),
            }), &["action", "output"]),
        rf("scene-3d", "Native Rust software 3D renderer (no GPU/browser): action=obj renders Wavefront OBJ (+.mtl diffuse; textures named unsupported), action=gltf renders a glTF 2.0 subset (.gltf/.glb meshes, node hierarchy, baseColorFactor; skins/animations/textures named unsupported), action=text extrudes glyph outlines (bundled Liberation Sans; fa/ps shaped, caller font_path for fa/ps glyphs), action=cube built-in coloured cube. Z-buffer rasteriser, flat|lambert shading, orbit camera keyframes, ground shadow, wireframe. Output MP4 or PNG, ffprobe-verified.",
            json!({
                "action": str_prop("obj | gltf | text | cube."),
                "source": str_prop("Input .obj/.gltf/.glb file (obj/gltf)."),
                "text": str_prop("Text to extrude (text action, fa/en)."),
                "output": str_prop("Output .mp4 or .png path."),
                "width": num_prop("Canvas width (default 1280)."),
                "height": num_prop("Canvas height (default 720)."),
                "fps": num_prop("Frame rate 1..=120 (default 30)."),
                "duration_ms": num_prop("MP4 duration ms (default 3000)."),
                "at_ms": num_prop("Single-frame time for PNG output."),
                "background": str_prop("Background top colour e.g. #101018."),
                "background_bottom": str_prop("Background bottom colour (gradient)."),
                "color": str_prop("Model base colour (cube/text/default material)."),
                "depth": num_prop("Text extrusion depth in em (default 0.35)."),
                "font_path": str_prop("Caller font file (default bundled Liberation Sans)."),
                "shading": str_prop("flat | lambert."),
                "orbit": bool_prop("Default full 360 orbit (default true; ignored with camera_keys)."),
                "azimuth_deg": num_prop("Start azimuth degrees (default -35)."),
                "elevation_deg": num_prop("Elevation degrees (default 18)."),
                "distance": num_prop("Camera distance (default auto-fit)."),
                "fov_deg": num_prop("Vertical FOV degrees (default 40)."),
                "spin_deg_per_sec": num_prop("Model spin around Y, deg/s."),
                "camera_keys": {"type": "array", "description": "Orbit keyframes [{at_ms,azimuth_deg,elevation_deg,distance,target:[x,y,z],fov_deg}], smoothstep interpolated."},
                "light_dir": {"type": "array", "description": "Direction toward light [x,y,z]."},
                "ambient": num_prop("Ambient light 0..1 (default 0.25)."),
                "specular": num_prop("Specular strength 0..1 (default 0.2)."),
                "wireframe": bool_prop("Wireframe overlay."),
                "shadow": bool_prop("Ground shadow (default true)."),
                "cull_backfaces": bool_prop("Backface culling (default true)."),
                "frames_dir": str_prop("Also write frame_%04d.png sequence here."),
            }), &["action", "output"]),
        rf("vfx", "Native Rust particles/VFX (no GPU/browser, deterministic seed): action=particles (preset fire|sparkles|snow|confetti, emitter keyframes, gravity/wind), light-leak, flare, glitch, rgb-split, scanlines, vhs, film-grain, speed-lines. Composites over source clip (audio kept), background, or transparent alpha (.webm VP9/.mov qtrle/.png; MP4 alpha refused). Output ffprobe-verified.",
            json!({
                "action": str_prop("particles | light-leak | flare | glitch | rgb-split | scanlines | vhs | film-grain | speed-lines."),
                "preset": str_prop("Particles preset fire | sparkles | snow | confetti (default fire)."),
                "source": str_prop("Optional clip to composite over / process."),
                "output": str_prop("Output .mp4/.webm/.mov/.png path."),
                "width": num_prop("Canvas width (default 1280)."),
                "height": num_prop("Canvas height (default 720)."),
                "fps": num_prop("Frame rate 1..=120 (default 30)."),
                "duration_ms": num_prop("Duration ms (default 3000)."),
                "at_ms": num_prop("Single-frame time for PNG output."),
                "background": str_prop("Background colour when no source."),
                "transparent": bool_prop("Alpha output (.webm/.mov/.png only)."),
                "seed": num_prop("Deterministic RNG seed (default 42)."),
                "intensity": num_prop("Effect strength 0..2 (default 1)."),
                "count": num_prop("Particle budget (0 = preset default)."),
                "gravity": num_prop("Gravity px/s^2 +down (preset default when absent)."),
                "wind": {"type": "array", "description": "Wind px/s^2 [x,y]."},
                "emitter_keys": {"type": "array", "description": "Emitter/light keyframes [{at_ms,x,y,rate}] normalised 0..1."},
                "color": str_prop("Tint override colour."),
                "frames_dir": str_prop("Also write frame_%04d.png sequence here."),
            }), &["action", "output"]),
        rf("audio-synth", "Native Rust audio synthesis (no weights/samples): action=music (mood calm|epic|happy|dark, chord progression + pad/bass/arp/motif/synth drums, bpm/key/duration/seed), sfx (preset whoosh|pop|click|riser|impact|notification), voice (preset pitch semitones via asetrate+atempo | robot | echo | telephone on source, video copied for mp4/mov/mkv), metronome (bpm, beats_per_bar, bars, count-in). WAV written by Rust; mp3/m4a/ogg/flac via ffmpeg. Output ffprobe-verified, LUFS measured on the file.",
            json!({
                "action": str_prop("music | sfx | voice | metronome."),
                "output": str_prop("Output .wav/.mp3/.m4a/.ogg/.flac path (voice also .mp4/.mov/.mkv)."),
                "source": str_prop("Voice source file (voice action)."),
                "mood": str_prop("Music mood calm | epic | happy | dark (default calm)."),
                "preset": str_prop("SFX whoosh|pop|click|riser|impact|notification; voice pitch|robot|echo|telephone."),
                "bpm": num_prop("Tempo 30..=240 music / 30..=300 metronome (0 = mood default / 120)."),
                "key": str_prop("Key e.g. C, Am, F#, Bb, Dm (empty = mood default)."),
                "duration_ms": num_prop("Duration ms (0 = default: music 30000, sfx per preset, metronome from bars)."),
                "seed": num_prop("Deterministic seed (default 42)."),
                "intensity": num_prop("Strength 0..2 (default 1)."),
                "semitones": num_prop("Voice pitch shift -12..=12."),
                "echo_delay_ms": num_prop("Voice echo delay ms (default 180)."),
                "echo_decay": num_prop("Voice echo decay 0..0.9 (default 0.35)."),
                "bars": num_prop("Metronome bars (0 = derive)."),
                "beats_per_bar": num_prop("Metronome beats per bar 1..=12 (default 4)."),
                "count_in_bars": num_prop("Leading count-in bars, distinct pitch."),
                "count_in_only": bool_prop("Render only the count-in."),
            }), &["action", "output"]),
        rf("photo", "Photo tools (no weights): action=slideshow (Ken Burns pan/zoom per photo, xfade transitions, optional music), collage (grid xstack, gaps/background, still PNG or video), before-after (animated slider divider, labels), beat-sync (photo cuts on measured music beats, onset-flux deterministic), parallax (caller grayscale depth map, native Rust depth displacement), orient (EXIF orientation parsed in Rust and applied). EXIF orientation is applied in every action and reported per photo. Output ffprobe-verified.",
            json!({
                "action": str_prop("slideshow | collage | before-after | beat-sync | parallax | orient."),
                "output": str_prop("Output .mp4/.mov/.mkv (collage/orient also .png/.jpg)."),
                "photos": {"type": "array", "items": {"type": "string"}, "description": "Photo paths in order (slideshow/collage/beat-sync)."},
                "before": str_prop("Before photo (before-after)."),
                "after": str_prop("After photo (before-after)."),
                "source": str_prop("Single photo (parallax/orient)."),
                "depth_map": str_prop("Grayscale depth map, bright = near (parallax)."),
                "music": str_prop("Music track (required beat-sync, optional elsewhere)."),
                "width": num_prop("Canvas width (default 1280)."),
                "height": num_prop("Canvas height (default 720)."),
                "fps": num_prop("Frame rate 1..=120 (default 30)."),
                "duration_ms": num_prop("Slideshow ms per photo / total ms other actions (0 = default)."),
                "transition_ms": num_prop("xfade transition ms (0 = hard cuts)."),
                "transition": str_prop("xfade kind fade|wipeleft|slideleft|circleopen|dissolve|... (default fade)."),
                "ken_burns": bool_prop("Ken Burns motion (default true)."),
                "motion": str_prop("auto | zoom-in | zoom-out | pan-left | pan-right | pan-up | pan-down | none."),
                "zoom": num_prop("Ken Burns zoom factor 1.0..=2.0 (default 1.15)."),
                "fit": str_prop("cover | contain (default cover)."),
                "background": str_prop("Background RRGGBB (contain/collage gaps)."),
                "cols": num_prop("Collage columns (0 = auto)."),
                "rows": num_prop("Collage rows (0 = auto)."),
                "gap_px": num_prop("Collage gap px (default 8)."),
                "slider_direction": str_prop("horizontal | vertical (before-after)."),
                "sweep": str_prop("ping-pong | forward | reverse (before-after)."),
                "before_label": str_prop("Before label text (optional)."),
                "after_label": str_prop("After label text (optional)."),
                "font_path": str_prop("Label font file (optional)."),
                "beats_per_photo": num_prop("Beats per photo (beat-sync, default 2)."),
                "cycle": bool_prop("Cycle photos to fill beat slots (default true)."),
                "strength_px": num_prop("Parallax displacement px 1..=120 (default 24)."),
                "parallax_direction": str_prop("horizontal | vertical | diagonal."),
                "apply_exif": bool_prop("Apply EXIF orientation (default true)."),
            }), &["action", "output"]),
        rf("social", "Social tools (no weights, not AI): action=safe-zone (approximate TikTok/Reels/Shorts UI danger zones burned on a still/video/blank canvas), captions (style pack hormozi word-pop | karaoke fill | minimal boxed | bold, caller SRT/cues/word timings, libass ASS burn with labelled drawtext fallback), hook (headline templates question|number|warning|curiosity|pov|mistake|before-after|plain, fa/en), progress-bar (burned bar growing with t/duration), loop-detect (dHash first/last frame similarity + best loop point, optional trimmed copy), thumbnails (A/B variant PNGs: frame times x grades x headline positions), draft (title/hashtag/description from caller transcript by deterministic keyword frequency, labelled not AI). Outputs ffprobe-verified.",
            json!({
                "action": str_prop("safe-zone | captions | hook | progress-bar | loop-detect | thumbnails | draft."),
                "source": str_prop("Source video (all except draft; safe-zone optional)."),
                "output": str_prop("Output file; thumbnails = prefix (<output>-a.png...); loop-detect optional trimmed copy; draft optional .txt/.json."),
                "platform": str_prop("tiktok | reels | shorts (safe-zone, default tiktok)."),
                "style": str_prop("hormozi | karaoke | minimal | bold (captions)."),
                "srt_path": str_prop("Caller SRT (captions)."),
                "cues": {"type": "array", "items": {"type": "object"}, "description": "Inline cues {start_ms,end_ms,text} (captions)."},
                "words": {"type": "array", "items": {"type": "object"}, "description": "Caller word timings {start_ms,end_ms,text} (hormozi/karaoke)."},
                "text": str_prop("Hook / thumbnail headline text."),
                "template": str_prop("question | number | warning | curiosity | pov | mistake | before-after | plain."),
                "duration_ms": num_prop("Hook display ms (0 = 3000)."),
                "color": str_prop("Accent RRGGBB (default FFE600)."),
                "bar_height": num_prop("Progress bar height px (0 = 8)."),
                "variants": num_prop("Thumbnail variants 2..=6 (0 = 4)."),
                "transcript": str_prop("Caller transcript text (draft)."),
                "transcript_path": str_prop("Transcript file (draft)."),
                "language": str_prop("fa | en | auto (default auto)."),
                "font_path": str_prop("Font file e.g. a fa/ps font file (optional)."),
                "width": num_prop("Source-less safe-zone canvas width (0 = 1080)."),
                "height": num_prop("Source-less safe-zone canvas height (0 = 1920)."),
                "at_ms": num_prop("Safe-zone still / first thumbnail time ms."),
            }), &["action"]),
        rf("qc", "Delivery QC checker (measured, no AI, no weights): action=check (blackdetect/freezedetect/silencedetect ranges, loudnorm integrated LUFS + true peak + LRA, codec/aspect/fps/VFR, caller SRT caption overlaps + reading speed fa/en rules of thumb + approximate safe-zone position; verdict pass|warn|fail in result, optional .json/.html report via output), fix (trim head/tail black+silence + two-pass loudnorm to preset, re-checks written file). Presets youtube -14 LUFS | tv -23 EBU R128 | podcast -16 | social -14 9:16.",
            json!({
                "action": str_prop("check | fix."),
                "source": str_prop("Source media file."),
                "output": str_prop("check: optional report .json/.html; fix: fixed media output."),
                "preset": str_prop("youtube | tv | podcast | social (default youtube)."),
                "target_lufs": num_prop("Override loudness target LUFS (0 = preset)."),
                "true_peak_db": num_prop("Override true-peak ceiling dBTP (0 = -1)."),
                "srt_path": str_prop("Caller SRT for caption checks."),
                "language": str_prop("fa | en | auto (reading speed)."),
                "platform": str_prop("tiktok | reels | shorts for safe-zone check."),
                "caption_y": num_prop("Caption centre-y fraction 0..1 (0 = 0.88)."),
                "min_span_ms": num_prop("Min black/freeze/silence span ms (0 = 500)."),
                "fix_trim": bool_prop("fix: trim head/tail (default true)."),
                "fix_loudness": bool_prop("fix: loudnorm (default true)."),
            }), &["action", "source"]),
        rf("archive", "Project archive (native Rust ustar + SHA-256 manifest, no weights): action=pack (bundle .aliproject + used media/fonts/LUTs/captions into .alipack, paths rewritten bundle-relative, missing assets refuse unless allow_missing), unpack (verify checksums, extract traversal-safe, relink paths, report still-missing), verify/list/checksum (manifest vs measured hashes, verdict pass|fail), snapshot/snapshots (version history copies), diff (clips added/removed/changed between two projects), consolidate (copy only used media, trim to used span + handles_ms re-encoded, drop unused bin entries).",
            json!({
                "action": str_prop("pack | unpack | verify | list | snapshot | snapshots | diff | consolidate | checksum."),
                "project_path": str_prop(".aliproject for pack/snapshot/diff(left)/consolidate."),
                "pack_path": str_prop(".alipack for unpack/verify/list/checksum."),
                "output": str_prop("pack: bundle path; unpack/consolidate: directory; snapshot: optional file."),
                "other_project_path": str_prop("diff: newer project; checksum: single file to hash."),
                "snapshot_dir": str_prop("Snapshot directory (default ali-studio-snapshots)."),
                "snapshot_name": str_prop("Snapshot human name."),
                "extra_files": {"type": "array", "items": {"type": "string"}, "description": "Extra files to bundle (fonts/LUTs/...)."},
                "allow_missing": bool_prop("pack: bundle despite missing assets (named)."),
                "overwrite": bool_prop("unpack/snapshot/consolidate: replace existing output."),
                "trim": bool_prop("consolidate: trim to used span + handles (default true)."),
                "handles_ms": num_prop("consolidate handle margin ms (default 1000)."),
            }), &["action"]),
        rf("draw-anim", "Drawing / frame animation (native Rust rasteriser, no weights): action=render (PNG sequence -> MP4 via shared render_frames, optional audio loudnorm -14), frames (PNG sequence only), frame-png (one frame, onion=true composites red/green ghosts preview-only), shape-render (feed frames to an existing animation shape execute_real: pencil2d|krita-animation|opentoonz|tahoma2d|synfig|grease-pencil|tupitube|wick|enve|glaxnimate|aseprite|piskel|libresprite, shape_spec fields merged), validate. Project = {width,height,fps,background,frames:[{hold_ms,elements:[{kind:stroke|eraser|line|rect|ellipse|polygon,points:[[x,y] normalised],x,y,w,h,color:{r,g,b,a},fill,width}]}]} inline or project_path.",
            json!({
                "action": str_prop("render | frames | frame-png | shape-render | validate."),
                "project": obj_prop("Inline DrawProject {width,height,fps,background,frames}."),
                "project_path": str_prop("Path to a DrawProject JSON file."),
                "output": str_prop("render/shape-render: MP4; frames: directory; frame-png: PNG."),
                "frames_dir": str_prop("PNG sequence directory (default <output>.frames, scratch-removed unless keep_frames)."),
                "frame": num_prop("frame-png frame index (default 0)."),
                "onion": bool_prop("frame-png: composite onion ghosts (preview only)."),
                "audio_path": str_prop("Optional caller audio (loudnorm -14 LUFS)."),
                "shape": str_prop("shape-render animation shape name (default pencil2d)."),
                "shape_spec": obj_prop("Extra shape-spec fields merged under generated execute_real fields."),
                "keep_frames": bool_prop("Keep scratch PNG sequence after render."),
            }), &["action"]),
        rf("node-graph", "Node graph composer (effects/shapes/decorate/merge/output DAG, persisted in .aliproject): execute_real=false validates + topo-orders with zero files written; execute_real=true renders segment by segment (effect runs collapse into ONE ffmpeg pass, shape nodes dispatch execute_real, plan-only shapes refuse with named blocker, fan-in only via merge, fan-out materialises once, output with no effects copies labelled). Graph JSON: {nodes:[{id,label,x,y,kind:source|effect|shape|decorate|merge|output,...}],wires:[{from,to}]} or project_path to a .aliproject with a saved graph.",
            json!({
                "graph": obj_prop("Inline NodeGraph {nodes, wires}."),
                "project_path": str_prop(".aliproject holding a saved node_graph."),
                "execute_real": bool_prop("false = plan/validate only (default); true = render."),
                "work_dir": str_prop("Scratch dir for segment files (kept, named per node)."),
            }), &[]),
        rf("script", "Sandboxed rhai automation (pure Rust, no file/process/network access; host API only: clips/media/rename_clip/trim_clip/move_clip/split_clip/delete_clip/set_clip_enabled/set_clip_speed/add_marker/set_media_path/batch_add/log/pad/frames/seconds). Transactional on a project clone; dry_run defaults true and writes nothing; apply (dry_run=false) needs out_project_path different from project_path. Limits: 256 KiB source, operation + wall-clock caps. See docs/SCRIPTING.md.",
            json!({
                "source": str_prop("Inline rhai source."),
                "script_file": str_prop("Path to a .rhai file (source wins)."),
                "project_path": str_prop("Input .aliproject (empty = empty project)."),
                "out_project_path": str_prop("Apply target; must differ from input."),
                "queue_path": str_prop("Batch queue JSON for batch_add."),
                "dry_run": bool_prop("Default true."),
                "timeout_ms": num_prop("Wall-clock cap (default 5000, max 30000)."),
                "max_operations": num_prop("Rhai operation cap."),
            }), &[]),
        rf("grade", "Colour grading suite (no weights): action=grade (lift/gamma/gain wheels per channel + master/RGB curves + saturation + HSL secondary qualifier approx, composed in Rust into a generated 3D LUT applied via lut3d tetrahedral), curves (ffmpeg curves filter with caller points), match (shot matching: per-channel frame mean/std measured in Rust source vs reference, clamped affine baked into LUT, after-stats re-measured), lut-export (bake grade to .cube), stats (frame mean/std + luma histogram).",
            json!({
                "action": str_prop("grade | curves | match | lut-export | stats."),
                "source": str_prop("Source media file."),
                "output": str_prop("Rendered media / .cube (lut-export) / optional stats JSON."),
                "reference": str_prop("match: reference clip/image."),
                "lift": {"type": "array", "items": {"type": "number"}, "description": "Lift RGB -0.5..=0.5."},
                "gamma": {"type": "array", "items": {"type": "number"}, "description": "Gamma RGB -0.9..=2 (0 neutral)."},
                "gain": {"type": "array", "items": {"type": "number"}, "description": "Gain RGB 0..=3 (1 neutral)."},
                "saturation": num_prop("Saturation multiplier 0..=3 (default 1)."),
                "curves": obj_prop("{master,red,green,blue: [[x,y],...]} points 0..=1."),
                "hsl": obj_prop("{hue_center_deg,hue_width_deg,hue_shift_deg,sat_scale,lum_scale} qualifier approx."),
                "lut_size": num_prop("Generated LUT size 9..=65 (0 = 33)."),
                "at_ms": num_prop("Frame time for stats/match measurement."),
                "strength": num_prop("match strength 0..=1 (0 = full)."),
                "match_saturation": bool_prop("match std spread too (default true)."),
            }), &["action"]),
        rf("restore", "Audio restoration (classic DSP, no weights): action=declip (adeclip), declick (adeclick), hum (highpass + bandreject 50/60Hz harmonics), wind (140Hz HP + FFT denoise), denoise (afftdn), dialogue (EQ/compressor/de-esser presets clarity|warm|podcast|broadcast with loudnorm target), chain (steps list in one pass), analyze (measure only). Before/after measured in Rust: peak/RMS dBFS, clipped %, clicks/min estimate, Goertzel hum levels, LUFS.",
            json!({
                "action": str_prop("declip | declick | hum | wind | denoise | dialogue | chain | analyze."),
                "source": str_prop("Source media file."),
                "output": str_prop("Restored output (audio or video container)."),
                "hum_hz": num_prop("Mains 50 or 60 (0 = 50)."),
                "nr_db": num_prop("Noise reduction dB for wind/denoise (0 = default)."),
                "preset": str_prop("dialogue: clarity | warm | podcast | broadcast."),
                "steps": {"type": "array", "items": {"type": "string"}, "description": "chain steps e.g. [declip,hum,dialogue:clarity]."},
                "target_lufs": num_prop("Final loudnorm LUFS (0 = preset/none)."),
            }), &["action", "source"]),
        rf("video360", "360 video (ffmpeg v360, mono, no weights): action=reframe (equirect/hequirect -> flat, yaw/pitch/roll/h_fov keyframes interpolated in Rust and sent per-frame via sendcmd), planet (little planet stereographic pitch +90, tunnel=true pitch -90), vr180 (equirect -> half-equirect, or hequirect input -> flat), stabilise (counter-rotate caller roll_track gyro data; no horizon estimation model), info (dims + spherical metadata presence).",
            json!({
                "action": str_prop("reframe | planet | vr180 | stabilise | info."),
                "source": str_prop("Source 360 media file."),
                "output": str_prop("Output media file."),
                "input_projection": str_prop("equirect (default) | hequirect."),
                "yaw": num_prop("Yaw degrees -180..=180."),
                "pitch": num_prop("Pitch degrees -180..=180."),
                "roll": num_prop("Roll degrees -180..=180."),
                "h_fov": num_prop("Horizontal FOV degrees (0 = default)."),
                "width": num_prop("Output width (0 = default)."),
                "height": num_prop("Output height (0 = default)."),
                "keyframes": {"type": "array", "items": {"type": "object"}, "description": "[{at_ms,yaw,pitch,roll,h_fov}] view keyframes."},
                "roll_track": {"type": "array", "items": {"type": "object"}, "description": "stabilise [{at_ms,roll_deg}] caller gyro track."},
                "output_projection": str_prop("stabilise: equirect (default) | flat."),
                "tunnel": bool_prop("planet: tunnel instead of little planet."),
            }), &["action", "source"]),
        rf("tracker", "Point tracker (native Rust NCC template matching, no weights): action=track measures points [{x,y} normalised] per frame with subpixel refinement, velocity prediction, occlusion confidence (peak NCC; occluded = predicted position, search grows to re-acquire); attach follows point 0 with overlay_path image and/or text label (hidden while occluded unless show_occluded); stabilise shifts frames so the point follows a smoothed trajectory (zoom crop). attach/stabilise accept a caller track from a prior track run. Translation only, working size capped 960x540 default.",
            json!({
                "action": str_prop("track | attach | stabilise."),
                "source": str_prop("Source media file."),
                "output": str_prop("attach/stabilise output MP4."),
                "points": {"type": "array", "items": {"type": "object"}, "description": "[{x,y}] normalised initial points (1..=8)."},
                "patch": num_prop("Template patch px (0 = 31)."),
                "search_radius": num_prop("Search radius px/frame (0 = 48)."),
                "min_confidence": num_prop("Occlusion threshold on peak NCC (0 = 0.55)."),
                "update_template": bool_prop("Slowly adapt template on confident frames."),
                "overlay_path": str_prop("attach overlay image (alpha honoured)."),
                "overlay_width": num_prop("attach overlay width px (0 = 160)."),
                "text": str_prop("attach text label (fa shaping)."),
                "text_size": num_prop("attach text size px (0 = 36)."),
                "color": str_prop("attach colour RRGGBB."),
                "offset_x": num_prop("attach offset normalised x."),
                "offset_y": num_prop("attach offset normalised y."),
                "marker": bool_prop("attach marker box + cross."),
                "show_occluded": bool_prop("attach keep visible while occluded."),
                "smooth": num_prop("stabilise smoothing 0..=1 (0 = 0.8)."),
                "zoom": num_prop("stabilise zoom crop (0 = 1.15)."),
                "track": {"type": "array", "items": {"type": "object"}, "description": "Caller track samples from a prior track run."},
            }), &["action", "source"]),
        rf("object-remove", "Object removal (classical inpaint, no model): action=remove fills a caller mask (rect|ellipse|image white=remove, optionally moving with a tracked point or caller track) by temporal same-pixel fill then diffusion (fast-marching) fill, feathered edge; delogo uses ffmpeg delogo/removelogo interpolation at full res for a static box/mask; wire is a thin-mask remove. Detailed texture under large masks smears (labelled); temporal_percent reports how much was truly revealed background.",
            json!({
                "action": str_prop("remove | delogo | wire."),
                "source": str_prop("Source media file."),
                "output": str_prop("Output MP4."),
                "mask_kind": str_prop("rect | ellipse | image."),
                "mask_x": num_prop("Mask box x normalised."),
                "mask_y": num_prop("Mask box y normalised."),
                "mask_w": num_prop("Mask box width normalised."),
                "mask_h": num_prop("Mask box height normalised."),
                "mask_path": str_prop("Mask image (white = remove)."),
                "method": str_prop("auto | temporal | patch."),
                "feather": num_prop("Edge feather px (0 = 4)."),
                "point": obj_prop("{x,y} normalised point to track; mask centre follows it."),
                "track": {"type": "array", "items": {"type": "object"}, "description": "Caller track; mask centre = point 0."},
            }), &["action", "source", "output"]),
        rf("green-screen", "Green-screen studio (ffmpeg chromakey+despill, no weights): action=key replaces background with caller plate_path (or transparent qtrle .mov without a plate), blur-bg blurs the plate behind the subject (virtual background), matte exports alpha as gray video/PNG, sample measures key colour at a point. Chain: yuva444p chromakey (similarity 0.10 default; ffmpeg default does not key exact green) -> matte choke erosion + feather gblur -> despill AFTER key -> overlay -> optional light-wrap inner-edge band. key_color auto samples the corner.",
            json!({
                "action": str_prop("key | blur-bg | matte | sample."),
                "source": str_prop("Source green/blue-screen media."),
                "output": str_prop("Output media (.mov for transparent key)."),
                "plate_path": str_prop("Background plate image/video."),
                "key_color": str_prop("RRGGBB hex or auto (default 00ff00)."),
                "key_type": str_prop("green | blue (default from key colour)."),
                "similarity": num_prop("chromakey similarity (0 = 0.10)."),
                "blend": num_prop("chromakey blend (0 = 0.10)."),
                "despill": num_prop("Despill strength 0..=1 (default 1, -1 = off)."),
                "choke": num_prop("Matte erosion passes (default 1, -1 = none)."),
                "feather": num_prop("Matte feather sigma (0 = 1.2, -1 = none)."),
                "light_wrap": num_prop("Light wrap strength 0..=1 (0 = off)."),
                "blur_sigma": num_prop("blur-bg plate blur sigma (0 = 12)."),
                "sample_x": num_prop("sample point x normalised."),
                "sample_y": num_prop("sample point y normalised."),
            }), &["action", "source"]),
        rf("hdr", "HDR (zscale/tonemap, no weights): action=info probes colour metadata (primaries/transfer/matrix/range, pix_fmt/bit depth, mastering-display + MaxCLL/MaxFALL SEI from frame side data); tonemap converts PQ/HLG to SDR BT.709 (zscale linear + tonemap operator hable|mobius|reinhard|gamma|linear|clip, peak from mastering/CLL or peak_nits; SDR input refused unless force); to-hdr expands SDR into 10-bit BT.2020 PQ (mastering/CLL SEI written) or HLG — labelled HDR-ish, no highlight detail invented; scopes renders histogram/waveform/vectorscope + signalstats on native bit-depth planes (no 8-bit down-conversion). Dolby Vision/HDR10+ dynamic metadata not handled.",
            json!({
                "action": str_prop("info | tonemap | to-hdr | scopes."),
                "source": str_prop("Source media file."),
                "output": str_prop("tonemap/to-hdr output media; scopes output directory."),
                "algorithm": str_prop("tonemap operator (default hable)."),
                "peak_nits": num_prop("Source/target peak nits 100..=10000 (0 = metadata or 1000)."),
                "desat": num_prop("tonemap desaturation 0..=10 (default 0, -1 = ffmpeg 2)."),
                "transfer": str_prop("to-hdr: pq (default) | hlg."),
                "expansion": num_prop("to-hdr highlight expansion 0..=1 (0 = 0.35)."),
                "at_ms": num_prop("scopes frame time ms."),
                "force": bool_prop("tonemap an SDR-labelled source anyway."),
            }), &["action", "source"]),
        rf("retime", "Retiming (ffmpeg minterpolate/tmix, classic motion estimation, no AI/weights): action=slowmo (speed<1, interpolate then stretch, atempo audio), interpolate (fps conversion, duration preserved), blend (tmix frame blending/ghosting), timelapse (speed-up or every-Nth-frame interval), hyperlapse (speed-up + vidstab/deshake stabilise + crop zoom). Modes mci|blend|dup|framerate with mc/me/search controls; result duration/fps measured, frame count from container when present. Distinct from timeline clip speed.",
            json!({
                "action": str_prop("slowmo | interpolate | blend | timelapse | hyperlapse."),
                "source": str_prop("Source media file."),
                "output": str_prop("Output media file."),
                "speed": num_prop("Speed multiplier (slowmo/blend <=1, timelapse/hyperlapse >1)."),
                "target_fps": num_prop("Output fps 1..=240 (0 = default per action)."),
                "mode": str_prop("mci | blend | dup | framerate."),
                "mc_mode": str_prop("obmc | aobmc."),
                "me_mode": str_prop("bidir | bilat."),
                "search_param": num_prop("minterpolate search 4..=256 (0 = 32)."),
                "scene_detect": bool_prop("minterpolate scene-change detection (default true)."),
                "blend_frames": num_prop("blend tmix frames 2..=16 (0 = 4)."),
                "interval": num_prop("timelapse keep every Nth frame."),
                "stabilise": str_prop("auto | vidstab | deshake | none."),
                "zoom": num_prop("hyperlapse crop zoom 1..=2 (0 = 1.1)."),
                "audio": str_prop("keep (atempo) | drop."),
            }), &["action", "source", "output"]),
        rf("scale", "Scaling (ffmpeg swscale, no AI/weights): action=resize|upscale|downscale with lanczos|spline|bicubic|bilinear|area|gauss|sinc|neighbor, optional denoise-before-scale (hqdn3d|nlmeans) and unsharp post sharpen; superres is the classical denoise+spline+sharpen chain labelled NOT AI (no invented detail); fit letterboxes with pad colour, fill-crop centre-crops to cover, blur-bars fills with a blurred darkened copy behind the fitted video. Output dims/duration measured.",
            json!({
                "action": str_prop("resize | upscale | downscale | superres | fit | fill-crop | blur-bars."),
                "source": str_prop("Source media file."),
                "output": str_prop("Output media file."),
                "width": num_prop("Target width (0 = derive)."),
                "height": num_prop("Target height (0 = derive)."),
                "scale": num_prop("Scale factor 0.1..=8."),
                "algorithm": str_prop("Resampling algorithm."),
                "sharpen": num_prop("Post sharpen 0..=5 (superres default 0.8)."),
                "denoise": str_prop("none | hqdn3d | nlmeans (before scaling)."),
                "denoise_strength": num_prop("Denoise strength 0..=10."),
                "pad_color": str_prop("fit pad colour RRGGBB."),
                "blur_sigma": num_prop("blur-bars sigma 1..=60 (0 = 24)."),
                "darken": num_prop("blur-bars darken 0..=1 (0 = 0.25)."),
            }), &["action", "source", "output"]),

        rf("podcast", "Podcast editor (standalone module, no weights): action=align (multitrack voice alignment by waveform cross-correlation, shared audio required, uncorrelated refuses not_measured; with output also mixes), mix (per-track offset/gain/pan, optional align, loudnorm podcast -16 LUFS default, chapters embedded), clean (caller word timings filler/silence removal or measured silence shrink), chapters (caller chapters or auto from silence gaps, ffmetadata embed ffprobe-verified, YouTube text), audiogram (cover/gradient + animated waveform + fa-shaped title), transcript-edit (caller words + cut_ranges, chapters remapped; no transcript = refused, timings never invented).",
            json!({
                "action": str_prop("align | mix | clean | chapters | audiogram | transcript-edit."),
                "source": str_prop("Source audio (clean/chapters/audiogram/transcript-edit)."),
                "output": str_prop("Output audio/video file."),
                "tracks": arr_prop("Voice tracks [{path,name?,offset_ms?,gain_db?,pan?}] (align/mix)."),
                "align": bool_prop("mix: align tracks by correlation first."),
                "target_lufs": num_prop("Target loudness (0 = -16 podcast)."),
                "words": arr_prop("Caller word timings [{start_ms,end_ms,text}] (clean/transcript-edit)."),
                "cut_ranges": arr_prop("Explicit cut ranges [{start_ms,end_ms}] (transcript-edit)."),
                "remove_fillers": bool_prop("Remove conservative en/fa fillers."),
                "max_gap_ms": num_prop("Cut gaps longer than this ms."),
                "silence_db": num_prop("Silence threshold dB (0 = -35)."),
                "min_silence_ms": num_prop("Minimum silence to cut (0 = 700)."),
                "chapters": arr_prop("Chapters [{start_ms,title}] embed/remap."),
                "auto_chapters": bool_prop("Derive chapters from silence gaps."),
                "min_chapter_ms": num_prop("Auto chapter minimum length."),
                "cover": str_prop("Audiogram cover image."),
                "title": str_prop("Audiogram title (fa shaped)."),
                "subtitle": str_prop("Audiogram subtitle."),
                "width": num_prop("Audiogram width (0 = 1080)."),
                "height": num_prop("Audiogram height (0 = 1080)."),
                "style": str_prop("wave | cline | freq."),
                "color": str_prop("Waveform colour RRGGBB."),
            }), &["action"]),
        rf("tutorial", "Tutorial/screencast annotation (caller events only, never detected): action=cursor (highlight ring + click pulse from move/click events), zoom (smooth zoom-to-region keyframes, crop+bilinear), keys (keystroke label bar, fa shaped), blur (sensitive-region box blur, optional track points), full (all layers, annotations mapped through zoom). Native Rust raster over decoded frames at capped working size.",
            json!({
                "action": str_prop("cursor | zoom | keys | blur | full."),
                "source": str_prop("Source screen recording."),
                "output": str_prop("Output MP4."),
                "events": arr_prop("Events [{at_ms,kind:move|click|key,x,y,text?,duration_ms?}] normalised coords."),
                "zooms": arr_prop("Zoom regions [{start_ms,end_ms,x,y,zoom?,ease_ms?}]."),
                "blurs": arr_prop("Blur regions [{start_ms,end_ms,x,y,w,h,radius?,track:[{at_ms,x,y}]}]."),
                "cursor_radius": num_prop("Highlight radius px (0 = 26)."),
                "color": str_prop("Highlight colour RRGGBB."),
                "click_ms": num_prop("Click pulse duration (0 = 600)."),
                "max_width": num_prop("Working width cap (0 = 1280)."),
                "max_height": num_prop("Working height cap (0 = 720)."),
            }), &["action", "source", "output"]),
        rf("dataviz", "Animated data visualisation (native Rust raster, no browser/library): action=bar|line|pie|counter from caller data[] / csv_path (label,value[,color]) / json_path, eased reveal + hold, Persian labels shaped, optional fa_digits. Transparent output needs .mov (qtrle/prores alpha re-probed; VP9/AV1 WebM alpha dropped by ffmpeg and refused, never faked).",
            json!({
                "action": str_prop("bar | line | pie | counter."),
                "output": str_prop("Output mp4/mov/mkv/webm (transparent: .mov)."),
                "data": arr_prop("Points [{label,value,color?}]."),
                "csv_path": str_prop("CSV file label,value[,color]."),
                "json_path": str_prop("JSON file [{label,value}] or {data:[...]}."),
                "title": str_prop("Chart title (fa shaped)."),
                "subtitle": str_prop("Chart subtitle."),
                "width": num_prop("Canvas width (0 = 1280)."),
                "height": num_prop("Canvas height (0 = 720)."),
                "duration_ms": num_prop("Duration (0 = 4000)."),
                "fps": num_prop("FPS (0 = 30)."),
                "background": str_prop("Background RRGGBB."),
                "transparent": bool_prop("Transparent background (.mov only)."),
                "alpha_codec": str_prop("qtrle | prores."),
                "fa_digits": bool_prop("Persian digits in values."),
                "prefix": str_prop("Counter prefix."),
                "suffix": str_prop("Counter suffix."),
                "decimals": num_prop("Value decimals."),
                "show_values": bool_prop("Show value labels (default true)."),
            }), &["action", "output"]),
        rf("map-route", "Map route animation (native Rust drawn map, NO tiles downloaded): action=route|info from caller coords[] [{lat,lon,ele?,label?}] / gpx_path (trkpt/rtept/wpt) / geojson_path (LineString/Multi/Feature, [lon,lat]), markers[] pins, style dark|light|terrain|blueprint, follow camera, haversine distance + elevation counters, compass/scale bar/graticule. Background is a stylised drawing, not real cartography.",
            json!({
                "action": str_prop("route | info."),
                "output": str_prop("Output MP4 (route)."),
                "coords": arr_prop("Route [{lat,lon,ele?,label?}]."),
                "gpx_path": str_prop("GPX file."),
                "geojson_path": str_prop("GeoJSON file."),
                "markers": arr_prop("Pins [{lat,lon,label?}]."),
                "title": str_prop("Title (fa shaped)."),
                "subtitle": str_prop("Subtitle."),
                "style": str_prop("dark | light | terrain | blueprint."),
                "route_color": str_prop("Route colour RRGGBB."),
                "width": num_prop("Canvas width (0 = 1280)."),
                "height": num_prop("Canvas height (0 = 720)."),
                "duration_ms": num_prop("Duration (0 = 6000)."),
                "fps": num_prop("FPS (0 = 30)."),
                "follow": bool_prop("Follow camera on route head."),
                "follow_zoom": num_prop("Follow zoom (default 2.5)."),
                "fa_digits": bool_prop("Persian digits in counters."),
                "show_distance": bool_prop("Distance counter (default true)."),
                "audio_path": str_prop("Audio carried into MP4."),
            }), &["action"]),
        rf("lyric-video", "Lyric video (native Rust): action=kinetic|karaoke|visualizer|full from caller lines[] [{start_ms,end_ms,text,words?}] / srt_path / lrc_path, style kinetic|karaoke|minimal|bold, native FFT spectrum bars + beat pulse (onset-flux detection or caller bpm), fa shaping. Word timings caller or proportional-labelled; lyrics never invented/transcribed.",
            json!({
                "action": str_prop("kinetic | karaoke | visualizer | full."),
                "output": str_prop("Output MP4."),
                "lines": arr_prop("Lines [{start_ms,end_ms,text,words?}]."),
                "srt_path": str_prop("SRT lyrics file."),
                "lrc_path": str_prop("LRC lyrics file."),
                "audio_path": str_prop("Song audio (mux + spectrum/beats)."),
                "title": str_prop("Title (fa shaped)."),
                "style": str_prop("kinetic | karaoke | minimal | bold."),
                "width": num_prop("Canvas width (0 = 1280)."),
                "height": num_prop("Canvas height (0 = 720)."),
                "duration_ms": num_prop("Duration (0 = audio/last line)."),
                "fps": num_prop("FPS (0 = 30)."),
                "background": str_prop("Background RRGGBB."),
                "background2": str_prop("Gradient end RRGGBB."),
                "bg_image": str_prop("Background image."),
                "text_color": str_prop("Text RRGGBB."),
                "accent_color": str_prop("Accent RRGGBB."),
                "bpm": num_prop("Caller BPM (0 = detect)."),
                "bars": num_prop("Spectrum bars (0 = 48)."),
            }), &["action", "output"]),
        rf("sports", "Sports telestration (native Rust raster): action=telestrate|freeze|scorebug|full over caller source clip; annotations[] [{kind:arrow|circle|ellipse|spotlight|line|zone|label,start_ms,end_ms,x,y,x2,y2,radius,rx,ry,color,label,draw_ms,track:[{at_ms,x,y}]}] normalised coords interpolated, never detected; freezes[] [{at_ms,hold_ms,annotations}] hold frame + draw-on; scorebug {home,away,home_score,away_score,clock,period,template:classic|minimal|broadcast,position,events,running_clock}.",
            json!({
                "action": str_prop("telestrate | freeze | scorebug | full."),
                "source": str_prop("Source match clip."),
                "output": str_prop("Output MP4."),
                "annotations": arr_prop("Annotations (see description)."),
                "freezes": arr_prop("Freeze segments [{at_ms,hold_ms,annotations}]."),
                "scorebug": obj_prop("Scorebug object (see description)."),
                "max_width": num_prop("Working width cap (0 = 1280)."),
                "max_height": num_prop("Working height cap (0 = 720)."),
            }), &["action", "source", "output"]),
        rf("whiteboard", "Whiteboard animation (native Rust): action=render|scenes|text, output, scenes[] [{svg_path,image_path,text,caption,draw_ms,hold_ms,color}] SVG strokes revealed by arc length, PNG ink in reading order, text by character; title, board=white|chalk|paper|dark, hand drawn marker, keep_previous grid, audio_path.", json!({"action": str_prop("render | scenes | text."), "output": str_prop("Output MP4."), "scenes": arr_prop("Scenes [{svg_path,image_path,text,caption,draw_ms,hold_ms,color}]."), "svg_path": str_prop("Single-scene SVG."), "image_path": str_prop("Single-scene line art."), "text": str_prop("Single-scene text."), "title": str_prop("Board title."), "board": str_prop("white|chalk|paper|dark."), "hand": bool_prop("Drawn hand (default true)."), "keep_previous": bool_prop("Accumulate grid."), "audio_path": str_prop("Caller audio."), "width": num_prop("Width."), "height": num_prop("Height."), "fps": num_prop("FPS."), "draw_ms": num_prop("Default draw ms."), "hold_ms": num_prop("Default hold ms.")}), &["action","output"]),
        rf("meme", "Meme/short pack (native Rust raster): action=caption|reaction|duet|stitch|full, source, second_source, output, top_text, bottom_text, caption_style=classic|subtitle|bold|karaoke, caption_text, words[] [{start_ms,end_ms,text}], layout, pip_position.", json!({"action": str_prop("caption|reaction|duet|stitch|full."), "source": str_prop("Main clip/image."), "second_source": str_prop("Partner clip/image."), "output": str_prop("Output MP4."), "top_text": str_prop("Top impact text."), "bottom_text": str_prop("Bottom impact text."), "caption_style": str_prop("classic|subtitle|bold|karaoke."), "caption_text": str_prop("Caption text."), "words": arr_prop("Karaoke words [{start_ms,end_ms,text}]."), "layout": str_prop("vertical|horizontal."), "pip_position": str_prop("Reaction corner."), "width": num_prop("Width."), "height": num_prop("Height."), "duration_ms": num_prop("Still duration.")}), &["action","source","output"]),
        rf("tour", "Real-estate/product tour (native Rust): action=render|floorplan|full, output, photos[] [{path,label,description,duration_ms}], title, subtitle, price, currency, features[], contact, floorplan_path, markers[] [{x,y,label}] normalised, style=modern|luxury|minimal, audio_path.", json!({"action": str_prop("render|floorplan|full."), "output": str_prop("Output MP4."), "photos": arr_prop("Photos [{path,label,description,duration_ms}]."), "title": str_prop("Title."), "subtitle": str_prop("Subtitle."), "price": str_prop("Caller price."), "currency": str_prop("Currency label."), "features": arr_prop("Feature strings."), "contact": str_prop("Contact outro."), "floorplan_path": str_prop("Floorplan image."), "markers": arr_prop("Markers [{x,y,label}] normalised."), "style": str_prop("modern|luxury|minimal."), "audio_path": str_prop("Music."), "width": num_prop("Width."), "height": num_prop("Height."), "fps": num_prop("FPS."), "photo_ms": num_prop("Per-photo ms."), "fa_digits": bool_prop("Persian digits in price.")}), &["action","output"]),
        rf("event", "Event/wedding pack (native Rust): action=intro|photo-film|duck|highlight|credits|full, output, photos[] [{path,caption,duration_ms}], title, subtitle, date, venue, credits[] [{role,name}], thanks, speech_path+music_path (sidechain ducking), source+target_ms (deterministic highlight), style=wedding|birthday|corporate|minimal.", json!({"action": str_prop("intro|photo-film|duck|highlight|credits|full."), "output": str_prop("Output MP4/WAV."), "source": str_prop("Caller clip for highlight/duck mux."), "photos": arr_prop("Photos [{path,caption,duration_ms}]."), "title": str_prop("Caller names/title."), "subtitle": str_prop("Subtitle."), "date": str_prop("Date label."), "venue": str_prop("Venue."), "credits": arr_prop("Credits [{role,name}]."), "thanks": str_prop("Thanks line."), "speech_path": str_prop("Speech track."), "music_path": str_prop("Music track."), "target_ms": num_prop("Highlight target ms."), "style": str_prop("wedding|birthday|corporate|minimal."), "width": num_prop("Width."), "height": num_prop("Height."), "fps": num_prop("FPS."), "photo_ms": num_prop("Per-photo ms."), "fa_digits": bool_prop("Persian digits in date.")}), &["action","output"]),
        rf("news", "News broadcast pack (native Rust): action=lower-third|ticker|split|weather|breaking|full, output, source, second_source (split), channel, headline, name, title, location, ticker_items[], cities[] [{city,temp,condition,x,y}] caller weather, left_name, right_name, style=studio|classic|minimal.", json!({"action": str_prop("lower-third|ticker|split|weather|breaking|full."), "output": str_prop("Output MP4."), "source": str_prop("Caller clip."), "second_source": str_prop("Second guest clip."), "channel": str_prop("Channel bug."), "headline": str_prop("Breaking headline."), "name": str_prop("Lower-third name."), "title": str_prop("Lower-third title."), "location": str_prop("Location tag."), "ticker_items": arr_prop("Ticker headlines."), "cities": arr_prop("Cities [{city,temp,condition,x,y}]."), "left_name": str_prop("Split left name."), "right_name": str_prop("Split right name."), "style": str_prop("studio|classic|minimal."), "width": num_prop("Width."), "height": num_prop("Height."), "fps": num_prop("FPS."), "duration_ms": num_prop("Duration ms."), "fa_digits": bool_prop("Persian digits in temps.")}), &["action","output"]),
        rf("education", "Education pack (native Rust): action=quiz|flashcard|chapters|worksheet|full, output (MP4 or worksheet .html), worksheet_output, title, subject, questions[] [{question,options,correct_index,explanation}], cards[] [{front,back,hint}], chapters[] [{title,description}], countdown_s, style=classroom|playful|minimal.", json!({"action": str_prop("quiz|flashcard|chapters|worksheet|full."), "output": str_prop("Output MP4 or .html."), "worksheet_output": str_prop("Worksheet HTML beside full."), "title": str_prop("Lesson title."), "subject": str_prop("Subject."), "questions": arr_prop("Questions [{question,options,correct_index,explanation}]."), "cards": arr_prop("Cards [{front,back,hint}]."), "chapters": arr_prop("Chapters [{title,description}]."), "countdown_s": num_prop("Countdown seconds."), "style": str_prop("classroom|playful|minimal."), "width": num_prop("Width."), "height": num_prop("Height."), "fps": num_prop("FPS."), "audio_path": str_prop("Music."), "fa_digits": bool_prop("Persian digits.")}), &["action","output"]),
        rf("gaming", "Gaming montage (native Rust): action=montage|facecam|intro|outro|full, source, facecam, music_path, output, player, game, markers[] [{at_ms,kind=kill|highlight|death|clutch|ace,label,pre_ms,post_ms}] caller only never detected, style=neon|esports|minimal, facecam_position, beat_sync (cuts snapped to detected music beats, onset-flux labelled).", json!({"action": str_prop("montage|facecam|intro|outro|full."), "source": str_prop("Gameplay clip."), "facecam": str_prop("Facecam clip."), "music_path": str_prop("Music."), "output": str_prop("Output MP4."), "player": str_prop("Player name."), "game": str_prop("Game title."), "markers": arr_prop("Markers [{at_ms,kind,label,pre_ms,post_ms}]."), "style": str_prop("neon|esports|minimal."), "facecam_position": str_prop("bottom-right|bottom-left|top-right|top-left."), "facecam_scale": num_prop("Facecam width fraction."), "beat_sync": bool_prop("Snap cuts to music beats."), "width": num_prop("Width."), "height": num_prop("Height."), "fps": num_prop("FPS."), "fa_digits": bool_prop("Persian digits.")}), &["action","output"]),
        rf("cooking", "Cooking pack (native Rust): action=full|steps|ingredients|timer|guide, source optional clip, output, title, steps[] [{title,description,duration_ms,timer_s,start_ms}] caller recipe, ingredients[] [{name,amount}], style=warm|fresh|minimal. Guide draws top-down thirds/safe-margin overlay.", json!({"action": str_prop("full|steps|ingredients|timer|guide."), "source": str_prop("Optional clip."), "output": str_prop("Output MP4."), "title": str_prop("Recipe title."), "steps": arr_prop("Steps [{title,description,duration_ms,timer_s,start_ms}]."), "ingredients": arr_prop("Ingredients [{name,amount}]."), "style": str_prop("warm|fresh|minimal."), "width": num_prop("Width."), "height": num_prop("Height."), "fps": num_prop("FPS."), "audio_path": str_prop("Music."), "fa_digits": bool_prop("Persian digits.")}), &["action","output"]),
        rf("fitness", "Fitness pack (native Rust): action=full|timer|cards, source optional background clip, music_path (sidechain-ducked under synthesized cue beeps, beeps not voice), output, title, exercises[] [{name,work_s,rest_s,reps,note}] caller only, rounds, rest_s, prepare_s, style=energy|calm|minimal.", json!({"action": str_prop("full|timer|cards."), "source": str_prop("Optional background clip."), "music_path": str_prop("Music."), "output": str_prop("Output MP4."), "title": str_prop("Workout title."), "exercises": arr_prop("Exercises [{name,work_s,rest_s,reps,note}]."), "rounds": num_prop("Rounds."), "rest_s": num_prop("Default rest seconds."), "prepare_s": num_prop("Prepare countdown seconds."), "style": str_prop("energy|calm|minimal."), "width": num_prop("Width."), "height": num_prop("Height."), "fps": num_prop("FPS."), "fa_digits": bool_prop("Persian digits.")}), &["action","output"]),
        rf("subtitle-edit", "Subtitle editor (native Rust): action=check|edit|spellcheck|translate|snap|export, input .srt/.vtt/.ass or inline cues, output, ops[] [{kind shift|split|merge|set-text|delete|insert|retime|fix-overlaps,index,at_ms,delta_ms,factor,text}], dictionary (caller known words / translation), language fa|en|auto, media_path for waveform-onset snap. Basic embedded fa/en spellcheck; translation is caller-dictionary only, untranslated reported.", json!({"action": str_prop("check|edit|spellcheck|translate|snap|export."), "input": str_prop("Input subtitle file."), "cues": arr_prop("Inline cues [{start_ms,end_ms,text}]."), "output": str_prop("Output subtitle file."), "ops": arr_prop("Edit ops."), "dictionary": obj_prop("Caller dictionary."), "language": str_prop("fa|en|auto."), "media_path": str_prop("Media for snap."), "snap_window_ms": num_prop("Snap window ms.")}), &["action"]),
        rf("color-match", "Colour match + white balance (native Rust): action=white-balance|match|skin-protect|kelvin|stats, source, reference (match), output, strength 0..1, samples, skin_protect 0..1 (hue-band attenuation, no detection), saturation, hue_shift_deg, kelvin, tint, anchor_green. Multi-frame measured stats, gray-world gains with highlight cap + soft shoulder, one baked LUT.", json!({"action": str_prop("white-balance|match|skin-protect|kelvin|stats."), "source": str_prop("Source clip."), "reference": str_prop("Reference clip for match."), "output": str_prop("Output MP4."), "strength": num_prop("0..1."), "samples": num_prop("Frames sampled."), "skin_protect": num_prop("0..1."), "saturation": num_prop("Skin-protect saturation factor."), "hue_shift_deg": num_prop("Hue shift."), "kelvin": num_prop("Colour temperature."), "tint": num_prop("Green/magenta tint."), "anchor_green": bool_prop("Anchor WB to green.")}), &["action", "source"]),
        rf("export-farm", "Export farm (native Rust): action=run|plan, source, output directory, platforms[] youtube|shorts|reels|tiktok|x|square|podcast, title, description, transcript (deterministic draft, not AI), srt_path, burn_captions, fit pad|crop, loudness, qc auto-check after render. Per-platform upload-ready package media+thumbnail+captions+description+qc.json and manifest.json. Platform limits are caller-editable defaults.", json!({"action": str_prop("run|plan."), "source": str_prop("Source media."), "output": str_prop("Output directory."), "platforms": arr_prop("Platforms."), "title": str_prop("Title."), "description": str_prop("Description."), "transcript": str_prop("Caller transcript for draft."), "language": str_prop("fa|en|auto."), "srt_path": str_prop("Subtitle file."), "burn_captions": bool_prop("Burn captions."), "fit": str_prop("pad|crop."), "loudness": bool_prop("Loudnorm per platform."), "qc": bool_prop("QC auto-check."), "thumbnail_at_ms": num_prop("Thumbnail time."), "allow_long": bool_prop("Allow over-cap.")}), &["action", "source", "output"]),
        rf("privacy", "Caller-box privacy/spotlight/punch-in (native Rust): action=blur|pixelate|blackout|spotlight|punch-in|full, source, output, boxes[] [{label,start_ms,end_ms,x,y,w,h,keyframes[{at_ms,x,y,w,h}]}], markers[] [{at_ms,x,y,zoom,hold_ms,label}] caller-supplied only, nothing detected, strength, block_px, dim, feather, show_labels.", json!({"action": str_prop("blur|pixelate|blackout|spotlight|punch-in|full."), "source": str_prop("Source clip."), "output": str_prop("Output MP4."), "boxes": arr_prop("Caller tracked boxes (normalised)."), "markers": arr_prop("Caller punch-in markers."), "strength": num_prop("Blur factor 2..32."), "block_px": num_prop("Pixelate block."), "dim": num_prop("Spotlight dim 0..0.95."), "feather": num_prop("Feather px."), "show_labels": bool_prop("Draw labels."), "width": num_prop("Width."), "height": num_prop("Height."), "fps": num_prop("FPS.")}), &["action","source","output"]),
        rf("visualizer", "Audio visualizer pack (native Rust FFT): action=bars|circle|waveform|particles|full, audio_path, output, source/bg_image, title, artist, lines[] caller lyric timings synced (never transcribed), style=neon|sunset|mono|pastel, bars, particles, seed, transparent (.mov).", json!({"action": str_prop("bars|circle|waveform|particles|full."), "audio_path": str_prop("Caller audio."), "output": str_prop("Output MP4/MOV."), "source": str_prop("Background clip."), "bg_image": str_prop("Background image."), "title": str_prop("Title."), "artist": str_prop("Artist."), "lines": arr_prop("Lyric lines [{start_ms,end_ms,text,words}]."), "style": str_prop("neon|sunset|mono|pastel."), "bars": num_prop("Bars."), "particles": num_prop("Particles."), "seed": num_prop("Seed."), "width": num_prop("Width."), "height": num_prop("Height."), "duration_ms": num_prop("Duration."), "fps": num_prop("FPS."), "transparent": bool_prop("Transparent MOV.")}), &["action","audio_path","output"]),
        rf("intro-outro", "Intro/outro builder (native Rust, drawn graphics): action=intro|outro|subscribe|end-screen|full, channel, tagline, logo, source, music_path, style=zoom|slide|wipe|rings|minimal, theme=dark|light|brand, accent #RRGGBB, subscribe_text, cards[] [{title,subtitle,image,duration}] end screen.", json!({"action": str_prop("intro|outro|subscribe|end-screen|full."), "output": str_prop("Output MP4."), "channel": str_prop("Channel name."), "tagline": str_prop("Tagline."), "logo": str_prop("Logo image."), "source": str_prop("Background clip."), "music_path": str_prop("Music."), "style": str_prop("zoom|slide|wipe|rings|minimal."), "theme": str_prop("dark|light|brand."), "accent": str_prop("#RRGGBB."), "subscribe_text": str_prop("Subscribe label."), "subscribed_text": str_prop("Subscribed label."), "cards": arr_prop("End cards."), "width": num_prop("Width."), "height": num_prop("Height."), "duration_ms": num_prop("Duration."), "fps": num_prop("FPS."), "transparent": bool_prop("Transparent MOV.")}), &["action","output","channel"]),
        rf("stopmotion", "Stop-motion studio (native Rust): action=import|onion|hold|camera|full, frames[] caller capture images or source_dir scanned natural-sort, output, fps (12 default), hold (shoot on twos), holds[], onion ghosts +/-N opacity/tint, camera[] [{at_ms,zoom,x,y}] pan/zoom keyframes, audio_path.", json!({"action": str_prop("import|onion|hold|camera|full."), "frames": arr_prop("Caller capture image paths."), "source_dir": str_prop("Directory scanned for images."), "output": str_prop("Output MP4."), "audio_path": str_prop("Caller audio."), "fps": num_prop("Playback fps."), "hold": num_prop("Hold frames per capture."), "holds": arr_prop("Per-capture holds."), "onion": num_prop("Onion ghosts each side."), "onion_opacity": num_prop("Ghost opacity."), "onion_tint": bool_prop("Prev red / next green."), "camera": arr_prop("Camera keys [{at_ms,zoom,x,y}]."), "width": num_prop("Width."), "height": num_prop("Height.")}), &["action","output"]),
        rf("timelapse", "Timelapse deflicker/day-night/astro (native Rust): action=deflicker|day-night|astro|trails|full, source clip or frames[]/source_dir, output (MP4 or astro PNG), window/strength deflicker (measured luma), start_gain/end_gain/warmth ramp, shifts[]/align astro stacking, hold_s. Classic luminance smoothing, no model.", json!({"action": str_prop("deflicker|day-night|astro|trails|full."), "source": str_prop("Source clip."), "frames": arr_prop("Caller frame images."), "source_dir": str_prop("Directory scanned for images."), "output": str_prop("Output MP4/PNG."), "audio_path": str_prop("Caller audio."), "fps": num_prop("FPS."), "window": num_prop("Deflicker window frames."), "strength": num_prop("Deflicker strength 0..1."), "start_gain": num_prop("Ramp start gain."), "end_gain": num_prop("Ramp end gain."), "warmth": num_prop("Warmth shift -1..1."), "shifts": arr_prop("Astro shifts [[dx,dy]]."), "align": bool_prop("Centroid auto-align."), "hold_s": num_prop("Astro hold seconds."), "width": num_prop("Width."), "height": num_prop("Height.")}), &["action","output"]),
        rf("docscan", "Document scan video (native Rust): action=correct|flip|overlay|full, pages[] [{image,corners [[x,y]x4 TL,TR,BR,BL],title}] or images[], output, lines[] caller OCR text [{text,x,y,w,h,page}] overlaid (no OCR model run), page_s, flip_ms, highlight, enhance.", json!({"action": str_prop("correct|flip|overlay|full."), "pages": arr_prop("Pages [{image,corners,title}]."), "images": arr_prop("Page image paths."), "output": str_prop("Output MP4."), "audio_path": str_prop("Caller audio."), "lines": arr_prop("Caller OCR lines [{text,x,y,w,h,page}]."), "page_s": num_prop("Seconds per page."), "flip_ms": num_prop("Flip transition ms."), "highlight": bool_prop("Highlight text boxes."), "enhance": bool_prop("Contrast enhance."), "fps": num_prop("FPS."), "width": num_prop("Width."), "height": num_prop("Height.")}), &["action","output"]),

        rf("music-video", "Music video edit (native Rust): action=beat-cuts|lyric|visualizer|colour-pulse|full, output, source/sources[] caller clips, music_path/audio_path, title, artist, lines[] caller lyric timings, srt_path/lrc_path, style=neon|sunset|mono|pastel, cut_every_beats, min_cut_ms, bpm caller grid fallback, pulse_strength, bars. Beat detection is deterministic onset-flux, labelled; lyrics never transcribed.", json!({"action": str_prop("beat-cuts|lyric|visualizer|colour-pulse|full."), "output": str_prop("Output MP4."), "source": str_prop("Caller clip."), "sources": arr_prop("Caller clips cut on beats."), "music_path": str_prop("Caller music."), "audio_path": str_prop("Caller audio alias."), "title": str_prop("Song title."), "artist": str_prop("Artist."), "lines": arr_prop("Lyric lines [{start_ms,end_ms,text,words}]."), "srt_path": str_prop("Caller SRT lyrics."), "lrc_path": str_prop("Caller LRC lyrics."), "style": str_prop("neon|sunset|mono|pastel."), "cut_every_beats": num_prop("Beats per cut."), "min_cut_ms": num_prop("Minimum cut ms."), "bpm": num_prop("Caller BPM grid."), "pulse_strength": num_prop("Colour pulse 0..1."), "bars": num_prop("Spectrum bars."), "width": num_prop("Width."), "height": num_prop("Height."), "duration_ms": num_prop("Duration."), "fps": num_prop("FPS."), "fa_digits": bool_prop("Persian digits.")}), &["action","output"]),
        rf("interview", "Interview edit (native Rust): action=auto-switch|lower-thirds|quote-cards|full, output, cam_a, cam_b, audio_a/audio_b, name_a/role_a, name_b/role_b, title, lines[] caller transcript [{speaker,start_ms,end_ms,text,quote}], style=studio|news|minimal, switch_hold_ms, threshold_ratio, offset_b_ms, show_pip. Switching is measured audio level only; speakers never identified or transcribed.", json!({"action": str_prop("auto-switch|lower-thirds|quote-cards|full."), "output": str_prop("Output MP4."), "cam_a": str_prop("Camera A clip."), "cam_b": str_prop("Camera B clip."), "source": str_prop("Camera A alias."), "audio_a": str_prop("Audio A."), "audio_b": str_prop("Audio B."), "audio_path": str_prop("Quote-card audio."), "name_a": str_prop("Host name."), "role_a": str_prop("Host role."), "name_b": str_prop("Guest name."), "role_b": str_prop("Guest role."), "title": str_prop("Interview title."), "lines": arr_prop("Caller transcript lines."), "style": str_prop("studio|news|minimal."), "switch_hold_ms": num_prop("Minimum shot ms."), "threshold_ratio": num_prop("Louder ratio."), "offset_b_ms": num_prop("Camera B sync offset."), "show_pip": bool_prop("Other-camera PiP."), "width": num_prop("Width."), "height": num_prop("Height."), "duration_ms": num_prop("Duration."), "fps": num_prop("FPS.")}), &["action","output"]),
        rf("travel-vlog", "Travel vlog (native Rust): action=map|chapters|speed-ramp|photos|budget|full, output, source/sources[], photos[] [{path,label,day,at_ms,hold_ms}], coords[]/gpx_path/geojson_path/markers[] caller route (drawn map, no tiles), days[] [{day,title,location,start_ms,end_ms}], budget[] [{label,amount,currency,day}] caller prices, speed_keys[] [{at_ms,speed}], title, destination, music_path, style=sunset|ocean|minimal.", json!({"action": str_prop("map|chapters|speed-ramp|photos|budget|full."), "output": str_prop("Output MP4."), "source": str_prop("Caller footage."), "sources": arr_prop("Caller clips."), "music_path": str_prop("Music."), "audio_path": str_prop("Audio alias."), "title": str_prop("Vlog title."), "destination": str_prop("Destination label."), "coords": arr_prop("Route coords [{lat,lon,label}]."), "gpx_path": str_prop("Caller GPX."), "geojson_path": str_prop("Caller GeoJSON."), "markers": arr_prop("Map markers."), "days": arr_prop("Day chapters."), "photos": arr_prop("Photo inserts."), "budget": arr_prop("Caller budget items."), "speed_keys": arr_prop("Speed keys [{at_ms,speed}]."), "style": str_prop("sunset|ocean|minimal."), "width": num_prop("Width."), "height": num_prop("Height."), "duration_ms": num_prop("Duration."), "fps": num_prop("FPS."), "fa_digits": bool_prop("Persian digits.")}), &["action","output"]),
        rf("anim-studio", "Animation studio pro (native Rust): action=rig|lip-sync|walk|full, output, bones[] [{name,parent,length,angle_deg,width,color,image,keys[{at_ms,angle_deg}]}] caller 2D rig FK (built-in humanoid template when empty, labelled), cues[] [{start_ms,end_ms,shape A|E|I|O|U|M|F|L|rest,text}] caller lip-sync timings (never transcribed), walk_speed, stride, audio_path, background, title, style=studio|paper|night.", json!({"action": str_prop("rig|lip-sync|walk|full."), "output": str_prop("Output MP4."), "audio_path": str_prop("Voice/music."), "background": str_prop("Background image."), "title": str_prop("Title."), "bones": arr_prop("Caller bones."), "cues": arr_prop("Mouth cues."), "walk_speed": num_prop("Walk speed."), "stride": num_prop("Stride."), "style": str_prop("studio|paper|night."), "width": num_prop("Width."), "height": num_prop("Height."), "duration_ms": num_prop("Duration."), "fps": num_prop("FPS."), "fa_digits": bool_prop("Persian digits.")}), &["action","output"]),
        rf("comic", "Comic/manga video (native Rust): action=panels|bubbles|page-turn|full, output, pages[] [{image,title,hold_ms,panels[{x,y,w,h,label,image}],bubbles[{x,y,text,kind speech|thought|shout|caption,tail_x,tail_y,panel}]}] caller art/text (placeholder panels labelled when no image), reading=comic|manga, audio_path, title, style=ink|colour|sepia.", json!({"action": str_prop("panels|bubbles|page-turn|full."), "output": str_prop("Output MP4."), "audio_path": str_prop("Music."), "title": str_prop("Title."), "pages": arr_prop("Caller pages."), "reading": str_prop("comic|manga."), "style": str_prop("ink|colour|sepia."), "width": num_prop("Width."), "height": num_prop("Height."), "duration_ms": num_prop("Duration."), "fps": num_prop("FPS."), "fa_digits": bool_prop("Persian digits.")}), &["action","output"]),
        rf("audiobook", "Audiobook builder (native Rust): action=build|waveform|info|full, output (.m4b/.m4a/.mp3 build, MP4 waveform), source/sources[] caller audio, chapters[] [{title,start_ms}] caller timings (else one per file, labelled), cover caller image embedded attached_pic, title/author/narrator metadata, speed 0.5..3, loudness_lufs target (default -18, re-measured), bitrate_kbps, style=ink|warm|night. Nothing transcribed.", json!({"action": str_prop("build|waveform|info|full."), "output": str_prop("Output file."), "source": str_prop("Caller audio."), "sources": arr_prop("Caller audio files."), "chapters": arr_prop("Chapters [{title,start_ms}]."), "cover": str_prop("Cover image."), "title": str_prop("Book title."), "author": str_prop("Author."), "narrator": str_prop("Narrator."), "speed": num_prop("Speed."), "loudness_lufs": num_prop("LUFS target."), "bitrate_kbps": num_prop("Bitrate."), "style": str_prop("ink|warm|night."), "width": num_prop("Width."), "height": num_prop("Height."), "duration_ms": num_prop("Duration."), "fps": num_prop("FPS."), "fa_digits": bool_prop("Persian digits.")}), &["action"]),
        rf("live-stream", "Live stream studio (native Rust): action=scenes|overlays|countdown|rtmp-plan|record|full, output local record MP4, scenes[] [{name,kind camera|screen|media|title|countdown|brb,source,title,subtitle,duration_ms}] caller scenes (placeholder labelled without source), overlays[] [{text,position lower-third|ticker|top-left|top-right|bug,start_ms,end_ms}], title, host, countdown_s, rtmp_url ingest base only (embedded key refused), bitrate_kbps. RTMP is a plan template with <STREAM_KEY> placeholder; stream keys are never accepted and nothing is streamed.", json!({"action": str_prop("scenes|overlays|countdown|rtmp-plan|record|full."), "output": str_prop("Local record MP4."), "scenes": arr_prop("Caller scenes."), "overlays": arr_prop("Caller overlays."), "title": str_prop("Show title."), "host": str_prop("Host name."), "countdown_s": num_prop("Countdown seconds."), "rtmp_url": str_prop("Ingest base, no key."), "bitrate_kbps": num_prop("Plan bitrate."), "width": num_prop("Width."), "height": num_prop("Height."), "duration_ms": num_prop("Duration."), "fps": num_prop("FPS."), "fa_digits": bool_prop("Persian digits.")}), &["action"]),
        rf("repair", "Video repair (native Rust + ffmpeg): action=probe|remux|sync|deinterlace|fps|full, source caller file, output, offset_ms audio shift, drift_factor 0.9..1.1, deinterlace yadif|bwdif|w3fdif, target_fps, fps_method fps|minterpolate|blend, reencode. Probe scans container boxes in Rust and runs ffprobe tolerantly; remux is error-tolerant stream copy with labelled re-encode fallback; unrecoverable files refused by name.", json!({"action": str_prop("probe|remux|sync|deinterlace|fps|full."), "source": str_prop("Caller file."), "output": str_prop("Repaired output."), "offset_ms": num_prop("Audio shift ms."), "drift_factor": num_prop("Drift factor."), "deinterlace": str_prop("yadif|bwdif|w3fdif."), "target_fps": num_prop("Target fps."), "fps_method": str_prop("fps|minterpolate|blend."), "reencode": bool_prop("Force re-encode remux.")}), &["action","source"]),
        rf("library", "Media library (native Rust): action=scan|rename-plan|rename|organize|duplicates|catalog|full, source_dir or files[] caller media, output_dir, output catalog HTML, pattern {date}_{time}_{camera}_{seq}_{name}, confirm required to rename/move, mode copy|move, recursive, max_files. Dates/camera from ffprobe tags with labelled mtime fallback; duplicates by size+SHA-256; catalog HTML with thumbnails; nothing overwritten.", json!({"action": str_prop("scan|rename-plan|rename|organize|duplicates|catalog|full."), "source_dir": str_prop("Caller media dir."), "files": arr_prop("Caller files."), "output_dir": str_prop("Organize/catalog dir."), "output": str_prop("Catalog HTML path."), "pattern": str_prop("Rename pattern."), "confirm": bool_prop("Confirm rename/move."), "mode": str_prop("copy|move."), "recursive": bool_prop("Recursive scan."), "max_files": num_prop("File cap.")}), &["action"]),
        rf("presentation", "Presentation video (native Rust): action=slides|speaker|pointer|chapters|full, output MP4, slides[] [{image caller slide image or PDF (pdf_page rendered via pdftoppm),title,bullets[],chapter,hold_ms,pointer[{at_ms,x,y,kind dot|ring|arrow|highlight,w,h}]}], speaker_path caller camera PiP, speaker_name, pip_corner, audio_path, chapters_output YouTube text, style corporate|dark|minimal. Slides without image are labelled drawn cards; nothing invented.", json!({"action": str_prop("slides|speaker|pointer|chapters|full."), "output": str_prop("Output MP4."), "slides": arr_prop("Caller slides."), "speaker_path": str_prop("Speaker camera clip."), "speaker_name": str_prop("Speaker label."), "pip_corner": str_prop("PiP corner."), "pip_frac": num_prop("PiP width fraction."), "audio_path": str_prop("Narration audio."), "chapters_output": str_prop("Chapters text path."), "title": str_prop("Deck title."), "style": str_prop("corporate|dark|minimal."), "width": num_prop("Width."), "height": num_prop("Height."), "duration_ms": num_prop("Duration."), "fps": num_prop("FPS."), "fa_digits": bool_prop("Persian digits.")}), &["action","output"]),
        rf("kids-story", "Kids story video (native Rust): action=pages|narration|highlight|sfx|full, output MP4, pages[] [{image caller illustration,title,text,words[{word,start_ms,end_ms}] caller timings,hold_ms,sfx pop|whoosh|click|riser|impact|notification}], narration_path caller recording, music_path ducked, style storybook|playful|bedtime. Word timings evenly estimated and labelled when absent; narration never invented/transcribed; SFX synthesised.", json!({"action": str_prop("pages|narration|highlight|sfx|full."), "output": str_prop("Output MP4."), "pages": arr_prop("Caller pages."), "narration_path": str_prop("Caller narration."), "music_path": str_prop("Background music."), "title": str_prop("Story title."), "style": str_prop("storybook|playful|bedtime."), "width": num_prop("Width."), "height": num_prop("Height."), "duration_ms": num_prop("Duration."), "fps": num_prop("FPS."), "fa_digits": bool_prop("Persian digits.")}), &["action","output"]),
        rf("ad-product", "Ad/product video (native Rust): action=variants|price-cta|logo|crops|full, output base MP4 (variants add -platform-15s suffixes), product, tagline, price/old_price/cta caller text, logo_path, scenes[] [{source caller clip/image,headline,subtext,weight}], durations_s [15,30], platforms reels|shorts|tiktok|youtube|square|x|portrait, music_path, style bold|minimal|luxury. Hook 15% + scenes 65% + price/CTA end card 20%; prices/claims never invented.", json!({"action": str_prop("variants|price-cta|logo|crops|full."), "output": str_prop("Base output MP4."), "product": str_prop("Product name."), "tagline": str_prop("Tagline."), "price": str_prop("Caller price text."), "old_price": str_prop("Caller old price."), "cta": str_prop("Call to action."), "logo_path": str_prop("Logo image."), "scenes": arr_prop("Caller scenes."), "durations_s": arr_prop("Variant seconds."), "platforms": arr_prop("Platform crops."), "music_path": str_prop("Music."), "style": str_prop("bold|minimal|luxury."), "fps": num_prop("FPS."), "fa_digits": bool_prop("Persian digits.")}), &["action","output"]),
        rf("documentary", "Documentary film (native Rust): action=narration|archive|map|timeline|credits|full, output MP4, title/subtitle, scenes[] [{image caller archival photo,title,text,year,place,archival,hold_ms}], narration_path caller, music_path sidechain-ducked, places[] [{name,lat,lon}] drawn map no tiles, events[] [{year,label}] caller history, credits[] lines, style classic|cinema|paper. Nothing invented/transcribed.", json!({"action": str_prop("narration|archive|map|timeline|credits|full."), "output": str_prop("Output MP4."), "title": str_prop("Film title."), "subtitle": str_prop("Subtitle."), "scenes": arr_prop("Caller scenes."), "narration_path": str_prop("Caller narration."), "music_path": str_prop("Music, ducked."), "places": arr_prop("Caller places."), "events": arr_prop("Caller events."), "credits": arr_prop("Credit lines."), "style": str_prop("classic|cinema|paper."), "width": num_prop("Width."), "height": num_prop("Height."), "duration_ms": num_prop("Duration."), "fps": num_prop("FPS."), "fa_digits": bool_prop("Persian digits.")}), &["action","output"]),
        rf("music-practice", "Music practice (native Rust): action=loop|metronome|chords|tuner|full, output MP4, audio_path caller recording, sections[] [{name,start_ms,end_ms,speed 0.25-1.5,repeats,chord,notes[]}] slow loops pitch-preserved, chords[] [{name,notes[],fingering}], bpm, beats_per_bar, with_metronome, target_note. Tuner pitch by classical autocorrelation, refuses silent/unvoiced.", json!({"action": str_prop("loop|metronome|chords|tuner|full."), "output": str_prop("Output MP4."), "title": str_prop("Title."), "audio_path": str_prop("Caller recording."), "sections": arr_prop("Caller sections."), "chords": arr_prop("Caller chord cards."), "bpm": num_prop("BPM."), "beats_per_bar": num_prop("Beats per bar."), "with_metronome": bool_prop("Mix clicks."), "target_note": str_prop("Tuner target e.g. A4."), "width": num_prop("Width."), "height": num_prop("Height."), "duration_ms": num_prop("Duration."), "fps": num_prop("FPS."), "fa_digits": bool_prop("Persian digits.")}), &["action","output"]),
        rf("language", "Language learning (native Rust): action=shadowing|dual-subtitles|vocab|pronunciation|full, output MP4, source_path caller clip/recording, learner_path caller recording, sentences[] [{text,translation caller,start_ms,end_ms,repeats,gap_ms}], vocab[] [{word,meaning,example}], style classroom|native|minimal. Never transcribed/translated by a model; pronunciation pitch/waveform measured.", json!({"action": str_prop("shadowing|dual-subtitles|vocab|pronunciation|full."), "output": str_prop("Output MP4."), "title": str_prop("Title."), "source_path": str_prop("Caller source."), "learner_path": str_prop("Caller learner recording."), "sentences": arr_prop("Caller sentences."), "vocab": arr_prop("Caller vocab cards."), "style": str_prop("classroom|native|minimal."), "width": num_prop("Width."), "height": num_prop("Height."), "duration_ms": num_prop("Duration."), "fps": num_prop("FPS."), "fa_digits": bool_prop("Persian digits.")}), &["action","output"]),
        rf("shop-live", "Live shopping / recipe overlays (native Rust): action=product|countdown|ticker|recipe|full, output MP4 (default vertical), source_path caller host clip/image, products[] [{name,price,old_price,currency,code,stock,stock_total,hold_ms,image_path,note}] caller items, countdown_ms, ticker_text, discount_code, host_name, style live|recipe|minimal. Prices/stock never invented; code shown as text, no fake QR; no platform contacted.", json!({"action": str_prop("product|countdown|ticker|recipe|full."), "output": str_prop("Output MP4."), "title": str_prop("Title."), "host_name": str_prop("Host label."), "source_path": str_prop("Caller backdrop."), "products": arr_prop("Caller products."), "countdown_ms": num_prop("Countdown ms."), "ticker_text": str_prop("Ticker text."), "discount_code": str_prop("Caller code."), "style": str_prop("live|recipe|minimal."), "width": num_prop("Width."), "height": num_prop("Height."), "duration_ms": num_prop("Duration."), "fps": num_prop("FPS."), "fa_digits": bool_prop("Persian digits.")}), &["action","output"]),
        rf("sermon", "Sermon/lecture (native Rust): action=quote|chapters|audio-clean|full, output MP4, source_path caller recording, quotes[] [{text,reference,at_ms,hold_ms}] caller scripture/quote text, chapters[] [{title,start_ms}] caller, speaker, hum_hz 50|60, target_lufs (default -16), style classic|paper|minimal. Audio clean = declick+hum+denoise+dialogue+loudnorm classic DSP; chapters embedded + YouTube text; text never generated/fetched.", json!({"action": str_prop("quote|chapters|audio-clean|full."), "output": str_prop("Output MP4."), "title": str_prop("Title."), "speaker": str_prop("Speaker label."), "source_path": str_prop("Caller recording."), "quotes": arr_prop("Caller quote cards."), "chapters": arr_prop("Caller chapters."), "hum_hz": num_prop("50 or 60."), "target_lufs": num_prop("LUFS target."), "style": str_prop("classic|paper|minimal."), "width": num_prop("Width."), "height": num_prop("Height."), "duration_ms": num_prop("Duration."), "fps": num_prop("FPS."), "fa_digits": bool_prop("Persian digits.")}), &["action","output"]),
        rf("security-cam", "Security camera review (native Rust): action=events|timelapse|privacy|full, source caller camera clip, output MP4, pixel_threshold, motion_threshold changed-pixel fraction, merge_gap_ms, min_event_ms, timelapse_step, motion_only, boxes[] caller privacy boxes [{label,start_ms,end_ms,x,y,w,h,keyframes[]}] normalised, block_px. Motion = deterministic frame differencing with bbox; no person/object detection or recognition; privacy pixelates caller boxes or measured motion box.", json!({"action": str_prop("events|timelapse|privacy|full."), "source": str_prop("Caller camera clip."), "output": str_prop("Output MP4."), "title": str_prop("Camera label."), "pixel_threshold": num_prop("Gray diff threshold."), "motion_threshold": num_prop("Changed fraction."), "merge_gap_ms": num_prop("Merge gap ms."), "min_event_ms": num_prop("Min event ms."), "timelapse_step": num_prop("Keep 1 per N."), "motion_only": bool_prop("Motion frames only."), "boxes": arr_prop("Caller privacy boxes."), "block_px": num_prop("Pixelate block."), "fa_digits": bool_prop("Persian digits.")}), &["action","source","output"]),
        rf("karaoke-party", "Karaoke party (native Rust): action=dual|score|countdown|full, output MP4, source_path caller clip (backdrop+audio), lines[] [{text,translation caller dual lyric,start_ms,end_ms,singer}] with karaoke wipe fill + next-line preview, scores[] [{name,score 0..100}] caller scores only displayed (singing never judged), countdown_ms 3-2-1-GO intro, style party|neon|minimal. Nothing transcribed/translated.", json!({"action": str_prop("dual|score|countdown|full."), "output": str_prop("Output MP4."), "title": str_prop("Title."), "source_path": str_prop("Caller backdrop clip."), "lines": arr_prop("Caller lyric lines."), "scores": arr_prop("Caller scores."), "countdown_ms": num_prop("Countdown ms."), "style": str_prop("party|neon|minimal."), "width": num_prop("Width."), "height": num_prop("Height."), "duration_ms": num_prop("Duration."), "fps": num_prop("FPS."), "fa_digits": bool_prop("Persian digits.")}), &["action","output"]),
        rf("weather-cards", "Weather/news data cards (native Rust): action=today|forecast|news|full, output MP4, city, unit C|F, days[] [{label,condition sunny|partly|cloudy|rain|storm|snow|fog|clear-night,temp,has_temp,low,high,has_range,humidity,wind_kmh,precip_pct,note}] caller forecast values, news[] [{title,summary,source,time_label,hold_ms}] caller headlines, style sky|studio|minimal. Drawn icons + animated temp-range bars; nothing fetched or invented.", json!({"action": str_prop("today|forecast|news|full."), "output": str_prop("Output MP4."), "city": str_prop("City label."), "unit": str_prop("C|F."), "days": arr_prop("Caller forecast days."), "news": arr_prop("Caller headlines."), "style": str_prop("sky|studio|minimal."), "width": num_prop("Width."), "height": num_prop("Height."), "duration_ms": num_prop("Duration."), "fps": num_prop("FPS."), "fa_digits": bool_prop("Persian digits.")}), &["action","output"]),
        rf("family-archive", "Family archive (native Rust): action=chapters|restore|slideshow|full, output MP4 (restore: PNG), title, photos[] [{path caller photo,year,caption,hold_ms}] sorted into year chapters, source_path restore photo / slideshow music, restore classical median scratch removal + percentile fade fix (labelled, no AI, faces never detected), median_radius 1..3, style paper|cinema|minimal. Years/captions never guessed.", json!({"action": str_prop("chapters|restore|slideshow|full."), "output": str_prop("Output MP4/PNG."), "title": str_prop("Album title."), "photos": arr_prop("Caller family photos."), "source_path": str_prop("Restore photo / music."), "restore": bool_prop("Classical restore in slideshow."), "median_radius": num_prop("Median radius 1..3."), "style": str_prop("paper|cinema|minimal."), "width": num_prop("Width."), "height": num_prop("Height."), "duration_ms": num_prop("Duration."), "fps": num_prop("FPS."), "fa_digits": bool_prop("Persian digits.")}), &["action","output"]),
        rf("code-tutorial", "Code tutorial (native Rust): action=typing|highlight|terminal|full, output MP4, title, language caller label, code caller text (never executed), terminal[] [{text,kind command|output|error|success,delay_ms}] caller replay lines, highlight_lines[] 1-based, typing_cps, style midnight|light|contrast. Typing reveal + simple deterministic syntax tokenizer (keywords/strings/numbers/comments, not a parser) + terminal replay with cursor.", json!({"action": str_prop("typing|highlight|terminal|full."), "output": str_prop("Output MP4."), "title": str_prop("Window title."), "language": str_prop("Caller language label."), "code": str_prop("Caller code text."), "terminal": arr_prop("Caller terminal lines."), "highlight_lines": arr_prop("1-based lines to emphasise."), "typing_cps": num_prop("Chars per second."), "style": str_prop("midnight|light|contrast."), "width": num_prop("Width."), "height": num_prop("Height."), "duration_ms": num_prop("Duration."), "fps": num_prop("FPS.")}), &["action","output"]),
        rf("finance", "Finance charts (native Rust): action=chart|ticker|portfolio|full, output MP4, title, assets[] [{symbol,name,points[] caller series,value caller portfolio value,currency}] caller data only, style dark|light|terminal. Animated normalised chart + legend change, symbol cards + scrolling ticker tape, portfolio allocation bars; change/allocation are arithmetic on caller numbers; nothing fetched, not financial advice (disclaimer burned in).", json!({"action": str_prop("chart|ticker|portfolio|full."), "output": str_prop("Output MP4."), "title": str_prop("Title."), "assets": arr_prop("Caller assets."), "style": str_prop("dark|light|terminal."), "width": num_prop("Width."), "height": num_prop("Height."), "duration_ms": num_prop("Duration."), "fps": num_prop("FPS."), "fa_digits": bool_prop("Persian digits.")}), &["action","output"]),
        rf("health", "Health / meditation (native Rust): action=charts|meditation|breathing|full, output MP4, title, metrics[] [{name,unit,points[] caller values,goal}] caller data only, meditation_s + bell_every_s, inhale_s/hold_in_s/exhale_s/hold_out_s + cycles (default 4-4-4-4 box), style calm|dawn|minimal. Bar charts with goal line, meditation ring timer (clock compresses caller duration into segment), breathing circle phases; nothing sensed/diagnosed, not medical advice (disclaimer burned in).", json!({"action": str_prop("charts|meditation|breathing|full."), "output": str_prop("Output MP4."), "title": str_prop("Title."), "metrics": arr_prop("Caller metrics."), "meditation_s": num_prop("Meditation seconds."), "bell_every_s": num_prop("Bell interval s."), "inhale_s": num_prop("Inhale s."), "hold_in_s": num_prop("Hold-in s."), "exhale_s": num_prop("Exhale s."), "hold_out_s": num_prop("Hold-out s."), "cycles": num_prop("Breathing cycles."), "style": str_prop("calm|dawn|minimal."), "width": num_prop("Width."), "height": num_prop("Height."), "duration_ms": num_prop("Duration."), "fps": num_prop("FPS."), "fa_digits": bool_prop("Persian digits.")}), &["action","output"]),
        rf("virtual-bg", "Virtual background studio (native Rust): action=plate|blur|relight|full, source green/blue-screen clip, output MP4, plate_path caller background image/video, key_color RRGGBB|auto, similarity/blend/despill, blur_sigma, light_wrap, relight warm|cool|studio|sunset|night + intensity/temperature/brightness/vignette. Chroma key only (no segmentation model), relight is classical eq/colorbalance/vignette approximation labelled.", json!({"action": str_prop("plate|blur|relight|full."), "source": str_prop("Green/blue-screen clip."), "output": str_prop("Output MP4."), "plate_path": str_prop("Caller plate image/video."), "key_color": str_prop("RRGGBB|auto."), "similarity": num_prop("Key similarity."), "blend": num_prop("Key blend."), "despill": num_prop("Despill -1..1."), "blur_sigma": num_prop("Plate blur sigma."), "light_wrap": num_prop("Light wrap 0..1."), "relight": str_prop("warm|cool|studio|sunset|night."), "intensity": num_prop("Relight intensity 0..1."), "temperature": num_prop("Temperature -1..1."), "brightness": num_prop("Brightness -0.5..0.5."), "vignette": num_prop("Vignette 0..1."), "title": str_prop("Title note.")}), &["action","source","output"]),
        rf("product-spin", "Product 360 spin / unboxing / spec cards (native Rust): action=spin|unboxing|specs|full, output MP4, frames[] caller turntable photos or frames_dir, product_name/tagline/price caller text, chapters[] [{title,description,photo,duration_ms}], specs[] [{name,value}] caller pairs, rotations, reverse, style studio|dark|minimal, audio_path, fa_digits. Single photo = labelled pseudo-spin; specs/prices never invented.", json!({"action": str_prop("spin|unboxing|specs|full."), "output": str_prop("Output MP4."), "frames": arr_prop("Turntable photo paths."), "frames_dir": str_prop("Turntable photo directory."), "product_name": str_prop("Product name."), "tagline": str_prop("Tagline."), "price": str_prop("Caller price text."), "chapters": arr_prop("Unboxing chapters."), "specs": arr_prop("Caller spec name/value pairs."), "rotations": num_prop("Full rotations."), "reverse": bool_prop("Reverse direction."), "style": str_prop("studio|dark|minimal."), "audio_path": str_prop("Music/audio."), "width": num_prop("Width."), "height": num_prop("Height."), "duration_ms": num_prop("Duration."), "fps": num_prop("FPS."), "fa_digits": bool_prop("Persian digits.")}), &["action","output"]),
        rf("event-promo", "Countdown / event promo (native Rust): action=countdown|tickets|schedule|full, output MP4, event_name/date_text/venue/tagline caller text, countdown_s caller remaining seconds (ticks in real time), tickets[] [{name,price,perks[],remaining,featured}] caller tiers, schedule[] [{time,title,speaker,room}] caller sessions, cta, style neon|gala|minimal, fa_digits. Prices/dates never invented.", json!({"action": str_prop("countdown|tickets|schedule|full."), "output": str_prop("Output MP4."), "event_name": str_prop("Event name."), "date_text": str_prop("Caller date text."), "venue": str_prop("Venue."), "tagline": str_prop("Tagline."), "countdown_s": num_prop("Remaining seconds."), "tickets": arr_prop("Caller ticket tiers."), "schedule": arr_prop("Caller sessions."), "cta": str_prop("Call to action."), "style": str_prop("neon|gala|minimal."), "audio_path": str_prop("Music/audio."), "width": num_prop("Width."), "height": num_prop("Height."), "duration_ms": num_prop("Duration."), "fps": num_prop("FPS."), "fa_digits": bool_prop("Persian digits.")}), &["action","output"]),
        rf("encoders", "Hardware encoder detection: lists nvenc/qsv/amf/videotoolbox/libx264 with listed vs probe-verified usable (a tiny real encode; listing alone never proves a GPU works), the ALI_STUDIO_ENCODER preference, and the encoder that would be selected with labelled software fallback.",
            json!({}), &[]),
        rf("render", "Render a project (Timeline v0.2) to an MP4: one video track, gaps as black+silence, cross_dissolve transitions via xfade/acrossfade, one audio track mixed with amix + loudnorm to -14 LUFS. Multiple video/audio tracks, other transition kinds and speed != 1.0 are refused.", json!({
                "project_file": str_prop("Path to a project.json file (preferred)."),
                "output": str_prop("Output MP4 path."),
            }), &[]),
        rf("export-otio", "Export a project as the minimal OTIO JSON subset (export -> import round-trips). Multiple video tracks, audio tracks, speed != 1.0 and non-cross_dissolve transitions are refused with one error listing every unsupported item.", json!({
                "project_file": str_prop("Path to a project.json file (preferred)."),
                "output": str_prop("Output .otio.json path."),
            }), &[]),
    ])
}

/// Dispatch one `tools/call`. Returns `(result_json, is_error)`.
async fn call_tool(
    engine: &FfmpegEngine,
    name: &str,
    args: &Value,
) -> (Value, bool) {
    match dispatch_tool(engine, name, args).await {
        Ok(v) => (v, false),
        Err(e) => (error_content(&e), true),
    }
}

// ---------------------------------------------------------------------------
// Public embeddable dispatch API.
//
// The MCP stdio server above is one consumer of `dispatch`; embedders
// that link this crate in-process (e.g. the unified native tool) need
// the same per-tool routing without hijacking stdin/stdout. These
// three functions are that entry point. They add no new tool logic:
// every name in `TOOL_NAMES` routes to the exact same `dispatch` arm
// the MCP server uses, with the same arguments shape (`tools/list`
// inputSchema; flat fields, `spec`, or `spec_file` for rust-form
// tools) and the same structured `VideoError` failures. A tool being
// dispatchable means it is *routed*; individual tools can still
// refuse honestly at runtime (missing ffmpeg/external tool, invalid
// input, unsupported option) — that refusal is the tool's real
// result, not a dispatch failure.
// ---------------------------------------------------------------------------

/// True when `name` (bare `probe` or wire `ali-studio/probe`) is one
/// of the [`TOOL_NAMES`] routed by [`dispatch_tool`].
pub fn is_dispatchable_tool(name: &str) -> bool {
    TOOL_NAMES.contains(&short_name(name))
}

/// Dispatch one tool by name, in-process. `name` may be bare
/// (`"probe"`) or wire form (`"ali-studio/probe"`); `args` is the
/// tool's arguments object exactly as in an MCP `tools/call`.
/// Unknown names fail with `VideoError::Unsupported` (kind
/// `unsupported` via [`error_kind`]) — never a panic.
pub async fn dispatch_tool(
    engine: &FfmpegEngine,
    name: &str,
    args: &Value,
) -> Result<Value, VideoError> {
    let name = short_name(name);
    if !TOOL_NAMES.contains(&name) {
        return Err(VideoError::Unsupported(format!(
            "unknown tool {name:?} — implemented tools: {}",
            TOOL_NAMES.join(", ")
        )));
    }
    dispatch(engine, name, args).await
}

/// Synchronous form of [`dispatch_tool`] for embedders with no async
/// runtime of their own: builds a small multi-thread tokio runtime
/// (dispatch arms use `spawn_blocking` + timeouts), runs the one
/// call, and drops the runtime. Must NOT be called from inside an
/// existing tokio runtime — that is refused with
/// `VideoError::Unsupported` instead of panicking in `block_on`;
/// async callers use [`dispatch_tool`] directly.
pub fn dispatch_tool_blocking(name: &str, args: &Value) -> Result<Value, VideoError> {
    if tokio::runtime::Handle::try_current().is_ok() {
        return Err(VideoError::Unsupported(
            "dispatch_tool_blocking called inside a tokio runtime; use dispatch_tool().await"
                .into(),
        ));
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_time()
        .build()
        .map_err(|e| {
            VideoError::EngineUnavailable(format!("cannot start dispatch runtime: {e}"))
        })?;
    let engine = FfmpegEngine;
    runtime.block_on(dispatch_tool(&engine, name, args))
}

async fn dispatch(
    engine: &FfmpegEngine,
    name: &str,
    args: &Value,
) -> Result<Value, VideoError> {
    match name {
        "probe" => {
            let input = match arg(args, "inputs")
                .and_then(|v| v.as_array())
                .and_then(|a| a.first())
                .and_then(|v| v.as_str())
            {
                Some(s) => s.to_string(),
                None => required_input(args)?,
            };
            let r = engine
                .inspect(&MediaInput {
                    path: PathBuf::from(&input),
                })
                .await?;
            Ok(json!({
                "tool": "ali-studio/probe",
                "status": "ok",
                "input": input,
                "duration_s": r.duration_s,
                "video_codec": r.video_codec,
                "audio_codec": r.audio_codec,
                "width": r.width,
                "height": r.height,
                "fps": r.fps,
                "channels": r.channels,
                "format_name": r.format_name,
                "verified": true,
            }))
        }
        "cut" => {
            let input = required_input(args)?;
            let start = arg_f64(args, "start")
                .ok_or_else(|| VideoError::InvalidInput("cut needs \"start\" (seconds or mm:ss)".into()))?;
            let end = arg_f64(args, "end")
                .ok_or_else(|| VideoError::InvalidInput("cut needs \"end\" (seconds or mm:ss)".into()))?;
            let output = arg_str(args, "output")
                .map(PathBuf::from)
                .unwrap_or_else(|| derive_output(&input, "-cut"));
            let accurate = arg_bool(args, "accurate", false);
            let r = engine
                .cut(CutRequest {
                    input: PathBuf::from(&input),
                    start_s: start,
                    end_s: end,
                    output: output.clone(),
                    accurate,
                })
                .await?;
            let v = engine.verify(&output, Some(r.duration_s), 0.15).await?;
            Ok(json!({
                "tool": "ali-studio/cut",
                "status": "ok",
                "output": output.to_string_lossy(),
                "duration_s": r.duration_s,
                "accurate": r.accurate,
                "verified": v.decodes_cleanly && v.duration_ok,
                "probe": { "duration_s": v.duration_s },
            }))
        }
        "concat" => {
            let inputs: Vec<String> = match arg(args, "inputs").and_then(|v| v.as_array()) {
                Some(a) => a
                    .iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect(),
                None => {
                    return Err(VideoError::InvalidInput(
                        "concat needs \"inputs\" (array of at least 2 paths)".into(),
                    ))
                }
            };
            if inputs.len() < 2 {
                return Err(VideoError::InvalidInput(
                    "concat needs at least 2 inputs".into(),
                ));
            }
            let output = arg_str(args, "output")
                .map(PathBuf::from)
                .unwrap_or_else(|| derive_output(&inputs[0], "-concat"));
            let r = engine
                .concat(crate::ConcatRequest {
                    inputs: inputs.iter().map(PathBuf::from).collect(),
                    output: output.clone(),
                })
                .await?;
            let v = engine.verify(&output, Some(r.duration_s), 0.15).await?;
            Ok(json!({
                "tool": "ali-studio/concat",
                "status": "ok",
                "output": output.to_string_lossy(),
                "duration_s": r.duration_s,
                "verified": v.decodes_cleanly && v.duration_ok,
                "probe": { "duration_s": v.duration_s },
            }))
        }
        "caption" => {
            let input = required_input(args)?;
            let srt = arg_str(args, "srt")
                .map(|s| s.to_string())
                .ok_or_else(|| {
                    VideoError::InvalidInput(
                        "caption needs \"srt\" (path to an existing SRT file); transcribe is not installed".into(),
                    )
                })?;
            let output = arg_str(args, "output")
                .map(PathBuf::from)
                .unwrap_or_else(|| derive_output(&input, "-caption"));
            let mode = arg_str(args, "mode").unwrap_or("burn").to_string();
            let r = engine
                .caption(CaptionRequest {
                    input: PathBuf::from(&input),
                    srt: PathBuf::from(&srt),
                    output: output.clone(),
                    mode: mode.clone(),
                    transcribe: arg_bool(args, "transcribe", false),
                    timeout_secs: timeout_secs(args, 300),
                    ffmpeg_skill_dir: ffmpeg_skill_dir(),
                })
                .await?;
            let v: Value = serde_json::from_str(&r.to_json(&mode)).unwrap_or(json!({}));
            Ok(v)
        }
        "overlay" => {
            let input = required_input(args)?;
            if arg(args, "image").is_some()
                || arg(args, "video").is_some()
                || arg(args, "chromakey").is_some()
            {
                return Err(VideoError::Unsupported(
                    "overlay image/video PiP and chromakey are not implemented yet (text overlay only) — unsupported".into(),
                ));
            }
            let text = arg_str(args, "text")
                .ok_or_else(|| VideoError::InvalidInput("overlay needs \"text\"".into()))?
                .to_string();
            let output = arg_str(args, "output")
                .map(PathBuf::from)
                .unwrap_or_else(|| derive_output(&input, "-overlay"));
            let position = arg_str(args, "position")
                .unwrap_or("bottom-right")
                .to_string();
            let r = engine
                .overlay(OverlayRequest {
                    input: PathBuf::from(&input),
                    text: text.clone(),
                    output: output.clone(),
                    position: position.clone(),
                    margin: 24,
                    font_file: arg_str(args, "font_file").map(PathBuf::from),
                    font_family: arg_str(args, "font_family").map(|s| s.to_string()),
                    font_size: arg(args, "font_size")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(48) as u32,
                    font_color: arg_str(args, "font_color")
                        .unwrap_or("white")
                        .to_string(),
                    opacity: arg_f64(args, "opacity").unwrap_or(0.9),
                    start_s: arg_f64(args, "start"),
                    end_s: arg_f64(args, "end"),
                    fade_s: arg_f64(args, "fade").unwrap_or(0.0),
                    timeout_secs: timeout_secs(args, 300),
                })
                .await?;
            let v: Value =
                serde_json::from_str(&r.to_json(&text, &position)).unwrap_or(json!({}));
            Ok(v)
        }
        "loudness" => {
            let input = required_input(args)?;
            let measure_only = arg_bool(args, "measure_only", false);
            let output = if measure_only {
                arg_str(args, "output").map(PathBuf::from)
            } else {
                Some(
                    arg_str(args, "output")
                        .map(PathBuf::from)
                        .unwrap_or_else(|| derive_output(&input, "-loudness")),
                )
            };
            let req = LoudnessRequest {
                input: PathBuf::from(&input),
                output,
                target_lufs: arg_f64(args, "target_lufs").unwrap_or(-14.0),
                true_peak_db: arg_f64(args, "true_peak_db").unwrap_or(-1.0),
                lra: arg_f64(args, "lra").unwrap_or(11.0),
                measure_only,
                timeout_secs: timeout_secs(args, 300),
                ffmpeg_skill_dir: ffmpeg_skill_dir(),
            };
            let r = engine.loudness(req.clone()).await?;
            let v: Value = serde_json::from_str(&r.to_json(&req)).unwrap_or(json!({}));
            Ok(v)
        }
        "export" => {
            let input = required_input(args)?;
            let preset = arg_str(args, "preset")
                .ok_or_else(|| VideoError::InvalidInput("export needs \"preset\" (reels|shorts|tiktok|youtube|square|portrait|gif|webp|mp3|wav)".into()))?
                .to_string();
            let output = arg_str(args, "output")
                .map(PathBuf::from)
                .unwrap_or_else(|| derive_output(&input, &format!("-{preset}")));
            let r = engine
                .export(ExportRequest {
                    input: PathBuf::from(&input),
                    output: output.clone(),
                    preset,
                    fit: arg_str(args, "fit").unwrap_or("pad").to_string(),
                    allow_long: arg_bool(args, "allow_long", false),
                    // Schema default false: an existing output is
                    // refused, never silently replaced (wave 21 B8).
                    overwrite: arg_bool(args, "overwrite", false),
                    timeout_secs: timeout_secs(args, 300),
                    ffmpeg_skill_dir: ffmpeg_skill_dir(),
                })
                .await?;
            let v: Value = serde_json::from_str(&r.to_json()).unwrap_or(json!({}));
            Ok(v)
        }
        "scene-detect" => {
            let input = required_input(args)?;
            let list = engine.scene_detect(&PathBuf::from(&input)).await?;
            let v: Value = serde_json::from_str(&list.to_json()).unwrap_or(json!({}));
            Ok(v)
        }
        "silence-trim" => {
            let input = required_input(args)?;
            let list_only = arg_bool(args, "list_only", false);
            if list_only {
                // list_only is a measuring mode: report the trim result
                // shape without writing media. The engine has no
                // list-only path, so say so honestly instead of faking it.
                return Err(VideoError::Unsupported(
                    "silence-trim list_only is not implemented yet — call silence-trim with an output to trim, or use scene-detect to measure".into(),
                ));
            }
            let output = arg_str(args, "output")
                .map(PathBuf::from)
                .unwrap_or_else(|| derive_output(&input, "-trimmed"));
            let r = engine
                .silence_trim(&PathBuf::from(&input), &output)
                .await?;
            let v: Value = serde_json::from_str(&r.to_json()).unwrap_or(json!({}));
            Ok(v)
        }
        "verify" => {
            let path = match arg(args, "paths")
                .and_then(|v| v.as_array())
                .and_then(|a| a.first())
                .and_then(|v| v.as_str())
            {
                Some(s) => s.to_string(),
                None => arg_str(args, "path")
                    .map(|s| s.to_string())
                    .ok_or_else(|| {
                        VideoError::InvalidInput("verify needs \"paths\" (array) or \"path\"".into())
                    })?,
            };
            let expected = arg_f64(args, "max_duration_seconds")
                .or_else(|| arg_f64(args, "expect"));
            let r = engine.verify(&PathBuf::from(&path), expected, 0.15).await?;
            Ok(json!({
                "tool": "ali-studio/verify",
                "status": "ok",
                "path": path,
                "verified": r.duration_ok && r.decodes_cleanly,
                "duration_s": r.duration_s,
                "expected_s": r.expected_s,
                "decodes_cleanly": r.decodes_cleanly,
            }))
        }
        "shorts" => {
            let req: crate::rust_form::shorts::ShortsRequest = spec_req(args)?;
            let r = engine.shorts(req).await?;
            rust_form_result("shorts", &r)
        }
        "transcript-edit" => {
            let req: crate::rust_form::transcript_edit::TranscriptEditRequest =
                spec_req(args)?;
            let r = engine.transcript_edit(req).await?;
            rust_form_result("transcript-edit", &r)
        }
        "talking-head" => {
            let req: crate::rust_form::talking_head::TalkingHeadRequest = spec_req(args)?;
            let r = engine.talking_head(req).await?;
            rust_form_result("talking-head", &r)
        }
        "take-one" => {
            let req: crate::rust_form::take_one::TakeOneRequest = spec_req(args)?;
            let r = engine.take_one(req).await?;
            rust_form_result("take-one", &r)
        }
        "herk-edit" => {
            let req: crate::rust_form::herk_edit::HerkEditRequest = spec_req(args)?;
            let r = engine.herk_edit(req).await?;
            rust_form_result("herk-edit", &r)
        }
        "motion-skills" => {
            let req: crate::rust_form::motion_skills::MotionSkillsRequest = spec_req(args)?;
            let r = engine.motion_skills(req).await?;
            rust_form_result("motion-skills", &r)
        }
        "promo-film" => {
            let req: crate::rust_form::promo_film::PromoFilmRequest = spec_req(args)?;
            let r = engine.promo_film(req).await?;
            rust_form_result("promo-film", &r)
        }
        "resolve-adapter" => {
            let call: crate::rust_form::resolve_adapter::ResolveCall = spec_req(args)?;
            let r = engine.resolve_adapter(call).await?;
            rust_form_result("resolve-adapter", &r)
        }
        "uncut-edit" => {
            let req: crate::rust_form::uncut::UncutRequest = spec_req(args)?;
            let r = engine.uncut_edit(req).await?;
            rust_form_result("uncut-edit", &r)
        }
        "declarative-edit" => {
            let (spec_text, workdir) = match arg_str(args, "spec_file") {
                Some(path) => {
                    let text = crate::driver_common::read_text_capped(
                        std::path::Path::new(path),
                        crate::driver_common::CAP_SPEC_JSON,
                        "spec file",
                    )
                    .map_err(|e| VideoError::InvalidInput(e.message()))?;
                    let wd = arg_str(args, "workdir").map(PathBuf::from).unwrap_or_else(|| {
                        PathBuf::from(path)
                            .parent()
                            .map(|p| p.join("declarative-work"))
                            .unwrap_or_else(|| PathBuf::from("declarative-work"))
                    });
                    (text, wd)
                }
                None => {
                    let text = arg_str(args, "spec_text")
                        .ok_or_else(|| {
                            VideoError::InvalidInput(
                                "declarative-edit needs \"spec_file\" (JSON5 spec path) or \"spec_text\" (inline JSON5)".into(),
                            )
                        })?
                        .to_string();
                    let wd = arg_str(args, "workdir")
                        .map(PathBuf::from)
                        .unwrap_or_else(|| PathBuf::from("declarative-work"));
                    (text, wd)
                }
            };
            let r = engine
                .declarative_edit(
                    crate::rust_form::declarative_edit::DeclarativeEditRequest {
                        spec_text,
                        workdir,
                        timeout_secs: timeout_secs(args, 300),
                    },
                )
                .await?;
            rust_form_result("declarative-edit", &r)
        }
        "motion-plan" => {
            let req: crate::rust_form::motion_design::MotionPlanRequest = spec_req(args)?;
            let r = engine.motion_plan(req).await?;
            rust_form_result("motion-plan", &r)
        }
        "yap-studio" => {
            let req: crate::rust_form::yap::YapRequest = spec_req(args)?;
            let r = engine.yap_studio(req).await?;
            rust_form_result("yap-studio", &r)
        }
        "transcribe-cpp" => {
            let req: crate::rust_form::whisper_cpp::TranscribeCppRequest = spec_req(args)?;
            let r = engine.transcribe_cpp(req).await?;
            rust_form_result("transcribe-cpp", &r)
        }
        "vawe-render" => {
            let req: crate::rust_form::vawe::VaweRequest = spec_req(args)?;
            let r = engine.vawe_render(req).await?;
            rust_form_result("vawe-render", &r)
        }
        "frame-motion" => {
            let req: crate::rust_form::frame_motion::FrameMotionRequest = spec_req(args)?;
            let r = engine.frame_motion(req).await?;
            rust_form_result("frame-motion", &r)
        }
        "remotion-render" => {
            let req: crate::rust_form::remotion::RemotionRequest = spec_req(args)?;
            let r = engine.remotion_render(req).await?;
            rust_form_result("remotion-render", &r)
        }
        "thumbnail" => {
            let req: crate::rust_form::thumbforge::ThumbnailRequest = spec_req(args)?;
            let r = engine.thumbnail(req).await?;
            rust_form_result("thumbnail", &r)
        }
        "explainer-canvas" => {
            let req: crate::rust_form::motion_canvas::ExplainerCanvasRequest =
                spec_req(args)?;
            let r = engine.explainer_canvas(req).await?;
            rust_form_result("explainer-canvas", &r)
        }
        "vedit-edit" => {
            let req: crate::rust_form::vedit::VeditRequest = spec_req(args)?;
            let r = engine.vedit_edit(req).await?;
            rust_form_result("vedit-edit", &r)
        }
        "ripclips" => {
            let req: crate::rust_form::ripclips::RipClipsRequest = spec_req(args)?;
            let r = engine.ripclips(req).await?;
            rust_form_result("ripclips", &r)
        }
        "explainroo" => {
            let req: crate::rust_form::explainroo::ExplainrooRequest = spec_req(args)?;
            let r = engine.explainroo(req).await?;
            rust_form_result("explainroo", &r)
        }
        "makemyclip" => {
            let req: crate::rust_form::makemyclip::MakeMyClipRequest = spec_req(args)?;
            let r = engine.makemyclip(req).await?;
            rust_form_result("makemyclip", &r)
        }
        "rank-clips" => {
            let req: crate::rust_form::autoclip::RankClipsRequest = spec_req(args)?;
            let r = engine.rank_clips(req).await?;
            rust_form_result("rank-clips", &r)
        }
        "html-anim" => {
            let req: crate::rust_form::html_animation::HtmlAnimRequest = spec_req(args)?;
            let r = engine.html_anim(req).await?;
            rust_form_result("html-anim", &r)
        }
        "transcribe-fast" => {
            let req: crate::rust_form::faster_whisper::TranscribeFastRequest =
                spec_req(args)?;
            let r = engine.transcribe_fast(req).await?;
            rust_form_result("transcribe-fast", &r)
        }
        "montage" => {
            let req: crate::rust_form::openmontage::MontageRequest = spec_req(args)?;
            let r = engine.montage(req).await?;
            rust_form_result("montage", &r)
        }
        "openmotion" => {
            let req: crate::rust_form::openmotion::OpenMotionRequest = spec_req(args)?;
            let r = engine.openmotion(req).await?;
            rust_form_result("openmotion", &r)
        }
        "chatcut" => {
            let req: crate::rust_form::openchatcut::OpenChatCutRequest = spec_req(args)?;
            let r = engine.chatcut(req).await?;
            rust_form_result("chatcut", &r)
        }
        "motlab" => {
            let req: crate::rust_form::motlab::MotlabRequest = spec_req(args)?;
            let r = engine.motlab(req).await?;
            rust_form_result("motlab", &r)
        }
        "hypit-clone" => {
            let req: crate::rust_form::hypit::HypitRequest = spec_req(args)?;
            let r = engine.hypit_clone(req).await?;
            rust_form_result("hypit-clone", &r)
        }
        "baocut" => {
            let req: crate::rust_form::baocut::BaoCutRequest = spec_req(args)?;
            let r = engine.baocut(req).await?;
            rust_form_result("baocut", &r)
        }
        "kinetograph" => {
            let req: crate::rust_form::kinetograph::KinetographRequest = spec_req(args)?;
            let r = engine.kinetograph(req).await?;
            rust_form_result("kinetograph", &r)
        }
        "storyline" => {
            let req: crate::rust_form::firered::StorylineRequest = spec_req(args)?;
            let r = engine.storyline(req).await?;
            rust_form_result("storyline", &r)
        }
        "pireel" => {
            let req: crate::rust_form::pireel::PireelRequest = spec_req(args)?;
            let r = engine.pireel(req).await?;
            rust_form_result("pireel", &r)
        }
        "gsap-timeline" => {
            let req: crate::rust_form::gsap::GsapTimelineRequest = spec_req(args)?;
            let r = engine.gsap_timeline(req).await?;
            rust_form_result("gsap-timeline", &r)
        }
        "opentake" => {
            let req: crate::rust_form::opentake::OpenTakeRequest = spec_req(args)?;
            let r = engine.opentake(req).await?;
            rust_form_result("opentake", &r)
        }
        "lossless-cut" => {
            let req: crate::rust_form::lossless_cut::LosslessCutRequest = spec_req(args)?;
            let r = engine.lossless_cut(req).await?;
            rust_form_result("lossless-cut", &r)
        }
        "oxframe" => {
            let req: crate::rust_form::oxframe::OxframeRequest = spec_req(args)?;
            let r = engine.oxframe(req).await?;
            rust_form_result("oxframe", &r)
        }
        "concat-project" => {
            let req: crate::rust_form::concat::ConcatProjectRequest = spec_req(args)?;
            let r = engine.concat_project(req).await?;
            rust_form_result("concat-project", &r)
        }
        "picasso-suite" => {
            let req: crate::rust_form::picasso::PicassoSuiteRequest = spec_req(args)?;
            let r = engine.picasso_suite(req).await?;
            rust_form_result("picasso-suite", &r)
        }
        "autosubs" => {
            let req: crate::rust_form::autosubs::AutoSubsRequest = spec_req(args)?;
            let r = engine.autosubs(req).await?;
            rust_form_result("autosubs", &r)
        }
        "lottie-author" => {
            let req: crate::rust_form::lottie_author::LottieAuthorRequest = spec_req(args)?;
            let r = engine.lottie_author(req).await?;
            rust_form_result("lottie-author", &r)
        }
        "stickman" => {
            let req: crate::rust_form::stickman::StickmanRequest = spec_req(args)?;
            let r = engine.stickman(req).await?;
            rust_form_result("stickman", &r)
        }
        "musetalk" => {
            let req: crate::rust_form::musetalk::MuseTalkRequest = spec_req(args)?;
            let r = engine.musetalk(req).await?;
            rust_form_result("musetalk", &r)
        }
        "eyes-index" => {
            let req: crate::rust_form::eyes::EyesIndexRequest = spec_req(args)?;
            let r = engine.eyes_index(req).await?;
            rust_form_result("eyes-index", &r)
        }
        "whisperx" => {
            let req: crate::rust_form::whisperx::WhisperXRequest = spec_req(args)?;
            let r = engine.whisperx(req).await?;
            rust_form_result("whisperx", &r)
        }
        "hyperframes" => {
            let req: crate::rust_form::hyperframes::HyperframesRequest = spec_req(args)?;
            let r = engine.hyperframes(req).await?;
            rust_form_result("hyperframes", &r)
        }
        "shotcut" => {
            let req: crate::rust_form::shotcut::ShotcutRequest = spec_req(args)?;
            let r = engine.shotcut(req).await?;
            rust_form_result("shotcut", &r)
        }
        "kdenlive" => {
            let req: crate::rust_form::kdenlive::KdenliveRequest = spec_req(args)?;
            let r = engine.kdenlive(req).await?;
            rust_form_result("kdenlive", &r)
        }
        "olive" => {
            let req: crate::rust_form::olive::OliveRequest = spec_req(args)?;
            let r = engine.olive(req).await?;
            rust_form_result("olive", &r)
        }
        "natron" => {
            let req: crate::rust_form::natron::NatronRequest = spec_req(args)?;
            let r = engine.natron(req).await?;
            rust_form_result("natron", &r)
        }
        "blender-vse" => {
            let req: crate::rust_form::blender_vse::BlenderVseRequest = spec_req(args)?;
            let r = engine.blender_vse(req).await?;
            rust_form_result("blender-vse", &r)
        }
        "obs" => {
            let req: crate::rust_form::obs::ObsRequest = spec_req(args)?;
            let r = engine.obs(req).await?;
            rust_form_result("obs", &r)
        }
        "openshot" => {
            let req: crate::rust_form::openshot::OpenShotRequest = spec_req(args)?;
            let r = engine.openshot(req).await?;
            rust_form_result("openshot", &r)
        }
        "flowblade" => {
            let req: crate::rust_form::flowblade::FlowbladeRequest = spec_req(args)?;
            let r = engine.flowblade(req).await?;
            rust_form_result("flowblade", &r)
        }
        "pitivi" => {
            let req: crate::rust_form::pitivi::PitiviRequest = spec_req(args)?;
            let r = engine.pitivi(req).await?;
            rust_form_result("pitivi", &r)
        }
        "motion" => {
            let req: crate::rust_form::motion::MotionRequest = spec_req(args)?;
            let r = engine.motion(req).await?;
            rust_form_result("motion", &r)
        }
        "lottie-render" => {
            let req: crate::rust_form::lottie_player::LottiePlayerRequest = spec_req(args)?;
            let r = engine.lottie_render(req).await?;
            rust_form_result("lottie-render", &r)
        }
        "threejs" => {
            let req: crate::rust_form::threejs::ThreeJsRequest = spec_req(args)?;
            let r = engine.threejs(req).await?;
            rust_form_result("threejs", &r)
        }
        "manim" => {
            let req: crate::rust_form::manim::ManimRequest = spec_req(args)?;
            let r = engine.manim(req).await?;
            rust_form_result("manim", &r)
        }
        "animejs" => {
            let req: crate::rust_form::animejs::AnimejsRequest = spec_req(args)?;
            let r = engine.animejs(req).await?;
            rust_form_result("animejs", &r)
        }
        "rive" => {
            let req: crate::rust_form::rive::RiveRequest = spec_req(args)?;
            let r = engine.rive(req).await?;
            rust_form_result("rive", &r)
        }
        "kokoro-tts" => {
            let req: crate::rust_form::kokoro::KokoroRequest = spec_req(args)?;
            let r = engine.kokoro_tts(req).await?;
            rust_form_result("kokoro-tts", &r)
        }
        "diffusion-editor" => {
            let req: crate::rust_form::diffusion_editor::DiffusionEditorRequest = spec_req(args)?;
            let r = engine.diffusion_editor(req).await?;
            rust_form_result("diffusion-editor", &r)
        }
        "opencut" => {
            let req: crate::rust_form::opencut::OpenCutRequest = spec_req(args)?;
            let r = engine.opencut(req).await?;
            rust_form_result("opencut", &r)
        }
        "vsdc" => {
            let req: crate::rust_form::vsdc::VsdcRequest = spec_req(args)?;
            let r = engine.vsdc(req).await?;
            rust_form_result("vsdc", &r)
        }
        "davinci-resolve" => {
            let req: crate::rust_form::davinci_resolve::DavinciResolveRequest = spec_req(args)?;
            let r = engine.davinci_resolve(req).await?;
            rust_form_result("davinci-resolve", &r)
        }
        "avid" => {
            let req: crate::rust_form::avid::AvidRequest = spec_req(args)?;
            let r = engine.avid(req).await?;
            rust_form_result("avid", &r)
        }
        "grease-pencil" => {
            let req: crate::rust_form::grease_pencil::GreasePencilRequest = spec_req(args)?;
            let r = engine.grease_pencil(req).await?;
            rust_form_result("grease-pencil", &r)
        }
        "krita-animation" => {
            let req: crate::rust_form::krita_animation::KritaAnimationRequest = spec_req(args)?;
            let r = engine.krita_animation(req).await?;
            rust_form_result("krita-animation", &r)
        }
        "opentoonz" => {
            let req: crate::rust_form::opentoonz::OpenToonzRequest = spec_req(args)?;
            let r = engine.opentoonz(req).await?;
            rust_form_result("opentoonz", &r)
        }
        "synfig" => {
            let req: crate::rust_form::synfig::SynfigRequest = spec_req(args)?;
            let r = engine.synfig(req).await?;
            rust_form_result("synfig", &r)
        }
        "pencil2d" => {
            let req: crate::rust_form::pencil2d::Pencil2dRequest = spec_req(args)?;
            let r = engine.pencil2d(req).await?;
            rust_form_result("pencil2d", &r)
        }
        "tupitube" => {
            let req: crate::rust_form::tupitube::TupiTubeRequest = spec_req(args)?;
            let r = engine.tupitube(req).await?;
            rust_form_result("tupitube", &r)
        }
        "wick" => {
            let req: crate::rust_form::wick::WickRequest = spec_req(args)?;
            let r = engine.wick(req).await?;
            rust_form_result("wick", &r)
        }
        "enve" => {
            let req: crate::rust_form::enve::EnveRequest = spec_req(args)?;
            let r = engine.enve(req).await?;
            rust_form_result("enve", &r)
        }
        "glaxnimate" => {
            let req: crate::rust_form::glaxnimate::GlaxnimateRequest = spec_req(args)?;
            let r = engine.glaxnimate(req).await?;
            rust_form_result("glaxnimate", &r)
        }
        "tahoma2d" => {
            let req: crate::rust_form::tahoma2d::Tahoma2dRequest = spec_req(args)?;
            let r = engine.tahoma2d(req).await?;
            rust_form_result("tahoma2d", &r)
        }
        "aseprite" => {
            let req: crate::rust_form::aseprite::AsepriteRequest = spec_req(args)?;
            let r = engine.aseprite(req).await?;
            rust_form_result("aseprite", &r)
        }
        "piskel" => {
            let req: crate::rust_form::piskel::PiskelRequest = spec_req(args)?;
            let r = engine.piskel(req).await?;
            rust_form_result("piskel", &r)
        }
        "libresprite" => {
            let req: crate::rust_form::libresprite::LibreSpriteRequest = spec_req(args)?;
            let r = engine.libresprite(req).await?;
            rust_form_result("libresprite", &r)
        }
        "pipeline" => {
            let req: crate::rust_form::pipeline::PipelineRequest = spec_req(args)?;
            let r = engine.pipeline(req).await?;
            rust_form_result("pipeline", &r)
        }
        "decorate" => {
            let spec: crate::decorate::DecorateSpec = spec_req(args)?;
            let r = crate::decorate::run_decorate(&spec)
                .map_err(|e| e.to_video_error())?;
            rust_form_result("decorate", &r)
        }
        "batch" => {
            let spec = spec_json(args).unwrap_or_else(|_| args.clone());
            let queue_path = spec.get("queue_path").and_then(|v| v.as_str())
                .or_else(|| arg_str(args, "queue_path"))
                .ok_or_else(|| VideoError::InvalidInput(
                    "batch needs queue_path".into()))?
                .to_string();
            let action = spec.get("action").and_then(|v| v.as_str())
                .unwrap_or("run").to_string();
            let path = std::path::Path::new(&queue_path);
            match action.as_str() {
                "status" => {
                    let q = crate::batch::BatchQueue::load(path)
                        .map_err(|e| e.to_video_error())?;
                    rust_form_result("batch", &q.summary(path, 0))
                }
                "add" => {
                    let job_v = spec.get("job").cloned().ok_or_else(|| {
                        VideoError::InvalidInput("batch add needs job {id, kind, spec|project_path}".into())
                    })?;
                    let job: crate::batch::BatchJob = serde_json::from_value(job_v)
                        .map_err(|e| VideoError::InvalidInput(format!("invalid batch job: {e}")))?;
                    let mut q = crate::batch::BatchQueue::load_or_new(path)
                        .map_err(|e| e.to_video_error())?;
                    q.add(job).and_then(|()| q.save(path))
                        .map_err(|e| e.to_video_error())?;
                    rust_form_result("batch", &q.summary(path, 0))
                }
                "run" => {
                    let retry = spec.get("retry_failed").and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let workers = spec.get("workers").and_then(|v| v.as_u64())
                        .unwrap_or(1) as usize;
                    let s = crate::batch::run_batch_parallel(
                        path, retry, workers, None, None)
                        .map_err(|e| e.to_video_error())?;
                    rust_form_result("batch", &s)
                }
                other => Err(VideoError::InvalidInput(format!(
                    "batch: unknown action {other:?} (run | status | add)"))),
            }
        }
        "templates" => {
            let spec = spec_json(args).unwrap_or_else(|_| args.clone());
            let get = |k: &str| spec.get(k).and_then(|v| v.as_str())
                .or_else(|| arg_str(args, k)).map(|s| s.to_string());
            let action = get("action").ok_or_else(|| VideoError::InvalidInput(
                "templates needs action (list|new|save)".into()))?;
            match action.as_str() {
                "list" => {
                    let dir = get("dir");
                    let infos = crate::templates::list_templates(
                        dir.as_deref().map(std::path::Path::new));
                    rust_form_result("templates", &infos)
                }
                "new" => {
                    let template = get("template").ok_or_else(|| VideoError::InvalidInput(
                        "templates new needs template (built-in id or .alitemplate.json)".into()))?;
                    let output = get("output").ok_or_else(|| VideoError::InvalidInput(
                        "templates new needs output (.aliproject path)".into()))?;
                    let ap = crate::templates::instantiate(
                        &template, get("name").as_deref(), get("source").as_deref())
                        .map_err(|e| e.to_video_error())?;
                    ap.save(std::path::Path::new(&output))?;
                    rust_form_result("templates", &serde_json::json!({
                        "template": template, "output": output,
                        "summary": ap.summary(),
                        "note": "placeholder slots must be replaced with real media",
                    }))
                }
                "save" => {
                    let project_path = get("project_path").ok_or_else(|| VideoError::InvalidInput(
                        "templates save needs project_path".into()))?;
                    let dir = get("dir").ok_or_else(|| VideoError::InvalidInput(
                        "templates save needs dir".into()))?;
                    let ap = crate::project_file::AliProject::load(
                        std::path::Path::new(&project_path))?;
                    let name = get("name").unwrap_or_else(|| ap.name.clone());
                    let path = crate::templates::save_user_template(
                        &ap, std::path::Path::new(&dir), &name,
                        &get("description").unwrap_or_default())
                        .map_err(|e| e.to_video_error())?;
                    rust_form_result("templates", &serde_json::json!({
                        "saved": path.to_string_lossy(), "name": name,
                    }))
                }
                other => Err(VideoError::InvalidInput(format!(
                    "templates: unknown action {other:?} (list|new|save)"))),
            }
        }
        "presets" => {
            let spec = spec_json(args).unwrap_or_else(|_| args.clone());
            let get = |k: &str| spec.get(k).and_then(|v| v.as_str())
                .or_else(|| arg_str(args, k)).map(|s| s.to_string());
            let action = get("action").ok_or_else(|| VideoError::InvalidInput(
                "presets needs action (list|show|save|delete|apply)".into()))?;
            let presets_path = get("presets_path").ok_or_else(|| VideoError::InvalidInput(
                "presets needs presets_path".into()))?;
            let path = std::path::Path::new(&presets_path);
            let need_name = |get: &dyn Fn(&str) -> Option<String>| {
                get("name").ok_or_else(|| VideoError::InvalidInput(
                    "presets action needs name".into()))
            };
            match action.as_str() {
                "list" => {
                    let store = crate::presets::PresetStore::load_or_new(path)
                        .map_err(|e| e.to_video_error())?;
                    rust_form_result("presets", &store.presets)
                }
                "show" => {
                    let store = crate::presets::PresetStore::load(path)
                        .map_err(|e| e.to_video_error())?;
                    let p = store.get(&need_name(&get)?)
                        .map_err(|e| e.to_video_error())?.clone();
                    rust_form_result("presets", &p)
                }
                "save" => {
                    let preset_v = spec.get("preset").cloned()
                        .or_else(|| args.get("preset").cloned())
                        .ok_or_else(|| VideoError::InvalidInput(
                            "presets save needs preset object".into()))?;
                    let preset: crate::presets::UserPreset =
                        serde_json::from_value(preset_v).map_err(|e| {
                            VideoError::InvalidInput(format!("invalid preset: {e}"))
                        })?;
                    let mut store = crate::presets::PresetStore::load_or_new(path)
                        .map_err(|e| e.to_video_error())?;
                    let replaced = store.upsert(preset)
                        .map_err(|e| e.to_video_error())?;
                    store.save(path).map_err(|e| e.to_video_error())?;
                    rust_form_result("presets", &serde_json::json!({
                        "replaced": replaced, "count": store.presets.len(),
                    }))
                }
                "delete" => {
                    let mut store = crate::presets::PresetStore::load(path)
                        .map_err(|e| e.to_video_error())?;
                    store.delete(&need_name(&get)?)
                        .map_err(|e| e.to_video_error())?;
                    store.save(path).map_err(|e| e.to_video_error())?;
                    rust_form_result("presets", &serde_json::json!({
                        "count": store.presets.len(),
                    }))
                }
                "apply" => {
                    let store = crate::presets::PresetStore::load(path)
                        .map_err(|e| e.to_video_error())?;
                    let preset = store.get(&need_name(&get)?)
                        .map_err(|e| e.to_video_error())?.clone();
                    let mut target = spec.get("target_spec").cloned()
                        .or_else(|| args.get("target_spec").cloned())
                        .unwrap_or_else(|| serde_json::json!({}));
                    preset.apply_to_spec(&mut target)
                        .map_err(|e| e.to_video_error())?;
                    rust_form_result("presets", &target)
                }
                other => Err(VideoError::InvalidInput(format!(
                    "presets: unknown action {other:?} (list|show|save|delete|apply)"))),
            }
        }
        "cache" => {
            let action = arg_str(args, "action").ok_or_else(|| VideoError::InvalidInput(
                "cache needs action (stats|clear|path)".into()))?.to_string();
            match action.as_str() {
                "stats" => rust_form_result("cache", &crate::cache::cache_stats()),
                "path" => rust_form_result("cache", &serde_json::json!({
                    "path": crate::cache::cache_root()
                        .map(|p| p.display().to_string()),
                    "enabled": crate::cache::cache_root().is_some(),
                })),
                "clear" => {
                    let report = crate::cache::clear_cache(arg_str(args, "kind"))?;
                    rust_form_result("cache", &report)
                }
                other => Err(VideoError::InvalidInput(format!(
                    "cache: unknown action {other:?} (stats|clear|path)"))),
            }
        }
        "interchange" => {
            let action = arg_str(args, "action").ok_or_else(|| VideoError::InvalidInput(
                "interchange needs action (export|import|subtitle-convert)".into()))?.to_string();
            let input = arg_str(args, "input").ok_or_else(|| VideoError::InvalidInput(
                "interchange needs input".into()))?.to_string();
            let output = arg_str(args, "output").ok_or_else(|| VideoError::InvalidInput(
                "interchange needs output".into()))?.to_string();
            let input = PathBuf::from(input);
            let output = PathBuf::from(output);
            match action.as_str() {
                "subtitle-convert" => {
                    let r = crate::interchange::convert_subtitles(
                        &input, &output, arg_str(args, "from"), arg_str(args, "to"))?;
                    rust_form_result("interchange", &r)
                }
                "export" => {
                    let project = match crate::project_file::AliProject::load(&input) {
                        Ok(p) => p.project,
                        Err(_) => Project::load_json(&input)?,
                    };
                    let format = arg_str(args, "format").map(|f| f.to_string())
                        .or_else(|| crate::interchange::detect_format(&output).map(|f| f.to_string()))
                        .ok_or_else(|| VideoError::InvalidInput(format!(
                            "cannot detect format from {}; pass format edl|fcpxml|xmeml|otio|csv",
                            output.display())))?;
                    let r = crate::interchange::export_timeline(&project, &format, &output)?;
                    rust_form_result("interchange", &r)
                }
                "import" => {
                    let fps = arg_f64(args, "fps").map(|f| f as i32).unwrap_or(30);
                    let (project, r) = crate::interchange::import_timeline(
                        &input, arg_str(args, "format"), fps)?;
                    crate::project_file::AliProject::new(project).save(&output)?;
                    rust_form_result("interchange", &r)
                }
                other => Err(VideoError::InvalidInput(format!(
                    "interchange: unknown action {other:?} (export|import|subtitle-convert)"))),
            }
        }
        "capture" => {
            let action = arg_str(args, "action").ok_or_else(|| VideoError::InvalidInput(
                "capture needs action (devices|plan|record)".into()))?.to_string();
            match action.as_str() {
                "devices" => {
                    let r = crate::capture::list_capture_devices()
                        .map_err(|e| e.to_video_error())?;
                    rust_form_result("capture", &r)
                }
                "plan" | "record" => {
                    let req = crate::capture::CaptureRequest {
                        kind: arg_str(args, "kind").unwrap_or("screen").to_string(),
                        device: arg_str(args, "device").map(|s| s.to_string()),
                        audio_device: arg_str(args, "audio_device").map(|s| s.to_string()),
                        width: arg_f64(args, "width").map(|v| v as u32),
                        height: arg_f64(args, "height").map(|v| v as u32),
                        fps: arg_f64(args, "fps").map(|v| v as u32).unwrap_or(30),
                        duration_ms: arg_u64(args, "duration_ms", 0),
                        output: arg_str(args, "output").ok_or_else(|| VideoError::InvalidInput(
                            "capture needs output".into()))?.to_string(),
                        consent: arg_bool(args, "consent", false),
                    };
                    if action == "plan" {
                        let argv = crate::capture::capture_plan(&req)
                            .map_err(|e| e.to_video_error())?;
                        rust_form_result("capture", &serde_json::json!({
                            "argv": argv, "ran": false,
                            "label": "Ali Studio ffmpeg capture (not OBS)",
                        }))
                    } else {
                        let r = crate::capture::run_capture(&req, None)
                            .map_err(|e| e.to_video_error())?;
                        rust_form_result("capture", &r)
                    }
                }
                other => Err(VideoError::InvalidInput(format!(
                    "capture: unknown action {other:?} (devices|plan|record)"))),
            }
        }
        "smart-local" => {
            // Smart-local round: deterministic rules, no AI/weights.
            use crate::smart_local as smart;
            let action = arg_str(args, "action").ok_or_else(|| VideoError::InvalidInput(
                "smart-local needs action (contact-sheet|duplicates|auto-chapters|highlight|filler-remove)".into()))?.to_string();
            let source = |args: &Value| -> Result<String, VideoError> {
                arg_str(args, "source").map(|s| s.to_string()).ok_or_else(|| {
                    VideoError::InvalidInput("smart-local needs source".into())
                })
            };
            match action.as_str() {
                "contact-sheet" => {
                    let req = smart::ContactSheetRequest {
                        source: source(args)?,
                        output: arg_str(args, "output").ok_or_else(|| VideoError::InvalidInput(
                            "contact-sheet needs output".into()))?.to_string(),
                        mode: arg_str(args, "mode").unwrap_or("interval").to_string(),
                        count: arg_u64(args, "count", 12) as u32,
                        cols: arg_u64(args, "cols", 4) as u32,
                        thumb_width: arg_u64(args, "thumb_width", 320) as u32,
                        scene_threshold: arg_f64(args, "threshold").unwrap_or(0.4),
                        timestamps: arg_bool(args, "timestamps", true),
                        font_path: arg_str(args, "font_path").map(|s| s.to_string()),
                    };
                    let r = smart::contact_sheet(&req).map_err(|e| e.to_video_error())?;
                    rust_form_result("smart-local", &r)
                }
                "duplicates" => {
                    let files: Vec<String> = args.get("files")
                        .and_then(|v| v.as_array())
                        .map(|a| a.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect())
                        .unwrap_or_default();
                    let r = smart::find_duplicates(
                        &files,
                        arg_u64(args, "samples", 5) as u32,
                        arg_f64(args, "threshold").unwrap_or(10.0),
                    ).map_err(|e| e.to_video_error())?;
                    rust_form_result("smart-local", &r)
                }
                "auto-chapters" => {
                    let src = source(args)?;
                    let r = smart::auto_chapters(
                        std::path::Path::new(&src),
                        arg_u64(args, "min_chapter_ms", 30_000),
                        arg_f64(args, "threshold").unwrap_or(0.4),
                    ).map_err(|e| e.to_video_error())?;
                    rust_form_result("smart-local", &r)
                }
                "highlight" => {
                    let face_boxes: Vec<smart::FaceBox> = match args.get("face_boxes") {
                        Some(v) => serde_json::from_value(v.clone()).map_err(|e| {
                            VideoError::InvalidInput(format!("face_boxes: {e}"))
                        })?,
                        None => Vec::new(),
                    };
                    let req = smart::HighlightRequest {
                        source: source(args)?,
                        output: arg_str(args, "output").map(|s| s.to_string()),
                        target_ms: arg_u64(args, "target_ms", 30_000),
                        segment_ms: arg_u64(args, "segment_ms", 5_000),
                        face_boxes,
                        scene_threshold: arg_f64(args, "threshold").unwrap_or(0.4),
                    };
                    let r = smart::highlight_reel(&req).map_err(|e| e.to_video_error())?;
                    rust_form_result("smart-local", &r)
                }
                "filler-remove" => {
                    let words: Vec<smart::WordTiming> = match args.get("words") {
                        Some(v) => serde_json::from_value(v.clone()).map_err(|e| {
                            VideoError::InvalidInput(format!("words: {e}"))
                        })?,
                        None => Vec::new(),
                    };
                    let req = smart::FillerRequest {
                        source: source(args)?,
                        output: arg_str(args, "output").map(|s| s.to_string()),
                        words,
                        duration_ms: args.get("duration_ms").and_then(|v| v.as_u64()),
                        pad_ms: arg_u64(args, "pad_ms", 80),
                        max_gap_ms: args.get("max_gap_ms").and_then(|v| v.as_u64()),
                        remove_fillers: arg_bool(args, "remove_fillers", true),
                    };
                    let r = smart::filler_removal(&req).map_err(|e| e.to_video_error())?;
                    rust_form_result("smart-local", &r)
                }
                other => Err(VideoError::InvalidInput(format!(
                    "smart-local: unknown action {other:?} (contact-sheet|duplicates|auto-chapters|highlight|filler-remove)"))),
            }
        }
        "vector-motion" => {
            use crate::vector_motion as vm;
            let action = arg_str(args, "action").ok_or_else(|| VideoError::InvalidInput(
                "vector-motion needs action (svg|lottie|text)".into()))?.to_string();
            let output = arg_str(args, "output").ok_or_else(|| VideoError::InvalidInput(
                "vector-motion needs output".into()))?.to_string();
            let fps = args.get("fps").and_then(|v| v.as_u64()).unwrap_or(30) as u32;
            match action.as_str() {
                "svg" | "lottie" => {
                    let source = arg_str(args, "source").ok_or_else(|| VideoError::InvalidInput(
                        "vector-motion svg/lottie needs source".into()))?.to_string();
                    let req = vm::VectorRequest {
                        source,
                        output,
                        width: args.get("width").and_then(|v| v.as_u64()).map(|v| v as u32),
                        height: args.get("height").and_then(|v| v.as_u64()).map(|v| v as u32),
                        fps,
                        duration_ms: args.get("duration_ms").and_then(|v| v.as_u64()),
                        at_ms: args.get("at_ms").and_then(|v| v.as_u64()).unwrap_or(0),
                        background: arg_str(args, "background").map(|s| s.to_string()),
                        frames_dir: arg_str(args, "frames_dir").map(|s| s.to_string()),
                    };
                    let r = if action == "svg" { vm::render_svg(&req) } else { vm::render_lottie(&req) }
                        .map_err(|e| e.to_video_error())?;
                    rust_form_result("vector-motion", &r)
                }
                "text" => {
                    let text = arg_str(args, "text").ok_or_else(|| VideoError::InvalidInput(
                        "vector-motion text needs text".into()))?.to_string();
                    let req = vm::TextAnimRequest {
                        text,
                        output,
                        width: args.get("width").and_then(|v| v.as_u64()).unwrap_or(1280) as u32,
                        height: args.get("height").and_then(|v| v.as_u64()).unwrap_or(720) as u32,
                        fps,
                        duration_ms: args.get("duration_ms").and_then(|v| v.as_u64()).unwrap_or(2000),
                        effect: arg_str(args, "effect").unwrap_or("fade").to_string(),
                        color: arg_str(args, "color").map(|s| s.to_string()),
                        background: arg_str(args, "background").map(|s| s.to_string()),
                        font_size: args.get("font_size").and_then(|v| v.as_f64()).map(|v| v as f32),
                        font_path: arg_str(args, "font_path").map(|s| s.to_string()),
                        frames_dir: arg_str(args, "frames_dir").map(|s| s.to_string()),
                    };
                    let r = vm::render_text_animation(&req).map_err(|e| e.to_video_error())?;
                    rust_form_result("vector-motion", &r)
                }
                other => Err(VideoError::InvalidInput(format!(
                    "vector-motion: unknown action {other:?} (svg|lottie|text)"))),
            }
        }
        "scene-3d" => {
            // Deserialize the whole request; serde defaults fill gaps.
            let req: crate::scene3d::Scene3dRequest = serde_json::from_value(args.clone())
                .map_err(|e| VideoError::InvalidInput(format!("scene-3d request: {e}")))?;
            let r = crate::scene3d::render_3d(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("scene-3d", &r)
        }
        "vfx" => {
            let req: crate::vfx::VfxRequest = serde_json::from_value(args.clone())
                .map_err(|e| VideoError::InvalidInput(format!("vfx request: {e}")))?;
            let r = crate::vfx::render_vfx(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("vfx", &r)
        }
        "audio-synth" => {
            let req: crate::audio_synth::AudioSynthRequest = serde_json::from_value(args.clone())
                .map_err(|e| VideoError::InvalidInput(format!("audio-synth request: {e}")))?;
            let r = crate::audio_synth::render_audio_synth(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("audio-synth", &r)
        }
        "photo" => {
            let req: crate::photo::PhotoRequest = serde_json::from_value(args.clone())
                .map_err(|e| VideoError::InvalidInput(format!("photo request: {e}")))?;
            let r = crate::photo::render_photo(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("photo", &r)
        }
        "social" => {
            let req: crate::social::SocialRequest = serde_json::from_value(args.clone())
                .map_err(|e| VideoError::InvalidInput(format!("social request: {e}")))?;
            let r = crate::social::run_social(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("social", &r)
        }
        "qc" => {
            let req: crate::qc::QcRequest = serde_json::from_value(args.clone())
                .map_err(|e| VideoError::InvalidInput(format!("qc request: {e}")))?;
            let r = crate::qc::run_qc(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("qc", &r)
        }
        "archive" => {
            let req: crate::archive::ArchiveRequest = serde_json::from_value(args.clone())
                .map_err(|e| VideoError::InvalidInput(format!("archive request: {e}")))?;
            let r = crate::archive::run_archive(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("archive", &r)
        }
        "draw-anim" => {
            let req: crate::draw_anim::DrawRequest = spec_req(args)?;
            let r = crate::draw_anim::run_draw(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("draw-anim", &r)
        }
        "node-graph" => {
            let req: crate::node_graph::NodeGraphRequest = spec_req(args)?;
            let r = crate::node_graph::run_node_graph(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("node-graph", &r)
        }
        "script" => {
            let req: crate::script::ScriptRequest = spec_req(args)?;
            let r = crate::script::run_script(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("script", &r)
        }
        "grade" => {
            let req: crate::grade::GradeRequest = spec_req(args)?;
            let r = crate::grade::run_grade(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("grade", &r)
        }
        "restore" => {
            let req: crate::restore::RestoreRequest = spec_req(args)?;
            let r = crate::restore::run_restore(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("restore", &r)
        }
        "video360" => {
            let req: crate::video360::Video360Request = spec_req(args)?;
            let r = crate::video360::run_video360(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("video360", &r)
        }
        "tracker" => {
            let req: crate::tracker::TrackerRequest = spec_req(args)?;
            let r = crate::tracker::run_tracker(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("tracker", &r)
        }
        "object-remove" => {
            let req: crate::inpaint::InpaintRequest = spec_req(args)?;
            let r = crate::inpaint::run_inpaint(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("object-remove", &r)
        }
        "green-screen" => {
            let req: crate::greenscreen::GreenscreenRequest = spec_req(args)?;
            let r = crate::greenscreen::run_greenscreen(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("green-screen", &r)
        }
        "hdr" => {
            let req: crate::hdr::HdrRequest = spec_req(args)?;
            let r = crate::hdr::run_hdr(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("hdr", &r)
        }
        "retime" => {
            let req: crate::retime::RetimeRequest = spec_req(args)?;
            let r = crate::retime::run_retime(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("retime", &r)
        }
        "scale" => {
            let req: crate::scale::ScaleRequest = spec_req(args)?;
            let r = crate::scale::run_scale(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("scale", &r)
        }

        "podcast" => {
            let req: crate::podcast::PodcastRequest = spec_req(args)?;
            let r = crate::podcast::run_podcast(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("podcast", &r)
        }
        "tutorial" => {
            let req: crate::tutorial::TutorialRequest = spec_req(args)?;
            let r = crate::tutorial::run_tutorial(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("tutorial", &r)
        }
        "dataviz" => {
            let req: crate::dataviz::DatavizRequest = spec_req(args)?;
            let r = crate::dataviz::run_dataviz(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("dataviz", &r)
        }
        "map-route" => {
            let req: crate::map_route::MapRouteRequest = spec_req(args)?;
            let r = crate::map_route::run_map_route(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("map-route", &r)
        }
        "lyric-video" => {
            let req: crate::lyric_video::LyricRequest = spec_req(args)?;
            let r = crate::lyric_video::run_lyric_video(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("lyric-video", &r)
        }
        "sports" => {
            let req: crate::sports::SportsRequest = spec_req(args)?;
            let r = crate::sports::run_sports(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("sports", &r)
        }
        "whiteboard" => {
            let req: crate::whiteboard::WhiteboardRequest = spec_req(args)?;
            let r = crate::whiteboard::run_whiteboard(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("whiteboard", &r)
        }
        "meme" => {
            let req: crate::meme::MemeRequest = spec_req(args)?;
            let r = crate::meme::run_meme(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("meme", &r)
        }
        "tour" => {
            let req: crate::tour::TourRequest = spec_req(args)?;
            let r = crate::tour::run_tour(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("tour", &r)
        }
        "event" => {
            let req: crate::event::EventRequest = spec_req(args)?;
            let r = crate::event::run_event(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("event", &r)
        }
        "news" => {
            let req: crate::news::NewsRequest = spec_req(args)?;
            let r = crate::news::run_news(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("news", &r)
        }
        "education" => {
            let req: crate::education::EducationRequest = spec_req(args)?;
            let r = crate::education::run_education(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("education", &r)
        }
        "gaming" => {
            let req: crate::gaming::GamingRequest = spec_req(args)?;
            let r = crate::gaming::run_gaming(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("gaming", &r)
        }
        "cooking" => {
            let req: crate::cooking::CookingRequest = spec_req(args)?;
            let r = crate::cooking::run_cooking(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("cooking", &r)
        }
        "fitness" => {
            let req: crate::fitness::FitnessRequest = spec_req(args)?;
            let r = crate::fitness::run_fitness(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("fitness", &r)
        }
        "subtitle-edit" => {
            let req: crate::subtitle_editor::SubtitleEditRequest = spec_req(args)?;
            let r = crate::subtitle_editor::run_subtitle_edit(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("subtitle-edit", &r)
        }
        "color-match" => {
            let req: crate::color_match::ColorMatchRequest = spec_req(args)?;
            let r = crate::color_match::run_color_match(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("color-match", &r)
        }
        "export-farm" => {
            let req: crate::export_farm::ExportFarmRequest = spec_req(args)?;
            let r = crate::export_farm::run_export_farm(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("export-farm", &r)
        }
        "privacy" => {
            let req: crate::privacy::PrivacyRequest = spec_req(args)?;
            let r = crate::privacy::run_privacy(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("privacy", &r)
        }
        "visualizer" => {
            let req: crate::visualizer::VisualizerRequest = spec_req(args)?;
            let r = crate::visualizer::run_visualizer(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("visualizer", &r)
        }
        "intro-outro" => {
            let req: crate::intro_outro::IntroOutroRequest = spec_req(args)?;
            let r = crate::intro_outro::run_intro_outro(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("intro-outro", &r)
        }
        "stopmotion" => {
            let req: crate::stopmotion::StopMotionRequest = spec_req(args)?;
            let r = crate::stopmotion::run_stopmotion(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("stopmotion", &r)
        }
        "timelapse" => {
            let req: crate::timelapse::TimelapseRequest = spec_req(args)?;
            let r = crate::timelapse::run_timelapse(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("timelapse", &r)
        }
        "docscan" => {
            let req: crate::docscan::DocScanRequest = spec_req(args)?;
            let r = crate::docscan::run_docscan(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("docscan", &r)
        }

        "music-video" => {
            let req: crate::music_video::MusicVideoRequest = spec_req(args)?;
            let r = crate::music_video::run_music_video(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("music-video", &r)
        }
        "interview" => {
            let req: crate::interview::InterviewRequest = spec_req(args)?;
            let r = crate::interview::run_interview(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("interview", &r)
        }
        "travel-vlog" => {
            let req: crate::travel_vlog::TravelVlogRequest = spec_req(args)?;
            let r = crate::travel_vlog::run_travel_vlog(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("travel-vlog", &r)
        }
        "anim-studio" => {
            let req: crate::anim_studio::AnimStudioRequest = spec_req(args)?;
            let r = crate::anim_studio::run_anim_studio(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("anim-studio", &r)
        }
        "comic" => {
            let req: crate::comic::ComicRequest = spec_req(args)?;
            let r = crate::comic::run_comic(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("comic", &r)
        }
        "audiobook" => {
            let req: crate::audiobook::AudiobookRequest = spec_req(args)?;
            let r = crate::audiobook::run_audiobook(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("audiobook", &r)
        }
        "live-stream" => {
            let req: crate::live_stream::LiveStreamRequest = spec_req(args)?;
            let r = crate::live_stream::run_live_stream(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("live-stream", &r)
        }
        "repair" => {
            let req: crate::repair::RepairRequest = spec_req(args)?;
            let r = crate::repair::run_repair(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("repair", &r)
        }
        "library" => {
            let req: crate::library::LibraryRequest = spec_req(args)?;
            let r = crate::library::run_library(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("library", &r)
        }
        "presentation" => {
            let req: crate::presentation::PresentationRequest = spec_req(args)?;
            let r = crate::presentation::run_presentation(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("presentation", &r)
        }
        "kids-story" => {
            let req: crate::kids_story::KidsStoryRequest = spec_req(args)?;
            let r = crate::kids_story::run_kids_story(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("kids-story", &r)
        }
        "ad-product" => {
            let req: crate::ad_product::AdProductRequest = spec_req(args)?;
            let r = crate::ad_product::run_ad_product(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("ad-product", &r)
        }
        "documentary" => {
            let req: crate::documentary::DocumentaryRequest = spec_req(args)?;
            let r = crate::documentary::run_documentary(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("documentary", &r)
        }
        "music-practice" => {
            let req: crate::music_practice::MusicPracticeRequest = spec_req(args)?;
            let r = crate::music_practice::run_music_practice(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("music-practice", &r)
        }
        "language" => {
            let req: crate::language::LanguageRequest = spec_req(args)?;
            let r = crate::language::run_language(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("language", &r)
        }
        "shop-live" => {
            let req: crate::shop_live::ShopLiveRequest = spec_req(args)?;
            let r = crate::shop_live::run_shop_live(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("shop-live", &r)
        }
        "sermon" => {
            let req: crate::sermon::SermonRequest = spec_req(args)?;
            let r = crate::sermon::run_sermon(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("sermon", &r)
        }
        "security-cam" => {
            let req: crate::security_cam::SecurityCamRequest = spec_req(args)?;
            let r = crate::security_cam::run_security_cam(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("security-cam", &r)
        }
        "karaoke-party" => {
            let req: crate::karaoke_party::KaraokePartyRequest = spec_req(args)?;
            let r = crate::karaoke_party::run_karaoke_party(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("karaoke-party", &r)
        }
        "weather-cards" => {
            let req: crate::weather_cards::WeatherCardsRequest = spec_req(args)?;
            let r = crate::weather_cards::run_weather_cards(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("weather-cards", &r)
        }
        "family-archive" => {
            let req: crate::family_archive::FamilyArchiveRequest = spec_req(args)?;
            let r = crate::family_archive::run_family_archive(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("family-archive", &r)
        }
        "code-tutorial" => {
            let req: crate::code_tutorial::CodeTutorialRequest = spec_req(args)?;
            let r = crate::code_tutorial::run_code_tutorial(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("code-tutorial", &r)
        }
        "finance" => {
            let req: crate::finance::FinanceRequest = spec_req(args)?;
            let r = crate::finance::run_finance(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("finance", &r)
        }
        "health" => {
            let req: crate::health::HealthRequest = spec_req(args)?;
            let r = crate::health::run_health(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("health", &r)
        }
        "virtual-bg" => {
            let req: crate::virtual_bg::VirtualBgRequest = spec_req(args)?;
            let r = crate::virtual_bg::run_virtual_bg(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("virtual-bg", &r)
        }
        "product-spin" => {
            let req: crate::product_spin::ProductSpinRequest = spec_req(args)?;
            let r = crate::product_spin::run_product_spin(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("product-spin", &r)
        }
        "event-promo" => {
            let req: crate::event_promo::EventPromoRequest = spec_req(args)?;
            let r = crate::event_promo::run_event_promo(&req).map_err(|e| e.to_video_error())?;
            rust_form_result("event-promo", &r)
        }
        "settings" => {
            let get = |k: &str| arg_str(args, k).map(|s| s.to_string());
            let action = get("action").ok_or_else(|| VideoError::InvalidInput(
                "settings needs action (get|set|path)".into()))?;
            let path = get("settings_path").map(PathBuf::from)
                .unwrap_or_else(crate::settings::settings_path);
            match action.as_str() {
                "path" => rust_form_result("settings", &serde_json::json!({
                    "path": path.display().to_string(),
                })),
                "get" | "set" => {
                    let (mut settings, existed) =
                        crate::settings::load_settings(&path)
                            .map_err(|e| e.to_video_error())?;
                    if action == "set" {
                        let key = get("key").ok_or_else(|| VideoError::InvalidInput(
                            "settings set needs key".into()))?;
                        let value = get("value")
                            .or_else(|| args.get("value").map(|v| match v {
                                Value::Bool(b) => b.to_string(),
                                Value::Number(n) => n.to_string(),
                                _ => v.to_string(),
                            }))
                            .ok_or_else(|| VideoError::InvalidInput(
                                "settings set needs value".into()))?;
                        settings.set_field(&key, &value)
                            .map_err(|e| e.to_video_error())?;
                        crate::settings::save_settings(&path, &settings)
                            .map_err(|e| e.to_video_error())?;
                    }
                    rust_form_result("settings", &serde_json::json!({
                        "path": path.display().to_string(),
                        "existed": existed || action == "set",
                        "settings": settings,
                    }))
                }
                other => Err(VideoError::InvalidInput(format!(
                    "settings: unknown action {other:?} (get|set|path)"))),
            }
        }
        "plugins" => {
            let action = arg_str(args, "action").ok_or_else(|| VideoError::InvalidInput(
                "plugins needs action (list|consent|run|example)".into()))?.to_string();
            let dir = arg_str(args, "plugins_dir").map(PathBuf::from)
                .unwrap_or_else(crate::plugins::plugins_dir);
            match action.as_str() {
                "list" => {
                    let found = crate::plugins::discover_plugins(&dir);
                    rust_form_result("plugins", &serde_json::json!({
                        "dir": found.dir,
                        "dir_exists": found.dir_exists,
                        "plugins": found.plugins,
                        "errors": found.errors.iter()
                            .map(|(p, e)| serde_json::json!({"path": p, "error": e}))
                            .collect::<Vec<_>>(),
                    }))
                }
                "example" => {
                    let path = crate::plugins::write_example(&dir)?;
                    rust_form_result("plugins", &serde_json::json!({
                        "written": path.display().to_string(),
                    }))
                }
                "consent" | "run" => {
                    let name = arg_str(args, "name").ok_or_else(|| VideoError::InvalidInput(
                        "plugins consent/run needs name".into()))?.to_string();
                    let found = crate::plugins::discover_plugins(&dir);
                    let manifest = found.plugins.iter().find(|p| p.name == name)
                        .ok_or_else(|| VideoError::InvalidInput(format!(
                            "no plugin {name:?} in {} ({} discovered)",
                            found.dir, found.plugins.len())))?;
                    let mut values = std::collections::BTreeMap::new();
                    if let Some(obj) = args.get("args").and_then(|v| v.as_object()) {
                        for (k, v) in obj {
                            values.insert(k.clone(), match v {
                                Value::String(s) => s.clone(),
                                other => other.to_string(),
                            });
                        }
                    }
                    if action == "consent" {
                        rust_form_result("plugins", &manifest.consent_prompt(&values)?)
                    } else {
                        let consent = arg_bool(args, "consent", false);
                        let manifest = manifest.clone();
                        let result = tokio::task::spawn_blocking(move || {
                            crate::plugins::run_plugin(&manifest, &values, consent)
                        }).await.map_err(|e| VideoError::RenderFailed(format!("plugin task: {e}")))??;
                        rust_form_result("plugins", &result)
                    }
                }
                other => Err(VideoError::InvalidInput(format!(
                    "plugins: unknown action {other:?} (list|consent|run|example)"))),
            }
        }
        "review" => {
            let action = arg_str(args, "action").ok_or_else(|| VideoError::InvalidInput(
                "review needs action (list|add|resolve|reopen|reply|delete|export-html)".into()))?.to_string();
            let project_file = arg_str(args, "project_file").ok_or_else(|| VideoError::InvalidInput(
                "review needs project_file (.aliproject)".into()))?.to_string();
            let path = PathBuf::from(&project_file);
            let mut project = crate::project_file::AliProject::load(&path)?;
            let fps = project.project.timeline.fps;
            let mut save = false;
            let result = match action.as_str() {
                "list" => serde_json::json!({
                    "project": project.name, "fps": fps,
                    "open": crate::review::open_count(&project),
                    "comments": project.comments.iter().map(|c| serde_json::json!({
                        "id": c.id, "frame": c.frame, "end_frame": c.end_frame,
                        "timecode": crate::review::timecode(c.frame, fps),
                        "author": c.author, "text": c.text, "status": c.status,
                        "at": c.at, "replies": c.replies,
                    })).collect::<Vec<_>>(),
                }),
                "add" => {
                    let frame = args.get("frame").and_then(|v| v.as_i64())
                        .ok_or_else(|| VideoError::InvalidInput("review add needs frame".into()))?;
                    let id = crate::review::add_comment(&mut project, frame,
                        args.get("end_frame").and_then(|v| v.as_i64()),
                        arg_str(args, "author").unwrap_or(""),
                        arg_str(args, "text").unwrap_or(""),
                        arg_str(args, "at").unwrap_or(""))?;
                    save = true;
                    serde_json::json!({ "id": id, "timecode": crate::review::timecode(frame, fps) })
                }
                "resolve" | "reopen" => {
                    let id = arg_str(args, "id").ok_or_else(|| VideoError::InvalidInput(
                        "review resolve/reopen needs id".into()))?;
                    crate::review::set_status(&mut project, id,
                        if action == "resolve" { "resolved" } else { "open" })?;
                    save = true;
                    serde_json::json!({ "id": id, "status": if action == "resolve" { "resolved" } else { "open" } })
                }
                "reply" => {
                    let id = arg_str(args, "id").ok_or_else(|| VideoError::InvalidInput(
                        "review reply needs id".into()))?.to_string();
                    crate::review::add_reply(&mut project, &id,
                        arg_str(args, "author").unwrap_or(""),
                        arg_str(args, "text").unwrap_or(""),
                        arg_str(args, "at").unwrap_or(""))?;
                    save = true;
                    serde_json::json!({ "id": id })
                }
                "delete" => {
                    let id = arg_str(args, "id").ok_or_else(|| VideoError::InvalidInput(
                        "review delete needs id".into()))?.to_string();
                    crate::review::delete_comment(&mut project, &id)?;
                    save = true;
                    serde_json::json!({ "id": id, "deleted": true })
                }
                "export-html" => {
                    let output = arg_str(args, "output").map(PathBuf::from)
                        .unwrap_or_else(|| project_output_path(&project_file, "-review", "html"));
                    std::fs::write(&output, crate::review::review_sheet_html(&project))?;
                    serde_json::json!({
                        "output": output.display().to_string(),
                        "comments": project.comments.len(),
                        "open": crate::review::open_count(&project),
                    })
                }
                other => return Err(VideoError::InvalidInput(format!(
                    "review: unknown action {other:?} (list|add|resolve|reopen|reply|delete|export-html)"))),
            };
            if save {
                project.save(&path)?;
            }
            rust_form_result("review", &result)
        }
        "encoders" => {
            rust_form_result("encoders", &serde_json::json!({
                "preference": crate::hwaccel::preference(),
                "encoders": crate::hwaccel::detect_encoders(),
                "selected": crate::hwaccel::choose_encoder(),
            }))
        }
        "media" => {
            let spec = spec_json(args).unwrap_or_else(|_| args.clone());
            let get = |k: &str| spec.get(k).and_then(|v| v.as_str())
                .or_else(|| arg_str(args, k)).map(|s| s.to_string());
            let action = get("action").ok_or_else(|| VideoError::InvalidInput(
                "media needs action (import|waveform|proxy|chapters-youtube|chapters-embed|relink)".into()))?;
            let need = |k: &str| get(k).ok_or_else(|| VideoError::InvalidInput(
                format!("media action {action} needs {k}")));
            match action.as_str() {
                "import" => {
                    let path = need("path")?;
                    let thumb = get("thumb_dir").map(PathBuf::from);
                    let item = crate::media::import_media(
                        std::path::Path::new(&path), thumb.as_deref())?;
                    rust_form_result("media", &item)
                }
                "waveform" => {
                    let path = need("path")?;
                    let buckets = spec.get("buckets").and_then(|v| v.as_u64())
                        .unwrap_or(256) as usize;
                    let w = crate::media::waveform_peaks(
                        std::path::Path::new(&path), buckets)?;
                    rust_form_result("media", &w)
                }
                "proxy" => {
                    let path = need("path")?;
                    let dir = need("out_dir")?;
                    let r = crate::media::make_proxy(
                        std::path::Path::new(&path), std::path::Path::new(&dir))?;
                    rust_form_result("media", &r)
                }
                "chapters-youtube" => {
                    let proj = need("project_path")?;
                    let ap = crate::project_file::AliProject::load(
                        std::path::Path::new(&proj))?;
                    let text = crate::media::youtube_chapters_text(&ap.project)?;
                    Ok(json!({
                        "tool": "ali-studio/media",
                        "status": "ok",
                        "action": "chapters-youtube",
                        "chapters": crate::media::chapters(&ap.project).len(),
                        "text": text,
                        "verified": true,
                    }))
                }
                "chapters-embed" => {
                    let input = need("path")?;
                    let output = need("output")?;
                    let proj = need("project_path")?;
                    let ap = crate::project_file::AliProject::load(
                        std::path::Path::new(&proj))?;
                    let n = crate::media::embed_chapters(
                        std::path::Path::new(&input),
                        std::path::Path::new(&output), &ap.project)?;
                    Ok(json!({
                        "tool": "ali-studio/media",
                        "status": "ok",
                        "action": "chapters-embed",
                        "output": output,
                        "chapters": n,
                        "verified": true,
                    }))
                }
                "relink" => {
                    let proj = need("project_path")?;
                    let dir = need("dir")?;
                    let path = std::path::Path::new(&proj);
                    let mut ap = crate::project_file::AliProject::load(path)?;
                    let rep = crate::media::relink_missing(
                        &mut ap.project, &mut ap.media, std::path::Path::new(&dir))?;
                    ap.save(path)?;
                    rust_form_result("media", &rep)
                }
                other => Err(VideoError::InvalidInput(format!(
                    "media: unknown action {other:?} (import|waveform|proxy|chapters-youtube|chapters-embed|relink)"))),
            }
        }
        "color-audio" => {
            let spec = spec_json(args).unwrap_or_else(|_| args.clone());
            let get = |k: &str| spec.get(k).and_then(|v| v.as_str())
                .or_else(|| arg_str(args, k)).map(|s| s.to_string());
            let action = get("action").ok_or_else(|| VideoError::InvalidInput(
                "color-audio needs action (lut-apply|scopes|duck|voice-clean|multicam-sync|multicam-render|beats)".into()))?;
            let need = |k: &str| get(k).ok_or_else(|| VideoError::InvalidInput(
                format!("color-audio action {action} needs {k}")));
            let loudness = match get("loudness") {
                Some(v) => crate::color_audio::LoudnessPreset::parse(&v)?,
                None => crate::color_audio::LoudnessPreset::Streaming,
            };
            let num = |k: &str| spec.get(k).and_then(|v| v.as_f64());
            match action.as_str() {
                "lut-apply" => {
                    let r = crate::color_audio::apply_lut(
                        std::path::Path::new(&need("path")?),
                        std::path::Path::new(&need("cube_path")?),
                        std::path::Path::new(&need("output")?),
                        num("intensity").unwrap_or(1.0))?;
                    rust_form_result("color-audio", &r)
                }
                "scopes" => {
                    let r = crate::color_audio::scopes(
                        std::path::Path::new(&need("path")?),
                        num("at_ms").unwrap_or(0.0) as u64,
                        std::path::Path::new(&get("out_dir")
                            .unwrap_or_else(|| "ali-studio-scopes".into())))?;
                    rust_form_result("color-audio", &r)
                }
                "duck" => {
                    let mut params = crate::color_audio::DuckParams {
                        loudness, ..Default::default()
                    };
                    if let Some(v) = num("music_gain_db") { params.music_gain_db = v; }
                    if let Some(v) = num("ratio") { params.ratio = v; }
                    if let Some(v) = num("threshold") { params.threshold = v; }
                    let r = crate::color_audio::duck_music(
                        std::path::Path::new(&need("path")?),
                        std::path::Path::new(&need("music_path")?),
                        std::path::Path::new(&need("output")?), &params)?;
                    rust_form_result("color-audio", &r)
                }
                "voice-clean" => {
                    let mut params = crate::color_audio::VoiceCleanParams {
                        loudness, ..Default::default()
                    };
                    if let Some(v) = num("gate_db") { params.gate_threshold_db = v; }
                    if let Some(v) = num("deess") { params.deess = v; }
                    let r = crate::color_audio::clean_voice(
                        std::path::Path::new(&need("path")?),
                        std::path::Path::new(&need("output")?), &params)?;
                    rust_form_result("color-audio", &r)
                }
                "multicam-sync" => {
                    let r = crate::color_audio::multicam_sync(
                        std::path::Path::new(&need("reference_path")?),
                        std::path::Path::new(&need("other_path")?))?;
                    rust_form_result("color-audio", &r)
                }
                "multicam-render" => {
                    let switches: Vec<crate::color_audio::AngleSwitch> = spec
                        .get("switches")
                        .ok_or_else(|| VideoError::InvalidInput(
                            "multicam-render needs switches [{at_ms, angle}]".into()))
                        .and_then(|v| serde_json::from_value(v.clone()).map_err(|e| {
                            VideoError::InvalidInput(format!("switches: {e}"))
                        }))?;
                    let r = crate::color_audio::multicam_render(
                        std::path::Path::new(&need("reference_path")?),
                        std::path::Path::new(&need("other_path")?),
                        &switches,
                        num("end_ms").map(|v| v as u64),
                        loudness,
                        std::path::Path::new(&need("output")?))?;
                    rust_form_result("color-audio", &r)
                }
                "beats" => {
                    let beats = crate::color_audio::detect_beats(
                        std::path::Path::new(&need("path")?),
                        num("min_interval_ms").unwrap_or(250.0) as u64,
                        num("sensitivity").unwrap_or(6.0))?;
                    let mut markers_added = None;
                    if let Some(proj) = get("project_path") {
                        let path = std::path::Path::new(&proj);
                        let mut ap = crate::project_file::AliProject::load(path)?;
                        markers_added = Some(crate::color_audio::beats_to_markers(
                            &mut ap.project, &beats.beats_ms));
                        ap.save(path)?;
                    }
                    Ok(json!({
                        "tool": "ali-studio/color-audio",
                        "status": "ok",
                        "action": "beats",
                        "beats_ms": beats.beats_ms,
                        "bpm": beats.bpm,
                        "method": beats.method,
                        "markers_added": markers_added,
                        "verified": beats.verified,
                    }))
                }
                other => Err(VideoError::InvalidInput(format!(
                    "color-audio: unknown action {other:?} (lut-apply|scopes|duck|voice-clean|multicam-sync|multicam-render|beats)"))),
            }
        }
        "render" => {
            let project = project_from_args(args)?;
            let output = arg_str(args, "output")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    let base = arg_str(args, "project_file").unwrap_or("project.json");
                    project_output_path(base, "-render", "mp4")
                });
            let r = engine
                .render(crate::RenderRequest {
                    project,
                    output: output.clone(),
                    progress: None,
                    cancel: None,
                })
                .await?;
            let v = engine.verify(&output, Some(r.duration_s), 0.15).await?;
            Ok(json!({
                "tool": "ali-studio/render",
                "status": "ok",
                "output": output.to_string_lossy(),
                "duration_s": r.duration_s,
                "verified": v.decodes_cleanly && v.duration_ok,
                "probe": { "duration_s": v.duration_s },
            }))
        }
        "export-otio" => {
            let project = project_from_args(args)?;
            let output = arg_str(args, "output")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    let base = arg_str(args, "project_file").unwrap_or("project.json");
                    project_output_path(base, "", "otio.json")
                });
            let r = engine.export_otio(project, &output).await?;
            Ok(json!({
                "tool": "ali-studio/export-otio",
                "status": "ok",
                "output": output.to_string_lossy(),
                "clips": r.clips,
                "tracks": r.tracks,
                "duration_s": r.duration_s,
            }))
        }
        _ => unreachable!(),
    }
}

fn jsonrpc_error(id: &Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn jsonrpc_result(id: &Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

/// Handle one parsed JSON-RPC message. Returns `Some(response)` for
/// requests (which have an `id`), `None` for notifications.
pub(crate) async fn handle_message(engine: &FfmpegEngine, msg: &Value, initialized: &mut bool) -> Option<Value> {
    let id = msg.get("id").cloned().unwrap_or(Value::Null);
    let is_notification = msg.get("id").is_none();
    let method = match msg.get("method").and_then(|m| m.as_str()) {
        Some(m) => m.to_string(),
        None => {
            if is_notification {
                return None;
            }
            return Some(jsonrpc_error(&id, -32600, "invalid request: no method"));
        }
    };
    // Notifications never get a response.
    if is_notification {
        return None;
    }
    if method != "initialize" && method != "ping" && !*initialized {
        return Some(jsonrpc_error(
            &id,
            -32002,
            "server not initialized: send initialize first",
        ));
    }
    match method.as_str() {
        "initialize" => {
            *initialized = true;
            Some(jsonrpc_result(
                &id,
                json!({
                    "protocolVersion": PROTOCOL_VERSION,
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "ali-studio", "version": VERSION },
                }),
            ))
        }
        "ping" => Some(jsonrpc_result(&id, json!({}))),
        "tools/list" => Some(jsonrpc_result(
            &id,
            json!({ "tools": tools_list() }),
        )),
        "tools/call" => {
            let params = msg.get("params").cloned().unwrap_or(json!({}));
            let name = match params.get("name").and_then(|n| n.as_str()) {
                Some(n) => n.to_string(),
                None => {
                    return Some(jsonrpc_error(
                        &id,
                        -32602,
                        "tools/call needs params.name (string)",
                    ))
                }
            };
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            let (result, is_error) = call_tool(engine, &name, &args).await;
            let content = json!([{
                "type": "text",
                "text": serde_json::to_string(&result).unwrap_or_else(|_| "{}".into()),
            }]);
            let mut out = json!({
                "content": content,
                "isError": is_error,
            });
            if !is_error {
                out["structuredContent"] = result;
            }
            Some(jsonrpc_result(&id, out))
        }
        other => Some(jsonrpc_error(
            &id,
            -32601,
            &format!("method not found: {other}"),
        )),
    }
}

/// Run the MCP server on stdio until stdin closes (EOF).
/// Returns the process exit code: 0 on clean EOF.
pub async fn run_stdio_server(engine: FfmpegEngine) -> i32 {
    // A dedicated thread reads stdin lines; the async loop receives
    // them through a channel so no runtime worker is blocked on stdin.
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        use std::io::BufRead;
        let stdin = std::io::stdin();
        for line in stdin.lock().lines() {
            match line {
                Ok(l) => {
                    if tx.send(l).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });
    let rx = Arc::new(Mutex::new(rx));
    let mut initialized = false;
    loop {
        let rx2 = Arc::clone(&rx);
        let line = tokio::task::spawn_blocking(move || rx2.lock().unwrap().recv())
            .await;
        let line = match line {
            Ok(Ok(l)) => l,
            _ => break, // channel closed (EOF) or task failed: clean exit
        };
        if line.trim().is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                let resp = jsonrpc_error(&Value::Null, -32700, &format!("parse error: {e}"));
                println!("{}", serde_json::to_string(&resp).unwrap());
                let _ = std::io::stdout().flush();
                continue;
            }
        };
        if let Some(resp) = handle_message(&engine, &msg, &mut initialized).await {
            println!("{}", serde_json::to_string(&resp).unwrap());
            let _ = std::io::stdout().flush();
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_list_has_all_one_hundred_four() {
        let list = tools_list();
        let arr = list.as_array().unwrap();
        assert_eq!(arr.len(), 179);
        // Every name appears exactly once.
        let mut names: Vec<&str> = arr
            .iter()
            .filter_map(|t| t.get("name").and_then(|n| n.as_str()))
            .collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), 179);
        let names: Vec<&str> = arr
            .iter()
            .filter_map(|t| t.get("name").and_then(|n| n.as_str()))
            .collect();
        for short in TOOL_NAMES {
            assert!(
                names.contains(&tool_wire_name(short).as_str()),
                "missing tool ali-studio/{short}"
            );
        }
    }

    #[test]
    fn tool_schemas_match_draft_required_fields() {
        // Cross-check against the draft file the schemas were ported
        // from: same 10 names, same required fields per tool.
        let draft = include_str!("../tests/fixtures/mcp-tools.json");
        let draft_v: Value = serde_json::from_str(draft).unwrap();
        let draft_tools = draft_v["tools"].as_array().unwrap();
        assert_eq!(draft_tools.len(), 10);
        let list = tools_list();
        for dt in draft_tools {
            let name = dt["name"].as_str().unwrap();
            let ours = list
                .as_array()
                .unwrap()
                .iter()
                .find(|t| t["name"] == name)
                .unwrap_or_else(|| panic!("tool {name} missing from server list"));
            let draft_req = dt["inputSchema"]["required"]
                .as_array()
                .map(|a| a.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>())
                .unwrap_or_default();
            let our_req = ours["inputSchema"]["required"]
                .as_array()
                .map(|a| a.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>())
                .unwrap_or_default();
            assert_eq!(our_req, draft_req, "required fields differ for {name}");
        }
    }

    #[test]
    fn parse_time_forms() {
        assert_eq!(parse_time_str("1.5"), Some(1.5));
        assert_eq!(parse_time_str("1:30"), Some(90.0));
        assert_eq!(parse_time_str("01:02:03"), Some(3723.0));
        assert_eq!(parse_time_str("01:02:03:15"), Some(3723.0));
        assert_eq!(parse_time_str("junk"), None);
        assert_eq!(parse_time(&json!(2.5)), Some(2.5));
    }

    #[test]
    fn error_kind_mapping() {
        assert_eq!(
            error_kind(&VideoError::MissingTool("x".into())),
            "missing_tool"
        );
        assert_eq!(
            error_kind(&VideoError::InvalidInput("x".into())),
            "input"
        );
        assert_eq!(
            error_kind(&VideoError::Unsupported("x".into())),
            "unsupported"
        );
        assert_eq!(
            error_kind(&VideoError::NotMeasured("x".into())),
            "not_measured"
        );
        assert_eq!(error_kind(&VideoError::Timeout("x".into())), "timeout");
    }

    #[test]
    fn short_name_strips_prefix() {
        assert_eq!(short_name("ali-studio/probe"), "probe");
        assert_eq!(short_name("probe"), "probe");
    }

    #[tokio::test]
    async fn unknown_tool_returns_structured_error() {
        let engine = FfmpegEngine;
        let (result, is_error) = call_tool(&engine, "ali-studio/nope", &json!({})).await;
        assert!(is_error);
        assert_eq!(result["error"]["kind"], "unsupported");
    }

    // --- public embeddable dispatch API ---

    #[test]
    fn public_dispatch_covers_whole_catalogue() {
        assert_eq!(TOOL_NAMES.len(), 179);
        for short in TOOL_NAMES {
            assert!(is_dispatchable_tool(short), "{short} not dispatchable");
            assert!(
                is_dispatchable_tool(&tool_wire_name(short)),
                "ali-studio/{short} not dispatchable"
            );
        }
        assert!(!is_dispatchable_tool("nope"));
        assert!(!is_dispatchable_tool("ali-studio/nope"));
        assert!(!is_dispatchable_tool(""));
    }

    #[tokio::test]
    async fn public_dispatch_unknown_tool_is_unsupported_not_panic() {
        let engine = FfmpegEngine;
        let err = dispatch_tool(&engine, "ali-studio/nope", &json!({}))
            .await
            .unwrap_err();
        assert_eq!(error_kind(&err), "unsupported");
    }

    #[test]
    fn public_dispatch_blocking_runs_real_tools() {
        // Cheap, filesystem-only tools with caller-supplied temp paths:
        // proves the blocking entry routes into real dispatch arms
        // without ffmpeg or touching the user's real settings/plugins.
        let dir = std::env::temp_dir().join(format!(
            "ali-studio-dispatch-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let dir_s = dir.to_string_lossy().into_owned();

        let r = dispatch_tool_blocking(
            "ali-studio/templates",
            &json!({ "action": "list", "dir": dir_s }),
        )
        .expect("templates list dispatch");
        assert_eq!(r["tool"], "ali-studio/templates");
        assert_eq!(r["status"], "ok");

        let settings_path = dir.join("settings.json").to_string_lossy().into_owned();
        let r = dispatch_tool_blocking(
            "settings",
            &json!({ "action": "path", "settings_path": settings_path }),
        )
        .expect("settings path dispatch");
        assert_eq!(r["tool"], "ali-studio/settings");
        assert_eq!(r["result"]["path"], settings_path);

        let presets_path = dir.join("presets.json").to_string_lossy().into_owned();
        let r = dispatch_tool_blocking(
            "ali-studio/presets",
            &json!({ "action": "list", "presets_path": presets_path }),
        )
        .expect("presets list dispatch");
        assert_eq!(r["tool"], "ali-studio/presets");
        assert_eq!(r["status"], "ok");

        let err = dispatch_tool_blocking("ali-studio/nope", &json!({})).unwrap_err();
        assert_eq!(error_kind(&err), "unsupported");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn public_dispatch_blocking_refused_inside_runtime() {
        // Must refuse honestly instead of panicking in block_on.
        let err = dispatch_tool_blocking("ali-studio/templates", &json!({ "action": "list" }))
            .unwrap_err();
        assert_eq!(error_kind(&err), "unsupported");
    }

    #[tokio::test]
    async fn call_before_initialize_is_enforced_by_handler() {
        let engine = FfmpegEngine;
        let mut init = false;
        let msg = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}});
        let resp = handle_message(&engine, &msg, &mut init).await.unwrap();
        assert_eq!(resp["error"]["code"], -32002);
        let msg = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "test", "version": "0"}}});
        let resp = handle_message(&engine, &msg, &mut init).await.unwrap();
        assert_eq!(resp["result"]["protocolVersion"], "2024-11-05");
        assert!(init);
    }

    #[tokio::test]
    async fn unknown_method_returns_32601() {
        let engine = FfmpegEngine;
        let mut init = true;
        let msg = json!({"jsonrpc": "2.0", "id": 9, "method": "resources/list", "params": {}});
        let resp = handle_message(&engine, &msg, &mut init).await.unwrap();
        assert_eq!(resp["error"]["code"], -32601);
    }

    #[tokio::test]
    async fn notification_gets_no_response() {
        let engine = FfmpegEngine;
        let mut init = true;
        let msg = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        assert!(handle_message(&engine, &msg, &mut init).await.is_none());
    }

    // --- rust_form tools over MCP (Agent V) ---

    #[test]
    fn rust_form_schemas_carry_spec_alternatives() {
        // Every rust-form tool schema offers spec/spec_file; the
        // declarative-edit schema (JSON5, not JSON) offers spec_file
        // / spec_text instead.
        let list = tools_list();
        let arr = list.as_array().unwrap();
        for t in arr.iter().skip(10) {
            let name = t["name"].as_str().unwrap();
            let props = &t["inputSchema"]["properties"];
            if name == "ali-studio/declarative-edit" {
                assert!(props.get("spec_file").is_some(), "{name} lacks spec_file");
                assert!(props.get("spec_text").is_some(), "{name} lacks spec_text");
            } else {
                assert!(props.get("spec").is_some(), "{name} lacks spec");
                assert!(props.get("spec_file").is_some(), "{name} lacks spec_file");
            }
        }
    }

    #[tokio::test]
    async fn rust_form_rank_clips_via_spec_object() {
        // The Agent U demo spec, embedded at compile time so the test
        // does not depend on the server's cwd.
        let spec: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/rank-clips.json"
        ))
        .unwrap();
        let engine = FfmpegEngine;
        let (result, is_error) = call_tool(
            &engine,
            "ali-studio/rank-clips",
            &json!({ "spec": spec }),
        )
        .await;
        assert!(!is_error, "rank-clips failed: {result}");
        assert_eq!(result["tool"], "ali-studio/rank-clips");
        assert_eq!(result["status"], "ok");
        // Every candidate carries score_source "local" (NOT LLM scores).
        assert_eq!(result["result"]["selected"][0]["score_source"], "local");
        assert_eq!(
            result["result"]["info"]["selected"],
            result["result"]["selected"].as_array().unwrap().len() as u64
        );
    }

    #[tokio::test]
    async fn rust_form_shorts_via_flat_args() {
        let engine = FfmpegEngine;
        let args = json!({
            "segments": [
                { "start_ms": 0, "end_ms": 20000, "text": "first", "speech_ms": 18000 },
                { "start_ms": 30000, "end_ms": 90000, "text": "second", "speech_ms": 30000 }
            ],
            "src_w": 1920, "src_h": 1080, "preset": "shorts", "take": 2, "cue_count": 4
        });
        let (result, is_error) = call_tool(&engine, "shorts", &args).await;
        assert!(!is_error, "shorts failed: {result}");
        assert_eq!(result["result"]["preset"]["name"], "shorts");
    }

    #[tokio::test]
    async fn rust_form_invalid_request_is_input_error() {
        // Empty arguments: serde reports the missing fields as an
        // `input` error, never a guessed request.
        let engine = FfmpegEngine;
        let (result, is_error) = call_tool(&engine, "ali-studio/rank-clips", &json!({})).await;
        assert!(is_error);
        assert_eq!(result["error"]["kind"], "input");
    }

    #[tokio::test]
    async fn rust_form_transcribe_cpp_refuses_missing_tool() {
        // No whisper-cli binary and no model in this VM: the driver
        // must refuse missing_tool, never download anything.
        let engine = FfmpegEngine;
        let args = json!({
            "input": "/tmp/merge-v-test-tone.wav",
            "opts": {
                "binary": "/tmp/does-not-exist-whisper-cli",
                "model": "/tmp/does-not-exist-model.bin",
                "language": "Auto",
                "split_on_word": true,
                "threads": 0,
                "timeout_secs": 0
            }
        });
        let (result, is_error) =
            call_tool(&engine, "ali-studio/transcribe-cpp", &args).await;
        assert!(is_error, "transcribe-cpp should refuse: {result}");
        assert_eq!(result["error"]["kind"], "missing_tool");
    }

    #[tokio::test]
    async fn rust_form_remotion_refuses_without_eligibility() {
        // The Agent T demo spec declares no eligibility: the licence
        // gate must refuse unsupported, never render.
        let spec: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/remotion-no-eligibility.json"
        ))
        .unwrap();
        let engine = FfmpegEngine;
        let (result, is_error) = call_tool(
            &engine,
            "ali-studio/remotion-render",
            &json!({ "spec": spec }),
        )
        .await;
        assert!(is_error, "remotion-render should refuse: {result}");
        assert_eq!(result["error"]["kind"], "unsupported");
    }

    #[tokio::test]
    async fn rust_form_resolve_adapter_routes_timeline_list() {
        let engine = FfmpegEngine;
        let args = json!({ "tool": "timeline", "action": "list", "params": {} });
        let (result, is_error) =
            call_tool(&engine, "ali-studio/resolve-adapter", &args).await;
        assert!(!is_error, "resolve-adapter timeline/list failed: {result}");
        assert_eq!(result["tool"], "ali-studio/resolve-adapter");
    }

    #[tokio::test]
    async fn rust_form_declarative_edit_needs_spec() {
        let engine = FfmpegEngine;
        let (result, is_error) =
            call_tool(&engine, "ali-studio/declarative-edit", &json!({})).await;
        assert!(is_error);
        assert_eq!(result["error"]["kind"], "input");
    }

    #[tokio::test]
    async fn rust_form_spec_file_missing_is_input_error() {
        let engine = FfmpegEngine;
        let args = json!({ "spec_file": "/tmp/does-not-exist-spec.json" });
        let (result, is_error) = call_tool(&engine, "ali-studio/rank-clips", &args).await;
        assert!(is_error);
        assert_eq!(result["error"]["kind"], "input");
    }

    #[tokio::test]
    async fn rust_form_montage_via_spec_object() {
        // The Agent W demo spec, embedded at compile time so the test
        // does not depend on the server's cwd.
        let spec: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/montage.json"
        ))
        .unwrap();
        let engine = FfmpegEngine;
        let (result, is_error) = call_tool(
            &engine,
            "ali-studio/montage",
            &json!({ "spec": spec }),
        )
        .await;
        assert!(!is_error, "montage failed: {result}");
        assert_eq!(result["tool"], "ali-studio/montage");
        assert_eq!(result["status"], "ok");
        assert_eq!(result["result"]["delivered"], true);
        // scene_detect routes to an Ali Studio op; the provider
        // selector is refused (paid generation), not fatal.
        assert_eq!(result["result"]["routed"], json!(["SceneDetect"]));
        assert_eq!(result["result"]["refused"], json!(["tts_selector"]));
        assert_eq!(result["result"]["spent_usd"], 0.0);
    }

    #[tokio::test]
    async fn rust_form_chatcut_records_timeline_refusal() {
        // The Agent W demo spec: the AddTransition op is accepted by
        // the session but honestly refused by the timeline — recorded
        // in timeline_refused, never fatal, and the run still delivers.
        let spec: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/chatcut.json"
        ))
        .unwrap();
        let engine = FfmpegEngine;
        let (result, is_error) = call_tool(
            &engine,
            "ali-studio/chatcut",
            &json!({ "spec": spec }),
        )
        .await;
        assert!(!is_error, "chatcut failed: {result}");
        assert_eq!(result["result"]["delivered"], true);
        assert_eq!(result["result"]["applied_ops"], 3);
        assert_eq!(result["result"]["words_kept"], 2);
        assert_eq!(
            result["result"]["timeline_refused"].as_array().unwrap().len(),
            1
        );
    }

    // --- render + export-otio over MCP (Agent Y) ---

    /// One 2 s synthetic clip for the render/export-otio MCP tests.
    /// Returns None when this machine cannot build the fixture
    /// (no ffmpeg, or no libx264/aac): capability skip, not a
    /// panic — CI runners differ (wave-17 root cause was an
    /// unwrap on a NotFound spawn plus both tests racing on one
    /// shared temp dir / half-written a.mp4).
    fn mcp_y_fixture_clip(dir: &std::path::Path, name: &str, freq: u32) -> Option<PathBuf> {
        std::fs::create_dir_all(dir).ok()?;
        let path = dir.join(name);
        if path.is_file() {
            return Some(path);
        }
        // Build beside the target, rename into place: a parallel
        // reader never sees a half-written clip.
        let tmp = dir.join(format!(".{name}-{}.tmp.mp4", std::process::id()));
        let status = std::process::Command::new("ffmpeg")
            .args([
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=2:size=640x360:rate=30",
                "-f",
                "lavfi",
                "-i",
                &format!("sine=frequency={freq}:duration=2"),
                "-shortest",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                tmp.to_str().unwrap(),
            ])
            .status();
        match status {
            Ok(st) if st.success() => {
                if std::fs::rename(&tmp, &path).is_err() && !path.is_file() {
                    let _ = std::fs::remove_file(&tmp);
                    return None;
                }
                let _ = std::fs::remove_file(&tmp);
                Some(path)
            }
            Ok(st) => {
                eprintln!("skip: fixture clip {name} failed to build (ffmpeg exit {st}); libx264/aac may be absent");
                let _ = std::fs::remove_file(&tmp);
                None
            }
            Err(e) => {
                eprintln!("skip: ffmpeg unavailable for fixture clip {name}: {e}");
                None
            }
        }
    }

    fn mcp_y_project(tag: &str) -> Option<(crate::Project, PathBuf)> {
        // Unique dir per test: the two OTIO tests run in parallel.
        let dir = std::env::temp_dir().join(format!(
            "ali-studio-mcp-y-{tag}-{}",
            std::process::id()
        ));
        let a = crate::Clip::from_legacy_ms(mcp_y_fixture_clip(&dir, "a.mp4", 440)?, 0, 2000, 30)
            .unwrap();
        let b = crate::Clip::from_legacy_ms(mcp_y_fixture_clip(&dir, "b.mp4", 660)?, 0, 2000, 30)
            .unwrap();
        let mut tl = crate::Timeline::new(30);
        tl.tracks.push(crate::Track {
            kind: crate::TrackKind::Video,
            name: "V1".to_string(),
            items: vec![
                crate::TimelineItem::Clip(a),
                crate::TimelineItem::Transition(crate::Transition {
                    kind: "cross_dissolve".to_string(),
                    in_offset: crate::RationalTime::new(7, 30).unwrap(),
                    out_offset: crate::RationalTime::new(8, 30).unwrap(),
                }),
                crate::TimelineItem::Clip(b),
            ],
         ..Default::default() });
        Some((
            crate::Project {
                name: "mcp-y".into(),
                timeline: tl,
             ..Default::default() },
            dir,
        ))
    }

    #[tokio::test]
    async fn render_and_export_otio_via_mcp() {
        let engine = FfmpegEngine;
        let Some((project, dir)) = mcp_y_project("render") else {
            return;
        };
        let out = dir.join("mcp-y-render.mp4");
        let spec = serde_json::to_value(project).unwrap();
        let (result, is_error) = call_tool(
            &engine,
            "ali-studio/render",
            &json!({ "spec": spec, "output": out.to_str().unwrap() }),
        )
        .await;
        assert!(!is_error, "render failed: {result}");
        assert_eq!(result["tool"], "ali-studio/render");
        assert_eq!(result["status"], "ok");
        assert_eq!(result["verified"], true);
        // 2 + 2 - 0.5 crossfade = 3.5 s.
        assert!(
            (result["duration_s"].as_f64().unwrap() - 3.5).abs() <= 0.15,
            "render duration: {result}"
        );
        // export-otio on the same project, then import it back.
        let otio = dir.join("mcp-y.otio.json");
        let (result, is_error) = call_tool(
            &engine,
            "ali-studio/export-otio",
            &json!({ "spec": spec, "output": otio.to_str().unwrap() }),
        )
        .await;
        assert!(!is_error, "export-otio failed: {result}");
        assert_eq!(result["tool"], "ali-studio/export-otio");
        assert_eq!(result["clips"], 2);
        assert_eq!(result["tracks"], 1);
        let imp = crate::Project::from_otio_json(&otio).unwrap();
        assert_eq!(imp.project.timeline.clip_count(), 2);
        assert!((imp.project.timeline.duration_seconds() - 4.0).abs() < 1e-9);
    }

    #[tokio::test]
    async fn export_otio_refuses_audio_track_via_mcp() {
        let engine = FfmpegEngine;
        let Some((mut project, dir)) = mcp_y_project("refuse") else {
            return;
        };
        let Some(clip_path) = mcp_y_fixture_clip(&dir, "a.mp4", 440) else {
            return;
        };
        let m = crate::Clip::from_legacy_ms(clip_path, 0, 2000, 30).unwrap();
        project.timeline.tracks.push(crate::Track {
            kind: crate::TrackKind::Audio,
            name: "A1".to_string(),
            items: vec![crate::TimelineItem::Clip(m)],
         ..Default::default() });
        let spec = serde_json::to_value(project).unwrap();
        let (result, is_error) = call_tool(
            &engine,
            "ali-studio/export-otio",
            &json!({ "spec": spec }),
        )
        .await;
        assert!(is_error, "export-otio should have refused: {result}");
        assert_eq!(result["error"]["kind"], "unsupported");
        assert!(
            result["error"]["message"]
                .as_str()
                .unwrap()
                .contains("audio"),
            "{result}"
        );
    }
}
