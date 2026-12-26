//! News section options (wave 19): typed registry, validation,
//! defaults, presets and profiles for sources, clustering,
//! editorial, alerts and reader.
//!
//! Honesty rule: `implemented` options are wired in this module to
//! an existing type or decision (`WorkerConfig`, `FetchOptions`,
//! `RetryPolicy`, `ExtractOptions`, `ArticleQuery`, `ReaderSettings`,
//! the SimHash same-story gate, breaking and push decisions).
//! Registry-only options are validated and stored but have no
//! consumer yet. No option stores a proxy credential or an FCM key,
//! and no option weakens the SSRF guard: `allow_private` is
//! deliberately not an option.

pub const SECTION: &str = "news";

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
            (84, 65, 19)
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
    i("sources.activation_wave", "sources", "Activation wave", "Highest feed activation wave the worker schedules. Feeds above it are never fetched.", 1, 1, 4, true, "OptionSet::to_worker_config (worker::WorkerConfig::wave)"),
    i("sources.max_feeds_per_tick", "sources", "Max feeds per tick", "Tick budget: most feeds fetched in one worker tick.", 64, 1, 10000, true, "OptionSet::to_worker_config"),
    i("sources.max_per_domain", "sources", "Max feeds per domain per tick", "Per-publisher cap inside one tick, so one domain cannot burst.", 4, 1, 256, true, "OptionSet::to_worker_config"),
    i("sources.lease_ttl_minutes", "sources", "Feed lease TTL (minutes)", "A feed lease older than this is reclaimable by another tick.", 10, 1, 1440, true, "OptionSet::to_worker_config (lease_ttl_ms)"),
    i("sources.max_sleep_secs", "sources", "Worker max sleep (seconds)", "Longest the worker run loop sleeps between ticks.", 60, 1, 3600, true, "OptionSet::to_worker_config (max_sleep_ms)"),
    i("sources.fetch_timeout_secs", "sources", "Fetch timeout (seconds)", "Per-request timeout for feed and article fetches.", 20, 1, 300, true, "OptionSet::to_fetch_options (fetch::FetchOptions::timeout)"),
    i("sources.max_feed_bytes_kib", "sources", "Max feed size (KiB)", "Largest feed body accepted before the fetch is refused as oversize.", 2048, 16, 65536, true, "OptionSet::to_fetch_options (max_bytes)"),
    i("sources.max_redirects", "sources", "Max redirects", "Most redirects followed for one feed URL. Every hop is SSRF-checked.", 5, 0, 20, true, "OptionSet::to_fetch_options (max_redirects)"),
    b("sources.allow_downgrade", "sources", "Allow https to http downgrade", "Permit a redirect that strips transport integrity. Off unless a publisher truly needs it.", false, true, "OptionSet::to_fetch_options (allow_downgrade)"),
    b("sources.env_proxy", "sources", "Use environment proxy", "Consult the standard proxy environment when no explicit proxy is configured, for filtered networks.", true, true, "OptionSet::to_fetch_options (env_proxy)"),
    c("sources.proxy_mode", "sources", "Proxy mode", "Reserved routing intent. An explicit proxy value is credential-bearing and is never stored in options; environment mode is wired separately.", "environment", &["environment", "direct", "explicit"], false, ""),
    t("sources.user_agent", "sources", "Fetch user agent", "User-Agent sent with feed and article fetches. Control characters are refused.", "unified-news/0.1", 200, true, "OptionSet::to_fetch_options (user_agent)"),
    b("sources.conditional_get", "sources", "Conditional GET", "Send stored ETag and Last-Modified validators so unchanged feeds answer not-modified.", true, true, "OptionSet::conditional_headers"),
    i("sources.retry_max_attempts", "sources", "Retry max attempts", "Attempts for transient fetch failures only. SSRF blocks and most 4xx are never retried.", 3, 1, 10, true, "OptionSet::to_retry_policy (fetch::RetryPolicy)"),
    i("sources.retry_base_delay_ms", "sources", "Retry base delay (ms)", "First retry delay before exponential growth.", 500, 0, 60000, true, "OptionSet::to_retry_policy"),
    i("sources.retry_max_delay_secs", "sources", "Retry max delay (seconds)", "Cap on any single retry delay, Retry-After included by the fetch layer.", 30, 1, 3600, true, "OptionSet::to_retry_policy"),
    b("sources.retry_jitter", "sources", "Retry jitter", "Deterministic per-feed jitter so workers do not retry in lockstep.", true, true, "OptionSet::to_retry_policy (jitter_seed)"),
    i("sources.min_priority", "sources", "Minimum source priority", "Drop pack feeds below this editorial priority when filtering a pack.", 0, 0, 5, true, "OptionSet::filter_pack (admin::priority_value)"),
    t("sources.languages", "sources", "Source languages", "Comma-separated feed languages kept when filtering a pack. Feeds with no language always pass.", "fa,ps,en", 100, true, "OptionSet::filter_pack"),
    t("sources.scopes", "sources", "Source scopes", "Comma-separated pack scopes kept when filtering. Empty keeps every scope.", "", 200, true, "OptionSet::filter_pack"),
    b("sources.dedup_pack_on_import", "sources", "Deduplicate pack on import", "Drop later feeds whose canonical URL was already seen in the pack.", true, true, "OptionSet::import_pack (opml::FeedPack::dedup)"),
    i("sources.opml_max_feeds", "sources", "OPML max feeds", "Cap on feeds accepted from one OPML pack, never above the parser hard cap.", 10000, 1, 10000, true, "OptionSet::opml_feed_limit (opml::MAX_OPML_FEEDS)"),
    b("cluster.enabled", "cluster", "Story clustering enabled", "Group near-duplicate reports of one story. Off means every article stands alone.", true, true, "OptionSet::same_story"),
    i("cluster.candidate_hamming", "cluster", "Candidate Hamming distance", "SimHash distance at or below which two articles are clustering candidates.", 24, 0, 64, true, "OptionSet::same_story (simhash::same_story_gate)"),
    i("cluster.confirm_jaccard_percent", "cluster", "Confirm Jaccard (percent)", "Shingle Jaccard similarity needed to confirm one story.", 30, 0, 100, true, "OptionSet::same_story (simhash::same_story_gate)"),
    i("cluster.confirm_containment_percent", "cluster", "Confirm containment (percent)", "Shingle containment needed to confirm one story.", 55, 0, 100, true, "OptionSet::same_story (simhash::same_story_gate)"),
    i("cluster.min_distinct_tokens", "cluster", "Minimum distinct tokens", "Reserved. The SimHash floor is fixed in the clustering code today.", 8, 1, 200, false, ""),
    i("cluster.window_hours", "cluster", "Cluster window (hours)", "Reserved look-back for cluster candidates. The store window is fixed today.", 72, 1, 8760, false, ""),
    i("cluster.max_cluster_size", "cluster", "Max cluster size", "Reserved cap on articles per story cluster. No consumer enforces it yet.", 50, 2, 1000, false, ""),
    b("cluster.cross_language", "cluster", "Cross-language clustering", "Reserved toggle. Cross-language matching runs in the store today with no separate switch.", true, false, ""),
    b("cluster.require_same_province", "cluster", "Require same province", "Reserved. Province is a ranking signal today, not a clustering gate.", false, false, ""),
    b("cluster.source_diversity", "cluster", "Source diversity ranking", "Interleave sources in ranked lists so one publisher cannot fill the page.", true, true, "OptionSet::apply_diversity (api::apply_source_diversity)"),
    i("cluster.trending_window_hours", "cluster", "Trending window (hours)", "Look-back window for the trending list.", 24, 1, 720, true, "OptionSet::trending_params"),
    i("cluster.trending_limit", "cluster", "Trending limit", "Most stories in the trending list.", 20, 1, 100, true, "OptionSet::trending_params"),
    c("editorial.default_sort", "editorial", "Default article sort", "Sort for article lists when the caller names none. Relevance has no cursor pagination.", "newest", &["newest", "oldest", "relevance"], true, "OptionSet::to_article_query (store::QuerySort)"),
    i("editorial.page_limit", "editorial", "Article page limit", "Articles per page, clamped to the API page cap.", 30, 1, 100, true, "OptionSet::to_article_query (ArticleQuery::clamped_limit)"),
    b("editorial.include_hidden", "editorial", "Include hidden articles", "Editorial view: include hidden articles in the default query.", false, true, "OptionSet::to_article_query"),
    b("editorial.include_unpublished", "editorial", "Include unpublished articles", "Editorial view: include pending, rejected and archived articles.", false, true, "OptionSet::to_article_query"),
    b("editorial.breaking_only_default", "editorial", "Breaking only by default", "Default article query returns breaking stories only.", false, true, "OptionSet::to_article_query"),
    b("editorial.has_image_only", "editorial", "Image articles only", "Default article query returns articles with an image only.", false, true, "OptionSet::to_article_query"),
    b("editorial.featured_only", "editorial", "Featured only", "Default article query returns featured articles only.", false, true, "OptionSet::to_article_query"),
    c("editorial.language_filter", "editorial", "Editorial language filter", "Content language for the default article query. All means no filter.", "all", &["all", "fa", "ps", "en"], true, "OptionSet::to_article_query"),
    t("editorial.category_filter", "editorial", "Editorial category filter", "Category id for the default query. Empty means all; unknown ids are refused.", "", 64, true, "OptionSet::to_article_query (classify::category_ref)"),
    t("editorial.province_filter", "editorial", "Editorial province filter", "Province id for the default query. Empty means all; unknown ids are refused.", "", 64, true, "OptionSet::to_article_query (classify::province_ref)"),
    b("editorial.extract_full_text", "editorial", "Extract full text", "Fetch and extract article bodies for items that only carry a summary.", false, true, "OptionSet::should_extract"),
    i("editorial.extract_min_words", "editorial", "Extraction minimum words", "Minimum words for an extraction stage to accept its result.", 30, 1, 5000, true, "OptionSet::to_extract_options (extract::ExtractOptions)"),
    t("editorial.extract_selectors", "editorial", "Extraction selectors", "Semicolon-separated per-source selector rules tried after JSON-LD. Invalid selectors are refused.", "", 1000, true, "OptionSet::to_extract_options (extract::parse_selector)"),
    i("editorial.extract_max_html_mib", "editorial", "Extraction max HTML (MiB)", "Reserved. The extraction byte cap is fixed in the extractor today.", 4, 1, 64, false, ""),
    b("editorial.auto_classify", "editorial", "Auto-classify articles", "Reserved toggle. Deterministic classification always runs during ingest today.", true, false, ""),
    b("editorial.review_required_for_manual", "editorial", "Review manual articles", "Reserved. Manual articles start pending in the store today with no separate switch.", true, false, ""),
    i("editorial.max_title_chars", "editorial", "Max title characters", "Reserved. The feed parser title cap is fixed today.", 1000, 50, 10000, false, ""),
    i("editorial.max_summary_chars", "editorial", "Max summary characters", "Reserved. The feed parser summary cap is fixed today.", 10000, 100, 100000, false, ""),
    i("editorial.breaking_max_per_run", "editorial", "Breaking cap per run", "Most stories one ingest run may flag breaking.", 2, 1, 50, true, "OptionSet::breaking_decision (pipeline::decide_breaking)"),
    i("editorial.breaking_min_sources", "editorial", "Breaking minimum sources", "Independent sources required before breaking, unless an official realtime source reports it.", 2, 1, 20, true, "OptionSet::breaking_decision"),
    b("alerts.push_enabled", "alerts", "Push alerts enabled", "Master switch for breaking-news push decisions.", false, true, "OptionSet::push_decision"),
    i("alerts.push_max_per_hour", "alerts", "Push cap per hour", "Most pushes in any rolling hour.", 6, 1, 1000, true, "OptionSet::to_worker_config + push_decision"),
    i("alerts.push_max_per_day", "alerts", "Push cap per day", "Most pushes in any rolling day. Never below the hourly cap.", 40, 1, 10000, true, "OptionSet::to_worker_config + push_decision"),
    b("alerts.breaking_only", "alerts", "Breaking pushes only", "Only breaking stories may push; routine stories never do.", true, true, "OptionSet::push_decision"),
    b("alerts.quiet_hours_enabled", "alerts", "Quiet hours enabled", "Suppress pushes inside the quiet window.", false, true, "OptionSet::push_decision"),
    i("alerts.quiet_start_hour", "alerts", "Quiet hours start", "Local hour quiet time begins, 0 to 23.", 23, 0, 23, true, "OptionSet::push_decision"),
    i("alerts.quiet_end_hour", "alerts", "Quiet hours end", "Local hour quiet time ends, 0 to 23. Must differ from the start.", 7, 0, 23, true, "OptionSet::push_decision"),
    i("alerts.min_breaking_score_percent", "alerts", "Minimum breaking score (percent)", "Breaking score a story needs before it may push.", 60, 0, 100, true, "OptionSet::push_decision"),
    t("alerts.topics", "alerts", "Alert topics", "Comma-separated category ids that may push. Empty means every topic.", "", 500, true, "OptionSet::push_decision"),
    t("alerts.provinces", "alerts", "Alert provinces", "Comma-separated province ids that may push. Empty means every province.", "", 500, true, "OptionSet::push_decision"),
    b("alerts.fcm_enabled", "alerts", "FCM delivery enabled", "Reserved. FCM credentials and delivery are configured separately; no option stores them.", false, false, ""),
    b("alerts.digest_enabled", "alerts", "Daily digest enabled", "Reserved. No digest sender consumes this yet.", false, false, ""),
    i("alerts.digest_hour", "alerts", "Daily digest hour", "Reserved local hour for a future daily digest.", 8, 0, 23, false, ""),
    i("alerts.cooldown_minutes", "alerts", "Push cooldown (minutes)", "Minimum gap between two pushes.", 30, 0, 1440, true, "OptionSet::push_decision"),
    c("reader.language", "reader", "Reader content language", "Content language filter for the reader. The interface stays English.", "fa", &["fa", "ps", "en"], true, "OptionSet::to_reader_settings (console::ReaderSettings)"),
    c("reader.theme", "reader", "Reader theme", "Reader colour theme.", "system", &["system", "light", "dark"], true, "OptionSet::to_reader_settings"),
    i("reader.text_scale_percent", "reader", "Reader text scale (percent)", "Reader font scale, 80 to 160 percent.", 100, 80, 160, true, "OptionSet::to_reader_settings (text_scale)"),
    b("reader.data_saver", "reader", "Reader data saver", "Prefer text over images and keep the offline cache small.", false, true, "OptionSet::to_reader_settings + image_policy"),
    i("reader.cache_budget_mib", "reader", "Reader cache budget (MiB)", "Offline cache budget for the reader, at most 1 GiB.", 50, 0, 1024, true, "OptionSet::to_reader_settings (cache_budget_bytes)"),
    t("reader.server_url", "reader", "Reader server URL", "Optional server base URL. HTTPS anywhere, HTTP only on loopback. Empty means local only.", "", 500, true, "OptionSet::to_reader_settings (console::validate_server_url)"),
    t("reader.topics", "reader", "Reader topics", "Comma-separated followed topic ids for onboarding and ranking.", "", 500, true, "OptionSet::to_reader_settings (topics)"),
    t("reader.followed_province", "reader", "Followed province", "Province id the reader follows. Empty means none; unknown ids are refused.", "", 64, true, "OptionSet::to_reader_settings (classify::province_ref)"),
    b("reader.offline_saved_only", "reader", "Offline saved articles only", "Cache only saved articles for offline reading instead of everything synced.", true, true, "OptionSet::offline_cache_ids"),
    i("reader.auto_sync_minutes", "reader", "Reader auto-sync (minutes)", "Reserved sync cadence. The reader syncs on open today; 0 would mean manual.", 0, 0, 1440, false, ""),
    c("reader.show_images", "reader", "Reader images", "Load article images always, on unmetered connections only, or never.", "always", &["always", "unmetered_only", "never"], true, "OptionSet::image_policy"),
    c("reader.font_family", "reader", "Reader font", "Reserved reader font family. The reader stylesheet is fixed today.", "system", &["system", "serif", "sans"], false, ""),
    i("reader.line_height_percent", "reader", "Reader line height (percent)", "Reserved reader line height. The reader stylesheet is fixed today.", 150, 100, 250, false, ""),
    b("reader.reduce_motion", "reader", "Reduce reader motion", "Reserved. Reader animations are not option-controlled yet.", false, false, ""),
    b("reader.notifications_enabled", "reader", "Reader notifications", "Reserved. Notification permission and push delivery are separate from reader options.", false, false, ""),
    b("reader.onboarding_completed", "reader", "Onboarding completed", "Whether the reader has finished onboarding topic and province selection.", false, true, "OptionSet::to_reader_state (console::ReaderState)"),
];

