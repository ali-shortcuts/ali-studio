//! The published AutoSubs model table (README.md, "Supported Models"),
//! as data. Sizes/RAM are the README's approximate figures; accuracy is
//! AutoSubs' own relative 1–4 star rating, not a measured WER.
//!
//! Licence notes that matter for Ali Studio (README "Model licensing"):
//! * AutoSubs *code* is MIT.
//! * The optional MMS forced-alignment weights (~320 MB) are **CC BY-NC
//!   4.0 — non-commercial use only**. They are never downloaded here and
//!   word-level alignment through them is refused (see `align_words`).
//! * Orukeet weights are CC BY-SA 4.0; GigaAM v4 CTC weights are MIT +
//!   Apache-2.0. Model weights are data with their own licences, not code.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// One transcription model family as AutoSubs ships it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModelFamily {
    /// OpenAI Whisper via whisper-rs (GGML); multilingual or `.en`.
    Whisper,
    /// Useful Sensors Moonshine via ONNX Runtime.
    Moonshine,
    /// NVIDIA Parakeet-TDT-0.6B-v3 (int8 ONNX); Orukeet is the community variant.
    Parakeet,
    /// Alibaba SenseVoice (int8 ONNX), CJK-focused.
    SenseVoice,
    /// NVIDIA Canary-1B-v2 (int8 ONNX), also translates natively.
    Canary,
    /// Cohere Transcribe (int4 ONNX), 14 languages.
    Cohere,
    /// Sber GigaAM v3 / v4 CTC / Multilingual (int8 ONNX).
    GigaAm,
    /// Meta Omnilingual ASR 1B CTC (fp32 ONNX), 1600+ languages.
    OmniAsr,
}

/// Published facts about one model choice.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModelInfo {
    pub family: ModelFamily,
    /// CLI `--model` name, e.g. "small", "parakeet", "moonshine-tiny-ar".
    pub cli_name: &'static str,
    /// Approximate download size in MB (README).
    pub size_mb: u32,
    /// Approximate RAM in GB (README).
    pub ram_gb: u32,
    /// AutoSubs' relative accuracy rating, 1–4 stars.
    pub accuracy_stars: u8,
    /// Languages, as the README states them.
    pub languages: &'static str,
    /// True when the weights carry a non-MIT/Apache licence that must be
    /// checked before use (MMS aligner is CC BY-NC; Orukeet CC BY-SA).
    pub weights_licence_note: Option<&'static str>,
}

