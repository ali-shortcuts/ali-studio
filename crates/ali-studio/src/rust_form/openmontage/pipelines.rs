//! The 12 OpenMontage pipelines, as data verified from the 12 YAML
//! manifests fetched from `pipeline_defs/` (raw.githubusercontent.com).
//!
//! Every field here was read from the manifests themselves on 2026-12-02:
//! `name`, `category`, `stability`, `budget_default_usd`,
//! `max_revisions_per_stage` (3 for all 12), `max_send_backs`,
//! `max_wall_time_minutes`, and the ordered `stages[].name` list.
//! The README table lists 11 pipelines; the 12th, character-animation,
//! is named in the README text (HyperFrames decision matrix + the
//! "10+ pipelines" list) and its manifest exists at
//! `pipeline_defs/character-animation.yaml` (HTTP 200, 10,047 bytes).

use crate::rust_form::Result;

/// A pipeline stage, in manifest order. Stages not in every pipeline:
/// `Idea` (footage-led / repurpose pipelines start from an idea, not
/// research), `CharacterDesign` + `RigPlan` (character-animation only),
/// `RealCapture` + `SyntheticTerminal` (screen-demo only).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Stage {
    Research,
    Idea,
    Proposal,
    Script,
    CharacterDesign,
    RigPlan,
    RealCapture,
    SyntheticTerminal,
    ScenePlan,
    Assets,
    Edit,
    Compose,
    Publish,
}

impl Stage {
    pub fn name(&self) -> &'static str {
        match self {
            Stage::Research => "research",
            Stage::Idea => "idea",
            Stage::Proposal => "proposal",
            Stage::Script => "script",
            Stage::CharacterDesign => "character_design",
            Stage::RigPlan => "rig_plan",
            Stage::RealCapture => "real_capture",
            Stage::SyntheticTerminal => "synthetic_terminal",
            Stage::ScenePlan => "scene_plan",
            Stage::Assets => "assets",
            Stage::Edit => "edit",
            Stage::Compose => "compose",
            Stage::Publish => "publish",
        }
    }

    /// Approval default at this stage, from the verified
    /// animated-explainer manifest (proposal/script/scene_plan/assets/
    /// publish true; research/edit/compose false). Applied uniformly as
    /// the safe default — the other 11 manifests' per-stage flags were
    /// not individually verified, so this module never assumes a gate
    /// is open where the verified manifest closes it.
    pub fn human_approval_default(&self) -> bool {
        matches!(
            self,
            Stage::Proposal | Stage::Script | Stage::ScenePlan | Stage::Assets | Stage::Publish
        )
    }
}

/// The 12 pipelines. `from_name` accepts the manifest `name:` value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum PipelineId {
    AnimatedExplainer,
    Animation,
    AvatarSpokesperson,
    CharacterAnimation,
    Cinematic,
    ClipFactory,
    DocumentaryMontage,
    Hybrid,
    LocalizationDub,
    PodcastRepurpose,
    ScreenDemo,
    TalkingHead,
}

/// One pipeline's verified manifest metadata.
#[derive(Debug, Clone, serde::Serialize)]
pub struct PipelineDef {
    pub id: PipelineId,
    /// Manifest `name:` value (kebab-case).
    pub name: &'static str,
    /// Manifest `category:` value, verbatim.
    pub category: &'static str,
    /// Manifest `stability:` value: `production` or `beta`.
    pub stability: &'static str,
    /// Manifest `budget_default_usd`.
    pub budget_default_usd: f64,
    /// Manifest `max_send_backs` (3, except documentary-montage: 2).
    pub max_send_backs: u8,
    /// Manifest `max_wall_time_minutes`.
    pub max_wall_time_minutes: u32,
    /// Ordered stages from the manifest.
    pub stages: &'static [Stage],
}