static PRESETS: &[Preset] = &[
    Preset { name: "balanced", label: "Balanced", description: "Defaults: wave 1 sources, strict clustering, calm reader.",
        overrides: &[] },
    Preset { name: "breaking_fast", label: "Breaking fast", description: "All activation waves, frequent ticks, push on corroborated breaking news.",
        overrides: &[("sources.activation_wave", DefaultValue::Int(4)), ("sources.max_feeds_per_tick", DefaultValue::Int(128)), ("sources.max_sleep_secs", DefaultValue::Int(15)), ("alerts.push_enabled", DefaultValue::Bool(true)), ("alerts.cooldown_minutes", DefaultValue::Int(10)), ("editorial.breaking_max_per_run", DefaultValue::Int(4))] },
    Preset { name: "low_bandwidth", label: "Low bandwidth", description: "Small fetches, data saver, no images, tight cache.",
        overrides: &[("sources.max_feed_bytes_kib", DefaultValue::Int(512)), ("sources.fetch_timeout_secs", DefaultValue::Int(10)), ("reader.data_saver", DefaultValue::Bool(true)), ("reader.show_images", DefaultValue::Text("never")), ("reader.cache_budget_mib", DefaultValue::Int(10)), ("editorial.has_image_only", DefaultValue::Bool(false))] },
    Preset { name: "editorial_strict", label: "Editorial strict", description: "Full-text extraction, higher breaking bar, unpublished kept out.",
        overrides: &[("editorial.extract_full_text", DefaultValue::Bool(true)), ("editorial.extract_min_words", DefaultValue::Int(80)), ("editorial.breaking_min_sources", DefaultValue::Int(3)), ("editorial.include_unpublished", DefaultValue::Bool(false)), ("cluster.confirm_jaccard_percent", DefaultValue::Int(40))] },
    Preset { name: "reader_calm", label: "Reader calm", description: "No pushes, quiet hours, larger text, saved-only offline.",
        overrides: &[("alerts.push_enabled", DefaultValue::Bool(false)), ("alerts.quiet_hours_enabled", DefaultValue::Bool(true)), ("reader.text_scale_percent", DefaultValue::Int(120)), ("reader.offline_saved_only", DefaultValue::Bool(true)), ("reader.theme", DefaultValue::Text("dark"))] },
];

