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
    // A trusted path carries no padding or control characters
    // (a newline smuggles a second command into log/launch seams).
    if p.trim() != p || p.chars().any(|c| c.is_control()) {
        return false;
    }
    if p.starts_with('/') {
        return true;
    }
    // Windows drive-absolute: C:\... or C:/...
    if p.len() > 2
        && p.as_bytes()[0].is_ascii_alphabetic()
        && p.as_bytes()[1] == b':'
        && (p.as_bytes()[2] == b'\\' || p.as_bytes()[2] == b'/')
    {
        return true;
    }
    // Windows UNC: \\server\share\... (both parts required).
    if let Some(rest) = p.strip_prefix(r"\\") {
        let mut parts = rest.split('\\');
        return matches!(
            (parts.next(), parts.next()),
            (Some(server), Some(share)) if !server.is_empty() && !share.is_empty()
        );
    }
    false
}

/// Selector slot caps, enforced identically at validation and
/// after [`merge_options`] (two individually valid maps can merge
/// past every one of these).
pub const MAX_SELECTOR_KEYS: usize = 64;
pub const MAX_SELECTOR_KEY_LEN: usize = 64;
pub const MAX_SELECTORS_BYTES: usize = 8_192;

/// Bounded, prototype-free slot map: config is untrusted input
/// and must not smuggle keys past a later JS merge. Prototype
/// keys are refused at any nesting depth: a nested
/// `{"send":{"__proto__":...}}` smuggles just as well past a
/// later JS merge as a top-level one.
fn selectors_within_caps(selectors: &serde_json::Value) -> bool {
    fn has_prototype_key(value: &serde_json::Value, depth: usize, budget: &mut usize) -> bool {
        if depth > 8 || *budget == 0 {
            return true;
        }
        *budget -= 1;
        match value {
            serde_json::Value::Object(map) => map.iter().any(|(k, v)| {
                matches!(k.as_str(), "__proto__" | "constructor" | "prototype")
                    || has_prototype_key(v, depth + 1, budget)
            }),
            serde_json::Value::Array(items) => {
                items.iter().any(|v| has_prototype_key(v, depth + 1, budget))
            }
            _ => false,
        }
    }
    let Some(map) = selectors.as_object() else {
        return false;
    };
    // Cheap shape checks first; the serialized-size check (which
    // allocates) runs last, and the prototype walk is node-
    // budgeted so a directly constructed huge value cannot make
    // the check itself unbounded. A value inside the byte cap
    // cannot hold more nodes than this budget.
    let mut budget = MAX_SELECTORS_BYTES;
    map.len() <= MAX_SELECTOR_KEYS
        && map
            .keys()
            .all(|k| !k.is_empty() && k.len() <= MAX_SELECTOR_KEY_LEN)
        && !has_prototype_key(selectors, 0, &mut budget)
        && selectors.to_string().len() <= MAX_SELECTORS_BYTES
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
        if !selectors_within_caps(selectors) {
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
        // A root or directory path ("/", "C:\\", "/usr/bin/",
        // "\\server\\share\\") is absolute but is not a browser
        // binary; refuse it here instead of at launch time.
        let names_a_file = |p: &str| {
            !p.ends_with(['/', '\\'])
                && p.rsplit(['/', '\\']).next().is_some_and(|f| !f.is_empty())
                && !(p.len() == 3 && p.as_bytes()[1] == b':')
        };
        match path.as_str().filter(|p| !p.is_empty()) {
            Some(p) if is_absolute_path(p) && names_a_file(p) => {
                out.executable_path = Some(p.to_string())
            }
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
            // JSON has one number type: 5000.0 / 5e3 are the same
            // option as 5000 (JS parity), fractions are not.
            let parsed = value.as_i64().or_else(|| {
                value
                    .as_f64()
                    .filter(|v| v.is_finite() && v.fract() == 0.0)
                    .map(|v| v as i64)
            });
            match parsed.filter(|v| (min..=max).contains(v)) {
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
    // Windows editors prepend a UTF-8 BOM; it is not content.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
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
///
/// Selector caps are re-enforced on the merged result with the
/// same bounds as validation ([`MAX_SELECTOR_KEYS`],
/// [`MAX_SELECTOR_KEY_LEN`], [`MAX_SELECTORS_BYTES`], no
/// prototype keys): two individually valid maps can merge past
/// them, and directly constructed options may never have been
/// validated at all. Fail-closed semantics: a merged selector
/// map outside the caps is dropped whole (`None`, site defaults)
/// rather than silently truncated to an arbitrary subset of
/// slots.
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
        match &overrides.selectors {
            // Explicit None clears, like every other option.
            None => merged.selectors = None,
            Some(serde_json::Value::Object(extra)) => {
                // Shallow per-key selector merge, override wins per slot.
                let mut base = merged
                    .selectors
                    .take()
                    .and_then(|v| v.as_object().cloned())
                    .unwrap_or_default();
                for (k, v) in extra {
                    base.insert(k.clone(), v.clone());
                }
                merged.selectors = Some(serde_json::Value::Object(base));
            }
            // Non-object override (validation rejects it upstream)
            // replaces wholesale rather than resurrecting saved slots.
            Some(other) => merged.selectors = Some(other.clone()),
        }
    }
    // Caps hold for the merged result, not just each input: drop
    // an out-of-caps map whole (fail closed, see doc comment).
    // This also covers a saved map that was never validated and
    // no selector override was present.
    if merged
        .selectors
        .as_ref()
        .is_some_and(|s| !selectors_within_caps(s))
    {
        merged.selectors = None;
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
        // Playwright installs are chromium-<revision>; a plain
        // "chromium-tools" directory is somebody's own build.
        let bundled = segments.iter().any(|s| {
            s == "ms-playwright"
                || s.strip_prefix("chromium-")
                    .is_some_and(|rev| !rev.is_empty() && rev.bytes().all(|b| b.is_ascii_digit()))
                || s == "headless_shell"
                || s == "chrome-headless-shell"
        }) || matches!(
            base.as_str(),
            "chromium"
                | "chromium.exe"
                | "headless_shell"
                | "headless_shell.exe"
                | "chrome-headless-shell"
                | "chrome-headless-shell.exe"
        );
        // Exact known binary names only: a lookalike such as
        // msedge-malware.exe must not inherit Edge's guidance.
        let wrapper = if bundled {
            None
        } else if configured == Some("msedge")
            && (matches!(
                base.as_str(),
                "msedge"
                    | "msedge.exe"
                    | "microsoft-edge"
                    | "microsoft-edge.exe"
                    | "microsoft edge"
                    | "microsoft edge.exe"
            ) || segments.iter().any(|s| s == "microsoft edge"))
        {
            Some("msedge")
        } else if configured == Some("chrome")
            && matches!(
                base.as_str(),
                "google-chrome"
                    | "google-chrome.exe"
                    | "google-chrome-stable"
                    | "google chrome"
                    | "google chrome.exe"
                    | "chrome"
                    | "chrome.exe"
            )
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
    // Whitespace-only env values are unset, not a relative path.
    let pinned = maxrouter_env
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .or_else(|| multiverse_env.map(str::trim).filter(|v| !v.is_empty()));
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

    #[test]
    fn config_path_merge_and_classification_regressions() {
        // Windows UNC paths are absolute; control characters and
        // padded paths are not trusted executable paths.
        assert!(validate_browser_options(
            "gemma",
            &serde_json::json!({"executablePath": r"\\server\share\chrome.exe"})
        )
        .is_ok());
        for bad in ["/usr/bin/chrome\n--evil", " /usr/bin/chrome ", "/usr/bin/chro\u{0}me"] {
            assert!(
                validate_browser_options(
                    "gemma",
                    &serde_json::json!({"executablePath": bad})
                )
                .is_err(),
                "{bad:?}"
            );
        }
        // Integral JSON numbers written as 5000.0 stay valid.
        let ok = validate_browser_options(
            "gemma",
            &serde_json::json!({"timeoutMs": 5000.0}),
        )
        .unwrap();
        assert_eq!(ok.timeout_ms, Some(5000));
        // Prototype keys / unbounded selector maps fail closed.
        assert!(validate_browser_options(
            "gemma",
            &serde_json::json!({"selectors": {"__proto__": "x"}})
        )
        .is_err());
        // A BOM from a Windows editor must not break the file.
        assert!(parse_browser_config(
            "\u{feff}{\"sites\":{\"duckai\":{\"channel\":\"chrome\"}}}",
            true
        )
        .is_ok());
        // Explicit selector override of None clears, like every
        // other option; it must not resurrect an empty map.
        let saved = validate_browser_options(
            "gemma",
            &serde_json::json!({"selectors": {"send": "#send"}}),
        )
        .unwrap();
        let merged = merge_options(&saved, &BrowserOptions::default(), &["selectors"]);
        assert_eq!(merged.selectors, None);
        // Lookalike names are not the real browser / bundled build.
        let lookalike = validate_browser_options(
            "gemma",
            &serde_json::json!({"channel": "msedge", "executablePath": "/opt/msedge-malware.exe"}),
        )
        .unwrap();
        assert_eq!(effective_browser(&lookalike).browser_class, "custom-executable");
        let tools = validate_browser_options(
            "gemma",
            &serde_json::json!({"executablePath": "/opt/chromium-tools/chrome"}),
        )
        .unwrap();
        assert_eq!(effective_browser(&tools).browser_class, "custom-executable");
        let shell = validate_browser_options(
            "gemma",
            &serde_json::json!({"executablePath": r"C:\cache\chrome-headless-shell.exe"}),
        )
        .unwrap();
        assert_eq!(effective_browser(&shell).browser_class, "bundled-chromium");
        // Whitespace-only env dirs are unset, not a relative path.
        let (write, _) = config_dirs(Some("  "), None, "/home/owner").unwrap();
        assert!(write.ends_with(".config/maxrouter"));
    }

    #[test]
    fn merge_options_selector_caps_hold_for_merged_result() {
        let options_with = |selectors: serde_json::Value| BrowserOptions {
            selectors: Some(selectors),
            ..BrowserOptions::default()
        };
        let slots = |prefix: &str, n: usize, value: &str| {
            let mut map = serde_json::Map::new();
            for i in 0..n {
                map.insert(format!("{prefix}{i}"), serde_json::json!(value));
            }
            serde_json::Value::Object(map)
        };
        // Two individually valid 64-key maps merge to 128 keys:
        // past the cap, so the map is dropped whole (fail closed),
        // never silently truncated to an arbitrary subset.
        let saved = options_with(slots("a", MAX_SELECTOR_KEYS, "#x"));
        let overrides = options_with(slots("b", MAX_SELECTOR_KEYS, "#y"));
        assert!(validate_browser_options(
            "gemma",
            &serde_json::json!({"selectors": saved.selectors.clone().unwrap()})
        )
        .is_ok());
        let merged = merge_options(&saved, &overrides, &["selectors"]);
        assert_eq!(merged.selectors, None);
        // Same for the serialized-byte cap: each side fits alone,
        // the merged map does not.
        let big = "x".repeat(4_100);
        let saved = options_with(serde_json::json!({"send": big}));
        let overrides = options_with(serde_json::json!({"input": "y".repeat(4_100)}));
        let merged = merge_options(&saved, &overrides, &["selectors"]);
        assert_eq!(merged.selectors, None);
        // Unvalidated inputs (direct construction): prototype
        // keys, over-long keys and non-object selectors never
        // survive a merge, even with no selector override present.
        let long_key = {
            let mut map = serde_json::Map::new();
            map.insert("k".repeat(MAX_SELECTOR_KEY_LEN + 1), serde_json::json!("#x"));
            serde_json::Value::Object(map)
        };
        for bad in [
            serde_json::json!({"__proto__": "x"}),
            serde_json::json!({"send": {"constructor": "x"}}),
            long_key,
            serde_json::json!(["#send"]),
            slots("a", MAX_SELECTOR_KEYS + 1, "#x"),
        ] {
            let merged = merge_options(&options_with(bad), &BrowserOptions::default(), &[]);
            assert_eq!(merged.selectors, None);
        }
        // A merge inside the caps still merges per slot, override
        // winning, exactly as before.
        let saved = options_with(serde_json::json!({"send": "#old", "input": "#in"}));
        let overrides = options_with(serde_json::json!({"send": "#new"}));
        let merged = merge_options(&saved, &overrides, &["selectors"]);
        assert_eq!(
            merged.selectors,
            Some(serde_json::json!({"send": "#new", "input": "#in"}))
        );
    }
}
