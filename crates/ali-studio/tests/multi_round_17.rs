//! Multi-round-17: documentary + music practice + language
//! end-to-end on synthetic media.

use ali_studio::documentary::*;
use ali_studio::language::*;
use ali_studio::music_practice::*;
use std::path::PathBuf;
use std::process::Command;

fn dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("ali-studio-mr17-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn ffmpeg(args: &[&str]) {
    let st = Command::new("ffmpeg").args(args).status().unwrap();
    assert!(st.success(), "ffmpeg {args:?}");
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
fn documentary_practice_language_end_to_end() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir();
    let photo = d.join("archive.png");
    ffmpeg(&["-y", "-v", "error", "-f", "lavfi", "-i", "gradients=size=640x360:c0=0x8a6a4a:c1=0x3a2e22:duration=0.1", "-frames:v", "1", photo.to_str().unwrap()]);
    let narration = d.join("narration.wav");
    ffmpeg(&["-y", "-v", "error", "-f", "lavfi", "-i", "sine=frequency=180:duration=12", narration.to_str().unwrap()]);
    let music = d.join("music.wav");
    ffmpeg(&["-y", "-v", "error", "-f", "lavfi", "-i", "sine=frequency=330:duration=12", music.to_str().unwrap()]);

    let doc_out = d.join("doc.mp4");
    let r = run_documentary(&DocumentaryRequest {
        action: "full".into(),
        output: doc_out.display().to_string(),
        title: "سرزمین ما".into(),
        subtitle: "A short history".into(),
        scenes: vec![DocScene {
            image: photo.display().to_string(),
            title: "Old town".into(),
            text: "The market at dawn.".into(),
            year: "1953".into(),
            place: "Kabul".into(),
            hold_ms: 2500,
            ..Default::default()
        }],
        narration_path: Some(narration.display().to_string()),
        music_path: Some(music.display().to_string()),
        places: vec![
            DocPlace { name: "Kabul".into(), lat: 34.53, lon: 69.17 },
            DocPlace { name: "Herat".into(), lat: 34.35, lon: 62.20 },
        ],
        events: vec![
            DocEvent { year: "1919".into(), label: "Independence".into() },
            DocEvent { year: "2026".into(), label: "Today".into() },
        ],
        credits: vec!["# Credits".into(), "Director — Ali".into()],
        width: 640,
        height: 360,
        fps: 15,
        ..Default::default()
    })
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert!(r.music_ducked);
    assert_eq!(r.archival_photos, 1);
    assert_eq!(r.map_places, 2);

    // Music practice: slow loop + chords + tuner on 220 Hz.
    let tone = d.join("tone.wav");
    ffmpeg(&["-y", "-v", "error", "-f", "lavfi", "-i", "sine=frequency=220:duration=4", tone.to_str().unwrap()]);
    let prac_out = d.join("practice.mp4");
    let r = run_music_practice(&MusicPracticeRequest {
        action: "full".into(),
        output: prac_out.display().to_string(),
        title: "Practice".into(),
        audio_path: Some(tone.display().to_string()),
        sections: vec![PracticeSection {
            name: "Verse".into(),
            start_ms: 0,
            end_ms: 2000,
            speed: 0.5,
            repeats: 2,
            chord: "Am".into(),
            notes: vec!["A".into(), "C".into(), "E".into()],
        }],
        bpm: 90.0,
        with_metronome: true,
        width: 640,
        height: 360,
        fps: 15,
        ..Default::default()
    })
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.loops, 2);
    assert!((r.duration_ms as i64 - 8000).abs() <= 700, "{}", r.duration_ms);

    let tuner_out = d.join("tuner.mp4");
    let r = run_music_practice(&MusicPracticeRequest {
        action: "tuner".into(),
        output: tuner_out.display().to_string(),
        audio_path: Some(tone.display().to_string()),
        target_note: "A3".into(),
        width: 640,
        height: 360,
        duration_ms: 3000,
        fps: 15,
        ..Default::default()
    })
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert!((r.pitch_hz - 220.0).abs() < 5.0, "{}", r.pitch_hz);
    assert_eq!(r.pitch_note, "A3");

    // Language: shadowing + vocab, pronunciation compare.
    let learner = d.join("learner.wav");
    ffmpeg(&["-y", "-v", "error", "-f", "lavfi", "-i", "sine=frequency=233:duration=3", learner.to_str().unwrap()]);
    let lang_out = d.join("lang.mp4");
    let r = run_language(&LanguageRequest {
        action: "full".into(),
        output: lang_out.display().to_string(),
        title: "English".into(),
        source_path: Some(tone.display().to_string()),
        sentences: vec![Sentence {
            text: "Hello, how are you?".into(),
            translation: "سلام، چطوری؟".into(),
            start_ms: 0,
            end_ms: 2000,
            repeats: 2,
            gap_ms: 1500,
        }],
        vocab: vec![VocabCard {
            word: "journey".into(),
            meaning: "سفر".into(),
            example: "A long journey.".into(),
            hold_ms: 2000,
        }],
        width: 640,
        height: 360,
        fps: 15,
        ..Default::default()
    })
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.shadow_plays, 2);
    assert_eq!(r.dual_lines, 1);

    let pron_out = d.join("pronounce.mp4");
    let r = run_language(&LanguageRequest {
        action: "pronunciation".into(),
        output: pron_out.display().to_string(),
        source_path: Some(tone.display().to_string()),
        learner_path: Some(learner.display().to_string()),
        width: 640,
        height: 360,
        duration_ms: 4000,
        fps: 15,
        ..Default::default()
    })
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert!((r.reference_pitch_hz - 220.0).abs() < 5.0);
    assert!((r.learner_pitch_hz - 233.0).abs() < 6.0);
}
