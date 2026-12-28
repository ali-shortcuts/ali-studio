//! Configuration validation, bug-monitor export summaries, and log formatting.
//!
//! Everything here is pure and dependency-light (std + serde/serde_json, like
//! the rest of core): validation collects *all* problems instead of stopping
//! at the first one, so a user fixing `unified.json` sees the whole list in
//! one pass. Nothing here reads the environment or the network — in
//! particular `api_key_env` is checked for shape only, never resolved, so a
//! config can be validated on a machine that does not hold the secret.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::path::Path;
use std::str::FromStr;

use super::{now_ms, BugMonitor, Config, ProviderConfig};

/// Lowest accepted provider priority (lower runs first).
pub const MIN_PRIORITY: i32 = 0;
/// Highest accepted provider priority. The built-in echo provider sits at
/// 1000, so the ceiling leaves generous room for fallback ordering while
/// still catching values that are clearly typos (e.g. a pasted timestamp).
pub const MAX_PRIORITY: i32 = 10_000;

/// Provider kinds the rest of the workspace knows how to drive. `echo` is the
/// built-in zero-setup provider from `Config::default`.
pub const KNOWN_PROVIDER_KINDS: [&str; 4] = ["echo", "openai", "anthropic", "website"];

/// One configuration problem. `code` is stable and machine-readable (safe to
/// match on in the UI or in tests); `message` is for humans.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidationProblem {
    /// Stable machine-readable code, e.g. `DUPLICATE_PROVIDER_ID`.
    pub code: String,
    /// Dotted/indexed path to the offending field, e.g. `providers[1].base_url`.
    pub field: String,
    /// Id of the provider the problem belongs to, when it belongs to one and
    /// that provider has a usable id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    /// Human-readable explanation, including the offending value where safe.
    pub message: String,
}

impl ValidationProblem {
    fn new(
        code: &str,
        field: String,
        provider_id: Option<&str>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            code: code.to_string(),
            field,
            provider_id: provider_id.map(str::to_string),
            message: message.into(),
        }
    }
}

impl fmt::Display for ValidationProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {} [{}]", self.field, self.message, self.code)
    }
}

/// Validate a whole config, returning every problem found (empty = valid).
///
/// Order is deterministic: port first, then providers in declaration order,
/// then news feeds. The default config (built-in echo provider, empty
/// `base_url`, priority 1000) validates clean.
pub fn validate_config(config: &Config) -> Vec<ValidationProblem> {
    let mut problems = Vec::new();

    if config.port == 0 {
        problems.push(ValidationProblem::new(
            "PORT_ZERO",
            "port".to_string(),
            None,
            "port must be between 1 and 65535, got 0",
        ));
    }

    if config.providers.is_empty() {
        problems.push(ValidationProblem::new(
            "NO_PROVIDERS",
            "providers".to_string(),
            None,
            "at least one provider is required",
        ));
    } else if !config.providers.iter().any(|p| p.enabled) {
        problems.push(ValidationProblem::new(
            "NO_ENABLED_PROVIDERS",
            "providers".to_string(),
            None,
            "every provider is disabled; enable at least one",
        ));
    }

    // Duplicate ids are compared trimmed and case-insensitively: routing
    // lookups would otherwise be ambiguous between e.g. "OpenAI" and "openai".
    let mut first_seen: HashMap<String, usize> = HashMap::new();
    for (index, provider) in config.providers.iter().enumerate() {
        let normalized = provider.id.trim().to_ascii_lowercase();
        if !normalized.is_empty() {
            if let Some(first) = first_seen.get(&normalized) {
                let safe_id = crate::bug_monitor::safe_stored_identifier(
                    provider.id.trim());
                problems.push(ValidationProblem::new(
                    "DUPLICATE_PROVIDER_ID",
                    format!("providers[{index}].id"),
                    Some(safe_id.as_str()),
                    format!(
                        "provider id {:?} duplicates providers[{first}].id",
                        crate::bug_monitor::redact_text(provider.id.trim())
                    ),
                ));
            } else {
                first_seen.insert(normalized, index);
            }
        }
        validate_provider(index, provider, &mut problems);
    }

    let mut seen_feeds: HashSet<&str> = HashSet::new();
    for (index, feed) in config.news_feeds.iter().enumerate() {
        let field = format!("news_feeds[{index}]");
        if feed.trim().is_empty() {
            problems.push(ValidationProblem::new(
                "EMPTY_NEWS_FEED_URL",
                field,
                None,
                "news feed URL is empty",
            ));
            continue;
        }
        if let Err(reason) = validate_http_url(feed) {
            problems.push(ValidationProblem::new(
                "INVALID_NEWS_FEED_URL",
                field.clone(),
                None,
                format!("invalid news feed URL {:?}: {reason}", crate::bug_monitor::redact_text(feed)),
            ));
        }
        if !seen_feeds.insert(feed.trim()) {
            problems.push(ValidationProblem::new(
                "DUPLICATE_NEWS_FEED",
                field,
                None,
                format!("news feed {:?} is listed more than once", crate::bug_monitor::redact_text(feed)),
            ));
        }
    }

    validate_tls(config, &mut problems);

    problems
}

