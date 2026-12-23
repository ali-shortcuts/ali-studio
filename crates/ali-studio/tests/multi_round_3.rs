//! Multi-round-3 integration: Round G point tracker (NCC
//! track/attach/stabilise), Round H object removal (temporal
//! + diffusion inpaint, tracked mask, delogo), Round I
//! green-screen studio (key/blur-bg/matte/sample/transparent)
//! — rendered for real on synthetic media, pixel-checked.

use ali_studio::greenscreen::{run_greenscreen, GreenscreenRequest};
use ali_studio::inpaint::{run_inpaint, InpaintRequest};
use ali_studio::tracker::{run_tracker, TrackerRequest};
use std::path::{Path, PathBuf};
use std::process::Command;

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ali-studio-mr3-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn ffmpeg(args: &[&str]) {
    let out = Command::new("ffmpeg").args(args).output().unwrap();
    assert!(
        out.status.success(),
        "ffmpeg {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn pixel(path: &Path, x: u32, y: u32, at_s: f64) -> [u8; 3] {
    let out = Command::new("ffmpeg")
        .args([
            "-v", "error",
            "-ss", &format!("{at_s:.2}"),
            "-i", &path.to_string_lossy(),
            "-frames:v", "1",
            "-vf", &format!("crop=2:2:{}:{},format=rgb24", x.min(318), y.min(178)),
            "-f", "rawvideo", "-pix_fmt", "rgb24", "pipe:1",
        ])
        .output()
        .unwrap();
    assert!(out.stdout.len() >= 3, "pixel decode {} ", path.display());
    [out.stdout[0], out.stdout[1], out.stdout[2]]
}

fn req<T: serde::de::DeserializeOwned>(v: serde_json::Value) -> T {
    serde_json::from_value(v).unwrap()
}

/// Gray bg, white textured box moving right 40px/s, 320x180, 3s.
fn moving_box(d: &Path) -> PathBuf {
    let src = d.join("moving.mp4");
    let patch = d.join("patch.png");
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i", "color=c=0x808080:size=40x40",
        "-vf", "noise=alls=90", "-frames:v", "1",
        &patch.to_string_lossy(),
    ]);
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i", "color=c=0x404040:size=320x180:rate=10:duration=3",
        "-loop", "1", "-i", &patch.to_string_lossy(),
        "-f", "lavfi", "-i", "sine=frequency=440:duration=3",
        "-filter_complex", "[0:v][1:v]overlay=x='20+40*t':y=70:shortest=1[v]",
        "-map", "[v]", "-map", "2:a",
        "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest",
        &src.to_string_lossy(),
    ]);
    src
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
fn tracker_end_to_end() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("tracker");
    let src = moving_box(&d);
    // Box centre at t=0: (40, 90) -> normalised (0.125, 0.5).
    let r: ali_studio::tracker::TrackerResult = run_tracker(&req::<TrackerRequest>(serde_json::json!({
        "action": "track",
        "source": src.to_string_lossy(),
        "points": [{"x": 0.125, "y": 0.5}],
        "patch": 31,
        "search_radius": 24,
    })))
    .unwrap();
    assert!(r.verified && r.frames >= 28, "{r:?}");
    let first = r.samples.first().unwrap().points[0];
    let last = r.samples.last().unwrap().points[0];
    // Box moves 40px/s for ~2.9s on 320 wide: dx ~ +0.36.
    assert!(last.x - first.x > 0.25, "moved {} -> {}", first.x, last.x);
    assert!((last.y - 0.5).abs() < 0.05, "y {}", last.y);
    assert!(r.mean_confidence > 0.7, "conf {}", r.mean_confidence);

    // Attach text + marker follows the box.
    let out = d.join("attach.mp4");
    let r = run_tracker(&req::<TrackerRequest>(serde_json::json!({
        "action": "attach",
        "source": src.to_string_lossy(),
        "output": out.to_string_lossy(),
        "points": [{"x": 0.125, "y": 0.5}],
        "text": "علی",
        "marker": true,
        "color": "FFE600",
    })))
    .unwrap();
    assert!(r.verified && out.is_file(), "{r:?}");

    // Stabilise by track.
    let out = d.join("stab.mp4");
    let r = run_tracker(&req::<TrackerRequest>(serde_json::json!({
        "action": "stabilise",
        "source": src.to_string_lossy(),
        "output": out.to_string_lossy(),
        "points": [{"x": 0.125, "y": 0.5}],
        "smooth": 0.9,
        "zoom": 1.2,
    })))
    .unwrap();
    assert!(r.verified && out.is_file(), "{r:?}");

    // Refusals named.
    let err = run_tracker(&req::<TrackerRequest>(serde_json::json!({
        "action": "track",
        "source": src.to_string_lossy(),
        "points": [],
    })))
    .unwrap_err();
    assert_eq!(err.mcp_kind(), "input");
}

