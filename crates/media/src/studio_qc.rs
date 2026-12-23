//! Studio QC checks (wave 15, lane H): native quality gates over a
//! finished (or planned) render, driven by a recipe [`QcProfile`].
//!
//! What is measured, and by whom (engine honesty):
//! - Container/stream facts come from ffprobe (engine) via
//!   [`ProbeFacts`]; every verdict over them is native Rust.
//! - Caption cue timing, audio PCM statistics and frame statistics
//!   are native Rust over data the caller supplies (decoded WAV /
//!   extracted frame are ffmpeg engine outputs, labelled as such in
//!   each check's `source`).
//! - The render report's own labels (speech vs tone, burned/soft
//!   captions, music ducking) are checked for honesty against the
//!   profile: a tone placeholder never passes a speech-required
//!   profile, and missing captions never pass silently.
//!
//! A check that cannot be measured from the supplied inputs is
//! `Unproven`, never `Pass`. The report score counts only measured
//! checks; unproven checks are listed separately.

use serde::{Deserialize, Serialize};

use crate::studio_native::{PcmAudio, RgbImage};
use crate::studio_poster::ProbeFacts;
use crate::studio_project::StudioProject;
use crate::studio_recipes::QcProfile;
use crate::studio_render::{RenderPreset, RenderReport};
use crate::studio_subtitle::{cue_quality, SubtitleCue, MAX_CPS};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum QcStatus {
    Pass,
    Warn,
    Fail,
    Unproven,
}