/// TLS shape checks: port sanity, cert/key must come as a pair, and a
/// self-signed certificate needs at least one host name to cover. File
/// existence is *not* checked here (validation stays pure/offline); the
/// gateway reports unreadable files when it actually starts the listener.
fn validate_tls(config: &Config, problems: &mut Vec<ValidationProblem>) {
    let tls = &config.tls;
    if let Some(port) = tls.port {
        if port == 0 {
            problems.push(ValidationProblem::new(
                "TLS_PORT_ZERO",
                "tls.port".to_string(),
                None,
                "tls.port must be between 1 and 65535, got 0",
            ));
        } else if tls.enabled && port == config.port {
            problems.push(ValidationProblem::new(
                "TLS_PORT_EQUALS_HTTP_PORT",
                "tls.port".to_string(),
                None,
                format!("tls.port {port} equals the HTTP port; HTTPS needs its own port"),
            ));
        }
    }
    if tls.cert_path.is_some() != tls.key_path.is_some() {
        problems.push(ValidationProblem::new(
            "TLS_CERT_KEY_PAIR",
            "tls".to_string(),
            None,
            "tls.cert_path and tls.key_path must be set together (or neither, for self_signed)",
        ));
    }
    for (field, value) in [
        ("tls.cert_path", &tls.cert_path),
        ("tls.key_path", &tls.key_path),
        ("tls.ca_cert_path", &tls.ca_cert_path),
    ] {
        if let Some(v) = value {
            if v.trim().is_empty() {
                problems.push(ValidationProblem::new(
                    "TLS_EMPTY_PATH",
                    field.to_string(),
                    None,
                    format!("{field} is empty"),
                ));
            } else if v.trim() != v {
                // A padded path opens a different (missing) file
                // than the one the user sees in the config.
                problems.push(ValidationProblem::new(
                    "TLS_PADDED_PATH",
                    field.to_string(),
                    None,
                    format!("{field} has leading or trailing whitespace"),
                ));
            }
        }
    }
    if tls.enabled && tls.self_signed && !tls.has_cert_pair()
        && tls.hosts.iter().all(|h| h.trim().is_empty())
    {
        problems.push(ValidationProblem::new(
            "TLS_NO_HOSTS",
            "tls.hosts".to_string(),
            None,
            "tls.hosts must name at least one host for the self-signed certificate",
        ));
    }
    // Derived-port collision: HTTP 65535 has no port+1, so the HTTPS
    // listener would try to bind the HTTP port itself.
    if tls.enabled && tls.port.is_none() && config.port == u16::MAX {
        problems.push(ValidationProblem::new(
            "TLS_PORT_EQUALS_HTTP_PORT",
            "tls.port".to_string(),
            None,
            "tls.port is unset and the HTTP port is 65535, so HTTPS would              collide with HTTP; set tls.port explicitly",
        ));
    }
    // mTLS shape: require_client_cert without a client CA can never
    // authenticate anyone (the listener fails loudly; doctor should
    // name it in validation first), and an empty client CA path is
    // not a CA.
    if tls.require_client_cert && tls.client_ca_path.is_none() {
        problems.push(ValidationProblem::new(
            "TLS_REQUIRE_CLIENT_CERT_WITHOUT_CA",
            "tls.require_client_cert".to_string(),
            None,
            "tls.require_client_cert is true but tls.client_ca_path is unset;              set the client CA or turn require_client_cert off",
        ));
    }
    if let Some(v) = &tls.client_ca_path {
        if v.trim().is_empty() {
            problems.push(ValidationProblem::new(
                "TLS_EMPTY_PATH",
                "tls.client_ca_path".to_string(),
                None,
                "tls.client_ca_path is empty",
            ));
        } else if v.trim() != v {
            problems.push(ValidationProblem::new(
                "TLS_PADDED_PATH",
                "tls.client_ca_path".to_string(),
                None,
                "tls.client_ca_path has leading or trailing whitespace",
            ));
        }
    }
    // Self-signed + a real cert pair is ambiguous: which identity
    // does the listener present? Refuse to guess.
    if tls.enabled && tls.self_signed && tls.has_cert_pair() {
        problems.push(ValidationProblem::new(
            "TLS_SELF_SIGNED_WITH_CERT_PAIR",
            "tls".to_string(),
            None,
            "tls.self_signed is true and cert_path/key_path are also set;              choose one certificate source",
        ));
    }
    // Host entries must be bare hostnames/IPs, not URLs or blanks
    // mixed among valid names (a blank SAN is a broken certificate).
    if tls.enabled && tls.self_signed && !tls.has_cert_pair() {
        let mut seen_hosts: HashSet<String> = HashSet::new();
        for (index, host) in tls.hosts.iter().enumerate() {
            let h = host.trim();
            let field = format!("tls.hosts[{index}]");
            if h.is_empty() {
                if tls.hosts.len() > 1 {
                    problems.push(ValidationProblem::new(
                        "TLS_EMPTY_HOST", field, None,
                        "tls.hosts contains an empty entry",
                    ));
                }
                continue;
            }
            // Bare hostname/IP shape, same rules as URL hosts (a
            // leading `*.` wildcard SAN is allowed): `a..b`, `-bad-`,
            // `999.1.1.1` and `zzz:yyy` used to pass and only fail
            // later, inside certificate generation.
            let bare = h.strip_prefix("*.").unwrap_or(h);
            if h.contains("://") || h.contains('/')
                || h.chars().any(char::is_whitespace)
                || validate_host(bare).is_err() {
                problems.push(ValidationProblem::new(
                    "TLS_INVALID_HOST", field, None,
                    format!("tls host {:?} must be a bare hostname or IP, not a URL",
                        crate::bug_monitor::redact_text(h)),
                ));
            } else if !seen_hosts
                .insert(h.trim_end_matches('.').to_ascii_lowercase()) {
                problems.push(ValidationProblem::new(
                    "TLS_DUPLICATE_HOST", field, None,
                    format!("tls host {:?} is listed more than once",
                        crate::bug_monitor::redact_text(h)),
                ));
            }
        }
    }
}

/// Validate one provider, appending to `problems`. Exposed so a settings UI
/// can check a single provider while it is being edited.
pub fn validate_provider(
    index: usize,
    provider: &ProviderConfig,
    problems: &mut Vec<ValidationProblem>,
) {
    let prefix = format!("providers[{index}]");
    let id = provider.id.trim();
    // A secret-shaped id (a pasted key in the id field) must not ride
    // along verbatim in every problem record for this provider.
    let owner_owned;
    let owner = if id.is_empty() {
        None
    } else if crate::bug_monitor::sanitize_identifier(id) == "redacted" {
        owner_owned = crate::bug_monitor::safe_stored_identifier(id);
        Some(owner_owned.as_str())
    } else {
        Some(id)
    };

    if id.is_empty() {
        problems.push(ValidationProblem::new(
            "EMPTY_PROVIDER_ID",
            format!("{prefix}.id"),
            None,
            "provider id is empty",
        ));
    } else if provider.id != id || !is_valid_provider_id(id) {
        problems.push(ValidationProblem::new(
            "INVALID_PROVIDER_ID",
            format!("{prefix}.id"),
            owner,
            format!(
                "provider id {:?} may only contain letters, digits, '-', '_' and '.' \
                 in alphanumeric segments, with no surrounding whitespace",
                crate::bug_monitor::redact_text(&provider.id)
            ),
        ));
    }

    if !KNOWN_PROVIDER_KINDS.contains(&provider.kind.as_str()) {
        problems.push(ValidationProblem::new(
            "UNKNOWN_PROVIDER_KIND",
            format!("{prefix}.kind"),
            owner,
            format!(
                "unknown provider kind {:?}; expected one of {}",
                crate::bug_monitor::redact_text(&provider.kind),
                KNOWN_PROVIDER_KINDS.join(", ")
            ),
        ));
    }

    // The echo provider is in-process and legitimately has no base URL.
    // Every other kind needs one, and it must be a bare origin/path prefix:
    // no query string or fragment, which would corrupt joined request URLs.
    if provider.base_url.trim().is_empty() {
        if provider.kind != "echo" {
            problems.push(ValidationProblem::new(
                "EMPTY_BASE_URL",
                format!("{prefix}.base_url"),
                owner,
                format!("provider kind {:?} requires a base_url",
                    crate::bug_monitor::redact_text(&provider.kind)),
            ));
        }
    } else if let Err(reason) = validate_base_url(&provider.base_url) {
        problems.push(ValidationProblem::new(
            "INVALID_BASE_URL",
            format!("{prefix}.base_url"),
            owner,
            format!("invalid base_url {:?}: {reason}", crate::bug_monitor::redact_text(&provider.base_url)),
        ));
    }

    if provider.models.is_empty() {
        problems.push(ValidationProblem::new(
            "EMPTY_MODELS",
            format!("{prefix}.models"),
            owner,
            "provider declares no models",
        ));
    }
    let mut seen_models: HashSet<&str> = HashSet::new();
    for (model_index, model) in provider.models.iter().enumerate() {
        let field = format!("{prefix}.models[{model_index}]");
        if model.trim().is_empty() {
            problems.push(ValidationProblem::new(
                "EMPTY_MODEL_NAME",
                field,
                owner,
                "model name is empty",
            ));
            continue;
        }
        if model.trim() != model || model.chars().any(char::is_control)
            || model.chars().count() > 512 {
            problems.push(ValidationProblem::new(
                "INVALID_MODEL_NAME",
                field.clone(),
                owner,
                format!(
                    "model name {:?} has surrounding whitespace, control characters, \
                     or over 512 characters",
                    crate::bug_monitor::redact_text(model)
                ),
            ));
        }
        if !seen_models.insert(model.trim()) {
            problems.push(ValidationProblem::new(
                "DUPLICATE_MODEL",
                field,
                owner,
                format!("model {:?} is listed more than once for this provider",
                    crate::bug_monitor::redact_text(model.trim())),
            ));
        }
    }

    if !(MIN_PRIORITY..=MAX_PRIORITY).contains(&provider.priority) {
        problems.push(ValidationProblem::new(
            "PRIORITY_OUT_OF_RANGE",
            format!("{prefix}.priority"),
            owner,
            format!(
                "priority {} is outside the allowed range {MIN_PRIORITY}..={MAX_PRIORITY}",
                provider.priority
            ),
        ));
    }

    if let Some(env_name) = &provider.api_key_env {
        if !is_valid_env_name(env_name) {
            problems.push(ValidationProblem::new(
                "INVALID_API_KEY_ENV",
                format!("{prefix}.api_key_env"),
                owner,
                format!(
                    "api_key_env {:?} is not a valid environment variable name \
                     (letters, digits and '_', not starting with a digit)",
                    crate::bug_monitor::redact_text(env_name)
                ),
            ));
        }
    }
}

