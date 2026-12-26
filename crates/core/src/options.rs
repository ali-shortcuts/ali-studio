//! Wave 19 section options: core + orchestration (config / monitor /
//! security / update / backup / scheduling / agent behaviour /
//! orchestration).
//!
//! A typed registry of the core section's user-facing options: every
//! entry has an id (`group.name`), label, description, kind
//! (bool/int/float/choice/text), default, numeric range or choice list,
//! unit, and advanced/sensitive flags. Presets bundle values;
//! [`validate_options`] checks types, ranges, choices, duplicates,
//! unknown ids and cross-field rules, collecting every error.
//!
//! Grounding: defaults mirror existing behaviour where it exists —
//! gateway port 8787 and same-priority rotation from `Config`, TLS
//! port 8788 from `TlsConfig`, the one unified bug monitor, update
//! verify/notify/progress expectations, and the agent/orchestration
//! working rules (ask before publishing, no silent model switching,
//! honest counts, batched approvals). No secret values are options:
//! keys stay in the secure vault; the one sensitive entry (webhook
//! URL) is redacted in diffs. Honesty boundary: this registry defines,
//! validates and bundles options; wiring each one into its consumer
//! is separate work. Counts are registry entries, not wiring claims.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// Value of one option. Serialises untagged (plain JSON scalar).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum OptValue {
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
}
impl OptValue {
    pub fn as_bool(&self) -> Option<bool> { if let OptValue::Bool(v) = self { Some(*v) } else { None } }
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            OptValue::Int(v) => Some(*v),
            // NaN/inf/huge floats used to saturate silently to
            // 0 / i64::MAX through the `as` cast.
            OptValue::Float(v) if v.is_finite()
                && *v >= i64::MIN as f64 && *v <= i64::MAX as f64 =>
            {
                Some(*v as i64)
            }
            _ => None,
        }
    }
    pub fn as_f64(&self) -> Option<f64> { match self { OptValue::Int(v) => Some(*v as f64), OptValue::Float(v) => Some(*v), _ => None } }
    pub fn as_text(&self) -> Option<&str> { if let OptValue::Text(v) = self { Some(v) } else { None } }
    pub fn kind_name(&self) -> &'static str {
        match self { OptValue::Bool(_) => "bool", OptValue::Int(_) => "int",
                     OptValue::Float(_) => "float", OptValue::Text(_) => "text" }
    }
}
impl From<bool> for OptValue { fn from(v: bool) -> Self { OptValue::Bool(v) } }
impl From<i64> for OptValue { fn from(v: i64) -> Self { OptValue::Int(v) } }
impl From<f64> for OptValue { fn from(v: f64) -> Self { OptValue::Float(v) } }
impl From<&str> for OptValue { fn from(v: &str) -> Self { OptValue::Text(v.into()) } }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OptKind { Bool, Int, Float, Choice, Text }
impl OptKind {
    pub fn name(&self) -> &'static str {
        match self { OptKind::Bool => "bool", OptKind::Int => "int", OptKind::Float => "float",
                     OptKind::Choice => "choice", OptKind::Text => "text" }
    }
}

/// One registered option. `group` is the id prefix before the first dot.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OptionDef {
    pub id: &'static str,
    pub group: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub kind: OptKind,
    pub default: OptValue,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub choices: &'static [&'static str],
    pub unit: &'static str,
    /// Hide behind an "advanced" toggle in a settings UI.
    pub advanced: bool,
    /// Never echo the value in diffs/summaries (may carry a token).
    pub sensitive: bool,
}

fn group_of(id: &'static str) -> &'static str {
    id.split('.').next().unwrap_or(id)
}
#[allow(clippy::too_many_arguments)]
fn def(id: &'static str, label: &'static str, kind: OptKind, default: OptValue,
       min: Option<f64>, max: Option<f64>, choices: &'static [&'static str],
       unit: &'static str, description: &'static str, advanced: bool, sensitive: bool) -> OptionDef {
    OptionDef { id, group: group_of(id), label, description, kind, default,
                min, max, choices, unit, advanced, sensitive }
}
fn b(id: &'static str, l: &'static str, d: bool, desc: &'static str, a: bool, s: bool) -> OptionDef {
    def(id, l, OptKind::Bool, OptValue::Bool(d), None, None, &[], "", desc, a, s)
}
#[allow(clippy::too_many_arguments)]
fn i(id: &'static str, l: &'static str, d: i64, lo: i64, hi: i64, u: &'static str,
     desc: &'static str, a: bool, s: bool) -> OptionDef {
    def(id, l, OptKind::Int, OptValue::Int(d), Some(lo as f64), Some(hi as f64), &[], u, desc, a, s)
}
#[allow(clippy::too_many_arguments)]
fn f(id: &'static str, l: &'static str, d: f64, lo: f64, hi: f64, u: &'static str,
     desc: &'static str, a: bool, s: bool) -> OptionDef {
    def(id, l, OptKind::Float, OptValue::Float(d), Some(lo), Some(hi), &[], u, desc, a, s)
}
fn c(id: &'static str, l: &'static str, d: &'static str, ch: &'static [&'static str],
     desc: &'static str, a: bool, s: bool) -> OptionDef {
    def(id, l, OptKind::Choice, OptValue::Text(d.into()), None, None, ch, "", desc, a, s)
}
fn t(id: &'static str, l: &'static str, d: &'static str, desc: &'static str, a: bool, s: bool) -> OptionDef {
    def(id, l, OptKind::Text, OptValue::Text(d.into()), None, None, &[], "", desc, a, s)
}

/// A named bundle of option values layered over the defaults.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OptionPreset {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub values: Vec<(String, OptValue)>,
}
fn preset(id: &'static str, name: &'static str, description: &'static str,
          values: Vec<(&str, OptValue)>) -> OptionPreset {
    OptionPreset { id, name, description,
                   values: values.into_iter().map(|(k, v)| (k.to_string(), v)).collect() }
}

