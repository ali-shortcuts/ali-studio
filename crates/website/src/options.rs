//! Website section options (wave 19): typed registry, validation,
//! defaults, presets and profiles for sites, models, session,
//! gates, extraction and monitor.
//!
//! Honesty rule: `implemented` options are wired in this module to
//! an existing type or decision (`ChatOptions`, `BrowserOptions`,
//! driver descriptors, gate/reply/monitor decisions). Registry-only
//! options are validated and stored but have no consumer yet; the
//! counts in [`counts`] keep the two apart. No option can enable a
//! second browser, bypass verification, accept Terms, automate
//! sign-in, or dispatch to an unmapped site: those gates stay in
//! the drivers and are not option-controlled.

pub const SECTION: &str = "website";

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const OPTIONS_SCHEMA_VERSION: u32 = 1;

/// One stored option value. Choices are stored as text and checked
/// against the spec's choice list; scaled integers stand in for
/// fractions (for example percent) so values stay exact and ordered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum OptionValue {
    Bool(bool),
    Int(i64),
    Text(String),
}

impl OptionValue {
    pub fn kind_name(&self) -> &'static str {
        match self {
            OptionValue::Bool(_) => "bool",
            OptionValue::Int(_) => "int",
            OptionValue::Text(_) => "text",
        }
    }
    pub fn as_bool(&self) -> Option<bool> {
        match self { OptionValue::Bool(v) => Some(*v), _ => None }
    }
    pub fn as_int(&self) -> Option<i64> {
        match self { OptionValue::Int(v) => Some(*v), _ => None }
    }
    pub fn as_text(&self) -> Option<&str> {
        match self { OptionValue::Text(v) => Some(v), _ => None }
    }
    pub fn to_json(&self) -> serde_json::Value {
        match self {
            OptionValue::Bool(v) => serde_json::json!(*v),
            OptionValue::Int(v) => serde_json::json!(*v),
            OptionValue::Text(v) => serde_json::json!(v),
        }
    }
    fn from_json(raw: &serde_json::Value) -> Option<OptionValue> {
        if let Some(v) = raw.as_bool() {
            Some(OptionValue::Bool(v))
        } else if let Some(v) = raw.as_i64() {
            Some(OptionValue::Int(v))
        } else {
            raw.as_str().map(|v| OptionValue::Text(v.to_string()))
        }
    }
}

impl From<bool> for OptionValue {
    fn from(v: bool) -> Self { OptionValue::Bool(v) }
}
impl From<i64> for OptionValue {
    fn from(v: i64) -> Self { OptionValue::Int(v) }
}
impl From<&str> for OptionValue {
    fn from(v: &str) -> Self { OptionValue::Text(v.to_string()) }
}
impl From<String> for OptionValue {
    fn from(v: String) -> Self { OptionValue::Text(v) }
}

/// Const-friendly default / preset value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefaultValue {
    Bool(bool),
    Int(i64),
    Text(&'static str),
}

impl DefaultValue {
    pub fn to_value(&self) -> OptionValue {
        match self {
            DefaultValue::Bool(v) => OptionValue::Bool(*v),
            DefaultValue::Int(v) => OptionValue::Int(*v),
            DefaultValue::Text(v) => OptionValue::Text((*v).to_string()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OptionKind {
    Bool,
    Int,
    Text,
    Choice,
}

impl OptionKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            OptionKind::Bool => "bool",
            OptionKind::Int => "int",
            OptionKind::Text => "text",
            OptionKind::Choice => "choice",
        }
    }
}

/// One registered option. `implemented` is honest bookkeeping:
/// true only when this module wires the value into an existing
/// type or decision function (`wired_to` names it); false means
/// registry-only (validated, stored, preset-able, no consumer yet).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OptionSpec {
    pub id: &'static str,
    pub group: &'static str,
    pub label: &'static str,
    pub help: &'static str,
    pub kind: OptionKind,
    pub default: DefaultValue,
    pub min: Option<i64>,
    pub max: Option<i64>,
    pub choices: &'static [&'static str],
    pub max_chars: usize,
    pub implemented: bool,
    pub wired_to: &'static str,
    pub restart_required: bool,
}

const fn base(
    id: &'static str,
    group: &'static str,
    label: &'static str,
    help: &'static str,
    kind: OptionKind,
    default: DefaultValue,
    implemented: bool,
    wired_to: &'static str,
) -> OptionSpec {
    OptionSpec {
        id, group, label, help, kind, default,
        min: None, max: None, choices: &[], max_chars: 0,
        implemented, wired_to, restart_required: false,
    }
}

const fn b(id: &'static str, group: &'static str, label: &'static str, help: &'static str,
           default: bool, implemented: bool, wired_to: &'static str) -> OptionSpec {
    base(id, group, label, help, OptionKind::Bool, DefaultValue::Bool(default), implemented, wired_to)
}

const fn i(id: &'static str, group: &'static str, label: &'static str, help: &'static str,
           default: i64, min: i64, max: i64, implemented: bool, wired_to: &'static str) -> OptionSpec {
    let mut spec = base(id, group, label, help, OptionKind::Int, DefaultValue::Int(default), implemented, wired_to);
    spec.min = Some(min);
    spec.max = Some(max);
    spec
}

const fn c(id: &'static str, group: &'static str, label: &'static str, help: &'static str,
           default: &'static str, choices: &'static [&'static str],
           implemented: bool, wired_to: &'static str) -> OptionSpec {
    let mut spec = base(id, group, label, help, OptionKind::Choice, DefaultValue::Text(default), implemented, wired_to);
    spec.choices = choices;
    spec
}

const fn t(id: &'static str, group: &'static str, label: &'static str, help: &'static str,
           default: &'static str, max_chars: usize,
           implemented: bool, wired_to: &'static str) -> OptionSpec {
    let mut spec = base(id, group, label, help, OptionKind::Text, DefaultValue::Text(default), implemented, wired_to);
    spec.max_chars = max_chars;
    spec
}

/// A named bundle of overrides applied over the defaults.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Preset {
    pub name: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub overrides: &'static [(&'static str, DefaultValue)],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct RegistryCounts {
    pub total: usize,
    pub implemented: usize,
    pub registry_only: usize,
    pub groups: usize,
    pub presets: usize,
}

pub fn registry() -> &'static [OptionSpec] { REGISTRY }

pub fn spec(id: &str) -> Option<&'static OptionSpec> {
    REGISTRY.iter().find(|s| s.id == id)
}

pub fn groups() -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for s in REGISTRY {
        if !out.contains(&s.group) {
            out.push(s.group);
        }
    }
    out
}

pub fn by_group(group: &str) -> Vec<&'static OptionSpec> {
    REGISTRY.iter().filter(|s| s.group == group).collect()
}

pub fn counts() -> RegistryCounts {
    let implemented = REGISTRY.iter().filter(|s| s.implemented).count();
    RegistryCounts {
        total: REGISTRY.len(),
        implemented,
        registry_only: REGISTRY.len() - implemented,
        groups: groups().len(),
        presets: PRESETS.len(),
    }
}

/// Case-insensitive substring search over id, group, label and help.
pub fn search(query: &str) -> Vec<&'static OptionSpec> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return REGISTRY.iter().collect();
    }
    REGISTRY
        .iter()
        .filter(|s| {
            s.id.contains(&q)
                || s.group.contains(&q)
                || s.label.to_ascii_lowercase().contains(&q)
                || s.help.to_ascii_lowercase().contains(&q)
        })
        .collect()
}

pub fn presets() -> &'static [Preset] { PRESETS }

pub fn preset(name: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.name == name)
}

