//! Multi-round-8 integration: event + news + education end to
//! end on synthetic media (ffmpeg lavfi), verified outputs and
//! named refusals.

use ali_studio::education::{run_education, EducationRequest, Flashcard, LessonChapter, QuizQuestion};
use ali_studio::event::{run_event, CreditLine, EventPhoto, EventRequest};
use ali_studio::news::{run_news, NewsRequest, WeatherCity};
use std::path::{Path, PathBuf};
use std::process::Command;

fn dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("ali-studio-mr8-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn ffmpeg(args: &[&str]) {
    let out = Command::new("ffmpeg").args(args).output().unwrap();
    assert!(out.status.success(), "ffmpeg {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn photo(path: &Path, color: &str) {
    ffmpeg(&[
        "-y", "-v", "error", "-f", "lavfi",
        "-i", &format!("color=c={color}:s=640x480"),
        "-frames:v", "1", path.to_str().unwrap(),
    ]);
}

fn clip(path: &Path, color: &str, freq: u32, secs: u32) {
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i", &format!("color=c={color}:s=640x360:r=30:d={secs}"),
        "-f", "lavfi", "-i", &format!("sine=frequency={freq}:duration={secs}"),
        "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest",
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
fn event_full_duck_and_highlight() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir();
    let (p1, p2) = (d.join("a.png"), d.join("b.png"));
    photo(&p1, "0x8a5a7a");
    photo(&p2, "0x5a7a8a");
    let speech = d.join("speech.wav");
    let music = d.join("music.wav");
    ffmpeg(&["-y", "-v", "error", "-f", "lavfi", "-i",
        "sine=frequency=220:duration=4", "-af", "volume=0.6", speech.to_str().unwrap()]);
    ffmpeg(&["-y", "-v", "error", "-f", "lavfi", "-i",
        "sine=frequency=440:duration=4", "-af", "volume=0.4", music.to_str().unwrap()]);
    let out = d.join("event.mp4");
    let r = run_event(&EventRequest {
        action: "full".into(),
        output: out.display().to_string(),
        photos: vec![
            EventPhoto { path: p1.display().to_string(), caption: "آغاز".into(), duration_ms: 1500 },
            EventPhoto { path: p2.display().to_string(), caption: "جشن".into(), duration_ms: 1500 },
        ],
        title: "علی و مریم".into(),
        subtitle: "جشن عروسی".into(),
        date: "1405/01/01".into(),
        venue: "کابل".into(),
        credits: vec![
            CreditLine { role: "فیلم‌بردار".into(), name: "علی".into() },
            CreditLine { role: "موسیقی".into(), name: "گروه".into() },
        ],
        thanks: "سپاس از حضور شما".into(),
        speech_path: Some(speech.display().to_string()),
        music_path: Some(music.display().to_string()),
        width: 640,
        height: 360,
        fps: 30,
        fa_digits: true,
        ..Default::default()
    })
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.photos, 2);
    assert!(r.measured_lufs.is_some());
    // intro 3000 + photos 3000 + credits 3700 = 9700ms.
    assert!((r.duration_ms as i64 - 9700).abs() <= 700, "{}", r.duration_ms);

    // Duck audio-only.
    let duck_out = d.join("duck.wav");
    let r = run_event(&EventRequest {
        action: "duck".into(),
        output: duck_out.display().to_string(),
        speech_path: Some(speech.display().to_string()),
        music_path: Some(music.display().to_string()),
        ..Default::default()
    })
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert!(r.measured_lufs.is_some());

    // Highlight from a caller clip.
    let src = d.join("src.mp4");
    clip(&src, "0x334455", 330, 8);
    let hl = d.join("highlight.mp4");
    let r = run_event(&EventRequest {
        action: "highlight".into(),
        output: hl.display().to_string(),
        source: Some(src.display().to_string()),
        target_ms: 4000,
        ..Default::default()
    })
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert!(r.duration_ms >= 3000 && r.duration_ms <= 5500);

    // Refusals.
    assert!(run_event(&EventRequest {
        action: "full".into(),
        output: d.join("x.mp4").display().to_string(),
        ..Default::default()
    })
    .is_err());
}

