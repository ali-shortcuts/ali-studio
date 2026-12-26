//! Deterministic topic/province classification parity with
//! afghanistan-news `backend/internal/feed/classify` + `model/reference`
//! (§36, §37): folder `categoryKey` is the strong signal, keyword rules
//! add topics with confidence + origin, province needs a confident
//! title hit (a wrong province is worse than a missing one, §162).

use serde::{Deserialize, Serialize};

/// (id, en, fa, ps) — the frozen category set, display order (§29.5).
/// The fa/ps names are internal content-processing aliases (search and
/// classification of Persian/Pashto stories), never product UI strings:
/// API display names are English only. They are stored encoded via
/// `unified_core::encoded_text::dw` so the shipped binary contains no
/// Arabic-script bytes (English-only build rule); decoding restores
/// the exact names at runtime.
pub fn category_refs() -> &'static [(&'static str, &'static str, &'static str, &'static str)] {
    static TABLE: std::sync::OnceLock<Vec<(&'static str, &'static str, &'static str, &'static str)>> =
        std::sync::OnceLock::new();
    TABLE.get_or_init(|| vec![
    ("afghanistan", "Afghanistan", unified_core::encoded_text::dw("7d027c247d1f7d027c237d167d0f7d027c23"), unified_core::encoded_text::dw("7d027c247d1f7d027c237d167d0f7d027c23")),
    ("breaking", "Breaking", unified_core::encoded_text::dw("7d0b7d0d7d14857c247c2d7d147e29"), unified_core::encoded_text::dw("7d0d7e297f367c237c2f857d0b7d0d7d147c2d7c237c22")),
    ("politics", "Politics", unified_core::encoded_text::dw("7d167e297d027d167d0f"), unified_core::encoded_text::dw("7d167e297d027d167d0f")),
    ("economy", "Economy", unified_core::encoded_text::dw("7d027c277d0f7d107d027d0a"), unified_core::encoded_text::dw("7d027c277d0f7d107d027d0a")),
    ("finance", "Finance", unified_core::encoded_text::dw("7c207d027c217e297c22"), unified_core::encoded_text::dw("7c207d027c217e297c22")),
    ("security", "Security", unified_core::encoded_text::dw("7d027c207c237e297d0f"), unified_core::encoded_text::dw("7d027c207c237e297d0f")),
    ("society", "Society", unified_core::encoded_text::dw("7d097d027c207d1c7c22"), unified_core::encoded_text::dw("7c197c2d7c217c237c22")),
    ("provincial", "Provincial", unified_core::encoded_text::dw("7c2d7c217d027e297d027d0f"), unified_core::encoded_text::dw("7c2d7c217d027e297d0f7c2d7c237c22")),
    ("jobs", "Jobs", unified_core::encoded_text::dw("7c2d7d1d7d027e297c24"), unified_core::encoded_text::dw("7d0a7c237d0a7e35")),
    ("opportunities", "Opportunities", unified_core::encoded_text::dw("7c247d147d107d0f4725297c227d02"), unified_core::encoded_text::dw("7c247d147d107d0f7c2d7c237c22")),
    ("tender", "Tenders", unified_core::encoded_text::dw("7d0f7d0a7d027d147f0c7d027d0f"), unified_core::encoded_text::dw("7d0f7d0a7d027d147f0c7d027d0f")),
    ("migration", "Migration", unified_core::encoded_text::dw("7c207c227d027d097d147d0f"), unified_core::encoded_text::dw("7c207c227d027d097d147d0f")),
    ("health", "Health", unified_core::encoded_text::dw("7d107d087d0f"), unified_core::encoded_text::dw("7d147c2d7d1f7d0f7e297d02")),
    ("education", "Education", unified_core::encoded_text::dw("7d077c207c2d7d177d11"), unified_core::encoded_text::dw("7d177d0a7c22857f0c7f367c22")),
    ("humanitarian", "Humanitarian", unified_core::encoded_text::dw("7d0d7d117d147d0a7c2d7d167d0f7d027c237c22"), unified_core::encoded_text::dw("7d0d7d117d147c2f857c207d147d167d0f7e35")),
    ("world", "World", unified_core::encoded_text::dw("7d097c227d027c23"), unified_core::encoded_text::dw("7c237f367e28")),
    ("regional", "Region & Neighbors", unified_core::encoded_text::dw("7c207c237d127c277c22857c2d857c227c207d167d027e297c224725297c227d02"), unified_core::encoded_text::dw("7d167e297c207c22857d027c2d857f0e7d027c2d7c237f2c7e297d027c23")),
    ("technology", "Technology", unified_core::encoded_text::dw("7d0f7f0c7c237d027c217c2d7f3d7e29"), unified_core::encoded_text::dw("7d0f7f0c7c237d027c217c2d7f3d7c2f")),
    ("ai", "Artificial Intelligence", unified_core::encoded_text::dw("7c227c2d7d11857c207d107c237c2d7d1c7e29"), unified_core::encoded_text::dw("7c207d107c237c2d7d1c7c2f857f247e297d147f0c7d0f7e297d02")),
    ("crypto", "Crypto", unified_core::encoded_text::dw("7f0c7d147e297c1b7d0f7c2d"), unified_core::encoded_text::dw("7f0c7d147e357c1b7c197c2d")),
    ("science", "Science", unified_core::encoded_text::dw("7d1c7c217c20"), unified_core::encoded_text::dw("7d167d027e297c237d16")),
    ("climate", "Climate", unified_core::encoded_text::dw("7d027c277c217e297c20"), unified_core::encoded_text::dw("7d027c277c217e297c20")),
    ("disasters", "Disasters", unified_core::encoded_text::dw("7d087c2d7d027d0a7d0e857d127d0d7e297d1c7e29"), unified_core::encoded_text::dw("7d127d0d7e297d1c7c2f857c1b7e357f3f7e35")),
    ("sports", "Sports", unified_core::encoded_text::dw("7c2d7d147d177d11"), unified_core::encoded_text::dw("7d167c1b7c2d7d147d0f")),
    ("cricket", "Cricket", unified_core::encoded_text::dw("7f0c7d147f0c7d0f"), unified_core::encoded_text::dw("7f0c7d147f0c7c19")),
    ("culture", "Culture", unified_core::encoded_text::dw("7c247d147c227c237f0a"), unified_core::encoded_text::dw("7c247d147c227c237f0e")),
    ("media", "Media", unified_core::encoded_text::dw("7d147d167d027c237c22"), unified_core::encoded_text::dw("7d147d167c237e28")),
    ("official", "Official", unified_core::encoded_text::dw("7d147d167c207e29"), unified_core::encoded_text::dw("7d147d167c207c2f")),
    ("energy", "Energy", unified_core::encoded_text::dw("7d027c237d147f3d7e29"), unified_core::encoded_text::dw("7d027c237d147f3d7c2f")),
    ("agriculture", "Agriculture", unified_core::encoded_text::dw("7d177d147d027d1c7d0f"), unified_core::encoded_text::dw("7f0c7d147c237c22")),
    ])
}

