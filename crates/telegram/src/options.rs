//! Telegram section options (wave 19): typed registry, validation,
//! defaults, presets and profiles for automation, analytics,
//! moderation, reporting and schedules.
//!
//! Honesty rule: `implemented` options are wired in this module to
//! an existing type or decision (`IngestConfig`, `BackoffPolicy`,
//! `SendRateLimiter`, `SendMediaOptions`, automation `Rule` and
//! schedule `ScheduleRule` templates, evidence readiness). Registry-
//! only options are validated and stored but have no consumer yet.
//! Hard boundaries are not options: no spam, no forced member
//! adding, no mass or fake reporting, no artificial views or
//! reactions, no user-session scraping, and destructive actions
//! always need human confirmation. The bot token is never an
//! option value.

pub const SECTION: &str = "telegram";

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
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OptionSet {
    values: BTreeMap<String, OptionValue>,
}

// Manual Deserialize: the derive would accept unknown ids and
// out-of-range values, bypassing every validation `set`/`from_json`
// enforce. Stored state must fail closed on load.
impl<'de> Deserialize<'de> for OptionSet {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Raw {
            values: BTreeMap<String, OptionValue>,
        }
        let raw = Raw::deserialize(deserializer)?;
        if raw.values.len() > REGISTRY.len() {
            return Err(serde::de::Error::custom("too many option values"));
        }
        let mut set = OptionSet::defaults();
        for (id, value) in raw.values {
            let spec = spec(&id)
                .ok_or_else(|| serde::de::Error::custom(format!("unknown option {id:?}")))?;
            validate_value(spec, &value).map_err(serde::de::Error::custom)?;
            set.values.insert(id, value);
        }
        let problems = set.validate();
        if problems.is_empty() {
            Ok(set)
        } else {
            Err(serde::de::Error::custom(problems.join("; ")))
        }
    }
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
    /// Cross-field rules are judged on the end state only: an overlay
    /// that switches polling to webhook passes through an invalid
    /// intermediate if applied one value at a time.
    pub fn merge_overlay(&mut self, overlay: &OptionSet) -> Result<usize, String> {
        let mut trial = self.clone();
        let mut applied = 0usize;
        for diff in overlay.diff() {
            let value = overlay.get(&diff.id).expect("diff id resolves");
            let spec = spec(&diff.id).expect("diff id resolves");
            validate_value(spec, &value)?;
            trial.values.insert(diff.id, value);
            applied += 1;
        }
        let problems = trial.validate();
        if !problems.is_empty() {
            return Err(problems.join("; "));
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
        // Apply every value first, then judge cross-field rules on
        // the end state: a stored webhook profile (polling off,
        // webhook on) is valid even though the intermediate state
        // with neither source enabled is not.
        let mut set = Self::defaults();
        for (id, value) in values {
            let spec = spec(id).ok_or_else(|| format!("unknown option {id:?}"))?;
            let value = OptionValue::from_json(value)
                .ok_or_else(|| format!("option {id} must be bool, int or text"))?;
            validate_value(spec, &value)?;
            set.values.insert(id.clone(), value);
        }
        let problems = set.validate();
        if problems.is_empty() {
            Ok(set)
        } else {
            Err(problems.join("; "))
        }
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
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct OptionProfiles {
    active: Option<String>,
    profiles: BTreeMap<String, OptionSet>,
}

// Manual Deserialize for the same reason as OptionSet: profile
// names, the profile cap and the active pointer must validate.
impl<'de> Deserialize<'de> for OptionProfiles {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Raw {
            active: Option<String>,
            profiles: BTreeMap<String, OptionSet>,
        }
        let raw = Raw::deserialize(deserializer)?;
        if raw.profiles.len() > 64 {
            return Err(serde::de::Error::custom("at most 64 option profiles"));
        }
        let mut out = OptionProfiles::new();
        for (name, set) in raw.profiles {
            out.add(&name, set).map_err(serde::de::Error::custom)?;
        }
        if let Some(active) = raw.active {
            out.set_active(&active).map_err(serde::de::Error::custom)?;
        }
        Ok(out)
    }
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
            (83, 72, 11)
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
    b("automation.enabled", "automation", "Automation enabled", "Master switch for automation rule templates and evaluation.", true, true, "OptionSet::automation_active + rule_templates"),
    b("automation.dry_run", "automation", "Dry-run automation", "Report would-be actions without executing or approving anything. On by default.", true, true, "OptionSet::automation_mode"),
    b("automation.keyword_rules_enabled", "automation", "Keyword rules enabled", "Include the keyword rule in generated rule templates.", true, true, "OptionSet::rule_templates"),
    t("automation.keywords", "automation", "Automation keywords", "Comma-separated keywords for the generated keyword rule. A keyword that looks like a bot token is refused.", "", 2000, true, "OptionSet::rule_templates (automation::Rule)"),
    i("automation.link_limit", "automation", "Link limit per message", "Messages with at least this many links match the generated link rule.", 3, 1, 50, true, "OptionSet::rule_templates (Trigger::LinkCount)"),
    i("automation.flood_limit_per_minute", "automation", "Flood limit per minute", "Messages per minute from one sender that match the generated flood rule.", 10, 1, 512, true, "OptionSet::rule_templates (Trigger::Flood)"),
    i("automation.spam_score_threshold", "automation", "Automation spam threshold", "Anti-spam score at or above which the generated score rule matches.", 40, 1, 100, true, "OptionSet::rule_templates (Trigger::SpamScoreAtLeast)"),
    c("automation.default_action", "automation", "Default rule action", "Action on generated rules. Restrict and ban are only ever proposals for human review.", "queue_review", &["queue_review", "warn", "delete", "propose_restrict", "propose_ban"], true, "OptionSet::rule_templates (automation::RuleAction)"),
    i("automation.max_rules", "automation", "Max automation rules", "Most rules one engine may hold, never above the engine hard cap.", 200, 1, 200, true, "OptionSet::rule_count_allowed (automation::MAX_RULES)"),
    i("automation.max_keywords_per_rule", "automation", "Max keywords per rule", "Most keywords one keyword rule may hold, never above the hard cap.", 64, 1, 64, true, "OptionSet::rule_templates (automation::MAX_KEYWORDS_PER_RULE)"),
    i("automation.warn_escalation_count", "automation", "Warn escalation count", "Warnings after which escalation is proposed for human review.", 3, 1, 100, true, "OptionSet::escalation_due"),
    i("automation.review_queue_max", "automation", "Review queue cap", "Reserved. The review queue is bounded by ingestion state today, not by this option.", 500, 10, 100000, false, ""),
    i("automation.review_sla_hours", "automation", "Review SLA (hours)", "Age after which a pending review item counts as overdue.", 24, 1, 8760, true, "OptionSet::review_overdue"),
    i("automation.ingest_poll_timeout_secs", "automation", "Long-poll timeout (seconds)", "getUpdates long-poll timeout, 0 to 50 seconds.", 25, 0, 50, true, "OptionSet::to_ingest_config (ingestion::IngestConfig)"),
    i("automation.dedup_retention", "automation", "Update dedup retention", "Processed update ids retained for exactly-once deduplication.", 10000, 100, 1000000, true, "OptionSet::to_ingest_config"),
    i("automation.new_member_window_hours", "automation", "New member window (hours)", "A sender who joined within this window counts as a new member for scoring.", 24, 1, 8760, true, "OptionSet::to_ingest_config (new_member_window_secs)"),
    b("automation.polling_enabled", "automation", "Long polling enabled", "Receive updates by long polling. Cannot run together with a webhook.", true, true, "OptionSet::ingest_source"),
    b("automation.webhook_enabled", "automation", "Webhook enabled", "Receive updates by webhook with secret-token validation. Cannot run together with polling.", false, true, "OptionSet::ingest_source"),
    c("automation.token_source", "automation", "Bot token source", "The bot token comes only from the environment or secure config. Its value is never an option and never stored here.", "environment", &["environment", "secure_config"], true, "OptionSet::token_env_name (model::TOKEN_ENV)"),
    b("analytics.enabled", "analytics", "Analytics enabled", "Master switch for analytics digests and section building.", true, true, "OptionSet::analytics_active + digest_sections"),
    i("analytics.retention_days", "analytics", "Analytics retention (days)", "Daily analytics buckets kept, never above the retention hard cap.", 180, 1, 180, true, "OptionSet::retention_cutoff_unix (analytics::DAILY_RETENTION_DAYS)"),
    i("analytics.member_history_max", "analytics", "Member history cap", "Member-count snapshots kept per chat, never above the hard cap.", 512, 1, 512, true, "OptionSet::member_history_cap (analytics::MAX_MEMBER_HISTORY)"),
    i("analytics.tracked_polls_max", "analytics", "Tracked polls cap", "Polls tracked per chat, never above the hard cap.", 512, 1, 512, true, "OptionSet::tracked_polls_cap (analytics::MAX_TRACKED_POLLS)"),
    i("analytics.trend_window_days", "analytics", "Trend window (days)", "Look-back window for trend and attention notes, never beyond retained daily buckets.", 7, 1, 180, true, "OptionSet::trend_window_start_unix"),
    c("analytics.anomaly_sensitivity", "analytics", "Anomaly sensitivity", "Reserved. Anomaly and attention notes use fixed figure-backed rules today.", "normal", &["low", "normal", "high"], false, ""),
    b("analytics.digest_enabled", "analytics", "Analytics digest enabled", "Include the daily analytics digest in generated schedule rules.", false, true, "OptionSet::schedule_templates"),
    i("analytics.digest_hour_utc", "analytics", "Digest hour (UTC)", "UTC hour the daily analytics digest is proposed. A human still approves each occurrence.", 8, 0, 23, true, "OptionSet::schedule_templates (schedule::Recurrence::Daily)"),
    b("analytics.include_member_count", "analytics", "Digest: member count", "Include member-count movement in the digest sections.", true, true, "OptionSet::digest_sections"),
    b("analytics.include_message_volume", "analytics", "Digest: message volume", "Include message volume in the digest sections.", true, true, "OptionSet::digest_sections"),
    b("analytics.include_top_contributors", "analytics", "Digest: top contributors", "Reserved. The Bot API exposes no member list or per-member totals to rank, and none are fabricated.", false, false, ""),
    b("analytics.include_poll_results", "analytics", "Digest: poll results", "Include tracked poll results in the digest sections.", true, true, "OptionSet::digest_sections"),
    c("analytics.export_format", "analytics", "Analytics export format", "Dashboard export shape: JSON data or rendered HTML.", "json", &["json", "html"], true, "OptionSet::export_extension"),
    i("analytics.timezone_offset_minutes", "analytics", "Timezone offset (minutes)", "Local offset from UTC for digest and quiet-hour display, for example 270 for Kabul.", 270, -720, 840, true, "OptionSet::local_hour"),
    b("moderation.human_confirmation_required", "moderation", "Human confirmation required", "Reserved invariant. Restrict and ban always need explicit human confirmation; no option disables that.", true, false, ""),
    i("moderation.flag_threshold", "moderation", "Anti-spam flag threshold", "Score at or above which a message is flagged for human review. Never an automatic ban.", 40, 1, 100, true, "OptionSet::is_flagged (antispam::SpamScore)"),
    c("moderation.new_member_link_policy", "moderation", "New member link policy", "What happens when a new member posts more links than allowed. Restriction stays a human decision.", "queue_review", &["queue_review", "warn", "delete", "allow"], true, "OptionSet::new_member_link_decision"),
    i("moderation.max_links_new_member", "moderation", "Max links for new members", "Links a new member may post before the link policy applies.", 1, 0, 50, true, "OptionSet::new_member_link_decision"),
    i("moderation.duplicate_text_threshold", "moderation", "Duplicate text threshold", "Repeats of identical text that count as duplicate flooding.", 3, 2, 512, true, "OptionSet::duplicate_decision"),
    i("moderation.flood_messages_per_minute", "moderation", "Flood messages per minute", "Messages per minute from one sender that count as flooding.", 10, 1, 512, true, "OptionSet::flood_decision"),
    i("moderation.send_rate_per_chat_per_minute", "moderation", "Sends per chat per minute", "Bot sends allowed to one chat per minute before deferring. This only slows the owner's bot down.", 20, 1, 60, true, "OptionSet::send_rate_limiter (bot_api::SendRateLimiter)"),
    i("moderation.send_min_interval_ms", "moderation", "Minimum send interval (ms)", "Minimum gap between bot sends to the same chat.", 1000, 0, 60000, true, "OptionSet::send_rate_limiter"),
    i("moderation.global_sends_per_second", "moderation", "Global sends per second", "Bot sends allowed across all chats per second before deferring.", 30, 1, 100, true, "OptionSet::send_rate_limiter"),
    i("moderation.backoff_base_secs", "moderation", "Backoff base (seconds)", "First retry delay for transient Bot API failures.", 1, 1, 300, true, "OptionSet::to_backoff_policy (bot_api::BackoffPolicy)"),
    i("moderation.backoff_cap_secs", "moderation", "Backoff cap (seconds)", "Largest exponential retry delay. Never below the base.", 60, 1, 86400, true, "OptionSet::to_backoff_policy"),
    i("moderation.max_retry_after_secs", "moderation", "Max retry-after wait (seconds)", "Longest Telegram flood-control wait honoured before giving up the attempt.", 3600, 1, 86400, true, "OptionSet::to_backoff_policy"),
    b("moderation.media_caption_required", "moderation", "Media caption required", "Refuse outgoing media with no caption.", false, true, "OptionSet::media_options (media::SendMediaOptions)"),
    b("moderation.media_disable_notification", "moderation", "Silent media by default", "Send media without a notification sound by default.", false, true, "OptionSet::media_options"),
    b("moderation.media_has_spoiler_default", "moderation", "Spoiler media by default", "Blur photo, video and animation media by default.", false, true, "OptionSet::media_options (has_spoiler)"),
    c("moderation.join_request_policy", "moderation", "Join request policy", "Reserved. Join requests wait for a human today; no automatic approval or decline is wired.", "manual_review", &["manual_review", "auto_approve_known", "auto_decline_spam"], false, ""),
    b("moderation.welcome_message_enabled", "moderation", "Welcome message enabled", "Reserved. No welcome sender consumes this yet.", false, false, ""),
    t("moderation.welcome_message_text", "moderation", "Welcome message text", "Reserved welcome text. A bot token inside it is refused by validation.", "", 1000, false, ""),
    b("reporting.enabled", "reporting", "Reporting Center enabled", "Master switch for evidence readiness and duplicate checks.", true, true, "OptionSet::reporting_active + evidence_ready"),
    i("reporting.min_evidence_items", "reporting", "Minimum evidence items", "Evidence items a bundle needs before it counts as ready under these options.", 1, 1, 200, true, "OptionSet::evidence_ready (evidence::EvidenceBundle)"),
    i("reporting.max_evidence_items", "reporting", "Max evidence items", "Evidence items accepted per bundle, never above the bundle hard cap.", 200, 1, 200, true, "OptionSet::evidence_item_cap (evidence::MAX_ITEMS)"),
    i("reporting.max_text_chars", "reporting", "Max evidence text characters", "Characters accepted per evidence item, never above the hard cap.", 4096, 1, 4096, true, "OptionSet::evidence_text_allowed (evidence::MAX_TEXT_CHARS)"),
    b("reporting.require_message_link", "reporting", "Require message link", "Evidence must include at least one message permalink before it counts as ready.", false, true, "OptionSet::evidence_ready"),
    b("reporting.duplicate_check", "reporting", "Duplicate case check", "Warn about existing cases for the same target or evidence before submitting. Warning only; a human decides.", true, true, "OptionSet::duplicate_cases (reporting::find_duplicates)"),
    i("reporting.flag_threshold", "reporting", "Scam flag threshold", "Anti-scam flag score at or above which a message is queued for review.", 40, 1, 100, true, "OptionSet::flag_decision (reporting::FLAG_THRESHOLD)"),
    b("reporting.auto_flag_scam_phrases", "reporting", "Flag scam phrases", "Run anti-scam phrase flagging in administered chats. Flags queue human review; nothing is auto-reported.", true, true, "OptionSet::flag_text (reporting::flag_message)"),
    b("reporting.official_route_only", "reporting", "Official route only", "Reserved invariant. Reports go once, truthfully, through Telegram's official route; mass and fake reporting do not exist here.", true, false, ""),
    i("reporting.case_sla_days", "reporting", "Case SLA (days)", "Age after which an open reporting case counts as overdue.", 7, 1, 3650, true, "OptionSet::case_overdue"),
    c("reporting.export_bundle_format", "reporting", "Evidence bundle export format", "Reserved export shape. Bundles are stored as structured data today.", "json", &["json", "markdown"], false, ""),
    b("reporting.redact_tokens_in_export", "reporting", "Redact tokens in export", "Reserved invariant. Token-like text is always redacted from evidence and exports.", true, false, ""),
    b("reporting.notify_on_case_update", "reporting", "Notify on case update", "Reserved. No notifier consumes case transitions yet.", false, false, ""),
    i("reporting.retention_days", "reporting", "Case retention (days)", "Reporting cases older than this are past the retention cutoff.", 365, 1, 36500, true, "OptionSet::case_retention_cutoff_unix"),
    b("schedules.enabled", "schedules", "Schedules enabled", "Master switch for generated schedule rules. Occurrences still need human approval.", true, true, "OptionSet::schedule_templates"),
    b("schedules.announcement_enabled", "schedules", "Scheduled announcement enabled", "Include the announcement rule in generated schedule rules when text is set.", false, true, "OptionSet::schedule_templates (schedule::ScheduleRule)"),
    t("schedules.announcement_text", "schedules", "Announcement text", "Owner-written announcement text. A bot token inside it is refused by validation.", "", 4096, true, "OptionSet::schedule_templates"),
    i("schedules.announcement_hour_utc", "schedules", "Announcement hour (UTC)", "UTC hour the announcement occurrence is proposed.", 9, 0, 23, true, "OptionSet::schedule_templates (Recurrence)"),
    c("schedules.announcement_weekday", "schedules", "Announcement weekday", "Daily, or one weekday in UTC, for the announcement rule.", "daily", &["daily", "sunday", "monday", "tuesday", "wednesday", "thursday", "friday", "saturday"], true, "OptionSet::schedule_templates (Recurrence::Weekly)"),
    b("schedules.member_count_snapshot_enabled", "schedules", "Member-count snapshot enabled", "Include the read-only member-count snapshot rule in generated schedules.", false, true, "OptionSet::schedule_templates"),
    i("schedules.member_count_interval_hours", "schedules", "Member-count interval (hours)", "Hours between member-count snapshot occurrences.", 24, 1, 8760, true, "OptionSet::schedule_templates (Recurrence::Interval)"),
    b("schedules.pin_enabled", "schedules", "Scheduled pin enabled", "Allow building a pin schedule rule for a named message. The message id is supplied per rule, never stored as an option.", false, true, "OptionSet::pin_rule"),
    i("schedules.max_rules", "schedules", "Max schedule rules", "Most schedule rules kept, never above the schedule hard cap.", 200, 1, 200, true, "OptionSet::schedule_count_allowed (schedule::MAX_RULES)"),
    i("schedules.max_occurrences_kept", "schedules", "Occurrences kept", "Occurrence history kept, never above the hard cap.", 1000, 1, 1000, true, "OptionSet::occurrences_kept_cap (schedule::MAX_OCCURRENCES_KEPT)"),
    i("schedules.min_send_interval_hours", "schedules", "Minimum send interval (hours)", "Scheduled sends to one chat are never more frequent than this, and never below the hourly floor.", 1, 1, 168, true, "OptionSet::effective_send_interval_secs (schedule::MIN_SEND_INTERVAL_SECS)"),
    i("schedules.approval_ttl_hours", "schedules", "Approval TTL (hours)", "An approved occurrence must execute within this window or it expires back to a human decision.", 1, 1, 168, true, "OptionSet::approval_expired"),
    b("schedules.catch_up_once", "schedules", "Catch up once after downtime", "Propose only the latest missed slot after downtime, never a burst. Off skips missed slots.", true, true, "OptionSet::schedule_templates (catch_up_once)"),
    i("schedules.max_occurrences_per_rule", "schedules", "Max occurrences per rule", "Cap on proposed occurrences per generated rule. 0 means uncapped.", 0, 0, 100000, true, "OptionSet::schedule_templates (max_occurrences)"),
    i("schedules.expiry_days", "schedules", "Schedule expiry (days)", "Generated rules stop proposing after this many days. 0 means no expiry.", 0, 0, 3650, true, "OptionSet::schedule_templates (expires_at_unix)"),
    b("schedules.quiet_hours_enabled", "schedules", "Schedule quiet hours enabled", "Suppress scheduled-send decisions inside the quiet window.", false, true, "OptionSet::schedule_send_allowed"),
    i("schedules.quiet_start_hour", "schedules", "Schedule quiet start", "UTC hour quiet time begins, 0 to 23.", 23, 0, 23, true, "OptionSet::schedule_send_allowed"),
    i("schedules.quiet_end_hour", "schedules", "Schedule quiet end", "UTC hour quiet time ends, 0 to 23. Must differ from the start.", 7, 0, 23, true, "OptionSet::schedule_send_allowed"),
];

static PRESETS: &[Preset] = &[
    Preset { name: "balanced", label: "Balanced", description: "Defaults: dry-run automation, human review, hourly send floor.",
        overrides: &[] },
    Preset { name: "strict_antispam", label: "Strict anti-spam", description: "Lower thresholds, delete as the default rule action, no new-member links.",
        overrides: &[("automation.spam_score_threshold", DefaultValue::Int(25)), ("automation.link_limit", DefaultValue::Int(1)), ("automation.flood_limit_per_minute", DefaultValue::Int(5)), ("automation.default_action", DefaultValue::Text("delete")), ("moderation.flag_threshold", DefaultValue::Int(25)), ("moderation.max_links_new_member", DefaultValue::Int(0)), ("moderation.new_member_link_policy", DefaultValue::Text("delete"))] },
    Preset { name: "review_first", label: "Review first", description: "Everything queues for a human; nothing executes from a rule alone.",
        overrides: &[("automation.dry_run", DefaultValue::Bool(true)), ("automation.default_action", DefaultValue::Text("queue_review")), ("moderation.new_member_link_policy", DefaultValue::Text("queue_review")), ("reporting.require_message_link", DefaultValue::Bool(true)), ("reporting.min_evidence_items", DefaultValue::Int(2))] },
    Preset { name: "quiet_community", label: "Quiet community", description: "Silent media, quiet schedule hours, slower sends, weekly digest hour kept.",
        overrides: &[("moderation.media_disable_notification", DefaultValue::Bool(true)), ("schedules.quiet_hours_enabled", DefaultValue::Bool(true)), ("moderation.send_rate_per_chat_per_minute", DefaultValue::Int(5)), ("moderation.send_min_interval_ms", DefaultValue::Int(5000)), ("schedules.min_send_interval_hours", DefaultValue::Int(6))] },
    Preset { name: "analytics_digest", label: "Analytics digest", description: "Daily digest with member, volume and poll sections.",
        overrides: &[("analytics.digest_enabled", DefaultValue::Bool(true)), ("analytics.include_member_count", DefaultValue::Bool(true)), ("analytics.include_message_volume", DefaultValue::Bool(true)), ("analytics.include_poll_results", DefaultValue::Bool(true)), ("schedules.member_count_snapshot_enabled", DefaultValue::Bool(true))] },
];

// ---------------------------------------------------------------------------
// Cross-field rules
// ---------------------------------------------------------------------------

fn cross_validate(set: &OptionSet, problems: &mut Vec<String>) {
    if set.get_bool("automation.polling_enabled") && set.get_bool("automation.webhook_enabled") {
        problems.push(
            "automation polling and webhook cannot both be enabled (Telegram answers 409)".into(),
        );
    }
    if !set.get_bool("automation.polling_enabled") && !set.get_bool("automation.webhook_enabled") {
        problems.push("automation needs polling or webhook enabled to receive updates".into());
    }
    if set.get_int("moderation.backoff_cap_secs") < set.get_int("moderation.backoff_base_secs") {
        problems.push("moderation.backoff_cap_secs must be at least the backoff base".into());
    }
    if set.get_bool("schedules.quiet_hours_enabled")
        && set.get_int("schedules.quiet_start_hour") == set.get_int("schedules.quiet_end_hour")
    {
        problems.push("schedules quiet hours start and end must differ".into());
    }
    if set.get_int("reporting.min_evidence_items") > set.get_int("reporting.max_evidence_items") {
        problems.push("reporting.min_evidence_items must not exceed the maximum".into());
    }
    for id in ["automation.keywords", "moderation.welcome_message_text", "schedules.announcement_text"] {
        let text = set.get_text(id);
        if crate::model::redact_token_like(&text) != text {
            problems.push(format!("{id} must not contain a bot token"));
        }
    }
    let keywords_text = set.get_text("automation.keywords");
    let keywords: Vec<&str> = keywords_text
        .split(',')
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .collect();
    if keywords.len() as i64 > set.get_int("automation.max_keywords_per_rule") {
        problems.push("automation.keywords holds more keywords than the per-rule cap".into());
    }
    if keywords.iter().any(|k| k.chars().count() > 128) {
        problems.push("automation.keywords holds a keyword over 128 characters".into());
    }
}

// ---------------------------------------------------------------------------
// Wired data APIs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutomationMode {
    Disabled,
    DryRun,
    Live,
}

