//! User plugins (plugin/MCP round, 2026-12-15).
//!
//! A plugin is a JSON manifest plus an external command — the same
//! "shape" idea as the rust_form tools, but user-supplied:
//!
//! ```json
//! {
//!   "format": "ali-studio-plugin", "version": 1,
//!   "name": "probe-json", "display_name": "Probe JSON",
//!   "plugin_version": "0.1",
//!   "description": "ffprobe format JSON for one file",
//!   "command": ["ffprobe", "-v", "quiet", "-print_format", "json",
//!               "-show_format", "{input}"],
//!   "args": [{"name": "input", "label": "Input file",
//!             "required": true, "kind": "file"}],
//!   "timeout_s": 60,
//!   "consent_note": "Runs ffprobe on the file you pick."
//! }
//! ```
//!
//! Discovery: `~/.ali-studio/plugins/` (`ALI_STUDIO_PLUGINS`
//! overrides) — `*.aliplugin.json` files and subdirectories
//! containing `plugin.json`. Invalid manifests are reported by
//! name, never silently skipped or half-loaded.
//!
//! Security model, labelled honestly — this is **not** an OS
//! sandbox. What is enforced:
//! * argv-only execution, **no shell** (no pipes/globbing/injection
//!   through argument values; `{arg}` placeholders substitute whole
//!   argv elements, `{plugin_dir}` the manifest directory).
//! * Explicit consent per run: `run_plugin` refuses unless the
//!   caller passes `consent: true` after showing the consent
//!   prompt data (exact resolved argv + timeout + note).
//! * Timeout (manifest `timeout_s`, 1..=3600, default 60) with
//!   kill; stdout/stderr capped at 1 MiB each (truncation labelled).
//! * Minimal environment (`PATH`, `HOME`/`USERPROFILE`,
//!   `ALI_STUDIO_PLUGIN=1`), stdin = one JSON object
//!   `{"plugin": name, "args": {...}}`, cwd = plugin directory.
//! What is NOT enforced: filesystem/network isolation. A plugin
//! runs with your user rights — only install plugins you trust,
//! exactly like any other program.

use crate::VideoError;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const PLUGIN_FORMAT: &str = "ali-studio-plugin";
pub const PLUGIN_VERSION: u32 = 1;
const MAX_OUTPUT_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginArg {
    pub name: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub required: bool,
    /// "file" | "text" | "number" — GUI hint only.
    #[serde(default = "default_arg_kind")]
    pub kind: String,
    #[serde(default)]
    pub default: Option<String>,
}

