//! Kokoro v1.0 voices.
//!
//! Source: the 54 voice files shipped in `kokoro.js/voices/` in the repo
//! (`<name>.bin`, one per voice) plus the HF model card ("8 & 54" —
//! 8 languages, 54 voices in v1.0). A voice name is
//! `<lang><gender>_<name>`: the first letter is the language code, the
//! second letter is `f` (female) or `m` (male). `KPipeline` enforces
//! that the voice starts with the pipeline's lang code; this module
//! enforces the same rule without running any model code.

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::rust_form::kokoro::{LangCode};

/// All 54 v1.0 voice names, as shipped in `kokoro.js/voices/`.
pub const VOICES_V1_0: [&str; 54] = [
    "af_alloy", "af_aoede", "af_bella", "af_heart", "af_jessica", "af_kore", "af_nicole",
    "af_nova", "af_river", "af_sarah", "af_sky", "am_adam", "am_echo", "am_eric", "am_fenrir",
    "am_liam", "am_michael", "am_onyx", "am_puck", "am_santa", "bf_alice", "bf_emma",
    "bf_isabella", "bf_lily", "bm_daniel", "bm_fable", "bm_george", "bm_lewis", "ef_dora",
    "em_alex", "em_santa", "ff_siwis", "hf_alpha", "hf_beta", "hm_omega", "hm_psi", "if_sara",
    "im_nicola", "jf_alpha", "jf_gongitsune", "jf_nezumi", "jf_tebukuro", "jm_kumo", "pf_dora",
    "pm_alex", "pm_santa", "zf_xiaobei", "zf_xiaoni", "zf_xiaoxiao", "zf_xiaoyi", "zm_yunjian",
    "zm_yunxi", "zm_yunxia", "zm_yunyang",
];

/// Voice gender, from the second letter of the voice name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gender {
    Female,
    Male,
}

/// One named Kokoro voice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Voice {
    /// Full name, e.g. `af_heart`.
    pub name: String,
    /// Language, from the first letter.
    pub lang: LangCode,
    /// Gender, from the second letter.
    pub gender: Gender,
}

impl Voice {
    /// Parse and validate a voice name: it must be one of the 54 v1.0
    /// voices, and its language must match `lang` (the `KPipeline`
    /// rule: "voice must start with the lang code").
    pub fn parse(name: &str, lang: LangCode) -> Result<Voice> {
        let lower = name.trim().to_ascii_lowercase();
        if !VOICES_V1_0.contains(&lower.as_str()) {
            return Err(DriverError::Input(format!(
                "unknown Kokoro voice {name:?}; v1.0 ships 54 voices"
            )));
        }
        let mut chars = lower.chars();
        let lang_char = chars.next().unwrap();
        let gender_char = chars.next().unwrap();
        if lang_char != lang.code() {
            return Err(DriverError::Input(format!(
                "voice {name:?} is language {lang_char}, not {0} ({1}); \
                 a voice must start with the pipeline lang code",
                lang.code(),
                lang.name()
            )));
        }
        let gender = match gender_char {
            'f' => Gender::Female,
            'm' => Gender::Male,
            _ => {
                return Err(DriverError::Input(format!(
                    "voice {name:?} has unknown gender letter {gender_char}"
                )))
            }
        };
        Ok(Voice { name: lower, lang, gender })
    }

    /// All voices for one language.
    pub fn for_lang(lang: LangCode) -> Vec<&'static str> {
        VOICES_V1_0
            .iter()
            .copied()
            .filter(|v| v.starts_with(lang.code()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fifty_four_voices() {
        assert_eq!(VOICES_V1_0.len(), 54);
    }

    #[test]
    fn default_voice_parses() {
        let v = Voice::parse("af_heart", LangCode::AmericanEnglish).unwrap();
        assert_eq!(v.gender, Gender::Female);
        assert_eq!(v.lang, LangCode::AmericanEnglish);
    }

    #[test]
    fn voice_lang_mismatch_is_input() {
        let err = Voice::parse("af_heart", LangCode::BritishEnglish).unwrap_err();
        assert!(matches!(err, DriverError::Input(_)));
    }

    #[test]
    fn unknown_voice_is_input() {
        assert!(Voice::parse("af_nonexistent", LangCode::AmericanEnglish).is_err());
    }

    #[test]
    fn voices_per_language() {
        assert_eq!(Voice::for_lang(LangCode::AmericanEnglish).len(), 20);
        assert_eq!(Voice::for_lang(LangCode::BritishEnglish).len(), 8);
        assert_eq!(Voice::for_lang(LangCode::French).len(), 1);
        assert_eq!(Voice::for_lang(LangCode::MandarinChinese).len(), 8);
    }
}
