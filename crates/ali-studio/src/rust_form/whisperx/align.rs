//! Forced phoneme alignment: the registry of language-specific alignment
//! models and the rules for when word-level timestamps may be trusted.
//!
//! Source of truth (read, never executed): `repo/whisperx/alignment.py`
//! at HEAD 8d8e43bf (v3.8.7rc1). WhisperX picks an alignment model per
//! language; if the language has no entry it raises
//! `ValueError("No default align-model")` and the caller must supply
//! `--align_model` explicitly.
//!
//! Two registries exist upstream:
//! - `DEFAULT_ALIGN_MODELS_TORCH` (torchaudio pipelines, picked first):
//!   exactly {en, fr, de, es, it}.
//! - `DEFAULT_ALIGN_MODELS_HF` (Hugging Face fallbacks, incl. ARM hosts
//!   without torchaudio wheels): ja, zh, nl, uk, pt, ar, cs, ru, pl, hu,
//!   fi, **fa**, el, tr, da, he, vi, ko, ur, te, hi, ca, ml, no, nn, sk,
//!   sl, hr, ro, eu, gl, ka, lv, tl, sv, id.
//!
//! The Persian entry is `jonatasgrosman/wav2vec2-large-xlsr-53-persian`.
//! It is a listing, not evidence: never downloaded, never run, never
//! hand-checked on real Persian speech in this VM. This form therefore
//! treats every alignment model as `verified: false` until a real test
//! records otherwise, and refuses fa word timings as `NotMeasured`.
//! The `--no_align` fallback (segment-level timing only) is always
//! available and is the honest default for fa today.

use super::{Segment, Word};
use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// Where an alignment model comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AlignSource {
    /// torchaudio pipeline checkpoint, picked first upstream.
    Torchaudio,
    /// Hugging Face fallback model.
    HuggingFace,
}

/// One alignment-model entry. `verified` means "this exact model was run
/// on real speech in this language and its word timings were hand-checked".
/// Nothing is verified in this VM: no model was ever downloaded here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlignModel {
    pub language: String,
    pub model: String,
    pub source: AlignSource,
    pub verified: bool,
}

/// The torchaudio-pipeline defaults (upstream `DEFAULT_ALIGN_MODELS_TORCH`).
pub const TORCHAUDIO_DEFAULTS: [(&str, &str); 5] = [
    ("en", "WAV2VEC2_ASR_BASE_960H"),
    ("fr", "VOXPOPULI_ASR_BASE_10K_FR"),
    ("de", "VOXPOPULI_ASR_BASE_10K_DE"),
    ("es", "VOXPOPULI_ASR_BASE_10K_ES"),
    ("it", "VOXPOPULI_ASR_BASE_10K_IT"),
];

/// The Hugging Face fallback table (upstream `DEFAULT_ALIGN_MODELS_HF`).
/// Persian is listed here — as a candidate, not as a verified model.
pub const HF_DEFAULTS: [(&str, &str); 36] = [
    ("ja", "jonatasgrosman/wav2vec2-large-xlsr-53-japanese"),
    ("zh", "jonatasgrosman/wav2vec2-large-xlsr-53-chinese-zh-cn"),
    ("nl", "jonatasgrosman/wav2vec2-large-xlsr-53-dutch"),
    ("uk", "Yehor/wav2vec2-xls-r-300m-uk-with-small-lm"),
    ("pt", "jonatasgrosman/wav2vec2-large-xlsr-53-portuguese"),
    ("ar", "jonatasgrosman/wav2vec2-large-xlsr-53-arabic"),
    ("cs", "comodoro/wav2vec2-xls-r-300m-cs-250"),
    ("ru", "jonatasgrosman/wav2vec2-large-xlsr-53-russian"),
    ("pl", "jonatasgrosman/wav2vec2-large-xlsr-53-polish"),
    ("hu", "jonatasgrosman/wav2vec2-large-xlsr-53-hungarian"),
    ("fi", "jonatasgrosman/wav2vec2-large-xlsr-53-finnish"),
    ("fa", "jonatasgrosman/wav2vec2-large-xlsr-53-persian"),
    ("el", "jonatasgrosman/wav2vec2-large-xlsr-53-greek"),
    ("tr", "mpoyraz/wav2vec2-xls-r-300m-cv7-turkish"),
    ("da", "saattrupdan/wav2vec2-xls-r-300m-ftspeech"),
    ("he", "imvladikon/wav2vec2-xls-r-300m-hebrew"),
    ("vi", "nguyenvulebinh/wav2vec2-base-vi-vlsp2020"),
    ("ko", "kresnik/wav2vec2-large-xlsr-korean"),
    ("ur", "kingabzpro/wav2vec2-large-xls-r-300m-Urdu"),
    ("te", "anuragshas/wav2vec2-large-xlsr-53-telugu"),
    ("hi", "theainerd/Wav2Vec2-large-xlsr-hindi"),
    ("ca", "softcatala/wav2vec2-large-xlsr-catala"),
    ("ml", "gvs/wav2vec2-large-xlsr-malayalam"),
    ("no", "NbAiLab/nb-wav2vec2-1b-bokmaal-v2"),
    ("nn", "NbAiLab/nb-wav2vec2-1b-nynorsk"),
    ("sk", "comodoro/wav2vec2-xls-r-300m-sk-cv8"),
    ("sl", "anton-l/wav2vec2-large-xlsr-53-slovenian"),
    ("hr", "classla/wav2vec2-xls-r-parlaspeech-hr"),
    ("ro", "gigant/romanian-wav2vec2"),
    ("eu", "stefan-it/wav2vec2-large-xlsr-53-basque"),
    ("gl", "ifrz/wav2vec2-large-xlsr-galician"),
    ("ka", "xsway/wav2vec2-large-xlsr-georgian"),
    ("lv", "jimregan/wav2vec2-large-xlsr-latvian-cv"),
    ("tl", "Khalsuu/filipino-wav2vec2-l-xls-r-300m-official"),
    ("sv", "KBLab/wav2vec2-large-voxrex-swedish"),
    ("id", "cahya/wav2vec2-large-xlsr-indonesian"),
];

