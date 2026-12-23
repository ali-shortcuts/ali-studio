//! Wave 15 lane N live evidence (local only, v0.1).
//! Usage: wave15_media_evidence <evidence_dir>
//! Runs: native recipe set (podcast cleanup, voiceover fit, music-bed
//! duck, thumbnail pack, subtitle retime) + one render recipe to a
//! real MP4 + native container probe + merged QC. Also cross-checks
//! the native MP4 probe against ffprobe (engine) for duration/dims.
//! Honesty: WAV/image/SRT/probe/QC work is native Rust; MP4 encode,
//! caption rasterisation and speech are labelled engines.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use unified_media::native_ops::{engine_op_count, native_op_count, probe_file};
use unified_media::qc::qc_check_count;
use unified_media::recipes::{
    all_recipes, run_music_bed_duck, run_podcast_cleanup, run_render_recipe,
    run_subtitle_retime, run_thumbnail_pack, run_voiceover_fit,
};
use unified_media::studio_native::{PcmAudio, RgbImage};

fn write_json(path: &Path, value: &Value) {
    std::fs::write(path, serde_json::to_string_pretty(value).unwrap()).unwrap();
}

fn main() {
    let dir = PathBuf::from(std::env::args().nth(1)
        .expect("usage: wave15_media_evidence <evidence_dir>"));
    std::fs::create_dir_all(&dir).unwrap();
    let dir = std::fs::canonicalize(&dir).unwrap();

    // Fixture voice WAV: silence + tone bursts + silence (native).
    let mut voice = PcmAudio::silence(44100, 1, 0.4);
    voice.samples.extend(PcmAudio::tone(220.0, 1.4, 44100).samples);
    voice.samples.extend(PcmAudio::silence(44100, 1, 0.3).samples);
    voice.samples.extend(PcmAudio::tone(330.0, 1.0, 44100).samples);
    voice.samples.extend(PcmAudio::silence(44100, 1, 0.4).samples);
    let voice_path = dir.join("voice-fixture.wav");
    voice.write_wav(&voice_path).unwrap();

    let cleaned = run_podcast_cleanup(&voice_path, &dir.join("podcast-clean.wav"))
        .expect("podcast-cleanup recipe");
    let fitted = run_voiceover_fit(&voice_path, &dir.join("voiceover-fit.wav"), 4.0)
        .expect("voiceover-fit recipe");
    let ducked = run_music_bed_duck(&voice_path, &dir.join("music-duck.wav"), "calm-pad")
        .expect("music-bed-duck recipe");
    let img = RgbImage::gradient(640, 480, &["1a2b4c", "e8d8b0", "7a1f1f"]);
    let pack = run_thumbnail_pack(&img, &dir.join("thumbnails"))
        .expect("thumbnail-pack recipe");
    let (srt, retimed) = run_subtitle_retime(
        "1\n00:00:01,000 --> 00:00:03,000\nWelcome to the show\n\n\
         2\n00:00:03,500 --> 00:00:05,500\nToday we clean the audio\n",
        0.25, 1.0).expect("subtitle-retime recipe");
    std::fs::write(dir.join("retimed.srt"), &srt).unwrap();
    for result in [&cleaned, &fitted, &ducked, &pack, &retimed] {
        assert_eq!(result.qc.failed, 0,
            "{} QC failures: {:?}", result.recipe_id, result.qc.checks);
        write_json(&dir.join(format!("{}-result.json", result.recipe_id)),
                   &serde_json::to_value(result).unwrap());
    }

    // One render recipe end to end to a real MP4 (small draft preset).
    let output = dir.join("wave15-social-short.mp4");
    let rendered = run_render_recipe(
        "social-short-render", "Wave 15 demo", "en",
        "Native recipes clean the audio first.\n\nThen quality control checks every output.",
        &output, &dir.join("render-work"), None)
        .expect("social-short-render recipe");
    write_json(&dir.join("render-result.json"),
               &serde_json::to_value(&rendered).unwrap());
    assert!(output.exists() && rendered.report.output_bytes > 0);
    assert_eq!(rendered.qc.failed, 0, "render QC failures: {:?}", rendered.qc.checks);

    // Cross-check native probe against ffprobe (engine) on the MP4.
    let probe = probe_file(&output).expect("native mp4 probe");
    let ffprobe = Command::new("ffprobe")
        .args(["-v", "error", "-show_entries",
               "format=duration:stream=codec_type,codec_name,width,height",
               "-of", "json"])
        .arg(&output).output().expect("ffprobe available");
    assert!(ffprobe.status.success(), "ffprobe failed");
    std::fs::write(dir.join("ffprobe.json"), &ffprobe.stdout).unwrap();
    let ff: Value = serde_json::from_slice(&ffprobe.stdout).unwrap();
    let ff_duration: f64 = ff["format"]["duration"].as_str().unwrap().parse().unwrap();
    let native_duration = probe.duration_secs.expect("native duration");
    assert!((native_duration - ff_duration).abs() < 0.6,
        "native {native_duration} vs ffprobe {ff_duration}");
    let ff_video = ff["streams"].as_array().unwrap().iter()
        .find(|s| s["codec_type"] == "video").expect("ffprobe video stream");
    assert_eq!(probe.width.unwrap() as u64, ff_video["width"].as_u64().unwrap());
    assert_eq!(probe.height.unwrap() as u64, ff_video["height"].as_u64().unwrap());

    let recipes = all_recipes();
    let summary = json!({
        "version": "0.1",
        "native_ops": native_op_count(),
        "engine_ops_labelled": engine_op_count(),
        "qc_checks_catalogued": qc_check_count(),
        "recipes": recipes.iter().map(|r| &r.id).collect::<Vec<_>>(),
        "render": {
            "output": output.to_string_lossy(),
            "bytes": rendered.report.output_bytes,
            "native_probe": probe,
            "ffprobe_duration_secs": ff_duration,
            "qc_passed": rendered.qc.passed,
            "qc_warned": rendered.qc.warned,
            "qc_failed": rendered.qc.failed,
            "qc_score": rendered.qc.score,
            "voiceover_label": rendered.report.voiceover_label,
            "music_label": rendered.report.music_label,
            "ffmpeg_commands_run": rendered.report.ffmpeg_commands_run,
        },
    });
    write_json(&dir.join("summary.json"), &summary);
    std::fs::write(dir.join("EVIDENCE.md"), format!(
"# Wave 15 media evidence (lane N, v0.1, local only)\n\n\
- Native ops converted: {} (engine ops labelled, not disguised: {})\n\
- QC checks catalogued: {} (native-only)\n\
- Recipes run end to end: podcast-cleanup, voiceover-fit, music-bed-duck, \
thumbnail-pack, subtitle-retime, social-short-render\n\
- Real MP4: `wave15-social-short.mp4` ({} bytes), native probe {}x{} \
{:.2}s, tracks {:?} codecs {:?}, faststart {:?}; ffprobe duration {:.2}s \
agrees within 0.6s (`ffprobe.json`)\n\
- Render QC: {} passed / {} warned / {} failed, score {:.1} (`render-result.json`)\n\
- Engines (honest): ffmpeg encode + libass caption burn-in + soft mux; \
speech via local TTS engine or labelled tone (`{}`); music bed is a \
native synthesized chord pad (`{}`)\n",
        native_op_count(), engine_op_count(), qc_check_count(),
        rendered.report.output_bytes,
        probe.width.unwrap_or(0), probe.height.unwrap_or(0), native_duration,
        probe.track_kinds, probe.track_codecs, probe.faststart, ff_duration,
        rendered.qc.passed, rendered.qc.warned, rendered.qc.failed, rendered.qc.score,
        rendered.report.voiceover_label, rendered.report.music_label)).unwrap();
    println!("{}", serde_json::to_string_pretty(&summary).unwrap());
}