impl OptionSet {
    pub fn automation_active(&self) -> bool {
        self.get_bool("automation.enabled")
    }

    pub fn automation_mode(&self) -> AutomationMode {
        if !self.automation_active() {
            AutomationMode::Disabled
        } else if self.get_bool("automation.dry_run") {
            AutomationMode::DryRun
        } else {
            AutomationMode::Live
        }
    }

    fn rule_action(&self) -> crate::automation::RuleAction {
        use crate::automation::RuleAction as A;
        match self.get_text("automation.default_action").as_str() {
            "warn" => A::Warn,
            "delete" => A::Delete,
            "propose_restrict" => A::ProposeRestrict,
            "propose_ban" => A::ProposeBan,
            _ => A::QueueReview,
        }
    }

    /// Automation rules generated from these options for one chat.
    /// Every generated rule passes the engine's own validation;
    /// restrict and ban remain proposals for human review.
    pub fn rule_templates(&self, chat_id: i64) -> Vec<crate::automation::Rule> {
        if !self.automation_active() || chat_id == 0 {
            return Vec::new();
        }
        let action = self.rule_action();
        let mut rules = Vec::new();
        if self.get_bool("automation.keyword_rules_enabled") {
            let keywords: Vec<String> = self
                .get_text("automation.keywords")
                .split(',')
                .map(|k| k.trim().to_string())
                .filter(|k| !k.is_empty())
                .take(self.get_int("automation.max_keywords_per_rule") as usize)
                .collect();
            if !keywords.is_empty() {
                rules.push(crate::automation::Rule {
                    id: "options-keywords".into(),
                    chat_id,
                    trigger: crate::automation::Trigger::Keyword(keywords),
                    action,
                    enabled: true,
                });
            }
        }
        rules.push(crate::automation::Rule {
            id: "options-links".into(),
            chat_id,
            trigger: crate::automation::Trigger::LinkCount(
                self.get_int("automation.link_limit") as u32,
            ),
            action,
            enabled: true,
        });
        rules.push(crate::automation::Rule {
            id: "options-flood".into(),
            chat_id,
            trigger: crate::automation::Trigger::Flood(
                self.get_int("automation.flood_limit_per_minute") as u32,
            ),
            action,
            enabled: true,
        });
        rules.push(crate::automation::Rule {
            id: "options-spam-score".into(),
            chat_id,
            trigger: crate::automation::Trigger::SpamScoreAtLeast(
                self.get_int("automation.spam_score_threshold") as u32,
            ),
            action,
            enabled: true,
        });
        rules.retain(|rule| rule.is_valid());
        rules.truncate(self.get_int("automation.max_rules") as usize);
        rules
    }

