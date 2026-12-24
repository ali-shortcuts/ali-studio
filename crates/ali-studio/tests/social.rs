//! Social round integration: safe-zone still, caption style
//! pack (hormozi + minimal), hook, progress bar, loop-point
//! detection on a synthetic looping clip, thumbnail A/B
//! variants, and the deterministic keyword draft — rendered
//! for real on synthetic media, ffprobe-verified by the
//! module itself.

use ali_studio::social::{run_social, SocialRequest};
use std::path::{Path, PathBuf};
use std::process::Command;

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ali-studio-social-{name}-{}", std::process::id()));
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

/// 6s vertical clip: testsrc2 + sine tone.
fn clip(path: &Path) {
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i", "testsrc2=size=540x960:rate=30:duration=6",
        "-f", "lavfi", "-i", "sine=frequency=440:duration=6",
        "-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p",
        "-c:a", "aac", "-shortest",
        &path.to_string_lossy(),
    ]);
}

fn req(action: &str, source: &Path, output: &Path) -> SocialRequest {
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
fn social_end_to_end() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("e2e");
    let src = d.join("src.mp4");
    clip(&src);
    let srt = d.join("subs.srt");
    std::fs::write(&srt, "1\n00:00:00,000 --> 00:00:02,000\nhello brave new world\n\n\
                           2\n00:00:02,000 --> 00:00:04,000\nediting video every day\n")
        .unwrap();

    // Safe-zone still + blank canvas.
    let mut r = req("safe-zone", &src, &d.join("zones.png"));
    r.platform = "tiktok".into();
    let res = run_social(&r).unwrap();
    assert!(res.verified && res.zones.len() == 3);
    assert_eq!((res.width, res.height), (540, 960));
    let mut r = req("safe-zone", &src, &d.join("zones-blank.png"));
    r.source = None;
    r.platform = "reels".into();
    let res = run_social(&r).unwrap();
    assert_eq!((res.width, res.height), (1080, 1920));
    let mut r = req("safe-zone", &src, &d.join("zones-bad.png"));
    r.platform = "myspace".into();
    assert!(run_social(&r).is_err());

    // Caption style pack.
    for style in ["hormozi", "karaoke", "minimal", "bold"] {
        let mut r = req("captions", &src, &d.join(format!("cap-{style}.mp4")));
        r.style = style.into();
        r.srt_path = Some(srt.to_string_lossy().into_owned());
        let res = run_social(&r).unwrap();
        assert!(res.verified, "{style}: {res:?}");
        assert_eq!(res.measured_ms.map(|m| m / 1000), Some(6));
    }
    let mut r = req("captions", &src, &d.join("cap-bad.mp4"));
    r.style = "fancy".into();
    r.srt_path = Some(srt.to_string_lossy().into_owned());
    assert!(run_social(&r).is_err());

    // Hook (question template, ASCII punctuation) + progress bar.
    let mut r = req("hook", &src, &d.join("hook.mp4"));
    r.text = "این ترفند تدوین".into();
    r.template = "question".into();
    let res = run_social(&r).unwrap();
    assert!(res.verified && res.notes[0].contains("?"), "{:?}", res.notes);
    let res = run_social(&req("progress-bar", &src, &d.join("progress.mp4"))).unwrap();
    assert!(res.verified);

    // Thumbnails A/B: 4 variants.
    let mut r = req("thumbnails", &src, &d.join("thumb"));
    r.text = "BIG EDIT".into();
    r.variants = 4;
    let res = run_social(&r).unwrap();
    assert_eq!(res.outputs.len(), 4);
    for o in &res.outputs {
        assert!(Path::new(o).is_file(), "{o}");
    }

    // Draft fa + en, written to file.
    let mut r = req("draft", &src, &d.join("draft.txt"));
    r.source = None;
    r.transcript = "تدوین ویدیو خیلی خوب است. تدوین هر روز ویدیو را بهتر می کند.".into();
    let res = run_social(&r).unwrap();
    assert_eq!(res.keywords[0], "تدوین");
    assert!(std::fs::read_to_string(d.join("draft.txt")).unwrap().contains("#تدوین"));

    // Unknown action refuses.
    assert!(run_social(&req("viral", &src, &d.join("x.mp4"))).is_err());
}

#[test]
fn loop_point_on_synthetic_loop() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("loop");
    // 2s of moving pattern repeated twice = perfect loop at 2s,
    // then 1s of a different colour so the tail differs.
    let part = d.join("part.mp4");
    ffmpeg(&[
        "-y", "-v", "error", "-f", "lavfi",
        "-i", "testsrc2=size=320x240:rate=30:duration=2",
        "-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p",
        &part.to_string_lossy(),
    ]);
    let src = d.join("loop.mp4");
    ffmpeg(&[
        "-y", "-v", "error",
        "-stream_loop", "1", "-i", &part.to_string_lossy(),
        "-f", "lavfi", "-i", "color=c=red:size=320x240:rate=30:duration=1",
        "-filter_complex", "[0:v][1:v]concat=n=2:v=1:a=0[v]",
        "-map", "[v]", "-c:v", "libx264", "-preset", "veryfast",
        "-pix_fmt", "yuv420p", &src.to_string_lossy(),
    ]);
    // Duration 5s; frame at 4s == frame at 0 (second repeat
    // start +2s pattern... candidates scan last 50%: 2.5s..5s;
    // 4.0s equals 0.0s pattern phase).
    let res = run_social(&req("loop-detect", &src, &d.join("trimmed.mp4"))).unwrap();
    let sim = res.loop_similarity.unwrap();
    assert!(sim > 0.85, "similarity {sim}: {res:?}");
    assert!(res.loop_at_ms.unwrap() >= 2500);
    assert!(d.join("trimmed.mp4").is_file());
}
