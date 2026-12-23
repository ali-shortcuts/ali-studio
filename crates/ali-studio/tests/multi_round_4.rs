//! Multi-round-4 integration: Round J HDR (info/tonemap/
//! to-hdr/scopes), Round K retime (slowmo/interpolate/blend/
//! timelapse/hyperlapse), Round L scale (resize/upscale/
//! downscale/superres/fit/fill-crop/blur-bars) — rendered for
//! real on synthetic media, metadata/dims/durations measured.

use ali_studio::hdr::{run_hdr, HdrRequest};
use ali_studio::retime::{run_retime, RetimeRequest};
use ali_studio::scale::{run_scale, ScaleRequest};
use std::path::{Path, PathBuf};
use std::process::Command;

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ali-studio-mr4-{name}-{}", std::process::id()));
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

fn req<T: serde::de::DeserializeOwned>(v: serde_json::Value) -> T {
    serde_json::from_value(v).unwrap()
}

/// Moving gradient + tone, 320x180, 10 fps, 2 s, SDR BT.709.
fn sdr_clip(d: &Path) -> PathBuf {
    let src = d.join("sdr.mp4");
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i",
        "gradients=size=320x180:rate=10:duration=2:c0=0x102040:c1=0xf0c080:c2=0x20a060:c3=0x8020a0",
        "-f", "lavfi", "-i", "color=c=white:size=40x40:rate=10:duration=2",
        "-f", "lavfi", "-i", "sine=frequency=440:duration=2",
        // Overlay x is per-frame; drawbox x is config-time only and
        // its `t` is thickness, so drawbox=x='20+60*t' fails on
        // ffmpeg 9.1. Clamp inside the 320px frame.
        "-filter_complex", "[0:v][1:v]overlay=x='min(20+60*t,270)':y=70[v]",
        "-map", "[v]", "-map", "2:a",
        "-c:v", "libx264", "-pix_fmt", "yuv420p",
        "-color_primaries", "bt709", "-color_trc", "bt709", "-colorspace", "bt709",
        "-c:a", "aac", "-shortest",
        &src.to_string_lossy(),
    ]);
    src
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
fn hdr_end_to_end() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("hdr");
    let src = sdr_clip(&d);

    // SDR info + tonemap refusal (named, not faked).
    let r = run_hdr(&req::<HdrRequest>(serde_json::json!({
        "action": "info", "source": src.to_string_lossy(),
    })))
    .unwrap();
    assert!(r.verified && !r.is_hdr && r.hdr_kind == "SDR", "{r:?}");
    let err = run_hdr(&req::<HdrRequest>(serde_json::json!({
        "action": "tonemap", "source": src.to_string_lossy(),
        "output": d.join("nope.mp4").to_string_lossy(),
    })))
    .unwrap_err();
    assert_eq!(err.mcp_kind(), "input");

    // SDR -> HDR-ish PQ with mastering/CLL SEI.
    let hdr = d.join("hdr.mp4");
    let r = run_hdr(&req::<HdrRequest>(serde_json::json!({
        "action": "to-hdr", "source": src.to_string_lossy(),
        "output": hdr.to_string_lossy(), "peak_nits": 1000,
    })))
    .unwrap();
    assert!(r.verified, "{r:?}");
    let out = r.result.as_ref().unwrap();
    assert_eq!(out.color_transfer, "smpte2084");
    assert_eq!(out.color_primaries, "bt2020");
    assert!(out.bit_depth >= 10 && out.mastering_display, "{out:?}");
    assert!(out.max_cll.unwrap_or(0) > 0, "{out:?}");
    assert!(r.notes.iter().any(|n| n.contains("HDR-ish")), "{:?}", r.notes);

    // Info reads it back as HDR10/PQ.
    let r = run_hdr(&req::<HdrRequest>(serde_json::json!({
        "action": "info", "source": hdr.to_string_lossy(),
    })))
    .unwrap();
    assert!(r.is_hdr && r.hdr_kind == "HDR10/PQ", "{r:?}");

    // Tonemap back to SDR BT.709.
    let sdr = d.join("tonemapped.mp4");
    let r = run_hdr(&req::<HdrRequest>(serde_json::json!({
        "action": "tonemap", "source": hdr.to_string_lossy(),
        "output": sdr.to_string_lossy(), "algorithm": "mobius",
    })))
    .unwrap();
    assert!(r.verified, "{r:?}");
    let out = r.result.as_ref().unwrap();
    assert_eq!(out.color_transfer, "bt709");
    assert!(!out.is_hdr());

    // HLG variant.
    let hlg = d.join("hlg.mp4");
    let r = run_hdr(&req::<HdrRequest>(serde_json::json!({
        "action": "to-hdr", "source": src.to_string_lossy(),
        "output": hlg.to_string_lossy(), "transfer": "hlg",
    })))
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.result.as_ref().unwrap().color_transfer, "arib-std-b67");

    // Scopes on native 10-bit planes.
    let scope_dir = d.join("scopes");
    let r = run_hdr(&req::<HdrRequest>(serde_json::json!({
        "action": "scopes", "source": hdr.to_string_lossy(),
        "output": scope_dir.to_string_lossy(), "at_ms": 500,
    })))
    .unwrap();
    assert!(r.verified && r.bit_depth == 10, "{r:?}");
    assert!(Path::new(&r.histogram_png).is_file());
    assert!(Path::new(&r.waveform_png).is_file());
    assert!(Path::new(&r.vectorscope_png).is_file());
    // 10-bit code values exceed the 8-bit range.
    assert!(r.y_max.unwrap_or(0.0) > 255.0, "y_max {:?}", r.y_max);
}