impl QcStatus {
    pub fn label(self) -> &'static str {
        match self {
            QcStatus::Pass => "pass",
            QcStatus::Warn => "warn",
            QcStatus::Fail => "fail",
            QcStatus::Unproven => "unproven",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QcCheck {
    pub id: String,
    pub title_en: String,
    pub status: QcStatus,
    /// Measured value, human-readable English.
    pub measured_en: String,
    /// Threshold from the profile, human-readable English.
    pub threshold_en: String,
    /// Where the measurement came from (native / engine, labelled).
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QcReport {
    pub profile_id: String,
    pub checks: Vec<QcCheck>,
    pub pass: usize,
    pub warn: usize,
    pub fail: usize,
    pub unproven: usize,
    /// pass / (pass+warn+fail) over measured checks, 0..1.
    pub score: f64,
    /// True only when no measured check failed.
    pub ok: bool,
    pub summary_en: String,
}

/// Everything QC can measure. All fields optional: missing input
/// yields `Unproven` checks, not passes.
#[derive(Default)]
pub struct QcInputs<'a> {
    pub preset: Option<&'a RenderPreset>,
    pub probe: Option<&'a ProbeFacts>,
    pub report: Option<&'a RenderReport>,
    pub project: Option<&'a StudioProject>,
    pub cues: Option<&'a [SubtitleCue]>,
    /// Decoded audio (ffmpeg engine decode, native analysis).
    pub audio: Option<&'a PcmAudio>,
    /// Extracted frame (ffmpeg engine extraction, native analysis).
    pub frame: Option<&'a RgbImage>,
}

struct Checks(Vec<QcCheck>);
impl Checks {
    fn add(&mut self, id: &str, title: &str, status: QcStatus,
           measured: String, threshold: String, source: &str) {
        self.0.push(QcCheck {
            id: id.into(),
            title_en: title.into(),
            status,
            measured_en: measured,
            threshold_en: threshold,
            source: source.into(),
        });
    }
    fn unproven(&mut self, id: &str, title: &str, why: &str, source: &str) {
        self.add(id, title, QcStatus::Unproven, why.into(), "input required".into(), source);
    }
}

/// Run every QC check the inputs allow, under `profile` thresholds.
pub fn run_qc(profile: &QcProfile, inputs: &QcInputs) -> QcReport {
    let mut c = Checks(Vec::new());

    // ---- container / streams (ffprobe facts, native verdicts) ----
    match (inputs.probe, inputs.preset) {
        (Some(probe), Some(preset)) => {
            let dims_ok = probe.width == preset.width && probe.height == preset.height;
            c.add("container.dimensions", "Video dimensions match preset",
                if dims_ok { QcStatus::Pass } else { QcStatus::Fail },
                format!("{}x{}", probe.width, probe.height),
                format!("{}x{} ({})", preset.width, preset.height, preset.id),
                "ffprobe engine facts, native verdict");
            let aspect = if probe.height > 0 {
                probe.width as f64 / probe.height as f64
            } else { 0.0 };
            let aspect_ok = (aspect - preset.aspect()).abs() < 0.02;
            c.add("container.aspect", "Aspect ratio matches preset",
                if aspect_ok { QcStatus::Pass } else { QcStatus::Fail },
                format!("{aspect:.3}"), format!("{:.3}", preset.aspect()),
                "ffprobe engine facts, native verdict");
        }
        _ => {
            c.unproven("container.dimensions", "Video dimensions match preset",
                "no probe facts or preset supplied", "ffprobe engine");
            c.unproven("container.aspect", "Aspect ratio matches preset",
                "no probe facts or preset supplied", "ffprobe engine");
        }
    }
    match inputs.probe {
        Some(probe) => {
            c.add("container.codecs", "Video and audio codecs present",
                if !probe.video_codec.is_empty() && !probe.audio_codec.is_empty() {
                    QcStatus::Pass
                } else { QcStatus::Fail },
                format!("video={} audio={}", probe.video_codec, probe.audio_codec),
                "both streams present".into(),
                "ffprobe engine facts, native verdict");
            let sub_ok = !profile.require_soft_subtitles || !probe.subtitle_codec.is_empty();
            c.add("container.soft-subtitles", "Soft subtitle track",
                if sub_ok { QcStatus::Pass } else { QcStatus::Fail },
                if probe.subtitle_codec.is_empty() { "none".into() } else { probe.subtitle_codec.clone() },
                if profile.require_soft_subtitles { "required".into() } else { "optional".into() },
                "ffprobe engine facts, native verdict");
            let bitrate_kbps = if probe.duration_secs > 0.0 {
                probe.size_bytes as f64 * 8.0 / probe.duration_secs / 1000.0
            } else { 0.0 };
            c.add("container.bitrate", "Overall bitrate sane for duration",
                if (200.0..=30_000.0).contains(&bitrate_kbps) { QcStatus::Pass }
                else if bitrate_kbps > 0.0 { QcStatus::Warn } else { QcStatus::Fail },
                format!("{bitrate_kbps:.0} kbps, {} bytes, {:.2}s",
                    probe.size_bytes, probe.duration_secs),
                "200..30000 kbps".into(),
                "ffprobe engine facts, native verdict");
        }
        None => {
            for (id, title) in [
                ("container.codecs", "Video and audio codecs present"),
                ("container.soft-subtitles", "Soft subtitle track"),
                ("container.bitrate", "Overall bitrate sane for duration"),
            ] {
                c.unproven(id, title, "no probe facts supplied", "ffprobe engine");
            }
        }
    }

    // ---- render report honesty ----
    match inputs.report {
        Some(report) => {
            let drift = if report.planned_duration_secs > 0.0 {
                (report.actual_duration_secs - report.planned_duration_secs).abs()
                    / report.planned_duration_secs
            } else { 1.0 };
            c.add("render.duration-drift", "Actual duration close to planned",
                if drift <= profile.max_duration_drift_ratio { QcStatus::Pass }
                else if drift <= profile.max_duration_drift_ratio * 2.0 { QcStatus::Warn }
                else { QcStatus::Fail },
                format!("planned {:.2}s actual {:.2}s drift {:.1}%",
                    report.planned_duration_secs, report.actual_duration_secs, drift * 100.0),
                format!("drift <= {:.0}%", profile.max_duration_drift_ratio * 100.0),
                "native render report");
            let burned_ok = !profile.require_burned_captions || report.captions_burned;
            c.add("render.burned-captions", "Captions burned into frames",
                if burned_ok { QcStatus::Pass } else { QcStatus::Fail },
                format!("burned={} style={}", report.captions_burned, report.caption_style_id),
                if profile.require_burned_captions { "required".into() } else { "optional".into() },
                "native render report (ffmpeg/libass rasterisation)");
            let speech_ok = !profile.require_speech || report.voiceover_is_speech;
            c.add("render.speech-honesty", "Voiceover is real speech when required",
                if speech_ok { QcStatus::Pass } else { QcStatus::Fail },
                format!("speech={} label={} speech_scenes={} tone_scenes={}",
                    report.voiceover_is_speech, report.voiceover_label,
                    report.speech_scenes, report.tone_scenes),
                if profile.require_speech { "speech required".into() } else { "tone allowed, labelled".into() },
                "native render report (TTS engine when speech)");
            let scene_sum: f64 = report.scene_durations_secs.iter().sum();
            let scenes_ok = report.scenes_rendered > 0
                && report.scene_durations_secs.len() == report.scenes_rendered
                && (scene_sum - report.actual_duration_secs).abs()
                    <= (report.actual_duration_secs * 0.10).max(0.5);
            c.add("render.scene-accounting", "Scene durations account for the file",
                if scenes_ok { QcStatus::Pass } else { QcStatus::Warn },
                format!("{} scenes, durations sum {:.2}s, actual {:.2}s",
                    report.scenes_rendered, scene_sum, report.actual_duration_secs),
                "sum within 10% of actual".into(),
                "native render report");
            match &report.music_duck {
                Some(duck) => {
                    let duck_ok = duck.mean_duck_applied_db > 0.5
                        && duck.mixed_peak <= profile.max_peak;
                    c.add("render.music-ducking", "Music ducked under voice, mix not clipping",
                        if duck_ok { QcStatus::Pass } else { QcStatus::Warn },
                        format!("mean duck {:.1} dB, voice active {:.0}%, mixed peak {:.2}",
                            duck.mean_duck_applied_db,
                            duck.voice_active_fraction * 100.0, duck.mixed_peak),
                        format!("duck > 0.5 dB, peak <= {:.2}", profile.max_peak),
                        "native ducking mix report");
                }
                None => c.add("render.music-ducking", "Music ducked under voice, mix not clipping",
                    if report.music_label.is_empty() { QcStatus::Pass } else { QcStatus::Warn },
                    if report.music_label.is_empty() { "no music in this render".into() }
                    else { format!("music present ({}) but no duck report", report.music_label) },
                    "duck report when music present".into(),
                    "native ducking mix report"),
            }
        }
        None => {
            for (id, title) in [
                ("render.duration-drift", "Actual duration close to planned"),
                ("render.burned-captions", "Captions burned into frames"),
                ("render.speech-honesty", "Voiceover is real speech when required"),
                ("render.scene-accounting", "Scene durations account for the file"),
                ("render.music-ducking", "Music ducked under voice, mix not clipping"),
            ] {
                c.unproven(id, title, "no render report supplied", "native render report");
            }
        }
    }

    // ---- caption cues (native timing analysis) ----
    match inputs.cues {
        Some(cues) if !cues.is_empty() => {
            let quality = cue_quality(cues);
            c.add("captions.reading-speed", "Caption reading speed (chars/sec)",
                if quality.max_cps <= profile.max_cue_cps { QcStatus::Pass }
                else if quality.max_cps <= MAX_CPS * 1.5 { QcStatus::Warn }
                else { QcStatus::Fail },
                format!("mean {:.1} cps, max {:.1} cps, {} over limit",
                    quality.mean_cps, quality.max_cps, quality.cues_over_max_cps),
                format!("max <= {:.0} cps", profile.max_cue_cps),
                "native cue analysis");
            c.add("captions.flash-cues", "No flash captions",
                if quality.flash_cues <= profile.max_flash_cues { QcStatus::Pass }
                else { QcStatus::Fail },
                format!("{} flash cues, shortest {:.2}s",
                    quality.flash_cues, quality.min_duration_secs),
                format!("<= {} flash cues", profile.max_flash_cues),
                "native cue analysis");
            let overlaps = cues.windows(2)
                .filter(|w| w[1].start_secs < w[0].end_secs - 0.001)
                .count();
            c.add("captions.no-overlap", "Caption cues do not overlap",
                if overlaps == 0 { QcStatus::Pass } else { QcStatus::Fail },
                format!("{overlaps} overlapping cue pairs, max gap {:.2}s",
                    quality.max_gap_secs),
                "0 overlaps".into(),
                "native cue analysis");
            let covered: f64 = cues.iter().map(|q| (q.end_secs - q.start_secs).max(0.0)).sum();
            let span = cues.last().map(|q| q.end_secs).unwrap_or(0.0);
            let coverage = if span > 0.0 { covered / span } else { 0.0 };
            c.add("captions.coverage", "Captions cover the narration span",
                if coverage >= profile.min_cue_coverage_ratio { QcStatus::Pass }
                else if coverage >= profile.min_cue_coverage_ratio * 0.85 { QcStatus::Warn }
                else { QcStatus::Fail },
                format!("{} cues covering {:.0}% of {:.2}s span",
                    cues.len(), coverage * 100.0, span),
                format!("coverage >= {:.0}%", profile.min_cue_coverage_ratio * 100.0),
                "native cue analysis");
            let long_lines = cues.iter()
                .filter(|q| q.text.lines().any(|l| l.chars().count() > 42))
                .count();
            c.add("captions.line-length", "Caption lines fit the frame",
                if long_lines == 0 { QcStatus::Pass } else { QcStatus::Warn },
                format!("{long_lines} cues with a line over 42 chars"),
                "lines <= 42 chars".into(),
                "native cue analysis");
        }
        _ => {
            for (id, title) in [
                ("captions.reading-speed", "Caption reading speed (chars/sec)"),
                ("captions.flash-cues", "No flash captions"),
                ("captions.no-overlap", "Caption cues do not overlap"),
                ("captions.coverage", "Captions cover the narration span"),
                ("captions.line-length", "Caption lines fit the frame"),
            ] {
                c.unproven(id, title, "no caption cues supplied", "native cue analysis");
            }
        }
    }

    // ---- audio (ffmpeg decode, native statistics) ----
    match inputs.audio {
        Some(audio) if !audio.samples.is_empty() => {
            let peak = audio.peak();
            c.add("audio.peak", "Audio peak below clipping",
                if peak <= profile.max_peak { QcStatus::Pass }
                else if peak < 1.0 { QcStatus::Warn } else { QcStatus::Fail },
                format!("peak {peak:.3}"),
                format!("peak <= {:.2}", profile.max_peak),
                "ffmpeg decode, native PCM analysis");
            let rms = audio.rms_dbfs();
            c.add("audio.loudness", "Audio loudness in band",
                if (profile.rms_dbfs_min..=profile.rms_dbfs_max).contains(&rms) {
                    QcStatus::Pass
                } else if rms.is_finite() { QcStatus::Warn } else { QcStatus::Fail },
                format!("RMS {rms:.1} dBFS"),
                format!("{:.0}..{:.0} dBFS", profile.rms_dbfs_min, profile.rms_dbfs_max),
                "ffmpeg decode, native PCM analysis");
            let silence = audio.silence_ranges(-50.0, 0.25);
            let silent_secs: f64 = silence.iter().map(|(a, b)| b - a).sum();
            let ratio = if audio.duration_secs() > 0.0 {
                silent_secs / audio.duration_secs()
            } else { 0.0 };
            c.add("audio.silence", "Silence share not excessive",
                if ratio <= profile.max_silence_ratio { QcStatus::Pass }
                else if ratio <= profile.max_silence_ratio * 1.5 { QcStatus::Warn }
                else { QcStatus::Fail },
                format!("{:.0}% silent in {} range(s) over {:.2}s",
                    ratio * 100.0, silence.len(), audio.duration_secs()),
                format!("silence <= {:.0}%", profile.max_silence_ratio * 100.0),
                "ffmpeg decode, native PCM analysis");
            let dc: f64 = audio.samples.iter().map(|s| *s as f64 / 32768.0).sum::<f64>()
                / audio.samples.len() as f64;
            c.add("audio.dc-offset", "No DC offset",
                if dc.abs() < 0.01 { QcStatus::Pass }
                else if dc.abs() < 0.05 { QcStatus::Warn } else { QcStatus::Fail },
                format!("mean sample {dc:.4}"),
                "|mean| < 0.01".into(),
                "ffmpeg decode, native PCM analysis");
        }
        _ => {
            for (id, title) in [
                ("audio.peak", "Audio peak below clipping"),
                ("audio.loudness", "Audio loudness in band"),
                ("audio.silence", "Silence share not excessive"),
                ("audio.dc-offset", "No DC offset"),
            ] {
                c.unproven(id, title, "no decoded audio supplied", "ffmpeg decode, native PCM analysis");
            }
        }
    }

    // ---- frame (ffmpeg extraction, native statistics) ----
    match inputs.frame {
        Some(frame) if frame.width > 0 && frame.height > 0 => {
            let score = frame.thumbnail_score();
            c.add("frame.not-black", "Frame is not near-black",
                if score.dark_fraction <= profile.max_dark_fraction { QcStatus::Pass }
                else { QcStatus::Fail },
                format!("dark {:.0}%, mean luminance {:.2}",
                    score.dark_fraction * 100.0, score.mean_luminance),
                format!("dark <= {:.0}%", profile.max_dark_fraction * 100.0),
                "ffmpeg frame extraction, native frame analysis");
            c.add("frame.not-blown", "Frame is not blown out",
                if score.blown_fraction <= profile.max_blown_fraction { QcStatus::Pass }
                else { QcStatus::Warn },
                format!("blown {:.0}%, contrast {:.2}, sharpness {:.3}",
                    score.blown_fraction * 100.0, score.contrast, score.sharpness),
                format!("blown <= {:.0}%", profile.max_blown_fraction * 100.0),
                "ffmpeg frame extraction, native frame analysis");
            // Luminance-based (not white-only): bold-yellow and
            // neon captions are bright without being white.
            let band = {
                let band_h = ((frame.height as f64 * 0.18).round() as u32).max(1);
                let y0 = frame.height.saturating_sub(band_h);
                let (mut bright, mut total) = (0u64, 0u64);
                for y in y0..frame.height {
                    for x in 0..frame.width {
                        let (r, g, b) = frame.pixel(x, y);
                        let lum = (0.2126 * r as f64 + 0.7152 * g as f64
                            + 0.0722 * b as f64) / 255.0;
                        total += 1;
                        if lum > 0.75 {
                            bright += 1;
                        }
                    }
                }
                if total > 0 { bright as f64 / total as f64 } else { 0.0 }
            };
            c.add("frame.caption-band", "Caption band has visible content",
                if band > 0.005 { QcStatus::Pass } else { QcStatus::Warn },
                format!("bright pixels in bottom band {:.1}%", band * 100.0),
                "> 0.5% bright (burned captions/title visible)".into(),
                "ffmpeg frame extraction, native frame analysis");
        }
        _ => {
            for (id, title) in [
                ("frame.not-black", "Frame is not near-black"),
                ("frame.not-blown", "Frame is not blown out"),
                ("frame.caption-band", "Caption band has visible content"),
            ] {
                c.unproven(id, title, "no extracted frame supplied",
                    "ffmpeg frame extraction, native frame analysis");
            }
        }
    }

    // ---- project structure (native) ----
    match inputs.project {
        Some(project) => {
            let valid = project.validate();
            c.add("project.valid", "Project structure valid",
                if valid.is_ok() { QcStatus::Pass } else { QcStatus::Fail },
                match &valid {
                    Ok(()) => format!("{} scenes, {:.2}s planned",
                        project.scenes.len(), project.total_duration_secs()),
                    Err(e) => e.join("; "),
                },
                "validate() clean".into(),
                "native project validation");
            let empty_narration = project.scenes.iter()
                .filter(|s| s.narration.trim().is_empty()).count();
            c.add("project.narration", "Every scene has narration",
                if empty_narration == 0 { QcStatus::Pass } else { QcStatus::Warn },
                format!("{empty_narration} scenes without narration"),
                "0 empty scenes".into(),
                "native project validation");
        }
        None => {
            c.unproven("project.valid", "Project structure valid",
                "no project supplied", "native project validation");
            c.unproven("project.narration", "Every scene has narration",
                "no project supplied", "native project validation");
        }
    }

    let checks = c.0;
    let pass = checks.iter().filter(|q| q.status == QcStatus::Pass).count();
    let warn = checks.iter().filter(|q| q.status == QcStatus::Warn).count();
    let fail = checks.iter().filter(|q| q.status == QcStatus::Fail).count();
    let unproven = checks.iter().filter(|q| q.status == QcStatus::Unproven).count();
    let measured = pass + warn + fail;
    let score = if measured > 0 { pass as f64 / measured as f64 } else { 0.0 };
    QcReport {
        profile_id: profile.id.clone(),
        summary_en: format!(
            "QC {}: {} pass, {} warn, {} fail, {} unproven of {} checks (score {:.0}% of measured)",
            profile.id, pass, warn, fail, unproven, checks.len(), score * 100.0
        ),
        checks,
        pass,
        warn,
        fail,
        unproven,
        score,
        ok: fail == 0 && measured > 0,
    }
}

/// QC check catalogue ids, in report order (for UI/agent listing).
pub fn qc_check_ids() -> Vec<&'static str> {
    vec![
        "container.dimensions", "container.aspect", "container.codecs",
        "container.soft-subtitles", "container.bitrate",
        "render.duration-drift", "render.burned-captions",
        "render.speech-honesty", "render.scene-accounting",
        "render.music-ducking",
        "captions.reading-speed", "captions.flash-cues",
        "captions.no-overlap", "captions.coverage", "captions.line-length",
        "audio.peak", "audio.loudness", "audio.silence", "audio.dc-offset",
        "frame.not-black", "frame.not-blown", "frame.caption-band",
        "project.valid", "project.narration",
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio_native::MusicBed;
    use crate::studio_recipes::recipe_by_id;
    use crate::studio_render::preset_by_id;
    use crate::studio_subtitle::cues_from_project;

    fn good_inputs() -> (RenderPreset, ProbeFacts, RenderReport, StudioProject, Vec<SubtitleCue>, PcmAudio, RgbImage) {
        let recipe = recipe_by_id("workout-karaoke").unwrap();
        let (project, preset, _opts) = recipe
            .build("Workout", "en", "Warm up gently and breathe in slowly.\n\nNow ten slow squats with a straight back.")
            .unwrap();
        let cues = cues_from_project(&project);
        let duration = project.total_duration_secs();
        let probe = ProbeFacts {
            duration_secs: duration,
            width: preset.width,
            height: preset.height,
            video_codec: "h264".into(),
            audio_codec: "aac".into(),
            subtitle_codec: "mov_text".into(),
            size_bytes: 2_000_000,
        };
        let report = RenderReport {
            output_path: "out.mp4".into(),
            preset_id: preset.id.clone(),
            scenes_rendered: project.scenes.len(),
            planned_duration_secs: duration,
            subtitle_srt: String::new(),
            subtitle_ass: String::new(),
            voiceover_label: "flite speech".into(),
            voiceover_is_speech: true,
            ffmpeg_commands_run: 7,
            actual_duration_secs: duration,
            captions_burned: true,
            soft_subtitle_track: true,
            speech_scenes: project.scenes.len(),
            tone_scenes: 0,
            scene_durations_secs: project.scenes.iter().map(|s| s.duration_secs).collect(),
            output_bytes: 2_000_000,
            caption_style_id: "karaoke-pop".into(),
            music_label: MusicBed::BrightPad.label(),
            music_duck: None,
            cue_quality: None,
        };
        let mut audio = PcmAudio::tone(220.0, duration.max(1.0), 48000);
        audio.normalize_to_peak(0.8);
        let mut frame = RgbImage::gradient(270, 480, &["471212", "5c1a1a"]);
        frame.fill_rect(20, 400, 230, 40, (255, 255, 255));
        (preset, probe, report, project, cues, audio, frame)
    }

    #[test]
    fn qc_passes_a_good_render_and_counts_every_check() {
        let (preset, probe, report, project, cues, audio, frame) = good_inputs();
        let qc = run_qc(&QcProfile::strict(), &QcInputs {
            preset: Some(&preset),
            probe: Some(&probe),
            report: Some(&report),
            project: Some(&project),
            cues: Some(&cues),
            audio: Some(&audio),
            frame: Some(&frame),
        });
        assert_eq!(qc.checks.len(), qc_check_ids().len());
        assert_eq!(qc.unproven, 0, "{}", qc.summary_en);
        assert_eq!(qc.fail, 0, "{:?}",
            qc.checks.iter().filter(|q| q.status == QcStatus::Fail)
                .map(|q| (q.id.clone(), q.measured_en.clone())).collect::<Vec<_>>());
        assert!(qc.ok && qc.score > 0.8, "{}", qc.summary_en);
    }

    #[test]
    fn qc_catches_a_bad_render() {
        let (preset, mut probe, mut report, project, _cues, _audio, _frame) = good_inputs();
        probe.width = 640;
        probe.subtitle_codec = String::new();
        report.captions_burned = false;
        report.voiceover_is_speech = false;
        report.actual_duration_secs = report.planned_duration_secs * 2.0;
        let flash_cues = vec![
            SubtitleCue { index: 1, start_secs: 0.0, end_secs: 0.2,
                text: "this caption flashes far too quickly to read at all".into() },
            SubtitleCue { index: 2, start_secs: 0.1, end_secs: 0.4, text: "overlap".into() },
        ];
        let silent = PcmAudio::silence(48000, 2, 4.0);
        let black = RgbImage::solid(270, 480, (0, 0, 0));
        let qc = run_qc(&QcProfile::strict(), &QcInputs {
            preset: Some(&preset),
            probe: Some(&probe),
            report: Some(&report),
            project: Some(&project),
            cues: Some(&flash_cues),
            audio: Some(&silent),
            frame: Some(&black),
        });
        assert!(!qc.ok);
        for id in ["container.dimensions", "container.soft-subtitles",
                   "render.burned-captions", "render.speech-honesty",
                   "render.duration-drift", "captions.flash-cues",
                   "captions.no-overlap", "audio.loudness", "audio.silence",
                   "frame.not-black"] {
            let check = qc.checks.iter().find(|q| q.id == id).unwrap();
            assert_eq!(check.status, QcStatus::Fail, "{id}: {}", check.measured_en);
        }
    }

    #[test]
    fn qc_missing_inputs_are_unproven_never_pass() {
        let qc = run_qc(&QcProfile::draft(), &QcInputs::default());
        assert_eq!(qc.checks.len(), qc_check_ids().len());
        assert_eq!(qc.unproven, qc.checks.len());
        assert_eq!(qc.pass, 0);
        assert!(!qc.ok);
        let _ = preset_by_id("shorts-540").unwrap();
    }
}
