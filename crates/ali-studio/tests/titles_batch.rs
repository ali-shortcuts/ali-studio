//! Titles-batch round: decorate stage (titles/watermark/ASS
//! subtitles/stabilize/speed-ramp) + batch queue resume.
//! Synthetic media only, no weights.

use ali_studio::batch::{run_batch, BatchJob, BatchQueue};
use ali_studio::decorate::{
    run_decorate, DecorateSpec, SpeedKeyframe, StabilizeSpec, SubtitleSpec, TitleSpec,
    WatermarkSpec,
};
use std::path::PathBuf;
use std::process::Command;

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "ali-studio-titles-{tag}-{}-{}",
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

fn src_mp4(d: &PathBuf) -> String {
    let src = d.join("src.mp4");
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i",
        "testsrc2=size=640x360:rate=30:duration=4",
        "-f", "lavfi", "-i", "sine=frequency=440:duration=4",
        "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac",
        "-shortest", src.to_str().unwrap(),
    ]);
    src.to_string_lossy().into_owned()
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
fn decorate_titles_watermark_subtitles() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("deco");
    let src = src_mp4(&d);
    let logo = d.join("logo.png");
    ffmpeg(&[
        "-y", "-v", "error", "-f", "lavfi",
        "-i", "color=c=0xFFAA00:size=120x60",
        "-frames:v", "1", logo.to_str().unwrap(),
    ]);
    let srt = d.join("subs.srt");
    std::fs::write(
        &srt,
        "1\n00:00:00,500 --> 00:00:02,000\nHello Ali Studio\n\n2\n00:00:02,500 --> 00:00:03,800\nSecond cue\n",
    )
    .unwrap();
    let out = d.join("out.mp4");
    let spec = DecorateSpec {
        source_path: src,
        output_path: out.to_string_lossy().into_owned(),
        work_dir: Some(d.to_string_lossy().into_owned()),
        titles: vec![
            TitleSpec {
                kind: "intro".into(),
                text: "Ali Studio".into(),
                subtitle: Some("intro card".into()),
                duration_ms: 1000,
                ..Default::default()
            },
            TitleSpec {
                kind: "lower_third".into(),
                text: "Lower Third".into(),
                subtitle: Some("speaker name".into()),
                start_ms: 500,
                duration_ms: 3000,
                animation: Some("slide".into()),
                ..Default::default()
            },
            TitleSpec {
                kind: "outro".into(),
                text: "The End".into(),
                duration_ms: 1000,
                ..Default::default()
            },
        ],
        watermark: Some(WatermarkSpec {
            path: logo.to_string_lossy().into_owned(),
            position: "top-right".into(),
            opacity: 0.8,
            width_frac: 0.2,
            margin: 16,
        }),
        subtitles: Some(SubtitleSpec {
            srt_path: Some(srt.to_string_lossy().into_owned()),
            style: "karaoke".into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let r = run_decorate(&spec).unwrap();
    assert_eq!(r.planned_ms, 6000);
    assert!(r.verified, "{r:?}");
    assert_eq!((r.width, r.height), (640, 360));
    assert!(r.applied.iter().any(|a| a.contains("intro-card")));
    assert!(r.applied.iter().any(|a| a.contains("watermark")));
    assert!(r.applied.iter().any(|a| a.contains("subtitles")));
    // Main audio loudnormed to -14; 2s of silent cards dilute the
    // integrated measurement of the whole file (honest, labelled).
    let lufs = r.loudness_lufs.expect("loudness measured");
    assert!(lufs > -26.0 && lufs < -14.0, "lufs {lufs}");
}

#[test]
fn decorate_stabilize_and_speed_ramp() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("stab");
    let src = src_mp4(&d);
    let out = d.join("out.mp4");
    let spec = DecorateSpec {
        source_path: src,
        output_path: out.to_string_lossy().into_owned(),
        work_dir: Some(d.to_string_lossy().into_owned()),
        stabilize: Some(StabilizeSpec::default()),
        speed_ramp: vec![
            SpeedKeyframe { at_ms: 0, speed: 1.0 },
            SpeedKeyframe { at_ms: 2000, speed: 2.0 },
        ],
        ..Default::default()
    };
    let r = run_decorate(&spec).unwrap();
    // 0..2s avg 1.5x -> 1333ms, 2..4s 2x -> 1000ms.
    assert_eq!(r.planned_ms, 2333);
    assert!(r.verified, "{r:?}");
    assert!(r.applied.iter().any(|a| a.contains("stabilize(")));
    assert!(r.applied.iter().any(|a| a.contains("speed-ramp")));
}

#[test]
fn batch_queue_run_and_resume() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("batch");
    let src = src_mp4(&d);
    let queue_path = d.join("queue.json");
    let mut q = BatchQueue::default();
    for (id, text) in [("job1", "One"), ("job2", "Two")] {
        q.add(BatchJob::new(
            id,
            "decorate",
            serde_json::json!({
                "source_path": src,
                "output_path": d.join(format!("{id}.mp4")).to_string_lossy(),
                "work_dir": d.to_string_lossy(),
                "titles": [{"kind": "animated_text", "text": text,
                            "start_ms": 0, "duration_ms": 2000,
                            "animation": "fade"}],
            }),
        ))
        .unwrap();
    }
    q.save(&queue_path).unwrap();
    let events = std::sync::Mutex::new(Vec::new());
    let s = run_batch(&queue_path, false, None,
        Some(&|l| events.lock().unwrap().push(l))).unwrap();
    let events = events.into_inner().unwrap();
    assert_eq!((s.done, s.failed, s.ran), (2, 0, 2));
    assert!(events.iter().any(|e| e.contains("job1 done")));
    // Resume: nothing re-runs.
    let s2 = run_batch(&queue_path, false, None, None).unwrap();
    assert_eq!((s2.done, s2.ran), (2, 0));
    // Cancel before start: queued job is cancelled, not done.
    let mut q2 = BatchQueue::load(&queue_path).unwrap();
    q2.add(BatchJob::new(
        "job3",
        "decorate",
        serde_json::json!({
            "source_path": src,
            "output_path": d.join("job3.mp4").to_string_lossy(),
            "titles": [{"kind": "animated_text", "text": "Three",
                        "duration_ms": 1000}],
        }),
    ))
    .unwrap();
    q2.save(&queue_path).unwrap();
    let cancel = ali_studio::new_cancel_flag();
    cancel.store(true, std::sync::atomic::Ordering::SeqCst);
    let s3 = run_batch(&queue_path, false, Some(cancel), None).unwrap();
    assert_eq!((s3.done, s3.cancelled, s3.ran), (2, 1, 0));
}
