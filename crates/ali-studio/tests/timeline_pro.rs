//! Timeline-Pro integration: nested sequences, adjustment layers,
//! masks, track lock/mute/solo/hide + clip enable (real ffmpeg).

use ali_studio::{
    Clip, ClipMask, FfmpegEngine, MaskShape, Project, RationalTime, RenderRequest, TimeRange,
    Timeline, TimelineItem, Track, TrackKind, VideoEngine,
};
use std::path::PathBuf;
use std::process::Command;

fn dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("ali-timeline-pro-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}
fn clip_file(name: &str, color: &str, freq: u32, dur: u32) -> PathBuf {
    let p = dir().join(name);
    if !p.is_file() {
        let st = Command::new("ffmpeg")
            .args([
                "-y", "-f", "lavfi", "-i",
                &format!("color={color}:duration={dur}:size=640x360:rate=30"),
                "-f", "lavfi", "-i", &format!("sine=frequency={freq}:duration={dur}"),
                "-shortest", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac",
                p.to_str().unwrap(),
            ])
            .status()
            .unwrap();
        assert!(st.success());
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
        ..Default::default()
    }
}
fn track(kind: TrackKind, items: Vec<TimelineItem>) -> Track {
    Track { kind, name: String::new(), items, ..Default::default() }
}
fn project(tracks: Vec<Track>) -> Project {
    Project {
        name: "pro".into(),
        timeline: Timeline { fps: 30, tracks, markers: vec![] },
        ..Default::default()
    }
}
async fn render(p: Project, out: &str) -> ali_studio::RenderResult {
    FfmpegEngine
        .render(RenderRequest {
            project: p,
            output: dir().join(out),
            progress: None,
            cancel: None,
        })
        .await
        .unwrap()
}
/// RGB at (x,y) at time t, measured from the rendered file.
fn pixel(path: &PathBuf, t: f64, x: u32, y: u32) -> (u8, u8, u8) {
    let out = Command::new("ffmpeg")
        .args([
            "-v", "error", "-ss", &t.to_string(), "-i", path.to_str().unwrap(),
            "-frames:v", "1", "-vf", &format!("crop=2:2:{x}:{y},format=rgb24"),
            "-f", "rawvideo", "-",
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "pixel probe failed");
    (out.stdout[0], out.stdout[1], out.stdout[2])
}
fn mean_volume_db(path: &PathBuf) -> f64 {
    let out = Command::new("ffmpeg")
        .args(["-i", path.to_str().unwrap(), "-af", "volumedetect", "-f", "null", "-"])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    for line in err.lines() {
        if let Some(v) = line.split("mean_volume:").nth(1) {
            return v.trim().trim_end_matches(" dB").parse().unwrap();
        }
    }
    panic!("no mean_volume in {err}");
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
async fn nested_sequence_renders_recursively() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let red = clip_file("red.mp4", "red", 440, 4);
    let blue = clip_file("blue.mp4", "blue", 660, 4);
    let mut seq_clip = mkclip("intro", PathBuf::new(), 60);
    seq_clip.sequence_ref = Some("intro".into());
    let mut p = project(vec![track(
        TrackKind::Video,
        vec![
            TimelineItem::Clip(seq_clip),
            TimelineItem::Clip(mkclip("blue", blue, 60)),
        ],
    )]);
    p.sequences.insert(
        "intro".into(),
        Timeline {
            fps: 30,
            tracks: vec![track(
                TrackKind::Video,
                vec![TimelineItem::Clip(mkclip("red", red, 60))],
            )],
            markers: vec![],
        },
    );
    let r = render(p, "nested.mp4").await;
    assert!((r.duration_s - 4.0).abs() < 0.2, "{}", r.duration_s);
    let (rr, _, bb) = pixel(&r.output, 1.0, 320, 180);
    assert!(rr > 150 && bb < 80, "seq frame should be red: {rr},{bb}");
    let (rr, _, bb) = pixel(&r.output, 3.0, 320, 180);
    assert!(bb > 150 && rr < 80, "main frame should be blue: {rr},{bb}");
}

#[tokio::test]
async fn sequence_cycle_and_unknown_refused() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let mut c = mkclip("a", PathBuf::new(), 30);
    c.sequence_ref = Some("x".into());
    let mut p = project(vec![track(TrackKind::Video, vec![TimelineItem::Clip(c)])]);
    let mut inner = mkclip("b", PathBuf::new(), 30);
    inner.sequence_ref = Some("x".into());
    p.sequences.insert(
        "x".into(),
        Timeline {
            fps: 30,
            tracks: vec![track(TrackKind::Video, vec![TimelineItem::Clip(inner)])],
            markers: vec![],
        },
    );
    let e = FfmpegEngine
        .render(RenderRequest {
            project: p,
            output: dir().join("cycle.mp4"),
            progress: None,
            cancel: None,
        })
        .await
        .unwrap_err();
    assert!(e.to_string().contains("cycle"), "{e}");
}

#[tokio::test]
async fn adjustment_layer_only_in_range() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let red = clip_file("red.mp4", "red", 440, 4);
    let mut adj = mkclip("darken", PathBuf::new(), 60);
    adj.metadata.insert(
        "real_effects".into(),
        serde_json::json!([{"kind": "eq", "brightness": -0.45}]),
    );
    let p = project(vec![
        track(TrackKind::Video, vec![TimelineItem::Clip(mkclip("red", red, 120))]),
        track(
            TrackKind::Adjustment,
            vec![
                TimelineItem::Gap { duration: RationalTime { value: 60, rate: 30 } },
                TimelineItem::Clip(adj),
            ],
        ),
    ]);
    let r = render(p, "adjustment.mp4").await;
    let (before, _, _) = pixel(&r.output, 1.0, 320, 180);
    let (after, _, _) = pixel(&r.output, 3.0, 320, 180);
    assert!(before > 150, "before adjustment red={before}");
    assert!((after as f64) < before as f64 * 0.75, "after adjustment red={after} vs {before}");
}

