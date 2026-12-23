//! Real-render round 2: autosubs (SRT burn + karaoke + face-track
//! crop), thumbnail PNG, opencut timeline render — verified media
//! from synthetic fixtures. Default plan mode unchanged; missing
//! caller media refuses `input` (transcribe never faked).

use ali_studio::rust_form::autosubs::{run_autosubs, AutoSubsRequest};
use ali_studio::rust_form::opencut::{run_opencut, OpenCutRequest};
use ali_studio::rust_form::thumbforge::{run_thumbnail, ThumbnailRequest};
use std::path::PathBuf;
use std::process::Command;

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "ali-studio-real-render2-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn fixture(d: &PathBuf) -> PathBuf {
    let input = d.join("src.mp4");
    let st = Command::new("ffmpeg")
        .args([
            "-y", "-v", "error", "-f", "lavfi",
            "-i", "testsrc=duration=8:size=640x360:rate=30",
            "-f", "lavfi", "-i", "sine=frequency=440:duration=8",
            "-shortest", "-c:v", "libx264", "-pix_fmt", "yuv420p",
            "-c:a", "aac", input.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(st.success());
    input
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
fn real_render2_autosubs_thumb_opencut() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("all");
    let src = fixture(&d);
    let sp = src.to_string_lossy().into_owned();
    let srt = d.join("subs.srt");
    std::fs::write(
        &srt,
        "1\n00:00:00,500 --> 00:00:02,000\nHello karaoke world\n",
    )
    .unwrap();

    // autosubs: caller SRT burn + karaoke + vertical face-track crop
    let req: AutoSubsRequest = serde_json::from_value(serde_json::json!({
        "media": sp, "model": "small", "language": "fa",
        "segments": [{"start_s": 0.5, "end_s": 2.0, "text": "Hello karaoke world",
            "words": [
                {"text": "Hello", "start_s": 0.5, "end_s": 1.0, "timing": "Rough"},
                {"text": "karaoke", "start_s": 1.0, "end_s": 1.5, "timing": "Rough"},
                {"text": "world", "start_s": 1.5, "end_s": 2.0, "timing": "Rough"}]}],
        "output": d.join("o.srt").to_string_lossy(),
        "srt_path": srt.to_string_lossy(), "karaoke": true, "vertical": true,
        "face_track": [{"start_ms": 0, "end_ms": 8000,
            "x": 0.6, "y": 0.1, "w": 0.2, "h": 0.3}],
        "execute_real": true, "source_path": sp,
        "output_path": d.join("autosubs.mp4").to_string_lossy()
    }))
    .unwrap();
    let r = run_autosubs(req).unwrap();
    let o = r.real_output.expect("real output");
    assert!(o.verified, "{o:?}");
    assert_eq!((o.width, o.height), (1080, 1920));
    assert!((o.duration_ms as i64 - 8000).abs() <= 350, "{o:?}");
    let l = o.loudness_lufs.expect("loudness measured");
    assert!((l + 14.0).abs() <= 2.5, "loudness {l}");

    // thumbnail: real 1280x720 PNG from a frame + title
    let req: ThumbnailRequest = serde_json::from_value(serde_json::json!({
        "videos": [{"video_id": "v1", "title": "Big Launch", "part": 1}],
        "hero_video_id": "v1", "at_ms": 1000,
        "execute_real": true, "source_path": sp,
        "output_path": d.join("thumbnail.png").to_string_lossy()
    }))
    .unwrap();
    let r = run_thumbnail(req).unwrap();
    let o = r.real_output.expect("real thumbnail");
    assert!(o.verified, "{o:?}");
    assert_eq!((o.width, o.height), (1280, 720));
    let bytes = std::fs::read(&o.path).unwrap();
    assert_eq!(&bytes[..4], b"\x89PNG");

    // opencut: timeline clips rendered, measured from file
    let req: OpenCutRequest = serde_json::from_value(serde_json::json!({
        "name": "oc",
        "clips": [
            {"id": "c1", "source": sp, "start_ms": 0, "end_ms": 2000},
            {"id": "c2", "source": sp, "start_ms": 2000, "end_ms": 4000,
             "source_in_ms": 4000}],
        "texts": [{"text": "Hello", "start_ms": 0, "end_ms": 1500}],
        "review_score": 9, "preset": "reels",
        "execute_real": true,
        "output_path": d.join("opencut.mp4").to_string_lossy()
    }))
    .unwrap();
    let r = run_opencut(req).unwrap();
    let o = r.real_output.expect("real output");
    assert!(o.verified, "{o:?}");
    assert_eq!((o.width, o.height), (1080, 1920));
    assert!((o.duration_ms as i64 - 4000).abs() <= 350, "{o:?}");
}

#[test]
fn real_render2_plan_default_and_refusal() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    // plan default: no real output
    let req: ThumbnailRequest = serde_json::from_value(serde_json::json!({
        "videos": [{"video_id": "v1", "title": "Big Launch", "part": 1}],
        "hero_video_id": "v1"
    }))
    .unwrap();
    assert!(run_thumbnail(req).unwrap().real_output.is_none());
    // execute_real without caller media refuses input
    let req: ThumbnailRequest = serde_json::from_value(serde_json::json!({
        "videos": [{"video_id": "v1", "title": "Big Launch", "part": 1}],
        "hero_video_id": "v1", "execute_real": true
    }))
    .unwrap();
    let e = run_thumbnail(req).unwrap_err();
    assert_eq!(e.mcp_kind(), "input");
}
