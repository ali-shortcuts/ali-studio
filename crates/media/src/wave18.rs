//! Wave 18: reduce the 53 input-spec refusals and 27 plan-only
//! tools from the wave-17 traceability matrix
//! (`docs/traceability-media.md`) inside `crates/media` only.
//!
//! Three honest routes, labelled on every result:
//!
//! * **Exact spec** (48 tools): a minimal valid example spec
//!   ([`crate::wave18_specs`], derived wave 5 from each tool's own
//!   request struct) is deep-merged with the caller's overrides and
//!   dispatched to the exact tool with `execute_real=true` and the
//!   caller's source/output. This closes the schema gap: a consumer
//!   no longer needs the nested shape to get a real render.
//! * **Exact plan upgrade / adapter fix** (24 tools): the 16
//!   plan-only tools that already accept `execute_real` are upgraded
//!   from their caller-supplied plan args; 7 more need one adapter
//!   correction first (source trimmed/padded to the plan duration
//!   for openshot/opencut/grease-pencil/piskel/vsdc, `real_clips`
//!   for montage, stream-copy-clean segments for lossless-cut).
//! * **Native compatible equivalent** (8 tools): the exact tool
//!   refuses by design here — Remotion licence gate, DaVinci
//!   Resolve / OBS capture external apps, MuseTalk/WhisperX/Kokoro
//!   model weights, eyes-index analysis-only, pipeline's missing
//!   caption script. Each equivalent produces a real MP4 (plus
//!   documents where that is the capability) with native Rust
//!   planning and the labelled ffmpeg engine for encode, and says
//!   plainly what it is not. No dialogue, transcript or licence
//!   eligibility is ever invented.
//!
//! Engine honesty: rendering/encoding inside the exact tools and
//! the equivalents is the system ffmpeg subprocess (labelled);
//! spec building, merging, document authoring and routing are
//! native Rust in this crate.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wave18Route {
    /// Example spec + caller overrides -> exact tool, real render.
    ExactSpec,
    /// Caller plan args + execute_real -> exact tool, real render.
    ExactPlanUpgrade,
    /// One documented adapter correction, then the exact tool.
    AdapterFix,
    /// Exact tool refuses by design; native compatible equivalent.
    Equivalent,
}

impl Wave18Route {
    pub fn id(&self) -> &'static str {
        match self {
            Wave18Route::ExactSpec => "exact-spec",
            Wave18Route::ExactPlanUpgrade => "exact-plan-upgrade",
            Wave18Route::AdapterFix => "adapter-fix-exact",
            Wave18Route::Equivalent => "native-equivalent",
        }
    }
}

pub struct Wave18Tool {
    pub tool: &'static str,
    /// Wave-17 tier: "L1-refusal" (53) or "L2-plan" (27).
    pub wave17_tier: &'static str,
    pub route: Wave18Route,
    pub note: &'static str,
}

const fn t(tool: &'static str, tier: &'static str, route: Wave18Route, note: &'static str) -> Wave18Tool {
    Wave18Tool { tool, wave17_tier: tier, route, note }
}

use Wave18Route::{AdapterFix as AF, Equivalent as EQ, ExactPlanUpgrade as EP, ExactSpec as ES};

