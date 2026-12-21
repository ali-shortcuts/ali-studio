//! Language codes for Kokoro v1.0.
//!
//! Source: `KPipeline` in `kokoro/pipeline.py` (`LANG_CODES` + `ALIASES`)
//! and the README's language table. Nine lang codes across 8 languages
//! (American + British English share one language), 54 voices. There is
//! NO Persian (`fa`) entry anywhere in the repo: no lang code, no voice
//! prefix, no misaki G2P for Persian. `from_code("fa")` is an `Input`
//! error, by design.


use crate::driver_common::DriverError;
use crate::rust_form::Result;
/// One Kokoro language. The single-letter code is the first letter of
/// every voice name in that language (e.g. `af_heart` -> `A`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LangCode {
    /// American English (`a`, `en-us`).
    AmericanEnglish,
    /// British English (`b`, `en-gb`).
    BritishEnglish,
    /// Spanish (`e`, `es`).
    Spanish,
    /// French (`f`, `fr-fr`).
    French,
    /// Hindi (`h`, `hi`).
    Hindi,
    /// Italian (`i`, `it`).
    Italian,
    /// Japanese (`j`, `ja`). Needs `misaki[ja]`.
    Japanese,
    /// Brazilian Portuguese (`p`, `pt-br`).
    BrazilianPortuguese,
    /// Mandarin Chinese (`z`, `zh`). Needs `misaki[zh]`.
    MandarinChinese,
}

impl LangCode {
    /// The single-letter code used by `KPipeline(lang_code=...)`.
    pub fn code(self) -> char {
        match self {
            LangCode::AmericanEnglish => 'a',
            LangCode::BritishEnglish => 'b',
            LangCode::Spanish => 'e',
            LangCode::French => 'f',
            LangCode::Hindi => 'h',
            LangCode::Italian => 'i',
            LangCode::Japanese => 'j',
            LangCode::BrazilianPortuguese => 'p',
            LangCode::MandarinChinese => 'z',
        }
    }

    /// Human name, as in `LANG_CODES`.
    pub fn name(self) -> &'static str {
        match self {
            LangCode::AmericanEnglish => "American English",
            LangCode::BritishEnglish => "British English",
            LangCode::Spanish => "Spanish",
            LangCode::French => "French",
            LangCode::Hindi => "Hindi",
            LangCode::Italian => "Italian",
            LangCode::Japanese => "Japanese",
            LangCode::BrazilianPortuguese => "Brazilian Portuguese",
            LangCode::MandarinChinese => "Mandarin Chinese",
        }
    }

    /// Whether this language needs an extra G2P install beyond `misaki[en]`.
    pub fn extra_g2p(self) -> Option<&'static str> {
        match self {
            LangCode::Japanese => Some("misaki[ja]"),
            LangCode::MandarinChinese => Some("misaki[zh]"),
            _ => None,
        }
    }

    /// All nine lang codes (8 languages — American and British English
    /// are two codes for one language, which is why the model card says
    /// "8 & 54").
    pub fn all() -> [LangCode; 9] {
        [
            LangCode::AmericanEnglish,
            LangCode::BritishEnglish,
            LangCode::Spanish,
            LangCode::French,
            LangCode::Hindi,
            LangCode::Italian,
            LangCode::Japanese,
            LangCode::BrazilianPortuguese,
            LangCode::MandarinChinese,
        ]
    }

    /// Parse a lang code the way `KPipeline.__init__` does: lower-case,
    /// then apply the `ALIASES` table. Unknown codes — including `fa`
    /// (Persian) — are `Input` errors, never silently mapped.
    pub fn from_code(code: &str) -> Result<LangCode> {
        let lower = code.trim().to_ascii_lowercase();
        if lower == "fa" || lower == "per" || lower == "fas" || lower == "persian" {
            return Err(DriverError::Input(
                "Persian (fa) is not a Kokoro language: no lang code, no voice, \
                 and no Persian G2P in misaki; use a Whisper-based voiceover \
                 path instead"
                    .to_string(),
            ));
        }
        let aliased = match lower.as_str() {
            "en-us" => "a",
            "en-gb" => "b",
            "es" => "e",
            "fr-fr" => "f",
            "hi" => "h",
            "it" => "i",
            "pt-br" => "p",
            "ja" => "j",
            "zh" => "z",
            other => other,
        };
        let single: Vec<char> = aliased.chars().collect();
        if single.len() != 1 {
            return Err(DriverError::Input(format!(
                "unknown Kokoro lang code {code:?}; known: a, b, e, f, h, i, j, p, z"
            )));
        }
        match single[0] {
            'a' => Ok(LangCode::AmericanEnglish),
            'b' => Ok(LangCode::BritishEnglish),
            'e' => Ok(LangCode::Spanish),
            'f' => Ok(LangCode::French),
            'h' => Ok(LangCode::Hindi),
            'i' => Ok(LangCode::Italian),
            'j' => Ok(LangCode::Japanese),
            'p' => Ok(LangCode::BrazilianPortuguese),
            'z' => Ok(LangCode::MandarinChinese),
            _ => Err(DriverError::Input(format!(
                "unknown Kokoro lang code {code:?}; known: a, b, e, f, h, i, j, p, z"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nine_lang_codes_eight_languages() {
        assert_eq!(LangCode::all().len(), 9);
    }

    #[test]
    fn aliases_resolve() {
        assert_eq!(LangCode::from_code("en-us").unwrap(), LangCode::AmericanEnglish);
        assert_eq!(LangCode::from_code("en-gb").unwrap(), LangCode::BritishEnglish);
        assert_eq!(LangCode::from_code("pt-br").unwrap(), LangCode::BrazilianPortuguese);
        assert_eq!(LangCode::from_code("A").unwrap(), LangCode::AmericanEnglish);
    }

    #[test]
    fn persian_is_refused_as_input() {
        let err = LangCode::from_code("fa").unwrap_err();
        assert!(matches!(err, DriverError::Input(_)));
        assert!(format!("{err}").contains("Persian"));
        assert!(LangCode::from_code("persian").is_err());
    }

    #[test]
    fn unknown_code_is_input() {
        assert!(LangCode::from_code("de").is_err());
        assert!(LangCode::from_code("").is_err());
    }

    #[test]
    fn extra_g2p_only_for_ja_zh() {
        assert_eq!(LangCode::Japanese.extra_g2p(), Some("misaki[ja]"));
        assert_eq!(LangCode::MandarinChinese.extra_g2p(), Some("misaki[zh]"));
        assert_eq!(LangCode::AmericanEnglish.extra_g2p(), None);
    }
}