/// True when `validate_config` finds nothing wrong.
pub fn is_valid_config(config: &Config) -> bool {
    validate_config(config).is_empty()
}

/// `Ok(())` for a valid config, otherwise every problem found.
pub fn ensure_valid_config(config: &Config) -> Result<(), Vec<ValidationProblem>> {
    let problems = validate_config(config);
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems)
    }
}

fn is_valid_provider_id(id: &str) -> bool {
    // Punctuation-only / edge-punctuation ids (".", "-", "-._",
    // "a..b") passed the old charset check and then acted as
    // routing keys nobody can type or distinguish.
    !id.is_empty()
        && id.len() <= 128
        && id.split('.').all(|segment| {
            !segment.is_empty()
                && segment.chars().all(|c| {
                    c.is_ascii_alphanumeric() || matches!(c, '-' | '_')
                })
                && segment.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
                && segment.chars().last().is_some_and(|c| c.is_ascii_alphanumeric())
        })
}

fn is_valid_env_name(name: &str) -> bool {
    if name.len() > 128 {
        return false;
    }
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// A provider `base_url`: an http(s) URL with no query string or fragment.
fn validate_base_url(url: &str) -> Result<(), String> {
    if url.contains('?') {
        return Err("base_url must not contain a query string".to_string());
    }
    if url.contains('#') {
        return Err("base_url must not contain a fragment".to_string());
    }
    validate_http_url(url)
}

/// Check that `url` is a well-formed absolute `http://` or `https://` URL.
///
/// This is a shape check, not a reachability check, and it deliberately
/// rejects embedded credentials (`https://user:pass@host/`) so secrets do
/// not end up persisted in config files. Hostnames, `localhost`, IPv4, and
/// bracketed IPv6 literals are accepted; an explicit port must be
/// 1..=65535.
pub fn validate_http_url(url: &str) -> Result<(), String> {
    if url.is_empty() {
        return Err("URL is empty".to_string());
    }
    if url.trim() != url {
        return Err("URL has leading or trailing whitespace".to_string());
    }
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("URL contains whitespace or control characters".to_string());
    }
    if url.contains('\\') {
        return Err("URL contains a backslash; use '/'".to_string());
    }
    // Characters that must be percent-encoded in a URL: a raw
    // HTTP client would otherwise write them verbatim into the
    // request line / headers built from this config value.
    if url.chars().any(|c| matches!(c, '"' | '<' | '>' | '`' | '^' | '{' | '|' | '}')) {
        return Err(
            "URL contains characters that must be percent-encoded".to_string());
    }
    // Every '%' must introduce two hex digits ("%zz" / "%2" are
    // not encodings; fetchers disagree on what they mean).
    let bytes = url.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let ok = i + 2 < bytes.len()
                && bytes[i + 1].is_ascii_hexdigit()
                && bytes[i + 2].is_ascii_hexdigit();
            if !ok {
                return Err("URL contains an invalid percent-encoding".to_string());
            }
            i += 3;
        } else {
            i += 1;
        }
    }

    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| "URL must start with http:// or https://".to_string())?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return Err(format!("unsupported URL scheme {scheme:?}; expected http or https"));
    }
    if rest.is_empty() {
        return Err("URL has no host".to_string());
    }

    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() {
        return Err("URL has no host".to_string());
    }
    if authority.contains('@') {
        return Err(
            "URL must not embed credentials; use api_key_env for secrets".to_string(),
        );
    }

    let (host, port) = split_host_port(authority)?;
    validate_host(host)?;
    if let Some(port) = port {
        if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
            return Err(format!("invalid port {port:?}"));
        }
        let value: u32 = port.parse().map_err(|_| format!("invalid port {port:?}"))?;
        if value == 0 || value > 65_535 {
            return Err(format!("port {value} is outside 1..=65535"));
        }
    }
    Ok(())
}

fn split_host_port(authority: &str) -> Result<(&str, Option<&str>), String> {
    if let Some(rest) = authority.strip_prefix('[') {
        // Bracketed IPv6 literal, optionally followed by :port.
        let (host, after) = rest
            .split_once(']')
            .ok_or_else(|| "IPv6 host is missing its closing ']'".to_string())?;
        if host.is_empty()
            || !host.contains(':')
            || !host.chars().all(|c| c.is_ascii_hexdigit() || matches!(c, ':' | '.'))
        {
            return Err(format!("invalid IPv6 host [{host}]"));
        }
        return match after {
            "" => Ok((host, None)),
            _ => match after.strip_prefix(':') {
                Some(port) => Ok((host, Some(port))),
                None => Err(format!("unexpected {after:?} after IPv6 host")),
            },
        };
    }
    match authority.matches(':').count() {
        0 => Ok((authority, None)),
        1 => {
            let (host, port) = authority.split_once(':').expect("one colon present");
            Ok((host, Some(port)))
        }
        _ => Err("host contains multiple ':'; bracket IPv6 literals like [::1]".to_string()),
    }
}

