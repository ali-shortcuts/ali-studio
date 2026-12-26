//! User settings (i18n/theme round, 2026-12-15).
//!
//! One JSON file, `~/.ali-studio/settings.json`
//! (`%USERPROFILE%\.ali-studio\settings.json` on Windows;
//! `ALI_STUDIO_SETTINGS` overrides the path for tests/CI), holding
//! the choices that belong to the person, not the project:
//! UI language (fa/en), theme (dark/light), accent colour, UI
//! scale, high-contrast palette, experimental RTL panel order,
//! hardware-encoder preference and loudness preset.
//!
//! Honesty rules: a missing file means defaults (labelled as
//! such by callers); a corrupt file or an unknown value refuses
//! `input` naming the field — never silently reset, never
//! partially applied. Saving is atomic (tmp + rename) and
//! validates first, so a bad value can never be persisted.
//! The project file (.aliproject) also snapshots language/theme
//! (project_file::UiState) so a project can carry its look; the
//! settings file stays the global default.

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const SETTINGS_FORMAT: &str = "ali-studio-settings";
pub const SETTINGS_VERSION: u32 = 1;

pub const LANGUAGES: [&str; 2] = ["fa", "en"];
pub const THEMES: [&str; 2] = ["dark", "light"];
pub const ACCENTS: [&str; 5] = ["amber", "sky", "green", "violet", "rose"];
pub const ENCODERS: [&str; 6] = ["software", "auto", "nvenc", "qsv", "amf", "videotoolbox"];
pub const LOUDNESS_PRESETS: [&str; 3] = ["streaming", "podcast", "broadcast"];
pub const UI_SCALE_MIN: f32 = 0.75;
pub const UI_SCALE_MAX: f32 = 1.75;

fn default_language() -> String {
    "fa".into()
}
fn default_theme() -> String {
    "dark".into()
}
fn default_accent() -> String {
    "amber".into()
}
fn default_ui_scale() -> f32 {
    1.0
}
fn default_encoder() -> String {
    "software".into()
}
fn default_loudness() -> String {
    "streaming".into()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    #[serde(default = "default_format")]
    pub format: String,
    #[serde(default = "default_version")]
    pub version: u32,
    /// "fa" (Persian, shaped display) or "en" (English).
    #[serde(default = "default_language")]
    pub language: String,
    /// "dark" (cinematic) or "light".
    #[serde(default = "default_theme")]
    pub theme: String,
    /// amber | sky | green | violet | rose.
    #[serde(default = "default_accent")]
    pub accent: String,
    /// egui zoom factor, 0.75..=1.75.
    #[serde(default = "default_ui_scale")]
    pub ui_scale: f32,
    /// Maximum-contrast palette (accessibility).
    #[serde(default)]
    pub high_contrast: bool,
    /// Experimental: swap media-bin / inspector sides for RTL
    /// reading order. egui has no true RTL layout; panel order
    /// only, labelled experimental in the GUI.
    #[serde(default)]
    pub rtl_panels: bool,
    /// software | auto | nvenc | qsv | amf | videotoolbox
    /// (hwaccel preference; probe-verified before use).
    #[serde(default = "default_encoder")]
    pub encoder: String,
    /// streaming (-14) | podcast (-16) | broadcast (-23) LUFS.
    #[serde(default = "default_loudness")]
    pub loudness_preset: String,
    /// Consolidation round: favourite GUI tab slugs (nav.rs
    /// catalogue), most-recently-favourited last. Slugs are
    /// validated for shape here; the UI catalogue owns the list
    /// of real slugs and ignores unknown ones when rendering.
    #[serde(default)]
    pub favourite_tabs: Vec<String>,
    /// Recently visited GUI tab slugs, most recent first.
    #[serde(default)]
    pub recent_tabs: Vec<String>,
    /// Recently opened/saved .aliproject paths, most recent
    /// first (home dashboard). Existence is checked by the UI
    /// at render time; stale entries are shown as missing,
    /// never silently dropped from the file.
    #[serde(default)]
    pub recent_projects: Vec<String>,
}