/// Resolve the default alignment model for a language, torchaudio first
/// then Hugging Face — the same order WhisperX uses. `None` means the
/// language has no default at all (upstream raises ValueError there).
pub fn resolve_align_model(language: &str) -> Option<AlignModel> {
    for (lang, model) in TORCHAUDIO_DEFAULTS {
        if lang == language {
            return Some(AlignModel {
                language: language.to_string(),
                model: model.to_string(),
                source: AlignSource::Torchaudio,
                verified: false,
            });
        }
    }
    for (lang, model) in HF_DEFAULTS {
        if lang == language {
            return Some(AlignModel {
                language: language.to_string(),
                model: model.to_string(),
                source: AlignSource::HuggingFace,
                verified: false,
            });
        }
    }
    None
}

/// Whether a language has any default alignment model at all.
pub fn has_default_align_model(language: &str) -> bool {
    resolve_align_model(language).is_some()
}

/// A caller-supplied local alignment model. The path must be given by the
/// caller; this form never downloads a model. `verified` may only be set
/// to true by a real test on real speech in that language, recorded with
/// evidence — it is never true by default.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LocalAlignModel {
    pub language: String,
    pub model_path: String,
    pub verified: bool,
}

impl LocalAlignModel {
    pub fn new(language: &str, model_path: &str) -> Self {
        LocalAlignModel { language: language.to_string(), model_path: model_path.to_string(), verified: false }
    }
}

/// Attach caller-supplied word timings to a segment, validating them
/// against the segment bounds. This is the alignment step in Rust form:
/// timings are never invented here — they must come from a real alignment
/// pass (model output) supplied by the caller.
///
/// Rules:
/// - The segment must already carry one word per timing (same count, same
///   order); mismatched counts are `Input`, never silently re-split.
/// - Every word timing must lie inside the segment and be ordered;
///   out-of-range or overlapping timings are `Input`.
/// - If the model is not verified for the segment's language, the result
///   is `NotMeasured` — the timings are recorded as *claimed*, not trusted.
///   Persian is the live case: the HF candidate exists but is unverified,
///   so fa word timings are refused until a real Persian test passes.
/// - Words whose text contains characters the alignment dictionary cannot
///   represent (upstream limitation, e.g. "2014." or "£13.60") are left
///   untimed rather than guessed.
pub fn align_segment(
    segment: &Segment,
    words: &[Word],
    model: &LocalAlignModel,
) -> Result<Segment> {
    if model.language != segment.language {
        return Err(DriverError::Input(format!(
            "alignment model language {:?} does not match segment language {:?}",
            model.language, segment.language
        )));
    }
    if model.model_path.is_empty() {
        return Err(DriverError::MissingTool(
            "alignment model path is empty; this form never downloads a model".to_string(),
        ));
    }
    if words.is_empty() {
        return Err(DriverError::Input("alignment needs at least one word".to_string()));
    }
    // Words must be exactly the segment's words, in order.
    let seg_words: Vec<&str> = segment.text.split_whitespace().collect();
    if words.len() != seg_words.len() {
        return Err(DriverError::Input(format!(
            "word count mismatch: segment has {} words, {} timings supplied",
            seg_words.len(),
            words.len()
        )));
    }
    for (w, expected) in words.iter().zip(seg_words.iter()) {
        if w.text != *expected {
            return Err(DriverError::Input(format!(
                "word {:?} does not match segment word {:?} at the same position",
                w.text, expected
            )));
        }
    }
    let mut prev_end = segment.start_ms;
    for w in words {
        match (w.start_ms, w.end_ms) {
            (Some(s), Some(e)) => {
                if s < segment.start_ms || e > segment.end_ms || e <= s || s < prev_end {
                    return Err(DriverError::Input(format!(
                        "word timing {s}..{e} ms is outside the segment or out of order"
                    )));
                }
                prev_end = e;
            }
            // Untimable word (characters outside the alignment dictionary):
            // left untimed, never guessed.
            (None, None) => {}
            _ => {
                return Err(DriverError::Input(
                    "word timing must have both start and end, or neither".to_string(),
                ))
            }
        }
    }
    if !model.verified {
        return Err(DriverError::NotMeasured(
            "alignment model is not verified for this language on real speech; word timings are NotMeasured (a listing is not a measurement)".to_string(),
        ));
    }
    let mut out = segment.clone();
    out.words = words.to_vec();
    Ok(out)
}

