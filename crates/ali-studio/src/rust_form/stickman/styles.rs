//! The 18 stickman styles (README: 9 Model Engine A1–A9, 9 Code Engine
//! B1–B9; B10 is "coming soon" and is NOT a style). Names and "made for"
//! lines are the README's own words, re-expressed as data.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// Which engine produces the visuals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    /// A · Model Engine: video-generation models (e.g. Google Flow) render
    /// clips from prompts; paid credits, no local render.
    Model,
    /// B · Code Engine: the agent generates layered image assets, writes
    /// code to animate them, renders locally. Zero video-model credits.
    Code,
}

/// One of the 18 released styles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum StyleId {
    A1,
    A2,
    A3,
    A4,
    A5,
    A6,
    A7,
    A8,
    A9,
    B1,
    B2,
    B3,
    B4,
    B5,
    B6,
    B7,
    B8,
    B9,
}

impl StyleId {
    /// Parse "A3" / "b1" (case-insensitive). "B10" is not a style yet.
    pub fn parse(s: &str) -> Result<Self> {
        match s.to_ascii_uppercase().as_str() {
            "A1" => Ok(Self::A1),
            "A2" => Ok(Self::A2),
            "A3" => Ok(Self::A3),
            "A4" => Ok(Self::A4),
            "A5" => Ok(Self::A5),
            "A6" => Ok(Self::A6),
            "A7" => Ok(Self::A7),
            "A8" => Ok(Self::A8),
            "A9" => Ok(Self::A9),
            "B1" => Ok(Self::B1),
            "B2" => Ok(Self::B2),
            "B3" => Ok(Self::B3),
            "B4" => Ok(Self::B4),
            "B5" => Ok(Self::B5),
            "B6" => Ok(Self::B6),
            "B7" => Ok(Self::B7),
            "B8" => Ok(Self::B8),
            "B9" => Ok(Self::B9),
            other => Err(DriverError::Input(format!(
                "unknown stickman style {other:?} (A1-A9, B1-B9; B10 is not released)"
            ))),
        }
    }

    pub fn id(&self) -> &'static str {
        match self {
            Self::A1 => "A1",
            Self::A2 => "A2",
            Self::A3 => "A3",
            Self::A4 => "A4",
            Self::A5 => "A5",
            Self::A6 => "A6",
            Self::A7 => "A7",
            Self::A8 => "A8",
            Self::A9 => "A9",
            Self::B1 => "B1",
            Self::B2 => "B2",
            Self::B3 => "B3",
            Self::B4 => "B4",
            Self::B5 => "B5",
            Self::B6 => "B6",
            Self::B7 => "B7",
            Self::B8 => "B8",
            Self::B9 => "B9",
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Self::A1 => "Classic Black & White",
            Self::A2 => "Modern Pop",
            Self::A3 => "Prehistoric Cave",
            Self::A4 => "Cozy Storytelling",
            Self::A5 => "Historical Cartoon",
            Self::A6 => "Amber Noir",
            Self::A7 => "Rubber Hose Animation",
            Self::A8 => "Studio Ghibli",
            Self::A9 => "Voxel Sandbox",
            Self::B1 => "Minimal Line Art",
            Self::B2 => "Colorful Hand-Drawn",
            Self::B3 => "Retro TV",
            Self::B4 => "Survival Thriller",
            Self::B5 => "Avatar Explainer",
            Self::B6 => "Meme Story Animation",
            Self::B7 => "Pixel Theater",
            Self::B8 => "Greek Mythology",
            Self::B9 => "Whiteboard Animation",
        }
    }

    pub fn engine(&self) -> Engine {
        match self {
            Self::A1
            | Self::A2
            | Self::A3
            | Self::A4
            | Self::A5
            | Self::A6
            | Self::A7
            | Self::A8
            | Self::A9 => Engine::Model,
            Self::B1
            | Self::B2
            | Self::B3
            | Self::B4
            | Self::B5
            | Self::B6
            | Self::B7
            | Self::B8
            | Self::B9 => Engine::Code,
        }
    }

    /// What the style is made for (README's own "Made for" lines).
    pub fn made_for(&self) -> &'static str {
        match self {
            Self::A1 => "Science, psychology, personal growth, business breakdowns",
            Self::A2 => "AI tools, tech products, tutorials, personal growth",
            Self::A3 => "Workplace satire, human nature, dark comedy, fables",
            Self::A4 => "Relationships, everyday emotions, personal growth, habits",
            Self::A5 => "World history, curious civilizations, humorous history",
            Self::A6 => "What-if scenarios, modern fables, psychology, stories with a twist",
            Self::A7 => "Absurd comedy, everyday fables, twist stories, music-led shorts",
            Self::A8 => "Travel stories, everyday adventures, working life, fables",
            Self::A9 => "Short adventures, building puzzles, rescues, game-like stories",
            Self::B1 => "YouTube explainers, education, psychology, workplace stories",
            Self::B2 => "Everyday psychology, sleep, habits, attention, personal growth",
            Self::B3 => "Everyday science, psychology, animal behavior, short mysteries",
            Self::B4 => "Survival rules, urban legends, disaster escapes, suspense",
            Self::B5 => "Explainers, everyday psychology, pop culture, witty commentary",
            Self::B6 => "Historical oddities, con stories, absurd comedy, short stories",
            Self::B7 => "Choice-driven stories, ironic life lessons, dark comedy",
            Self::B8 => "Greek myths, legends, stories about power, fate, choices",
            Self::B9 => "Knowledge explainers, psychology, processes, comparisons",
        }
    }
}

/// All 18 released styles, A1–A9 then B1–B9.
pub fn all_styles() -> [StyleId; 18] {
    [
        StyleId::A1,
        StyleId::A2,
        StyleId::A3,
        StyleId::A4,
        StyleId::A5,
        StyleId::A6,
        StyleId::A7,
        StyleId::A8,
        StyleId::A9,
        StyleId::B1,
        StyleId::B2,
        StyleId::B3,
        StyleId::B4,
        StyleId::B5,
        StyleId::B6,
        StyleId::B7,
        StyleId::B8,
        StyleId::B9,
    ]
}

pub fn styles_for(engine: Engine) -> Vec<StyleId> {
    all_styles()
        .into_iter()
        .filter(|s| s.engine() == engine)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eighteen_styles_nine_each() {
        assert_eq!(all_styles().len(), 18);
        assert_eq!(styles_for(Engine::Model).len(), 9);
        assert_eq!(styles_for(Engine::Code).len(), 9);
        let mut ids: Vec<&str> = all_styles().iter().map(|s| s.id()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 18);
    }

    #[test]
    fn parse_round_trips_and_rejects_b10() {
        for s in all_styles() {
            assert_eq!(StyleId::parse(s.id()).unwrap(), s);
            assert_eq!(StyleId::parse(&s.id().to_lowercase()).unwrap(), s);
        }
        assert!(StyleId::parse("B10").is_err());
        assert!(StyleId::parse("C1").is_err());
        assert!(StyleId::parse("").is_err());
    }

    #[test]
    fn engines_match_readme() {
        assert_eq!(StyleId::A3.engine(), Engine::Model);
        assert_eq!(StyleId::A9.engine(), Engine::Model);
        assert_eq!(StyleId::B1.engine(), Engine::Code);
        assert_eq!(StyleId::B9.engine(), Engine::Code);
        assert_eq!(StyleId::B1.name(), "Minimal Line Art");
        assert_eq!(StyleId::A6.name(), "Amber Noir");
    }
}