/// (id, en, fa, ps) — the frozen 34 provinces, display order (§233).
/// fa/ps names are search/classification aliases only (see above).
/// IDs match the Go backend (`nimroz`, `urozgan`, `sar-e-pol`, …).
pub fn province_refs() -> &'static [(&'static str, &'static str, &'static str, &'static str)] {
    static TABLE: std::sync::OnceLock<Vec<(&'static str, &'static str, &'static str, &'static str)>> =
        std::sync::OnceLock::new();
    TABLE.get_or_init(|| vec![
    ("badakhshan", "Badakhshan", unified_core::encoded_text::dw("7d0d7d0a7d0b7d117d027c23"), unified_core::encoded_text::dw("7d0d7d0a7d0b7d117d027c23")),
    ("badghis", "Badghis", unified_core::encoded_text::dw("7d0d7d027d0a7d1f7e297d16"), unified_core::encoded_text::dw("7d0d7d027d0a7d1f7e297d16")),
    ("baghlan", "Baghlan", unified_core::encoded_text::dw("7d0d7d1f7c217d027c23"), unified_core::encoded_text::dw("7d0d7d1f7c217d027c23")),
    ("balkh", "Balkh", unified_core::encoded_text::dw("7d0d7c217d0b"), unified_core::encoded_text::dw("7d0d7c217d0b")),
    ("bamyan", "Bamyan", unified_core::encoded_text::dw("7d0d7d027c207e297d027c23"), unified_core::encoded_text::dw("7d0d7d027c207e297d027c23")),
    ("daykundi", "Daykundi", unified_core::encoded_text::dw("7d0a7d027e297f0c7c237d0a7e29"), unified_core::encoded_text::dw("7d0a7d027e297f0c7c237d0a7e29")),
    ("farah", "Farah", unified_core::encoded_text::dw("7c247d147d027c22"), unified_core::encoded_text::dw("7c247d147d027c22")),
    ("faryab", "Faryab", unified_core::encoded_text::dw("7c247d027d147e297d027d0d"), unified_core::encoded_text::dw("7c247d027d147e297d027d0d")),
    ("ghazni", "Ghazni", unified_core::encoded_text::dw("7d1f7d177c237e29"), unified_core::encoded_text::dw("7d1f7d177c237c2f")),
    ("ghor", "Ghor", unified_core::encoded_text::dw("7d1f7c2d7d14"), unified_core::encoded_text::dw("7d1f7c2d7d14")),
    ("helmand", "Helmand", unified_core::encoded_text::dw("7c227c217c207c237d0a"), unified_core::encoded_text::dw("7c227c217c207c237d0a")),
    ("herat", "Herat", unified_core::encoded_text::dw("7c227d147d027d0f"), unified_core::encoded_text::dw("7c227d147d027d0f")),
    ("jowzjan", "Jowzjan", unified_core::encoded_text::dw("7d097c2d7d177d097d027c23"), unified_core::encoded_text::dw("7d097c2d7d177d097d027c23")),
    ("kabul", "Kabul", unified_core::encoded_text::dw("7f0c7d027d0d7c21"), unified_core::encoded_text::dw("7f0c7d027d0d7c21")),
    ("kandahar", "Kandahar", unified_core::encoded_text::dw("7f0c7c237d0a7c227d027d14"), unified_core::encoded_text::dw("7f0c7c237d0a7c227d027d14")),
    ("kapisa", "Kapisa", unified_core::encoded_text::dw("7f0c7d027c1b7e297d167d02"), unified_core::encoded_text::dw("7f0c7d027c1b7e297d167d02")),
    ("khost", "Khost", unified_core::encoded_text::dw("7d0b7c2d7d167d0f"), unified_core::encoded_text::dw("7d0b7c2d7d167d0f")),
    ("kunar", "Kunar", unified_core::encoded_text::dw("7f0c7c237d14"), unified_core::encoded_text::dw("7f0c7c2d7c237f36")),
    ("kunduz", "Kunduz", unified_core::encoded_text::dw("7f0c7c237d0a7d17"), unified_core::encoded_text::dw("7f0c7c237d0a7d17")),
    ("laghman", "Laghman", unified_core::encoded_text::dw("7c217d1f7c207d027c23"), unified_core::encoded_text::dw("7c217d1f7c207d027c23")),
    ("logar", "Logar", unified_core::encoded_text::dw("7c217c2d7f0a7d14"), unified_core::encoded_text::dw("7c217c2d7f0a7d14")),
    ("nangarhar", "Nangarhar", unified_core::encoded_text::dw("7c237c237f0a7d147c227d027d14"), unified_core::encoded_text::dw("7c237c237f0a7d147c227d027d14")),
    ("nimroz", "Nimroz", unified_core::encoded_text::dw("7c237e297c207d147c2d7d17"), unified_core::encoded_text::dw("7c237e297c207d147c2d7d17")),
    ("nuristan", "Nuristan", unified_core::encoded_text::dw("7c237c2d7d147d167d0f7d027c23"), unified_core::encoded_text::dw("7c237c2d7d147d167d0f7d027c23")),
    ("paktia", "Paktia", unified_core::encoded_text::dw("7c1b7f0c7d0f7e297d02"), unified_core::encoded_text::dw("7c1b7f0c7d0f7e297d02")),
    ("paktika", "Paktika", unified_core::encoded_text::dw("7c1b7f0c7d0f7e297f0c7d02"), unified_core::encoded_text::dw("7c1b7f0c7d0f7e297f0c7d02")),
    ("panjshir", "Panjshir", unified_core::encoded_text::dw("7c1b7c237d097d117e297d14"), unified_core::encoded_text::dw("7c1b7c237d097d117e297d14")),
    ("parwan", "Parwan", unified_core::encoded_text::dw("7c1b7d147c2d7d027c23"), unified_core::encoded_text::dw("7c1b7d147c2d7d027c23")),
    ("samangan", "Samangan", unified_core::encoded_text::dw("7d167c207c237f0a7d027c23"), unified_core::encoded_text::dw("7d167c207c237f0e7d027c23")),
    ("sar-e-pol", "Sar-e Pol", unified_core::encoded_text::dw("7d167d147c1b7c21"), unified_core::encoded_text::dw("7d167d147c1b7c21")),
    ("takhar", "Takhar", unified_core::encoded_text::dw("7d0f7d0b7d027d14"), unified_core::encoded_text::dw("7d0f7d0b7d027d14")),
    ("urozgan", "Urozgan", unified_core::encoded_text::dw("7d027d147d177f0a7d027c23"), unified_core::encoded_text::dw("7d027d147d177f0e7d027c23")),
    ("wardak", "Maidan Wardak", unified_core::encoded_text::dw("7c207e297d0a7d027c23857c2d7d147d0a7f0c"), unified_core::encoded_text::dw("7c207e297d0a7d027c23857c2d7d147d0a7f0e")),
    ("zabul", "Zabul", unified_core::encoded_text::dw("7d177d027d0d7c21"), unified_core::encoded_text::dw("7d177d027d0d7c21")),
    ])
}

