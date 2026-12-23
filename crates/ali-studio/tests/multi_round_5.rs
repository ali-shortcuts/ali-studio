//! Multi-round-5 integration: podcast (align/mix/clean/
//! chapters/audiogram/transcript-edit), tutorial (cursor/
//! zoom/keys/blur/full) and dataviz (bar/line/pie/counter +
//! transparent) rendered for real on synthetic media.

use ali_studio::dataviz::{run_dataviz, DatavizRequest};
use ali_studio::podcast::{run_podcast, PodcastRequest};
use ali_studio::tutorial::{run_tutorial, TutorialRequest};
use std::path::{Path, PathBuf};
use std::process::Command;

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ali-studio-mr5-{name}-{}", std::process::id()));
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

fn pod_req(action: &str, output: &Path) -> PodcastRequest {
    serde_json::from_value(serde_json::json!({
        "action": action,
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
fn podcast_end_to_end() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("podcast");
    // Shared signal: bursts so correlation has structure.
    // Track A: bursts at 0.5/2.0/3.5s. Track B: same, delayed
    // 700 ms (started earlier -> content lags? B has extra
    // head silence, so B content is later in file).
    let burst = |path: &Path, delay_ms: u32, freq: u32| {
        let delay = delay_ms as f64 / 1000.0;
        let fc = format!(
            "[0:a]atrim=0:0.4,adelay={}[a];[1:a]atrim=0:0.4,adelay={}[b];\
             [2:a]atrim=0:0.4,adelay={}[c];[a][b][c]amix=inputs=3:normalize=0,\
             apad=whole_dur=6[aout]",
            ((0.5 + delay) * 1000.0) as u32,
            ((2.0 + delay) * 1000.0) as u32,
            ((3.5 + delay) * 1000.0) as u32,
        );
        ffmpeg(&[
            "-y", "-v", "error",
            "-f", "lavfi", "-i", &format!("sine=frequency={freq}:duration=6"),
            "-f", "lavfi", "-i", &format!("sine=frequency={}:duration=6", freq + 110),
            "-f", "lavfi", "-i", &format!("sine=frequency={}:duration=6", freq + 220),
            "-filter_complex", &fc,
            "-map", "[aout]", "-c:a", "pcm_s16le",
            &path.to_string_lossy(),
        ]);
    };
    let a = d.join("host.wav");
    let b = d.join("guest.wav");
    burst(&a, 0, 440);
    burst(&b, 700, 440);

    // Align: guest content lags by ~700 ms, placement trims it.
    let mut r = pod_req("align", &d.join("unused.mp3"));
    r.output = String::new();
    r.tracks = serde_json::from_value(serde_json::json!([
        {"path": a.to_string_lossy(), "name": "host"},
        {"path": b.to_string_lossy(), "name": "guest"},
    ]))
    .unwrap();
    let res = run_podcast(&r).unwrap();
    assert!(res.verified, "{res:?}");
    let off = res.tracks[1].offset_ms;
    assert!((off + 700).abs() <= 120, "placement offset {off}");
    assert!(res.tracks[1].correlation.unwrap() > 0.5);

    // Mix aligned + chapters embedded.
    let out = d.join("episode.mp3");
    let mut r = pod_req("mix", &out);
    r.align = true;
    r.tracks = serde_json::from_value(serde_json::json!([
        {"path": a.to_string_lossy(), "name": "host", "pan": -0.3},
        {"path": b.to_string_lossy(), "name": "guest", "pan": 0.3, "gain_db": -2.0},
    ]))
    .unwrap();
    r.chapters = serde_json::from_value(serde_json::json!([
        {"start_ms": 0, "title": "شروع"},
        {"start_ms": 3000, "title": "بخش دوم"},
    ]))
    .unwrap();
    let res = run_podcast(&r).unwrap();
    assert!(res.verified, "{res:?}");
    assert!(res.youtube_chapters.contains("0:00 شروع"));
    assert!((res.measured_lufs.unwrap() + 16.0).abs() <= 1.5);

    // Clean by measured silence: bursts + long silences shrink.
    let out = d.join("clean.wav");
    let mut r = pod_req("clean", &out);
    r.source = Some(a.to_string_lossy().into_owned());
    let res = run_podcast(&r).unwrap();
    assert!(res.duration_ms < res.source_duration_ms, "{res:?}");
    assert!(res.verified);

    // Transcript-edit: caller words, filler + explicit cut.
    let out = d.join("edited.wav");
    let mut r = pod_req("transcript-edit", &out);
    r.source = Some(a.to_string_lossy().into_owned());
    r.remove_fillers = true;
    r.words = serde_json::from_value(serde_json::json!([
        {"start_ms": 400, "end_ms": 900, "text": "سلام"},
        {"start_ms": 1000, "end_ms": 1200, "text": "am"}, // transliterated fa filler: shipped product is English-only, no Arabic-script word list is compiled in
        {"start_ms": 1900, "end_ms": 2400, "text": "دنیا"},
        {"start_ms": 3400, "end_ms": 3900, "text": "پایان"},
    ]))
    .unwrap();
    r.cut_ranges = serde_json::from_value(serde_json::json!([
        {"start_ms": 3300, "end_ms": 6000}
    ]))
    .unwrap();
    let res = run_podcast(&r).unwrap();
    assert_eq!(res.removed_fillers, 1);
    assert_eq!(res.cleaned_text, "سلام دنیا");
    assert!(res.verified, "{res:?}");

    // No transcript = named refusal.
    let mut r = pod_req("transcript-edit", &d.join("nope.wav"));
    r.source = Some(a.to_string_lossy().into_owned());
    assert_eq!(run_podcast(&r).unwrap_err().mcp_kind(), "unsupported");

    // Chapters auto from silence gaps.
    let out = d.join("chaptered.m4a");
    let mut r = pod_req("chapters", &out);
    r.source = Some(a.to_string_lossy().into_owned());
    r.auto_chapters = true;
    r.min_chapter_ms = 1500;
    let res = run_podcast(&r).unwrap();
    assert!(res.chapters.len() >= 2, "{res:?}");
    assert!(res.verified);

    // Audiogram with cover + fa title.
    let cover = d.join("cover.png");
    ffmpeg(&[
        "-y", "-v", "error", "-f", "lavfi",
        "-i", "gradients=s=800x800:c0=0x1a1a3a:c1=0x5a2a6a:duration=0.1",
        "-frames:v", "1", &cover.to_string_lossy(),
    ]);
    let out = d.join("audiogram.mp4");
    let mut r = pod_req("audiogram", &out);
    r.source = Some(a.to_string_lossy().into_owned());
    r.cover = Some(cover.to_string_lossy().into_owned());
    r.title = "پادکست علی".into();
    r.subtitle = "قسمت اول".into();
    r.width = 720;
    r.height = 720;
    let res = run_podcast(&r).unwrap();
    assert!(res.verified, "{res:?}");
    assert_eq!((res.width, res.height), (720, 720));
}

#[test]
fn tutorial_end_to_end() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("tutorial");
    let src = d.join("screen.mp4");
    // Moving white box on dark background + tone.
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i",
        "color=c=0x202028:s=640x360:r=30:d=4",
        "-f", "lavfi", "-i", "color=c=white:s=60x60:r=30:d=4",
        "-f", "lavfi", "-i", "sine=frequency=330:duration=4",
        // Overlay x is per-frame; drawbox x is config-time only and
        // its `t` is thickness, so drawbox=x='50+100*t' fails on
        // ffmpeg 9.1. Clamp inside the 640px frame.
        "-filter_complex", "[0:v][1:v]overlay=x='min(50+100*t,570)':y=150[v]",
        "-map", "[v]", "-map", "2:a",
        "-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p",
        "-c:a", "aac", "-shortest",
        &src.to_string_lossy(),
    ]);
    let spec = serde_json::json!({
        "action": "full",
        "source": src.to_string_lossy(),
        "output": d.join("annotated.mp4").to_string_lossy(),
        "events": [
            {"at_ms": 0, "kind": "move", "x": 0.15, "y": 0.5},
            {"at_ms": 1500, "kind": "click", "x": 0.45, "y": 0.5},
            {"at_ms": 3000, "kind": "move", "x": 0.75, "y": 0.5},
            {"at_ms": 1600, "kind": "key", "text": "Ctrl+S ذخیره", "duration_ms": 1500}
        ],
        "zooms": [
            {"start_ms": 1000, "end_ms": 3000, "x": 0.45, "y": 0.5, "zoom": 2.0, "ease_ms": 400}
        ],
        "blurs": [
            {"start_ms": 0, "end_ms": 4000, "x": 0.85, "y": 0.15, "w": 0.25, "h": 0.2,
             "track": [{"at_ms": 0, "x": 0.85, "y": 0.15}, {"at_ms": 4000, "x": 0.8, "y": 0.2}]}
        ]
    });
    let req: TutorialRequest = serde_json::from_value(spec).unwrap();
    let res = run_tutorial(&req).unwrap();
    assert!(res.verified, "{res:?}");
    assert_eq!((res.moves, res.clicks, res.keys, res.zooms, res.blurs), (2, 1, 1, 1, 1));

    // Cursor without events refuses unsupported.
    let req: TutorialRequest = serde_json::from_value(serde_json::json!({
        "action": "cursor",
        "source": src.to_string_lossy(),
        "output": d.join("nope.mp4").to_string_lossy(),
    }))
    .unwrap();
    assert_eq!(run_tutorial(&req).unwrap_err().mcp_kind(), "unsupported");
}

