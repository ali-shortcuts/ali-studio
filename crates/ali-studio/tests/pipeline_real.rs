//! Real pipeline execution test (frontend-integration round):
//! `execute_real: true` runs probe -> scene-detect -> transcript
//! (caller SRT) -> edit-plan (plan-only, labelled) -> caption burn ->
//! review gate -> loudness -> export -> verify -> deliver through
//! `EngineRunner` over `VideoEngine`, on synthetic media, and must
//! produce a real verified 1080x1920 MP4. Also: transcription with
//! no transcript and no weights refuses `missing_tool` in real mode.
//!
//! Needs ffmpeg/ffprobe + ffmpeg-skill scripts (caption/loudness/
//! export drivers) + PySceneDetect venv for scene-detect (its plan
//! failure policy is Skip, so a missing driver is a recorded skip,
//! not a failure — the test asserts either outcome is labelled).

use ali_studio::rust_form::pipeline::{run_pipeline, PipelineRequest, PipelineReviewScore};
use std::path::PathBuf;
use std::process::Command;

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "ali-studio-pipeline-real-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn fixture(d: &PathBuf) -> (PathBuf, PathBuf) {
    let input = d.join("talk.mp4");
    let st = Command::new("ffmpeg")
        .args([
            "-y", "-f", "lavfi", "-i", "testsrc=duration=4:size=640x360:rate=30",
            "-f", "lavfi", "-i", "sine=frequency=440:duration=4",
            "-shortest", "-c:v", "libx264", "-pix_fmt", "yuv420p",
            "-c:a", "aac", input.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(st.success(), "ffmpeg fixture generation failed");
    let srt = d.join("talk.srt");
    std::fs::write(
        &srt,
        "1\n00:00:00,500 --> 00:00:02,000\nHello from Ali Studio\n\n2\n00:00:02,500 --> 00:00:03,800\nOne smart pipeline\n",
    )
    .unwrap();
    (input, srt)
}

fn request(d: &PathBuf, input: &PathBuf, srt: Option<&PathBuf>) -> PipelineRequest {
    PipelineRequest {
        goal: "talking-head".into(),
        preset: Some("reels".into()),
        source_path: input.to_string_lossy().into_owned(),
        duration_ms: 4000,
        width: 640,
        height: 360,
        fps: 30,
        // >=700: silence-trim skipped by routing rule (pauses are
        // content), so duration is preserved end to end.
        speech_ratio_permille: 900,
        scene_count: None,
        has_transcript: srt.is_some(),
        transcript_words: if srt.is_some() { 7 } else { 0 },
        transcribe_weights_available: false,
        has_music_track: false,
        review_rounds: vec![vec![
            PipelineReviewScore { axis: "hook".into(), score: 9 },
            PipelineReviewScore { axis: "captions".into(), score: 9 },
            PipelineReviewScore { axis: "audio".into(), score: 8 },
        ]],
        measured_ms: None, // real mode probes the exported file
        agent_responses: Vec::new(),
        execute_real: true,
        work_dir: Some(d.join("work").to_string_lossy().into_owned()),
        output_path: Some(d.join("out.mp4").to_string_lossy().into_owned()),
        srt_path: srt.map(|p| p.to_string_lossy().into_owned()),
        overlay_text: None,
    }
}

// Bare CI runners have no ffmpeg/ffprobe, and a clean checkout has
// no ffmpeg-skill clone: these are real-render integration tests, so
// skip gracefully there instead of failing on a missing external
// engine/script. Set UNIFIED_REQUIRE_FFMPEG=1 to force-run (and fail
// honestly) where the engines and scripts must exist. The pipeline
// real-MP4 path stays unproven until that forced run passes.
fn ffmpeg_tools_available() -> bool {
    if std::env::var("UNIFIED_REQUIRE_FFMPEG").is_ok_and(|v| v == "1") {
        return true;
    }
    let scripts = ali_studio::ffmpeg_skill_dir().join("scripts");
    if !["caption.py", "loudness.py", "export.py"]
        .iter()
        .all(|name| scripts.join(name).is_file())
    {
        return false;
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
fn real_pipeline_produces_verified_mp4() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("ok");
    let (input, srt) = fixture(&d);
    let r = run_pipeline(request(&d, &input, Some(&srt))).unwrap();
    assert_eq!(r.state, "delivered");
    assert!(r.verified);
    let out = PathBuf::from(&r.artifact);
    assert!(out.is_file(), "artifact {} must exist", out.display());
    assert!(
        (r.measured_duration_ms as i64 - 4000).abs() <= 200,
        "measured {} ms, expected ~4000",
        r.measured_duration_ms
    );
    // Export really is 1080x1920 (ffprobe via the crate's own probe).
    let (w, h) = ali_studio::tools::export::probe_frame(&out, 30).unwrap();
    assert_eq!((w, h), (1080, 1920));
    // Stage notes label real vs plan-only honestly.
    let notes: Vec<&str> = r.events.iter().map(|e| e.message.as_str()).collect();
    assert!(notes.iter().any(|n| n.contains("caption burn (real)")), "{notes:?}");
    assert!(notes.iter().any(|n| n.contains("loudness (real)")), "{notes:?}");
    assert!(notes.iter().any(|n| n.contains("export reels (real)")), "{notes:?}");
    assert!(notes.iter().any(|n| n.contains("plan-only")), "{notes:?}");
    // Scene-detect either ran or was a labelled skip.
    assert!(
        r.checkpoints.iter().any(|c| c.starts_with("scene-detect|"))
            || notes.iter().any(|n| n.contains("skipped by policy")),
        "checkpoints={:?} notes={notes:?}",
        r.checkpoints
    );
}

#[test]
fn real_pipeline_transcribe_without_weights_refuses() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("refuse");
    let (input, _srt) = fixture(&d);
    let e = run_pipeline(request(&d, &input, None)).unwrap_err();
    assert_eq!(e.mcp_kind(), "missing_tool", "{e}");
}
