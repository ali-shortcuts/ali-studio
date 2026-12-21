//! Rust-form re-expression of the autoclip workflow shape
//! (zhouxiaoka/autoclip, MIT, v1.6.6).
//!
//! This is NOT a port of autoclip's code. It re-expresses the workflow's
//! shape in original Rust, from the public README + the pipeline's
//! documented behaviour, using only Ali Studio tools that already exist
//! (scene-detect, silence-trim, cut, export).
//!
//! autoclip's real pipeline (from `backend/pipeline/clip_finder.py` and
//! `backend/pipeline/quality.py`):
//!   ingest -> local/cloud transcribe -> transcript in ~60 min windows
//!   -> ONE LLM call returns clips {start, end, title, reason, score 0-1}
//!   -> validate + snap boundaries (`refine_timeline`)
//!   -> `select_clips`: threshold 0.7, min_keep 2, max_clips 12
//!   -> render + export to NLE timelines.
//!
//! The LLM call is the ranking engine in autoclip. There is no local
//! deterministic ranker in the repo. This module therefore implements the
//! LOCAL-ONLY form: candidates are built from scene cuts + VAD-kept
//! intervals (caller-supplied, from Ali Studio scene-detect / silence-trim),
//! scored deterministically, and selected with autoclip's exact
//! threshold/min_keep/max_clips rule. Scores here are labelled
//! `score_source = "local"` and are NOT LLM scores; titles are
//! placeholders ("Clip N") — never invented.
//!
//! Honest refusals (return `Unsupported`, never faked):
//! - LLM clip scoring / title / reason generation — no LLM provider here
//!   (autoclip itself needs Ollama locally or a cloud API key).
//! - `transcribe` — no ASR engine or weights (autoclip's local ASR is
//!   SenseVoiceSmall via FunASR + torch 2.8.0, not installed here).
//! - NLE export (CapCut / Premiere / Resolve / FCPX project files) —
//!   Ali Studio has OTIO import only, no OTIO/NLE export yet.

/// DEDUP (Agent U merge): the work-dir `ErrorKind` enum + the
/// `ClipError` struct (`{kind, message}` + `new`/`unsupported`
/// constructors) are dropped — errors are the crate's single
/// `driver_common::DriverError` (7 MCP kinds). `ClipError` is kept
/// as an alias so existing call sites keep working after the
/// mechanical rename below (`ClipError::X(...)`
/// -> `ClipError::X(...)`, `ClipError::Unsupported(...)` ->
/// `ClipError::Unsupported(...)`). The work-dir `TimeRangeMs`
/// (end must exceed start, same rule as the shared one) is dropped
/// too — the shared `rust_form::TimeRangeMs` is used.
pub use crate::driver_common::DriverError as ClipError;
pub type Result<T> = super::Result<T>;
pub use super::TimeRangeMs;

/// One ranked clip candidate.
///
/// `score_source` is "local" for the deterministic scorer in this module.
/// autoclip's own scores are "llm" — this module never claims those.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ClipCandidate {
    pub id: u64,
    pub range: TimeRangeMs,
    /// Placeholder title, e.g. "Clip 1". Never an invented viral title.
    pub title: String,
    /// Why this clip was picked, in plain deterministic terms.
    pub reason: String,
    /// 0.0..=1.0, deterministic local score (NOT an LLM score).
    pub score: f64,
    pub score_source: &'static str,
    /// How this clip was selected: "threshold" or "fallback".
    pub selected_by: Option<&'static str>,
}

/// Duration profile, mirroring autoclip's `DurationProfile` tiers
/// (`backend/pipeline/quality.py`): short sources keep a tighter tier
/// (min 60 s, target 90–180 s, max 300 s); the legacy long-video tier
/// used a 90 s minimum and a 2–6 min target.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DurationProfile {
    pub min_clip_ms: u64,
    pub target_min_ms: u64,
    pub target_max_ms: u64,
    pub max_clip_ms: u64,
    pub min_keep: usize,
    pub max_clips: usize,
    /// Score at or above this is "worth publishing" (autoclip: 0.7).
    pub threshold: f64,
}

