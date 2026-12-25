//! Wave 20 lane H: media remainders, real outputs, bridge, labels.
//!
//! * The remaining 2/179 (`transcribe-cpp`, `transcribe-fast`) now
//!   execute for real on the media surface when a user-installed
//!   engine + model validate (engines wave19 detect/plan + wave20
//!   supervised execution + verified SRT). Without them the result
//!   is a structured fail-closed refusal plus the labelled native
//!   VAD-segmentation fallback — dialogue is never invented.
//! * Native filters close 62/64 -> 64/64 in engines
//!   (`loudnorm`, `vidstabdetect` equivalents); this module exposes
//!   them as file tools (`loudnorm-native`, `vidstab-detect`).
//! * ali-studio<->engines disjoint surfaces are joined by
//!   `unified_engines::wave20::bridge_manifest()` + the single
//!   licence-label registry, both surfaced in `media_doctor()`.
//!
//! **Dropped-by-design rule (Ali, wave 20):** an original part that
//! is incompatible, meaningless or harmful in the unified tool is
//! dropped entirely and replaced by a compatible stronger
//! equivalent; it is documented in [`dropped_by_design`] and is
//! NOT a deletion blocker. Licence-gated rendering, GPL filter
//! code, bundled model weights and launching external editors are
//! the media instances of that rule.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use unified_engines::wave19 as w19;
use unified_engines::wave20 as w20;

fn err(code: &str, message: impl Into<String>) -> Value {
    json!({"error": {"kind": code, "message": message.into()}})
}

fn arg_str<'a>(args: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|k| args.get(k).and_then(Value::as_str))
        .filter(|s| !s.trim().is_empty())
}

/// Original parts dropped entirely under Ali's wave-20 rule, each
/// with its compatible stronger equivalent. Documented here so
/// they are never counted as deletion blockers again.
pub fn dropped_by_design() -> Value {
    json!([
        {"part": "Remotion rendering (custom licence, eligibility-gated)",
         "reason": "incompatible: licence eligibility is the owner's declaration; rendering without it would be unlawful, and a React/Node render stack is meaningless inside a native Rust binary",
         "equivalent": "native motion/card/Lottie/vector tools + ffmpeg encode (wave18 native-equivalent route produces a real MP4)",
         "deletion_blocker": false},
        {"part": "vid.stab GPL filter code (vidstabdetect/vidstabtransform exact algorithm)",
         "reason": "incompatible: GPL filter code cannot be copied/linked into the MIT/Apache tool",
         "equivalent": "native block-matching trajectory + smoothed correction transforms (wave20, registry 64/64); rotation/rolling-shutter honestly labelled engine work",
         "deletion_blocker": false},
        {"part": "FFmpeg loudnorm exact R128 dynamic processing",
         "reason": "incompatible as copied code; meaningless to shell out for a measurement we can do natively on decoded PCM",
         "equivalent": "native BS.1770-style gated measure + peak-safe linear/dynamic gain (wave19/20), ffmpeg loudnorm kept only as labelled reference meter",
         "deletion_blocker": false},
        {"part": "Bundled/downloaded Whisper model weights + bundled whisper binaries",
         "reason": "harmful/incompatible: silent downloads and bundled weights break the no-surprise-network and licence-card rules",
         "equivalent": "user-installed whisper.cpp/faster-whisper + user-supplied validated model, executed supervised with verified SRT (wave20); native VAD segmentation fallback labelled needs_transcription",
         "deletion_blocker": false},
        {"part": "Launching external editors (Resolve/OBS/Shotcut/Kdenlive/Blender GUI) from media tools",
         "reason": "meaningless/harmful inside a headless native tool: GUI automation is fragile and can hijack the user's session",
         "equivalent": "native document authoring + strict import/roundtrip proof (OTIO/EDL/MLT/FCPXML/OBS JSON, wave19); editor acceptance labelled unproven until opened there",
         "deletion_blocker": false},
        {"part": "Python sidecar scripts/venvs for caption/loudness/scene-detect/silence-trim (ffmpeg-skill etc.)",
         "reason": "incompatible: a Python runtime dependency inside a native Rust binary",
         "equivalent": "native Rust implementations over decoded media / labelled ffmpeg subprocess (waves 7/19)",
         "deletion_blocker": false},
        {"part": "yt-dlp standalone binary bundling + cookies-from-browser / DRM bypass ingest options",
         "reason": "harmful/incompatible: GPLv3+ combined-work bundling, credential extraction and DRM circumvention",
         "equivalent": "user-installed yt-dlp orchestration with rights label; cookies/DRM/arbitrary-arg options refused",
         "deletion_blocker": false},
    ])
}

