//! Adapters from existing unified-core types (feature `unified-core`).
//! Kept behind a feature so the crate stays standalone for a future
//! Living Kernel checkout that does not carry this workspace.

use crate::types::{SectionId, ToolDescriptor};
use unified_core::bug_monitor::Section;
use unified_core::ToolDef;

impl From<&Section> for SectionId {
    fn from(section: &Section) -> Self {
        let id = match section {
            Section::Gateway => "gateway",
            Section::Orchestration => "orchestration",
            Section::Website => "website",
            Section::Media => "media",
            Section::News => "news",
            Section::Scanner => "scanner",
            Section::Telegram => "telegram",
            Section::Installer => "installer",
            Section::Core => "core",
            Section::Mcp => "mcp",
            Section::Custom(name) => return SectionId::new(name.clone()),
        };
        SectionId::new(id)
    }
}

impl From<&ToolDef> for ToolDescriptor {
    fn from(tool: &ToolDef) -> Self {
        Self {
            name: tool.name.clone(),
            section: SectionId::new(tool.section.clone()),
            description: tool.description.clone(),
            input_schema: tool.input_schema.clone(),
            // unified-core does not classify side effects; default to
            // the safe assumption until the owning section annotates.
            side_effecting: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn section_and_tool_adapters() {
        assert_eq!(SectionId::from(&Section::Media).as_str(), "media");
        assert_eq!(SectionId::from(&Section::Custom("kernel".into())).as_str(), "kernel");
        let tool = ToolDef {
            name: "media.probe".into(),
            section: "media".into(),
            description: "probe".into(),
            input_schema: serde_json::json!({"type": "object"}),
        };
        let desc = ToolDescriptor::from(&tool);
        assert_eq!(desc.section.as_str(), "media");
        assert!(desc.side_effecting);
    }
}
