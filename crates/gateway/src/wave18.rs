//! Wave 18 traceability gap fills (native, no new dependencies):
//! per-provider proxy configuration, session affinity, HA/drain
//! state, request metrics with latency histograms, an operator
//! event ring, egress policy, and backup/config-history helpers.
//!
//! Everything here is gateway-local runtime state: core config
//! schema is untouched, so operators configure these surfaces via
//! builder methods or `UNIFIED_GATEWAY_*` environment variables
//! (see `lib.rs`). Secrets never enter this state in renderable
//! form: proxy passwords and custom-header values are held only
//! for the transport call and are redacted in every snapshot,
//! backup and metric; session keys are stored only as SHA-256
//! hashes; affinity bindings name providers/models only.

use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::net::{IpAddr, Ipv4Addr};

// ---------------------------------------------------------------------
// Proxy configuration (original: per-provider `proxy_url`)
// ---------------------------------------------------------------------

/// One outbound proxy. Schemes: `http` (absolute-URI for plain
/// HTTP upstreams, CONNECT tunnel for HTTPS), `socks5` /
/// `socks5h` (tunnel for both; hostname resolved by the proxy).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyConfig {
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<String>,
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && (bytes[i + 1] as char).is_ascii_hexdigit()
            && (bytes[i + 2] as char).is_ascii_hexdigit()
        {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("0");
            out.push(u8::from_str_radix(hex, 16).unwrap_or(b'%'));
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl ProxyConfig {
    /// Parse `scheme://[user[:pass]@]host[:port]`. Errors name the
    /// problem only, never echo credentials from the URL.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let raw = raw.trim();
        let (scheme, rest) = raw
            .split_once("://")
            .ok_or_else(|| "proxy URL needs a scheme (http:// or socks5://)".to_string())?;
        let scheme = scheme.to_ascii_lowercase();
        if !matches!(scheme.as_str(), "http" | "socks5" | "socks5h") {
            return Err(format!(
                "unsupported proxy scheme {scheme:?} (use http, socks5 or socks5h)"
            ));
        }
        // A path/query on a proxy URL is meaningless; reject rather
        // than silently ignoring operator intent.
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        if authority.len() != rest.len() && !rest[authority.len()..].trim_matches('/').is_empty() {
            return Err("proxy URL must not carry a path or query".into());
        }
        let (userinfo, hostport) = match authority.rsplit_once('@') {
            Some((u, h)) => (Some(u), h),
            None => (None, authority),
        };
        let (username, password) = match userinfo {
            Some(u) => match u.split_once(':') {
                Some((name, pass)) => (
                    Some(percent_decode(name)),
                    Some(percent_decode(pass)),
                ),
                None => (Some(percent_decode(u)), None),
            },
            None => (None, None),
        };
        let (host, port) = if let Some(rest) = hostport.strip_prefix('[') {
            let (host, tail) = rest
                .split_once(']')
                .ok_or_else(|| "proxy URL has an unterminated IPv6 host".to_string())?;
            let port = match tail.strip_prefix(':') {
                Some(p) => p.parse::<u16>().map_err(|_| "proxy URL has an invalid port".to_string())?,
                None if tail.is_empty() => default_proxy_port(&scheme),
                None => return Err("proxy URL is malformed".into()),
            };
            (host.to_string(), port)
        } else {
            match hostport.rsplit_once(':') {
                Some((host, p)) if !host.is_empty() => (
                    host.to_string(),
                    p.parse::<u16>()
                        .map_err(|_| "proxy URL has an invalid port".to_string())?,
                ),
                _ => (hostport.to_string(), default_proxy_port(&scheme)),
            }
        };
        if host.is_empty() || port == 0 {
            return Err("proxy URL needs a host and a non-zero port".into());
        }
        if host.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err("proxy URL host is invalid".into());
        }
        Ok(Self { scheme, host, port, username, password })
    }

    pub fn is_socks(&self) -> bool {
        self.scheme.starts_with("socks5")
    }

    /// `host:port` with IPv6 bracketing.
    pub fn authority(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    /// Snapshot/backup form: scheme + authority + username only.
    /// The password is never rendered anywhere.
    pub fn redacted(&self) -> String {
        match &self.username {
            Some(user) => format!("{}://{}@{}", self.scheme, user, self.authority()),
            None => format!("{}://{}", self.scheme, self.authority()),
        }
    }

    /// HTTP Basic credentials for `Proxy-Authorization`, when a
    /// username is configured.
    pub fn basic_auth(&self) -> Option<String> {
        let user = self.username.as_ref()?;
        let raw = format!("{}:{}", user, self.password.as_deref().unwrap_or(""));
        Some(format!("Basic {}", base64_encode(raw.as_bytes())))
    }
}

fn default_proxy_port(scheme: &str) -> u16 {
    if scheme == "http" { 8080 } else { 1080 }
}

/// Standard-alphabet base64 (proxy auth only; no new dependency).
pub fn base64_encode(data: &[u8]) -> String {
    const ALPHABET: &[u8] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { ALPHABET[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { ALPHABET[n as usize & 63] as char } else { '=' });
    }
    out
}

/// `NO_PROXY` matching: comma list of `host`, `.suffix`, `host:port`
/// or `*`. Loopback names always bypass when listed implicitly by
/// the caller; here matching is exactly what the list says.
pub fn no_proxy_match(list: &str, host: &str, port: u16) -> bool {
    let host = host.trim().trim_matches(['[', ']']).to_ascii_lowercase();
    for entry in list.split(',') {
        let entry = entry.trim().to_ascii_lowercase();
        if entry.is_empty() {
            continue;
        }
        if entry == "*" {
            return true;
        }
        let (entry_host, entry_port) = match entry.rsplit_once(':') {
            Some((h, p)) if !h.is_empty() && p.chars().all(|c| c.is_ascii_digit()) => {
                (h.trim_matches(['[', ']']).to_string(), p.parse::<u16>().ok())
            }
            _ => (entry.trim_matches(['[', ']']).to_string(), None),
        };
        if entry_port.is_some_and(|p| p != port) {
            continue;
        }
        if entry_host == host {
            return true;
        }
        // `.example.com` and bare `example.com` both suffix-match
        // subdomains, per the de-facto NO_PROXY convention.
        let suffix = entry_host.trim_start_matches('.');
        if host.ends_with(suffix)
            && host.len() > suffix.len()
            && host.as_bytes()[host.len() - suffix.len() - 1] == b'.'
        {
            return true;
        }
    }
    false
}

