//! Wave 19 deletion-gap surface for the media section.
//!
//! JSON dispatch over the native engines wave-19 core
//! (`unified_engines::wave19`): transcribe engine detection /
//! model management (fail-closed, native VAD fallback labelled),
//! native caption grouping/QC, native loudness measure/normalize
//! over WAV, typed native pipeline, editor interop
//! export/import/roundtrip proof, and Blender/Remotion/Resolve/
//! OBS honest adapter probes/plans.
//!
//! Honesty rules: transcribe execution stays with the
//! user-installed external engine (this surface detects, validates
//! the model, and plans — it never downloads a model and never
//! invents dialogue); Remotion stays licence-gated plan-only;
//! Resolve/OBS/Blender documents are authored natively and no
//! editor is launched; loudness figures are labelled native
//! estimates with ffmpeg loudnorm as the reference meter.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use unified_engines::subtitles::{to_srt, to_vtt, Cue};
use unified_engines::timeline::Clip;
use unified_engines::wave19 as w19;

fn err(code: &str, message: impl Into<String>) -> Value {
    json!({"error": {"kind": code, "message": message.into()}})
}

fn arg_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str).filter(|s| !s.trim().is_empty())
}

fn arg_path(args: &Value, key: &str) -> Option<PathBuf> {
    arg_str(args, key).map(PathBuf::from)
}

fn parse_clips(args: &Value) -> Result<Vec<Clip>, Value> {
    let arr = args
        .get("clips")
        .and_then(Value::as_array)
        .ok_or_else(|| err("input", "clips array required [{name,source,start_s,end_s}]"))?;
    if arr.is_empty() || arr.len() > 512 {
        return Err(err("input", "clips must contain 1..=512 entries"));
    }
    arr.iter()
        .map(|c| {
            let name = c.get("name").and_then(Value::as_str).unwrap_or("");
            let source = c.get("source").and_then(Value::as_str).unwrap_or("");
            let start = c.get("start_s").and_then(Value::as_f64).unwrap_or(-1.0);
            let end = c.get("end_s").and_then(Value::as_f64).unwrap_or(-1.0);
            Clip::new(name, source, start, end).map_err(|e| err(&e.kind, e.message))
        })
        .collect()
}

fn parse_words(args: &Value) -> Result<Vec<w19::WordTiming>, Value> {
    let arr = args
        .get("words")
        .and_then(Value::as_array)
        .ok_or_else(|| err("input", "words array required [{start_ms,end_ms,text}]"))?;
    if arr.len() > 100_000 {
        return Err(err("input", "words bounded at 100000"));
    }
    Ok(arr
        .iter()
        .map(|w| w19::WordTiming {
            start_ms: w.get("start_ms").and_then(Value::as_u64).unwrap_or(0),
            end_ms: w.get("end_ms").and_then(Value::as_u64).unwrap_or(0),
            text: w.get("text").and_then(Value::as_str).unwrap_or("").to_string(),
        })
        .collect())
}

fn parse_rules(args: &Value) -> w19::CaptionRules {
    let mut rules = w19::CaptionRules::default();
    if let Some(r) = args.get("rules") {
        if let Some(v) = r.get("max_chars_per_line").and_then(Value::as_u64) {
            rules.max_chars_per_line = v as usize;
        }
        if let Some(v) = r.get("max_lines").and_then(Value::as_u64) {
            rules.max_lines = v as usize;
        }
        if let Some(v) = r.get("max_cps").and_then(Value::as_f64) {
            rules.max_cps = v;
        }
        if let Some(v) = r.get("min_cue_ms").and_then(Value::as_u64) {
            rules.min_cue_ms = v;
        }
        if let Some(v) = r.get("max_cue_ms").and_then(Value::as_u64) {
            rules.max_cue_ms = v;
        }
        if let Some(v) = r.get("gap_break_ms").and_then(Value::as_u64) {
            rules.gap_break_ms = v;
        }
    }
    rules
}