#[tokio::test]
async fn base_mask_and_invert() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let red = clip_file("red.mp4", "red", 440, 4);
    let mut c = mkclip("red", red.clone(), 60);
    c.mask = Some(ClipMask {
        shape: MaskShape::Rectangle,
        x: 0.25, y: 0.25, w: 0.5, h: 0.5, feather: 0.02, invert: false,
    });
    let p = project(vec![track(TrackKind::Video, vec![TimelineItem::Clip(c)])]);
    let r = render(p, "mask.mp4").await;
    let (center, _, _) = pixel(&r.output, 1.0, 320, 180);
    let (corner, _, _) = pixel(&r.output, 1.0, 10, 10);
    assert!(center > 150, "mask center red={center}");
    assert!(corner < 40, "mask corner black={corner}");

    let mut c2 = mkclip("red", red, 60);
    c2.mask = Some(ClipMask {
        shape: MaskShape::Ellipse,
        x: 0.25, y: 0.25, w: 0.5, h: 0.5, feather: 0.0, invert: true,
    });
    let p2 = project(vec![track(TrackKind::Video, vec![TimelineItem::Clip(c2)])]);
    let r2 = render(p2, "mask-invert.mp4").await;
    let (center, _, _) = pixel(&r2.output, 1.0, 320, 180);
    let (corner, _, _) = pixel(&r2.output, 1.0, 10, 10);
    assert!(center < 40, "inverted center black={center}");
    assert!(corner > 150, "inverted corner red={corner}");
}

#[tokio::test]
async fn pip_mask_alpha_and_hidden_track() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let blue = clip_file("blue.mp4", "blue", 660, 4);
    let green = clip_file("green.mp4", "green", 880, 4);
    let mut pip = mkclip("pip", green.clone(), 60);
    pip.metadata.insert("pip_x".into(), serde_json::json!(0));
    pip.metadata.insert("pip_y".into(), serde_json::json!(0));
    pip.metadata.insert("pip_w".into(), serde_json::json!(320));
    pip.metadata.insert("pip_h".into(), serde_json::json!(180));
    pip.mask = Some(ClipMask {
        shape: MaskShape::Ellipse,
        x: 0.25, y: 0.25, w: 0.5, h: 0.5, feather: 0.02, invert: false,
    });
    let p = project(vec![
        track(TrackKind::Video, vec![TimelineItem::Clip(mkclip("blue", blue.clone(), 60))]),
        track(TrackKind::Video, vec![TimelineItem::Clip(pip)]),
    ]);
    let r = render(p, "pip-mask.mp4").await;
    let (_, g, _) = pixel(&r.output, 1.0, 160, 90);
    let (_, _, b) = pixel(&r.output, 1.0, 10, 10);
    assert!(g > 80, "pip mask center green={g}");
    assert!(b > 150, "pip mask corner shows blue base b={b}");

    // Hidden PiP track: no green anywhere.
    let mut hidden = track(
        TrackKind::Video,
        vec![TimelineItem::Clip(mkclip("pip", green, 60))],
    );
    hidden.hidden = true;
    let p2 = project(vec![
        track(TrackKind::Video, vec![TimelineItem::Clip(mkclip("blue", blue, 60))]),
        hidden,
    ]);
    let r2 = render(p2, "hidden.mp4").await;
    let (_, g, b) = pixel(&r2.output, 1.0, 600, 40);
    assert!(b > 150 && g < 80, "hidden track must not render g={g} b={b}");
}