pub type OptionMap = BTreeMap<String, OptValue>;

pub fn find_option(id: &str) -> Option<OptionDef> {
    all_options().into_iter().find(|o| o.id == id)
}
pub fn options_in_group(group: &str) -> Vec<OptionDef> {
    all_options().into_iter().filter(|o| o.group == group).collect()
}
pub fn groups() -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for o in all_options() { if !out.contains(&o.group) { out.push(o.group); } }
    out
}
pub fn count_by_group() -> BTreeMap<&'static str, usize> {
    let mut out = BTreeMap::new();
    for o in all_options() { *out.entry(o.group).or_insert(0) += 1; }
    out
}
pub fn defaults() -> OptionMap {
    all_options().into_iter().map(|o| (o.id.to_string(), o.default)).collect()
}
/// Case-insensitive search over id, label and description.
pub fn search_options(query: &str) -> Vec<OptionDef> {
    let q = query.trim().to_lowercase();
    if q.is_empty() { return all_options(); }
    all_options().into_iter().filter(|o| {
        o.id.contains(&q) || o.label.to_lowercase().contains(&q)
            || o.description.to_lowercase().contains(&q)
    }).collect()
}

fn validate_value(def: &OptionDef, value: &OptValue, errors: &mut Vec<String>) -> Option<OptValue> {
    let id = def.id;
    match def.kind {
        OptKind::Bool => match value {
            OptValue::Bool(_) => Some(value.clone()),
            _ => { errors.push(format!("{id}: expected bool, got {}", value.kind_name())); None }
        },
        OptKind::Int => match value {
            OptValue::Int(v) => {
                if let (Some(lo), Some(hi)) = (def.min, def.max) {
                    if (*v as f64) < lo || (*v as f64) > hi {
                        errors.push(format!("{id}: {v} out of range {lo}..={hi}"));
                        return None;
                    }
                }
                Some(value.clone())
            }
            _ => { errors.push(format!("{id}: expected int, got {}", value.kind_name())); None }
        },
        OptKind::Float => match value.as_f64() {
            // An int literal is accepted for a float option and coerced.
            Some(v) if matches!(value, OptValue::Int(_) | OptValue::Float(_)) => {
                if !v.is_finite() {
                    errors.push(format!("{id}: value must be finite"));
                    return None;
                }
                if let (Some(lo), Some(hi)) = (def.min, def.max) {
                    if v < lo || v > hi {
                        errors.push(format!("{id}: {v} out of range {lo}..={hi}"));
                        return None;
                    }
                }
                Some(OptValue::Float(v))
            }
            _ => { errors.push(format!("{id}: expected float, got {}", value.kind_name())); None }
        },
        OptKind::Choice => match value.as_text() {
            Some(v) if def.choices.contains(&v) => Some(value.clone()),
            Some(v) => {
                errors.push(format!(
                    "{id}: '{}' is not one of {}",
                    crate::bug_monitor::redact_text(&v.chars().take(64).collect::<String>()),
                    def.choices.join(", ")
                ));
                None
            }
            None => { errors.push(format!("{id}: expected choice text, got {}", value.kind_name())); None }
        },
        OptKind::Text => match value.as_text() {
            Some(v) => {
                if v.chars().count() > 512 {
                    errors.push(format!("{id}: text longer than 512 characters"));
                    return None;
                }
                if v.chars().any(|ch| ch.is_control()) {
                    errors.push(format!("{id}: text contains control characters"));
                    return None;
                }
                if id.ends_with("_color") && !v.is_empty() {
                    let hex = v.strip_prefix('#').unwrap_or("");
                    if hex.len() != 6 || !hex.chars().all(|ch| ch.is_ascii_hexdigit()) {
                        errors.push(format!("{id}: colour must be #rrggbb"));
                        return None;
                    }
                }
                if id.ends_with("_url") && !v.is_empty() {
                    // A prefix check accepted "http://" alone,
                    // embedded credentials and padded values, and
                    // rejected the valid uppercase scheme.
                    if let Err(reason) = crate::validate::validate_http_url(v) {
                        errors.push(format!("{id}: invalid URL: {reason}"));
                        return None;
                    }
                }
                Some(value.clone())
            }
            None => { errors.push(format!("{id}: expected text, got {}", value.kind_name())); None }
        },
    }
}

/// Validate `pairs` over the defaults. Unknown ids, duplicates, wrong
/// types, out-of-range numbers, unknown choices and cross-field rule
/// violations are all collected (not just the first). On success the
/// full merged map is returned.
pub fn validate_options(pairs: &[(String, OptValue)]) -> Result<OptionMap, Vec<String>> {
    let mut errors: Vec<String> = Vec::new();
    let mut map = defaults();
    let mut seen: Vec<&str> = Vec::new();
    for (id, value) in pairs {
        // Error strings land in logs/monitor: an unknown id is
        // user input (possibly a pasted secret or a forged log
        // line), so echo only its safe stored form.
        let shown = crate::bug_monitor::safe_stored_identifier(
            &id.chars().take(128).collect::<String>());
        if seen.contains(&id.as_str()) {
            errors.push(format!("{shown}: given more than once"));
            continue;
        }
        seen.push(id.as_str());
        match find_option(id) {
            None => errors.push(format!("{shown}: unknown option")),
            Some(def) => {
                if let Some(v) = validate_value(&def, value, &mut errors) {
                    map.insert(id.clone(), v);
                }
            }
        }
    }
    if errors.is_empty() { cross_validate(&map, &mut errors); }
    if errors.is_empty() { Ok(map) } else { Err(errors) }
}

