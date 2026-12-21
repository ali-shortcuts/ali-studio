//! claude-eyes wrapper (Agent AA, round 8).
//!
//! Rust-form workflow shape only — NOT a port of moritzkremb/claude-eyes'
//! code (MIT, v0.2.0): a local video indexer that turns a video into
//! evidence an agent can read — contact sheets, word-timed transcript,
//! on-screen text, cuts, loudness/colour — then lets the agent navigate
//! (skim, search, zoom) and measure the video's "editing DNA" against a
//! reference. Built from the README and SKILL.md summaries only; nothing
//! from the repo was run, installed, built, or sourced here, and no Eyes
//! code, text, or asset was copied into this module.
//!
//! DEDUP at merge: the work dir's own `ErrorKind` / `EyesError`,
//! `Word` and `TimeRangeMs` were dropped for the crate's single
//! `driver_common::DriverError` and the shared `rust_form::Word` /
//! `rust_form::TimeRangeMs`. The shared `Word` carries the extra
//! `is_filler` / `is_restart` / `is_repeat` flags (serde defaults,
//! false) — harmless here. The shared `TimeRangeMs::new` requires
//! end > start; Eyes' own allowed end == start, but no call site
//! relied on an empty range. Eyes' point-containment `contains(t)`
//! maps onto the shared `contains_ms(t)`.
//!
//! Honest refusals (never faked):
//! - `transcribe()` — Unsupported: no Whisper/whisper.cpp weights here.
//! - `ocr()` — Unsupported: no OCR engine (Apple Vision / RapidOCR).
//! - URL indexing — Unsupported: downloading needs yt-dlp, which is
//!   invoke-only pending legal review in Ali Studio.
//! - Any claim about a measurement with no caller-supplied data —
//!   `NotMeasured`, never invented.

pub mod dna;
pub mod index;
pub mod navigate;

use crate::rust_form::{Result, Word};
use dna::{compare, compute_dna, split_captions, EditingDna, MetricVerdict};
use index::{SoundColor, TextSpan, VideoIndex};
use navigate::SearchHit;

/// Format milliseconds as `m:ss.s` (Eyes' display format).
pub fn fmt_ms(ms: u64) -> String {
    let total_s = ms as f64 / 1000.0;
    let m = (total_s / 60.0).floor() as u64;
    let s = total_s - m as f64 * 60.0;
    format!("{m}:{s:04.1}")
}

/// One eyes-index run: load a local file -> build the five tracks from
/// caller-supplied measurements (scene scores, words said, words shown,
/// sound + colour) -> optional search -> editing DNA -> optional
/// reference-vs-candidate comparison.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct EyesIndexRequest {
    pub id: String,
    pub path: String,
    pub duration_ms: u64,
    /// Per-frame picture-change scores (t_ms, score) for `pick_cuts`.
    pub scene_scores: Vec<(u64, f64)>,
    /// Words said (caller-supplied transcript; transcribe is refused).
    pub words_said: Vec<Word>,
    /// Words shown (on-screen text spans; OCR is refused).
    pub words_shown: Vec<TextSpan>,
    pub sound_color: SoundColor,
    /// Optional search query (words said AND words shown).
    #[serde(default)]
    pub query: Option<String>,
    /// Optional reference DNA to compare this video against.
    #[serde(default)]
    pub reference_dna: Option<EditingDna>,
    /// Round 4: real render stays refused (named blocker in
    /// the run fn); default false = plan only.
    #[serde(default)]
    pub execute_real: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct EyesIndexResult {
    pub id: String,
    pub indexed: bool,
    pub shots: Vec<index::Shot>,
    pub shot_count: usize,
    pub frame_samples: usize,
    #[serde(default)]
    pub search_hits: Option<Vec<SearchHit>>,
    pub dna: EditingDna,
    #[serde(default)]
    pub comparison: Option<Vec<MetricVerdict>>,
}