pub const MAX_FAVOURITE_TABS: usize = 50;
pub const MAX_RECENT_TABS: usize = 12;
pub const MAX_RECENT_PROJECTS: usize = 12;

fn default_format() -> String {
    SETTINGS_FORMAT.into()
}
fn default_version() -> u32 {
    SETTINGS_VERSION
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            format: default_format(),
            version: SETTINGS_VERSION,
            language: default_language(),
            theme: default_theme(),
            accent: default_accent(),
            ui_scale: default_ui_scale(),
            high_contrast: false,
            rtl_panels: false,
            encoder: default_encoder(),
            loudness_preset: default_loudness(),
            favourite_tabs: Vec::new(),
            recent_tabs: Vec::new(),
            recent_projects: Vec::new(),
        }
    }
}

impl Settings {
    pub fn validate(&self) -> Result<()> {
        if self.format != SETTINGS_FORMAT {
            return Err(DriverError::Input(format!(
                "settings: format {:?} is not {SETTINGS_FORMAT:?}",
                self.format
            )));
        }
        if self.version == 0 || self.version > SETTINGS_VERSION {
            return Err(DriverError::Input(format!(
                "settings: version {} is not readable by this build (supported: 1..={SETTINGS_VERSION})",
                self.version
            )));
        }
        check("language", &self.language, &LANGUAGES)?;
        check("theme", &self.theme, &THEMES)?;
        check("accent", &self.accent, &ACCENTS)?;
        check("encoder", &self.encoder, &ENCODERS)?;
        check("loudness_preset", &self.loudness_preset, &LOUDNESS_PRESETS)?;
        // Cross-check loudness against the real preset parser so
        // the two lists can never drift apart silently.
        crate::color_audio::LoudnessPreset::parse(&self.loudness_preset)
            .map_err(|e| DriverError::Input(format!("settings loudness_preset: {e}")))?;
        check_slugs("favourite_tabs", &self.favourite_tabs, MAX_FAVOURITE_TABS)?;
        check_slugs("recent_tabs", &self.recent_tabs, MAX_RECENT_TABS)?;
        if self.recent_projects.len() > MAX_RECENT_PROJECTS {
            return Err(DriverError::Input(format!(
                "settings: recent_projects has {} entries, max {MAX_RECENT_PROJECTS}",
                self.recent_projects.len()
            )));
        }
        for (i, path) in self.recent_projects.iter().enumerate() {
            if path.trim().is_empty() || path.trim() != path || path.len() > 4096
                || path.chars().any(|c| c.is_control())
            {
                return Err(DriverError::Input(format!(
                    "settings: recent_projects[{i}] is not a usable path"
                )));
            }
            if self.recent_projects[..i].contains(path) {
                return Err(DriverError::Input(format!(
                    "settings: recent_projects duplicates {path:?}"
                )));
            }
        }
        if !self.ui_scale.is_finite()
            || self.ui_scale < UI_SCALE_MIN
            || self.ui_scale > UI_SCALE_MAX
        {
            return Err(DriverError::Input(format!(
                "settings: ui_scale {} outside {UI_SCALE_MIN}..={UI_SCALE_MAX}",
                self.ui_scale
            )));
        }
        Ok(())
    }

