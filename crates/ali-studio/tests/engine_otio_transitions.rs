//! Real-tool integration tests for Agent Y's engine work:
//! OTIO export -> import round-trip, crossfade (xfade +
//! acrossfade) multi-clip render, and single audio-track mixing
//! (amix + loudnorm to -14 LUFS).
//!
//! Each test runs the actual ffmpeg subprocesses on synthetic
//! clips (testsrc + sine), so they need FFmpeg 8.1.2. The fixtures
//! live in a unique temp dir, not in the crate directory.

use ali_studio::{
    Clip, FfmpegEngine, Project, RationalTime, RenderRequest, Timeline, TimelineItem, Track,
    TrackKind, Transition, VideoEngine,
};
use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;

fn work_dir() -> PathBuf {
    static ONCE: OnceLock<PathBuf> = OnceLock::new();
    ONCE.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!(
            "ali-studio-otio-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    })
    .clone()
}

/// One 2 s clip: 640x360 testsrc @30 + sine tone, h264 + AAC.
fn fixture_clip(name: &str, freq: u32) -> PathBuf {
    let path = work_dir().join(name);
    if !path.is_file() {
        let st = Command::new("ffmpeg")
            .args([
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=2:size=640x360:rate=30",
                "-f",
                "lavfi",
                "-i",
                &format!("sine=frequency={freq}:duration=2"),
                "-shortest",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                path.to_str().unwrap(),
            ])
            .status()
            .unwrap();
        assert!(st.success(), "fixture clip {name} failed to build");
    }
    path
}

/// 4 s of music (sine 880 Hz WAV) for the audio-track mix.
fn fixture_music() -> PathBuf {
    let path = work_dir().join("music.wav");
    if !path.is_file() {
        let st = Command::new("ffmpeg")
            .args([
                "-y",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=880:duration=4",
                path.to_str().unwrap(),
            ])
            .status()
            .unwrap();
        assert!(st.success(), "fixture music failed to build");
    }
    path
}

fn clip(path: PathBuf) -> Clip {
    Clip::from_legacy_ms(path, 0, 2000, 30).unwrap()
}

fn crossfade(fps: i32, in_off: i64, out_off: i64) -> TimelineItem {
    TimelineItem::Transition(Transition {
        kind: "cross_dissolve".to_string(),
        in_offset: RationalTime::new(in_off, fps).unwrap(),
        out_offset: RationalTime::new(out_off, fps).unwrap(),
    })
}

/// Two 2 s clips with a 0.5 s cross-dissolve between them.
fn crossfade_project() -> Project {
    let a = clip(fixture_clip("a.mp4", 440));
    let b = clip(fixture_clip("b.mp4", 660));
    let mut tl = Timeline::new(30);
    tl.tracks.push(Track {
        kind: TrackKind::Video,
        name: "V1".to_string(),
        items: vec![
            TimelineItem::Clip(a),
            crossfade(30, 7, 8),
            TimelineItem::Clip(b),
        ],
        ..Default::default()
    });
    Project {
        name: "xfade".into(),
        timeline: tl,
        ..Default::default()
    }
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

#[tokio::test]
async fn crossfade_renders_two_clips() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let engine = FfmpegEngine;
    let out = work_dir().join("xfade-out.mp4");
    let r = engine
        .render(RenderRequest {
            project: crossfade_project(),
            output: out.clone(),
            progress: None,
            cancel: None,
        })
        .await
        .unwrap();
    // 2 + 2 - 0.5 = 3.5 s, at the multi-clip tolerance 0.15.
    assert!(
        (r.duration_s - 3.5).abs() <= 0.15,
        "crossfade duration {} != 3.5",
        r.duration_s
    );
    let v = engine.verify(&out, Some(3.5), 0.15).await.unwrap();
    assert!(v.decodes_cleanly);
}

#[tokio::test]
async fn crossfade_rejects_unknown_kind() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let engine = FfmpegEngine;
    let mut p = crossfade_project();
    if let TimelineItem::Transition(t) = &mut p.timeline.tracks[0].items[1] {
        t.kind = "bogus_kind".to_string();
    }
    let out = work_dir().join("wipe-out.mp4");
    let err = engine
        .render(RenderRequest {
            project: p,
            output: out,
            progress: None,
            cancel: None,
        })
        .await
        .unwrap_err();
    assert!(err.to_string().contains("bogus_kind"), "{err}");
}

