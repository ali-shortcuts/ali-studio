//! Unified core: configuration, tool registry, bug monitor, mini HTTP client.
//! Everything here is native Rust, std + serde only.
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub mod alerts;
pub mod bug_monitor;
pub mod computer_use;
pub mod encoded_text;
pub mod monitor_faults;
pub mod monitor_issues;
pub mod net;
pub mod options;
pub mod prompt_versions;
pub mod trace;
pub mod validate;

/// The ONE unified bug monitor (see [`bug_monitor`]): every section/site
/// writes into the same append-only JSONL file. Re-exported here so the
/// existing `unified_core::BugMonitor` call sites keep working.
pub use bug_monitor::BugMonitor;

pub fn now_ms() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
}

/// Restore the default SIGPIPE disposition (Unix).
///
/// Rust's runtime ignores SIGPIPE, so `println!` panics with
/// "failed printing to stdout: Broken pipe" when a user pipes output
/// into a closing consumer (`unified doctor --json | head`). A CLI
/// must instead die quietly with SIGPIPE like other Unix tools.
/// Call once, first thing in `main`. No-op on Windows.
pub fn reset_sigpipe_to_default() {
    #[cfg(unix)]
    {
        // SAFETY: `signal(2)` with SIG_DFL (0) for SIGPIPE (13 on
        // Linux and macOS) is async-signal-safe and touches no Rust
        // state; the declaration matches the C ABI.
        unsafe extern "C" {
            fn signal(signum: i32, handler: usize) -> usize;
        }
        unsafe {
            signal(13, 0);
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderConfig {
    pub id: String,
    /// "openai" | "anthropic" | "website"
    pub kind: String,
    pub base_url: String,
    #[serde(default)]
    pub api_key_env: Option<String>,
    pub models: Vec<String>,
    #[serde(default = "default_priority")]
    pub priority: i32,
    #[serde(default = "default_true")]
    pub enabled: bool,
}
fn default_priority() -> i32 { 100 }
fn default_true() -> bool { true }

/// TLS settings for the gateway's HTTPS listener and for outbound provider
/// HTTPS. The TLS stack itself (rustls) lives in the gateway crate; core only
/// carries the plain configuration so every section can read it.
///
/// JSON example in `unified.json`:
/// ```json
/// { "tls": { "enabled": true, "port": 8788, "self_signed": true,
///            "hosts": ["localhost", "127.0.0.1"] } }
/// ```
/// or with a real certificate:
/// ```json
/// { "tls": { "enabled": true, "cert_path": "cert.pem", "key_path": "key.pem",
///            "ca_cert_path": "private-ca.pem" } }
/// ```
/// mTLS (client certificates on the HTTPS listener) adds:
/// ```json
/// { "tls": { "enabled": true, "cert_path": "cert.pem", "key_path": "key.pem",
///            "client_ca_path": "client-ca.pem",
///            "require_client_cert": true } }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TlsConfig {
    /// Serve the gateway endpoints over HTTPS in addition to plain HTTP.
    #[serde(default)]
    pub enabled: bool,
    /// HTTPS port. `None` means the HTTP port + 1 (8787 -> 8788).
    #[serde(default)]
    pub port: Option<u16>,
    /// PEM certificate chain for a real (e.g. Let's Encrypt / private-CA)
    /// certificate. Must be set together with `key_path`.
    #[serde(default)]
    pub cert_path: Option<String>,
    /// PEM private key matching `cert_path` (PKCS#8, PKCS#1 or SEC1).
    #[serde(default)]
    pub key_path: Option<String>,
    /// Generate an ephemeral self-signed certificate at startup when no
    /// `cert_path`/`key_path` are given. Local development only: clients
    /// must skip verification (`curl -k`) or trust the generated cert.
    #[serde(default)]
    pub self_signed: bool,
    /// Subject alternative names for the generated self-signed certificate
    /// (DNS names and/or IP addresses).
    #[serde(default = "default_tls_hosts")]
    pub hosts: Vec<String>,
    /// Extra PEM CA certificate(s) trusted for *outbound* provider HTTPS,
    /// on top of the public web roots. Use for a private/self-signed
    /// upstream; never disables verification.
    #[serde(default)]
    pub ca_cert_path: Option<String>,
    /// mTLS: PEM CA certificate(s) *client* certificates presented to
    /// the HTTPS listener must chain to. `None` (default) disables
    /// client authentication entirely — no certificate is requested.
    /// When set, a presented certificate that fails verification is
    /// always rejected; anonymous clients are rejected only when
    /// `require_client_cert` is also true. Wired by the binary into
    /// `unified_gateway::tls::server_config_with_mtls`.
    #[serde(default)]
    pub client_ca_path: Option<String>,
    /// mTLS: reject HTTPS clients that present no client certificate.
    /// Only meaningful with `client_ca_path`; `true` without it is a
    /// configuration error the listener fails loudly on (never a
    /// silent downgrade to no client authentication).
    #[serde(default)]
    pub require_client_cert: bool,
}
fn default_tls_hosts() -> Vec<String> {
    vec!["localhost".into(), "127.0.0.1".into(), "::1".into()]
}
impl Default for TlsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            port: None,
            cert_path: None,
            key_path: None,
            self_signed: false,
            hosts: default_tls_hosts(),
            ca_cert_path: None,
            client_ca_path: None,
            require_client_cert: false,
        }
    }
}
impl TlsConfig {
    /// The HTTPS port to bind, derived from the HTTP port when unset.
    pub fn resolved_port(&self, http_port: u16) -> u16 {
        self.port.unwrap_or_else(|| http_port.saturating_add(1))
    }
    /// True when a real certificate/key pair is configured.
    pub fn has_cert_pair(&self) -> bool {
        self.cert_path.is_some() && self.key_path.is_some()
    }
    /// True when mTLS client authentication is configured (a client
    /// CA is set). `require_client_cert` alone is not mTLS — it is a
    /// configuration error (see the field docs).
    pub fn mtls_enabled(&self) -> bool {
        self.client_ca_path.is_some()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default)]
    pub providers: Vec<ProviderConfig>,
    #[serde(default)]
    pub news_feeds: Vec<String>,
    #[serde(default)]
    pub tls: TlsConfig,
    /// Opt-in round-robin among healthy providers that share the same
    /// `priority`. **Default `false`** (absent from `unified.json`):
    /// strict priority — the first provider in the lowest priority
    /// tier serves everything until it fails. Set
    /// `"same_priority_rotation": true` and give the providers that
    /// should share traffic the *same* `priority` value; consecutive
    /// requests then start at consecutive healthy providers in that
    /// tier (open circuit breakers / cooldowns are skipped, different
    /// priorities are never rotated across).
    #[serde(default)]
    pub same_priority_rotation: bool,
}
fn default_port() -> u16 { 8787 }

