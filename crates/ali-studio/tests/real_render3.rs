//! Real-render round 3: animation frame sequences -> MP4
//! (pencil2d caller PNG frames + caller audio, loudnorm -14),
//! timeline transitions via xfade (opencut wipe overlap shortens
//! output to the planned rendered duration), honest refusal
//! without caller media, plan mode unchanged.

use ali_studio::rust_form::opencut::{run_opencut, OpenCutRequest};
use ali_studio::rust_form::pencil2d::{run_pencil2d, Pencil2dRequest};
use std::path::PathBuf;
use std::process::Command;

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "ali-studio-real-render3-{tag}-{}-{}",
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
fn real_render3_frames_and_xfade_transition() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("all");
    // Two caller animation frames + caller audio tone.
    for (name, colour) in [("f1.png", "red"), ("f2.png", "blue")] {
        ffmpeg(&[
            "-y", "-v", "error", "-f", "lavfi",
            "-i", &format!("color=c={colour}:size=640x360"),
            "-frames:v", "1", d.join(name).to_str().unwrap(),
        ]);
    }
    ffmpeg(&[
        "-y", "-v", "error", "-f", "lavfi",
        "-i", "sine=frequency=440:duration=2",
        d.join("tone.wav").to_str().unwrap(),
    ]);
    let f1 = d.join("f1.png").to_string_lossy().into_owned();
    let f2 = d.join("f2.png").to_string_lossy().into_owned();

    // pencil2d: 24 frames @12fps = 2000 ms plan; real_frames render it.
    let spec = serde_json::json!({
        "fps": 12, "camera_field": [640, 360],
        "drawing_layers": [{"name": "bg", "kind": "bitmap", "visible": true,
            "keyframes": [{"start_frame": 0, "exposure": 24, "path": "f1.png"}]}],
        "review_score": 9, "preset": "camera-field", "format": "mp4",
        "execute_real": true,
        "real_frames": [{"path": f1, "duration_ms": 1000},
                        {"path": f2, "duration_ms": 1000}],
        "audio_path": d.join("tone.wav").to_string_lossy(),
        "output_path": d.join("pencil2d.mp4").to_string_lossy()
    });
    let req: Pencil2dRequest = serde_json::from_value(spec.clone()).unwrap();
    let r = run_pencil2d(req).unwrap();
    let o = r.real_output.expect("real output");
    assert!(o.verified, "{o:?}");
    assert_eq!((o.width, o.height), (640, 360));
    assert!((o.duration_ms as i64 - 2000).abs() <= 350, "{o:?}");
    let l = o.loudness_lufs.expect("loudness measured");
    assert!((l + 14.0).abs() <= 2.5, "loudness {l}");

    // Plan mode unchanged: no real_output, caller measured delivers.
    let mut plan_spec = spec.clone();
    plan_spec["execute_real"] = serde_json::json!(false);
    plan_spec["measured_ms"] = serde_json::json!(2000);
    let req: Pencil2dRequest = serde_json::from_value(plan_spec).unwrap();
    assert!(run_pencil2d(req).unwrap().real_output.is_none());

    // execute_real without caller media refuses input (never faked).
    let mut bad = spec.clone();
    bad["real_frames"] = serde_json::json!([]);
    bad["audio_path"] = serde_json::Value::Null;
    let req: Pencil2dRequest = serde_json::from_value(bad).unwrap();
    assert_eq!(run_pencil2d(req).unwrap_err().mcp_kind(), "input");

    // opencut wipe transition: 2x2000 ms clips, 500 ms wipe overlap
    // renders via xfade to the planned 3500 ms (not 4000 concat).
    for (name, src) in [("a.mp4", "testsrc"), ("b.mp4", "testsrc2")] {
        ffmpeg(&[
            "-y", "-v", "error", "-f", "lavfi",
            "-i", &format!("{src}=duration=4:size=640x360:rate=30"),
            "-f", "lavfi", "-i", "sine=frequency=440:duration=4",
            "-shortest", "-c:v", "libx264", "-pix_fmt", "yuv420p",
            "-c:a", "aac", d.join(name).to_str().unwrap(),
        ]);
    }
    let req: OpenCutRequest = serde_json::from_value(serde_json::json!({
        "name": "oc",
        "clips": [
            {"id": "c1", "source": d.join("a.mp4").to_string_lossy(),
             "start_ms": 0, "end_ms": 2000},
            {"id": "c2", "source": d.join("b.mp4").to_string_lossy(),
             "start_ms": 2000, "end_ms": 4000, "source_in_ms": 0}],
        "transitions": [{"from": "c1", "to": "c2", "kind": "wipe",
                         "duration_ms": 500}],
        "review_score": 9, "preset": "reels",
        "execute_real": true,
        "output_path": d.join("opencut.mp4").to_string_lossy()
    }))
    .unwrap();
    let r = run_opencut(req).unwrap();
    let o = r.real_output.expect("real output");
    assert!(o.verified, "{o:?}");
    assert_eq!((o.width, o.height), (1080, 1920));
    assert!((o.duration_ms as i64 - 3500).abs() <= 350, "{o:?}");
    assert_eq!(r.rendered_duration_ms, 3500);
}