fn validate_host(host: &str) -> Result<(), String> {
    // Colon form must be a real IPv6 literal (`zzz:yyy` is not a host,
    // however it arrived: URL authority or TLS SAN list).
    if host.contains(':') {
        return if host.parse::<std::net::Ipv6Addr>().is_ok() {
            Ok(())
        } else {
            Err(format!("host {host:?} is not a valid IPv6 address"))
        };
    }
    if host.is_empty() {
        return Err("URL has no host".to_string());
    }
    // One trailing dot (fully-qualified form) is fine.
    let host = host.strip_suffix('.').unwrap_or(host);
    if host.is_empty() {
        return Err("URL has no host".to_string());
    }
    if host.len() > 253 {
        return Err(format!("host {host:?} is longer than 253 characters"));
    }
    // All-numeric dotted form is an IPv4 attempt: 999.1.1.1 is not a
    // hostname that will resolve, it is a typo. Only the canonical
    // dotted quad is accepted: resolvers also honour octal
    // (`0177.0.0.1`), short (`127.1`), single-number (`2130706433`)
    // and hex (`0x7f000001`) spellings, and every one of those is a
    // way to spell a private/metadata address past a checker that
    // only recognises the canonical form (wave 15).
    let labels: Vec<&str> = host.split('.').collect();
    let numeric_label = |l: &str| !l.is_empty()
        && (l.bytes().all(|b| b.is_ascii_digit())
            || (l.len() > 2 && (l.starts_with("0x") || l.starts_with("0X"))
                && l[2..].bytes().all(|b| b.is_ascii_hexdigit())));
    if labels.iter().all(|l| numeric_label(l)) {
        let canonical = labels.len() == 4 && labels.iter().all(|l| {
            l.bytes().all(|b| b.is_ascii_digit())
                && (l.len() == 1 || !l.starts_with('0'))
                && l.parse::<u32>().map(|v| v <= 255).unwrap_or(false)
        });
        if canonical {
            return Ok(());
        }
        return Err(format!(
            "host {host:?} is not a canonical IPv4 address              (octal/hex/short numeric forms are refused)"));
    }
    for label in labels {
        if label.is_empty() {
            return Err(format!("host {host:?} contains an empty label"));
        }
        if label.len() > 63 {
            return Err(format!("host label {label:?} is longer than 63 characters"));
        }
        if label.starts_with('-') || label.ends_with('-') {
            return Err(format!("host label {label:?} must not start or end with '-'"));
        }
        if !label
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        {
            return Err(format!("host {host:?} contains invalid characters"));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Bug-monitor export summary
// ---------------------------------------------------------------------------

/// Bucket name used for records whose `section`/`code` is missing or not a
/// string, so they stay visible in the counts instead of vanishing.
pub const MISSING_FIELD: &str = "<missing>";

/// Count for one (section, code) pair.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SectionCodeCount {
    pub section: String,
    pub code: String,
    pub count: usize,
}

/// Aggregated view of a bug-monitor JSONL file, suitable for exporting or
/// sending back whole alongside `bugs.jsonl` itself.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BugSummary {
    /// Non-blank lines seen.
    pub total_lines: usize,
    /// Lines that parsed as JSON objects.
    pub parsed: usize,
    /// Lines that were not JSON objects (counted, never fatal).
    pub malformed: usize,
    /// Blank/whitespace-only lines skipped.
    pub blank_lines: usize,
    /// Record counts keyed by `section`.
    pub by_section: BTreeMap<String, usize>,
    /// Record counts keyed by `code`.
    pub by_code: BTreeMap<String, usize>,
    /// Record counts keyed by section, then code.
    pub by_section_code: BTreeMap<String, BTreeMap<String, usize>>,
    /// Smallest `ts_ms` among parsed records, when any record carried one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_ts_ms: Option<u64>,
    /// Largest `ts_ms` among parsed records, when any record carried one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_ts_ms: Option<u64>,
    /// Record counts keyed by event `kind` (particle-level taxonomy).
    #[serde(default)]
    pub by_kind: BTreeMap<String, usize>,
    #[serde(default)]
    pub by_outcome: BTreeMap<String, usize>,
    /// Error counts by root-cause category.
    #[serde(default)]
    pub by_category: BTreeMap<String, usize>,
    /// Root-cause code counts via causality chains (see bug_monitor).
    #[serde(default)]
    pub root_causes: BTreeMap<String, usize>,
    /// Error codes the monitor could not confidently classify.
    #[serde(default)]
    pub low_confidence_causes: BTreeMap<String, usize>,
    /// Missing seq ranges `[from, to]` — events the monitor missed.
    #[serde(default)]
    pub seq_gaps: Vec<[u64; 2]>,
    #[serde(default)]
    pub seq_gap_count: u64,
    #[serde(default)]
    pub duplicate_seqs: Vec<u64>,
    /// Correlation ids started but never finished (hung/abandoned).
    #[serde(default)]
    pub open_operations: Vec<String>,
    /// Built-in sections with zero records (blind spots).
    #[serde(default)]
    pub sections_missing: Vec<String>,
    /// `section/kind` combos outside the expected taxonomy.
    #[serde(default)]
    pub taxonomy_violations: BTreeMap<String, usize>,
}

impl BugSummary {
    /// (section, code) counts, most frequent first; ties break by section
    /// then code so exports are stable between runs.
    pub fn top_section_codes(&self) -> Vec<SectionCodeCount> {
        let mut counts: Vec<SectionCodeCount> = self
            .by_section_code
            .iter()
            .flat_map(|(section, codes)| {
                codes.iter().map(move |(code, count)| SectionCodeCount {
                    section: section.clone(),
                    code: code.clone(),
                    count: *count,
                })
            })
            .collect();
        counts.sort_by(|a, b| {
            b.count
                .cmp(&a.count)
                .then_with(|| a.section.cmp(&b.section))
                .then_with(|| a.code.cmp(&b.code))
        });
        counts
    }

    /// Pretty-printed JSON export of this summary.
    pub fn to_pretty_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".to_string())
    }

    /// Plain-text export: headline counts, then per-section/code breakdown.
    pub fn render_text(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "bug monitor summary: {} record(s), {} malformed line(s), {} blank line(s)\n",
            self.parsed, self.malformed, self.blank_lines
        ));
        if let (Some(first), Some(last)) = (self.first_ts_ms, self.last_ts_ms) {
            out.push_str(&format!("time range (ts_ms): {first}..={last}\n"));
        }
        if !self.by_section.is_empty() {
            out.push_str("by section:\n");
            for (section, count) in &self.by_section {
                out.push_str(&format!("  {section}: {count}\n"));
            }
        }
        if !self.by_code.is_empty() {
            out.push_str("by code:\n");
            for (code, count) in &self.by_code {
                out.push_str(&format!("  {code}: {count}\n"));
            }
        }
        let pairs = self.top_section_codes();
        if !pairs.is_empty() {
            out.push_str("by section/code:\n");
            for pair in pairs {
                out.push_str(&format!("  {}/{}: {}\n", pair.section, pair.code, pair.count));
            }
        }
        if !self.root_causes.is_empty() {
            out.push_str("root causes (via causality chains):\n");
            for (code, count) in &self.root_causes {
                out.push_str(&format!("  {code}: {count}\n"));
            }
        }
        if self.seq_gap_count > 0 {
            out.push_str(&format!(
                "missed events (seq gaps): {} in {:?}\n", self.seq_gap_count, self.seq_gaps));
        }
        if !self.open_operations.is_empty() {
            out.push_str(&format!(
                "open operations (started, never finished): {}\n",
                self.open_operations.join(", ")));
        }
        if !self.sections_missing.is_empty() {
            out.push_str(&format!(
                "sections with no records (blind spots): {}\n",
                self.sections_missing.join(", ")));
        }
        out
    }

    /// Compatibility alias: shipped output is English-only.
    pub fn render_text_fa(&self) -> String { self.render_text() }

    /// Compatibility alias: shipped output is English-only.
    pub fn render_bilingual(&self) -> String { self.render_text() }
}