/// The `--no_align` fallback: segment-level timing only. Every word is
/// present but untimed, so downstream consumers must treat the whole
/// segment as `timing: "rough"`.
pub fn no_align(segment: &Segment) -> Segment {
    let mut out = segment.clone();
    out.words = segment.text.split_whitespace().map(Word::new).collect();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::Segment;

    #[test]
    fn torchaudio_defaults_are_exactly_five() {
        for lang in ["en", "fr", "de", "es", "it"] {
            let m = resolve_align_model(lang).expect("default");
            assert_eq!(m.source, AlignSource::Torchaudio);
            assert!(!m.verified);
        }
    }

    #[test]
    fn persian_has_hf_candidate_but_is_unverified() {
        let m = resolve_align_model("fa").expect("fa entry exists in HF table");
        assert_eq!(m.source, AlignSource::HuggingFace);
        assert_eq!(m.model, "jonatasgrosman/wav2vec2-large-xlsr-53-persian");
        assert!(!m.verified, "a listing is not a measurement");
    }

    #[test]
    fn unknown_language_has_no_default() {
        assert!(resolve_align_model("xx").is_none());
        assert!(!has_default_align_model("xx"));
    }

    #[test]
    fn align_accepts_verified_model_with_valid_timings() {
        let seg = Segment::new(0, 2000, "hello world", "en").unwrap();
        let model = LocalAlignModel { language: "en".into(), model_path: "/models/en".into(), verified: true };
        let words = vec![Word::timed("hello", 100, 900), Word::timed("world", 1000, 1800)];
        let out = align_segment(&seg, &words, &model).unwrap();
        assert_eq!(out.timing(), "word");
    }

    #[test]
    fn align_refuses_unverified_model_as_not_measured() {
        let seg = Segment::new(0, 2000, "\u{633}\u{644}\u{627}\u{645} \u{62f}\u{646}\u{6cc}\u{627}", "fa").unwrap();
        let model = LocalAlignModel::new("fa", "/models/fa");
        let words = vec![Word::timed("\u{633}\u{644}\u{627}\u{645}", 100, 900), Word::timed("\u{62f}\u{646}\u{6cc}\u{627}", 1000, 1800)];
        assert_eq!(align_segment(&seg, &words, &model).unwrap_err().mcp_kind(), "not_measured");
    }

    #[test]
    fn align_refuses_missing_model_path() {
        let seg = Segment::new(0, 2000, "hello world", "en").unwrap();
        let model = LocalAlignModel::new("en", "");
        let words = vec![Word::timed("hello", 100, 900), Word::timed("world", 1000, 1800)];
        assert_eq!(align_segment(&seg, &words, &model).unwrap_err().mcp_kind(), "missing_tool");
    }

    #[test]
    fn align_refuses_out_of_range_timing() {
        let seg = Segment::new(0, 2000, "hello world", "en").unwrap();
        let model = LocalAlignModel { language: "en".into(), model_path: "/models/en".into(), verified: true };
        let words = vec![Word::timed("hello", 100, 900), Word::timed("world", 1000, 2500)];
        assert_eq!(align_segment(&seg, &words, &model).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn align_refuses_word_count_mismatch() {
        let seg = Segment::new(0, 2000, "hello world", "en").unwrap();
        let model = LocalAlignModel { language: "en".into(), model_path: "/models/en".into(), verified: true };
        let words = vec![Word::timed("hello", 100, 900)];
        assert_eq!(align_segment(&seg, &words, &model).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn untimable_word_is_left_untimed_not_guessed() {
        let seg = Segment::new(0, 3000, "in 2014 done", "en").unwrap();
        let model = LocalAlignModel { language: "en".into(), model_path: "/models/en".into(), verified: true };
        let words = vec![
            Word::timed("in", 100, 400),
            Word::new("2014"),
            Word::timed("done", 2000, 2800),
        ];
        let out = align_segment(&seg, &words, &model).unwrap();
        assert!(!out.words[1].has_word_timing());
        assert_eq!(out.timing(), "rough");
    }

    #[test]
    fn no_align_gives_segment_level_only() {
        let seg = Segment::new(0, 2000, "hello world", "en").unwrap();
        let out = no_align(&seg);
        assert_eq!(out.words.len(), 2);
        assert_eq!(out.timing(), "rough");
        assert!(out.words.iter().all(|w| !w.has_word_timing()));
    }
}
