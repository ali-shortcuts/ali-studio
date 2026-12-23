//! Multi-round-6: map route + lyric video + sports telestration.
use ali_studio::lyric_video::*;
use ali_studio::map_route::*;
use ali_studio::sports::*;

fn tmp(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("ali-mr6-it-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

fn ffmpeg(args: &[&str]) {
    let out = std::process::Command::new("ffmpeg")
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "ffmpeg {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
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
fn map_route_gpx_and_info() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let gpx = tmp("route.gpx");
    std::fs::write(
        &gpx,
        r#"<?xml version="1.0"?><gpx version="1.1"><trk><trkseg>
        <trkpt lat="34.5328" lon="69.1655"><ele>1791</ele><name>Kabul</name></trkpt>
        <trkpt lat="34.55" lon="69.65"><ele>1500</ele></trkpt>
        <trkpt lat="34.4342" lon="70.4478"><ele>575</ele><name>Jalalabad</name></trkpt>
        </trkseg></trk></gpx>"#,
    )
    .unwrap();
    let info = run_map_route(&MapRouteRequest {
        action: "info".into(),
        gpx_path: Some(gpx.to_string_lossy().into()),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(info.points, 3);
    assert!(info.distance_m > 100_000.0, "{}", info.distance_m);
    assert_eq!(info.elevation_gain_m, Some(0.0));

    let out = tmp("route.mp4");
    let r = run_map_route(&MapRouteRequest {
        action: "route".into(),
        output: out.to_string_lossy().into(),
        gpx_path: Some(gpx.to_string_lossy().into()),
        title: "مسیر کابل".into(),
        width: 640,
        height: 360,
        duration_ms: 2000,
        fps: 30,
        fa_digits: true,
        markers: vec![Coord {
            lat: 34.5,
            lon: 69.9,
            ele: None,
            label: "توقف".into(),
        }],
        ..Default::default()
    })
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.frames, 60);

    // Refusals: no coords, bad style, antimeridian.
    assert!(run_map_route(&MapRouteRequest {
        action: "route".into(),
        output: tmp("x.mp4").to_string_lossy().into(),
        ..Default::default()
    })
    .is_err());
    assert!(run_map_route(&MapRouteRequest {
        action: "route".into(),
        output: tmp("x.mp4").to_string_lossy().into(),
        coords: vec![
            Coord { lat: 0.0, lon: 179.0, ele: None, label: String::new() },
            Coord { lat: 0.0, lon: -179.0, ele: None, label: String::new() },
        ],
        ..Default::default()
    })
    .is_err());
}

#[test]
fn lyric_video_full_with_audio() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    // 4 s click+ tone audio at 120 BPM.
    let audio = tmp("song.wav");
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi",
        "-i", "sine=frequency=440:duration=4",
        "-f", "lavfi",
        "-i", "aevalsrc=if(eq(mod(n\\,11025)\\,0)\\,0.9\\,0):s=22050:d=4",
        "-filter_complex", "[0:a][1:a]amix=inputs=2:duration=first[a]",
        "-map", "[a]",
        audio.to_str().unwrap(),
    ]);
    let srt = tmp("lyrics.srt");
    std::fs::write(
        &srt,
        "1\n00:00:00,000 --> 00:00:02,000\nسلام دنیا سلام\n\n2\n00:00:02,000 --> 00:00:04,000\nhello lyric world\n",
    )
    .unwrap();
    let out = tmp("lyric.mp4");
    let r = run_lyric_video(&LyricRequest {
        action: "full".into(),
        output: out.to_string_lossy().into(),
        srt_path: Some(srt.to_string_lossy().into()),
        audio_path: Some(audio.to_string_lossy().into()),
        title: "ترانه".into(),
        width: 640,
        height: 360,
        fps: 30,
        ..Default::default()
    })
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.lines, 2);
    assert_eq!(r.word_timing_source, "proportional");

    // Karaoke with caller words, no audio.
    let out2 = tmp("karaoke.mp4");
    let r2 = run_lyric_video(&LyricRequest {
        action: "karaoke".into(),
        output: out2.to_string_lossy().into(),
        lines: vec![LyricLine {
            start_ms: 0,
            end_ms: 2000,
            text: "one two three".into(),
            words: vec![
                LyricWord { start_ms: 0, end_ms: 600, text: "one".into() },
                LyricWord { start_ms: 600, end_ms: 1200, text: "two".into() },
                LyricWord { start_ms: 1200, end_ms: 2000, text: "three".into() },
            ],
        }],
        width: 640,
        height: 360,
        duration_ms: 2000,
        fps: 30,
        ..Default::default()
    })
    .unwrap();
    assert!(r2.verified, "{r2:?}");
    assert_eq!(r2.word_timing_source, "caller");

    // Visualizer without audio refuses.
    assert!(run_lyric_video(&LyricRequest {
        action: "visualizer".into(),
        output: tmp("v.mp4").to_string_lossy().into(),
        lines: vec![LyricLine {
            start_ms: 0,
            end_ms: 1000,
            text: "x".into(),
            words: Vec::new(),
        }],
        ..Default::default()
    })
    .is_err());
}

