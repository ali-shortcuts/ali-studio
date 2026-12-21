//! Template library + MCP surface, as data only.
//!
//! OpenMotion exposes MCP tools such as `openmotion_list_templates`,
//! `openmotion_get_template` and `openmotion_create_project`. This module
//! models those tools over an in-memory template library: no network, no
//! Cloud MCP connection, no OAuth sign-in. Connecting to OpenMotion Cloud
//! MCP is refused as `Unsupported` — it needs an OAuth sign-in this VM
//! does not have and must never attempt.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// One template in the library: a named starting point with a short
/// description and a Motion.md skeleton.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Template {
    pub id: String,
    pub name: String,
    pub description: String,
    pub aspect: String,
}

/// The in-memory template library. `openmotion_list_templates` shape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateLibrary {
    pub templates: Vec<Template>,
}

impl TemplateLibrary {
    pub fn new(templates: Vec<Template>) -> Self {
        Self { templates }
    }

    /// `openmotion_list_templates`: every template id + name.
    pub fn list(&self) -> Vec<(&str, &str)> {
        self.templates
            .iter()
            .map(|t| (t.id.as_str(), t.name.as_str()))
            .collect()
    }

    /// `openmotion_get_template`: one template by id, or an `Input` error.
    /// Unknown ids are an error, never a guessed template.
    pub fn get(&self, id: &str) -> Result<&Template> {
        self.templates
            .iter()
            .find(|t| t.id == id)
            .ok_or_else(|| DriverError::Input(format!("unknown template id {id:?}")))
    }
}

/// `openmotion_create_project`: an editable copy of a template. Returns the
/// new project id (template id + a caller-supplied slug). Nothing is
/// copied on disk by this module — the copy is a plan, not a file operation.
pub fn create_project(library: &TemplateLibrary, template_id: &str, slug: &str) -> Result<String> {
    let template = library.get(template_id)?;
    if slug.is_empty()
        || !slug
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(DriverError::Input(
            "project slug must be non-empty and contain only letters, digits, - or _".to_string(),
        ));
    }
    Ok(format!("{}-{}", template.id, slug))
}

/// Connecting to OpenMotion Cloud MCP needs an OAuth 2.1 sign-in. Refused
/// here: no sign-in is attempted, no credentials are used.
pub fn connect_cloud_mcp() -> Result<()> {
    Err(DriverError::Unsupported(
        "OpenMotion Cloud MCP needs an OAuth sign-in; it is never connected from here".to_string(),
    ))
}

/// The local Studio URL is printed at startup by the real app. This is the
/// shape of that address only — no server is started by this module.
pub fn studio_url(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library() -> TemplateLibrary {
        TemplateLibrary::new(vec![
            Template {
                id: "product-launch".to_string(),
                name: "Product Launch".to_string(),
                description: "Hero + feature shots".to_string(),
                aspect: "16:9".to_string(),
            },
            Template {
                id: "vertical-short".to_string(),
                name: "Vertical Short".to_string(),
                description: "9:16 remake starter".to_string(),
                aspect: "9:16".to_string(),
            },
        ])
    }

    #[test]
    fn list_and_get() {
        let lib = library();
        assert_eq!(lib.list().len(), 2);
        assert_eq!(lib.get("product-launch").unwrap().name, "Product Launch");
        assert_eq!(lib.get("nope").unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn create_project_names_and_validates() {
        let lib = library();
        assert_eq!(
            create_project(&lib, "product-launch", "acme-v1").unwrap(),
            "product-launch-acme-v1"
        );
        assert!(create_project(&lib, "nope", "x").is_err());
        assert!(create_project(&lib, "product-launch", "").is_err());
        assert!(create_project(&lib, "product-launch", "bad slug!").is_err());
    }

    #[test]
    fn cloud_mcp_refused() {
        let err = connect_cloud_mcp().unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
    }

    #[test]
    fn studio_url_shape() {
        assert_eq!(studio_url(3000), "http://127.0.0.1:3000");
    }
}
