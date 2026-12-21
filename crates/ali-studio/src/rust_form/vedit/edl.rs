//! The edit decision list (EDL) — Vedit's plain-JSON edit format,
//! re-expressed as Rust types. Field meanings follow references/edl.md:
//! sources (main + synced/unsynced), output, clips (word ranges or
//! in/out seconds), overlays anchored to output seconds / a word / a
//! clip / a source time, captions, audio, colour, brand kit.

use super::{Preset, Result, Transcript, VeditError};
use crate::rust_form::TimeRangeMs;

/// How a clip fills a different output aspect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum Fit {
    #[default]
    Crop,
    Blur,
    Pad,
}

/// Static punch-in zoom, or an animated Ken Burns push-in.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Zoom {
    Static(f64),
    Animated {
        from: f64,
        to: f64,
        focus_from: Option<(f64, f64)>,
        focus_to: Option<(f64, f64)>,
    },
}

/// Where an overlay is anchored in the edit.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum OverlayAnchor {
    /// Seconds in the output timeline.
    OutputSeconds(f64),
    /// When this word is spoken in the edit (skipped if the word was cut).
    VeditWord { source: String, index: u32 },
    /// Seconds into clip N of the output.
    Clip { clip: usize, t: f64 },
    /// Source time, mapped through the edit.
    Source { source: String, t: f64 },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum OverlayKind {
    Text,
    Video,
    Image,
    Audio,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Overlay {
    #[serde(default)]
    pub id: Option<String>,
    pub kind: OverlayKind,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    pub at: OverlayAnchor,
    #[serde(default)]
    pub duration_s: f64,
    #[serde(default)]
    pub position: Option<String>,
    /// "full" or "pip" for video/image overlays.
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub volume: Option<f64>,
}

/// One clip in the EDL. Either `words` (word numbers in the transcript)
/// or an `in`/`out` range in source seconds — never both.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Clip {
    pub src: String,
    pub words: Option<(u32, u32)>,
    pub range_s: Option<(f64, f64)>,
    /// Still-image duration in seconds (photos as sources).
    pub duration_s: Option<f64>,
    /// `[before, after]` padding in seconds around a word clip.
    pub pad_s: (f64, f64),
    pub speed: f64,
    pub zoom: Option<Zoom>,
    /// Vedit's autocut jump-cut zoom (kept only as far as the source has
    /// pixels to spare); a chosen zoom is kept as-is.
    pub punchin: bool,
    /// Crop window centre (0-1) when the output aspect differs.
    /// `"auto"` (face detection) is NOT supported here: no face driver.
    pub crop_x: Option<f64>,
    pub crop_y: Option<f64>,
    pub fit: Option<Fit>,
    pub mute: bool,
    pub volume: Option<f64>,
    pub fade_in_s: f64,
    pub fade_out_s: f64,
    pub captions: bool,
    pub note: Option<String>,
}

impl Default for Clip {
    fn default() -> Self {
        Self {
            src: "main".to_string(),
            words: None,
            range_s: None,
            duration_s: None,
            pad_s: (0.10, 0.18),
            speed: 1.0,
            zoom: None,
            punchin: false,
            crop_x: None,
            crop_y: None,
            fit: None,
            mute: false,
            volume: None,
            fade_in_s: 0.0,
            fade_out_s: 0.0,
            captions: true,
            note: None,
        }
    }
}

impl Clip {
    pub fn words(src: impl Into<String>, first: u32, last: u32) -> Self {
        Self {
            src: src.into(),
            words: Some((first, last)),
            ..Default::default()
        }
    }
    pub fn range(src: impl Into<String>, in_s: f64, out_s: f64) -> Self {
        Self {
            src: src.into(),
            range_s: Some((in_s, out_s)),
            ..Default::default()
        }
    }

    /// Resolve this clip to a source time range using the transcript.
    /// VeditWord clips resolve through word timings; range clips are direct.
    pub fn source_range_ms(&self, transcripts: &[Transcript]) -> Result<TimeRangeMs> {
        match (self.words, self.range_s, self.duration_s) {
            (Some((first, last)), None, None) => {
                let t = transcripts
                    .iter()
                    .find(|t| t.source == self.src)
                    .ok_or_else(|| {
                        VeditError::Input(format!("no transcript for source '{}'", self.src))
                    })?;
                let mut r = t.word_range_ms(first, last)?;
                // Pad, clamped at 0, never overlapping neighbour words is
                // the caller's job at EDL build time; here we just pad.
                let before = (self.pad_s.0 * 1000.0) as u64;
                let after = (self.pad_s.1 * 1000.0) as u64;
                r.start_ms = r.start_ms.saturating_sub(before);
                r.end_ms += after;
                Ok(r)
            }
            (None, Some((in_s, out_s)), None) => {
                if out_s <= in_s {
                    return Err(VeditError::Input("clip out <= in".to_string()));
                }
                TimeRangeMs::new((in_s * 1000.0) as u64, (out_s * 1000.0) as u64)
            }
            (None, None, Some(d)) => TimeRangeMs::new(0, (d * 1000.0) as u64),
            _ => Err(VeditError::Input(
                "clip must have exactly one of words / in-out / duration".to_string(),
            )),
        }
    }

