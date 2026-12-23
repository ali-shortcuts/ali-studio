//! Templates/perf round integration: template instantiate ->
//! user template round-trip, preset apply, encoder fallback
//! labelling, parallel batch with ETA events.
use std::path::PathBuf;
use std::process::Command;

fn ffmpeg_ok() -> bool {
    Command::new("ffmpeg").arg("-version").output()
        .map(|o| o.status.success()).unwrap_or(false)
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
fn templates_presets_encoders_parallel_batch() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let dir = std::env::temp_dir()
        .join(format!("ali-templates-perf-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();

    // Templates: 6 built-ins, instantiate, save user, relist.
    assert_eq!(ali_studio::templates::builtin_templates().len(), 6);
    let ap = ali_studio::templates::instantiate(
        "podcast-clip", Some("Ep 1 clip"), None).unwrap();
    assert_eq!(ap.pipeline.preset, "reels");
    let tdir = dir.join("templates");
    let saved = ali_studio::templates::save_user_template(
        &ap, &tdir, "My Podcast", "weekly").unwrap();
    assert!(saved.is_file());
    assert_eq!(ali_studio::templates::list_templates(Some(&tdir)).len(), 7);
    let back = ali_studio::templates::instantiate(
        &saved.to_string_lossy(), None, None).unwrap();
    assert_eq!(back.pipeline.goal, "shorts");

    // Presets: save, apply into spec, media fields untouched.
    let ppath = dir.join("presets.json");
    let mut store = ali_studio::presets::PresetStore::default();
    store.upsert(ali_studio::presets::UserPreset {
        name: "Warm".into(),
        export_preset: Some("youtube".into()),
        loudness_preset: Some("broadcast".into()),
        effects: vec![serde_json::json!(
            {"kind": "eq", "brightness": 0.03})],
        decorate: None,
        note: String::new(),
    }).unwrap();
    store.save(&ppath).unwrap();
    let store = ali_studio::presets::PresetStore::load(&ppath).unwrap();
    let mut spec = serde_json::json!({"source_path": "in.mp4"});
    store.get("Warm").unwrap().apply_to_spec(&mut spec).unwrap();
    assert_eq!(spec["preset"], "youtube");
    assert_eq!(spec["source_path"], "in.mp4");

    // Encoders: detection never claims listed == usable; auto
    // choice is either probe-verified hardware or labelled fallback.
    if ffmpeg_ok() {
        let infos = ali_studio::hwaccel::detect_encoders();
        assert!(infos.iter().any(|i| i.name == "libx264"));
        let choice = ali_studio::hwaccel::choose_from("auto", &infos);
        if choice.hardware {
            assert!(choice.label.contains("probe-verified"), "{}", choice.label);
        } else {
            assert_eq!(choice.encoder, "libx264");
            assert!(choice.label.contains("fallback"), "{}", choice.label);
        }
    }

    // Parallel batch: 3 real decorate jobs on synthetic media.
    if ffmpeg_ok() {
        let src = dir.join("src.mp4");
        let st = Command::new("ffmpeg").args([
            "-y", "-hide_banner", "-loglevel", "error",
            "-f", "lavfi", "-i", "color=c=teal:s=640x360:r=30:d=2",
            "-f", "lavfi", "-i", "sine=frequency=440:d=2",
            "-shortest", "-c:v", "libx264", "-pix_fmt", "yuv420p",
            "-c:a", "aac", src.to_str().unwrap(),
        ]).status().unwrap();
        assert!(st.success());
        let qpath: PathBuf = dir.join("queue.json");
        let mut q = ali_studio::batch::BatchQueue::default();
        for i in 1..=3 {
            q.add(ali_studio::batch::BatchJob::new(
                &format!("job-{i}"), "decorate",
                serde_json::json!({
                    "source_path": src.to_string_lossy(),
                    "output_path": dir.join(format!("out-{i}.mp4"))
                        .to_string_lossy(),
                    "titles": [{"kind": "lower_third", "duration_ms": 1500,
                                "text": format!("Job {i}")}],
                }))).unwrap();
        }
        q.save(&qpath).unwrap();
        let events = std::sync::Mutex::new(Vec::<String>::new());
        let cb = |line: String| events.lock().unwrap().push(line);
        let s = ali_studio::batch::run_batch_parallel(
            &qpath, false, 2, None, Some(&cb)).unwrap();
        assert_eq!((s.done, s.failed, s.ran), (3, 0, 3), "{s:?}");
        assert_eq!(s.workers, 2);
        let ev = events.lock().unwrap();
        assert!(ev.iter().any(|l| l.contains("eta_s=")), "{ev:?}");
        for i in 1..=3 {
            assert!(dir.join(format!("out-{i}.mp4")).is_file());
        }
        // Resume: nothing re-runs.
        let s2 = ali_studio::batch::run_batch_parallel(
            &qpath, false, 2, None, None).unwrap();
        assert_eq!(s2.ran, 0);
    }
    let _ = std::fs::remove_dir_all(&dir);
}