/// The full model table, in README order. `None` is returned for an
/// unknown `--model` name instead of guessing a near match.
pub fn lookup_model(cli_name: &str) -> Option<ModelInfo> {
    Some(match cli_name {
        "tiny" | "tiny.en" => ModelInfo {
            family: ModelFamily::Whisper,
            cli_name: if cli_name == "tiny.en" {
                "tiny.en"
            } else {
                "tiny"
            },
            size_mb: 80,
            ram_gb: 1,
            accuracy_stars: 1,
            languages: "Multilingual / English-only (.en)",
            weights_licence_note: None,
        },
        "base" | "base.en" => ModelInfo {
            family: ModelFamily::Whisper,
            cli_name: if cli_name == "base.en" {
                "base.en"
            } else {
                "base"
            },
            size_mb: 150,
            ram_gb: 1,
            accuracy_stars: 1,
            languages: "Multilingual / English-only (.en)",
            weights_licence_note: None,
        },
        "small" | "small.en" => ModelInfo {
            family: ModelFamily::Whisper,
            cli_name: if cli_name == "small.en" {
                "small.en"
            } else {
                "small"
            },
            size_mb: 480,
            ram_gb: 2,
            accuracy_stars: 2,
            languages: "Multilingual / English-only (.en)",
            weights_licence_note: None,
        },
        "medium" | "medium.en" => ModelInfo {
            family: ModelFamily::Whisper,
            cli_name: if cli_name == "medium.en" {
                "medium.en"
            } else {
                "medium"
            },
            size_mb: 1536,
            ram_gb: 5,
            accuracy_stars: 3,
            languages: "Multilingual / English-only (.en)",
            weights_licence_note: None,
        },
        "large-v3-turbo" => ModelInfo {
            family: ModelFamily::Whisper,
            cli_name: "large-v3-turbo",
            size_mb: 1638,
            ram_gb: 6,
            accuracy_stars: 3,
            languages: "Multilingual",
            weights_licence_note: None,
        },
        "large-v3" => ModelInfo {
            family: ModelFamily::Whisper,
            cli_name: "large-v3",
            size_mb: 3174,
            ram_gb: 10,
            accuracy_stars: 4,
            languages: "Multilingual",
            weights_licence_note: None,
        },
        "moonshine-tiny" => ModelInfo {
            family: ModelFamily::Moonshine,
            cli_name: "moonshine-tiny",
            size_mb: 60,
            ram_gb: 1,
            accuracy_stars: 1,
            languages: "English",
            weights_licence_note: None,
        },
        "moonshine-tiny-ar" | "moonshine-tiny-zh" | "moonshine-tiny-ja" | "moonshine-tiny-ko"
        | "moonshine-tiny-uk" | "moonshine-tiny-vi" => ModelInfo {
            family: ModelFamily::Moonshine,
            cli_name: match cli_name {
                "moonshine-tiny-ar" => "moonshine-tiny-ar",
                "moonshine-tiny-zh" => "moonshine-tiny-zh",
                "moonshine-tiny-ja" => "moonshine-tiny-ja",
                "moonshine-tiny-ko" => "moonshine-tiny-ko",
                "moonshine-tiny-uk" => "moonshine-tiny-uk",
                _ => "moonshine-tiny-vi",
            },
            size_mb: 120,
            ram_gb: 1,
            accuracy_stars: 3,
            languages: "One language (ar/zh/ja/ko/uk/vi)",
            weights_licence_note: None,
        },
        "moonshine-base" => ModelInfo {
            family: ModelFamily::Moonshine,
            cli_name: "moonshine-base",
            size_mb: 200,
            ram_gb: 1,
            accuracy_stars: 2,
            languages: "English",
            weights_licence_note: None,
        },
        "parakeet" => ModelInfo {
            family: ModelFamily::Parakeet,
            cli_name: "parakeet",
            size_mb: 700,
            ram_gb: 2,
            accuracy_stars: 4,
            languages: "25 European languages + Russian + Ukrainian",
            weights_licence_note: None,
        },
        "orukeet" => ModelInfo {
            family: ModelFamily::Parakeet,
            cli_name: "orukeet",
            size_mb: 672,
            ram_gb: 4,
            accuracy_stars: 4,
            languages: "25 European languages + Russian + Ukrainian",
            weights_licence_note: Some("Orukeet weights: CC BY-SA 4.0"),
        },
        "sense-voice" => ModelInfo {
            family: ModelFamily::SenseVoice,
            cli_name: "sense-voice",
            size_mb: 230,
            ram_gb: 1,
            accuracy_stars: 3,
            languages: "Chinese, English, Japanese, Korean, Cantonese",
            weights_licence_note: None,
        },
        "canary" => ModelInfo {
            family: ModelFamily::Canary,
            cli_name: "canary",
            size_mb: 1024,
            ram_gb: 3,
            accuracy_stars: 4,
            languages: "25 European languages + Russian + Ukrainian",
            weights_licence_note: None,
        },
        "cohere" => ModelInfo {
            family: ModelFamily::Cohere,
            cli_name: "cohere",
            size_mb: 2048,
            ram_gb: 4,
            accuracy_stars: 4,
            languages: "14 widely-spoken languages (incl. Arabic)",
            weights_licence_note: None,
        },
        "gigaam-v3" => ModelInfo {
            family: ModelFamily::GigaAm,
            cli_name: "gigaam-v3",
            size_mb: 225,
            ram_gb: 2,
            accuracy_stars: 4,
            languages: "Russian, English",
            weights_licence_note: None,
        },
        "gigaam-v4-ctc" => ModelInfo {
            family: ModelFamily::GigaAm,
            cli_name: "gigaam-v4-ctc",
            size_mb: 242,
            ram_gb: 2,
            accuracy_stars: 4,
            languages: "Russian, English",
            weights_licence_note: Some("GigaAM v4 CTC weights: MIT + Apache-2.0"),
        },
        "gigaam-multilingual" => ModelInfo {
            family: ModelFamily::GigaAm,
            cli_name: "gigaam-multilingual",
            size_mb: 592,
            ram_gb: 3,
            accuracy_stars: 4,
            languages: "Russian, Kazakh, Kyrgyz, Uzbek, English",
            weights_licence_note: None,
        },
        "omni-asr-1b-ctc" => ModelInfo {
            family: ModelFamily::OmniAsr,
            cli_name: "omni-asr-1b-ctc",
            size_mb: 3788,
            ram_gb: 4,
            accuracy_stars: 3,
            languages: "1600+ languages (lowercase, no punctuation)",
            weights_licence_note: None,
        },
        _ => return None,
    })
}