fn default_arg_kind() -> String {
    "text".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginManifest {
    pub format: String,
    pub version: u32,
    pub name: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub plugin_version: String,
    #[serde(default)]
    pub description: String,
    /// argv template; `{plugin_dir}` and `{arg_name}` placeholders.
    pub command: Vec<String>,
    #[serde(default)]
    pub args: Vec<PluginArg>,
    #[serde(default = "default_timeout")]
    pub timeout_s: u64,
    #[serde(default)]
    pub consent_note: String,
    /// Directory the manifest was loaded from (not in the file).
    #[serde(skip)]
    pub dir: PathBuf,
    /// Manifest file path (not in the file).
    #[serde(skip)]
    pub manifest_path: PathBuf,
}

fn default_timeout() -> u64 {
    60
}

fn slug_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

impl PluginManifest {
    pub fn validate(&self) -> Result<(), VideoError> {
        if self.format != PLUGIN_FORMAT {
            return Err(VideoError::InvalidInput(format!(
                "plugin manifest format {:?} (expected {PLUGIN_FORMAT:?})",
                self.format
            )));
        }
        if self.version == 0 || self.version > PLUGIN_VERSION {
            return Err(VideoError::InvalidInput(format!(
                "plugin {} version {} not readable (supported 1..={PLUGIN_VERSION})",
                self.name, self.version
            )));
        }
        if !slug_ok(&self.name) {
            return Err(VideoError::InvalidInput(format!(
                "plugin name {:?} must be a slug [a-z0-9-_], max 64 chars",
                self.name
            )));
        }
        if self.command.len() > 64
            || self.command.iter().any(|c| c.len() > 8192)
            || self.args.len() > 64
        {
            return Err(VideoError::InvalidInput(format!(
                "plugin {} command/args over parser caps (64 elements, 8 KiB each, 64 args)",
                self.name
            )));
        }
        if self.command.first().map(|c| c.contains('{')).unwrap_or(false) {
            return Err(VideoError::InvalidInput(format!(
                "plugin {} command[0] must be a literal program, no placeholders",
                self.name
            )));
        }
        if self.command.is_empty() || self.command.iter().any(|c| c.trim().is_empty()) {
            return Err(VideoError::InvalidInput(format!(
                "plugin {} command must be a non-empty argv array",
                self.name
            )));
        }
        if !(1..=3600).contains(&self.timeout_s) {
            return Err(VideoError::InvalidInput(format!(
                "plugin {} timeout_s {} out of range 1..=3600",
                self.name, self.timeout_s
            )));
        }
        let mut seen = std::collections::BTreeSet::new();
        for a in &self.args {
            if !slug_ok(&a.name) || a.name == "plugin_dir" {
                return Err(VideoError::InvalidInput(format!(
                    "plugin {} arg name {:?} invalid (slug, not plugin_dir)",
                    self.name, a.name
                )));
            }
            if !seen.insert(a.name.clone()) {
                return Err(VideoError::InvalidInput(format!(
                    "plugin {} duplicate arg {:?}",
                    self.name, a.name
                )));
            }
            if !matches!(a.kind.as_str(), "file" | "text" | "number") {
                return Err(VideoError::InvalidInput(format!(
                    "plugin {} arg {} kind {:?} (file|text|number)",
                    self.name, a.name, a.kind
                )));
            }
        }
        Ok(())
    }

    pub fn load(path: &Path) -> Result<Self, VideoError> {
        let text = crate::driver_common::read_text_capped(
            path,
            crate::driver_common::CAP_SMALL_JSON,
            "plugin manifest",
        )
        .map_err(|e| VideoError::InvalidInput(e.message()))?;
        let mut m: PluginManifest = serde_json::from_str(&text).map_err(|e| {
            VideoError::InvalidInput(format!("invalid plugin manifest {}: {e}", path.display()))
        })?;
        m.manifest_path = path.to_path_buf();
        m.dir = path
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        m.validate()
            .map_err(|e| VideoError::InvalidInput(format!("{}: {e}", path.display())))?;
        Ok(m)
    }

    /// Resolve the argv template against caller values. Missing
    /// required args and unknown placeholders refuse `input`.
    pub fn resolve_argv(
        &self,
        values: &BTreeMap<String, String>,
    ) -> Result<Vec<String>, VideoError> {
        for a in &self.args {
            if a.required && !values.contains_key(&a.name) && a.default.is_none() {
                return Err(VideoError::InvalidInput(format!(
                    "plugin {} needs arg {:?} ({})",
                    self.name,
                    a.name,
                    if a.label.is_empty() { &a.name } else { &a.label }
                )));
            }
        }
        let mut out = Vec::new();
        for element in &self.command {
            // Single-pass substitution over the TEMPLATE only:
            // substituted values are never rescanned, so a value
            // like "{input}" cannot re-expand (or loop forever
            // when it names itself) — hardening round.
            let mut s = String::new();
            let mut rest = element.as_str();
            loop {
                let Some(open) = rest.find('{') else {
                    s.push_str(rest);
                    break;
                };
                s.push_str(&rest[..open]);
                let after = &rest[open..];
                let Some(close_rel) = after.find('}') else {
                    return Err(VideoError::InvalidInput(format!(
                        "plugin {} command element {element:?} has unclosed placeholder",
                        self.name
                    )));
                };
                let key = &after[1..close_rel];
                let replacement = if key == "plugin_dir" {
                    self.dir.to_string_lossy().into_owned()
                } else if let Some(v) = values.get(key) {
                    // File args are made absolute (plugin cwd is
                    // the plugin dir, not the caller's cwd); the
                    // consent prompt shows the absolute path.
                    let is_file = self.args.iter()
                        .any(|a| a.name == key && a.kind == "file");
                    if is_file {
                        // Refuse non-existent file args instead of
                        // passing the raw value (option injection
                        // like "-show_format" through a file arg).
                        match std::fs::canonicalize(v) {
                            Ok(abs) => abs.to_string_lossy().into_owned(),
                            Err(_) => {
                                return Err(VideoError::InvalidInput(format!(
                                    "plugin {} file arg {key}={v:?} does not exist",
                                    self.name
                                )))
                            }
                        }
                    } else {
                        v.clone()
                    }
                } else if let Some(d) = self
                    .args
                    .iter()
                    .find(|a| a.name == key)
                    .and_then(|a| a.default.clone())
                {
                    d
                } else {
                    return Err(VideoError::InvalidInput(format!(
                        "plugin {} command placeholder {{{key}}} has no value (declare it in args)",
                        self.name
                    )));
                };
                if replacement.len() > 64 * 1024 {
                    return Err(VideoError::InvalidInput(format!(
                        "plugin {} arg value over 64 KiB cap",
                        self.name
                    )));
                }
                s.push_str(&replacement);
                rest = &after[close_rel + 1..];
            }
            out.push(s);
        }
        Ok(out)
    }

    /// Data the UI/CLI must show before asking for consent.
    pub fn consent_prompt(
        &self,
        values: &BTreeMap<String, String>,
    ) -> Result<serde_json::Value, VideoError> {
        Ok(serde_json::json!({
            "plugin": self.name,
            "display_name": self.display_name,
            "plugin_version": self.plugin_version,
            "description": self.description,
            "argv": self.resolve_argv(values)?,
            "timeout_s": self.timeout_s,
            "consent_note": self.consent_note,
            "warning": "This runs an external program with your user rights. Ali Studio enforces argv-only (no shell), timeout and output caps, but NOT filesystem/network isolation. Only run plugins you trust.",
        }))
    }
}

/// `~/.ali-studio/plugins` (`ALI_STUDIO_PLUGINS` overrides).
pub fn plugins_dir() -> PathBuf {
    if let Ok(p) = std::env::var("ALI_STUDIO_PLUGINS") {
        if !p.trim().is_empty() {
            return PathBuf::from(p);
        }
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".ali-studio").join("plugins")
}

#[derive(Debug, Clone, Serialize)]
pub struct PluginDiscovery {
    pub dir: String,
    pub dir_exists: bool,
    pub plugins: Vec<PluginManifest>,
    /// (path, error) for manifests that failed validation.
    pub errors: Vec<(String, String)>,
}

/// Scan a plugin directory (non-recursive): `*.aliplugin.json`
/// files plus subdirectories containing `plugin.json`.
pub fn discover_plugins(dir: &Path) -> PluginDiscovery {
    let mut out = PluginDiscovery {
        dir: dir.display().to_string(),
        dir_exists: dir.is_dir(),
        plugins: Vec::new(),
        errors: Vec::new(),
    };
    if !out.dir_exists {
        return out;
    }
    let mut manifest_paths: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                let inner = path.join("plugin.json");
                if inner.is_file() {
                    manifest_paths.push(inner);
                }
            } else if path
                .file_name()
                .map(|n| n.to_string_lossy().ends_with(".aliplugin.json"))
                .unwrap_or(false)
            {
                manifest_paths.push(path);
            }
        }
    }
    manifest_paths.sort();
    for path in manifest_paths {
        match PluginManifest::load(&path) {
            Ok(m) => {
                if out.plugins.iter().any(|p: &PluginManifest| p.name == m.name) {
                    out.errors.push((
                        path.display().to_string(),
                        format!("duplicate plugin name {:?} (first one wins)", m.name),
                    ));
                } else {
                    out.plugins.push(m);
                }
            }
            Err(e) => out.errors.push((path.display().to_string(), e.to_string())),
        }
    }
    out.plugins.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

