//! User preset manager (templates/perf round, 2026-12-14).
//!
//! A preset bundles the reusable choices a creator repeats:
//! export preset (reels/youtube/...), loudness preset
//! (streaming/podcast/broadcast), a validated `real_effects`
//! list, and an optional decorate spec (titles/subtitles).
//! Stored as one JSON file (format `ali-studio-presets` v1) the
//! owner can copy between machines. Saving validates every part
//! (unknown export/loudness preset or bad effect refuses
//! `input`/`unsupported` before anything is written); applying a
//! preset merges it into a shape spec JSON (`real_effects`,
//! `real_decorate`, `preset`, `loudness_preset`) without touching
//! the caller's media fields.

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const PRESETS_FORMAT: &str = "ali-studio-presets";
pub const PRESETS_VERSION: u32 = 1;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UserPreset {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub export_preset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loudness_preset: Option<String>,
    /// Validated RealEffect JSON objects (same shape as specs).
    #[serde(default)]
    pub effects: Vec<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decorate: Option<serde_json::Value>,
    #[serde(default)]
    pub note: String,
}

impl UserPreset {
    pub fn validate(&self) -> Result<()> {
        // Names are lookup keys: no padding (a padded name would
        // never match a trimmed query and could duplicate another
        // preset), no control characters (log/terminal injection),
        // bounded length. Notes are bounded free text.
        if self.name.trim().is_empty()
            || self.name != self.name.trim()
            || self.name.chars().count() > 200
            || self.name.chars().any(|c| c.is_control())
        {
            return Err(DriverError::Input(
                "preset name must be 1..=200 chars, unpadded, no control characters".into()));
        }
        if self.note.chars().count() > 2000
            || self.note.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
        {
            return Err(DriverError::Input(
                "preset note must be at most 2000 chars without control characters".into()));
        }
        if self.effects.len() > 256 {
            return Err(DriverError::Input(format!(
                "preset {:?}: {} effects, cap is 256", self.name, self.effects.len())));
        }
        if let Some(p) = &self.export_preset {
            crate::tools::export::lookup_preset(p)?;
        }
        if let Some(l) = &self.loudness_preset {
            crate::color_audio::LoudnessPreset::parse(l)
                .map_err(|e| DriverError::Input(e.to_string()))?;
        }
        if !self.effects.is_empty() {
            let effects: Vec<crate::rust_form::real_render::RealEffect> =
                serde_json::from_value(serde_json::Value::Array(self.effects.clone()))
                    .map_err(|e| DriverError::Input(format!(
                        "preset {:?}: bad effects: {e}", self.name)))?;
            // Same validation the renderer runs (planned hint large,
            // dims given so zoompan presets validate too).
            crate::rust_form::real_render::effect_chains_dims(
                &effects, 60_000, Some((1080, 1920)))?;
        }
        if let Some(d) = &self.decorate {
            if !d.is_object() {
                return Err(DriverError::Input(format!(
                    "preset {:?}: decorate must be a JSON object", self.name)));
            }
            // Unknown decorate keys are typos that would otherwise
            // be silently dropped by serde.
            const DECORATE_KEYS: &[&str] = &[
                "source_path", "output_path", "work_dir", "titles",
                "watermark", "subtitles", "stabilize", "speed_ramp", "loudnorm",
            ];
            if let Some(o) = d.as_object() {
                for key in o.keys() {
                    if !DECORATE_KEYS.contains(&key.as_str()) {
                        return Err(DriverError::Input(format!(
                            "preset {:?}: unknown decorate key {key:?} (expected one of {})",
                            self.name, DECORATE_KEYS.join("|"))));
                    }
                }
            }
            // Parse as a DecorateSpec so bad shapes refuse at save
            // time; source/output are filled at apply/render time.
            let mut probe = d.clone();
            if let Some(o) = probe.as_object_mut() {
                o.entry("source_path").or_insert_with(|| serde_json::json!(""));
                o.entry("output_path").or_insert_with(|| serde_json::json!(""));
            }
            let _: crate::decorate::DecorateSpec =
                serde_json::from_value(probe).map_err(|e| {
                    DriverError::Input(format!(
                        "preset {:?}: bad decorate spec: {e}", self.name))
                })?;
        }
        Ok(())
    }