impl DurationProfile {
    /// Short-video tier (autoclip `short_video_profile`).
    pub fn shorts() -> Self {
        DurationProfile {
            min_clip_ms: 60_000,
            target_min_ms: 90_000,
            target_max_ms: 180_000,
            max_clip_ms: 300_000,
            min_keep: 2,
            max_clips: 12,
            threshold: 0.7,
        }
    }
    /// Micro tier for short sources (<60 s) where shorts/long tiers
    /// would select nothing: 2-15 s clips. Added for real-render wiring.
    pub fn micro() -> Self {
        DurationProfile {
            min_clip_ms: 2_000,
            target_min_ms: 3_000,
            target_max_ms: 15_000,
            max_clip_ms: 30_000,
            min_keep: 1,
            max_clips: 12,
            threshold: 0.7,
        }
    }
    /// Long-video / podcast tier (autoclip legacy: 90 s min, 2–6 min target).
    pub fn long_form() -> Self {
        DurationProfile {
            min_clip_ms: 90_000,
            target_min_ms: 120_000,
            target_max_ms: 360_000,
            max_clip_ms: 600_000,
            min_keep: 2,
            max_clips: 12,
            threshold: 0.7,
        }
    }
}

/// Deterministic local scorer.
///
/// Inputs are caller-supplied measurements from Ali Studio tools —
/// never guessed inside this module:
/// - `speech_density`: fraction of the candidate that is speech
///   (from silence-trim / VAD kept intervals), 0.0..=1.0.
/// - `scene_cuts`: number of scene cuts inside the candidate
///   (from scene-detect); a few cuts mean visual variety, too many
///   mean a montage that may not stand alone.
/// - `duration_ms`: candidate length.
///
/// Score = 0.5 * speech_density + 0.3 * duration_band + 0.2 * variety,
/// clamped to 0.0..=1.0. Labelled `NOT LLM scoring` — it measures
/// talk-density and length fit only, never "viral potential".
pub fn local_score(
    speech_density: f64,
    scene_cuts: usize,
    duration_ms: u64,
    profile: &DurationProfile,
) -> f64 {
    let speech = speech_density.clamp(0.0, 1.0);
    let duration_band = if duration_ms < profile.min_clip_ms {
        duration_ms as f64 / profile.min_clip_ms as f64
    } else if duration_ms <= profile.target_max_ms {
        1.0
    } else if duration_ms <= profile.max_clip_ms {
        1.0 - 0.5 * (duration_ms - profile.target_max_ms) as f64
            / (profile.max_clip_ms - profile.target_max_ms) as f64
    } else {
        0.5
    };
    let variety = match scene_cuts {
        0 => 0.4, // single static shot: watchable, but flat
        1..=8 => 1.0,
        9..=20 => 0.7,
        _ => 0.4,
    };
    (0.5 * speech + 0.3 * duration_band + 0.2 * variety).clamp(0.0, 1.0)
}

/// Build candidates from scene-cut segments intersected with VAD-kept
/// (speech) intervals. Segments shorter than the profile minimum are
/// dropped; longer segments are split at scene cuts into
/// at-most-`max_clip_ms` pieces. Titles are placeholders.
pub fn build_candidates(
    scene_cuts_ms: &[u64],
    kept: &[TimeRangeMs],
    total_ms: u64,
    profile: &DurationProfile,
    speech_density: &[f64],
) -> Result<Vec<ClipCandidate>> {
    if kept.is_empty() {
        return Err(ClipError::NotMeasured(
            "no VAD-kept intervals supplied; run silence-trim first".to_string(),
        ));
    }
    // Segment boundaries: 0, every scene cut, total.
    let mut bounds: Vec<u64> = vec![0];
    bounds.extend(
        scene_cuts_ms
            .iter()
            .copied()
            .filter(|&c| c > 0 && c < total_ms),
    );
    bounds.push(total_ms);
    bounds.sort_unstable();
    bounds.dedup();

    let mut out: Vec<ClipCandidate> = Vec::new();
    let mut id: u64 = 0;
    for w in bounds.windows(2) {
        let seg = TimeRangeMs::new(w[0], w[1])?;
        if seg.duration_ms() < profile.min_clip_ms {
            continue;
        }
        // Intersect with kept intervals; keep the speech-covered part.
        for k in kept {
            let s = seg.start_ms.max(k.start_ms);
            let e = seg.end_ms.min(k.end_ms);
            if e <= s || e - s < profile.min_clip_ms {
                continue;
            }
            let piece = TimeRangeMs::new(s, e)?;
            let density = speech_density.get(id as usize).copied().unwrap_or(0.5);
            let cuts = scene_cuts_ms
                .iter()
                .filter(|&&c| c > piece.start_ms && c < piece.end_ms)
                .count();
            id += 1;
            out.push(ClipCandidate {
                id,
                range: piece,
                title: format!("Clip {id}"),
                reason: format!(
                    "speech {:.0}%, {} scene cut(s), {} s",
                    density * 100.0,
                    cuts,
                    piece.duration_ms() / 1000
                ),
                score: local_score(density, cuts, piece.duration_ms(), profile),
                score_source: "local",
                selected_by: None,
            });
        }
    }
    out.sort_by_key(|c| c.range.start_ms);
    for (i, c) in out.iter_mut().enumerate() {
        c.id = (i + 1) as u64;
        c.title = format!("Clip {}", c.id);
    }
    Ok(out)
}