    pub fn rule_count_allowed(&self, count: usize) -> bool {
        count <= (self.get_int("automation.max_rules") as usize)
            .min(crate::automation::MAX_RULES)
    }

    pub fn escalation_due(&self, warnings: i64) -> bool {
        warnings >= self.get_int("automation.warn_escalation_count")
    }

    pub fn review_overdue(&self, created_unix: i64, now_unix: i64) -> bool {
        now_unix.saturating_sub(created_unix) > self.get_int("automation.review_sla_hours").saturating_mul(3600)
    }

    pub fn to_ingest_config(&self) -> crate::ingestion::IngestConfig {
        crate::ingestion::IngestConfig {
            dedup_retention: self.get_int("automation.dedup_retention") as usize,
            poll_timeout_secs: self.get_int("automation.ingest_poll_timeout_secs"),
            new_member_window_secs: self.get_int("automation.new_member_window_hours") * 3600,
            backoff: self.to_backoff_policy(),
        }
    }

    pub fn ingest_source(&self) -> crate::ingestion::IngestSource {
        if self.get_bool("automation.webhook_enabled") {
            crate::ingestion::IngestSource::Webhook
        } else {
            crate::ingestion::IngestSource::Polling
        }
    }

    /// Environment variable name the token is read from. The token
    /// value itself is never an option and never returned here.
    pub fn token_env_name(&self) -> &'static str {
        crate::model::TOKEN_ENV
    }

    pub fn analytics_active(&self) -> bool {
        self.get_bool("analytics.enabled")
    }

    pub fn retention_cutoff_unix(&self, now_unix: i64) -> i64 {
        let days = self
            .get_int("analytics.retention_days")
            .min(crate::analytics::DAILY_RETENTION_DAYS);
        now_unix.saturating_sub(days.saturating_mul(86_400))
    }

    pub fn member_history_cap(&self) -> usize {
        (self.get_int("analytics.member_history_max") as usize)
            .min(crate::analytics::MAX_MEMBER_HISTORY)
    }

    pub fn tracked_polls_cap(&self) -> usize {
        (self.get_int("analytics.tracked_polls_max") as usize)
            .min(crate::analytics::MAX_TRACKED_POLLS)
    }

    pub fn trend_window_start_unix(&self, now_unix: i64) -> i64 {
        now_unix.saturating_sub(self.get_int("analytics.trend_window_days").saturating_mul(86_400))
    }

    /// Digest section ids enabled by these options, in display order.
    pub fn digest_sections(&self) -> Vec<&'static str> {
        if !self.analytics_active() {
            return Vec::new();
        }
        let mut sections = Vec::new();
        if self.get_bool("analytics.include_member_count") {
            sections.push("member_count");
        }
        if self.get_bool("analytics.include_message_volume") {
            sections.push("message_volume");
        }
        if self.get_bool("analytics.include_poll_results") {
            sections.push("poll_results");
        }
        sections
    }

    pub fn export_extension(&self) -> &'static str {
        match self.get_text("analytics.export_format").as_str() {
            "html" => "html",
            _ => "json",
        }
    }

    /// Local hour at the *start* of a UTC hour under the
    /// configured offset. For a time inside the hour use
    /// [`OptionSet::local_hour_at`]: with a sub-hour offset such
    /// as Kabul (+270 minutes), 00:45 UTC is already 05:15 local,
    /// while the start of that UTC hour is 04:30 local.
    pub fn local_hour(&self, utc_hour: i64) -> i64 {
        self.local_hour_at(utc_hour, 0)
    }

    /// Local minute of day (0..1440) for a UTC minute of day,
    /// keeping sub-hour timezone offsets exact.
    pub fn local_minutes_of_day(&self, utc_minutes_of_day: i64) -> i64 {
        (utc_minutes_of_day.rem_euclid(1_440)
            + self.get_int("analytics.timezone_offset_minutes"))
        .rem_euclid(1_440)
    }

    /// Local hour (0..24) for a UTC time of day, keeping sub-hour
    /// timezone offsets exact instead of dropping their minutes.
    pub fn local_hour_at(&self, utc_hour: i64, utc_minute: i64) -> i64 {
        self.local_minutes_of_day(
            utc_hour.rem_euclid(24) * 60 + utc_minute.rem_euclid(60),
        ) / 60
    }

    pub fn is_flagged(&self, score: &crate::antispam::SpamScore) -> bool {
        score.value as i64 >= self.get_int("moderation.flag_threshold")
    }

    pub fn new_member_link_decision(&self, is_new_member: bool, link_count: i64) -> &'static str {
        if !is_new_member || link_count <= self.get_int("moderation.max_links_new_member") {
            return "allow";
        }
        match self.get_text("moderation.new_member_link_policy").as_str() {
            "warn" => "warn",
            "delete" => "delete",
            "allow" => "allow",
            _ => "queue_review",
        }
    }

    pub fn duplicate_decision(&self, duplicate_count: i64) -> bool {
        duplicate_count >= self.get_int("moderation.duplicate_text_threshold")
    }

    pub fn flood_decision(&self, messages_last_minute: i64) -> bool {
        messages_last_minute >= self.get_int("moderation.flood_messages_per_minute")
    }

    pub fn send_rate_limiter(&self) -> crate::bot_api::SendRateLimiter {
        let mut limiter = crate::bot_api::SendRateLimiter::new();
        limiter.per_chat_min_interval_ms = self.get_int("moderation.send_min_interval_ms");
        limiter.per_chat_per_minute =
            self.get_int("moderation.send_rate_per_chat_per_minute") as usize;
        limiter.global_per_second = self.get_int("moderation.global_sends_per_second") as usize;
        limiter
    }

    pub fn to_backoff_policy(&self) -> crate::bot_api::BackoffPolicy {
        crate::bot_api::BackoffPolicy {
            base: std::time::Duration::from_secs(self.get_int("moderation.backoff_base_secs") as u64),
            cap: std::time::Duration::from_secs(self.get_int("moderation.backoff_cap_secs") as u64),
            max_retry_after: std::time::Duration::from_secs(
                self.get_int("moderation.max_retry_after_secs") as u64,
            ),
        }
    }

    pub fn media_options(
        &self,
        caption: Option<&str>,
        reply_to_message_id: Option<i64>,
    ) -> Result<crate::media::SendMediaOptions, String> {
        let caption = caption.map(str::trim).filter(|c| !c.is_empty());
        if self.get_bool("moderation.media_caption_required") && caption.is_none() {
            return Err("media caption is required by telegram options".into());
        }
        if let Some(caption) = caption {
            if caption.chars().count() > 1024 {
                return Err("caption exceeds the Bot API 1024-character limit".into());
            }
            if crate::model::redact_token_like(caption) != caption {
                return Err("caption must not contain a bot token".into());
            }
        }
        Ok(crate::media::SendMediaOptions {
            caption: caption.map(str::to_string),
            disable_notification: self.get_bool("moderation.media_disable_notification"),
            reply_to_message_id,
            has_spoiler: self.get_bool("moderation.media_has_spoiler_default"),
        })
    }

    pub fn reporting_active(&self) -> bool {
        self.get_bool("reporting.enabled")
    }

    /// Evidence readiness under these options, on top of the
    /// bundle's own completeness checks. Ready never means a ban:
    /// Telegram decides, through its official route only.
    pub fn evidence_ready(&self, bundle: &crate::evidence::EvidenceBundle) -> bool {
        self.reporting_active()
            && bundle.items.len() as i64 >= self.get_int("reporting.min_evidence_items")
            && bundle.items.len() <= self.evidence_item_cap()
            && bundle.completeness().ready_to_submit
            && (!self.get_bool("reporting.require_message_link")
                || bundle.items.iter().any(|item| {
                    item.permalink.is_some()
                        || item.kind == crate::evidence::EvidenceKind::MessageLink
                }))
    }

    pub fn evidence_item_cap(&self) -> usize {
        (self.get_int("reporting.max_evidence_items") as usize).min(crate::evidence::MAX_ITEMS)
    }

    pub fn evidence_text_allowed(&self, text: &str) -> bool {
        (text.chars().count() as i64)
            <= self
                .get_int("reporting.max_text_chars")
                .min(crate::evidence::MAX_TEXT_CHARS as i64)
    }

    pub fn duplicate_cases<'a>(
        &self,
        existing: &'a [crate::reporting::ReportCase],
        candidate: &crate::evidence::EvidenceBundle,
    ) -> Vec<&'a str> {
        if !self.reporting_active() || !self.get_bool("reporting.duplicate_check") {
            return Vec::new();
        }
        crate::reporting::find_duplicates(existing, candidate)
    }

    pub fn flag_decision(&self, flag_score: u32) -> bool {
        self.reporting_active() && flag_score as i64 >= self.get_int("reporting.flag_threshold")
    }

    pub fn flag_text(&self, text: &str) -> Vec<crate::reporting::ScamFlag> {
        if !self.reporting_active() || !self.get_bool("reporting.auto_flag_scam_phrases") {
            return Vec::new();
        }
        crate::reporting::flag_message(text)
    }

    pub fn case_overdue(&self, created_unix: i64, now_unix: i64, terminal: bool) -> bool {
        !terminal && now_unix.saturating_sub(created_unix) > self.get_int("reporting.case_sla_days").saturating_mul(86_400)
    }

    pub fn case_retention_cutoff_unix(&self, now_unix: i64) -> i64 {
        now_unix.saturating_sub(self.get_int("reporting.retention_days").saturating_mul(86_400))
    }

    fn schedule_rule(
        &self,
        id: &str,
        chat_id: i64,
        action: crate::schedule::ScheduledAction,
        recurrence: crate::schedule::Recurrence,
        start_unix: i64,
    ) -> crate::schedule::ScheduleRule {
        let expiry_days = self.get_int("schedules.expiry_days");
        crate::schedule::ScheduleRule {
            id: id.to_string(),
            chat_id,
            action,
            recurrence,
            enabled: true,
            expires_at_unix: if expiry_days > 0 {
                start_unix.saturating_add(expiry_days.saturating_mul(86_400))
            } else {
                0
            },
            max_occurrences: self.get_int("schedules.max_occurrences_per_rule") as u64,
            catch_up_once: self.get_bool("schedules.catch_up_once"),
            created_at_unix: start_unix,
        }
    }

    /// Schedule rules generated from these options for one chat.
    /// Occurrences only ever propose; a human approves each send.
    pub fn schedule_templates(
        &self,
        chat_id: i64,
        start_unix: i64,
    ) -> Vec<crate::schedule::ScheduleRule> {
        if !self.get_bool("schedules.enabled") || chat_id == 0 {
            return Vec::new();
        }
        let mut rules = Vec::new();
        if self.get_bool("schedules.announcement_enabled") {
            let text = self.get_text("schedules.announcement_text");
            if !text.trim().is_empty() {
                let minute = (self.get_int("schedules.announcement_hour_utc") * 60) as u32;
                let recurrence = match self.get_text("schedules.announcement_weekday").as_str() {
                    "daily" => crate::schedule::Recurrence::Daily {
                        start_unix,
                        minute_of_day_utc: minute,
                    },
                    weekday => crate::schedule::Recurrence::Weekly {
                        start_unix,
                        weekday_utc: match weekday {
                            "sunday" => 0,
                            "monday" => 1,
                            "tuesday" => 2,
                            "wednesday" => 3,
                            "thursday" => 4,
                            "friday" => 5,
                            _ => 6,
                        },
                        minute_of_day_utc: minute,
                    },
                };
                rules.push(self.schedule_rule(
                    "options-announcement",
                    chat_id,
                    crate::schedule::ScheduledAction::Announcement { text },
                    recurrence,
                    start_unix,
                ));
            }
        }
        if self.get_bool("analytics.digest_enabled") && self.analytics_active() {
            rules.push(self.schedule_rule(
                "options-analytics-digest",
                chat_id,
                crate::schedule::ScheduledAction::AnalyticsDigest,
                crate::schedule::Recurrence::Daily {
                    start_unix,
                    minute_of_day_utc: (self.get_int("analytics.digest_hour_utc") * 60) as u32,
                },
                start_unix,
            ));
        }
        if self.get_bool("schedules.member_count_snapshot_enabled") {
            rules.push(self.schedule_rule(
                "options-member-count",
                chat_id,
                crate::schedule::ScheduledAction::MemberCountSnapshot,
                crate::schedule::Recurrence::Interval {
                    start_unix,
                    interval_secs: self.get_int("schedules.member_count_interval_hours") * 3600,
                },
                start_unix,
            ));
        }
        rules.retain(|rule| rule.validate().is_ok());
        rules.truncate(self.get_int("schedules.max_rules") as usize);
        rules
    }

    pub fn pin_rule(
        &self,
        chat_id: i64,
        message_id: i64,
        start_unix: i64,
    ) -> Result<crate::schedule::ScheduleRule, String> {
        if !self.get_bool("schedules.enabled") || !self.get_bool("schedules.pin_enabled") {
            return Err("scheduled pin is disabled in telegram options".into());
        }
        let rule = self.schedule_rule(
            "options-pin",
            chat_id,
            crate::schedule::ScheduledAction::PinMessage { message_id },
            crate::schedule::Recurrence::Once { at_unix: start_unix },
            start_unix,
        );
        rule.validate()?;
        Ok(rule)
    }

    pub fn schedule_count_allowed(&self, count: usize) -> bool {
        count <= (self.get_int("schedules.max_rules") as usize).min(crate::schedule::MAX_RULES)
    }

    pub fn occurrences_kept_cap(&self) -> usize {
        (self.get_int("schedules.max_occurrences_kept") as usize)
            .min(crate::schedule::MAX_OCCURRENCES_KEPT)
    }

    pub fn effective_send_interval_secs(&self) -> i64 {
        (self.get_int("schedules.min_send_interval_hours") * 3600)
            .max(crate::schedule::MIN_SEND_INTERVAL_SECS)
    }

    pub fn approval_expired(&self, approved_unix: i64, now_unix: i64) -> bool {
        now_unix.saturating_sub(approved_unix) > self.get_int("schedules.approval_ttl_hours").saturating_mul(3600)
    }

    pub fn schedule_send_allowed(&self, utc_hour: u32) -> bool {
        if !self.get_bool("schedules.enabled") {
            return false;
        }
        if !self.get_bool("schedules.quiet_hours_enabled") {
            return true;
        }
        let start = self.get_int("schedules.quiet_start_hour") as u32;
        let end = self.get_int("schedules.quiet_end_hour") as u32;
        let hour = utc_hour % 24;
        let quiet = if start < end {
            hour >= start && hour < end
        } else {
            hour >= start || hour < end
        };
        !quiet
    }
}