#[derive(Debug, Clone, Serialize)]
pub struct PluginRunResult {
    pub plugin: String,
    pub argv: Vec<String>,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
    pub duration_ms: u64,
    pub timed_out: bool,
}

/// Run a plugin. Refuses without explicit `consent: true`.
pub fn run_plugin(
    manifest: &PluginManifest,
    values: &BTreeMap<String, String>,
    consent: bool,
) -> Result<PluginRunResult, VideoError> {
    let argv = manifest.resolve_argv(values)?;
    if !consent {
        return Err(VideoError::InvalidInput(format!(
            "plugin {} run needs explicit consent after showing the consent prompt (argv: {:?})",
            manifest.name, argv
        )));
    }
    let started = Instant::now();
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..])
        .current_dir(&manifest.dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_clear();
    if let Some(p) = std::env::var_os("PATH") {
        cmd.env("PATH", p);
    }
    for key in ["HOME", "USERPROFILE", "SystemRoot", "TEMP", "TMP"] {
        if let Some(v) = std::env::var_os(key) {
            cmd.env(key, v);
        }
    }
    cmd.env("ALI_STUDIO_PLUGIN", "1");
    let mut child = cmd.spawn().map_err(|e| {
        VideoError::MissingTool(format!(
            "plugin {} cannot start {:?}: {e}",
            manifest.name, argv[0]
        ))
    })?;
    // Drain stdout/stderr on threads so a chatty plugin cannot
    // deadlock on a full pipe; keep at most MAX_OUTPUT_BYTES.
    // Results via channel so the join can be BOUNDED: a grandchild
    // inheriting the pipes must not hang run_plugin past timeout.
    let drain = |pipe: Option<Box<dyn Read + Send>>| {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut kept: Vec<u8> = Vec::new();
            let mut truncated = false;
            if let Some(mut r) = pipe {
                let mut buf = [0u8; 8192];
                loop {
                    match r.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if kept.len() < MAX_OUTPUT_BYTES {
                                let take = (MAX_OUTPUT_BYTES - kept.len()).min(n);
                                kept.extend_from_slice(&buf[..take]);
                                if take < n {
                                    truncated = true;
                                }
                            } else {
                                truncated = true;
                            }
                        }
                    }
                }
            }
            let _ = tx.send((kept, truncated));
        });
        rx
    };
    let out_thread = drain(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let err_thread = drain(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    // Stdin payload on its own thread, after drains are running:
    // a plugin that fills stdout without reading stdin must not
    // deadlock the parent on a full stdin pipe.
    if let Some(mut stdin) = child.stdin.take() {
        let payload = serde_json::json!({ "plugin": manifest.name, "args": values })
            .to_string();
        std::thread::spawn(move || {
            let _ = stdin.write_all(payload.as_bytes());
        });
    }
    let deadline = started + Duration::from_secs(manifest.timeout_s);
    let (exit_code, timed_out) = loop {
        match child.try_wait() {
            Ok(Some(status)) => break (status.code(), false),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let status = child.wait().ok();
                    break (status.and_then(|s| s.code()), true);
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                return Err(VideoError::RenderFailed(format!(
                    "plugin {} wait failed: {e}",
                    manifest.name
                )))
            }
        }
    };
    let grace = Duration::from_secs(2);
    let (stdout, stdout_truncated) = out_thread.recv_timeout(grace).unwrap_or_default();
    let (stderr, stderr_truncated) = err_thread.recv_timeout(grace).unwrap_or_default();
    Ok(PluginRunResult {
        plugin: manifest.name.clone(),
        argv,
        exit_code,
        stdout: String::from_utf8_lossy(&stdout).into_owned(),
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
        stdout_truncated,
        stderr_truncated,
        duration_ms: started.elapsed().as_millis() as u64,
        timed_out,
    })
}