/// Validate one value against its spec. Error text names the option
/// and the rule, never the supplied text value.
pub fn validate_value(spec: &OptionSpec, value: &OptionValue) -> Result<(), String> {
    match spec.kind {
        OptionKind::Bool => {
            if value.as_bool().is_none() {
                return Err(format!("option {} must be bool, got {}", spec.id, value.kind_name()));
            }
        }
        OptionKind::Int => {
            let Some(v) = value.as_int() else {
                return Err(format!("option {} must be int, got {}", spec.id, value.kind_name()));
            };
            if let Some(min) = spec.min {
                if v < min {
                    return Err(format!("option {} must be at least {min}", spec.id));
                }
            }
            if let Some(max) = spec.max {
                if v > max {
                    return Err(format!("option {} must be at most {max}", spec.id));
                }
            }
        }
        OptionKind::Text | OptionKind::Choice => {
            let Some(v) = value.as_text() else {
                return Err(format!("option {} must be text, got {}", spec.id, value.kind_name()));
            };
            if v.chars().any(|ch| ch.is_control()) {
                return Err(format!("option {} must not contain control characters", spec.id));
            }
            if spec.kind == OptionKind::Choice {
                if !spec.choices.contains(&v) {
                    return Err(format!(
                        "option {} must be one of: {}",
                        spec.id,
                        spec.choices.join(", ")
                    ));
                }
            } else if spec.max_chars > 0 && v.chars().count() > spec.max_chars {
                return Err(format!(
                    "option {} must be at most {} characters",
                    spec.id, spec.max_chars
                ));
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OptionDiff {
    pub id: String,
    pub group: String,
    pub default: serde_json::Value,
    pub current: serde_json::Value,
}

/// A complete, validated set of option values for this section.
/// Missing keys (from a partial stored profile) read as defaults.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OptionSet {
    values: BTreeMap<String, OptionValue>,
}

impl Default for OptionSet {
    fn default() -> Self { Self::defaults() }
}

impl OptionSet {
    pub fn defaults() -> Self {
        let mut values = BTreeMap::new();
        for s in REGISTRY {
            values.insert(s.id.to_string(), s.default.to_value());
        }
        OptionSet { values }
    }

    pub fn from_preset(name: &str) -> Result<Self, String> {
        let preset = preset(name).ok_or_else(|| format!("unknown preset {name:?}"))?;
        let mut set = Self::defaults();
        for (id, value) in preset.overrides {
            set.set(id, value.to_value())?;
        }
        let problems = set.validate();
        if problems.is_empty() {
            Ok(set)
        } else {
            Err(problems.join("; "))
        }
    }

    pub fn get(&self, id: &str) -> Option<OptionValue> {
        if let Some(v) = self.values.get(id) {
            return Some(v.clone());
        }
        spec(id).map(|s| s.default.to_value())
    }

    pub fn get_bool(&self, id: &str) -> bool {
        self.get(id).and_then(|v| v.as_bool()).unwrap_or(false)
    }

    pub fn get_int(&self, id: &str) -> i64 {
        self.get(id).and_then(|v| v.as_int()).unwrap_or(0)
    }

    pub fn get_text(&self, id: &str) -> String {
        self.get(id)
            .and_then(|v| v.as_text().map(str::to_string))
            .unwrap_or_default()
    }

    /// Set one option atomically: unknown ids, wrong types,
    /// out-of-range values and cross-field violations are refused
    /// and the previous value stays in place.
    pub fn set(&mut self, id: &str, value: OptionValue) -> Result<(), String> {
        let spec = spec(id).ok_or_else(|| format!("unknown option {id:?}"))?;
        validate_value(spec, &value)?;
        let mut trial = self.clone();
        trial.values.insert(id.to_string(), value);
        let problems = trial.validate();
        if !problems.is_empty() {
            return Err(problems.join("; "));
        }
        *self = trial;
        Ok(())
    }

    pub fn set_json(&mut self, id: &str, raw: &serde_json::Value) -> Result<(), String> {
        let value = OptionValue::from_json(raw)
            .ok_or_else(|| format!("option {id} must be bool, int or text"))?;
        self.set(id, value)
    }

    /// Set several options atomically. Needed when a valid end
    /// state passes through an invalid intermediate one, such as
    /// switching update source from polling to webhook.
    pub fn set_many(&mut self, entries: &[(&str, OptionValue)]) -> Result<(), String> {
        let mut trial = self.clone();
        for (id, value) in entries {
            let spec = spec(id).ok_or_else(|| format!("unknown option {id:?}"))?;
            validate_value(spec, value)?;
            trial.values.insert(id.to_string(), value.clone());
        }
        let problems = trial.validate();
        if !problems.is_empty() {
            return Err(problems.join("; "));
        }
        *self = trial;
        Ok(())
    }

    pub fn reset(&mut self, id: &str) -> Result<(), String> {
        let spec = spec(id).ok_or_else(|| format!("unknown option {id:?}"))?;
        self.set(id, spec.default.to_value())
    }

    pub fn reset_group(&mut self, group: &str) -> Result<usize, String> {
        let members = by_group(group);
        if members.is_empty() {
            return Err(format!("unknown option group {group:?}"));
        }
        let mut trial = self.clone();
        for member in &members {
            trial.values.insert(member.id.to_string(), member.default.to_value());
        }
        let problems = trial.validate();
        if !problems.is_empty() {
            return Err(problems.join("; "));
        }
        *self = trial;
        Ok(members.len())
    }

    /// Apply another set's non-default values over this one, atomically.
    pub fn merge_overlay(&mut self, overlay: &OptionSet) -> Result<usize, String> {
        let mut trial = self.clone();
        let mut applied = 0usize;
        for diff in overlay.diff() {
            let value = overlay.get(&diff.id).expect("diff id resolves");
            trial.set(&diff.id, value)?;
            applied += 1;
        }
        *self = trial;
        Ok(applied)
    }

    pub fn diff(&self) -> Vec<OptionDiff> {
        let mut out = Vec::new();
        for s in REGISTRY {
            let current = self.get(s.id).expect("registered id resolves");
            if current != s.default.to_value() {
                out.push(OptionDiff {
                    id: s.id.to_string(),
                    group: s.group.to_string(),
                    default: s.default.to_value().to_json(),
                    current: current.to_json(),
                });
            }
        }
        out
    }

    pub fn is_default(&self) -> bool { self.diff().is_empty() }

    /// Every problem with this set: unknown stored ids, invalid
    /// values, and section cross-field rules. Empty means valid.
    pub fn validate(&self) -> Vec<String> {
        let mut problems = Vec::new();
        for (id, value) in &self.values {
            match spec(id) {
                None => problems.push(format!("unknown option {id:?}")),
                Some(s) => {
                    if let Err(e) = validate_value(s, value) {
                        problems.push(e);
                    }
                }
            }
        }
        cross_validate(self, &mut problems);
        problems
    }

    /// Stored form: schema, section and only the non-default values.
    pub fn to_json(&self) -> serde_json::Value {
        let mut values = serde_json::Map::new();
        for diff in self.diff() {
            values.insert(diff.id, diff.current);
        }
        serde_json::json!({
            "schema": OPTIONS_SCHEMA_VERSION,
            "section": SECTION,
            "values": values,
        })
    }

    /// Parse the stored form, or a bare `{id: value}` object.
    /// Unknown ids and invalid values fail closed.
    pub fn from_json(raw: &serde_json::Value) -> Result<Self, String> {
        let obj = raw.as_object().ok_or("options must be a JSON object")?;
        let values = if obj.contains_key("values") || obj.contains_key("schema") {
            if let Some(schema) = obj.get("schema") {
                if schema.as_u64() != Some(OPTIONS_SCHEMA_VERSION as u64) {
                    return Err("unsupported options schema version".into());
                }
            }
            if let Some(section) = obj.get("section") {
                if section.as_str() != Some(SECTION) {
                    return Err("options belong to a different section".into());
                }
            }
            for key in obj.keys() {
                if !matches!(key.as_str(), "schema" | "section" | "values") {
                    return Err(format!("unknown options field {key:?}"));
                }
            }
            obj.get("values")
                .and_then(|v| v.as_object())
                .ok_or("options values must be an object")?
        } else {
            obj
        };
        if values.len() > REGISTRY.len() {
            return Err("too many option values".into());
        }
        let mut set = Self::defaults();
        for (id, value) in values {
            set.set_json(id, value)?;
        }
        Ok(set)
    }

    pub fn from_json_str(text: &str) -> Result<Self, String> {
        if text.len() > 256_000 {
            return Err("options document too large".into());
        }
        let raw: serde_json::Value =
            serde_json::from_str(text).map_err(|_| "options document is not valid JSON")?;
        Self::from_json(&raw)
    }

    /// Full registry with current values, for a settings UI.
    pub fn registry_json(&self) -> serde_json::Value {
        let counts = counts();
        serde_json::json!({
            "schema": OPTIONS_SCHEMA_VERSION,
            "section": SECTION,
            "counts": {
                "total": counts.total,
                "implemented": counts.implemented,
                "registryOnly": counts.registry_only,
                "groups": counts.groups,
                "presets": counts.presets,
            },
            "groups": groups(),
            "presets": PRESETS.iter().map(|p| serde_json::json!({
                "name": p.name, "label": p.label, "description": p.description,
                "overrides": p.overrides.len(),
            })).collect::<Vec<_>>(),
            "options": REGISTRY.iter().map(|s| serde_json::json!({
                "id": s.id,
                "group": s.group,
                "label": s.label,
                "help": s.help,
                "kind": s.kind.as_str(),
                "default": s.default.to_value().to_json(),
                "current": self.get(s.id).map(|v| v.to_json()),
                "min": s.min,
                "max": s.max,
                "choices": s.choices,
                "maxChars": s.max_chars,
                "implemented": s.implemented,
                "wiredTo": s.wired_to,
                "restartRequired": s.restart_required,
            })).collect::<Vec<_>>(),
        })
    }
}

fn valid_profile_name(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty()
        && name.chars().count() <= 48
        && name.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, ' ' | '-' | '_'))
}

/// Named user profiles over this section's options. Names are plain
/// labels; profile values go through the same validation as any set.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OptionProfiles {
    active: Option<String>,
    profiles: BTreeMap<String, OptionSet>,
}