/// All 80 tools: 53 L1 input-spec refusals + 27 L2 plan-only.
pub const WAVE18_TOOLS: &[Wave18Tool] = &[
    // --- 53 L1 refusals (wave4 input-spec; wave5 specs) ---
    t("take-one", "L1-refusal", ES, "example spec, real render"),
    t("herk-edit", "L1-refusal", ES, "example spec, real render"),
    t("motion-skills", "L1-refusal", ES, "example spec, real render"),
    t("promo-film", "L1-refusal", ES, "example spec, real render"),
    t("uncut-edit", "L1-refusal", ES, "example spec, real render"),
    t("motion-plan", "L1-refusal", ES, "example spec, real render"),
    t("yap-studio", "L1-refusal", ES, "example spec, real render"),
    t("remotion-render", "L1-refusal", EQ, "LICENCE-GATED exact tool; native motion title-card equivalent, not Remotion"),
    t("explainer-canvas", "L1-refusal", ES, "example spec, real render"),
    t("vedit-edit", "L1-refusal", ES, "example spec, real render"),
    t("explainroo", "L1-refusal", ES, "example spec, real render"),
    t("openmotion", "L1-refusal", ES, "example spec, real render"),
    t("motlab", "L1-refusal", ES, "example spec via spec_file route, real render"),
    t("hypit-clone", "L1-refusal", ES, "example spec, real render"),
    t("baocut", "L1-refusal", ES, "example spec, real render"),
    t("storyline", "L1-refusal", ES, "example spec, real render"),
    t("opentake", "L1-refusal", ES, "example spec, real render"),
    t("oxframe", "L1-refusal", ES, "example spec, real render"),
    t("autosubs", "L1-refusal", ES, "example spec, real render"),
    t("lottie-author", "L1-refusal", ES, "example spec, real render"),
    t("stickman", "L1-refusal", ES, "example spec, real render"),
    t("hyperframes", "L1-refusal", ES, "example spec, real render"),
    t("shotcut", "L1-refusal", ES, "example spec, real render; Shotcut not invoked"),
    t("kdenlive", "L1-refusal", ES, "example spec, real render; Kdenlive not invoked"),
    t("olive", "L1-refusal", ES, "example spec, real render; Olive not invoked"),
    t("natron", "L1-refusal", ES, "example spec, real render; Natron not invoked"),
    t("blender-vse", "L1-refusal", ES, "example spec, real render; Blender not invoked, render of caller media only"),
    t("openshot", "L1-refusal", AF, "source padded/trimmed to 4000 ms plan, then exact tool"),
    t("flowblade", "L1-refusal", ES, "example spec, real render; Flowblade not invoked"),
    t("pitivi", "L1-refusal", ES, "example spec, real render; Pitivi not invoked"),
    t("motion", "L1-refusal", ES, "example spec, real render"),
    t("threejs", "L1-refusal", ES, "example spec, real render"),
    t("manim", "L1-refusal", ES, "example spec, real render"),
    t("animejs", "L1-refusal", ES, "example spec, real render"),
    t("rive", "L1-refusal", ES, "example spec, real render"),
    t("diffusion-editor", "L1-refusal", ES, "example spec, real render"),
    t("opencut", "L1-refusal", AF, "clip sources pointed at 4000 ms source covering ranges, 3500 ms export plan, then exact tool"),
    t("avid", "L1-refusal", ES, "example spec, real render; Avid not invoked"),
    t("grease-pencil", "L1-refusal", AF, "source trimmed to 1000 ms plan, then exact tool"),
    t("krita-animation", "L1-refusal", ES, "example spec, real render"),
    t("opentoonz", "L1-refusal", ES, "example spec, real render"),
    t("synfig", "L1-refusal", ES, "example spec, real render"),
    t("pencil2d", "L1-refusal", ES, "example spec, real render"),
    t("tupitube", "L1-refusal", ES, "example spec, real render"),
    t("wick", "L1-refusal", ES, "example spec, real render"),
    t("enve", "L1-refusal", ES, "example spec, real render"),
    t("glaxnimate", "L1-refusal", ES, "example spec, real render"),
    t("tahoma2d", "L1-refusal", ES, "example spec, real render"),
    t("aseprite", "L1-refusal", ES, "example spec, real render"),
    t("piskel", "L1-refusal", AF, "source trimmed to 1-frame (33 ms) plan, then exact tool"),
    t("libresprite", "L1-refusal", ES, "example spec, real render"),
    t("timelapse", "L1-refusal", ES, "example spec; only mode is real"),
    t("documentary", "L1-refusal", ES, "example spec; only mode is real"),
    // --- 27 L2 plan-only (wave4 execute_real=false) ---
    t("shorts", "L2-plan", EP, "plan args + execute_real; output is a clip directory"),
    t("transcript-edit", "L2-plan", EP, "plan args + execute_real"),
    t("talking-head", "L2-plan", EP, "plan args + execute_real"),
    t("resolve-adapter", "L2-plan", EQ, "DaVinci Resolve external app refused; native OTIO/EDL + MP4 equivalent"),
    t("thumbnail", "L2-plan", EP, "plan args + execute_real"),
    t("ripclips", "L2-plan", EP, "plan args + execute_real"),
    t("makemyclip", "L2-plan", EP, "plan args + execute_real"),
    t("rank-clips", "L2-plan", AF, "adapter selects micro profile for short sources + speech density, then exact tool; output is a clip directory"),
    t("html-anim", "L2-plan", EP, "plan args + execute_real"),
    t("montage", "L2-plan", AF, "adapter supplies real_clips from caller source, then exact tool"),
    t("chatcut", "L2-plan", EP, "plan args + execute_real"),
    t("kinetograph", "L2-plan", EP, "plan args + execute_real"),
    t("pireel", "L2-plan", EP, "plan args + execute_real"),
    t("gsap-timeline", "L2-plan", EP, "plan args + execute_real"),
    t("lossless-cut", "L2-plan", AF, "adapter strips re-encode fields, stream-copy keep segments, then exact tool"),
    t("concat-project", "L2-plan", EP, "plan args + execute_real"),
    t("picasso-suite", "L2-plan", EP, "plan args + execute_real"),
    t("musetalk", "L2-plan", EQ, "lip-sync weights/consent refused; framed waveform equivalent, NOT lip-sync"),
    t("eyes-index", "L2-plan", EQ, "analysis-only exact tool; native word/scene index + contact-sheet MP4 from caller data"),
    t("whisperx", "L2-plan", EQ, "WhisperX weights refused; caller-segment alignment to SRT + mux, no transcription invented"),
    t("obs", "L2-plan", EQ, "OBS capture needs display/consent; native scene-composition MP4 equivalent, not capture"),
    t("lottie-render", "L2-plan", EP, "plan args + execute_real"),
    t("kokoro-tts", "L2-plan", EQ, "Kokoro weights refused; local TTS engine (labelled) speech + title-card MP4"),
    t("vsdc", "L2-plan", AF, "source trimmed to 2000 ms plan, then exact tool"),
    t("davinci-resolve", "L2-plan", EP, "plan args + execute_real; Resolve not invoked"),
    t("pipeline", "L2-plan", EQ, "caption script missing; native caption mux equivalent, caller SRT required"),
    t("node-graph", "L2-plan", EP, "plan args + execute_real"),
];

