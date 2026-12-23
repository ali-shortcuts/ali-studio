//! Multi-round-2 integration: Round D colour grading (wheels/
//! curves/HSL LUT, ffmpeg curves, shot match, stats, lut
//! export), Round E audio restoration (declip/declick/hum/
//! wind/dialogue/chain/analyze with measured before/after),
//! Round F 360 video (reframe keyframes, planet, VR180 both
//! ways, stabilise from roll track, info) — all rendered for
//! real on synthetic media and verified by the modules.

use ali_studio::grade::{run_grade, GradeRequest};
use ali_studio::restore::{run_restore, RestoreRequest};
use ali_studio::video360::{run_video360, Video360Request};
use std::path::{Path, PathBuf};
use std::process::Command;

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ali-studio-mr2-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn ffmpeg(args: &[&str]) {
    let out = Command::new("ffmpeg").args(args).output().unwrap();
    assert!(
        out.status.success(),
        "ffmpeg {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn grade_req(action: &str, source: &Path, output: &Path) -> GradeRequest {
    serde_json::from_value(serde_json::json!({
        "action": action,
        "source": source.to_string_lossy(),
        "output": output.to_string_lossy(),
    }))
    .unwrap()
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
fn grade_end_to_end() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("grade");
    // Warm dark source vs bright cool reference.
    let src = d.join("src.mp4");
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i", "color=c=0x604020:size=320x180:rate=10:duration=2",
        "-f", "lavfi", "-i", "sine=frequency=440:duration=2",
        "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest",
        &src.to_string_lossy(),
    ]);
    let refr = d.join("ref.mp4");
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i", "color=c=0x4060a0:size=320x180:rate=10:duration=2",
        "-c:v", "libx264", "-pix_fmt", "yuv420p",
        &refr.to_string_lossy(),
    ]);

    // Stats measured.
    let r = run_grade(&grade_req("stats", &src, &d.join("stats.json"))).unwrap();
    let st = r.stats_before.unwrap();
    assert!(st.mean[0] > st.mean[2], "warm source R>B: {:?}", st.mean);
    assert!(d.join("stats.json").is_file());

    // Wheels + curve + HSL grade render.
    let mut req = grade_req("grade", &src, &d.join("graded.mp4"));
    req.lift = [0.05, 0.0, 0.1];
    req.gain = [1.1, 1.0, 1.2];
    req.saturation = 1.3;
    req.curves.master = vec![[0.0, 0.0], [0.5, 0.6], [1.0, 1.0]];
    req.hsl.hue_center_deg = 30.0;
    req.hsl.hue_width_deg = 80.0;
    req.hsl.sat_scale = 1.4;
    let r = run_grade(&req).unwrap();
    assert!(r.verified && r.lut_size == 33, "{r:?}");
    let after = run_grade(&grade_req("stats", &d.join("graded.mp4"), &d.join("s2.json")))
        .unwrap()
        .stats_before
        .unwrap();
    assert!(after.mean[2] > st.mean[2], "blue lifted: {} -> {}", st.mean[2], after.mean[2]);

    // ffmpeg curves action.
    let mut req = grade_req("curves", &src, &d.join("curved.mp4"));
    req.curves.master = vec![[0.0, 0.1], [0.5, 0.5], [1.0, 0.9]];
    req.curves.blue = vec![[0.0, 0.0], [1.0, 1.0]];
    let r = run_grade(&req).unwrap();
    assert!(r.verified);

    // Shot match moves mean towards reference.
    let mut req = grade_req("match", &src, &d.join("matched.mp4"));
    req.reference = Some(refr.to_string_lossy().into_owned());
    let r = run_grade(&req).unwrap();
    assert!(r.verified);
    let (b, a) = (r.mean_delta_before.unwrap(), r.mean_delta_after.unwrap());
    assert!(a < b * 0.5, "match delta {b} -> {a}");

    // LUT export validates.
    let mut req = grade_req("lut-export", &src, &d.join("look.cube"));
    req.gain = [1.2, 1.0, 0.9];
    let r = run_grade(&req).unwrap();
    assert!(r.verified && d.join("look.cube").is_file());

    // Refusals.
    let mut req = grade_req("grade", &src, &d.join("x.mp4"));
    req.gain = [9.0, 1.0, 1.0];
    assert!(run_grade(&req).is_err());
    assert!(run_grade(&grade_req("bogus", &src, &d.join("x.mp4"))).is_err());
}

