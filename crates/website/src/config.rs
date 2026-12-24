//! Browser config validation (wave 17 parity fill).
//!
//! Mirrors MaxRouter `src/browser/options.mjs` + `config.mjs`:
//! `~/.config/maxrouter/browser.json` (legacy
//! `~/.config/opencode-multiverse-auth` merged underneath, new wins
//! per site; `MAXROUTER_CONFIG_DIR` supersedes
//! `MULTIVERSE_CONFIG_DIR` and pins the directory). Only the eight
//! fixed site IDs and the allowlisted option keys are accepted;
//! anything else fails closed and the offending value is never
//! echoed. There is no configurable upstream URL, key, header,
//! proxy or solver — such keys are refused by construction.
//!
//! This module is pure: it resolves paths and validates parsed
//! JSON. Reading the file with trust checks (symlink/owner/world-
//! writable refusal, `BROWSER_CONFIG_UNTRUSTED`) stays with the
//! caller that owns the filesystem seam; [`parse_browser_config`]
//! refuses prototype keys and unknown sites so a merged object can
//! never smuggle options past a lookup.

use crate::identity::{normalize_tool_opt_ins, ToolOptIn, KNOWN_SITE_IDS};
use std::collections::BTreeMap;
use std::path::PathBuf;

pub const ALLOWED_OPTION_KEYS: [&str; 10] = [
    "selectors",
    "channel",
    "executablePath",
    "timeoutMs",
    "turnTimeoutMs",
    "maxConversations",
    "conversationIdleMs",
    "captchaWaitMs",
    "toolOptIns",
    "catalogueScope",
];

#[derive(Debug, Clone, PartialEq)]
pub struct BrowserOptions {
    pub selectors: Option<serde_json::Value>,
    pub channel: Option<String>,
    pub executable_path: Option<String>,
    pub timeout_ms: Option<i64>,
    pub turn_timeout_ms: Option<i64>,
    pub max_conversations: Option<i64>,
    pub conversation_idle_ms: Option<i64>,
    pub captcha_wait_ms: Option<i64>,
    pub tool_opt_ins: Vec<ToolOptIn>,
    /// Arena only: exactly Chat+Text or Chat+Code. Scope alone
    /// never enables Arena chat; the map gate still applies.
    pub catalogue_scope: Option<(String, String)>,
}

impl Default for BrowserOptions {
    fn default() -> Self {
        Self {
            selectors: None,
            channel: None,
            executable_path: None,
            timeout_ms: None,
            turn_timeout_ms: None,
            max_conversations: None,
            conversation_idle_ms: None,
            captcha_wait_ms: None,
            tool_opt_ins: Vec::new(),
            catalogue_scope: None,
        }
    }
}

fn is_absolute_path(p: &str) -> bool {
    p.starts_with('/')
        || (p.len() > 2
            && p.as_bytes()[1] == b':'
            && (p.as_bytes()[2] == b'\\' || p.as_bytes()[2] == b'/')
            && p.as_bytes()[0].is_ascii_alphabetic())
}