fn read_wav(path: &Path) -> Result<unified_engines::wav::Wav, Value> {
    let bytes = std::fs::read(path)
        .map_err(|e| err("input", format!("cannot read {}: {e}", path.display())))?;
    if bytes.len() > 256 * 1024 * 1024 {
        return Err(err("input", "WAV input over 256 MiB refused"));
    }
    unified_engines::wav::parse_wav(&bytes).map_err(|e| err(&e.kind, e.message))
}

fn write_wav(path: &Path, wav: &unified_engines::wav::Wav) -> Result<(), Value> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| err("output", format!("cannot create {}: {e}", parent.display())))?;
    }
    std::fs::write(path, unified_engines::wav::encode_wav_pcm16(wav))
        .map_err(|e| err("output", format!("cannot write {}: {e}", path.display())))
}

fn transcribe(args: &Value, engine: w19::TranscribeEngine) -> Result<Value, Value> {
    // Explicit paths win; otherwise environment/PATH detection.
    let binary = arg_path(args, "binary").or_else(|| arg_path(args, "sidecar"));
    let model = arg_path(args, "model");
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
    let mut out = json!({
        "tool": engine.id(),
        "readiness": serde_json::to_value(&readiness).unwrap_or(Value::Null),
        "native_fallback": w19::NATIVE_FALLBACK_LABEL,
        "transcription_invented": false,
    });
    // Optional native VAD fallback over a WAV input: segmentation
    // only, labelled needs_transcription, empty text.
    if let Some(wav_path) = arg_path(args, "vad_wav") {
        let wav = read_wav(&wav_path)?;
        let segments = w19::vad_segments(
            &wav,
            args.get("vad_threshold_db").and_then(Value::as_f64).unwrap_or(-40.0),
            args.get("vad_min_speech_ms").and_then(Value::as_u64).unwrap_or(200),
            args.get("vad_min_gap_ms").and_then(Value::as_u64).unwrap_or(300),
            args.get("vad_pad_ms").and_then(Value::as_u64).unwrap_or(100),
        );
        out["vad_segments"] = serde_json::to_value(&segments).unwrap_or(Value::Null);
    }
    if !readiness.ready {
        // Fail-closed: structured refusal, no plan, no transcript.
        out["error"] = json!({
            "kind": readiness.code.clone().unwrap_or_else(|| "TRANSCRIBE_NOT_READY".into()),
            "message": readiness.note.clone(),
        });
        return Ok(out);
    }
    if let (Some(input), Some(output)) = (arg_path(args, "input"), arg_path(args, "output_srt")) {
        let language = arg_str(args, "language").unwrap_or("auto");
        let plan = w19::plan_transcribe(&readiness, &input, &output, language)
            .map_err(|e| err(&e.kind, e.message))?;
        out["plan"] = serde_json::to_value(&plan).unwrap_or(Value::Null);
        out["executed"] = json!(false);
        out["note"] = json!(
            "plan only on this surface; executing it is the user-installed external engine's work"
        );
    }
    Ok(out)
}

/// Wave-19 doctor block: adapter probes + transcribe readiness +
/// labels, for `media_doctor()`.
pub fn wave19_doctor() -> Value {
    json!({
        "transcribe": serde_json::to_value(w19::detect_transcribe_from_env()).unwrap_or(Value::Null),
        "adapters": serde_json::to_value(w19::probe_all_adapters()).unwrap_or(Value::Null),
        "native_caption": "word-timing grouping + QC in Rust (sidecar SRT/VTT; burn-in stays ffmpeg libass)",
        "native_loudness": w19::LOUDNESS_LABEL,
        "native_pipeline": "typed WAV/caption pipeline executed in Rust; engine steps planned-only and labelled",
        "interop": w19::INTEROP_LABEL,
        "native_fallback": w19::NATIVE_FALLBACK_LABEL,
    })
}