#[test]
fn inpaint_end_to_end() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("inpaint");
    let src = moving_box(&d);
    // Remove the moving box: mask follows tracked point,
    // temporal fill reveals the gray background.
    let out = d.join("removed.mp4");
    let r = run_inpaint(&req::<InpaintRequest>(serde_json::json!({
        "action": "remove",
        "source": src.to_string_lossy(),
        "output": out.to_string_lossy(),
        "mask_kind": "rect",
        "mask_x": 0.05, "mask_y": 0.36, "mask_w": 0.16, "mask_h": 0.28,
        "point": {"x": 0.125, "y": 0.5},
        "method": "auto",
        "feather": 3,
    })))
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert!(r.temporal_percent > 50.0, "temporal {}", r.temporal_percent);
    // At t=1.5 the box centre is ~(100,90); after removal it
    // should be background gray, not white.
    let px = pixel(&out, 100, 90, 1.5);
    assert!((px[0] as i32 - 64).abs() < 25, "box removed to gray bg, pixel {px:?}");

    // Static logo delogo at full res.
    let logo = d.join("logo.mp4");
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i", "gradients=size=320x180:rate=10:duration=2:c0=0x204060:c1=0x6080a0",
        "-vf", "drawbox=x=240:y=20:w=60:h=30:color=white:t=fill",
        "-c:v", "libx264", "-pix_fmt", "yuv420p",
        &logo.to_string_lossy(),
    ]);
    let out = d.join("delogo.mp4");
    let r = run_inpaint(&req::<InpaintRequest>(serde_json::json!({
        "action": "delogo",
        "source": logo.to_string_lossy(),
        "output": out.to_string_lossy(),
        "mask_x": 0.75, "mask_y": 0.11, "mask_w": 0.1875, "mask_h": 0.167,
    })))
    .unwrap();
    assert!(r.verified, "{r:?}");
    let px = pixel(&out, 270, 35, 1.0);
    assert!(px[0] < 200, "logo interpolated, pixel {px:?}");

    // Wire: thin white line across, patch fill.
    let wire = d.join("wire.mp4");
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i", "color=c=0x306090:size=320x180:rate=10:duration=1",
        "-vf", "drawbox=x=0:y=88:w=320:h=3:color=white:t=fill",
        "-c:v", "libx264", "-pix_fmt", "yuv420p",
        &wire.to_string_lossy(),
    ]);
    let out = d.join("wire-out.mp4");
    let r = run_inpaint(&req::<InpaintRequest>(serde_json::json!({
        "action": "wire",
        "source": wire.to_string_lossy(),
        "output": out.to_string_lossy(),
        "mask_kind": "rect",
        "mask_x": 0.0, "mask_y": 0.48, "mask_w": 1.0, "mask_h": 0.04,
        "method": "patch",
        "feather": 1,
    })))
    .unwrap();
    assert!(r.verified, "{r:?}");
    let px = pixel(&out, 160, 89, 0.5);
    assert!(px[2] > px[0] + 20, "wire filled with bg blue, pixel {px:?}");
}

#[test]
fn greenscreen_end_to_end() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("greenscreen");
    // Green screen, gray subject with green fringe edge.
    let src = d.join("green.mp4");
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i", "color=c=0x00ff00:size=320x180:rate=10:duration=2",
        "-f", "lavfi", "-i", "sine=frequency=330:duration=2",
        "-vf", "drawbox=x=110:y=40:w=100:h=100:color=0x808080:t=fill,drawbox=x=108:y=40:w=2:h=100:color=0x80c060:t=fill",
        "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest",
        &src.to_string_lossy(),
    ]);
    let plate = d.join("plate.png");
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i", "color=c=0xff8000:size=320x180",
        "-frames:v", "1", &plate.to_string_lossy(),
    ]);

    // Sample corner = green.
    let r = run_greenscreen(&req::<GreenscreenRequest>(serde_json::json!({
        "action": "sample",
        "source": src.to_string_lossy(),
        "sample_x": 0.02, "sample_y": 0.02,
    })))
    .unwrap();
    assert!(r.key_color.ends_with("00") || r.key_color.contains("f"), "{}", r.key_color);

    // Key over orange plate with light wrap.
    let out = d.join("keyed.mp4");
    let r = run_greenscreen(&req::<GreenscreenRequest>(serde_json::json!({
        "action": "key",
        "source": src.to_string_lossy(),
        "output": out.to_string_lossy(),
        "plate_path": plate.to_string_lossy(),
        "key_color": "auto",
        "light_wrap": 0.5,
    })))
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert!(r.subject_percent > 5.0 && r.subject_percent < 60.0, "subject {}", r.subject_percent);
    let corner = pixel(&out, 10, 10, 1.0);
    assert!(corner[0] > 180 && corner[1] > 80 && corner[1] < 180, "plate orange {corner:?}");
    let centre = pixel(&out, 160, 90, 1.0);
    assert!((centre[0] as i32 - 128).abs() < 40, "subject gray {centre:?}");

    // Blur-bg virtual background.
    let out = d.join("blurbg.mp4");
    let r = run_greenscreen(&req::<GreenscreenRequest>(serde_json::json!({
        "action": "blur-bg",
        "source": src.to_string_lossy(),
        "output": out.to_string_lossy(),
        "plate_path": plate.to_string_lossy(),
        "blur_sigma": 12,
    })))
    .unwrap();
    assert!(r.verified, "{r:?}");

    // Matte PNG.
    let out = d.join("matte.png");
    let r = run_greenscreen(&req::<GreenscreenRequest>(serde_json::json!({
        "action": "matte",
        "source": src.to_string_lossy(),
        "output": out.to_string_lossy(),
    })))
    .unwrap();
    assert!(r.verified && out.is_file(), "{r:?}");
    let centre = pixel(&out, 160, 90, 0.0);
    let corner = pixel(&out, 10, 10, 0.0);
    assert!(centre[0] > 200 && corner[0] < 60, "matte centre {centre:?} corner {corner:?}");

    // Transparent .mov without plate; MP4 without plate refused.
    let out = d.join("alpha.mov");
    let r = run_greenscreen(&req::<GreenscreenRequest>(serde_json::json!({
        "action": "key",
        "source": src.to_string_lossy(),
        "output": out.to_string_lossy(),
    })))
    .unwrap();
    assert!(r.verified && out.is_file(), "{r:?}");
    let err = run_greenscreen(&req::<GreenscreenRequest>(serde_json::json!({
        "action": "key",
        "source": src.to_string_lossy(),
        "output": d.join("nope.mp4").to_string_lossy(),
    })))
    .unwrap_err();
    assert_eq!(err.mcp_kind(), "input");
}