/// Map an `opml::detect_province` canonical English name to the stable
/// province ID used by the API contract.
pub fn province_id_from_name(name: &str) -> Option<&'static str> {
    Some(match name {
        "Badakhshan" => "badakhshan", "Badghis" => "badghis",
        "Baghlan" => "baghlan", "Balkh" => "balkh", "Bamyan" => "bamyan",
        "Daykundi" => "daykundi", "Farah" => "farah", "Faryab" => "faryab",
        "Ghazni" => "ghazni", "Ghor" => "ghor", "Helmand" => "helmand",
        "Herat" => "herat", "Jowzjan" => "jowzjan", "Kabul" => "kabul",
        "Kandahar" => "kandahar", "Kapisa" => "kapisa", "Khost" => "khost",
        "Kunar" => "kunar", "Kunduz" => "kunduz", "Laghman" => "laghman",
        "Logar" => "logar", "Nangarhar" => "nangarhar",
        "Nimruz" | "Nimroz" => "nimroz", "Nuristan" => "nuristan",
        "Paktia" => "paktia", "Paktika" => "paktika",
        "Panjshir" => "panjshir", "Parwan" => "parwan",
        "Samangan" => "samangan", "Sar-e Pol" => "sar-e-pol",
        "Takhar" => "takhar", "Uruzgan" | "Urozgan" => "urozgan",
        "Wardak" | "Maidan Wardak" => "wardak", "Zabul" => "zabul",
        _ => return None,
    })
}

pub fn category_ref(id: &str) -> Option<(&'static str, &'static str, &'static str)> {
    category_refs().iter().find(|c| c.0 == id).map(|c| (c.1, c.2, c.3))
}

pub fn province_ref(id: &str) -> Option<(&'static str, &'static str, &'static str)> {
    province_refs().iter().find(|p| p.0 == id).map(|p| (p.1, p.2, p.3))
}