// ---------------------------------------------------------------------------
// Cross-field rules
// ---------------------------------------------------------------------------

fn split_list(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(|part| part.trim().to_string())
        .filter(|part| !part.is_empty())
        .collect()
}

fn cross_validate(set: &OptionSet, problems: &mut Vec<String>) {
    if set.get_int("alerts.push_max_per_hour") > set.get_int("alerts.push_max_per_day") {
        problems.push("alerts.push_max_per_hour must not exceed the daily cap".into());
    }
    if set.get_bool("alerts.quiet_hours_enabled")
        && set.get_int("alerts.quiet_start_hour") == set.get_int("alerts.quiet_end_hour")
    {
        problems.push("alerts quiet hours start and end must differ".into());
    }
    if set.get_int("sources.retry_base_delay_ms") > set.get_int("sources.retry_max_delay_secs") * 1000 {
        problems.push("sources.retry_base_delay_ms must not exceed the max retry delay".into());
    }
    let category = set.get_text("editorial.category_filter");
    if !category.trim().is_empty() && crate::classify::category_ref(category.trim()).is_none() {
        problems.push("editorial.category_filter is not a known category id".into());
    }
    for (id, value) in [
        ("editorial.province_filter", set.get_text("editorial.province_filter")),
        ("reader.followed_province", set.get_text("reader.followed_province")),
    ] {
        if !value.trim().is_empty() && crate::classify::province_ref(value.trim()).is_none() {
            problems.push(format!("{id} is not a known province id"));
        }
    }
    for selector in set.get_text("editorial.extract_selectors").split(';') {
        let selector = selector.trim();
        if !selector.is_empty() && crate::extract::parse_selector(selector).is_none() {
            problems.push("editorial.extract_selectors holds an invalid selector".into());
            break;
        }
    }
    let server = set.get_text("reader.server_url");
    if !server.trim().is_empty() && crate::console::validate_server_url(server.trim()).is_err() {
        problems.push("reader.server_url must be https (http only for loopback)".into());
    }
    for topic in split_list(&set.get_text("reader.topics")) {
        if crate::classify::category_ref(&crate::api::normalize_category_id(&topic)).is_none() {
            problems.push(format!("reader.topics holds unknown topic {topic:?}"));
            break;
        }
    }
    for language in split_list(&set.get_text("sources.languages")) {
        if !matches!(language.as_str(), "fa" | "ps" | "en") {
            problems.push("sources.languages entries must be fa, ps or en".into());
            break;
        }
    }
}