// ---------------------------------------------------------------------
// Egress policy (original: SSRF / egress guards)
// ---------------------------------------------------------------------

/// Outbound egress policy. Default is permissive (the gateway is a
/// local tool whose providers are operator-configured, including
/// loopback model servers); configuring any field turns on the
/// corresponding check for every upstream URL, proxy included.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EgressPolicy {
    /// When non-empty, upstream hosts must equal or be a subdomain
    /// of one of these suffixes.
    pub allow_host_suffixes: Vec<String>,
    /// Reject private / link-local / unspecified IP-literal hosts.
    pub deny_private_ips: bool,
    /// Reject loopback hosts (only meaningful with an allow-list
    /// or deny-private in force; checked independently).
    pub deny_loopback: bool,
}

impl EgressPolicy {
    pub fn is_active(&self) -> bool {
        !self.allow_host_suffixes.is_empty() || self.deny_private_ips || self.deny_loopback
    }

    /// Check one upstream/proxy host. Hostnames are checked against
    /// the allow-list only (DNS rebinding defence needs resolver
    /// pinning, which the transport does not do — stated honestly
    /// in the traceability matrix); IP literals are classified.
    pub fn check_host(&self, host: &str) -> Result<(), String> {
        if !self.is_active() {
            return Ok(());
        }
        // Normalize every spelling of the same target before
        // classifying: brackets, a trailing root dot, an IPv6
        // zone id, percent-encoded zone separators, IPv4-mapped /
        // IPv4-compatible IPv6 (`::ffff:127.0.0.1`, `::127.0.0.1`)
        // and inet_aton IPv4 forms (`127.1`, `0x7f000001`,
        // `2130706433`, `0177.0.0.1`) that resolvers accept but
        // `IpAddr::parse` rejects. Without this, deny-private /
        // deny-loopback was bypassed by respelling the address.
        let raw = host.trim().trim_matches(['[', ']']).to_ascii_lowercase();
        let raw = raw.strip_suffix('.').unwrap_or(&raw).to_string();
        let no_zone = raw
            .split('%')
            .next()
            .unwrap_or(&raw)
            .to_string();
        let ip = parse_ip_literal(&no_zone);
        // Canonical host for allow-list matching and messages: a
        // mapped address matches (and is reported as) its IPv4.
        let host_l = match ip {
            Some(ip) => ip.to_string(),
            None => no_zone.clone(),
        };
        if let Some(ip) = ip {
            if self.deny_loopback && ip_is_loopback(ip) {
                return Err(format!("egress policy denies loopback upstream {host_l}"));
            }
            if self.deny_private_ips && ip_is_non_public(ip) {
                return Err(format!(
                    "egress policy denies non-public upstream address {host_l}"
                ));
            }
        } else if self.deny_loopback
            && (host_l == "localhost" || host_l.ends_with(".localhost"))
        {
            return Err("egress policy denies loopback upstream localhost".into());
        }
        if !self.allow_host_suffixes.is_empty() {
            let allowed = self.allow_host_suffixes.iter().any(|suffix| {
                let suffix = suffix
                    .trim()
                    .trim_matches(['[', ']'])
                    .trim_start_matches('.')
                    .trim_end_matches('.')
                    .to_ascii_lowercase();
                // An allow-list entry spelled as a mapped address
                // canonicalizes the same way as the host.
                let suffix = parse_ip_literal(&suffix)
                    .map(|ip| ip.to_string())
                    .unwrap_or(suffix);
                host_l == suffix || host_l.ends_with(&format!(".{suffix}"))
            });
            if !allowed {
                return Err(format!(
                    "egress policy does not allow upstream host {host_l}"
                ));
            }
        }
        Ok(())
    }

    /// Check the host of an `http(s)://` URL.
    pub fn check_url(&self, url: &str) -> Result<(), String> {
        let rest = url
            .strip_prefix("https://")
            .or_else(|| url.strip_prefix("http://"))
            .ok_or_else(|| "egress policy: unsupported URL scheme".to_string())?;
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        let hostport = authority.rsplit('@').next().unwrap_or(authority);
        let host = if let Some(inner) = hostport.strip_prefix('[') {
            inner.split(']').next().unwrap_or(inner)
        } else {
            hostport.rsplit_once(':').map(|(h, _)| h).unwrap_or(hostport)
        };
        self.check_host(host)
    }

    pub fn snapshot(&self) -> Value {
        json!({
            "active": self.is_active(),
            "allow_host_suffixes": self.allow_host_suffixes,
            "deny_private_ips": self.deny_private_ips,
            "deny_loopback": self.deny_loopback,
        })
    }
}

/// Parse an IP literal in any spelling a resolver/dialer accepts,
/// canonicalizing IPv4-mapped and IPv4-compatible IPv6 to IPv4.
fn parse_ip_literal(host: &str) -> Option<IpAddr> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Some(canonical_ip(ip));
    }
    parse_inet_aton_ipv4(host).map(IpAddr::V4)
}

/// `::ffff:a.b.c.d` (mapped) and `::a.b.c.d` (compatible, except
/// `::`/`::1`) are the IPv4 address for egress purposes: dialing
/// them reaches the IPv4 target on dual-stack hosts.
fn canonical_ip(ip: IpAddr) -> IpAddr {
    if let IpAddr::V6(v6) = ip {
        if let Some(v4) = v6.to_ipv4_mapped() {
            return IpAddr::V4(v4);
        }
        let seg = v6.segments();
        if seg[..6] == [0; 6] && !(seg[6] == 0 && seg[7] <= 1) {
            return IpAddr::V4(Ipv4Addr::new(
                (seg[6] >> 8) as u8,
                seg[6] as u8,
                (seg[7] >> 8) as u8,
                seg[7] as u8,
            ));
        }
        // NAT64 well-known prefix 64:ff9b::/96 embeds an IPv4
        // target (e.g. the cloud metadata address); classify the
        // embedded address, not the translation prefix.
        if seg[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
            return IpAddr::V4(Ipv4Addr::new(
                (seg[6] >> 8) as u8,
                seg[6] as u8,
                (seg[7] >> 8) as u8,
                seg[7] as u8,
            ));
        }
    }
    ip
}