#[test]
fn restore_end_to_end() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("restore");
    // Damaged audio: loud clipped tone + 50Hz hum + clicks.
    let src = d.join("damaged.wav");
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i",
        "aevalsrc=exprs='clip(1.8*sin(2*PI*220*t)+0.25*sin(2*PI*50*t)+0.15*sin(2*PI*150*t)+if(eq(mod(n\\,24000)\\,0)\\,0.95\\,0)\\,-1\\,1)':s=48000:d=4",
        "-c:a", "pcm_s16le",
        &src.to_string_lossy(),
    ]);
    let req = |action: &str, out: &Path| -> RestoreRequest {
        serde_json::from_value(serde_json::json!({
            "action": action,
            "source": src.to_string_lossy(),
            "output": out.to_string_lossy(),
        }))
        .unwrap()
    };

    let r = run_restore(&req("analyze", &d.join("none.wav"))).unwrap();
    let before = r.before.clone().unwrap();
    assert!(before.clipped_pct > 1.0, "clipped {:.2}%", before.clipped_pct);
    assert!(before.hum50_db > before.hum60_db + 6.0,
        "hum50 {:.0} vs hum60 {:.0}", before.hum50_db, before.hum60_db);
    assert!(before.clicks_per_min_est > 5.0, "clicks {}", before.clicks_per_min_est);

    // Hum removal drops 50Hz energy hard.
    let r = run_restore(&req("hum", &d.join("nohum.wav"))).unwrap();
    assert!(r.verified);
    let after = r.after.unwrap();
    assert!(after.hum50_db < before.hum50_db - 12.0,
        "hum50 {:.0} -> {:.0}", before.hum50_db, after.hum50_db);

    // Declip reduces clipped %.
    let r = run_restore(&req("declip", &d.join("declipped.wav"))).unwrap();
    assert!(r.after.unwrap().clipped_pct < before.clipped_pct);

    // Chain + dialogue preset with loudnorm.
    let mut q = req("chain", &d.join("clean.wav"));
    q.steps = vec!["declip".into(), "declick".into(), "hum".into(), "dialogue:clarity".into()];
    let r = run_restore(&q).unwrap();
    assert!(r.verified && r.steps_applied.len() == 4);
    let lufs = r.after.unwrap().lufs.unwrap();
    assert!((lufs + 14.0).abs() < 2.5, "chain LUFS {lufs}");

    // Wind + dialogue podcast preset.
    let r = run_restore(&req("wind", &d.join("wind.wav"))).unwrap();
    assert!(r.verified);
    let mut q = req("dialogue", &d.join("podcast.wav"));
    q.preset = "podcast".into();
    let r = run_restore(&q).unwrap();
    assert!(r.verified);

    // Refusals.
    let mut q = req("hum", &d.join("x.wav"));
    q.hum_hz = 55.0;
    assert!(run_restore(&q).is_err());
    assert!(run_restore(&req("magic", &d.join("x.wav"))).is_err());
}

#[test]
fn video360_end_to_end() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("v360");
    let src = d.join("equirect.mp4");
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i", "testsrc2=size=512x256:rate=15:duration=3",
        "-f", "lavfi", "-i", "sine=frequency=330:duration=3",
        "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest",
        &src.to_string_lossy(),
    ]);
    let req = |action: &str, out: &Path| -> Video360Request {
        serde_json::from_value(serde_json::json!({
            "action": action,
            "source": src.to_string_lossy(),
            "output": out.to_string_lossy(),
            "width": 320, "height": 180,
        }))
        .unwrap()
    };

    let r = run_video360(&req("info", &d.join("none.mp4"))).unwrap();
    assert_eq!((r.source_width, r.source_height), (512, 256));

    // Reframe with keyframed yaw sweep.
    let mut q = req("reframe", &d.join("flat.mp4"));
    q.keyframes = serde_json::from_value(serde_json::json!([
        {"at_ms": 0, "yaw": -60, "pitch": 0, "h_fov": 90},
        {"at_ms": 3000, "yaw": 60, "pitch": 20, "h_fov": 70}
    ]))
    .unwrap();
    let r = run_video360(&q).unwrap();
    assert!(r.verified && r.keyframes_applied == 2 && r.width == 320, "{r:?}");

    // Little planet + tunnel.
    let mut q = req("planet", &d.join("planet.mp4"));
    q.width = 240;
    q.height = 240;
    let r = run_video360(&q).unwrap();
    assert!(r.verified && r.output_projection == "stereographic");
    q.output = d.join("tunnel.mp4").to_string_lossy().into_owned();
    q.tunnel = true;
    assert!(run_video360(&q).unwrap().verified);

    // VR180: equirect -> hequirect -> flat.
    let mut q = req("vr180", &d.join("vr180.mp4"));
    q.width = 256;
    q.height = 256;
    let r = run_video360(&q).unwrap();
    assert!(r.verified && r.output_projection == "hequirect" && r.width == 256);
    let mut q2: Video360Request = serde_json::from_value(serde_json::json!({
        "action": "vr180",
        "source": d.join("vr180.mp4").to_string_lossy(),
        "output": d.join("vr180-flat.mp4").to_string_lossy(),
        "input_projection": "hequirect",
        "width": 320, "height": 180,
    }))
    .unwrap();
    q2.yaw = 30.0;
    let r = run_video360(&q2).unwrap();
    assert!(r.verified && r.output_projection == "flat");

    // Stabilise from caller roll track.
    let mut q = req("stabilise", &d.join("stable.mp4"));
    q.width = 512;
    q.height = 256;
    q.roll_track = serde_json::from_value(serde_json::json!([
        {"at_ms": 0, "roll_deg": 8},
        {"at_ms": 1500, "roll_deg": -6},
        {"at_ms": 3000, "roll_deg": 4}
    ]))
    .unwrap();
    let r = run_video360(&q).unwrap();
    assert!(r.verified && r.keyframes_applied == 3);

    // Refusals: stabilise without roll track, bad action.
    assert!(run_video360(&req("stabilise", &d.join("x.mp4"))).is_err());
    assert!(run_video360(&req("bogus", &d.join("x.mp4"))).is_err());
}