/// Validate one site's options object. Values are never echoed in
/// errors (config is untrusted input at this seam).
pub fn validate_browser_options(
    site_id: &str,
    raw: &serde_json::Value,
) -> Result<BrowserOptions, String> {
    if !KNOWN_SITE_IDS.contains(&site_id) {
        return Err(format!("BROWSER_CONFIG_INVALID_SITES: unknown site {site_id:?}"));
    }
    let obj = raw
        .as_object()
        .ok_or("INVALID_BROWSER_OPTIONS: options must be an object")?;
    for key in obj.keys() {
        if !ALLOWED_OPTION_KEYS.contains(&key.as_str()) {
            // Name the key only when it is a plain identifier.
            let plain = key.len() <= 64
                && key
                    .bytes()
                    .next()
                    .is_some_and(|b| b.is_ascii_alphabetic())
                && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
            return Err(if plain {
                format!("BROWSER_ONLY_POLICY: unsupported option {key}")
            } else {
                "BROWSER_ONLY_POLICY: unsupported option (name not shown)".into()
            });
        }
    }
    let mut out = BrowserOptions::default();
    if let Some(selectors) = obj.get("selectors") {
        if !selectors.is_object() {
            return Err("INVALID_SELECTORS".into());
        }
        out.selectors = Some(selectors.clone());
    }
    if let Some(channel) = obj.get("channel") {
        match channel.as_str() {
            Some(c @ ("chrome" | "msedge" | "chromium")) => out.channel = Some(c.to_string()),
            _ => {
                return Err("INVALID_BROWSER_CHANNEL: channel must be exactly \"chrome\" \
                            (Google Chrome), \"msedge\" (Microsoft Edge, not \"edge\") or \
                            \"chromium\" (bundled Chromium); or remove channel and set an \
                            absolute executablePath instead. The configured value is not shown"
                    .into())
            }
        }
    }
    if let Some(path) = obj.get("executablePath") {
        match path.as_str().filter(|p| !p.is_empty()) {
            Some(p) if is_absolute_path(p) => out.executable_path = Some(p.to_string()),
            _ => {
                return Err("INVALID_BROWSER_EXECUTABLE: executablePath must be a non-empty \
                            absolute path to a trusted local browser binary (it overrides \
                            channel). The configured value is not shown"
                    .into())
            }
        }
    }
    for (key, min, max, slot) in [
        ("timeoutMs", 1_000i64, 600_000i64, &mut out.timeout_ms),
        ("turnTimeoutMs", 1_000, 1_800_000, &mut out.turn_timeout_ms),
        ("maxConversations", 1, 16, &mut out.max_conversations),
        ("conversationIdleMs", 60_000, 86_400_000, &mut out.conversation_idle_ms),
        ("captchaWaitMs", 1_000, 900_000, &mut out.captcha_wait_ms),
    ] {
        if let Some(value) = obj.get(key) {
            match value.as_i64().filter(|v| (min..=max).contains(v)) {
                Some(v) => *slot = Some(v),
                None => return Err("INVALID_BROWSER_OPTIONS".into()),
            }
        }
    }
    if let Some(scope) = obj.get("catalogueScope") {
        if site_id != "arena" {
            return Err("INVALID_BROWSER_OPTIONS: catalogueScope is only valid for Arena"
                .into());
        }
        let exact = scope.as_object().is_some_and(|o| {
            o.len() == 2
                && o.get("mode").and_then(|v| v.as_str()) == Some("Chat")
                && matches!(
                    o.get("modality").and_then(|v| v.as_str()),
                    Some("Text" | "Code")
                )
        });
        if !exact {
            return Err(
                "INVALID_BROWSER_OPTIONS: catalogueScope must be exactly \
                 {mode:\"Chat\", modality:\"Text\"|\"Code\"}"
                    .into(),
            );
        }
        out.catalogue_scope = Some((
            "Chat".into(),
            scope["modality"].as_str().unwrap_or_default().to_string(),
        ));
    }
    if let Some(opt_ins) = obj.get("toolOptIns") {
        out.tool_opt_ins = normalize_tool_opt_ins(opt_ins)?;
    }
    Ok(out)
}

/// Parse a whole `browser.json`: only `sites`, prototype keys and
/// (in doctor mode) unknown site IDs refused, every site's options
/// validated. A broken file fails precisely; it is never hidden by
/// a valid one.
pub fn parse_browser_config(
    text: &str,
    validate_site_ids: bool,
) -> Result<BTreeMap<String, BrowserOptions>, String> {
    if text.len() > 128_000 {
        return Err("BROWSER_CONFIG_TOO_LARGE".into());
    }
    let parsed: serde_json::Value =
        serde_json::from_str(text).map_err(|_| "BROWSER_CONFIG_INVALID_JSON")?;
    let obj = parsed
        .as_object()
        .filter(|o| o.keys().all(|k| k == "sites"))
        .ok_or("BROWSER_CONFIG_INVALID: only 'sites' is supported")?;
    let sites = obj
        .get("sites")
        .and_then(|v| v.as_object())
        .ok_or("BROWSER_CONFIG_INVALID_SITES")?;
    if sites
        .keys()
        .any(|k| matches!(k.as_str(), "__proto__" | "constructor" | "prototype"))
    {
        return Err("BROWSER_CONFIG_INVALID_SITES".into());
    }
    let mut out = BTreeMap::new();
    for (site_id, options) in sites {
        if validate_site_ids && !KNOWN_SITE_IDS.contains(&site_id.as_str()) {
            return Err(format!("BROWSER_CONFIG_INVALID_SITES: unknown site {site_id:?}"));
        }
        if KNOWN_SITE_IDS.contains(&site_id.as_str()) {
            out.insert(
                site_id.clone(),
                validate_browser_options(site_id, options)?,
            );
        }
        // Per-site loading tolerates an unknown ID (removed site)
        // without letting it break every other provider; doctor
        // mode above refuses it instead.
    }
    Ok(out)
}

