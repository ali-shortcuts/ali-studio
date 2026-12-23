//! Multi-round-15 integration: live-stream + repair + library
//! end to end on synthetic media.

use ali_studio::library::{run_library, LibraryRequest};
use ali_studio::live_stream::{run_live_stream, LiveOverlay, LiveScene, LiveStreamRequest};
use ali_studio::repair::{run_repair, RepairRequest};
use std::path::{Path, PathBuf};
use std::process::Command;

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ali-studio-mr15-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn ffmpeg(args: &[&str]) {
    let out = Command::new("ffmpeg").args(args).output().unwrap();
    assert!(out.status.success(), "ffmpeg {args:?}: {}",
        String::from_utf8_lossy(&out.stderr));
}

fn clip(path: &Path, seconds: &str) {
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i", &format!("testsrc2=size=640x360:rate=30:duration={seconds}"),
        "-f", "lavfi", "-i", &format!("sine=frequency=440:sample_rate=48000:duration={seconds}"),
        "-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p",
        "-c:a", "aac", "-shortest", path.to_str().unwrap(),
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
fn live_stream_full_and_refusals() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("live");
    let cam = d.join("cam.mp4");
    clip(&cam, "4");
    let out = d.join("record.mp4");
    let r = run_live_stream(&LiveStreamRequest {
        action: "full".into(),
        output: out.display().to_string(),
        title: "پخش زندهٔ علی".into(),
        host: "علی".into(),
        scenes: vec![
            LiveScene { name: "آغاز".into(), kind: "countdown".into(),
                title: "به‌زودی شروع می‌کنیم".into(), duration_ms: 3000, ..Default::default() },
            LiveScene { name: "دوربین".into(), kind: "camera".into(),
                source: cam.display().to_string(), duration_ms: 4000, ..Default::default() },
            LiveScene { name: "استراحت".into(), kind: "brb".into(), duration_ms: 2000, ..Default::default() },
        ],
        overlays: vec![
            LiveOverlay { text: "علی — پخش زنده".into(), position: "lower-third".into(), ..Default::default() },
            LiveOverlay { text: "خوش آمدید".into(), position: "ticker".into(), ..Default::default() },
        ],
        countdown_s: 3,
        rtmp_url: "rtmp://live.example.com/live".into(),
        width: 640, height: 360, fps: 24,
        ..Default::default()
    }).unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.scenes, 3);
    assert_eq!(r.placeholder_scenes, 0);
    assert!(r.rtmp_plan.iter().any(|l| l.contains("<STREAM_KEY>")), "{r:?}");
    assert!(!r.rtmp_plan.join(" ").contains("SECRET"));
    // key refusal + embedded-key URL refusal + no scenes
    let bad = run_live_stream(&LiveStreamRequest {
        action: "full".into(), stream_key: "SECRET".into(), ..Default::default()
    });
    assert!(format!("{:?}", bad.unwrap_err()).contains("never accepted"));
    let bad = run_live_stream(&LiveStreamRequest {
        action: "rtmp-plan".into(),
        rtmp_url: "rtmp://live.example.com/live/SECRETKEY".into(),
        ..Default::default()
    });
    assert!(format!("{:?}", bad.unwrap_err()).contains("stream key"));
    let bad = run_live_stream(&LiveStreamRequest {
        action: "record".into(), output: d.join("x.mp4").display().to_string(),
        ..Default::default()
    });
    assert!(format!("{:?}", bad.unwrap_err()).contains("caller scenes"));
}

