//! Polish round: keyframed effects, chromakey background plate,
//! animated zoompan, audio effects, new export presets, and
//! .aliproject round-trip. Synthetic media only, no weights.

use ali_studio::project_file::AliProject;
use ali_studio::rust_form::catalog::run_shape;
use ali_studio::rust_form::real_render::{effect_chains, effect_chains_dims, EffectKeyframe, RealEffect};
use ali_studio::tools::export::{run_export, ExportRequest};
use std::path::PathBuf;
use std::process::Command;

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "ali-studio-polish-{tag}-{}-{}",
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

fn baocut_spec(src: &str, out: &PathBuf, effects: serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "scope": "cut the talking head, add subtitles, export MP4",
        "source_duration_ms": 10000,
        "words": [
            {"text": "hello", "range": {"start_ms": 0, "end_ms": 1000}, "is_filler": false, "is_restart": false},
            {"text": "world", "range": {"start_ms": 4000, "end_ms": 5000}, "is_filler": false, "is_restart": false}
        ],
        "subtitles": [{"range": {"start_ms": 0, "end_ms": 5000}, "text": "hello world", "track": "Original"}],
        "cut_ops": ["RemoveFillers"],
        "style_bundles": [{"contract": "Baocut1", "seekable": true, "assets_vendored": true}],
        "template": "Explainer",
        "review_approved": true,
        "export_kinds": ["Mp4"],
        "receipt": {"frames_checked": [0, 30], "checks": [["duration", true]], "needs_human": []},
        "execute_real": true,
        "real_clips": [{"source": src, "start_ms": 0, "end_ms": 4000}],
        "real_effects": effects,
        "output_path": out.to_string_lossy(),
    })
}

fn green_src(d: &PathBuf) -> String {
    let src = d.join("src.mp4");
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i", "color=c=0x00FF00:size=640x360:rate=30:duration=4,drawbox=x=270:y=130:w=100:h=100:color=red:t=fill",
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
fn polish_effect_validation() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let bad = |e: RealEffect| effect_chains_dims(&[e], 4000, Some((640, 360))).unwrap_err().mcp_kind();
    let mut e = RealEffect::new("brightness_keyframes");
    e.keyframes = vec![EffectKeyframe { at_ms: 0, value: 0.0 }];
    assert_eq!(bad(e.clone()), "input"); // needs >= 2
    e.keyframes = vec![
        EffectKeyframe { at_ms: 1000, value: 0.0 },
        EffectKeyframe { at_ms: 500, value: 0.2 },
    ];
    assert_eq!(bad(e.clone()), "input"); // not increasing
    e.keyframes = vec![
        EffectKeyframe { at_ms: 0, value: 0.0 },
        EffectKeyframe { at_ms: 9000, value: 0.2 },
    ];
    assert_eq!(bad(e), "input"); // beyond planned
    // zoompan without dims refuses in validation-only call
    let mut z = RealEffect::new("zoompan");
    z.from_zoom = Some(1.0);
    z.to_zoom = Some(1.5);
    assert_eq!(effect_chains(&[z.clone()], 4000).unwrap_err().mcp_kind(), "input");
    assert!(effect_chains_dims(&[z], 4000, Some((640, 360))).is_ok());
    // chromakey missing plate
    let mut c = RealEffect::new("chromakey");
    c.color = Some("00FF00".into());
    c.background_path = Some("/nonexistent/plate.png".into());
    assert_eq!(bad(c), "input");
    // audio ranges
    let mut a = RealEffect::new("eq_bands");
    a.bass_db = Some(99.0);
    assert_eq!(bad(a), "input");
    let mut a = RealEffect::new("denoise");
    assert_eq!(bad(a.clone()), "input"); // noise_reduction required
    a.noise_reduction = Some(20.0);
    let chains = effect_chains(&[a], 4000).unwrap();
    assert_eq!(chains.audio_pre.len(), 1);
    assert!(chains.audio_pre[0].contains("afftdn"));
}

#[test]
fn keyframed_and_audio_effects_render() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("kf");
    let src = green_src(&d);
    let out = d.join("kf.mp4");
    let r = run_shape("baocut", baocut_spec(&src, &out, serde_json::json!([
        {"kind": "brightness_keyframes", "keyframes": [
            {"at_ms": 0, "value": -0.2}, {"at_ms": 2000, "value": 0.2},
            {"at_ms": 4000, "value": -0.2}]},
        {"kind": "zoompan", "from_zoom": 1.0, "to_zoom": 1.5, "duration_ms": 4000},
        {"kind": "eq_bands", "bass_db": 6.0, "mid_db": -3.0, "treble_db": 4.0},
        {"kind": "compressor", "threshold_db": -18.0, "ratio": 4.0},
        {"kind": "reverb", "delay_ms": 60, "decay": 0.35},
        {"kind": "denoise", "noise_reduction": 12.0, "noise_floor": -35.0}
    ]))).unwrap();
    let o = &r["real_output"];
    assert_eq!(o["verified"], true, "{o}");
    assert_eq!((o["width"].as_u64().unwrap(), o["height"].as_u64().unwrap()), (640, 360));
    let applied = o["effects_applied"].as_array().unwrap();
    assert_eq!(applied.len(), 7, "{applied:?}"); // 6 effects + encoder label
    assert!(applied.iter().any(|a| a.as_str().unwrap().contains("reverb-approx")));
}