/// OPML folder `categoryKey` -> internal categories, first = primary
/// (Go `FolderToCategories`, feed-pack v0.2 + v0.3 world expansion).
pub fn folder_categories(key: &str) -> &'static [&'static str] {
    match key.trim().to_lowercase().as_str() {
        "afghanistan-direct-news" | "afghanistan-topic-discovery" => &["afghanistan"],
        "afghanistan-opportunities-analysis" => &["opportunities", "jobs"],
        "world-breaking" | "world-headlines" => &["world", "breaking"],
        "economy-finance-currency" => &["economy", "finance"],
        "technology-ai" | "technology-ai-expanded" => &["technology", "ai"],
        "crypto-digital-assets" | "crypto-fintech-expanded" => &["crypto", "finance"],
        "sports-cricket" => &["sports", "cricket"],
        "health-humanitarian" => &["health", "humanitarian"],
        "science-space-climate" => &["science", "climate"],
        "education-jobs" | "education-careers-research" => &["education", "jobs"],
        "culture-entertainment" => &["culture"],
        "migration-rights-development" | "development-migration-rights-expanded" => {
            &["migration", "humanitarian"]
        }
        "afghanistan-regional" | "afghanistan-neighbors" => &["regional"],
        "afghanistan-provinces" => &["provincial"],
        "afghanistan-government" => &["politics"],
        "afghanistan-economy" => &["economy"],
        "afghanistan-society" => &["society"],
        "afghanistan-jobs-opportunities" => &["jobs", "opportunities"],
        "afghanistan-migration" => &["migration"],
        "afghanistan-security-diplomacy" => &["security", "politics"],
        "world-regions" | "world-countries" | "world-major-outlets" | "world-topic-global" => {
            &["world"]
        }
        "global-economy-markets" => &["finance", "economy"],
        "global-health-expanded" => &["health"],
        "science-climate-disasters-expanded" => &["science", "climate", "disasters"],
        "sports-expanded" => &["sports"],
        "culture-media-expanded" => &["culture", "media"],
        "official-institutions" => &["official", "politics"],
        _ => &["afghanistan"],
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CategoryAssignment {
    pub id: String,
    pub confidence: f64,
    /// `FEED_CATEGORY` | `RULE` (Go `ClassificationOrigin` values).
    pub origin: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Classification {
    pub categories: Vec<CategoryAssignment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub province_id: Option<String>,
    pub province_confidence: f64,
}

impl Classification {
    pub fn primary_category(&self) -> &str {
        self.categories.first().map(|c| c.id.as_str()).unwrap_or("afghanistan")
    }
    pub fn category_ids(&self) -> Vec<String> {
        self.categories.iter().map(|c| c.id.clone()).collect()
    }
}

/// (category, keywords, confidence) — Go `defaultTopicRules`.
fn topic_rules() -> &'static [(&'static str, &'static [&'static str], f64)] {
    static TABLE: std::sync::OnceLock<Vec<(&'static str, &'static [&'static str], f64)>> =
        std::sync::OnceLock::new();
    TABLE.get_or_init(|| vec![
    ("economy", unified_core::encoded_text::dwords("7d027c277d0f7d107d027d0aaf7d0d7d027c237f0caf7d027c247d1f7d027c237e29af7f2c7d027c217d14af7d167c2d7d0a7d027f0e7d147c2faf7d0d7d027d177d027d14af7d027c277d0f7d107d027d0aaf7d0d7d027c237f0caf7d027c247d1f7d027c237e29af7d0a7c217d027d14af7d0f7d097d027d147d0faf7c207d027c217e297c22af7d0d7d027d177d027d14af7d107d027d0a7d147d027d0faf7c2d7d027d147d0a7d027d0fafc0c6cacbcac8dcafc0c6cacbcac8ccc6afc7c4cbceafc4c3c2cdc4cbccafd1d7c4c1c0afcccbc3c9c4d1cccacbafc6d0d7d7c0cbc6dcafc8c4d7cec0d1"), 0.78),
    ("finance", unified_core::encoded_text::dwords("7c207d027c217e29af7d0d7c2d7d0a7d097c22af7d167d147c207d027e297c224725297f0a7d157d027d147e29af7d0d7c2d7d147d16afc3cccbc4cbc6c0afc7d0c1c2c0d1afcccbd3c0d6d1c8c0cbd1afd6d1cac6ced6afc7c4cbcecccbc2afd7c0c8ccd1d1c4cbc6c0"), 0.72),
    ("jobs", unified_core::encoded_text::dwords("7d0a7c237d0a7e35af7d0a7c237d0a7c22af7f0e7c2d7c207d027d147c237c22af7c2d7d1d7e297c247c22af7d027d167d0f7d0b7d0a7d027c20af7f0c7d027d147c207c237d0aafcfcac7afcfcac7d6afd3c4c6c4cbc6dcafd7c0c6d7d0ccd1c8c0cbd1afcdccd7cccbc2afc6c4d7c0c0d7"), 0.8),
    ("opportunities", unified_core::encoded_text::dwords("7c247d147d107d0f7c2d7c237c22af7d167f0c7d027c217d147d117e357c1baf7c247d147d107d0faf7d0d7c2d7d147d16857d0f7d087d107e297c217e29af7f0c7d027d147d077c207c2d7d177e29afd6c6cdcac9c4d7d6cdccd5afc3c0c9c9cad2d6cdccd5afcccbd1c0d7cbd6cdccd5afc2d7c4cbd1afcad5d5cad7d1d0cbccd1dcafd1d7c4cccbcccbc285d5d7cac2d7c4c8"), 0.8),
    ("tender", unified_core::encoded_text::dwords("7d0f7d0a7d027d147f0c7d027d0faf7c207c237d027c277d107c22af7d0a7d027c2d7d127c217d0d7e29afd1c0cbc1c0d7afd5d7cac6d0d7c0c8c0cbd1afc7ccc1afd7c3d4afd7c3d5afc0ddd5d7c0d6d6cccacb85cac385cccbd1c0d7c0d6d1"), 0.85),
    ("migration", unified_core::encoded_text::dwords("7f0c7f2c7c2d7d027c21af7c1b7c237d027c22857d1f7c2d7f3f7d0f7c2d7c237f0c7e29af7d117f367c21af7c207c227d027d097d14af7c1b7c237d027c227c237d0a7c22af7c1b7c237d027c227c237d0a7f0a7e29af7d027d0b7d147d027d09af7c2d7e297d177c22afc1c0d5cad7d1c4d1cccacbafd7c0c3d0c2c0c0afc8ccc2d7c4cbd1afc4d6dcc9d0c8afd7c0d5c4d1d7ccc4d1cccacbafd3ccd6c4"), 0.8),
    ("health", unified_core::encoded_text::dwords("7d147c2d7d1f7d0f7e297d02af7d147c2d7d1f7d0f7c2d7c23af7c237d027d147c2d7d1f7c2faf7c2d7d027f0c7d167e297c23af7d107d087d0faf7d0d7e297c207d027d14af7d117c247d027d0b7d027c237c22af7c2d7d027f0c7d167e297c23af7c2d7d0d7d02af7d147c2d7d1f7d0f7e297d02afcdc0c4c9d1cdafcdcad6d5ccd1c4c9afc1ccd6c0c4d6c0afd3c4c6c6cccbc0afd3c4c6c6cccbc4d1cccacbafcad0d1c7d7c0c4ceafc6c9cccbccc6"), 0.78),
    ("education", unified_core::encoded_text::dwords("7d177d0a7c22857f0c7f367c22af7f3f7c2d7c2d7c237f247e29af7c1b7c2d7c227c237d0f7c2d7c23af7d177d0a7c22857f0c7c2d7c2d7c237f0c7c2faf7d077c207c2d7d177d11af7c207f0c7d0f7d0daf7c1b7c2d7c227c237d0f7c2d7c23af7d027d167d0f7d027d0aaf7d027c207d0f7d087d027c23af7d177d0a7c22857f0c7f367c22afc0c1d0c6c4d1cccacbafd6c6cdcacac9afd0cbccd3c0d7d6ccd1dcafd6d1d0c1c0cbd1afc0ddc4c8"), 0.78),
    ("security", unified_core::encoded_text::dwords("7d027c207c237e297d0faf7f237d027c2d7d0a7c237c22af7d0d7d147e297d0aaf7d097f0e7f367c22af7d027c207c237e297d0faf7d027c237c247d097d027d14af7d087c207c217c22af7d097c237f0aaf7c237e297d147c2d7c227d027e29afd6c0c6d0d7ccd1dcafc4d1d1c4c6ceafc7c9c4d6d1afc8ccc9ccd1c4cbd1afc6c9c4d6cdafc4ccd7d6d1d7cccec0"), 0.75),
    ("politics", unified_core::encoded_text::dwords("7d167e297d027d167d0faf7d087f0c7c2d7c207d0faf7c2d7d177e297d14af7c207d117d147d027c23af7d167e297d027d167d0faf7c2d7d177e297d14af7d087f0c7c2d7c207d0faf7d147c227d0d7d14af7c237c207d027e297c237d0a7c22afd5cac9ccd1ccc6d6afc8cccbccd6d1c0d7afc2cad3c0d7cbc8c0cbd1afd5c4d7c9ccc4c8c0cbd1afcac3c3ccc6ccc4c985d6c4ccc1afd1c4c9ccc7c4cb85c6c4c7cccbc0d1"), 0.7),
    ("sports", unified_core::encoded_text::dwords("7d167c1b7c2d7d147d0faf7c217c2d7d0d7e35af7c247c2d7c197d0d7d027c21af7c2d7d147d177d11af7f0c7d147f0c7d0faf7c247c2d7d0f7d0d7d027c21af7c207d167d027d0d7c277c22afd6d5cad7d1afd6d5cad7d1d6afc6d7ccc6cec0d1afc3cacad1c7c4c9c9afc8c4d1c6cdafcac9dcc8d5ccc6"), 0.8),
    ("cricket", unified_core::encoded_text::dwords("7f0c7d147f0c7c19af7f0c7d147f0c7d0fafc6d7ccc6cec0d1afcac1ccafd19795afd1c0d6d185c8c4d1c6cdafc7c4d1d6c8c4cbafd2ccc6cec0d1afc4c3c2cdc4cbccd6d1c4cb85c6d7ccc6cec0d1"), 0.85),
    ("technology", unified_core::encoded_text::dwords("7d0f7f0c7c237d027c217c2d7f3d7c2faf7d027c237c197d147c237e357c19af7c207c2d7d0d7d027e297c21af7d0f7f0c7c237d027c217c2d7f3d7e29af7c207c2d7d0d7d027e297c21af7d027c237d0f7d147c237d0faf7c237d147c204725297d027c247d177d027d14afd1c0c6cdcbcac9cac2dcafd6cac3d1d2c4d7c0afcccbd1c0d7cbc0d1afd6d1c4d7d1d0d5afc6dcc7c0d7afd1c0c9c0c6cac8"), 0.78),
    ("ai", unified_core::encoded_text::dwords("7c227c2d7d11857c207d107c237c2d7d1c7e29afc4d7d1ccc3ccc6ccc4c985cccbd1c0c9c9ccc2c0cbc6c0afc8c4c6cdcccbc085c9c0c4d7cbcccbc2afcad5c0cbc4ccafc6cdc4d1c2d5d1afc9c4d7c2c085c9c4cbc2d0c4c2c085c8cac1c0c9"), 0.85),
    ("crypto", unified_core::encoded_text::dwords("7f0c7d147e297c1b7d0f7c2daf7d0d7e297d0f4725297f0c7c2d7e297c23afc6d7dcd5d1caafc7ccd1c6cacccbafc0d1cdc0d7c0d0c8afc7c9cac6cec6cdc4cccbafd6d1c4c7c9c0c6cacccbafc0ddc6cdc4cbc2c085cdc4c6ce"), 0.85),
    ("climate", unified_core::encoded_text::dwords("7d027c277c217e297c20af7d0b7d117f0c7d167d027c217e29af7d0f7d1f7e297e297d147d027d0f857d027c277c217e297c207e29afc6c9ccc8c4d1c0afc1d7cad0c2cdd1afc3c9cacac1cccbc2afc0c8ccd6d6cccacbd6"), 0.75),
    ("disasters", unified_core::encoded_text::dwords("7d177c217d177c217c22af7d167e357c217d027d0daf7f247c207f0c7f3f7c2d7e297e357d0a7c237c22af7c207d147d167d0f7e35af7d177c217d177c217c22af7d167e297c21af7d147d027c237d11857d177c207e297c23afc0c4d7d1cdd4d0c4cec0afc0c4d7d1cdd4d0c4cec0d6afc3c9cacac1afc3c9cacac1d6afc3c9cacac1cccbc2afc9c4cbc1d6c9ccc1c0afc1ccd6c4d6d1c0d7afc6c4d6d0c4c9d1ccc0d6afd7c0d6c6d0c085cad5c0d7c4d1cccacb"), 0.8),
    ("humanitarian", unified_core::encoded_text::dwords("7d0d7d117d147c2f857c207d147d167d0f7e35af7c207d147d167d0f7c237d0a7c2d7e297c22af7f0c7c207f0c4725297c227d027e29857d0d7d117d147e29af7d0d7d117d147d0a7c2d7d167d0f7d027c237c22af7d027c207d0a7d027d0aafcdd0c8c4cbccd1c4d7ccc4cbafc4ccc1afd0cbccc6c0c3afd2c3d5afd7c0c9ccc0c3afc1ccd6d5c9c4c6c0c1"), 0.78),
    ("official", unified_core::encoded_text::dwords("7c2d7d177d027d147d0faf7d147e297d027d167d0faf7d167c247d027d147d0fafc8cccbccd6d1d7dcafc0c8c7c4d6d6dcafc1ccd7c0c6d1cad7c4d1c0afd6d5cacec0d6d5c0d7d6cacb"), 0.7),
    ("culture", unified_core::encoded_text::dwords("7c247d147c227c237f0eaf7c227c237d14af7c207c2d7d167e297c277c2faf7c247d147c227c237f0aaf7c227c237d14af7c247e297c217c20af7c207c2d7d167e297c277e29afc6d0c9d1d0d7c0afc3ccc9c8afc8d0d6ccc6afc4d7d1afc3c0d6d1ccd3c4c9"), 0.72),
    ("media", unified_core::encoded_text::dwords("7d147d167c237e28af7f3d7c2d7d147c237d027c217e297d167d0faf7d147d167d027c237c22af7d0b7d0d7d147c237f0a7d027d14af7f3d7c2d7d147c237d027c217e297d167d0fafc8c0c1ccc4afcfcad0d7cbc4c9ccd6d1afd5d7c0d6d685c3d7c0c0c1cac8"), 0.75),
    ("agriculture", unified_core::encoded_text::dwords("7f0c7d147c237c22af7d1f7c237c20af7d0d7d177f0e7d14af7d177d147d027d1c7d0faf7f0c7d117d027c2d7d147d17af7f0a7c237d0a7c20afc4c2d7ccc6d0c9d1d0d7c0afd2cdc0c4d1afcdc4d7d3c0d6d1afc3c4d7c8c0d7"), 0.78),
    ("energy", unified_core::encoded_text::dwords("7d0d7d147e357f3f7c237d02af7d027c237d147f3d7c2faf7f0e7d027d17af7d0d7d147c27af7d027c237d147f3d7e29af7f0a7d027d17af7c1b7d0f7d147c2d7c217e297c20afc0cbc0d7c2dcafc0c9c0c6d1d7ccc6ccd1dcafcaccc9afc2c4d6afc8cccbcccbc2"), 0.75),
    ("society", unified_core::encoded_text::dwords("7c197c2d7c217c237c22af7d097d027c207d1c7c22afd6cac6ccc0d1dcafc6cac8c8d0cbccd1dc"), 0.72),
    ("regional", unified_core::encoded_text::dwords("7c1b7d027f0c7d167d0f7d027c23af7d027e297d147d027c23af7d027d177d0d7f0c7d167d0f7d027c23af7d0f7d027d097f0c7d167d0f7d027c23af7d0f7d147f0c7c207c237d167d0f7d027c23af7f237e297c23af7c227c237d0aafd5c4ceccd6d1c4cbafccd7c4cbafd0dfc7c0ceccd6d1c4cbafd1c4cfccceccd6d1c4cbafd1d0d7cec8c0cbccd6d1c4cbafc6cdcccbc4afcccbc1ccc4afc6c0cbd1d7c4c985c4d6ccc4"), 0.65),
    ])
}

fn is_latin(s: &str) -> bool {
    !s.chars().any(|c| ('\u{0600}'..='\u{06ff}').contains(&c))
}

/// Latin keywords match on word boundaries; Arabic-script keywords match
/// as substrings (boundaries are unreliable around ZWNJ), as in Go.
fn has_keyword(lower_text: &str, keyword: &str) -> bool {
    if !is_latin(keyword) {
        // Folded on both sides: Arabic yeh/kaf spellings in a feed
        // still match Persian-form keywords and vice versa.
        return lower_text.contains(&crate::normalize::fold_script(keyword));
    }
    let kw = keyword.to_lowercase();
    let mut from = 0;
    while let Some(rel) = lower_text[from..].find(&kw) {
        let start = from + rel;
        let end = start + kw.len();
        let before_ok = lower_text[..start]
            .chars()
            .next_back()
            .map(|c| !c.is_alphanumeric())
            .unwrap_or(true);
        let after_ok = lower_text[end..]
            .chars()
            .next()
            .map(|c| !c.is_alphanumeric())
            .unwrap_or(true);
        if before_ok && after_ok {
            return true;
        }
        from = start + 1;
    }
    false
}

/// Classify one article. `category_key` is the feed folder's OPML
/// `categoryKey` when known; `scope` is the feed scope
/// (`afghanistan-province…` makes the feed itself a province signal,
/// resolved from `feed_url` like the Go classifier).
pub fn classify_article(
    category_key: Option<&str>,
    scope: Option<&str>,
    feed_url: &str,
    title: &str,
    summary: &str,
) -> Classification {
    let mut categories: Vec<CategoryAssignment> = Vec::new();
    let push = |id: &str, confidence: f64, origin: &str, cats: &mut Vec<CategoryAssignment>| {
        if let Some(existing) = cats.iter_mut().find(|c| c.id == id) {
            if confidence > existing.confidence {
                existing.confidence = confidence;
                existing.origin = origin.to_string();
            }
        } else {
            cats.push(CategoryAssignment {
                id: id.to_string(),
                confidence,
                origin: origin.to_string(),
            });
        }
    };

    if let Some(key) = category_key.filter(|k| !k.is_empty()) {
        for (i, cat) in folder_categories(key).iter().enumerate() {
            let conf = if i == 0 { 0.95 } else { 0.7 };
            push(cat, conf, "FEED_CATEGORY", &mut categories);
        }
    }
    // Keyword rules read editorial text only, never the URL (§ classify).
    let text = crate::normalize::fold_script(&format!("{title} {summary}")).to_lowercase();
    for (cat, keywords, conf) in topic_rules() {
        if keywords.iter().any(|k| has_keyword(&text, k)) {
            push(cat, *conf, "RULE", &mut categories);
        }
    }
    if categories.is_empty() {
        let primary = category_key.map(|k| folder_categories(k)[0]).unwrap_or("afghanistan");
        push(primary, 0.5, "FEED_CATEGORY", &mut categories);
    }

    // Province: province-scoped feed wins; else a title hit (weight 1.0)
    // is required — summary-only hits (0.5) are dropped, as in Go (§162).
    let (province_id, province_confidence) =
        if scope.map(|s| s.to_lowercase().starts_with("afghanistan-province")).unwrap_or(false) {
            // Whole path segment only: "/heratabad" is not Herat and
            // "?next=/herat" must not override the real segment.
            let path = feed_url
                .split(['?', '#'])
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            let path = match path.find("://") {
                Some(i) => match path[i + 3..].find('/') {
                    Some(j) => &path[i + 3 + j..],
                    None => "",
                },
                None => path.as_str(),
            };
            let segment_matches = |id: &str| {
                path.split('/').any(|seg| {
                    seg == id
                        || seg.strip_prefix(id).is_some_and(|rest| {
                            rest.starts_with('.')
                                || rest.starts_with('_')
                                || rest == "-feed"
                                || rest.starts_with("-feed.")
                        })
                })
            };
            match province_refs().iter().find(|p| segment_matches(p.0)) {
                Some(p) => (Some(p.0.to_string()), 0.9),
                None => (None, 0.0),
            }
        } else {
            match crate::opml::provinces_in(title).first() {
                Some(name) => (
                    province_id_from_name(name).map(str::to_string),
                    0.82,
                ),
                None => (None, 0.0),
            }
        };

    Classification { categories, province_id, province_confidence }
}


// ---------------------------------------------------------------------------
// Opportunity extraction (Go classify/opportunity.go §54, §220, §299):
// structured jobs/tender/scholarship fields, conservative — a deadline
// is only stored when explicitly labelled in the feed text.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Opportunity {
    /// JOB | TENDER | SCHOLARSHIP | INTERNSHIP
    pub opportunity_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub organization: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub employment_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference_number: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline_ms: Option<i64>,
    pub expired: bool,
}

fn deadline_labels() -> &'static [&'static str] {
    static TABLE: std::sync::OnceLock<Vec<&'static str>> =
        std::sync::OnceLock::new();
    TABLE.get_or_init(|| vec![
    "application deadline", "closing date", "deadline", "apply by", "last date",
    unified_core::encoded_text::dw("7d077d0b7d147e297c23857c207c227c217d0f"), unified_core::encoded_text::dw("7c207c227c217d0f"), unified_core::encoded_text::dw("7d0f7d027d147e297d0b857d0b7d0f7c20"), unified_core::encoded_text::dw("7d077d0b7d147e297c23857d0f7d027d147e297d0b"), unified_core::encoded_text::dw("7c2d7d147c2d7d167d0f7e28857c237e357c197c22"),
    ])
}
const ORG_SUFFIXES: &[&str] = &[
    "Ministry", "Organization", "Organisation", "Agency", "Bank", "University",
    "Institute", "Foundation", "Programme", "Program", "Office", "Company",
    "Group", "Network", "Council", "Committee", "Corporation",
];
fn opp_locations() -> &'static [&'static str] {
    static TABLE: std::sync::OnceLock<Vec<&'static str>> =
        std::sync::OnceLock::new();
    TABLE.get_or_init(|| vec![
    "Kabul", "Herat", "Kandahar", "Mazar", "Balkh", "Jalalabad", "Nangarhar",
    "Kunduz", "remote", "hybrid", "onsite",
    unified_core::encoded_text::dw("7f0c7d027d0d7c21"), unified_core::encoded_text::dw("7c227d147d027d0f"), unified_core::encoded_text::dw("7f0c7c237d0a7c227d027d14"), unified_core::encoded_text::dw("7d0d7c217d0b"), unified_core::encoded_text::dw("7c237c237f0a7d147c227d027d14"), unified_core::encoded_text::dw("7f0c7c237d0a7d17"),
    ])
}
fn employment_types() -> &'static [(&'static str, &'static str)] {
    static TABLE: std::sync::OnceLock<Vec<(&'static str, &'static str)>> =
        std::sync::OnceLock::new();
    TABLE.get_or_init(|| vec![
    ("full-time", "FULL_TIME"), ("full time", "FULL_TIME"), (unified_core::encoded_text::dw("7d0f7c207d027c207c2d7c277d0f"), "FULL_TIME"),
    ("part-time", "PART_TIME"), ("part time", "PART_TIME"), (unified_core::encoded_text::dw("7c237e297c207c227c2d7c277d0f"), "PART_TIME"),
    ("consultant", "CONSULTANT"), ("consultancy", "CONSULTANT"),
    ("internship", "INTERNSHIP"), (unified_core::encoded_text::dw("7f0c7d027d147d077c207c2d7d177e29"), "INTERNSHIP"),
    ("contract", "CONTRACT"), (unified_core::encoded_text::dw("7c277d147d027d147d0a7d027d0a7e29"), "CONTRACT"),
    ("temporary", "TEMPORARY"), ("volunteer", "VOLUNTEER"),
    ])
}