impl OptionProfiles {
    pub fn new() -> Self { Self::default() }

    pub fn names(&self) -> Vec<&str> {
        self.profiles.keys().map(String::as_str).collect()
    }

    pub fn active_name(&self) -> Option<&str> { self.active.as_deref() }

    pub fn get(&self, name: &str) -> Option<&OptionSet> {
        self.profiles.get(name.trim())
    }

    pub fn active_set(&self) -> Option<&OptionSet> {
        self.active.as_deref().and_then(|name| self.profiles.get(name))
    }

    pub fn add(&mut self, name: &str, set: OptionSet) -> Result<(), String> {
        let name = name.trim();
        if !valid_profile_name(name) {
            return Err("profile name must be 1-48 letters, digits, spaces, '-' or '_'".into());
        }
        if self.profiles.len() >= 64 && !self.profiles.contains_key(name) {
            return Err("at most 64 option profiles".into());
        }
        let problems = set.validate();
        if !problems.is_empty() {
            return Err(problems.join("; "));
        }
        self.profiles.insert(name.to_string(), set);
        if self.active.is_none() {
            self.active = Some(name.to_string());
        }
        Ok(())
    }

    pub fn add_preset(&mut self, name: &str, preset_name: &str) -> Result<(), String> {
        self.add(name, OptionSet::from_preset(preset_name)?)
    }

    pub fn duplicate(&mut self, from: &str, to: &str) -> Result<(), String> {
        let set = self
            .get(from)
            .cloned()
            .ok_or_else(|| format!("unknown profile {from:?}"))?;
        self.add(to, set)
    }

    pub fn rename(&mut self, from: &str, to: &str) -> Result<(), String> {
        let to = to.trim();
        if !valid_profile_name(to) {
            return Err("profile name must be 1-48 letters, digits, spaces, '-' or '_'".into());
        }
        if self.profiles.contains_key(to) {
            return Err(format!("profile {to:?} already exists"));
        }
        let set = self
            .profiles
            .remove(from.trim())
            .ok_or_else(|| format!("unknown profile {from:?}"))?;
        self.profiles.insert(to.to_string(), set);
        if self.active.as_deref() == Some(from.trim()) {
            self.active = Some(to.to_string());
        }
        Ok(())
    }

    pub fn remove(&mut self, name: &str) -> bool {
        let removed = self.profiles.remove(name.trim()).is_some();
        if removed && self.active.as_deref() == Some(name.trim()) {
            self.active = self.profiles.keys().next().cloned();
        }
        removed
    }

    pub fn set_active(&mut self, name: &str) -> Result<(), String> {
        if !self.profiles.contains_key(name.trim()) {
            return Err(format!("unknown profile {name:?}"));
        }
        self.active = Some(name.trim().to_string());
        Ok(())
    }

    pub fn to_json(&self) -> serde_json::Value {
        let mut profiles = serde_json::Map::new();
        for (name, set) in &self.profiles {
            profiles.insert(name.clone(), set.to_json());
        }
        serde_json::json!({
            "schema": OPTIONS_SCHEMA_VERSION,
            "section": SECTION,
            "active": self.active,
            "profiles": profiles,
        })
    }

    pub fn from_json(raw: &serde_json::Value) -> Result<Self, String> {
        let obj = raw.as_object().ok_or("profiles must be a JSON object")?;
        if obj.get("schema").and_then(|v| v.as_u64()) != Some(OPTIONS_SCHEMA_VERSION as u64) {
            return Err("unsupported profiles schema version".into());
        }
        if obj.get("section").and_then(|v| v.as_str()) != Some(SECTION) {
            return Err("profiles belong to a different section".into());
        }
        let stored = obj
            .get("profiles")
            .and_then(|v| v.as_object())
            .ok_or("profiles must be an object")?;
        if stored.len() > 64 {
            return Err("at most 64 option profiles".into());
        }
        let mut out = OptionProfiles::new();
        for (name, value) in stored {
            out.add(name, OptionSet::from_json(value)?)?;
        }
        if let Some(active) = obj.get("active").and_then(|v| v.as_str()) {
            out.set_active(active)?;
        }
        Ok(out)
    }
}

#[cfg(test)]
mod registry_tests {
    use super::*;

