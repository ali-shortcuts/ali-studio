//! Wave 15 (lane N): end-to-end media recipes.
//!
//! A recipe is a named, runnable pipeline whose every step is
//! labelled with the engine that actually runs it (`native-rust`,
//! `ffmpeg-engine`, `tts-engine`). Five recipes are fully native
//! (podcast cleanup, voiceover fit, music-bed duck, thumbnail pack,
//! subtitle retime) and run on buffers/files with QC attached. Five
//! render recipes compose a studio template + preset + caption style
//! + music bed and run the real renderer: planning, timing, music
//! synthesis, ducking and QC are native; video encode, caption
//! rasterisation and speech synthesis are labelled engines, never
//! disguised as native. Each run returns its QC report so a recipe
//! result is checkable, not just produced.

use crate::native_ops::{
    audio_compressor, audio_gated_rms_dbfs, audio_limiter, audio_noise_gate,
    audio_remove_dc, audio_silence_trim, format_srt, image_letterbox, parse_srt,
    probe_file, srt_scale, srt_shift,
};
use crate::qc::{qc_audio, qc_image, qc_media_bytes, qc_project, qc_render_report, qc_srt,
                QcReport};
use crate::studio_native::{mix_music_under_voice, synthesize_music_bed, DuckOptions,
                            MusicBed, PcmAudio, RgbImage};
use crate::studio_render::{apply_template_by_id, preset_by_id,
                            render_project_with_options, RenderOptions, RenderReport};