#[test]
fn repair_probe_remux_sync_deinterlace_fps() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("repair");
    let src = d.join("good.mp4");
    clip(&src, "4");
    // truncated copy: keep first 55% (moov at end -> damaged)
    let bytes = std::fs::read(&src).unwrap();
    let trunc = d.join("truncated.mp4");
    std::fs::write(&trunc, &bytes[..bytes.len() * 55 / 100]).unwrap();
    let probe = run_repair(&RepairRequest {
        action: "probe".into(),
        source: Some(trunc.display().to_string()),
        ..Default::default()
    }).unwrap();
    assert!(probe.container.contains("mp4"), "{probe:?}");
    assert!(!probe.boxes.is_empty(), "{probe:?}");
    // remux the good file (stream copy) + sync/deinterlace/fps chain
    let remuxed = d.join("remuxed.mkv");
    let r = run_repair(&RepairRequest {
        action: "remux".into(),
        source: Some(src.display().to_string()),
        output: remuxed.display().to_string(),
        ..Default::default()
    }).unwrap();
    assert!(r.verified, "{r:?}");
    assert!(r.method.contains("stream-copy"), "{r:?}");
    let fixed = d.join("fixed.mp4");
    let r = run_repair(&RepairRequest {
        action: "full".into(),
        source: Some(src.display().to_string()),
        output: fixed.display().to_string(),
        offset_ms: 120,
        drift_factor: 0.999,
        deinterlace: "yadif".into(),
        target_fps: 24.0,
        ..Default::default()
    }).unwrap();
    assert!(r.verified, "{r:?}");
    assert!((r.fps - 24.0).abs() < 0.6, "{r:?}");
    // garbage file: probe reports, repair refuses by name
    let garbage = d.join("garbage.mp4");
    std::fs::write(&garbage, vec![0xABu8; 4096]).unwrap();
    let probe = run_repair(&RepairRequest {
        action: "probe".into(),
        source: Some(garbage.display().to_string()),
        ..Default::default()
    }).unwrap();
    assert!(!probe.recoverable, "{probe:?}");
    let bad = run_repair(&RepairRequest {
        action: "remux".into(),
        source: Some(garbage.display().to_string()),
        output: d.join("nope.mp4").display().to_string(),
        ..Default::default()
    });
    assert!(format!("{:?}", bad.unwrap_err()).contains("no recoverable"));
}

#[test]
fn library_scan_rename_organize_duplicates_catalog() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("library");
    let media = d.join("media");
    std::fs::create_dir_all(&media).unwrap();
    let a = media.join("clip-a.mp4");
    clip(&a, "2");
    // exact duplicate + a photo
    std::fs::copy(&a, media.join("clip-a-copy.mp4")).unwrap();
    ffmpeg(&[
        "-y", "-v", "error", "-f", "lavfi",
        "-i", "color=c=teal:size=320x240", "-frames:v", "1",
        media.join("photo.jpg").to_str().unwrap(),
    ]);
    // scan + rename-plan
    let r = run_library(&LibraryRequest {
        action: "rename-plan".into(),
        source_dir: media.display().to_string(),
        ..Default::default()
    }).unwrap();
    assert_eq!(r.files, 3, "{r:?}");
    assert!(r.entries.iter().all(|e| !e.planned_name.is_empty()));
    assert!(r.entries.iter().all(|e| e.planned_name.ends_with(".mp4") || e.planned_name.ends_with(".jpg")));
    // rename without confirm refuses
    let bad = run_library(&LibraryRequest {
        action: "rename".into(),
        source_dir: media.display().to_string(),
        ..Default::default()
    });
    assert!(format!("{:?}", bad.unwrap_err()).contains("confirm=true"));
    // duplicates + catalog (full)
    let catalog = d.join("catalog.html");
    let r = run_library(&LibraryRequest {
        action: "full".into(),
        source_dir: media.display().to_string(),
        output: catalog.display().to_string(),
        ..Default::default()
    }).unwrap();
    assert_eq!(r.duplicate_groups.len(), 1, "{r:?}");
    assert_eq!(r.duplicate_groups[0].paths.len(), 2);
    assert!(r.wasted_bytes > 0);
    let html = std::fs::read_to_string(&catalog).unwrap();
    assert!(html.contains("Media catalog") && html.contains("clip-a"));
    // organize copy into date/camera tree
    let organized = d.join("organized");
    let r = run_library(&LibraryRequest {
        action: "organize".into(),
        source_dir: media.display().to_string(),
        output_dir: organized.display().to_string(),
        mode: "copy".into(),
        ..Default::default()
    }).unwrap();
    assert_eq!(r.organized, 3, "{r:?}");
    assert!(r.entries.iter().all(|e| Path::new(&e.organized_to).is_file()));
    // originals untouched by copy
    assert!(a.is_file());
}
