//! Mixer/keyframe integration: track volume/pan render, clip
//! brightness/opacity/volume keyframes (real ffmpeg, measured).

use ali_studio::{
    Clip, FfmpegEngine, Project, RationalTime, RenderRequest, TimeRange, Timeline,
    TimelineItem, Track, TrackKind, VideoEngine,
};
use std::path::PathBuf;
use std::process::Command;

fn dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("ali-mixer-kf-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}
fn clip_file(name: &str, color: &str, freq: Option<u32>, dur: u32) -> PathBuf {
    let p = dir().join(name);
    if !p.is_file() {
        let mut cmd = Command::new("ffmpeg");
        cmd.args([
            "-y", "-f", "lavfi", "-i",
            &format!("color={color}:duration={dur}:size=320x180:rate=30"),
        ]);
        if let Some(f) = freq {
            cmd.args(["-f", "lavfi", "-i", &format!("sine=frequency={f}:duration={dur}")]);
            cmd.args(["-shortest", "-c:a", "aac"]);
        }
        cmd.args(["-c:v", "libx264", "-pix_fmt", "yuv420p", p.to_str().unwrap()]);
        assert!(cmd.status().unwrap().success());
    }
    p
}
fn mkclip(name: &str, src: PathBuf, dur_frames: i64) -> Clip {
    Clip {
        name: name.into(),
        source: src,
        source_range: TimeRange {
            start: RationalTime { value: 0, rate: 30 },
            duration: RationalTime { value: dur_frames, rate: 30 },
        },
        available_range: Some(TimeRange {
            start: RationalTime { value: 0, rate: 30 },
            duration: RationalTime { value: dur_frames, rate: 30 },
        }),
        ..Default::default()
    }
}
fn track(kind: TrackKind, items: Vec<TimelineItem>) -> Track {
    Track { kind, name: String::new(), items, ..Default::default() }
}
fn project(tracks: Vec<Track>) -> Project {
    Project {
        name: "mixer-kf".into(),
        timeline: Timeline { fps: 30, tracks, markers: vec![] },
        ..Default::default()
    }
}
async fn render(p: Project, out: &str) -> PathBuf {
    let output = dir().join(out);
    FfmpegEngine
        .render(RenderRequest {
            project: p,
            output: output.clone(),
            progress: None,
            cancel: None,
        })
        .await
        .unwrap();
    output
}
/// Stereo RMS (linear 0..1) of [start, start+dur) measured by decode.
fn channel_rms(path: &PathBuf, start: f64, dur: f64) -> (f64, f64) {
    let out = Command::new("ffmpeg")
        .args([
            "-v", "error", "-ss", &start.to_string(), "-t", &dur.to_string(),
            "-i", path.to_str().unwrap(),
            "-f", "s16le", "-ac", "2", "-ar", "44100", "-",
        ])
        .output()
        .unwrap();
    assert!(out.status.success());
    let mut sums = [0f64; 2];
    let mut counts = [0usize; 2];
    for (i, pair) in out.stdout.chunks_exact(2).enumerate() {
        let v = i16::from_le_bytes([pair[0], pair[1]]) as f64 / 32768.0;
        sums[i % 2] += v * v;
        counts[i % 2] += 1;
    }
    (
        (sums[0] / counts[0].max(1) as f64).sqrt(),
        (sums[1] / counts[1].max(1) as f64).sqrt(),
    )
}
fn pixel(path: &PathBuf, t: f64) -> (u8, u8, u8) {
    let out = Command::new("ffmpeg")
        .args([
            "-v", "error", "-ss", &t.to_string(), "-i", path.to_str().unwrap(),
            "-frames:v", "1", "-vf", "crop=2:2:160:90,format=rgb24",
            "-f", "rawvideo", "-",
        ])
        .output()
        .unwrap();
    assert!(out.status.success());
    (out.stdout[0], out.stdout[1], out.stdout[2])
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
async fn mixer_pan_and_volume_render_measured() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    // Base-only mixer: sine video, track -20 dB, hard right.
    // No audio track => no loudnorm, gain must survive as-is.
    let src = clip_file("tone.mp4", "red", Some(440), 2);
    let mut v = track(
        TrackKind::Video,
        vec![TimelineItem::Clip(mkclip("v", src.clone(), 60))],
    );
    v.volume_db = -20.0;
    v.pan = 1.0;
    let out = render(project(vec![v]), "mixer-base.mp4").await;
    let (l, r) = channel_rms(&out, 0.2, 1.5);
    assert!(r > l * 20.0, "hard right: L={l} R={r}");
    // Sine source RMS ~0.088 (measured in prep); -20 dB + pan
    // constant-power boost (+3 dB) => ~0.0125.
    assert!(r > 0.004 && r < 0.03, "gain applied, no loudnorm: R={r}");

    // Audio-track mixer: silent base + music panned hard left.
    let silent = clip_file("silent.mp4", "blue", None, 2);
    let music = clip_file("music.mp4", "black", Some(880), 2);
    let mut mclip = mkclip("music", music, 60);
    mclip.metadata.insert("volume".into(), serde_json::json!(1.0));
    let mut a = track(TrackKind::Audio, vec![TimelineItem::Clip(mclip)]);
    a.pan = -1.0;
    let out = render(
        project(vec![
            track(TrackKind::Video, vec![TimelineItem::Clip(mkclip("v", silent, 60))]),
            a,
        ]),
        "mixer-music.mp4",
    )
    .await;
    let (l, r) = channel_rms(&out, 0.2, 1.5);
    assert!(l > r * 20.0, "music hard left: L={l} R={r}");
    assert!(l > 0.01, "music audible after loudnorm: L={l}");
}

#[tokio::test]
async fn clip_keyframes_render_measured() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    // Brightness keys -0.9 -> 0 and opacity keys 0 -> 1 on a red
    // clip: start near black, end full red.
    let src = clip_file("red.mp4", "red", Some(440), 2);
    let mut c = mkclip("v", src, 60);
    c.metadata.insert(
        "real_effects".into(),
        serde_json::json!([
            {"kind": "brightness_keyframes", "keyframes": [
                {"at_ms": 0, "value": -0.9}, {"at_ms": 2000, "value": 0.0}]},
            {"kind": "opacity_keyframes", "keyframes": [
                {"at_ms": 0, "value": 0.0}, {"at_ms": 2000, "value": 1.0}]},
        ]),
    );
    let out = render(
        project(vec![track(TrackKind::Video, vec![TimelineItem::Clip(c)])]),
        "kf-video.mp4",
    )
    .await;
    let start = pixel(&out, 0.1);
    let end = pixel(&out, 1.9);
    assert!(start.0 < 40, "start dark (brightness+opacity): {start:?}");
    assert!(end.0 > 200, "end full red: {end:?}");

    // Volume keys on an audio clip: -40 dB -> 0 dB over 2 s.
    let silent = clip_file("silent.mp4", "blue", None, 2);
    let music = clip_file("music.mp4", "black", Some(880), 2);
    let mut mclip = mkclip("music", music, 60);
    mclip.metadata.insert("volume".into(), serde_json::json!(1.0));
    mclip.metadata.insert(
        "real_effects".into(),
        serde_json::json!([
            {"kind": "volume_keyframes", "keyframes": [
                {"at_ms": 0, "value": -40.0}, {"at_ms": 2000, "value": 0.0}]},
        ]),
    );
    let out = render(
        project(vec![
            track(TrackKind::Video, vec![TimelineItem::Clip(mkclip("v", silent, 60))]),
            track(TrackKind::Audio, vec![TimelineItem::Clip(mclip)]),
        ]),
        "kf-volume.mp4",
    )
    .await;
    let (l0, _) = channel_rms(&out, 0.0, 0.4);
    let (l1, _) = channel_rms(&out, 1.6, 0.4);
    assert!(
        l1 > l0 * 8.0,
        "volume keyframes ramp: early RMS {l0}, late RMS {l1}"
    );
}

#[tokio::test]
async fn mixer_out_of_range_refused() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let src = clip_file("tone.mp4", "red", Some(440), 2);
    let mut v = track(
        TrackKind::Video,
        vec![TimelineItem::Clip(mkclip("v", src, 60))],
    );
    v.pan = 2.0;
    let err = FfmpegEngine
        .render(RenderRequest {
            project: project(vec![v]),
            output: dir().join("bad-pan.mp4"),
            progress: None,
            cancel: None,
        })
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("pan"), "{err}");
}