/// Merge saved options under explicit overrides. `toolOptIns`
/// merges by replacement, never union: an explicit override list
/// (including empty) is the owner's whole decision for the site.
pub fn merge_options(saved: &BrowserOptions, overrides: &BrowserOptions, overrides_present: &[&str]) -> BrowserOptions {
    let mut merged = saved.clone();
    if overrides_present.contains(&"channel") {
        merged.channel = overrides.channel.clone();
    }
    if overrides_present.contains(&"executablePath") {
        merged.executable_path = overrides.executable_path.clone();
    }
    if overrides_present.contains(&"timeoutMs") {
        merged.timeout_ms = overrides.timeout_ms;
    }
    if overrides_present.contains(&"turnTimeoutMs") {
        merged.turn_timeout_ms = overrides.turn_timeout_ms;
    }
    if overrides_present.contains(&"maxConversations") {
        merged.max_conversations = overrides.max_conversations;
    }
    if overrides_present.contains(&"conversationIdleMs") {
        merged.conversation_idle_ms = overrides.conversation_idle_ms;
    }
    if overrides_present.contains(&"captchaWaitMs") {
        merged.captcha_wait_ms = overrides.captcha_wait_ms;
    }
    if overrides_present.contains(&"catalogueScope") {
        merged.catalogue_scope = overrides.catalogue_scope.clone();
    }
    if overrides_present.contains(&"toolOptIns") {
        merged.tool_opt_ins = overrides.tool_opt_ins.clone();
    }
    if overrides_present.contains(&"selectors") {
        // Shallow per-key selector merge, override wins per slot.
        let mut base = merged
            .selectors
            .take()
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        if let Some(extra) = overrides.selectors.as_ref().and_then(|v| v.as_object()) {
            for (k, v) in extra {
                base.insert(k.clone(), v.clone());
            }
        }
        merged.selectors = Some(serde_json::Value::Object(base));
    }
    merged
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectiveBrowser {
    /// chrome | msedge | bundled-chromium | custom-executable
    pub browser_class: &'static str,
    pub effective_channel: Option<&'static str>,
    pub channel_overridden: bool,
    pub bundled_chromium: bool,
    pub fallback_channel: Option<&'static str>,
}

/// Effective browser class for doctor/bug-monitor/418 guidance.
/// Facts only: the executable path itself is never returned.
/// No choice defaults to Google Chrome with Edge fallback only
/// when Chrome is missing; an explicit channel is never silently
/// substituted; executablePath overrides channel for launch.
pub fn effective_browser(options: &BrowserOptions) -> EffectiveBrowser {
    let configured = match options.channel.as_deref() {
        Some("chrome") => Some("chrome"),
        Some("msedge") => Some("msedge"),
        Some("chromium") => Some("bundled-chromium"),
        _ => None,
    };
    if let Some(path) = &options.executable_path {
        let segments: Vec<String> = path
            .to_lowercase()
            .split(['\\', '/'])
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        let base = segments.last().cloned().unwrap_or_default();
        let bundled = segments.iter().any(|s| {
            s == "ms-playwright"
                || s.starts_with("chromium-")
                || s == "headless_shell"
                || s == "chrome-headless-shell"
        }) || matches!(base.as_str(), "chromium" | "chromium.exe" | "headless_shell" | "headless_shell.exe");
        let wrapper = if bundled {
            None
        } else if configured == Some("msedge")
            && (base.starts_with("msedge")
                || base.starts_with("microsoft-edge")
                || base.starts_with("microsoft edge")
                || segments.iter().any(|s| s == "microsoft edge"))
        {
            Some("msedge")
        } else if configured == Some("chrome")
            && (base.starts_with("google-chrome")
                || base.starts_with("google chrome")
                || base == "chrome"
                || base == "chrome.exe")
        {
            Some("chrome")
        } else {
            None
        };
        return EffectiveBrowser {
            browser_class: if bundled {
                "bundled-chromium"
            } else {
                wrapper.unwrap_or("custom-executable")
            },
            effective_channel: None,
            channel_overridden: configured.is_some(),
            bundled_chromium: bundled,
            fallback_channel: None,
        };
    }
    match configured {
        Some("bundled-chromium") => EffectiveBrowser {
            browser_class: "bundled-chromium",
            effective_channel: Some("chromium"),
            channel_overridden: false,
            bundled_chromium: true,
            fallback_channel: None,
        },
        Some(class) => EffectiveBrowser {
            browser_class: class,
            effective_channel: Some(class),
            channel_overridden: false,
            bundled_chromium: false,
            fallback_channel: None,
        },
        None => EffectiveBrowser {
            browser_class: "chrome",
            effective_channel: Some("chrome"),
            channel_overridden: false,
            bundled_chromium: false,
            fallback_channel: Some("msedge"),
        },
    }
}

/// Config directory resolution. An explicitly set env dir (either
/// name, new wins) pins the sole directory read or written;
/// otherwise reads merge legacy under new and writes go to new.
pub fn config_dirs(
    maxrouter_env: Option<&str>,
    multiverse_env: Option<&str>,
    home: &str,
) -> Result<(PathBuf, Vec<PathBuf>), String> {
    let pinned = maxrouter_env.filter(|v| !v.is_empty()).or_else(|| multiverse_env.filter(|v| !v.is_empty()));
    if let Some(dir) = pinned {
        if !is_absolute_path(dir) {
            return Err("MAXROUTER_CONFIG_DIR/MULTIVERSE_CONFIG_DIR must be absolute".into());
        }
        let dir = PathBuf::from(dir);
        return Ok((dir.clone(), vec![dir.join("browser.json")]));
    }
    if !is_absolute_path(home) {
        return Err("HOME/USERPROFILE must be absolute".into());
    }
    let home = PathBuf::from(home);
    let current = home.join(".config").join("maxrouter");
    let legacy = home.join(".config").join("opencode-multiverse-auth");
    Ok((
        current.clone(),
        vec![legacy.join("browser.json"), current.join("browser.json")],
    ))
}

#[cfg(test)]
mod wave17_tests {
    use super::*;

    #[test]
    fn wave17_options_allowlist_and_bounds() {
        let ok = validate_browser_options(
            "gemma",
            &serde_json::json!({"channel": "msedge", "timeoutMs": 5000}),
        )
        .unwrap();
        assert_eq!(ok.channel.as_deref(), Some("msedge"));
        // No upstream URL/key/proxy/solver key exists.
        for bad in [
            serde_json::json!({"apiKey": "x"}),
            serde_json::json!({"baseUrl": "https://example.invalid"}),
            serde_json::json!({"channel": "edge"}),
            serde_json::json!({"timeoutMs": 10}),
            serde_json::json!({"executablePath": "relative/chrome"}),
            serde_json::json!({"catalogueScope": {"mode": "Chat", "modality": "Text"}}),
        ] {
            assert!(validate_browser_options("gemma", &bad).is_err(), "{bad}");
        }
        assert!(validate_browser_options(
            "arena",
            &serde_json::json!({"catalogueScope": {"mode": "Chat", "modality": "Code"}})
        )
        .is_ok());
        assert!(validate_browser_options(
            "arena",
            &serde_json::json!({"catalogueScope": {"mode": "Agent", "modality": "Text"}})
        )
        .is_err());
    }

    #[test]
    fn wave17_config_parse_and_dirs() {
        let parsed = parse_browser_config(
            r#"{"sites":{"duckai":{"channel":"chrome"}}}"#,
            true,
        )
        .unwrap();
        assert!(parsed.contains_key("duckai"));
        assert!(parse_browser_config(r#"{"sites":{"__proto__":{}}}"#, false).is_err());
        assert!(parse_browser_config(r#"{"sites":{"nope":{}}}"#, true).is_err());
        assert!(parse_browser_config(r#"{"sites":{"nope":{}}}"#, false).is_ok());
        assert!(parse_browser_config(r#"{"other":{}}"#, true).is_err());

        let (write, reads) = config_dirs(None, None, "/home/owner").unwrap();
        assert!(write.ends_with(".config/maxrouter"));
        assert_eq!(reads.len(), 2);
        assert!(reads[0].to_string_lossy().contains("opencode-multiverse-auth"));
        let (write, reads) =
            config_dirs(Some("/tmp/new"), Some("/tmp/old"), "/home/owner").unwrap();
        assert_eq!(write, PathBuf::from("/tmp/new"));
        assert_eq!(reads.len(), 1);
        assert!(config_dirs(Some("relative"), None, "/home/owner").is_err());
    }

    #[test]
    fn wave17_effective_browser_classes() {
        let default = effective_browser(&BrowserOptions::default());
        assert_eq!(default.browser_class, "chrome");
        assert_eq!(default.fallback_channel, Some("msedge"));
        let bundled = validate_browser_options(
            "duckai",
            &serde_json::json!({"executablePath": "/home/o/.cache/ms-playwright/chromium-1/chrome"}),
        )
        .unwrap();
        assert_eq!(effective_browser(&bundled).browser_class, "bundled-chromium");
        let edge = validate_browser_options(
            "duckai",
            &serde_json::json!({"channel": "msedge", "executablePath": "/usr/bin/microsoft-edge"}),
        )
        .unwrap();
        let eff = effective_browser(&edge);
        assert_eq!(eff.browser_class, "msedge");
        assert!(eff.channel_overridden);
    }
}
