//! Vector-motion round: native Rust SVG/Lottie/text rendering to MP4.
use ali_studio::vector_motion::*;

fn tmp(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("ali-vector-it-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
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
fn svg_and_lottie_and_text_render_mp4() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let svg = tmp("demo.svg");
    std::fs::write(
        &svg,
        r##"<svg viewBox="0 0 320 180"><rect width="320" height="180" fill="#101827"/>
        <circle cy="90" r="30" fill="#ffaa22"><animate attributeName="cx" values="40;280;40" dur="2s" repeatCount="indefinite"/></circle>
        <text x="160" y="160" text-anchor="middle" font-size="20" fill="#ffffff">Ali Studio</text></svg>"##,
    )
    .unwrap();
    let out = tmp("svg.mp4");
    let r = render_svg(&VectorRequest {
        source: svg.to_string_lossy().into(),
        output: out.to_string_lossy().into(),
        width: Some(320),
        height: Some(180),
        fps: 30,
        duration_ms: Some(2000),
        at_ms: 0,
        background: None,
        frames_dir: None,
    })
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.frames, 60);

    let lottie = tmp("demo.json");
    std::fs::write(
        &lottie,
        serde_json::json!({
            "v":"5.7","fr":30,"ip":0,"op":60,"w":320,"h":180,
            "layers":[{
                "ty":4,"ind":1,"ip":0,"op":60,
                "ks":{"o":{"a":0,"k":100},"r":{"a":1,"k":[{"t":0,"s":[0],"e":[360],"o":{"x":[0.42],"y":[0]}},{"t":60,"s":[360],"i":{"x":[0.58],"y":[1]}}]},
                      "p":{"a":0,"k":[160,90,0]},"a":{"a":0,"k":[0,0,0]},"s":{"a":0,"k":[100,100,100]}},
                "shapes":[{"ty":"gr","it":[
                    {"ty":"rc","p":{"a":0,"k":[0,0]},"s":{"a":0,"k":[120,60]},"r":{"a":0,"k":8}},
                    {"ty":"fl","c":{"a":0,"k":[0.2,0.5,1,1]},"o":{"a":0,"k":100}},
                    {"ty":"st","c":{"a":0,"k":[1,1,1,1]},"o":{"a":0,"k":100},"w":{"a":0,"k":3}},
                    {"ty":"tr","p":{"a":0,"k":[0,0]},"a":{"a":0,"k":[0,0]},"s":{"a":0,"k":[100,100]},"r":{"a":0,"k":0},"o":{"a":0,"k":100}}
                ]}]
            }]
        })
        .to_string(),
    )
    .unwrap();
    let out = tmp("lottie.mp4");
    let frames_dir = tmp("frames");
    let r = render_lottie(&VectorRequest {
        source: lottie.to_string_lossy().into(),
        output: out.to_string_lossy().into(),
        width: Some(320),
        height: Some(180),
        fps: 30,
        duration_ms: None,
        at_ms: 0,
        background: Some("#101827".into()),
        frames_dir: Some(frames_dir.to_string_lossy().into()),
    })
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert!(frames_dir.join("frame_0000.png").exists());
    assert!(frames_dir.join("frame_0059.png").exists());

    let out = tmp("text.mp4");
    let r = render_text_animation(&TextAnimRequest {
        text: "علی استودیو".into(),
        output: out.to_string_lossy().into(),
        width: 640,
        height: 360,
        fps: 30,
        duration_ms: 1500,
        effect: "pop".into(),
        color: Some("#ffb020".into()),
        background: Some("#101018".into()),
        font_size: None,
        font_path: None,
        frames_dir: None,
    })
    .unwrap();
    assert!(r.verified, "{r:?}");
}