#[tokio::test]
async fn audio_track_mixes_under_video() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let engine = FfmpegEngine;
    let a = clip(fixture_clip("a.mp4", 440));
    let b = clip(fixture_clip("b.mp4", 660));
    let mut music = clip(fixture_music());
    // from_legacy_ms gives a 2 s source_range; the music file is 4 s.
    music.source_range = ali_studio::TimeRange::new(
        RationalTime::new(0, 30).unwrap(),
        RationalTime::new(120, 30).unwrap(),
    )
    .unwrap();
    music
        .metadata
        .insert("volume".to_string(), serde_json::Value::from(0.5));
    let mut tl = Timeline::new(30);
    tl.tracks.push(Track {
        kind: TrackKind::Video,
        name: "V1".to_string(),
        items: vec![TimelineItem::Clip(a), TimelineItem::Clip(b)],
     ..Default::default() });
    tl.tracks.push(Track {
        kind: TrackKind::Audio,
        name: "A1".to_string(),
        items: vec![TimelineItem::Clip(music)],
     ..Default::default() });
    let project = Project {
        name: "music-mix".into(),
        timeline: tl,
     ..Default::default() };
    let out = work_dir().join("music-mix-out.mp4");
    let r = engine
        .render(RenderRequest {
            project,
            output: out.clone(),
            progress: None,
            cancel: None,
        })
        .await
        .unwrap();
    // Video is 2 + 2 = 4 s (concat path, +0.043 s offset is inside tol).
    assert!(
        (r.duration_s - 4.0).abs() <= 0.2,
        "mixed duration {} != 4.0",
        r.duration_s
    );
    let rep = engine
        .inspect(&ali_studio::MediaInput {
            path: out.clone(),
        })
        .await
        .unwrap();
    assert_eq!(rep.audio_codec.as_deref(), Some("aac"));
    let v = engine.verify(&out, Some(4.0), 0.2).await.unwrap();
    assert!(v.decodes_cleanly);
}

#[tokio::test]
async fn audio_mix_refuses_three_audio_tracks() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let engine = FfmpegEngine;
    let a = clip(fixture_clip("a.mp4", 440));
    let m1 = clip(fixture_music());
    let m2 = clip(fixture_music());
    let mut tl = Timeline::new(30);
    tl.tracks.push(Track {
        kind: TrackKind::Video,
        name: "V1".to_string(),
        items: vec![TimelineItem::Clip(a)],
     ..Default::default() });
    for name in ["A1", "A2", "A3"] {
        tl.tracks.push(Track {
            kind: TrackKind::Audio,
            name: name.to_string(),
            items: vec![TimelineItem::Clip(if name == "A1" {
                m1.clone()
            } else {
                m2.clone()
            })],
         ..Default::default() });
    }
    let project = Project {
        name: "two-audio".into(),
        timeline: tl,
     ..Default::default() };
    let out = work_dir().join("two-audio-out.mp4");
    let err = engine
        .render(RenderRequest {
            project,
            output: out,
            progress: None,
            cancel: None,
        })
        .await
        .unwrap_err();
    assert!(err.to_string().contains("two audio tracks"), "{err}");
}

#[tokio::test]
async fn otio_export_import_render_round_trip() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let engine = FfmpegEngine;
    let project = crossfade_project();
    let otio = work_dir().join("round-trip.otio.json");
    let r = engine.export_otio(project, &otio).await.unwrap();
    assert_eq!(r.clips, 2);
    assert_eq!(r.tracks, 1);
    assert!((r.duration_s - 4.0).abs() < 1e-9);
    let imp = Project::from_otio_json(&otio).unwrap();
    assert_eq!(imp.project.timeline.clip_count(), 2);
    assert!((imp.project.timeline.duration_seconds() - 4.0).abs() < 1e-9);
    // The imported project renders the same crossfade.
    let out = work_dir().join("round-trip-out.mp4");
    let rendered = engine
        .render(RenderRequest {
            project: imp.project,
            output: out.clone(),
            progress: None,
            cancel: None,
        })
        .await
        .unwrap();
    assert!(
        (rendered.duration_s - 3.5).abs() <= 0.15,
        "round-trip render {} != 3.5",
        rendered.duration_s
    );
    let v = engine.verify(&out, Some(3.5), 0.15).await.unwrap();
    assert!(v.decodes_cleanly);
}

#[tokio::test]
async fn otio_export_refuses_audio_track_over_mcp_shape() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    // Same refusal the CLI/MCP surface: export_otio on a project
    // with an audio track fails before any file is written.
    let engine = FfmpegEngine;
    let a = clip(fixture_clip("a.mp4", 440));
    let m = clip(fixture_music());
    let mut tl = Timeline::new(30);
    tl.tracks.push(Track {
        kind: TrackKind::Video,
        name: "V1".to_string(),
        items: vec![TimelineItem::Clip(a)],
     ..Default::default() });
    tl.tracks.push(Track {
        kind: TrackKind::Audio,
        name: "A1".to_string(),
        items: vec![TimelineItem::Clip(m)],
     ..Default::default() });
    let project = Project {
        name: "with-music".into(),
        timeline: tl,
     ..Default::default() };
    let otio = work_dir().join("refused.otio.json");
    let err = engine.export_otio(project, &otio).await.unwrap_err();
    assert!(err.to_string().contains("audio"), "{err}");
    assert!(!otio.exists(), "refused export must not write a file");
}