/// inet_aton spellings: 1-4 dot parts, each decimal / `0x` hex /
/// leading-`0` octal; the last part fills the remaining bytes
/// (`127.1` = 127.0.0.1, `2130706433` = 127.0.0.1). Gateway-local
/// (see ip_is_loopback): URL hosts may carry these spellings,
/// core egress classifies parsed addresses only.
fn parse_inet_aton_ipv4(host: &str) -> Option<Ipv4Addr> {
    let parts: Vec<&str> = host.split('.').collect();
    if parts.is_empty() || parts.len() > 4 {
        return None;
    }
    let mut values: Vec<u64> = Vec::with_capacity(parts.len());
    for part in &parts {
        if part.is_empty() {
            return None;
        }
        let value = if let Some(hex) = part
            .strip_prefix("0x")
            .or_else(|| part.strip_prefix("0X"))
        {
            u64::from_str_radix(hex, 16).ok()?
        } else if part.len() > 1 && part.starts_with('0') {
            u64::from_str_radix(part, 8).ok()?
        } else {
            part.parse::<u64>().ok()?
        };
        values.push(value);
    }
    let n = values.len();
    for (i, value) in values.iter().enumerate() {
        let limit = if i + 1 == n {
            1u64 << (8 * (5 - n))
        } else {
            256
        };
        if *value >= limit {
            return None;
        }
    }
    let mut addr = values[n - 1] as u32;
    for (i, value) in values[..n - 1].iter().enumerate() {
        addr |= (*value as u32) << (24 - 8 * i);
    }
    Some(Ipv4Addr::from(addr))
}

/// Wave 21 integration: classification is delegated to the shared
/// core egress module (`unified_core::egress`), the single
/// implementation every dialer uses. It unwraps every IPv4-in-IPv6
/// spelling (mapped, compatible, NAT64 well-known + local-use,
/// 6to4, Teredo) before classifying, so deny-private /
/// deny-loopback cannot be bypassed by respelling the target —
/// the gateway-local copy this replaces missed Teredo and
/// local-use NAT64. `parse_inet_aton_ipv4` above stays gateway
/// local: core deliberately classifies parsed addresses only,
/// while URL hosts may carry inet_aton spellings.
fn ip_is_loopback(ip: IpAddr) -> bool {
    unified_core::egress::is_loopback_ip(ip)
}

fn ip_is_non_public(ip: IpAddr) -> bool {
    use unified_core::egress::IpClass;
    // Loopback is deny_loopback's job, kept separate so an
    // allow-listed local model server survives deny-private.
    !matches!(
        unified_core::egress::classify_ip(ip),
        IpClass::Public | IpClass::Loopback
    )
}

// ---------------------------------------------------------------------
// Session affinity (original: sticky provider/credential per session)
// ---------------------------------------------------------------------

/// Extract the client session key: session headers first (Claude
/// Code, LiteLLM, generic, OpenCode), then body
/// `metadata.session_id` / `session_id`. Bounded to 256 chars, no
/// control bytes; never derived from an API key or prompt text.
pub fn session_key_from(headers: &[(String, String)], body: Option<&Value>) -> Option<String> {
    for name in [
        "x-claude-code-session-id",
        "x-litellm-session-id",
        "x-session-id",
        "x-opencode-session",
    ] {
        if let Some((_, value)) = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)) {
            if let Some(v) = bounded_session_value(value) {
                return Some(v);
            }
        }
    }
    let body = body?;
    for candidate in [
        body.pointer("/metadata/session_id"),
        body.get("session_id"),
        body.pointer("/metadata/sessionId"),
    ] {
        if let Some(v) = candidate.and_then(Value::as_str).and_then(bounded_session_value) {
            return Some(v);
        }
    }
    None
}

pub fn bounded_session_value(raw: &str) -> Option<String> {
    let v = raw.trim();
    if v.is_empty() || v.len() > 256 || v.chars().any(|c| c.is_control()) {
        return None;
    }
    Some(v.to_string())
}

/// SHA-256 of the scoped session key: the only form ever stored.
/// `scope` is a non-secret caller identity hash (or empty), so two
/// callers using the same session string never share a binding.
pub fn session_hash(scope: &str, session_key: &str, model: &str) -> String {
    unified_core::bug_monitor::sha256_hex(
        format!("{scope}|{session_key}|{model}").as_bytes(),
    )
}

/// Derived OpenCode Go session header value: stable per session,
/// deterministic provider/model fallback without one. The raw
/// session key never reaches the header or any log.
pub fn opencode_session_value(
    provider_id: &str,
    scope: &str,
    session_key: Option<&str>,
    model: &str,
    salt: Option<&str>,
) -> String {
    let salt = salt.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("unified-opencode-session-v1");
    let input = match (scope.is_empty(), session_key) {
        (true, Some(key)) => format!("{key}|{salt}"),
        (true, None) => format!("{provider_id}|{model}|{salt}"),
        (false, Some(key)) => format!("{scope}|{key}|{salt}"),
        (false, None) => format!("{scope}|{provider_id}|{model}|{salt}"),
    };
    let hash = unified_core::bug_monitor::sha256_hex(input.as_bytes());
    format!("ses_{}", &hash[..32])
}

#[derive(Debug, Clone)]
struct AffinityBinding {
    provider: String,
    expires_at_ms: u64,
    hits: u64,
}

/// Bounded TTL store of session → provider bindings. A hit moves
/// the bound provider to the front of the candidate list (the rest
/// keep routing order as failover); a served request (re)binds to
/// whoever actually served, so failover re-pins the session.
#[derive(Debug)]
pub struct SessionAffinity {
    pub ttl_ms: u64,
    pub max_entries: usize,
    entries: HashMap<String, AffinityBinding>,
    order: VecDeque<String>,
    pub hits: u64,
    pub misses: u64,
    pub binds: u64,
    pub rebinds: u64,
}

impl Default for SessionAffinity {
    fn default() -> Self {
        Self::new(3_600_000, 4096)
    }
}

impl SessionAffinity {
    pub fn new(ttl_ms: u64, max_entries: usize) -> Self {
        Self {
            ttl_ms,
            max_entries: max_entries.max(1),
            entries: HashMap::new(),
            order: VecDeque::new(),
            hits: 0,
            misses: 0,
            binds: 0,
            rebinds: 0,
        }
    }

