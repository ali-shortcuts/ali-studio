//! Multi-round-11 integration: privacy + visualizer +
//! intro/outro end to end on synthetic media.

use ali_studio::intro_outro::{run_intro_outro, EndCard, IntroOutroRequest};
use ali_studio::lyric_video::LyricLine;
use ali_studio::privacy::{run_privacy, BoxKey, PrivacyBox, PrivacyRequest, PunchMarker};
use ali_studio::visualizer::{run_visualizer, VisualizerRequest};
use std::path::{Path, PathBuf};
use std::process::Command;

fn dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("ali-studio-mr11-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn ffmpeg(args: &[&str]) {
    let out = Command::new("ffmpeg").args(args).output().unwrap();
    assert!(out.status.success(), "ffmpeg {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn clip(path: &Path) {
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i", "testsrc2=s=640x360:r=30:d=3",
        "-f", "lavfi", "-i", "sine=frequency=440:duration=3",
        "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest",
        path.to_str().unwrap(),
    ]);
}

fn music(path: &Path) {
    // Two-tone chirp-ish music: 220 + 440 sines mixed.
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i", "sine=frequency=220:duration=4",
        "-f", "lavfi", "-i", "sine=frequency=554:duration=4",
        "-filter_complex", "[0:a][1:a]amix=inputs=2:normalize=0,volume=0.7",
        "-c:a", "pcm_s16le",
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
fn privacy_full_and_refusal() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir();
    let src = d.join("src.mp4");
    clip(&src);
    let out = d.join("privacy.mp4");
    let r = run_privacy(&PrivacyRequest {
        action: "full".into(),
        source: Some(src.display().to_string()),
        output: out.display().to_string(),
        boxes: vec![PrivacyBox {
            label: "face".into(),
            keyframes: vec![
                BoxKey { at_ms: 0, x: 0.3, y: 0.2, w: 0.3, h: 0.4 },
                BoxKey { at_ms: 3000, x: 0.5, y: 0.25, w: 0.3, h: 0.4 },
            ],
            ..Default::default()
        }],
        markers: vec![PunchMarker {
            at_ms: 600, x: 0.45, y: 0.4, zoom: 1.8, hold_ms: 900, label: String::new(),
        }],
        show_labels: true,
        ..Default::default()
    }).unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!((r.width, r.height), (640, 360));
    // No caller boxes = named refusal, nothing detected.
    let bad = run_privacy(&PrivacyRequest {
        action: "blur".into(),
        source: Some(src.display().to_string()),
        output: d.join("x.mp4").display().to_string(),
        ..Default::default()
    });
    assert!(bad.is_err());
}

#[test]
fn visualizer_full_with_lyrics() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir();
    let song = d.join("song.wav");
    music(&song);
    let out = d.join("viz.mp4");
    let r = run_visualizer(&VisualizerRequest {
        action: "full".into(),
        audio_path: Some(song.display().to_string()),
        output: out.display().to_string(),
        title: "ترانه".into(),
        artist: "علی".into(),
        lines: vec![
            LyricLine { start_ms: 0, end_ms: 2000, text: "سلام دنیا".into(), words: vec![] },
            LyricLine { start_ms: 2000, end_ms: 4000, text: "خط دوم".into(), words: vec![] },
        ],
        width: 640, height: 360,
        ..Default::default()
    }).unwrap();
    assert!(r.verified, "{r:?}");
    assert!(r.peak_rms > 0.05);
    assert_eq!(r.lyric_lines, 2);
    let bad = run_visualizer(&VisualizerRequest {
        action: "bars".into(), output: d.join("y.mp4").display().to_string(),
        ..Default::default()
    });
    assert!(bad.is_err());
}

#[test]
fn intro_outro_full_and_subscribe() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir();
    let out = d.join("intro.mp4");
    let r = run_intro_outro(&IntroOutroRequest {
        action: "full".into(),
        output: out.display().to_string(),
        channel: "کانال علی".into(),
        tagline: "هر هفته ویدیوی تازه".into(),
        style: "rings".into(),
        cards: vec![
            EndCard { title: "ویدیوی بعدی".into(), subtitle: "قسمت دوم".into(),
                      image: None, duration: "12:34".into() },
            EndCard { title: "آموزش کامل".into(), subtitle: String::new(),
                      image: None, duration: "08:10".into() },
        ],
        width: 640, height: 360, duration_ms: 6000,
        ..Default::default()
    }).unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.cards, 2);
    let bad = run_intro_outro(&IntroOutroRequest {
        action: "intro".into(), output: d.join("z.mp4").display().to_string(),
        ..Default::default()
    });
    assert!(bad.is_err(), "channel name required");
}