// ---------------------------------------------------------------------------
// Wired data APIs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PushDecision {
    Send,
    Suppress(&'static str),
}

impl OptionSet {
    pub fn to_worker_config(&self) -> crate::worker::WorkerConfig {
        crate::worker::WorkerConfig {
            wave: self.get_int("sources.activation_wave") as u8,
            max_feeds_per_tick: self.get_int("sources.max_feeds_per_tick") as usize,
            max_per_domain: self.get_int("sources.max_per_domain") as usize,
            lease_ttl_ms: (self.get_int("sources.lease_ttl_minutes") * 60_000) as u128,
            max_sleep_ms: (self.get_int("sources.max_sleep_secs") * 1000) as u128,
            push_max_per_hour: self.get_int("alerts.push_max_per_hour") as usize,
            push_max_per_day: self.get_int("alerts.push_max_per_day") as usize,
        }
    }

    pub fn to_fetch_options(&self) -> crate::fetch::FetchOptions {
        crate::fetch::FetchOptions {
            timeout: std::time::Duration::from_secs(self.get_int("sources.fetch_timeout_secs") as u64),
            max_bytes: (self.get_int("sources.max_feed_bytes_kib") * 1024) as usize,
            max_redirects: self.get_int("sources.max_redirects") as usize,
            // Never an option: the SSRF guard stays on for publisher URLs.
            allow_private: false,
            user_agent: self.get_text("sources.user_agent"),
            allow_html: false,
            etag: None,
            last_modified: None,
            allow_downgrade: self.get_bool("sources.allow_downgrade"),
            proxy: None,
            env_proxy: self.get_bool("sources.env_proxy"),
        }
    }