use crate::studio_tts::{detect_tts_provider, TtsProvider};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecipeStep {
    pub label: String,
    /// native-rust | ffmpeg-engine | tts-engine
    pub engine: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecipeInfo {
    pub id: String,
    pub name: String,
    pub description: String,
    pub output_kind: String,
    pub steps: Vec<RecipeStep>,
}

fn step(label: &str, engine: &str) -> RecipeStep {
    RecipeStep { label: label.into(), engine: engine.into() }
}
fn native_step(label: &str) -> RecipeStep { step(label, "native-rust") }

/// Render-recipe wiring: template + preset + captions + music.
#[derive(Debug, Clone, Copy)]
pub struct RenderRecipeSpec {
    pub recipe_id: &'static str,
    pub template_id: &'static str,
    pub preset_id: &'static str,
    pub caption_style_id: &'static str,
    pub music_bed_id: Option<&'static str>,
}

pub const RENDER_RECIPES: &[RenderRecipeSpec] = &[
    RenderRecipeSpec { recipe_id: "social-short-render", template_id: "social-short",
        preset_id: "shorts-540", caption_style_id: "karaoke-pop",
        music_bed_id: Some("bright-pad") },
    RenderRecipeSpec { recipe_id: "news-bulletin-render", template_id: "news",
        preset_id: "wide-854", caption_style_id: "boxed-news",
        music_bed_id: Some("deep-pad") },
    RenderRecipeSpec { recipe_id: "cooking-recipe-render", template_id: "cooking-recipe",
        preset_id: "square-540", caption_style_id: "classic",
        music_bed_id: Some("calm-pad") },
    RenderRecipeSpec { recipe_id: "explainer-render", template_id: "explainer",
        preset_id: "wide-854", caption_style_id: "minimal",
        music_bed_id: None },
    RenderRecipeSpec { recipe_id: "product-promo-render", template_id: "promo",
        preset_id: "story-720", caption_style_id: "bold-yellow",
        music_bed_id: Some("bright-pad") },
    // Wave 16 render recipes on the new templates/styles.
    RenderRecipeSpec { recipe_id: "podcast-clip-render", template_id: "podcast-clip",
        preset_id: "shorts-540", caption_style_id: "highlighter",
        music_bed_id: Some("deep-pad") },
    RenderRecipeSpec { recipe_id: "language-lesson-render", template_id: "language-lesson",
        preset_id: "square-540", caption_style_id: "kids-bubble",
        music_bed_id: Some("calm-pad") },
];

pub fn all_recipes() -> Vec<RecipeInfo> {
    let render_steps = || vec![
        native_step("template scenes and timing"),
        native_step("subtitle cues and quality grade"),
        step("speech synthesis (or labelled tone fallback)", "tts-engine"),
        native_step("synthesized music bed and ducked mix"),
        step("video encode and concat", "ffmpeg-engine"),
        step("caption burn-in (libass) and soft-subtitle mux", "ffmpeg-engine"),
        native_step("container probe and QC"),
    ];
    let mut recipes = vec![
        RecipeInfo { id: "podcast-cleanup".into(), name: "Podcast cleanup".into(),
            description: "DC removal, silence trim, noise gate, compression, \
                          limiting and loudness normalisation of a WAV.".into(),
            output_kind: "wav".into(),
            steps: vec![native_step("dc removal"), native_step("silence trim"),
                        native_step("noise gate"), native_step("compressor"),
                        native_step("limiter"), native_step("gated-rms normalise"),
                        native_step("audio QC")] },
        RecipeInfo { id: "voiceover-fit".into(), name: "Voiceover fit".into(),
            description: "Fit a voice WAV to an exact scene duration with \
                          resample, fades and peak normalisation.".into(),
            output_kind: "wav".into(),
            steps: vec![native_step("resample"), native_step("pad or trim"),
                        native_step("fades"), native_step("peak normalise"),
                        native_step("audio QC")] },
        RecipeInfo { id: "music-bed-duck".into(), name: "Music bed duck".into(),
            description: "Synthesize a native chord-pad bed and duck it \
                          under a voice track.".into(),
            output_kind: "wav".into(),
            steps: vec![native_step("music bed synthesis"),
                        native_step("sidechain ducking mix"),
                        native_step("audio QC")] },
        RecipeInfo { id: "thumbnail-pack".into(), name: "Thumbnail pack".into(),
            description: "Letterbox one image into vertical, square and \
                          wide thumbnail sizes with image QC.".into(),
            output_kind: "png set".into(),
            steps: vec![native_step("bilinear resize"), native_step("letterbox fit"),
                        native_step("png write"), native_step("image QC")] },
        // Wave 16 native recipes (runners in wave16.rs).
        RecipeInfo { id: "voice-polish".into(), name: "Voice polish".into(),
            description: "High-pass, three-band EQ, de-ess, shaped fades and                           true-peak-safe gain for a voice WAV.".into(),
            output_kind: "wav".into(),
            steps: vec![native_step("high-pass biquad"), native_step("three-band EQ"),
                        native_step("de-esser"), native_step("fade curves"),
                        native_step("true-peak gain"), native_step("audio QC")] },
        RecipeInfo { id: "audio-master".into(), name: "Audio master".into(),
            description: "EQ, stereo width and loudness-range-aware gain to a                           gated-RMS target under a true-peak ceiling.".into(),
            output_kind: "wav".into(),
            steps: vec![native_step("three-band EQ"), native_step("stereo width"),
                        native_step("gated-rms gain (estimate)"),
                        native_step("true-peak ceiling"), native_step("audio QC")] },
        RecipeInfo { id: "caption-repair".into(), name: "Caption repair".into(),
            description: "Parse SRT/WebVTT/ASS, lint, fix spacing/shouting,                           split long cues, drift-correct, write SRT + WebVTT.".into(),
            output_kind: "srt + vtt".into(),
            steps: vec![native_step("caption parse"), native_step("caption lint"),
                        native_step("editorial repair"), native_step("cue split"),
                        native_step("drift correction"), native_step("caption QC")] },
        RecipeInfo { id: "poster-grade".into(), name: "Poster grade".into(),
            description: "Saliency smart-crop, histogram blend, saturation,                           warm tint, vignette and border to a graded PNG.".into(),
            output_kind: "png".into(),
            steps: vec![native_step("smart crop"), native_step("histogram equalise blend"),
                        native_step("saturation and tint"), native_step("vignette and border"),
                        native_step("image QC")] },
        RecipeInfo { id: "subtitle-retime".into(), name: "Subtitle retime".into(),
            description: "Shift and scale SRT timings, then QC the result.".into(),
            output_kind: "srt".into(),
            steps: vec![native_step("srt parse"), native_step("shift and scale"),
                        native_step("srt format"), native_step("subtitle QC")] },
    ];
    for spec in RENDER_RECIPES {
        recipes.push(RecipeInfo {
            id: spec.recipe_id.into(),
            name: format!("{} render", spec.template_id),
            description: format!(
                "Template {} at preset {} with {} captions{}; real MP4 out.",
                spec.template_id, spec.preset_id, spec.caption_style_id,
                spec.music_bed_id.map(|m| format!(" and {m} music")).unwrap_or_default()),
            output_kind: "mp4".into(),
            steps: render_steps(),
        });
    }
    recipes
}

pub fn recipe_by_id(id: &str) -> Option<RecipeInfo> {
    all_recipes().into_iter().find(|r| r.id == id)
}

/// Result of a native recipe run: measurements plus QC.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NativeRecipeResult {
    pub recipe_id: String,
    pub output_path: String,
    pub measurements: serde_json::Value,
    pub qc: QcReport,
    pub engine: String,
}