#[test]
fn chromakey_background_plate_and_opacity_render() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("plate");
    let src = green_src(&d);
    let plate = d.join("plate.png");
    ffmpeg(&[
        "-y", "-v", "error", "-f", "lavfi",
        "-i", "color=c=blue:size=320x180:duration=0.1",
        "-frames:v", "1", plate.to_str().unwrap(),
    ]);
    let out = d.join("comp.mp4");
    let r = run_shape("baocut", baocut_spec(&src, &out, serde_json::json!([
        {"kind": "chromakey", "color": "00FF00", "similarity": 0.3, "blend": 0.1,
         "background_path": plate.to_string_lossy()},
        {"kind": "opacity_keyframes", "keyframes": [
            {"at_ms": 0, "value": 0.25}, {"at_ms": 2000, "value": 1.0},
            {"at_ms": 4000, "value": 0.5}]},
        {"kind": "zoom_keyframes", "keyframes": [
            {"at_ms": 0, "value": 1.0}, {"at_ms": 2000, "value": 1.4},
            {"at_ms": 4000, "value": 1.0}]}
    ]))).unwrap();
    let o = &r["real_output"];
    assert_eq!(o["verified"], true, "{o}");
    assert!(o["effects_applied"].as_array().unwrap().iter()
        .any(|a| a.as_str().unwrap().contains("background-plate")));
}

#[test]
fn export_presets_render() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("export");
    let src = green_src(&d);
    for (preset, file, w, h) in [
        ("youtube", "yt.mp4", 1920, 1080),
        ("square", "sq.mp4", 1080, 1080),
        ("portrait", "pt.mp4", 1080, 1350),
        ("gif", "anim.gif", 640, 360),
        ("mp3", "audio.mp3", 0, 0),
        ("wav", "audio.wav", 0, 0),
    ] {
        let r = run_export(&ExportRequest {
            input: PathBuf::from(&src),
            output: d.join(file),
            preset: preset.into(),
            fit: "crop".into(),
            allow_long: false,
            overwrite: true,
            timeout_secs: 300,
            ffmpeg_skill_dir: PathBuf::from("/nonexistent"),
        }).unwrap_or_else(|e| panic!("{preset}: {e}"));
        assert!(r.verified, "{preset}");
        assert_eq!((r.width, r.height), (w, h), "{preset}");
    }
    // Mislabelled extension refused.
    let e = run_export(&ExportRequest {
        input: PathBuf::from(&src),
        output: d.join("wrong.mp4"),
        preset: "gif".into(),
        fit: "crop".into(),
        allow_long: false,
        overwrite: true,
        timeout_secs: 60,
        ffmpeg_skill_dir: PathBuf::from("/nonexistent"),
    }).unwrap_err();
    assert_eq!(e.mcp_kind(), "input");
}

#[test]
fn aliproject_round_trip_file() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("proj");
    let (project, _, _) = {
        // Minimal core project via JSON (same shape GUI demo uses).
        let p: ali_studio::Project = serde_json::from_value(serde_json::json!({
            "name": "Polish Demo",
            "timeline": {"fps": 30, "tracks": [{
                "kind": "Video", "name": "V1",
                "items": [{"Clip": {
                    "name": "opening", "source": "media/opening.mp4",
                    "source_range": {
                        "start": {"value": 0, "rate": 30},
                        "duration": {"value": 150, "rate": 30}},
                    "available_range": null, "speed": 1.0, "enabled": true,
                    "effects": [], "metadata": {}}}]
            }], "markers": []}
        })).unwrap();
        (p, (), ())
    };
    let mut ap = AliProject::new(project);
    ap.pipeline.preset = "youtube".into();
    ap.shape_specs.insert("baocut".into(), serde_json::json!({"execute_real": true}));
    let path = d.join("demo.aliproject");
    ap.save(&path).unwrap();
    let back = AliProject::load(&path).unwrap();
    assert_eq!(back.name, "Polish Demo");
    assert_eq!(back.pipeline.preset, "youtube");
    assert_eq!(back.project.timeline.clip_count(), 1);
}
