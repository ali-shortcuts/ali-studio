//! Real-render round 4: remaining renderable shapes wired via
//! shared `execute_generic` (baocut caller clips, gsap caller
//! frames), lossless-cut via dedicated stream-copy renderer
//! (no re-encode/loudnorm), blocked shapes refuse execute_real
//! with named blocker, plan mode unchanged. All through the
//! shape catalog dispatch the GUI uses.

use ali_studio::rust_form::catalog::{run_shape, SHAPE_CATALOG};
use std::path::PathBuf;
use std::process::Command;

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "ali-studio-real-render4-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn ffmpeg(args: &[&str]) {
    let st = Command::new("ffmpeg").args(args).status().unwrap();
    assert!(st.success(), "ffmpeg {args:?}");
}

// Bare CI runners have no ffmpeg/ffprobe: these are real-render
// integration tests, so skip gracefully there instead of failing
// on a missing external engine. Set UNIFIED_REQUIRE_FFMPEG=1 to
// force-run (and fail honestly) where the engines must exist.
fn ffmpeg_tools_available() -> bool {
    if std::env::var("UNIFIED_REQUIRE_FFMPEG").is_ok_and(|v| v == "1") {
        return true;
    }
    ["ffmpeg", "ffprobe"].iter().all(|tool| {
        std::process::Command::new(tool)
            .arg("-version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    })
}

#[test]
fn real_render4_clips_frames_streamcopy_and_refusals() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    assert_eq!(SHAPE_CATALOG.len(), 82);
    assert_eq!(
        SHAPE_CATALOG.iter().filter(|s| s.real_capable).count(),
        73
    );

    let d = dir("all");
    // Synthetic 8 s source with tone + two caller frames.
    let src = d.join("src.mp4");
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i", "color=c=red:size=640x360:rate=30:duration=8",
        "-f", "lavfi", "-i", "sine=frequency=440:duration=8",
        "-c:v", "libx264", "-g", "60", "-keyint_min", "60",
        "-sc_threshold", "0", "-pix_fmt", "yuv420p", "-c:a", "aac",
        "-shortest", src.to_str().unwrap(),
    ]);
    for (name, colour) in [("f1.png", "red"), ("f2.png", "blue")] {
        ffmpeg(&[
            "-y", "-v", "error", "-f", "lavfi",
            "-i", &format!("color=c={colour}:size=640x360"),
            "-frames:v", "1", d.join(name).to_str().unwrap(),
        ]);
    }
    let src_s = src.to_string_lossy().into_owned();

    // baocut: plan spec + caller clips rendered for real.
    let baocut = serde_json::json!({
        "scope": "cut the talking head, add subtitles, export MP4",
        "source_duration_ms": 10000,
        "words": [
            {"text": "hello", "range": {"start_ms": 0, "end_ms": 1000}, "is_filler": false, "is_restart": false},
            {"text": "world", "range": {"start_ms": 4000, "end_ms": 5000}, "is_filler": false, "is_restart": false}
        ],
        "subtitles": [{"range": {"start_ms": 0, "end_ms": 5000}, "text": "hello world", "track": "Original"}],
        "cut_ops": ["RemoveFillers"],
        "style_bundles": [{"contract": "Baocut1", "seekable": true, "assets_vendored": true}],
        "template": "Explainer",
        "review_approved": true,
        "export_kinds": ["Mp4"],
        "receipt": {"frames_checked": [0, 30], "checks": [["duration", true]], "needs_human": []},
        "execute_real": true,
        "real_clips": [{"source": src_s, "start_ms": 0, "end_ms": 2000},
                       {"source": src_s, "start_ms": 4000, "end_ms": 6000}],
        "output_path": d.join("baocut.mp4").to_string_lossy(),
        "work_dir": d.to_string_lossy()
    });
    let r = run_shape("baocut", baocut.clone()).unwrap();
    let o = &r["real_output"];
    assert_eq!(o["verified"], true, "{r}");
    assert_eq!((o["width"].as_u64(), o["height"].as_u64()), (Some(640), Some(360)));
    let dur = o["duration_ms"].as_u64().unwrap();
    assert!((dur as i64 - 4000).abs() <= 350, "duration {dur}");
    let l = o["loudness_lufs"].as_f64().expect("loudness measured");
    assert!((l + 14.0).abs() <= 2.5, "loudness {l}");

    // Plan mode unchanged: no real_output.
    let mut plan = baocut.clone();
    plan["execute_real"] = serde_json::json!(false);
    let r = run_shape("baocut", plan).unwrap();
    assert!(r["real_output"].is_null(), "{r}");

    // execute_real without caller media refuses input, never faked.
    let mut bad = baocut.clone();
    bad["real_clips"] = serde_json::json!([]);
    let e = run_shape("baocut", bad).unwrap_err();
    assert_eq!(e.mcp_kind(), "input");

    // gsap-timeline: caller frames rendered for real.
    let gsap = serde_json::json!({
        "brief": "title rises in", "fps": 30.0, "frames_checked": 3,
        "height": 360, "width": 640, "labels": [], "out_path": "out/gsap.mp4",
        "sample": [{"frame": 15, "property": "y"}],
        "tweens": [{"at_s": 0.0, "duration_ms": 1000.0, "ease": "power2.out",
                    "from": 100.0, "property": "y", "to": 0.0}],
        "execute_real": true,
        "real_frames": [
            {"path": d.join("f1.png").to_string_lossy(), "duration_ms": 1000},
            {"path": d.join("f2.png").to_string_lossy(), "duration_ms": 1000}
        ],
        "output_path": d.join("gsap.mp4").to_string_lossy(),
        "work_dir": d.to_string_lossy()
    });
    let r = run_shape("gsap-timeline", gsap).unwrap();
    let o = &r["real_output"];
    assert_eq!(o["verified"], true, "{r}");
    let dur = o["duration_ms"].as_u64().unwrap();
    assert!((dur as i64 - 2000).abs() <= 350, "duration {dur}");

    // lossless-cut: stream-copy keep ranges, no re-encode.
    let lossless = serde_json::json!({
        "source": src_s, "source_duration_ms": 8000,
        "keyframes_ms": [0, 2000, 4000, 6000, 8000],
        "segments": [
            {"name": "keep1", "start_ms": 0, "end_ms": 2000, "keep": true},
            {"name": "drop", "start_ms": 2000, "end_ms": 4000, "keep": false},
            {"name": "keep2", "start_ms": 4000, "end_ms": 6000, "keep": true}
        ],
        "overshoot_tolerance_ms": 500, "mode": "stream_copy",
        "measured_durations_ms": [2000, 2000],
        "execute_real": true,
        "output_path": d.join("lossless.mp4").to_string_lossy(),
        "work_dir": d.to_string_lossy()
    });
    let r = run_shape("lossless-cut", lossless).unwrap();
    let o = &r["real_output"];
    assert_eq!(o["verified"], true, "{r}");
    assert_eq!((o["width"].as_u64(), o["height"].as_u64()), (Some(640), Some(360)));
    let dur = o["duration_ms"].as_u64().unwrap();
    assert!((dur as i64 - 4000).abs() <= 700, "stream-copy duration {dur}");

    // Blocked shape refuses execute_real with named blocker.
    let e = run_shape(
        "resolve-adapter",
        serde_json::json!({"tool": "timeline", "action": "list", "execute_real": true}),
    )
    .unwrap_err();
    assert_eq!(e.mcp_kind(), "unsupported");
    assert!(e.to_string().contains("external app"), "{e}");
}