/// Route a language code to the model AutoSubs' own README recommends
/// for it. Pure data lookup — it never downloads anything and never
/// claims a model is installed.
///
/// * `fa` (Persian): no specialist model exists in the table; Whisper
///   multilingual is the only route (AutoSubs lists 1000+ languages for
///   Whisper; Persian word-timing trust is UNPROVEN — same gap as the
///   whisperX agent recorded: no Persian alignment model is in the
///   default set, so word timings must be treated as `timing:"rough"`).
/// * `ru` → GigaAM v3 (most accurate for Russian per README).
/// * `kk` / `ky` / `uz` → GigaAM Multilingual (Whisper large-v3 scores
///   58–110% WER on Kazakh/Kyrgyz/Uzbek per the README).
/// * CJK (`zh`/`ja`/`ko`/`yue`) → SenseVoice.
/// * 25 European languages + `uk` → Parakeet.
/// * anything else → Omni-ASR fallback (1600+ languages).
pub fn route_model(lang: &str) -> ModelInfo {
    match lang {
        "ru" => lookup_model("gigaam-v3").unwrap(),
        "kk" | "ky" | "uz" => lookup_model("gigaam-multilingual").unwrap(),
        "zh" | "ja" | "ko" | "yue" => lookup_model("sense-voice").unwrap(),
        "en" | "fr" | "de" | "es" | "it" | "pt" | "nl" | "pl" | "uk" => {
            lookup_model("parakeet").unwrap()
        }
        // No specialist: Whisper multilingual, the AutoSubs default.
        _ => lookup_model("small").unwrap(),
    }
}

/// Word-level alignment via the optional MMS forced-aligner.
/// The MMS weights are CC BY-NC 4.0 (non-commercial only) and ~320 MB,
/// and none are present in this VM. Alignment is therefore always
/// refused here — a merge agent must not wire this to a download.
/// Callers that already hold measured word timings should use
/// [`crate::rust_form::autosubs::format::Word`] with [`crate::rust_form::autosubs::format::WordTiming::Aligned`]
/// directly instead of asking for alignment.
pub fn align_words() -> Result<()> {
    Err(DriverError::Unsupported(
        "word-level alignment needs the optional MMS forced-aligner weights (~320 MB, CC BY-NC 4.0, non-commercial only); no weights are present in this VM and none are downloaded — use caller-supplied measured word timings, or segment-level timing only".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_lookup_known_models() {
        assert_eq!(lookup_model("small").unwrap().size_mb, 480);
        assert_eq!(lookup_model("large-v3").unwrap().accuracy_stars, 4);
        assert_eq!(lookup_model("parakeet").unwrap().ram_gb, 2);
        assert_eq!(lookup_model("gigaam-multilingual").unwrap().size_mb, 592);
        assert_eq!(lookup_model("omni-asr-1b-ctc").unwrap().size_mb, 3788);
    }

    #[test]
    fn unknown_model_is_none_never_guessed() {
        assert!(lookup_model("whisper-xl").is_none());
        assert!(lookup_model("").is_none());
    }

    #[test]
    fn routing_picks_specialists() {
        assert_eq!(route_model("ru").cli_name, "gigaam-v3");
        assert_eq!(route_model("kk").cli_name, "gigaam-multilingual");
        assert_eq!(route_model("ky").cli_name, "gigaam-multilingual");
        assert_eq!(route_model("uz").cli_name, "gigaam-multilingual");
        assert_eq!(route_model("zh").cli_name, "sense-voice");
        assert_eq!(route_model("en").cli_name, "parakeet");
    }

    #[test]
    fn persian_routes_to_whisper_multilingual() {
        // No specialist model for fa; Whisper is the only route, and its
        // word timings stay "rough" until proven on real Persian speech.
        let m = route_model("fa");
        assert_eq!(m.family, ModelFamily::Whisper);
        assert_eq!(m.cli_name, "small");
    }

    #[test]
    fn unknown_language_falls_back_to_whisper() {
        assert_eq!(route_model("xx").family, ModelFamily::Whisper);
    }

    #[test]
    fn orukeet_and_gigaam_carry_licence_notes() {
        assert!(lookup_model("orukeet")
            .unwrap()
            .weights_licence_note
            .unwrap()
            .contains("CC BY-SA"));
        assert!(lookup_model("gigaam-v4-ctc")
            .unwrap()
            .weights_licence_note
            .unwrap()
            .contains("MIT"));
    }

    #[test]
    fn mms_aligner_is_refused() {
        let err = align_words().unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
        assert!(err.to_string().contains("CC BY-NC"));
    }
}