    pub fn enabled(&self) -> bool {
        self.ttl_ms > 0
    }

    /// Bound provider for this session hash, when live.
    pub fn lookup(&mut self, hash: &str, now_ms: u64) -> Option<String> {
        if !self.enabled() {
            return None;
        }
        match self.entries.get_mut(hash) {
            Some(binding) if binding.expires_at_ms > now_ms => {
                binding.hits += 1;
                binding.expires_at_ms = now_ms.saturating_add(self.ttl_ms);
                self.hits += 1;
                Some(binding.provider.clone())
            }
            Some(_) => {
                self.entries.remove(hash);
                self.misses += 1;
                None
            }
            None => {
                self.misses += 1;
                None
            }
        }
    }

    /// Peek without counting a hit/miss (route preview).
    pub fn peek(&self, hash: &str, now_ms: u64) -> Option<String> {
        self.entries
            .get(hash)
            .filter(|b| b.expires_at_ms > now_ms)
            .map(|b| b.provider.clone())
    }

    pub fn bind(&mut self, hash: &str, provider: &str, now_ms: u64) {
        if !self.enabled() {
            return;
        }
        match self.entries.get_mut(hash) {
            Some(binding) => {
                if binding.provider != provider {
                    self.rebinds += 1;
                }
                binding.provider = provider.to_string();
                binding.expires_at_ms = now_ms.saturating_add(self.ttl_ms);
            }
            None => {
                self.binds += 1;
                self.entries.insert(
                    hash.to_string(),
                    AffinityBinding {
                        provider: provider.to_string(),
                        expires_at_ms: now_ms.saturating_add(self.ttl_ms),
                        hits: 0,
                    },
                );
                self.order.push_back(hash.to_string());
                while self.entries.len() > self.max_entries {
                    match self.order.pop_front() {
                        Some(oldest) => {
                            self.entries.remove(&oldest);
                        }
                        None => break,
                    }
                }
            }
        }
    }

    pub fn snapshot(&self, now_ms: u64) -> Value {
        let live = self.entries.values().filter(|b| b.expires_at_ms > now_ms).count();
        json!({
            "enabled": self.enabled(),
            "ttl_ms": self.ttl_ms,
            "max_entries": self.max_entries,
            "bindings": live,
            "hits": self.hits,
            "misses": self.misses,
            "binds": self.binds,
            "rebinds": self.rebinds,
        })
    }

    /// Export bindings for HA state sync: hashes + provider +
    /// expiry only (no raw session keys exist to leak).
    pub fn export(&self, now_ms: u64) -> Value {
        let rows: Vec<Value> = self
            .entries
            .iter()
            .filter(|(_, b)| b.expires_at_ms > now_ms)
            .map(|(hash, b)| {
                json!({"hash": hash, "provider": b.provider,
                       "expires_at_ms": b.expires_at_ms, "hits": b.hits})
            })
            .collect();
        Value::Array(rows)
    }

    /// Merge exported bindings; the later expiry wins.
    pub fn import(&mut self, rows: &Value, now_ms: u64) -> usize {
        let mut merged = 0;
        if let Some(rows) = rows.as_array() {
            for row in rows {
                let (Some(hash), Some(provider)) =
                    (row["hash"].as_str(), row["provider"].as_str())
                else {
                    continue;
                };
                let expires = row["expires_at_ms"].as_u64().unwrap_or(0);
                if expires <= now_ms || hash.len() != 64 {
                    continue;
                }
                let better = self
                    .entries
                    .get(hash)
                    .map(|b| expires > b.expires_at_ms)
                    .unwrap_or(true);
                if better {
                    if !self.entries.contains_key(hash) {
                        self.order.push_back(hash.to_string());
                    }
                    self.entries.insert(
                        hash.to_string(),
                        AffinityBinding {
                            provider: provider.to_string(),
                            expires_at_ms: expires,
                            hits: row["hits"].as_u64().unwrap_or(0),
                        },
                    );
                    merged += 1;
                }
            }
            while self.entries.len() > self.max_entries {
                match self.order.pop_front() {
                    Some(oldest) => {
                        self.entries.remove(&oldest);
                    }
                    None => break,
                }
            }
        }
        merged
    }
}

// ---------------------------------------------------------------------
// Metrics: counters + latency histograms (original: /metrics, OTLP)
// ---------------------------------------------------------------------

pub const LATENCY_BUCKETS_SECS: &[f64] =
    &[0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0, 60.0];

#[derive(Debug, Default, Clone)]
struct Histogram {
    buckets: Vec<u64>,
    sum_secs: f64,
    count: u64,
}

impl Histogram {
    fn observe(&mut self, secs: f64) {
        if self.buckets.len() != LATENCY_BUCKETS_SECS.len() + 1 {
            self.buckets = vec![0; LATENCY_BUCKETS_SECS.len() + 1];
        }
        let idx = LATENCY_BUCKETS_SECS
            .iter()
            .position(|bound| secs <= *bound)
            .unwrap_or(LATENCY_BUCKETS_SECS.len());
        self.buckets[idx] += 1;
        self.sum_secs += secs.max(0.0);
        self.count += 1;
    }
}

/// Request-plane metrics registry. Labels are bounded by
/// construction: route names come from a fixed set, providers from
/// config, status is collapsed to its class.
#[derive(Debug, Default)]
pub struct MetricsRegistry {
    counters: BTreeMap<String, u64>,
    latency_by_provider: BTreeMap<String, Histogram>,
    latency_all: Histogram,
    pub in_flight: i64,
    pub started_at_ms: u64,
}

impl MetricsRegistry {
    pub fn new(started_at_ms: u64) -> Self {
        Self { started_at_ms, ..Default::default() }
    }

    pub fn inc(&mut self, name: &str) {
        *self.counters.entry(name.to_string()).or_insert(0) += 1;
    }

    pub fn add(&mut self, name: &str, n: u64) {
        *self.counters.entry(name.to_string()).or_insert(0) += n;
    }

    /// HA merge: counters take the max per key (cumulative sums
    /// from peer instances; never double-counted on re-import).
    pub fn merge_counters(&mut self, counters: &Value) -> usize {
        let mut merged = 0;
        if let Some(map) = counters.as_object() {
            for (key, value) in map {
                if let Some(value) = value.as_u64() {
                    let entry = self.counters.entry(key.clone()).or_insert(0);
                    if value > *entry {
                        *entry = value;
                        merged += 1;
                    }
                }
            }
        }
        merged
    }

