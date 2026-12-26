//! Wave 19 deletion-gap fills (media/engines lane).
//!
//! Four fillable halves, all local and fixture-proven:
//!
//! 1. **Transcribe engine detection + model management, fail-closed.**
//!    whisper.cpp / faster-whisper are user-installed external
//!    engines with user-supplied models: never downloaded, never
//!    bundled, never invented. Detection validates the binary and
//!    the model (known-model registry, truncation floor, CT2
//!    directory shape) and refuses with a structured code when
//!    anything is missing or malformed. The native fallback is
//!    energy-VAD speech *segmentation* only — segments carry no
//!    text and are labelled `needs_transcription`; dialogue is
//!    never invented.
//! 2. **ffmpeg-skill caption / loudness / pipeline equivalents,
//!    vendored in Rust.** Word-timing caption grouping + QC,
//!    BS.1770-style K-weighted gated loudness measurement with a
//!    true-peak estimate and a peak-safe gain decision, and a
//!    typed pipeline executor over WAV + cues. These run natively
//!    with no ffmpeg; where ffmpeg loudnorm/libass would differ
//!    (exact R128 metering, caption rasterisation) the result is
//!    labelled an estimate / sidecar, never passed off as ffmpeg.
//! 3. **Editor interop export/import proof.** Parsers for the
//!    OTIO JSON, CMX3600 EDL, MLT XML, FCPXML and OBS scene JSON
//!    shapes this crate authors, plus a roundtrip proof
//!    (export -> import -> compare) with per-format timing error.
//!    Import is strict: unknown schemas and malformed documents
//!    refuse instead of guessing. No editor is launched; whether
//!    Resolve/Premiere/Shotcut accept a document stays unproven
//!    until opened in that editor.
//! 4. **Blender / Remotion / Resolve / OBS honest adapters.**
//!    Detection-only probes and document/plan adapters with
//!    explicit labels: Blender render unproven when absent (and
//!    never invoked by a probe), Remotion licence-gated plan-only,
//!    Resolve document adapter (OTIO/EDL, app not invoked), OBS
//!    scene-collection document (capture/streaming not claimed,
//!    no websocket token ever stored).

use crate::detect::find_on_path;
use crate::subtitles::Cue;
use crate::timeline::{
    edl_cmx3600, fcpxml, mlt_xml, obs_scene_json, otio_json, total_duration_s, Clip,
};
use crate::wav::Wav;
use crate::{EResult, EngineError};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn err(code: &str, message: impl Into<String>) -> EngineError {
    EngineError::new(code, message)
}

// =====================================================================
// 1. Transcribe detection / model management / native VAD fallback
// =====================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TranscribeEngine {
    WhisperCpp,
    FasterWhisper,
}

impl TranscribeEngine {
    pub fn id(self) -> &'static str {
        match self {
            TranscribeEngine::WhisperCpp => "transcribe-cpp",
            TranscribeEngine::FasterWhisper => "transcribe-fast",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            TranscribeEngine::WhisperCpp => {
                "external engine: user-installed whisper.cpp (never downloaded/bundled)"
            }
            TranscribeEngine::FasterWhisper => {
                "external engine: user-installed faster-whisper sidecar (never downloaded/bundled)"
            }
        }
    }
}

/// Known ggml model registry: name -> nominal size in bytes
/// (upstream published sizes, rounded). A file far below the
/// nominal size is treated as truncated/corrupt and refused;
/// quantized spellings (`-q5_0`, `-q8_0`, ...) use a lower floor.
pub const GGML_MODELS: &[(&str, u64)] = &[
    ("tiny", 77_700_000),
    ("tiny.en", 77_700_000),
    ("base", 147_900_000),
    ("base.en", 147_900_000),
    ("small", 487_600_000),
    ("small.en", 487_600_000),
    ("medium", 1_530_000_000),
    ("medium.en", 1_530_000_000),
    ("large-v1", 3_090_000_000),
    ("large-v2", 3_090_000_000),
    ("large-v3", 3_090_000_000),
    ("large-v3-turbo", 1_620_000_000),
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelVerdict {
    pub engine: TranscribeEngine,
    pub model_path: PathBuf,
    pub model_name: Option<String>,
    pub size_bytes: u64,
    pub ok: bool,
    /// Structured refusal code when `ok` is false.
    pub code: Option<String>,
    pub note: String,
}

fn is_regular_file(p: &Path) -> bool {
    std::fs::symlink_metadata(p)
        .map(|m| m.file_type().is_file())
        .unwrap_or(false)
}

/// Validate a whisper.cpp ggml model file. Filename must be
/// `ggml-<known>.bin` (quantized suffix allowed) unless the caller
/// attests a custom model, and the size must clear the truncation
/// floor for that model. Contents are never read beyond metadata:
/// no model is loaded, hashed into a claim, or downloaded.
pub fn validate_ggml_model(path: &Path, caller_attests_custom: bool) -> ModelVerdict {
    let base = ModelVerdict {
        engine: TranscribeEngine::WhisperCpp,
        model_path: path.to_path_buf(),
        model_name: None,
        size_bytes: 0,
        ok: false,
        code: None,
        note: String::new(),
    };
    let refuse = |mut v: ModelVerdict, code: &str, note: String| {
        v.code = Some(code.into());
        v.note = note;
        v
    };
    if !is_regular_file(path) {
        return refuse(
            base,
            "TRANSCRIBE_MODEL_MISSING",
            format!("ggml model file not found: {}", path.display()),
        );
    }
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let mut v = ModelVerdict { size_bytes: size, ..base };
    let file_name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let stem = file_name
        .strip_prefix("ggml-")
        .and_then(|s| s.strip_suffix(".bin"))
        .map(str::to_string);
    let Some(stem) = stem else {
        return refuse(
            v,
            "TRANSCRIBE_MODEL_NAME_INVALID",
            format!("expected ggml-<model>.bin, got {file_name}"),
        );
    };
    // Split a quantization suffix: base-q5_0 -> ("base", true).
    let (name, quantized) = match stem.rfind("-q") {
        Some(i) if stem[i + 2..].chars().next().is_some_and(|c| c.is_ascii_digit()) => {
            (stem[..i].to_string(), true)
        }
        _ => (stem.clone(), false),
    };
    v.model_name = Some(name.clone());
    match GGML_MODELS.iter().find(|(n, _)| *n == name) {
        Some((_, nominal)) => {
            let floor = if quantized { nominal / 4 } else { nominal / 2 };
            if size < floor {
                return refuse(
                    v,
                    "TRANSCRIBE_MODEL_TRUNCATED",
                    format!(
                        "ggml-{stem}.bin is {size} bytes, below the {floor}-byte floor for {name} (nominal {nominal}); refusing a likely truncated download"
                    ),
                );
            }
            v.ok = true;
            v.note = format!(
                "known model {name}{}; size plausible; weights are the user's, never downloaded or bundled",
                if quantized { " (quantized)" } else { "" }
            );
            v
        }
        None if caller_attests_custom => {
            if size < 1_000_000 {
                return refuse(
                    v,
                    "TRANSCRIBE_MODEL_TRUNCATED",
                    "custom ggml model under 1 MB; refusing".into(),
                );
            }
            v.ok = true;
            v.note = "caller-attested custom ggml model; name not in the known registry".into();
            v
        }
        None => refuse(
            v,
            "TRANSCRIBE_MODEL_UNKNOWN",
            format!(
                "ggml model '{name}' is not in the known registry ({}); pass caller attestation for a custom model",
                GGML_MODELS.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", ")
            ),
        ),
    }
}