#[cfg(test)]
mod wired_tests {
    use super::*;

    #[test]
    fn rule_templates_validate_in_existing_engine() {
        let mut set = OptionSet::from_preset("strict_antispam").unwrap();
        set.set(
            "automation.keywords",
            OptionValue::Text("free money, guaranteed profit".into()),
        )
        .unwrap();
        let rules = set.rule_templates(-100123);
        assert_eq!(rules.len(), 4);
        assert!(rules.iter().all(|rule| rule.is_valid()));
        assert!(rules
            .iter()
            .all(|rule| rule.action == crate::automation::RuleAction::Delete));
        assert!(set.rule_templates(0).is_empty());
        let mut off = set.clone();
        off.set("automation.enabled", OptionValue::Bool(false)).unwrap();
        assert_eq!(off.automation_mode(), AutomationMode::Disabled);
        assert!(off.rule_templates(-100123).is_empty());
    }

    #[test]
    fn ingest_backoff_limiter_and_media_conversions() {
        let set = OptionSet::from_preset("quiet_community").unwrap();
        let ingest = set.to_ingest_config();
        assert_eq!(ingest.poll_timeout_secs, 25);
        assert_eq!(ingest.new_member_window_secs, 86_400);
        assert_eq!(set.ingest_source(), crate::ingestion::IngestSource::Polling);
        let limiter = set.send_rate_limiter();
        assert_eq!(limiter.per_chat_per_minute, 5);
        assert!(limiter.check(-1, 1_000_000).is_ok());
        let media = set.media_options(Some("hello"), None).unwrap();
        assert!(media.disable_notification);
        assert_eq!(set.token_env_name(), crate::model::TOKEN_ENV);
        assert_eq!(set.local_hour(0), 4);
        assert!(!set.schedule_send_allowed(23));
        assert!(set.schedule_send_allowed(12));
    }