    /// Set one field by name from a string value (CLI
    /// `settings-set`, GUI, MCP). Unknown key/value refuses
    /// `input` naming the accepted values; nothing is mutated
    /// on refusal.
    pub fn set_field(&mut self, key: &str, value: &str) -> Result<()> {
        let value = value.trim();
        let mut next = self.clone();
        match key {
            "language" => next.language = value.into(),
            "theme" => next.theme = value.into(),
            "accent" => next.accent = value.into(),
            "encoder" => next.encoder = value.into(),
            "loudness_preset" | "loudness" => next.loudness_preset = value.into(),
            "ui_scale" | "scale" => {
                next.ui_scale = value.parse::<f32>().map_err(|_| {
                    DriverError::Input(format!(
                        "settings: ui_scale {value:?} is not a number"
                    ))
                })?;
            }
            "favourite_tabs" | "favourites" => {
                next.favourite_tabs = parse_slug_list(value)
            }
            "recent_tabs" => next.recent_tabs = parse_slug_list(value),
            "recent_projects" => {
                next.recent_projects = value
                    .split(';')
                    .map(|p| p.trim().to_string())
                    .filter(|p| !p.is_empty())
                    .collect()
            }
            "high_contrast" => next.high_contrast = parse_bool(key, value)?,
            "rtl_panels" | "rtl" => next.rtl_panels = parse_bool(key, value)?,
            _ => {
                return Err(DriverError::Input(format!(
                    "settings: unknown key {key:?} (language, theme, accent, \
                     ui_scale, high_contrast, rtl_panels, encoder, loudness_preset, \
                     favourite_tabs, recent_tabs, recent_projects)"
                )))
            }
        }
        next.validate()?;
        *self = next;
        Ok(())
    }

    /// Record a tab visit: move slug to the front of
    /// recent_tabs, capped. Invalid slug refuses, no mutation.
    pub fn touch_recent_tab(&mut self, slug: &str) -> Result<()> {
        check_slug("recent_tabs", slug)?;
        self.recent_tabs.retain(|s| s != slug);
        self.recent_tabs.insert(0, slug.to_string());
        self.recent_tabs.truncate(MAX_RECENT_TABS);
        Ok(())
    }

    /// Toggle a favourite tab slug; returns the new state
    /// (true = now a favourite). Invalid slug refuses.
    pub fn toggle_favourite_tab(&mut self, slug: &str) -> Result<bool> {
        check_slug("favourite_tabs", slug)?;
        if let Some(pos) = self.favourite_tabs.iter().position(|s| s == slug) {
            self.favourite_tabs.remove(pos);
            Ok(false)
        } else {
            if self.favourite_tabs.len() >= MAX_FAVOURITE_TABS {
                return Err(DriverError::Input(format!(
                    "settings: favourite_tabs already at max {MAX_FAVOURITE_TABS}"
                )));
            }
            self.favourite_tabs.push(slug.to_string());
            Ok(true)
        }
    }

    pub fn is_favourite_tab(&self, slug: &str) -> bool {
        self.favourite_tabs.iter().any(|s| s == slug)
    }

    /// Record a project path at the front of recent_projects.
    pub fn touch_recent_project(&mut self, path: &str) -> Result<()> {
        let path = path.trim();
        if path.is_empty() || path.len() > 4096
            || path.chars().any(|c| c.is_control())
        {
            return Err(DriverError::Input(
                "settings: recent project path is empty or unusable".into(),
            ));
        }
        self.recent_projects.retain(|p| p != path);
        self.recent_projects.insert(0, path.to_string());
        self.recent_projects.truncate(MAX_RECENT_PROJECTS);
        Ok(())
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".into())
    }
}

fn check(field: &str, value: &str, allowed: &[&str]) -> Result<()> {
    if allowed.contains(&value) {
        Ok(())
    } else {
        Err(DriverError::Input(format!(
            "settings: {field} {value:?} not one of {}",
            allowed.join("|")
        )))
    }
}

fn check_slug(field: &str, slug: &str) -> Result<()> {
    let ok = !slug.is_empty()
        && slug.len() <= 40
        && slug.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !slug.starts_with('-')
        && !slug.ends_with('-');
    if ok {
        Ok(())
    } else {
        Err(DriverError::Input(format!(
            "settings: {field} slug {slug:?} must be lowercase ascii letters/digits/hyphens"
        )))
    }
}

fn check_slugs(field: &str, slugs: &[String], max: usize) -> Result<()> {
    if slugs.len() > max {
        return Err(DriverError::Input(format!(
            "settings: {field} has {} entries, max {max}",
            slugs.len()
        )));
    }
    for (i, slug) in slugs.iter().enumerate() {
        check_slug(field, slug)?;
        if slugs[..i].contains(slug) {
            return Err(DriverError::Input(format!(
                "settings: {field} duplicates {slug:?}"
            )));
        }
    }
    Ok(())
}