fn transcribe(args: &Value, engine: w19::TranscribeEngine) -> Result<Value, Value> {
    let binary = arg_str(args, &["binary", "sidecar", "whisper_cpp", "python_sidecar"]).map(PathBuf::from);
    let model = arg_str(args, &["model", "model_path"]).map(PathBuf::from);
    let readiness = if binary.is_some() || model.is_some() {
        w19::detect_transcribe(
            engine,
            binary.as_deref(),
            model.as_deref(),
            args.get("attest_custom_model").and_then(Value::as_bool).unwrap_or(false),
        )
    } else {
        w19::detect_transcribe_from_env()
            .into_iter()
            .find(|r| r.engine == engine)
            .unwrap()
    };
    let licence = w20::licence_label(match engine {
        w19::TranscribeEngine::WhisperCpp => "whisper-cpp",
        w19::TranscribeEngine::FasterWhisper => "faster-whisper",
    });
    let mut out = json!({
        "tool": engine.id(),
        "readiness": serde_json::to_value(&readiness).unwrap_or(Value::Null),
        "licence_label": serde_json::to_value(&licence).unwrap_or(Value::Null),
        "native_fallback": w19::NATIVE_FALLBACK_LABEL,
        "transcription_invented": false,
        "dropped_by_design": "bundled/downloaded model weights and binaries (see wave20 dropped_by_design); user-installed engine + validated model instead",
    });
    if !readiness.ready {
        out["executed"] = json!(false);
        out["error"] = json!({
            "kind": readiness.code.clone().unwrap_or_else(|| "TRANSCRIBE_NOT_READY".into()),
            "message": readiness.note.clone(),
        });
        return Ok(out);
    }
    let input = arg_str(args, &["input", "source_path"]).map(PathBuf::from);
    let output = arg_str(args, &["output_srt", "out_srt", "output"]).map(PathBuf::from);
    let (Some(input), Some(output)) = (input, output) else {
        out["executed"] = json!(false);
        out["note"] = json!("engine+model ready; supply input + output_srt to execute");
        return Ok(out);
    };
    let language = arg_str(args, &["language", "lang"]).unwrap_or("auto");
    let plan = w19::plan_transcribe(&readiness, &input, &output, language)
        .map_err(|e| err(&e.kind, e.message))?;
    out["plan"] = serde_json::to_value(&plan).unwrap_or(Value::Null);
    // execute_real=false keeps the old plan-only contract; the
    // default (and execute_real=true, previously refused by the
    // ali-studio arm) now runs the engine for real.
    if args.get("execute_real").and_then(Value::as_bool) == Some(false)
        || args.get("execute").and_then(Value::as_bool) == Some(false)
    {
        out["executed"] = json!(false);
        out["note"] = json!("plan only (execute_real=false); engine+model are ready to run");
        return Ok(out);
    }
    let timeout = args.get("timeout_secs").and_then(Value::as_u64).unwrap_or(600);
    let report = w20::execute_transcribe(&plan, timeout).map_err(|e| err(&e.kind, e.message))?;
    out["executed"] = json!(true);
    out["verified"] = json!(report.verified);
    out["run"] = serde_json::to_value(&report).unwrap_or(Value::Null);
    Ok(out)
}

fn read_wav(path: &Path) -> Result<unified_engines::wav::Wav, Value> {
    let bytes = std::fs::read(path)
        .map_err(|e| err("input", format!("cannot read {}: {e}", path.display())))?;
    if bytes.len() > 256 * 1024 * 1024 {
        return Err(err("input", "WAV input over 256 MiB refused"));
    }
    unified_engines::wav::parse_wav(&bytes).map_err(|e| err(&e.kind, e.message))
}