    /// Output duration of this clip after speed is applied.
    pub fn output_duration_ms(&self, transcripts: &[Transcript]) -> Result<u64> {
        let src = self.source_range_ms(transcripts)?;
        if self.speed <= 0.0 || self.speed > 4.0 {
            return Err(VeditError::Input(format!(
                "speed {} out of Vedit range 0.25-4",
                self.speed
            )));
        }
        Ok((src.duration_ms() as f64 / self.speed) as u64)
    }

    /// `crop_x: "auto"` needs face detection, which does not exist here.
    pub fn validate(&self) -> Result<()> {
        if self.speed < 0.25 || self.speed > 4.0 {
            return Err(VeditError::Input(format!(
                "speed {} out of range 0.25-4",
                self.speed
            )));
        }
        if let Some(z) = &self.zoom {
            let (a, b) = match z {
                Zoom::Static(v) => (*v, *v),
                Zoom::Animated { from, to, .. } => (*from, *to),
            };
            if !(0.5..=4.0).contains(&a) || !(0.5..=4.0).contains(&b) {
                return Err(VeditError::Input("zoom out of range 0.5-4".to_string()));
            }
        }
        Ok(())
    }
}

/// Brand kit (brand.json): fonts, colours, logo, intro/outro, music, LUT,
/// spelling fixes. LUT and logo watermark render are refused downstream
/// (no colour driver / no overlay image driver yet) — the kit is data.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BrandKit {
    pub font: Option<String>,
    pub highlight: Option<String>,
    pub logo_path: Option<String>,
    pub intro_path: Option<String>,
    pub outro_path: Option<String>,
    pub music_path: Option<String>,
    pub music_volume: Option<f64>,
    pub lut_path: Option<String>,
    pub replace: Vec<(String, String)>,
}

/// The whole edit decision list.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct Edl {
    pub sources: Vec<(String, String)>,
    pub output_path: String,
    pub output_aspect: Option<String>,
    pub fps: u32,
    pub preset: Option<Preset>,
    pub clips: Vec<Clip>,
    pub overlays: Vec<Overlay>,
    pub caption_style: Option<String>,
    pub caption_max_words: u32,
    pub srt: bool,
    pub target_lufs: i32,
    pub chapters: Vec<(u32, String)>,
    pub brand: Option<BrandKit>,
}

impl Edl {
    pub fn new(output_path: impl Into<String>, preset: Preset) -> Self {
        Self {
            sources: vec![("main".to_string(), String::new())],
            output_path: output_path.into(),
            output_aspect: preset.aspect().map(|s| s.to_string()),
            fps: 30,
            preset: Some(preset),
            clips: Vec::new(),
            overlays: Vec::new(),
            caption_style: preset.caption_style().map(|s| s.to_string()),
            caption_max_words: 3,
            srt: true,
            target_lufs: preset.target_lufs(),
            chapters: Vec::new(),
            brand: None,
        }
    }

    /// Validate the whole EDL: every clip, every overlay anchor, and that
    /// no clip references an unknown source.
    pub fn validate(&self, transcripts: &[Transcript]) -> Result<()> {
        for clip in &self.clips {
            clip.validate()?;
            if !self.sources.iter().any(|(name, _)| name == &clip.src) {
                return Err(VeditError::Input(format!(
                    "clip references unknown source '{}'",
                    clip.src
                )));
            }
            clip.source_range_ms(transcripts)?;
        }
        for ov in &self.overlays {
            match &ov.at {
                OverlayAnchor::VeditWord { source, index } => {
                    let t = transcripts
                        .iter()
                        .find(|t| &t.source == source)
                        .ok_or_else(|| {
                            VeditError::Input(format!(
                                "overlay references unknown source '{source}'"
                            ))
                        })?;
                    if !t.words.iter().any(|w| w.index == *index) {
                        return Err(VeditError::Input(format!(
                            "overlay references missing word #{index} in '{source}'"
                        )));
                    }
                }
                OverlayAnchor::Clip { clip, .. } => {
                    if *clip >= self.clips.len() {
                        return Err(VeditError::Input(format!(
                            "overlay references missing clip {clip}"
                        )));
                    }
                }
                OverlayAnchor::Source { source, .. } => {
                    if !self.sources.iter().any(|(name, _)| name == source) {
                        return Err(VeditError::Input(format!(
                            "overlay references unknown source '{source}'"
                        )));
                    }
                }
                OverlayAnchor::OutputSeconds(_) => {}
            }
            if ov.kind == OverlayKind::Video || ov.kind == OverlayKind::Image {
                return Err(VeditError::Unsupported(
                    "video/image overlays (b-roll, PiP, logo) need an overlay image driver, not merged yet".to_string(),
                ));
            }
        }
        Ok(())
    }

    /// Total output duration in ms (sum of clip output durations).
    pub fn output_duration_ms(&self, transcripts: &[Transcript]) -> Result<u64> {
        let mut total = 0u64;
        for clip in &self.clips {
            total += clip.output_duration_ms(transcripts)?;
        }
        Ok(total)
    }
}