    #[test]
    fn registry_is_internally_consistent() {
        let mut ids: Vec<&str> = REGISTRY.iter().map(|s| s.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), REGISTRY.len(), "option ids must be unique");
        assert!(REGISTRY.len() >= 60, "inventory must stay broad");
        for s in REGISTRY {
            assert!(s.id.starts_with(&format!("{}.", s.group)), "{}", s.id);
            assert!(!s.label.is_empty() && !s.help.is_empty(), "{}", s.id);
            validate_value(s, &s.default.to_value())
                .unwrap_or_else(|e| panic!("default invalid: {e}"));
            if s.implemented {
                assert!(!s.wired_to.is_empty(), "{} implemented but unwired", s.id);
            } else {
                assert!(s.wired_to.is_empty(), "{} registry-only but claims wiring", s.id);
            }
            if s.kind == OptionKind::Choice {
                assert!(s.choices.len() >= 2, "{}", s.id);
            }
        }
        let counts = counts();
        assert_eq!(counts.implemented + counts.registry_only, counts.total);
        // Exact wave-19 counts: drift must update docs with the code.
        assert_eq!(
            (counts.total, counts.implemented, counts.registry_only),
            (75, 54, 21)
        );
        assert!(counts.implemented > counts.registry_only);
    }

    #[test]
    fn defaults_and_presets_validate() {
        assert!(OptionSet::defaults().validate().is_empty());
        assert!(OptionSet::defaults().is_default());
        for preset in PRESETS {
            let set = OptionSet::from_preset(preset.name)
                .unwrap_or_else(|e| panic!("preset {} invalid: {e}", preset.name));
            assert!(set.validate().is_empty(), "preset {}", preset.name);
            for (id, _) in preset.overrides {
                assert!(spec(id).is_some(), "preset {} unknown id {id}", preset.name);
            }
        }
        assert!(OptionSet::from_preset("no-such-preset").is_err());
    }

    #[test]
    fn set_rejects_unknown_wrong_type_and_range_atomically() {
        let mut set = OptionSet::defaults();
        assert!(set.set("nope.nope", OptionValue::Bool(true)).is_err());
        let first_int = REGISTRY.iter().find(|s| s.kind == OptionKind::Int).unwrap();
        assert!(set.set(first_int.id, OptionValue::Bool(true)).is_err());
        let before = set.get_int(first_int.id);
        assert!(set.set(first_int.id, OptionValue::Int(first_int.max.unwrap() + 1)).is_err());
        assert_eq!(set.get_int(first_int.id), before);
        let first_choice = REGISTRY.iter().find(|s| s.kind == OptionKind::Choice).unwrap();
        assert!(set.set(first_choice.id, OptionValue::Text("not-a-choice".into())).is_err());
    }

    #[test]
    fn json_round_trip_stores_only_diff() {
        let mut set = OptionSet::defaults();
        let target = REGISTRY.iter().find(|s| s.kind == OptionKind::Bool).unwrap();
        let flipped = !target.default.to_value().as_bool().unwrap();
        // Cross-field rules may refuse a lone flip; then use a preset diff.
        if set.set(target.id, OptionValue::Bool(flipped)).is_err() {
            set = OptionSet::from_preset(PRESETS[0].name).unwrap();
        }
        let json = set.to_json();
        assert_eq!(json["section"], SECTION);
        let back = OptionSet::from_json(&json).unwrap();
        assert_eq!(back, set);
        assert!(OptionSet::from_json_str(&json.to_string()).is_ok());
        assert!(OptionSet::from_json(&serde_json::json!({"unknown.option": true})).is_err());
        assert!(OptionSet::from_json(
            &serde_json::json!({"schema": 99, "section": SECTION, "values": {}})
        )
        .is_err());
    }

    #[test]
    fn profiles_crud_and_json() {
        let mut profiles = OptionProfiles::new();
        profiles.add_preset("Main", PRESETS[0].name).unwrap();
        profiles.add("Defaults", OptionSet::defaults()).unwrap();
        assert_eq!(profiles.active_name(), Some("Main"));
        profiles.set_active("Defaults").unwrap();
        profiles.duplicate("Main", "Copy").unwrap();
        profiles.rename("Copy", "Backup").unwrap();
        assert!(profiles.get("Backup").is_some());
        assert!(profiles.add("bad/name!", OptionSet::defaults()).is_err());
        let back = OptionProfiles::from_json(&profiles.to_json()).unwrap();
        assert_eq!(back.names().len(), 3);
        assert_eq!(back.active_name(), Some("Defaults"));
        let mut profiles = back;
        assert!(profiles.remove("Defaults"));
        assert_ne!(profiles.active_name(), Some("Defaults"));
    }

    #[test]
    fn search_groups_and_registry_json() {
        assert_eq!(search("").len(), REGISTRY.len());
        assert!(!search(&groups()[0]).is_empty());
        for group in groups() {
            assert!(!by_group(group).is_empty());
        }
        let json = OptionSet::defaults().registry_json();
        assert_eq!(json["counts"]["total"].as_u64().unwrap() as usize, REGISTRY.len());
        assert_eq!(json["options"].as_array().unwrap().len(), REGISTRY.len());
    }
}

