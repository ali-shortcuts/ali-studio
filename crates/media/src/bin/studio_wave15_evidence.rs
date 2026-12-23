//! Wave 15 lane H studio evidence (local only, v0.1).
//! Usage: studio_wave15_evidence <evidence_dir>
//!
//! One depth recipe (`promo-vertical-fast`) -> validated build ->
//! real MP4 render (ffmpeg engine) -> ffprobe facts -> ffmpeg audio
//! decode + frame extraction -> native QC under the recipe profile
//! and under strict -> poster -> labelled bad-input QC (silent/black/
//! flash cues must fail). Writes JSON evidence + the MP4; no report
//! file (parent integrates).
//!
//! Engine honesty: ffmpeg/libx264/AAC encode, libass caption burn-in,
//! flite/espeak speech (when present), ffprobe facts and frame/audio
//! extraction are engine-driven. Recipes, script split, cue timing,
//! music-bed synthesis, ducking, frame scoring and every QC verdict
//! are native Rust. The music bed is a synthesized chord pad, not
//! recorded music. Blender is not used (absent here, unproven).

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;

use unified_media::studio_native::{PcmAudio, RgbImage};
use unified_media::studio_poster::{generate_posters, probe_facts, verify_output};
use unified_media::studio_qc::{qc_check_ids, run_qc, QcInputs, QcStatus};
use unified_media::studio_recipes::{all_recipes, recipe_by_id, search_recipes, QcProfile};
use unified_media::studio_render::render_project_with_options;
use unified_media::studio_subtitle::{cues_from_project, SubtitleCue};
use unified_media::studio_tts::detect_tts_provider;

fn write_json(path: &Path, value: &Value) {
    std::fs::write(path, serde_json::to_string_pretty(value).unwrap()).unwrap();
}

fn ffmpeg(args: &[&str], what: &str) {
    let out = Command::new("ffmpeg").args(args).output()
        .unwrap_or_else(|e| panic!("{what}: cannot run ffmpeg: {e}"));
    assert!(out.status.success(), "{what}: {}",
        String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or(""));
}