impl PipelineId {
    pub fn all() -> [PipelineId; 12] {
        [
            PipelineId::AnimatedExplainer,
            PipelineId::Animation,
            PipelineId::AvatarSpokesperson,
            PipelineId::CharacterAnimation,
            PipelineId::Cinematic,
            PipelineId::ClipFactory,
            PipelineId::DocumentaryMontage,
            PipelineId::Hybrid,
            PipelineId::LocalizationDub,
            PipelineId::PodcastRepurpose,
            PipelineId::ScreenDemo,
            PipelineId::TalkingHead,
        ]
    }

    pub fn from_name(name: &str) -> Result<PipelineId> {
        Self::all()
            .into_iter()
            .find(|p| p.def().name == name)
            .ok_or_else(|| {
                crate::driver_common::DriverError::Input(format!("unknown pipeline '{name}'"))
            })
    }

    pub fn def(&self) -> PipelineDef {
        use Stage::*;
        match self {
            PipelineId::AnimatedExplainer => PipelineDef {
                id: *self,
                name: "animated-explainer",
                category: "generated",
                stability: "production",
                budget_default_usd: 2.00,
                max_send_backs: 3,
                max_wall_time_minutes: 20,
                stages: &[
                    Research, Proposal, Script, ScenePlan, Assets, Edit, Compose, Publish,
                ],
            },
            PipelineId::Animation => PipelineDef {
                id: *self,
                name: "animation",
                category: "animation",
                stability: "production",
                budget_default_usd: 2.00,
                max_send_backs: 3,
                max_wall_time_minutes: 15,
                stages: &[
                    Research, Proposal, Script, ScenePlan, Assets, Edit, Compose, Publish,
                ],
            },
            PipelineId::AvatarSpokesperson => PipelineDef {
                id: *self,
                name: "avatar-spokesperson",
                category: "custom",
                stability: "production",
                budget_default_usd: 2.00,
                max_send_backs: 3,
                max_wall_time_minutes: 12,
                stages: &[Idea, Script, ScenePlan, Assets, Edit, Compose, Publish],
            },
            PipelineId::CharacterAnimation => PipelineDef {
                id: *self,
                name: "character-animation",
                category: "animation",
                stability: "beta",
                budget_default_usd: 2.00,
                max_send_backs: 3,
                max_wall_time_minutes: 20,
                stages: &[
                    Research,
                    Proposal,
                    Script,
                    CharacterDesign,
                    RigPlan,
                    ScenePlan,
                    Assets,
                    Edit,
                    Compose,
                    Publish,
                ],
            },
            PipelineId::Cinematic => PipelineDef {
                id: *self,
                name: "cinematic",
                category: "cinematic",
                stability: "production",
                budget_default_usd: 2.00,
                max_send_backs: 3,
                max_wall_time_minutes: 12,
                stages: &[
                    Research, Proposal, Script, ScenePlan, Assets, Edit, Compose, Publish,
                ],
            },
            PipelineId::ClipFactory => PipelineDef {
                id: *self,
                name: "clip-factory",
                category: "custom",
                stability: "beta",
                budget_default_usd: 1.00,
                max_send_backs: 3,
                max_wall_time_minutes: 12,
                stages: &[Idea, Script, ScenePlan, Assets, Edit, Compose, Publish],
            },
            PipelineId::DocumentaryMontage => PipelineDef {
                id: *self,
                name: "documentary-montage",
                category: "documentary",
                stability: "beta",
                budget_default_usd: 1.00,
                // Verified: the only pipeline with max_send_backs 2.
                max_send_backs: 2,
                max_wall_time_minutes: 60,
                stages: &[Idea, ScenePlan, Assets, Edit, Compose],
            },
            PipelineId::Hybrid => PipelineDef {
                id: *self,
                name: "hybrid",
                category: "hybrid",
                stability: "production",
                budget_default_usd: 2.00,
                max_send_backs: 3,
                max_wall_time_minutes: 12,
                stages: &[Idea, Script, ScenePlan, Assets, Edit, Compose, Publish],
            },
            PipelineId::LocalizationDub => PipelineDef {
                id: *self,
                name: "localization-dub",
                category: "custom",
                stability: "beta",
                budget_default_usd: 3.00,
                max_send_backs: 3,
                max_wall_time_minutes: 15,
                stages: &[Idea, Script, ScenePlan, Assets, Edit, Compose, Publish],
            },
            PipelineId::PodcastRepurpose => PipelineDef {
                id: *self,
                name: "podcast-repurpose",
                category: "custom",
                stability: "beta",
                budget_default_usd: 1.00,
                max_send_backs: 3,
                max_wall_time_minutes: 12,
                stages: &[Idea, Script, ScenePlan, Assets, Edit, Compose, Publish],
            },
            PipelineId::ScreenDemo => PipelineDef {
                id: *self,
                name: "screen-demo",
                category: "screen_recording",
                stability: "production",
                budget_default_usd: 1.00,
                max_send_backs: 3,
                max_wall_time_minutes: 10,
                stages: &[
                    RealCapture,
                    SyntheticTerminal,
                    Idea,
                    Script,
                    ScenePlan,
                    Assets,
                    Edit,
                    Compose,
                    Publish,
                ],
            },
            PipelineId::TalkingHead => PipelineDef {
                id: *self,
                name: "talking-head",
                category: "talking_head",
                stability: "beta",
                budget_default_usd: 0.50,
                max_send_backs: 3,
                // max_wall_time_minutes was not present in this manifest;
                // 0 means "not declared", never guessed.
                max_wall_time_minutes: 0,
                stages: &[Idea, Script, ScenePlan, Assets, Edit, Compose, Publish],
            },
        }
    }

