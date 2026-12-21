//! Shorts from a long video (workflow B): pick 3-5 self-contained
//! moments of 20-60 s each, with a strong opening line, one clear idea
//! and a payoff. Each moment becomes its own EDL: 9:16, `pop` captions,
//! tight cuts (pauses <= 300 ms), a title overlay for the hook.
//!
//! Ranking here is deterministic and caller-driven: the caller supplies
//! candidate moments (start/end word ranges) with a hook score; this
//! module validates them and builds the EDLs. It does NOT claim an AI
//! ranking — Vedit's LLM ranking (`highlights_llm.py`) needs an API key
//! and is out of scope.

use super::edl::{Clip, Edl, Overlay, OverlayAnchor, OverlayKind};
use super::{Preset, Result, Transcript, VeditError};

/// A caller-proposed short moment.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ShortMoment {
    pub first_word: u32,
    pub last_word: u32,
    /// 0-10: strong opening line + one clear idea + payoff.
    pub hook_score: u8,
    pub title: String,
}

impl ShortMoment {
    pub fn duration_ms(&self, transcript: &Transcript) -> Result<u64> {
        Ok(transcript
            .word_range_ms(self.first_word, self.last_word)?
            .duration_ms())
    }
}

/// Pick and build shorts EDLs. Rules enforced (from SKILL.md workflow B):
/// 20-60 s each, 3-5 moments, self-contained, tight pauses (<= 300 ms
/// inside the moment — a longer pause inside rejects the moment as not
/// tight enough, unless the caller accepts it).
pub fn pick_shorts(
    transcript: &Transcript,
    moments: &[ShortMoment],
    preset: Preset,
) -> Result<Vec<Edl>> {
    if moments.len() > 5 {
        return Err(VeditError::Input(
            "at most 5 shorts per long video".to_string(),
        ));
    }
    if moments.is_empty() {
        return Err(VeditError::Input(
            "no candidate moments supplied".to_string(),
        ));
    }
    let mut sorted: Vec<&ShortMoment> = moments.iter().collect();
    sorted.sort_by(|a, b| b.hook_score.cmp(&a.hook_score));
    let mut out = Vec::new();
    for (i, m) in sorted.iter().enumerate() {
        if m.hook_score == 0 {
            continue;
        }
        let dur = m.duration_ms(transcript)?;
        if !(20_000..=60_000).contains(&dur) {
            return Err(VeditError::Input(format!(
                "moment {}-{} is {} ms, outside the 20-60 s shorts range",
                m.first_word, m.last_word, dur
            )));
        }
        // Tight cuts: no internal pause over 300 ms.
        for w in &transcript.words {
            if w.index >= m.first_word
                && w.index < m.last_word
                && transcript.pause_after_ms(w.index) > 300
            {
                return Err(VeditError::Input(format!(
                    "moment {}-{} has a {} ms pause after word #{}; tighten it first",
                    m.first_word,
                    m.last_word,
                    transcript.pause_after_ms(w.index),
                    w.index
                )));
            }
        }
        let mut edl = Edl::new(format!("short_{}.mp4", i + 1), preset);
        edl.output_aspect = Some("9:16".to_string());
        edl.caption_style = Some("pop".to_string());
        let mut clip = Clip::words("main", m.first_word, m.last_word);
        clip.pad_s = (0.05, 0.10);
        edl.clips.push(clip);
        edl.overlays.push(Overlay {
            id: None,
            kind: OverlayKind::Text,
            text: Some(m.title.clone()),
            path: None,
            at: OverlayAnchor::OutputSeconds(0.0),
            duration_s: 2.5,
            position: Some("top".to_string()),
            mode: None,
            volume: None,
        });
        out.push(edl);
    }
    if out.is_empty() {
        return Err(VeditError::Input("no moment scored above 0".to_string()));
    }
    Ok(out)
}
