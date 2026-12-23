//! Multi-round-12 integration: stopmotion + timelapse +
//! docscan end to end on synthetic media.

use ali_studio::docscan::{run_docscan, DocPage, DocScanRequest, OcrLine};
use ali_studio::stopmotion::{run_stopmotion, CameraKey, StopMotionRequest};
use ali_studio::timelapse::{run_timelapse, TimelapseRequest};
use std::path::{Path, PathBuf};
use std::process::Command;

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ali-studio-mr12-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn ffmpeg(args: &[&str]) {
    let out = Command::new("ffmpeg").args(args).output().unwrap();
    assert!(out.status.success(), "ffmpeg {args:?}: {}",
        String::from_utf8_lossy(&out.stderr));
}

/// Solid-colour PNG with a white box moving right by `step`.
fn frame_png(path: &Path, brightness: u8, step: u32) {
    let vf = format!(
        "drawbox=x={}:y=120:w=60:h=60:color=white:t=fill", 40 + step * 40);
    let color = format!("color=c=0x{0:02x}{0:02x}{0:02x}:s=640x360", brightness);
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i", &color,
        "-frames:v", "1", "-vf", &vf,
        path.to_str().unwrap(),
    ]);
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
fn stopmotion_full_and_refusal() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("sm");
    let cap = d.join("cap");
    std::fs::create_dir_all(&cap).unwrap();
    for i in 0..12u32 {
        frame_png(&cap.join(format!("frame{i}.png")), 60, i);
    }
    let out = d.join("stop.mp4");
    let r = run_stopmotion(&StopMotionRequest {
        action: "full".into(),
        source_dir: Some(cap.display().to_string()),
        output: out.display().to_string(),
        fps: 12,
        hold: 2,
        onion: 1,
        onion_tint: true,
        camera: vec![
            CameraKey { at_ms: 0, zoom: 1.0, x: 0.5, y: 0.5 },
            CameraKey { at_ms: 2000, zoom: 1.5, x: 0.6, y: 0.5 },
        ],
        ..Default::default()
    }).unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.captures, 12);
    assert_eq!(r.output_frames, 24);
    assert!((r.duration_ms as i64 - 2000).abs() <= 700);
    // No frames = named refusal.
    let bad = run_stopmotion(&StopMotionRequest {
        action: "full".into(),
        output: d.join("x.mp4").display().to_string(),
        ..Default::default()
    });
    assert!(bad.is_err());
}

#[test]
fn timelapse_deflicker_astro_and_refusal() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("tl");
    let frames_dir = d.join("frames");
    std::fs::create_dir_all(&frames_dir).unwrap();
    // Alternating brightness = flicker.
    for i in 0..24u32 {
        let b = if i % 2 == 0 { 150 } else { 80 };
        frame_png(&frames_dir.join(format!("f{i:03}.png")), b, 0);
    }
    let out = d.join("tl.mp4");
    let r = run_timelapse(&TimelapseRequest {
        action: "deflicker".into(),
        source_dir: Some(frames_dir.display().to_string()),
        output: out.display().to_string(),
        fps: 24,
        ..Default::default()
    }).unwrap();
    assert!(r.verified, "{r:?}");
    assert!(r.luma_std_after < r.luma_std_before * 0.5,
        "std {} -> {}", r.luma_std_before, r.luma_std_after);
    // Astro stack to PNG still.
    let astro = d.join("astro.png");
    let r = run_timelapse(&TimelapseRequest {
        action: "astro".into(),
        source_dir: Some(frames_dir.display().to_string()),
        output: astro.display().to_string(),
        ..Default::default()
    }).unwrap();
    assert!(r.verified, "{r:?}");
    assert!(astro.is_file());
    // Day-night ramp.
    let dn = d.join("dn.mp4");
    let r = run_timelapse(&TimelapseRequest {
        action: "day-night".into(),
        source_dir: Some(frames_dir.display().to_string()),
        output: dn.display().to_string(),
        fps: 24,
        ..Default::default()
    }).unwrap();
    assert!(r.verified, "{r:?}");
    let bad = run_timelapse(&TimelapseRequest {
        action: "astro".into(),
        output: d.join("x.mp4").display().to_string(),
        ..Default::default()
    });
    assert!(bad.is_err());
}

#[test]
fn docscan_full_and_refusal() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("doc");
    let mut pages = Vec::new();
    for i in 0..3u32 {
        let p = d.join(format!("page{i}.png"));
        // White page with dark text-like bars.
        ffmpeg(&[
            "-y", "-v", "error",
            "-f", "lavfi", "-i", "color=c=white:s=640x800",
            "-frames:v", "1",
            "-vf", "drawbox=x=80:y=140:w=480:h=18:color=black:t=fill,\
                    drawbox=x=80:y=200:w=420:h=18:color=black:t=fill,\
                    drawbox=x=80:y=260:w=460:h=18:color=gray:t=fill",
            p.to_str().unwrap(),
        ]);
        pages.push(DocPage {
            image: p.display().to_string(),
            // Slight trapezoid: caller corners.
            corners: vec![[0.06, 0.04], [0.94, 0.07], [0.97, 0.96], [0.03, 0.93]],
            title: format!("Page {}", i + 1),
        });
    }
    let out = d.join("doc.mp4");
    let r = run_docscan(&DocScanRequest {
        action: "full".into(),
        pages,
        output: out.display().to_string(),
        lines: vec![OcrLine {
            text: "سلام دنیا".into(),
            x: 0.12, y: 0.16, w: 0.7, h: 0.04, page: 0,
        }],
        page_s: 1.5,
        flip_ms: 500,
        ..Default::default()
    }).unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.pages, 3);
    assert_eq!(r.lines, 1);
    // Overlay without caller lines = named refusal (no OCR run).
    let bad = run_docscan(&DocScanRequest {
        action: "overlay".into(),
        images: vec![d.join("page0.png").display().to_string()],
        output: d.join("x.mp4").display().to_string(),
        ..Default::default()
    });
    assert!(bad.is_err());
}