fn write_wav(audio: &PcmAudio, out: &Path) -> Result<(), String> {
    if let Some(parent) = out.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    audio.write_wav(out).map_err(|e| e.to_string())
}

/// podcast-cleanup: WAV in, cleaned WAV out, fully native.
pub fn run_podcast_cleanup(input: &Path, output: &Path) -> Result<NativeRecipeResult, String> {
    let raw = PcmAudio::read_wav(input)?;
    let before_gated = audio_gated_rms_dbfs(&raw);
    let (no_dc, dc) = audio_remove_dc(&raw);
    let (trimmed, head, tail) = audio_silence_trim(&no_dc, -45.0, 0.1);
    if trimmed.frames() == 0 {
        return Err("input is all silence below -45 dBFS; nothing to clean".into());
    }
    let gated = audio_noise_gate(&trimmed, -42.0, -30.0);
    let compressed = audio_compressor(&gated, -18.0, 3.0);
    let (limited, limited_samples) = audio_limiter(&compressed, 0.95);
    // Normalise toward -16 dBFS gated RMS, capped so peaks stay safe.
    let gated_now = audio_gated_rms_dbfs(&limited);
    let mut out_audio = limited;
    if gated_now > -100.0 {
        let gain_db = (-16.0 - gated_now).clamp(-12.0, 12.0);
        let peak_after = out_audio.peak() * 10f64.powf(gain_db / 20.0);
        let safe_gain = if peak_after > 0.97 {
            20.0 * (0.97 / out_audio.peak().max(1e-6)).log10()
        } else { gain_db };
        out_audio.apply_gain_db(safe_gain);
    }
    write_wav(&out_audio, output)?;
    Ok(NativeRecipeResult {
        recipe_id: "podcast-cleanup".into(),
        output_path: output.to_string_lossy().into_owned(),
        measurements: serde_json::json!({
            "input_secs": raw.duration_secs(),
            "output_secs": out_audio.duration_secs(),
            "dc_offset_removed": dc,
            "silence_trimmed_head_secs": head,
            "silence_trimmed_tail_secs": tail,
            "limited_samples": limited_samples,
            "gated_rms_before_dbfs_estimate": before_gated,
            "gated_rms_after_dbfs_estimate": audio_gated_rms_dbfs(&out_audio),
            "peak_after": out_audio.peak(),
        }),
        qc: qc_audio(&out_audio),
        engine: "native-rust".into(),
    })
}

/// voiceover-fit: exact-duration WAV at 48 kHz stereo.
pub fn run_voiceover_fit(input: &Path, output: &Path, target_secs: f64)
    -> Result<NativeRecipeResult, String>
{
    if !(0.1..=600.0).contains(&target_secs) {
        return Err(format!("target {target_secs}s out of range 0.1..=600"));
    }
    let raw = PcmAudio::read_wav(input)?;
    let mut audio = raw.resample_linear(48000);
    audio.normalize_to_peak(0.89);
    audio.pad_or_trim_to(target_secs);
    audio.fade_in(0.02);
    audio.fade_out(0.05);
    let audio = crate::native_ops::audio_to_stereo(&audio);
    write_wav(&audio, output)?;
    Ok(NativeRecipeResult {
        recipe_id: "voiceover-fit".into(),
        output_path: output.to_string_lossy().into_owned(),
        measurements: serde_json::json!({
            "input_secs": raw.duration_secs(),
            "target_secs": target_secs,
            "output_secs": audio.duration_secs(),
            "sample_rate": audio.sample_rate,
            "channels": audio.channels,
        }),
        qc: qc_audio(&audio),
        engine: "native-rust".into(),
    })
}