    /// Validators to send with a conditional GET, if enabled.
    pub fn conditional_headers(
        &self,
        etag: Option<&str>,
        last_modified: Option<&str>,
    ) -> (Option<String>, Option<String>) {
        if !self.get_bool("sources.conditional_get") {
            return (None, None);
        }
        (
            etag.map(str::to_string),
            last_modified.map(str::to_string),
        )
    }

    pub fn to_retry_policy(&self, jitter_seed: u64) -> crate::fetch::RetryPolicy {
        crate::fetch::RetryPolicy {
            max_attempts: self.get_int("sources.retry_max_attempts") as usize,
            base_delay: std::time::Duration::from_millis(
                self.get_int("sources.retry_base_delay_ms") as u64,
            ),
            max_delay: std::time::Duration::from_secs(
                self.get_int("sources.retry_max_delay_secs") as u64,
            ),
            jitter_seed: if self.get_bool("sources.retry_jitter") { jitter_seed } else { 0 },
        }
    }

    /// Filter a pack by priority, language and scope options.
    /// Order is preserved; the input pack is not mutated.
    pub fn filter_pack(&self, pack: &crate::opml::FeedPack) -> crate::opml::FeedPack {
        let min_priority = self.get_int("sources.min_priority") as u8;
        let languages = split_list(&self.get_text("sources.languages"));
        let scopes = split_list(&self.get_text("sources.scopes"));
        let feeds = pack
            .feeds
            .iter()
            .filter(|feed| {
                crate::admin::priority_value(feed.priority.as_deref(), feed.source_type.as_deref())
                    >= min_priority
            })
            .filter(|feed| match &feed.language {
                None => true,
                Some(language) => languages.is_empty() || languages.iter().any(|l| l == language),
            })
            .filter(|feed| match &feed.scope {
                None => scopes.is_empty(),
                Some(scope) => scopes.is_empty() || scopes.iter().any(|s| s == scope),
            })
            .cloned()
            .collect();
        crate::opml::FeedPack { title: pack.title.clone(), feeds }
    }

