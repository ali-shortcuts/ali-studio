//! Multi-round-9 integration: gaming + cooking + fitness end
//! to end on synthetic media, verified outputs, named refusals.

use ali_studio::cooking::{run_cooking, CookingRequest, Ingredient, RecipeStep};
use ali_studio::fitness::{run_fitness, Exercise, FitnessRequest};
use ali_studio::gaming::{run_gaming, GameMarker, GamingRequest};
use std::path::{Path, PathBuf};
use std::process::Command;

fn dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("ali-studio-mr9-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn ffmpeg(args: &[&str]) {
    let out = Command::new("ffmpeg").args(args).output().unwrap();
    assert!(out.status.success(), "ffmpeg {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn clip(path: &Path, color: &str, freq: u32, secs: u32) {
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i", &format!("testsrc2=s=640x360:r=30:d={secs}"),
        "-f", "lavfi", "-i", &format!("sine=frequency={freq}:duration={secs}"),
        "-vf", &format!("hue=h={}", if color == "a" { 40 } else { 160 }),
        "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest",
        path.to_str().unwrap(),
    ]);
}

fn beat_music(path: &Path) {
    // Click track at 120 BPM: short bursts every 500 ms.
    ffmpeg(&[
        "-y", "-v", "error", "-f", "lavfi",
        "-i", "aevalsrc='if(lt(mod(t\\,0.5)\\,0.05)\\,sin(2*PI*880*t)*0.9\\,0)':s=44100:d=16",
        "-c:a", "pcm_s16le", path.to_str().unwrap(),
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
fn gaming_full_beat_sync_facecam() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir();
    let src = d.join("game.mp4");
    let cam = d.join("cam.mp4");
    clip(&src, "a", 220, 14);
    clip(&cam, "b", 330, 14);
    let music = d.join("music.wav");
    beat_music(&music);
    let out = d.join("montage.mp4");
    let r = run_gaming(&GamingRequest {
        action: "full".into(),
        source: Some(src.display().to_string()),
        facecam: Some(cam.display().to_string()),
        music_path: Some(music.display().to_string()),
        output: out.display().to_string(),
        player: "ALI".into(),
        game: "بازی".into(),
        markers: vec![
            GameMarker { at_ms: 4000, kind: "kill".into(), label: "کیل اول".into(), pre_ms: 1500, post_ms: 1500 },
            GameMarker { at_ms: 10000, kind: "clutch".into(), label: String::new(), pre_ms: 1500, post_ms: 1500 },
        ],
        beat_sync: true,
        width: 640,
        height: 360,
        fps: 30,
        fa_digits: true,
        ..Default::default()
    })
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.markers, 2);
    assert!(r.facecam);
    assert!(r.beats >= 8, "beats {}", r.beats);
    // intro 2 + segments ~6 + outro 2 = ~10 s.
    assert!((r.duration_ms as i64 - 10000).abs() <= 1200, "{}", r.duration_ms);

    assert!(run_gaming(&GamingRequest {
        action: "montage".into(),
        source: Some(src.display().to_string()),
        output: d.join("x.mp4").display().to_string(),
        ..Default::default()
    })
    .is_err());
}

#[test]
fn cooking_full_and_guide() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir();
    let src = d.join("cook.mp4");
    clip(&src, "a", 262, 8);
    let out = d.join("cooking.mp4");
    let r = run_cooking(&CookingRequest {
        action: "full".into(),
        source: Some(src.display().to_string()),
        output: out.display().to_string(),
        title: "پلو زعفرانی".into(),
        ingredients: vec![
            Ingredient { name: "برنج".into(), amount: "۲ پیمانه".into() },
            Ingredient { name: "زعفران".into(), amount: "کمی".into() },
            Ingredient { name: "روغن".into(), amount: "۳ قاشق".into() },
        ],
        steps: vec![
            RecipeStep { title: "برنج را بشویید".into(), description: "سه بار با آب سرد".into(), duration_ms: 2500, ..Default::default() },
            RecipeStep { title: "دم کنید".into(), description: "روی شعله کم".into(), duration_ms: 2500, timer_s: 1800, ..Default::default() },
        ],
        width: 640,
        height: 360,
        fps: 30,
        fa_digits: true,
        ..Default::default()
    })
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.steps, 2);
    assert_eq!(r.timers, 1);
    // intro 2 + ingredients 2.85 + steps 5 = 9.85 s.
    assert!((r.duration_ms as i64 - 9850).abs() <= 800, "{}", r.duration_ms);

    let guide = d.join("guide.mp4");
    let r = run_cooking(&CookingRequest {
        action: "guide".into(),
        source: Some(src.display().to_string()),
        output: guide.display().to_string(),
        title: "نمای بالا".into(),
        width: 640,
        height: 360,
        fps: 30,
        ..Default::default()
    })
    .unwrap();
    assert!(r.verified, "{r:?}");

    assert!(run_cooking(&CookingRequest {
        action: "guide".into(),
        output: d.join("x.mp4").display().to_string(),
        ..Default::default()
    })
    .is_err());
}

#[test]
fn fitness_full_ducked_beeps() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir();
    let music = d.join("music.wav");
    ffmpeg(&["-y", "-v", "error", "-f", "lavfi", "-i",
        "sine=frequency=440:duration=30", "-af", "volume=0.5", music.to_str().unwrap()]);
    let out = d.join("fitness.mp4");
    let r = run_fitness(&FitnessRequest {
        action: "full".into(),
        music_path: Some(music.display().to_string()),
        output: out.display().to_string(),
        title: "تمرین صبحگاهی".into(),
        exercises: vec![
            Exercise { name: "اسکوات".into(), work_s: 4, rest_s: 2, reps: "۱۵ تکرار".into(), ..Default::default() },
            Exercise { name: "شنا".into(), work_s: 4, rest_s: 2, reps: "۱۰ تکرار".into(), ..Default::default() },
        ],
        rounds: 1,
        prepare_s: 3,
        width: 640,
        height: 360,
        fps: 30,
        fa_digits: true,
        ..Default::default()
    })
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.exercises, 2);
    assert!(r.beeps >= 6, "beeps {}", r.beeps);
    // prepare 3 + work 4 + rest 2 + work 4 + done 3 = 16 s.
    assert!((r.duration_ms as i64 - 16000).abs() <= 800, "{}", r.duration_ms);

    assert!(run_fitness(&FitnessRequest {
        action: "full".into(),
        output: d.join("x.mp4").display().to_string(),
        ..Default::default()
    })
    .is_err());
}