fn main() {
    let dir = PathBuf::from(std::env::args().nth(1)
        .expect("usage: studio_wave15_evidence <evidence_dir>"));
    std::fs::create_dir_all(&dir).unwrap();
    let dir = std::fs::canonicalize(&dir).unwrap();

    // 1) Recipe catalogue: every recipe validates; search is exact.
    let recipes = all_recipes();
    for r in &recipes {
        r.validate().unwrap_or_else(|e| panic!("recipe {} invalid: {e:?}", r.id));
    }
    let hits = search_recipes("vertical workout karaoke");
    assert_eq!(hits[0].id, "workout-karaoke");
    write_json(&dir.join("recipes.json"), &json!({
        "version": 1,
        "recipe_count": recipes.len(),
        "qc_check_count": qc_check_ids().len(),
        "recipes": recipes.iter().map(|r| json!({
            "id": r.id, "summary_en": r.summary_en(),
            "template_id": r.template_id, "preset_id": r.preset_id,
            "caption_style_id": r.caption_style_id,
            "music_bed_id": r.music_bed_id,
            "poster_variant_id": r.poster_variant_id,
            "qc_profile_id": r.qc_profile_id,
            "steps": r.steps.iter().map(|s| json!({
                "id": s.id, "engine": s.engine.label(),
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "blender": "not used; absent in this environment, unproven",
    }));

    // 2) Build + render the fast vertical promo recipe for real.
    let recipe = recipe_by_id("promo-vertical-fast").unwrap();
    let script = "One strong idea, shown clearly.\n\nWatch it work in seconds, then try it yourself today.";
    let (project, preset, options) = recipe
        .build("Wave15 promo", "en", script)
        .expect("recipe build");
    let output = dir.join("wave15-promo.mp4");
    let provider = detect_tts_provider();
    println!("recipe: {}", recipe.summary_en());
    println!("voiceover provider: {}", provider.label());
    let report = render_project_with_options(
        &project, &preset, &output, &dir.join("work"), &provider, &options,
        &mut |_| true,
    ).expect("real render");
    write_json(&dir.join("render-report.json"), &serde_json::to_value(&report).unwrap());
    assert!(report.captions_burned && report.soft_subtitle_track);
    assert!(report.output_bytes > 10_000);

    // 3) Probe + verify (ffprobe engine facts, native verdict).
    let probe_out = Command::new("ffprobe")
        .args(["-v", "error", "-show_streams", "-show_format", "-of", "json"])
        .arg(&output).output().unwrap();
    assert!(probe_out.status.success());
    std::fs::write(dir.join("ffprobe.json"), &probe_out.stdout).unwrap();
    let facts = probe_facts(&output).expect("probe facts");
    let verification = verify_output(&output, true, 3.0);
    assert!(verification.ok, "verify: {:?}", verification.problems);
    assert_eq!((facts.width, facts.height), (preset.width, preset.height));

    // 4) Decode audio + extract a frame with ffmpeg (engine), then
    //    analyse natively in QC.
    let wav = dir.join("decoded-audio.wav");
    ffmpeg(&["-y", "-v", "error", "-i", output.to_str().unwrap(),
             "-vn", "-ac", "2", "-ar", "48000", wav.to_str().unwrap()],
        "decode audio");
    let audio = PcmAudio::read_wav(&wav).expect("read decoded wav");
    let frame_ppm = dir.join("frame.ppm");
    let at = format!("{:.2}", report.actual_duration_secs * 0.6);
    ffmpeg(&["-y", "-v", "error", "-ss", &at, "-i", output.to_str().unwrap(),
             "-frames:v", "1", "-vf", "scale=270:480", frame_ppm.to_str().unwrap()],
        "extract frame");
    let frame = RgbImage::read_ppm(&frame_ppm).expect("read frame ppm");
    let cues = cues_from_project(&project);

    let inputs = QcInputs {
        preset: Some(&preset),
        probe: Some(&facts),
        report: Some(&report),
        project: Some(&project),
        cues: Some(&cues),
        audio: Some(&audio),
        frame: Some(&frame),
    };
    let recipe_qc = run_qc(&recipe.qc_profile().unwrap(), &inputs);
    let strict_qc = run_qc(&QcProfile::strict(), &inputs);
    write_json(&dir.join("qc.json"), &json!({
        "version": 1,
        "recipe_id": recipe.id,
        "recipe_qc": recipe_qc,
        "strict_qc": strict_qc,
        "probe_facts": facts,
        "verification": verification,
        "audio": {
            "duration_secs": audio.duration_secs(),
            "peak": audio.peak(),
            "rms_dbfs": audio.rms_dbfs(),
            "source": "ffmpeg decode, native PCM analysis",
        },
        "frame": {
            "at_secs": at,
            "score": frame.thumbnail_score(),
            "caption_band_bright_ratio": frame.bright_pixel_ratio_in_bottom_band(0.18),
            "source": "ffmpeg frame extraction, native frame analysis",
        },
        "engines": "ffmpeg encode/libass captions/flite-or-espeak speech/ffprobe/decode/frame extraction are engines; recipes, cue timing, music synthesis, ducking, frame scoring and QC verdicts are native Rust; Blender not used (absent, unproven)",
    }));
    println!("{}", recipe_qc.summary_en);
    println!("{}", strict_qc.summary_en);
    for check in &recipe_qc.checks {
        if check.status != QcStatus::Pass {
            println!("qc {} {}: {}", check.status.label(), check.id, check.measured_en);
        }
    }
    assert_eq!(recipe_qc.unproven, 0, "every QC check must be measured");
    assert_eq!(recipe_qc.fail, 0, "recipe QC must pass on its own render");

    // 5) Poster from the real render (ffmpeg extraction, native score).
    let posters = generate_posters(
        &output, &dir.join("posters"), "wave15-promo",
        "One strong idea", &[&recipe.poster_variant_id], 5,
    ).expect("poster generation");
    assert_eq!(posters.posters.len(), 1);
    write_json(&dir.join("posters.json"), &json!({ "version": 1, "poster": posters }));

    // 6) Labelled bad input: QC must catch silence/black/flash cues.
    let bad_cues = vec![
        SubtitleCue { index: 1, start_secs: 0.0, end_secs: 0.2,
            text: "this caption flashes far too quickly to read at all".into() },
        SubtitleCue { index: 2, start_secs: 0.1, end_secs: 0.4, text: "overlap".into() },
    ];
    let silent = PcmAudio::silence(48000, 2, 4.0);
    let black = RgbImage::solid(270, 480, (0, 0, 0));
    let bad_qc = run_qc(&QcProfile::strict(), &QcInputs {
        cues: Some(&bad_cues),
        audio: Some(&silent),
        frame: Some(&black),
        ..QcInputs::default()
    });
    write_json(&dir.join("qc-labelled-bad.json"), &json!({
        "version": 1,
        "label": "synthetic bad input: silent audio, black frame, flash/overlapping cues; container/render/project inputs intentionally absent (unproven, never pass)",
        "qc": bad_qc,
    }));
    println!("labelled-bad {}", bad_qc.summary_en);
    assert!(!bad_qc.ok && bad_qc.fail >= 5);
    assert!(bad_qc.unproven > 0, "absent inputs stay unproven");

    let _ = std::fs::remove_dir_all(dir.join("work"));
    // Decoded audio / extracted frame are QC intermediates, not evidence.
    let _ = std::fs::remove_file(dir.join("decoded-audio.wav"));
    let _ = std::fs::remove_file(dir.join("frame.ppm"));
    println!(
        "render {} bytes {:.2}s {} scenes speech={} burned={} soft={} ffmpeg_commands={}",
        report.output_bytes, report.actual_duration_secs, report.scenes_rendered,
        report.voiceover_is_speech, report.captions_burned,
        report.soft_subtitle_track, report.ffmpeg_commands_run
    );
    println!("WAVE15 STUDIO EVIDENCE PASS");
}