#[test]
fn retime_end_to_end() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("retime");
    let src = sdr_clip(&d);

    // Slow motion 0.25x at source fps: 2 s -> ~8 s.
    let out = d.join("slow.mp4");
    let r = run_retime(&req::<RetimeRequest>(serde_json::json!({
        "action": "slowmo", "source": src.to_string_lossy(),
        "output": out.to_string_lossy(), "speed": 0.25,
    })))
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert!((r.duration_ms as i64 - 8000).abs() <= 400, "{}", r.duration_ms);

    // Interpolate 10 -> 30 fps, duration preserved.
    let out = d.join("interp.mp4");
    let r = run_retime(&req::<RetimeRequest>(serde_json::json!({
        "action": "interpolate", "source": src.to_string_lossy(),
        "output": out.to_string_lossy(), "target_fps": 30,
    })))
    .unwrap();
    assert!(r.verified && (r.fps - 30.0).abs() <= 1.0, "{r:?}");
    assert!((r.duration_ms as i64 - 2000).abs() <= 250, "{}", r.duration_ms);

    // Frame blending ghost at same duration.
    let out = d.join("blend.mp4");
    let r = run_retime(&req::<RetimeRequest>(serde_json::json!({
        "action": "blend", "source": src.to_string_lossy(),
        "output": out.to_string_lossy(), "blend_frames": 4,
    })))
    .unwrap();
    assert!(r.verified, "{r:?}");

    // Timelapse 4x: 2 s -> ~0.5 s, audio dropped by default.
    let out = d.join("timelapse.mp4");
    let r = run_retime(&req::<RetimeRequest>(serde_json::json!({
        "action": "timelapse", "source": src.to_string_lossy(),
        "output": out.to_string_lossy(), "speed": 4,
    })))
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert!((r.duration_ms as i64 - 500).abs() <= 250, "{}", r.duration_ms);

    // Hyperlapse with stabilisation + crop zoom.
    let out = d.join("hyper.mp4");
    let r = run_retime(&req::<RetimeRequest>(serde_json::json!({
        "action": "hyperlapse", "source": src.to_string_lossy(),
        "output": out.to_string_lossy(), "speed": 4, "zoom": 1.1,
    })))
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert!(r.notes.iter().any(|n| n.contains("stabilise")), "{:?}", r.notes);

    // Refusals named.
    let err = run_retime(&req::<RetimeRequest>(serde_json::json!({
        "action": "slowmo", "source": src.to_string_lossy(),
        "output": d.join("x.mp4").to_string_lossy(), "speed": 2,
    })))
    .unwrap_err();
    assert_eq!(err.mcp_kind(), "input");
}

