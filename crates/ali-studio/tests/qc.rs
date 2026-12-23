//! QC round integration: synthetic clip with black+silence
//! head/tail and a frozen middle is checked (verdict fail,
//! ranges measured), HTML+JSON reports written, caption
//! overlap/reading-speed/safe-zone findings reported, then
//! auto-fix trims + loudnorms and the re-check passes the
//! loudness/black checks. Refusals named.

use ali_studio::qc::{run_qc, QcRequest};
use std::path::{Path, PathBuf};
use std::process::Command;

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ali-studio-qc-{name}-{}", std::process::id()));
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

/// 8s 640x360: 1s black+silence, 3s moving+tone, 2s frozen
/// blue+tone, 1s moving+tone, 1s black+silence.
fn clip(path: &Path) {
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i", "color=c=black:s=640x360:r=25:d=1",
        "-f", "lavfi", "-i", "testsrc2=s=640x360:r=25:d=3",
        "-f", "lavfi", "-i", "color=c=blue:s=640x360:r=25:d=2",
        "-f", "lavfi", "-i", "testsrc2=s=640x360:r=25:d=1",
        "-f", "lavfi", "-i", "color=c=black:s=640x360:r=25:d=1",
        "-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo:d=1",
        "-f", "lavfi", "-i", "sine=frequency=1000:sample_rate=48000:d=6",
        "-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo:d=1",
        "-filter_complex",
        "[0:v][1:v][2:v][3:v][4:v]concat=n=5:v=1:a=0[v];\
         [6:a]volume=2,pan=stereo|c0=c0|c1=c0,aresample=48000[a1];\
         [5:a][a1][7:a]concat=n=3:v=0:a=1[a]",
        "-map", "[v]", "-map", "[a]",
        "-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p",
        "-c:a", "aac", "-ar", "48000", "-ac", "2",
        &path.to_string_lossy(),
    ]);
}

fn req(action: &str, source: &Path, output: &Path) -> QcRequest {
    serde_json::from_value(serde_json::json!({
        "action": action,
        "source": source.to_string_lossy(),
        "output": output.to_string_lossy(),
    }))
    .unwrap()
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
fn qc_check_and_fix_end_to_end() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("e2e");
    let src = d.join("src.mp4");
    clip(&src);
    let srt = d.join("subs.srt");
    // Overlapping cues + one far too fast to read.
    std::fs::write(&srt, "1\n00:00:01,000 --> 00:00:03,000\nhello brave new world this is a very long caption line indeed yes\n\n\
                           2\n00:00:02,500 --> 00:00:04,000\noverlapping cue here\n")
        .unwrap();

    let mut r = req("check", &src, &d.join("report.html"));
    r.srt_path = Some(srt.to_string_lossy().into());
    r.platform = "tiktok".into();
    let res = run_qc(&r).unwrap();
    assert_eq!(res.verdict, "fail", "{:?}", res.checks);
    assert!(res.black_ranges.len() >= 2, "{:?}", res.black_ranges);
    assert!(!res.silence_ranges.is_empty());
    assert!(res.integrated_lufs.is_some());
    assert!(res.true_peak_db.is_some());
    let by_id = |id: &str| res.checks.iter().find(|c| c.id == id).unwrap().status.clone();
    assert_eq!(by_id("black-frames"), "fail");
    assert_eq!(by_id("caption-overlaps"), "fail");
    assert_eq!(by_id("caption-safe-zone"), "warn");
    let html = std::fs::read_to_string(d.join("report.html")).unwrap();
    assert!(html.contains("Ali Studio QC"));
    assert!(html.contains("black-frames"));

    let res = run_qc(&req("check", &src, &d.join("report.json"))).unwrap();
    let json = std::fs::read_to_string(d.join("report.json")).unwrap();
    assert!(json.contains("\"verdict\""));
    assert_eq!(res.report_path, d.join("report.json").to_string_lossy());

    // TV preset: aspect 16:9 ok, loudness target -23.
    let mut r = req("check", &src, &d.join(""));
    r.output = String::new();
    r.preset = "tv".into();
    let res = run_qc(&r).unwrap();
    assert_eq!(res.preset, "tv");

    // Fix: trim 1s head/tail + loudnorm to -14.
    let fixed = d.join("fixed.mp4");
    let res = run_qc(&req("fix", &src, &fixed)).unwrap();
    assert!(fixed.is_file());
    assert_eq!(res.fixes_applied.len(), 2, "{:?}", res.fixes_applied);
    assert_ne!(res.fixed_verdict, "fail", "{:?}", res.notes);

    // Refusals.
    let mut r = req("check", &src, &d.join("x.txt"));
    assert_eq!(run_qc(&r).unwrap_err().mcp_kind(), "input");
    r = req("check", &src, &d.join(""));
    r.output = String::new();
    r.preset = "cinema".into();
    assert_eq!(run_qc(&r).unwrap_err().mcp_kind(), "input");
    r = req("bogus", &src, &d.join(""));
    assert_eq!(run_qc(&r).unwrap_err().mcp_kind(), "input");
}