static REGISTRY: &[OptionSpec] = &[
    b("sites.enabled_duckai", "sites", "Enable Duck.ai", "Allow Duck.ai in the enabled-site list. Dispatch still needs its reviewed map.", true, true, "OptionSet::enabled_sites / dispatch_allowed"),
    b("sites.enabled_gemma", "sites", "Enable Gemma AI", "Allow Gemma AI in the enabled-site list. Dispatch still needs its reviewed map.", true, true, "OptionSet::enabled_sites / dispatch_allowed"),
    b("sites.enabled_deepseek", "sites", "Enable DeepSeek Chat", "Allow DeepSeek Chat in the enabled-site list. It is login-gated; sign-in stays manual.", true, true, "OptionSet::enabled_sites / dispatch_allowed"),
    b("sites.enabled_g4f", "sites", "Enable G4F Chat", "List G4F Chat as enabled. It has no reviewed map, so dispatch still fails closed.", false, true, "OptionSet::enabled_sites / dispatch_allowed"),
    b("sites.enabled_askai", "sites", "Enable AskAI.free", "List AskAI.free as enabled. Its signup/trial gate needs an owner decision; dispatch fails closed.", false, true, "OptionSet::enabled_sites / dispatch_allowed"),
    b("sites.enabled_t3_chat", "sites", "Enable T3 Chat", "List T3 Chat as enabled. It has no complete reviewed map, so dispatch still fails closed.", false, true, "OptionSet::enabled_sites / dispatch_allowed"),
    b("sites.enabled_infinall", "sites", "Enable Infinall", "List Infinall as enabled. Its email/Terms gate needs an owner decision; dispatch fails closed.", false, true, "OptionSet::enabled_sites / dispatch_allowed"),
    b("sites.enabled_arena", "sites", "Enable Arena", "List Arena as enabled. Dispatch stays gated until signed-in live proof exists.", false, true, "OptionSet::enabled_sites / dispatch_allowed"),
    c("sites.default_site", "sites", "Default site", "Site used when a turn names none. Must be enabled and mapped to resolve.", "duckai", &["duckai", "gemma", "deepseek", "g4f", "askai", "t3-chat", "infinall", "arena"], true, "OptionSet::resolve_default_site"),
    t("sites.fallback_order", "sites", "Fallback order", "Comma-separated site ids tried in order when a gate policy allows moving on. Unknown or duplicate ids are refused.", "duckai,gemma,deepseek", 200, true, "OptionSet::fallback_sites"),
    c("sites.open_tab_policy", "sites", "Open-tab policy", "Reuse the one browser tab for a site, reuse-or-create, or ask for a fresh tab each turn. Never opens a second browser.", "reuse_or_create", &["reuse_existing", "reuse_or_create", "new_tab_each_turn"], true, "OptionSet::tab_reuse_preferred"),
    b("sites.allow_unmapped_dispatch", "sites", "Allow unmapped dispatch (reserved)", "Reserved intent flag only. It can never override the reviewed-map gate; unmapped sites always fail closed.", false, false, ""),
    b("sites.close_tab_after_turn", "sites", "Close tab after turn", "Reserved. Owner tabs are never closed by a plan today, so this has no consumer yet.", false, false, ""),
    t("models.preferred_duckai", "models", "Preferred Duck.ai model", "Exact picker label to prefer on Duck.ai. Empty means the site default. Placeholder labels are refused.", "", 200, true, "OptionSet::preferred_model"),
    t("models.preferred_gemma", "models", "Preferred Gemma model", "Exact picker label to prefer on Gemma AI. Empty means the site default. Placeholder labels are refused.", "", 200, true, "OptionSet::preferred_model"),
    t("models.preferred_arena", "models", "Preferred Arena model", "Exact picker label to prefer on Arena once dispatch is proven. Stored only until then.", "", 200, false, ""),
    c("models.deepseek_mode", "models", "DeepSeek mode", "Reviewed DeepThink/Search toggle combination for the signed-in DeepSeek surface. No backend model name is invented.", "deepseek-chat:search-on+deepthink-off", &["deepseek-chat:search-on+deepthink-off", "deepseek-chat:search-on+deepthink-on", "deepseek-chat:search-off+deepthink-on", "deepseek-chat:search-off+deepthink-off"], true, "OptionSet::deepseek_mode (drivers::deepseek_mode_for_value)"),
    t("models.arena_catalogue_mode", "models", "Arena catalogue mode", "Arena catalogue scope mode. Only Chat is a reviewed scope; any other value is refused by validation.", "Chat", 32, true, "OptionSet::to_browser_options (catalogue_scope)"),
    c("models.arena_catalogue_modality", "models", "Arena catalogue modality", "Arena catalogue scope modality paired with Chat mode.", "Text", &["Text", "Code"], true, "OptionSet::to_browser_options (catalogue_scope)"),
    b("models.discovery_on_start", "models", "Discover models on start", "Reserved. Model discovery runs on demand today; nothing consumes this at startup yet.", false, false, ""),
    i("models.cache_ttl_minutes", "models", "Model cache TTL (minutes)", "Reserved lifetime for a discovered model list. No persistent model cache consumes it yet.", 60, 0, 1440, false, ""),
    i("models.max_entries", "models", "Max model entries", "Cap on picker rows accepted from one site, never above the reviewed hard cap.", 512, 1, 512, true, "OptionSet::model_list_limit (drivers::MAX_MODEL_ENTRIES)"),
    b("models.dedupe_labels", "models", "Deduplicate model labels", "Reserved toggle. Deduplication is always on in the parser today and cannot be switched off.", true, false, ""),
    b("models.reject_placeholder_labels", "models", "Reject placeholder labels", "Refuse placeholder picker text such as a bare Models label as a preferred model.", true, true, "OptionSet::preferred_model (identity::is_placeholder_label)"),
    c("models.router_label_policy", "models", "Router label policy", "How to treat router/orchestrator-chosen model labels: allow, warn, or reject.", "warn", &["allow", "warn", "reject"], true, "OptionSet::router_label_decision (identity::classify_label)"),
    i("models.selection_timeout_secs", "models", "Model selection timeout (seconds)", "Reserved wait for a picker to settle. The composer timeout governs the turn today.", 30, 5, 300, false, ""),
    i("session.debug_port", "session", "Browser debug port", "Loopback CDP port of the one already-open browser.", 9222, 1, 65535, true, "OptionSet::to_chat_options (ChatOptions::debug_port)"),
    c("session.browser_channel", "session", "Browser channel", "Browser to launch when none is running. Auto prefers Chrome with Edge fallback; an explicit channel is never substituted.", "auto", &["auto", "chrome", "msedge", "chromium"], true, "OptionSet::to_browser_options (config::BrowserOptions::channel)"),
    t("session.executable_path", "session", "Browser executable path", "Absolute path to a trusted local browser binary. Empty means use the channel. Overrides the channel when set.", "", 1024, true, "OptionSet::to_browser_options (config::BrowserOptions::executable_path)"),
    i("session.timeout_ms", "session", "Browser timeout (ms)", "General browser operation timeout handed to the browser config.", 30000, 1000, 600000, true, "OptionSet::to_browser_options (timeout_ms)"),
    i("session.turn_timeout_ms", "session", "Turn timeout (ms)", "Whole-turn timeout handed to the browser config.", 180000, 1000, 1800000, true, "OptionSet::to_browser_options (turn_timeout_ms)"),
    i("session.max_conversations", "session", "Max conversations", "Most simultaneous site conversations the browser config allows.", 4, 1, 16, true, "OptionSet::to_browser_options (max_conversations)"),
    i("session.conversation_idle_ms", "session", "Conversation idle limit (ms)", "Idle lifetime for a site conversation in the browser config.", 1800000, 60000, 86400000, true, "OptionSet::to_browser_options (conversation_idle_ms)"),
    i("session.captcha_wait_ms", "session", "Human verification wait (ms)", "How long to wait for the owner to solve a verification check by hand. It is never solved or bypassed automatically.", 120000, 1000, 900000, true, "OptionSet::to_browser_options (captcha_wait_ms)"),
    i("session.composer_timeout_secs", "session", "Composer timeout (seconds)", "Wait for the site composer to become ready before a turn fails.", 45, 5, 300, true, "OptionSet::to_chat_options (ChatOptions::composer_timeout)"),
    i("session.reply_timeout_secs", "session", "Reply timeout (seconds)", "Wait for a proven complete reply before a turn fails.", 120, 10, 900, true, "OptionSet::to_chat_options (ChatOptions::reply_timeout)"),
    i("session.accounts_per_site", "session", "Account slots per site", "Most account slots kept per site, never above the store hard cap.", 5, 1, 5, true, "OptionSet::accounts_per_site (accounts::MAX_ACCOUNTS_PER_SITE)"),
    b("session.cookie_import_enabled", "session", "Allow cookie import", "Gate checked before any cookie import is validated. Off by default; signed-in tabs in the one browser are the normal path.", false, true, "OptionSet::cookie_import_allowed"),
    b("session.persist_profile", "session", "Persist browser profile", "Reserved invariant. The one-browser profile and session are always preserved today.", true, false, ""),
    b("session.single_browser_enforced", "session", "Single browser enforced", "Reserved invariant. Only the one already-open browser is ever used; this cannot enable a second browser.", true, false, ""),
    i("session.idle_tab_close_minutes", "session", "Close idle tabs after (minutes)", "Reserved. Tabs are never closed automatically today; 0 would mean never.", 0, 0, 1440, false, ""),
    c("gates.on_captcha", "gates", "On verification check", "Pause and notify the owner, stop the turn, or wait for a manual solve then stop. Verification is never bypassed.", "pause_and_notify", &["pause_and_notify", "stop_turn", "wait_then_stop"], true, "OptionSet::gate_decision"),
    c("gates.on_login_wall", "gates", "On login wall", "Pause for manual sign-in or stop the turn. Sign-in is never automated.", "pause_and_notify", &["pause_and_notify", "stop_turn"], true, "OptionSet::gate_decision"),
    c("gates.on_quota", "gates", "On quota limit", "Stop, pause and notify, or move to the next fallback site when one is enabled and mapped.", "stop_turn", &["stop_turn", "pause_and_notify", "try_next_site"], true, "OptionSet::gate_decision"),
    c("gates.on_terms_gate", "gates", "On Terms gate", "Stop or pause for an owner decision. Terms are never accepted automatically.", "stop_turn", &["stop_turn", "pause_and_notify"], true, "OptionSet::gate_decision"),
    i("gates.human_wait_secs", "gates", "Human gate wait (seconds)", "How long a paused gate waits for the owner before the turn is given up.", 300, 0, 3600, true, "OptionSet::gate_decision"),
    i("gates.max_gate_retries", "gates", "Max gate retries", "Most times a gated turn may be retried after the owner clears the gate. Uncertain turns are never resent automatically.", 0, 0, 3, true, "OptionSet::gate_retry_allowed"),
    b("gates.never_bypass_verification", "gates", "Never bypass verification", "Reserved invariant. Human verification is never confirmed, solved or bypassed by the tool.", true, false, ""),
    b("gates.notify_on_gate", "gates", "Notify on gate", "Reserved. No notifier consumes gate events yet; the decision is still reported to the caller.", true, false, ""),
    i("gates.quota_cooldown_minutes", "gates", "Quota cooldown (minutes)", "Cooldown applied to a site slot after a quota gate before it is preferred again.", 60, 0, 10080, true, "OptionSet::quota_cooldown"),
    i("gates.blocked_site_cooldown_minutes", "gates", "Blocked site cooldown (minutes)", "Cooldown applied after a blocked or verification gate before the site is preferred again.", 30, 0, 10080, true, "OptionSet::blocked_cooldown"),
    i("extraction.stable_text_ms", "extraction", "Stable text window (ms)", "Reply text must stay unchanged this long after the busy control detaches. A reviewed per-site window is never shortened.", 300, 0, 10000, true, "OptionSet::stable_window"),
    i("extraction.poll_interval_ms", "extraction", "Reply poll interval (ms)", "Reserved. The reply poll cadence is fixed in the turn loop today.", 500, 100, 10000, false, ""),
    i("extraction.max_reply_chars", "extraction", "Max reply characters", "Replies longer than this are truncated on a character boundary by the reply limiter.", 200000, 1000, 2000000, true, "OptionSet::apply_reply_limits"),
    b("extraction.strip_markdown", "extraction", "Strip simple markdown", "Remove bold and code markers from the extracted reply text.", false, true, "OptionSet::apply_reply_limits"),
    b("extraction.trim_reply", "extraction", "Trim reply whitespace", "Trim leading and trailing whitespace from the extracted reply.", true, true, "OptionSet::apply_reply_limits"),
    b("extraction.include_citations", "extraction", "Include citations", "Reserved. Citation blocks are part of the assistant text today and are not separated yet.", true, false, ""),
    c("extraction.completion_strategy", "extraction", "Completion strategy", "Reserved. Completion proof is fixed per reviewed site and cannot be overridden by an option.", "site_default", &["site_default", "stop_detach_stable", "structural"], false, ""),
    i("extraction.min_reply_chars", "extraction", "Minimum reply characters", "Shorter extracted text is not accepted as a completed reply.", 1, 0, 10000, true, "OptionSet::reply_acceptable"),
    b("extraction.reject_error_banner_reply", "extraction", "Reject error-banner replies", "Refuse known site error-banner text posing as an assistant reply.", true, true, "OptionSet::reply_acceptable"),
    t("extraction.evidence_dir", "extraction", "Evidence directory", "Directory for screenshot and JSON turn evidence. Empty disables evidence files.", "", 1024, true, "OptionSet::to_chat_options (ChatOptions::evidence_dir)"),
    b("extraction.save_screenshot_on_failure", "extraction", "Screenshot on failure", "Reserved. Evidence capture is best-effort on success and failure today with no separate toggle.", true, false, ""),
    b("extraction.save_network_evidence", "extraction", "Save network evidence", "Reserved. Sanitized network evidence is recorded with the turn today with no separate toggle.", true, false, ""),
    b("monitor.enabled", "monitor", "Monitor enabled", "Record website failures and imperfections to the one bug monitor file.", true, true, "OptionSet::should_record"),
    c("monitor.min_severity", "monitor", "Minimum monitor severity", "Lowest severity recorded to the bug monitor.", "info", &["debug", "info", "warning", "error"], true, "OptionSet::should_record"),
    i("monitor.max_events", "monitor", "Max monitor events", "Cap on retained monitor events, never above the monitor hard cap.", 2000, 100, 2000, true, "OptionSet::monitor_event_cap (ops::BUG_MONITOR_MAX_EVENTS)"),
    i("monitor.retention_days", "monitor", "Monitor retention (days)", "Monitor events older than this are past the retention cutoff.", 30, 1, 3650, true, "OptionSet::retention_cutoff_ms"),
    b("monitor.include_prompt_text", "monitor", "Include prompt text in monitor", "Off by default for privacy. The decision is exposed so writers can honour it.", false, true, "OptionSet::monitor_text_allowed"),
    b("monitor.include_reply_text", "monitor", "Include reply text in monitor", "Off by default for privacy. The decision is exposed so writers can honour it.", false, true, "OptionSet::monitor_text_allowed"),
    b("monitor.redact_urls", "monitor", "Redact monitor URLs", "Strip query and fragment from URLs written to the monitor.", true, true, "OptionSet::monitor_url (one_browser::sanitize_url)"),
    i("monitor.evidence_retention_days", "monitor", "Evidence retention (days)", "Turn evidence older than this is past the retention cutoff.", 14, 1, 3650, true, "OptionSet::evidence_cutoff_ms"),
    i("monitor.health_check_interval_minutes", "monitor", "Health check interval (minutes)", "Reserved. No periodic site health checker consumes this yet; 0 would mean off.", 0, 0, 1440, false, ""),
    b("monitor.doctor_on_start", "monitor", "Run doctor on start", "Reserved. The doctor report runs on demand today, not at startup.", false, false, ""),
    c("monitor.export_format", "monitor", "Monitor export format", "Reserved export shape. The monitor file itself stays JSONL today.", "jsonl", &["jsonl", "json"], false, ""),
    i("monitor.alert_on_repeated_failure_count", "monitor", "Alert after repeated failures", "Reserved threshold for a repeated-failure alert. No alerter consumes it yet.", 3, 1, 100, false, ""),
];