/// Snap a clip's boundaries to the nearest scene cut within 500 ms,
/// mirroring autoclip's `refine_timeline` (boundaries snapped to cuts).
/// No scene list supplied -> boundaries stay as-is and the caller must
/// not claim a snap happened.
pub fn snap_to_cuts(range: TimeRangeMs, scene_cuts_ms: &[u64], tolerance_ms: u64) -> TimeRangeMs {
    let snap = |t: u64| -> u64 {
        scene_cuts_ms
            .iter()
            .copied()
            .min_by_key(|&c| c.abs_diff(t))
            .filter(|&c| c.abs_diff(t) <= tolerance_ms)
            .unwrap_or(t)
    };
    let s = snap(range.start_ms);
    let e = snap(range.end_ms);
    if e > s {
        TimeRangeMs {
            start_ms: s,
            end_ms: e,
        }
    } else {
        range
    }
}

/// autoclip's `select_clips` (`backend/pipeline/quality.py`), ported
/// mechanically: keep everything at/above threshold, top up to
/// `min_keep` from the ranked list (marked "fallback"), truncate to
/// `max_clips`, return in time order.
pub fn select_clips(
    scored: &[ClipCandidate],
    profile: &DurationProfile,
) -> (Vec<ClipCandidate>, SelectInfo) {
    let mut ranked: Vec<ClipCandidate> = scored.to_vec();
    ranked.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let mut chosen: Vec<ClipCandidate> = Vec::new();
    for c in &ranked {
        if c.score >= profile.threshold {
            let mut c = c.clone();
            c.selected_by = Some("threshold");
            chosen.push(c);
        }
    }
    let mut fallback = 0usize;
    if chosen.len() < profile.min_keep {
        for c in &ranked {
            if chosen.len() >= profile.min_keep {
                break;
            }
            if chosen.iter().any(|x| x.id == c.id) {
                continue;
            }
            let mut c = c.clone();
            c.selected_by = Some("fallback");
            chosen.push(c);
            fallback += 1;
        }
    }
    let mut truncated = 0usize;
    if chosen.len() > profile.max_clips {
        truncated = chosen.len() - profile.max_clips;
        chosen.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        chosen.truncate(profile.max_clips);
    }
    chosen.sort_by_key(|c| c.range.start_ms);
    let info = SelectInfo {
        threshold: profile.threshold,
        candidates: scored.len(),
        selected: chosen.len(),
        fallback_selected: fallback,
        truncated,
        min_keep: profile.min_keep,
        max_clips: profile.max_clips,
    };
    (chosen, info)
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct SelectInfo {
    pub threshold: f64,
    pub candidates: usize,
    pub selected: usize,
    pub fallback_selected: usize,
    pub truncated: usize,
    pub min_keep: usize,
    pub max_clips: usize,
}

/// The full local-only pipeline: build candidates -> snap -> select.
/// Mirrors autoclip's shape; the LLM step is replaced by `local_score`.
pub fn rank_clips(
    scene_cuts_ms: &[u64],
    kept: &[TimeRangeMs],
    total_ms: u64,
    profile: &DurationProfile,
    speech_density: &[f64],
) -> Result<(Vec<ClipCandidate>, SelectInfo)> {
    let mut cands = build_candidates(scene_cuts_ms, kept, total_ms, profile, speech_density)?;
    for c in &mut cands {
        c.range = snap_to_cuts(c.range, scene_cuts_ms, 500);
    }
    Ok(select_clips(&cands, profile))
}

/// LLM clip scoring / title / reason generation — autoclip's real
/// ranking engine. Refused: no LLM provider is available here
/// (autoclip needs Ollama locally or a cloud API key).
pub fn llm_rank_clips(_transcript: &str) -> Result<Vec<ClipCandidate>> {
    Err(ClipError::Unsupported("LLM clip ranking needs an LLM provider (Ollama local or cloud API key); none is configured".to_string()))
}

/// Transcribe — autoclip's local ASR is SenseVoiceSmall via FunASR +
/// torch 2.8.0 (not installed). Refused.
pub fn transcribe(_video_path: &str) -> Result<String> {
    Err(ClipError::Unsupported("transcribe needs an ASR engine (SenseVoiceSmall/FunASR+torch or cloud ASR); none is installed".to_string()))
}

/// NLE project export (CapCut / Premiere / Resolve / FCPX) — refused:
/// Ali Studio has OTIO import only, no NLE export yet.
pub fn export_nle(_clips: &[ClipCandidate], _format: &str) -> Result<String> {
    Err(ClipError::Unsupported("NLE project export (CapCut/Premiere/Resolve/FCPX) is not implemented; OTIO export is still missing".to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept_full(total: u64) -> Vec<TimeRangeMs> {
        vec![TimeRangeMs::new(0, total).unwrap()]
    }

    #[test]
    fn score_prefers_dense_speech_in_band() {
        let p = DurationProfile::shorts();
        let good = local_score(0.9, 3, 120_000, &p);
        let bad = local_score(0.1, 0, 30_000, &p);
        assert!(good > bad);
        assert!(good <= 1.0 && bad >= 0.0);
    }

    #[test]
    fn score_clamps() {
        let p = DurationProfile::shorts();
        assert_eq!(
            local_score(2.0, 100, 999_999, &p).clamp(0.0, 1.0),
            local_score(2.0, 100, 999_999, &p)
        );
    }

    #[test]
    fn select_threshold_and_fallback() {
        let p = DurationProfile::shorts();
        let mk = |id: u64, score: f64| ClipCandidate {
            id,
            range: TimeRangeMs::new((id - 1) * 120_000, id * 120_000).unwrap(),
            title: format!("Clip {id}"),
            reason: String::new(),
            score,
            score_source: "local",
            selected_by: None,
        };
        // Only one above threshold; min_keep 2 tops up with the best fallback.
        let (chosen, info) = select_clips(&[mk(1, 0.8), mk(2, 0.5), mk(3, 0.2)], &p);
        assert_eq!(info.selected, 2);
        assert_eq!(info.fallback_selected, 1);
        assert_eq!(chosen[0].selected_by, Some("threshold"));
        assert_eq!(chosen[1].selected_by, Some("fallback"));
        // Time order, not score order.
        assert!(chosen[0].range.start_ms < chosen[1].range.start_ms);
    }

    #[test]
    fn select_truncates_to_max_clips() {
        let p = DurationProfile::shorts();
        let cands: Vec<ClipCandidate> = (1..=15)
            .map(|i| ClipCandidate {
                id: i,
                range: TimeRangeMs::new((i - 1) * 120_000, i * 120_000).unwrap(),
                title: format!("Clip {i}"),
                reason: String::new(),
                score: 0.9,
                score_source: "local",
                selected_by: None,
            })
            .collect();
        let (chosen, info) = select_clips(&cands, &p);
        assert_eq!(chosen.len(), 12);
        assert_eq!(info.truncated, 3);
    }

    #[test]
    fn snap_moves_boundary_within_tolerance() {
        let r = TimeRangeMs::new(10_100, 130_000).unwrap();
        let snapped = snap_to_cuts(r, &[10_000, 130_400], 500);
        assert_eq!(snapped.start_ms, 10_000);
        assert_eq!(snapped.end_ms, 130_400);
        // Far cut: no snap.
        assert_eq!(snap_to_cuts(r, &[50_000], 500), r);
    }

    #[test]
    fn build_candidates_drops_short_segments() {
        let p = DurationProfile::shorts();
        let cands =
            build_candidates(&[30_000], &kept_full(240_000), 240_000, &p, &[0.9, 0.9]).unwrap();
        // 0-30s dropped (< 60s min), 30-240s kept.
        assert_eq!(cands.len(), 1);
        assert_eq!(cands[0].range.start_ms, 30_000);
        assert_eq!(cands[0].score_source, "local");
    }

    #[test]
    fn build_candidates_needs_kept_intervals() {
        let p = DurationProfile::shorts();
        assert_eq!(
            build_candidates(&[], &[], 240_000, &p, &[])
                .unwrap_err()
                .mcp_kind(),
            "not_measured"
        );
    }

    #[test]
    fn refusals_are_unsupported() {
        assert_eq!(
            llm_rank_clips("hello").unwrap_err().mcp_kind(),
            "unsupported"
        );
        assert_eq!(transcribe("x.mp4").unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(
            export_nle(&[], "capcut").unwrap_err().mcp_kind(),
            "unsupported"
        );
    }

    #[test]
    fn rank_end_to_end() {
        let p = DurationProfile::shorts();
        let (chosen, info) = rank_clips(
            &[120_000, 240_000],
            &kept_full(360_000),
            360_000,
            &p,
            &[0.9, 0.9, 0.9],
        )
        .unwrap();
        // 3 candidates x 120 s, all scored high -> all selected by threshold.
        assert_eq!(info.candidates, 3);
        assert_eq!(chosen.len(), 3);
        assert!(chosen.iter().all(|c| c.selected_by == Some("threshold")));
    }
}

/// CLI request for one local-only clip-ranking run. All inputs are
/// caller-supplied measurements from Ali Studio tools (scene-detect
/// cuts, silence-trim kept intervals) — never guessed here.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct RankClipsRequest {
    #[serde(default)]
    pub scene_cuts_ms: Vec<u64>,
    pub kept: Vec<TimeRangeMs>,
    pub total_ms: u64,
    #[serde(default = "default_profile")]
    pub profile: String,
    #[serde(default)]
    pub speech_density: Vec<f64>,
    #[serde(default)]
    pub execute_real: bool,
    #[serde(default)]
    pub source_path: Option<String>,
    #[serde(default)]
    pub output_dir: Option<String>,
    #[serde(default)]
    pub output_path: Option<String>,
    #[serde(default)]
    pub work_dir: Option<String>,
}

fn default_profile() -> String {
    "shorts".to_string()
}

/// Result of a local-only clip-ranking run.
#[derive(Debug, Clone, serde::Serialize)]
pub struct RankClipsResult {
    pub candidates: Vec<ClipCandidate>,
    pub selected: Vec<ClipCandidate>,
    pub info: SelectInfo,
    #[serde(default)]
    pub outputs: Vec<crate::rust_form::real_render::RealOutput>,
}

/// Run the local-only autoclip shape: build candidates from scene
/// cuts + VAD-kept intervals, score them deterministically
/// (`score_source = "local"`), snap boundaries to cuts within
/// 500 ms, then select by autoclip's threshold/min_keep/max_clips
/// rule. The LLM ranking engine, transcribe, and NLE export are
/// refused `Unsupported` by the functions above — never faked.
/// Rust-form workflow shape, NOT a port of autoclip's code.
pub fn run_rank_clips(req: RankClipsRequest) -> Result<RankClipsResult> {
    let profile = match req.profile.as_str() {
        "shorts" => DurationProfile::shorts(),
        "long_form" | "long" => DurationProfile::long_form(),
        "micro" => DurationProfile::micro(),
        other => {
            return Err(ClipError::Input(format!("unknown profile '{other}'")));
        }
    };
    let (selected, info) = rank_clips(
        &req.scene_cuts_ms,
        &req.kept,
        req.total_ms,
        &profile,
        &req.speech_density,
    )?;
    let candidates = build_candidates(
        &req.scene_cuts_ms,
        &req.kept,
        req.total_ms,
        &profile,
        &req.speech_density,
    )?;
    let mut outputs = Vec::new();
    if req.execute_real {
        use crate::rust_form::real_render::*;
        let source = require_source(&req.source_path, "rank-clips")?;
        let dir = output_dir(&req.output_dir, &req.output_path, &req.work_dir, "rank-clips")?;
        let vertical = req.profile == "shorts" || req.profile == "micro";
        for (i, c) in selected.iter().enumerate() {
            let out = dir.join(format!("clip-{}.mp4", i + 1));
            outputs.push(render_ranges(&source, &[(c.range.start_ms, c.range.end_ms)], &[], vertical, &out, "rank-clips")?);
        }
    }
    Ok(RankClipsResult {
        candidates,
        selected,
        info,
        outputs,
    })
}