/// Validate a faster-whisper (CTranslate2) model directory:
/// `model.bin` (non-trivial), parseable `config.json` object, and
/// a tokenizer/vocabulary file. Anything missing refuses.
pub fn validate_ct2_model_dir(path: &Path) -> ModelVerdict {
    let mut v = ModelVerdict {
        engine: TranscribeEngine::FasterWhisper,
        model_path: path.to_path_buf(),
        model_name: path.file_name().map(|n| n.to_string_lossy().to_string()),
        size_bytes: 0,
        ok: false,
        code: None,
        note: String::new(),
    };
    let refuse = |mut v: ModelVerdict, code: &str, note: String| {
        v.code = Some(code.into());
        v.note = note;
        v
    };
    if !path.is_dir() {
        return refuse(
            v,
            "TRANSCRIBE_MODEL_MISSING",
            format!("faster-whisper model directory not found: {}", path.display()),
        );
    }
    let model_bin = path.join("model.bin");
    if !is_regular_file(&model_bin) {
        return refuse(v, "TRANSCRIBE_MODEL_INVALID", "CT2 directory lacks model.bin".into());
    }
    v.size_bytes = std::fs::metadata(&model_bin).map(|m| m.len()).unwrap_or(0);
    if v.size_bytes < 1_000_000 {
        return refuse(
            v,
            "TRANSCRIBE_MODEL_TRUNCATED",
            "model.bin is under 1 MB; refusing a likely truncated model".into(),
        );
    }
    let config = path.join("config.json");
    let config_ok = std::fs::read_to_string(&config)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .is_some_and(|j| j.is_object());
    if !config_ok {
        return refuse(
            v,
            "TRANSCRIBE_MODEL_INVALID",
            "CT2 directory lacks a parseable config.json object".into(),
        );
    }
    if !is_regular_file(&path.join("tokenizer.json"))
        && !is_regular_file(&path.join("vocabulary.txt"))
        && !is_regular_file(&path.join("vocabulary.json"))
    {
        return refuse(
            v,
            "TRANSCRIBE_MODEL_INVALID",
            "CT2 directory lacks tokenizer.json / vocabulary.txt".into(),
        );
    }
    v.ok = true;
    v.note =
        "CT2 model directory shape valid; weights are the user's, never downloaded or bundled"
            .into();
    v
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscribeReadiness {
    pub engine: TranscribeEngine,
    pub engine_label: String,
    pub binary: Option<PathBuf>,
    pub binary_present: bool,
    pub model: Option<ModelVerdict>,
    /// True only when binary + model both validate. A ready plan
    /// is still an external-engine plan, not a native claim.
    pub ready: bool,
    pub code: Option<String>,
    pub note: String,
    /// The honest native fallback, always labelled.
    pub native_fallback: String,
}

pub const NATIVE_FALLBACK_LABEL: &str =
    "native fallback: energy-VAD speech segmentation + caller-supplied captions only; \
     NOT transcription — dialogue is never invented, segments are labelled needs_transcription";

/// Detect one transcribe engine from explicit candidate paths
/// (env/PATH resolution is the caller's; tests pass fixtures).
/// Fail-closed: missing binary, missing model, or an invalid
/// model each produce `ready=false` with a structured code.
pub fn detect_transcribe(
    engine: TranscribeEngine,
    binary: Option<&Path>,
    model: Option<&Path>,
    caller_attests_custom_model: bool,
) -> TranscribeReadiness {
    let binary_present = binary.is_some_and(is_regular_file);
    let model_verdict = model.map(|m| match engine {
        TranscribeEngine::WhisperCpp => validate_ggml_model(m, caller_attests_custom_model),
        TranscribeEngine::FasterWhisper => validate_ct2_model_dir(m),
    });
    let (ready, code, note) = if !binary_present {
        (
            false,
            Some("TRANSCRIBE_ENGINE_MISSING".to_string()),
            format!(
                "{} binary not found{}; install it yourself — it is never downloaded or bundled",
                engine.id(),
                binary.map(|b| format!(" at {}", b.display())).unwrap_or_default()
            ),
        )
    } else if model.is_none() {
        (
            false,
            Some("TRANSCRIBE_MODEL_MISSING".to_string()),
            "engine present but no model supplied; models are user-supplied, never downloaded"
                .into(),
        )
    } else if let Some(mv) = &model_verdict {
        if mv.ok {
            (
                true,
                None,
                "binary + model validate; execution is the external engine's, labelled as such"
                    .into(),
            )
        } else {
            (false, mv.code.clone(), mv.note.clone())
        }
    } else {
        (false, Some("TRANSCRIBE_MODEL_MISSING".into()), "no model".into())
    };
    TranscribeReadiness {
        engine,
        engine_label: engine.label().into(),
        binary: binary.map(Path::to_path_buf),
        binary_present,
        model: model_verdict,
        ready,
        code,
        note,
        native_fallback: NATIVE_FALLBACK_LABEL.into(),
    }
}

/// Environment/PATH detection using the established variable names
/// (`ALI_STUDIO_WHISPER_CPP`, `ALI_STUDIO_WHISPER_MODEL`,
/// `ALI_STUDIO_FW_SIDECAR`, `ALI_STUDIO_FW_MODEL`) plus PATH
/// lookup for `whisper-cli`. Detection only — nothing is run.
pub fn detect_transcribe_from_env() -> Vec<TranscribeReadiness> {
    let env_path = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let cpp_binary = env_path("ALI_STUDIO_WHISPER_CPP")
        .or_else(|| find_on_path("whisper-cli"))
        .or_else(|| find_on_path("whisper-cpp"));
    let cpp_model = env_path("ALI_STUDIO_WHISPER_MODEL");
    let fw_binary = env_path("ALI_STUDIO_FW_SIDECAR");
    let fw_model = env_path("ALI_STUDIO_FW_MODEL");
    vec![
        detect_transcribe(
            TranscribeEngine::WhisperCpp,
            cpp_binary.as_deref(),
            cpp_model.as_deref(),
            false,
        ),
        detect_transcribe(
            TranscribeEngine::FasterWhisper,
            fw_binary.as_deref(),
            fw_model.as_deref(),
            false,
        ),
    ]
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscribePlan {
    pub engine: TranscribeEngine,
    pub execution_label: String,
    /// Exact argv (no shell). Executing it is the external
    /// engine's work; this crate only plans and validates.
    pub argv: Vec<String>,
    pub output_srt: PathBuf,
    pub language: String,
    pub notes: Vec<String>,
}

fn valid_language(lang: &str) -> bool {
    if lang == "auto" {
        return true;
    }
    let mut parts = lang.split('-');
    let primary = parts.next().unwrap_or("");
    (2..=3).contains(&primary.len())
        && primary.chars().all(|c| c.is_ascii_lowercase())
        && parts.all(|p| (2..=8).contains(&p.len()) && p.chars().all(|c| c.is_ascii_alphabetic()))
}

/// Build an external-engine transcribe plan, or refuse
/// fail-closed. Language is validated (it reaches argv), the
/// input must exist, and fa/ps word timing is labelled unproven.
pub fn plan_transcribe(
    readiness: &TranscribeReadiness,
    input: &Path,
    output_srt: &Path,
    language: &str,
) -> EResult<TranscribePlan> {
    if !readiness.ready {
        return Err(err(
            readiness.code.as_deref().unwrap_or("TRANSCRIBE_NOT_READY"),
            format!("{} not ready: {}", readiness.engine.id(), readiness.note),
        ));
    }
    if !valid_language(language) {
        return Err(err("input", format!("invalid language tag: {language}")));
    }
    if !is_regular_file(input) {
        return Err(err("input", format!("transcribe input not found: {}", input.display())));
    }
    let binary = readiness.binary.clone().unwrap_or_default();
    let model = readiness
        .model
        .as_ref()
        .map(|m| m.model_path.clone())
        .unwrap_or_default();
    let mut notes = vec![
        readiness.engine_label.clone(),
        "plan only in this crate; running it is the external engine's work".into(),
    ];
    if matches!(language, "fa" | "ps" | "prs" | "pus") {
        notes.push(
            "fa/ps transcription quality and word timing are UNPROVEN until measured on real speech"
                .into(),
        );
    }
    let argv = match readiness.engine {
        TranscribeEngine::WhisperCpp => {
            // whisper-cli appends .srt to -of; pass the stem.
            let stem = output_srt.with_extension("");
            vec![
                binary.display().to_string(),
                "-m".into(),
                model.display().to_string(),
                "-f".into(),
                input.display().to_string(),
                "-l".into(),
                language.into(),
                "-osrt".into(),
                "-of".into(),
                stem.display().to_string(),
            ]
        }
        TranscribeEngine::FasterWhisper => {
            notes.push(
                "sidecar argv contract: <sidecar> <input> <model_dir> <output_srt> <language>"
                    .into(),
            );
            vec![
                binary.display().to_string(),
                input.display().to_string(),
                model.display().to_string(),
                output_srt.display().to_string(),
                language.into(),
            ]
        }
    };
    Ok(TranscribePlan {
        engine: readiness.engine,
        execution_label: readiness.engine_label.clone(),
        argv,
        output_srt: output_srt.to_path_buf(),
        language: language.into(),
        notes,
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpeechSegment {
    pub start_ms: u64,
    pub end_ms: u64,
    /// Always empty: the native fallback never invents dialogue.
    pub text: String,
    pub label: String,
}

/// Native energy-VAD segmentation over decoded WAV: 20 ms frames,
/// RMS threshold, gap merging, minimum speech, padding. This is
/// the honest native fallback when no transcribe engine/model is
/// installed — timing structure only, `needs_transcription`.
pub fn vad_segments(
    wav: &Wav,
    threshold_db: f64,
    min_speech_ms: u64,
    min_gap_ms: u64,
    pad_ms: u64,
) -> Vec<SpeechSegment> {
    if wav.sample_rate == 0 || wav.channels == 0 || wav.samples.is_empty() {
        return Vec::new();
    }
    let channels = wav.channels as usize;
    let frame_len = (wav.sample_rate as usize / 50).max(1); // 20 ms
    let frames = wav.samples.len() / channels;
    let mut active: Vec<bool> = Vec::new();
    let mut at = 0usize;
    while at < frames {
        let end = (at + frame_len).min(frames);
        let mut sum_sq = 0.0f64;
        let mut count = 0usize;
        for f in at..end {
            for c in 0..channels {
                let s = f64::from(wav.samples[f * channels + c]);
                sum_sq += s * s;
                count += 1;
            }
        }
        let rms = if count > 0 { (sum_sq / count as f64).sqrt() } else { 0.0 };
        let db = if rms > 0.0 { 20.0 * rms.log10() } else { -120.0 };
        active.push(db >= threshold_db);
        at = end;
    }
    // Runs of active frames, merged across short gaps.
    let frame_ms = 20u64;
    let mut runs: Vec<(u64, u64)> = Vec::new();
    let mut i = 0usize;
    while i < active.len() {
        if active[i] {
            let start = i;
            while i < active.len() && active[i] {
                i += 1;
            }
            runs.push((start as u64 * frame_ms, i as u64 * frame_ms));
        } else {
            i += 1;
        }
    }
    let mut merged: Vec<(u64, u64)> = Vec::new();
    for run in runs {
        match merged.last_mut() {
            Some(last) if run.0.saturating_sub(last.1) <= min_gap_ms => last.1 = run.1,
            _ => merged.push(run),
        }
    }
    let total_ms = (wav.duration_s() * 1000.0).round() as u64;
    merged
        .into_iter()
        .filter(|(s, e)| e - s >= min_speech_ms)
        .map(|(s, e)| SpeechSegment {
            start_ms: s.saturating_sub(pad_ms),
            end_ms: (e + pad_ms).min(total_ms.max(e)),
            text: String::new(),
            label: "needs_transcription (native VAD only; no dialogue invented)".into(),
        })
        .collect()
}

// =====================================================================
// 2. Native caption / loudness / pipeline equivalents (vendored Rust)
// =====================================================================

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WordTiming {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CaptionRules {
    pub max_chars_per_line: usize,
    pub max_lines: usize,
    pub max_cps: f64,
    pub min_cue_ms: u64,
    pub max_cue_ms: u64,
    pub gap_break_ms: u64,
}

impl Default for CaptionRules {
    fn default() -> Self {
        CaptionRules {
            max_chars_per_line: 42,
            max_lines: 2,
            max_cps: 20.0,
            min_cue_ms: 800,
            max_cue_ms: 7_000,
            gap_break_ms: 600,
        }
    }
}

fn wrap_lines(text: &str, max_chars: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        if current.is_empty() {
            current = word.to_string();
        } else if current.chars().count() + 1 + word.chars().count() <= max_chars {
            current.push(' ');
            current.push_str(word);
        } else {
            lines.push(std::mem::take(&mut current));
            current = word.to_string();
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// Group caller/engine word timings into display cues under
/// line/CPS/duration/gap rules. Text is carried verbatim (only
/// line reflow); unsorted or empty words refuse rather than
/// silently reordering someone's transcript.
pub fn group_words_into_cues(words: &[WordTiming], rules: CaptionRules) -> EResult<Vec<Cue>> {
    if rules.max_chars_per_line == 0 || rules.max_lines == 0 || rules.max_cps <= 0.0 {
        return Err(err("input", "caption rules must be positive"));
    }
    let mut cues: Vec<Cue> = Vec::new();
    let mut current: Vec<&WordTiming> = Vec::new();
    let flush = |current: &mut Vec<&WordTiming>, cues: &mut Vec<Cue>| {
        if current.is_empty() {
            return;
        }
        let text = current.iter().map(|w| w.text.trim()).collect::<Vec<_>>().join(" ");
        let start = current.first().unwrap().start_ms;
        let end = current
            .last()
            .unwrap()
            .end_ms
            .max(start + rules.min_cue_ms)
            .min(start + rules.max_cue_ms.max(rules.min_cue_ms));
        let lines = wrap_lines(&text, rules.max_chars_per_line);
        cues.push(Cue { start_ms: start, end_ms: end.max(start + 1), text: lines.join("\n") });
        current.clear();
    };
    let mut prev_end: Option<u64> = None;
    for word in words {
        if word.text.trim().is_empty() || word.end_ms <= word.start_ms {
            return Err(err("input", "word timing needs text and end_ms > start_ms"));
        }
        if let Some(prev) = prev_end {
            if word.start_ms < prev {
                return Err(err("input", "word timings must be sorted and non-overlapping"));
            }
        }
        prev_end = Some(word.end_ms);
        if !current.is_empty() {
            let start = current.first().unwrap().start_ms;
            let candidate: String = current
                .iter()
                .map(|w| w.text.trim())
                .chain(std::iter::once(word.text.trim()))
                .collect::<Vec<_>>()
                .join(" ");
            let lines = wrap_lines(&candidate, rules.max_chars_per_line);
            let duration_s = (word.end_ms - start) as f64 / 1000.0;
            let cps = candidate.chars().count() as f64 / duration_s.max(0.001);
            let gap = word.start_ms - current.last().unwrap().end_ms;
            if lines.len() > rules.max_lines
                || cps > rules.max_cps
                || word.end_ms - start > rules.max_cue_ms
                || gap >= rules.gap_break_ms
            {
                flush(&mut current, &mut cues);
            }
        }
        current.push(word);
    }
    flush(&mut current, &mut cues);
    Ok(cues)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CaptionQcFinding {
    pub cue_index: usize,
    pub code: String,
    pub detail: String,
}

/// Caption QC: overlap, CPS, line length/count, duration bounds.
/// Findings only — cue text is never rewritten by QC.
pub fn caption_qc(cues: &[Cue], rules: CaptionRules) -> Vec<CaptionQcFinding> {
    let mut out = Vec::new();
    for (i, cue) in cues.iter().enumerate() {
        let mut push = |code: &str, detail: String| {
            out.push(CaptionQcFinding { cue_index: i, code: code.into(), detail });
        };
        if cue.end_ms <= cue.start_ms {
            push("CUE_DURATION_INVALID", "end_ms <= start_ms".into());
            continue;
        }
        if i > 0 && cue.start_ms < cues[i - 1].end_ms {
            push("CUE_OVERLAP", format!("starts before previous cue ends ({})", cues[i - 1].end_ms));
        }
        let duration_s = (cue.end_ms - cue.start_ms) as f64 / 1000.0;
        let chars = cue.text.chars().filter(|c| *c != '\n').count();
        let cps = chars as f64 / duration_s;
        if cps > rules.max_cps {
            push("CUE_CPS_HIGH", format!("{cps:.1} cps > {:.1}", rules.max_cps));
        }
        let lines: Vec<&str> = cue.text.lines().collect();
        if lines.len() > rules.max_lines {
            push("CUE_TOO_MANY_LINES", format!("{} lines > {}", lines.len(), rules.max_lines));
        }
        for line in lines {
            if line.chars().count() > rules.max_chars_per_line {
                push(
                    "CUE_LINE_LONG",
                    format!("{} chars > {}", line.chars().count(), rules.max_chars_per_line),
                );
            }
        }
        if cue.end_ms - cue.start_ms < rules.min_cue_ms {
            push("CUE_TOO_SHORT", format!("{} ms < {} ms", cue.end_ms - cue.start_ms, rules.min_cue_ms));
        }
        if cue.end_ms - cue.start_ms > rules.max_cue_ms {
            push("CUE_TOO_LONG", format!("{} ms > {} ms", cue.end_ms - cue.start_ms, rules.max_cue_ms));
        }
    }
    out
}

// --- loudness (BS.1770-style, native estimate) ------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoudnessMeasure {
    /// Gated integrated loudness; `None` for silence/no gated block.
    pub integrated_lufs: Option<f64>,
    pub momentary_max_lufs: Option<f64>,
    /// 4x-interpolated true-peak estimate in dBTP.
    pub true_peak_dbtp: f64,
    pub sample_peak_dbfs: f64,
    pub gated_blocks: usize,
    pub total_blocks: usize,
    pub label: String,
}

pub const LOUDNESS_LABEL: &str =
    "native Rust BS.1770-style K-weighted gated estimate (48 kHz coefficients, linear resample \
     when needed, 4x true-peak estimate); ffmpeg loudnorm remains the reference meter when present";

struct Biquad {
    b: [f64; 3],
    a: [f64; 3],
    x: [f64; 2],
    y: [f64; 2],
}

impl Biquad {
    fn run(&mut self, input: f64) -> f64 {
        let out = self.b[0] * input + self.b[1] * self.x[0] + self.b[2] * self.x[1]
            - self.a[1] * self.y[0]
            - self.a[2] * self.y[1];
        self.x = [input, self.x[0]];
        self.y = [out, self.y[0]];
        out
    }
}

fn k_weighted_channel(samples: &[f64]) -> Vec<f64> {
    // Published BS.1770 pre-filter + RLB coefficients at 48 kHz.
    let mut shelf = Biquad {
        b: [1.535_124_859_586_97, -2.691_696_189_406_38, 1.198_392_810_852_85],
        a: [1.0, -1.690_659_293_182_41, 0.732_480_774_215_85],
        x: [0.0; 2],
        y: [0.0; 2],
    };
    let mut rlb = Biquad {
        b: [1.0, -2.0, 1.0],
        a: [1.0, -1.990_047_454_833_98, 0.990_072_250_366_21],
        x: [0.0; 2],
        y: [0.0; 2],
    };
    samples.iter().map(|s| rlb.run(shelf.run(*s))).collect()
}

fn true_peak_dbtp(wav: &Wav) -> (f64, f64) {
    let channels = (wav.channels as usize).max(1);
    let frames = wav.samples.len() / channels;
    let mut sample_peak = 0.0f64;
    let mut true_peak = 0.0f64;
    for c in 0..channels {
        let at = |f: i64| -> f64 {
            if f < 0 || f as usize >= frames {
                0.0
            } else {
                f64::from(wav.samples[f as usize * channels + c])
            }
        };
        for f in 0..frames as i64 {
            let p1 = at(f);
            sample_peak = sample_peak.max(p1.abs());
            true_peak = true_peak.max(p1.abs());
            // Catmull-Rom interpolation at 1/4, 1/2, 3/4.
            let (p0, p2, p3) = (at(f - 1), at(f + 1), at(f + 2));
            for t in [0.25f64, 0.5, 0.75] {
                let t2 = t * t;
                let t3 = t2 * t;
                let v = 0.5
                    * (2.0 * p1
                        + (-p0 + p2) * t
                        + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
                        + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3);
                true_peak = true_peak.max(v.abs());
            }
        }
    }
    let db = |v: f64| if v > 0.0 { 20.0 * v.log10() } else { -120.0 };
    (db(true_peak), db(sample_peak))
}

/// Native gated integrated loudness over decoded WAV (mono/stereo;
/// extra channels weighted 1.0 and labelled). 400 ms blocks,
/// 100 ms hop, absolute gate -70 LUFS, relative gate -10 LU.
pub fn measure_loudness(wav: &Wav) -> EResult<LoudnessMeasure> {
    if wav.sample_rate == 0 || wav.channels == 0 || wav.samples.is_empty() {
        return Err(err("input", "loudness needs non-empty WAV samples"));
    }
    let resampled;
    let wav48 = if wav.sample_rate == 48_000 {
        wav
    } else {
        resampled = crate::wav::resample_linear(wav, 48_000)?;
        &resampled
    };
    let channels = wav48.channels as usize;
    let frames = wav48.samples.len() / channels;
    let mut weighted: Vec<Vec<f64>> = Vec::new();
    for c in 0..channels {
        let raw: Vec<f64> = (0..frames)
            .map(|f| f64::from(wav48.samples[f * channels + c]))
            .collect();
        weighted.push(k_weighted_channel(&raw));
    }
    let block = 19_200usize; // 400 ms at 48 kHz
    let hop = 4_800usize; // 100 ms
    let mut block_energy: Vec<f64> = Vec::new();
    if frames >= block {
        let mut start = 0usize;
        while start + block <= frames {
            let mut sum = 0.0f64;
            for ch in &weighted {
                let mean_sq: f64 =
                    ch[start..start + block].iter().map(|s| s * s).sum::<f64>() / block as f64;
                sum += mean_sq; // channel weight 1.0 (L/R/mono)
            }
            block_energy.push(sum);
            start += hop;
        }
    } else {
        let mut sum = 0.0f64;
        for ch in &weighted {
            sum += ch.iter().map(|s| s * s).sum::<f64>() / frames.max(1) as f64;
        }
        block_energy.push(sum);
    }
    let loudness_of = |energy: f64| -0.691 + 10.0 * energy.max(1e-12).log10();
    let total_blocks = block_energy.len();
    let momentary_max = block_energy.iter().copied().reduce(f64::max).map(loudness_of);
    let abs_gated: Vec<f64> = block_energy
        .iter()
        .copied()
        .filter(|e| loudness_of(*e) > -70.0)
        .collect();
    let (integrated, gated_blocks) = if abs_gated.is_empty() {
        (None, 0)
    } else {
        let mean = abs_gated.iter().sum::<f64>() / abs_gated.len() as f64;
        let relative_gate = loudness_of(mean) - 10.0;
        let rel_gated: Vec<f64> = abs_gated
            .iter()
            .copied()
            .filter(|e| loudness_of(*e) > relative_gate)
            .collect();
        let chosen = if rel_gated.is_empty() { &abs_gated } else { &rel_gated };
        let mean = chosen.iter().sum::<f64>() / chosen.len() as f64;
        (Some(loudness_of(mean)), chosen.len())
    };
    let (tp, sp) = true_peak_dbtp(wav);
    Ok(LoudnessMeasure {
        integrated_lufs: integrated,
        momentary_max_lufs: momentary_max,
        true_peak_dbtp: tp,
        sample_peak_dbfs: sp,
        gated_blocks,
        total_blocks,
        label: LOUDNESS_LABEL.into(),
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoudnessNormalizeReport {
    pub before: LoudnessMeasure,
    pub after: LoudnessMeasure,
    pub target_lufs: f64,
    pub ceiling_dbtp: f64,
    pub applied_gain_db: f64,
    pub limited_by_peak: bool,
    pub reaches_target: bool,
    pub clipped_samples: usize,
    pub label: String,
}

/// Peak-safe linear loudness normalization, native: gain toward
/// the target, capped so the true-peak estimate stays under the
/// ceiling. When the cap binds, `reaches_target=false` is
/// reported instead of silently limiting/compressing (dynamic
/// loudnorm stays ffmpeg's labelled job).
pub fn normalize_loudness(
    wav: &Wav,
    target_lufs: f64,
    ceiling_dbtp: f64,
) -> EResult<(Wav, LoudnessNormalizeReport)> {
    if !(-40.0..=-5.0).contains(&target_lufs) || !(-12.0..=0.0).contains(&ceiling_dbtp) {
        return Err(err("input", "target_lufs must be -40..=-5 and ceiling_dbtp -12..=0"));
    }
    let before = measure_loudness(wav)?;
    let Some(integrated) = before.integrated_lufs else {
        return Err(err(
            "input",
            "silence has no gated loudness; refusing to normalize silence to a target",
        ));
    };
    let wanted = target_lufs - integrated;
    let peak_room = ceiling_dbtp - before.true_peak_dbtp;
    let applied = wanted.min(peak_room);
    let (out, clipped) = crate::wav::gain_db(wav, applied);
    let after = measure_loudness(&out)?;
    Ok((
        out,
        LoudnessNormalizeReport {
            reaches_target: after
                .integrated_lufs
                .is_some_and(|v| (v - target_lufs).abs() <= 0.5),
            limited_by_peak: applied < wanted - 1e-9,
            before,
            after,
            target_lufs,
            ceiling_dbtp,
            applied_gain_db: applied,
            clipped_samples: clipped,
            label: LOUDNESS_LABEL.into(),
        },
    ))
}

// --- typed native pipeline ---------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "kebab-case")]
pub enum PipelineStep {
    TrimSilence { threshold_db: f64 },
    LoudnessNormalize { target_lufs: f64, ceiling_dbtp: f64 },
    GainDb { db: f64 },
    Fade { fade_in_s: f64, fade_out_s: f64 },
    CaptionGroup { rules: CaptionRules },
    CaptionQc { rules: CaptionRules },
    /// Engine-labelled step: planned, never executed natively.
    CaptionBurnIn { style: String },
    Transcribe { engine: TranscribeEngine, language: String },
}

impl PipelineStep {
    pub fn execution_label(&self) -> &'static str {
        match self {
            PipelineStep::CaptionBurnIn { .. } => {
                "engine-driven (ffmpeg libass burn-in); planned only, not executed natively"
            }
            PipelineStep::Transcribe { .. } => {
                "external engine (user-installed whisper); planned only, dialogue never invented"
            }
            _ => "native Rust",
        }
    }
    fn name(&self) -> &'static str {
        match self {
            PipelineStep::TrimSilence { .. } => "trim-silence",
            PipelineStep::LoudnessNormalize { .. } => "loudness-normalize",
            PipelineStep::GainDb { .. } => "gain-db",
            PipelineStep::Fade { .. } => "fade",
            PipelineStep::CaptionGroup { .. } => "caption-group",
            PipelineStep::CaptionQc { .. } => "caption-qc",
            PipelineStep::CaptionBurnIn { .. } => "caption-burn-in",
            PipelineStep::Transcribe { .. } => "transcribe",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PipelineStepReport {
    pub step: String,
    pub execution_label: String,
    pub executed: bool,
    pub detail: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PipelineReport {
    pub steps: Vec<PipelineStepReport>,
    pub output_duration_s: f64,
    pub cue_count: usize,
    pub caption_findings: Vec<CaptionQcFinding>,
    pub label: String,
}

/// Validate a pipeline before running it: bounded length, caption
/// steps need words/cues, engine steps are allowed only as
/// labelled plans (they stop native execution claims, they do
/// not fake output).
pub fn validate_pipeline(steps: &[PipelineStep], has_words: bool, has_cues: bool) -> EResult<()> {
    if steps.is_empty() || steps.len() > 32 {
        return Err(err("input", "pipeline needs 1..=32 steps"));
    }
    for step in steps {
        match step {
            PipelineStep::CaptionGroup { .. } if !has_words => {
                return Err(err("input", "caption-group needs caller/engine word timings"));
            }
            PipelineStep::CaptionQc { .. } if !has_cues && !has_words => {
                return Err(err("input", "caption-qc needs cues or word timings"));
            }
            PipelineStep::Transcribe { language, .. } if !valid_language(language) => {
                return Err(err("input", format!("invalid language tag: {language}")));
            }
            _ => {}
        }
    }
    Ok(())
}

/// Execute the native steps of a pipeline over WAV + optional
/// word timings/cues. Engine steps are reported as planned-only
/// with `executed=false`; the pipeline never claims their output.
pub fn run_native_pipeline(
    wav: &Wav,
    words: &[WordTiming],
    cues: &[Cue],
    steps: &[PipelineStep],
) -> EResult<(Wav, Vec<Cue>, PipelineReport)> {
    validate_pipeline(steps, !words.is_empty(), !cues.is_empty())?;
    let mut audio = wav.clone();
    let mut out_cues: Vec<Cue> = cues.to_vec();
    let mut findings: Vec<CaptionQcFinding> = Vec::new();
    let mut reports: Vec<PipelineStepReport> = Vec::new();
    for step in steps {
        let (executed, detail) = match step {
            PipelineStep::TrimSilence { threshold_db } => {
                audio = crate::native_audio::trim_silence(&audio, *threshold_db)?;
                (true, json!({"duration_s": audio.duration_s()}))
            }
            PipelineStep::LoudnessNormalize { target_lufs, ceiling_dbtp } => {
                let (out, report) = normalize_loudness(&audio, *target_lufs, *ceiling_dbtp)?;
                audio = out;
                (true, serde_json::to_value(&report).unwrap_or(Value::Null))
            }
            PipelineStep::GainDb { db } => {
                if !(-60.0..=60.0).contains(db) {
                    return Err(err("input", "gain-db must be -60..=60"));
                }
                let (out, clipped) = crate::wav::gain_db(&audio, *db);
                audio = out;
                (true, json!({"clipped_samples": clipped}))
            }
            PipelineStep::Fade { fade_in_s, fade_out_s } => {
                audio = crate::wav::fade(&audio, *fade_in_s, *fade_out_s)?;
                (true, json!({"duration_s": audio.duration_s()}))
            }
            PipelineStep::CaptionGroup { rules } => {
                out_cues = group_words_into_cues(words, *rules)?;
                (true, json!({"cue_count": out_cues.len()}))
            }
            PipelineStep::CaptionQc { rules } => {
                if out_cues.is_empty() && !words.is_empty() {
                    out_cues = group_words_into_cues(words, *rules)?;
                }
                findings = caption_qc(&out_cues, *rules);
                (true, json!({"findings": findings.len()}))
            }
            PipelineStep::CaptionBurnIn { style } => (
                false,
                json!({"style": style, "note": "sidecar cues are the native output; burn-in is ffmpeg libass work"}),
            ),
            PipelineStep::Transcribe { engine, language } => (
                false,
                json!({"engine": engine.id(), "language": language,
                       "note": "use detect_transcribe/plan_transcribe; no transcript is produced natively"}),
            ),
        };
        reports.push(PipelineStepReport {
            step: step.name().into(),
            execution_label: step.execution_label().into(),
            executed,
            detail,
        });
    }
    let report = PipelineReport {
        output_duration_s: audio.duration_s(),
        cue_count: out_cues.len(),
        caption_findings: findings,
        steps: reports,
        label: "native pipeline: audio/caption steps executed in Rust; engine steps planned-only and labelled".into(),
    };
    Ok((audio, out_cues, report))
}

// =====================================================================
// 3. Editor interop import + roundtrip proof
// =====================================================================

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImportedTimeline {
    pub title: String,
    pub format: String,
    pub clips: Vec<Clip>,
    pub warnings: Vec<String>,
    pub label: String,
}

pub const INTEROP_LABEL: &str =
    "native Rust document import/export; no editor was launched — acceptance by Resolve/Premiere/Shotcut/OBS stays unproven until opened there";

fn rational_seconds(value: &Value) -> Option<f64> {
    let rate = value.get("rate")?.as_f64()?;
    let v = value.get("value")?.as_f64()?;
    if rate > 0.0 && v.is_finite() {
        Some(v / rate)
    } else {
        None
    }
}

/// Import an OTIO-shaped JSON document (the public schema names
/// this crate authors). Strict: Timeline.1 root, Track children,
/// Clip.2 entries with source_range + ExternalReference; gaps and
/// transitions are reported as warnings, never silently dropped
/// into fake clips; unknown schemas refuse.
pub fn parse_otio_json(doc: &Value) -> EResult<ImportedTimeline> {
    if doc.get("OTIO_SCHEMA").and_then(Value::as_str) != Some("Timeline.1") {
        return Err(err("input", "OTIO import: root OTIO_SCHEMA must be Timeline.1"));
    }
    let title = doc.get("name").and_then(Value::as_str).unwrap_or("").to_string();
    let tracks = doc
        .get("tracks")
        .and_then(|t| t.get("children"))
        .and_then(Value::as_array)
        .ok_or_else(|| err("input", "OTIO import: tracks.children missing"))?;
    let mut clips = Vec::new();
    let mut warnings = Vec::new();
    for track in tracks {
        if track.get("OTIO_SCHEMA").and_then(Value::as_str) != Some("Track.1") {
            return Err(err("input", "OTIO import: track OTIO_SCHEMA must be Track.1"));
        }
        let children = track
            .get("children")
            .and_then(Value::as_array)
            .ok_or_else(|| err("input", "OTIO import: track children missing"))?;
        for child in children {
            match child.get("OTIO_SCHEMA").and_then(Value::as_str) {
                Some("Clip.2") | Some("Clip.1") => {
                    let name = child.get("name").and_then(Value::as_str).unwrap_or("");
                    let range = child
                        .get("source_range")
                        .ok_or_else(|| err("input", "OTIO import: clip lacks source_range"))?;
                    let start = range
                        .get("start_time")
                        .and_then(rational_seconds)
                        .ok_or_else(|| err("input", "OTIO import: bad start_time"))?;
                    let duration = range
                        .get("duration")
                        .and_then(rational_seconds)
                        .ok_or_else(|| err("input", "OTIO import: bad duration"))?;
                    let source = child
                        .get("media_reference")
                        .and_then(|m| m.get("target_url"))
                        .and_then(Value::as_str)
                        .ok_or_else(|| err("input", "OTIO import: clip lacks media_reference.target_url"))?;
                    clips.push(Clip::new(name, source, start, start + duration)?);
                }
                Some(other) => warnings.push(format!(
                    "OTIO child {other} skipped (gap/transition/marker not modelled as a clip)"
                )),
                None => return Err(err("input", "OTIO import: child lacks OTIO_SCHEMA")),
            }
        }
    }
    if clips.is_empty() {
        return Err(err("input", "OTIO import: no clips found"));
    }
    Ok(ImportedTimeline {
        title,
        format: "otio".into(),
        clips,
        warnings,
        label: INTEROP_LABEL.into(),
    })
}

fn parse_timecode(tc: &str, fps: f64) -> Option<f64> {
    let parts: Vec<&str> = tc.trim().split(':').collect();
    if parts.len() != 4 {
        return None;
    }
    let n: Vec<f64> = parts.iter().map(|p| p.parse::<f64>().ok()).collect::<Option<_>>()?;
    if n[1] >= 60.0 || n[2] >= 60.0 || n[3] >= fps.ceil() {
        return None;
    }
    Some(n[0] * 3600.0 + n[1] * 60.0 + n[2] + n[3] / fps)
}

/// Import a CMX3600 EDL. Event lines with cut (`C`) or dissolve/
/// wipe (`D`/`W` + duration) edits; `* FROM CLIP NAME:` and
/// `* SOURCE FILE:` comments carry name/source (reel name is the
/// fallback). Record-timecode gaps/overlaps become warnings.
pub fn parse_edl_cmx3600(text: &str, fps: f64) -> EResult<ImportedTimeline> {
    if !(fps > 0.0 && fps.is_finite()) {
        return Err(err("input", "EDL import: fps must be positive"));
    }
    if text.len() > 4 * 1024 * 1024 {
        return Err(err("input", "EDL import: document over 4 MiB refused"));
    }
    let mut title = String::new();
    let mut clips: Vec<Clip> = Vec::new();
    let mut warnings = Vec::new();
    let mut pending: Option<(String, String, f64, f64, f64, f64)> = None;
    let flush = |pending: &mut Option<(String, String, f64, f64, f64, f64)>,
                     name: Option<String>,
                     source: Option<String>,
                     clips: &mut Vec<Clip>,
                     warnings: &mut Vec<String>|
     -> EResult<()> {
        if let Some((reel, _track, src_in, src_out, rec_in, _rec_out)) = pending.take() {
            let clip_name = name.unwrap_or_else(|| reel.clone());
            let clip_source = source.unwrap_or_else(|| reel.clone());
            if let Some(prev) = clips.last() {
                let _ = prev;
            }
            let expected_rec = total_duration_s(clips);
            if (rec_in - expected_rec).abs() > 1.5 / fps {
                warnings.push(format!(
                    "EDL record timecode gap/overlap at {rec_in:.3}s (expected {expected_rec:.3}s)"
                ));
            }
            clips.push(Clip::new(&clip_name, &clip_source, src_in, src_out)?);
        }
        Ok(())
    };
    let mut cur_name: Option<String> = None;
    let mut cur_source: Option<String> = None;
    for raw in text.lines() {
        let line = raw.trim();
        if let Some(rest) = line.strip_prefix("TITLE:") {
            title = rest.trim().to_string();
            continue;
        }
        if let Some(rest) = line.strip_prefix("* FROM CLIP NAME:") {
            cur_name = Some(rest.trim().to_string());
            continue;
        }
        if let Some(rest) = line.strip_prefix("* SOURCE FILE:") {
            cur_source = Some(rest.trim().to_string());
            // Source comment completes the pending event in our shape.
            flush(&mut pending, cur_name.take(), cur_source.take(), &mut clips, &mut warnings)?;
            continue;
        }
        if line.is_empty() || line.starts_with("FCM:") || line.starts_with('*') {
            continue;
        }
        let fields: Vec<&str> = line.split_whitespace().collect();
        // 001 AX V C src_in src_out rec_in rec_out
        // 001 AX V D 012 src_in src_out rec_in rec_out
        if fields.len() < 8 || fields[0].parse::<u32>().is_err() {
            return Err(err("input", format!("EDL import: unparseable event line: {line}")));
        }
        flush(&mut pending, cur_name.take(), cur_source.take(), &mut clips, &mut warnings)?;
        let edit = fields[3];
        let tc_at = match edit {
            "C" => 4,
            "D" | "W" => 5,
            other => {
                return Err(err("input", format!("EDL import: unsupported edit type {other}")));
            }
        };
        if fields.len() < tc_at + 4 {
            return Err(err("input", format!("EDL import: event lacks timecodes: {line}")));
        }
        let tc = |i: usize| {
            parse_timecode(fields[i], fps)
                .ok_or_else(|| err("input", format!("EDL import: bad timecode {}", fields[i])))
        };
        pending = Some((
            fields[1].to_string(),
            fields[2].to_string(),
            tc(tc_at)?,
            tc(tc_at + 1)?,
            tc(tc_at + 2)?,
            tc(tc_at + 3)?,
        ));
    }
    flush(&mut pending, cur_name.take(), cur_source.take(), &mut clips, &mut warnings)?;
    if clips.is_empty() {
        return Err(err("input", "EDL import: no events found"));
    }
    Ok(ImportedTimeline {
        title,
        format: "edl-cmx3600".into(),
        clips,
        warnings,
        label: INTEROP_LABEL.into(),
    })
}

fn xml_unescape(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

fn xml_attr(tag: &str, attr: &str) -> Option<String> {
    let needle = format!("{attr}=\"");
    let start = tag.find(&needle)? + needle.len();
    let end = tag[start..].find('"')? + start;
    Some(xml_unescape(&tag[start..end]))
}

fn xml_property(block: &str, name: &str) -> Option<String> {
    let needle = format!("<property name=\"{name}\">");
    let start = block.find(&needle)? + needle.len();
    let end = block[start..].find("</property>")? + start;
    Some(xml_unescape(block[start..end].trim()))
}

/// Import the MLT XML playlist shape this crate authors
/// (producer resource/name properties + playlist entries).
/// Bounded hand parser: documents over 4 MiB, missing playlist,
/// or dangling producer references refuse.
pub fn parse_mlt_xml(text: &str, fps: f64) -> EResult<ImportedTimeline> {
    if text.len() > 4 * 1024 * 1024 || !text.contains("<mlt") {
        return Err(err("input", "MLT import: not an MLT document (or over 4 MiB)"));
    }
    let title = text
        .find("<mlt")
        .and_then(|i| text[i..].find('>').map(|j| &text[i..i + j]))
        .and_then(|tag| xml_attr(tag, "title"))
        .unwrap_or_default();
    let mut producers: BTreeMap<String, (String, String)> = BTreeMap::new();
    let mut rest = text;
    while let Some(i) = rest.find("<producer ") {
        let block_start = &rest[i..];
        let Some(end) = block_start.find("</producer>") else {
            return Err(err("input", "MLT import: unclosed producer"));
        };
        let block = &block_start[..end];
        let tag_end = block.find('>').unwrap_or(block.len());
        let id = xml_attr(&block[..tag_end], "id")
            .ok_or_else(|| err("input", "MLT import: producer lacks id"))?;
        let resource = xml_property(block, "resource")
            .ok_or_else(|| err("input", "MLT import: producer lacks resource"))?;
        let name = xml_property(block, "name").unwrap_or_else(|| resource.clone());
        producers.insert(id, (name, resource));
        rest = &block_start[end + "</producer>".len()..];
    }
    let mut clips = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find("<entry ") {
        let block = &rest[i..];
        let Some(end) = block.find("/>") else {
            return Err(err("input", "MLT import: unclosed entry"));
        };
        let tag = &block[..end];
        let producer = xml_attr(tag, "producer")
            .ok_or_else(|| err("input", "MLT import: entry lacks producer"))?;
        let (name, resource) = producers
            .get(&producer)
            .ok_or_else(|| err("input", format!("MLT import: dangling producer {producer}")))?;
        let start = xml_attr(tag, "in")
            .and_then(|tc| parse_timecode(&tc, fps))
            .ok_or_else(|| err("input", "MLT import: entry lacks valid in timecode"))?;
        // MLT out is the inclusive last frame; the clip's
        // exclusive end is one frame past it.
        let end_s = xml_attr(tag, "out")
            .and_then(|tc| parse_timecode(&tc, fps))
            .map(|out_s| out_s + 1.0 / fps)
            .ok_or_else(|| err("input", "MLT import: entry lacks valid out timecode"))?;
        clips.push(Clip::new(name, resource, start, end_s)?);
        rest = &block[end + 2..];
    }
    if clips.is_empty() {
        return Err(err("input", "MLT import: no playlist entries"));
    }
    Ok(ImportedTimeline {
        title,
        format: "mlt-xml".into(),
        clips,
        warnings: Vec::new(),
        label: INTEROP_LABEL.into(),
    })
}

fn fcpxml_seconds(value: &str) -> Option<f64> {
    let v = value.trim().strip_suffix('s')?;
    if let Some((num, den)) = v.split_once('/') {
        let num: f64 = num.parse().ok()?;
        let den: f64 = den.parse().ok()?;
        if den > 0.0 {
            return Some(num / den);
        }
        return None;
    }
    v.parse().ok()
}

/// Import the FCPXML shape this crate authors: asset resources
/// (id/name/src) + spine asset-clips (ref/start/duration).
pub fn parse_fcpxml(text: &str) -> EResult<ImportedTimeline> {
    if text.len() > 4 * 1024 * 1024 || !text.contains("<fcpxml") {
        return Err(err("input", "FCPXML import: not an FCPXML document (or over 4 MiB)"));
    }
    let mut assets: BTreeMap<String, (String, String)> = BTreeMap::new();
    let mut rest = text;
    while let Some(i) = rest.find("<asset ") {
        let block = &rest[i..];
        let Some(end) = block.find("/>") else {
            return Err(err("input", "FCPXML import: unclosed asset"));
        };
        let tag = &block[..end];
        let id = xml_attr(tag, "id").ok_or_else(|| err("input", "FCPXML import: asset lacks id"))?;
        let name = xml_attr(tag, "name").unwrap_or_else(|| id.clone());
        let src = xml_attr(tag, "src")
            .ok_or_else(|| err("input", "FCPXML import: asset lacks src"))?;
        assets.insert(id, (name, src));
        rest = &block[end + 2..];
    }
    let title = text
        .find("<project ")
        .and_then(|i| text[i..].find('>').map(|j| &text[i..i + j]))
        .and_then(|tag| xml_attr(tag, "name"))
        .unwrap_or_default();
    let mut clips = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find("<asset-clip ") {
        let block = &rest[i..];
        let Some(end) = block.find("/>") else {
            return Err(err("input", "FCPXML import: unclosed asset-clip"));
        };
        let tag = &block[..end];
        let reference = xml_attr(tag, "ref")
            .ok_or_else(|| err("input", "FCPXML import: asset-clip lacks ref"))?;
        let (asset_name, src) = assets
            .get(&reference)
            .ok_or_else(|| err("input", format!("FCPXML import: dangling asset {reference}")))?;
        let name = xml_attr(tag, "name").unwrap_or_else(|| asset_name.clone());
        let start = xml_attr(tag, "start")
            .and_then(|v| fcpxml_seconds(&v))
            .ok_or_else(|| err("input", "FCPXML import: asset-clip lacks valid start"))?;
        let duration = xml_attr(tag, "duration")
            .and_then(|v| fcpxml_seconds(&v))
            .ok_or_else(|| err("input", "FCPXML import: asset-clip lacks valid duration"))?;
        clips.push(Clip::new(&name, src, start, start + duration)?);
        rest = &block[end + 2..];
    }
    if clips.is_empty() {
        return Err(err("input", "FCPXML import: no asset-clips"));
    }
    Ok(ImportedTimeline {
        title,
        format: "fcpxml".into(),
        clips,
        warnings: Vec::new(),
        label: INTEROP_LABEL.into(),
    })
}

/// Import the OBS scene-collection JSON shape this crate authors.
pub fn parse_obs_scene_json(doc: &Value) -> EResult<ImportedTimeline> {
    let sources = doc
        .get("sources")
        .and_then(Value::as_array)
        .ok_or_else(|| err("input", "OBS import: sources missing"))?;
    let mut clips = Vec::new();
    let mut warnings = Vec::new();
    for source in sources {
        let settings = source.get("settings");
        let Some(file) = settings
            .and_then(|s| s.get("local_file"))
            .and_then(Value::as_str)
        else {
            warnings.push("OBS source without local_file skipped".into());
            continue;
        };
        let name = source.get("name").and_then(Value::as_str).unwrap_or(file);
        let start = settings.and_then(|s| s.get("start_s")).and_then(Value::as_f64).unwrap_or(0.0);
        let end = settings.and_then(|s| s.get("end_s")).and_then(Value::as_f64).unwrap_or(0.0);
        if end <= start {
            warnings.push(format!("OBS source {name} has no usable end_s; skipped"));
            continue;
        }
        clips.push(Clip::new(name, file, start, end)?);
    }
    if clips.is_empty() {
        return Err(err("input", "OBS import: no media sources with timing"));
    }
    Ok(ImportedTimeline {
        title: doc.get("name").and_then(Value::as_str).unwrap_or("").to_string(),
        format: "obs-scene-json".into(),
        clips,
        warnings,
        label: INTEROP_LABEL.into(),
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoundtripRow {
    pub format: String,
    pub ok: bool,
    pub clips_in: usize,
    pub clips_out: usize,
    pub names_preserved: bool,
    pub sources_preserved: bool,
    pub max_timing_error_frames: f64,
    pub warnings: Vec<String>,
    pub error: Option<String>,
}

/// Export -> import -> compare proof for every interchange shape
/// this crate authors. Timing error is reported in frames at
/// `fps`; a format passes only when clips, names and sources
/// survive and timing is within one frame.
pub fn interop_roundtrip_proof(title: &str, clips: &[Clip], fps: f64) -> Vec<RoundtripRow> {
    let compare = |format: &str, imported: EResult<ImportedTimeline>| -> RoundtripRow {
        match imported {
            Ok(tl) => {
                let names = tl.clips.len() == clips.len()
                    && tl.clips.iter().zip(clips).all(|(a, b)| a.name == b.name);
                let sources = tl.clips.len() == clips.len()
                    && tl.clips.iter().zip(clips).all(|(a, b)| a.source == b.source);
                let max_err = tl
                    .clips
                    .iter()
                    .zip(clips)
                    .map(|(a, b)| {
                        ((a.start_s - b.start_s).abs().max((a.end_s - b.end_s).abs())) * fps
                    })
                    .fold(0.0f64, f64::max);
                RoundtripRow {
                    format: format.into(),
                    ok: names && sources && max_err <= 1.0,
                    clips_in: clips.len(),
                    clips_out: tl.clips.len(),
                    names_preserved: names,
                    sources_preserved: sources,
                    max_timing_error_frames: max_err,
                    warnings: tl.warnings,
                    error: None,
                }
            }
            Err(e) => RoundtripRow {
                format: format.into(),
                ok: false,
                clips_in: clips.len(),
                clips_out: 0,
                names_preserved: false,
                sources_preserved: false,
                max_timing_error_frames: f64::INFINITY,
                warnings: Vec::new(),
                error: Some(e.message),
            },
        }
    };
    vec![
        compare("otio", parse_otio_json(&otio_json(title, clips, fps))),
        compare(
            "edl-cmx3600",
            edl_cmx3600(title, clips, fps).and_then(|t| parse_edl_cmx3600(&t, fps)),
        ),
        compare("mlt-xml", parse_mlt_xml(&mlt_xml(title, clips, fps), fps)),
        compare("fcpxml", parse_fcpxml(&fcpxml(title, clips, fps, 1920, 1080))),
        compare("obs-scene-json", parse_obs_scene_json(&obs_scene_json(title, clips))),
    ]
}

// =====================================================================
// 4. Blender / Remotion / Resolve / OBS honest adapters + probes
// =====================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AdapterKind {
    Blender,
    Remotion,
    Resolve,
    Obs,
}

impl AdapterKind {
    pub fn id(self) -> &'static str {
        match self {
            AdapterKind::Blender => "blender",
            AdapterKind::Remotion => "remotion",
            AdapterKind::Resolve => "davinci-resolve",
            AdapterKind::Obs => "obs",
        }
    }
    fn binary_names(self) -> &'static [&'static str] {
        match self {
            AdapterKind::Blender => &["blender"],
            AdapterKind::Remotion => &["remotion"],
            AdapterKind::Resolve => &["resolve", "Resolve"],
            AdapterKind::Obs => &["obs", "obs-studio"],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdapterProbe {
    pub adapter: AdapterKind,
    pub present_on_path: bool,
    pub path: Option<PathBuf>,
    /// What this crate will and will not claim for this adapter.
    pub claim: String,
    pub execution_label: String,
}

/// Detection-only probe: PATH lookup, nothing launched, no
/// version command run. Presence never upgrades a claim to
/// "render proven".
pub fn probe_adapter(kind: AdapterKind) -> AdapterProbe {
    let path = kind.binary_names().iter().find_map(|n| find_on_path(n));
    let present = path.is_some();
    let (claim, label) = match kind {
        AdapterKind::Blender => (
            if present {
                "Blender detected; script generation + static validation are native, render itself is Blender's and stays UNPROVEN until a real render completes"
            } else {
                "Blender NOT INSTALLED: render UNPROVEN; native software 3D is the labelled equivalent, not Blender"
            },
            if present {
                "engine-driven (Blender subprocess, not native)"
            } else {
                "UNPROVEN: blender not installed; plan/script only"
            },
        ),
        AdapterKind::Remotion => (
            "LICENCE-GATED: Remotion is never invoked by this crate; plan only until the owner declares licence eligibility, native motion tools are the labelled equivalent",
            "licence-gated plan only (Remotion not invoked)",
        ),
        AdapterKind::Resolve => (
            "document adapter only: native OTIO/EDL export+import proof; DaVinci Resolve is never invoked and project acceptance is unproven until opened in Resolve",
            "native Rust document adapter (Resolve not invoked)",
        ),
        AdapterKind::Obs => (
            "document adapter only: native OBS scene-collection JSON export+import; OBS is never launched, capture/streaming is not claimed, no websocket token is stored",
            "native Rust document adapter (OBS not invoked)",
        ),
    };
    AdapterProbe {
        adapter: kind,
        present_on_path: present,
        path,
        claim: claim.into(),
        execution_label: label.into(),
    }
}

pub fn probe_all_adapters() -> Vec<AdapterProbe> {
    [
        AdapterKind::Blender,
        AdapterKind::Remotion,
        AdapterKind::Resolve,
        AdapterKind::Obs,
    ]
    .into_iter()
    .map(probe_adapter)
    .collect()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdapterPlan {
    pub adapter: AdapterKind,
    pub execution_label: String,
    /// Generated documents by name (script/OTIO/EDL/scene JSON).
    pub documents: BTreeMap<String, String>,
    pub notes: Vec<String>,
}

/// Build an honest adapter plan/document set for a clip list.
/// Remotion refuses without an explicit licence-eligibility
/// declaration, and even then returns a plan only. Blender
/// returns the VSE script document; Resolve returns OTIO+EDL;
/// OBS returns scene JSON. Nothing is launched.
pub fn adapter_plan(
    kind: AdapterKind,
    title: &str,
    clips: &[Clip],
    fps: f64,
    remotion_licence_eligible: bool,
) -> EResult<AdapterPlan> {
    if clips.is_empty() {
        return Err(err("input", "adapter plan needs at least one clip"));
    }
    let probe = probe_adapter(kind);
    let mut documents = BTreeMap::new();
    let mut notes = vec![probe.claim.clone()];
    match kind {
        AdapterKind::Blender => {
            documents.insert(
                "blender-vse.py".into(),
                crate::timeline::blender_vse_script(title, clips, fps),
            );
            notes.push(
                "script document only; running/rendering it is Blender's work".into(),
            );
        }
        AdapterKind::Remotion => {
            if !remotion_licence_eligible {
                return Err(err(
                    "licence_gated",
                    "Remotion render refused: owner licence-eligibility declaration required; \
                     native motion tools are the labelled equivalent meanwhile",
                ));
            }
            documents.insert(
                "remotion-plan.json".into(),
                serde_json::to_string_pretty(&json!({
                    "title": title,
                    "clips": clips,
                    "fps": fps,
                    "render": "not executed by this crate",
                }))
                .unwrap_or_default(),
            );
            notes.push(
                "licence eligibility declared by caller; still plan-only here, no Remotion render has run"
                    .into(),
            );
        }
        AdapterKind::Resolve => {
            documents.insert(
                "timeline.otio".into(),
                serde_json::to_string_pretty(&otio_json(title, clips, fps)).unwrap_or_default(),
            );
            documents.insert("timeline.edl".into(), edl_cmx3600(title, clips, fps)?);
            notes.push("import the OTIO/EDL in Resolve manually; acceptance unproven".into());
        }
        AdapterKind::Obs => {
            documents.insert(
                "obs-scene.json".into(),
                serde_json::to_string_pretty(&obs_scene_json(title, clips)).unwrap_or_default(),
            );
            notes.push(
                "import the scene collection in OBS manually; capture/streaming not claimed".into(),
            );
        }
    }
    Ok(AdapterPlan {
        adapter: kind,
        execution_label: probe.execution_label,
        documents,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "unified-engines-wave19-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sine_wav(seconds: f64, amplitude: f32, freq: f64) -> Wav {
        let rate = 48_000u32;
        let frames = (seconds * rate as f64) as usize;
        let mut samples = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let v = amplitude * (2.0 * std::f64::consts::PI * freq * i as f64 / rate as f64).sin() as f32;
            samples.push(v);
            samples.push(v);
        }
        Wav { sample_rate: rate, channels: 2, samples }
    }

    #[test]
    fn transcribe_detection_fail_closed_and_model_management() {
        let dir = temp_dir("transcribe");
        // Nothing installed: structured refusal + labelled fallback.
        let none = detect_transcribe(TranscribeEngine::WhisperCpp, None, None, false);
        assert!(!none.ready);
        assert_eq!(none.code.as_deref(), Some("TRANSCRIBE_ENGINE_MISSING"));
        assert!(none.native_fallback.contains("never invented"));
        assert!(plan_transcribe(&none, &dir.join("in.wav"), &dir.join("out.srt"), "en").is_err());

        // Binary present, model missing / truncated / unknown.
        let binary = dir.join("whisper-cli");
        std::fs::write(&binary, b"fixture").unwrap();
        let no_model = detect_transcribe(TranscribeEngine::WhisperCpp, Some(&binary), None, false);
        assert_eq!(no_model.code.as_deref(), Some("TRANSCRIBE_MODEL_MISSING"));
        let truncated = dir.join("ggml-base.bin");
        std::fs::write(&truncated, vec![0u8; 1024]).unwrap();
        let v = validate_ggml_model(&truncated, false);
        assert!(!v.ok && v.code.as_deref() == Some("TRANSCRIBE_MODEL_TRUNCATED"));
        let unknown = dir.join("ggml-mystery.bin");
        let f = std::fs::File::create(&unknown).unwrap();
        f.set_len(80_000_000).unwrap();
        assert_eq!(
            validate_ggml_model(&unknown, false).code.as_deref(),
            Some("TRANSCRIBE_MODEL_UNKNOWN")
        );
        assert!(validate_ggml_model(&unknown, true).ok);
        // Known model at plausible size (sparse fixture) validates.
        let base = dir.join("ggml-base.bin");
        let f = std::fs::File::create(&base).unwrap();
        f.set_len(147_900_000).unwrap();
        let ready = detect_transcribe(
            TranscribeEngine::WhisperCpp,
            Some(&binary),
            Some(&base),
            false,
        );
        assert!(ready.ready, "{ready:?}");
        let input = dir.join("in.wav");
        std::fs::write(&input, b"fixture").unwrap();
        let plan = plan_transcribe(&ready, &input, &dir.join("out.srt"), "fa").unwrap();
        assert!(plan.argv.iter().any(|a| a == "-osrt"));
        assert!(plan.notes.iter().any(|n| n.contains("UNPROVEN")));
        assert!(plan_transcribe(&ready, &input, &dir.join("out.srt"), "en;rm").is_err());

        // faster-whisper CT2 directory shape.
        let ct2 = dir.join("faster-whisper-base");
        std::fs::create_dir_all(&ct2).unwrap();
        assert!(!validate_ct2_model_dir(&ct2).ok);
        let f = std::fs::File::create(ct2.join("model.bin")).unwrap();
        f.set_len(50_000_000).unwrap();
        std::fs::write(ct2.join("config.json"), "{\"model_type\":\"whisper\"}").unwrap();
        assert!(!validate_ct2_model_dir(&ct2).ok, "tokenizer still missing");
        std::fs::write(ct2.join("tokenizer.json"), "{}").unwrap();
        assert!(validate_ct2_model_dir(&ct2).ok);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn vad_fallback_segments_without_inventing_text() {
        // 0.5 s silence, 1 s tone, 0.5 s silence (mono 48 kHz).
        let rate = 48_000usize;
        let mut samples = vec![0.0f32; rate / 2];
        for i in 0..rate {
            samples.push(0.5 * (2.0 * std::f64::consts::PI * 440.0 * i as f64 / rate as f64).sin() as f32);
        }
        samples.extend(vec![0.0f32; rate / 2]);
        let wav = Wav { sample_rate: rate as u32, channels: 1, samples };
        let segments = vad_segments(&wav, -40.0, 200, 300, 0);
        assert_eq!(segments.len(), 1, "{segments:?}");
        assert!(segments[0].start_ms >= 400 && segments[0].start_ms <= 600);
        assert!(segments[0].end_ms >= 1400 && segments[0].end_ms <= 1600);
        assert!(segments[0].text.is_empty());
        assert!(segments[0].label.contains("needs_transcription"));
        let silent = Wav { sample_rate: 48_000, channels: 1, samples: vec![0.0; 48_000] };
        assert!(vad_segments(&silent, -40.0, 200, 300, 0).is_empty());
    }

    #[test]
    fn native_caption_grouping_and_qc() {
        let words: Vec<WordTiming> = (0..24)
            .map(|i| WordTiming {
                start_ms: i * 400,
                end_ms: i * 400 + 350,
                text: format!("word{i}"),
            })
            .collect();
        let cues = group_words_into_cues(&words, CaptionRules::default()).unwrap();
        assert!(cues.len() >= 2);
        assert!(cues.iter().all(|c| c.text.lines().count() <= 2));
        assert!(caption_qc(&cues, CaptionRules::default())
            .iter()
            .all(|f| f.code != "CUE_OVERLAP"));
        // Unsorted words refuse.
        let mut bad = words.clone();
        bad.swap(0, 1);
        assert!(group_words_into_cues(&bad, CaptionRules::default()).is_err());
        // QC catches overlap + CPS.
        let bad_cues = vec![
            Cue { start_ms: 0, end_ms: 1000, text: "x".repeat(60) },
            Cue { start_ms: 500, end_ms: 1500, text: "overlap".into() },
        ];
        let findings = caption_qc(&bad_cues, CaptionRules::default());
        assert!(findings.iter().any(|f| f.code == "CUE_OVERLAP"));
        assert!(findings.iter().any(|f| f.code == "CUE_CPS_HIGH"));
    }

    #[test]
    fn native_loudness_measure_and_peak_safe_normalize() {
        // Stereo 1 kHz sine at amplitude 0.5: gated LUFS near -6.7.
        let wav = sine_wav(2.0, 0.5, 1000.0);
        let m = measure_loudness(&wav).unwrap();
        let lufs = m.integrated_lufs.unwrap();
        assert!((-8.5..=-5.0).contains(&lufs), "lufs {lufs}");
        assert!((m.true_peak_dbtp - -6.02).abs() < 0.5, "tp {}", m.true_peak_dbtp);
        assert!(m.label.contains("estimate"));
        // Silence refuses normalization.
        let silent = Wav { sample_rate: 48_000, channels: 2, samples: vec![0.0; 96_000] };
        assert!(measure_loudness(&silent).unwrap().integrated_lufs.is_none());
        assert!(normalize_loudness(&silent, -14.0, -1.0).is_err());
        // Quiet sine normalized up to target within tolerance.
        let quiet = sine_wav(2.0, 0.05, 1000.0);
        let (_out, report) = normalize_loudness(&quiet, -14.0, -1.0).unwrap();
        assert!(report.reaches_target, "{report:?}");
        assert!(!report.limited_by_peak);
        // Hot signal + strict ceiling: peak cap binds, honestly.
        let hot = sine_wav(2.0, 0.9, 1000.0);
        let (_out, report) = normalize_loudness(&hot, -5.0, -12.0).unwrap();
        assert!(report.limited_by_peak && !report.reaches_target, "{report:?}");
        assert!(report.after.true_peak_dbtp <= -11.9);
    }

    #[test]
    fn native_pipeline_executes_native_and_labels_engine_steps() {
        let wav = sine_wav(1.0, 0.05, 1000.0);
        let words = vec![
            WordTiming { start_ms: 0, end_ms: 400, text: "hello".into() },
            WordTiming { start_ms: 450, end_ms: 900, text: "world".into() },
        ];
        let steps = vec![
            PipelineStep::LoudnessNormalize { target_lufs: -14.0, ceiling_dbtp: -1.0 },
            PipelineStep::CaptionGroup { rules: CaptionRules::default() },
            PipelineStep::CaptionQc { rules: CaptionRules::default() },
            PipelineStep::CaptionBurnIn { style: "clean".into() },
            PipelineStep::Transcribe { engine: TranscribeEngine::WhisperCpp, language: "en".into() },
        ];
        let (_audio, cues, report) = run_native_pipeline(&wav, &words, &[], &steps).unwrap();
        assert_eq!(cues.len(), 1);
        assert!(report.steps[0].executed && report.steps[1].executed);
        assert!(!report.steps[3].executed && !report.steps[4].executed);
        assert!(report.steps[3].execution_label.contains("ffmpeg"));
        assert!(report.steps[4].execution_label.contains("never invented"));
        // Caption-group without words refuses at validation.
        assert!(run_native_pipeline(
            &wav,
            &[],
            &[],
            &[PipelineStep::CaptionGroup { rules: CaptionRules::default() }]
        )
        .is_err());
    }

    #[test]
    fn interop_roundtrip_proof_all_formats() {
        let clips = vec![
            Clip::new("Intro", "intro.mp4", 0.0, 4.0).unwrap(),
            Clip::new("Main & <demo>", "main.mp4", 10.0, 25.0).unwrap(),
            Clip::new("Outro", "outro.mp4", 2.5, 5.5).unwrap(),
        ];
        let rows = interop_roundtrip_proof("Demo", &clips, 25.0);
        assert_eq!(rows.len(), 5);
        for row in &rows {
            assert!(row.ok, "{row:?}");
            assert_eq!(row.clips_out, 3);
            assert!(row.max_timing_error_frames <= 1.0);
        }
        // Strict import refusals.
        assert!(parse_otio_json(&json!({"OTIO_SCHEMA": "Nope.1"})).is_err());
        assert!(parse_edl_cmx3600("TITLE: x\n001 AX V X 00:00:00:00 00:00:01:00 00:00:00:00 00:00:01:00\n", 25.0).is_err());
        assert!(parse_mlt_xml("<html></html>", 25.0).is_err());
        assert!(parse_fcpxml("<fcpxml></fcpxml>").is_err());
        assert!(parse_obs_scene_json(&json!({"sources": []})).is_err());
        // EDL dissolve event + gap warning.
        let edl = "TITLE: T\nFCM: NON-DROP FRAME\n\n001  AX       V     D    012 00:00:00:00 00:00:04:00 00:00:02:00 00:00:06:00\n* FROM CLIP NAME: A\n* SOURCE FILE: a.mp4\n";
        let imported = parse_edl_cmx3600(edl, 25.0).unwrap();
        assert_eq!(imported.clips.len(), 1);
        assert!(!imported.warnings.is_empty(), "record gap must warn");
    }

    #[test]
    fn adapters_honest_probes_and_plans() {
        let probes = probe_all_adapters();
        assert_eq!(probes.len(), 4);
        let remotion = probes.iter().find(|p| p.adapter == AdapterKind::Remotion).unwrap();
        assert!(remotion.claim.contains("LICENCE-GATED"));
        let resolve = probes.iter().find(|p| p.adapter == AdapterKind::Resolve).unwrap();
        assert!(resolve.claim.contains("never invoked"));
        let obs = probes.iter().find(|p| p.adapter == AdapterKind::Obs).unwrap();
        assert!(obs.claim.contains("not claimed"));
        let blender = probes.iter().find(|p| p.adapter == AdapterKind::Blender).unwrap();
        assert!(blender.claim.contains("UNPROVEN"));

        let clips = vec![Clip::new("A", "a.mp4", 0.0, 4.0).unwrap()];
        // Remotion refuses without licence declaration; plan-only with it.
        assert!(adapter_plan(AdapterKind::Remotion, "T", &clips, 25.0, false).is_err());
        let plan = adapter_plan(AdapterKind::Remotion, "T", &clips, 25.0, true).unwrap();
        assert!(plan.notes.iter().any(|n| n.contains("plan-only")));
        let resolve_plan = adapter_plan(AdapterKind::Resolve, "T", &clips, 25.0, false).unwrap();
        assert!(resolve_plan.documents.contains_key("timeline.otio"));
        assert!(resolve_plan.documents.contains_key("timeline.edl"));
        // Resolve documents re-import cleanly (adapter proof chain).
        let otio: Value = serde_json::from_str(&resolve_plan.documents["timeline.otio"]).unwrap();
        assert_eq!(parse_otio_json(&otio).unwrap().clips.len(), 1);
        let obs_plan = adapter_plan(AdapterKind::Obs, "T", &clips, 25.0, false).unwrap();
        let scene: Value = serde_json::from_str(&obs_plan.documents["obs-scene.json"]).unwrap();
        assert_eq!(parse_obs_scene_json(&scene).unwrap().clips.len(), 1);
        let blender_plan = adapter_plan(AdapterKind::Blender, "T", &clips, 25.0, false).unwrap();
        assert!(blender_plan.documents["blender-vse.py"].contains("new_movie"));
    }
}
