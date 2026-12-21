//! Plugin-first architecture, as data (Agent AE, round 12).
//!
//! OpenCut's rewrite is plugin-first: third-party plugins extend the
//! editor through the Editor API. A plugin here is a declaration (id,
//! capabilities) — no plugin code is loaded or executed. `route()` maps
//! each declared capability to an Ali Studio operation or an honest
//! refusal.
//!
//! Rust-form workflow shape only — NOT a port of OpenCut's code (MIT).
//!
//! DEDUP at merge: the work dir's `OcError` / `OcErrorKind` are
//! dropped; the crate's single `driver_common::DriverError` is used,
//! via the crate's `rust_form::Result` alias.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// One capability a plugin declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capability {
    /// Cut / trim / split on the timeline.
    TimelineEdit,
    /// Text overlays and captions.
    Text,
    /// Cross-dissolve transitions.
    Transition,
    /// Export / render.
    Export,
    /// Speech-to-text (needs weights — refused here).
    Transcribe,
    /// AI image/video/audio generation (paid fal.ai — refused here).
    Generate,
    /// Colour grading (no colour driver in Ali Studio — refused).
    ColourGrade,
    /// Unknown / undeclared capability: never guessed.
    Unknown,
}

/// Where a capability routes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// Maps to an existing Ali Studio operation.
    AliStudio(&'static str),
    /// Honestly refused.
    Refused,
}

impl Capability {
    pub fn route(self) -> Route {
        match self {
            Capability::TimelineEdit => Route::AliStudio("cut/concat/render"),
            Capability::Text => Route::AliStudio("overlay/caption"),
            Capability::Transition => Route::AliStudio("render cross_dissolve"),
            Capability::Export => Route::AliStudio("export"),
            Capability::Transcribe | Capability::Generate | Capability::ColourGrade | Capability::Unknown => {
                Route::Refused
            }
        }
    }
}

/// A third-party plugin declaration. Code is never loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plugin {
    pub id: String,
    pub name: String,
    pub capabilities: Vec<Capability>,
}

impl Plugin {
    pub fn new(id: impl Into<String>, name: impl Into<String>, capabilities: Vec<Capability>) -> Result<Self> {
        let id = id.into();
        if id.is_empty() {
            return Err(DriverError::Input(
                "plugin id must not be empty".to_string(),
            ));
        }
        if capabilities.is_empty() {
            return Err(DriverError::Input(
                "plugin must declare at least one capability".to_string(),
            ));
        }
        if capabilities.contains(&Capability::Unknown) {
            return Err(DriverError::Input(
                "plugin declares an unknown capability; declare it explicitly or drop it".to_string(),
            ));
        }
        Ok(Self { id, name: name.into(), capabilities })
    }

    /// Route every capability; returns (routed, refused) counts.
    pub fn route_all(&self) -> (usize, usize) {
        let mut routed = 0;
        let mut refused = 0;
        for cap in &self.capabilities {
            match cap.route() {
                Route::AliStudio(_) => routed += 1,
                Route::Refused => refused += 1,
            }
        }
        (routed, refused)
    }
}

/// Registry of installed plugin declarations.
#[derive(Debug, Default)]
pub struct PluginRegistry {
    pub plugins: Vec<Plugin>,
}

impl PluginRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn install(&mut self, plugin: Plugin) -> Result<()> {
        if self.plugins.iter().any(|p| p.id == plugin.id) {
            return Err(DriverError::Input(format!(
                "plugin {} is already installed",
                plugin.id
            )));
        }
        self.plugins.push(plugin);
        Ok(())
    }

    pub fn uninstall(&mut self, id: &str) -> Result<Plugin> {
        let idx = self.plugins.iter().position(|p| p.id == id)
            .ok_or_else(|| DriverError::Input(format!("no installed plugin {id}")))?;
        Ok(self.plugins.remove(idx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_plugin_routes() {
        let p = Plugin::new("trim-plus", "Trim Plus", vec![Capability::TimelineEdit, Capability::Export]).unwrap();
        assert_eq!(p.route_all(), (2, 0));
    }

    #[test]
    fn ai_plugin_refused() {
        let p = Plugin::new("gen-ai", "Gen AI", vec![Capability::Generate, Capability::Transcribe]).unwrap();
        assert_eq!(p.route_all(), (0, 2));
    }

    #[test]
    fn unknown_capability_rejected_at_install() {
        assert!(Plugin::new("bad", "Bad", vec![Capability::Unknown]).is_err());
    }

    #[test]
    fn empty_capabilities_rejected() {
        assert!(Plugin::new("empty", "Empty", vec![]).is_err());
    }

    #[test]
    fn duplicate_install_refused() {
        let mut reg = PluginRegistry::new();
        let p = Plugin::new("x", "X", vec![Capability::Text]).unwrap();
        reg.install(p.clone()).unwrap();
        assert!(reg.install(p).is_err());
        assert_eq!(reg.uninstall("x").unwrap().id, "x");
        assert!(reg.uninstall("x").is_err());
    }
}