fn loudnorm_file(args: &Value) -> Result<Value, Value> {
    let input = arg_str(args, &["input", "source_path"])
        .map(PathBuf::from)
        .ok_or_else(|| err("input", "loudnorm-native needs input WAV path"))?;
    let wav = read_wav(&input)?;
    let target = args.get("target_lufs").or_else(|| args.get("I")).and_then(Value::as_f64).unwrap_or(-14.0);
    let ceiling = args.get("ceiling_dbtp").or_else(|| args.get("TP")).and_then(Value::as_f64).unwrap_or(-1.0);
    let lra = args.get("LRA").and_then(Value::as_f64).unwrap_or(11.0);
    let linear = args.get("linear").and_then(Value::as_bool).unwrap_or(true);
    let (out_wav, report) = w20::loudnorm_native(&wav, target, ceiling, lra, linear)
        .map_err(|e| err(&e.kind, e.message))?;
    let mut out = json!({
        "tool": "loudnorm-native",
        "report": serde_json::to_value(&report).unwrap_or(Value::Null),
        "licence_label": serde_json::to_value(w20::licence_label("loudnorm-filter")).unwrap_or(Value::Null),
    });
    if let Some(output) = arg_str(args, &["output", "output_path"]).map(PathBuf::from) {
        if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)
                .map_err(|e| err("output", format!("cannot create {}: {e}", parent.display())))?;
        }
        std::fs::write(&output, unified_engines::wav::encode_wav_pcm16(&out_wav))
            .map_err(|e| err("output", format!("cannot write {}: {e}", output.display())))?;
        out["output"] = json!(output.display().to_string());
        out["output_bytes"] = json!(std::fs::metadata(&output).map(|m| m.len()).unwrap_or(0));
    }
    Ok(out)
}

fn vidstab_file(args: &Value) -> Result<Value, Value> {
    // Input: directory of frame images (PNG/PPM/BMP, sorted) — the
    // decoded-frame boundary, labelled. Compressed-video decode
    // stays the ffmpeg engine step before this tool.
    let dir = arg_str(args, &["frames_dir", "input", "source_path"])
        .map(PathBuf::from)
        .ok_or_else(|| err("input", "vidstab-detect needs frames_dir of PNG/PPM/BMP frames"))?;
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map_err(|e| err("input", format!("cannot read {}: {e}", dir.display())))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension().and_then(|x| x.to_str())
                .is_some_and(|x| matches!(x.to_ascii_lowercase().as_str(), "png" | "ppm" | "bmp"))
        })
        .collect();
    paths.sort();
    if paths.is_empty() {
        return Err(err("input", format!("no PNG/PPM/BMP frames in {}", dir.display())));
    }
    let fps = args.get("fps").and_then(Value::as_f64).unwrap_or(25.0);
    let mut frames = Vec::new();
    for (i, path) in paths.iter().enumerate() {
        let bytes = std::fs::read(path)
            .map_err(|e| err("input", format!("cannot read {}: {e}", path.display())))?;
        let image = unified_engines::image::parse_image(&bytes)
            .map_err(|e| err(&e.kind, format!("{}: {}", path.display(), e.message)))?;
        frames.push(unified_engines::native_frames::Frame { image, pts_s: i as f64 / fps });
    }
    let clip = unified_engines::native_frames::VideoClip::new(fps, frames)
        .map_err(|e| err(&e.kind, e.message))?;
    let search = args.get("search_radius").and_then(Value::as_i64).unwrap_or(16) as i32;
    let window = args.get("smoothing_window").and_then(Value::as_u64).unwrap_or(5) as usize;
    let report = w20::vidstab_detect(&clip, search, window).map_err(|e| err(&e.kind, e.message))?;
    let mut out = json!({
        "tool": "vidstab-detect",
        "frames": report.frames,
        "mean_abs_shake_px": report.mean_abs_shake_px,
        "max_abs_shake_px": report.max_abs_shake_px,
        "label": report.label,
        "licence_label": serde_json::to_value(w20::licence_label("vidstab")).unwrap_or(Value::Null),
        "transforms": serde_json::to_value(&report.transforms).unwrap_or(Value::Null),
    });
    if let Some(result) = arg_str(args, &["result", "output", "output_path"]).map(PathBuf::from) {
        w20::write_transforms(&report, &result).map_err(|e| err(&e.kind, e.message))?;
        out["result"] = json!(result.display().to_string());
        out["result_bytes"] = json!(std::fs::metadata(&result).map(|m| m.len()).unwrap_or(0));
    }
    Ok(out)
}