    pub fn counter(&self, name: &str) -> u64 {
        self.counters.get(name).copied().unwrap_or(0)
    }

    /// One finished ingress request.
    pub fn record_request(
        &mut self,
        route: &str,
        status: u16,
        provider: Option<&str>,
        latency_ms: f64,
    ) {
        self.inc(&format!("requests|{route}|{}xx", status / 100));
        self.inc("requests_total");
        if status >= 400 {
            self.inc("request_errors_total");
        }
        self.latency_all.observe(latency_ms / 1000.0);
        if let Some(provider) = provider {
            self.latency_by_provider
                .entry(provider.to_string())
                .or_default()
                .observe(latency_ms / 1000.0);
        }
    }

    pub fn snapshot(&self, now_ms: u64) -> Value {
        let counters: Map<String, Value> = self
            .counters
            .iter()
            .map(|(k, v)| (k.clone(), json!(v)))
            .collect();
        json!({
            "uptime_ms": now_ms.saturating_sub(self.started_at_ms),
            "in_flight": self.in_flight,
            "counters": counters,
            "latency": histogram_json(&self.latency_all),
            "latency_by_provider": self.latency_by_provider.iter()
                .map(|(p, h)| (p.clone(), histogram_json(h)))
                .collect::<Map<String, Value>>(),
        })
    }

    /// Prometheus text for the wave-18 series (appended to the
    /// wave-17 provider series by the caller).
    pub fn prometheus(&self, now_ms: u64) -> String {
        let mut out = String::new();
        out.push_str("# HELP unified_gateway_uptime_seconds Seconds since gateway start.\n# TYPE unified_gateway_uptime_seconds gauge\n");
        out.push_str(&format!(
            "unified_gateway_uptime_seconds {}\n",
            now_ms.saturating_sub(self.started_at_ms) as f64 / 1000.0
        ));
        out.push_str("# HELP unified_gateway_in_flight_requests Requests currently executing.\n# TYPE unified_gateway_in_flight_requests gauge\n");
        out.push_str(&format!("unified_gateway_in_flight_requests {}\n", self.in_flight));
        out.push_str("# HELP unified_gateway_requests_total Finished ingress requests by route and status class.\n# TYPE unified_gateway_requests_total counter\n");
        for (key, value) in &self.counters {
            if let Some(rest) = key.strip_prefix("requests|") {
                let mut parts = rest.split('|');
                let route = parts.next().unwrap_or("");
                let class = parts.next().unwrap_or("");
                out.push_str(&format!(
                    "unified_gateway_requests_total{{route=\"{}\",status_class=\"{}\"}} {}\n",
                    label_escape(route),
                    label_escape(class),
                    value
                ));
            }
        }
        for (name, help) in [
            ("failovers_total", "Requests served by a non-first candidate."),
            ("affinity_hits_total", "Session-affinity binding hits."),
            ("affinity_misses_total", "Session-affinity binding misses."),
            ("proxy_attempts_total", "Upstream attempts through a proxy."),
            ("proxy_errors_total", "Proxy tunnel/absolute-URI failures."),
            ("media_requests_total", "Media passthrough requests."),
            ("discovery_requests_total", "Provider model-discovery calls."),
            ("probe_requests_total", "Provider probe calls."),
            ("drain_rejections_total", "Requests rejected while draining."),
        ] {
            out.push_str(&format!(
                "# HELP unified_gateway_{name} {help}\n# TYPE unified_gateway_{name} counter\nunified_gateway_{name} {}\n",
                self.counter(name)
            ));
        }
        out.push_str("# HELP unified_gateway_request_duration_seconds Ingress request latency.\n# TYPE unified_gateway_request_duration_seconds histogram\n");
        out.push_str(&histogram_prometheus("unified_gateway_request_duration_seconds", "", &self.latency_all));
        out.push_str("# HELP unified_gateway_provider_duration_seconds Upstream attempt latency by provider.\n# TYPE unified_gateway_provider_duration_seconds histogram\n");
        for (provider, hist) in &self.latency_by_provider {
            out.push_str(&histogram_prometheus(
                "unified_gateway_provider_duration_seconds",
                &format!("provider=\"{}\"", label_escape(provider)),
                hist,
            ));
        }
        out
    }

    /// OTLP/HTTP JSON metrics payload (resourceMetrics) for a
    /// collector; served by the admin endpoint and pushable by an
    /// operator cron. Sums are cumulative, temporality 2.
    pub fn otlp_json(&self, now_ms: u64, instance_id: &str) -> Value {
        let mut metrics: Vec<Value> = Vec::new();
        for (key, value) in &self.counters {
            if let Some(rest) = key.strip_prefix("requests|") {
                let mut parts = rest.split('|');
                let route = parts.next().unwrap_or("");
                let class = parts.next().unwrap_or("");
                metrics.push(json!({
                    "name": "unified.gateway.requests",
                    "unit": "{request}",
                    "sum": {"aggregationTemporality": 2, "isMonotonic": true,
                        "dataPoints": [{
                            "attributes": [
                                {"key": "route", "value": {"stringValue": route}},
                                {"key": "status_class", "value": {"stringValue": class}},
                            ],
                            "timeUnixNano": (now_ms * 1_000_000).to_string(),
                            "asInt": value.to_string(),
                        }]},
                }));
            }
        }
        metrics.push(json!({
            "name": "unified.gateway.in_flight",
            "unit": "{request}",
            "gauge": {"dataPoints": [{
                "timeUnixNano": (now_ms * 1_000_000).to_string(),
                "asInt": self.in_flight.to_string(),
            }]},
        }));
        let hist = &self.latency_all;
        let bucket_counts: Vec<String> = if hist.buckets.is_empty() {
            vec!["0".to_string(); LATENCY_BUCKETS_SECS.len() + 1]
        } else {
            hist.buckets.iter().map(u64::to_string).collect()
        };
        metrics.push(json!({
            "name": "unified.gateway.request.duration",
            "unit": "s",
            "histogram": {"aggregationTemporality": 2, "dataPoints": [{
                "timeUnixNano": (now_ms * 1_000_000).to_string(),
                "count": hist.count.to_string(),
                "sum": hist.sum_secs,
                "bucketCounts": bucket_counts,
                "explicitBounds": LATENCY_BUCKETS_SECS,
            }]},
        }));
        json!({"resourceMetrics": [{
            "resource": {"attributes": [
                {"key": "service.name", "value": {"stringValue": "unified-gateway"}},
                {"key": "service.instance.id", "value": {"stringValue": instance_id}},
            ]},
            "scopeMetrics": [{"scope": {"name": "unified-gateway"},
                              "metrics": metrics}],
        }]})
    }
}

