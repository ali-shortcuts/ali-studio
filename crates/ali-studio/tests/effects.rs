//! Effects round: validated ffmpeg effects in execute_real
//! (eq/hue/blur/sharpen/vignette/chromakey/crop/zoom/fades/volume),
//! unknown/out-of-range refused `input`, lossless stream-copy
//! refuses effects, DaVinci starter tree renders as a labelled
//! ffmpeg approximation. Through the shape catalog dispatch.

use ali_studio::rust_form::catalog::run_shape;
use ali_studio::rust_form::real_render::{effect_chains, RealEffect};
use std::path::PathBuf;
use std::process::Command;

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "ali-studio-effects-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn ffmpeg(args: &[&str]) {
    let st = Command::new("ffmpeg").args(args).status().unwrap();
    assert!(st.success(), "ffmpeg {args:?}");
}

fn baocut_spec(src: &str, out: &PathBuf, effects: serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "scope": "cut the talking head, add subtitles, export MP4",
        "source_duration_ms": 10000,
        "words": [
            {"text": "hello", "range": {"start_ms": 0, "end_ms": 1000}, "is_filler": false, "is_restart": false},
            {"text": "world", "range": {"start_ms": 4000, "end_ms": 5000}, "is_filler": false, "is_restart": false}
        ],
        "subtitles": [{"range": {"start_ms": 0, "end_ms": 5000}, "text": "hello world", "track": "Original"}],
        "cut_ops": ["RemoveFillers"],
        "style_bundles": [{"contract": "Baocut1", "seekable": true, "assets_vendored": true}],
        "template": "Explainer",
        "review_approved": true,
        "export_kinds": ["Mp4"],
        "receipt": {"frames_checked": [0, 30], "checks": [["duration", true]], "needs_human": []},
        "execute_real": true,
        "real_clips": [{"source": src, "start_ms": 0, "end_ms": 4000}],
        "real_effects": effects,
        "output_path": out.to_string_lossy(),
    })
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
fn effect_validation_refuses_unknown_and_out_of_range() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let bad = |e: RealEffect| effect_chains(&[e], 4000).unwrap_err().mcp_kind();
    assert_eq!(bad(RealEffect::new("sparkle")), "input");
    let mut e = RealEffect::new("blur");
    assert_eq!(bad(e.clone()), "input"); // radius required
    e.radius = Some(999.0);
    assert_eq!(bad(e), "input");
    let mut e = RealEffect::new("chromakey");
    e.color = Some("not-a-color".into());
    assert_eq!(bad(e), "input");
    let mut e = RealEffect::new("crop");
    e.w = Some(0.8);
    e.h = Some(0.8);
    e.x = Some(0.5); // x+w > 1
    assert_eq!(bad(e), "input");
    let mut e = RealEffect::new("fade_out");
    e.duration_ms = Some(9999); // exceeds planned
    assert_eq!(bad(e), "input");
    // Valid chain: fade after captions, volume after loudnorm.
    let mut fade = RealEffect::new("fade_out");
    fade.duration_ms = Some(500);
    let mut vol = RealEffect::new("volume");
    vol.gain_db = Some(-6.0);
    let chains = effect_chains(
        &[RealEffect::eq(Some(0.1), Some(1.2), None), fade, vol],
        4000,
    )
    .unwrap();
    assert_eq!(chains.video_pre.len(), 1);
    assert!(chains.video_post[0].contains("fade=t=out:st=3.500"));
    assert_eq!(chains.audio_post.len(), 2);
    assert_eq!(chains.applied.len(), 3);
}

