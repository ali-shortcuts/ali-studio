//! 3D round integration: OBJ + glTF + extruded text + cube renders
//! through the public API, real ffmpeg-verified MP4s and PNGs.

use ali_studio::scene3d::{render_3d, Scene3dRequest};

fn req(json: serde_json::Value) -> Scene3dRequest {
    serde_json::from_value(json).unwrap()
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
fn scene3d_end_to_end() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let dir = std::env::temp_dir().join(format!("ali-studio-3d-it-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // OBJ pyramid with material colours.
    std::fs::write(
        dir.join("pyramid.mtl"),
        "newmtl gold\nKd 0.9 0.7 0.2\nnewmtl teal\nKd 0.1 0.6 0.6\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("pyramid.obj"),
        "mtllib pyramid.mtl\n\
         v -1 0 1\nv 1 0 1\nv 1 0 -1\nv -1 0 -1\nv 0 1.6 0\n\
         usemtl gold\nf 1 2 5\nf 2 3 5\n\
         usemtl teal\nf 3 4 5\nf 4 1 5\nf 4 3 2 1\n",
    )
    .unwrap();
    let obj_out = dir.join("pyramid.mp4");
    let r = render_3d(&req(serde_json::json!({
        "action": "obj",
        "source": dir.join("pyramid.obj").to_string_lossy(),
        "output": obj_out.to_string_lossy(),
        "width": 640, "height": 360, "fps": 30, "duration_ms": 2000,
        "shading": "lambert"
    })))
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.triangles, 6);
    assert!((r.measured_ms.unwrap() as i64 - 2000).abs() <= 150);

    // Extruded Persian text, orbit + shadow, PNG still.
    let text_out = dir.join("text.png");
    let r = render_3d(&req(serde_json::json!({
        "action": "text", "text": "علی",
        "output": text_out.to_string_lossy(),
        "width": 640, "height": 360, "at_ms": 0,
        "orbit": false, "azimuth_deg": -25.0, "color": "#ffb020"
    })))
    .unwrap();
    assert!(r.verified);
    assert!(r.triangles > 50);

    // Cube spin MP4 with camera keyframes.
    let cube_out = dir.join("cube.mp4");
    let r = render_3d(&req(serde_json::json!({
        "action": "cube",
        "output": cube_out.to_string_lossy(),
        "width": 640, "height": 360, "fps": 30, "duration_ms": 1500,
        "spin_deg_per_sec": 120.0, "wireframe": true,
        "camera_keys": [
            {"at_ms": 0, "azimuth_deg": -40.0, "elevation_deg": 10.0},
            {"at_ms": 1500, "azimuth_deg": 40.0, "elevation_deg": 35.0}
        ]
    })))
    .unwrap();
    assert!(r.verified, "{r:?}");

    // Refusals are named, never faked.
    let bad = render_3d(&req(serde_json::json!({
        "action": "obj", "source": dir.join("missing.obj").to_string_lossy(),
        "output": dir.join("x.mp4").to_string_lossy()
    })));
    assert_eq!(bad.unwrap_err().mcp_kind(), "input");
    let bad = render_3d(&req(serde_json::json!({
        "action": "nope", "output": dir.join("x.mp4").to_string_lossy()
    })));
    assert_eq!(bad.unwrap_err().mcp_kind(), "input");
}
