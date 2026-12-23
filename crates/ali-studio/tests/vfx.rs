//! Particles/VFX round end-to-end: presets over a synthetic
//! clip (audio kept), transparent alpha WebM, pixel effects,
//! deterministic seed, named refusals.

use ali_studio::vfx::{render_vfx, EmitterKey, VfxRequest};
use std::path::PathBuf;
use std::process::Command;

fn req(action: &str, output: &str) -> VfxRequest {
    serde_json::from_value(serde_json::json!({
        "action": action, "output": output,
        "width": 320, "height": 180, "fps": 30, "duration_ms": 1000
    }))
    .unwrap()
}

fn make_clip(dir: &PathBuf) -> String {
    let src = dir.join("src.mp4");
    let ok = Command::new("ffmpeg")
        .args([
            "-y", "-v", "error",
            "-f", "lavfi", "-i", "testsrc2=size=320x180:rate=30:duration=2",
            "-f", "lavfi", "-i", "sine=frequency=440:duration=2",
            "-shortest", "-c:v", "libx264", "-pix_fmt", "yuv420p",
            "-c:a", "aac",
        ])
        .arg(&src)
        .status()
        .unwrap()
        .success();
    assert!(ok);
    src.display().to_string()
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
fn vfx_end_to_end() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let dir = std::env::temp_dir().join(format!("ali-vfx-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = make_clip(&dir);

    // Fire over clip with emitter keyframes; audio must survive.
    let out = dir.join("fire.mp4");
    let mut r = req("particles", &out.display().to_string());
    r.preset = "fire".into();
    r.source = Some(src.clone());
    r.emitter_keys = vec![
        EmitterKey { at_ms: 0, x: 0.3, y: 0.95, rate: 1.0 },
        EmitterKey { at_ms: 1000, x: 0.7, y: 0.95, rate: 1.6 },
    ];
    let res = render_vfx(&r).unwrap();
    assert!(res.verified, "{res:?}");
    assert_eq!(res.base, "clip");
    assert!(res.peak_particles > 200, "peak {}", res.peak_particles);
    let probe = Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "stream=codec_type", "-of", "csv=p=0"])
        .arg(&out)
        .output()
        .unwrap();
    let streams = String::from_utf8_lossy(&probe.stdout);
    assert!(streams.contains("video") && streams.contains("audio"), "{streams}");

    // Transparent snow -> alpha MOV (qtrle, measured argb).
    let out = dir.join("snow.mov");
    let mut r = req("particles", &out.display().to_string());
    r.preset = "snow".into();
    r.transparent = true;
    let res = render_vfx(&r).unwrap();
    assert!(res.verified, "{res:?}");
    assert_eq!(res.base, "transparent");
    let probe = Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "stream=pix_fmt", "-of", "csv=p=0"])
        .arg(&out)
        .output()
        .unwrap();
    let pix = String::from_utf8_lossy(&probe.stdout);
    assert!(pix.contains("argb"), "alpha pix_fmt: {pix}");

    // Every other action renders verified over the clip.
    for action in [
        "light-leak", "flare", "glitch", "rgb-split", "scanlines",
        "vhs", "film-grain", "speed-lines",
    ] {
        let out = dir.join(format!("{action}.mp4"));
        let mut r = req(action, &out.display().to_string());
        r.source = Some(src.clone());
        let res = render_vfx(&r).unwrap();
        assert!(res.verified, "{action}: {res:?}");
    }
    // Remaining presets on background.
    for preset in ["sparkles", "confetti"] {
        let out = dir.join(format!("{preset}.mp4"));
        let mut r = req("particles", &out.display().to_string());
        r.preset = preset.into();
        let res = render_vfx(&r).unwrap();
        assert!(res.verified, "{preset}: {res:?}");
        assert!(res.peak_particles > 50);
    }

    // Deterministic: same seed -> identical PNG bytes.
    let a = dir.join("det-a.png");
    let b = dir.join("det-b.png");
    for p in [&a, &b] {
        let mut r = req("particles", &p.display().to_string());
        r.preset = "confetti".into();
        r.at_ms = 700;
        render_vfx(&r).unwrap();
    }
    assert_eq!(std::fs::read(&a).unwrap(), std::fs::read(&b).unwrap());

    // Transparent WebM: either real alpha or a named refusal,
    // never a fake alpha file.
    let out = dir.join("snow.webm");
    let mut r = req("particles", &out.display().to_string());
    r.preset = "snow".into();
    r.transparent = true;
    match render_vfx(&r) {
        Ok(res) => assert!(res.verified),
        Err(e) => assert_eq!(e.mcp_kind(), "unsupported", "{e}"),
    }

    // Named refusals.
    let mut r = req("particles", &dir.join("x.mp4").display().to_string());
    r.transparent = true;
    assert_eq!(render_vfx(&r).unwrap_err().mcp_kind(), "input");
    let mut r = req("glitch", &dir.join("y.mp4").display().to_string());
    r.source = Some(dir.join("missing.mp4").display().to_string());
    assert_eq!(render_vfx(&r).unwrap_err().mcp_kind(), "input");

    let _ = std::fs::remove_dir_all(&dir);
}
