//! The 9 HyperFrames agent skills + the catalog, as data.
//!
//! From the README "Skills" section: HyperFrames ships 9 skills — a
//! core set (installed by `npx hyperframes skills update`) and
//! on-demand skills. `/hyperframes` carries the render contract and
//! the work loop and must be read first. The catalog
//! (`hyperframes add <block>`) holds about 450 ready-made blocks and
//! components installed as editable source. Skill *text* is never
//! reproduced here — only names, grouping, and use-when summaries, so
//! a merge can route a request to the right skill without copying it.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// Whether a skill ships in the core set or installs on demand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillGroup {
    Core,
    OnDemand,
}

/// One of the 9 published HyperFrames skills (README, "Skills").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    pub name: &'static str,
    pub group: SkillGroup,
    /// Use-when summary, paraphrased from the README table.
    pub use_when: &'static str,
}

/// All 9 published skills, in README order. The six repo-internal
/// skills under `.claude/skills` / `.agents/skills` are excluded by
/// default and are not listed here.
pub const SKILLS: &[Skill] = &[
    Skill {
        name: "hyperframes",
        group: SkillGroup::Core,
        use_when: "Read first for any request to make, edit, animate or render a video; holds the render contract and the work loop",
    },
    Skill {
        name: "hyperframes-cli",
        group: SkillGroup::Core,
        use_when: "The CLI by job: scaffold, check, look at frames, edit the timeline, preview, render, share, project history",
    },
    Skill {
        name: "hyperframes-registry",
        group: SkillGroup::Core,
        use_when: "About 450 ready-made blocks and components installed as editable source; use before hand-building any named visual",
    },
    Skill {
        name: "media-use",
        group: SkillGroup::Core,
        use_when: "Get or make any media for a video: music, SFX, images, icons, voiceover, avatar, generated video, transcripts, cutouts, colour grades",
    },
    Skill {
        name: "reverse-any-video",
        group: SkillGroup::Core,
        use_when: "Rebuilding any video file as an editable HyperFrames project, checked frame by frame against the original",
    },
    Skill {
        name: "style-sampling",
        group: SkillGroup::Core,
        use_when: "Making a new episode in one of five proven styles: Collage, Finance, Animated Science, 3D Brand, 3D True Crime",
    },
    Skill {
        name: "figma",
        group: SkillGroup::OnDemand,
        use_when: "Bring Figma into a video: rendered assets, brand tokens, components, storyboard frames as reconstructed motion",
    },
    Skill {
        name: "slideshow",
        group: SkillGroup::OnDemand,
        use_when: "A presentation or pitch deck: discrete slides, fragment reveals, branching, presenter mode; output is a deck, not an MP4",
    },
    Skill {
        name: "remotion-to-hyperframes",
        group: SkillGroup::OnDemand,
        use_when: "Bringing existing video code or footage into HyperFrames (Remotion first), verified frame by frame",
    },
];

/// Look a skill up by name (with or without the leading `/`).
pub fn route_skill(name: &str) -> Result<&'static Skill> {
    let bare = name.strip_prefix('/').unwrap_or(name);
    SKILLS
        .iter()
        .find(|s| s.name == bare)
        .ok_or_else(|| DriverError::Input(format!("unknown HyperFrames skill '{name}'")))
}

/// The core set — what `npx hyperframes skills update` installs.
pub fn core_skills() -> Vec<&'static Skill> {
    SKILLS.iter().filter(|s| s.group == SkillGroup::Core).collect()
}

/// Kind of catalog block (`hyperframes add <block>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockKind {
    Transition,
    Overlay,
    Title,
    KineticType,
    Caption,
    Chart,
    Map,
    ThreeD,
    CameraMove,
}

/// One catalog block, as data. Blocks install as editable source;
/// nothing is downloaded here — `add_block` only produces the plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogBlock {
    pub name: &'static str,
    pub kind: BlockKind,
    pub description: &'static str,
}

/// Blocks named in the README (the catalog holds ~450; only the ones
/// the README names are listed — the rest are not invented here).
pub const CATALOG_BLOCKS: &[CatalogBlock] = &[
    CatalogBlock {
        name: "flash-through-white",
        kind: BlockKind::Transition,
        description: "shader transition",
    },
    CatalogBlock {
        name: "instagram-follow",
        kind: BlockKind::Overlay,
        description: "social overlay",
    },
    CatalogBlock {
        name: "data-chart",
        kind: BlockKind::Chart,
        description: "animated chart",
    },
];

/// Plan to add a catalog block to a composition: the block is
/// installed as editable source into the project; no download happens
/// in Ali Studio — the caller runs `npx hyperframes add <name>`.
pub fn add_block(name: &str) -> Result<&'static CatalogBlock> {
    CATALOG_BLOCKS.iter().find(|b| b.name == name).ok_or_else(|| {
        DriverError::NotMeasured(format!(
            "catalog block '{name}' is not one of the README-named blocks; \
             the full catalog (~450 blocks) is not inventoried here"
        ))
    })
}

/// Paid / account-gated HyperFrames surfaces. All refused, never
/// called: the Studio Pro plan ($25/mo) adds HeyGen Video 1, Seedance
/// 2.5, Lyria 3 Pro and credits; `share` needs a signed-in account.
pub fn studio_pro_feature(feature: &str) -> Result<()> {
    Err(DriverError::Unsupported(format!(
        "HyperFrames Studio Pro feature '{feature}' needs a paid plan and a signed-in account; no account, key or call was made"
    )))
}

pub fn share() -> Result<()> {
    Err(DriverError::Unsupported(
        "hyperframes share needs a signed-in HyperFrames account; \
         no review link was created".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nine_skills_six_core_three_on_demand() {
        assert_eq!(SKILLS.len(), 9);
        assert_eq!(core_skills().len(), 6);
        assert_eq!(
            SKILLS.iter().filter(|s| s.group == SkillGroup::OnDemand).count(),
            3
        );
    }

    #[test]
    fn hyperframes_skill_is_first_and_read_first() {
        let s = route_skill("/hyperframes").unwrap();
        assert_eq!(s.name, "hyperframes");
        assert!(s.use_when.contains("Read first"));
        assert_eq!(route_skill("hyperframes-cli").unwrap().group, SkillGroup::Core);
    }

    #[test]
    fn unknown_skill_is_input_error() {
        assert_eq!(
            route_skill("nope").unwrap_err().mcp_kind(), "input"
        );
    }

    #[test]
    fn readme_named_catalog_blocks() {
        assert_eq!(add_block("flash-through-white").unwrap().kind, BlockKind::Transition);
        assert_eq!(add_block("data-chart").unwrap().kind, BlockKind::Chart);
        assert_eq!(
            add_block("something-else").unwrap_err().mcp_kind(), "not_measured"
        );
    }

    #[test]
    fn pro_and_share_refused() {
        assert_eq!(
            studio_pro_feature("Seedance 2.5").unwrap_err().mcp_kind(), "unsupported"
        );
        assert_eq!(share().unwrap_err().mcp_kind(), "unsupported");
    }
}