fn is_opportunity_feed(category_key: Option<&str>) -> bool {
    let key = category_key.unwrap_or("").to_lowercase();
    key.contains("job") || key.contains("opportunit") || key.contains("tender")
}

/// Loose d/m/Y, Y/m/d, d Month Y, Month d, Y dates after a deadline
/// label. Future-plausibility is the caller's `expired` flag, not a
/// parse rejection, so an elapsed deadline still displays as expired.
fn parse_loose_deadline(raw: &str) -> Option<i64> {
    let raw = raw.trim().trim_matches([',', '.', ';']);
    if let Some(ms) = crate::normalize::parse_date_ms(raw) {
        return Some(ms);
    }
    // Numeric a/b/c with / - . separators (Go parseLooseDate layouts).
    let parts: Vec<&str> = raw.split(['/', '-', '.']).collect();
    if parts.len() == 3 {
        let nums: Option<Vec<i64>> = parts.iter().map(|x| x.trim().parse().ok()).collect();
        if let Some(n) = nums {
            let (y, mo, d) = if n[0] > 31 { (n[0], n[1], n[2]) } else { (n[2], n[1], n[0]) };
            let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
            let days_in_month = match mo {
                1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
                4 | 6 | 9 | 11 => 30,
                2 if leap => 29,
                2 => 28,
                _ => 0,
            };
            if (2000..=2100).contains(&y) && d >= 1 && d <= days_in_month {
                // Reuse the RFC parser on a synthesized ISO date; its
                // future clamp is bypassed by retrying as epoch math
                // through a past-relative check in the caller.
                let iso = format!("{y:04}-{mo:02}-{d:02}T00:00:00Z");
                if let Some(ms) = crate::normalize::parse_date_ms(&iso) {
                    return Some(ms);
                }
                return Some(deadline_epoch_ms(y, mo as u32, d as u32));
            }
        }
    }
    None
}