/// Validate a JSON object of option values (settings-file shape).
pub fn validate_options_json(value: &Value) -> Result<OptionMap, Vec<String>> {
    let Some(obj) = value.as_object() else {
        return Err(vec!["options must be a JSON object".to_string()]);
    };
    let mut pairs: Vec<(String, OptValue)> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    for (k, v) in obj {
        match serde_json::from_value::<OptValue>(v.clone()) {
            Ok(parsed) => pairs.push((k.clone(), parsed)),
            Err(_) => errors.push(format!("{k}: value must be a bool, number or string")),
        }
    }
    if !errors.is_empty() { return Err(errors); }
    validate_options(&pairs)
}

/// Apply a preset, then caller overrides, with full validation.
pub fn apply_preset(preset_id: &str, overrides: &[(String, OptValue)])
    -> Result<OptionMap, Vec<String>>
{
    let Some(p) = presets().into_iter().find(|p| p.id == preset_id) else {
        return Err(vec![format!("unknown preset '{preset_id}'")]);
    };
    // Overrides win over preset values without counting as duplicates.
    let mut pairs: Vec<(String, OptValue)> = p.values.into_iter()
        .filter(|(k, _)| !overrides.iter().any(|(ok, _)| ok == k)).collect();
    pairs.extend(overrides.iter().cloned());
    validate_options(&pairs)
}

/// Entries that differ from the defaults; sensitive values are redacted.
pub fn diff_from_defaults(map: &OptionMap) -> Vec<(String, OptValue)> {
    let base = defaults();
    map.iter().filter(|(k, v)| base.get(*k) != Some(*v)).map(|(k, v)| {
        // Unknown keys cannot be proven non-sensitive: redact.
        let redacted = find_option(k).map(|d| d.sensitive).unwrap_or(true);
        (k.clone(), if redacted { OptValue::Text("<redacted>".into()) } else { v.clone() })
    }).collect()
}

/// JSON schema-ish inventory for a settings UI / agent tool.
pub fn schema_json() -> Value {
    json!({
        "groups": groups(),
        "option_count": all_options().len(),
        "options": all_options().iter().map(|o| json!({
            "id": o.id, "group": o.group, "label": o.label,
            "description": o.description, "kind": o.kind.name(),
            "default": o.default, "min": o.min, "max": o.max,
            "choices": o.choices, "unit": o.unit,
            "advanced": o.advanced, "sensitive": o.sensitive,
        })).collect::<Vec<_>>(),
        "presets": presets().iter().map(|p| json!({
            "id": p.id, "name": p.name, "description": p.description,
            "sets": p.values.len(),
        })).collect::<Vec<_>>(),
    })
}

/// Honest counts: registry entries and presets defined here. This does
/// not claim every option is already consumed by a UI or engine path.
pub fn options_summary() -> Value {
    let all = all_options();
    json!({
        "option_count": all.len(),
        "by_group": count_by_group(),
        "advanced": all.iter().filter(|o| o.advanced).count(),
        "sensitive": all.iter().filter(|o| o.sensitive).count(),
        "presets": presets().iter().map(|p| p.id).collect::<Vec<_>>(),
        "note": "typed registry + presets + validation; wiring each option into its UI/engine consumer is separate work",
    })
}

fn get_bool(map: &OptionMap, id: &str) -> bool {
    map.get(id).and_then(OptValue::as_bool).unwrap_or(false)
}
fn get_text<'a>(map: &'a OptionMap, id: &str) -> &'a str {
    map.get(id).and_then(OptValue::as_text).unwrap_or("")
}
fn get_f64(map: &OptionMap, id: &str) -> f64 {
    map.get(id).and_then(OptValue::as_f64).unwrap_or(0.0)
}
fn get_i64(map: &OptionMap, id: &str) -> i64 {
    map.get(id).and_then(OptValue::as_i64).unwrap_or(0)
}