fn parse_slug_list(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn parse_bool(key: &str, value: &str) -> Result<bool> {
    match value.to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Ok(true),
        "false" | "0" | "no" | "off" => Ok(false),
        _ => Err(DriverError::Input(format!(
            "settings: {key} {value:?} is not true/false"
        ))),
    }
}

/// `~/.ali-studio/settings.json` (USERPROFILE on Windows).
/// `ALI_STUDIO_SETTINGS` overrides (tests, CI, portable use).
pub fn settings_path() -> PathBuf {
    if let Ok(p) = std::env::var("ALI_STUDIO_SETTINGS") {
        if !p.trim().is_empty() {
            return PathBuf::from(p.trim());
        }
    }
    let home = ["HOME", "USERPROFILE"]
        .iter()
        .filter_map(|k| std::env::var_os(k))
        .map(PathBuf::from)
        .find(|p| !p.as_os_str().is_empty() && !p.to_string_lossy().trim().is_empty())
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".ali-studio").join("settings.json")
}

/// Load settings. Missing file -> (defaults, false) so callers
/// can label "defaults, no settings file yet". Corrupt/invalid
/// file refuses `input`; the file is never rewritten on load.
pub fn load_settings(path: &Path) -> Result<(Settings, bool)> {
    match std::fs::metadata(path) {
        Ok(m) if m.is_file() => {}
        Ok(_) => {
            return Err(DriverError::Input(format!(
                "settings: {} exists but is not a file",
                path.display()
            )));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // A broken symlink still occupies the path: that is a
            // broken settings file, not "no settings yet".
            if std::fs::symlink_metadata(path).is_ok() {
                return Err(DriverError::Input(format!(
                    "settings: {} is a broken symlink",
                    path.display()
                )));
            }
            return Ok((Settings::default(), false));
        }
        Err(e) => {
            return Err(DriverError::Input(format!(
                "settings: cannot stat {}: {e}",
                path.display()
            )));
        }
    }
    let text = crate::driver_common::read_text_capped(
        path,
        crate::driver_common::CAP_SMALL_JSON,
        "settings",
    )?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let settings: Settings = serde_json::from_str(text).map_err(|e| {
        DriverError::Input(format!("settings: {} is not valid JSON: {e}", path.display()))
    })?;
    settings.validate()?;
    Ok((settings, true))
}

