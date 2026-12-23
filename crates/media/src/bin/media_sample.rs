//! Lane 9 evidence runner: broader live-execution sample of Ali Studio
//! tools through the unified dispatch path (`dispatch_media_tool`).
//!
//! Usage:
//!   media_sample list                 -> dump catalogue JSON to stdout
//!   media_sample run <evidence_dir>   -> execute the sample set against
//!                                        fixtures in <evidence_dir>/fixtures,
//!                                        write outputs + results.json there
//!
//! Honesty: every tool's real Ok/Err is recorded verbatim (structured
//! error kind + message on failure). Nothing is faked or retried with
//! different semantics to force a pass.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Instant;
use unified_media::dispatch_media_tool;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(|s| s.as_str()) {
        Some("list") => {
            println!(
                "{}",
                serde_json::to_string_pretty(&unified_media::media_tools_catalogue()).unwrap()
            );
        }
        Some("run") => {
            let dir = PathBuf::from(args.get(2).expect("usage: media_sample run <evidence_dir>"));
            // Absolute paths in recorded args: reproducible from any cwd.
            let dir = std::fs::canonicalize(&dir).unwrap_or(dir);
            run(&dir);
        }
        Some("run-remaining") => {
            let dir = PathBuf::from(
                args.get(2).expect("usage: media_sample run-remaining <evidence_dir>"),
            );
            std::fs::create_dir_all(&dir).unwrap();
            let dir = std::fs::canonicalize(&dir).unwrap_or(dir);
            run_remaining(&dir);
        }
        Some("run-wave7") => {
            let dir = PathBuf::from(
                args.get(2).expect("usage: media_sample run-wave7 <evidence_dir>"),
            );
            std::fs::create_dir_all(&dir).unwrap();
            let dir = std::fs::canonicalize(&dir).unwrap_or(dir);
            run_wave7(&dir);
        }
        Some("run-wave6") => {
            let dir = PathBuf::from(
                args.get(2).expect("usage: media_sample run-wave6 <evidence_dir>"),
            );
            std::fs::create_dir_all(&dir).unwrap();
            let dir = std::fs::canonicalize(&dir).unwrap_or(dir);
            run_wave6(&dir);
        }
        // Internal: one dispatch in a child process so the parent can
        // enforce a hard per-tool timeout (a hung tool is killed, the
        // run continues). Args JSON is read from a file, result JSON
        // ({"ok":...} or {"error":{kind,message}}) printed to stdout.
        Some("one") => {
            let tool = args.get(2).expect("usage: media_sample one <tool> <args_file>");
            let text = std::fs::read_to_string(args.get(3).expect("args_file")).unwrap();
            let v: Value = serde_json::from_str(&text).unwrap();
            match dispatch_media_tool(&format!("ali-studio/{tool}"), &v) {
                Ok(r) => println!("{}", json!({"ok": r})),
                Err(e) => println!("{}", e),
            }
        }
        _ => {
            eprintln!("usage: media_sample list | run <evidence_dir> | run-remaining <evidence_dir>");
            std::process::exit(2);
        }
    }
}

struct Case {
    category: &'static str,
    tool: &'static str,
    args: Value,
    /// Output file (relative to outputs/) that must exist & be non-empty
    /// for a pass when the tool claims success; None = result-only tool.
    expect_file: Option<&'static str>,
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn run(dir: &Path) {
    let fx = dir.join("fixtures");
    let out = dir.join("outputs");
    // Runner-owned evidence dir: clear prior outputs so a stale file
    // can never masquerade as this run's result.
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).unwrap();
    let f = |n: &str| s(&fx.join(n));
    let o = |n: &str| s(&out.join(n));

    let cases: Vec<Case> = build_cases(&f, &o, dir);
    let mut records = Vec::new();
    for c in &cases {
        let t0 = Instant::now();
        let res = dispatch_media_tool(&format!("ali-studio/{}", c.tool), &c.args);
        let ms = t0.elapsed().as_millis() as u64;
        let (status, detail, file_bytes) = match &res {
            Ok(v) => {
                let fb = c.expect_file.map(|n| {
                    std::fs::metadata(out.join(n)).map(|m| m.len()).unwrap_or(0)
                });
                let ok = fb.map(|b| b > 0).unwrap_or(true);
                (
                    if ok { "pass" } else { "fail" },
                    if ok {
                        v.clone()
                    } else {
                        json!({"error": {"kind": "missing-output",
                            "message": format!("tool returned ok but expected output {} missing/empty", c.expect_file.unwrap())},
                            "tool_result": v})
                    },
                    fb,
                )
            }
            Err(e) => ("fail", e.clone(), None),
        };
        println!("{:<14} {:<22} {} ({} ms)", c.category, c.tool, status, ms);
        records.push(json!({
            "category": c.category,
            "tool": c.tool,
            "args": c.args,
            "status": status,
            "elapsed_ms": ms,
            "expected_output": c.expect_file,
            "output_bytes": file_bytes,
            "result_or_error": detail,
        }));
    }
    let passed = records.iter().filter(|r| r["status"] == "pass").count();
    let doc = json!({
        "runner": "crates/media/src/bin/media_sample.rs via unified_media::dispatch_media_tool",
        "attempted": records.len(),
        "passed": passed,
        "failed": records.len() - passed,
        "cases": records,
    });
    std::fs::write(
        dir.join("results.json"),
        serde_json::to_string_pretty(&doc).unwrap(),
    )
    .unwrap();
    println!("attempted={} passed={} failed={}", doc["attempted"], passed, doc["failed"]);
}

fn build_cases(f: &dyn Fn(&str) -> String, o: &dyn Fn(&str) -> String, dir: &Path) -> Vec<Case> {
    let clip = f("clip.mp4");
    let voice = f("voice.wav");
    let srt = f("subs.srt");
    let (w, h, fps, dur) = (320, 240, 10, 1500);
    vec![
        // --- audio ---
        Case { category: "audio", tool: "loudness", expect_file: None,
            args: json!({"input": clip, "measure_only": true}) },
        // list_only refuses `unsupported` by design (recorded honestly);
        // the real trim mode below is the live-execution proof.
        Case { category: "audio", tool: "silence-trim", expect_file: None,
            args: json!({"input": voice, "list_only": true}) },
        Case { category: "audio", tool: "silence-trim", expect_file: Some("silence-trimmed.wav"),
            args: json!({"input": voice, "output": o("silence-trimmed.wav"), "overwrite": true}) },
        Case { category: "audio", tool: "audio-synth", expect_file: Some("synth-music.wav"),
            args: json!({"action": "music", "mood": "calm", "bpm": 90, "duration_ms": 2000,
                         "output": o("synth-music.wav")}) },
        Case { category: "audio", tool: "restore", expect_file: Some("restored.wav"),
            args: json!({"action": "denoise", "source": voice, "output": o("restored.wav")}) },
        Case { category: "audio", tool: "color-audio", expect_file: None,
            args: json!({"action": "beats", "path": voice}) },
        Case { category: "audio", tool: "visualizer", expect_file: Some("visualizer.mp4"),
            args: json!({"action": "bars", "audio_path": voice, "output": o("visualizer.mp4"),
                         "width": w, "height": h, "fps": fps, "duration_ms": 2000, "title": "Sample"}) },
        // --- core editing ---
        Case { category: "core", tool: "scene-detect", expect_file: None,
            args: json!({"input": clip, "threshold": 0.3}) },
        Case { category: "core", tool: "overlay", expect_file: Some("overlay.mp4"),
            args: json!({"input": clip, "text": "UNIFIED", "output": o("overlay.mp4"), "overwrite": true}) },
        Case { category: "core", tool: "export", expect_file: Some("export.mp3"),
            args: json!({"input": clip, "preset": "mp3", "output": o("export.mp3"), "overwrite": true}) },
        Case { category: "core", tool: "scale", expect_file: Some("scaled.mp4"),
            args: json!({"action": "resize", "source": clip, "output": o("scaled.mp4"),
                         "width": 160, "height": 120}) },
        Case { category: "core", tool: "retime", expect_file: Some("retimed.mp4"),
            args: json!({"action": "interpolate", "source": clip, "output": o("retimed.mp4"),
                         "target_fps": 30}) },
        Case { category: "core", tool: "privacy", expect_file: Some("privacy-blur.mp4"),
            args: json!({"action": "blur", "source": clip, "output": o("privacy-blur.mp4"),
                         "width": w, "height": h,
                         "boxes": [{"label": "box", "start_ms": 0, "end_ms": 3000,
                                    "x": 0.25, "y": 0.25, "w": 0.3, "h": 0.3}]}) },
        Case { category: "core", tool: "repair", expect_file: None,
            args: json!({"action": "probe", "source": clip}) },
        // --- subtitle / caption ---
        Case { category: "subtitle", tool: "caption", expect_file: Some("captioned.mp4"),
            args: json!({"input": clip, "srt": srt, "mode": "mux",
                         "output": o("captioned.mp4"), "overwrite": true}) },
        Case { category: "subtitle", tool: "subtitle-edit", expect_file: None,
            args: json!({"action": "check", "input": srt, "language": "en"}) },
        Case { category: "subtitle", tool: "subtitle-edit", expect_file: Some("subs-shifted.srt"),
            args: json!({"action": "edit", "input": srt, "output": o("subs-shifted.srt"),
                         "ops": [{"kind": "shift", "index": 0, "delta_ms": 100}]}) },
        // --- image / photo / colour ---
        Case { category: "image-photo", tool: "photo", expect_file: Some("collage.png"),
            args: json!({"action": "collage", "photos": [f("photo1.png"), f("photo2.png")],
                         "cols": 2, "rows": 1, "width": w, "height": h, "output": o("collage.png")}) },
        Case { category: "image-photo", tool: "grade", expect_file: Some("grade-stats.json"),
            args: json!({"action": "stats", "source": clip, "output": o("grade-stats.json")}) },
        Case { category: "image-photo", tool: "color-audio", expect_file: None,
            args: json!({"action": "scopes", "path": clip, "at_ms": 500,
                         "out_dir": o("scopes")}) },
        Case { category: "image-photo", tool: "docscan", expect_file: Some("docscan.mp4"),
            args: json!({"action": "flip", "images": [f("photo1.png")], "output": o("docscan.mp4"),
                         "width": w, "height": h, "fps": fps}) },
        // --- social pack ---
        Case { category: "social", tool: "social", expect_file: Some("safe-zone.png"),
            args: json!({"action": "safe-zone", "platform": "tiktok", "width": 360, "height": 640,
                         "output": o("safe-zone.png")}) },
        Case { category: "social", tool: "meme", expect_file: Some("meme.mp4"),
            args: json!({"action": "caption", "source": clip, "output": o("meme.mp4"),
                         "top_text": "TOP TEXT", "bottom_text": "BOTTOM TEXT",
                         "width": w, "height": h}) },
        Case { category: "social", tool: "intro-outro", expect_file: Some("intro.mp4"),
            args: json!({"action": "intro", "channel": "Ali Studio", "tagline": "Unified",
                         "output": o("intro.mp4"), "width": w, "height": h, "fps": fps,
                         "duration_ms": dur}) },
        // --- dataviz / drawn generators ---
        Case { category: "dataviz", tool: "dataviz", expect_file: Some("dataviz-bar.mp4"),
            args: json!({"action": "bar", "csv_path": f("data.csv"), "title": "Sample data",
                         "output": o("dataviz-bar.mp4"), "width": w, "height": h,
                         "fps": fps, "duration_ms": dur}) },
        Case { category: "dataviz", tool: "weather-cards", expect_file: Some("weather.mp4"),
            args: json!({"action": "today", "city": "Kabul", "unit": "C",
                         "days": [{"label": "Today", "condition": "sunny", "temp": 24,
                                   "has_temp": true, "low": 15, "high": 26, "has_range": true,
                                   "humidity": 30, "wind_kmh": 10, "precip_pct": 0}],
                         "output": o("weather.mp4"), "width": w, "height": h,
                         "fps": fps, "duration_ms": dur}) },
        Case { category: "dataviz", tool: "finance", expect_file: Some("finance.mp4"),
            args: json!({"action": "chart", "title": "Sample",
                         "assets": [{"symbol": "AAA", "name": "Alpha",
                                     "points": [10, 12, 11, 15], "value": 1500, "currency": "USD"}],
                         "output": o("finance.mp4"), "width": w, "height": h,
                         "fps": fps, "duration_ms": dur}) },
        Case { category: "dataviz", tool: "map-route", expect_file: Some("map-route.mp4"),
            args: json!({"action": "route",
                         "coords": [{"lat": 34.53, "lon": 69.17, "label": "A"},
                                    {"lat": 34.56, "lon": 69.21, "label": "B"}],
                         "output": o("map-route.mp4"), "width": w, "height": h,
                         "fps": fps, "duration_ms": dur}) },
        Case { category: "presentation", tool: "presentation", expect_file: Some("presentation.mp4"),
            args: json!({"action": "slides", "title": "Sample deck",
                         "slides": [{"image": f("photo1.png"), "title": "Intro",
                                     "bullets": ["First point", "Second point"], "hold_ms": 1200}],
                         "output": o("presentation.mp4"), "width": w, "height": h, "fps": fps}) },
        Case { category: "presentation", tool: "whiteboard", expect_file: Some("whiteboard.mp4"),
            args: json!({"action": "text", "text": "Hello unified", "title": "Sample",
                         "output": o("whiteboard.mp4"), "width": w, "height": h, "fps": fps}) },
        Case { category: "presentation", tool: "comic", expect_file: Some("comic.mp4"),
            args: json!({"action": "panels", "title": "Sample comic",
                         "pages": [{"title": "Page 1", "hold_ms": 1200,
                                    "panels": [{"x": 0.05, "y": 0.05, "w": 0.42, "h": 0.85, "label": "Panel A"},
                                               {"x": 0.53, "y": 0.05, "w": 0.42, "h": 0.85, "label": "Panel B"}],
                                    "bubbles": [{"x": 0.2, "y": 0.2, "text": "Hi!", "kind": "speech"}]}],
                         "output": o("comic.mp4"), "width": w, "height": h,
                         "fps": fps, "duration_ms": dur}) },
        // --- QC / archive / management ---
        Case { category: "qc-archive", tool: "qc", expect_file: Some("qc-report.json"),
            args: json!({"action": "check", "source": clip, "preset": "youtube",
                         "srt_path": srt, "output": o("qc-report.json")}) },
        Case { category: "qc-archive", tool: "archive", expect_file: Some("bundle.alipack"),
            args: json!({"action": "pack", "project_path": f("demo.aliproject"),
                         "output": o("bundle.alipack"), "overwrite": true}) },
        Case { category: "qc-archive", tool: "library", expect_file: Some("library-catalog.html"),
            args: json!({"action": "catalog", "source_dir": s(&dir.join("fixtures")),
                         "output": o("library-catalog.html"), "recursive": false}) },
        Case { category: "qc-archive", tool: "media", expect_file: None,
            args: json!({"action": "waveform", "path": voice, "buckets": 64}) },
        Case { category: "qc-archive", tool: "encoders", expect_file: None,
            args: json!({}) },
        Case { category: "qc-archive", tool: "interchange", expect_file: Some("shots.csv"),
            args: json!({"action": "export", "input": f("demo.aliproject"),
                         "output": o("shots.csv"), "format": "csv"}) },
    ]
}