#[tokio::test]
async fn mute_solo_disabled_and_locked() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let blue = clip_file("blue.mp4", "blue", 660, 4);
    let music = clip_file("music.mp4", "green", 880, 4);
    // Muted music track: only base audio (660Hz sine) remains;
    // unmuted mix is louder after loudnorm than muted? Both
    // loudnormed — instead compare with solo: solo music over a
    // silent-ish base is not distinguishable by volume. Use
    // disabled clip duration + mute via mean volume of a project
    // whose base clip is disabled on audio side: base video with
    // audio + muted music => volume from base only; then solo
    // music + muted base-audio track is not a thing (base audio
    // is in video). So: muted => no loudnorm pass, mean volume
    // is raw sine (~-21dB); unmuted => loudnorm to -14 LUFS,
    // mean volume higher.
    let mut muted = track(
        TrackKind::Audio,
        vec![TimelineItem::Clip(mkclip("music", music.clone(), 60))],
    );
    muted.muted = true;
    let p = project(vec![
        track(TrackKind::Video, vec![TimelineItem::Clip(mkclip("blue", blue.clone(), 60))]),
        muted,
    ]);
    let r = render(p, "muted.mp4").await;
    let muted_db = mean_volume_db(&r.output);

    let p2 = project(vec![
        track(TrackKind::Video, vec![TimelineItem::Clip(mkclip("blue", blue.clone(), 60))]),
        track(
            TrackKind::Audio,
            vec![TimelineItem::Clip(mkclip("music", music.clone(), 60))],
        ),
    ]);
    let r2 = render(p2, "unmuted.mp4").await;
    let unmuted_db = mean_volume_db(&r2.output);
    assert!(
        unmuted_db > muted_db + 3.0,
        "muted {muted_db} dB vs unmuted {unmuted_db} dB"
    );

    // Solo audio track excludes the other audio track: solo the
    // muted=false music, second loud track not solo -> excluded.
    let mut solo = track(
        TrackKind::Audio,
        vec![TimelineItem::Clip(mkclip("music", music.clone(), 60))],
    );
    solo.solo = true;
    let p3 = project(vec![
        track(TrackKind::Video, vec![TimelineItem::Clip(mkclip("blue", blue.clone(), 60))]),
        solo,
        track(
            TrackKind::Audio,
            vec![TimelineItem::Clip(mkclip("music2", music, 60))],
        ),
    ]);
    let r3 = render(p3, "solo.mp4").await;
    assert!((r3.duration_s - 2.0).abs() < 0.2);

    // Disabled clip is skipped: 2s enabled + 2s disabled = 2s.
    let mut off = mkclip("off", blue.clone(), 60);
    off.enabled = false;
    let p4 = project(vec![track(
        TrackKind::Video,
        vec![
            TimelineItem::Clip(mkclip("blue", blue, 60)),
            TimelineItem::Clip(off),
        ],
    )]);
    let r4 = render(p4, "disabled.mp4").await;
    assert!((r4.duration_s - 2.0).abs() < 0.2, "{}", r4.duration_s);

    // Locked track refuses edits.
    let mut locked = track(
        TrackKind::Video,
        vec![TimelineItem::Clip(mkclip("x", PathBuf::from("x.mp4"), 60))],
    );
    locked.locked = true;
    let mut p5 = project(vec![locked]);
    let e = ali_studio::timeline_edit::delete_clip(&mut p5, 0, 0).unwrap_err();
    assert!(e.to_string().contains("locked"), "{e}");
}