    #[test]
    fn schedule_templates_validate_in_existing_engine() {
        let mut set = OptionSet::from_preset("analytics_digest").unwrap();
        set.set("schedules.announcement_enabled", OptionValue::Bool(true)).unwrap();
        set.set(
            "schedules.announcement_text",
            OptionValue::Text("Weekly community update".into()),
        )
        .unwrap();
        set.set(
            "schedules.announcement_weekday",
            OptionValue::Text("monday".into()),
        )
        .unwrap();
        let rules = set.schedule_templates(-100123, 1_700_000_000);
        assert_eq!(rules.len(), 3);
        assert!(rules.iter().all(|rule| rule.validate().is_ok()));
        assert!(matches!(
            rules[0].recurrence,
            crate::schedule::Recurrence::Weekly { weekday_utc: 1, .. }
        ));
        assert!(set.pin_rule(-100123, 42, 1_700_000_000).is_err());
        set.set("schedules.pin_enabled", OptionValue::Bool(true)).unwrap();
        assert!(set.pin_rule(-100123, 42, 1_700_000_000).is_ok());
        assert_eq!(set.effective_send_interval_secs(), 3600);
    }

    #[test]
    fn reporting_decisions_and_cross_field_rules() {
        let set = OptionSet::defaults();
        assert!(set.flag_decision(crate::reporting::FLAG_THRESHOLD));
        assert!(!set.flag_decision(0));
        assert!(set.evidence_text_allowed("short"));
        let mut set = set;
        assert!(set.set("automation.webhook_enabled", OptionValue::Bool(true)).is_err());
        set.set_many(&[
            ("automation.polling_enabled", OptionValue::Bool(false)),
            ("automation.webhook_enabled", OptionValue::Bool(true)),
        ])
        .unwrap();
        assert_eq!(set.ingest_source(), crate::ingestion::IngestSource::Webhook);
        assert!(set
            .set("moderation.backoff_base_secs", OptionValue::Int(120))
            .is_err());
    }