impl Default for Config {
    fn default() -> Self {
        // Built-in echo provider so the gateway works live with zero setup;
        // website sites are registered fail-closed by the website crate.
        Self {
            port: default_port(),
            providers: vec![ProviderConfig {
                id: "builtin-echo".into(),
                kind: "echo".into(),
                base_url: String::new(),
                api_key_env: None,
                models: vec!["echo-1".into()],
                priority: 1000,
                enabled: true,
            }],
            news_feeds: vec![],
            tls: TlsConfig::default(),
            same_priority_rotation: false,
        }
    }
}

impl Config {
    /// Load from `path`, else the discovered config (see
    /// [`discover_config_path`]: `$UNIFIED_CONFIG`, `./unified.json`,
    /// then the installed config beside/above the executable), else
    /// built-in defaults. Reading a config never creates anything.
    pub fn load(path: Option<&str>) -> Self {
        let mut candidates: Vec<std::path::PathBuf> = Vec::new();
        if let Some(p) = path.filter(|p| !p.trim().is_empty()) {
            // A named config is the only candidate: falling through to
            // a discovered/default config would silently run settings
            // the user did not name (typo'd path, broken JSON).
            candidates.push(p.into());
        } else if let Some(found) = discover_config_path(None) {
            candidates.push(found);
        }
        for candidate in candidates {
            if let Ok(text) = std::fs::read_to_string(&candidate) {
                if let Ok(cfg) = serde_json::from_str(&text) {
                    return cfg;
                }
            }
        }
        Self::default()
    }
}

