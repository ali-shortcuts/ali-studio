//! Color/audio round: .cube LUT validation + apply, scopes PNGs
//! + signalstats, sidechain ducking, gate/de-esser voice clean,
//! loudness presets, multicam waveform sync + angle render,
//! deterministic beat detection -> markers. Synthetic media only.

use ali_studio::color_audio::*;
use ali_studio::{Project, Timeline};
use std::path::PathBuf;
use std::process::Command;

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "ali-studio-coloraudio-{tag}-{}-{}",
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

/// Warm-shift cube: R boosted, B cut — measurable colour change.
fn warm_cube(d: &PathBuf) -> PathBuf {
    let size = 8u32;
    let mut s = format!("TITLE \"warm-test\"\nLUT_3D_SIZE {size}\n");
    let n = (size - 1) as f64;
    for b in 0..size {
        for g in 0..size {
            for r in 0..size {
                s.push_str(&format!(
                    "{:.4} {:.4} {:.4}\n",
                    (r as f64 / n * 1.15).min(1.0),
                    g as f64 / n,
                    b as f64 / n * 0.8
                ));
            }
        }
    }
    let p = d.join("warm.cube");
    std::fs::write(&p, s).unwrap();
    p
}

fn clip_with_clicks(d: &PathBuf, name: &str, color: &str, delay_s: f64) -> PathBuf {
    // Video + click track (short bursts every 0.5 s = 120 BPM),
    // optionally delayed to simulate a later-started camera.
    let out = d.join(name);
    let delay_ms = (delay_s * 1000.0) as u64;
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i",
        &format!("color=c={color}:size=640x360:rate=30:duration=6"),
        "-f", "lavfi", "-i",
        "aevalsrc='if(lt(mod(t\\,0.5)\\,0.05)\\,(0.3+0.7*abs(sin(floor(t*2)*2.7)))*sin(2*PI*880*t)\\,0.01*sin(2*PI*220*t))':s=48000:d=6",
        "-af", &format!("adelay={delay_ms}:all=1,apad=whole_dur=6"),
        "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac",
        "-shortest", out.to_str().unwrap(),
    ]);
    out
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
fn lut_scopes_duck_clean_sync_beats() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("main");
    let cube = warm_cube(&d);
    let info = validate_cube(&cube).unwrap();
    assert_eq!(info.size, 8);
    assert_eq!(info.entries, 512);

    let cam_a = clip_with_clicks(&d, "cam-a.mp4", "red", 0.0);
    let cam_b = clip_with_clicks(&d, "cam-b.mp4", "blue", 0.7);

    // LUT apply at full + half intensity, verified duration.
    let graded = d.join("graded.mp4");
    let r = apply_lut(&cam_a, &cube, &graded, 1.0).unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!((r.width, r.height), (640, 360));
    let half = d.join("graded-half.mp4");
    assert!(apply_lut(&cam_a, &cube, &half, 0.5).unwrap().verified);
    // Bad intensity + corrupt cube refuse input.
    assert!(apply_lut(&cam_a, &cube, &half, 1.5).is_err());
    let bad = d.join("bad.cube");
    std::fs::write(&bad, "LUT_3D_SIZE 2\n0 0 0\n").unwrap();
    assert!(apply_lut(&cam_a, &bad, &half, 1.0).is_err());

    // Scopes: 3 PNGs + signalstats numbers for a red frame.
    let sc = scopes(&cam_a, 1000, &d.join("scopes")).unwrap();
    assert!(sc.verified, "{sc:?}");
    for p in [&sc.histogram_png, &sc.waveform_png, &sc.vectorscope_png] {
        assert!(PathBuf::from(p).exists(), "{p}");
    }
    assert!(sc.y_avg.unwrap() > 0.0);

    // Ducking: voice bursts + steady music tone.
    let voice = d.join("voice.wav");
    ffmpeg(&[
        "-y", "-v", "error", "-f", "lavfi", "-i",
        "aevalsrc='if(lt(mod(t\\,2)\\,1)\\,0.8*sin(2*PI*300*t)\\,0)':s=48000:d=6",
        voice.to_str().unwrap(),
    ]);
    let music = d.join("music.wav");
    ffmpeg(&[
        "-y", "-v", "error", "-f", "lavfi", "-i",
        "sine=frequency=180:duration=6", "-af", "volume=0.5",
        music.to_str().unwrap(),
    ]);
    let ducked = d.join("ducked.m4a");
    let params = DuckParams {
        loudness: LoudnessPreset::Podcast,
        ..Default::default()
    };
    let r = duck_music(&voice, &music, &ducked, &params).unwrap();
    assert!(r.verified, "{r:?}");
    let lufs = r.measured_lufs.unwrap();
    assert!((lufs - (-16.0)).abs() < 2.5, "podcast loudness {lufs}");

    // Voice clean at broadcast preset.
    let cleaned = d.join("cleaned.m4a");
    let r = clean_voice(
        &voice,
        &cleaned,
        &VoiceCleanParams {
            loudness: LoudnessPreset::Broadcast,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(r.verified, "{r:?}");
    let lufs = r.measured_lufs.unwrap();
    assert!((lufs - (-23.0)).abs() < 2.5, "broadcast loudness {lufs}");

    // Multicam sync: cam-b started 700 ms late.
    let sync = multicam_sync(&cam_a, &cam_b).unwrap();
    assert!(
        (sync.offset_ms - 700).abs() <= 60,
        "offset {} ms (corr {:.2})",
        sync.offset_ms, sync.correlation
    );
    assert!(sync.correlation > 0.5, "corr {}", sync.correlation);

    // Angle-switch render across the offset.
    let multi = d.join("multicam.mp4");
    let r = multicam_render(
        &cam_a,
        &cam_b,
        &[
            AngleSwitch { at_ms: 0, angle: 0 },
            AngleSwitch { at_ms: 2000, angle: 1 },
            AngleSwitch { at_ms: 4000, angle: 0 },
        ],
        Some(6000),
        LoudnessPreset::Streaming,
        &multi,
    )
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.segments, 3);

    // Beats: clicks every 500 ms -> ~120 BPM, markers added once.
    let beats = detect_beats(&cam_a, 250, 6.0).unwrap();
    assert!(beats.beats_ms.len() >= 8, "beats {:?}", beats.beats_ms);
    let bpm = beats.bpm.unwrap();
    assert!((bpm - 120.0).abs() < 12.0, "bpm {bpm}");
    let mut project = Project {
        name: "beats".into(),
        timeline: Timeline::new(30),
        ..Default::default()
    };
    let added = beats_to_markers(&mut project, &beats.beats_ms);
    assert_eq!(added, beats.beats_ms.len());
    assert_eq!(beats_to_markers(&mut project, &beats.beats_ms), 0);
}