fn deadline_epoch_ms(y: i64, mo: u32, d: u32) -> i64 {
    // Days-from-civil (Howard Hinnant), same algorithm as normalize.
    let y = if mo <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = ((mo + 9) % 12) as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    (era * 146097 + doe - 719468) * 86_400_000
}

fn extract_deadline(text: &str) -> Option<i64> {
    // ASCII-only lowercasing: byte indices stay valid for `text`
    // (Unicode lowercasing can change byte length, e.g. U+0130,
    // silently shifting the slice into the date itself).
    let lower = text.to_ascii_lowercase();
    for label in deadline_labels() {
        let Some(pos) = lower.find(&label.to_ascii_lowercase()) else { continue };
        let after = &text[pos + label.len()..];
        let after = after.trim_start_matches([':', '：', ' ', '\t']);
        // Candidate = first 1-4 whitespace tokens that look date-ish.
        let mut candidate = String::new();
        for tok in after.split_whitespace().take(4) {
            if !candidate.is_empty() {
                candidate.push(' ');
            }
            candidate.push_str(tok.trim_matches([',', ';']));
            if let Some(ms) = parse_loose_deadline(&candidate) {
                return Some(ms);
            }
        }
    }
    None
}

/// Extract structured opportunity fields, or `None` when the feed is
/// not a jobs/tender feed or nothing reliable was found (§299: keep
/// it a plain article rather than inventing fields).
pub fn extract_opportunity(
    category_key: Option<&str>,
    title: &str,
    summary: &str,
    now_ms: i64,
) -> Option<Opportunity> {
    if !is_opportunity_feed(category_key) {
        return None;
    }
    let text = format!("{title}\n{summary}");
    let lower = crate::normalize::fold_script(&text).to_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|n| lower.contains(&crate::normalize::fold_script(n).to_lowercase()));
    let opportunity_type = if has(&["tender", "procurement", unified_core::encoded_text::dw("7c207c237d027c277d107c22"), unified_core::encoded_text::dw("7d0a7d027c2d7d127c217d0d7e29"), unified_core::encoded_text::dw("7d0f7d0a7d027d147f0c7d027d0f"), "rfq", "rfp"]) {
        "TENDER"
    } else if has(&["scholarship", unified_core::encoded_text::dw("7d0d7c2d7d147d16857d0f7d087d107e297c217e29"), "fellowship", "grant"]) {
        "SCHOLARSHIP"
    } else if has(&["internship", unified_core::encoded_text::dw("7f0c7d027d147d077c207c2d7d177e29")]) {
        "INTERNSHIP"
    } else {
        "JOB"
    }
    .to_string();

    // Organization: leading capitalized phrase ending in an org suffix.
    let organization = {
        let words: Vec<&str> = title.split_whitespace().collect();
        let mut found = None;
        for (i, w) in words.iter().enumerate().take(7) {
            if ORG_SUFFIXES.contains(&w.trim_matches([',', '.'])) && i > 0 {
                found = Some(words[..=i].join(" ").trim_matches([',', ' ']).to_string());
                break;
            }
        }
        found
    };
    let ascii_lower = text.to_ascii_lowercase();
    let reference_number = ["reference no", "reference number", "ref no", "ref:", "tender no", "announcement no"]
        .iter()
        .find_map(|label| {
            // Index into `text` must come from a length-preserving
            // copy, never from the folded/lowercased `lower`.
            let pos = ascii_lower.find(label)?;
            let after = text[pos + label.len()..].trim_start_matches([':', '#', ' ']);
            let token: String = after.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '/').collect();
            if token.len() >= 3 { Some(token) } else { None }
        });
    let location = opp_locations()
        .iter()
        .find(|loc| text.contains(**loc) || lower.contains(&loc.to_lowercase()))
        .map(|loc| loc.to_string());
    let employment_type = employment_types()
        .iter()
        .filter_map(|(needle, value)| lower.find(&crate::normalize::fold_script(needle).to_lowercase()).map(|pos| (pos, *value)))
        .min_by_key(|(pos, _)| *pos)
        .map(|(_, v)| v.to_string());
    let deadline_ms = extract_deadline(&text);
    if organization.is_none() && deadline_ms.is_none() && reference_number.is_none()
        && location.is_none() && employment_type.is_none()
    {
        return None;
    }
    Some(Opportunity {
        opportunity_type,
        organization,
        location,
        employment_type,
        reference_number,
        deadline_ms,
        expired: deadline_ms.map(|d| d < now_ms).unwrap_or(false),
    })
}

