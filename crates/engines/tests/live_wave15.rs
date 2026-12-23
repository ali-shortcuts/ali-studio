//! LIVE PROOF wave 15 (ignored by default): native code checked
//! against real FFmpeg output on this machine.
//!   cargo test --test live_wave15 -- --ignored --nocapture
//! Blender: absent here means rendering stays UNPROVEN; this test
//! asserts that label instead of pretending.

use std::path::PathBuf;
use unified_engines::container::{probe_image_header, probe_mp4};
use unified_engines::detect::DetectionReport;
use unified_engines::ffmpeg::{probe, FfmpegContext};
use unified_engines::image::parse_png;
use unified_engines::inventory::{audit_bundle_dir, counts, engine_inventory};
use unified_engines::runner::{run, CommandSpec};
use unified_engines::subtitles::{parse_srt, to_vtt, parse_vtt};
use unified_engines::{capability_table, Execution};

fn work() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("engines-wave15-live-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn ffmpeg(ctx: &FfmpegContext, args: Vec<String>) {
    let mut full = vec!["-nostdin".into(), "-hide_banner".into(), "-y".into()];
    full.extend(args);
    let out = run(&CommandSpec::new(ctx.ffmpeg.path.clone().unwrap(), full), None).unwrap();
    assert!(out.success, "ffmpeg fixture failed: {}", out.stderr_tail(6));
}

#[test]
#[ignore = "live ffmpeg proof wave 15"]
fn live_native_against_real_ffmpeg() {
    let report = DetectionReport::detect();
    for line in &report.summary {
        eprintln!("{line}");
    }
    assert!(report.ffmpeg.present && report.ffprobe.present);
    let ctx = FfmpegContext { ffmpeg: report.ffmpeg.clone(), ffprobe: report.ffprobe.clone() };
    let dir = work();

    // 1. FFmpeg writes a compressed, filtered RGB PNG; native
    //    decoder must reproduce the gradient pixels.
    let png = dir.join("gradient.png");
    ffmpeg(&ctx, vec![
        "-f".into(), "lavfi".into(),
        "-i".into(), "gradients=size=64x48:c0=red:c1=green:c2=blue:c3=yellow".into(),
        "-frames:v".into(), "1".into(), png.to_string_lossy().into_owned(),
    ]);
    let bytes = std::fs::read(&png).unwrap();
    let image = parse_png(&bytes).expect("native PNG decode of ffmpeg output");
    assert_eq!((image.width, image.height), (64, 48));
    assert_eq!(probe_image_header(&bytes).unwrap(), ("png".into(), 64, 48));
    // Gradient is not a flat colour: many distinct pixels.
    let mut distinct: Vec<[u8; 3]> = image.pixels.clone();
    distinct.sort();
    distinct.dedup();
    assert!(distinct.len() > 100, "only {} distinct pixels", distinct.len());
    eprintln!("PROVEN native PNG decode of ffmpeg PNG: 64x48, {} distinct colours", distinct.len());

    // 2. FFmpeg writes MP4 (faststart) and native probe must agree
    //    with ffprobe on duration and video size/codec family.
    let mp4 = dir.join("clip.mp4");
    ffmpeg(&ctx, vec![
        "-f".into(), "lavfi".into(), "-i".into(), "testsrc2=size=320x240:rate=30:duration=2".into(),
        "-f".into(), "lavfi".into(), "-i".into(), "sine=frequency=440:duration=2".into(),
        "-c:v".into(), "libx264".into(), "-pix_fmt".into(), "yuv420p".into(),
        "-c:a".into(), "aac".into(), "-movflags".into(), "+faststart".into(),
        "-shortest".into(), mp4.to_string_lossy().into_owned(),
    ]);
    let native = probe_mp4(&std::fs::read(&mp4).unwrap()).unwrap();
    let probed = probe(&ctx, &mp4).unwrap();
    eprintln!("native probe: {native:?}");
    assert_eq!(native.faststart, Some(true));
    let video = native.tracks.iter().find(|t| t.kind == "video").expect("video track");
    assert_eq!((video.width, video.height), (Some(320), Some(240)));
    assert_eq!(video.codec.as_deref(), Some("avc1"));
    assert!(native.tracks.iter().any(|t| t.kind == "audio"));
    let native_dur = native.duration_s.unwrap();
    let ff_dur = probed.duration_secs.unwrap_or(0.0);
    assert!((native_dur - ff_dur).abs() < 0.2, "native {native_dur} vs ffprobe {ff_dur}");
    eprintln!("PROVEN native MP4 probe agrees with ffprobe: {native_dur:.3}s vs {ff_dur:.3}s");

    // 3. Native subtitle conversion feeds a real ffmpeg burn-in
    //    input shape (SRT -> VTT round trip on authored cues).
    let cues = parse_srt("1\n00:00:00,500 --> 00:00:01,500\nWave fifteen\n").unwrap();
    assert_eq!(parse_vtt(&to_vtt(&cues)).unwrap(), cues);
    eprintln!("PROVEN native SRT->VTT round trip");

    // 4. Inventory / bundling honesty on this machine.
    let inv = engine_inventory();
    for e in &inv {
        eprintln!("inventory {} used={} present={}", e.binary, e.used_by_this_crate, e.present_on_path);
    }
    assert!(inv.iter().find(|e| e.binary == "ffmpeg").unwrap().present_on_path);
    let audit = audit_bundle_dir(&dir.join("engines"));
    assert!(!audit.anything_actually_bundled);
    let c = counts(true, report.blender.present);
    eprintln!("counts: {c:?}");

    // 5. Blender honesty: present = engine-driven, absent = UNPROVEN.
    let table = capability_table(true, report.blender.present);
    let row = table.iter().find(|r| r.capability.contains("3D scene")).unwrap();
    if report.blender.present {
        assert!(matches!(row.execution, Execution::EngineDriven { .. }));
        eprintln!("Blender present: rendering engine-driven (not native)");
    } else {
        assert!(matches!(row.execution, Execution::EngineAbsentUnproven { .. }));
        eprintln!("UNPROVEN: blender not installed; 3D rendering plan/script only");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