/// The bundled example plugin manifest (ffprobe JSON; no script).
pub fn example_manifest() -> PluginManifest {
    PluginManifest {
        format: PLUGIN_FORMAT.to_string(),
        version: PLUGIN_VERSION,
        name: "probe-json".to_string(),
        display_name: "Probe JSON (example)".to_string(),
        plugin_version: "0.1".to_string(),
        description: "Example plugin: ffprobe format/stream JSON for one media file."
            .to_string(),
        command: [
            "ffprobe", "-v", "quiet", "-print_format", "json", "-show_format",
            "-show_streams", "{input}",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect(),
        args: vec![PluginArg {
            name: "input".to_string(),
            label: "Input file".to_string(),
            required: true,
            kind: "file".to_string(),
            default: None,
        }],
        timeout_s: 60,
        consent_note: "Runs ffprobe (read-only) on the file you pick.".to_string(),
        dir: PathBuf::new(),
        manifest_path: PathBuf::new(),
    }
}

/// Write the example plugin into `dir/probe-json.aliplugin.json`.
/// Refuses to overwrite an existing file.
pub fn write_example(dir: &Path) -> Result<PathBuf, VideoError> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join("probe-json.aliplugin.json");
    if path.exists() {
        return Err(VideoError::InvalidInput(format!(
            "{} already exists; not overwriting",
            path.display()
        )));
    }
    let text = serde_json::to_string_pretty(&example_manifest())
        .map_err(|e| VideoError::RenderFailed(format!("example manifest: {e}")))?;
    std::fs::write(&path, text)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ali-plugin-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(unix)]
    #[test]
    fn discovery_validation_and_consent() {
        let dir = temp_dir("discover");
        let path = write_example(&dir).unwrap();
        assert!(path.is_file());
        // Second write refuses overwrite.
        assert!(write_example(&dir).is_err());
        // Broken manifest is reported, not fatal.
        std::fs::write(dir.join("broken.aliplugin.json"), "{nope").unwrap();
        // Subdir plugin.json form.
        let sub = dir.join("echoer");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(
            sub.join("plugin.json"),
            r#"{"format":"ali-studio-plugin","version":1,"name":"echoer",
                "command":["echo","{text}"],
                "args":[{"name":"text","required":true}],
                "timeout_s":5}"#,
        )
        .unwrap();

        // Two-number version rule: example manifest is 0.1, never 0.1.0.
        assert_eq!(example_manifest().plugin_version, "0.1");
        let found = discover_plugins(&dir);
        assert_eq!(found.plugins.len(), 2, "{:?}", found.errors);
        assert_eq!(found.errors.len(), 1);
        let echoer = found.plugins.iter().find(|p| p.name == "echoer").unwrap();

        let mut values = BTreeMap::new();
        values.insert("text".to_string(), "hello; rm -rf /".to_string());
        // No consent -> refusal naming argv.
        let e = run_plugin(echoer, &values, false).unwrap_err();
        assert!(e.to_string().contains("consent"), "{e}");
        // Consent prompt carries exact argv (value stays one element:
        // no shell, so the semicolon is inert text).
        let prompt = echoer.consent_prompt(&values).unwrap();
        assert_eq!(prompt["argv"][1], "hello; rm -rf /");
        let r = run_plugin(echoer, &values, true).unwrap();
        assert_eq!(r.exit_code, Some(0));
        assert!(r.stdout.contains("hello; rm -rf /"), "{}", r.stdout);
        assert!(!r.timed_out);

        // Missing required arg refuses.
        assert!(run_plugin(echoer, &BTreeMap::new(), true).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn timeout_kills_plugin() {
        let dir = temp_dir("timeout");
        std::fs::write(
            dir.join("sleeper.aliplugin.json"),
            r#"{"format":"ali-studio-plugin","version":1,"name":"sleeper",
                "command":["sleep","30"],"timeout_s":1}"#,
        )
        .unwrap();
        let found = discover_plugins(&dir);
        let sleeper = &found.plugins[0];
        let r = run_plugin(sleeper, &BTreeMap::new(), true).unwrap();
        assert!(r.timed_out);
        assert!(r.duration_ms < 10_000, "{}", r.duration_ms);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn manifest_validation_refusals() {
        let mut m = example_manifest();
        m.name = "Bad Name!".into();
        assert!(m.validate().is_err());
        m = example_manifest();
        m.command.clear();
        assert!(m.validate().is_err());
        m = example_manifest();
        m.timeout_s = 0;
        assert!(m.validate().is_err());
        m = example_manifest();
        m.format = "other".into();
        assert!(m.validate().is_err());
    }
}