    /// Merge into a shape spec: preset fields win for
    /// effects/decorate/preset/loudness, caller media fields
    /// (source_path, real_clips, ...) are untouched.
    pub fn apply_to_spec(&self, spec: &mut serde_json::Value) -> Result<()> {
        self.validate()?;
        let obj = spec.as_object_mut().ok_or_else(|| {
            DriverError::Input("spec to apply preset to must be a JSON object".into())
        })?;
        if !self.effects.is_empty() {
            obj.insert("real_effects".into(),
                serde_json::Value::Array(self.effects.clone()));
        }
        if let Some(d) = &self.decorate {
            obj.insert("real_decorate".into(), d.clone());
        }
        if let Some(p) = &self.export_preset {
            obj.insert("preset".into(), serde_json::json!(p));
        }
        if let Some(l) = &self.loudness_preset {
            obj.insert("loudness_preset".into(), serde_json::json!(l));
        }
        obj.insert("_applied_preset".into(), serde_json::json!(self.name));
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresetStore {
    pub format: String,
    pub version: u32,
    #[serde(default)]
    pub presets: Vec<UserPreset>,
}

impl Default for PresetStore {
    fn default() -> Self {
        Self { format: PRESETS_FORMAT.into(), version: PRESETS_VERSION, presets: Vec::new() }
    }
}

impl PresetStore {
    pub fn validate(&self) -> Result<()> {
        if self.format != PRESETS_FORMAT {
            return Err(DriverError::Input(format!(
                "not an Ali Studio preset file: format {:?} (expected {PRESETS_FORMAT:?})",
                self.format)));
        }
        if self.version == 0 || self.version > PRESETS_VERSION {
            return Err(DriverError::Input(format!(
                "preset file version {} not readable by this build (1..={PRESETS_VERSION})",
                self.version)));
        }
        if self.presets.len() > 10_000 {
            return Err(DriverError::Input(format!(
                "preset file holds {} presets, cap is 10000", self.presets.len())));
        }
        let mut seen = std::collections::BTreeSet::new();
        for p in &self.presets {
            if !seen.insert(p.name.to_ascii_lowercase()) {
                return Err(DriverError::Input(format!(
                    "duplicate preset name {:?}", p.name)));
            }
            p.validate()?;
        }
        Ok(())
    }

    pub fn load(path: &Path) -> Result<Self> {
        let text = crate::driver_common::read_text_capped(
            path,
            crate::driver_common::CAP_SPEC_JSON,
            "presets",
        )?;
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let mut store: PresetStore = serde_json::from_str(text).map_err(|e| {
            DriverError::Input(format!("invalid preset file {}: {e}", path.display()))
        })?;
        // Older files may carry padded names; normalise before
        // validation so duplicates are judged on the real key.
        for preset in &mut store.presets {
            preset.name = preset.name.trim().to_string();
        }
        store.validate()?;
        Ok(store)
    }

    pub fn load_or_new(path: &Path) -> Result<Self> {
        // Only a genuinely absent path means "new store". A
        // directory, broken symlink or device at the path is an
        // error, never a silent empty store that a later save
        // would clobber.
        match std::fs::symlink_metadata(path) {
            Ok(meta) if meta.file_type().is_symlink() || meta.is_file() => Self::load(path),
            Ok(_) => Err(DriverError::Input(format!(
                "preset path {} exists but is not a file", path.display()))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(DriverError::Input(format!(
                "preset path {}: {e}", path.display()))),
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        self.validate()?;
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| DriverError::Input(format!("preset serialise: {e}")))?;
        // Never write a file our own loader would refuse as over-cap.
        if text.len() as u64 > crate::driver_common::CAP_SPEC_JSON {
            return Err(DriverError::Input(format!(
                "preset file would be {} bytes, over the {} MiB load cap — refusing to save",
                text.len(),
                crate::driver_common::CAP_SPEC_JSON / (1024 * 1024))));
        }
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| DriverError::Input(format!("preset dir: {e}")))?;
            }
        }
        // Unique create_new temp: a predictable tmp name could be
        // a planted symlink (writing through it truncates the
        // target) and concurrent saves in one process collided.
        use std::io::Write;
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let tmp = PathBuf::from(format!("{}.tmp-{}-{nanos}-{}",
            path.to_string_lossy(),
            std::process::id(),
            COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        let write_result = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .and_then(|mut f| f.write_all(text.as_bytes()));
        if let Err(e) = write_result {
            let _ = std::fs::remove_file(&tmp);
            return Err(DriverError::Input(format!("preset write: {e}")));
        }
        std::fs::rename(&tmp, path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            DriverError::Input(format!("preset rename: {e}"))
        })
    }

    pub fn get(&self, name: &str) -> Result<&UserPreset> {
        let name = name.trim();
        self.presets.iter()
            .find(|p| p.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| DriverError::Input(format!(
                "no preset named {name:?} — have: {}",
                self.presets.iter().map(|p| p.name.as_str())
                    .collect::<Vec<_>>().join(", "))))
    }

    /// Insert or replace by name (explicit upsert; the CLI/GUI
    /// tell the owner when a name is replaced).
    pub fn upsert(&mut self, mut preset: UserPreset) -> Result<bool> {
        preset.name = preset.name.trim().to_string();
        preset.validate()?;
        if let Some(existing) = self.presets.iter_mut()
            .find(|p| p.name.eq_ignore_ascii_case(&preset.name))
        {
            *existing = preset;
            Ok(true)
        } else {
            self.presets.push(preset);
            Ok(false)
        }
    }

    pub fn delete(&mut self, name: &str) -> Result<()> {
        let name = name.trim();
        let before = self.presets.len();
        self.presets.retain(|p| !p.name.eq_ignore_ascii_case(name));
        if self.presets.len() == before {
            return Err(DriverError::Input(format!("no preset named {name:?}")));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preset() -> UserPreset {
        UserPreset {
            name: "Warm Reel".into(),
            export_preset: Some("reels".into()),
            loudness_preset: Some("podcast".into()),
            effects: vec![serde_json::json!(
                {"kind": "eq", "brightness": 0.05, "saturation": 1.2})],
            decorate: None,
            note: String::new(),
        }
    }

    #[test]
    fn store_round_trip_apply_and_validation() {
        let dir = std::env::temp_dir()
            .join(format!("ali-presets-{}", std::process::id()));
        let path = dir.join("presets.json");
        let mut store = PresetStore::default();
        assert!(!store.upsert(preset()).unwrap());
        assert!(store.upsert(preset()).unwrap()); // replace, reported
        store.save(&path).unwrap();
        let back = PresetStore::load(&path).unwrap();
        let mut spec = serde_json::json!({"source_path": "a.mp4"});
        back.get("warm reel").unwrap().apply_to_spec(&mut spec).unwrap();
        assert_eq!(spec["preset"], "reels");
        assert_eq!(spec["source_path"], "a.mp4");
        assert_eq!(spec["real_effects"][0]["kind"], "eq");
        // Bad parts refuse before saving.
        let mut bad = preset();
        bad.export_preset = Some("prores".into());
        assert!(bad.validate().is_err());
        let mut bad2 = preset();
        bad2.effects = vec![serde_json::json!({"kind": "sparkle"})];
        assert!(bad2.validate().is_err());
        let mut store2 = back.clone();
        store2.delete("Warm Reel").unwrap();
        assert!(store2.delete("Warm Reel").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
