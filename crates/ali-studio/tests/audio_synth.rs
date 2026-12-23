//! Audio-synth round integration: procedural music (WAV + MP3),
//! SFX, metronome/count-in and voice pitch/robot rendered for
//! real, ffprobe/LUFS-verified by the module itself.

use ali_studio::audio_synth::{render_audio_synth, AudioSynthRequest};
use std::path::PathBuf;
use std::process::Command;

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ali-studio-audio-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn req(action: &str, output: &PathBuf) -> AudioSynthRequest {
    serde_json::from_value(serde_json::json!({
        "action": action,
        "output": output.to_string_lossy(),
    }))
    .unwrap()
}

fn tool_available(name: &str) -> bool {
    Command::new(name)
        .arg("-version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[test]
fn music_sfx_metronome_voice_end_to_end() {
    // WAV music/SFX/metronome render + verify natively in Rust and
    // must pass on bare CI runners with no ffmpeg/ffprobe. MP3
    // encode and voice filters genuinely need ffmpeg: skip only
    // those sections when it is absent, never fake them.
    let have_ffmpeg = tool_available("ffmpeg");
    let d = dir("e2e");

    // Music: epic WAV + calm MP3 (ffmpeg encode path).
    let wav = d.join("epic.wav");
    let mut r = req("music", &wav);
    r.mood = "epic".into();
    r.duration_ms = 4000;
    let res = render_audio_synth(&r).unwrap();
    assert!(res.verified, "{res:?}");
    assert_eq!(res.measured_ms, Some(4000));
    assert!(res.lufs_measured.unwrap() > -40.0);
    assert!(res.peak_dbfs.unwrap() <= 0.0);

    if have_ffmpeg {
    let mp3 = d.join("calm.mp3");
    let mut r = req("music", &mp3);
    r.mood = "calm".into();
    r.key = "G".into();
    r.bpm = 80.0;
    r.duration_ms = 3000;
    let res = render_audio_synth(&r).unwrap();
    assert!(res.verified, "{res:?}");
    assert_eq!(res.key.as_deref(), Some("G"));
    } else {
        eprintln!("skipping mp3 encode section: ffmpeg not available");
    }

    // SFX + metronome with count-in.
    let sfx = d.join("whoosh.wav");
    let mut r = req("sfx", &sfx);
    r.preset = "whoosh".into();
    let res = render_audio_synth(&r).unwrap();
    assert!(res.verified && res.measured_ms == Some(900), "{res:?}");

    let metro = d.join("metro.wav");
    let mut r = req("metronome", &metro);
    r.bpm = 120.0;
    r.bars = 2;
    r.count_in_bars = 1;
    let res = render_audio_synth(&r).unwrap();
    assert!(res.verified && res.measured_ms == Some(4000), "{res:?}");
    assert_eq!(res.bars, Some(2));

    // Voice: synthetic two-tone source, pitch +12 and robot.
    if have_ffmpeg {
    let src = d.join("voice.wav");
    let st = Command::new("ffmpeg")
        .args([
            "-y", "-v", "error",
            "-f", "lavfi", "-i", "sine=frequency=220:duration=2",
            "-f", "lavfi", "-i", "sine=frequency=330:duration=2",
            "-filter_complex", "[0][1]amix=inputs=2,volume=0.5",
            src.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(st.success());

    let pitched = d.join("pitched.wav");
    let mut r = req("voice", &pitched);
    r.preset = "pitch".into();
    r.semitones = 12.0;
    r.source = Some(src.to_string_lossy().into());
    let res = render_audio_synth(&r).unwrap();
    assert!(res.verified, "{res:?}");
    assert!((res.measured_ms.unwrap() as i64 - 2000).abs() <= 250);

    let robot = d.join("robot.mp3");
    let mut r = req("voice", &robot);
    r.preset = "robot".into();
    r.source = Some(src.to_string_lossy().into());
    let res = render_audio_synth(&r).unwrap();
    assert!(res.verified, "{res:?}");
    } else {
        eprintln!("skipping voice section: ffmpeg not available");
    }

    // Refusals are named, never faked.
    let mut r = req("voice", &d.join("x.wav"));
    r.preset = "pitch".into();
    assert!(render_audio_synth(&r).is_err(), "voice without source");
    let mut r = req("music", &d.join("x.xyz"));
    r.duration_ms = 1000;
    assert!(render_audio_synth(&r).is_err(), "bad extension");
}