#[test]
fn effects_render_real_and_davinci_approx() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("all");
    let src = d.join("src.mp4");
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i", "color=c=0x00FF00:size=640x360:rate=30:duration=4",
        "-f", "lavfi", "-i", "sine=frequency=440:duration=4",
        "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac",
        "-shortest", src.to_str().unwrap(),
    ]);
    let src_s = src.to_string_lossy().into_owned();

    // Every effect kind in one render (chromakey separate below).
    let out = d.join("fx.mp4");
    let r = run_shape("baocut", baocut_spec(&src_s, &out, serde_json::json!([
        {"kind": "eq", "brightness": 0.05, "contrast": 1.2, "saturation": 1.3, "gamma": 1.1},
        {"kind": "hue", "degrees": 30.0},
        {"kind": "blur", "radius": 2.0},
        {"kind": "sharpen", "amount": 1.0},
        {"kind": "vignette", "amount": 0.5},
        {"kind": "crop", "x": 0.1, "y": 0.1, "w": 0.8, "h": 0.8},
        {"kind": "zoom", "zoom": 1.25, "x": 0.5, "y": 0.5},
        {"kind": "fade_in", "duration_ms": 300},
        {"kind": "fade_out", "duration_ms": 300},
        {"kind": "volume", "gain_db": -6.0}
    ]))).unwrap();
    let o = &r["real_output"];
    assert_eq!(o["verified"], true, "{o}");
    assert!((o["duration_ms"].as_u64().unwrap() as i64 - 4000).abs() <= 350);
    assert_eq!(o["effects_applied"].as_array().unwrap().len(), 11); // 10 effects + encoder label
    // Volume -6 dB after loudnorm: measured well below -14 LUFS.
    assert!(o["loudness_lufs"].as_f64().unwrap() < -17.0, "{o}");

    // Chromakey the green source to black.
    let out = d.join("key.mp4");
    let r = run_shape("baocut", baocut_spec(&src_s, &out, serde_json::json!([
        {"kind": "chromakey", "color": "00FF00", "similarity": 0.3, "blend": 0.1}
    ]))).unwrap();
    assert_eq!(r["real_output"]["verified"], true);
    assert!(r["real_output"]["effects_applied"][0]
        .as_str().unwrap().contains("chromakey"));

    // Unknown effect refuses input through the shape, plan intact.
    let e = run_shape("baocut", baocut_spec(&src_s, &d.join("x.mp4"),
        serde_json::json!([{"kind": "sparkle"}]))).unwrap_err();
    assert_eq!(e.mcp_kind(), "input");

    // Lossless stream-copy refuses effects (would re-encode).
    let e = run_shape("lossless-cut", serde_json::json!({
        "keyframes_ms": [0, 2000, 4000],
        "measured_durations_ms": [2000],
        "mode": "stream_copy",
        "overshoot_tolerance_ms": 500,
        "remux": {"input": "clip.mkv", "op": "KeepAll", "output_container": "mp4"},
        "segments": [{"name": "keep1", "start_ms": 0, "end_ms": 2000, "keep": true}],
        "snapshot_at_ms": 1000,
        "snapshot_output": "frame.png",
        "source": src_s,
        "source_duration_ms": 4000,
        "execute_real": true,
        "real_effects": [{"kind": "eq", "contrast": 1.2}],
        "output_path": d.join("lossless.mp4").to_string_lossy(),
        "work_dir": d.to_string_lossy(),
    })).unwrap_err();
    assert_eq!(e.mcp_kind(), "input");
    assert!(format!("{e}").contains("effects"), "{e}");

    // DaVinci starter tree: labelled approximation in the render.
    let r = run_shape("davinci-resolve", serde_json::json!({
        "name": "demo",
        "clips": [{"name": "a", "duration_ms": 2000}, {"name": "b", "duration_ms": 2000}],
        "review_scores": [9],
        "preset": "reels",
        "execute_real": true,
        "source_path": src_s,
        "output_path": d.join("davinci.mp4").to_string_lossy(),
    })).unwrap();
    assert_eq!(r["real_output"]["verified"], true, "{r}");
    let approx = r["color_approx"].as_str().unwrap();
    assert!(approx.contains("approximation"), "{approx}");
    assert!(approx.contains("Exposure"), "{approx}");
    assert!(approx.contains("Window"), "{approx}");
    let applied = r["real_output"]["effects_applied"].as_array().unwrap();
    assert!(applied.len() >= 4, "{applied:?}");

    // color_approx:false renders ungraded, no label.
    let r = run_shape("davinci-resolve", serde_json::json!({
        "name": "demo",
        "clips": [{"name": "a", "duration_ms": 2000}],
        "review_scores": [9],
        "preset": "reels",
        "color_approx": false,
        "execute_real": true,
        "source_path": src_s,
        "output_path": d.join("davinci-raw.mp4").to_string_lossy(),
    })).unwrap();
    assert!(r["color_approx"].is_null(), "{r}");
    let raw_applied = r["real_output"]["effects_applied"].as_array().unwrap();
    assert_eq!(raw_applied.len(), 1, "{raw_applied:?}"); // encoder label only
    assert!(raw_applied[0].as_str().unwrap().starts_with("encoder:"));
}