// ---------------------------------------------------------------------------
// Config / data discovery (installer-residue fix).
//
// A bare `unified` run from any working directory must find the
// *installed* config and write only inside the install tree (where the
// uninstaller removes it), never a stray `.unified/` in the caller's
// CWD. Discovery order for the config file:
//   1. explicit `--config=FILE` (returned even if missing, so callers
//      that must report a named-but-broken file can do so),
//   2. `$UNIFIED_CONFIG`,
//   3. `./unified.json` (developer / project-local config),
//   4. installed config, exe-relative: Linux layout
//      `<prefix>/bin/unified` -> `<prefix>/share/unified/config/unified.json`,
//      Windows layout `<install>/unified.exe` -> `<install>/config/unified.json`.
// Data paths then resolve as:
//   data_dir:         config `data_dir` > `$UNIFIED_HOME` > the `data/`
//                     sibling of an installed `config/` dir > `.unified`
//                     (dev fallback only when no config was found);
//   bug_monitor_path: `$UNIFIED_BUG_FILE` > config `bug_monitor_path`
//                     (or legacy `bug_monitor.path`) > `<data_dir>/bugs.jsonl`.
// Relative `data_dir` / `bug_monitor_path` values resolve against the
// config file's directory, not the CWD, so `--config=/elsewhere/x.json`
// with `"data_dir": ".unified"` writes beside that config. Resolution
// itself creates nothing; directories are created lazily by the first
// actual write (bug-monitor append, memory remember, doctor probe).
// ---------------------------------------------------------------------------

/// Installed-config candidates for an executable at `exe`, in order.
/// Pure path arithmetic (no filesystem access) so it is unit-testable.
pub fn installed_config_candidates_for_exe(exe: &std::path::Path) -> Vec<std::path::PathBuf> {
    let Some(dir) = exe.parent() else { return Vec::new() };
    vec![
        // Linux per-user install: bin/unified + share/unified/config/
        dir.join("../share/unified/config/unified.json"),
        // Windows install: unified.exe + config/ in the same folder.
        dir.join("config/unified.json"),
        // Tarball layout with bin/ beside config/.
        dir.join("../config/unified.json"),
    ]
}

/// Discover the config file to use (see module comment above for the
/// order). `None` means: no explicit/env/project/installed config.
pub fn discover_config_path(explicit: Option<&str>) -> Option<std::path::PathBuf> {
    if let Some(p) = explicit.filter(|p| !p.trim().is_empty()) {
        return Some(p.into());
    }
    if let Ok(p) = std::env::var("UNIFIED_CONFIG") {
        if !p.trim().is_empty() {
            return Some(p.into());
        }
    }
    let local = std::path::PathBuf::from("unified.json");
    if local.is_file() {
        return Some(local);
    }
    let exe = std::env::current_exe().ok()?;
    installed_config_candidates_for_exe(&exe).into_iter().find(|p| p.is_file())
}

/// Resolved locations for runtime data. Constructing this creates
/// nothing on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataPaths {
    pub config_path: Option<std::path::PathBuf>,
    pub data_dir: std::path::PathBuf,
    pub bug_monitor_path: std::path::PathBuf,
}

/// Resolve a possibly-relative config path value against the config
/// file's directory (absolute values and bare `unified.json` in the
/// CWD keep their meaning).
pub fn resolve_config_relative(
    config_path: Option<&std::path::Path>,
    value: &str,
) -> std::path::PathBuf {
    let path = std::path::PathBuf::from(value);
    if path.is_absolute() {
        return path;
    }
    match config_path.and_then(|c| c.parent()).filter(|p| !p.as_os_str().is_empty()) {
        Some(dir) => dir.join(path),
        None => path,
    }
}

fn raw_str<'a>(raw: Option<&'a serde_json::Value>, key: &str) -> Option<&'a str> {
    raw.and_then(|r| r.get(key)).and_then(|v| v.as_str())
        .map(str::trim).filter(|s| !s.is_empty())
}