/// music-bed-duck: voice WAV + synthesized bed, ducked mix out.
pub fn run_music_bed_duck(voice: &Path, output: &Path, bed_id: &str)
    -> Result<NativeRecipeResult, String>
{
    let bed = MusicBed::from_id(bed_id)
        .ok_or_else(|| format!("unknown music bed: {bed_id}"))?;
    let voice_audio = PcmAudio::read_wav(voice)?;
    let music = synthesize_music_bed(bed, voice_audio.duration_secs(),
                                     voice_audio.sample_rate);
    let (mixed, duck) = mix_music_under_voice(&voice_audio, &music, &DuckOptions::default())?;
    write_wav(&mixed, output)?;
    Ok(NativeRecipeResult {
        recipe_id: "music-bed-duck".into(),
        output_path: output.to_string_lossy().into_owned(),
        measurements: serde_json::json!({
            "bed": bed.id(),
            "bed_label": bed.label(),
            "duck": duck,
        }),
        qc: qc_audio(&mixed),
        engine: "native-rust (synthesized bed, not recorded music)".into(),
    })
}

/// thumbnail-pack: one RGB image into three letterboxed PNGs.
pub fn run_thumbnail_pack(image: &RgbImage, out_dir: &Path)
    -> Result<NativeRecipeResult, String>
{
    std::fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
    let sizes = [("vertical-540x960", 540, 960), ("square-540x540", 540, 540),
                 ("wide-854x480", 854, 480)];
    let mut files = Vec::new();
    let mut qc: Option<QcReport> = None;
    for (name, w, h) in sizes {
        let thumb = image_letterbox(image, w, h, (12, 12, 18));
        let path = out_dir.join(format!("{name}.png"));
        thumb.write_png(&path).map_err(|e| e.to_string())?;
        files.push(path.to_string_lossy().into_owned());
        let report = qc_image(&thumb);
        qc = Some(match qc { Some(prev) => prev.merge(report), None => report });
    }
    Ok(NativeRecipeResult {
        recipe_id: "thumbnail-pack".into(),
        output_path: out_dir.to_string_lossy().into_owned(),
        measurements: serde_json::json!({ "files": files }),
        qc: qc.unwrap(),
        engine: "native-rust".into(),
    })
}

/// subtitle-retime: shift then scale SRT timings, QC the output.
pub fn run_subtitle_retime(srt_text: &str, shift_secs: f64, scale: f64)
    -> Result<(String, NativeRecipeResult), String>
{
    if !(0.5..=2.0).contains(&scale) {
        return Err(format!("scale {scale} out of range 0.5..=2"));
    }
    let cues = parse_srt(srt_text)?;
    let retimed = srt_scale(&srt_shift(&cues, shift_secs), scale, 0.0);
    let out = format_srt(&retimed);
    let result = NativeRecipeResult {
        recipe_id: "subtitle-retime".into(),
        output_path: String::new(),
        measurements: serde_json::json!({
            "cues": retimed.len(), "shift_secs": shift_secs, "scale": scale,
            "first_start_secs": retimed.first().map(|c| c.start_secs),
            "last_end_secs": retimed.last().map(|c| c.end_secs),
        }),
        qc: qc_srt(&out),
        engine: "native-rust".into(),
    };
    Ok((out, result))
}

/// Result of a render recipe: the real render report plus merged
/// project / report / container QC over the produced MP4.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderRecipeResult {
    pub recipe_id: String,
    pub report: RenderReport,
    pub probe: crate::native_ops::MediaProbe,
    pub qc: QcReport,
    pub engine: String,
}