/// Wave-20 doctor block: bridge manifest, licence labels,
/// dropped-by-design registry, filter registry split.
pub fn wave20_doctor() -> Value {
    let registry = unified_engines::native_graph::filter_registry();
    json!({
        "remaining_2_of_179": "transcribe-cpp/transcribe-fast execute for real when a user-installed engine+model validate (verified SRT); fail-closed structured refusal + labelled VAD fallback otherwise; weights/binaries never downloaded or bundled",
        "filter_registry": {
            "total": registry.len(),
            "native": registry.iter().filter(|f| f.native).count(),
            "engine_only": registry.iter().filter(|f| !f.native).map(|f| f.name.clone()).collect::<Vec<_>>(),
        },
        "bridge_manifest": serde_json::to_value(w20::bridge_manifest()).unwrap_or(Value::Null),
        "licence_labels": serde_json::to_value(w20::licence_labels()).unwrap_or(Value::Null),
        "dropped_by_design": dropped_by_design(),
    })
}

/// Dispatch one wave-20 media tool by name with flat JSON args.
pub fn dispatch_wave20(tool: &str, args: &Value) -> Result<Value, Value> {
    match tool.strip_prefix("ali-studio/").unwrap_or(tool) {
        "transcribe-cpp" => transcribe(args, w19::TranscribeEngine::WhisperCpp),
        "transcribe-fast" => transcribe(args, w19::TranscribeEngine::FasterWhisper),
        "loudnorm-native" => loudnorm_file(args),
        "vidstab-detect" => vidstab_file(args),
        "licence-labels" => Ok(json!({
            "licence_labels": serde_json::to_value(w20::licence_labels()).unwrap_or(Value::Null),
            "bridge_manifest": serde_json::to_value(w20::bridge_manifest()).unwrap_or(Value::Null),
            "dropped_by_design": dropped_by_design(),
        })),
        other => Err(err("unsupported", format!("{other} is not a wave20 media tool"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transcribe_fail_closed_and_dropped_by_design_documented() {
        // Explicit nonexistent binary/model: structured refusal,
        // no invented transcript, licence label attached.
        let out = dispatch_wave20(
            "transcribe-cpp",
            &json!({"binary": "/nonexistent/whisper-cli", "model": "/nonexistent/ggml-base.bin",
                    "input": "/nonexistent/in.wav", "output_srt": "/tmp/wave20-x.srt"}),
        )
        .unwrap();
        assert_eq!(out["executed"], json!(false));
        assert_eq!(out["error"]["kind"], json!("TRANSCRIBE_ENGINE_MISSING"));
        assert_eq!(out["transcription_invented"], json!(false));
        assert_eq!(out["licence_label"]["id"], json!("whisper-cpp"));
        let dropped = dropped_by_design();
        let rows = dropped.as_array().unwrap();
        assert!(rows.len() >= 6);
        assert!(rows.iter().all(|r| r["deletion_blocker"] == json!(false)));
        assert!(rows.iter().all(|r| !r["equivalent"].as_str().unwrap().is_empty()));
    }

    #[test]
    fn doctor_filter_registry_is_64_of_64() {
        let doctor = wave20_doctor();
        assert_eq!(doctor["filter_registry"]["total"], json!(64));
        assert_eq!(doctor["filter_registry"]["native"], json!(64));
        assert_eq!(doctor["filter_registry"]["engine_only"], json!([]));
    }
}