// ---------------------------------------------------------------------
// Wave 5 lane F: live-run of the 59 tools that had NOT passed in
// wave 4 (53 `input` failures + 6 `missing_tool`; see
// crates/media/MEDIA-LIVE-RESULTS.md). Each case below is a minimal
// valid input derived from the tool's own request struct in Ali
// Studio (nested spec shapes the published MCP schema does not
// describe). `{{FX}}` = generated fixtures dir, `{{OUT}}` = outputs.
//
// Attempt model, recorded honestly per attempt in
// results-remaining.json:
//   * "plan"  — the tool's default mode (execute_real=false where the
//     tool has that opt-in; caller-supplied review scores / measured
//     fields are part of these tools' input contract and are set to
//     values consistent with the 2 s / 60-frame fixture plan).
//   * "real"  — only when plan passed and the tool exposes
//     execute_real: same spec + execute_real=true, source_path = the
//     generated 2 s clip, output_path under outputs/real/, 320x240.
//     A real attempt that then fails its own verify (e.g. plan
//     duration != rendered duration) is recorded as a failure, not
//     retried with different semantics.
//   * timelapse/documentary have no plan mode: single real attempt,
//     pass requires a non-empty output file.
//   * missing_tool / owner-licence refusals are "blocked", not fail.
// Every attempt runs in a child process (`one`) with a hard timeout.

