//! Wave 15 (lane N): native quality-control checks for media.
//!
//! Every check runs in pure Rust over buffers, project/report models
//! and the native container probe ([`crate::native_ops`]) — no
//! ffprobe, no ffmpeg. [`QC_CATALOGUE`] lists every check id the
//! module can emit; tests assert the emitted ids are exactly a subset
//! with no duplicates inside one report, so the count is measurable,
//! not decorative. A check that cannot run (for example stereo
//! balance on mono) is emitted as `warn` with the reason, never
//! silently dropped, so reports stay comparable across runs.

use crate::native_ops::{
    audio_clipped_samples, audio_crest_factor_db, audio_dc_offset, audio_gated_rms_dbfs,
    audio_zero_crossing_rate, image_dominant_color, image_luma_histogram, parse_srt,
    probe_bytes, MediaProbe,
};
use crate::studio_native::{PcmAudio, RgbImage};
use crate::studio_project::{StudioProject, VisualKind};
use crate::studio_render::{preset_by_id, RenderReport};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QcStatus { Pass, Warn, Fail }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QcCheck {
    pub id: String,
    pub category: String,
    pub status: QcStatus,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QcReport {
    pub checks: Vec<QcCheck>,
    pub passed: usize,
    pub warned: usize,
    pub failed: usize,
    /// 100 = all pass; warns count half, fails zero.
    pub score: f64,
    pub engine: String,
}

impl QcReport {
    pub(crate) fn from_checks(checks: Vec<QcCheck>) -> Self {
        let passed = checks.iter().filter(|c| c.status == QcStatus::Pass).count();
        let warned = checks.iter().filter(|c| c.status == QcStatus::Warn).count();
        let failed = checks.iter().filter(|c| c.status == QcStatus::Fail).count();
        let score = if checks.is_empty() { 100.0 }
            else { (passed as f64 + 0.5 * warned as f64) / checks.len() as f64 * 100.0 };
        Self { checks, passed, warned, failed, score,
               engine: "native-rust".into() }
    }
    pub fn merge(mut self, other: QcReport) -> QcReport {
        self.checks.extend(other.checks);
        QcReport::from_checks(self.checks)
    }
    pub fn ok(&self) -> bool { self.failed == 0 }
}

struct Builder { category: &'static str, checks: Vec<QcCheck> }
impl Builder {
    fn new(category: &'static str) -> Self { Self { category, checks: Vec::new() } }
    fn add(&mut self, id: &str, status: QcStatus, detail: impl Into<String>) {
        self.checks.push(QcCheck { id: id.into(), category: self.category.into(),
                                   status, detail: detail.into() });
    }
    fn pass_fail(&mut self, id: &str, ok: bool, detail: impl Into<String>) {
        self.add(id, if ok { QcStatus::Pass } else { QcStatus::Fail }, detail);
    }
    fn pass_warn(&mut self, id: &str, ok: bool, detail: impl Into<String>) {
        self.add(id, if ok { QcStatus::Pass } else { QcStatus::Warn }, detail);
    }
    fn finish(self) -> QcReport { QcReport::from_checks(self.checks) }
}

/// Every check id this module can emit, grouped by category prefix.
pub const QC_CATALOGUE: &[&str] = &[
    // audio (16)
    "audio.nonempty", "audio.sample-rate-standard", "audio.channels-supported",
    "audio.duration-positive", "audio.not-all-silence", "audio.peak-below-clip",
    "audio.no-clipped-samples", "audio.rms-in-range", "audio.gated-loudness-in-range",
    "audio.dc-offset-small", "audio.crest-factor-sane", "audio.silence-ratio",
    "audio.leading-silence-short", "audio.trailing-silence-short",
    "audio.zero-crossing-sane", "audio.stereo-balance",
    // image (12)
    "image.dimensions-positive", "image.pixel-buffer-exact", "image.even-dimensions",
    "image.aspect-known", "image.not-blank", "image.mean-luma-in-range",
    "image.contrast-present", "image.black-ratio", "image.white-ratio",
    "image.edge-density", "image.dominant-share", "image.caption-band-readable",
    // subtitles (12)
    "srt.parseable", "srt.nonempty", "srt.monotonic", "srt.no-overlap",
    "srt.min-duration", "srt.max-duration", "srt.reading-speed", "srt.line-length",
    "srt.lines-per-cue", "srt.no-empty-text", "srt.max-gap", "srt.ends-after-start",
    // container (12)
    "container.recognised", "container.duration-positive", "container.has-video-track",
    "container.has-audio-track", "container.dimensions-even", "container.codec-known",
    "container.faststart", "container.bitrate-sane", "container.size-positive",
    "container.brand-known", "container.tracks-paired", "container.probe-native",
    // project (12)
    "project.valid", "project.has-scenes", "project.duration-in-range",
    "project.narration-present", "project.titles-short", "project.no-duplicate-titles",
    "project.transitions-fit", "project.voiceover-track", "project.subtitle-track",
    "project.language-tag", "project.scene-durations-sane", "project.visuals-resolvable",
    // render report (12)
    "render.output-mp4", "render.bytes-positive", "render.duration-matches-plan",
    "render.scenes-rendered", "render.captions-present", "render.voice-labelled",
    "render.engine-labelled", "render.scene-durations-sum", "render.preset-known",
    "render.cue-quality", "render.music-labelled", "render.caption-style-known",
];

pub fn qc_check_count() -> usize { QC_CATALOGUE.len() }

pub fn qc_audio(a: &PcmAudio) -> QcReport {
    let mut b = Builder::new("audio");
    b.pass_fail("audio.nonempty", a.frames() > 0, format!("{} frames", a.frames()));
    b.pass_warn("audio.sample-rate-standard",
        matches!(a.sample_rate, 8000 | 16000 | 22050 | 24000 | 32000 | 44100 | 48000),
        format!("{} Hz", a.sample_rate));
    b.pass_fail("audio.channels-supported", matches!(a.channels, 1 | 2),
        format!("{} channels", a.channels));
    b.pass_fail("audio.duration-positive", a.duration_secs() > 0.0,
        format!("{:.2}s", a.duration_secs()));
    b.pass_fail("audio.not-all-silence", a.peak() > 0.001,
        format!("peak {:.3}", a.peak()));
    b.pass_warn("audio.peak-below-clip", a.peak() <= 0.99,
        format!("peak {:.3}", a.peak()));
    let clipped = audio_clipped_samples(a);
    b.pass_warn("audio.no-clipped-samples", clipped == 0, format!("{clipped} clipped samples"));
    let rms = a.rms_dbfs();
    b.pass_warn("audio.rms-in-range", (-40.0..=-6.0).contains(&rms),
        format!("RMS {rms:.1} dBFS"));
    let gated = audio_gated_rms_dbfs(a);
    b.pass_warn("audio.gated-loudness-in-range", (-36.0..=-8.0).contains(&gated),
        format!("gated RMS estimate {gated:.1} dBFS (not LUFS)"));
    let dc = audio_dc_offset(a);
    b.pass_warn("audio.dc-offset-small", dc.abs() < 0.01, format!("DC offset {dc:.4}"));
    let crest = audio_crest_factor_db(a);
    b.pass_warn("audio.crest-factor-sane", (2.0..=30.0).contains(&crest),
        format!("crest factor {crest:.1} dB"));
    let ranges = if a.sample_rate == 0 {
        Vec::new()
    } else {
        a.silence_ranges(-50.0, 0.05)
    };
    let silence_secs: f64 = ranges.iter().map(|(s, e)| e - s).sum();
    let ratio = if a.duration_secs() > 0.0 { silence_secs / a.duration_secs() } else { 1.0 };
    b.pass_warn("audio.silence-ratio", ratio < 0.6,
        format!("{:.0}% silence below -50 dBFS", ratio * 100.0));
    let leading = ranges.first().filter(|(s, _)| *s < 0.01).map(|(_, e)| *e).unwrap_or(0.0);
    let trailing = ranges.last()
        .filter(|(_, e)| *e > a.duration_secs() - 0.01)
        .map(|(s, _)| a.duration_secs() - s).unwrap_or(0.0);
    b.pass_warn("audio.leading-silence-short", leading < 1.0,
        format!("{leading:.2}s leading silence"));
    b.pass_warn("audio.trailing-silence-short", trailing < 1.5,
        format!("{trailing:.2}s trailing silence"));
    let zcr = audio_zero_crossing_rate(a);
    b.pass_warn("audio.zero-crossing-sane", zcr < a.sample_rate as f64 / 2.0,
        format!("{zcr:.0} crossings/s"));
    if a.channels == 2 && a.frames() > 0 {
        let rms_ch = |c: usize| {
            let sq: f64 = (0..a.frames())
                .map(|f| { let v = a.samples[f * 2 + c] as f64 / 32768.0; v * v }).sum();
            (sq / a.frames() as f64).sqrt()
        };
        let (l, r) = (rms_ch(0), rms_ch(1));
        let balance = if l.max(r) > 0.0 { l.min(r) / l.max(r) } else { 0.0 };
        b.pass_warn("audio.stereo-balance", balance > 0.25,
            format!("L/R RMS ratio {balance:.2}"));
    } else {
        b.add("audio.stereo-balance", QcStatus::Warn, "not stereo; balance not applicable");
    }
    b.finish()
}

pub fn qc_image(img: &RgbImage) -> QcReport {
    let mut b = Builder::new("image");
    b.pass_fail("image.dimensions-positive", img.width > 0 && img.height > 0,
        format!("{}x{}", img.width, img.height));
    // u64 math: width*height*3 overflows u32 for huge declared
    // dimensions, and a truncated buffer must be reported by this
    // check instead of panicking in the pixel-derived checks below.
    let expected = img.width as u64 * img.height as u64 * 3;
    let buffer_exact = img.pixels.len() as u64 == expected;
    b.pass_fail("image.pixel-buffer-exact", buffer_exact,
        format!("{} pixel bytes, expected {expected}", img.pixels.len()));
    b.pass_warn("image.even-dimensions", img.width % 2 == 0 && img.height % 2 == 0,
        "even dimensions required for yuv420p video");
    let aspect = if img.height > 0 { img.width as f64 / img.height as f64 } else { 0.0 };
    let known = [16.0 / 9.0, 9.0 / 16.0, 1.0, 4.0 / 5.0, 4.0 / 3.0, 3.0 / 4.0]
        .iter().any(|k| (aspect - k).abs() < 0.02);
    b.pass_warn("image.aspect-known", known, format!("aspect {aspect:.3}"));
    if !buffer_exact || img.width == 0 || img.height == 0 {
        // Pixel-derived checks cannot run on a malformed buffer;
        // emit them (warn/fail with the reason) so the report keeps
        // all 12 catalogue ids instead of panicking out of bounds.
        let why = "pixel buffer malformed; check not run";
        b.add("image.not-blank", QcStatus::Fail, why);
        for id in ["image.mean-luma-in-range", "image.contrast-present",
                   "image.black-ratio", "image.white-ratio",
                   "image.edge-density", "image.dominant-share",
                   "image.caption-band-readable"] {
            b.add(id, QcStatus::Warn, why);
        }
        return b.finish();
    }
    let hist = image_luma_histogram(img);
    let total = hist.iter().sum::<u64>().max(1) as f64;
    let mean: f64 = hist.iter().enumerate().map(|(i, n)| i as f64 * *n as f64).sum::<f64>() / total;
    let var: f64 = hist.iter().enumerate()
        .map(|(i, n)| (i as f64 - mean).powi(2) * *n as f64).sum::<f64>() / total;
    let stddev = var.sqrt();
    b.pass_fail("image.not-blank", stddev > 1.0, format!("luma stddev {stddev:.1}"));
    b.pass_warn("image.mean-luma-in-range", (16.0..=240.0).contains(&mean),
        format!("mean luma {mean:.0}"));
    b.pass_warn("image.contrast-present", stddev > 12.0, format!("luma stddev {stddev:.1}"));
    let black: u64 = hist[..16].iter().sum();
    let white: u64 = hist[240..].iter().sum();
    b.pass_warn("image.black-ratio", black as f64 / total < 0.9,
        format!("{:.0}% near-black", black as f64 / total * 100.0));
    b.pass_warn("image.white-ratio", white as f64 / total < 0.9,
        format!("{:.0}% near-white", white as f64 / total * 100.0));
    // Edge density: mean absolute horizontal luma step.
    let mut edge_sum = 0.0f64;
    let mut edge_n = 0u64;
    let luma = |x: u32, y: u32| {
        let p = img.pixel(x, y);
        0.299 * p.0 as f64 + 0.587 * p.1 as f64 + 0.114 * p.2 as f64
    };
    if img.width > 1 {
        for y in 0..img.height {
            for x in 1..img.width {
                edge_sum += (luma(x, y) - luma(x - 1, y)).abs();
                edge_n += 1;
            }
        }
    }
    let edge = if edge_n > 0 { edge_sum / edge_n as f64 } else { 0.0 };
    b.pass_warn("image.edge-density", edge > 0.5,
        format!("mean horizontal luma step {edge:.2}"));
    let dom = image_dominant_color(img);
    let dom_count = img.pixels.chunks_exact(3)
        .filter(|p| (p[0] >> 4, p[1] >> 4, p[2] >> 4)
            == (dom.0 >> 4, dom.1 >> 4, dom.2 >> 4)).count();
    let share = dom_count as f64 / total;
    b.pass_warn("image.dominant-share", share < 0.95,
        format!("dominant colour covers {:.0}%", share * 100.0));
    let band = img.bright_pixel_ratio_in_bottom_band(0.18);
    b.pass_warn("image.caption-band-readable", band > 0.001 || mean < 200.0,
        format!("bright pixel ratio in caption band {band:.3}"));
    b.finish()
}

pub fn qc_srt(text: &str) -> QcReport {
    let mut b = Builder::new("srt");
    let parsed = parse_srt(text);
    b.pass_fail("srt.parseable", parsed.is_ok(),
        parsed.as_ref().map(|c| format!("{} cues", c.len()))
            .unwrap_or_else(|e| e.clone()));
    let cues = parsed.unwrap_or_default();
    b.pass_fail("srt.nonempty", !cues.is_empty(), format!("{} cues", cues.len()));
    b.pass_fail("srt.monotonic",
        cues.windows(2).all(|w| w[1].start_secs >= w[0].start_secs),
        "cue starts are non-decreasing");
    b.pass_warn("srt.no-overlap",
        cues.windows(2).all(|w| w[1].start_secs >= w[0].end_secs - 0.001),
        "cues do not overlap");
    let durs: Vec<f64> = cues.iter().map(|c| c.end_secs - c.start_secs).collect();
    let min_dur = durs.iter().copied().fold(f64::INFINITY, f64::min);
    let max_dur = durs.iter().copied().fold(0.0f64, f64::max);
    b.pass_warn("srt.min-duration", cues.is_empty() || min_dur >= 0.8,
        format!("shortest cue {min_dur:.2}s"));
    b.pass_warn("srt.max-duration", max_dur <= 7.0, format!("longest cue {max_dur:.2}s"));
    let max_cps = cues.iter().map(|c| {
        let d = (c.end_secs - c.start_secs).max(0.01);
        c.text.chars().count() as f64 / d
    }).fold(0.0f64, f64::max);
    b.pass_warn("srt.reading-speed", max_cps <= 25.0,
        format!("fastest cue {max_cps:.0} chars/s"));
    let max_line = cues.iter()
        .flat_map(|c| c.text.lines().map(|l| l.chars().count()))
        .max().unwrap_or(0);
    b.pass_warn("srt.line-length", max_line <= 48, format!("longest line {max_line} chars"));
    let max_lines = cues.iter().map(|c| c.text.lines().count()).max().unwrap_or(0);
    b.pass_warn("srt.lines-per-cue", max_lines <= 2, format!("max {max_lines} lines per cue"));
    b.pass_fail("srt.no-empty-text", cues.iter().all(|c| !c.text.trim().is_empty()),
        "every cue has text");
    let max_gap = cues.windows(2)
        .map(|w| w[1].start_secs - w[0].end_secs).fold(0.0f64, f64::max);
    b.pass_warn("srt.max-gap", max_gap <= 10.0, format!("largest gap {max_gap:.2}s"));
    b.pass_fail("srt.ends-after-start", cues.iter().all(|c| c.end_secs > c.start_secs),
        "every cue ends after it starts");
    b.finish()
}

pub fn qc_probe(probe: &MediaProbe, expect_video: bool, expect_audio: bool) -> QcReport {
    let mut b = Builder::new("container");
    b.pass_fail("container.recognised", !probe.format.is_empty(),
        format!("format {}", probe.format));
    let dur = probe.duration_secs.unwrap_or(0.0);
    if expect_video || expect_audio {
        b.pass_warn("container.duration-positive", dur > 0.0, format!("duration {dur:.2}s"));
    } else {
        b.add("container.duration-positive", QcStatus::Warn, "still image; duration n/a");
    }
    let has_video = probe.track_kinds.iter().any(|k| k == "vide");
    let has_audio = probe.track_kinds.iter().any(|k| k == "soun");
    if expect_video {
        b.pass_fail("container.has-video-track", has_video,
            format!("tracks {:?}", probe.track_kinds));
    } else {
        b.pass_warn("container.has-video-track", true, "video not expected");
    }
    if expect_audio {
        b.pass_fail("container.has-audio-track", has_audio,
            format!("tracks {:?}", probe.track_kinds));
    } else {
        b.pass_warn("container.has-audio-track", true, "audio not expected");
    }
    let even = probe.width.map(|w| w % 2 == 0).unwrap_or(false)
        && probe.height.map(|h| h % 2 == 0).unwrap_or(false);
    if probe.width.is_some() {
        b.pass_warn("container.dimensions-even", even,
            format!("{:?}x{:?}", probe.width, probe.height));
    } else {
        b.add("container.dimensions-even", QcStatus::Warn, "no video dimensions in container");
    }
    let known = ["avc1", "hev1", "hvc1", "mp4v", "av01", "mp4a", "tx3g", "text",
                 "pcm_s16le", "png", "ppm", "srt "];
    b.pass_warn("container.codec-known",
        !probe.track_codecs.is_empty()
            && probe.track_codecs.iter().all(|c| known.contains(&c.as_str())),
        format!("codecs {:?}", probe.track_codecs));
    match probe.faststart {
        Some(true) => b.add("container.faststart", QcStatus::Pass, "moov before mdat"),
        Some(false) => b.add("container.faststart", QcStatus::Warn,
                             "moov after mdat; streaming needs a seek"),
        None => b.add("container.faststart", QcStatus::Warn, "not an mp4; faststart n/a"),
    }
    let bitrate_kbps = if dur > 0.0 { probe.file_bytes as f64 * 8.0 / dur / 1000.0 } else { 0.0 };
    if dur > 0.0 {
        b.pass_warn("container.bitrate-sane", (50.0..=50000.0).contains(&bitrate_kbps),
            format!("{bitrate_kbps:.0} kbps overall"));
    } else {
        b.add("container.bitrate-sane", QcStatus::Warn, "no duration; bitrate n/a");
    }
    b.pass_fail("container.size-positive", probe.file_bytes > 0,
        format!("{} bytes", probe.file_bytes));
    match &probe.major_brand {
        Some(brand) => b.pass_warn("container.brand-known",
            ["isom", "iso2", "mp42", "mp41", "avc1", "dash"].contains(&brand.as_str()),
            format!("major brand {brand}")),
        None => b.add("container.brand-known", QcStatus::Warn, "no ftyp brand (not mp4)"),
    }
    b.pass_warn("container.tracks-paired",
        probe.track_kinds.len() == probe.track_codecs.len(),
        format!("{} track kinds, {} codecs",
                probe.track_kinds.len(), probe.track_codecs.len()));
    b.pass_fail("container.probe-native", probe.engine.starts_with("native-rust"),
        probe.engine.clone());
    b.finish()
}

/// QC a media file's bytes through the native probe.
pub fn qc_media_bytes(data: &[u8], expect_video: bool, expect_audio: bool) -> QcReport {
    match probe_bytes(data) {
        Ok(probe) => qc_probe(&probe, expect_video, expect_audio),
        Err(e) => {
            let mut b = Builder::new("container");
            b.add("container.recognised", QcStatus::Fail, e);
            for id in QC_CATALOGUE.iter().filter(|i| i.starts_with("container.")
                                                   && **i != "container.recognised") {
                b.add(id, QcStatus::Fail, "container not recognised");
            }
            b.finish()
        }
    }
}

pub fn qc_project(project: &StudioProject) -> QcReport {
    let mut b = Builder::new("project");
    let valid = project.validate();
    b.pass_fail("project.valid", valid.is_ok(),
        valid.map(|_| "structural validation ok".to_string())
            .unwrap_or_else(|e| e.join("; ")));
    b.pass_fail("project.has-scenes", !project.scenes.is_empty(),
        format!("{} scenes", project.scenes.len()));
    let total = project.total_duration_secs();
    b.pass_warn("project.duration-in-range", (1.0..=3600.0).contains(&total),
        format!("planned {total:.1}s"));
    let narrated = project.scenes.iter()
        .filter(|s| !s.narration.trim().is_empty()).count();
    b.pass_warn("project.narration-present",
        !project.scenes.is_empty() && narrated == project.scenes.len(),
        format!("{narrated}/{} scenes narrated", project.scenes.len()));
    let longest_title = project.scenes.iter()
        .map(|s| s.title.chars().count()).max().unwrap_or(0);
    b.pass_warn("project.titles-short", longest_title <= 80,
        format!("longest title {longest_title} chars"));
    let mut titles: Vec<&str> = project.scenes.iter().map(|s| s.title.as_str()).collect();
    titles.sort_unstable();
    let dup = titles.windows(2).any(|w| w[0] == w[1] && !w[0].is_empty());
    b.pass_warn("project.no-duplicate-titles", !dup, "scene titles are distinct");
    b.pass_warn("project.transitions-fit",
        project.scenes.iter().all(|s| s.transition_in.duration_secs < s.duration_secs),
        "every transition fits inside its scene");
    b.pass_warn("project.voiceover-track",
        project.audio_tracks.iter().any(|t| format!("{:?}", t.kind) == "Voiceover"),
        format!("{} audio tracks", project.audio_tracks.len()));
    b.pass_warn("project.subtitle-track", !project.subtitle_tracks.is_empty(),
        format!("{} subtitle tracks", project.subtitle_tracks.len()));
    b.pass_warn("project.language-tag",
        (2..=8).contains(&project.language.len())
            && project.language.chars().all(|c| c.is_ascii_alphabetic() || c == '-'),
        format!("language {:?}", project.language));
    b.pass_warn("project.scene-durations-sane",
        project.scenes.iter().all(|s| (0.5..=120.0).contains(&s.duration_secs)),
        "scene durations within 0.5..120s");
    let resolvable = project.scenes.iter().all(|s| match &s.visual {
        VisualKind::Color { hex } => crate::studio_project::is_hex_color(hex),
        VisualKind::Image { path } | VisualKind::Video { path } =>
            std::path::Path::new(path).exists(),
    });
    b.pass_warn("project.visuals-resolvable", resolvable,
        "colour cards valid; image/video sources exist");
    b.finish()
}

pub fn qc_render_report(report: &RenderReport) -> QcReport {
    let mut b = Builder::new("render");
    b.pass_fail("render.output-mp4",
        report.output_path.to_ascii_lowercase().ends_with(".mp4"),
        report.output_path.clone());
    b.pass_fail("render.bytes-positive", report.output_bytes > 0,
        format!("{} bytes", report.output_bytes));
    let drift = (report.actual_duration_secs - report.planned_duration_secs).abs();
    b.pass_warn("render.duration-matches-plan",
        report.actual_duration_secs > 0.0 && drift <= 2.0,
        format!("planned {:.2}s actual {:.2}s",
                report.planned_duration_secs, report.actual_duration_secs));
    b.pass_fail("render.scenes-rendered", report.scenes_rendered > 0,
        format!("{} scenes", report.scenes_rendered));
    b.pass_warn("render.captions-present",
        report.captions_burned || report.soft_subtitle_track,
        format!("burned={} soft={}", report.captions_burned, report.soft_subtitle_track));
    b.pass_fail("render.voice-labelled", !report.voiceover_label.is_empty(),
        format!("{} (speech={})", report.voiceover_label, report.voiceover_is_speech));
    b.pass_warn("render.engine-labelled", report.ffmpeg_commands_run > 0,
        format!("ffmpeg engine ran {} commands (encode is engine-driven)",
                report.ffmpeg_commands_run));
    let scene_sum: f64 = report.scene_durations_secs.iter().sum();
    b.pass_warn("render.scene-durations-sum",
        report.actual_duration_secs <= 0.0
            || (scene_sum - report.actual_duration_secs).abs() <= 2.0,
        format!("scene sum {scene_sum:.2}s vs actual {:.2}s", report.actual_duration_secs));
    b.pass_warn("render.preset-known", preset_by_id(&report.preset_id).is_some(),
        format!("preset {}", report.preset_id));
    match &report.cue_quality {
        Some(q) => b.pass_warn("render.cue-quality", q.grade != "poor",
            format!("cue grade {} (max {:.0} cps)", q.grade, q.max_cps)),
        None => b.add("render.cue-quality", QcStatus::Warn, "no cue quality in report"),
    }
    b.pass_warn("render.music-labelled",
        report.music_label.is_empty() || report.music_duck.is_some(),
        if report.music_label.is_empty() { "no music".into() }
        else { report.music_label.clone() });
    b.pass_warn("render.caption-style-known",
        crate::studio_subtitle::caption_style_by_id(&report.caption_style_id).is_some()
            || report.caption_style_id.is_empty(),
        format!("caption style {:?}", report.caption_style_id));
    b.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio_render::apply_template_by_id;

    fn assert_catalogued(report: &QcReport) {
        let mut ids: Vec<&str> = report.checks.iter().map(|c| c.id.as_str()).collect();
        let before = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), before, "duplicate check ids in one report");
        for id in ids {
            assert!(QC_CATALOGUE.contains(&id), "uncatalogued check {id}");
        }
    }

    #[test]
    fn catalogue_is_large_and_unique() {
        assert!(qc_check_count() >= 70, "{}", qc_check_count());
        let mut ids = QC_CATALOGUE.to_vec();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), QC_CATALOGUE.len());
    }

    #[test]
    fn qc_audio_image_srt_project_reports() {
        let audio = PcmAudio::tone(440.0, 1.0, 48000);
        let r = qc_audio(&audio);
        assert_catalogued(&r);
        assert_eq!(r.checks.len(), 16);
        assert!(r.score > 50.0, "{}", r.score);

        let img = RgbImage::gradient(540, 960, &["102030", "e0f0ff"]);
        let r = qc_image(&img);
        assert_catalogued(&r);
        assert_eq!(r.checks.len(), 12);
        let blank = qc_image(&RgbImage::solid(64, 64, (0, 0, 0)));
        assert!(blank.failed >= 1, "blank image must fail not-blank");

        let good = qc_srt("1\n00:00:00,500 --> 00:00:02,500\nHello there\n\n\
                           2\n00:00:03,000 --> 00:00:05,000\nSecond cue here\n");
        assert_catalogued(&good);
        assert_eq!(good.checks.len(), 12);
        assert_eq!(good.failed, 0, "{:?}", good.checks);
        let bad = qc_srt("not subtitles");
        assert!(bad.failed >= 2);

        let project = apply_template_by_id(
            "explainer", "Demo", "en", "First point here.\n\nSecond point follows.").unwrap();
        let r = qc_project(&project);
        assert_catalogued(&r);
        assert_eq!(r.checks.len(), 12);
        assert_eq!(r.failed, 0, "{:?}", r.checks);
    }

    #[test]
    fn qc_container_and_merge() {
        let img = RgbImage::gradient(64, 64, &["102030", "ffffff"]);
        let r = qc_media_bytes(&img.to_png_bytes(), true, false);
        assert_catalogued(&r);
        assert_eq!(r.checks.len(), 12);
        let junk = qc_media_bytes(b"junk", true, true);
        assert_eq!(junk.checks.len(), 12);
        assert_eq!(junk.failed, 12);
        let merged = r.merge(qc_audio(&PcmAudio::tone(220.0, 0.5, 44100)));
        assert_eq!(merged.checks.len(), 28);
        assert_eq!(merged.passed + merged.warned + merged.failed, 28);
    }
}
