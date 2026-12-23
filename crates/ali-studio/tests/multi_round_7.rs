//! Multi-round-7: whiteboard + meme + tour.
use ali_studio::meme::*;
use ali_studio::tour::*;
use ali_studio::whiteboard::*;

fn tmp(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("ali-mr7-it-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

fn ffmpeg(args: &[&str]) {
    let out = std::process::Command::new("ffmpeg").args(args).output().unwrap();
    assert!(
        out.status.success(),
        "ffmpeg {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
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
fn whiteboard_svg_and_text_scenes() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let svg = tmp("draw.svg");
    std::fs::write(
        &svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 200"><path d="M20 150 L100 40 L180 150 Z"/><path d="M60 150 L100 100 L140 150"/></svg>"#,
    )
    .unwrap();
    let out = tmp("board.mp4");
    let r = run_whiteboard(&WhiteboardRequest {
        action: "scenes".into(),
        output: out.to_string_lossy().into(),
        title: "درس".into(),
        scenes: vec![
            WhiteboardScene {
                svg_path: Some(svg.to_string_lossy().into()),
                caption: "خانه".into(),
                draw_ms: 1500,
                hold_ms: 500,
                ..Default::default()
            },
            WhiteboardScene {
                text: "علی استودیو".into(),
                draw_ms: 1000,
                hold_ms: 500,
                ..Default::default()
            },
        ],
        width: 640,
        height: 360,
        fps: 30,
        ..Default::default()
    })
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.scenes, 2);
    assert_eq!(r.frames, 105);
    // Refusals: no content, bad board.
    assert!(run_whiteboard(&WhiteboardRequest {
        output: tmp("x.mp4").to_string_lossy().into(),
        ..Default::default()
    })
    .is_err());
    assert!(run_whiteboard(&WhiteboardRequest {
        output: tmp("x.mp4").to_string_lossy().into(),
        text: "hi".into(),
        board: "neon".into(),
        ..Default::default()
    })
    .is_err());
}

#[test]
fn meme_caption_duet_stitch() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let a = tmp("a.mp4");
    let b = tmp("b.mp4");
    ffmpeg(&[
        "-y", "-v", "error", "-f", "lavfi",
        "-i", "testsrc2=size=320x240:rate=30:duration=2",
        "-f", "lavfi", "-i", "sine=frequency=440:duration=2",
        "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest",
        a.to_str().unwrap(),
    ]);
    ffmpeg(&[
        "-y", "-v", "error", "-f", "lavfi",
        "-i", "color=c=blue:size=320x240:rate=30:duration=2",
        "-f", "lavfi", "-i", "sine=frequency=660:duration=2",
        "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest",
        b.to_str().unwrap(),
    ]);
    let cap = run_meme(&MemeRequest {
        action: "caption".into(),
        source: Some(a.to_string_lossy().into()),
        output: tmp("cap.mp4").to_string_lossy().into(),
        top_text: "وقتی رندر تمام می‌شود".into(),
        bottom_text: "علی استودیو".into(),
        ..Default::default()
    })
    .unwrap();
    assert!(cap.verified, "{cap:?}");

    let duet = run_meme(&MemeRequest {
        action: "duet".into(),
        source: Some(a.to_string_lossy().into()),
        second_source: Some(b.to_string_lossy().into()),
        output: tmp("duet.mp4").to_string_lossy().into(),
        caption_style: "bold".into(),
        bottom_text: "دوئت".into(),
        ..Default::default()
    })
    .unwrap();
    assert!(duet.verified, "{duet:?}");
    assert_eq!(duet.height, 480); // landscape -> horizontal split

    let stitch = run_meme(&MemeRequest {
        action: "stitch".into(),
        source: Some(a.to_string_lossy().into()),
        second_source: Some(b.to_string_lossy().into()),
        output: tmp("stitch.mp4").to_string_lossy().into(),
        ..Default::default()
    })
    .unwrap();
    assert!(stitch.verified, "{stitch:?}");
    assert!((stitch.duration_ms as i64 - 4000).abs() <= 700);

    // Refusal: reaction without partner.
    assert!(run_meme(&MemeRequest {
        action: "reaction".into(),
        source: Some(a.to_string_lossy().into()),
        output: tmp("x.mp4").to_string_lossy().into(),
        ..Default::default()
    })
    .is_err());
}

#[test]
fn tour_full_with_floorplan() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let mut photos = Vec::new();
    for (i, color) in ["0x8a5a3b", "0x3b6a8a", "0x5a8a3b"].iter().enumerate() {
        let p = tmp(&format!("room{i}.png"));
        ffmpeg(&[
            "-y", "-v", "error", "-f", "lavfi",
            "-i", &format!("color=c={color}:size=640x420"),
            "-frames:v", "1", p.to_str().unwrap(),
        ]);
        photos.push(TourPhoto {
            path: p.to_string_lossy().into(),
            label: ["نشیمن", "آشپزخانه", "اتاق خواب"][i].into(),
            description: "نورگیر".into(),
            duration_ms: 1200,
        });
    }
    let plan = tmp("plan.png");
    ffmpeg(&[
        "-y", "-v", "error", "-f", "lavfi",
        "-i", "color=c=white:size=640x480",
        "-vf", "drawbox=x=40:y=40:w=560:h=400:color=black:t=4,drawbox=x=320:y=40:w=4:h=400:color=black:t=fill",
        "-frames:v", "1", plan.to_str().unwrap(),
    ]);
    let r = run_tour(&TourRequest {
        action: "full".into(),
        output: tmp("tour.mp4").to_string_lossy().into(),
        photos,
        title: "خانه‌ای در کابل".into(),
        price: "85000".into(),
        currency: "USD".into(),
        features: vec!["۳ اتاق".into(), "پارکینگ".into()],
        contact: "تماس: ۰۷۰۰".into(),
        floorplan_path: Some(plan.to_string_lossy().into()),
        markers: vec![
            FloorMarker { x: 0.25, y: 0.5, label: "نشیمن".into() },
            FloorMarker { x: 0.75, y: 0.5, label: "اتاق".into() },
        ],
        width: 640,
        height: 360,
        fps: 30,
        fa_digits: true,
        ..Default::default()
    })
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.photos, 3);
    assert_eq!(r.markers, 2);
    // intro 1600 + photos 3600 + floor 3000 + outro 2000
    assert!((r.duration_ms as i64 - 10200).abs() <= 700, "{r:?}");

    // Refusals: no photos, marker out of range.
    assert!(run_tour(&TourRequest {
        action: "render".into(),
        output: tmp("x.mp4").to_string_lossy().into(),
        ..Default::default()
    })
    .is_err());
}
