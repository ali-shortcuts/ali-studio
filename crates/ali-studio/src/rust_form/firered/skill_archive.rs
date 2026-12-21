//! Editing Skill archiving — the FireRed-OpenStoryline shape.
//!
//! The original saves a complete editing workflow as a custom Skill:
//! swap the media and apply the Skill to instantly replicate the style,
//! enabling batch creation. Here a Skill is data: an ordered list of
//! named edit steps with their parameters, validated against the new
//! media's duration before it is applied. No LLM is involved.

use crate::driver_common::DriverError;
use crate::rust_form::{Result, TimeRangeMs};

/// One step of an archived workflow. Each step maps onto an existing
/// Ali Studio tool; steps that need a missing engine are refused when
/// the Skill is applied, never silently skipped.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum EditStep {
    /// Cut the source to this range (ali-studio cut).
    Cut(TimeRangeMs),
    /// Remove silence with this max pause (ali-studio silence-trim).
    SilenceTrim { max_pause_ms: u64 },
    /// Burn/mux an SRT caption file (ali-studio caption).
    Caption { srt_path: String },
    /// Text overlay (ali-studio overlay).
    Overlay { text: String },
    /// Loudness normalise to this LUFS target (ali-studio loudness).
    Loudness { target_lufs: i32 },
    /// Export with this preset (ali-studio export).
    Export { preset: String },
    /// Detect scenes first (ali-studio scene-detect).
    SceneDetect,
}

impl EditStep {
    /// Steps that need an engine Ali Studio does not have yet.
    pub fn check_supported(&self) -> Result<()> {
        match self {
            EditStep::Caption { srt_path } if srt_path.trim().is_empty() => {
                Err(DriverError::Input("caption step needs an SRT path".into()))
            }
            EditStep::Export { preset }
                if !matches!(preset.as_str(), "reels" | "shorts" | "tiktok") =>
            {
                Err(DriverError::Unsupported(format!(
                    "export preset {preset:?} is unsupported (only reels/shorts/tiktok)"
                )))
            }
            _ => Ok(()),
        }
    }
}

/// A saved editing workflow, reusable on new media.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Skill {
    pub name: String,
    pub steps: Vec<EditStep>,
}

impl Skill {
    pub fn new(name: &str, steps: Vec<EditStep>) -> Result<Self> {
        if name.trim().is_empty() {
            return Err(DriverError::Input("skill name must not be empty".into()));
        }
        if steps.is_empty() {
            return Err(DriverError::Input("skill needs at least one step".into()));
        }
        for step in &steps {
            step.check_supported()?;
        }
        Ok(Self {
            name: name.to_string(),
            steps,
        })
    }

    /// Apply the Skill to new media: validate every step against the
    /// new media's duration. Cut ranges past the end are refused,
    /// never silently trimmed.
    pub fn apply(&self, media_duration_ms: u64) -> Result<Vec<EditStep>> {
        if media_duration_ms == 0 {
            return Err(DriverError::Input("media duration must be > 0".into()));
        }
        for step in &self.steps {
            if let EditStep::Cut(range) = step {
                if range.end_ms > media_duration_ms {
                    return Err(DriverError::Input(format!(
                        "skill {:?} cut ends at {}ms but the new media is only {}ms",
                        self.name, range.end_ms, media_duration_ms
                    )));
                }
            }
        }
        Ok(self.steps.clone())
    }
}

/// The archive: named Skills, each applied by name.
#[derive(Debug, Default)]
pub struct SkillArchive {
    pub skills: Vec<Skill>,
}

impl SkillArchive {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn save(&mut self, skill: Skill) -> Result<()> {
        if self.skills.iter().any(|s| s.name == skill.name) {
            return Err(DriverError::Input(format!(
                "a skill named {:?} already exists",
                skill.name
            )));
        }
        self.skills.push(skill);
        Ok(())
    }

    pub fn get(&self, name: &str) -> Result<&Skill> {
        self.skills
            .iter()
            .find(|s| s.name == name)
            .ok_or_else(|| DriverError::Input(format!("no skill named {name:?}")))
    }

    /// Batch creation: apply one Skill to many media files. Every
    /// application is validated; the first failure stops the batch and
    /// reports which media failed.
    pub fn batch_apply(
        &self,
        name: &str,
        media_durations_ms: &[u64],
    ) -> Result<Vec<Vec<EditStep>>> {
        let skill = self.get(name)?;
        let mut out = Vec::new();
        for (i, dur) in media_durations_ms.iter().enumerate() {
            out.push(skill.apply(*dur).map_err(|e| {
                DriverError::Input(format!("batch item {i} ({dur}ms): {}", e.message()))
            })?);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill() -> Skill {
        Skill::new(
            "travel-vlog",
            vec![
                EditStep::SilenceTrim {
                    max_pause_ms: 1_000,
                },
                EditStep::Cut(TimeRangeMs::new(0, 5_000).unwrap()),
                EditStep::Loudness { target_lufs: -14 },
                EditStep::Export {
                    preset: "shorts".into(),
                },
            ],
        )
        .unwrap()
    }

    #[test]
    fn empty_skill_name_is_refused() {
        assert!(Skill::new("", vec![EditStep::SceneDetect]).is_err());
    }

    #[test]
    fn unsupported_export_preset_is_refused_at_save() {
        let bad = Skill::new(
            "x",
            vec![EditStep::Export {
                preset: "youtube".into(),
            }],
        );
        assert_eq!(bad.unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn apply_refuses_cut_past_new_media_end() {
        let s = skill();
        assert!(s.apply(4_000).is_err());
        assert_eq!(s.apply(5_000).unwrap().len(), 4);
    }

    #[test]
    fn duplicate_skill_name_is_refused() {
        let mut archive = SkillArchive::new();
        archive.save(skill()).unwrap();
        assert!(archive.save(skill()).is_err());
    }

    #[test]
    fn batch_apply_validates_each_item() {
        let mut archive = SkillArchive::new();
        archive.save(skill()).unwrap();
        assert_eq!(
            archive
                .batch_apply("travel-vlog", &[5_000, 6_000])
                .unwrap()
                .len(),
            2
        );
        assert!(archive.batch_apply("travel-vlog", &[5_000, 4_000]).is_err());
        assert!(archive.batch_apply("missing", &[5_000]).is_err());
    }
}
