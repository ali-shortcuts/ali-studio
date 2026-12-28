//! Plugin manifest schema + validation.
//!
//! A manifest describes a future kernel plugin / section package
//! before any code is loaded. Validation collects **every** problem
//! (field, stable code, message) so an author fixes a manifest in one
//! pass. Unknown fields are denied: a typo must not silently drop a
//! permission or capability declaration.

use crate::capability::Capability;
use crate::types::{SectionId, ToolDescriptor};
use crate::version::ApiVersion;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Current manifest schema version (two numbers, like everything else).
pub const MANIFEST_SCHEMA: ApiVersion = ApiVersion::new(1, 0);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PluginKind {
    /// Compiled into the host binary.
    Builtin,
    /// Separate process speaking MCP/JSON over stdio or a socket.
    McpServer,
    /// Dynamically loaded library (future; host must sandbox).
    DynamicLibrary,
    /// WebAssembly module (future; host must sandbox).
    Wasm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Permission {
    Network,
    FilesystemRead,
    FilesystemWrite,
    ProcessSpawn,
    SecretsRead,
    Clipboard,
    CameraMicrophone,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginManifest {
    pub schema: ApiVersion,
    /// Reverse-DNS-ish or kebab id, e.g. `ali-studio.media-tools`.
    pub id: String,
    pub name: String,
    /// Two-number version string, e.g. `"0.1"`.
    pub version: String,
    pub kind: PluginKind,
    /// Bridge API the plugin was built against.
    pub api: ApiVersion,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub sections: BTreeSet<SectionId>,
    #[serde(default)]
    pub provides: BTreeSet<Capability>,
    #[serde(default)]
    pub requires: BTreeSet<Capability>,
    #[serde(default)]
    pub tools: Vec<ToolDescriptor>,
    #[serde(default)]
    pub permissions: BTreeSet<Permission>,
    /// Plugin ids this plugin depends on.
    #[serde(default)]
    pub dependencies: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidationError {
    pub field: String,
    pub code: String,
    pub message: String,
}

fn err(field: &str, code: &str, message: impl Into<String>) -> ValidationError {
    ValidationError { field: field.into(), code: code.into(), message: message.into() }
}

fn valid_plugin_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id.split('.').all(|part| {
            !part.is_empty()
                && part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
        })
}

impl PluginManifest {
    pub fn from_json(text: &str) -> Result<Self, String> {
        serde_json::from_str(text).map_err(|e| e.to_string())
    }

    /// All validation problems; empty means valid. `host_api` is the
    /// bridge version of the loading host.
    pub fn validate(&self, host_api: ApiVersion) -> Vec<ValidationError> {
        let mut errors = Vec::new();
        if !MANIFEST_SCHEMA.can_serve(self.schema) {
            errors.push(err("schema", "MANIFEST_SCHEMA_UNSUPPORTED",
                format!("schema {} not supported (host speaks {})", self.schema, MANIFEST_SCHEMA)));
        }
        if !valid_plugin_id(&self.id) {
            errors.push(err("id", "MANIFEST_ID_INVALID",
                "id must be lowercase dot/kebab segments"));
        }
        if self.name.trim().is_empty() {
            errors.push(err("name", "MANIFEST_NAME_EMPTY", "name must not be empty"));
        }
        if ApiVersion::parse(&self.version).is_err() {
            errors.push(err("version", "MANIFEST_VERSION_INVALID",
                "version must be exactly two numbers, e.g. \"0.1\""));
        }
        if !host_api.can_serve(self.api) {
            errors.push(err("api", "MANIFEST_API_INCOMPATIBLE",
                format!("plugin built against {} but host speaks {}", self.api, host_api)));
        }
        for cap in self.provides.iter().chain(&self.requires) {
            if !Capability::is_valid_name(cap.as_str()) {
                errors.push(err("capabilities", "MANIFEST_CAPABILITY_INVALID",
                    format!("invalid capability name: {}", cap.as_str())));
            }
        }
        if let Some(both) = self.provides.intersection(&self.requires).next() {
            errors.push(err("capabilities", "MANIFEST_CAPABILITY_CYCLE",
                format!("capability both provided and required: {both}")));
        }
        for section in &self.sections {
            if !section.is_valid() {
                errors.push(err("sections", "MANIFEST_SECTION_INVALID",
                    format!("invalid section id: {section}")));
            }
        }
        let mut tool_names = BTreeSet::new();
        for tool in &self.tools {
            if tool.name.is_empty() || !tool_names.insert(tool.name.clone()) {
                errors.push(err("tools", "MANIFEST_TOOL_DUPLICATE_OR_EMPTY",
                    format!("duplicate or empty tool name: {:?}", tool.name)));
            }
            // KernelHost::register rejects whitespace/control tool names;
            // a manifest that validates here must not fail there.
            if tool.name.chars().any(|c| c.is_whitespace() || c.is_control()) {
                errors.push(err("tools", "MANIFEST_TOOL_NAME_INVALID",
                    format!("tool name must not contain whitespace or control characters: {:?}", tool.name)));
            }
            if !tool.section.is_valid() {
                errors.push(err("tools", "MANIFEST_TOOL_SECTION_INVALID",
                    format!("tool {} has invalid section id: {}", tool.name, tool.section)));
            }
            if !self.sections.is_empty() && !self.sections.contains(&tool.section) {
                errors.push(err("tools", "MANIFEST_TOOL_SECTION_UNDECLARED",
                    format!("tool {} uses undeclared section {}", tool.name, tool.section)));
            }
            let schema_ok = tool.input_schema.get("type").and_then(|t| t.as_str()) == Some("object");
            if !schema_ok {
                errors.push(err("tools", "MANIFEST_TOOL_SCHEMA_INVALID",
                    format!("tool {} input_schema must be a JSON Schema object", tool.name)));
            }
        }
        for dep in &self.dependencies {
            if dep == &self.id {
                errors.push(err("dependencies", "MANIFEST_DEPENDENCY_SELF",
                    "plugin must not depend on itself"));
            } else if !valid_plugin_id(dep) {
                errors.push(err("dependencies", "MANIFEST_DEPENDENCY_INVALID",
                    format!("invalid dependency id: {dep}")));
            }
        }
        // High-risk permissions need an explicit justification in the
        // description so a reviewer sees intent, not just a flag.
        for perm in [Permission::SecretsRead, Permission::ProcessSpawn] {
            if self.permissions.contains(&perm) && self.description.trim().chars().count() < 20 {
                errors.push(err("permissions", "MANIFEST_PERMISSION_UNJUSTIFIED",
                    format!("{perm:?} requires a description of at least 20 characters explaining why")));
            }
        }
        errors
    }

    pub fn is_valid(&self, host_api: ApiVersion) -> bool {
        self.validate(host_api).is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::version::API_VERSION;

    fn good() -> PluginManifest {
        PluginManifest::from_json(r#"{
            "schema": {"major":1,"minor":0},
            "id": "ali-studio.media-tools",
            "name": "Media Tools",
            "version": "0.1",
            "kind": "builtin",
            "api": {"major":1,"minor":0},
            "description": "Native media section tools for the kernel.",
            "sections": ["media"],
            "provides": ["section.media"],
            "requires": ["tools.call"],
            "tools": [{"name":"media.probe","section":"media",
                       "input_schema":{"type":"object","properties":{}}}],
            "permissions": ["filesystem-read"]
        }"#).unwrap()
    }

    #[test]
    fn valid_manifest_passes() {
        assert!(good().is_valid(API_VERSION), "{:?}", good().validate(API_VERSION));
    }

    #[test]
    fn validation_collects_all_errors() {
        let mut m = good();
        m.id = "Bad Id!".into();
        m.version = "0.1.0".into();
        m.api = ApiVersion::new(2, 0);
        m.tools.push(m.tools[0].clone());
        m.dependencies.insert(m.id.clone());
        let codes: Vec<_> = m.validate(API_VERSION).into_iter().map(|e| e.code).collect();
        for expected in [
            "MANIFEST_ID_INVALID",
            "MANIFEST_VERSION_INVALID",
            "MANIFEST_API_INCOMPATIBLE",
            "MANIFEST_TOOL_DUPLICATE_OR_EMPTY",
        ] {
            assert!(codes.iter().any(|c| c == expected), "{expected} missing in {codes:?}");
        }
    }

    #[test]
    fn newer_schema_minor_is_rejected() {
        // Schema 1.1 may carry semantics this 1.0 host does not know;
        // major-only checking silently accepted it.
        let mut m = good();
        m.schema = ApiVersion::new(1, 1);
        assert!(m.validate(API_VERSION).iter().any(|e| e.code == "MANIFEST_SCHEMA_UNSUPPORTED"));
    }

    #[test]
    fn unknown_fields_are_denied() {
        let text = r#"{"schema":{"major":1,"minor":0},"id":"a.b","name":"x",
            "version":"0.1","kind":"builtin","api":{"major":1,"minor":0},
            "permisions":[]}"#;
        assert!(PluginManifest::from_json(text).is_err());
    }

    #[test]
    fn tool_name_and_section_are_validated_like_the_host() {
        let mut m = good();
        m.tools[0].name = "media probe".into();
        m.tools[0].section = crate::types::SectionId::new("Bad Section!");
        m.sections.clear();
        let codes: Vec<_> = m.validate(API_VERSION).into_iter().map(|e| e.code).collect();
        assert!(codes.iter().any(|c| c == "MANIFEST_TOOL_NAME_INVALID"), "{codes:?}");
        assert!(codes.iter().any(|c| c == "MANIFEST_TOOL_SECTION_INVALID"), "{codes:?}");
    }

    #[test]
    fn risky_permission_needs_justification() {
        let mut m = good();
        m.description = "short".into();
        m.permissions.insert(Permission::SecretsRead);
        assert!(m.validate(API_VERSION).iter().any(|e| e.code == "MANIFEST_PERMISSION_UNJUSTIFIED"));
    }
}