/// Dispatch one wave-19 media tool by name with flat JSON args.
pub fn dispatch_wave19(tool: &str, args: &Value) -> Result<Value, Value> {
    match tool {
        "transcribe-cpp" => transcribe(args, w19::TranscribeEngine::WhisperCpp),
        "transcribe-fast" => transcribe(args, w19::TranscribeEngine::FasterWhisper),
        "transcribe-status" => Ok(wave19_doctor()),
        "caption-native" => {
            let words = parse_words(args)?;
            let rules = parse_rules(args);
            let cues = w19::group_words_into_cues(&words, rules)
                .map_err(|e| err(&e.kind, e.message))?;
            let findings = w19::caption_qc(&cues, rules);
            Ok(json!({
                "cues": serde_json::to_value(&cues).unwrap_or(Value::Null),
                "srt": to_srt(&cues),
                "vtt": to_vtt(&cues),
                "qc_findings": serde_json::to_value(&findings).unwrap_or(Value::Null),
                "label": "native Rust caption grouping/QC; text verbatim, burn-in stays ffmpeg libass",
            }))
        }
        "loudness-native" => {
            let input = arg_path(args, "input")
                .ok_or_else(|| err("input", "loudness-native needs input WAV path"))?;
            let wav = read_wav(&input)?;
            if let Some(output) = arg_path(args, "output") {
                let target = args.get("target_lufs").and_then(Value::as_f64).unwrap_or(-14.0);
                let ceiling = args.get("ceiling_dbtp").and_then(Value::as_f64).unwrap_or(-1.0);
                let (out, report) = w19::normalize_loudness(&wav, target, ceiling)
                    .map_err(|e| err(&e.kind, e.message))?;
                write_wav(&output, &out)?;
                Ok(json!({
                    "output": output.display().to_string(),
                    "report": serde_json::to_value(&report).unwrap_or(Value::Null),
                }))
            } else {
                let measure = w19::measure_loudness(&wav).map_err(|e| err(&e.kind, e.message))?;
                Ok(json!({"measure": serde_json::to_value(&measure).unwrap_or(Value::Null)}))
            }
        }
        "pipeline-native" => {
            let input = arg_path(args, "input")
                .ok_or_else(|| err("input", "pipeline-native needs input WAV path"))?;
            let wav = read_wav(&input)?;
            let words = if args.get("words").is_some() { parse_words(args)? } else { Vec::new() };
            let cues: Vec<Cue> = args
                .get("cues")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .map(|c| Cue {
                            start_ms: c.get("start_ms").and_then(Value::as_u64).unwrap_or(0),
                            end_ms: c.get("end_ms").and_then(Value::as_u64).unwrap_or(0),
                            text: c.get("text").and_then(Value::as_str).unwrap_or("").to_string(),
                        })
                        .collect()
                })
                .unwrap_or_default();
            let steps: Vec<w19::PipelineStep> = serde_json::from_value(
                args.get("steps").cloned().unwrap_or(Value::Null),
            )
            .map_err(|e| err("input", format!("steps must be typed pipeline steps: {e}")))?;
            let (audio, out_cues, report) = w19::run_native_pipeline(&wav, &words, &cues, &steps)
                .map_err(|e| err(&e.kind, e.message))?;
            let mut out = json!({
                "report": serde_json::to_value(&report).unwrap_or(Value::Null),
                "cues": serde_json::to_value(&out_cues).unwrap_or(Value::Null),
                "srt": to_srt(&out_cues),
            });
            if let Some(output) = arg_path(args, "output") {
                write_wav(&output, &audio)?;
                out["output"] = json!(output.display().to_string());
            }
            Ok(out)
        }
        "interop-export" => {
            let clips = parse_clips(args)?;
            let title = arg_str(args, "title").unwrap_or("Timeline");
            let fps = args.get("fps").and_then(Value::as_f64).unwrap_or(25.0);
            let format = arg_str(args, "format").unwrap_or("otio");
            let document = match format {
                "otio" => json!(unified_engines::timeline::otio_json(title, &clips, fps)),
                "edl" | "edl-cmx3600" => json!(
                    unified_engines::timeline::edl_cmx3600(title, &clips, fps)
                        .map_err(|e| err(&e.kind, e.message))?
                ),
                "mlt" | "mlt-xml" => json!(unified_engines::timeline::mlt_xml(title, &clips, fps)),
                "fcpxml" => json!(unified_engines::timeline::fcpxml(
                    title,
                    &clips,
                    fps,
                    args.get("width").and_then(Value::as_u64).unwrap_or(1920) as u32,
                    args.get("height").and_then(Value::as_u64).unwrap_or(1080) as u32,
                )),
                "obs" | "obs-scene-json" => {
                    json!(unified_engines::timeline::obs_scene_json(title, &clips))
                }
                other => return Err(err("input", format!("unknown interop format: {other}"))),
            };
            Ok(json!({"format": format, "document": document, "label": w19::INTEROP_LABEL}))
        }
        "interop-import" => {
            let format = arg_str(args, "format").unwrap_or("otio");
            let fps = args.get("fps").and_then(Value::as_f64).unwrap_or(25.0);
            let document = args
                .get("document")
                .cloned()
                .ok_or_else(|| err("input", "interop-import needs document"))?;
            let text_doc = |what: &str| -> Result<String, Value> {
                document
                    .as_str()
                    .map(str::to_string)
                    .ok_or_else(|| err("input", format!("{what} document must be text")))
            };
            let imported = match format {
                "otio" => w19::parse_otio_json(&document).map_err(|e| err(&e.kind, e.message)),
                "obs" | "obs-scene-json" => {
                    w19::parse_obs_scene_json(&document).map_err(|e| err(&e.kind, e.message))
                }
                "edl" | "edl-cmx3600" => text_doc("EDL")
                    .and_then(|t| w19::parse_edl_cmx3600(&t, fps).map_err(|e| err(&e.kind, e.message))),
                "mlt" | "mlt-xml" => text_doc("MLT")
                    .and_then(|t| w19::parse_mlt_xml(&t, fps).map_err(|e| err(&e.kind, e.message))),
                "fcpxml" => text_doc("FCPXML")
                    .and_then(|t| w19::parse_fcpxml(&t).map_err(|e| err(&e.kind, e.message))),
                other => Err(err("input", format!("unknown interop format: {other}"))),
            }?;
            Ok(json!({"imported": serde_json::to_value(&imported).unwrap_or(Value::Null)}))
        }
        "interop-roundtrip" => {
            let clips = parse_clips(args)?;
            let title = arg_str(args, "title").unwrap_or("Timeline");
            let fps = args.get("fps").and_then(Value::as_f64).unwrap_or(25.0);
            let rows = w19::interop_roundtrip_proof(title, &clips, fps);
            let all_ok = rows.iter().all(|r| r.ok);
            Ok(json!({
                "all_ok": all_ok,
                "rows": serde_json::to_value(&rows).unwrap_or(Value::Null),
                "label": w19::INTEROP_LABEL,
            }))
        }
        "adapter-probe" => Ok(json!({
            "adapters": serde_json::to_value(w19::probe_all_adapters()).unwrap_or(Value::Null),
        })),
        "adapter-plan" => {
            let kind = match arg_str(args, "adapter").unwrap_or("") {
                "blender" => w19::AdapterKind::Blender,
                "remotion" => w19::AdapterKind::Remotion,
                "resolve" | "davinci-resolve" => w19::AdapterKind::Resolve,
                "obs" => w19::AdapterKind::Obs,
                other => return Err(err("input", format!("unknown adapter: {other}"))),
            };
            let clips = parse_clips(args)?;
            let plan = w19::adapter_plan(
                kind,
                arg_str(args, "title").unwrap_or("Timeline"),
                &clips,
                args.get("fps").and_then(Value::as_f64).unwrap_or(25.0),
                args.get("remotion_licence_eligible")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            )
            .map_err(|e| err(&e.kind, e.message))?;
            Ok(json!({"plan": serde_json::to_value(&plan).unwrap_or(Value::Null)}))
        }
        other => Err(err("input", format!("unknown wave19 media tool: {other}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .join(format!("unified-media-wave19-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn wave19_transcribe_fail_closed_and_caption_loudness_pipeline() {
        // No engine/model supplied explicitly and absent paths refuse.
        let out = dispatch_wave19(
            "transcribe-cpp",
            &json!({"binary": "/nonexistent/whisper-cli", "model": "/nonexistent/ggml-base.bin"}),
        )
        .unwrap();
        assert_eq!(out["error"]["kind"], "TRANSCRIBE_ENGINE_MISSING");
        assert_eq!(out["transcription_invented"], false);
        assert!(out["native_fallback"].as_str().unwrap().contains("never invented"));

        let out = dispatch_wave19(
            "caption-native",
            &json!({"words": [
                {"start_ms": 0, "end_ms": 400, "text": "hello"},
                {"start_ms": 450, "end_ms": 900, "text": "world"}
            ]}),
        )
        .unwrap();
        assert!(out["srt"].as_str().unwrap().contains("hello world"));

        // Loudness + pipeline over a generated WAV fixture.
        let dir = temp_dir("loud");
        let rate = 48_000u32;
        let mut samples = Vec::new();
        for i in 0..rate {
            let v = 0.05
                * (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / rate as f64).sin() as f32;
            samples.push(v);
            samples.push(v);
        }
        let wav = unified_engines::wav::Wav { sample_rate: rate, channels: 2, samples };
        let input = dir.join("in.wav");
        std::fs::write(&input, unified_engines::wav::encode_wav_pcm16(&wav)).unwrap();
        let output = dir.join("out.wav");
        let out = dispatch_wave19(
            "loudness-native",
            &json!({"input": input.display().to_string(),
                    "output": output.display().to_string(),
                    "target_lufs": -14.0, "ceiling_dbtp": -1.0}),
        )
        .unwrap();
        assert_eq!(out["report"]["reaches_target"], true, "{out}");
        assert!(output.exists());

        let pipe_out = dir.join("pipe.wav");
        let out = dispatch_wave19(
            "pipeline-native",
            &json!({"input": input.display().to_string(),
                    "output": pipe_out.display().to_string(),
                    "words": [{"start_ms": 0, "end_ms": 500, "text": "hi"}],
                    "steps": [
                        {"step": "loudness-normalize", "target_lufs": -14.0, "ceiling_dbtp": -1.0},
                        {"step": "caption-group", "rules": {
                            "max_chars_per_line": 42, "max_lines": 2, "max_cps": 20.0,
                            "min_cue_ms": 800, "max_cue_ms": 7000, "gap_break_ms": 600}},
                        {"step": "caption-burn-in", "style": "clean"}
                    ]}),
        )
        .unwrap();
        assert_eq!(out["report"]["steps"][2]["executed"], false);
        assert!(pipe_out.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wave19_interop_and_adapter_surface() {
        let clips = json!([
            {"name": "Intro", "source": "intro.mp4", "start_s": 0.0, "end_s": 4.0},
            {"name": "Main", "source": "main.mp4", "start_s": 10.0, "end_s": 25.0}
        ]);
        let out = dispatch_wave19(
            "interop-roundtrip",
            &json!({"title": "Demo", "fps": 25.0, "clips": clips}),
        )
        .unwrap();
        assert_eq!(out["all_ok"], true, "{out}");
        assert_eq!(out["rows"].as_array().unwrap().len(), 5);

        let exported = dispatch_wave19(
            "interop-export",
            &json!({"format": "edl", "title": "Demo", "fps": 25.0, "clips": clips}),
        )
        .unwrap();
        let imported = dispatch_wave19(
            "interop-import",
            &json!({"format": "edl", "fps": 25.0, "document": exported["document"]}),
        )
        .unwrap();
        assert_eq!(imported["imported"]["clips"].as_array().unwrap().len(), 2);

        // Remotion licence gate + Resolve/OBS documents.
        let refused = dispatch_wave19(
            "adapter-plan",
            &json!({"adapter": "remotion", "clips": clips}),
        );
        assert!(refused.is_err());
        let resolve = dispatch_wave19(
            "adapter-plan",
            &json!({"adapter": "resolve", "clips": clips}),
        )
        .unwrap();
        assert!(resolve["plan"]["documents"].get("timeline.otio").is_some());
        let probe = dispatch_wave19("adapter-probe", &json!({})).unwrap();
        assert_eq!(probe["adapters"].as_array().unwrap().len(), 4);
    }
}