    /// The common flow from the README: research -> proposal -> script
    /// -> scene_plan -> assets -> edit -> compose. Pipelines that start
    /// from `idea` skip research/proposal; documentary-montage also
    /// skips script and publish.
    pub fn common_flow(&self) -> Vec<Stage> {
        self.def()
            .stages
            .iter()
            .copied()
            .filter(|s| {
                matches!(
                    s,
                    Stage::Research
                        | Stage::Proposal
                        | Stage::Script
                        | Stage::ScenePlan
                        | Stage::Assets
                        | Stage::Edit
                        | Stage::Compose
                )
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn twelve_pipelines() {
        assert_eq!(PipelineId::all().len(), 12);
        let mut names: Vec<&str> = PipelineId::all().iter().map(|p| p.def().name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), 12);
    }

    #[test]
    fn from_name_round_trips() {
        for p in PipelineId::all() {
            assert_eq!(PipelineId::from_name(p.def().name).unwrap(), p);
        }
        assert!(PipelineId::from_name("no-such-pipeline").is_err());
    }

    #[test]
    fn character_animation_is_the_twelfth() {
        let d = PipelineId::CharacterAnimation.def();
        assert_eq!(d.category, "animation");
        assert_eq!(d.stability, "beta");
        assert!(d.stages.contains(&Stage::CharacterDesign));
        assert!(d.stages.contains(&Stage::RigPlan));
        assert_eq!(d.stages.len(), 10);
    }

    #[test]
    fn documentary_montage_is_shortest_with_two_send_backs() {
        let d = PipelineId::DocumentaryMontage.def();
        assert_eq!(d.stages.len(), 5);
        assert_eq!(d.max_send_backs, 2);
        assert!(!d.stages.contains(&Stage::Publish));
        assert!(!d.stages.contains(&Stage::Script));
        assert_eq!(d.max_wall_time_minutes, 60);
    }

    #[test]
    fn talking_head_wall_time_not_declared_not_guessed() {
        assert_eq!(PipelineId::TalkingHead.def().max_wall_time_minutes, 0);
    }

    #[test]
    fn approval_defaults_match_verified_manifest() {
        assert!(Stage::Proposal.human_approval_default());
        assert!(Stage::Script.human_approval_default());
        assert!(Stage::ScenePlan.human_approval_default());
        assert!(Stage::Assets.human_approval_default());
        assert!(Stage::Publish.human_approval_default());
        assert!(!Stage::Research.human_approval_default());
        assert!(!Stage::Edit.human_approval_default());
        assert!(!Stage::Compose.human_approval_default());
    }
}