/// The `data/` sibling of an installed `.../config/unified.json`, when
/// the config actually lives in a `config/` directory.
fn installed_data_dir(config_path: Option<&std::path::Path>) -> Option<std::path::PathBuf> {
    let config_dir = config_path?.parent()?;
    if config_dir.file_name().map(|n| n == "config").unwrap_or(false) {
        config_dir.parent().map(|app| app.join("data"))
    } else {
        None
    }
}

fn resolve_data_paths_inner(
    config_path: Option<&std::path::Path>,
    raw: Option<&serde_json::Value>,
    env_home: Option<&str>,
    env_bug_file: Option<&str>,
) -> DataPaths {
    let data_dir = match raw_str(raw, "data_dir") {
        Some(v) => resolve_config_relative(config_path, v),
        None => match env_home.map(str::trim).filter(|s| !s.is_empty()) {
            Some(v) => std::path::PathBuf::from(v),
            None => installed_data_dir(config_path)
                .unwrap_or_else(|| std::path::PathBuf::from(".unified")),
        },
    };
    let bug_monitor_path = match env_bug_file.map(str::trim).filter(|s| !s.is_empty()) {
        Some(v) => std::path::PathBuf::from(v),
        None => {
            let configured = raw_str(raw, "bug_monitor_path").or_else(|| {
                raw.and_then(|r| r.get("bug_monitor"))
                    .and_then(|b| b.get("path")).and_then(|v| v.as_str())
                    .map(str::trim).filter(|s| !s.is_empty())
            });
            match configured {
                Some(v) => resolve_config_relative(config_path, v),
                None => data_dir.join("bugs.jsonl"),
            }
        }
    };
    DataPaths {
        config_path: config_path.map(|p| p.to_path_buf()),
        data_dir,
        bug_monitor_path,
    }
}

/// Resolve data paths for a known config file + its parsed JSON (the
/// binary's layered config loader uses this so `data_dir` /
/// `bug_monitor_path` are honoured identically everywhere).
pub fn resolve_data_paths_from(
    config_path: Option<&std::path::Path>,
    raw: Option<&serde_json::Value>,
) -> DataPaths {
    resolve_data_paths_inner(
        config_path,
        raw,
        std::env::var("UNIFIED_HOME").ok().as_deref(),
        std::env::var("UNIFIED_BUG_FILE").ok().as_deref(),
    )
}

/// Discover the config (explicit > env > `./unified.json` > installed)
/// and resolve its data paths. An unreadable/unparseable discovered
/// file still yields its sibling `data/` dir when it is an installed
/// config, so even a broken install never falls back to CWD residue.
pub fn resolve_data_paths(explicit_config: Option<&str>) -> DataPaths {
    let config_path = discover_config_path(explicit_config);
    let raw = config_path.as_ref()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok());
    resolve_data_paths_from(config_path.as_deref(), raw.as_ref())
}