/// Validate, then atomically write (tmp + rename, parent dirs
/// created). A refused value writes nothing.
pub fn save_settings(path: &Path, settings: &Settings) -> Result<()> {
    settings.validate()?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| {
                DriverError::Input(format!(
                    "settings: cannot create {}: {e}",
                    parent.display()
                ))
            })?;
        }
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = PathBuf::from(format!(
        "{}.tmp-{}-{nanos}",
        path.to_string_lossy(),
        std::process::id()
    ));
    let write_tmp = |tmp: &Path| -> std::io::Result<()> {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(tmp)?;
        f.write_all((settings.to_json() + "\n").as_bytes())
    };
    write_tmp(&tmp).map_err(|e| {
        DriverError::Input(format!("settings: cannot write {}: {e}", tmp.display()))
    })?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        DriverError::Input(format!(
            "settings: cannot rename {} -> {}: {e}",
            tmp.display(),
            path.display()
        ))
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("ali-studio-settings-{name}-{}.json", std::process::id()))
    }

    #[test]
    fn defaults_are_valid_and_round_trip() {
        let s = Settings::default();
        s.validate().unwrap();
        assert_eq!(s.language, "fa");
        assert_eq!(s.theme, "dark");
        let path = tmp("roundtrip");
        let _ = std::fs::remove_file(&path);
        // Missing file -> defaults, labelled not-loaded.
        let (loaded, existed) = load_settings(&path).unwrap();
        assert!(!existed);
        assert_eq!(loaded, s);
        let mut changed = s.clone();
        changed.set_field("language", "en").unwrap();
        changed.set_field("theme", "light").unwrap();
        changed.set_field("accent", "violet").unwrap();
        changed.set_field("ui_scale", "1.25").unwrap();
        changed.set_field("high_contrast", "true").unwrap();
        changed.set_field("rtl_panels", "on").unwrap();
        changed.set_field("encoder", "auto").unwrap();
        changed.set_field("loudness", "podcast").unwrap();
        save_settings(&path, &changed).unwrap();
        let (loaded, existed) = load_settings(&path).unwrap();
        assert!(existed);
        assert_eq!(loaded, changed);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn bad_values_refuse_and_never_mutate() {
        let mut s = Settings::default();
        for (k, v) in [
            ("language", "de"),
            ("theme", "sepia"),
            ("accent", "pink"),
            ("encoder", "cuda"),
            ("loudness_preset", "loud"),
            ("ui_scale", "3"),
            ("ui_scale", "big"),
            ("high_contrast", "maybe"),
            ("nope", "x"),
        ] {
            assert!(s.set_field(k, v).is_err(), "{k}={v} must refuse");
            assert_eq!(s, Settings::default(), "refusal mutated settings");
        }
    }

    #[test]
    fn corrupt_file_refuses_instead_of_resetting() {
        let path = tmp("corrupt");
        std::fs::write(&path, "{not json").unwrap();
        assert!(load_settings(&path).is_err());
        std::fs::write(&path, r#"{"language":"xx"}"#).unwrap();
        assert!(load_settings(&path).is_err());
        std::fs::write(&path, r#"{"format":"other"}"#).unwrap();
        assert!(load_settings(&path).is_err());
        // Partial file: missing fields take defaults.
        std::fs::write(&path, r#"{"language":"en"}"#).unwrap();
        let (s, existed) = load_settings(&path).unwrap();
        assert!(existed);
        assert_eq!(s.language, "en");
        assert_eq!(s.theme, "dark");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn favourites_recent_tabs_and_projects() {
        let mut s = Settings::default();
        assert!(s.toggle_favourite_tab("grade").unwrap());
        assert!(s.is_favourite_tab("grade"));
        assert!(!s.toggle_favourite_tab("grade").unwrap());
        assert!(s.toggle_favourite_tab("Bad Slug").is_err());
        s.touch_recent_tab("grade").unwrap();
        s.touch_recent_tab("audio").unwrap();
        s.touch_recent_tab("grade").unwrap();
        assert_eq!(s.recent_tabs, vec!["grade", "audio"]);
        for i in 0..20 {
            s.touch_recent_tab(&format!("tab-{i}")).unwrap();
        }
        assert_eq!(s.recent_tabs.len(), MAX_RECENT_TABS);
        assert_eq!(s.recent_tabs[0], "tab-19");
        s.touch_recent_project("/tmp/a.aliproject").unwrap();
        s.touch_recent_project("/tmp/b.aliproject").unwrap();
        s.touch_recent_project("/tmp/a.aliproject").unwrap();
        assert_eq!(s.recent_projects[0], "/tmp/a.aliproject");
        assert!(s.touch_recent_project("  ").is_err());
        s.set_field("favourite_tabs", "grade, audio").unwrap();
        assert_eq!(s.favourite_tabs, vec!["grade", "audio"]);
        assert!(s.set_field("favourite_tabs", "grade,grade").is_err());
        assert_eq!(s.favourite_tabs, vec!["grade", "audio"]);
        s.validate().unwrap();
        // Old settings files without the new fields still load.
        let path = tmp("navfields");
        std::fs::write(&path, r#"{"language":"en"}"#).unwrap();
        let (loaded, _) = load_settings(&path).unwrap();
        assert!(loaded.favourite_tabs.is_empty());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn path_override_and_home_layout() {
        std::env::set_var("ALI_STUDIO_SETTINGS", "/tmp/ali-studio-test-settings.json");
        assert_eq!(settings_path(), PathBuf::from("/tmp/ali-studio-test-settings.json"));
        std::env::remove_var("ALI_STUDIO_SETTINGS");
        let p = settings_path();
        assert!(p.ends_with(".ali-studio/settings.json"), "{}", p.display());
    }
}
