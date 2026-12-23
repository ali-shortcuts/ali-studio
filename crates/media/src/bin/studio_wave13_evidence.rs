//! Wave 13 studio evidence runner (local only, v0.1).
//! Usage: studio_wave13_evidence <evidence_dir> <live_proof_dir>
//! Renders one small real vertical MP4 (540x960 draft preset, new
//! fitness-workout template, karaoke-pop burned captions + soft
//! track, native bright-pad music bed ducked under flite speech),
//! then posters from scored candidate frames, preflight, cue
//! quality and output verification.
//! Honesty: ffmpeg/libass/flite are engines; templates, caption
//! timing/karaoke generation, music-bed synthesis, ducking mix,
//! frame scoring and preflight are native Rust. The music bed is a
//! synthesized chord pad, not recorded music. Blender is not used.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use unified_media::studio_gallery::{gallery_json, render_template_preview_native};
use unified_media::studio_native::RgbImage;
use unified_media::studio_poster::{generate_posters, generate_template_poster, verify_output};
use unified_media::studio_render::{
    apply_template_by_id, preflight_render, preset_by_id, render_project_with_options,
    RenderOptions,
};
use unified_media::studio_subtitle::{all_caption_styles, cue_quality, cues_from_project};
use unified_media::studio_tts::{detect_tts_provider, tts_status};

fn write_json(path: &Path, value: &Value) {
    std::fs::write(path, serde_json::to_string_pretty(value).unwrap()).unwrap();
}