static PRESETS: &[Preset] = &[
    Preset { name: "balanced", label: "Balanced", description: "Defaults: mapped guest sites, pause on gates, full monitor.",
        overrides: &[] },
    Preset { name: "guest_fast", label: "Guest fast", description: "Guest sites only, shorter waits, quota moves to the next site.",
        overrides: &[("sites.enabled_deepseek", DefaultValue::Bool(false)), ("session.composer_timeout_secs", DefaultValue::Int(30)), ("session.reply_timeout_secs", DefaultValue::Int(90)), ("gates.on_quota", DefaultValue::Text("try_next_site")), ("extraction.stable_text_ms", DefaultValue::Int(300))] },
    Preset { name: "careful_gates", label: "Careful gates", description: "Stop on every gate, long human wait, no cookie import, strict reply checks.",
        overrides: &[("gates.on_captcha", DefaultValue::Text("stop_turn")), ("gates.on_login_wall", DefaultValue::Text("stop_turn")), ("gates.on_terms_gate", DefaultValue::Text("stop_turn")), ("gates.human_wait_secs", DefaultValue::Int(900)), ("session.cookie_import_enabled", DefaultValue::Bool(false)), ("extraction.min_reply_chars", DefaultValue::Int(20))] },
    Preset { name: "deep_research", label: "Deep research", description: "DeepSeek DeepThink plus Search, long reply wait, large replies kept.",
        overrides: &[("models.deepseek_mode", DefaultValue::Text("deepseek-chat:search-on+deepthink-on")), ("sites.default_site", DefaultValue::Text("deepseek")), ("session.reply_timeout_secs", DefaultValue::Int(600)), ("session.turn_timeout_ms", DefaultValue::Int(900000)), ("extraction.max_reply_chars", DefaultValue::Int(500000))] },
    Preset { name: "quiet_monitor", label: "Quiet monitor", description: "Warnings and errors only, short retention, no prompt or reply text.",
        overrides: &[("monitor.min_severity", DefaultValue::Text("warning")), ("monitor.retention_days", DefaultValue::Int(7)), ("monitor.evidence_retention_days", DefaultValue::Int(3)), ("monitor.include_prompt_text", DefaultValue::Bool(false)), ("monitor.include_reply_text", DefaultValue::Bool(false))] },
];

// ---------------------------------------------------------------------------
// Cross-field rules
// ---------------------------------------------------------------------------

fn cross_validate(set: &OptionSet, problems: &mut Vec<String>) {
    let fallback = set.get_text("sites.fallback_order");
    let mut seen: Vec<&str> = Vec::new();
    for id in fallback.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        if crate::drivers::descriptor(id).is_none() {
            problems.push(format!("sites.fallback_order names unknown site {id:?}"));
        } else if seen.contains(&id) {
            problems.push(format!("sites.fallback_order repeats site {id:?}"));
        }
        seen.push(id);
    }
    let exe = set.get_text("session.executable_path");
    if !exe.is_empty() {
        let absolute = exe.starts_with('/')
            || (exe.len() > 2
                && exe.as_bytes()[1] == b':'
                && matches!(exe.as_bytes()[2], b'\\' | b'/')
                && exe.as_bytes()[0].is_ascii_alphabetic());
        if !absolute {
            problems.push("session.executable_path must be an absolute path or empty".into());
        }
    }
    if set.get_int("session.reply_timeout_secs") < set.get_int("session.composer_timeout_secs") {
        problems.push("session.reply_timeout_secs must be at least the composer timeout".into());
    }
    if set.get_text("models.arena_catalogue_mode") != "Chat" {
        problems.push("models.arena_catalogue_mode must be exactly Chat".into());
    }
    if set.get_text("gates.on_quota") == "try_next_site" && seen.len() < 2 {
        problems.push("gates.on_quota try_next_site needs at least two fallback sites".into());
    }
}