fn histogram_json(hist: &Histogram) -> Value {
    json!({
        "count": hist.count,
        "sum_secs": hist.sum_secs,
        "buckets": LATENCY_BUCKETS_SECS.iter().enumerate()
            .map(|(i, bound)| json!({"le": bound,
                "count": hist.buckets.get(i).copied().unwrap_or(0)}))
            .collect::<Vec<_>>(),
        "overflow": hist.buckets.last().copied().unwrap_or(0),
    })
}

fn histogram_prometheus(name: &str, labels: &str, hist: &Histogram) -> String {
    let mut out = String::new();
    let mut cumulative = 0u64;
    for (i, bound) in LATENCY_BUCKETS_SECS.iter().enumerate() {
        cumulative += hist.buckets.get(i).copied().unwrap_or(0);
        let all = if labels.is_empty() {
            format!("le=\"{bound}\"")
        } else {
            format!("{labels},le=\"{bound}\"")
        };
        out.push_str(&format!("{name}_bucket{{{all}}} {cumulative}\n"));
    }
    cumulative += hist.buckets.last().copied().unwrap_or(0);
    let all = if labels.is_empty() {
        "le=\"+Inf\"".to_string()
    } else {
        format!("{labels},le=\"+Inf\"")
    };
    out.push_str(&format!("{name}_bucket{{{all}}} {cumulative}\n"));
    let suffix = if labels.is_empty() { String::new() } else { format!("{{{labels}}}") };
    out.push_str(&format!("{name}_sum{suffix} {}\n", hist.sum_secs));
    out.push_str(&format!("{name}_count{suffix} {}\n", hist.count));
    out
}

pub fn label_escape(raw: &str) -> String {
    raw.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n")
}

/// Packaged Grafana dashboard (importable JSON) over the exported
/// series — the original shipped a dashboard; here it is served by
/// the admin API so it can never drift from the metric names.
pub fn grafana_dashboard() -> Value {
    let panel = |id: u64, title: &str, expr: &str, y: u64| {
        json!({
            "id": id, "type": "timeseries", "title": title,
            "gridPos": {"x": 0, "y": y, "w": 24, "h": 8},
            "targets": [{"expr": expr, "refId": "A"}],
            "datasource": {"type": "prometheus", "uid": "${DS_PROMETHEUS}"},
        })
    };
    json!({
        "title": "Unified Gateway",
        "uid": "unified-gateway",
        "schemaVersion": 39,
        "version": 1,
        "refresh": "30s",
        "templating": {"list": [{
            "name": "DS_PROMETHEUS", "type": "datasource",
            "query": "prometheus", "current": {},
        }]},
        "panels": [
            panel(1, "Request rate by route/status",
                  "sum by (route, status_class) (rate(unified_gateway_requests_total[5m]))", 0),
            panel(2, "p95 request latency",
                  "histogram_quantile(0.95, sum by (le) (rate(unified_gateway_request_duration_seconds_bucket[5m])))", 8),
            panel(3, "Provider errors",
                  "sum by (provider) (rate(unified_gateway_provider_errors_total[5m]))", 16),
            panel(4, "Circuit breakers open",
                  "unified_gateway_circuit_breaker_open", 24),
            panel(5, "In-flight requests",
                  "unified_gateway_in_flight_requests", 32),
            panel(6, "Failovers and affinity",
                  "rate(unified_gateway_failovers_total[5m])", 40),
        ],
    })
}