#[test]
fn scale_end_to_end() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("scale");
    let src = sdr_clip(&d);

    let out = d.join("up.mp4");
    let r = run_scale(&req::<ScaleRequest>(serde_json::json!({
        "action": "upscale", "source": src.to_string_lossy(),
        "output": out.to_string_lossy(), "scale": 2,
        "algorithm": "lanczos", "sharpen": 0.5,
    })))
    .unwrap();
    assert!(r.verified && r.width == 640 && r.height == 360, "{r:?}");

    let out = d.join("down.mp4");
    let r = run_scale(&req::<ScaleRequest>(serde_json::json!({
        "action": "downscale", "source": src.to_string_lossy(),
        "output": out.to_string_lossy(), "width": 160,
        "algorithm": "area",
    })))
    .unwrap();
    assert!(r.verified && r.width == 160 && r.height == 90, "{r:?}");

    // Classical superres: labelled NOT AI.
    let out = d.join("super.mp4");
    let r = run_scale(&req::<ScaleRequest>(serde_json::json!({
        "action": "superres", "source": src.to_string_lossy(),
        "output": out.to_string_lossy(), "scale": 3,
    })))
    .unwrap();
    assert!(r.verified && r.width == 960 && r.height == 540, "{r:?}");
    assert!(r.notes.iter().any(|n| n.contains("NOT AI")), "{:?}", r.notes);

    // Fit into vertical canvas with pad.
    let out = d.join("fit.mp4");
    let r = run_scale(&req::<ScaleRequest>(serde_json::json!({
        "action": "fit", "source": src.to_string_lossy(),
        "output": out.to_string_lossy(), "width": 360, "height": 640,
        "pad_color": "101018",
    })))
    .unwrap();
    assert!(r.verified && r.width == 360 && r.height == 640, "{r:?}");

    // Fill-crop to vertical.
    let out = d.join("fill.mp4");
    let r = run_scale(&req::<ScaleRequest>(serde_json::json!({
        "action": "fill-crop", "source": src.to_string_lossy(),
        "output": out.to_string_lossy(), "width": 360, "height": 640,
    })))
    .unwrap();
    assert!(r.verified && r.width == 360 && r.height == 640, "{r:?}");

    // Blurred aspect-fill bars.
    let out = d.join("blur.mp4");
    let r = run_scale(&req::<ScaleRequest>(serde_json::json!({
        "action": "blur-bars", "source": src.to_string_lossy(),
        "output": out.to_string_lossy(), "width": 360, "height": 640,
        "blur_sigma": 20,
    })))
    .unwrap();
    assert!(r.verified && r.width == 360 && r.height == 640, "{r:?}");

    // Refusals named: upscale that is not larger, bad algorithm.
    let err = run_scale(&req::<ScaleRequest>(serde_json::json!({
        "action": "upscale", "source": src.to_string_lossy(),
        "output": d.join("x.mp4").to_string_lossy(), "scale": 0.5,
    })))
    .unwrap_err();
    assert_eq!(err.mcp_kind(), "input");
    let err = run_scale(&req::<ScaleRequest>(serde_json::json!({
        "action": "resize", "source": src.to_string_lossy(),
        "output": d.join("x.mp4").to_string_lossy(), "scale": 2,
        "algorithm": "ai",
    })))
    .unwrap_err();
    assert_eq!(err.mcp_kind(), "input");
}
