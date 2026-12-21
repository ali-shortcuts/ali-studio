//! Workflow Plugin System — OpenTake's per-genre methodology plugins.
//!
//! Community-authored JSON + Markdown plugins per video genre — review /
//! tutorial / gaming / wedding / talking-head — each encapsulating a
//! professional editing methodology. The agent activates a plugin and its
//! methodology loads.
//!
//! This module re-expresses that shape as data: a plugin is a genre, a list
//! of methodology steps, and the Ali Studio tools each step maps to. Steps
//! that need a capability this runtime lacks (transcribe, generation) are
//! marked refused at activation time, never silently skipped.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// Genre a workflow plugin covers. Same five genres as the README.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum PluginGenre {
    Review,
    Tutorial,
    Gaming,
    Wedding,
    TalkingHead,
}

impl PluginGenre {
    pub fn as_str(&self) -> &'static str {
        match self {
            PluginGenre::Review => "review",
            PluginGenre::Tutorial => "tutorial",
            PluginGenre::Gaming => "gaming",
            PluginGenre::Wedding => "wedding",
            PluginGenre::TalkingHead => "talking-head",
        }
    }

    pub fn all() -> Vec<PluginGenre> {
        vec![
            PluginGenre::Review,
            PluginGenre::Tutorial,
            PluginGenre::Gaming,
            PluginGenre::Wedding,
            PluginGenre::TalkingHead,
        ]
    }
}

/// One methodology step inside a plugin.
#[derive(Debug, Clone, PartialEq)]
pub struct PluginStep {
    pub name: String,
    /// What the step does, in one line (original wording, not copied text).
    pub description: String,
    /// Ali Studio tool this step maps to, if any.
    pub maps_to: Option<&'static str>,
    /// `true` when the step needs a capability this runtime lacks.
    pub needs_missing_capability: bool,
}

impl PluginStep {
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        maps_to: Option<&'static str>,
    ) -> Self {
        PluginStep {
            name: name.into(),
            description: description.into(),
            maps_to,
            needs_missing_capability: false,
        }
    }

    pub fn needs_missing(mut self, capability: &'static str) -> Self {
        self.needs_missing_capability = true;
        self.description = format!("{} (needs: {capability})", self.description);
        self
    }
}

/// A workflow plugin: genre + methodology steps.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkflowPlugin {
    pub genre: PluginGenre,
    pub name: String,
    pub steps: Vec<PluginStep>,
}

impl WorkflowPlugin {
    /// The built-in plugin for a genre (methodology steps as data).
    pub fn builtin(genre: PluginGenre) -> Self {
        let steps = match genre {
            PluginGenre::Review => vec![
                PluginStep::new(
                    "ingest",
                    "Import the product footage and B-roll",
                    Some("import_media"),
                ),
                PluginStep::new(
                    "transcribe",
                    "Word-level transcript for quote cutting",
                    None,
                )
                .needs_missing("speech model"),
                PluginStep::new(
                    "select_quotes",
                    "Keep the strongest claims, cut the rest",
                    Some("cut"),
                ),
                PluginStep::new(
                    "b_roll_cover",
                    "Cover every claim with B-roll",
                    Some("concat"),
                ),
                PluginStep::new(
                    "captions",
                    "Burn captions for the verdict lines",
                    Some("caption"),
                ),
                PluginStep::new("loudness", "Normalise to -14 LUFS", Some("loudness")),
                PluginStep::new("export", "Export reels / shorts / tiktok", Some("export")),
            ],
            PluginGenre::Tutorial => vec![
                PluginStep::new(
                    "ingest",
                    "Import screen recording and voiceover",
                    Some("import_media"),
                ),
                PluginStep::new(
                    "silence_trim",
                    "Remove dead air between steps",
                    Some("silence-trim"),
                ),
                PluginStep::new(
                    "scene_detect",
                    "One scene per tutorial step",
                    Some("scene-detect"),
                ),
                PluginStep::new("captions", "Caption every instruction", Some("caption")),
                PluginStep::new("export", "Export the finished tutorial", Some("export")),
            ],
            PluginGenre::Gaming => vec![
                PluginStep::new(
                    "ingest",
                    "Import gameplay + commentary",
                    Some("import_media"),
                ),
                PluginStep::new("peak_cut", "Cut to energy peaks only", Some("scene-detect")),
                PluginStep::new(
                    "captions",
                    "Caption the commentary highlights",
                    Some("caption"),
                ),
                PluginStep::new(
                    "export_shorts",
                    "Export vertical highlight shorts",
                    Some("export"),
                ),
            ],
            PluginGenre::Wedding => vec![
                PluginStep::new(
                    "ingest",
                    "Import ceremony + reception footage",
                    Some("import_media"),
                ),
                PluginStep::new(
                    "select_moments",
                    "Keep vows, first dance, speeches",
                    Some("cut"),
                ),
                PluginStep::new("music_bed", "Lay the music bed under the moments", None)
                    .needs_missing("music library"),
                PluginStep::new("loudness", "Normalise to -14 LUFS", Some("loudness")),
                PluginStep::new("export", "Export the highlight film", Some("export")),
            ],
            PluginGenre::TalkingHead => vec![
                PluginStep::new(
                    "ingest",
                    "Import the talking-head takes",
                    Some("import_media"),
                ),
                PluginStep::new(
                    "transcribe",
                    "Word-level transcript for filler cutting",
                    None,
                )
                .needs_missing("speech model"),
                PluginStep::new(
                    "silence_trim",
                    "Remove pauses and fillers",
                    Some("silence-trim"),
                ),
                PluginStep::new(
                    "captions",
                    "Word-timed captions, face clear",
                    Some("caption"),
                ),
                PluginStep::new("export", "Export vertical reels", Some("export")),
            ],
        };
        WorkflowPlugin {
            genre,
            name: format!("{} workflow", genre.as_str()),
            steps,
        }
    }

