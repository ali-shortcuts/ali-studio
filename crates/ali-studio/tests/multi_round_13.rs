//! Multi-round-13 integration: music-video + interview +
//! travel-vlog end to end on synthetic media.

use ali_studio::interview::{run_interview, InterviewLine, InterviewRequest};
use ali_studio::lyric_video::{LyricLine, LyricWord};
use ali_studio::map_route::Coord;
use ali_studio::music_video::{run_music_video, MusicVideoRequest};
use ali_studio::travel_vlog::{
    run_travel_vlog, BudgetItem, SpeedKey, TravelDay, TravelPhoto, TravelVlogRequest,
};
use std::path::{Path, PathBuf};
use std::process::Command;

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ali-studio-mr13-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn ffmpeg(args: &[&str]) {
    let out = Command::new("ffmpeg").args(args).output().unwrap();
    assert!(out.status.success(), "ffmpeg {args:?}: {}",
        String::from_utf8_lossy(&out.stderr));
}

fn clip(path: &Path, color: &str, seconds: &str, audio_expr: Option<&str>) {
    let video = format!("color=c={color}:s=640x360:r=24:d={seconds}");
    // Moving white box via overlay: drawbox geometry is evaluated
    // once at config time and its `t` is the thickness, not time,
    // so `drawbox=x='40+70*t'` is out of range on ffmpeg 9.1
    // ("Position, size or thickness out of range"). Overlay `x`
    // is per-frame; clamp so the 90px box stays inside 640px.
    let box_src = format!("color=c=white:s=90x90:r=24:d={seconds}");
    let mut args = vec![
        "-y", "-v", "error", "-f", "lavfi", "-i", &video,
        "-f", "lavfi", "-i", &box_src,
    ];
    let audio;
    if let Some(expr) = audio_expr {
        audio = format!("aevalsrc='{expr}':s=48000:d={seconds}");
        args.extend(["-f", "lavfi", "-i", &audio]);
    }
    args.extend([
        "-filter_complex",
        "[0:v][1:v]overlay=x='min(40+70*t,540)':y=130[v]",
        "-map", "[v]",
        "-c:v", "libx264", "-pix_fmt", "yuv420p",
    ]);
    if audio_expr.is_some() {
        args.extend(["-map", "2:a", "-c:a", "aac", "-shortest"]);
    }
    args.push(path.to_str().unwrap());
    ffmpeg(&args);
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
fn music_video_full_and_refusal() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("mv");
    let a = d.join("a.mp4");
    let b = d.join("b.mp4");
    clip(&a, "0x204060", "6", None);
    clip(&b, "0x602040", "6", None);
    let music = d.join("song.wav");
    ffmpeg(&[
        "-y", "-v", "error", "-f", "lavfi", "-i",
        "aevalsrc='if(lt(mod(t,0.5),0.07),0.9*sin(2*PI*180*t),0.04*sin(2*PI*440*t))':s=48000:d=6",
        music.to_str().unwrap(),
    ]);
    let out = d.join("mv.mp4");
    let r = run_music_video(&MusicVideoRequest {
        action: "full".into(),
        output: out.display().to_string(),
        sources: vec![a.display().to_string(), b.display().to_string()],
        music_path: Some(music.display().to_string()),
        title: "My Song".into(),
        artist: "Ali".into(),
        lines: vec![LyricLine {
            start_ms: 500,
            end_ms: 4500,
            text: "hello bright world".into(),
            words: vec![
                LyricWord { start_ms: 500, end_ms: 1800, text: "hello".into() },
                LyricWord { start_ms: 1800, end_ms: 3200, text: "bright".into() },
                LyricWord { start_ms: 3200, end_ms: 4500, text: "world".into() },
            ],
        }],
        width: 640,
        height: 360,
        fps: 24,
        ..Default::default()
    }).unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.clips, 2);
    assert!(r.beats >= 4, "{r:?}");
    assert!(r.cuts_ms.iter().any(|c| *c > 0 && *c < r.duration_ms), "{r:?}");
    assert_eq!(r.lyric_lines, 1);
    let bad = run_music_video(&MusicVideoRequest {
        action: "full".into(),
        output: d.join("x.mp4").display().to_string(),
        sources: vec![a.display().to_string()],
        ..Default::default()
    });
    assert!(format!("{:?}", bad.unwrap_err()).contains("caller music"));
}