/// Run one render recipe end to end to a real MP4.
pub fn run_render_recipe(recipe_id: &str, name: &str, language: &str, script: &str,
                         output: &Path, work_dir: &Path,
                         provider: Option<&TtsProvider>)
    -> Result<RenderRecipeResult, String>
{
    let spec = RENDER_RECIPES.iter().find(|s| s.recipe_id == recipe_id)
        .ok_or_else(|| format!("unknown render recipe: {recipe_id}"))?;
    let project = apply_template_by_id(spec.template_id, name, language, script)?;
    let preset = preset_by_id(spec.preset_id)
        .ok_or_else(|| format!("unknown preset: {}", spec.preset_id))?;
    let options = RenderOptions {
        caption_style_id: spec.caption_style_id.into(),
        music_bed_id: spec.music_bed_id.map(|s| s.to_string()),
        ..RenderOptions::default()
    };
    let detected;
    let provider = match provider {
        Some(p) => p,
        None => { detected = detect_tts_provider(); &detected }
    };
    let report = render_project_with_options(
        &project, &preset, output, work_dir, provider, &options, &mut |_| true)?;
    let probe = probe_file(output)?;
    let bytes = std::fs::read(output).map_err(|e| e.to_string())?;
    let qc = qc_project(&project)
        .merge(qc_render_report(&report))
        .merge(qc_media_bytes(&bytes, true, true));
    Ok(RenderRecipeResult {
        recipe_id: recipe_id.into(),
        report,
        probe,
        qc,
        engine: "native-rust planning/timing/music/QC; ffmpeg-engine encode, \
                 caption rasterisation and mux; tts-engine speech".into(),
    })
}

/// Convenience: output paths for a recipe run under one directory.
pub fn recipe_output_dir(base: &Path, recipe_id: &str) -> PathBuf {
    base.join(recipe_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .join(format!("unified-media-recipes-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn recipe_catalogue_labels_every_step() {
        let recipes = all_recipes();
        assert_eq!(recipes.len(), 16);
        for r in &recipes {
            assert!(!r.steps.is_empty(), "{}", r.id);
            for s in &r.steps {
                assert!(matches!(s.engine.as_str(),
                    "native-rust" | "ffmpeg-engine" | "tts-engine"),
                    "{} step {:?} engine {}", r.id, s.label, s.engine);
            }
        }
        // Render recipes must admit the encode engine; native ones
        // must not claim any engine step.
        for r in &recipes {
            let is_render = RENDER_RECIPES.iter().any(|s| s.recipe_id == r.id);
            let has_engine = r.steps.iter().any(|s| s.engine != "native-rust");
            assert_eq!(is_render, has_engine, "{}", r.id);
        }
        assert!(recipe_by_id("podcast-cleanup").is_some());
        assert!(recipe_by_id("nope").is_none());
    }

    #[test]
    fn native_recipes_run_end_to_end() {
        let dir = temp_dir("native");
        // Voice-like fixture: silence, tone bursts, silence.
        let mut voice = PcmAudio::silence(44100, 1, 0.4);
        voice.samples.extend(PcmAudio::tone(220.0, 1.2, 44100).samples);
        voice.samples.extend(PcmAudio::silence(44100, 1, 0.4).samples);
        let voice_path = dir.join("voice.wav");
        voice.write_wav(&voice_path).unwrap();

        let cleaned = run_podcast_cleanup(&voice_path, &dir.join("clean.wav")).unwrap();
        assert!(cleaned.measurements["output_secs"].as_f64().unwrap()
                < cleaned.measurements["input_secs"].as_f64().unwrap());
        assert_eq!(cleaned.qc.failed, 0, "{:?}", cleaned.qc.checks);

        let fitted = run_voiceover_fit(&voice_path, &dir.join("fit.wav"), 3.0).unwrap();
        assert!((fitted.measurements["output_secs"].as_f64().unwrap() - 3.0).abs() < 0.01);
        assert_eq!(fitted.measurements["channels"], 2);

        let ducked = run_music_bed_duck(&voice_path, &dir.join("duck.wav"), "calm-pad").unwrap();
        assert!(ducked.measurements["duck"]["voice_active_fraction"].as_f64().unwrap() > 0.0);
        assert!(run_music_bed_duck(&voice_path, &dir.join("x.wav"), "nope").is_err());

        let img = RgbImage::gradient(320, 240, &["203040", "f0e0c0"]);
        let pack = run_thumbnail_pack(&img, &dir.join("thumbs")).unwrap();
        assert_eq!(pack.qc.checks.len(), 36);
        for f in pack.measurements["files"].as_array().unwrap() {
            assert!(Path::new(f.as_str().unwrap()).exists());
        }

        let (srt, retimed) = run_subtitle_retime(
            "1\n00:00:01,000 --> 00:00:03,000\nHello world\n", 0.5, 1.0).unwrap();
        assert!(srt.contains("00:00:01,500"));
        assert_eq!(retimed.qc.failed, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