/// Prime `$UNIFIED_HOME` / `$UNIFIED_BUG_FILE` (only when unset, and
/// only when a config file was actually discovered) so downstream
/// defaults that read the environment — the bug monitor's `global()`,
/// the gateway's internal monitor, orchestration's global sink — land
/// in the same resolved locations instead of `.unified/` in the CWD.
/// The binary calls this once at startup, before constructing any
/// monitor/gateway; it creates nothing on disk.
pub fn apply_data_path_env(paths: &DataPaths) {
    if paths.config_path.is_none() {
        return;
    }
    if std::env::var_os("UNIFIED_HOME").is_none() {
        std::env::set_var("UNIFIED_HOME", &paths.data_dir);
    }
    if std::env::var_os("UNIFIED_BUG_FILE").is_none() {
        std::env::set_var("UNIFIED_BUG_FILE", &paths.bug_monitor_path);
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ToolDef {
    pub name: String,
    pub section: String,
    pub description: String,
    pub input_schema: serde_json::Value,
}

/// Response cap for the lean client: an upstream (or a redirected
/// SSRF target) must not be able to exhaust memory with an endless
/// body. 32 MiB is far above any gateway/alert payload core carries.
pub const MAX_HTTP_RESPONSE_BYTES: usize = 32 * 1024 * 1024;
const MAX_HTTP_HEADERS: usize = 64;
const MAX_HTTP_HEADER_BYTES: usize = 64 * 1024;

fn valid_header_name(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric()
        || matches!(b, b'!' | b'#' | b'$' | b'%' | b'&' | b'\'' | b'*'
            | b'+' | b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~'))
}

/// Addresses core must never dial, whatever the configured URL says:
/// cloud metadata / link-local and the unspecified range (which the
/// OS happily routes to localhost). Loopback and RFC1918 stay legal:
/// the local gateway and LAN webhooks are first-class callers, and
/// their URLs come from the user's own config, not from a request.
fn blocked_dial_addr(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(v4) => {
            v4.is_unspecified() || v4.is_link_local() || v4.is_multicast()
                || v4.octets()[0] == 0
                // Alibaba Cloud metadata (inside CGNAT space).
                || v4.octets() == [100, 100, 100, 200]
        }
        IpAddr::V6(v6) => {
            // Unwrap v4-mapped/compatible forms: ::ffff:169.254.169.254
            // is the metadata address wearing a v6 coat.
            if let Some(v4) = v6.to_ipv4_mapped() {
                return blocked_dial_addr(IpAddr::V4(v4));
            }
            v6.is_unspecified() || v6.is_multicast()
                || (v6.segments()[0] & 0xffc0) == 0xfe80 // fe80::/10
                // AWS IMDS over IPv6.
                || v6.segments() == [0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x254]
        }
    }
}

/// Minimal HTTP/1.1 client (http:// only). HTTPS lives in the gateway crate
/// (`unified_gateway::tls::https_request`, rustls) so core stays lean for the
/// sections that do not need a TLS stack; an https:// URL here is reported
/// honestly as unsupported rather than silently failing.
///
/// Hardening (wave 15): method/path/headers are validated so a
/// credential or event field carrying CR/LF cannot smuggle a second
/// request; embedded URL credentials and fragments are refused; the
/// host is resolved once and the *resolved* address is dialed (no
/// DNS-rebinding gap between check and connect), with metadata /
/// link-local / unspecified targets refused; connect honours the
/// caller's timeout (it previously blocked for the OS default); the
/// response is size-capped; error strings never echo the URL (it may
/// carry a token in its query).
pub fn http_request(method: &str, url: &str, headers: &[(String, String)], body: Option<&str>, timeout: Duration)
    -> Result<(u16, String), String>
{
    if method.is_empty() || !method.bytes().all(|b| b.is_ascii_uppercase()
        || b.is_ascii_digit() || matches!(b, b'-' | b'_')) {
        return Err("invalid HTTP method".to_string());
    }
    let rest = url.strip_prefix("http://").ok_or_else(|| {
        if url.starts_with("https://") {
            "HTTPS_UNSUPPORTED_IN_LEAN_CORE: add a TLS stack (rustls) for https upstreams".to_string()
        } else {
            // Never echo the URL: it may embed credentials/a token.
            "unsupported URL scheme (expected http://)".to_string()
        }
    })?;
    // Shape gate shared with config validation: rejects whitespace /
    // control characters (CRLF in the request line), backslashes,
    // embedded userinfo and non-canonical IP spellings.
    crate::validate::validate_http_url(url)
        .map_err(|reason| format!("invalid URL: {reason}"))?;
    if url.contains('#') {
        return Err("invalid URL: fragment must not be sent to a server".to_string());
    }
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => match rest.find('?') {
            // `http://host?x=1`: request target is `/?x=1`.
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/"),
        },
    };
    let path_owned;
    let path = if path.starts_with('?') {
        path_owned = format!("/{path}");
        &path_owned
    } else {
        path
    };
    if headers.len() > MAX_HTTP_HEADERS {
        return Err("too many HTTP headers".to_string());
    }
    let mut header_bytes = 0usize;
    for (name, value) in headers {
        if !valid_header_name(name) {
            return Err("invalid HTTP header name".to_string());
        }
        // The client owns these; a caller copy is request smuggling
        // (two Content-Lengths) or host confusion, never legitimate.
        if ["host", "content-length", "connection", "transfer-encoding"]
            .iter().any(|owned| name.eq_ignore_ascii_case(owned)) {
            return Err(format!("HTTP header {name} is set by the client"));
        }
        if value.chars().any(|c| c.is_control() && c != '\t') {
            return Err("invalid HTTP header value".to_string());
        }
        header_bytes += name.len() + value.len();
        if header_bytes > MAX_HTTP_HEADER_BYTES {
            return Err("HTTP headers too large".to_string());
        }
    }
    // Resolve once, dial the checked address. A bare host gets the
    // default port (previously `http://example.com` simply failed).
    let dial_target = if authority.starts_with('[') {
        if authority.ends_with(']') {
            format!("{authority}:80")
        } else {
            authority.to_string()
        }
    } else if authority.contains(':') {
        authority.to_string()
    } else {
        format!("{authority}:80")
    };
    use std::net::ToSocketAddrs;
    let addrs: Vec<std::net::SocketAddr> = dial_target.to_socket_addrs()
        .map_err(|e| format!("resolve host: {e}"))?.collect();
    if addrs.is_empty() {
        return Err("resolve host: no addresses".to_string());
    }
    let deadline = std::time::Instant::now() + timeout;
    let mut stream = None;
    let mut last_err = String::new();
    for addr in &addrs {
        if blocked_dial_addr(addr.ip()) {
            last_err = "refused: metadata/link-local address".to_string();
            continue;
        }
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            last_err = "connect timed out".to_string();
            break;
        }
        match TcpStream::connect_timeout(addr, remaining) {
            Ok(s) => { stream = Some(s); break; }
            Err(e) => last_err = format!("connect: {e}"),
        }
    }
    let mut stream = stream.ok_or(last_err)?;
    let remaining = deadline.saturating_duration_since(std::time::Instant::now());
    let _ = stream.set_read_timeout(Some(remaining.max(Duration::from_millis(1))));
    let _ = stream.set_write_timeout(Some(remaining.max(Duration::from_millis(1))));
    let body = body.unwrap_or("");
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    req.push_str(body);
    stream.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    let mut raw = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    loop {
        let n = stream.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 { break; }
        if raw.len() + n > MAX_HTTP_RESPONSE_BYTES {
            return Err("HTTP response too large".to_string());
        }
        raw.extend_from_slice(&buf[..n]);
    }
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| "malformed HTTP response: no header terminator".to_string())?;
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let mut payload = raw[split + 4..].to_vec();
    let mut status_parts = head.split_whitespace();
    let version = status_parts.next().unwrap_or("");
    if !version.starts_with("HTTP/") {
        return Err("malformed HTTP response: bad status line".to_string());
    }
    let status: u16 = status_parts.next().and_then(|s| s.parse().ok())
        .ok_or_else(|| "malformed HTTP response: bad status code".to_string())?;
    if head.to_ascii_lowercase().contains("transfer-encoding: chunked") {
        payload = dechunk_bytes(&payload);
    }
    Ok((status, String::from_utf8_lossy(&payload).into_owned()))
}