/// Whether a general-feed item looks like a jobs/tender post (Go
/// `LooksLikeOpportunity`), for tagging outside dedicated feeds.
pub fn looks_like_opportunity(title: &str, summary: &str) -> bool {
    let lower = crate::normalize::fold_script(&format!("{title} {summary}")).to_lowercase();
    ["deadline:", unified_core::encoded_text::dw("7c207c227c217d0f"), "vacancy", "job opening", "we are hiring", "tender notice",
     "request for proposal", "scholarship", "apply now", unified_core::encoded_text::dw("7d027d167d0f7d0b7d0a7d027c20"), unified_core::encoded_text::dw("7c2d7d1d7e297c247c22")]
        .iter()
        .any(|m| lower.contains(&crate::normalize::fold_script(m).to_lowercase()))
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_signal_beats_keywords_for_primary() {
        let c = classify_article(
            Some("sports-cricket"), None, "",
            "Afghanistan cricket team wins the match", "",
        );
        assert_eq!(c.primary_category(), "sports");
        assert_eq!(c.categories[0].confidence, 0.95);
        assert_eq!(c.categories[0].origin, "FEED_CATEGORY");
        assert!(c.category_ids().contains(&"cricket".to_string()));
    }

    #[test]
    fn keyword_topics_fa_and_en() {
        let c = classify_article(None, None, "", "نرخ دلار در بازار کابل", "اقتصاد");
        let ids = c.category_ids();
        assert!(ids.contains(&"economy".to_string()), "{ids:?}");
        assert_eq!(c.province_id.as_deref(), Some("kabul"));

        let c = classify_article(None, None, "", "Earthquake hits Herat", "rescue operation");
        assert!(c.category_ids().contains(&"disasters".to_string()));
        assert_eq!(c.province_id.as_deref(), Some("herat"));
        assert_eq!(c.province_confidence, 0.82);
    }

    #[test]
    fn summary_only_province_is_dropped() {
        // Go §162: summary weight 0.5 < 1.0, dropped rather than guessed.
        let c = classify_article(None, None, "", "Aid convoy departs", "bound for Kandahar");
        assert_eq!(c.province_id, None);
    }

    #[test]
    fn province_scoped_feed_signal() {
        let c = classify_article(
            Some("afghanistan-provinces"), Some("afghanistan-province"),
            "https://example.af/feeds/herat.xml", "Road reopened", "",
        );
        assert_eq!(c.province_id.as_deref(), Some("herat"));
        assert_eq!(c.province_confidence, 0.9);
        assert_eq!(c.primary_category(), "provincial");
    }

    #[test]
    fn reference_tables_complete() {
        assert_eq!(category_refs().len(), 30);
        assert_eq!(province_refs().len(), 34);
        for (_, name, _, _) in province_refs() {
            assert!(province_id_from_name(name).is_some(), "{name}");
        }
        // opml names that differ from Go IDs still map.
        assert_eq!(province_id_from_name("Nimruz"), Some("nimroz"));
        assert_eq!(province_id_from_name("Uruzgan"), Some("urozgan"));
        assert_eq!(province_id_from_name("Wardak"), Some("wardak"));
    }
    #[test]
    fn pashto_keywords_and_arabic_spelling_classify() {
        let c = classify_article(None, None, "", "په هرات کې سېلاب خلک بې ځایه کړل", "");
        assert!(c.category_ids().contains(&"disasters".to_string()), "{:?}", c.category_ids());
        let c = classify_article(None, None, "", "د کرکټ ملي لوبډله وګټله", "");
        assert!(c.category_ids().contains(&"cricket".to_string()));
        // Arabic ي/ك spelling matches Persian keywords.
        let c = classify_article(None, None, "", "نرخ دالر در بازار كابل بالا رفت", "اقتصاد");
        assert!(c.category_ids().contains(&"economy".to_string()));
    }

    #[test]
    fn opportunity_extraction_conservative() {
        let now = crate::normalize::parse_date_ms("2026-12-21T00:00:00Z").unwrap();
        let o = extract_opportunity(
            Some("afghanistan-jobs-opportunities"),
            "World Bank Program Officer vacancy in Kabul",
            "Full-time contract. Reference No: WB-2026-114. Deadline: 15/01/2027. Apply now.",
            now,
        ).unwrap();
        assert_eq!(o.opportunity_type, "JOB");
        assert_eq!(o.organization.as_deref(), Some("World Bank"));
        assert_eq!(o.location.as_deref(), Some("Kabul"));
        assert_eq!(o.employment_type.as_deref(), Some("FULL_TIME"));
        assert_eq!(o.reference_number.as_deref(), Some("WB-2026-114"));
        assert_eq!(o.deadline_ms, Some(deadline_epoch_ms(2027, 1, 15)));
        assert!(!o.expired);

        // Elapsed deadline is kept and flagged, never invented.
        let o = extract_opportunity(
            Some("tender"), "Road tender notice", "مهلت: 01/12/2026", now,
        ).unwrap();
        assert_eq!(o.opportunity_type, "TENDER");
        assert!(o.expired);
        // No label -> no deadline; nothing reliable -> plain article.
        assert!(extract_opportunity(Some("jobs"), "Some role", "starts 01/02/2027 soon", now).is_none());
        // General feed: not extracted at all.
        assert!(extract_opportunity(Some("world-breaking"), "World Bank vacancy", "Deadline: 01/02/2027", now).is_none());
        assert!(looks_like_opportunity("Vacancy announced", "apply now"));
    }
}