/// Every registered option, grouped in declaration order.
pub fn all_options() -> Vec<OptionDef> {
    vec![
    i("config.port", "Gateway port", 8787, 1, 65535, "", "Local gateway HTTP port", false, false),
    c("config.bind_address", "Bind address", "loopback", &["loopback", "lan", "all"], "Which interfaces the gateway listens on", false, false),
    t("config.data_dir", "Data directory", "", "Data directory; empty uses the discovered install location", false, false),
    t("config.config_path", "Config file", "", "Config file path; empty uses discovery order", false, false),
    b("config.same_priority_rotation", "Rotate equal-priority providers", false, "Round-robin among healthy providers sharing a priority", false, false),
    i("config.provider_timeout_s", "Provider timeout", 120, 1, 1800, "s", "Seconds to wait for a provider reply", false, false),
    i("config.provider_retries", "Provider retries", 2, 0, 10, "", "Retries after a transient provider failure", false, false),
    i("config.max_request_bytes", "Max request size", 1048576, 1024, 67108864, "bytes", "Largest accepted gateway request body", true, false),
    i("config.max_response_bytes", "Max response size", 33554432, 1024, 268435456, "bytes", "Largest accepted upstream response body", true, false),
    c("config.log_level", "Log level", "info", &["error", "warn", "info", "debug", "trace"], "Verbosity of local logs", false, false),
    b("config.log_to_file", "Log to file", true, "Write logs to a file in the data directory", false, false),
    i("config.log_retention_days", "Log retention", 14, 1, 365, "days", "Days of logs kept", false, false),
    c("config.language", "Interface language", "en", &["en", "fa", "ps"], "Interface language (product text stays English-first)", false, false),
    c("config.theme", "Interface theme", "system", &["system", "dark", "light"], "Interface colour theme", false, false),
    b("config.telemetry", "Telemetry", false, "Send anonymous usage telemetry (off by default)", false, false),
    b("config.crash_reports", "Crash reports", false, "Send crash reports (off by default)", false, false),
    f("config.startup_delay_s", "Startup delay", 0.0, 0.0, 600.0, "s", "Delay before background services start", false, false),
    b("config.single_instance", "Single instance", true, "Refuse to start a second copy", false, false),
    b("monitor.enabled", "Bug monitor enabled", true, "Record failures to the one unified monitor file", false, false),
    t("monitor.file_path", "Monitor file", "", "Monitor JSONL path; empty uses the resolved data directory", false, false),
    i("monitor.max_file_mb", "Monitor file size cap", 50, 1, 4096, "MB", "Rotate the monitor file past this size", false, false),
    i("monitor.retention_days", "Monitor retention", 90, 1, 3650, "days", "Days of monitor records kept", false, false),
    c("monitor.min_severity", "Minimum severity", "info", &["info", "warn", "error", "critical"], "Lowest severity recorded", false, false),
    b("monitor.record_imperfections", "Record imperfections", true, "Also record non-bug imperfections (colour, style)", false, false),
    b("monitor.include_stack", "Include stack traces", true, "Attach stack traces to error records", false, false),
    b("monitor.redact_secrets", "Redact secrets", true, "Scrub keys and tokens from monitor records", false, false),
    i("monitor.dedupe_window_s", "Dedupe window", 300, 0, 86400, "s", "Suppress identical records inside this window", false, false),
    b("monitor.alert_on_critical", "Alert on critical", true, "Raise an alert for critical monitor records", false, false),
    b("monitor.webhook_enabled", "Webhook alerts", false, "Send monitor alerts to a webhook", false, false),
    t("monitor.webhook_url", "Webhook URL", "", "Alert webhook URL; treated as sensitive", false, true),
    i("monitor.health_check_interval_s", "Health check interval", 60, 5, 86400, "s", "Seconds between section health checks", false, false),
    i("monitor.failure_threshold", "Failure threshold", 3, 1, 100, "", "Consecutive failures before a section is marked down", false, false),
    b("monitor.auto_restart_sections", "Auto-restart sections", false, "Restart a section that crosses the failure threshold", false, false),
    i("monitor.max_restarts_per_hour", "Max restarts per hour", 5, 0, 100, "", "Restart budget per section per hour", false, false),
    b("monitor.daily_summary", "Daily summary", true, "Produce a daily monitor summary", false, false),
    c("monitor.summary_format", "Summary format", "text", &["text", "json", "both"], "Daily summary format", false, false),
    b("security.require_auth", "Require authentication", false, "Require a token for gateway requests", false, false),
    c("security.auth_mode", "Auth mode", "token", &["token", "password", "none"], "How gateway clients authenticate", false, false),
    b("security.tls_enabled", "HTTPS listener", false, "Serve the gateway over HTTPS as well as HTTP", false, false),
    i("security.tls_port", "HTTPS port", 8788, 1, 65535, "", "HTTPS listener port", false, false),
    c("security.tls_cert_source", "Certificate source", "self-signed", &["self-signed", "file", "none"], "Where the TLS certificate comes from", false, false),
    b("security.mtls_enabled", "Mutual TLS", false, "Require client certificates on the HTTPS listener", true, false),
    b("security.require_client_cert", "Require client certificate", false, "Reject HTTPS clients with no certificate (needs mTLS)", true, false),
    b("security.block_metadata_addresses", "Block metadata addresses", true, "Never dial cloud metadata or link-local addresses", false, false),
    b("security.block_private_upstreams", "Block private upstreams", false, "Refuse provider URLs on private networks", true, false),
    i("security.rate_limit_per_min", "Rate limit", 120, 1, 100000, "req/min", "Gateway requests allowed per minute per client", false, false),
    i("security.session_timeout_min", "Session timeout", 60, 1, 10080, "min", "Idle minutes before a session expires", false, false),
    b("security.store_keys_in_vault", "Keys in secure vault", true, "Keep API keys in the secure vault, never in config", false, false),
    b("security.mask_keys_in_ui", "Mask keys in UI", true, "Show saved keys masked with a show/hide toggle", false, false),
    b("security.confirm_destructive", "Confirm destructive actions", true, "Ask before deletes and other destructive actions", false, false),
    b("security.audit_log", "Audit log", true, "Record security-relevant actions", false, false),
    i("security.audit_retention_days", "Audit retention", 180, 1, 3650, "days", "Days of audit records kept", false, false),
    b("security.allow_lan_access", "Allow LAN access", false, "Accept gateway connections from the local network", false, false),
    b("security.cors_enabled", "CORS", false, "Send CORS headers for browser clients", true, false),
    b("update.auto_check", "Check for updates", true, "Check for a newer version in the background", false, false),
    i("update.check_interval_h", "Check interval", 24, 1, 720, "h", "Hours between update checks", false, false),
    b("update.auto_download", "Download updates automatically", false, "Download a found update without asking", false, false),
    b("update.auto_install", "Install updates automatically", false, "Install a downloaded update without asking", false, false),
    c("update.channel", "Update channel", "stable", &["stable", "preview"], "Which releases to offer", false, false),
    b("update.verify_signature", "Verify update signature", true, "Refuse updates whose signature does not verify", false, false),
    b("update.verify_checksum", "Verify update checksum", true, "Refuse updates whose checksum does not match", false, false),
    b("update.notify_on_available", "Notify when available", true, "Show an indicator when an update exists", false, false),
    b("update.show_progress", "Show update progress", true, "Show download/install progress", false, false),
    b("update.keep_previous_version", "Keep previous version", true, "Keep the old version for rollback", false, false),
    i("update.keep_versions", "Versions kept", 2, 0, 10, "", "Old versions retained for rollback", false, false),
    b("update.rollback_on_failure", "Roll back on failure", true, "Restore the previous version if install fails", false, false),
    b("update.check_on_startup", "Check on startup", true, "Run an update check shortly after start", false, false),
    i("update.startup_check_delay_s", "Startup check delay", 30, 0, 3600, "s", "Delay before the startup update check", false, false),
    b("update.metered_connection_ok", "Update on metered connection", false, "Allow update downloads on metered connections", false, false),
    i("update.max_download_mb", "Max update download", 2048, 1, 65536, "MB", "Refuse update downloads larger than this", true, false),
    b("update.include_prerelease_notes", "Show prerelease notes", false, "Include preview-channel notes in update prompts", false, false),
    c("update.install_time", "Install time", "on-restart", &["immediately", "on-restart", "manual"], "When a downloaded update is installed", false, false),
    b("backup.enabled", "Backups enabled", true, "Back up config and data automatically", false, false),
    c("backup.schedule", "Backup schedule", "daily", &["hourly", "daily", "weekly", "manual"], "How often automatic backups run", false, false),
    i("backup.retention_count", "Backups kept", 7, 1, 365, "", "Number of backups retained", false, false),
    i("backup.retention_days", "Backup retention", 30, 1, 3650, "days", "Days backups are retained", false, false),
    t("backup.directory", "Backup directory", "", "Backup folder; empty uses the data directory", false, false),
    b("backup.include_config", "Include config", true, "Include configuration in backups", false, false),
    b("backup.include_data", "Include data", true, "Include section data in backups", false, false),
    b("backup.include_monitor", "Include monitor file", false, "Include the bug-monitor file in backups", false, false),
    b("backup.include_secrets", "Include secrets", false, "Include vault secrets (encrypted backups only)", false, false),
    b("backup.encrypt", "Encrypt backups", false, "Encrypt backup archives with a passphrase", false, false),
    c("backup.compression", "Compression", "zstd", &["none", "zip", "zstd"], "Backup archive compression", false, false),
    b("backup.verify_after_write", "Verify after write", true, "Re-read and checksum each backup after writing", false, false),
    b("backup.backup_before_update", "Back up before update", true, "Take a backup before installing an update", false, false),
    b("backup.backup_before_migration", "Back up before migration", true, "Take a backup before data migrations", false, false),
    i("backup.max_backup_mb", "Max backup size", 4096, 1, 262144, "MB", "Refuse backups larger than this", true, false),
    b("backup.notify_on_failure", "Notify on backup failure", true, "Alert when a backup fails", false, false),
    b("backup.restore_confirm", "Confirm restore", true, "Ask before restoring over current data", false, false),
    b("backup.test_restore_monthly", "Monthly restore test", false, "Verify the newest backup restores cleanly each month", false, false),
    b("scheduling.enabled", "Scheduler enabled", true, "Run scheduled jobs", false, false),
    i("scheduling.max_concurrent_jobs", "Concurrent jobs", 4, 1, 64, "jobs", "Scheduled jobs allowed at once", false, false),
    c("scheduling.missed_job_policy", "Missed job policy", "run-once", &["run-once", "skip", "run-all"], "What to do with jobs missed while off", false, false),
    b("scheduling.quiet_hours_enabled", "Quiet hours", false, "Suppress notifications and heavy jobs at night", false, false),
    i("scheduling.quiet_start_hour", "Quiet hours start", 23, 0, 23, "h", "Hour quiet hours begin", false, false),
    i("scheduling.quiet_end_hour", "Quiet hours end", 7, 0, 23, "h", "Hour quiet hours end", false, false),
    c("scheduling.timezone", "Timezone", "system", &["system", "utc", "asia-kabul"], "Timezone schedules are interpreted in", false, false),
    i("scheduling.job_timeout_min", "Job timeout", 30, 1, 1440, "min", "Minutes before a job is stopped", false, false),
    i("scheduling.job_retries", "Job retries", 1, 0, 10, "", "Retries after a failed job", false, false),
    i("scheduling.retry_backoff_s", "Retry backoff", 60, 0, 86400, "s", "Base delay between job retries", false, false),
    b("scheduling.run_on_battery", "Run on battery", true, "Run scheduled jobs on battery power", false, false),
    b("scheduling.defer_heavy_on_battery", "Defer heavy jobs on battery", true, "Postpone heavy jobs until plugged in", false, false),
    i("scheduling.min_battery_percent", "Minimum battery", 20, 0, 100, "%", "Battery level below which jobs defer", false, false),
    b("scheduling.wake_for_jobs", "Wake for jobs", false, "Wake the machine for scheduled jobs where supported", false, false),
    b("scheduling.notify_on_job_failure", "Notify on job failure", true, "Alert when a scheduled job fails", false, false),
    b("scheduling.notify_on_job_success", "Notify on job success", false, "Alert when a scheduled job succeeds", false, false),
    i("scheduling.history_retention_days", "Job history retention", 30, 1, 3650, "days", "Days of job run history kept", false, false),
    c("scheduling.default_priority", "Default job priority", "normal", &["low", "normal", "high"], "Priority for new scheduled jobs", false, false),
    c("agent.mode", "Agent mode", "ask", &["ask", "plan", "full-access"], "How much the agent may do without asking", false, false),
    b("agent.confirm_tool_calls", "Confirm tool calls", true, "Ask before each tool call in ask mode", false, false),
    b("agent.confirm_file_writes", "Confirm file writes", true, "Ask before writing or editing files", false, false),
    b("agent.confirm_shell_commands", "Confirm shell commands", true, "Ask before running shell commands", false, false),
    b("agent.confirm_network", "Confirm network access", true, "Ask before network requests", false, false),
    i("agent.max_steps_per_task", "Max steps per task", 100, 1, 10000, "steps", "Tool steps allowed in one task", false, false),
    i("agent.max_parallel_tools", "Parallel tool calls", 4, 1, 32, "", "Tool calls allowed at the same time", false, false),
    i("agent.task_timeout_min", "Task timeout", 60, 1, 1440, "min", "Minutes before a task is stopped", false, false),
    b("agent.auto_fix_errors", "Auto-fix errors", true, "Let the agent read errors and fix its own work", false, false),
    i("agent.max_fix_attempts", "Max fix attempts", 5, 0, 50, "", "Self-fix attempts before reporting back", false, false),
    b("agent.show_live_activity", "Show live activity", true, "Show live section/tool activity while working", false, false),
    b("agent.show_thinking_summary", "Show thinking summary", true, "Show a short summary of agent reasoning", false, false),
    b("agent.stop_immediately", "Stop immediately", true, "Stop button halts work at once, no finishing step", false, false),
    b("agent.remember_preferences", "Remember preferences", true, "Record stated requirements so they are not forgotten", false, false),
    b("agent.ask_before_publishing", "Ask before publishing", true, "Never publish or release without explicit approval", false, false),
    b("agent.no_model_switching", "Never switch model silently", true, "Keep the selected model; no switch-provider dialogs", false, false),
    c("agent.verbosity", "Reply verbosity", "normal", &["brief", "normal", "detailed"], "How detailed agent replies are", false, false),
    c("agent.reply_language", "Reply language", "fa", &["fa", "en", "ps"], "Language the agent replies in", false, false),
    i("orchestration.max_workers", "Max workers", 8, 1, 64, "workers", "Parallel worker agents allowed", false, false),
    i("orchestration.max_depth", "Max delegation depth", 2, 1, 5, "levels", "How deep worker delegation may nest", false, false),
    c("orchestration.routing", "Task routing", "auto", &["auto", "manual", "round-robin"], "How tasks are assigned to workers", false, false),
    b("orchestration.parallel_by_default", "Parallel by default", true, "Split independent work across workers", false, false),
    b("orchestration.verify_worker_output", "Verify worker output", true, "Check worker results before accepting them", false, false),
    i("orchestration.worker_timeout_min", "Worker timeout", 30, 1, 1440, "min", "Minutes before a worker is stopped", false, false),
    i("orchestration.worker_retries", "Worker retries", 1, 0, 10, "", "Retries for a failed worker task", false, false),
    c("orchestration.failure_policy", "Worker failure policy", "report", &["report", "retry-other", "stop-all"], "What happens when a worker fails", false, false),
    b("orchestration.shared_monitor", "Shared monitor", true, "All workers write to the one unified monitor", false, false),
    b("orchestration.file_ownership", "File ownership lanes", true, "Each worker owns named files; no overlapping edits", false, false),
    b("orchestration.require_evidence", "Require evidence", true, "Workers must report tests/counts, not just claims", false, false),
    b("orchestration.honest_counts", "Honest counts only", true, "Report proven and unproven separately", false, false),
    i("orchestration.queue_limit", "Task queue limit", 100, 1, 10000, "tasks", "Queued tasks allowed before refusing more", false, false),
    c("orchestration.priority", "Orchestration priority", "balanced", &["speed", "balanced", "thoroughness"], "Speed versus thoroughness trade-off", false, false),
    b("orchestration.continue_while_away", "Continue while away", true, "Keep working while the user is offline", false, false),
    b("orchestration.batch_approvals", "Batch approvals", true, "Queue approval steps instead of stalling work", false, false),
    i("orchestration.progress_interval_min", "Progress update interval", 15, 1, 1440, "min", "Minutes between progress summaries", false, false),
    b("orchestration.escalate_blockers", "Escalate blockers", true, "Surface genuine blockers instead of guessing", false, false),
    ]
}