fn main() {
    let dir = PathBuf::from(std::env::args().nth(1)
        .expect("usage: studio_wave13_evidence <evidence_dir> <live_proof_dir>"));
    let live = PathBuf::from(std::env::args().nth(2)
        .expect("usage: studio_wave13_evidence <evidence_dir> <live_proof_dir>"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::create_dir_all(&live).unwrap();
    let dir = std::fs::canonicalize(&dir).unwrap();
    let live = std::fs::canonicalize(&live).unwrap();
    let provider = detect_tts_provider();
    println!("voiceover provider: {}", provider.label());

    // Gallery: 22 templates + native previews for the 6 new ones.
    write_json(&dir.join("gallery.json"), &gallery_json("", None));
    let previews = dir.join("previews");
    std::fs::create_dir_all(&previews).unwrap();
    for id in ["real-estate", "fitness-workout", "kids-lesson",
               "weather-update", "review-testimonial", "event-countdown"] {
        render_template_preview_native(id, &previews.join(format!("{id}.png")), 270).unwrap();
    }
    write_json(&dir.join("caption-styles.json"), &json!({
        "version": 1, "count": all_caption_styles().len(), "styles": all_caption_styles(),
    }));
    write_json(&dir.join("tts-status.json"), &serde_json::to_value(tts_status()).unwrap());
    write_json(&dir.join("music-beds.json"),
        &unified_media::studio_api::music_beds_response());
    write_json(&dir.join("poster-variants.json"),
        &unified_media::studio_api::poster_variants_response());

    // One small real video: new template, karaoke captions, ducked bed.
    let mut project = apply_template_by_id(
        "fitness-workout", "studio-wave13-demo", "en",
        "Warm up gently, breathe in, and shake out your arms.\n\n\
         Now ten slow squats. Keep your back straight and smile.",
    ).unwrap();
    for scene in &mut project.scenes {
        scene.duration_secs = scene.duration_secs.min(2.5);
    }
    let options = RenderOptions {
        caption_style_id: "karaoke-pop".into(),
        music_bed_id: Some("bright-pad".into()),
        music_gain_db: -13.0,
        duck_db: 9.0,
        ..RenderOptions::default()
    };
    let preset = preset_by_id("shorts-540").unwrap();
    let output = dir.join("studio-wave13-demo.mp4");

    // Preflight before spending a render (batch reliability).
    let preflight = preflight_render(&project, "shorts-540", &options, &output);
    write_json(&dir.join("preflight.json"),
        &json!({ "version": 1, "preflight": preflight }));
    assert!(preflight.ok, "preflight must pass: {:?}", preflight.errors);

    let work = dir.join("work");
    let mut stages: Vec<Value> = Vec::new();
    let report = render_project_with_options(
        &project, &preset, &output, &work, &provider, &options,
        &mut |p| {
            stages.push(json!({ "stage": p.stage, "percent": p.percent,
                "message": p.message }));
            true
        },
    ).expect("wave13 demo render must succeed");
    write_json(&dir.join("render-report.json"), &serde_json::to_value(&report).unwrap());
    write_json(&dir.join("progress-stages.json"),
        &json!({ "version": 1, "stages": stages }));
    assert!(report.captions_burned && report.soft_subtitle_track);
    assert!(!report.music_label.is_empty(), "music bed must be mixed");
    let duck = report.music_duck.expect("duck report present");
    assert!(duck.mean_duck_applied_db > 1.0, "ducking must measurably apply: {duck:?}");

    // Cue quality of the shipped timing.
    let cues = cues_from_project(&project);
    write_json(&dir.join("cue-quality.json"), &json!({
        "version": 1, "planned_project_cues": cues,
        "planned_quality": cue_quality(&cues),
        "rendered_quality": report.cue_quality,
    }));

    // ffprobe + verification + frame check.
    let probe = Command::new("ffprobe").args([
        "-v", "error", "-show_streams", "-show_format", "-of", "json",
    ]).arg(&output).output().unwrap();
    std::fs::write(dir.join("ffprobe.json"), &probe.stdout).unwrap();
    let verification = verify_output(&output, true, 3.0);
    write_json(&dir.join("verification.json"),
        &json!({ "version": 1, "verification": verification }));
    assert!(verification.ok, "output must verify: {:?}", verification.problems);
    let frame_ppm = dir.join("frame-middle.ppm");
    let at = format!("{:.2}", report.actual_duration_secs * 0.70);
    let st = Command::new("ffmpeg").args(["-y", "-v", "error", "-ss", &at, "-i"])
        .arg(&output).args(["-frames:v", "1"]).arg(&frame_ppm).status().unwrap();
    assert!(st.success());
    let frame = RgbImage::read_ppm(&frame_ppm).unwrap();
    let bright = frame.bright_pixel_ratio_in_bottom_band(0.45);
    write_json(&dir.join("frame-checks.json"), &json!({
        "version": 1, "frame_at_secs": at.parse::<f64>().unwrap(),
        "width": frame.width, "height": frame.height,
        "bright_pixel_ratio_bottom_band": bright,
        "thumbnail_score": frame.thumbnail_score(),
        "note": "karaoke-pop captions: spoken words white, upcoming words grey, lower frame",
    }));
    frame.write_png(&dir.join("frame-middle.png")).unwrap();
    let _ = std::fs::remove_file(&frame_ppm);

    // Posters: scored candidates + 3 variants + one template poster.
    let posters = generate_posters(
        &output, &dir.join("posters"), "studio-wave13-demo",
        "Ten slow squats", &[], 7,
    ).expect("poster generation");
    assert_eq!(posters.posters.len(), 3);
    let template_poster = generate_template_poster(
        "fitness-workout", "Workout time", "vertical-720",
        &dir.join("posters/template-fitness-workout.png"),
    ).expect("template poster");
    write_json(&dir.join("posters.json"), &json!({
        "version": 1, "from_video": posters, "from_template": template_poster,
    }));

    // Live-proof copy: the video, its sidecars and the vertical poster.
    for name in ["studio-wave13-demo.mp4", "studio-wave13-demo.srt",
                 "studio-wave13-demo.ass"] {
        std::fs::copy(dir.join(name), live.join(name)).unwrap();
    }
    std::fs::copy(dir.join("posters/studio-wave13-demo-vertical-720.png"),
        live.join("studio-wave13-demo-poster.png")).unwrap();
    let _ = std::fs::remove_dir_all(&work);

    let facts = verification.facts.clone().unwrap();
    let results = format!(
"# Wave 13 studio proof results\n\n\
- Voiceover provider: `{}` (speech={}).\n\
- Gallery: 22 templates (6 new in wave 13), native previews for the new six in `previews/`; presets 10.\n\
- Caption styles: {} built in (`caption-styles.json`); this render used `karaoke-pop` (word-by-word ASS karaoke timing, native generation, libass rasterisation).\n\
- Render `studio-wave13-demo.mp4`: shorts-540 draft preset (540x960), {} scenes, \
{:.2}s actual, {} bytes, captions burned={}, soft track={}, speech scenes {}/{}, \
ffmpeg commands {}. See `render-report.json`, `ffprobe.json`.\n\
- Music: {} -- ducked under voice natively: mean duck applied {:.1} dB, \
voice active {:.0}% of windows, mixed peak {:.2}, mixed RMS {:.1} dBFS.\n\
- Cue quality (rendered timing): grade {}, max {:.1} chars/sec, {} flash cues (`cue-quality.json`).\n\
- Preflight passed before render (`preflight.json`); output verification ok={} \
(video {} {}x{}, audio {}, subtitles {}, {:.2}s) in `verification.json`.\n\
- Frame check: bright-pixel ratio in bottom band {:.4} at {:.2}s (`frame-checks.json`, `frame-middle.png`).\n\
- Posters: 7 candidate frames scored natively, best at {:.2}s; 3 variants + 1 template poster in `posters/` (`posters.json`).\n\
- Engines (honest): ffmpeg/libx264/AAC encode + libass caption burn-in + flite speech + \
poster frame extraction are engine-driven; templates, weighted caption timing/karaoke, \
music-bed synthesis, ducking mix, frame scoring, preflight and verification logic are native Rust. \
The music bed is a synthesized chord pad, not recorded music. Blender is not installed and not used.\n",
        report.voiceover_label, report.voiceover_is_speech,
        all_caption_styles().len(),
        report.scenes_rendered, report.actual_duration_secs, report.output_bytes,
        report.captions_burned, report.soft_subtitle_track,
        report.speech_scenes, report.scenes_rendered, report.ffmpeg_commands_run,
        report.music_label, duck.mean_duck_applied_db,
        duck.voice_active_fraction * 100.0, duck.mixed_peak, duck.mixed_rms_dbfs,
        report.cue_quality.as_ref().map(|q| q.grade.clone()).unwrap_or_default(),
        report.cue_quality.as_ref().map(|q| q.max_cps).unwrap_or(0.0),
        report.cue_quality.as_ref().map(|q| q.flash_cues).unwrap_or(0),
        verification.ok, facts.video_codec, facts.width, facts.height,
        facts.audio_codec, facts.subtitle_codec, facts.duration_secs,
        bright, report.actual_duration_secs * 0.70,
        posters.chosen_at_secs,
    );
    std::fs::write(dir.join("RESULTS.md"), &results).unwrap();
    println!("{results}");
    println!("WAVE13 STUDIO EVIDENCE PASS");
}