/// Summarize bug-monitor JSONL text (one JSON object per line, as written by
/// [`BugMonitor::record`]). Malformed lines are counted, not fatal; records
/// missing `section`/`code` fall into the [`MISSING_FIELD`] bucket.
pub fn summarize_bug_jsonl(text: &str) -> BugSummary {
    let mut summary = BugSummary::default();
    for line in text.lines() {
        if line.trim().is_empty() {
            summary.blank_lines += 1;
            continue;
        }
        summary.total_lines += 1;
        let value: serde_json::Value = match serde_json::from_str::<serde_json::Value>(line) {
            Ok(value) if value.is_object() => value,
            _ => {
                summary.malformed += 1;
                continue;
            }
        };
        summary.parsed += 1;

        let section = string_field(&value, "section");
        let code = string_field(&value, "code");
        *summary.by_section.entry(section.clone()).or_insert(0) += 1;
        *summary.by_code.entry(code.clone()).or_insert(0) += 1;
        *summary
            .by_section_code
            .entry(section)
            .or_default()
            .entry(code)
            .or_insert(0) += 1;

        if let Some(ts) = value.get("ts_ms").and_then(serde_json::Value::as_u64) {
            summary.first_ts_ms = Some(summary.first_ts_ms.map_or(ts, |first| first.min(ts)));
            summary.last_ts_ms = Some(summary.last_ts_ms.map_or(ts, |last| last.max(ts)));
        }
    }
    // Deep diagnostics (gaps, chains, taxonomy, root causes) come from
    // the monitor's own audit engine so the two summaries never diverge.
    let deep = crate::bug_monitor::summarize_events(
        text, &crate::bug_monitor::SummaryFilter::default());
    summary.by_kind = deep.by_kind;
    summary.by_outcome = deep.by_outcome;
    summary.by_category = deep.by_category;
    summary.root_causes = deep.root_causes;
    summary.low_confidence_causes = deep.low_confidence_causes;
    summary.seq_gaps = deep.seq_gaps;
    summary.seq_gap_count = deep.seq_gap_count;
    summary.duplicate_seqs = deep.duplicate_seqs;
    summary.open_operations = deep.open_operations;
    summary.sections_missing = deep.sections_missing;
    summary.taxonomy_violations = deep.taxonomy_violations;
    summary
}

fn string_field(value: &serde_json::Value, key: &str) -> String {
    // Read-side leak barrier, same as the monitor summary: a
    // hand-edited section/code carrying message text or a secret
    // shape enters the export only as `redacted-<hash8>`.
    match value.get(key).and_then(serde_json::Value::as_str) {
        Some(text) if !text.trim().is_empty() =>
            crate::bug_monitor::safe_stored_identifier(text),
        _ => MISSING_FIELD.to_string(),
    }
}

/// Summarize a bug-monitor JSONL file. A missing file is an `io::Error` so
/// callers can tell "no bugs recorded yet" apart from "file unreadable";
/// use [`summarize_bug_monitor`] for the monitor's own path.
pub fn summarize_bug_file(path: impl AsRef<Path>) -> std::io::Result<BugSummary> {
    let text = std::fs::read_to_string(path)?;
    Ok(summarize_bug_jsonl(&text))
}

/// Summarize the file behind a [`BugMonitor`]; a not-yet-created file yields
/// an empty summary rather than an error.
pub fn summarize_bug_monitor(monitor: &BugMonitor) -> std::io::Result<BugSummary> {
    match summarize_bug_file(&monitor.path) {
        Ok(summary) => Ok(summary),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(BugSummary::default()),
        Err(err) => Err(err),
    }
}

/// JSON export of a monitor's summary, ready to write next to `bugs.jsonl`.
pub fn export_bug_summary_json(monitor: &BugMonitor) -> std::io::Result<String> {
    Ok(summarize_bug_monitor(monitor)?.to_pretty_json())
}

// ---------------------------------------------------------------------------
// Log line formatting
// ---------------------------------------------------------------------------

/// Severity for [`format_log_line`], ordered least to most severe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum LogLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

impl LogLevel {
    /// Uppercase label used in formatted lines, e.g. `WARN`.
    pub fn as_str(&self) -> &'static str {
        match self {
            LogLevel::Trace => "TRACE",
            LogLevel::Debug => "DEBUG",
            LogLevel::Info => "INFO",
            LogLevel::Warn => "WARN",
            LogLevel::Error => "ERROR",
        }
    }
}

impl fmt::Display for LogLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for LogLevel {
    type Err = String;

    /// Case-insensitive; also accepts `warning` and `err`.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text.trim().to_ascii_lowercase().as_str() {
            "trace" => Ok(LogLevel::Trace),
            "debug" => Ok(LogLevel::Debug),
            "info" => Ok(LogLevel::Info),
            "warn" | "warning" => Ok(LogLevel::Warn),
            "error" | "err" => Ok(LogLevel::Error),
            _ => Err("unknown log level".to_string()),
        }
    }
}

/// Format one log line stamped with the current time:
/// `[<ts_ms>] <LEVEL> [<section>] <message>`.
pub fn format_log_line(level: LogLevel, section: &str, message: &str) -> String {
    format_log_line_at(now_ms(), level, section, message)
}

/// [`format_log_line`] with an explicit timestamp (deterministic; for tests
/// and for re-formatting stored records). The result is always a single
/// line: newlines in the message are escaped as `\n`, and whitespace in the
/// section collapses to `-` (empty section becomes `core`).
pub fn format_log_line_at(ts_ms: u128, level: LogLevel, section: &str, message: &str) -> String {
    format!(
        "[{ts_ms}] {} [{}] {}",
        level.as_str(),
        sanitize_section(section),
        sanitize_message(message)
    )
}