pub fn run_eyes_index(req: EyesIndexRequest) -> Result<EyesIndexResult> {
    // Round 4: execute_real refused with named blocker.
    crate::rust_form::real_render::refuse_blocked(
        "eyes-index", req.execute_real,
        "analysis/index output only; transcribe/OCR need weights (none downloaded), no video render to execute")?;
    let mut video = VideoIndex::new(&req.id);
    video.load_local(&req.path, req.duration_ms)?;
    video.index(
        &req.scene_scores,
        req.words_said.clone(),
        req.words_shown.clone(),
        req.sound_color.clone(),
    )?;
    let search_hits = match &req.query {
        Some(q) => Some(navigate::search_video(&video, q)?),
        None => None,
    };
    let (captions, _overlays) = split_captions(&video.words_shown, &video.words_said);
    let sound = video
        .sound_color
        .clone()
        .expect("index() always sets sound_color");
    let dna = compute_dna(
        &video.shots,
        &captions,
        &video.words_said,
        video.duration_ms,
        sound.loudness_lufs,
    )?;
    let comparison = req.reference_dna.as_ref().map(|r| compare(r, &dna));
    Ok(EyesIndexResult {
        id: req.id,
        indexed: video.is_indexed(),
        shot_count: video.shots.len(),
        frame_samples: video.frames.len(),
        shots: video.shots.clone(),
        search_hits,
        dna,
        comparison,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;
    use crate::rust_form::TimeRangeMs;

    fn sample_request() -> EyesIndexRequest {
        EyesIndexRequest {
            execute_real: false,
            id: "draft-06".to_string(),
            path: "draft-06.mp4".to_string(),
            duration_ms: 60_000,
            scene_scores: vec![
                (0, 0.01),
                (2000, 0.9),
                (5000, 0.01),
                (9000, 0.01),
            ],
            words_said: vec![
                Word::new(15_000, 15_400, "pick").unwrap(),
                Word::new(15_400, 15_500, "a").unwrap(),
                Word::new(15_500, 16_100, "Playbook").unwrap(),
            ],
            words_shown: vec![TextSpan {
                text: "02 Prompt or Playbook".into(),
                range: TimeRangeMs::new(49_000, 52_000).unwrap(),
                centre: (0.5, 0.5),
            }],
            sound_color: SoundColor {
                loudness_lufs: -16.0,
                silences: vec![TimeRangeMs::new(8000, 8500).unwrap()],
                beat_bpm: Some(120.0),
                palette: vec!["#1a1a1a".into()],
            },
            query: Some("playbook".to_string()),
            reference_dna: None,
        }
    }

    #[test]
    fn eyes_index_delivers_shots_search_and_dna() {
        let r = run_eyes_index(sample_request()).unwrap();
        assert!(r.indexed);
        assert_eq!(r.shot_count, 2);
        assert_eq!(r.frame_samples, 240); // 60 s at 4 fps
        let hits = r.search_hits.unwrap();
        assert_eq!(hits.len(), 2); // one said, one shown
        assert_eq!(hits[0].t_ms, 15_500);
        // 60 s video, 1 cut -> 1 cut per minute; 3 words -> 3 wpm.
        assert!((r.dna.cuts_per_minute - 1.0).abs() < 0.01);
        assert!((r.dna.words_per_minute - 3.0).abs() < 0.01);
        assert_eq!(r.dna.loudness_lufs, -16.0);
    }

    #[test]
    fn eyes_index_url_is_refused() {
        let mut req = sample_request();
        req.path = "https://youtube.com/watch?v=abc".to_string();
        assert_eq!(
            run_eyes_index(req).unwrap_err().mcp_kind(),
            "unsupported"
        );
    }

    #[test]
    fn eyes_index_transcribe_and_ocr_stay_refused() {
        let mut video = VideoIndex::new("x");
        video.load_local("x.mp4", 10_000).unwrap();
        assert_eq!(
            video.transcribe().unwrap_err().mcp_kind(),
            "unsupported"
        );
        assert_eq!(video.ocr().unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn eyes_index_comparison_reports_verdicts() {
        let mut req = sample_request();
        req.reference_dna = Some(EditingDna {
            cuts_per_minute: 1.0,
            median_shot_ms: 30_000.0,
            shots_under_1s_pct: 0.0,
            cuts_first_3s: 1,
            words_per_caption: 4.0,
            caps_pct: 0.0,
            words_per_minute: 3.0,
            loudness_lufs: -16.0,
        });
        let r = run_eyes_index(req).unwrap();
        let verdicts = r.comparison.unwrap();
        assert_eq!(verdicts.len(), 7);
        let cpm = verdicts
            .iter()
            .find(|v| v.name == "cuts_per_minute")
            .unwrap();
        assert_eq!(cpm.verdict, dna::Verdict::Match);
    }

    #[test]
    fn fmt_ms_examples() {
        assert_eq!(fmt_ms(0), "0:00.0");
        assert_eq!(fmt_ms(62_400), "1:02.4");
        assert_eq!(fmt_ms(90_000), "1:30.0");
    }
}