#[test]
fn sports_freeze_scorebug_annotations() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let src = tmp("match.mp4");
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=30:duration=3",
        "-f", "lavfi", "-i", "sine=frequency=330:duration=3",
        "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest",
        src.to_str().unwrap(),
    ]);
    let out = tmp("sports.mp4");
    let r = run_sports(&SportsRequest {
        action: "full".into(),
        source: Some(src.to_string_lossy().into()),
        output: out.to_string_lossy().into(),
        annotations: vec![
            Annotation {
                kind: "arrow".into(),
                start_ms: 200,
                end_ms: 2800,
                x: 0.25,
                y: 0.65,
                x2: 0.62,
                y2: 0.42,
                label: "حرکت".into(),
                track: vec![
                    TrackPoint { at_ms: 200, x: 0.25, y: 0.65 },
                    TrackPoint { at_ms: 2800, x: 0.35, y: 0.60 },
                ],
                ..Default::default()
            },
            Annotation {
                kind: "spotlight".into(),
                start_ms: 1000,
                end_ms: 2500,
                x: 0.55,
                y: 0.5,
                radius: 0.30,
                ..Default::default()
            },
        ],
        freezes: vec![FreezeSegment {
            at_ms: 1500,
            hold_ms: 1000,
            annotations: vec![Annotation {
                kind: "ellipse".into(),
                start_ms: 0,
                end_ms: 1000,
                x: 0.55,
                y: 0.62,
                rx: 0.10,
                ry: 0.06,
                ..Default::default()
            }],
        }],
        scorebug: Some(Scorebug {
            home: "کابل".into(),
            away: "هرات".into(),
            home_score: 1,
            away_score: 0,
            clock: "12:30".into(),
            period: "1H".into(),
            template: "broadcast".into(),
            running_clock: true,
            events: vec![ScoreEvent {
                at_ms: 2000,
                home_score: 2,
                away_score: 0,
                clock: "13:00".into(),
                period: String::new(),
            }],
            ..Default::default()
        }),
        ..Default::default()
    })
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.freeze_added_ms, 1000);
    // Source 3 s + 1 s freeze ≈ 4 s even with audio carried.
    assert!(
        (r.duration_ms as i64 - 4000).abs() <= 600,
        "duration {}",
        r.duration_ms
    );

    // Unknown annotation kind refuses.
    assert!(run_sports(&SportsRequest {
        action: "telestrate".into(),
        source: Some(src.to_string_lossy().into()),
        output: tmp("bad.mp4").to_string_lossy().into(),
        annotations: vec![Annotation {
            kind: "laser".into(),
            start_ms: 0,
            end_ms: 1000,
            ..Default::default()
        }],
        ..Default::default()
    })
    .is_err());
}