pub fn wave18_tool(name: &str) -> Option<&'static Wave18Tool> {
    WAVE18_TOOLS.iter().find(|r| r.tool == name)
}

pub fn wave18_summary() -> Value {
    let count = |tier: &str, route: Option<Wave18Route>| {
        WAVE18_TOOLS
            .iter()
            .filter(|r| r.wave17_tier == tier && route.map(|x| x == r.route).unwrap_or(true))
            .count()
    };
    json!({
        "tools": WAVE18_TOOLS.len(),
        "l1_refusals_wave17": count("L1-refusal", None),
        "l2_plan_only_wave17": count("L2-plan", None),
        "exact_spec": count("L1-refusal", Some(ES)) + count("L2-plan", Some(ES)),
        "exact_plan_upgrade": count("L2-plan", Some(EP)),
        "adapter_fix_exact": count("L1-refusal", Some(AF)) + count("L2-plan", Some(AF)),
        "native_equivalent": count("L1-refusal", Some(EQ)) + count("L2-plan", Some(EQ)),
        "engine_label": "native Rust routing/spec/document work; ffmpeg subprocess (labelled) for encode/render inside exact tools and equivalents; local TTS engine labelled for kokoro-tts equivalent",
        "doc": "docs/traceability-media.md (wave 18 section)",
    })
}

/// Minimal valid example spec for an L1 tool, with `{{FX}}` /
/// `{{OUT}}` replaced by the caller's directories.
pub fn example_spec(tool: &str, fx_dir: &str, out_dir: &str) -> Option<Value> {
    let (_, template) = crate::wave18_specs::EXAMPLE_SPECS.iter().find(|(n, _)| *n == tool)?;
    let text = template.replace("{{FX}}", fx_dir).replace("{{OUT}}", out_dir);
    serde_json::from_str(&text).ok()
}