const REMAINING_CASES: &[(&str, &str)] = &[
    ("caption", r##"{"input":"{{FX}}/clip.mp4","srt":"{{FX}}/subs.srt","mode":"mux","output":"{{OUT}}/caption.mp4","overwrite":true}"##),
    ("loudness", r##"{"input":"{{FX}}/clip.mp4","measure_only":true}"##),
    ("scene-detect", r##"{"input":"{{FX}}/clip.mp4","threshold":0.3}"##),
    ("silence-trim", r##"{"input":"{{FX}}/voice.wav","output":"{{OUT}}/silence-trim.wav","overwrite":true}"##),
    ("take-one", r##"{"brief":{"one_line":"Hello unified","takeaway":"Sample","audience":"Sample","format":"landscape1080p","is_brand_film":false,"brand_pack_present":false,"claims_checked":true},"look":"Sample","lines":[{"text":"Hello unified","range":{"start_ms":0,"end_ms":2000}}],"shots":[{"id":"item1","range":{"start_ms":0,"end_ms":2000},"on_screen_words":"Hello","transition":"cut","still_approved":true}],"approved_shot_ids":["item1"],"audits_clean":true,"scores":[{"axis":"Sample","score":9}],"post_copy":"Sample","execute_real":false,"real_vertical":true}"##),
    ("herk-edit", r##"{"source_duration_ms":2000,"silence":[{"start_ms":0,"end_ms":500}],"words":[{"word":{"start_ms":0,"end_ms":2000,"text":"Hello unified","is_filler":false,"is_restart":false,"is_repeat":false},"is_mistake":false}],"cut_mistakes":false,"beats":[{"title":"Sample","range":{"start_ms":500,"end_ms":2000},"point":"Sample"}],"scenes":[{"name":"Sample","start_ms":0,"end_ms":2000,"fps":30,"seekable":true,"fetches_at_render":false,"assets_vendored":true,"transform_only_primary":true,"reduced_motion_alternative":true,"animated_elements":1}],"preset":"youtube","allow_long":true,"execute_real":false,"real_vertical":true}"##),
    ("motion-skills", r##"{"brief":"Sample","pack":"lower-thirds","scene":{"name":"Sample","start_ms":0,"end_ms":2000,"fps":30,"seekable":true,"fetches_at_render":false,"assets_vendored":true,"transform_only_primary":true,"reduced_motion_alternative":true,"animated_elements":1},"check":{"scene_name":"Sample","sampled_frames":[0,30,59],"expected_duration_ms":2000,"tolerance_ms":150,"measured_duration_ms":2000},"execute_real":false,"real_vertical":true}"##),
    ("promo-film", r##"{"brief":{"promise":"Sample","audience":"Sample","tone":"Sample","proof_points":[["Sample","Sample"],["Sample","Sample"],["Sample","Sample"],["Sample","Sample"]],"contacts":["Sample"],"brand_colours":["#ff5533"],"fonts":["DejaVu Sans"]},"direction":{"concepts":[{"device":"Sample","signature_moment":"Sample","score":9},{"device":"Sample","signature_moment":"Sample","score":9},{"device":"Sample","signature_moment":"Sample","score":9}],"look":"product_film","bpm":90,"energy_per_scene":["Sample"]},"end_card_ms":1000,"scenes":[{"name":"Sample","start_ms":0,"end_ms":2000,"fps":30,"seekable":true,"fetches_at_render":false,"assets_vendored":true,"transform_only_primary":true,"reduced_motion_alternative":true,"animated_elements":1}],"score":{"genre":"Sample","bpm":90,"key":"item1","cues":["Sample"],"target_lufs":1.0,"target_true_peak_db":1.0},"review_scores":[{"axis":"Sample","score":9}],"copy_has_scene_counter":false,"vertical":true,"execute_real":false}"##),
    ("uncut-edit", r##"{"brief":{"goal":"Sample","audience":"Sample","target_seconds":2,"brand_film":false,"brand_pack_ready":false,"claim_check_done":true},"shots":[{"id":"item1","source":"{{FX}}/clip.mp4","in_ms":0,"out_ms":2000,"note":"Sample"}],"ops":[{"op":"trim","clip":0,"new_in_ms":0,"new_out_ms":2000}],"locks":[{"track":0,"start_ms":0,"end_ms":2000,"reason":"Sample"}],"review":{"passed":true,"frames_checked":60,"notes":["Sample"]},"review_page":true,"words":[{"start_ms":0,"end_ms":2000,"text":"Hello unified","is_filler":false,"is_restart":false,"is_repeat":false}],"review_comments":[{"time_ms":0,"text":"Hello unified"}],"execute_real":false,"real_vertical":true}"##),
    ("motion-plan", r##"{"brief":{"emotion":"Joy","personality":"Playful","element":"Tooltip","direction":"Entrance","distance_px":1,"primary_property":"Sample","secondary_properties":["Sample"],"has_ambient":true,"important_state":true,"simultaneous_elements":1,"total_elements":1,"stagger_ms":1000},"screen_width_px":1,"has_follow_through":true,"scene":{"name":"Sample","start_ms":0,"end_ms":2000,"fps":30,"seekable":true,"fetches_at_render":false,"assets_vendored":true,"transform_only_primary":true,"reduced_motion_alternative":true,"animated_elements":1,"width":320,"height":240},"execute_real":false,"real_vertical":true}"##),
    ("yap-studio", r##"{"name":"Sample","takes":["Sample"],"words":[{"start_ms":0,"end_ms":2000,"text":"Hello unified","is_filler":false,"is_restart":false,"is_repeat":false}],"srt_path":"{{FX}}/subs.srt","look":"clean","cards":[],"notes":[{"action":"KeepThis","range":{"start_ms":0,"end_ms":2000},"note":"Sample"}],"taste_rules":[{"text":"Hello unified","enforceable":true}],"execute_real":false,"real_vertical":true,"measurements":{"duration_ms":2000,"expected_duration_ms":2000,"loudness_lufs":-14.0,"true_peak_dbtp":-1.0,"frames_decoded":60,"frames_expected":60,"joins_checked":true,"face_boxes":[[100,100,200,200]],"text_covers_face":false}}"##),
    ("transcribe-cpp", r##"{"input":"{{FX}}/clip.mp4","execute_real":false}"##),
    ("remotion-render", r##"{"composition":{"id":"item1","width":320,"height":240,"fps":30,"duration_in_frames":60,"codec":"h264","project_dir":"Sample"},"company_license_key_present":true,"output":{"FramesDir":"{{OUT}}/remotion-render.mp4"},"execute_real":false}"##),
    ("explainer-canvas", r##"{"title":"Sample","audience":"Sample","duration_ms":2000,"fps":30,"width":320,"height":240,"cues":[{"text":"Hello unified","start_ms":0,"end_ms":2000}],"scenes":[{"name":"Sample","duration_ms":2000,"steps":[{"name":"Sample","start_ms":0,"end_ms":2000,"kind":"wait"}],"spec":{"width":320,"height":240,"animated_elements":1,"seekable":true,"fetches_at_render":false,"assets_vendored":true}}],"execute_real":false,"real_vertical":true}"##),
    ("vedit-edit", r##"{"transcripts":[{"source":"main","words":[{"index":0,"text":"Hello unified","start_ms":0,"end_ms":2000,"hard_filler":false,"soft_filler":false,"flubbed_take":false}],"pauses_after_ms":[1000]}],"preset":"youtube","output_path":"{{OUT}}/vedit-edit.mp4","autocut":true,"clips":[{"src":"main","pad_s":[1.0,1.0],"speed":1.0,"punchin":true,"mute":true,"fade_in_s":1.0,"fade_out_s":1.0,"captions":true,"words":[0,0]}],"shorts_moments":[],"thumb_frames":[{"at_ms":500,"sharpness":0.9,"exposure":0.5,"has_face":true,"faces":1}],"execute_real":false,"real_vertical":true}"##),
    ("explainroo", r##"{"title":"Sample","language":"en","look":"studio","size":"youtube","script":[{"text":"Hello unified"}],"voice_provider":"recording","word_timings":[{"word":"Hello","start_ms":0,"end_ms":2000,"timing":"exact"}],"scenes":[{"cue_word":"Hello","spec":{"name":"Sample","start_ms":0,"end_ms":2000,"fps":30,"seekable":true,"fetches_at_render":false,"assets_vendored":true,"transform_only_primary":true,"reduced_motion_alternative":true,"animated_elements":1}}],"review_scores":[9],"execute_real":false,"real_vertical":true}"##),
    ("transcribe-fast", r##"{"input":"{{FX}}/clip.mp4","model":"normal","timeout_secs":2,"execute_real":false}"##),
    ("openmotion", r##"{"reference_path":"{{FX}}/clip.mp4","reference_duration_ms":2000,"shots":[{"range":{"start_ms":0,"end_ms":2000},"description":"Sample","transition_in":"Cut"}],"brand":{"name":"Sample","primary_hex":"#ff5533","secondary_hex":"#223344","font_family":"DejaVu Sans"},"scenes":[{"name":"Sample","start_ms":0,"end_ms":2000,"fps":30,"seekable":true,"fetches_at_render":false,"assets_vendored":true,"transform_only_primary":true,"reduced_motion_alternative":true,"animated_elements":1}],"frame_check":{"expected_frames":60,"measured_frames":60,"first_mid_last_differ":true},"review_score":9,"aspect":"16:9","fps":30,"execute_real":false,"real_vertical":true}"##),
    ("motlab", r##"{"spec":{"name":"Sample","fps":30,"scenes":[{"path":"{{FX}}/clip.mp4","total_s":2.0,"width":320,"height":240}],"audio":[{"file":"{{FX}}/voice.wav","start_s":0.0,"volume":1.0}],"scale":"P720","qp":18},"frame_check":{"expected_frames":60,"expected_duration_s":2.0,"measured_frames":60,"measured_duration_s":2.0},"version":"v1","execute_real":false,"real_vertical":true}"##),
    ("hypit-clone", r##"{"reference_duration_ms":2000,"words":[{"start_ms":0,"end_ms":2000,"text":"Hello unified","is_filler":false,"is_restart":false,"is_repeat":false}],"events":[{"kind":"Cut","at_ms":500,"note":"Sample"}],"brief":{"goal":"Sample","audience":"Sample","product":"Sample","language":"en","aspect":"Vertical916"},"script":[{"text":"Hello unified","words":[{"start_ms":0,"end_ms":2000,"text":"Hello unified","is_filler":false,"is_restart":false,"is_repeat":false}]}],"scenes":[{"name":"Sample","kind":"Aroll","start_ms":0,"end_ms":2000,"anchored_words":[0]}],"variants":[{"name":"Sample","transforms":[{"lens":"Subject","from":"Sample","to":"Sample"}],"aspect":"Vertical916"}],"preset":"youtube","fps":30,"measurements":{"duration_ms":2000,"loudness_lufs":-14.0,"frames_rendered":60},"execute_real":false,"real_vertical":true}"##),
    ("baocut", r##"{"scope":"Sample","source_duration_ms":2000,"words":[{"text":"Hello unified","range":{"start_ms":0,"end_ms":2000},"is_filler":false,"is_restart":false}],"subtitles":[{"range":{"start_ms":0,"end_ms":2000},"text":"Hello unified","track":"Original"}],"cut_ops":["RemoveFillers"],"style_bundles":[{"contract":"Baocut1","seekable":true,"assets_vendored":true}],"review_approved":true,"review_notes":["Sample"],"export_kinds":["Mp4"],"receipt":{"frames_checked":[60],"checks":[["Sample",true]],"needs_human":["Sample"]},"execute_real":false,"real_vertical":true}"##),
    ("storyline", r##"{"intention":{"theme":"Sample","style":"Sample","mood":"Sample","language":"en"},"source_duration_ms":2000,"script_lines":[{"text":"Hello unified","range":{"start_ms":0,"end_ms":2000},"beat":1}],"preset":"youtube","review_scores":[9],"execute_real":false,"analysis":{"duration_ms":2000,"scenes":[{"start_ms":0,"end_ms":2000}],"words":[{"start_ms":0,"end_ms":2000,"text":"Hello unified","is_filler":false,"is_restart":false,"is_repeat":false}]}}"##),
    ("opentake", r##"{"name":"Sample","fps":30.0,"clips":[{"track":0,"id":"item1","kind":"video","source_path":"{{FX}}/clip.mp4","start_ms":0,"end_ms":2000}],"evidence":{"speech_density":1.0,"duration_ms":2000,"single_static_camera":true},"edits":[{"kind":"split","track":0,"at_ms":1000,"clip_id":"item1"}],"review_scores":[9],"export_format":"Mp4H264","width":320,"height":240,"tool_names":[],"authenticated":true,"execute_real":false,"real_vertical":true}"##),
    ("oxframe", r##"{"name":"Sample","scenes":[{"width":320,"height":240,"fps":30,"steps":[{"Tween":{"property":"Sample","tween":{"from":1.0,"to":1.0,"start_frame":0,"end_frame":60,"ease":"Linear"}}}],"voices":[{"text":"Hello unified","words":[["Hello",1.0,1.0]]}]}],"execute_real":false,"real_vertical":true}"##),
    ("autosubs", r##"{"media":"{{FX}}/clip.mp4","model":"tiny.en","language":"en","segments":[{"start_s":0.0,"end_s":2.0,"text":"Hello unified","words":[{"text":"Hello unified","start_s":0.0,"end_s":2.0,"timing":"Aligned"}]}],"align":false,"karaoke":false,"face_track":[{"start_ms":0,"end_ms":2000,"x":0.1,"y":0.1,"w":0.3,"h":0.3}],"vertical":true,"execute_real":false}"##),
    ("lottie-author", r##"{"doc":{"version":"5.7","fps":30.0,"in_point":0,"out_point":60,"width":320,"height":240,"layer_count":1},"scene":{"project":"Sample","scene":"Sample","lottie_path":"{{FX}}/lottie.json","images":["photo1.png"],"fonts":["DejaVu Sans"]},"review_score":9,"output":"{{OUT}}/lottie-author.mp4","execute_real":false,"real_vertical":true,"measured_frames":60}"##),
    ("stickman", r##"{"topic":"Sample","style":"B1","aspect":"16:9","duration_ms":2000,"fps":30,"voiceover":true,"captions":true,"sfx":true,"script":[{"text":"Hello unified","range":{"start_ms":0,"end_ms":2000},"is_hook":true}],"scenes":[{"index":0,"range":{"start_ms":0,"end_ms":2000},"prompt":"Sample","asset_plan":"{{FX}}/clip.mp4"}],"review":{"hook":9,"metaphor":9,"pacing":9,"captions":9,"sound":9},"measured":{"duration_ms":2000,"frames":60,"loudness_lufs":-14.0,"peak_db":-1.0,"caption_words":2},"execute_real":false,"real_vertical":true}"##),
    ("hyperframes", r##"{"brief":"Sample","composition":{"id":"item1","width":320,"height":240,"duration_s":2.0,"clips":[{"kind":"Video","start_s":0.0,"duration_s":2.0,"track_index":0,"muted":false,"src":"{{FX}}/clip.mp4","id":"clip1","text":"Hello unified"}]},"adapters":[{"kind":"Gsap","seekable":true,"fetches_at_render":false,"timeline_id":"main"}],"frame_hashes":[[0.0,"Sample"]],"review":{"hook":9,"readability":9,"motion_quality":9,"continuity":9,"rhythm":9,"originality":9,"ending":9},"html":"<html><body><h1>Hello unified</h1></body></html>","out":"{{OUT}}/hyperframes.mp4","fps":30,"execute_real":false,"real_vertical":true,"measured_s":2.0}"##),
    ("shotcut", r##"{"name":"Sample","fps":30,"playlist":[{"name":"Sample","path":"{{FX}}/clip.mp4","duration_ms":2000,"kind":"video"}],"tracks":[{"kind":"video","name":"Sample"}],"appends":[{"track":0,"clip":{"name":"Sample","source":"{{FX}}/clip.mp4","start_ms":0,"length_ms":1000,"source_in_ms":0,"audio_detached":false}}],"filters":[],"transitions":[],"keyframes":[],"review_scores":[9],"export_preset":"H264Hd","export_output":"{{OUT}}/shotcut.mp4","measured":[["export",1000]],"execute_real":false,"verify_key":"export"}"##),
    ("kdenlive", r##"{"name":"Sample","fps":30,"bin":["{{FX}}/clip.mp4"],"proxies":[],"tracks":[{"kind":"video","name":"Sample"}],"edits":[],"clips":[{"source":"{{FX}}/clip.mp4","kind":"Video","source_in_ms":0,"source_out_ms":2000,"timeline_start_ms":0,"proxy":false}],"effects":[],"transitions":[],"subtitles":[],"review_scores":[9],"export_preset":"reels","execute_real":false,"measured_ms":2000}"##),
    ("olive", r##"{"media":["{{FX}}/clip.mp4"],"tracks":["video"],"clips":[{"id":1,"track":0,"source":"{{FX}}/clip.mp4","source_start_ms":0,"source_end_ms":2000,"timeline_start_ms":0,"timeline_end_ms":2000}],"audio_mixes":[],"review_scores":[9],"export_preset":"shorts","measured":[[2000,60]],"execute_real":false,"real_vertical":true}"##),
    ("natron", r##"{"name":"Sample","fps":30.0,"width":320,"height":240,"first_frame":0,"last_frame":59,"media":[{"id":"item1","path":"{{FX}}/clip.mp4"}],"nodes":[{"id":"node1","kind":"transform"}],"connects":[{"from":"item1","to":"node1","slot":0}],"curves":[{"name":"Sample","interp":"linear","keyframes":[[1,1.0]]}],"write_pattern":"{{OUT}}/natron-%04d.png","target":"image","review_scores":[{"score":9,"notes":["Sample"]}],"execute_real":false,"real_vertical":true,"measured_frames":60}"##),
    ("blender-vse", r##"{"name":"Sample","fps":30,"strips":[{"id":"item1","name":"Sample","kind":"movie","channel":1,"start_frame":1,"length_frames":60,"source_length":60,"source":"{{FX}}/clip.mp4"}],"cuts":[],"effects":[],"render":{"width":320,"height":240,"frame_start":1,"frame_end":60},"review_scores":[9],"execute_real":false,"real_vertical":true,"measured_ms":2000}"##),
    ("openshot", r##"{"name":"Sample","fps":30,"media":[{"source":"{{FX}}/clip.mp4","duration_ms":2000}],"clips":[{"track":1,"source":"{{FX}}/clip.mp4","start_ms":2000,"end_ms":4000,"source_in_ms":0,"speed":1.0,"rotation_deg":0.0,"scale":1.0}],"splits":[],"keyframes":[],"transitions":[],"effects":[],"titles":[],"subtitles":[],"review_scores":[["overall",9]],"export_preset":"shorts","export_output":"{{OUT}}/openshot.mp4","execute_real":false,"real_vertical":true,"measured_ms":4000}"##),
    ("flowblade", r##"{"name":"Sample","fps":30,"media":[{"id":"item1","path":"{{FX}}/clip.mp4","duration_ms":2000}],"tracks":[{"name":"Sample","is_video":true}],"places":[{"track":0,"clip_id":"item1","method":"insert","start_ms":0}],"range_log":[],"compositors":[],"wipes":[],"filters":[],"batch":[],"review_scores":[9],"render":{"output":"{{OUT}}/flowblade.mp4","width":320,"height":240},"execute_real":false,"real_vertical":true,"measured_ms":2000}"##),
    ("pitivi", r##"{"name":"Sample","fps":30.0,"media":["{{FX}}/clip.mp4"],"layers":[{"id":"item1","kind":"video"}],"clips":[{"layer":"item1","id":"item1","kind":"video","source":"{{FX}}/clip.mp4","start_ms":0,"duration_ms":2000}],"splits":[],"ripple_trims":[],"roll_trims":[],"transitions":[],"titles":[{"id":"item1","text":"Hello unified","start_ms":0,"duration_ms":2000}],"ken_burns":[{"clip_id":"item1","start_scale":1.0,"end_scale":1.2,"duration_ms":2000}],"audio_curves":[],"review_scores":[9],"preset":"hd_1080p","execute_real":false,"real_vertical":true,"measured_ms":2000}"##),
    ("motion", r##"{"brief":"Sample","scene":{"width":320,"height":240,"fps":30,"duration_ms":2000.0,"source":"const tl = timeline({paused:true}); tl.pause(); controls.time = frame / fps; tl.animate(\".title\",{opacity:[0,1]});","assets":["clip.mp4"]},"segments":[{"subject":"Sample","property":"opacity","keyframes":[{"at_ms":500.0,"value":10.0}],"transition":{"Keyframes":"Linear"},"at":"AfterPrevious","stagger_ms":1000.0}],"labels":[["Sample",1.0]],"frames_checked":60,"frames_differing":0,"review_score":9,"execute_real":false,"real_vertical":true,"duration_ms":2000}"##),
    ("threejs", r##"{"scene":{"name":"Sample","duration_ms":2000,"fps":30,"width":320,"height":240,"camera":{"kind":{"Perspective":{"fov_deg":45}},"position":{"x":0,"y":0,"z":5},"look_at":{"x":0,"y":0,"z":0}},"lights":[{"kind":"Hemisphere","color_hex":1,"intensity":1.0,"position":{"x":10.0,"y":10.0,"z":1.0}}],"meshes":[{"name":"Sample","geometry":"Plane","material":"Basic","color_hex":1,"position":{"x":0,"y":0,"z":0},"rotation":{"x":0,"y":0,"z":0},"scale":{"x":1,"y":1,"z":1},"motions":[{"RotateY":{"rate_rad_per_s":1.0}}],"tracks":[{"property":"rotation.y","times_ms":[0,2000],"values":[0.0,1.0],"interpolation":"Linear"}]}],"assets":[{"file_name":"photo1.png","kind":"Texture"}]},"source":"function render(t) { scene.rotation.y = t; }","frame_check":{"expected_frames":60,"actual_frames":60,"draw_calls":1,"triangles":12},"output":"{{OUT}}/threejs.mp4","review_scores":[9],"refusals":[],"execute_real":false,"real_vertical":true}"##),
    ("manim", r##"{"name":"Sample","mobjects":[{"kind":"circle","name":"c1","param":1.0,"radius":1.0}],"steps":[{"kind":"create","run_time_ms":2000,"target":"c1"}],"review_score":9.0,"execute_real":false,"real_vertical":true,"measured_duration_ms":2000}"##),
    ("animejs", r##"{"name":"Sample","labels":[["Sample",1.0]],"tweens":[{"target":"Sample","property":"Sample","from":1.0,"to":1.0,"duration_ms":2000.0,"ease":"linear"}],"width":320,"height":240,"fps":30.0,"frames_checked":60,"frames_matching":60,"execute_real":false,"real_vertical":true}"##),
    ("rive", r##"{"artboard":"Sample","width":320,"height":240,"animations":["Sample"],"machine":"Sample","inputs":[{"name":"Sample","kind":"trigger"}],"states":[{"name":"Sample","animation":"Sample","duration_ms":2000,"loop_mode":"loop"}],"transitions":[{"from":"Sample","to":"Sample","condition":"trigger:Sample","duration_ms":2000}],"keyframes":[{"input":"Sample","at_ms":500,"value_bool":true}],"fires":[["Sample",1]],"range_start_ms":0,"range_end_ms":2000,"fps":30,"frames_differ":true,"review_score":9,"execute_real":false,"real_vertical":true,"measured_duration_ms":2000,"measured_frames":60,"frames_drawn":61}"##),
    ("diffusion-editor", r##"{"scenes":[{"id":"item1","name":"Sample","width":320,"height":240,"elements":[{"id":"item1","kind":"video","start_s":0.0,"end_s":2.0}]}],"edits":[{"scene_id":"item1","element_id":"item1","start_s":0.0,"end_s":2.0}],"review_score":9,"export_scene":"item1","export_output":"{{OUT}}/diffusion-editor.mp4","execute_real":false,"real_vertical":true,"measured_duration_s":2.0}"##),
    ("opencut", r##"{"name":"Sample","clips":[{"id":"item1","source":"{{FX}}/clip.mp4","start_ms":0,"end_ms":2000},{"id":"item2","source":"{{FX}}/clip.mp4","start_ms":2000,"end_ms":4000}],"texts":[{"text":"Hello unified","start_ms":0,"end_ms":2000}],"transitions":[{"from":"item1","to":"item2","kind":"cross_dissolve","duration_ms":500}],"plugins":[],"review_score":9,"preset":"youtube","execute_real":false,"measured_ms":3500}"##),
    ("avid", r##"{"bin_name":"Bin1","masters":[{"id":"item1","name":"master1","file_name":"{{FX}}/clip.mp4","duration_ms":2000,"metadata":[["Sample","Sample"]]}],"subclips":[{"name":"sub1","source":"item1","in_ms":0,"out_ms":2000}],"sequence_name":"Seq1","fps":30,"video_tracks":[{"enabled":true,"clips":[{"source":"item1","src_in_ms":0,"src_out_ms":2000,"seq_start_ms":0}]}],"audio_tracks":[{"enabled":true,"clips":[{"source":"item1","src_in_ms":0,"src_out_ms":2000,"seq_start_ms":0}]}],"review_scores":[9],"aaf":{"edit_protocol":true,"include_all_tracks":true,"handles_ms":0,"render_audio_effects":true},"execute_real":false,"real_vertical":true,"measured_ms":2000}"##),
    ("grease-pencil", r##"{"name":"Sample","width":320,"height":240,"fps":30,"start_frame":1,"end_frame":30,"layers":[{"name":"Sample","opacity":1.0,"visible":true,"locked":false,"onion_skin":true,"show_all_keyframes":true,"use_mask":true,"keyframes":{"1":{"strokes":[{"points":[{"x":0,"y":10},{"x":100,"y":10}],"material":0,"closed":false}]},"15":{"strokes":[{"points":[{"x":0,"y":50},{"x":100,"y":50}],"material":0,"closed":false}]}}}],"materials":[{"name":"Sample","stroke_color":{"r":0,"g":0,"b":0,"a":255}}],"sample_frames":[1,15,30],"review_scores":[9],"preset":"reels","execute_real":false,"real_vertical":true,"measured_ms":1000}"##),
    ("krita-animation", r##"{"name":"Sample","width_px":320,"height_px":240,"fps":30,"clip_start_frame":0,"clip_end_frame":59,"background":"transparent","storyboard":[{"index":0,"note":"Sample"}],"layers":[{"name":"Sample","pinned":true,"onion_skin":true,"semi_transparent":true,"frames":[{"index":0,"kind":"blank","keyframe":true},{"index":30,"kind":"hold","keyframe":false}]}],"review_scores":[9],"render":{"first_frame":0,"last_frame":59,"width_px":320,"height_px":240,"fps":30,"sequence_only":true,"only_unique_frames":true,"video_format":"mp4","scaling_filter":"bicubic","include_audio":true,"delete_sequence_after":true,"transparent_video":true},"execute_real":false,"real_vertical":true,"measured_ms":2000,"memory_budget_bytes":100000000}"##),
    ("opentoonz", r##"{"name":"Sample","fps":30,"frame_count":60,"columns":[{"name":"Sample","kind":"level","level_kind":"raster","drawings":["{{FX}}/photo1.png"],"cells":[{"drawing":"{{FX}}/photo1.png","start_frame":0,"hold_frames":60}],"transform_keys":[{"frame":0,"x":10.0,"y":10.0,"rotation_deg":0.0,"scale_x":1.0,"scale_y":1.0,"opacity":1.0}],"sound_offset_frame":0}],"pegbars":[],"fx_nodes":[],"fx_links":[],"review_score":9,"supplied_drawings":["{{FX}}/photo1.png"],"check_frames":[0,30],"execute_real":false,"real_vertical":true,"measured_ms":2000,"review_scores":[9]}"##),
    ("synfig", r##"{"name":"Sample","width_px":320,"height_px":240,"fps":30,"duration_frames":60,"layers":[{"kind":"circle","name":"Sample","visible":true,"params":[{"name":"Sample","default":1.0,"waypoints":[{"frame":0,"value":1.0,"interpolation":"linear"},{"frame":30,"value":2.0,"interpolation":"linear"}]}],"children":[]}],"keyframes":[{"frame":0,"length_frames":60,"description":"Sample"}],"sample_frames":[0,30],"review_scores":[9],"export_target":"video","render":false,"execute_real":false,"real_vertical":true,"measured_ms":2000,"measured_frames":60}"##),
    ("pencil2d", r##"{"fps":30,"drawing_layers":[{"name":"Sample","kind":"bitmap","visible":true,"keyframes":[{"start_frame":0,"exposure":60,"path":"{{FX}}/photo1.png"}]}],"camera_keyframes":[{"frame":0,"rotate_deg":1.0,"scale":1.0,"ease":"linear"}],"sound_clips":[{"start_frame":0,"path":"{{FX}}/voice.wav"}],"sample_frames":[0,30],"review_score":9,"preset":"reels","format":"mp4","execute_real":false,"real_vertical":true,"measured_ms":2000}"##),
    ("tupitube", r##"{"name":"Sample","canvas":{"width":320,"height":240,"fps":30},"drawings":[{"id":"item1","path":"{{FX}}/photo1.png"}],"library_props":[{"id":"item1","kind":"image","path":"{{FX}}/photo1.png"}],"scenes":[{"name":"Sample","frames":60,"layers":[{"kind":"frames","name":"Sample","cells":[{"kind":"hold","drawing":"item1","start_frame":0,"frames":60,"drawing_id":"item1","exposure":60}]}]}],"sample_frames":[0,30],"review_scores":[9],"preset":"reels","format":"mp4","execute_real":false,"real_vertical":true,"measured_ms":2000}"##),
    ("wick", r##"{"width":320,"height":240,"fps":30,"root":{"name":"Sample","mode":"synced","layers":[{"name":"Sample","frames":[{"start":0,"end":60,"paths":[{"id":"item1","points":[[1.0,1.0],[1.0,1.0],[1.0,1.0],[1.0,1.0]],"closed":true}],"clips":[],"onion_skinned":true}]}]},"onion_skin_enabled":true,"sample_frames":[0,30],"review_score":9,"preset":"reels","execute_real":false,"real_vertical":true,"measured_ms":2000}"##),
    ("enve", r##"{"name":"Sample","fps":30,"scenes":[{"name":"Sample","duration_ms":2000,"layers":[{"name":"Sample","kind":"vector","blend":"normal","x_keys":[{"frame":0,"value":10.0,"ease":"linear"}],"y_keys":[{"frame":0,"value":10.0,"ease":"linear"}],"rotation_keys":[{"frame":0,"value":0.0,"ease":"linear"}],"scale_keys":[{"frame":0,"value":1.0,"ease":"linear"}],"opacity_keys":[{"frame":0,"value":1.0,"ease":"linear"}],"effects":[],"children":[]}]}],"sample_scene":0,"sample_frame":0,"execute_shader":false,"review_scores":[9],"preset":"reels","execute_real":false,"real_vertical":true,"measured_ms":2000}"##),
    ("glaxnimate", r##"{"name":"Sample","width":320,"height":240,"fps":30,"duration_ms":2000,"layers":[{"name":"Sample","kind":"shape","visible":true,"opacity_keys":[{"frame":0,"value":1.0,"ease":"linear"}],"x_keys":[{"frame":0,"value":10.0,"ease":"linear"},{"frame":30,"value":110.0,"ease":"linear"}],"y_keys":[{"frame":0,"value":10.0,"ease":"linear"}],"points":[[1.0,1.0],[1.0,1.0],[1.0,1.0],[1.0,1.0]],"closed":true,"gradient_stops":[],"children":[],"shape":"rect","rect_width":100,"rect_height":80}],"sample_frames":[0,30],"review_scores":[9],"export_kind":"video_mp4","execute_real":false,"real_vertical":true,"measured_ms":2000,"preset":"reels"}"##),
    ("tahoma2d", r##"{"name":"Sample","fps":30,"frame_count":60,"canvas_width":320,"canvas_height":240,"columns":[{"name":"Sample","kind":"level","level_kind":"raster","drawings":["{{FX}}/photo1.png"],"cells":[{"drawing":"{{FX}}/photo1.png","start_frame":0,"hold_frames":60}],"transform_keys":[{"frame":0,"x":10.0,"y":10.0,"rotation_deg":0.0,"scale_x":1.0,"scale_y":1.0,"opacity":1.0}],"sound_offset_frame":0}],"pegbars":[],"fx_nodes":[],"fx_links":[],"brush_strokes":[{"brush_name":"Sample","points":[{"x":10.0,"y":10.0,"pressure":1.0,"tilt_deg":1.0},{"x":10.0,"y":10.0,"pressure":1.0,"tilt_deg":1.0},{"x":10.0,"y":10.0,"pressure":1.0,"tilt_deg":1.0},{"x":10.0,"y":10.0,"pressure":1.0,"tilt_deg":1.0}],"smoothing":1.0}],"review_score":9,"output_format":"mp4","supplied_drawings":["{{FX}}/photo1.png"],"check_frames":[0,30],"execute_real":false,"real_vertical":true,"measured_ms":2000,"review_scores":[9]}"##),
    ("aseprite", r##"{"name":"Sample","width":320,"height":240,"color_mode":"rgb","frames":[{"image":"{{FX}}/photo1.png","duration_ms":2000}],"tags":[{"name":"Sample","from_frame":1,"to_frame":1,"direction":"forward"}],"slices":[{"name":"Sample","x":10,"y":10,"width":100,"height":80}],"review_scores":[9],"preset":"reels","execute_real":false,"real_vertical":true,"measured_ms":2000}"##),
    ("piskel", r##"{"title":"Sample","description":"Sample","width":320,"height":240,"fps":30,"onion_skin":true,"layers":[{"name":"Sample","opacity":1.0,"frames":[{"visible_in_preview":true,"image":"{{FX}}/photo1.png","path":"{{FX}}/photo1.png","width":320,"height":240}]}],"preview_at_ms":[500],"review_scores":[9],"execute_real":false,"real_vertical":true,"measured_ms":33,"colours":256,"export":{"kind":"gif","colours":256,"looping":true}}"##),
    ("libresprite", r##"{"name":"Sample","canvas_width":320,"canvas_height":240,"colour_mode":"rgb","fps_hint":30,"frames_ms":[2000],"layers":[{"name":"Sample","visible":true,"opacity":1.0,"blend":"normal","cels":["{{FX}}/photo1.png"]}],"tags":[{"name":"Sample","from_frame":0,"to_frame":0,"direction":"forward"}],"palette":["#ff5533"],"sample_ms":[0],"tag_samples":[{"tag":"Sample","ms":1000}],"review_score":9,"preset":"reels","upscale":1,"execute_real":false,"real_vertical":true,"measured_ms":2000}"##),
    ("timelapse", r##"{"action":"full","frames":["{{FX}}/photo1.png","{{FX}}/photo2.png"],"output":"{{OUT}}/timelapse.mp4","fps":30,"window":3,"strength":0.5,"start_gain":0.0,"end_gain":2.0,"warmth":1.0,"shifts":[[0,0],[0,0]],"align":true,"hold_s":1.0,"width":320,"height":240}"##),
    ("documentary", r##"{"action":"narration","output":"{{OUT}}/documentary.mp4","title":"Sample","subtitle":"Hello unified","scenes":[{"image":"{{FX}}/photo1.png","title":"Sample","text":"Hello unified","year":"2026","place":"Sample","hold_ms":2000}],"places":[{"name":"Sample","lat":34.53,"lon":69.17}],"events":[{"year":"2026","label":"Sample"}],"credits":["Sample"],"style":"classic","width":320,"height":240,"duration_ms":2000,"fps":30,"fa_digits":true,"narration_path":"{{FX}}/voice.wav"}"##),
];

fn gen_fixtures(fx: &Path) {
    std::fs::create_dir_all(fx).unwrap();
    let ff = |args: &[&str]| {
        let st = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y"])
            .args(args)
            .status()
            .expect("ffmpeg is required to generate fixtures");
        assert!(st.success(), "ffmpeg fixture generation failed: {args:?}");
    };
    let p = |n: &str| s(&fx.join(n));
    // Exactly 2.0 s, 320x240, 30 fps, with audio: measured/plan
    // fields in the cases below are consistent with this fixture.
    ff(&["-f", "lavfi", "-i", "testsrc2=size=320x240:rate=30:duration=2",
         "-f", "lavfi", "-i", "sine=frequency=440:duration=2",
         "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest", &p("clip.mp4")]);
    ff(&["-f", "lavfi", "-i", "sine=frequency=330:duration=2", &p("voice.wav")]);
    ff(&["-f", "lavfi", "-i", "color=c=0x2255aa:size=320x240", "-frames:v", "1", &p("photo1.png")]);
    ff(&["-f", "lavfi", "-i", "color=c=0xaa5522:size=320x240", "-frames:v", "1", &p("photo2.png")]);
    std::fs::write(fx.join("subs.srt"),
        "1\n00:00:00,000 --> 00:00:01,500\nHello unified\n").unwrap();
    std::fs::write(fx.join("lottie.json"),
        r#"{"v":"5.7","fr":30,"ip":0,"op":60,"w":320,"h":240,"layers":[]}"#).unwrap();
}

/// Run one attempt in a child process with a hard timeout.
/// Returns (status, detail_json, elapsed_ms) where status is
/// pass | fail | blocked | timeout.
fn run_attempt(dir: &Path, tool: &str, mode: &str, args: &Value, timeout_s: u64)
    -> (String, Value, u64)
{
    // motlab's request has a top-level `spec` field, which the
    // dispatch layer treats as the spec wrapper — inline args can
    // never reach it (dispatch defect, see MEDIA-LIVE-RESULTS.md).
    // The documented spec_file route is used for that one tool.
    let payload = if tool == "motlab" {
        let spec_path = dir.join("outputs").join(format!("motlab-spec-{mode}.json"));
        std::fs::write(&spec_path, serde_json::to_string(args).unwrap()).unwrap();
        json!({"spec_file": s(&spec_path)})
    } else {
        args.clone()
    };
    let args_path = dir.join("outputs").join(format!(".args-{tool}-{mode}.json"));
    std::fs::write(&args_path, serde_json::to_string(&payload).unwrap()).unwrap();
    let exe = std::env::current_exe().unwrap();
    let t0 = Instant::now();
    let mut child = std::process::Command::new(exe)
        .args(["one", tool, &s(&args_path)])
        .current_dir(dir)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = std::time::Duration::from_secs(timeout_s);
    let out = loop {
        match child.try_wait().unwrap() {
            Some(_) => break child.wait_with_output().unwrap(),
            None if t0.elapsed() > deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return ("timeout".into(),
                        json!({"error": {"kind": "timeout",
                            "message": format!("killed after {timeout_s}s")}}),
                        t0.elapsed().as_millis() as u64);
            }
            None => std::thread::sleep(std::time::Duration::from_millis(50)),
        }
    };
    let ms = t0.elapsed().as_millis() as u64;
    let text = String::from_utf8_lossy(&out.stdout);
    let v: Value = serde_json::from_str(text.trim()).unwrap_or_else(|_| {
        json!({"error": {"kind": "runner",
            "message": format!("unparseable child output: {}", &text.chars().take(300).collect::<String>())}})
    });
    if v.get("ok").is_some() {
        ("pass".into(), v, ms)
    } else {
        let kind = v["error"]["kind"].as_str().unwrap_or("");
        let msg = v["error"]["message"].as_str().unwrap_or("");
        // External dependency absent, or a gate only the owner can
        // open (Remotion licence declaration): blocked, not a defect
        // in the input we supplied.
        let blocked = kind == "missing_tool"
            || (kind == "unsupported" && msg.contains("licence eligibility"));
        (if blocked { "blocked".into() } else { "fail".into() }, v, ms)
    }
}

fn run_remaining(dir: &Path) {
    let fx = dir.join("fixtures");
    let out = dir.join("outputs");
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(out.join("real")).unwrap();
    gen_fixtures(&fx);
    let mut records = Vec::new();
    for (tool, template) in REMAINING_CASES {
        let text = template
            .replace("{{FX}}", &s(&fx))
            .replace("{{OUT}}", &s(&out));
        let args: Value = serde_json::from_str(&text)
            .unwrap_or_else(|e| panic!("embedded case {tool} is invalid JSON: {e}"));
        let has_real = args.get("execute_real").is_some();
        // timelapse/documentary render for real in their only mode;
        // the four non-spec missing-tool tools get a single attempt.
        let plan_mode = if has_real {
            "plan"
        } else if matches!(*tool, "timelapse" | "documentary") {
            "real"
        } else {
            "attempt"
        };
        let (status, detail, ms) = run_attempt(dir, tool, plan_mode, &args, 45);
        // timelapse/documentary claim a rendered file: verify it.
        let mut status = status;
        let mut output_bytes: Option<u64> = None;
        if status == "pass" && !has_real {
            if let Some(o) = args.get("output").and_then(|v| v.as_str()) {
                let b = std::fs::metadata(o).map(|m| m.len()).unwrap_or(0);
                output_bytes = Some(b);
                if b == 0 { status = "fail".into(); }
            }
        }
        println!("{tool:<20} {plan_mode:<5} {status} ({ms} ms)");
        records.push(json!({"tool": tool, "mode": plan_mode, "status": status,
            "elapsed_ms": ms, "output_bytes": output_bytes, "args": args,
            "result_or_error": detail}));
        // Real-render attempt: only on a passing plan, only where
        // the tool exposes the execute_real opt-in.
        if has_real && status == "pass" {
            let mut rargs = args.clone();
            let real_out = out.join("real").join(format!("{tool}.mp4"));
            rargs["execute_real"] = json!(true);
            if rargs.get("source_path").is_none() {
                rargs["source_path"] = json!(s(&fx.join("clip.mp4")));
            }
            rargs["output_path"] = json!(s(&real_out));
            if rargs.get("real_vertical").is_some() {
                rargs["real_vertical"] = json!(false);
                rargs["real_width"] = json!(320);
                rargs["real_height"] = json!(240);
            }
            let (rstatus, rdetail, rms) = run_attempt(dir, tool, "real", &rargs, 90);
            let rbytes = std::fs::metadata(&real_out).map(|m| m.len()).unwrap_or(0);
            let rstatus = if rstatus == "pass" && rbytes == 0 {
                "fail".to_string() // claimed success, no rendered file
            } else { rstatus };
            println!("{tool:<20} real  {rstatus} ({rms} ms, {rbytes} bytes)");
            records.push(json!({"tool": tool, "mode": "real", "status": rstatus,
                "elapsed_ms": rms, "output_bytes": rbytes, "args": rargs,
                "result_or_error": rdetail}));
        }
    }
    // Per-tool rollup: best status across attempts, honestly labelled
    // by mode (pass-real > pass-plan > blocked > fail > timeout).
    let mut tools = Vec::new();
    for (tool, _) in REMAINING_CASES {
        let mine: Vec<&Value> = records.iter().filter(|r| r["tool"] == *tool).collect();
        let verdict = if mine.iter().any(|r| r["mode"] == "real" && r["status"] == "pass") {
            "pass-real"
        } else if mine.iter().any(|r| r["status"] == "pass") {
            "pass-plan"
        } else if mine.iter().any(|r| r["status"] == "blocked") {
            "blocked"
        } else if mine.iter().any(|r| r["status"] == "timeout") {
            "timeout"
        } else {
            "fail"
        };
        tools.push(json!({"tool": tool, "verdict": verdict}));
    }
    let count = |v: &str| tools.iter().filter(|t| t["verdict"] == v).count();
    let doc = json!({
        "runner": "crates/media/src/bin/media_sample.rs run-remaining via unified_media::dispatch_media_tool (child process per attempt, hard timeout)",
        "tools": tools.len(),
        "pass_real": count("pass-real"),
        "pass_plan_only": count("pass-plan"),
        "blocked": count("blocked"),
        "failed": count("fail"),
        "timeout": count("timeout"),
        "verdicts": tools,
        "attempts": records,
    });
    std::fs::write(dir.join("results-remaining.json"),
        serde_json::to_string_pretty(&doc).unwrap()).unwrap();
    println!("tools={} pass-real={} pass-plan-only={} blocked={} failed={} timeout={}",
        doc["tools"], doc["pass_real"], doc["pass_plan_only"],
        doc["blocked"], doc["failed"], doc["timeout"]);
}

// ---------------------------------------------------------------------
// Wave 6 lane G: the 7 tools still blocked after wave 5 (caption,
// loudness, scene-detect, silence-trim, transcribe-cpp,
// transcribe-fast, remotion-render). Legitimate user-local
// dependencies are installed under ~/workspace/toolchains/media-wave6
// (MEDIA_WAVE6_TOOLCHAINS overrides): ffmpeg-skill scripts (MIT),
// a Python venv (PySceneDetect, auto-editor, onnxruntime,
// faster-whisper), Silero VAD ONNX + a torch-free sidecar,
// whisper.cpp built from source + ggml-base model, and a local
// faster-whisper CT2 base model + sidecar. Paths reach Ali Studio
// only through its documented ALI_STUDIO_* env vars / request fields.
// Remotion: no licence eligibility is declared (that is the owner's
// call) and NPM_CONFIG_OFFLINE=true stops the CLI probe from
// downloading anything, so the licence gate decides honestly.
//
// Fixture is real: 8 s clip, red 4 s -> blue 4 s (one true scene
// cut), audio = JFK speech 0-3 s + 2 s silence + JFK speech 3-6 s
// (whisper.cpp's bundled samples/jfk.wav), so scene-detect,
// silence-trim and both transcribers have ground truth to find.
// transcribe-cpp/transcribe-fast run with execute_real=false, which
// in Ali Studio is their only mode: execute_real=true is refused by
// design (named blocker), while the default mode performs the real
// transcription subprocess. That refusal is recorded, not hidden.

fn run_wave6(dir: &Path) {
    let home = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default();
    let tc = PathBuf::from(
        std::env::var("MEDIA_WAVE6_TOOLCHAINS")
            .unwrap_or_else(|_| format!("{home}/workspace/toolchains/media-wave6")),
    );
    let fx = dir.join("fixtures");
    let out = dir.join("outputs");
    let tmp = dir.join("tmp");
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&fx).unwrap();
    std::fs::create_dir_all(&out).unwrap();
    std::fs::create_dir_all(&tmp).unwrap();

    // Documented Ali Studio env resolution for every external tool.
    let set = |k: &str, v: PathBuf| std::env::set_var(k, v);
    set("ALI_STUDIO_FFMPEG_SKILL_DIR", tc.join("ffmpeg-skill"));
    set("ALI_STUDIO_PYTHON", tc.join(if cfg!(windows) { "venv/Scripts/python.exe" } else { "venv/bin/python" }));
    set("ALI_STUDIO_AUTO_EDITOR", tc.join(if cfg!(windows) { "venv/Scripts/auto-editor.exe" } else { "venv/bin/auto-editor" }));
    set("ALI_STUDIO_VAD_SIDECAR", tc.join("sidecars/vad_sidecar.py"));
    set("ALI_STUDIO_VAD_MODEL", tc.join("models/silero_vad.onnx"));
    set("ALI_STUDIO_WHISPER_CPP", tc.join(if cfg!(windows) { "whisper.cpp/build/bin/Release/whisper-cli.exe" } else { "whisper.cpp/build/bin/whisper-cli" }));
    set("ALI_STUDIO_WHISPER_MODEL", tc.join("models/ggml-base.bin"));
    set("ALI_STUDIO_FW_PYTHON", tc.join(if cfg!(windows) { "venv/Scripts/python.exe" } else { "venv/bin/python" }));
    set("ALI_STUDIO_FW_SIDECAR", tc.join("sidecars/transcribe.py"));
    std::env::set_var("TMPDIR", &tmp);
    std::env::set_var("NPM_CONFIG_OFFLINE", "true");

    // --- fixtures ---
    let jfk = tc.join("whisper.cpp/samples/jfk.wav");
    assert!(jfk.is_file(), "jfk.wav fixture missing at {}", jfk.display());
    let ff = |args: &[String]| {
        let st = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y"])
            .args(args)
            .status()
            .expect("ffmpeg is required to generate fixtures");
        assert!(st.success(), "ffmpeg fixture generation failed: {args:?}");
    };
    let voice = fx.join("voice.wav");
    ff(&[
        "-i".into(), s(&jfk),
        "-f".into(), "lavfi".into(), "-i".into(), "anullsrc=r=16000:cl=mono".into(),
        "-filter_complex".into(),
        "[0:a]atrim=0:3,asetpts=PTS-STARTPTS[a1];\
         [1:a]atrim=0:2,asetpts=PTS-STARTPTS[a2];\
         [0:a]atrim=3:6,asetpts=PTS-STARTPTS[a3];\
         [a1][a2][a3]concat=n=3:v=0:a=1[a]".into(),
        "-map".into(), "[a]".into(), "-ar".into(), "16000".into(),
        "-ac".into(), "1".into(), "-c:a".into(), "pcm_s16le".into(), s(&voice),
    ]);
    let clip = fx.join("clip.mp4");
    ff(&[
        "-f".into(), "lavfi".into(), "-i".into(), "color=c=0xaa2222:size=320x240:rate=30:duration=4".into(),
        "-f".into(), "lavfi".into(), "-i".into(), "color=c=0x2244aa:size=320x240:rate=30:duration=4".into(),
        "-i".into(), s(&voice),
        "-filter_complex".into(), "[0:v][1:v]concat=n=2:v=1:a=0[v]".into(),
        "-map".into(), "[v]".into(), "-map".into(), "2:a".into(),
        "-c:v".into(), "libx264".into(), "-pix_fmt".into(), "yuv420p".into(),
        "-c:a".into(), "aac".into(), "-shortest".into(), s(&clip),
    ]);
    std::fs::write(fx.join("subs.srt"),
        "1\n00:00:00,000 --> 00:00:02,500\nHello unified\n\n\
         2\n00:00:05,000 --> 00:00:07,500\nSecond cue\n").unwrap();

    let f = |n: &str| s(&fx.join(n));
    let o = |n: &str| s(&out.join(n));
    // (tool, mode label, args, expected output file, timeout s)
    let cases: Vec<(&str, &str, Value, Option<String>, u64)> = vec![
        ("caption", "mux", json!({"input": f("clip.mp4"), "srt": f("subs.srt"),
            "mode": "mux", "output": o("caption-mux.mp4"), "overwrite": true}),
            Some(o("caption-mux.mp4")), 120),
        ("caption", "burn", json!({"input": f("clip.mp4"), "srt": f("subs.srt"),
            "mode": "burn", "output": o("caption-burn.mp4"), "overwrite": true}),
            Some(o("caption-burn.mp4")), 180),
        ("loudness", "measure", json!({"input": f("clip.mp4"), "measure_only": true}),
            None, 120),
        ("loudness", "normalize", json!({"input": f("clip.mp4"),
            "output": o("loudness.mp4"), "target_lufs": -14.0,
            "true_peak_db": -1.0, "overwrite": true}),
            Some(o("loudness.mp4")), 180),
        ("scene-detect", "attempt", json!({"input": f("clip.mp4"), "threshold": 0.3}),
            None, 180),
        ("silence-trim", "attempt", json!({"input": f("clip.mp4"),
            "output": o("silence-trim.mp4"), "overwrite": true}),
            Some(o("silence-trim.mp4")), 300),
        ("transcribe-cpp", "attempt", json!({"input": f("clip.mp4"),
            "opts": {"binary": s(&tc.join(if cfg!(windows) { "whisper.cpp/build/bin/Release/whisper-cli.exe" } else { "whisper.cpp/build/bin/whisper-cli" })),
                     "model": s(&tc.join("models/ggml-base.bin")),
                     "language": {"Code": "en"}, "split_on_word": true,
                     "threads": 2, "timeout_secs": 300},
            "out_srt": o("transcribe-cpp.srt"), "execute_real": false}),
            Some(o("transcribe-cpp.srt")), 300),
        ("transcribe-fast", "attempt", json!({"input": f("clip.mp4"),
            "model": s(&tc.join("models/faster-whisper-base")), "lang": "en",
            "python": s(&tc.join(if cfg!(windows) { "venv/Scripts/python.exe" } else { "venv/bin/python" })),
            "sidecar": s(&tc.join("sidecars/transcribe.py")),
            "timeout_secs": 300, "out_srt": o("transcribe-fast.srt"),
            "execute_real": false}),
            Some(o("transcribe-fast.srt")), 300),
        // No eligibility declared: the owner's licence call, never
        // fabricated. company_license_key_present=false (no key).
        ("remotion-render", "attempt", json!({"composition":
            {"id": "item1", "width": 320, "height": 240, "fps": 30,
             "duration_in_frames": 60, "codec": "h264", "project_dir": "Sample"},
            "company_license_key_present": false,
            "output": {"MediaFile": o("remotion-render.mp4")},
            "execute_real": false}),
            None, 60),
    ];

    let mut records = Vec::new();
    for (tool, mode, args, expect, timeout) in &cases {
        let (mut status, detail, ms) = run_attempt(dir, tool, mode, args, *timeout);
        let output_bytes = expect.as_ref().map(|p| {
            std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)
        });
        if status == "pass" {
            if let Some(b) = output_bytes {
                if b == 0 { status = "fail".into(); }
            }
        }
        println!("{tool:<18} {mode:<10} {status} ({ms} ms, {:?} bytes)",
            output_bytes);
        records.push(json!({"tool": tool, "mode": mode, "status": status,
            "elapsed_ms": ms, "output_bytes": output_bytes, "args": args,
            "result_or_error": detail}));
    }
    let mut tools = Vec::new();
    for tool in ["caption", "loudness", "scene-detect", "silence-trim",
                 "transcribe-cpp", "transcribe-fast", "remotion-render"] {
        let mine: Vec<&Value> = records.iter().filter(|r| r["tool"] == tool).collect();
        let verdict = if mine.iter().any(|r| r["status"] == "pass") {
            "pass"
        } else if mine.iter().any(|r| r["status"] == "blocked") {
            "blocked"
        } else if mine.iter().any(|r| r["status"] == "timeout") {
            "timeout"
        } else {
            "fail"
        };
        tools.push(json!({"tool": tool, "verdict": verdict}));
    }
    let count = |v: &str| tools.iter().filter(|t| t["verdict"] == v).count();
    let doc = json!({
        "runner": "crates/media/src/bin/media_sample.rs run-wave6 via unified_media::dispatch_media_tool (child process per attempt, hard timeout)",
        "toolchains": s(&tc),
        "tools": tools.len(),
        "pass": count("pass"),
        "blocked": count("blocked"),
        "failed": count("fail"),
        "timeout": count("timeout"),
        "verdicts": tools,
        "attempts": records,
    });
    std::fs::write(dir.join("results-wave6.json"),
        serde_json::to_string_pretty(&doc).unwrap()).unwrap();
    println!("tools={} pass={} blocked={} failed={} timeout={}",
        doc["tools"], doc["pass"], doc["blocked"], doc["failed"], doc["timeout"]);
}

// ---------------------------------------------------------------------
// Wave 7 lane N: native Rust replacements for the four formerly
// Python-dependent tools (caption/loudness/scene-detect/
// silence-trim) + the new ingest tool (user-installed yt-dlp).
// No ALI_STUDIO_* python/script env is set here on purpose: these
// dispatch arms must work with only the system ffmpeg present.
//
// Fixture ground truth (generated below, 9 s, 320x240, 30 fps):
//   video: red 0-3 s -> green 3-6 s -> blue 6-9 s (cuts at 3.0, 6.0)
//   audio: quiet 440 Hz tone 0-3 s, silence 3-5 s, quiet 660 Hz
//          tone 5-9 s (one true silence; loudness far below -14)
//   subs.srt: two English cues.
// Ingest live case uses MDN's CC0 sample video (direct mp4) and a
// user-local yt-dlp passed via MEDIA_WAVE7_YT_DLP / yt_dlp_path;
// when no yt-dlp is available that case is recorded blocked, and
// the missing-binary refusal is always exercised explicitly.

fn run_wave7(dir: &Path) {
    let fx = dir.join("fixtures");
    let out = dir.join("outputs");
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&fx).unwrap();
    std::fs::create_dir_all(&out).unwrap();
    // Prove no Python dependency is being smuggled in via env.
    for k in ["ALI_STUDIO_PYTHON", "ALI_STUDIO_FFMPEG_SKILL_DIR",
              "ALI_STUDIO_AUTO_EDITOR", "ALI_STUDIO_VAD_SIDECAR"] {
        std::env::remove_var(k);
    }

    let ff = |args: &[String]| {
        let st = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y"])
            .args(args)
            .status()
            .expect("ffmpeg is required to generate fixtures");
        assert!(st.success(), "ffmpeg fixture generation failed: {args:?}");
    };
    let clip = fx.join("clip.mp4");
    ff(&[
        "-f".into(), "lavfi".into(), "-i".into(), "color=c=0xaa2222:size=320x240:rate=30:duration=3".into(),
        "-f".into(), "lavfi".into(), "-i".into(), "color=c=0x22aa22:size=320x240:rate=30:duration=3".into(),
        "-f".into(), "lavfi".into(), "-i".into(), "color=c=0x2244aa:size=320x240:rate=30:duration=3".into(),
        "-f".into(), "lavfi".into(), "-i".into(), "sine=frequency=440:duration=3".into(),
        "-f".into(), "lavfi".into(), "-i".into(), "anullsrc=r=44100:cl=mono".into(),
        "-f".into(), "lavfi".into(), "-i".into(), "sine=frequency=660:duration=4".into(),
        "-filter_complex".into(),
        "[0:v][1:v][2:v]concat=n=3:v=1:a=0[v];\
         [3:a]volume=0.05[a1];[4:a]atrim=0:2[a2];[5:a]volume=0.05[a3];\
         [a1][a2][a3]concat=n=3:v=0:a=1[a]".into(),
        "-map".into(), "[v]".into(), "-map".into(), "[a]".into(),
        "-c:v".into(), "libx264".into(), "-pix_fmt".into(), "yuv420p".into(),
        "-c:a".into(), "aac".into(), "-shortest".into(), s(&clip),
    ]);
    std::fs::write(fx.join("subs.srt"),
        "1\n00:00:00,500 --> 00:00:02,500\nHello unified, native captions\n\n\
         2\n00:00:05,500 --> 00:00:08,500\nHello world, native captions\n").unwrap();

    let f = |n: &str| s(&fx.join(n));
    let o = |n: &str| s(&out.join(n));
    let yt_dlp = std::env::var("MEDIA_WAVE7_YT_DLP").ok()
        .filter(|v| !v.trim().is_empty());
    let ingest_dir = o("ingest");
    // MDN interactive-examples CC0 sample (public domain dedication).
    let cc0_url = "https://interactive-examples.mdn.mozilla.net/media/cc0-videos/flower.mp4";

    // (tool, mode label, args, expected output file, timeout s,
    //  expected error kind for refusal cases)
    let mut cases: Vec<(&str, &str, Value, Option<String>, u64, Option<&str>)> = vec![
        ("caption", "ass", json!({"input": f("clip.mp4"), "srt": f("subs.srt"),
            "mode": "ass", "output": o("captions.ass"), "language": "en",
            "overwrite": true}),
            Some(o("captions.ass")), 60, None),
        ("caption", "mux", json!({"input": f("clip.mp4"), "srt": f("subs.srt"),
            "mode": "mux", "output": o("caption-mux.mp4"), "language": "en",
            "overwrite": true}),
            Some(o("caption-mux.mp4")), 120, None),
        ("caption", "burn", json!({"input": f("clip.mp4"), "srt": f("subs.srt"),
            "mode": "burn", "output": o("caption-burn.mp4"), "overwrite": true}),
            Some(o("caption-burn.mp4")), 180, None),
        ("caption", "cues-ass", json!({"mode": "ass", "output": o("cues.ass"),
            "cues": [{"start": 0.0, "end": 2.0, "text": "Cue from JSON array"},
                     {"start_ms": 2500, "end_ms": 4500, "text": "Second caption cue"}],
            "overwrite": true}),
            Some(o("cues.ass")), 60, None),
        ("loudness", "measure", json!({"input": f("clip.mp4"), "measure_only": true}),
            None, 120, None),
        ("loudness", "normalize", json!({"input": f("clip.mp4"),
            "output": o("loudness.mp4"), "target_lufs": -14.0,
            "true_peak_db": -1.0, "overwrite": true}),
            Some(o("loudness.mp4")), 180, None),
        ("loudness", "podcast-preset", json!({"input": f("clip.mp4"),
            "output": o("loudness-podcast.mp4"), "preset": "podcast",
            "overwrite": true}),
            Some(o("loudness-podcast.mp4")), 180, None),
        ("scene-detect", "adaptive", json!({"input": f("clip.mp4"),
            "threshold": 0.3, "output": o("scenes.json"), "overwrite": true}),
            Some(o("scenes.json")), 120, None),
        ("scene-detect", "csv", json!({"input": f("clip.mp4"),
            "output": o("scenes.csv"), "overwrite": true}),
            Some(o("scenes.csv")), 120, None),
        ("silence-trim", "list-only", json!({"input": f("clip.mp4"),
            "list_only": true}),
            None, 120, None),
        ("silence-trim", "trim", json!({"input": f("clip.mp4"),
            "output": o("silence-trim.mp4"), "overwrite": true}),
            Some(o("silence-trim.mp4")), 180, None),
        // Refusal proof: no yt-dlp at the configured path must be a
        // clear missing_tool, never a silent download/bundle.
        ("ingest", "missing-yt-dlp", json!({"url": cc0_url,
            "yt_dlp_path": "/nonexistent/yt-dlp", "mode": "metadata"}),
            None, 60, Some("missing_tool")),
        ("ingest", "cookies-refused", json!({"url": cc0_url,
            "cookies_from_browser": "chrome", "mode": "metadata"}),
            None, 60, Some("unsupported")),
    ];
    match &yt_dlp {
        Some(bin) => {
            cases.push(("ingest", "metadata", json!({"url": cc0_url,
                "yt_dlp_path": bin, "mode": "metadata", "rights_label": "cc0"}),
                None, 180, None));
            cases.push(("ingest", "download", json!({"url": cc0_url,
                "yt_dlp_path": bin, "mode": "both", "format": "mp4",
                "output_dir": ingest_dir, "rights_label": "cc0",
                "thumbnail": false, "subtitles": false}),
                None, 300, None));
            // Second run: download-archive idempotency.
            cases.push(("ingest", "download-again-archived", json!({"url": cc0_url,
                "yt_dlp_path": bin, "mode": "download", "format": "mp4",
                "output_dir": ingest_dir, "rights_label": "cc0"}),
                None, 300, None));
        }
        None => {
            // No user-installed yt-dlp supplied: record honestly as
            // blocked via the tool's own missing_tool refusal
            // (PATH lookup), not as a pass.
            cases.push(("ingest", "metadata-no-ytdlp", json!({"url": cc0_url,
                "mode": "metadata", "rights_label": "cc0"}),
                None, 60, Some("missing_tool")));
        }
    }

    let mut records = Vec::new();
    for (tool, mode, args, expect, timeout, expect_err) in &cases {
        let (mut status, detail, ms) = run_attempt(dir, tool, mode, args, *timeout);
        let output_bytes = expect.as_ref().map(|p| {
            std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)
        });
        // Ground-truth checks on top of ok/non-empty.
        let mut checks: Vec<Value> = Vec::new();
        let okv = &detail["ok"];
        let was_pass = status == "pass";
        let mut check_failed = false;
        let mut check = |name: &str, pass: bool, checks: &mut Vec<Value>| {
            checks.push(json!({"check": name, "pass": pass}));
            if !pass {
                check_failed = true;
            }
        };
        if was_pass {
            match (*tool, *mode) {
                ("caption", "ass") | ("caption", "cues-ass") => {
                    let ass = std::fs::read_to_string(expect.as_ref().unwrap())
                        .unwrap_or_default();
                    check("ass has Dialogue lines", ass.matches("Dialogue:").count() >= 2, &mut checks);
                    check("rtl detected", okv["rtl_detected"] == true, &mut checks);
                }
                ("caption", "mux") => {
                    check("subtitle stream present", okv["probe"]["has_subtitle"] == true, &mut checks);
                    check("verified", okv["verified"] == true, &mut checks);
                }
                ("caption", "burn") => {
                    check("verified", okv["verified"] == true, &mut checks);
                    check("ass sidecar written",
                          std::path::Path::new(okv["ass_output"].as_str().unwrap_or("")).is_file(),
                          &mut checks);
                }
                ("loudness", "measure") => {
                    let i = okv["measured"]["integrated_lufs"].as_f64().unwrap_or(0.0);
                    check("quiet fixture measures below -20 LUFS", i < -20.0, &mut checks);
                }
                ("loudness", "normalize") => {
                    let i = okv["measured"]["integrated_lufs"].as_f64().unwrap_or(0.0);
                    check("output within 1 LU of -14", (i + 14.0).abs() <= 1.0, &mut checks);
                    check("verified", okv["verified"] == true, &mut checks);
                }
                ("loudness", "podcast-preset") => {
                    let i = okv["measured"]["integrated_lufs"].as_f64().unwrap_or(0.0);
                    check("output within 1 LU of -16", (i + 16.0).abs() <= 1.0, &mut checks);
                }
                ("scene-detect", "adaptive") => {
                    let cuts = okv["cuts"].as_array().cloned().unwrap_or_default();
                    let times: Vec<f64> = cuts.iter()
                        .filter_map(|c| c["time"].as_f64()).collect();
                    check("exactly 3 scenes", okv["scene_count"] == 3, &mut checks);
                    check("cuts at 3.0 and 6.0 (+/-0.15)",
                          times.len() == 2
                              && (times[0] - 3.0).abs() <= 0.15
                              && (times[1] - 6.0).abs() <= 0.15,
                          &mut checks);
                }
                ("silence-trim", "list-only") => {
                    let sil = okv["silences"].as_array().cloned().unwrap_or_default();
                    check("one silence ~3-5s",
                          sil.len() == 1
                              && (sil[0]["start"].as_f64().unwrap_or(0.0) - 3.0).abs() <= 0.3
                              && (sil[0]["end"].as_f64().unwrap_or(0.0) - 5.0).abs() <= 0.3,
                          &mut checks);
                }
                ("silence-trim", "trim") => {
                    let d = okv["output_duration_s"].as_f64().unwrap_or(0.0);
                    // 9 s - 2 s silence + 2x0.1 pad = ~7.2 s.
                    check("trimmed to ~7.2s", (d - 7.2).abs() <= 0.4, &mut checks);
                    check("verified", okv["verified"] == true, &mut checks);
                }
                ("ingest", "metadata") => {
                    check("metadata has title/id",
                          okv["metadata"]["title"].is_string()
                              || okv["metadata"]["id"].is_string(),
                          &mut checks);
                }
                ("ingest", "download") => {
                    let files = okv["downloaded_files"].as_array().cloned().unwrap_or_default();
                    check("file downloaded non-empty",
                          files.iter().any(|x| x["bytes"].as_u64().unwrap_or(0) > 0),
                          &mut checks);
                    check("receipt written",
                          std::path::Path::new(okv["receipt"].as_str().unwrap_or("")).is_file(),
                          &mut checks);
                    check("rights label recorded", okv["rights_label"] == "cc0", &mut checks);
                }
                ("ingest", "download-again-archived") => {
                    check("archive makes re-run a no-op",
                          okv["already_archived"] == true, &mut checks);
                }
                _ => {}
            }
            if let Some(b) = output_bytes {
                if b == 0 {
                    status = "fail".into();
                }
            }
        }
        if check_failed && status == "pass" {
            status = "fail".into();
        }
        // Expected-refusal cases pass when the refusal is exact.
        if let Some(kind) = expect_err {
            let got = detail["error"]["kind"].as_str().unwrap_or("");
            status = if got == *kind { "pass-refusal".into() } else { "fail".into() };
            checks.push(json!({"check": format!("refuses with kind={kind}"),
                               "pass": got == *kind, "got": got}));
        }
        println!("{tool:<16} {mode:<24} {status} ({ms} ms, {:?} bytes)",
            output_bytes);
        records.push(json!({"tool": tool, "mode": mode, "status": status,
            "elapsed_ms": ms, "output_bytes": output_bytes, "args": args,
            "checks": checks, "result_or_error": detail}));
    }
    let count = |v: &str| records.iter().filter(|r| r["status"] == v).count();
    let doc = json!({
        "runner": "crates/media/src/bin/media_sample.rs run-wave7 via unified_media::dispatch_media_tool (child process per attempt, hard timeout; no ALI_STUDIO_* python env)",
        "fixture": "9s 320x240 30fps red->green->blue (cuts 3.0/6.0), quiet tone 0-3s + silence 3-5s + quiet tone 5-9s, en+fa SRT",
        "yt_dlp_supplied": yt_dlp,
        "attempts_total": records.len(),
        "pass": count("pass"),
        "pass_refusal": count("pass-refusal"),
        "blocked": count("blocked"),
        "failed": count("fail"),
        "timeout": count("timeout"),
        "attempts": records,
    });
    std::fs::write(dir.join("results-wave7.json"),
        serde_json::to_string_pretty(&doc).unwrap()).unwrap();
    println!("attempts={} pass={} pass-refusal={} blocked={} failed={} timeout={}",
        doc["attempts_total"], doc["pass"], doc["pass_refusal"],
        doc["blocked"], doc["failed"], doc["timeout"]);
}