/// Structured variant of [`format_log_line_at`]: one JSON object per line,
/// field-compatible with bug-monitor records (`ts_ms`, `section`).
pub fn format_log_json_at(ts_ms: u128, level: LogLevel, section: &str, message: &str) -> String {
    let ts = u64::try_from(ts_ms).unwrap_or(u64::MAX);
    serde_json::json!({
        "ts_ms": ts,
        "level": level.as_str(),
        "section": sanitize_section(section),
        "message": sanitize_message(message),
    })
    .to_string()
}

fn sanitize_section(section: &str) -> String {
    // A section label is an identifier surface: the write-side
    // sanitizer refuses secret assignments/shapes and addresses
    // whole (`token=<value>` leaked verbatim before, wave 16) and
    // collapses brackets/whitespace so a label cannot forge a
    // second log line's `[LEVEL]` prefix.
    let cleaned = crate::bug_monitor::sanitize_identifier(section);
    if cleaned == "redacted" {
        if section.trim().is_empty() {
            "core".to_string()
        } else {
            crate::bug_monitor::safe_stored_identifier(section.trim())
        }
    } else {
        cleaned
    }
}

fn sanitize_message(message: &str) -> String {
    // Log lines obey the same privacy rule as bugs.jsonl: secrets and
    // credentials in a message are redacted, never printed verbatim.
    let cleaned = crate::bug_monitor::redact_text(message)
        .replace("\r\n", "\\n")
        .replace('\n', "\\n")
        .replace('\r', "\\n");
    if cleaned.is_empty() {
        "(no message)".to_string()
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider(id: &str) -> ProviderConfig {
        ProviderConfig {
            id: id.to_string(),
            kind: "openai".to_string(),
            base_url: "https://api.example.com/v1".to_string(),
            api_key_env: Some("EXAMPLE_API_KEY".to_string()),
            models: vec!["model-1".to_string()],
            priority: 100,
            enabled: true,
        }
    }

    fn codes(problems: &[ValidationProblem]) -> Vec<&str> {
        problems.iter().map(|p| p.code.as_str()).collect()
    }

    #[test]
    fn default_config_is_valid() {
        let config = Config::default();
        assert_eq!(validate_config(&config), Vec::new());
        assert!(is_valid_config(&config));
        assert!(ensure_valid_config(&config).is_ok());
    }

    #[test]
    fn same_priority_rotation_defaults_off_and_validates_on() {
        // Absent from unified.json => strict priority (default off).
        assert!(!Config::default().same_priority_rotation);
        let absent: Config = serde_json::from_str(r#"{"port":8787}"#).unwrap();
        assert!(!absent.same_priority_rotation);
        // Opt-in parses and needs no validation rule of its own (a bool
        // has no invalid shape); equal priorities are already legal.
        let mut config = Config::default();
        config.same_priority_rotation = true;
        config.providers.push(config.providers[0].clone());
        config.providers[1].id = "builtin-echo-2".to_string();
        assert!(validate_config(&config).is_empty());
        let parsed: Config =
            serde_json::from_str(r#"{"same_priority_rotation":true}"#).unwrap();
        assert!(parsed.same_priority_rotation);
    }

    #[test]
    fn collects_all_problems_in_one_pass() {
        let mut duplicate = provider("dup");
        duplicate.models = Vec::new(); // EMPTY_MODELS
        duplicate.base_url = "ftp://example.com".to_string(); // INVALID_BASE_URL
        duplicate.priority = -5; // PRIORITY_OUT_OF_RANGE

        let mut broken = provider("DUP"); // DUPLICATE_PROVIDER_ID (case-insensitive)
        broken.kind = "mystery".to_string(); // UNKNOWN_PROVIDER_KIND
        broken.base_url = String::new(); // EMPTY_BASE_URL
        broken.models = vec!["m".to_string(), "m".to_string(), " ".to_string()];
        broken.priority = MAX_PRIORITY + 1; // PRIORITY_OUT_OF_RANGE
        broken.api_key_env = Some("9BAD-NAME".to_string()); // INVALID_API_KEY_ENV

        let config = Config {
            port: 0,
            providers: vec![duplicate, broken],
            news_feeds: vec![
                "not a url".to_string(),
                "https://example.com/feed.xml".to_string(),
                "https://example.com/feed.xml".to_string(),
            ],
            tls: Default::default(),
            ..Default::default()
        };

        let problems = validate_config(&config);
        let found = codes(&problems);
        for expected in [
            "PORT_ZERO",
            "DUPLICATE_PROVIDER_ID",
            "EMPTY_MODELS",
            "INVALID_BASE_URL",
            "PRIORITY_OUT_OF_RANGE",
            "UNKNOWN_PROVIDER_KIND",
            "EMPTY_BASE_URL",
            "DUPLICATE_MODEL",
            "EMPTY_MODEL_NAME",
            "INVALID_API_KEY_ENV",
            "INVALID_NEWS_FEED_URL",
            "DUPLICATE_NEWS_FEED",
        ] {
            assert!(found.contains(&expected), "missing {expected} in {found:?}");
        }
        // Both out-of-range priorities are reported, not just the first.
        assert_eq!(
            found.iter().filter(|c| **c == "PRIORITY_OUT_OF_RANGE").count(),
            2
        );
        assert!(ensure_valid_config(&config).is_err());
    }

    #[test]
    fn empty_and_all_disabled_provider_lists_are_flagged() {
        let empty = Config { port: 8787, providers: Vec::new(), news_feeds: Vec::new(), tls: Default::default(), ..Default::default() };
        assert_eq!(codes(&validate_config(&empty)), vec!["NO_PROVIDERS"]);

        let mut disabled = provider("only");
        disabled.enabled = false;
        let config = Config { port: 8787, providers: vec![disabled], news_feeds: Vec::new(), tls: Default::default(), ..Default::default() };
        assert_eq!(codes(&validate_config(&config)), vec!["NO_ENABLED_PROVIDERS"]);
    }

    #[test]
    fn priority_boundaries() {
        for (priority, valid) in
            [(MIN_PRIORITY, true), (MAX_PRIORITY, true), (MIN_PRIORITY - 1, false), (MAX_PRIORITY + 1, false)]
        {
            let mut p = provider("p");
            p.priority = priority;
            let config = Config { port: 8787, providers: vec![p], news_feeds: Vec::new(), tls: Default::default(), ..Default::default() };
            assert_eq!(is_valid_config(&config), valid, "priority {priority}");
        }
    }

    #[test]
    fn provider_id_shape() {
        for (id, expected) in [
            ("", Some("EMPTY_PROVIDER_ID")),
            ("  ", Some("EMPTY_PROVIDER_ID")),
            ("has space", Some("INVALID_PROVIDER_ID")),
            (" padded", Some("INVALID_PROVIDER_ID")),
            ("slash/id", Some("INVALID_PROVIDER_ID")),
            ("good-id_1.2", None),
        ] {
            let config =
                Config { port: 8787, providers: vec![provider(id)], news_feeds: Vec::new(), tls: Default::default(), ..Default::default() };
            let problems = validate_config(&config);
            match expected {
                Some(code) => assert!(codes(&problems).contains(&code), "id {id:?}: {problems:?}"),
                None => assert!(problems.is_empty(), "id {id:?}: {problems:?}"),
            }
        }
    }

    #[test]
    fn url_shape_checks() {
        for good in [
            "https://api.example.com/v1",
            "http://localhost:8787",
            "http://127.0.0.1:11434/v1",
            "https://example.com./feed?x=1",
            "http://[::1]:8080/v1",
            "https://sub.domain.example.co.uk",
        ] {
            assert!(validate_http_url(good).is_ok(), "{good}");
        }
        for bad in [
            "",
            "example.com",
            "ftp://example.com",
            "https://",
            "https:///path",
            "https://exa mple.com",
            " https://example.com",
            "https://user:pass@example.com",
            "http://localhost:0",
            "http://localhost:99999",
            "http://localhost:notaport",
            "http://localhost:",
            "http://exa..mple.com",
            "http://-bad.example.com",
            "http://::1/v1",
            "https:\\\\example.com",
            // Non-canonical IP spellings resolvers honour (SSRF bypass).
            "http://0177.0.0.1/admin",
            "http://127.1/admin",
            "http://2130706433/admin",
            "http://0x7f000001/admin",
            "http://0x7f.0.0.1/admin",
            "http://3232235521/admin",
        ] {
            assert!(validate_http_url(bad).is_err(), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn base_url_rejects_query_and_fragment_but_feed_allows_query() {
        let mut p = provider("p");
        p.base_url = "https://api.example.com/v1?key=abc".to_string();
        let config = Config {
            port: 8787,
            providers: vec![p],
            news_feeds: vec!["https://example.com/feed.xml?lang=fa".to_string()],
            tls: Default::default(),
            ..Default::default()
        };
        let problems = validate_config(&config);
        assert_eq!(codes(&problems), vec!["INVALID_BASE_URL"]);
        assert_eq!(problems[0].field, "providers[0].base_url");
        assert_eq!(problems[0].provider_id.as_deref(), Some("p"));
    }

    #[test]
    fn tls_shape_checks() {
        let mut config = Config::default();
        assert!(validate_config(&config).is_empty());
        config.tls.enabled = true;
        config.tls.self_signed = true;
        assert!(validate_config(&config).is_empty());
        config.tls.port = Some(config.port);
        config.tls.cert_path = Some("cert.pem".into());
        let problems = validate_config(&config);
        let found = codes(&problems);
        assert!(found.contains(&"TLS_PORT_EQUALS_HTTP_PORT"), "{found:?}");
        assert!(found.contains(&"TLS_CERT_KEY_PAIR"), "{found:?}");
        config.tls.port = Some(0);
        config.tls.key_path = Some("key.pem".into());
        let problems = validate_config(&config);
        let found = codes(&problems);
        assert!(found.contains(&"TLS_PORT_ZERO"), "{found:?}");
        assert!(found.contains(&"TLS_SELF_SIGNED_WITH_CERT_PAIR"), "{found:?}");
    }

    #[test]
    fn bug_summary_counts_by_section_and_code() {
        let text = concat!(
            "{\"ts_ms\":300,\"section\":\"gateway\",\"code\":\"UPSTREAM_TIMEOUT\",\"detail\":\"a\"}\n",
            "{\"ts_ms\":100,\"section\":\"gateway\",\"code\":\"UPSTREAM_TIMEOUT\",\"detail\":\"b\"}\n",
            "{\"ts_ms\":200,\"section\":\"website\",\"code\":\"SIGN_IN_REQUIRED\",\"detail\":\"c\"}\n",
            "{\"section\":\"gateway\"}\n",
            "not json at all\n",
            "[1,2,3]\n",
            "\n",
            "   \n",
        );
        let summary = summarize_bug_jsonl(text);
        assert_eq!(summary.total_lines, 6);
        assert_eq!(summary.parsed, 4);
        assert_eq!(summary.malformed, 2);
        assert_eq!(summary.blank_lines, 2);
        assert_eq!(summary.by_section.get("gateway"), Some(&3));
        assert_eq!(summary.by_section.get("website"), Some(&1));
        assert_eq!(summary.by_code.get("UPSTREAM_TIMEOUT"), Some(&2));
        assert_eq!(summary.by_code.get(MISSING_FIELD), Some(&1));
        assert_eq!(
            summary.by_section_code["gateway"]["UPSTREAM_TIMEOUT"], 2
        );
        assert_eq!(summary.first_ts_ms, Some(100));
        assert_eq!(summary.last_ts_ms, Some(300));

        let top = summary.top_section_codes();
        assert_eq!(top[0].section, "gateway");
        assert_eq!(top[0].code, "UPSTREAM_TIMEOUT");
        assert_eq!(top[0].count, 2);

        let json = summary.to_pretty_json();
        assert!(json.contains("\"by_section\""));
        let rendered = summary.render_text();
        assert!(rendered.contains("gateway/UPSTREAM_TIMEOUT: 2"));
        assert!(rendered.contains("2 malformed"));
    }

    #[test]
    fn bug_summary_of_empty_input_is_empty() {
        let summary = summarize_bug_jsonl("");
        assert_eq!(summary, BugSummary::default());
        assert!(summary.top_section_codes().is_empty());
        assert!(summary.render_text().contains("0 record(s)"));
    }

    #[test]
    fn bug_summary_reads_monitor_file_and_tolerates_missing() {
        let path = std::env::temp_dir().join(format!(
            "unified-validate-test-{}-{}.jsonl",
            std::process::id(),
            now_ms()
        ));
        let monitor = BugMonitor::with_path(path.clone());

        // Not created yet: empty summary, not an error.
        assert_eq!(summarize_bug_monitor(&monitor).unwrap(), BugSummary::default());
        assert!(summarize_bug_file(&path).is_err());

        std::fs::write(
            &path,
            "{\"ts_ms\":1,\"section\":\"news\",\"code\":\"FEED_DOWN\",\"detail\":\"x\"}\n",
        )
        .unwrap();
        let summary = summarize_bug_monitor(&monitor).unwrap();
        assert_eq!(summary.parsed, 1);
        assert_eq!(summary.by_section.get("news"), Some(&1));
        assert!(export_bug_summary_json(&monitor).unwrap().contains("\"news\""));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn log_line_format_is_single_line_and_stable() {
        assert_eq!(
            format_log_line_at(1_700_000_000_000, LogLevel::Info, "gateway", "listening"),
            "[1700000000000] INFO [gateway] listening"
        );
        assert_eq!(
            format_log_line_at(5, LogLevel::Error, "  ", "first\nsecond\r\nthird"),
            "[5] ERROR [core] first\\nsecond\\nthird"
        );
        assert_eq!(
            format_log_line_at(5, LogLevel::Warn, "website arena", ""),
            "[5] WARN [website-arena] (no message)"
        );
        // The now-stamped variant keeps the same shape.
        let line = format_log_line(LogLevel::Debug, "core", "tick");
        assert!(line.contains("] DEBUG [core] tick"), "{line}");
        assert!(!line.contains('\n'));
    }

    #[test]
    fn log_json_and_level_parsing() {
        let json = format_log_json_at(42, LogLevel::Warn, "news", "feed down");
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["ts_ms"], 42);
        assert_eq!(value["level"], "WARN");
        assert_eq!(value["section"], "news");
        assert_eq!(value["message"], "feed down");

        assert_eq!("info".parse::<LogLevel>().unwrap(), LogLevel::Info);
        assert_eq!(" WARNING ".parse::<LogLevel>().unwrap(), LogLevel::Warn);
        assert_eq!("err".parse::<LogLevel>().unwrap(), LogLevel::Error);
        assert!("loud".parse::<LogLevel>().is_err());
        assert!(LogLevel::Trace < LogLevel::Error);
        assert_eq!(LogLevel::Info.to_string(), "INFO");
    }

    #[test]
    fn bug_summary_deep_diagnostics_english_only() {
        let text = concat!(
            "{\"seq\":1,\"ts_ms\":1,\"section\":\"gateway\",\"kind\":\"gateway\",\"operation\":\"chat\",\"phase\":\"start\",\"correlation_id\":\"c1\"}\n",
            "{\"seq\":3,\"ts_ms\":2,\"section\":\"gateway\",\"kind\":\"gateway\",\"operation\":\"chat\",\"phase\":\"error\",\"correlation_id\":\"c1\",\"code\":\"GATEWAY_HTTP_502\",\"cause\":{\"code\":\"GATEWAY_HTTP_502\",\"category\":\"network\",\"confidence\":\"medium\"}}\n",
        );
        let summary = summarize_bug_jsonl(text);
        assert_eq!(summary.seq_gaps, vec![[2, 2]]);
        assert_eq!(summary.seq_gap_count, 1);
        assert_eq!(summary.by_kind["gateway"], 2);
        assert_eq!(summary.by_category["network"], 1);
        assert_eq!(summary.root_causes["GATEWAY_HTTP_502"], 1);
        assert!(summary.sections_missing.contains(&"website".to_string()));
        assert!(summary.render_text().contains("missed events"));
        let fa = summary.render_text_fa();
        assert!(fa.contains("root causes"), "{fa}"); assert_eq!(fa, summary.render_text());
        assert!(summary.render_bilingual().contains("root causes"));
        // Empty input stays the empty summary (no fake blind spots).
        assert_eq!(summarize_bug_jsonl(""), BugSummary::default());
    }

    #[test]
    fn log_and_config_messages_never_echo_secrets() {
        let line = format_log_line_at(5, LogLevel::Error, "gateway",
            "upstream failed api_key=sk-abcdefghijklmnopqrstuvwxyz0123 password is hunter2value");
        assert!(!line.contains("sk-abcdefghijklmnopqrstuvwxyz0123"), "{line}");
        assert!(!line.contains("hunter2value"), "{line}");
        let json = format_log_json_at(5, LogLevel::Error, "news",
            "feed https://x.example/rss?token=abc123secret down");
        assert!(!json.contains("abc123secret"), "{json}");

        let config = Config {
            port: 8787,
            providers: vec![provider("p")],
            news_feeds: vec!["ftp://x.example/rss?token=abc123secret".to_string()],
            tls: Default::default(),
            ..Default::default()
        };
        let problems = validate_config(&config);
        assert!(problems.iter().all(|p| !p.message.contains("abc123secret")),
            "{problems:?}");

        // A key pasted into the model/id field, and a secret-shaped
        // log section, must not echo verbatim either (wave 15).
        let mut p = provider("sk-abcdefghijklmnopqrstuvwxyz0123");
        p.models = vec!["sk-abcdefghijklmnopqrstuvwxyz0123 ".to_string()];
        let config = Config { providers: vec![p], ..Default::default() };
        let problems = validate_config(&config);
        let rendered = format!("{problems:?}");
        assert!(!rendered.contains("sk-abcdefghijklmnopqrstuvwxyz0123"),
            "{rendered}");
        let line = format_log_line_at(5, LogLevel::Info,
            "sk-abcdefghijklmnopqrstuvwxyz0123", "tick");
        assert!(!line.contains("sk-abcdefghijklmnopqrstuvwxyz0123"), "{line}");
        let line = format_log_line_at(5, LogLevel::Info,
            "canary.user@example.com", "tick");
        assert!(!line.contains("canary.user@"), "{line}");
    }

    #[test]
    fn wave10_config_doctor_edges() {
        // mTLS require without CA, derived-port collision, bad hosts.
        let mut config = Config::default();
        config.tls.enabled = true;
        config.tls.require_client_cert = true;
        assert!(codes(&validate_config(&config))
            .contains(&"TLS_REQUIRE_CLIENT_CERT_WITHOUT_CA"));
        config.tls.client_ca_path = Some("  ".into());
        assert!(codes(&validate_config(&config)).contains(&"TLS_EMPTY_PATH"));

        let mut config = Config::default();
        config.port = u16::MAX;
        config.tls.enabled = true;
        config.tls.self_signed = true;
        config.tls.hosts = vec!["https://example.com".into(), "Example.com".into(),
                                "example.com".into(), "".into()];
        let problems = validate_config(&config);
        let found = codes(&problems);
        for code in ["TLS_PORT_EQUALS_HTTP_PORT", "TLS_INVALID_HOST",
                     "TLS_DUPLICATE_HOST", "TLS_EMPTY_HOST"] {
            assert!(found.contains(&code), "{code} in {found:?}");
        }
        // IPv4 typo and overlong labels are not hostnames.
        assert!(validate_http_url("https://999.1.1.1/v1").is_err());
        assert!(validate_http_url("https://192.168.1.1/v1").is_ok());
        assert!(validate_http_url(&format!("https://{}.example.com/", "a".repeat(64))).is_err());
    }

    #[test]
    fn wave13_tls_host_shapes_validated() {
        let mut config = Config::default();
        config.tls.enabled = true;
        config.tls.self_signed = true;
        config.tls.hosts = vec![
            "a..b".into(), "-bad-".into(), "999.1.1.1".into(),
            "zzz:yyy".into(), "*.example.com".into(), "::1".into(),
            "localhost".into(),
        ];
        let problems = validate_config(&config);
        let invalid = problems.iter()
            .filter(|p| p.code == "TLS_INVALID_HOST").count();
        assert_eq!(invalid, 4, "{problems:?}");
    }
}
