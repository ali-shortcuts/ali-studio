//! Multi-round-14 integration: anim-studio + comic +
//! audiobook end to end on synthetic media.

use ali_studio::anim_studio::{run_anim_studio, AnimStudioRequest, MouthCue};
use ali_studio::audiobook::{run_audiobook, AudiobookRequest, BookChapter};
use ali_studio::comic::{
    run_comic, ComicPage, ComicPanel, ComicRequest, SpeechBubble,
};
use std::path::{Path, PathBuf};
use std::process::Command;

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ali-studio-mr14-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn ffmpeg(args: &[&str]) {
    let out = Command::new("ffmpeg").args(args).output().unwrap();
    assert!(out.status.success(), "ffmpeg {args:?}: {}",
        String::from_utf8_lossy(&out.stderr));
}

fn tone(path: &Path, freq: u32, seconds: &str) {
    let input = format!("sine=frequency={freq}:sample_rate=44100:duration={seconds}");
    ffmpeg(&[
        "-y", "-v", "error", "-f", "lavfi", "-i", &input,
        "-af", "volume=0.4", path.to_str().unwrap(),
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
fn anim_studio_full_and_refusal() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("anim");
    let voice = d.join("voice.wav");
    tone(&voice, 300, "6");
    let out = d.join("anim.mp4");
    let r = run_anim_studio(&AnimStudioRequest {
        action: "full".into(),
        output: out.display().to_string(),
        audio_path: Some(voice.display().to_string()),
        title: "Ali Walks".into(),
        cues: vec![
            MouthCue { start_ms: 400, end_ms: 1600, shape: "A".into(), text: "Hello".into() },
            MouthCue { start_ms: 1800, end_ms: 3000, shape: String::new(), text: "مادر".into() },
            MouthCue { start_ms: 3300, end_ms: 4600, shape: "O".into(), text: "Wow".into() },
        ],
        width: 640,
        height: 360,
        duration_ms: 6000,
        fps: 24,
        ..Default::default()
    }).unwrap();
    assert!(r.verified, "{r:?}");
    assert!(r.template_rig);
    assert_eq!(r.bones, 12);
    assert_eq!(r.cues, 3);
    assert!(r.shapes_used.contains(&"A".to_string()), "{r:?}");
    assert!(r.shapes_used.contains(&"M".to_string()), "{r:?}");
    assert!(r.walk_cycles > 4.0, "{r:?}");
    let bad = run_anim_studio(&AnimStudioRequest {
        action: "lip-sync".into(),
        output: d.join("x.mp4").display().to_string(),
        ..Default::default()
    });
    assert!(format!("{:?}", bad.unwrap_err()).contains("caller cues"));
}

fn page(title: &str, label_a: &str, label_b: &str, bubble: &str) -> ComicPage {
    ComicPage {
        image: String::new(),
        title: title.into(),
        panels: vec![
            ComicPanel { x: 0.04, y: 0.05, w: 0.44, h: 0.42, label: label_a.into(), image: String::new() },
            ComicPanel { x: 0.52, y: 0.05, w: 0.44, h: 0.42, label: label_b.into(), image: String::new() },
            ComicPanel { x: 0.04, y: 0.53, w: 0.92, h: 0.42, label: String::new(), image: String::new() },
        ],
        bubbles: vec![
            SpeechBubble {
                x: 0.28, y: 0.18, text: bubble.into(), kind: "speech".into(),
                tail_x: 0.30, tail_y: 0.40, panel: 0,
            },
            SpeechBubble {
                x: 0.70, y: 0.68, text: "…".into(), kind: "thought".into(),
                tail_x: 0.66, tail_y: 0.84, panel: 2,
            },
        ],
        hold_ms: 4500,
    }
}

#[test]
fn comic_full_manga_and_refusal() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("comic");
    let music = d.join("music.wav");
    tone(&music, 392, "11");
    let out = d.join("comic.mp4");
    let r = run_comic(&ComicRequest {
        action: "full".into(),
        output: out.display().to_string(),
        audio_path: Some(music.display().to_string()),
        title: "The Kite".into(),
        pages: vec![
            page("Page 1", "Morning", "The hill", "Look!"),
            page("Page 2", "Wind", "Flight", "سلام!"),
        ],
        reading: "manga".into(),
        width: 640,
        height: 360,
        fps: 24,
        ..Default::default()
    }).unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.pages, 2);
    assert_eq!(r.panels, 6);
    assert_eq!(r.bubbles, 4);
    assert_eq!(r.placeholder_pages, 2);
    assert_eq!(r.reading, "manga");
    let bad = run_comic(&ComicRequest {
        action: "full".into(),
        output: d.join("x.mp4").display().to_string(),
        ..Default::default()
    });
    assert!(format!("{:?}", bad.unwrap_err()).contains("caller pages"));
}

#[test]
fn audiobook_build_waveform_info_and_refusal() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("book");
    let ch1 = d.join("ch1.wav");
    let ch2 = d.join("ch2.wav");
    tone(&ch1, 220, "4");
    tone(&ch2, 330, "4");
    let cover = d.join("cover.png");
    ffmpeg(&[
        "-y", "-v", "error", "-f", "lavfi", "-i",
        "color=c=0x2e7cc4:s=600x600", "-frames:v", "1",
        cover.to_str().unwrap(),
    ]);
    let out = d.join("book.m4b");
    let r = run_audiobook(&AudiobookRequest {
        action: "build".into(),
        output: out.display().to_string(),
        sources: vec![ch1.display().to_string(), ch2.display().to_string()],
        chapters: vec![
            BookChapter { title: "فصل یک".into(), start_ms: 0 },
            BookChapter { title: "Chapter Two".into(), start_ms: 4000 },
        ],
        cover: Some(cover.display().to_string()),
        title: "The Kite Runner Tales".into(),
        author: "Ali".into(),
        narrator: "Ali".into(),
        speed: 1.25,
        ..Default::default()
    }).unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.format, "m4b");
    assert_eq!(r.chapters.len(), 2, "{r:?}");
    assert!(r.cover_embedded, "{r:?}");
    // 8 s at 1.25x = 6.4 s.
    assert!((r.duration_ms as i64 - 6400).abs() <= 900, "{r:?}");
    assert!(r.loudness_measured_lufs.is_some(), "{r:?}");

    // Info reads chapters/cover/metadata back.
    let info = run_audiobook(&AudiobookRequest {
        action: "info".into(),
        source: Some(out.display().to_string()),
        ..Default::default()
    }).unwrap();
    assert_eq!(info.chapters.len(), 2, "{info:?}");
    assert!(info.cover_embedded, "{info:?}");
    assert_eq!(info.title, "The Kite Runner Tales");

    // Waveform audiogram video.
    let wave_out = d.join("wave.mp4");
    let wave = run_audiobook(&AudiobookRequest {
        action: "waveform".into(),
        output: wave_out.display().to_string(),
        sources: vec![ch1.display().to_string()],
        chapters: vec![BookChapter { title: "فصل یک".into(), start_ms: 0 }],
        cover: Some(cover.display().to_string()),
        title: "The Kite Runner Tales".into(),
        author: "Ali".into(),
        width: 640,
        height: 360,
        duration_ms: 4000,
        fps: 24,
        ..Default::default()
    }).unwrap();
    assert!(wave.verified, "{wave:?}");
    assert_eq!(wave.chapters.len(), 1);

    let bad = run_audiobook(&AudiobookRequest {
        action: "build".into(),
        output: d.join("x.m4b").display().to_string(),
        ..Default::default()
    });
    assert!(format!("{:?}", bad.unwrap_err()).contains("caller source"));
}
