//! Capture round integration: animated WebP export verified by
//! container parse, capture consent refusal, device probe, OBS
//! execute_real refusals. Real screen capture is proven by the
//! Xvfb demo (work/capture/demo/run_demo.sh), not assumed here.

use ali_studio::capture::{capture_plan, list_capture_devices, run_capture, CaptureRequest};
use ali_studio::tools::export::{parse_webp_animation, run_export, ExportRequest};
use std::path::PathBuf;
use std::process::Command;

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ali-studio-capture-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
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
fn webp_export_and_capture_refusals() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("webp");
    let src = d.join("src.mp4");
    let st = Command::new("ffmpeg")
        .args([
            "-y", "-v", "error",
            "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=30:duration=2",
            "-f", "lavfi", "-i", "sine=frequency=440:duration=2",
            "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac",
            "-shortest", src.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(st.success());

    let out = d.join("anim.webp");
    let r = run_export(&ExportRequest {
        input: src.clone(),
        output: out.clone(),
        preset: "webp".into(),
        fit: "pad".into(),
        allow_long: false,
        overwrite: true,
        timeout_secs: 60,
        ffmpeg_skill_dir: PathBuf::from("/nonexistent"),
    })
    .unwrap();
    assert!(r.verified);
    assert_eq!((r.width, r.height), (640, 360));
    let info = parse_webp_animation(&std::fs::read(&out).unwrap()).unwrap();
    assert_eq!((info.width, info.height), (640, 360));
    assert!(info.frames >= 25, "frames {}", info.frames);
    assert!((info.duration_ms as i64 - 2000).abs() <= 500);

    // Mislabelled webp output refused.
    let bad = run_export(&ExportRequest {
        input: src,
        output: d.join("anim.gif"),
        preset: "webp".into(),
        fit: "pad".into(),
        allow_long: false,
        overwrite: true,
        timeout_secs: 60,
        ffmpeg_skill_dir: PathBuf::from("/nonexistent"),
    });
    assert_eq!(bad.unwrap_err().mcp_kind(), "input");

    // Capture without consent refuses and writes nothing.
    let rec = d.join("rec.mkv");
    let req = CaptureRequest {
        kind: "screen".into(),
        device: Some(":99".into()),
        audio_device: None,
        width: Some(1280),
        height: Some(720),
        fps: 30,
        duration_ms: 2000,
        output: rec.to_string_lossy().into_owned(),
        consent: false,
    };
    let argv = capture_plan(&req).unwrap();
    assert!(argv.iter().any(|a| a == "x11grab" || a == "gdigrab" || a == "avfoundation"));
    let e = run_capture(&req, None).unwrap_err();
    assert_eq!(e.mcp_kind(), "input");
    assert!(!rec.exists());

    // Device probe parses this ffmpeg build.
    let probe = list_capture_devices().unwrap();
    assert!(!probe.backends.is_empty(), "backends {:?}", probe.backends);
    assert!(!probe.devices.is_empty());
}
