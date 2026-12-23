//! Wave 14 studio live evidence (local only, v0.1).
//! Usage: studio_wave14_evidence <evidence_dir>
//! One natural request -> studio API plan -> enqueue -> queue
//! save/load -> shared queue runner -> real MP4 -> ffprobe +
//! verification + poster. Small draft render only.
//! Honesty: the planner is deterministic native rules (not a
//! language model); ffmpeg/libass/flite are engines for encode,
//! caption rasterisation and speech; templates, caption/karaoke
//! timing, music-bed synthesis, ducking mix, queue and preflight
//! are native Rust. The music bed is a synthesized chord pad.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use unified_media::studio_api::enqueue_plan_request;
use unified_media::studio_poster::{generate_posters, verify_output};
use unified_media::studio_project::StudioProject;
use unified_media::studio_queue::{run_shared_queue, StudioQueue};
use unified_media::studio_tts::detect_tts_provider;

fn write_json(path: &Path, value: &Value) {
    std::fs::write(path, serde_json::to_string_pretty(value).unwrap()).unwrap();
}

fn main() {
    let dir = PathBuf::from(std::env::args().nth(1)
        .expect("usage: studio_wave14_evidence <evidence_dir>"));
    std::fs::create_dir_all(&dir).unwrap();
    let dir = std::fs::canonicalize(&dir).unwrap();
    let output = dir.join("wave14-workout.mp4");
    let request = "Make a quick draft vertical workout video with karaoke captions \
                   and bright music. Script: Warm up gently and breathe in.\n\n\
                   Now ten slow squats, back straight.";

    // 1) Natural request -> plan + enqueue through the studio API.
    let mut queue = StudioQueue::new();
    let planned = enqueue_plan_request(&mut queue, &json!({
        "request": request,
        "output_path": output.to_string_lossy(),
        "max_attempts": 2,
    })).expect("plan+enqueue from natural request");
    write_json(&dir.join("plan.json"), &planned);
    let plan = &planned["plan"];
    assert_eq!(plan["template_id"], "fitness-workout");
    assert_eq!(plan["preset_id"], "shorts-540");
    assert_eq!(plan["caption_style_id"], "karaoke-pop");
    assert_eq!(plan["music_bed_id"], "bright-pad");
    assert_eq!(planned["job"]["music_bed_id"], "bright-pad",
               "music bed must survive into the queued job");
    assert_eq!(planned["preflight"]["ok"], true, "{}", planned["preflight"]);
    let scenes = plan["project"]["scenes"].as_array().unwrap().len();
    assert!(scenes >= 4, "intro + 2 script scenes + outro, got {scenes}");

    // 2) Queue persists and reloads (restart path) before running.
    let queue_file = dir.join("queue.json");
    queue.save(&queue_file).unwrap();
    let queue = StudioQueue::load(&queue_file).unwrap();
    write_json(&dir.join("queue-before.json"), &queue.snapshot_json());
    assert_eq!(queue.snapshot_json()["counts"]["queued"], 1);

    // 3) Run the real queue: resolver rebuilds the project purely
    //    from the plan JSON the API returned.
    let project: StudioProject =
        serde_json::from_value(plan["project"].clone()).unwrap();
    let provider = detect_tts_provider();
    println!("voiceover provider: {}", provider.label());
    let shared = queue.shared();
    let outcomes = run_shared_queue(&shared, &provider, &dir.join("work"), |_job| {
        Some(project.clone())
    });
    assert_eq!(outcomes.len(), 1);
    let report = outcomes.into_iter().next().unwrap()
        .expect("queued render must succeed");
    write_json(&dir.join("render-report.json"), &serde_json::to_value(&report).unwrap());
    let after = shared.lock().unwrap().snapshot_json();
    write_json(&dir.join("queue-after.json"), &after);
    assert_eq!(after["counts"]["done"], 1);
    assert!(report.captions_burned && report.soft_subtitle_track);
    assert!(!report.music_label.is_empty(), "queued render must keep its music bed");
    let duck = report.music_duck.clone().expect("duck report present");
    assert!(duck.mean_duck_applied_db > 1.0, "ducking must apply: {duck:?}");
    assert!(report.voiceover_is_speech, "real TTS speech expected here");

    // 4) ffprobe + native verification of the real MP4.
    let probe = Command::new("ffprobe").args([
        "-v", "error", "-show_streams", "-show_format", "-of", "json",
    ]).arg(&output).output().unwrap();
    assert!(probe.status.success());
    std::fs::write(dir.join("ffprobe.json"), &probe.stdout).unwrap();
    let verification = verify_output(&output, true, 3.0);
    write_json(&dir.join("verification.json"),
               &json!({ "version": 1, "verification": verification }));
    assert!(verification.ok, "output must verify: {:?}", verification.problems);
    let facts = verification.facts.clone().unwrap();
    assert_eq!((facts.width, facts.height), (540, 960));

    // 5) Small frame grab (caption band check) + one poster variant.
    let frame = dir.join("frame-small.jpg");
    let at = format!("{:.2}", report.actual_duration_secs * 0.65);
    let st = Command::new("ffmpeg").args(["-y", "-v", "error", "-ss", &at, "-i"])
        .arg(&output)
        .args(["-frames:v", "1", "-vf", "scale=270:480", "-q:v", "5"])
        .arg(&frame).status().unwrap();
    assert!(st.success());
    let posters = generate_posters(
        &output, &dir.join("posters"), "wave14-workout",
        "Ten slow squats", &["vertical-720"], 5,
    ).expect("poster generation");
    assert_eq!(posters.posters.len(), 1);
    write_json(&dir.join("posters.json"), &json!({ "version": 1, "poster": posters }));
    let _ = std::fs::remove_dir_all(dir.join("work"));

    let results = format!(
"# Wave 14 studio live proof\n\n\
- Natural request: \"{request}\"\n\
- Planner (deterministic native rules, not a language model): template `{}`, \
preset `{}`, captions `{}`, music `{}`, confidence `{}`, script source `{}`; \
every decision with its reason in `plan.json`.\n\
- API enqueue kept the music bed in the job (`queue-before.json`); queue saved, \
reloaded, then run by the shared queue runner; resolver rebuilt the project from \
plan JSON only. Job done in `queue-after.json`.\n\
- Render `wave14-workout.mp4`: {} bytes, {:.2}s actual, {} scenes, speech scenes {}/{}, \
captions burned={}, soft track={}, ffmpeg commands {} (`render-report.json`).\n\
- Voice: {} (speech={}). Music: {} -- mean duck applied {:.1} dB, voice active {:.0}% \
of windows, mixed peak {:.2}, RMS {:.1} dBFS.\n\
- ffprobe/verification ok={}: video {} {}x{}, audio {}, subtitles {}, {:.2}s, {} bytes \
(`ffprobe.json`, `verification.json`). Frame at {}s in `frame-small.jpg`; \
poster (best of 5 scored frames at {:.2}s) in `posters/`.\n\
- Engines (honest): ffmpeg/libx264/AAC encode + libass caption burn-in + flite speech + \
poster frame extraction are engine-driven; request planning, templates, karaoke timing, \
music-bed synthesis, ducking mix, queue, preflight and verification are native Rust. \
The music bed is a synthesized chord pad, not recorded music. Blender not used.\n",
        plan["template_id"].as_str().unwrap(),
        plan["preset_id"].as_str().unwrap(),
        plan["caption_style_id"].as_str().unwrap(),
        plan["music_bed_id"].as_str().unwrap(),
        plan["confidence"].as_str().unwrap(),
        plan["script_source"].as_str().unwrap(),
        report.output_bytes, report.actual_duration_secs, report.scenes_rendered,
        report.speech_scenes, report.scenes_rendered,
        report.captions_burned, report.soft_subtitle_track,
        report.ffmpeg_commands_run,
        report.voiceover_label, report.voiceover_is_speech,
        report.music_label, duck.mean_duck_applied_db,
        duck.voice_active_fraction * 100.0, duck.mixed_peak, duck.mixed_rms_dbfs,
        verification.ok, facts.video_codec, facts.width, facts.height,
        facts.audio_codec, facts.subtitle_codec, facts.duration_secs, facts.size_bytes,
        at, posters.chosen_at_secs,
    );
    std::fs::write(dir.join("RESULTS.md"), &results).unwrap();
    println!("{results}");
    println!("WAVE14 STUDIO EVIDENCE PASS");
}