    /// Import a pack: filter, optionally deduplicate, cap the size.
    /// Returns the pack and how many duplicate feeds were dropped.
    pub fn import_pack(&self, pack: &crate::opml::FeedPack) -> (crate::opml::FeedPack, usize) {
        let mut pack = self.filter_pack(pack);
        let removed = if self.get_bool("sources.dedup_pack_on_import") {
            pack.dedup()
        } else {
            0
        };
        pack.feeds.truncate(self.opml_feed_limit());
        (pack, removed)
    }

    pub fn opml_feed_limit(&self) -> usize {
        (self.get_int("sources.opml_max_feeds").max(1) as usize)
            .min(crate::opml::MAX_OPML_FEEDS)
    }

    /// Same-story gate with the configured thresholds. This is the
    /// parameterized form of `simhash::same_story_gate`: at the
    /// default thresholds it is exactly that gate (proven by test
    /// over a grid), and options only move its three thresholds.
    pub fn same_story(&self, hamming: u32, jaccard: f64, containment: f64) -> bool {
        if !self.get_bool("cluster.enabled") {
            return false;
        }
        let candidate = self.get_int("cluster.candidate_hamming") as u32;
        let confirm_jaccard = self.get_int("cluster.confirm_jaccard_percent") as f64 / 100.0;
        let confirm_containment =
            self.get_int("cluster.confirm_containment_percent") as f64 / 100.0;
        if hamming > candidate {
            return false;
        }
        (hamming <= 3 && (jaccard >= confirm_jaccard || containment >= confirm_containment))
            || (hamming <= 8 && jaccard >= confirm_jaccard.max(0.35))
            || jaccard >= confirm_jaccard.max(0.45)
            || (containment >= confirm_containment.max(0.70) && jaccard >= 0.25)
    }

