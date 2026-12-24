//! Wave-17 traceability: every Ali Studio MCP tool mapped to its
//! implementation, execution label and dated live-evidence tier.
//! Generated from source inventories (clone `TOOL_NAMES`, unified
//! `crates/ali-studio/src/main.rs` match arms) and the recorded
//! evidence in `evidence/media-wave4/results.json` (all 179 tools
//! dispatched live, 2026-12-21) plus `evidence/media-wave7/`
//! (the four native intercepts that superseded wave-4
//! `missing_tool`). Tiers are dated evidence, not a promise that a
//! tool passes today with arbitrary input: L3 = real output/result
//! verified live, L2 = plan/validation pass only
//! (`execute_real=false`), L1 = dispatched and refused with a
//! structured error (input spec or missing external tool).
//! See `docs/traceability-media.md` for the full table, CLI/GUI
//! mapping, studio features and gap owners.

use serde_json::{json, Value};

/// One traceability row. `impl_path` is relative to
/// `crates/ali-studio/src/` unless it starts with `media:`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TraceRow {
    pub tool: &'static str,
    pub impl_path: &'static str,
    /// A same-name top-level arm exists in ali-studio `main.rs`.
    pub cli_same_name: bool,
    pub live_tier: &'static str,
}

pub const TRACEABILITY: &[TraceRow] = &[
    TraceRow { tool: "probe", impl_path: "lib.rs (VideoEngine::probe)", cli_same_name: false, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "cut", impl_path: "rust_form/explainroo/cut.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "concat", impl_path: "rust_form/concat.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "caption", impl_path: "media:caption.rs/native.rs (intercept) + tools/caption.rs", cli_same_name: true, live_tier: "L3-real-pass (wave7 native intercept; wave4 missing_tool superseded)" },
    TraceRow { tool: "overlay", impl_path: "tools/overlay.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "loudness", impl_path: "media:caption.rs/native.rs (intercept) + tools/loudness.rs", cli_same_name: true, live_tier: "L3-real-pass (wave7 native intercept; wave4 missing_tool superseded)" },
    TraceRow { tool: "export", impl_path: "tools/export.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "scene-detect", impl_path: "media:caption.rs/native.rs (intercept) + scene_detect.rs", cli_same_name: true, live_tier: "L3-real-pass (wave7 native intercept; wave4 missing_tool superseded)" },
    TraceRow { tool: "silence-trim", impl_path: "media:caption.rs/native.rs (intercept) + silence_trim.rs", cli_same_name: true, live_tier: "L3-real-pass (wave7 native intercept; wave4 missing_tool superseded)" },
    TraceRow { tool: "verify", impl_path: "rust_form/html_animation/verify.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "shorts", impl_path: "rust_form/shorts.rs", cli_same_name: true, live_tier: "L2-plan-pass (wave4, execute_real=false)" },
    TraceRow { tool: "transcript-edit", impl_path: "rust_form/transcript_edit.rs", cli_same_name: true, live_tier: "L2-plan-pass (wave4, execute_real=false)" },
    TraceRow { tool: "talking-head", impl_path: "rust_form/talking_head.rs", cli_same_name: true, live_tier: "L2-plan-pass (wave4, execute_real=false)" },
    TraceRow { tool: "take-one", impl_path: "rust_form/take_one.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "herk-edit", impl_path: "rust_form/herk_edit.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "motion-skills", impl_path: "rust_form/motion_skills.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "promo-film", impl_path: "rust_form/promo_film.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "resolve-adapter", impl_path: "rust_form/resolve_adapter.rs", cli_same_name: true, live_tier: "L2-plan-pass (wave4, execute_real=false)" },
    TraceRow { tool: "uncut-edit", impl_path: "rust_form/uncut.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "declarative-edit", impl_path: "rust_form/declarative_edit.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "motion-plan", impl_path: "rust_form/motion_design/", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "yap-studio", impl_path: "rust_form/yap/", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "transcribe-cpp", impl_path: "rust_form/whisper_cpp/", cli_same_name: true, live_tier: "L1-dispatch, missing external tool (wave4)" },
    TraceRow { tool: "vawe-render", impl_path: "rust_form/vawe.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "frame-motion", impl_path: "rust_form/frame_motion.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "remotion-render", impl_path: "rust_form/remotion.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "thumbnail", impl_path: "rust_form/thumbforge.rs", cli_same_name: true, live_tier: "L2-plan-pass (wave4, execute_real=false)" },
    TraceRow { tool: "explainer-canvas", impl_path: "rust_form/motion_canvas/", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "vedit-edit", impl_path: "rust_form/vedit/", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "ripclips", impl_path: "rust_form/ripclips.rs", cli_same_name: true, live_tier: "L2-plan-pass (wave4, execute_real=false)" },
    TraceRow { tool: "explainroo", impl_path: "rust_form/explainroo/cut.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "makemyclip", impl_path: "rust_form/makemyclip.rs", cli_same_name: true, live_tier: "L2-plan-pass (wave4, execute_real=false)" },
    TraceRow { tool: "rank-clips", impl_path: "rust_form/autoclip.rs", cli_same_name: true, live_tier: "L2-plan-pass (wave4, execute_real=false)" },
    TraceRow { tool: "html-anim", impl_path: "rust_form/html_animation/", cli_same_name: true, live_tier: "L2-plan-pass (wave4, execute_real=false)" },
    TraceRow { tool: "transcribe-fast", impl_path: "rust_form/faster_whisper.rs", cli_same_name: true, live_tier: "L1-dispatch, missing external tool (wave4)" },
    TraceRow { tool: "montage", impl_path: "rust_form/openmontage/", cli_same_name: true, live_tier: "L2-plan-pass (wave4, execute_real=false)" },
    TraceRow { tool: "openmotion", impl_path: "rust_form/openmotion/mod.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "chatcut", impl_path: "rust_form/openchatcut/", cli_same_name: true, live_tier: "L2-plan-pass (wave4, execute_real=false)" },
    TraceRow { tool: "motlab", impl_path: "rust_form/motlab/mod.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "hypit-clone", impl_path: "rust_form/hypit.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "baocut", impl_path: "rust_form/baocut.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "kinetograph", impl_path: "rust_form/kinetograph.rs", cli_same_name: true, live_tier: "L2-plan-pass (wave4, execute_real=false)" },
    TraceRow { tool: "storyline", impl_path: "rust_form/firered/", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "pireel", impl_path: "rust_form/pireel.rs", cli_same_name: true, live_tier: "L2-plan-pass (wave4, execute_real=false)" },
    TraceRow { tool: "gsap-timeline", impl_path: "rust_form/gsap/", cli_same_name: true, live_tier: "L2-plan-pass (wave4, execute_real=false)" },
    TraceRow { tool: "opentake", impl_path: "rust_form/opentake/mod.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "lossless-cut", impl_path: "rust_form/lossless_cut.rs", cli_same_name: true, live_tier: "L2-plan-pass (wave4, execute_real=false)" },
    TraceRow { tool: "oxframe", impl_path: "rust_form/oxframe/mod.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "concat-project", impl_path: "rust_form/concat.rs", cli_same_name: true, live_tier: "L2-plan-pass (wave4, execute_real=false)" },
    TraceRow { tool: "picasso-suite", impl_path: "rust_form/picasso/", cli_same_name: true, live_tier: "L2-plan-pass (wave4, execute_real=false)" },
    TraceRow { tool: "autosubs", impl_path: "rust_form/autosubs/mod.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "lottie-author", impl_path: "rust_form/lottie_author/mod.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "stickman", impl_path: "rust_form/stickman/mod.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "musetalk", impl_path: "rust_form/musetalk/job.rs", cli_same_name: true, live_tier: "L2-plan-pass (wave4, execute_real=false)" },
    TraceRow { tool: "eyes-index", impl_path: "rust_form/eyes/", cli_same_name: true, live_tier: "L2-plan-pass (wave4, execute_real=false)" },
    TraceRow { tool: "whisperx", impl_path: "rust_form/whisperx/mod.rs", cli_same_name: true, live_tier: "L2-plan-pass (wave4, execute_real=false)" },
    TraceRow { tool: "hyperframes", impl_path: "rust_form/hyperframes/mod.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "shotcut", impl_path: "rust_form/shotcut/shotcut.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "kdenlive", impl_path: "rust_form/kdenlive/mod.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "olive", impl_path: "rust_form/olive/mod.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "natron", impl_path: "rust_form/natron/mod.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "blender-vse", impl_path: "rust_form/blender_vse/mod.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "obs", impl_path: "rust_form/obs/mod.rs", cli_same_name: true, live_tier: "L2-plan-pass (wave4, execute_real=false)" },
    TraceRow { tool: "openshot", impl_path: "rust_form/openshot/mod.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "flowblade", impl_path: "rust_form/flowblade/mod.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "pitivi", impl_path: "rust_form/pitivi/pitivi.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "motion", impl_path: "rust_form/motion/job.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "lottie-render", impl_path: "rust_form/lottie_player/", cli_same_name: true, live_tier: "L2-plan-pass (wave4, execute_real=false)" },
    TraceRow { tool: "threejs", impl_path: "rust_form/threejs/mod.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "manim", impl_path: "rust_form/manim/mod.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "animejs", impl_path: "rust_form/animejs/job.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "rive", impl_path: "rust_form/rive/mod.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "kokoro-tts", impl_path: "rust_form/kokoro/", cli_same_name: true, live_tier: "L2-plan-pass (wave4, execute_real=false)" },
    TraceRow { tool: "diffusion-editor", impl_path: "rust_form/diffusion_editor/mod.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "opencut", impl_path: "rust_form/opencut/mod.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "render", impl_path: "rust_form/rive/render.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "export-otio", impl_path: "lib.rs (OTIO export)", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "vsdc", impl_path: "rust_form/vsdc/mod.rs", cli_same_name: true, live_tier: "L2-plan-pass (wave4, execute_real=false)" },
    TraceRow { tool: "davinci-resolve", impl_path: "rust_form/davinci_resolve/mod.rs", cli_same_name: true, live_tier: "L2-plan-pass (wave4, execute_real=false)" },
    TraceRow { tool: "avid", impl_path: "rust_form/avid/aaf.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "grease-pencil", impl_path: "rust_form/grease_pencil/mod.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "krita-animation", impl_path: "rust_form/krita_animation/mod.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "opentoonz", impl_path: "rust_form/opentoonz/fx.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "synfig", impl_path: "rust_form/synfig/mod.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "pencil2d", impl_path: "rust_form/pencil2d/mod.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "tupitube", impl_path: "rust_form/tupitube/mod.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "wick", impl_path: "rust_form/wick/mod.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "enve", impl_path: "rust_form/enve/mod.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "glaxnimate", impl_path: "rust_form/glaxnimate/mod.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "tahoma2d", impl_path: "rust_form/tahoma2d/mod.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "aseprite", impl_path: "rust_form/aseprite/mod.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "piskel", impl_path: "rust_form/piskel/mod.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "libresprite", impl_path: "rust_form/libresprite/mod.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "pipeline", impl_path: "rust_form/autosubs/pipeline.rs", cli_same_name: true, live_tier: "L2-plan-pass (wave4, execute_real=false)" },
    TraceRow { tool: "decorate", impl_path: "decorate.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "batch", impl_path: "batch.rs", cli_same_name: false, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "media", impl_path: "media.rs", cli_same_name: false, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "color-audio", impl_path: "color_audio.rs", cli_same_name: false, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "templates", impl_path: "templates.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "presets", impl_path: "presets.rs", cli_same_name: false, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "encoders", impl_path: "hwaccel.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "settings", impl_path: "settings.rs", cli_same_name: false, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "plugins", impl_path: "plugins.rs", cli_same_name: false, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "review", impl_path: "review.rs", cli_same_name: false, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "cache", impl_path: "cache.rs", cli_same_name: false, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "interchange", impl_path: "interchange.rs", cli_same_name: false, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "capture", impl_path: "capture.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "smart-local", impl_path: "smart_local.rs", cli_same_name: false, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "vector-motion", impl_path: "vector_motion.rs", cli_same_name: false, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "scene-3d", impl_path: "scene3d.rs", cli_same_name: false, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "vfx", impl_path: "vfx.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "audio-synth", impl_path: "audio_synth.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "photo", impl_path: "photo.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "social", impl_path: "social.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "qc", impl_path: "qc.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "archive", impl_path: "archive.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "draw-anim", impl_path: "draw_anim.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "node-graph", impl_path: "node_graph.rs", cli_same_name: true, live_tier: "L2-plan-pass (wave4, execute_real=false)" },
    TraceRow { tool: "script", impl_path: "script.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "grade", impl_path: "grade.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "restore", impl_path: "restore.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "video360", impl_path: "video360.rs", cli_same_name: false, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "tracker", impl_path: "tracker.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "object-remove", impl_path: "inpaint.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "green-screen", impl_path: "greenscreen.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "hdr", impl_path: "hdr.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "retime", impl_path: "retime.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "scale", impl_path: "scale.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "podcast", impl_path: "podcast.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "tutorial", impl_path: "tutorial.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "dataviz", impl_path: "dataviz.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "map-route", impl_path: "map_route.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "lyric-video", impl_path: "lyric_video.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "sports", impl_path: "sports.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "whiteboard", impl_path: "whiteboard.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "meme", impl_path: "meme.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "tour", impl_path: "tour.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "event", impl_path: "event.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "news", impl_path: "news.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "education", impl_path: "education.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "gaming", impl_path: "gaming.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "cooking", impl_path: "cooking.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "fitness", impl_path: "fitness.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "subtitle-edit", impl_path: "subtitle_editor.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "color-match", impl_path: "color_match.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "export-farm", impl_path: "export_farm.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "privacy", impl_path: "privacy.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "visualizer", impl_path: "visualizer.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "intro-outro", impl_path: "intro_outro.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "stopmotion", impl_path: "stopmotion.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "timelapse", impl_path: "timelapse.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "docscan", impl_path: "docscan.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "music-video", impl_path: "music_video.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "interview", impl_path: "interview.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "travel-vlog", impl_path: "travel_vlog.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "anim-studio", impl_path: "anim_studio.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "comic", impl_path: "comic.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "audiobook", impl_path: "audiobook.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "live-stream", impl_path: "live_stream.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "repair", impl_path: "repair.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "library", impl_path: "library.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "presentation", impl_path: "presentation.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "kids-story", impl_path: "kids_story.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "ad-product", impl_path: "ad_product.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "documentary", impl_path: "documentary.rs", cli_same_name: true, live_tier: "L1-dispatch, input-spec refusal (wave4)" },
    TraceRow { tool: "music-practice", impl_path: "music_practice.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "language", impl_path: "language.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "shop-live", impl_path: "shop_live.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "sermon", impl_path: "sermon.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "security-cam", impl_path: "security_cam.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "karaoke-party", impl_path: "karaoke_party.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "weather-cards", impl_path: "weather_cards.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "family-archive", impl_path: "family_archive.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "code-tutorial", impl_path: "code_tutorial.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "finance", impl_path: "finance.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "health", impl_path: "health.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "virtual-bg", impl_path: "virtual_bg.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "product-spin", impl_path: "product_spin.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
    TraceRow { tool: "event-promo", impl_path: "event_promo.rs", cli_same_name: true, live_tier: "L3-real-pass (wave4)" },
];

/// Execution label: native Rust vs engine, per tool. Coarse and
/// honest: ali-studio core planning/document work is native Rust;
/// rendering/encoding inside those tools is the ffmpeg engine;
/// named external editors are not invoked by the interop tools.
pub fn execution_label(tool: &str) -> &'static str {
    match tool {
        "caption" | "loudness" | "scene-detect" | "silence-trim" => {
            "native Rust intercept in crates/media + ffmpeg engine"
        }
        "remotion-render" => {
            "LICENCE-GATED plan only: no Remotion render has run; eligibility declaration required"
        }
        "transcribe-cpp" => "external engine: user-installed whisper.cpp (missing_tool when absent)",
        "transcribe-fast" => {
            "external engine: user-installed faster-whisper sidecar (missing_tool when absent)"
        }
        "blender-vse" => {
            "native Rust Blender-VSE document authoring; Blender itself not invoked, render UNPROVEN (absent)"
        }
        _ => match crate::catalog::categorize(tool) {
            crate::catalog::family::EDITOR_INTEROP => {
                "native Rust plan/document (+ ffmpeg execute_real where offered); named editor not invoked"
            }
            _ => "ali-studio core native Rust; ffmpeg engine for render/encode where applicable",
        },
    }
}

/// Gap owner for tools below L3. `None` when L3-proven.
pub fn gap_owner(tool: &str) -> Option<&'static str> {
    let row = TRACEABILITY.iter().find(|r| r.tool == tool)?;
    if row.live_tier.starts_with("L3") {
        return None;
    }
    Some(match tool {
        "remotion-render" => "owner decision: Remotion licence eligibility, then ali-studio lane",
        "transcribe-cpp" | "transcribe-fast" => {
            "user machine: install whisper engine + model (never downloaded/bundled)"
        }
        _ if row.live_tier.starts_with("L2") => {
            "media lane: execute_real live run with caller media fixtures"
        }
        _ => "ali-studio lane: publish complete nested input schema / valid spec fixture, then re-run live",
    })
}

pub fn traceability_summary() -> Value {
    let count = |prefix: &str| {
        TRACEABILITY.iter().filter(|r| r.live_tier.starts_with(prefix)).count()
    };
    json!({
        "tools": TRACEABILITY.len(),
        "dispatch_routed": "179/179 (wave4 evidence)",
        "l3_real_pass": count("L3"),
        "l2_plan_pass": count("L2"),
        "l1_dispatch_refusal": count("L1"),
        "cli_same_name": TRACEABILITY.iter().filter(|r| r.cli_same_name).count(),
        "remotion": execution_label("remotion-render"),
        "blender": execution_label("blender-vse"),
        "doc": "docs/traceability-media.md",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn traceability_covers_exactly_the_179_catalogue_tools() {
        let names: Vec<&str> = TRACEABILITY.iter().map(|r| r.tool).collect();
        assert_eq!(names, ali_studio::mcp::TOOL_NAMES.to_vec());
        assert!(TRACEABILITY.iter().all(|r| !r.impl_path.is_empty()));
    }

    #[test]
    fn tier_counts_match_recorded_evidence() {
        // Wave4: 93 real + 27 plan pass, 53 input + 6 missing_tool.
        // Wave7 superseded 4 missing_tool with real native passes,
        // leaving 97 L3, 27 L2, 55 L1 (53 input + 2 transcribe).
        let s = traceability_summary();
        assert_eq!(s["tools"], 179);
        assert_eq!(s["l3_real_pass"], 97);
        assert_eq!(s["l2_plan_pass"], 27);
        assert_eq!(s["l1_dispatch_refusal"], 55);
        assert_eq!(s["cli_same_name"], 165);
    }

    #[test]
    fn gated_and_external_tools_are_labelled_not_native() {
        assert!(execution_label("remotion-render").contains("LICENCE-GATED"));
        assert!(execution_label("blender-vse").contains("UNPROVEN"));
        assert!(execution_label("transcribe-cpp").contains("external engine"));
        assert!(gap_owner("remotion-render").unwrap().contains("owner decision"));
        assert!(gap_owner("probe").is_none(), "L3 tool has no gap owner");
        for row in TRACEABILITY {
            if !row.live_tier.starts_with("L3") {
                assert!(gap_owner(row.tool).is_some(), "{} needs a gap owner", row.tool);
            }
        }
    }
}