#[test]
fn dataviz_end_to_end() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("dataviz");
    let csv = d.join("data.csv");
    std::fs::write(&csv, "label,value\nفروردین,120\nاردیبهشت,190\nخرداد,160\nتیر,240\n").unwrap();
    for action in ["bar", "line", "pie"] {
        let req: DatavizRequest = serde_json::from_value(serde_json::json!({
            "action": action,
            "output": d.join(format!("{action}.mp4")).to_string_lossy(),
            "csv_path": csv.to_string_lossy(),
            "title": "فروش ماهانه",
            "width": 960, "height": 540, "duration_ms": 2000,
            "fa_digits": true,
        }))
        .unwrap();
        let res = run_dataviz(&req).unwrap();
        assert!(res.verified, "{action}: {res:?}");
        assert_eq!(res.points, 4);
    }
    // Counter from JSON.
    let req: DatavizRequest = serde_json::from_value(serde_json::json!({
        "action": "counter",
        "output": d.join("counter.mp4").to_string_lossy(),
        "data": [{"label": "بازدید", "value": 125000}],
        "title": "رشد کانال",
        "suffix": "+",
        "fa_digits": true,
        "width": 960, "height": 540, "duration_ms": 2000,
    }))
    .unwrap();
    let res = run_dataviz(&req).unwrap();
    assert!(res.verified, "{res:?}");

    // Transparent bar chart -> qtrle argb verified.
    let req: DatavizRequest = serde_json::from_value(serde_json::json!({
        "action": "bar",
        "output": d.join("chart.mov").to_string_lossy(),
        "csv_path": csv.to_string_lossy(),
        "transparent": true,
        "width": 640, "height": 360, "duration_ms": 1500,
    }))
    .unwrap();
    let res = run_dataviz(&req).unwrap();
    assert!(res.verified && res.transparent, "{res:?}");
    assert!(res.pix_fmt.contains("argb"), "{}", res.pix_fmt);

    // Transparent webm refused (alpha dropped, never faked).
    let req: DatavizRequest = serde_json::from_value(serde_json::json!({
        "action": "bar",
        "output": d.join("chart.webm").to_string_lossy(),
        "csv_path": csv.to_string_lossy(),
        "transparent": true,
    }))
    .unwrap();
    assert_eq!(run_dataviz(&req).unwrap_err().mcp_kind(), "unsupported");

    // No data refused.
    let req: DatavizRequest = serde_json::from_value(serde_json::json!({
        "action": "bar",
        "output": d.join("empty.mp4").to_string_lossy(),
    }))
    .unwrap();
    assert_eq!(run_dataviz(&req).unwrap_err().mcp_kind(), "input");
}