    pub fn apply_diversity<'a>(
        &self,
        items: Vec<&'a crate::store::Article>,
    ) -> Vec<&'a crate::store::Article> {
        if self.get_bool("cluster.source_diversity") {
            crate::api::apply_source_diversity(items)
        } else {
            items
        }
    }

    pub fn trending_params(&self) -> (u32, usize) {
        (
            self.get_int("cluster.trending_window_hours") as u32,
            self.get_int("cluster.trending_limit") as usize,
        )
    }

    pub fn to_article_query(&self) -> crate::store::ArticleQuery {
        let category = self.get_text("editorial.category_filter");
        let province = self.get_text("editorial.province_filter");
        let language = self.get_text("editorial.language_filter");
        crate::store::ArticleQuery {
            category_id: (!category.trim().is_empty()).then(|| category.trim().to_string()),
            province_id: (!province.trim().is_empty()).then(|| province.trim().to_string()),
            source_id: None,
            language: (language != "all").then_some(language),
            search: None,
            breaking_only: self.get_bool("editorial.breaking_only_default"),
            since_ms: None,
            until_ms: None,
            cluster_id: None,
            has_image_only: self.get_bool("editorial.has_image_only"),
            featured_only: self.get_bool("editorial.featured_only"),
            include_hidden: self.get_bool("editorial.include_hidden"),
            include_unpublished: self.get_bool("editorial.include_unpublished"),
            review_state: None,
            sort: match self.get_text("editorial.default_sort").as_str() {
                "oldest" => crate::store::QuerySort::Oldest,
                "relevance" => crate::store::QuerySort::Relevance,
                _ => crate::store::QuerySort::Newest,
            },
            limit: self.get_int("editorial.page_limit") as usize,
            cursor: None,
        }
    }

    pub fn should_extract(&self, has_full_text: bool) -> bool {
        self.get_bool("editorial.extract_full_text") && !has_full_text
    }

    pub fn to_extract_options(&self) -> crate::extract::ExtractOptions {
        crate::extract::ExtractOptions {
            selectors: self
                .get_text("editorial.extract_selectors")
                .split(';')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
            min_words: self.get_int("editorial.extract_min_words") as usize,
        }
    }

    /// Breaking decision: the existing deterministic scorer plus
    /// the configured per-run cap and minimum-source floor. An
    /// official realtime source is exempt from the source floor.
    pub fn breaking_decision(
        &self,
        signals: &crate::pipeline::BreakingSignals,
        run_items: usize,
        already_flagged: usize,
    ) -> (bool, f64, Vec<String>) {
        let (flag, score, mut reasons) = crate::pipeline::decide_breaking(
            signals,
            run_items,
            already_flagged,
            self.get_int("editorial.breaking_max_per_run") as usize,
        );
        if flag
            && !signals.official_realtime
            && (signals.distinct_sources as i64) < self.get_int("editorial.breaking_min_sources")
        {
            reasons.push(format!(
                "below configured minimum of {} independent sources",
                self.get_int("editorial.breaking_min_sources")
            ));
            return (false, score, reasons);
        }
        (flag, score, reasons)
    }

    /// One push decision. Counts and times are caller-supplied so
    /// the decision is deterministic and testable.
    #[allow(clippy::too_many_arguments)]
    pub fn push_decision(
        &self,
        is_breaking: bool,
        breaking_score: f64,
        category_id: &str,
        province_id: &str,
        local_hour: u32,
        sent_last_hour: usize,
        sent_last_day: usize,
        minutes_since_last_push: Option<i64>,
    ) -> PushDecision {
        if !self.get_bool("alerts.push_enabled") {
            return PushDecision::Suppress("push alerts are disabled");
        }
        if self.get_bool("alerts.breaking_only") && !is_breaking {
            return PushDecision::Suppress("only breaking stories may push");
        }
        if breaking_score * 100.0 < self.get_int("alerts.min_breaking_score_percent") as f64 {
            return PushDecision::Suppress("breaking score below the push floor");
        }
        let topics = split_list(&self.get_text("alerts.topics"));
        if !topics.is_empty() && !topics.iter().any(|t| t == category_id) {
            return PushDecision::Suppress("topic is not followed for alerts");
        }
        let provinces = split_list(&self.get_text("alerts.provinces"));
        if !provinces.is_empty() && !provinces.iter().any(|p| p == province_id) {
            return PushDecision::Suppress("province is not followed for alerts");
        }
        if self.get_bool("alerts.quiet_hours_enabled") {
            let start = self.get_int("alerts.quiet_start_hour") as u32;
            let end = self.get_int("alerts.quiet_end_hour") as u32;
            let hour = local_hour % 24;
            let quiet = if start < end {
                hour >= start && hour < end
            } else {
                hour >= start || hour < end
            };
            if quiet {
                return PushDecision::Suppress("quiet hours");
            }
        }
        if sent_last_hour >= self.get_int("alerts.push_max_per_hour") as usize {
            return PushDecision::Suppress("hourly push cap reached");
        }
        if sent_last_day >= self.get_int("alerts.push_max_per_day") as usize {
            return PushDecision::Suppress("daily push cap reached");
        }
        if let Some(minutes) = minutes_since_last_push {
            if minutes < self.get_int("alerts.cooldown_minutes") {
                return PushDecision::Suppress("push cooldown");
            }
        }
        PushDecision::Send
    }

    pub fn to_reader_settings(&self) -> crate::console::ReaderSettings {
        let server = self.get_text("reader.server_url");
        let province = self.get_text("reader.followed_province");
        let mut settings = crate::console::ReaderSettings {
            language: self.get_text("reader.language"),
            theme: self.get_text("reader.theme"),
            text_scale: self.get_int("reader.text_scale_percent") as f64 / 100.0,
            data_saver: self.get_bool("reader.data_saver"),
            cache_budget_bytes: (self.get_int("reader.cache_budget_mib") as u64) * 1024 * 1024,
            server_url: (!server.trim().is_empty())
                .then(|| server.trim().trim_end_matches('/').to_string()),
            topics: split_list(&self.get_text("reader.topics")),
            followed_province: (!province.trim().is_empty())
                .then(|| province.trim().to_string()),
        };
        settings.normalize();
        settings
    }

    pub fn to_reader_state(&self) -> crate::console::ReaderState {
        crate::console::ReaderState {
            settings: self.to_reader_settings(),
            onboarded: self.get_bool("reader.onboarding_completed"),
            ..Default::default()
        }
    }

    /// Whether article images load on this connection. Data saver
    /// always wins over an always-load preference.
    pub fn image_policy(&self, metered_connection: bool) -> bool {
        if self.get_bool("reader.data_saver") {
            return false;
        }
        match self.get_text("reader.show_images").as_str() {
            "never" => false,
            "unmetered_only" => !metered_connection,
            _ => true,
        }
    }

    pub fn offline_cache_ids(&self, saved_ids: &[String], synced_ids: &[String]) -> Vec<String> {
        if self.get_bool("reader.offline_saved_only") {
            saved_ids.to_vec()
        } else {
            synced_ids.to_vec()
        }
    }
}