/// Packaged Prometheus alert rules over the exported series.
pub fn prometheus_alerts() -> String {
    "\
groups:
  - name: unified-gateway
    rules:
      - alert: UnifiedGatewayDown
        expr: unified_gateway_up == 0
        for: 1m
        labels: {severity: critical}
        annotations: {summary: \"Unified gateway is not serving\"}
      - alert: UnifiedGatewayHighErrorRate
        expr: |
          sum(rate(unified_gateway_requests_total{status_class=\"5xx\"}[5m]))
          / clamp_min(sum(rate(unified_gateway_requests_total[5m])), 0.001) > 0.1
        for: 5m
        labels: {severity: warning}
        annotations: {summary: \"Gateway 5xx rate above 10% for 5m\"}
      - alert: UnifiedGatewayBreakerOpen
        expr: unified_gateway_circuit_breaker_open == 1
        for: 5m
        labels: {severity: warning}
        annotations: {summary: \"A provider circuit breaker has been open for 5m\"}
      - alert: UnifiedGatewaySlowP95
        expr: |
          histogram_quantile(0.95,
            sum by (le) (rate(unified_gateway_request_duration_seconds_bucket[5m]))) > 10
        for: 10m
        labels: {severity: warning}
        annotations: {summary: \"Gateway p95 latency above 10s for 10m\"}
"
    .to_string()
}

// ---------------------------------------------------------------------
// Operator event ring (original: events stream / activity / inspector)
// ---------------------------------------------------------------------

/// Bounded ring of recent gateway events (route decisions,
/// failovers, affinity, drain, probe, discovery). Fields are
/// operator-safe by construction at the call sites: provider ids,
/// model names, statuses, counts — never keys or prompt text.
#[derive(Debug)]
pub struct EventRing {
    cap: usize,
    events: VecDeque<Value>,
    pub seq: u64,
}

impl Default for EventRing {
    fn default() -> Self {
        Self::new(512)
    }
}

impl EventRing {
    pub fn new(cap: usize) -> Self {
        Self { cap: cap.max(1), events: VecDeque::new(), seq: 0 }
    }

    pub fn push(&mut self, at_ms: u64, kind: &str, fields: Value) {
        self.seq += 1;
        let mut row = Map::new();
        row.insert("seq".into(), json!(self.seq));
        row.insert("at_ms".into(), json!(at_ms));
        row.insert("kind".into(), json!(kind));
        if let Value::Object(fields) = fields {
            for (k, v) in fields {
                row.insert(k, v);
            }
        }
        self.events.push_back(Value::Object(row));
        while self.events.len() > self.cap {
            self.events.pop_front();
        }
    }

    /// Events after `since_seq`, oldest first, at most `limit`.
    pub fn list(&self, since_seq: u64, limit: usize) -> Vec<Value> {
        self.events
            .iter()
            .filter(|e| e["seq"].as_u64().unwrap_or(0) > since_seq)
            .take(limit.max(1))
            .cloned()
            .collect()
    }
}

// ---------------------------------------------------------------------
// HA / drain state (original: HA control plane, drain endpoint)
// ---------------------------------------------------------------------

/// High-availability runtime state for one gateway instance.
/// The unified tool is a single binary by design, so HA is a
/// summarized stronger-for-local equivalent: drain/readiness for
/// load-balancer removal, a stable instance id, heartbeat, and
/// state export/import (affinity bindings + counters + breaker
/// view) that peer instances merge — no Postgres/Redis needed.
#[derive(Debug, Clone)]
pub struct HaState {
    pub instance_id: String,
    pub draining: bool,
    pub drain_reason: Option<String>,
    pub started_at_ms: u64,
    pub heartbeat_at_ms: u64,
    pub peers: BTreeMap<String, u64>,
}

impl HaState {
    pub fn new(instance_id: String, now_ms: u64) -> Self {
        Self {
            instance_id,
            draining: false,
            drain_reason: None,
            started_at_ms: now_ms,
            heartbeat_at_ms: now_ms,
            peers: BTreeMap::new(),
        }
    }

    pub fn snapshot(&self, now_ms: u64, in_flight: i64) -> Value {
        let peers: Vec<Value> = self
            .peers
            .iter()
            .map(|(id, seen)| {
                json!({"instance_id": id, "last_seen_ms": seen,
                       "age_ms": now_ms.saturating_sub(*seen),
                       "alive": now_ms.saturating_sub(*seen) < 30_000})
            })
            .collect();
        json!({
            "instance_id": self.instance_id,
            "draining": self.draining,
            "drain_reason": self.drain_reason,
            "started_at_ms": self.started_at_ms,
            "uptime_ms": now_ms.saturating_sub(self.started_at_ms),
            "heartbeat_at_ms": self.heartbeat_at_ms,
            "in_flight": in_flight,
            "ready": !self.draining,
            "peers": peers,
        })
    }
}

// ---------------------------------------------------------------------
// Backup / config history helpers (original: backup/restore, history)
// ---------------------------------------------------------------------

/// Canonical JSON (object keys sorted recursively) for checksums.
pub fn canonical_json(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let parts: Vec<String> = keys
                .iter()
                .map(|k| {
                    format!(
                        "{}:{}",
                        serde_json::to_string(k).unwrap_or_default(),
                        canonical_json(&map[*k])
                    )
                })
                .collect();
            format!("{{{}}}", parts.join(","))
        }
        Value::Array(rows) => {
            let parts: Vec<String> = rows.iter().map(canonical_json).collect();
            format!("[{}]", parts.join(","))
        }
        other => other.to_string(),
    }
}

pub fn checksum_json(value: &Value) -> String {
    unified_core::bug_monitor::sha256_hex(canonical_json(value).as_bytes())
}

/// One config-history entry (ring kept by the gateway).
pub fn history_entry(at_ms: u64, action: &str, summary: &str, state: &Value) -> Value {
    json!({
        "at_ms": at_ms,
        "action": action,
        "summary": summary,
        "checksum": checksum_json(state),
    })
}

// ---------------------------------------------------------------------
// Model discovery parsing (original: provider-discover)
// ---------------------------------------------------------------------

/// Extract model ids from a provider models payload in any of the
/// shapes the supported kinds return: OpenAI `{data:[{id}]}`,
/// Ollama `{models:[{name}]}`, Gemini `{models:[{name:"models/x"}]}`,
/// Anthropic `{data:[{id}]}`.
pub fn parse_discovered_models(payload: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    // OpenAI/Azure/OpenCode `data`, Gemini/Ollama/Vertex `models`,
    // Bedrock control-plane `modelSummaries` (wave 20: the Bedrock
    // listing shape was silently discovered as zero models).
    for key in ["data", "models", "modelSummaries", "publisherModels"] {
        if let Some(rows) = payload[key].as_array() {
            for row in rows {
                let id = row["id"]
                    .as_str()
                    .or_else(|| row["modelId"].as_str())
                    .or_else(|| row["name"].as_str())
                    .or_else(|| row["model"].as_str())
                    .map(|s| s.strip_prefix("models/").unwrap_or(s).to_string());
                if let Some(id) = id.filter(|s| !s.is_empty()) {
                    if !out.contains(&id) {
                        out.push(id);
                    }
                }
            }
        }
    }
    out.sort();
    out
}

/// Validate one custom upstream header name/value. Hop-by-hop and
/// credential-override headers are refused: custom headers must
/// never silently replace auth, framing or the proxy tunnel.
pub fn validate_custom_header(name: &str, value: &str) -> Result<(), String> {
    let lower = name.trim().to_ascii_lowercase();
    if lower.is_empty()
        || !lower
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(format!("invalid custom header name {name:?}"));
    }
    const RESERVED: &[&str] = &[
        "host", "content-length", "connection", "transfer-encoding",
        "authorization", "x-api-key", "api-key", "x-goog-api-key",
        "proxy-authorization", "proxy-connection", "te", "trailer",
        "upgrade", "keep-alive",
    ];
    if RESERVED.contains(&lower.as_str()) {
        return Err(format!(
            "custom header {name} is reserved (auth/framing headers are gateway-owned)"
        ));
    }
    if value.chars().any(|c| c.is_control()) || value.len() > 8192 {
        return Err(format!("custom header {name} value is invalid or too long"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_parse_redacts_password() {
        let p = ProxyConfig::parse("http://user:s3cret@proxy.local:3128").unwrap();
        assert_eq!(p.host, "proxy.local");
        assert_eq!(p.port, 3128);
        assert_eq!(p.redacted(), "http://user@proxy.local:3128");
        assert!(!p.redacted().contains("s3cret"));
        assert!(p.basic_auth().unwrap().starts_with("Basic "));
        let s = ProxyConfig::parse("socks5h://[::1]").unwrap();
        assert_eq!(s.port, 1080);
        assert_eq!(s.authority(), "[::1]:1080");
        assert!(ProxyConfig::parse("ftp://x:21").is_err());
        assert!(ProxyConfig::parse("http://x:99999").is_err());
        assert!(ProxyConfig::parse("http://x:8080/path").is_err());
        let err = ProxyConfig::parse("http://user:s3cret@x:bad").unwrap_err();
        assert!(!err.contains("s3cret"), "{err}");
    }

    #[test]
    fn no_proxy_suffix_and_port_rules() {
        assert!(no_proxy_match("localhost,127.0.0.1", "127.0.0.1", 11434));
        assert!(no_proxy_match(".example.com", "api.example.com", 443));
        assert!(no_proxy_match("example.com", "example.com", 443));
        assert!(!no_proxy_match("example.com", "notexample.com", 443));
        assert!(no_proxy_match("api.example.com:8443", "api.example.com", 8443));
        assert!(!no_proxy_match("api.example.com:8443", "api.example.com", 443));
        assert!(no_proxy_match("*", "anything", 80));
    }

    #[test]
    fn egress_policy_allowlist_and_private() {
        let policy = EgressPolicy {
            allow_host_suffixes: vec!["example.com".into(), "127.0.0.1".into()],
            deny_private_ips: true,
            deny_loopback: false,
        };
        assert!(policy.check_url("https://api.example.com/v1").is_ok());
        assert!(policy.check_url("https://evil.test/v1").is_err());
        // Allow-listed but private: deny-private still wins for IPs
        // other than the exact allow entry is not an exception.
        assert!(policy.check_url("http://10.0.0.5:8080/v1").is_err());
        assert!(policy.check_url("http://127.0.0.1:11434/api").is_ok());
        let strict = EgressPolicy { deny_loopback: true, ..Default::default() };
        assert!(strict.check_url("http://localhost:11434").is_err());
        assert!(EgressPolicy::default().check_url("http://10.0.0.1").is_ok());
    }

    #[test]
    fn affinity_bind_lookup_expire_rebind_and_ha_merge() {
        let mut a = SessionAffinity::new(1000, 2);
        let h = session_hash("scope", "sess-1", "m1");
        assert_eq!(a.lookup(&h, 100), None);
        a.bind(&h, "p-a", 100);
        assert_eq!(a.lookup(&h, 200).as_deref(), Some("p-a"));
        a.bind(&h, "p-b", 300);
        assert_eq!(a.rebinds, 1);
        assert_eq!(a.lookup(&h, 5000), None, "expired binding must miss");
        // HA export/import round-trip.
        a.bind(&h, "p-c", 6000);
        let exported = a.export(6100);
        let mut b = SessionAffinity::default();
        assert_eq!(b.import(&exported, 6200), 1);
        assert_eq!(b.peek(&h, 6300).as_deref(), Some("p-c"));
        // Bounded: third binding evicts the oldest.
        let mut c = SessionAffinity::new(10_000, 2);
        for i in 0..3 {
            c.bind(&session_hash("", &format!("s{i}"), "m"), "p", 0);
        }
        assert_eq!(c.snapshot(1)["bindings"], 2);
    }

    #[test]
    fn session_extraction_precedence_and_bounds() {
        let headers = vec![
            ("x-session-id".to_string(), "generic".to_string()),
            ("X-Claude-Code-Session-Id".to_string(), "claude".to_string()),
        ];
        let body = json!({"metadata": {"session_id": "body"}});
        assert_eq!(session_key_from(&headers, Some(&body)).as_deref(), Some("claude"));
        assert_eq!(session_key_from(&[], Some(&body)).as_deref(), Some("body"));
        let bad = vec![("x-session-id".to_string(), "a\r\nb".to_string())];
        assert_eq!(session_key_from(&bad, None), None);
        let v1 = opencode_session_value("go", "", Some("sess"), "m", None);
        let v2 = opencode_session_value("go", "", Some("sess"), "other", None);
        assert_eq!(v1, v2, "session-derived value is model-independent");
        assert!(v1.starts_with("ses_") && v1.len() == 36);
        assert_ne!(v1, opencode_session_value("go", "scope2", Some("sess"), "m", None));
    }

    #[test]
    fn metrics_histogram_prometheus_and_otlp() {
        let mut m = MetricsRegistry::new(1000);
        m.record_request("chat", 200, Some("p-a"), 120.0);
        m.record_request("chat", 502, Some("p-a"), 3000.0);
        m.inc("failovers_total");
        let text = m.prometheus(61_000);
        assert!(text.contains("unified_gateway_requests_total{route=\"chat\",status_class=\"2xx\"} 1"));
        assert!(text.contains("unified_gateway_request_duration_seconds_bucket{le=\"+Inf\"} 2"));
        assert!(text.contains("unified_gateway_failovers_total 1"));
        let otlp = m.otlp_json(61_000, "inst-1");
        assert_eq!(otlp["resourceMetrics"][0]["scopeMetrics"][0]["metrics"]
            .as_array().unwrap().len(), 4);
        assert!(grafana_dashboard()["panels"].as_array().unwrap().len() >= 5);
        assert!(prometheus_alerts().contains("UnifiedGatewayDown"));
    }

    #[test]
    fn discovery_shapes_and_header_validation() {
        assert_eq!(
            parse_discovered_models(&json!({"data": [{"id": "b"}, {"id": "a"}]})),
            vec!["a", "b"]
        );
        assert_eq!(
            parse_discovered_models(&json!({"models": [{"name": "llama3"}]})),
            vec!["llama3"]
        );
        assert_eq!(
            parse_discovered_models(&json!({"models": [{"name": "models/gemini-x"}]})),
            vec!["gemini-x"]
        );
        assert!(validate_custom_header("x-tenant", "acme").is_ok());
        assert!(validate_custom_header("Authorization", "Bearer x").is_err());
        assert!(validate_custom_header("x-bad", "a\r\nb").is_err());
    }

    #[test]
    fn checksum_is_key_order_independent() {
        let a = json!({"b": 1, "a": {"d": 2, "c": 3}});
        let b = json!({"a": {"c": 3, "d": 2}, "b": 1});
        assert_eq!(checksum_json(&a), checksum_json(&b));
        assert_ne!(checksum_json(&a), checksum_json(&json!({"a": 1})));
    }
}
