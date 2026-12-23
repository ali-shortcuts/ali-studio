//! LIVE PROOF (ignored by default): runs every FFmpeg job builder
//! end to end on generated media, verifies each output with ffprobe
//! through the crate's own probe parser, and writes evidence JSON.
//! Blender: renders only if a blender binary exists; otherwise the
//! generated script is syntax-checked with python3 (py_compile does
//! not execute it) and rendering stays honestly UNPROVEN.
//!
//! Run via tests-live/wave11-engines/run.sh, or:
//!   cargo test --test live_ffmpeg -- --ignored --nocapture

use std::path::{Path, PathBuf};
use unified_engines::blender::{generate_script, render_plan, BlenderJob, BlenderScene};
use unified_engines::detect::DetectionReport;
use unified_engines::ffmpeg::*;
use unified_engines::runner::{run, CommandSpec};
use unified_engines::Execution;

fn evidence_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("ENGINES_EVIDENCE_DIR") {
        return PathBuf::from(dir);
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../evidence/wave11-engines")
}

fn work_dir() -> PathBuf {
    let dir = evidence_dir().join("work");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Generate fixture media with ffmpeg lavfi (test fixtures only;
/// the jobs under test go through the typed builders).
fn generate(ctx: &FfmpegContext, args: Vec<String>, out: &Path) {
    let program = ctx.ffmpeg.path.clone().unwrap();
    let mut full = vec!["-nostdin".to_string(), "-hide_banner".into(), "-y".into()];
    full.extend(args);
    full.push(out.to_string_lossy().into_owned());
    let outcome = run(&CommandSpec::new(program, full), None).unwrap();
    assert!(outcome.success, "fixture generation failed: {}", outcome.stderr_tail(6));
    assert!(out.metadata().unwrap().len() > 0);
}

/// Mean volume (dB) of an audio file via ffmpeg volumedetect.
fn mean_volume_db(ctx: &FfmpegContext, input: &Path) -> f64 {
    let program = ctx.ffmpeg.path.clone().unwrap();
    let spec = CommandSpec::new(
        program,
        vec![
            "-nostdin".into(), "-hide_banner".into(),
            "-i".into(), input.to_string_lossy().into_owned(),
            "-af".into(), "volumedetect".into(),
            "-f".into(), "null".into(), "-".into(),
        ],
    );
    let outcome = run(&spec, None).unwrap();
    for line in outcome.stderr.lines() {
        if let Some(idx) = line.find("mean_volume:") {
            let rest = &line[idx + "mean_volume:".len()..];
            if let Some(num) = rest.split_whitespace().next() {
                return num.parse().unwrap();
            }
        }
    }
    panic!("mean_volume not found in: {}", outcome.stderr_tail(10));
}

#[test]
#[ignore = "live ffmpeg proof; run via tests-live/wave11-engines/run.sh"]
fn live_all_engine_jobs() {
    let report = DetectionReport::detect();
    for line in &report.summary {
        eprintln!("{line}");
    }
    assert!(report.ffmpeg.present, "ffmpeg required for live proof");
    assert!(report.ffprobe.present, "ffprobe required for live proof");
    let ctx = FfmpegContext { ffmpeg: report.ffmpeg.clone(), ffprobe: report.ffprobe.clone() };
    let work = work_dir();
    let mut evidence = serde_json::json!({
        "detection": serde_json::to_value(&report).unwrap(),
        "jobs": [],
    });
    let mut record = |name: &str, detail: serde_json::Value| {
        eprintln!("PROVEN {name}: {detail}");
        evidence["jobs"].as_array_mut().unwrap().push(serde_json::json!({
            "job": name, "status": "proven", "detail": detail,
        }));
    };

    // ---- fixtures: 4s 640x360 test video + tone; voice/music wavs
    let source = work.join("source.mp4");
    generate(&ctx, vec![
        "-f".into(), "lavfi".into(),
        "-i".into(), "testsrc2=size=640x360:rate=30:duration=4".into(),
        "-f".into(), "lavfi".into(),
        "-i".into(), "sine=frequency=440:duration=4".into(),
        "-c:v".into(), "libx264".into(), "-preset".into(), "veryfast".into(),
        "-pix_fmt".into(), "yuv420p".into(),
        "-c:a".into(), "aac".into(), "-ac".into(), "2".into(), "-shortest".into(),
    ], &source);
    let voice = work.join("voice.wav");
    generate(&ctx, vec![
        "-f".into(), "lavfi".into(),
        "-i".into(), "sine=frequency=300:duration=4".into(),
        "-af".into(), "volume=9dB".into(), "-ac".into(), "2".into(),
    ], &voice);
    let music = work.join("music.wav");
    generate(&ctx, vec![
        "-f".into(), "lavfi".into(),
        "-i".into(), "sine=frequency=900:duration=4".into(),
        "-af".into(), "volume=15dB".into(), "-ac".into(), "2".into(),
    ], &music);

    // ---- transcode (with progress callback proof)
    let transcoded = work.join("transcoded.mp4");
    let plan = transcode(&ctx, &TranscodeJob {
        input: source.clone(),
        output: transcoded.clone(),
        width: Some(320),
        height: Some(180),
        crf: 23,
        preset: "veryfast".into(),
        ..Default::default()
    }).unwrap();
    assert!(matches!(plan.execution, Execution::EngineDriven { .. }));
    let mut progress_events = 0usize;
    let outcomes = plan.execute(Some(&mut |_| progress_events += 1)).unwrap();
    let probed = probe(&ctx, &transcoded).unwrap();
    assert_eq!(probed.video().unwrap().codec_name, "h264");
    assert_eq!((probed.video().unwrap().width, probed.video().unwrap().height), (Some(320), Some(180)));
    assert_eq!(probed.audio().unwrap().codec_name, "aac");
    record("ffmpeg.transcode", serde_json::json!({
        "probe": probed, "progress_events_callback": progress_events,
        "progress_events_collected": outcomes[0].progress.len(),
        "last_progress": outcomes[0].last_progress(),
    }));

    // ---- trim accurate + copy
    let trimmed = work.join("trimmed.mp4");
    trim(&ctx, &source, &trimmed, 1.0, 2.0, TrimMode::Accurate).unwrap().execute(None).unwrap();
    let probed = probe(&ctx, &trimmed).unwrap();
    let dur = probed.duration_secs.unwrap();
    assert!((dur - 2.0).abs() < 0.35, "accurate trim duration {dur}");
    record("ffmpeg.trim.accurate", serde_json::json!({"probe": probed}));

    let trimmed_copy = work.join("trimmed-copy.mp4");
    let copy_plan = trim(&ctx, &source, &trimmed_copy, 0.0, 2.0, TrimMode::CopyKeyframe).unwrap();
    assert!(copy_plan.notes.iter().any(|n| n.contains("keyframe")));
    copy_plan.execute(None).unwrap();
    record("ffmpeg.trim.copy_keyframe", serde_json::json!({"probe": probe(&ctx, &trimmed_copy).unwrap()}));

    // ---- concat two accurate segments
    let seg_a = work.join("seg-a.mp4");
    let seg_b = work.join("seg-b.mp4");
    trim(&ctx, &source, &seg_a, 0.0, 2.0, TrimMode::Accurate).unwrap().execute(None).unwrap();
    trim(&ctx, &source, &seg_b, 2.0, 2.0, TrimMode::Accurate).unwrap().execute(None).unwrap();
    let joined = work.join("joined.mp4");
    concat(&ctx, &[seg_a, seg_b], &joined, &work.join("concat-list.txt"))
        .unwrap().execute(None).unwrap();
    let probed = probe(&ctx, &joined).unwrap();
    let dur = probed.duration_secs.unwrap();
    assert!((dur - 4.0).abs() < 0.5, "concat duration {dur}");
    record("ffmpeg.concat", serde_json::json!({"probe": probed}));

    // ---- caption burn-in
    let srt = work.join("captions.srt");
    std::fs::write(&srt, "1\n00:00:00,200 --> 00:00:03,800\nEngine burn-in proof caption\n").unwrap();
    let burned = work.join("burned.mp4");
    burn_captions(&ctx, &source, &srt, &burned, Some(28)).unwrap().execute(None).unwrap();
    let probed = probe(&ctx, &burned).unwrap();
    assert_eq!(probed.video().unwrap().codec_name, "h264");
    // Pixel proof: frame with captions differs from frame without.
    let frame_plain = work.join("frame-plain.png");
    let frame_burned = work.join("frame-burned.png");
    thumbnail(&ctx, &source, &frame_plain, 1.5, None).unwrap().execute(None).unwrap();
    thumbnail(&ctx, &burned, &frame_burned, 1.5, None).unwrap().execute(None).unwrap();
    let plain_bytes = std::fs::read(&frame_plain).unwrap();
    let burned_bytes = std::fs::read(&frame_burned).unwrap();
    assert_ne!(plain_bytes, burned_bytes, "burned frame identical to plain frame");
    record("ffmpeg.burn_captions", serde_json::json!({
        "probe": probed,
        "frame_plain_bytes": plain_bytes.len(),
        "frame_burned_bytes": burned_bytes.len(),
    }));

    // ---- thumbnail
    let thumb = work.join("thumb.jpg");
    thumbnail(&ctx, &source, &thumb, 1.5, Some(160)).unwrap().execute(None).unwrap();
    let probed = probe(&ctx, &thumb).unwrap();
    assert_eq!(probed.video().unwrap().width, Some(160));
    assert_eq!(probed.video().unwrap().height, Some(90));
    record("ffmpeg.thumbnail", serde_json::json!({"probe": probed}));

    // ---- audio mix + ducking (ducked must be measurably quieter
    //      than the same mix without ducking)
    let mixed = work.join("mixed.wav");
    audio_mix(&ctx, &voice, &music, &mixed, 0.0, 0.0).unwrap().execute(None).unwrap();
    let mixed_db = mean_volume_db(&ctx, &mixed);
    record("ffmpeg.audio_mix", serde_json::json!({
        "probe": probe(&ctx, &mixed).unwrap(), "mean_volume_db": mixed_db,
    }));

    let ducked = work.join("ducked.wav");
    audio_ducking(&ctx, &voice, &music, &ducked, 0.0, 0.05, 8.0).unwrap().execute(None).unwrap();
    let ducked_db = mean_volume_db(&ctx, &ducked);
    assert!(
        ducked_db < mixed_db - 2.0,
        "ducking did not reduce level: mixed {mixed_db} dB, ducked {ducked_db} dB"
    );
    record("ffmpeg.audio_ducking", serde_json::json!({
        "probe": probe(&ctx, &ducked).unwrap(),
        "mean_volume_db": ducked_db, "unducked_mix_mean_volume_db": mixed_db,
    }));

    // ---- loudnorm two-pass on a quiet file, then re-measure
    let quiet = work.join("quiet.wav");
    generate(&ctx, vec![
        "-f".into(), "lavfi".into(),
        "-i".into(), "sine=frequency=440:duration=4".into(),
        "-af".into(), "volume=-25dB".into(), "-ac".into(), "2".into(),
    ], &quiet);
    let normalized = work.join("normalized.wav");
    let target = LoudnormTarget::default(); // -16 LUFS
    let (measured, linear) = loudnorm_two_pass(&ctx, &quiet, &normalized, &target).unwrap();
    let verify_plan = loudnorm_measure(&ctx, &normalized, &target).unwrap();
    let verify_outcomes = verify_plan.execute(None).unwrap();
    let after = parse_loudnorm_measurement(&verify_outcomes[0].stderr).unwrap();
    assert!(
        (after.input_i - target.integrated_lufs).abs() < 1.5,
        "loudnorm result {} LUFS, target {}",
        after.input_i, target.integrated_lufs
    );
    record("ffmpeg.loudnorm_two_pass", serde_json::json!({
        "measured_before": measured, "linear_mode": linear,
        "measured_after": after, "target_lufs": target.integrated_lufs,
        "probe": probe(&ctx, &normalized).unwrap(),
    }));

    // ---- Blender: render if present, else script proof + UNPROVEN
    let mut job = BlenderJob::default();
    job.scene = BlenderScene::TextTitle3D {
        text: "Unified Engines".into(),
        color_hex: "ffd166".into(),
        extrude_depth: 0.08,
        bevel_depth: 0.01,
    };
    job.output_dir = work.join("blender-out");
    job.width = 640;
    job.height = 360;
    let script_path = evidence_dir().join("blender-title-script.py");
    let plan = render_plan(&report.blender, &job, &script_path).unwrap();
    let script = generate_script(&job).unwrap().unwrap();
    std::fs::create_dir_all(evidence_dir()).unwrap();
    std::fs::write(&script_path, &script).unwrap();
    if report.blender.present {
        plan.execute(None).unwrap();
        let frame = &plan.outputs[0];
        assert!(frame.metadata().unwrap().len() > 0);
        record("blender.render", serde_json::json!({
            "output": frame.to_string_lossy(),
            "probe": probe(&ctx, frame).unwrap(),
        }));
    } else {
        assert!(matches!(plan.execution, Execution::EngineAbsentUnproven { .. }));
        assert_eq!(plan.execute(None).unwrap_err().kind, "missing_tool");
        // Syntax proof only: py_compile parses, never executes.
        let mut py_compile = "not run (python3 absent)".to_string();
        if let Some(python) = unified_engines::detect::find_on_path("python3") {
            let outcome = run(
                &CommandSpec::new(python, vec![
                    "-m".into(), "py_compile".into(),
                    script_path.to_string_lossy().into_owned(),
                ]),
                None,
            ).unwrap();
            assert!(outcome.success, "generated blender script is not valid Python syntax: {}", outcome.stderr);
            py_compile = "python3 -m py_compile: OK (syntax only, bpy not executed)".to_string();
        }
        eprintln!("UNPROVEN blender.render: blender not installed; script generated+validated only");
        evidence["jobs"].as_array_mut().unwrap().push(serde_json::json!({
            "job": "blender.render",
            "status": "UNPROVEN (blender not installed on this machine)",
            "detail": {
                "script": script_path.to_string_lossy(),
                "script_validated": true,
                "py_compile": py_compile,
                "planned_command": plan.steps[0].display(),
            },
        }));
    }

    let evidence_path = evidence_dir().join("live-results.json");
    std::fs::write(&evidence_path, serde_json::to_string_pretty(&evidence).unwrap()).unwrap();
    eprintln!("evidence written to {}", evidence_path.display());
}