/// Byte-level dechunking: chunk sizes count *bytes*, so slicing the
/// body as `str` panicked (or corrupted) on multibyte text split by a
/// chunk boundary. Chunk extensions (`5;ext=x`) and trailers are
/// tolerated; a malformed size stops decoding instead of guessing.
fn dechunk_bytes(s: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = s;
    loop {
        let Some(nl) = rest.windows(2).position(|w| w == b"\r\n") else { break };
        let size_text = String::from_utf8_lossy(&rest[..nl]);
        let size = usize::from_str_radix(
            size_text.trim().split(';').next().unwrap_or("").trim(), 16)
            .unwrap_or(0);
        if size == 0 { break; }
        let start = nl + 2;
        if start >= rest.len() { break; }
        let end = (start + size).min(rest.len());
        out.extend_from_slice(&rest[start..end]);
        // Skip the chunk's trailing CRLF when present.
        let next = if rest[end..].starts_with(b"\r\n") { end + 2 } else { end };
        if next >= rest.len() { break; }
        rest = &rest[next..];
    }
    out
}

#[cfg(test)]
fn dechunk(s: &str) -> String {
    String::from_utf8_lossy(&dechunk_bytes(s.as_bytes())).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_config_has_echo() {
        let c = Config::default();
        assert_eq!(c.providers[0].models[0], "echo-1");
    }
    #[test]
    fn https_is_honest_error() {
        let e = http_request("GET", "https://example.com", &[], None, Duration::from_secs(1)).unwrap_err();
        assert!(e.contains("HTTPS_UNSUPPORTED"));
    }
    #[test]
    fn tls_config_defaults_and_json() {
        let c = Config::default();
        assert!(!c.tls.enabled);
        assert_eq!(c.tls.resolved_port(c.port), 8788);
        assert_eq!(c.tls.hosts, vec!["localhost", "127.0.0.1", "::1"]);
        // Old config files without a tls section still load.
        let old: Config = serde_json::from_str(r#"{"port":9000}"#).unwrap();
        assert!(!old.tls.enabled);
        let cfg: Config = serde_json::from_str(
            r#"{"port":8787,"tls":{"enabled":true,"cert_path":"c.pem","key_path":"k.pem","ca_cert_path":"ca.pem"}}"#,
        ).unwrap();
        assert!(cfg.tls.enabled && cfg.tls.has_cert_pair());
        assert_eq!(cfg.tls.ca_cert_path.as_deref(), Some("ca.pem"));
        assert_eq!(cfg.tls.resolved_port(cfg.port), 8788);
        // mTLS fields default off and parse when present (wave 7).
        assert!(!cfg.tls.mtls_enabled() && !cfg.tls.require_client_cert);
        let cfg: Config = serde_json::from_str(
            r#"{"tls":{"enabled":true,"client_ca_path":"client-ca.pem","require_client_cert":true}}"#,
        ).unwrap();
        assert!(cfg.tls.mtls_enabled() && cfg.tls.require_client_cert);
        assert_eq!(cfg.tls.client_ca_path.as_deref(), Some("client-ca.pem"));
    }
    #[test]
    fn dechunk_works() {
        assert_eq!(dechunk("5\r\nhello\r\n0\r\n\r\n"), "hello");
        // Chunk boundary inside a multibyte character must not panic.
        let body = "éé".as_bytes();
        let mut wire = format!("{:x}\r\n", 3).into_bytes();
        wire.extend_from_slice(&body[..3]);
        wire.extend_from_slice(b"\r\n1\r\n");
        wire.extend_from_slice(&body[3..]);
        wire.extend_from_slice(b"\r\n0\r\n\r\n");
        assert_eq!(dechunk_bytes(&wire), body);
        // Chunk extensions are legal HTTP.
        assert_eq!(dechunk("5;ext=x\r\nhello\r\n0\r\n\r\n"), "hello");
    }
    #[test]
    fn http_request_refuses_smuggling_and_metadata() {
        let t = Duration::from_millis(200);
        // CR/LF in a credential header value (request smuggling).
        let e = http_request("POST", "http://127.0.0.1:9/x",
            &[("Authorization".into(), "Bearer a\r\nInjected: 1".into())],
            None, t).unwrap_err();
        assert!(e.contains("header value"), "{e}");
        // Caller-supplied Content-Length / Host.
        for name in ["Content-Length", "Host", "Transfer-Encoding"] {
            assert!(http_request("GET", "http://127.0.0.1:9/x",
                &[(name.into(), "1".into())], None, t).is_err(), "{name}");
        }
        // Method / path injection and embedded credentials.
        assert!(http_request("GET /x HTTP/1.1\r\nInjected: 1",
            "http://127.0.0.1:9/x", &[], None, t).is_err());
        assert!(http_request("GET", "http://127.0.0.1:9/x y", &[], None, t).is_err());
        assert!(http_request("GET", "http://user:pass@127.0.0.1:9/x",
            &[], None, t).is_err());
        // Cloud metadata / link-local / unspecified are never dialed,
        // in any spelling the resolver accepts.
        for url in ["http://169.254.169.254/latest/meta-data/",
                    "http://[fd00:ec2::254]/",
                    "http://[::ffff:169.254.169.254]/",
                    "http://0.0.0.0:8787/admin"] {
            let e = http_request("GET", url, &[], None, t).unwrap_err();
            assert!(e.contains("refused") || e.contains("invalid URL"),
                "{url}: {e}");
        }
        // Error strings never echo a token-bearing URL.
        let e = http_request("GET", "ftp://x.example/?token=canaryleak1",
            &[], None, t).unwrap_err();
        assert!(!e.contains("canaryleak1"), "{e}");
    }
    #[test]
    fn http_request_live_local_roundtrip() {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = sock.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            sock.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n").unwrap();
            req
        });
        let (status, body) = http_request("POST",
            &format!("http://127.0.0.1:{port}/v1/chat"),
            &[("Authorization".into(), "Bearer local".into())],
            Some("{}"), Duration::from_secs(5)).unwrap();
        assert_eq!((status, body.as_str()), (200, "hello"));
        let req = server.join().unwrap();
        assert!(req.starts_with("POST /v1/chat HTTP/1.1\r\n"), "{req}");
        assert_eq!(req.matches("Content-Length:").count(), 1, "{req}");
    }
    #[test]
    fn installed_candidates_cover_linux_and_windows_layouts() {
        let linux = installed_config_candidates_for_exe(
            std::path::Path::new("/home/ali/.local/bin/unified"));
        assert_eq!(linux[0],
            std::path::PathBuf::from("/home/ali/.local/bin/../share/unified/config/unified.json"));
        let win = installed_config_candidates_for_exe(
            std::path::Path::new("C:/Users/ali/unified/unified.exe"));
        assert!(win.contains(&std::path::PathBuf::from(
            "C:/Users/ali/unified/config/unified.json")));
    }
    #[test]
    fn data_paths_honour_config_and_installed_sibling() {
        // Installed config pinning absolute paths (installer output).
        let cfg = std::path::Path::new("/pfx/share/unified/config/unified.json");
        let raw = serde_json::json!({
            "data_dir": "/pfx/share/unified/data",
            "bug_monitor_path": "/pfx/share/unified/data/bugs.jsonl",
        });
        let p = resolve_data_paths_inner(Some(cfg), Some(&raw), None, None);
        assert_eq!(p.data_dir, std::path::PathBuf::from("/pfx/share/unified/data"));
        assert_eq!(p.bug_monitor_path,
            std::path::PathBuf::from("/pfx/share/unified/data/bugs.jsonl"));
        // Installed config without data fields: sibling data/, never CWD.
        let p = resolve_data_paths_inner(Some(cfg), Some(&serde_json::json!({})), None, None);
        assert_eq!(p.data_dir, std::path::PathBuf::from("/pfx/share/unified/data"));
        assert_eq!(p.bug_monitor_path,
            std::path::PathBuf::from("/pfx/share/unified/data/bugs.jsonl"));
        // Relative values resolve beside the config file, not the CWD.
        let raw = serde_json::json!({"data_dir": ".unified"});
        let p = resolve_data_paths_inner(
            Some(std::path::Path::new("/elsewhere/unified.json")), Some(&raw), None, None);
        assert_eq!(p.data_dir, std::path::PathBuf::from("/elsewhere/.unified"));
        assert_eq!(p.bug_monitor_path,
            std::path::PathBuf::from("/elsewhere/.unified/bugs.jsonl"));
        // Env: UNIFIED_HOME fills an unset data_dir; UNIFIED_BUG_FILE
        // overrides the configured bug path; config data_dir beats env.
        let p = resolve_data_paths_inner(Some(cfg), Some(&serde_json::json!({})),
            Some("/env/home"), Some("/env/bugs.jsonl"));
        assert_eq!(p.data_dir, std::path::PathBuf::from("/env/home"));
        assert_eq!(p.bug_monitor_path, std::path::PathBuf::from("/env/bugs.jsonl"));
        let p = resolve_data_paths_inner(Some(cfg), Some(&raw), Some("/env/home"), None);
        assert_eq!(p.data_dir, std::path::PathBuf::from("/pfx/share/unified/config/.unified"));
        // No config at all: documented dev fallback.
        let p = resolve_data_paths_inner(None, None, None, None);
        assert_eq!(p.data_dir, std::path::PathBuf::from(".unified"));
    }
}
