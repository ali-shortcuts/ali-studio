//! Real-tool integration tests for the merged caption / overlay /
//! loudness / export drivers (Agent L's tests, moved in by Agent M).
//!
//! Each test runs the actual ffmpeg / ffmpeg-skill subprocesses, so
//! they are slower than the unit tests and need FFmpeg 8.1.2 + the
//! ffmpeg-skill clone (resolved by `ali_studio::ffmpeg_skill_dir()`,
//! env `ALI_STUDIO_FFMPEG_SKILL_DIR` first) + DejaVu fonts present.
//! The fixture lives in a unique temp dir, not in the crate directory.

use ali_studio::{
    ffmpeg_skill_dir,
    tools::{
        caption::{run_caption, CaptionRequest},
        export::{run_export, ExportRequest},
        loudness::{run_loudness, LoudnessRequest},
        overlay::{run_overlay, OverlayRequest},
    },
};
use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;

fn work_dir() -> PathBuf {
    static ONCE: OnceLock<PathBuf> = OnceLock::new();
    ONCE.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!(
            "ali-studio-tools-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    })
    .clone()
}

fn fixture() -> (PathBuf, PathBuf) {
    static ONCE: OnceLock<(PathBuf, PathBuf)> = OnceLock::new();
    ONCE.get_or_init(|| {
        let dir = work_dir();
        let input = dir.join("test-input.mp4");
        if !input.is_file() {
            let st = Command::new("ffmpeg")
                .args([
                    "-y", "-f", "lavfi", "-i", "testsrc=duration=5:size=1280x720:rate=30",
                    "-f", "lavfi", "-i", "sine=frequency=440:duration=5",
                    "-shortest", "-c:v", "libx264", "-pix_fmt", "yuv420p",
                    "-c:a", "aac", input.to_str().unwrap(),
                ])
                .status()
                .unwrap();
            assert!(st.success());
        }
        let srt = dir.join("test.srt");
        std::fs::write(
            &srt,
            "1\n00:00:00,500 --> 00:00:02,000\nHello and welcome\n\n2\n00:00:02,500 --> 00:00:04,500\nSecond line\n",
        )
        .unwrap();
        (input, srt)
    })
    .clone()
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

fn ffmpeg_skill_available(script: &str) -> bool {
    if std::env::var("UNIFIED_REQUIRE_FFMPEG").is_ok_and(|v| v == "1") {
        return true;
    }
    ffmpeg_skill_dir().join("scripts").join(script).is_file()
}

#[test]
fn caption_burn_verifies() {
    if !ffmpeg_tools_available() || !ffmpeg_skill_available("caption.py") { eprintln!("skipping: ffmpeg/ffprobe or ffmpeg-skill caption.py not available"); return; }
    let (input, srt) = fixture();
    let out = work_dir().join("test-captioned.mp4");
    let r = run_caption(&CaptionRequest {
        input,
        srt,
        output: out,
        mode: "burn".into(),
        transcribe: false,
        timeout_secs: 300,
        ffmpeg_skill_dir: ffmpeg_skill_dir(),
    })
    .unwrap();
    assert_eq!(r.cues, 2);
    assert!(r.verified);
    assert!((r.output_duration_s - 5.0).abs() <= 0.15);
}

#[test]
fn caption_mux_verifies() {
    if !ffmpeg_tools_available() || !ffmpeg_skill_available("caption.py") { eprintln!("skipping: ffmpeg/ffprobe or ffmpeg-skill caption.py not available"); return; }
    let (input, srt) = fixture();
    let out = work_dir().join("test-captioned-mux.mp4");
    let r = run_caption(&CaptionRequest {
        input,
        srt,
        output: out,
        mode: "mux".into(),
        transcribe: false,
        timeout_secs: 300,
        ffmpeg_skill_dir: ffmpeg_skill_dir(),
    })
    .unwrap();
    assert!(r.verified);
}

#[test]
fn overlay_drawtext_verifies() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let (input, _) = fixture();
    let out = work_dir().join("test-overlay.mp4");
    let r = run_overlay(&OverlayRequest {
        input,
        text: "Episode 12".into(),
        output: out,
        position: "top-right".into(),
        margin: 24,
        font_file: None,
        font_family: None,
        font_size: 48,
        font_color: "white".into(),
        opacity: 0.9,
        start_s: Some(1.0),
        end_s: Some(4.0),
        fade_s: 0.3,
        timeout_secs: 300,
    })
    .unwrap();
    assert!(r.verified);
    assert!((r.output_duration_s - 5.0).abs() <= 0.15);
}

#[test]
fn loudness_two_pass_verifies() {
    if !ffmpeg_tools_available() || !ffmpeg_skill_available("loudness.py") { eprintln!("skipping: ffmpeg/ffprobe or ffmpeg-skill loudness.py not available"); return; }
    let (input, _) = fixture();
    let out = work_dir().join("test-loudnorm.mp4");
    let r = run_loudness(&LoudnessRequest {
        input,
        output: Some(out),
        target_lufs: -14.0,
        true_peak_db: -1.0,
        lra: 11.0,
        measure_only: false,
        timeout_secs: 300,
        ffmpeg_skill_dir: ffmpeg_skill_dir(),
    })
    .unwrap();
    assert!(r.verified);
    // A 440 Hz sine at full scale is loud; the measured integrated loudness
    // must be a real (negative) LUFS number, not a placeholder.
    assert!(r.measured.integrated_lufs < 0.0 && r.measured.integrated_lufs > -70.0);
}

#[test]
fn loudness_measure_only_verifies() {
    if !ffmpeg_tools_available() || !ffmpeg_skill_available("loudness.py") { eprintln!("skipping: ffmpeg/ffprobe or ffmpeg-skill loudness.py not available"); return; }
    let (input, _) = fixture();
    let r = run_loudness(&LoudnessRequest {
        input,
        output: None,
        target_lufs: -14.0,
        true_peak_db: -1.0,
        lra: 11.0,
        measure_only: true,
        timeout_secs: 300,
        ffmpeg_skill_dir: ffmpeg_skill_dir(),
    })
    .unwrap();
    assert!(r.output.is_none());
    assert!(r.verified);
}

#[test]
fn export_reels_is_1080x1920() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let (input, _) = fixture();
    let out = work_dir().join("test-reels.mp4");
    let r = run_export(&ExportRequest {
        input,
        output: out,
        preset: "reels".into(),
        fit: "pad".into(),
        allow_long: false,
        overwrite: true,
        timeout_secs: 300,
        ffmpeg_skill_dir: ffmpeg_skill_dir(),
    })
    .unwrap();
    assert!(r.verified);
    assert_eq!((r.width, r.height), (1080, 1920));
    assert!(r.capped);
}

#[test]
fn export_shorts_and_tiktok_verify() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let (input, _) = fixture();
    for (preset, out_name) in [("shorts", "test-shorts.mp4"), ("tiktok", "test-tiktok.mp4")] {
        let r = run_export(&ExportRequest {
            input: input.clone(),
            output: work_dir().join(out_name),
            preset: preset.into(),
            fit: "pad".into(),
            allow_long: false,
            overwrite: true,
            timeout_secs: 300,
            ffmpeg_skill_dir: ffmpeg_skill_dir(),
        })
        .unwrap();
        assert!(r.verified, "{preset} failed to verify");
        assert_eq!((r.width, r.height), (1080, 1920));
    }
}