    #[test]
    fn cross_field_valid_set_survives_json_roundtrip_and_overlay() {
        // Webhook mode is a valid end state reached via set_many; the
        // stored form must reload even though applying the diff one
        // value at a time passes through "neither source enabled".
        let mut set = OptionSet::defaults();
        set.set_many(&[
            ("automation.polling_enabled", OptionValue::Bool(false)),
            ("automation.webhook_enabled", OptionValue::Bool(true)),
            ("moderation.backoff_base_secs", OptionValue::Int(120)),
            ("moderation.backoff_cap_secs", OptionValue::Int(120)),
        ])
        .unwrap();
        let back = OptionSet::from_json(&set.to_json()).unwrap();
        assert_eq!(back, set);
        let mut merged = OptionSet::defaults();
        merged.merge_overlay(&set).unwrap();
        assert_eq!(merged, set);
    }

    #[test]
    fn option_ranges_end_at_their_hard_caps() {
        // No accepted value may sit above the cap its getter
        // enforces (accepted-but-dead values lied in the UI).
        for (id, hard_cap) in [
            ("analytics.retention_days", crate::analytics::DAILY_RETENTION_DAYS),
            ("analytics.member_history_max", crate::analytics::MAX_MEMBER_HISTORY as i64),
            ("analytics.tracked_polls_max", crate::analytics::MAX_TRACKED_POLLS as i64),
            ("analytics.trend_window_days", crate::analytics::DAILY_RETENTION_DAYS),
            ("reporting.flag_threshold", 100),
            ("automation.flood_limit_per_minute", 512),
            ("moderation.flood_messages_per_minute", 512),
            ("moderation.duplicate_text_threshold", 512),
        ] {
            assert_eq!(spec(id).unwrap().max, Some(hard_cap), "{id}");
            let mut set = OptionSet::defaults();
            assert!(
                set.set(id, OptionValue::Int(hard_cap + 1)).is_err(),
                "{id} accepted a dead value above its hard cap"
            );
            assert!(set.set(id, OptionValue::Int(hard_cap)).is_ok(), "{id} at cap");
        }
    }

    #[test]
    fn local_hour_keeps_sub_hour_timezone_offsets() {
        // Kabul is UTC+4:30 (the 270-minute default).
        let set = OptionSet::defaults();
        assert_eq!(set.local_hour(0), 4, "00:00 UTC is 04:30 local");
        assert_eq!(set.local_hour_at(0, 29), 4);
        assert_eq!(set.local_hour_at(0, 30), 5, "00:30 UTC is 05:00 local");
        assert_eq!(set.local_hour_at(0, 45), 5);
        assert_eq!(set.local_minutes_of_day(45), 5 * 60 + 15);
        assert_eq!(set.local_hour_at(23, 45), 4, "wraps past midnight");
        // A negative sub-hour offset borrows from the previous hour.
        let mut set = OptionSet::defaults();
        set.set("analytics.timezone_offset_minutes", OptionValue::Int(-90)).unwrap();
        assert_eq!(set.local_hour_at(0, 15), 22, "00:15 UTC is 22:45 local");
        assert_eq!(set.local_hour_at(1, 30), 0);
    }
}