    /// Steps that can run in this runtime (no missing capability).
    pub fn runnable_steps(&self) -> Vec<&PluginStep> {
        self.steps
            .iter()
            .filter(|s| !s.needs_missing_capability)
            .collect()
    }

    /// Steps that cannot run here, with their missing capability noted.
    pub fn blocked_steps(&self) -> Vec<&PluginStep> {
        self.steps
            .iter()
            .filter(|s| s.needs_missing_capability)
            .collect()
    }

    /// Activate the plugin: returns the runnable steps in order. Blocked
    /// steps are reported, never silently skipped.
    pub fn activate(&self) -> Activation {
        Activation {
            genre: self.genre,
            runnable: self.runnable_steps().into_iter().cloned().collect(),
            blocked: self.blocked_steps().into_iter().cloned().collect(),
        }
    }
}

/// Result of activating a plugin.
#[derive(Debug, Clone, PartialEq)]
pub struct Activation {
    pub genre: PluginGenre,
    pub runnable: Vec<PluginStep>,
    pub blocked: Vec<PluginStep>,
}

impl Activation {
    /// `true` when every step of the methodology can run here.
    pub fn fully_runnable(&self) -> bool {
        self.blocked.is_empty()
    }

    /// Look up one step by name.
    pub fn step(&self, name: &str) -> Result<&PluginStep> {
        self.runnable
            .iter()
            .chain(self.blocked.iter())
            .find(|s| s.name == name)
            .ok_or_else(|| DriverError::Input(format!("no step {name} in this plugin")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_genres_have_plugins() {
        for genre in PluginGenre::all() {
            let p = WorkflowPlugin::builtin(genre);
            assert!(!p.steps.is_empty());
            assert_eq!(p.genre, genre);
        }
    }

    #[test]
    fn review_plugin_blocks_transcribe() {
        let p = WorkflowPlugin::builtin(PluginGenre::Review);
        let act = p.activate();
        assert!(!act.fully_runnable());
        assert_eq!(act.blocked.len(), 1);
        assert_eq!(act.blocked[0].name, "transcribe");
        assert!(act.runnable.iter().any(|s| s.name == "captions"));
    }

    #[test]
    fn tutorial_plugin_fully_runnable() {
        let p = WorkflowPlugin::builtin(PluginGenre::Tutorial);
        assert!(p.activate().fully_runnable());
    }

    #[test]
    fn wedding_blocks_music_bed() {
        let p = WorkflowPlugin::builtin(PluginGenre::Wedding);
        let act = p.activate();
        assert_eq!(act.blocked.len(), 1);
        assert_eq!(act.blocked[0].name, "music_bed");
    }

    #[test]
    fn step_lookup() {
        let act = WorkflowPlugin::builtin(PluginGenre::Gaming).activate();
        assert_eq!(act.step("peak_cut").unwrap().maps_to, Some("scene-detect"));
        assert!(act.step("nope").is_err());
    }
}