/// Bundled core/orchestration presets. Every preset is validated by tests.
pub fn presets() -> Vec<OptionPreset> {
    vec![
        preset("local-safe-default", "Local safe default", "Loopback only, keys in vault, ask before publishing", vec![
            ("config.bind_address", "loopback".into()),
            ("security.allow_lan_access", false.into()),
            ("security.store_keys_in_vault", true.into()),
            ("agent.ask_before_publishing", true.into()),
        ]),
        preset("hardened-server", "Hardened server", "Auth + TLS + audit, LAN only with authentication", vec![
            ("config.bind_address", "lan".into()),
            ("security.allow_lan_access", true.into()),
            ("security.require_auth", true.into()),
            ("security.tls_enabled", true.into()),
            ("security.tls_cert_source", "file".into()),
            ("security.audit_log", true.into()),
            ("security.rate_limit_per_min", 60i64.into()),
        ]),
        preset("quiet-background", "Quiet background", "Few notifications, quiet hours, batched approvals", vec![
            ("scheduling.quiet_hours_enabled", true.into()),
            ("monitor.daily_summary", true.into()),
            ("scheduling.notify_on_job_success", false.into()),
            ("orchestration.batch_approvals", true.into()),
            ("agent.verbosity", "brief".into()),
        ]),
        preset("developer", "Developer", "Verbose logs, fast checks, plan mode", vec![
            ("config.log_level", "debug".into()),
            ("update.channel", "preview".into()),
            ("agent.mode", "plan".into()),
            ("monitor.min_severity", "info".into()),
        ]),
        preset("always-on-monitor", "Always-on monitor", "Frequent health checks, alerts, auto-restart with a budget", vec![
            ("monitor.health_check_interval_s", 30i64.into()),
            ("monitor.alert_on_critical", true.into()),
            ("monitor.auto_restart_sections", true.into()),
            ("monitor.max_restarts_per_hour", 5i64.into()),
            ("orchestration.continue_while_away", true.into()),
        ]),
        preset("minimal-footprint", "Minimal footprint", "Short retention, small caps, few workers", vec![
            ("config.log_retention_days", 3i64.into()),
            ("monitor.max_file_mb", 10i64.into()),
            ("backup.retention_count", 3i64.into()),
            ("orchestration.max_workers", 2i64.into()),
            ("scheduling.max_concurrent_jobs", 2i64.into()),
        ]),
        preset("team-shared", "Team shared", "LAN gateway with auth, shared monitor, evidence required", vec![
            ("config.bind_address", "lan".into()),
            ("security.allow_lan_access", true.into()),
            ("security.require_auth", true.into()),
            ("orchestration.shared_monitor", true.into()),
            ("orchestration.require_evidence", true.into()),
            ("orchestration.file_ownership", true.into()),
        ]),
        preset("cautious-agent", "Cautious agent", "Confirm everything, small step budget, ask before publishing", vec![
            ("agent.mode", "ask".into()),
            ("agent.confirm_tool_calls", true.into()),
            ("agent.confirm_file_writes", true.into()),
            ("agent.confirm_shell_commands", true.into()),
            ("agent.confirm_network", true.into()),
            ("agent.max_steps_per_task", 50i64.into()),
            ("agent.ask_before_publishing", true.into()),
        ]),
    ]
}