#[test]
fn interview_full_and_refusal() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("iv");
    let a = d.join("host.mp4");
    let b = d.join("guest.mp4");
    clip(&a, "0x802020", "6",
        Some("if(lt(t,3),0.75*sin(2*PI*220*t),0.015*sin(2*PI*220*t))"));
    clip(&b, "0x202080", "6",
        Some("if(lt(t,3),0.015*sin(2*PI*330*t),0.75*sin(2*PI*330*t))"));
    let out = d.join("interview.mp4");
    let r = run_interview(&InterviewRequest {
        action: "full".into(),
        output: out.display().to_string(),
        cam_a: Some(a.display().to_string()),
        cam_b: Some(b.display().to_string()),
        name_a: "Ali".into(),
        role_a: "Host".into(),
        name_b: "Guest".into(),
        role_b: "Filmmaker".into(),
        title: "Cinema Talk".into(),
        lines: vec![InterviewLine {
            speaker: "b".into(),
            start_ms: 3600,
            end_ms: 5600,
            text: "Start with the story".into(),
            quote: true,
        }],
        width: 640,
        height: 360,
        fps: 24,
        ..Default::default()
    }).unwrap();
    assert!(r.verified, "{r:?}");
    assert!(r.switches.len() >= 2, "{r:?}");
    assert!(r.speaker_a_ms > 0 && r.speaker_b_ms > 0, "{r:?}");
    assert_eq!(r.quote_cards, 1);
    let bad = run_interview(&InterviewRequest {
        action: "auto-switch".into(),
        output: d.join("x.mp4").display().to_string(),
        cam_a: Some(a.display().to_string()),
        ..Default::default()
    });
    assert!(format!("{:?}", bad.unwrap_err()).contains("cam_a and cam_b"));
}

#[test]
fn travel_vlog_full_and_refusal() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("tv");
    let source = d.join("trip.mp4");
    clip(&source, "0x206040", "9",
        Some("0.12*sin(2*PI*392*t)"));
    let mut photos = Vec::new();
    for (i, color) in ["0xd08030", "0x3060a0"].iter().enumerate() {
        let p = d.join(format!("photo{i}.png"));
        let input = format!("color=c={color}:s=640x360");
        ffmpeg(&[
            "-y", "-v", "error", "-f", "lavfi", "-i", &input,
            "-frames:v", "1", p.to_str().unwrap(),
        ]);
        photos.push(TravelPhoto {
            path: p.display().to_string(),
            label: format!("Stop {}", i + 1),
            day: (i + 1) as u32,
            at_ms: 3600 + i as u64 * 1800,
            hold_ms: 1400,
        });
    }
    let out = d.join("vlog.mp4");
    let r = run_travel_vlog(&TravelVlogRequest {
        action: "full".into(),
        output: out.display().to_string(),
        sources: vec![source.display().to_string()],
        title: "Bamiyan Trip".into(),
        destination: "Bamiyan".into(),
        coords: vec![
            Coord { lat: 34.5260, lon: 69.1777, label: "Kabul".into(), ele: None },
            Coord { lat: 34.7300, lon: 68.6000, label: "Pass".into(), ele: None },
            Coord { lat: 34.8216, lon: 67.8275, label: "Bamiyan".into(), ele: None },
        ],
        days: vec![
            TravelDay {
                day: 1, title: "Arrival".into(), location: "Bamiyan".into(),
                start_ms: 0, end_ms: 4500,
            },
            TravelDay {
                day: 2, title: "Lakes".into(), location: "Band-e Amir".into(),
                start_ms: 4500, end_ms: 9000,
            },
        ],
        photos,
        budget: vec![
            BudgetItem { label: "Hotel".into(), amount: 120.0, currency: "USD".into(), day: 1 },
            BudgetItem { label: "Food".into(), amount: 30.0, currency: "USD".into(), day: 2 },
        ],
        speed_keys: vec![
            SpeedKey { at_ms: 0, speed: 1.0 },
            SpeedKey { at_ms: 4500, speed: 1.6 },
            SpeedKey { at_ms: 9000, speed: 1.0 },
        ],
        width: 640,
        height: 360,
        duration_ms: 9000,
        fps: 24,
        ..Default::default()
    }).unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.photos, 2);
    assert_eq!(r.chapters.len(), 2);
    assert!(r.distance_m > 100_000.0, "{r:?}");
    assert_eq!(r.budget_totals, vec![("USD".into(), 150.0)]);
    assert!(r.youtube_chapters.contains("Day 2"));
    let bad = run_travel_vlog(&TravelVlogRequest {
        action: "budget".into(),
        output: d.join("x.mp4").display().to_string(),
        ..Default::default()
    });
    assert!(format!("{:?}", bad.unwrap_err()).contains("caller budget"));
}
