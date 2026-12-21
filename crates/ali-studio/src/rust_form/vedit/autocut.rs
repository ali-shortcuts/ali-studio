//! Autocut: draft an EDL from a transcript, the way Vedit's
//! `vedit autocut` does — remove dead air over the preset's max pause,
//! hard fillers, and flubbed takes (keeping the final take); alternate
//! punch-in zooms to hide jump cuts.

use super::edl::{Clip, Edl, Zoom};
use super::{Preset, Result, Transcript, VeditError};

/// Draft an EDL from one transcript. The transcript is caller-supplied;
/// transcribe itself is Unsupported (see lib.rs).
pub fn autocut(transcript: &Transcript, preset: Preset, output_path: &str) -> Result<Edl> {
    if transcript.words.is_empty() {
        return Err(VeditError::Input(
            "autocut needs a non-empty transcript".to_string(),
        ));
    }
    let max_pause = preset.max_pause_ms();
    let mut edl = Edl::new(output_path, preset);

    // Build kept word runs: a run breaks at a pause over max_pause, at a
    // hard filler (unless the preset keeps fillers), or at a flubbed take
    // (the first, repeated occurrence is dropped).
    let mut runs: Vec<(u32, u32)> = Vec::new();
    let mut run_start: Option<u32> = None;
    let mut prev: Option<u32> = None;

    for w in &transcript.words {
        let cut_here = w.hard_filler && !preset.keep_fillers();
        let flub = w.flubbed_take;
        if cut_here || flub {
            if let (Some(s), Some(p)) = (run_start, prev) {
                runs.push((s, p));
            }
            run_start = None;
            prev = None;
            continue;
        }
        if let Some(p) = prev {
            if transcript.pause_after_ms(p) > max_pause {
                runs.push((run_start.unwrap_or(p), p));
                run_start = None;
            }
        }
        if run_start.is_none() {
            run_start = Some(w.index);
        }
        prev = Some(w.index);
    }
    if let (Some(s), Some(p)) = (run_start, prev) {
        runs.push((s, p));
    }

    // One clip per run; alternate punch-in zooms (1.0 <-> 1.12) so jump
    // cuts are hidden, exactly as Vedit's --punchin does. Talking-head
    // presets punch in; tutorial does not (it hurts readability).
    let punch = !matches!(preset, Preset::Tutorial);
    for (i, (first, last)) in runs.into_iter().enumerate() {
        let mut clip = Clip::words("main", first, last);
        clip.pad_s = (0.10, 0.18);
        if punch && i % 2 == 1 {
            clip.zoom = Some(Zoom::Static(1.12));
            clip.punchin = true;
        }
        clip.note = Some(format!("autocut run {i}"));
        edl.clips.push(clip);
    }
    Ok(edl)
}

/// Tighten pauses inside an existing EDL's clips: any pause over the
/// preset max is already a clip boundary from autocut; this helper
/// reports how many seconds of dead air a transcript holds, for the
/// publish summary ("before/after length").
pub fn dead_air_ms(transcript: &Transcript, max_pause_ms: u64) -> u64 {
    transcript
        .pauses_after_ms
        .iter()
        .map(|p| p.saturating_sub(max_pause_ms))
        .sum()
}