fn cross_validate(map: &OptionMap, errors: &mut Vec<String>) {
    if get_text(map, "config.bind_address") != "loopback"
        && !get_bool(map, "security.require_auth") {
        errors.push("security.require_auth: a non-loopback bind needs authentication".into());
    }
    if get_bool(map, "security.require_auth")
        && get_text(map, "security.auth_mode") == "none" {
        errors.push("security.auth_mode: require_auth needs a real auth mode, not \"none\"".into());
    }
    if get_bool(map, "security.allow_lan_access")
        && get_text(map, "config.bind_address") == "loopback" {
        errors.push("security.allow_lan_access: LAN access needs a non-loopback config.bind_address".into());
    }
    if get_bool(map, "security.tls_enabled")
        && get_text(map, "security.tls_cert_source") == "none" {
        errors.push("security.tls_cert_source: HTTPS needs a certificate source".into());
    }
    if get_bool(map, "security.require_client_cert") && !get_bool(map, "security.mtls_enabled") {
        errors.push("security.require_client_cert: needs security.mtls_enabled".into());
    }
    if get_i64(map, "security.tls_port") == get_i64(map, "config.port")
        && get_bool(map, "security.tls_enabled") {
        errors.push("security.tls_port: must differ from config.port".into());
    }
    if get_bool(map, "update.auto_install") && !get_bool(map, "update.auto_check") {
        errors.push("update.auto_install: needs update.auto_check".into());
    }
    if get_bool(map, "update.auto_download") && !get_bool(map, "update.auto_check") {
        errors.push("update.auto_download: needs update.auto_check".into());
    }
    if get_bool(map, "backup.encrypt") && !get_bool(map, "backup.enabled") {
        errors.push("backup.encrypt: needs backup.enabled".into());
    }
    if get_bool(map, "backup.include_secrets") && !get_bool(map, "backup.encrypt") {
        errors.push("backup.include_secrets: secrets only in encrypted backups".into());
    }
    if get_bool(map, "monitor.webhook_enabled")
        && get_text(map, "monitor.webhook_url").is_empty() {
        errors.push("monitor.webhook_url: webhook alerts need a URL".into());
    }
    if get_bool(map, "scheduling.quiet_hours_enabled")
        && get_i64(map, "scheduling.quiet_start_hour")
            == get_i64(map, "scheduling.quiet_end_hour") {
        errors.push("scheduling.quiet_start_hour: quiet hours need different start and end".into());
    }
    if get_i64(map, "agent.max_parallel_tools")
        > get_i64(map, "orchestration.max_workers") * 4 {
        errors.push("agent.max_parallel_tools: far beyond orchestration.max_workers capacity".into());
    }
    if get_f64(map, "config.startup_delay_s") > 0.0
        && get_bool(map, "update.check_on_startup")
        && get_i64(map, "update.startup_check_delay_s") == 0 {
        errors.push("update.startup_check_delay_s: give the delayed startup time to settle".into());
    }
    if get_text(map, "agent.mode") == "full-access"
        && !get_bool(map, "agent.ask_before_publishing") {
        errors.push("agent.ask_before_publishing: full-access still asks before publishing".into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(v: Vec<(&str, OptValue)>) -> Vec<(String, OptValue)> {
        v.into_iter().map(|(k, x)| (k.to_string(), x)).collect()
    }

    #[test]
    fn registry_shape_is_exact() {
        let all = all_options();
        assert_eq!(all.len(), 144);
        for (group, count) in count_by_group() {
            assert_eq!(count, 18, "group {group}");
        }
        assert_eq!(groups().len(), 8);
        // Unique ids, group matches prefix, defaults inside their own rules.
        let mut ids: Vec<&str> = all.iter().map(|o| o.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), all.len(), "duplicate option ids");
        for o in &all {
            assert_eq!(o.group, o.id.split('.').next().unwrap(), "{}", o.id);
            assert!(!o.label.is_empty() && !o.description.is_empty(), "{}", o.id);
            let mut errors = Vec::new();
            assert!(validate_value(o, &o.default, &mut errors).is_some(),
                    "{} default invalid: {errors:?}", o.id);
        }
        // The full default map passes cross-field validation.
        assert!(validate_options(&[]).is_ok());
        assert_eq!(defaults().len(), 144);
    }

    #[test]
    fn validation_collects_every_error() {
        let errors = validate_options(&pairs(vec![
            ("nope.missing", true.into()),
            ("config.single_instance", OptValue::Text("wrong type".into())),
        ])).unwrap_err();
        assert_eq!(errors.len(), 2, "{errors:?}");
        // Duplicate ids are refused.
        let dup = validate_options(&pairs(vec![
            ("config.single_instance", true.into()), ("config.single_instance", false.into()),
        ])).unwrap_err();
        assert!(dup.iter().any(|e| e.contains("more than once")), "{dup:?}");
    }

    #[test]
    fn presets_all_validate_and_apply() {
        assert_eq!(presets().len(), 8);
        for p in presets() {
            let map = apply_preset(p.id, &[])
                .unwrap_or_else(|e| panic!("preset {} invalid: {e:?}", p.id));
            assert_eq!(map.len(), 144);
            for (k, v) in &p.values {
                // Float presets may be stored coerced; compare loosely there.
                let got = &map[k];
                assert!(got == v || got.as_f64() == v.as_f64(),
                        "preset {} key {k}: {got:?} != {v:?}", p.id);
            }
        }
        assert!(apply_preset("no-such-preset", &[]).is_err());
    }

    #[test]
    fn json_search_schema_and_summary() {
        let map = validate_options_json(&serde_json::json!({ "config.single_instance": false }))
            .expect("json options");
        assert_eq!(map["config.single_instance"].as_bool(), Some(false));
        assert!(validate_options_json(&serde_json::json!([1, 2])).is_err());
        assert!(validate_options_json(&serde_json::json!({ "config.single_instance": [1] })).is_err());
        assert!(!search_options("config").is_empty());
        assert_eq!(search_options("").len(), 144);
        let schema = schema_json();
        assert_eq!(schema["option_count"], 144);
        assert_eq!(schema["options"].as_array().unwrap().len(), 144);
        let summary = options_summary();
        assert_eq!(summary["option_count"], 144);
        assert_eq!(summary["presets"].as_array().unwrap().len(), 8);
    }

    #[test]
    fn diff_reports_only_changes() {
        assert!(diff_from_defaults(&defaults()).is_empty());
        let map = validate_options(&pairs(vec![("config.single_instance", false.into())])).unwrap();
        let diff = diff_from_defaults(&map);
        assert_eq!(diff.len(), 1);
        assert_eq!(diff[0].0, "config.single_instance");
    }

    #[test]
    fn core_specific_validation() {
        for (given, needle) in [
            (vec![("config.port", OptValue::Int(0))], "out of range"),
            (vec![("config.bind_address", OptValue::Text("lan".into()))], "authentication"),
            (vec![("update.auto_install", OptValue::Bool(true)),
                  ("update.auto_check", OptValue::Bool(false))], "auto_check"),
            (vec![("backup.include_secrets", OptValue::Bool(true))], "encrypted"),
            (vec![("monitor.webhook_enabled", OptValue::Bool(true))], "webhook_url"),
            (vec![("monitor.webhook_url", OptValue::Text("ftp://x".into()))], "http"),
        ] {
            let errors = validate_options(&pairs(given)).unwrap_err();
            assert!(errors.iter().any(|e| e.contains(needle)), "{errors:?}");
        }
        // Sensitive values are redacted in diffs, never echoed.
        let map = validate_options(&pairs(vec![
            ("monitor.webhook_enabled", true.into()),
            ("monitor.webhook_url", "https://example.invalid/hook?token=canary".into()),
        ])).unwrap();
        let diff = diff_from_defaults(&map);
        let url = diff.iter().find(|(k, _)| k == "monitor.webhook_url").unwrap();
        assert_eq!(url.1.as_text(), Some("<redacted>"));
        assert_eq!(options_summary()["sensitive"], 1);
    }

}
