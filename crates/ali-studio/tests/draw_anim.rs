//! Multi-round A integration: drawing -> PNG sequence -> MP4 and
//! through an existing animation shape (pencil2d execute_real).
use ali_studio::draw_anim::{demo_project, run_draw, DrawRequest};

fn tmp(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("ali-draw-it-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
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
fn draw_render_and_shape_render() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let dir = tmp("render");
    let out = dir.join("draw.mp4");
    let req = DrawRequest {
        action: "render".into(),
        project: Some(demo_project()),
        output: out.to_string_lossy().into_owned(),
        frames_dir: dir.join("frames").to_string_lossy().into_owned(),
        keep_frames: true,
        ..Default::default()
    };
    let r = run_draw(&req).unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.frames, 24);
    assert_eq!(r.frame_files.len(), 24);
    let dur = r.duration_ms.unwrap();
    assert!(dur.abs_diff(2000) <= 350, "duration {dur}");

    // Same frames through the pencil2d animation shape.
    let out2 = dir.join("draw-pencil.mp4");
    let req = DrawRequest {
        action: "shape-render".into(),
        project: Some(demo_project()),
        output: out2.to_string_lossy().into_owned(),
        frames_dir: dir.join("frames2").to_string_lossy().into_owned(),
        shape: "pencil2d".into(),
        shape_spec: Some(serde_json::json!({
            "review_score": 9,
            "preset": "camera-field",
            "fps": 12,
            "camera_field": [960, 540]
        })),
        keep_frames: true,
        ..Default::default()
    };
    let r = run_draw(&req).unwrap();
    assert_eq!(r.shape, "pencil2d");
    assert!(r.verified, "{r:?}");
    assert!(out2.is_file());

    // Non-animation shape refused by name.
    let req = DrawRequest {
        action: "shape-render".into(),
        project: Some(demo_project()),
        output: dir.join("x.mp4").to_string_lossy().into_owned(),
        shape: "shorts".into(),
        ..Default::default()
    };
    let err = run_draw(&req).unwrap_err();
    assert_eq!(err.mcp_kind(), "input");
    assert!(err.message().contains("not an animation shape"), "{err}");
    // Uncompressed PNG frames are large; do not fill /tmp.
    let _ = std::fs::remove_dir_all(&dir);
}