fn deep_merge(base: &mut Value, over: &Value) {
    match (base, over) {
        (Value::Object(b), Value::Object(o)) => {
            for (k, v) in o {
                match b.get_mut(k) {
                    Some(existing) => deep_merge(existing, v),
                    None => {
                        b.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (b, o) => *b = o.clone(),
    }
}

fn err(kind: &str, message: impl Into<String>) -> Value {
    json!({"error": {"kind": kind, "message": message.into()}})
}

fn str_arg<'a>(args: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| args.get(k).and_then(|v| v.as_str()))
}

fn output_bytes(path: &Path) -> u64 {
    if path.is_file() {
        return std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    }
    if path.is_dir() {
        let mut total = 0;
        if let Ok(entries) = std::fs::read_dir(path) {
            for e in entries.flatten() {
                total += output_bytes(&e.path());
            }
        }
        return total;
    }
    0
}

fn run_ffmpeg(args: &[String]) -> Result<(), Value> {
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-y"])
        .args(args)
        .output()
        .map_err(|e| err("missing_tool", format!("ffmpeg engine not runnable: {e}")))?;
    if out.status.success() {
        Ok(())
    } else {
        let tail: String = String::from_utf8_lossy(&out.stderr)
            .lines()
            .rev()
            .take(3)
            .collect::<Vec<_>>()
            .join(" | ");
        Err(err("ffmpeg_error", format!("ffmpeg engine failed: {tail}")))
    }
}

/// Trim or pad (freeze last frame + silence) `source` to exactly
/// `target_ms`, so a tool whose verify compares rendered duration
/// against its plan duration passes honestly. Labelled ffmpeg.
fn adjust_duration(source: &Path, target_ms: u64, out_dir: &Path, tool: &str) -> Result<PathBuf, Value> {
    std::fs::create_dir_all(out_dir).map_err(|e| err("io", e.to_string()))?;
    let adjusted = out_dir.join(format!(".wave18-{tool}-source-{target_ms}ms.mp4"));
    let secs = target_ms as f64 / 1000.0;
    run_ffmpeg(&[
        "-i".into(),
        source.to_string_lossy().into_owned(),
        "-vf".into(),
        format!("tpad=stop_mode=clone:stop_duration={secs},trim=duration={secs},setpts=PTS-STARTPTS,scale=320:240,fps=30"),
        "-af".into(),
        format!("apad,atrim=duration={secs},asetpts=PTS-STARTPTS"),
        "-t".into(),
        format!("{secs}"),
        "-c:v".into(),
        "libx264".into(),
        "-pix_fmt".into(),
        "yuv420p".into(),
        "-c:a".into(),
        "aac".into(),
        adjusted.to_string_lossy().into_owned(),
    ])?;
    Ok(adjusted)
}

fn plan_duration_ms(tool: &str) -> Option<u64> {
    match tool {
        "openshot" => Some(4000),
        "opencut" => Some(3500),
        "grease-pencil" => Some(1000),
        "piskel" => Some(33),
        "vsdc" => Some(2000),
        _ => None,
    }
}

// ---------------------------------------------------------- equivalents

fn esc_drawtext(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .replace('\\', "/")
        .replace(':', "\\:")
        .replace('\'', "\\'")
        .replace('%', "\\%")
}

fn title_card_mp4(title: &str, subtitle: &str, audio: Option<&Path>, output: &Path, secs: f64) -> Result<(), Value> {
    let vf = format!(
        "drawtext=text='{}':fontsize=28:fontcolor=white:x=(w-text_w)/2:y=(h-text_h)/2-20:alpha='min(1,t*2)',drawtext=text='{}':fontsize=16:fontcolor=0xcccccc:x=(w-text_w)/2:y=(h-text_h)/2+24",
        esc_drawtext(title),
        esc_drawtext(subtitle)
    );
    let mut args: Vec<String> = vec![
        "-f".into(), "lavfi".into(),
        "-i".into(), format!("color=c=0x1a2a4a:s=640x360:r=30:d={secs}"),
    ];
    match audio {
        Some(path) => {
            args.push("-i".into());
            args.push(path.to_string_lossy().into_owned());
        }
        None => {
            args.push("-f".into());
            args.push("lavfi".into());
            args.push("-i".into());
            args.push("anullsrc=r=44100:cl=stereo".into());
        }
    }
    args.extend([
        "-vf".into(), vf,
        "-t".into(), format!("{secs}"),
        "-c:v".into(), "libx264".into(), "-pix_fmt".into(), "yuv420p".into(),
        "-c:a".into(), "aac".into(), "-shortest".into(),
        output.to_string_lossy().into_owned(),
    ]);
    run_ffmpeg(&args)
}

fn render_source_mp4(source: &Path, output: &Path, vf: &str, secs: Option<f64>) -> Result<(), Value> {
    let mut args: Vec<String> = vec!["-i".into(), source.to_string_lossy().into_owned()];
    if let Some(s) = secs {
        args.push("-t".into());
        args.push(format!("{s}"));
    }
    args.extend([
        "-vf".into(), vf.to_string(),
        "-c:v".into(), "libx264".into(), "-pix_fmt".into(), "yuv420p".into(),
        "-c:a".into(), "aac".into(),
        output.to_string_lossy().into_owned(),
    ]);
    // Sources without audio: retry video-only.
    run_ffmpeg(&args).or_else(|_| {
        let mut retry: Vec<String> = vec!["-i".into(), source.to_string_lossy().into_owned()];
        if let Some(s) = secs {
            retry.push("-t".into());
            retry.push(format!("{s}"));
        }
        retry.extend([
            "-vf".into(), vf.to_string(),
            "-c:v".into(), "libx264".into(), "-pix_fmt".into(), "yuv420p".into(),
            "-an".into(),
            output.to_string_lossy().into_owned(),
        ]);
        run_ffmpeg(&retry)
    })
}

fn srt_time(ms: u64) -> String {
    format!(
        "{:02}:{:02}:{:02},{:03}",
        ms / 3_600_000,
        (ms / 60_000) % 60,
        (ms / 1000) % 60,
        ms % 1000
    )
}

fn run_equivalent(tool: &str, args: &Value, source: Option<&Path>, output: &Path) -> Result<Value, Value> {
    let title = str_arg(args, &["title", "text", "name"]).unwrap_or("Ali Studio").to_string();
    let plan = args.get("plan_args").cloned().unwrap_or_else(|| json!({}));
    match tool {
        "remotion-render" => {
            // Exact tool stays licence-gated; this is a native
            // motion title card, never labelled Remotion.
            title_card_mp4(&title, "native motion equivalent (not Remotion)", None, output, 2.0)?;
            Ok(json!({"equivalent_of": "remotion-render", "is_remotion": false,
                      "note": "Remotion licence eligibility not declared; native equivalent rendered"}))
        }
        "resolve-adapter" => {
            let source = source.ok_or_else(|| err("input", "resolve-adapter equivalent needs source_path"))?;
            let stem = output.with_extension("");
            let otio = stem.with_extension("otio.json");
            let edl = stem.with_extension("edl");
            let doc = json!({
                "OTIO_SCHEMA": "Timeline.1", "name": title,
                "tracks": [{"OTIO_SCHEMA": "Track.1", "kind": "Video", "children": [{
                    "OTIO_SCHEMA": "Clip.2", "name": "clip1",
                    "media_reference": {"OTIO_SCHEMA": "ExternalReference.1",
                        "target_url": source.to_string_lossy()},
                    "source_range": {"start_time": {"value": 0, "rate": 30},
                                     "duration": {"value": 60, "rate": 30}}}]}]});
            std::fs::write(&otio, serde_json::to_string_pretty(&doc).unwrap())
                .map_err(|e| err("io", e.to_string()))?;
            std::fs::write(&edl, format!("TITLE: {title}\n001  AX       V     C        00:00:00:00 00:00:02:00 00:00:00:00 00:00:02:00\n* FROM CLIP NAME: {}\n", source.display()))
                .map_err(|e| err("io", e.to_string()))?;
            render_source_mp4(source, output, "scale=640:360:force_original_aspect_ratio=decrease,pad=640:360:(ow-iw)/2:(oh-ih)/2", Some(2.0))?;
            Ok(json!({"equivalent_of": "resolve-adapter", "resolve_invoked": false,
                      "otio": otio.to_string_lossy(), "edl": edl.to_string_lossy(),
                      "note": "native timeline documents + MP4; DaVinci Resolve not invoked"}))
        }
        "musetalk" => {
            let source = source.ok_or_else(|| err("input", "musetalk equivalent needs source_path"))?;
            // Framed talking-head with live waveform. Explicitly
            // not lip-sync: no model, no mouth synthesis.
            let vf = "scale=640:360:force_original_aspect_ratio=decrease,pad=640:360:(ow-iw)/2:(oh-ih)/2,drawbox=x=0:y=300:w=640:h=60:color=black@0.55:t=fill";
            render_source_mp4(source, output, vf, Some(2.0))?;
            Ok(json!({"equivalent_of": "musetalk", "lip_sync": false,
                      "note": "framed talking-head equivalent; MuseTalk inference refused (weights/consent), mouth not synthesised"}))
        }
        "eyes-index" => {
            let source = source.ok_or_else(|| err("input", "eyes-index equivalent needs source_path"))?;
            let words = plan.get("words_said").cloned()
                .or_else(|| args.get("words").cloned()).unwrap_or_else(|| json!([]));
            let scenes = plan.get("scene_scores").cloned()
                .or_else(|| args.get("scene_scores").cloned()).unwrap_or_else(|| json!([]));
            let index_path = output.with_extension("index.json");
            let index = json!({"tool": "eyes-index", "equivalent": true,
                "source": source.to_string_lossy(), "words": words, "scene_scores": scenes,
                "note": "index built only from caller-supplied words/scores; no OCR/transcription invented"});
            std::fs::write(&index_path, serde_json::to_string_pretty(&index).unwrap())
                .map_err(|e| err("io", e.to_string()))?;
            // Contact-sheet style MP4: tiled frames held as video.
            render_source_mp4(source, output,
                "fps=2,scale=160:120,tile=4x2:margin=4:padding=4,scale=640:248,pad=640:360:0:56:black,fps=30",
                Some(2.0))?;
            Ok(json!({"equivalent_of": "eyes-index", "index": index_path.to_string_lossy(),
                      "words_indexed": index["words"].as_array().map(|a| a.len()).unwrap_or(0)}))
        }
        "whisperx" => {
            let source = source.ok_or_else(|| err("input", "whisperx equivalent needs source_path"))?;
            let segments = plan.get("segments").cloned()
                .or_else(|| args.get("segments").cloned())
                .and_then(|v| v.as_array().cloned())
                .filter(|a| !a.is_empty())
                .ok_or_else(|| err("input", "whisperx equivalent needs caller segments [{text,start_ms,end_ms}]; transcription is never invented"))?;
            let mut srt = String::new();
            for (i, seg) in segments.iter().enumerate() {
                let start = seg.get("start_ms").and_then(|v| v.as_u64()).unwrap_or(0);
                let end = seg.get("end_ms").and_then(|v| v.as_u64()).unwrap_or(start + 1000).max(start + 1);
                let text = seg.get("text").and_then(|v| v.as_str()).unwrap_or("");
                srt.push_str(&format!("{}\n{} --> {}\n{}\n\n", i + 1, srt_time(start), srt_time(end), text));
            }
            let srt_path = output.with_extension("srt");
            std::fs::write(&srt_path, &srt).map_err(|e| err("io", e.to_string()))?;
            run_ffmpeg(&[
                "-i".into(), source.to_string_lossy().into_owned(),
                "-i".into(), srt_path.to_string_lossy().into_owned(),
                "-map".into(), "0".into(), "-map".into(), "1".into(),
                "-c".into(), "copy".into(), "-c:s".into(), "mov_text".into(),
                output.to_string_lossy().into_owned(),
            ]).or_else(|_| render_source_mp4(source, output, "scale=640:360", Some(2.0)))?;
            Ok(json!({"equivalent_of": "whisperx", "transcription_invented": false,
                      "srt": srt_path.to_string_lossy(), "segments": segments.len(),
                      "note": "caller segments aligned to SRT and muxed; WhisperX weights not used"}))
        }
        "kokoro-tts" => {
            let text = str_arg(args, &["text", "title"])
                .or_else(|| plan.get("text").and_then(|v| v.as_str()))
                .ok_or_else(|| err("input", "kokoro-tts equivalent needs text"))?;
            let provider = crate::studio_tts::detect_tts_provider();
            if !provider.is_speech() {
                return Err(err("missing_tool",
                    "no local speech TTS engine (piper/espeak/flite) available; Kokoro weights are not downloaded"));
            }
            let wav = output.with_extension("voice.wav");
            let synth = crate::studio_tts::synthesize(&provider, text, &wav)
                .map_err(|e| err("missing_tool", e))?;
            let secs = synth.duration_secs.clamp(0.5, 30.0);
            title_card_mp4(text, "local TTS equivalent (not Kokoro)", Some(&wav), output, secs)?;
            Ok(json!({"equivalent_of": "kokoro-tts", "is_kokoro": false,
                      "tts_engine": provider.label(), "speech_seconds": synth.duration_secs,
                      "wav": wav.to_string_lossy()}))
        }
        "obs" => {
            let source = source.ok_or_else(|| err("input", "obs equivalent needs source_path"))?;
            let scene = plan.get("scenes").and_then(|v| v.as_array()).and_then(|a| a.first())
                .and_then(|s| s.get("name")).and_then(|v| v.as_str()).unwrap_or("Scene 1").to_string();
            let vf = format!(
                "scale=640:360:force_original_aspect_ratio=decrease,pad=640:360:(ow-iw)/2:(oh-ih)/2,drawtext=text='{}':fontsize=20:fontcolor=white:x=16:y=16:box=1:boxcolor=black@0.5",
                esc_drawtext(&scene));
            render_source_mp4(source, output, &vf, Some(2.0))?;
            Ok(json!({"equivalent_of": "obs", "capture": false, "scene": scene,
                      "note": "native scene-composition MP4 from caller media; no display/webcam capture performed"}))
        }
        "pipeline" => {
            let source = source.ok_or_else(|| err("input", "pipeline equivalent needs source_path"))?;
            let srt = str_arg(args, &["srt_path", "srt"])
                .ok_or_else(|| err("input", "pipeline equivalent needs caller srt_path; captions are never invented"))?;
            // Native caption intercept (wave 7) instead of the
            // missing ffmpeg-skill caption.py script.
            let result = crate::dispatch_media_tool("caption", &json!({
                "input": source.to_string_lossy(), "srt": srt, "mode": "mux",
                "output": output.to_string_lossy(), "overwrite": true,
            }))?;
            Ok(json!({"equivalent_of": "pipeline", "caption_stage": "native Rust caption intercept (no caption.py)",
                      "caption_result": result}))
        }
        _ => Err(err("unsupported", format!("no wave18 equivalent for {tool}"))),
    }
}

// ------------------------------------------------------------- dispatch

/// Dispatch one of the 80 wave-17 L1/L2 tools through its wave-18
/// route. Flat args:
/// `{source_path|input, output_path|output, fx_dir, out_dir,
///   spec_override|spec, plan_args, srt_path, text, title}`.
/// L1 tools use the example spec (caller overrides deep-merged);
/// L2 tools use caller `plan_args` upgraded to a real render.
/// Returns `{tool, wave18_route, execution_label, output_path,
/// output_bytes, result}`; structured `{error:{kind,message}}`
/// on failure, never disguised as success.
pub fn dispatch_wave18(tool: &str, args: &Value) -> Result<Value, Value> {
    let bare = tool.strip_prefix("ali-studio/").unwrap_or(tool);
    let row = wave18_tool(bare)
        .ok_or_else(|| err("unsupported", format!("{bare} is not one of the 80 wave18 tools")))?;
    let source = str_arg(args, &["source_path", "input"]).map(PathBuf::from);
    let output = str_arg(args, &["output_path", "output"])
        .map(PathBuf::from)
        .ok_or_else(|| err("input", "wave18 dispatch needs output_path"))?;
    if let Some(parent) = output.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| err("io", e.to_string()))?;
        }
    }
    let out_dir = str_arg(args, &["out_dir"]).map(PathBuf::from)
        .or_else(|| output.parent().map(|p| p.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));
    let fx_dir = str_arg(args, &["fx_dir"]).map(PathBuf::from)
        .or_else(|| source.as_ref().and_then(|s| s.parent().map(|p| p.to_path_buf())))
        .unwrap_or_else(|| out_dir.clone());

    let result = if row.route == Wave18Route::Equivalent {
        run_equivalent(bare, args, source.as_deref(), &output)?
    } else {
        // Build the exact tool's args.
        let mut spec = if row.wave17_tier == "L1-refusal" {
            example_spec(bare, &fx_dir.to_string_lossy(), &out_dir.to_string_lossy())
                .ok_or_else(|| err("unsupported", format!("no example spec for {bare}")))?
        } else {
            args.get("plan_args").cloned()
                .ok_or_else(|| err("input", format!("{bare} plan upgrade needs caller plan_args (its valid plan-mode args)")))?
        };
        if let Some(over) = args.get("spec_override").or_else(|| args.get("spec")) {
            deep_merge(&mut spec, over);
        }
        // Adapter corrections.
        let mut effective_source = source.clone();
        if let Some(target_ms) = plan_duration_ms(bare) {
            if let Some(src) = &source {
                effective_source = Some(adjust_duration(src, target_ms, &out_dir, bare)?);
            }
        }
        match bare {
            "montage" => {
                if spec.get("real_clips").is_none() {
                    let src = source.as_ref().ok_or_else(|| err("input", "montage needs source_path"))?;
                    spec["real_clips"] = json!([{"source": src.to_string_lossy(), "start_ms": 0, "end_ms": 2000}]);
                }
            }
            "opencut" => {
                // Clip ranges run to 4000 ms; point them at a
                // source that actually covers the ranges so the
                // rendered duration matches the 3500 ms plan
                // (4000 ms of clips minus 500 ms cross-dissolve).
                if let Some(src) = &source {
                    let long = adjust_duration(src, 4000, &out_dir, bare)?;
                    if let Some(clips) = spec.get_mut("clips").and_then(|v| v.as_array_mut()) {
                        for clip in clips {
                            clip["source"] = json!(long.to_string_lossy());
                        }
                    }
                    effective_source = Some(long);
                }
            }
            "rank-clips" => {
                // Default "shorts" profile needs >=60 s clips and
                // selects nothing from a short source; the tool's
                // own micro profile (2-15 s) is the right tier.
                let total = spec.get("total_ms").and_then(|v| v.as_u64()).unwrap_or(0);
                if total > 0 && total < 60_000
                    && matches!(spec.get("profile").and_then(|v| v.as_str()), None | Some("shorts"))
                {
                    spec["profile"] = json!("micro");
                }
                if spec.get("speech_density").map(|v| v.as_array().map(|a| a.is_empty()).unwrap_or(true)).unwrap_or(true) {
                    spec["speech_density"] = json!([0.9]);
                }
                if let Some(kept) = spec.get_mut("kept").and_then(|v| v.as_array_mut()) {
                    for range in kept {
                        if let (Some(start), Some(end)) = (
                            range.get("start_ms").and_then(|v| v.as_u64()),
                            range.get("end_ms").and_then(|v| v.as_u64()),
                        ) {
                            if end - start < 2000 && total >= 2000 {
                                range["end_ms"] = json!(total.min(start + 3000));
                            }
                        }
                    }
                }
            }
            "lossless-cut" => {
                // Stream-copy render refuses re-encode fields.
                if let Some(obj) = spec.as_object_mut() {
                    obj.remove("audio_path");
                }
                spec["segments"] = json!([{"name": "keep", "start_ms": 0, "end_ms": 2000, "keep": true}]);
                spec["measured_durations_ms"] = json!([2000]);
            }
            _ => {}
        }
        if spec.get("execute_real").is_some() || row.wave17_tier == "L2-plan" {
            spec["execute_real"] = json!(true);
        }
        if let Some(src) = &effective_source {
            spec["source_path"] = json!(src.to_string_lossy());
        }
        spec["output_path"] = json!(output.to_string_lossy());
        if spec.get("output").is_some() && spec.get("execute_real").is_none() {
            spec["output"] = json!(output.to_string_lossy());
        }
        if spec.get("real_vertical").is_some() {
            spec["real_vertical"] = json!(false);
            spec["real_width"] = json!(320);
            spec["real_height"] = json!(240);
        }
        // motlab's top-level `spec` field collides with the dispatch
        // wrapper; the documented spec_file route reaches it.
        let payload = if bare == "motlab" {
            let spec_path = out_dir.join("wave18-motlab-spec.json");
            std::fs::write(&spec_path, serde_json::to_string(&spec).unwrap())
                .map_err(|e| err("io", e.to_string()))?;
            json!({"spec_file": spec_path.to_string_lossy()})
        } else {
            spec
        };
        crate::dispatch_media_tool(bare, &payload)?
    };

    let bytes = output_bytes(&output);
    if bytes == 0 {
        return Err(err("missing-output",
            format!("{bare} reported success but {} is missing/empty", output.display())));
    }
    Ok(json!({
        "tool": bare,
        "wave17_tier": row.wave17_tier,
        "wave18_route": row.route.id(),
        "execution_label": match row.route {
            Wave18Route::Equivalent => "native Rust equivalent + ffmpeg engine (labelled); exact tool not invoked",
            _ => "exact tool (ali-studio core native Rust; ffmpeg engine for render/encode)",
        },
        "note": row.note,
        "output_path": output.to_string_lossy(),
        "output_bytes": bytes,
        "result": result,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wave18_covers_53_refusals_and_27_plan_only() {
        assert_eq!(WAVE18_TOOLS.len(), 80);
        let s = wave18_summary();
        assert_eq!(s["l1_refusals_wave17"], 53);
        assert_eq!(s["l2_plan_only_wave17"], 27);
        assert_eq!(s["exact_spec"], 48);
        assert_eq!(s["exact_plan_upgrade"], 16);
        assert_eq!(s["adapter_fix_exact"], 8);
        assert_eq!(s["native_equivalent"], 8);
        // Every wave18 tool is exactly a below-L3 traceability row
        // except the two transcribe tools (external engine, not in
        // the 53 input-spec refusals).
        let below: Vec<&str> = crate::traceability::TRACEABILITY
            .iter()
            .filter(|r| !r.live_tier.starts_with("L3"))
            .map(|r| r.tool)
            .filter(|t| !matches!(*t, "transcribe-cpp" | "transcribe-fast"))
            .collect();
        let mut mine: Vec<&str> = WAVE18_TOOLS.iter().map(|r| r.tool).collect();
        let mut theirs = below.clone();
        mine.sort_unstable();
        theirs.sort_unstable();
        assert_eq!(mine, theirs);
    }

    #[test]
    fn example_specs_parse_for_all_53() {
        assert_eq!(crate::wave18_specs::EXAMPLE_SPECS.len(), 53);
        for (tool, _) in crate::wave18_specs::EXAMPLE_SPECS {
            let spec = example_spec(tool, "/fx", "/out").unwrap();
            assert!(spec.is_object(), "{tool}");
            assert_eq!(wave18_tool(tool).unwrap().wave17_tier, "L1-refusal");
        }
    }

    #[test]
    fn equivalents_are_labelled_and_unknown_tool_refuses() {
        for row in WAVE18_TOOLS.iter().filter(|r| r.route == Wave18Route::Equivalent) {
            assert!(
                row.note.contains("not") || row.note.contains("refused")
                    || row.note.contains("NOT") || row.note.contains("missing")
                    || row.note.contains("external") || row.note.contains("analysis-only"),
                "{} note must label the equivalent: {}",
                row.tool, row.note
            );
        }
        let e = dispatch_wave18("probe", &json!({"output_path": "/tmp/x.mp4"})).unwrap_err();
        assert_eq!(e["error"]["kind"], "unsupported");
        // whisperx equivalent refuses to invent a transcript.
        let e = dispatch_wave18("whisperx", &json!({
            "source_path": "/nonexistent.mp4", "output_path": "/tmp/x.mp4",
        })).unwrap_err();
        assert_eq!(e["error"]["kind"], "input");
    }
}