// ---------------------------------------------------------------------------
// Wired data APIs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateKind {
    Captcha,
    LoginWall,
    Quota,
    TermsGate,
    Unknown,
}

impl GateKind {
    pub fn from_classification(gate: crate::accounts::GateClassification) -> Option<GateKind> {
        use crate::accounts::GateClassification as G;
        match gate {
            G::Clear => None,
            G::VerificationNeeded => Some(GateKind::Captcha),
            G::GuestQuota | G::LimitQuota => Some(GateKind::Quota),
            G::LoginRequired => Some(GateKind::LoginWall),
            G::TermsGate => Some(GateKind::TermsGate),
            G::Unknown => Some(GateKind::Unknown),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateDecision {
    PauseAndNotify { wait_secs: i64 },
    StopTurn,
    WaitThenStop { wait_secs: i64 },
    TryNextSite { next_site: String },
}

impl OptionSet {
    fn site_enabled_id(&self, site_id: &str) -> bool {
        let key = format!("sites.enabled_{}", site_id.replace('-', "_"));
        self.get_bool(&key)
    }

    /// Enabled sites in registry order. Enabled is not dispatchable:
    /// unmapped sites still fail closed in [`Self::dispatch_allowed`].
    pub fn enabled_sites(&self) -> Vec<&'static crate::drivers::DriverDescriptor> {
        crate::drivers::descriptors()
            .iter()
            .filter(|d| self.site_enabled_id(d.id))
            .collect()
    }

    pub fn dispatch_allowed(&self, site_id: &str) -> Result<&'static crate::drivers::DriverDescriptor, String> {
        if !self.site_enabled_id(site_id) {
            return Err(format!("site {site_id} is disabled in website options"));
        }
        crate::drivers::require_mapped(site_id)
    }

    pub fn resolve_default_site(&self) -> Result<&'static crate::drivers::DriverDescriptor, String> {
        self.dispatch_allowed(&self.get_text("sites.default_site"))
    }

    /// Fallback sites that are enabled and mapped, in option order.
    pub fn fallback_sites(&self) -> Vec<&'static str> {
        self.get_text("sites.fallback_order")
            .split(',')
            .map(str::trim)
            .filter_map(|id| crate::drivers::descriptor(id))
            .filter(|d| self.site_enabled_id(d.id) && d.is_mapped())
            .map(|d| d.id)
            .collect()
    }

    pub fn tab_reuse_preferred(&self) -> bool {
        self.get_text("sites.open_tab_policy") != "new_tab_each_turn"
    }

    /// Preferred exact picker label for a site, honouring the
    /// placeholder-label rule. `None` means the site default.
    pub fn preferred_model(&self, site_id: &str) -> Option<String> {
        let key = match site_id {
            "duckai" => "models.preferred_duckai",
            "gemma" => "models.preferred_gemma",
            _ => return None,
        };
        let label = self.get_text(key);
        let label = label.trim();
        if label.is_empty() {
            return None;
        }
        if self.get_bool("models.reject_placeholder_labels")
            && crate::identity::is_placeholder_label(label)
        {
            return None;
        }
        Some(label.to_string())
    }

    pub fn deepseek_mode(&self) -> &'static crate::drivers::DeepSeekMode {
        crate::drivers::deepseek_mode_for_value(&self.get_text("models.deepseek_mode"))
            .expect("choice list holds only reviewed DeepSeek modes")
    }

    pub fn model_list_limit(&self) -> usize {
        (self.get_int("models.max_entries").max(1) as usize)
            .min(crate::drivers::MAX_MODEL_ENTRIES)
    }

    /// allow / warn / reject decision for one visible model label.
    pub fn router_label_decision(&self, site_id: Option<&str>, label: &str) -> &'static str {
        match crate::identity::classify_label(site_id, label) {
            crate::identity::ModelKind::Named => "allow",
            crate::identity::ModelKind::Router => match self.get_text("models.router_label_policy").as_str() {
                "allow" => "allow",
                "reject" => "reject",
                _ => "warn",
            },
        }
    }

    pub fn to_chat_options(&self) -> crate::ChatOptions {
        let evidence = self.get_text("extraction.evidence_dir");
        crate::ChatOptions {
            debug_port: self.get_int("session.debug_port") as u16,
            evidence_dir: (!evidence.trim().is_empty())
                .then(|| std::path::PathBuf::from(evidence.trim())),
            composer_timeout: std::time::Duration::from_secs(
                self.get_int("session.composer_timeout_secs") as u64,
            ),
            reply_timeout: std::time::Duration::from_secs(
                self.get_int("session.reply_timeout_secs") as u64,
            ),
        }
        .bounded()
    }

    /// Browser config for one site. Arena alone receives the
    /// catalogue scope, exactly as `config` validation requires.
    pub fn to_browser_options(&self, site_id: &str) -> Result<crate::config::BrowserOptions, String> {
        if crate::drivers::descriptor(site_id).is_none() {
            return Err(format!("unknown site {site_id:?}"));
        }
        let channel = self.get_text("session.browser_channel");
        let exe = self.get_text("session.executable_path");
        Ok(crate::config::BrowserOptions {
            selectors: None,
            channel: (channel != "auto").then_some(channel),
            executable_path: (!exe.trim().is_empty()).then(|| exe.trim().to_string()),
            timeout_ms: Some(self.get_int("session.timeout_ms")),
            turn_timeout_ms: Some(self.get_int("session.turn_timeout_ms")),
            max_conversations: Some(self.get_int("session.max_conversations")),
            conversation_idle_ms: Some(self.get_int("session.conversation_idle_ms")),
            captcha_wait_ms: Some(self.get_int("session.captcha_wait_ms")),
            tool_opt_ins: Vec::new(),
            catalogue_scope: (site_id == "arena").then(|| {
                (
                    self.get_text("models.arena_catalogue_mode"),
                    self.get_text("models.arena_catalogue_modality"),
                )
            }),
        })
    }

    pub fn accounts_per_site(&self) -> usize {
        (self.get_int("session.accounts_per_site").max(1) as usize)
            .min(crate::accounts::MAX_ACCOUNTS_PER_SITE)
    }

    pub fn cookie_import_allowed(&self) -> bool {
        self.get_bool("session.cookie_import_enabled")
    }

    pub fn gate_decision(&self, gate: GateKind, current_site: &str) -> GateDecision {
        let wait = self.get_int("gates.human_wait_secs");
        let policy = match gate {
            GateKind::Captcha => self.get_text("gates.on_captcha"),
            GateKind::LoginWall => self.get_text("gates.on_login_wall"),
            GateKind::Quota => self.get_text("gates.on_quota"),
            GateKind::TermsGate => self.get_text("gates.on_terms_gate"),
            GateKind::Unknown => "stop_turn".to_string(),
        };
        match policy.as_str() {
            "pause_and_notify" => GateDecision::PauseAndNotify { wait_secs: wait },
            "wait_then_stop" => GateDecision::WaitThenStop { wait_secs: wait },
            "try_next_site" => self
                .fallback_sites()
                .into_iter()
                .find(|id| *id != current_site)
                .map(|next| GateDecision::TryNextSite { next_site: next.to_string() })
                .unwrap_or(GateDecision::StopTurn),
            _ => GateDecision::StopTurn,
        }
    }

    pub fn gate_retry_allowed(&self, retries_done: i64) -> bool {
        retries_done < self.get_int("gates.max_gate_retries")
    }

    pub fn quota_cooldown(&self) -> std::time::Duration {
        std::time::Duration::from_secs((self.get_int("gates.quota_cooldown_minutes") * 60) as u64)
    }

    pub fn blocked_cooldown(&self) -> std::time::Duration {
        std::time::Duration::from_secs(
            (self.get_int("gates.blocked_site_cooldown_minutes") * 60) as u64,
        )
    }

    /// Text-stability window: the option may lengthen a reviewed
    /// per-site window, never shorten it.
    pub fn stable_window(&self, site_id: &str) -> std::time::Duration {
        let reviewed = crate::drivers::descriptor(site_id)
            .and_then(|d| d.stable_ms)
            .unwrap_or(0) as i64;
        std::time::Duration::from_millis(self.get_int("extraction.stable_text_ms").max(reviewed) as u64)
    }

    pub fn apply_reply_limits(&self, reply: &str) -> String {
        let mut text = reply.to_string();
        if self.get_bool("extraction.strip_markdown") {
            text = text.replace("**", "").replace('`', "");
        }
        if self.get_bool("extraction.trim_reply") {
            text = text.trim().to_string();
        }
        let max = self.get_int("extraction.max_reply_chars").max(0) as usize;
        if text.chars().count() > max {
            text = text.chars().take(max).collect();
        }
        text
    }

    pub fn reply_acceptable(&self, reply: &str) -> bool {
        let text = reply.trim();
        if (text.chars().count() as i64) < self.get_int("extraction.min_reply_chars") {
            return false;
        }
        if self.get_bool("extraction.reject_error_banner_reply") {
            let lower = text.to_ascii_lowercase();
            const BANNERS: &[&str] = &[
                "something went wrong",
                "an error occurred",
                "please try again later",
                "verify you are human",
                "security verification",
            ];
            if BANNERS.iter().any(|banner| lower == *banner) {
                return false;
            }
        }
        true
    }

    pub fn should_record(&self, severity: &str) -> bool {
        if !self.get_bool("monitor.enabled") {
            return false;
        }
        fn rank(severity: &str) -> Option<i64> {
            match severity {
                "debug" => Some(0),
                "info" => Some(1),
                "warning" | "warn" => Some(2),
                "error" => Some(3),
                _ => None,
            }
        }
        match (rank(&self.get_text("monitor.min_severity")), rank(severity)) {
            (Some(min), Some(actual)) => actual >= min,
            _ => true,
        }
    }

    pub fn monitor_event_cap(&self) -> usize {
        (self.get_int("monitor.max_events").max(1) as usize)
            .min(crate::ops::BUG_MONITOR_MAX_EVENTS)
    }

    pub fn retention_cutoff_ms(&self, now_ms: i64) -> i64 {
        now_ms - self.get_int("monitor.retention_days") * 86_400_000
    }

    pub fn evidence_cutoff_ms(&self, now_ms: i64) -> i64 {
        now_ms - self.get_int("monitor.evidence_retention_days") * 86_400_000
    }

    /// Whether prompt (`"prompt"`) or reply (`"reply"`) text may be
    /// written to the monitor under the privacy options.
    pub fn monitor_text_allowed(&self, kind: &str) -> bool {
        match kind {
            "prompt" => self.get_bool("monitor.include_prompt_text"),
            "reply" => self.get_bool("monitor.include_reply_text"),
            _ => false,
        }
    }

    pub fn monitor_url(&self, url: &str) -> String {
        if self.get_bool("monitor.redact_urls") {
            crate::one_browser::sanitize_url(url)
        } else {
            url.to_string()
        }
    }
}