#[cfg(test)]
mod wired_tests {
    use super::*;

    #[test]
    fn wired_conversions_validate_in_existing_types() {
        let set = OptionSet::from_preset("breaking_fast").unwrap();
        let worker = set.to_worker_config();
        assert_eq!(worker.wave, 4);
        assert!(worker.validate().is_ok());
        let fetch = set.to_fetch_options();
        assert!(!fetch.allow_private, "SSRF guard is never an option");
        assert_eq!(fetch.max_bytes, 2 << 20);
        let retry = set.to_retry_policy(42);
        assert_eq!(retry.jitter_seed, 42);
        let reader = OptionSet::from_preset("reader_calm").unwrap().to_reader_settings();
        assert!(reader.validate().is_ok());
        assert_eq!(reader.theme, "dark");
        let query = OptionSet::defaults().to_article_query();
        assert_eq!(query.clamped_limit(), 30);
        assert!(matches!(query.sort, crate::store::QuerySort::Newest));
    }

    #[test]
    fn pack_filter_import_and_cluster_gate() {
        let pack = crate::bundled::bundled_pack();
        assert!(!pack.feeds.is_empty());
        let set = OptionSet::defaults();
        let (imported, _) = set.import_pack(&pack);
        assert!(!imported.feeds.is_empty());
        assert!(imported.feeds.len() <= set.opml_feed_limit());
        assert!(set.same_story(0, 1.0, 1.0));
        assert!(!set.same_story(64, 0.0, 0.0));
        let mut off = set.clone();
        off.set("cluster.enabled", OptionValue::Bool(false)).unwrap();
        assert!(!off.same_story(0, 1.0, 1.0));
        // Default thresholds reproduce the existing gate exactly.
        for hamming in [0, 3, 8, 19, 24, 25, 64] {
            for jaccard in [0.0, 0.25, 0.3, 0.35, 0.45, 0.6, 1.0] {
                for containment in [0.0, 0.55, 0.7, 1.0] {
                    assert_eq!(
                        set.same_story(hamming, jaccard, containment),
                        crate::simhash::same_story_gate(hamming, jaccard, containment),
                        "h={hamming} j={jaccard} c={containment}"
                    );
                }
            }
        }
    }

    #[test]
    fn breaking_and_push_decisions() {
        let set = OptionSet::from_preset("breaking_fast").unwrap();
        let signals = crate::pipeline::BreakingSignals {
            official_realtime: true,
            priority: 5,
            scope: "afghanistan".into(),
            safety_category: "security".into(),
            recent_publish: true,
            distinct_sources: 3,
            urgency_marker: true,
        };
        let (flag, score, _) = set.breaking_decision(&signals, 3, 0);
        assert!(flag && score >= 0.6);
        assert_eq!(
            set.push_decision(true, score, "security", "kabul", 12, 0, 0, None),
            PushDecision::Send
        );
        assert!(matches!(
            set.push_decision(false, score, "security", "kabul", 12, 0, 0, None),
            PushDecision::Suppress(_)
        ));
        let calm = OptionSet::from_preset("reader_calm").unwrap();
        assert!(matches!(
            calm.push_decision(true, 1.0, "security", "kabul", 12, 0, 0, None),
            PushDecision::Suppress(_)
        ));
    }

    #[test]
    fn cross_field_rules_refuse_bad_combinations() {
        let mut set = OptionSet::defaults();
        assert!(set.set("alerts.push_max_per_hour", OptionValue::Int(100)).is_err());
        assert!(set
            .set("reader.server_url", OptionValue::Text("http://example.com".into()))
            .is_err());
        assert!(set
            .set("reader.server_url", OptionValue::Text("https://example.com".into()))
            .is_ok());
        assert!(set
            .set("editorial.category_filter", OptionValue::Text("no-such".into()))
            .is_err());
        assert!(set
            .set("editorial.extract_selectors", OptionValue::Text("div.story-body".into()))
            .is_ok());
        assert_eq!(set.to_extract_options().selectors, vec!["div.story-body"]);
    }
}