#[test]
fn news_full_split_weather() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir();
    let a = d.join("anchor.mp4");
    let b = d.join("guest.mp4");
    clip(&a, "0x223a55", 200, 4);
    clip(&b, "0x553a22", 300, 4);
    let out = d.join("news.mp4");
    let r = run_news(&NewsRequest {
        action: "full".into(),
        output: out.display().to_string(),
        source: Some(a.display().to_string()),
        channel: "خبر".into(),
        headline: "خبر فوری از کابل".into(),
        name: "علی حکمی".into(),
        title: "گزارشگر".into(),
        location: "کابل".into(),
        ticker_items: vec!["هوای فردا آفتابی".into(), "بازار امروز".into()],
        width: 640,
        height: 360,
        fps: 30,
        ..Default::default()
    })
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert!((r.duration_ms as i64 - 4000).abs() <= 700);

    let split = d.join("split.mp4");
    let r = run_news(&NewsRequest {
        action: "split".into(),
        output: split.display().to_string(),
        source: Some(a.display().to_string()),
        second_source: Some(b.display().to_string()),
        left_name: "مجری".into(),
        right_name: "مهمان".into(),
        width: 640,
        height: 360,
        fps: 30,
        duration_ms: 3000,
        ..Default::default()
    })
    .unwrap();
    assert!(r.verified, "{r:?}");

    let weather = d.join("weather.mp4");
    let r = run_news(&NewsRequest {
        action: "weather".into(),
        output: weather.display().to_string(),
        headline: "هواشناسی".into(),
        cities: vec![
            WeatherCity { city: "کابل".into(), temp: "18°".into(), condition: "آفتابی".into(), x: 0.62, y: 0.38 },
            WeatherCity { city: "هرات".into(), temp: "24°".into(), condition: "ابری".into(), x: 0.18, y: 0.42 },
            WeatherCity { city: "مزار".into(), temp: "21°".into(), condition: "بارانی".into(), x: 0.55, y: 0.15 },
        ],
        width: 640,
        height: 360,
        fps: 30,
        duration_ms: 3000,
        fa_digits: true,
        ..Default::default()
    })
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.cities, 3);

    assert!(run_news(&NewsRequest {
        action: "weather".into(),
        output: d.join("x.mp4").display().to_string(),
        ..Default::default()
    })
    .is_err());
}

#[test]
fn education_full_and_worksheet() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir();
    let out = d.join("lesson.mp4");
    let ws = d.join("worksheet.html");
    let r = run_education(&EducationRequest {
        action: "full".into(),
        output: out.display().to_string(),
        worksheet_output: Some(ws.display().to_string()),
        title: "ریاضی پایه".into(),
        subject: "جمع و تفریق".into(),
        chapters: vec![
            LessonChapter { title: "جمع".into(), description: "با مثال".into(), duration_ms: 0 },
            LessonChapter { title: "تفریق".into(), description: String::new(), duration_ms: 0 },
        ],
        questions: vec![QuizQuestion {
            question: "۲ + ۳ چند می‌شود؟".into(),
            options: vec!["۴".into(), "۵".into(), "۶".into(), "۷".into()],
            correct_index: 1,
            explanation: "دو به‌علاوه سه برابر پنج است".into(),
        }],
        cards: vec![
            Flashcard { front: "کتاب".into(), back: "book".into(), hint: "خواندنی".into() },
            Flashcard { front: "آب".into(), back: "water".into(), hint: String::new() },
        ],
        countdown_s: 3,
        width: 640,
        height: 360,
        fps: 30,
        fa_digits: true,
        ..Default::default()
    })
    .unwrap();
    assert!(r.verified, "{r:?}");
    // intro 1800 + chapters 5600 + quiz 6400 + cards 7200.
    assert!((r.duration_ms as i64 - 21000).abs() <= 700, "{}", r.duration_ms);
    let html = std::fs::read_to_string(&ws).unwrap();
    assert!(html.contains("Answer key"));
    assert!(html.contains("B) ۵"));

    let ws2 = d.join("only.html");
    let r = run_education(&EducationRequest {
        action: "worksheet".into(),
        output: ws2.display().to_string(),
        title: "تمرین".into(),
        questions: vec![QuizQuestion {
            question: "پایتخت افغانستان؟".into(),
            options: vec!["هرات".into(), "کابل".into()],
            correct_index: 1,
            explanation: String::new(),
        }],
        ..Default::default()
    })
    .unwrap();
    assert!(r.verified);

    assert!(run_education(&EducationRequest {
        action: "quiz".into(),
        output: d.join("x.mp4").display().to_string(),
        ..Default::default()
    })
    .is_err());
}