#[cfg(test)]
mod wired_tests {
    use super::*;

    #[test]
    fn enabled_dispatch_and_fallback_stay_fail_closed() {
        let set = OptionSet::defaults();
        let enabled: Vec<&str> = set.enabled_sites().iter().map(|d| d.id).collect();
        assert_eq!(enabled, vec!["duckai", "gemma", "deepseek"]);
        assert_eq!(set.resolve_default_site().unwrap().id, "duckai");
        assert!(set.dispatch_allowed("arena").is_err());
        let mut set = set;
        set.set("sites.enabled_arena", OptionValue::Bool(true)).unwrap();
        assert!(set.dispatch_allowed("arena").is_err(), "enabled is not mapped");
        assert_eq!(set.fallback_sites(), vec!["duckai", "gemma", "deepseek"]);
        assert!(set.set("sites.fallback_order", OptionValue::Text("duckai,nope".into())).is_err());
        assert!(set.set("sites.fallback_order", OptionValue::Text("duckai,duckai".into())).is_err());
    }

    #[test]
    fn wired_conversions_match_existing_types() {
        let set = OptionSet::from_preset("deep_research").unwrap();
        let chat = set.to_chat_options();
        assert_eq!(chat.debug_port, 9222);
        assert_eq!(chat.reply_timeout, std::time::Duration::from_secs(600));
        assert!(set.deepseek_mode().deep_think && set.deepseek_mode().search);
        let arena = set.to_browser_options("arena").unwrap();
        assert_eq!(arena.catalogue_scope, Some(("Chat".into(), "Text".into())));
        let duck = set.to_browser_options("duckai").unwrap();
        assert_eq!(duck.catalogue_scope, None);
        assert_eq!(duck.channel, None);
        assert!(set.to_browser_options("nope").is_err());
        // The produced browser options pass the existing validator shape.
        let raw = serde_json::json!({
            "timeoutMs": duck.timeout_ms, "turnTimeoutMs": duck.turn_timeout_ms,
            "maxConversations": duck.max_conversations,
            "conversationIdleMs": duck.conversation_idle_ms,
            "captchaWaitMs": duck.captcha_wait_ms,
        });
        assert!(crate::config::validate_browser_options("duckai", &raw).is_ok());
    }

    #[test]
    fn gate_reply_and_monitor_decisions() {
        let mut set = OptionSet::defaults();
        assert_eq!(
            set.gate_decision(GateKind::Captcha, "duckai"),
            GateDecision::PauseAndNotify { wait_secs: 300 }
        );
        set.set("gates.on_quota", OptionValue::Text("try_next_site".into())).unwrap();
        assert_eq!(
            set.gate_decision(GateKind::Quota, "duckai"),
            GateDecision::TryNextSite { next_site: "gemma".into() }
        );
        assert!(!set.gate_retry_allowed(0));
        assert_eq!(set.apply_reply_limits("  **hi**  "), "**hi**");
        set.set("extraction.strip_markdown", OptionValue::Bool(true)).unwrap();
        assert_eq!(set.apply_reply_limits("  **hi**  "), "hi");
        assert!(!set.reply_acceptable("Something went wrong"));
        assert!(set.reply_acceptable("A real answer"));
        assert!(set.should_record("error"));
        assert!(!set.should_record("debug"));
        assert!(!set.monitor_text_allowed("prompt"));
        assert_eq!(set.monitor_url("https://duck.ai/?q=secret"), "https://duck.ai/");
        assert_eq!(set.stable_window("duckai"), std::time::Duration::from_millis(300));
        set.set("extraction.stable_text_ms", OptionValue::Int(0)).unwrap();
        assert_eq!(
            set.stable_window("duckai"),
            std::time::Duration::from_millis(300),
            "reviewed window is never shortened"
        );
    }

    #[test]
    fn cross_field_rules_refuse_bad_combinations() {
        let mut set = OptionSet::defaults();
        assert!(set
            .set("session.reply_timeout_secs", OptionValue::Int(10))
            .is_err());
        assert!(set
            .set("session.executable_path", OptionValue::Text("relative/chrome".into()))
            .is_err());
        assert!(set
            .set("session.executable_path", OptionValue::Text("/usr/bin/chromium".into()))
            .is_ok());
    }
}
