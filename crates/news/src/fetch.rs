//! Feed fetching with the Go backend's SSRF guard (§48, §153, launch
//! blocker §317) and conditional-GET behaviour (§151): timeout, size
//! cap, redirect re-validation, ETag/Last-Modified, content-type check.
//!
//! `https://` feeds are fetched over rustls with public web roots
//! (webpki-roots), SNI/verification against the URL host, while the TCP
//! connection still goes to the SSRF-validated IP. The guard is applied
//! to the resolved IPs and the connection is made to a validated IP, so
//! a DNS answer cannot be swapped between check and connect.

use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

trait ReadWrite: Read + Write {
    fn set_timeouts(&self, timeout: Duration);
}
impl ReadWrite for TcpStream {
    fn set_timeouts(&self, timeout: Duration) {
        let _ = self.set_read_timeout(Some(timeout));
        let _ = self.set_write_timeout(Some(timeout));
    }
}
impl ReadWrite for rustls::StreamOwned<rustls::ClientConnection, TcpStream> {
    fn set_timeouts(&self, timeout: Duration) {
        self.sock.set_timeouts(timeout);
    }
}

#[derive(Debug, Clone)]
pub struct FetchOptions {
    pub timeout: Duration,
    pub max_bytes: usize,
    pub max_redirects: usize,
    /// Test-only escape hatch (Go `SSRFGuard.AllowPrivate`); never set
    /// for publisher-supplied URLs in production paths.
    pub allow_private: bool,
    pub user_agent: String,
    /// Accept `text/html` bodies. Feed fetching rejects HTML (bad
    /// feed URL / bot wall); article full-text extraction
    /// ([`crate::extract`]) sets this explicitly.
    pub allow_html: bool,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    /// Allow an https -> http redirect. Default false: a downgrade
    /// strips transport integrity for feed content; the rare
    /// misconfigured publisher can be opted in per source.
    pub allow_downgrade: bool,
    /// Explicit HTTP CONNECT proxy (`http://[user:pass@]host:port`).
    /// Credentials are used for the Proxy-Authorization header only
    /// and never appear in errors, logs or the bug monitor.
    pub proxy: Option<String>,
    /// When `proxy` is None, consult the standard environment
    /// (`https_proxy`/`http_proxy`/`all_proxy`, honouring
    /// `no_proxy`), like curl and Go's ProxyFromEnvironment. Users
    /// on filtered networks often have no direct egress at all
    /// (proven live wave 14); without this, fetching is simply dead
    /// there. Never applied to `allow_private` (local fixture)
    /// fetches or loopback/private literal targets.
    pub env_proxy: bool,
}

impl Default for FetchOptions {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(20),
            max_bytes: 2 << 20,
            max_redirects: 5,
            allow_private: false,
            user_agent: "unified-news/0.1".into(),
            allow_html: false,
            etag: None,
            last_modified: None,
            allow_downgrade: false,
            proxy: None,
            env_proxy: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct FetchResponse {
    pub status: u16,
    pub not_modified: bool,
    pub body: String,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub content_type: String,
    pub final_url: String,
    pub duration: Duration,
}

// ---------------------------------------------------------------------------
// SSRF guard (Go feed/fetcher/ssrf.go)
// ---------------------------------------------------------------------------

const BLOCKED_HOSTS: &[&str] = &["localhost", "metadata", "metadata.google.internal", "instance-data"];
const ALLOWED_PORTS: &[u16] = &[80, 443, 8080, 8443];

/// Blocked IPv4 ranges: (network, prefix bits) from Go `blockedNetworks`.
const BLOCKED_V4: &[(u32, u32)] = &[
    (0x0000_0000, 8),   // 0.0.0.0/8
    (0x0a00_0000, 8),   // 10.0.0.0/8
    (0x6440_0000, 10),  // 100.64.0.0/10 CGNAT
    (0x7f00_0000, 8),   // 127.0.0.0/8 loopback
    (0xa9fe_0000, 16),  // 169.254.0.0/16 link-local (incl. cloud metadata)
    (0xac10_0000, 12),  // 172.16.0.0/12
    (0xc000_0000, 24),  // 192.0.0.0/24
    (0xc000_0200, 24),  // 192.0.2.0/24 TEST-NET-1
    (0xc0a8_0000, 16),  // 192.168.0.0/16
    (0xc01f_c400, 24),  // 192.31.196.0/24 AS112-v4 (special-purpose)
    (0xc034_c100, 24),  // 192.52.193.0/24 AMT (special-purpose)
    (0xc058_6300, 24),  // 192.88.99.0/24 deprecated 6to4 relay anycast
    (0xc0af_3000, 24),  // 192.175.48.0/24 direct-delegation AS112
    (0xc612_0000, 15),  // 198.18.0.0/15 benchmarking
    (0xc633_6400, 24),  // 198.51.100.0/24 TEST-NET-2
    (0xcb00_7100, 24),  // 203.0.113.0/24 TEST-NET-3
    (0xe000_0000, 4),   // 224.0.0.0/4 multicast
    (0xf000_0000, 4),   // 240.0.0.0/4 reserved
];

pub fn check_ip(ip: IpAddr) -> Result<(), String> {
    match ip {
        IpAddr::V4(v4) => {
            let bits = u32::from(v4);
            for (network, prefix) in BLOCKED_V4 {
                let mask = if *prefix == 0 { 0 } else { u32::MAX << (32 - prefix) };
                if bits & mask == network & mask {
                    return Err(format!("ssrf: address {ip} is not permitted"));
                }
            }
            Ok(())
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return check_ip(IpAddr::V4(v4));
            }
            let seg = v6.segments();
            // IPv4 embedded in translation/tunnelling prefixes must
            // pass the IPv4 guard too: NAT64 64:ff9b::/96, v4-translated
            // ::ffff:0:0/96, 6to4 2002::/16, Teredo 2001::/32 (client
            // v4 is XORed with 0xffffffff in the last 32 bits), and
            // the deprecated v4-compatible ::a.b.c.d form (::/96),
            // which some stacks still route as the embedded v4.
            let embedded: Option<std::net::Ipv4Addr> = if seg[..6] == [0; 6] {
                Some(std::net::Ipv4Addr::new(
                    (seg[6] >> 8) as u8, seg[6] as u8, (seg[7] >> 8) as u8, seg[7] as u8,
                ))
            } else if seg[0] == 0x0064 && seg[1] == 0xff9b && seg[2] == 0 {
                Some(std::net::Ipv4Addr::new(
                    (seg[6] >> 8) as u8, seg[6] as u8, (seg[7] >> 8) as u8, seg[7] as u8,
                ))
            } else if seg[0] == 0 && seg[1] == 0 && seg[2] == 0 && seg[3] == 0
                && seg[4] == 0xffff && seg[5] == 0
            {
                Some(std::net::Ipv4Addr::new(
                    (seg[6] >> 8) as u8, seg[6] as u8, (seg[7] >> 8) as u8, seg[7] as u8,
                ))
            } else if seg[0] == 0x2002 {
                Some(std::net::Ipv4Addr::new(
                    (seg[1] >> 8) as u8, seg[1] as u8, (seg[2] >> 8) as u8, seg[2] as u8,
                ))
            } else if seg[0] == 0x2001 && seg[1] == 0 {
                let v4 = (!((seg[6] as u32) << 16 | seg[7] as u32)).to_be_bytes();
                Some(std::net::Ipv4Addr::from(v4))
            } else {
                None
            };
            if let Some(v4) = embedded {
                check_ip(IpAddr::V4(v4))?;
            }
            let blocked = v6.is_loopback()
                || v6.is_unspecified()
                || (seg[0] & 0xfe00) == 0xfc00 // fc00::/7 unique-local
                || (seg[0] & 0xffc0) == 0xfe80 // fe80::/10 link-local
                || (seg[0] & 0xff00) == 0xff00 // ff00::/8 multicast
                || (seg[0] == 0x0100 && seg[1] == 0 && seg[2] == 0 && seg[3] == 0) // 100::/64 discard
                || (seg[0] == 0x0064 && seg[1] == 0xff9b && seg[2] != 0) // NAT64 local-use 64:ff9b:1::/48 + unallocated
                || (seg[0] == 0x2001 && seg[1] == 0x0db8) // documentation
                || (seg[0] & 0xfff0) == 0x3ff0 // 3fff::/20 documentation (RFC 9637)
                || seg[0] == 0x5f00 // 5f00::/16 SRv6 SIDs (special-purpose)
                || (seg[0] == 0x2001 && seg[1] == 0x0002) // benchmarking 2001:2::/48
                || (seg[0] == 0x2001 && seg[1] == 0x0001) // 2001:1::/48 port-control / anycast special
                || (seg[0] == 0x2001 && seg[1] == 0x0003) // 2001:3::/32 AMT
                || (seg[0] == 0x2001 && seg[1] == 0x0004 && seg[2] == 0x0112) // AS112-v6
                || (seg[0] == 0x2001 && (seg[1] & 0xfff0) == 0x0010) // ORCHID 2001:10::/28
                || (seg[0] == 0x2001 && (seg[1] & 0xfff0) == 0x0020) // ORCHIDv2 2001:20::/28
                || v6.to_string() == "fd00:ec2::254"; // cloud metadata
            if blocked {
                Err(format!("ssrf: address {ip} is not permitted"))
            } else {
                Ok(())
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct UrlParts {
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub explicit_port: bool,
    pub path_query: String,
}

pub fn parse_url(url: &str) -> Result<UrlParts, String> {
    let (scheme, host, port, path, query) = crate::normalize::split_url(url)?;
    let default_port = if scheme == "https" { 443 } else { 80 };
    let path = if path.is_empty() { "/".to_string() } else { path };
    let path_query = if query.is_empty() { path } else { format!("{path}?{query}") };
    Ok(UrlParts {
        scheme,
        host,
        port: port.unwrap_or(default_port),
        explicit_port: port.is_some(),
        path_query,
    })
}

/// Validate scheme/host/port and IP literals without touching DNS.
/// Returns the parsed parts on success.
pub fn check_url(url: &str, allow_private: bool) -> Result<UrlParts, String> {
    // A fragment is never sent to the server; silently dropping
    // one would fetch a different URL than the one registered
    // (same rule as the proxy URL below). OPML import strips
    // fragments before this guard; a stored/typed feed URL that
    // still carries one is refused, not quietly rewritten.
    if url.contains('#') {
        return Err("fetcher: feed URL must not carry a fragment".into());
    }
    // Credentials in a feed URL are never legitimate here and the
    // userinfo form is a classic host-confusion trick
    // (http://trusted.example@127.0.0.1/).
    let authority = url
        .split_once("://")
        .map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or(""))
        .unwrap_or("");
    if authority.contains('@') {
        return Err("ssrf: credentials in feed URL are not permitted".into());
    }
    let parts = parse_url(url)?;
    if allow_private {
        return Ok(parts);
    }
    let host = parts.host.trim_end_matches('.').to_lowercase();
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    if BLOCKED_HOSTS.contains(&bare)
        || host.ends_with(".local")
        || host.ends_with(".internal")
        || host.ends_with(".localhost")
        || host.ends_with(".home.arpa")
    {
        return Err(format!("ssrf: host {host:?} is not permitted"));
    }
    if parts.explicit_port && !ALLOWED_PORTS.contains(&parts.port) {
        return Err(format!("ssrf: port {} is not permitted", parts.port));
    }
    // Percent in a host is either an encoded separator or an IPv6
    // zone id ([fe80::1%25eth0] reaches link-local with a zone);
    // neither is a legitimate feed host.
    if bare.contains('%') {
        return Err(format!("ssrf: host {host:?} is not permitted"));
    }
    if bare.len() > 253 || bare.split('.').any(|label| label.len() > 63) {
        return Err(format!("ssrf: host {host:?} is not permitted"));
    }
    if let Ok(ip) = bare.parse::<IpAddr>() {
        check_ip(ip)?;
    } else if let Some(v4) = parse_numeric_ipv4(bare) {
        // 2130706433 / 0x7f000001 / 0177.0.0.1 / 127.1 spellings of a
        // blocked address are blocked, not left for the resolver.
        check_ip(IpAddr::V4(v4))?;
    } else if looks_numeric_host(bare) {
        return Err(format!("ssrf: host {host:?} is not permitted"));
    } else {
        // A DNS *name* must be a plausible public FQDN (wave 16).
        // Single-label names resolve through search domains / mDNS /
        // NetBIOS-style intranet naming; reserved TLDs (.onion,
        // .alt, .example, .invalid, .test) can never be a public
        // publisher; underscore labels are service-discovery names;
        // hyphen-edge labels and all-numeric TLDs are resolver-
        // confusion shapes. IP literals above are exempt.
        let labels: Vec<&str> = bare.split('.').collect();
        let tld = labels.last().copied().unwrap_or("");
        let bad_label = labels.iter().any(|label| {
            label.is_empty()
                || label.starts_with('-')
                || label.ends_with('-')
                || label.contains('_')
        });
        if labels.len() < 2
            || bad_label
            || tld.chars().all(|c| c.is_ascii_digit())
            || matches!(
                tld,
                "onion" | "alt" | "example" | "invalid" | "test" | "local"
                    | "internal" | "localhost" | "arpa"
            )
        {
            return Err(format!("ssrf: host {host:?} is not permitted"));
        }
    }
    Ok(parts)
}

/// Parse inet_aton-style IPv4 spellings a resolver may accept even
/// though `IpAddr::from_str` rejects them: one integer
/// (`2130706433`, `0x7f000001`), hex/octal parts (`0x7f.1`,
/// `0177.0.0.1`), and short forms (`127.1`). Returns `Some` only when
/// every label is numeric in one of those bases, so a DNS name that
/// merely starts with digits is untouched.
pub fn parse_numeric_ipv4(host: &str) -> Option<std::net::Ipv4Addr> {
    let parse_part = |part: &str| -> Option<u64> {
        if part.is_empty() {
            return None;
        }
        if let Some(hex) = part.strip_prefix("0x").or_else(|| part.strip_prefix("0X")) {
            if hex.is_empty() || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
                return None;
            }
            u64::from_str_radix(hex, 16).ok()
        } else if part.len() > 1 && part.starts_with('0') {
            if !part.chars().all(|c| ('0'..='7').contains(&c)) {
                return None;
            }
            u64::from_str_radix(part, 8).ok()
        } else {
            if !part.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            part.parse::<u64>().ok()
        }
    };
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() > 4 {
        return None;
    }
    let mut values = Vec::new();
    for label in &labels {
        values.push(parse_part(label)?);
    }
    // inet_aton semantics: all but the last part are single bytes;
    // the last part fills the remaining bytes big-endian.
    let (head, last) = values.split_at(values.len() - 1);
    if head.iter().any(|v| *v > 255) {
        return None;
    }
    let remaining = 4 - head.len();
    if last[0] >= (1u64 << (8 * remaining)) {
        return None;
    }
    let mut octets = [0u8; 4];
    for (i, v) in head.iter().enumerate() {
        octets[i] = *v as u8;
    }
    let last_bytes = last[0].to_be_bytes();
    octets[head.len()..].copy_from_slice(&last_bytes[8 - remaining..]);
    Some(std::net::Ipv4Addr::from(octets))
}

/// True when a host is numeric-looking (all labels digits/hex) but
/// not a valid numeric IPv4: resolvers disagree on these, so the
/// guard rejects them outright instead of guessing.
fn looks_numeric_host(host: &str) -> bool {
    !host.is_empty()
        && host.split('.').all(|label| {
            !label.is_empty()
                && label
                    .trim_start_matches("0x")
                    .trim_start_matches("0X")
                    .chars()
                    .all(|c| c.is_ascii_hexdigit())
                && label.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false)
        })
}

/// 198.18.0.0/15 (RFC 2544 benchmarking) is also the fake-IP pool
/// TUN proxies (Clash/Surge-style, common on filtered networks)
/// answer DNS from: every public hostname resolves into this range
/// and the proxy intercepts the connection. Blocking it therefore
/// disables ALL fetching on such networks (proven live wave 14:
/// BBC Persian/Pashto resolved to 198.18.x and were refused while
/// the same URLs fetched fine in a browser/curl).
fn is_fake_ip_proxy_addr(ip: IpAddr) -> bool {
    let v4 = match ip {
        IpAddr::V4(v4) => Some(v4),
        IpAddr::V6(v6) => v6.to_ipv4_mapped(),
    };
    v4.map(|v4| u32::from(v4) & 0xfffe_0000 == 0xc612_0000).unwrap_or(false)
}

/// Validate resolved addresses. Reject if ANY answer is blocked
/// (Go behaviour), so a mixed public/private answer cannot smuggle
/// a private target — with one narrow exception: a DNS *name*
/// (never an IP literal, which `check_url` already refused) whose
/// EVERY answer lies in the fake-IP proxy pool above. That is the
/// signature of a fake-IP proxy answering for the name; the proxy,
/// not a LAN host, receives the connection, ports stay restricted
/// to `ALLOWED_PORTS`, and HTTPS still verifies the certificate
/// against the hostname. Mixed answers (fake-IP + anything else)
/// and every other blocked range still refuse.
fn validate_resolved(host_is_name: bool, addrs: &[SocketAddr]) -> Result<(), String> {
    if host_is_name && !addrs.is_empty() && addrs.iter().all(|a| is_fake_ip_proxy_addr(a.ip())) {
        return Ok(());
    }
    for addr in addrs {
        check_ip(addr.ip())?;
    }
    Ok(())
}

/// Resolve DNS and validate every answer (see `validate_resolved`).
fn resolve_checked(parts: &UrlParts, allow_private: bool) -> Result<Vec<SocketAddr>, String> {
    let bare = parts.host.trim_start_matches('[').trim_end_matches(']');
    let addrs: Vec<SocketAddr> = (bare, parts.port)
        .to_socket_addrs()
        .map_err(|e| format!("dns: {bare}: {e}"))?
        .collect();
    if addrs.is_empty() {
        return Err(format!("dns: no addresses for {bare:?}"));
    }
    if !allow_private {
        let host_is_name = bare.parse::<IpAddr>().is_err()
            && parse_numeric_ipv4(bare).is_none()
            && !looks_numeric_host(bare);
        validate_resolved(host_is_name, &addrs)?;
    }
    Ok(addrs)
}

// ---------------------------------------------------------------------------
// HTTP CONNECT proxy (env or explicit). The proxy resolves the target
// name, so local DNS validation is skipped on this path; `check_url`
// (scheme/host/port/literal-IP) still applies, and HTTPS still
// verifies the certificate against the target hostname end to end.
// ---------------------------------------------------------------------------

struct ProxyConfig {
    host: String,
    port: u16,
    /// Base64 `user:pass` for Proxy-Authorization. Secret: never
    /// formatted into errors/logs (manual Debug below redacts it).
    auth_b64: Option<String>,
}

impl std::fmt::Debug for ProxyConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProxyConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("auth_b64", &self.auth_b64.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

fn base64_encode(data: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

/// Parse `http://[user:pass@]host[:port]`. Error messages never echo
/// the raw value (it may carry credentials).
/// Validate an operator-supplied proxy URL without connecting
/// (settings UIs / config checks). Same rules as the fetch path.
pub fn validate_proxy_url(raw: &str) -> Result<(), String> {
    parse_proxy(raw).map(|_| ())
}

fn parse_proxy(raw: &str) -> Result<ProxyConfig, String> {
    let raw = raw.trim();
    // Whitespace/control anywhere is header-injection or a
    // copy-paste accident; a proxy URL is authority-only (an
    // optional trailing "/" and nothing else — a path/query/
    // fragment silently ignored would connect somewhere other
    // than what the operator wrote).
    if raw.chars().any(|c| c.is_control() || c == ' ' || c == '\\') {
        return Err("fetcher: invalid proxy URL".into());
    }
    let rest = raw.strip_prefix("http://")
        .ok_or("fetcher: proxy must be an http:// URL (CONNECT proxy)")?;
    let authority = match rest.split_once('/') {
        Some((authority, "")) => authority,
        Some(_) => return Err("fetcher: proxy URL must not carry a path".into()),
        None => rest,
    };
    if authority.contains(['?', '#']) {
        return Err("fetcher: proxy URL must not carry a query or fragment".into());
    }
    let (auth_b64, hostport) = match authority.rsplit_once('@') {
        Some((userinfo, hp)) => {
            if userinfo.is_empty()
                || userinfo.starts_with(':')
                || userinfo.contains(['\r', '\n', ' '])
            {
                return Err("fetcher: invalid proxy credentials".into());
            }
            (Some(base64_encode(userinfo.as_bytes())), hp)
        }
        None => (None, authority),
    };
    let (host, port) = if let Some(stripped) = hostport.strip_prefix('[') {
        let (h, tail) = stripped.split_once(']')
            .ok_or("fetcher: invalid proxy host")?;
        if h.parse::<std::net::Ipv6Addr>().is_err() {
            return Err("fetcher: invalid proxy host".into());
        }
        let p = match tail {
            "" => 8080,
            _ => tail.strip_prefix(':')
                .ok_or("fetcher: invalid proxy host")?
                .parse::<u16>().map_err(|_| "fetcher: invalid proxy port")?,
        };
        (h.to_string(), p)
    } else {
        match hostport.rsplit_once(':') {
            Some((h, p)) => (h.to_string(),
                p.parse::<u16>().map_err(|_| "fetcher: invalid proxy port")?),
            None => (hostport.to_string(), 8080),
        }
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() || host.contains(['\r', '\n', ' ', '@', '/', '?', '#', '%']) || port == 0 {
        return Err("fetcher: invalid proxy host/port".into());
    }
    // A proxy is operator configuration, so loopback/LAN proxies
    // (Clash/Surge-style, the common filtered-network setup) stay
    // legal — but cloud metadata endpoints never are: a proxy
    // value pointing there is config injection, not egress.
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    let metadata_ip = bare.parse::<IpAddr>().ok()
        .or_else(|| parse_numeric_ipv4(bare).map(IpAddr::V4))
        .is_some_and(|ip| match ip {
            IpAddr::V4(v4) => v4.octets()[0] == 169 && v4.octets()[1] == 254,
            IpAddr::V6(v6) => v6.to_string() == "fd00:ec2::254"
                || (v6.segments()[0] & 0xffc0) == 0xfe80,
        });
    if metadata_ip
        || matches!(bare, "metadata" | "metadata.google.internal" | "instance-data")
    {
        return Err("fetcher: proxy host is not permitted".into());
    }
    // Hostname shape: labels of letters/digits/hyphen/dot (IDN
    // kept), IP literals exempt. Underscore/empty labels are
    // resolver-confusion shapes.
    if bare.parse::<IpAddr>().is_err()
        && parse_numeric_ipv4(bare).is_none()
        && (bare.len() > 253
            || bare.split('.').any(|label| {
                label.is_empty()
                    || label.len() > 63
                    || label.starts_with('-')
                    || label.ends_with('-')
                    || !label.chars().all(|c| c.is_alphanumeric() || c == '-')
            }))
    {
        return Err("fetcher: invalid proxy host".into());
    }
    Ok(ProxyConfig { host, port, auth_b64 })
}

/// SSRF verdict for a target about to be fetched *through* a
/// proxy. The proxy resolves the name, so without this a public
/// name whose DNS answer is private (`127.0.0.1.nip.io`-style, or
/// a rebinding publisher) would make a local/LAN proxy connect to
/// internal services — the direct path's resolved-IP guard must
/// not evaporate just because a proxy is configured. Local
/// resolution failure is not a verdict (on filtered networks local
/// DNS may be poisoned/dead while the proxy resolves fine; the
/// name already passed `check_url`), but a successful local
/// resolution to a blocked address is refused.
fn proxy_target_verdict(host_is_name: bool, addrs: Option<&[SocketAddr]>) -> Result<(), String> {
    match addrs {
        Some(addrs) if !addrs.is_empty() => validate_resolved(host_is_name, addrs),
        _ => Ok(()),
    }
}

fn validate_target_for_proxy(parts: &UrlParts) -> Result<(), String> {
    let bare = parts.host.trim_start_matches('[').trim_end_matches(']');
    // IP literals (incl. numeric spellings) were judged by check_url.
    if bare.parse::<IpAddr>().is_ok() || parse_numeric_ipv4(bare).is_some() {
        return Ok(());
    }
    let addrs: Option<Vec<SocketAddr>> = (bare, parts.port)
        .to_socket_addrs()
        .ok()
        .map(|iter| iter.collect());
    proxy_target_verdict(true, addrs.as_deref())
}

fn no_proxy_matches(host: &str, list: &str) -> bool {
    let host = host.trim_end_matches('.').to_lowercase();
    list.split(',').map(|e| e.trim().to_lowercase()).any(|entry| {
        if entry.is_empty() { return false; }
        if entry == "*" { return true; }
        // Entry may carry a port or a leading dot; match exact host
        // or a dot-boundary suffix.
        let entry = entry.rsplit_once(':')
            .filter(|(_, p)| p.chars().all(|c| c.is_ascii_digit()))
            .map(|(h, _)| h.to_string())
            .unwrap_or(entry);
        let entry = entry.trim_start_matches('.').trim_end_matches('.');
        host == entry || host.ends_with(&format!(".{entry}"))
    })
}

/// Decide the proxy for one hop. `None` = direct connection.
fn proxy_for(parts: &UrlParts, opts: &FetchOptions) -> Option<Result<ProxyConfig, String>> {
    if opts.allow_private {
        return None; // local-fixture escape hatch stays direct/hermetic
    }
    if let Some(raw) = &opts.proxy {
        return Some(parse_proxy(raw));
    }
    if !opts.env_proxy {
        return None;
    }
    let var = |names: &[&str]| names.iter()
        .find_map(|n| std::env::var(n).ok().filter(|v| !v.trim().is_empty()));
    let raw = if parts.scheme == "https" {
        var(&["https_proxy", "HTTPS_PROXY", "all_proxy", "ALL_PROXY"])
    } else {
        var(&["http_proxy", "HTTP_PROXY", "all_proxy", "ALL_PROXY"])
    }?;
    if let Some(list) = var(&["no_proxy", "NO_PROXY"]) {
        if no_proxy_matches(&parts.host, &list) {
            return None;
        }
    }
    Some(parse_proxy(&raw))
}

/// TcpStream with a small prefix buffer (bytes a proxy sent in the
/// same packet as its CONNECT response head).
struct BufferedTcp {
    inner: TcpStream,
    prefix: std::collections::VecDeque<u8>,
}

impl Read for BufferedTcp {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if !self.prefix.is_empty() {
            let n = buf.len().min(self.prefix.len());
            for slot in &mut buf[..n] {
                *slot = self.prefix.pop_front().unwrap();
            }
            return Ok(n);
        }
        self.inner.read(buf)
    }
}
impl Write for BufferedTcp {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> { self.inner.write(buf) }
    fn flush(&mut self) -> std::io::Result<()> { self.inner.flush() }
}
impl ReadWrite for BufferedTcp {
    fn set_timeouts(&self, timeout: Duration) { self.inner.set_timeouts(timeout) }
}
impl ReadWrite for rustls::StreamOwned<rustls::ClientConnection, BufferedTcp> {
    fn set_timeouts(&self, timeout: Duration) { self.sock.set_timeouts(timeout) }
}

/// TCP connection to the proxy itself.
fn connect_proxy_tcp(proxy: &ProxyConfig, deadline: Instant) -> Result<TcpStream, String> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err("fetcher: timeout".into());
    }
    let mut last_err = String::new();
    let addrs: Vec<SocketAddr> = (proxy.host.as_str(), proxy.port)
        .to_socket_addrs()
        .map_err(|e| format!("fetcher: proxy dns {}: {e}", proxy.host))?
        .collect();
    for addr in &addrs {
        match TcpStream::connect_timeout(addr, remaining) {
            Ok(s) => {
                s.set_timeouts(remaining);
                return Ok(s);
            }
            Err(e) => last_err = format!("fetcher: proxy connect {}:{}: {e}", proxy.host, proxy.port),
        }
    }
    Err(last_err)
}

/// Open a CONNECT tunnel to `parts.host:parts.port` via the proxy
/// (HTTPS targets; plain HTTP uses absolute-URI form instead, which
/// some proxies require for port 80 — CONNECT there hangs, proven
/// live wave 14).
fn connect_via_proxy(
    proxy: &ProxyConfig,
    parts: &UrlParts,
    deadline: Instant,
) -> Result<BufferedTcp, String> {
    let mut tcp = connect_proxy_tcp(proxy, deadline)?;
    let target = format!("{}:{}", parts.host, parts.port);
    let mut req = format!(
        "CONNECT {target} HTTP/1.1\r\nHost: {target}\r\nProxy-Connection: keep-alive\r\n");
    if let Some(auth) = &proxy.auth_b64 {
        req.push_str(&format!("Proxy-Authorization: Basic {auth}\r\n"));
    }
    req.push_str("\r\n");
    tcp.write_all(req.as_bytes())
        .map_err(|e| format!("fetcher: proxy write: {e}"))?;
    // Read the response head (bounded); keep any tunneled bytes that
    // arrived in the same packet as the prefix.
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    let head_end = loop {
        if let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        if raw.len() > 16 * 1024 {
            return Err("fetcher: proxy response head too large".into());
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("fetcher: timeout".into());
        }
        tcp.set_timeouts(remaining);
        match tcp.read(&mut buf) {
            Ok(0) => return Err("fetcher: proxy closed during CONNECT".into()),
            Ok(n) => raw.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock
                || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                return Err("fetcher: timeout".into());
            }
            Err(e) => return Err(format!("fetcher: proxy read: {e}")),
        }
    };
    let head = String::from_utf8_lossy(&raw[..head_end]).into_owned();
    let status: u16 = head.lines().next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .ok_or("fetcher: malformed proxy response")?;
    if status != 200 {
        // Status only: proxy heads may echo credentials/URLs.
        return Err(format!("fetcher: proxy CONNECT refused with http status {status}"));
    }
    Ok(BufferedTcp {
        inner: tcp,
        prefix: raw[head_end..].iter().copied().collect(),
    })
}

/// Add CA roots from `SSL_CERT_FILE` (the system trust-bundle knob
/// curl/OpenSSL honour; egress proxies that intercept TLS install
/// their CA there). Unset/unreadable is not an error: web roots
/// alone then decide, and verification failure stays loud.
fn add_env_ca_roots(roots: &mut rustls::RootCertStore) {
    use rustls::pki_types::pem::PemObject;
    let Ok(path) = std::env::var("SSL_CERT_FILE") else { return };
    let Ok(meta) = std::fs::metadata(&path) else { return };
    if meta.len() > 4 * 1024 * 1024 {
        return;
    }
    let Ok(data) = std::fs::read(&path) else { return };
    for cert in rustls::pki_types::CertificateDer::pem_slice_iter(&data) {
        if let Ok(cert) = cert {
            let _ = roots.add(cert);
        }
    }
}

// ---------------------------------------------------------------------------
// HTTP fetch
// ---------------------------------------------------------------------------

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

/// Strict chunked decoding: a malformed chunk size or a body cut
/// short mid-chunk is an error, not a silently truncated feed.
fn decode_chunked(body: &[u8], max_bytes: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut rest = body;
    loop {
        let Some(nl) = rest.iter().position(|b| *b == b'\n') else {
            return Err("fetcher: truncated chunked body".into());
        };
        let size_line = String::from_utf8_lossy(&rest[..nl]).trim().to_string();
        let size = usize::from_str_radix(size_line.split(';').next().unwrap_or("").trim(), 16)
            .map_err(|_| "fetcher: malformed chunked body".to_string())?;
        rest = &rest[nl + 1..];
        if size == 0 {
            return Ok(out);
        }
        if rest.len() < size {
            return Err("fetcher: truncated chunked body".into());
        }
        if out.len() + size > max_bytes {
            return Err("fetcher: response too large".into());
        }
        out.extend_from_slice(&rest[..size]);
        rest = &rest[size..];
        if rest.starts_with(b"\r\n") {
            rest = &rest[2..];
        } else if rest.starts_with(b"\n") {
            rest = &rest[1..];
        } else if !rest.is_empty() {
            return Err("fetcher: malformed chunked body".into());
        }
    }
}

fn resolve_redirect(base: &UrlParts, location: &str) -> String {
    // The server chose this target; a fragment on it is client-side
    // only and is stripped, never sent back (and check_url refuses
    // fragments on registered feed URLs).
    let location = location.split('#').next().unwrap_or(location);
    if location.contains("://") {
        location.to_string()
    } else if let Some(rest) = location.strip_prefix("//") {
        format!("{}://{rest}", base.scheme)
    } else if location.starts_with('/') {
        let authority = if base.explicit_port {
            format!("{}:{}", base.host, base.port)
        } else {
            base.host.clone()
        };
        format!("{}://{authority}{location}", base.scheme)
    } else {
        let dir = base.path_query.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        let authority = if base.explicit_port {
            format!("{}:{}", base.host, base.port)
        } else {
            base.host.clone()
        };
        format!("{}://{authority}{dir}/{location}", base.scheme)
    }
}

/// Fetch one feed URL with SSRF checks on the initial URL and every
/// redirect hop, a hard timeout, and a body size cap. A failure
/// records one particle event in the unified bug monitor
/// (`ssrf_guard` for guard blocks, `feed_fetch` otherwise; host only,
/// never the full URL).
pub fn fetch_url(url: &str, opts: &FetchOptions) -> Result<FetchResponse, String> {
    fetch_url_monitored(url, opts, crate::monitor::default_monitor().as_ref(), None, None)
}

/// [`fetch_url`] recording into an explicit monitor (tests/embedding).
pub fn fetch_url_with_monitor(
    url: &str,
    opts: &FetchOptions,
    monitor: &unified_core::bug_monitor::BugMonitor,
) -> Result<FetchResponse, String> {
    fetch_url_monitored(url, opts, Some(monitor), None, None)
}

pub(crate) fn fetch_url_monitored(
    url: &str,
    opts: &FetchOptions,
    monitor: Option<&unified_core::bug_monitor::BugMonitor>,
    parent_correlation_id: Option<&str>,
    attempt: Option<u32>,
) -> Result<FetchResponse, String> {
    let result = fetch_url_inner(url, opts);
    if let Err(e) = &result {
        crate::monitor::record_fetch_error(monitor, parent_correlation_id, url, e, attempt, |ev| ev);
    }
    result
}

fn fetch_url_inner(url: &str, opts: &FetchOptions) -> Result<FetchResponse, String> {
    // Header values come from stored validators / caller options; a
    // CR/LF in one would inject arbitrary request headers.
    for (name, value) in [
        ("user-agent", Some(opts.user_agent.as_str())),
        ("if-none-match", opts.etag.as_deref()),
        ("if-modified-since", opts.last_modified.as_deref()),
    ] {
        if let Some(value) = value {
            if value.contains(['\r', '\n']) || value.len() > 1024 {
                return Err(format!("fetcher: invalid {name} header value"));
            }
        }
    }
    let start = Instant::now();
    let deadline = start + opts.timeout;
    let mut current = url.to_string();
    let mut visited: Vec<String> = Vec::new();
    for hop in 0..=opts.max_redirects {
        // Only genuine SSRF verdicts get the "target blocked" wrapper:
        // a DNS failure or an unparseable URL is a different cause
        // (different retry/health/monitor handling), and wrapping it
        // as SSRF misdiagnosed all three.
        let parts = check_url(&current, opts.allow_private).map_err(|e| {
            if e.starts_with("ssrf:") {
                format!("fetcher: target blocked: {e}")
            } else {
                e
            }
        })?;
        if visited.contains(&current) {
            return Err(format!(
                "fetcher: redirect loop ({} hops back to a visited URL)",
                visited.len()
            ));
        }
        visited.push(current.clone());
        // Proxy path: the proxy resolves/connects to the target, so
        // local DNS validation does not apply (check_url above still
        // did). Direct path: resolve + validate every answer, then
        // connect with fallback across addresses (a dead first
        // AAAA/A record must not fail the feed), one overall deadline.
        // Plain HTTP via proxy uses absolute-URI form on a direct
        // proxy connection; HTTPS uses a CONNECT tunnel.
        let mut proxy_absolute: Option<(String, Option<String>)> = None;
        let tcp: BufferedTcp = match proxy_for(&parts, opts) {
            Some(proxy) => {
                let proxy = proxy?;
                // SSRF: re-validate the target's resolved addresses
                // locally before asking the proxy to connect (see
                // validate_target_for_proxy).
                validate_target_for_proxy(&parts).map_err(|e| {
                    if e.starts_with("ssrf:") {
                        format!("fetcher: target blocked: {e}")
                    } else {
                        e
                    }
                })?;
                if parts.scheme == "https" {
                    connect_via_proxy(&proxy, &parts, deadline)?
                } else {
                    proxy_absolute = Some((
                        format!("http://{}:{}{}", parts.host, parts.port, parts.path_query),
                        proxy.auth_b64.clone(),
                    ));
                    BufferedTcp {
                        inner: connect_proxy_tcp(&proxy, deadline)?,
                        prefix: Default::default(),
                    }
                }
            }
            None => {
                let addrs = resolve_checked(&parts, opts.allow_private).map_err(|e| {
                    if e.starts_with("ssrf:") {
                        format!("fetcher: target blocked: {e}")
                    } else {
                        e
                    }
                })?;
                let mut tcp = None;
                let mut last_err = String::new();
                for addr in &addrs {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err("fetcher: timeout".into());
                    }
                    // Give each address a fair slice, but never starve
                    // the last one: cap a single connect at half the
                    // remaining budget when more addresses wait.
                    let slice = if addrs.len() > 1 {
                        remaining.min(Duration::from_secs(5)).max(Duration::from_millis(250))
                    } else {
                        remaining
                    };
                    match TcpStream::connect_timeout(addr, slice.min(remaining)) {
                        Ok(stream) => {
                            tcp = Some(stream);
                            break;
                        }
                        Err(e) => last_err = format!("connect {addr}: {e}"),
                    }
                }
                BufferedTcp {
                    inner: tcp.ok_or(last_err)?,
                    prefix: Default::default(),
                }
            }
        };
        // HTTPS: rustls over the validated connection, verified
        // against the URL host name (SNI + certificate), never
        // downgraded. Roots: public web roots plus any system bundle
        // named by SSL_CERT_FILE (egress-proxy CA).
        let mut stream: Box<dyn ReadWrite> = if parts.scheme == "https" {
            let mut roots = rustls::RootCertStore::empty();
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            add_env_ca_roots(&mut roots);
            let config = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .map_err(|e| format!("fetcher: TLS config: {e}"))?
            .with_root_certificates(roots)
            .with_no_client_auth();
            let server_name = rustls::pki_types::ServerName::try_from(parts.host.clone())
                .map_err(|e| format!("fetcher: TLS server name {}: {e}", parts.host))?;
            let conn = rustls::ClientConnection::new(std::sync::Arc::new(config), server_name)
                .map_err(|e| format!("fetcher: TLS connect: {e}"))?;
            Box::new(rustls::StreamOwned::new(conn, tcp))
        } else {
            Box::new(tcp)
        };
        let host_header = if parts.explicit_port {
            format!("{}:{}", parts.host, parts.port)
        } else {
            parts.host.clone()
        };
        let request_target = proxy_absolute.as_ref()
            .map(|(uri, _)| uri.as_str())
            .unwrap_or(parts.path_query.as_str());
        let mut req = format!(
            "GET {request_target} HTTP/1.1\r\nHost: {host_header}\r\nUser-Agent: {}\r\n\
             Accept: application/rss+xml, application/atom+xml, application/rdf+xml, \
             application/xml;q=0.9, text/xml;q=0.8, */*;q=0.5\r\n\
             Accept-Language: en, fa;q=0.8, ps;q=0.6\r\n\
             Accept-Encoding: gzip, deflate, identity\r\n\
             Connection: close\r\n",
            opts.user_agent
        );
        if let Some((_, Some(auth))) = &proxy_absolute {
            req.push_str(&format!("Proxy-Authorization: Basic {auth}\r\n"));
        }
        if hop == 0 {
            if let Some(etag) = &opts.etag {
                req.push_str(&format!("If-None-Match: {etag}\r\n"));
            }
            if let Some(lm) = &opts.last_modified {
                req.push_str(&format!("If-Modified-Since: {lm}\r\n"));
            }
        }
        req.push_str("\r\n");
        set_stream_timeouts(&stream, deadline)?;
        stream.write_all(req.as_bytes()).map_err(|e| format!("write: {e}"))?;

        // Read with a cap: headers + max_bytes + slack for chunk
        // framing/compression. The deadline is overall, not
        // per-read: a slow-drip server cannot hold the worker past
        // opts.timeout by sending one byte per interval.
        let cap = opts.max_bytes.saturating_add(128 * 1024);
        let mut raw = Vec::new();
        let mut buf = [0u8; 16384];
        loop {
            set_stream_timeouts(&stream, deadline)?;
            match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    raw.extend_from_slice(&buf[..n]);
                    if raw.len() > cap {
                        return Err("fetcher: response too large".into());
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    return Err("fetcher: timeout".into());
                }
                Err(e) => return Err(format!("read: {e}")),
            }
        }
        // Header terminator: CRLF standard, LF-only tolerated.
        let (split, term_len) = match raw.windows(4).position(|w| w == b"\r\n\r\n") {
            Some(i) => (i, 4),
            None => match raw.windows(2).position(|w| w == b"\n\n") {
                Some(i) => (i, 2),
                None => {
                    return Err(
                        "fetcher: malformed HTTP response (no header terminator)".into()
                    )
                }
            },
        };
        let head = String::from_utf8_lossy(&raw[..split]).into_owned();
        let mut lines = head.lines();
        let status: u16 = lines
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|s| s.parse().ok())
            .ok_or("fetcher: malformed HTTP status line")?;
        let headers: Vec<(String, String)> = lines
            .filter_map(|l| l.split_once(':').map(|(n, v)| (n.trim().to_string(), v.trim().to_string())))
            .collect();
        let body_bytes = &raw[split + term_len..];

        if (300..400).contains(&status) && status != 304 {
            if let Some(location) = header(&headers, "location") {
                if hop == opts.max_redirects {
                    return Err("fetcher: too many redirects".into());
                }
                let next = resolve_redirect(&parts, location.trim());
                if parts.scheme == "https"
                    && next.to_ascii_lowercase().starts_with("http://")
                    && !opts.allow_downgrade
                    && !opts.allow_private
                {
                    return Err(
                        "fetcher: redirect downgrade https -> http refused".into()
                    );
                }
                current = next;
                continue;
            }
        }
        if status == 304 {
            return Ok(FetchResponse {
                status,
                not_modified: true,
                body: String::new(),
                etag: header(&headers, "etag").map(str::to_string),
                last_modified: header(&headers, "last-modified").map(str::to_string),
                content_type: header(&headers, "content-type").unwrap_or("").to_string(),
                final_url: current,
                duration: start.elapsed(),
            });
        }
        if !(200..300).contains(&status) {
            let retry = header(&headers, "retry-after")
                .map(|r| format!(" retry-after={r}"))
                .unwrap_or_default();
            return Err(format!("fetcher: http status {status}{retry}"));
        }
        let chunked = header(&headers, "transfer-encoding")
            .map(|v| v.to_lowercase().contains("chunked"))
            .unwrap_or(false);
        let framed = if chunked {
            decode_chunked(body_bytes, cap)?
        } else {
            // A short body against Content-Length is a truncated
            // transfer (retryable), not a short feed.
            if let Some(declared) = header(&headers, "content-length")
                .and_then(|v| v.trim().parse::<usize>().ok())
            {
                if body_bytes.len() < declared {
                    return Err(format!(
                        "fetcher: truncated body ({} of {declared} bytes)",
                        body_bytes.len()
                    ));
                }
            }
            body_bytes.to_vec()
        };
        let decoded = crate::wire::decode_content_encoding(
            header(&headers, "content-encoding").unwrap_or("identity"),
            &framed,
            opts.max_bytes,
        )?;
        if decoded.len() > opts.max_bytes {
            return Err("fetcher: response too large".into());
        }
        let content_type = header(&headers, "content-type").unwrap_or("").to_string();
        let body = crate::wire::decode_body(&decoded, &content_type);
        // An HTML page where a feed was expected is a bad feed URL or a
        // bot wall; surface it instead of parsing zero items (Go ErrBadType).
        let trimmed = body.trim_start().to_lowercase();
        if !opts.allow_html
            && content_type.to_lowercase().contains("text/html")
            && (trimmed.starts_with("<!doctype html") || trimmed.starts_with("<html"))
        {
            return Err(format!("fetcher: unexpected content type {content_type:?} (HTML, not a feed)"));
        }
        return Ok(FetchResponse {
            status,
            not_modified: false,
            body,
            etag: header(&headers, "etag").map(str::to_string),
            last_modified: header(&headers, "last-modified").map(str::to_string),
            content_type,
            final_url: current,
            duration: start.elapsed(),
        });
    }
    Err("fetcher: too many redirects".into())
}

/// Per-operation socket timeout = time left to the overall deadline,
/// so no single read/write can outlive the fetch budget.
fn set_stream_timeouts(stream: &Box<dyn ReadWrite>, deadline: Instant) -> Result<(), String> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err("fetcher: timeout".into());
    }
    stream.set_timeouts(remaining);
    Ok(())
}


// ---------------------------------------------------------------------------
// Retry / backoff, circuit breaker, per-domain rate limit
// (Go fetcher domainLimiter + breaker §150/§171; retry is the in-run
// complement of the pipeline's cross-run poll backoff §271)
// ---------------------------------------------------------------------------

use std::collections::HashMap;

/// In-run retry policy for transient failures only. SSRF blocks, 4xx
/// (except 408/429), oversize and HTML-instead-of-feed are never
/// retried: repeating them cannot succeed and can hammer a publisher.
#[derive(Debug, Clone)]
pub struct RetryPolicy {
    pub max_attempts: usize,
    pub base_delay: Duration,
    pub max_delay: Duration,
    /// Deterministic jitter seed (feed URL hash in production) so a
    /// fleet of workers does not retry in lockstep; 0 disables jitter.
    pub jitter_seed: u64,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 3,
            base_delay: Duration::from_millis(500),
            max_delay: Duration::from_secs(30),
            jitter_seed: 0,
        }
    }
}

/// HTTP status embedded in a fetch error string, if any.
pub fn error_status(err: &str) -> Option<u16> {
    let rest = err.split("http status ").nth(1)?;
    rest.split_whitespace().next()?.parse().ok()
}

/// `Retry-After` value embedded in a fetch error string, if any.
pub fn error_retry_after(err: &str) -> Option<Duration> {
    // The value may be an HTTP-date containing spaces; it is the
    // remainder of the error string by construction.
    let raw = err.split("retry-after=").nth(1)?.trim();
    parse_retry_after(raw, unified_core::now_ms())
}

/// Parse a `Retry-After` header: delta-seconds or HTTP-date (§271).
pub fn parse_retry_after(raw: &str, now_ms: u128) -> Option<Duration> {
    let raw = raw.trim();
    if let Ok(secs) = raw.parse::<u64>() {
        return Some(Duration::from_secs(secs));
    }
    let at = crate::normalize::parse_date_ms(raw)?;
    let delta = at - now_ms as i64;
    if delta > 0 {
        Some(Duration::from_millis(delta as u64))
    } else {
        None
    }
}

pub fn is_retryable_error(err: &str) -> bool {
    if err.contains("ssrf") || err.contains("target blocked") {
        return false;
    }
    if err.contains("too large") || err.contains("unexpected content type")
        || err.contains("too many redirects") || err.contains("circuit open")
        || err.contains("redirect loop") || err.contains("redirect downgrade")
        || err.contains("invalid ") && err.contains("header value")
        || err.contains("unsupported content-encoding")
    {
        return false;
    }
    match error_status(err) {
        Some(408) | Some(429) => true,
        Some(status) => status >= 500,
        None => unified_core::net::is_timeout_error_text(err)
            || err.contains("truncated")
            || err.contains("malformed chunked")
            || err.contains("corrupt")
            || err.starts_with("connect ")
            || err.starts_with("read:")
            || err.starts_with("write:")
            || err.starts_with("dns:"),
    }
}

/// Delay before attempt `attempt + 1` (attempt is 1-based, just
/// failed): exponential base*2^(attempt-1), +-25% seeded jitter,
/// `Retry-After` wins when larger; always capped at `max_delay`
/// (a publisher asking for an hour is the pipeline backoff's job,
/// not an in-run sleep).
pub fn retry_delay(policy: &RetryPolicy, attempt: usize, err: &str) -> Duration {
    let shift = (attempt.saturating_sub(1)).min(10) as u32;
    let mut delay = policy.base_delay.saturating_mul(1 << shift);
    if policy.jitter_seed != 0 {
        // xorshift64*: deterministic per (seed, attempt).
        let mut x = policy.jitter_seed ^ (attempt as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        let frac = (x.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 40) as f64 / (1u64 << 24) as f64;
        delay = delay.mul_f64(0.75 + 0.5 * frac);
    }
    if let Some(after) = error_retry_after(err) {
        delay = delay.max(after);
    }
    delay.min(policy.max_delay)
}

#[derive(Debug)]
pub struct RetryOutcome {
    pub result: Result<FetchResponse, String>,
    pub attempts: usize,
    pub delays: Vec<Duration>,
}

/// Retry loop with injectable fetch/sleep so tests run instantly and
/// deterministically; production wiring is [`fetch_with_retry`].
/// This injectable form is pure (no monitor writes); the monitored
/// twin below records each scheduled retry / exhaustion.
pub fn fetch_with_retry_using<F, S>(
    policy: &RetryPolicy,
    mut fetch: F,
    sleep: S,
) -> RetryOutcome
where
    F: FnMut() -> Result<FetchResponse, String>,
    S: FnMut(Duration),
{
    retry_loop(policy, None, None, None, |_attempt| fetch(), sleep)
}

/// Monitored retry loop: a `feed_retry` particle per failed attempt
/// that will be retried (exact cause, attempt, delay), and one
/// `feed_retry_exhausted` when a retryable failure runs out of
/// attempts. The fetch closure receives the 1-based attempt number so
/// its own `feed_fetch` event can carry it. Non-retryable failures
/// record nothing here — the fetch/pipeline event already has them.
pub fn fetch_with_retry_using_with_monitor<F, S>(
    policy: &RetryPolicy,
    url: &str,
    monitor: &unified_core::bug_monitor::BugMonitor,
    mut fetch: F,
    sleep: S,
) -> RetryOutcome
where
    F: FnMut(u32) -> Result<FetchResponse, String>,
    S: FnMut(Duration),
{
    retry_loop(policy, Some(monitor), None, Some(url), &mut fetch, sleep)
}

pub(crate) fn fetch_with_retry_monitored(
    url: &str,
    opts: &FetchOptions,
    policy: &RetryPolicy,
    monitor: Option<&unified_core::bug_monitor::BugMonitor>,
    parent_correlation_id: Option<&str>,
) -> RetryOutcome {
    retry_loop(
        policy,
        monitor,
        parent_correlation_id,
        Some(url),
        |attempt| fetch_url_monitored(url, opts, monitor, parent_correlation_id, Some(attempt)),
        std::thread::sleep,
    )
}

fn retry_loop<F, S>(
    policy: &RetryPolicy,
    monitor: Option<&unified_core::bug_monitor::BugMonitor>,
    parent_correlation_id: Option<&str>,
    url: Option<&str>,
    mut fetch: F,
    mut sleep: S,
) -> RetryOutcome
where
    F: FnMut(u32) -> Result<FetchResponse, String>,
    S: FnMut(Duration),
{
    let max = policy.max_attempts.max(1);
    let mut delays = Vec::new();
    let mut attempt = 0;
    loop {
        attempt += 1;
        match fetch(attempt as u32) {
            Ok(resp) => return RetryOutcome { result: Ok(resp), attempts: attempt, delays },
            Err(e) => {
                if attempt >= max || !is_retryable_error(&e) {
                    if attempt >= max && attempt > 1 && is_retryable_error(&e) {
                        if let Some(url) = url {
                            let f = crate::monitor::classify_fetch_error(&e);
                            let host = crate::monitor::feed_host(url);
                            crate::monitor::record_failure(
                                monitor,
                                parent_correlation_id,
                                "feed_retry_exhausted",
                                host.as_deref(),
                                &f,
                                |ev| {
                                    ev.attempt(attempt as u32)
                                        .detail_int("attempts", attempt as i64)
                                        .detail_fingerprint("feed_url", url)
                                },
                            );
                        }
                    }
                    return RetryOutcome { result: Err(e), attempts: attempt, delays };
                }
                let delay = retry_delay(policy, attempt, &e);
                if let Some(url) = url {
                    let f = crate::monitor::classify_fetch_error(&e);
                    let host = crate::monitor::feed_host(url);
                    crate::monitor::record_failure(
                        monitor,
                        parent_correlation_id,
                        "feed_retry",
                        host.as_deref(),
                        &f,
                        |ev| {
                            ev.attempt(attempt as u32)
                                .detail_bool("will_retry", true)
                                .detail_int("delay_ms", delay.as_millis() as i64)
                                .detail_fingerprint("feed_url", url)
                        },
                    );
                }
                delays.push(delay);
                sleep(delay);
            }
        }
    }
}

pub fn fetch_with_retry(url: &str, opts: &FetchOptions, policy: &RetryPolicy) -> RetryOutcome {
    fetch_with_retry_monitored(
        url,
        opts,
        policy,
        crate::monitor::default_monitor().as_ref(),
        None,
    )
}

/// [`fetch_with_retry`] recording into an explicit monitor.
pub fn fetch_with_retry_with_monitor(
    url: &str,
    opts: &FetchOptions,
    policy: &RetryPolicy,
    monitor: &unified_core::bug_monitor::BugMonitor,
) -> RetryOutcome {
    fetch_with_retry_monitored(url, opts, policy, Some(monitor), None)
}

/// Registrable-domain-ish key for limiter/breaker (Go `normalizeHost`):
/// last two labels, so feeds.example.af and www.example.af share one
/// publisher budget. IP literals stay whole.
pub fn domain_key(host: &str) -> String {
    let host = host.trim().trim_end_matches('.').to_lowercase();
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    if bare.parse::<IpAddr>().is_ok() {
        return bare.to_string();
    }
    let labels: Vec<&str> = bare.split('.').filter(|l| !l.is_empty()).collect();
    if labels.len() <= 2 {
        return bare.to_string();
    }
    // Two-level public suffixes (bbc.co.uk, example.com.af): the
    // registrable domain is three labels, otherwise every publisher
    // under one suffix would share a breaker/rate budget.
    const SECOND_LEVEL: &[&str] = &[
        "co", "com", "org", "net", "gov", "edu", "ac", "or", "ne", "go", "mil", "sch",
    ];
    let tld = labels[labels.len() - 1];
    let second = labels[labels.len() - 2];
    if tld.len() == 2 && SECOND_LEVEL.contains(&second) {
        labels[labels.len() - 3..].join(".")
    } else {
        labels[labels.len() - 2..].join(".")
    }
}

/// Per-domain circuit breaker (Go §171): opens after `threshold`
/// consecutive failures for `cooldown_ms`, then half-open (one trial;
/// success closes, failure re-opens). Time is injected for tests.
#[derive(Debug, Clone)]
pub struct CircuitBreaker {
    pub threshold: usize,
    pub cooldown_ms: u128,
    failures: HashMap<String, usize>,
    open_until_ms: HashMap<String, u128>,
    /// Domains with a half-open trial currently in flight: only one
    /// probe may test a recovering domain at a time.
    trial_in_flight: std::collections::HashSet<String>,
}

impl Default for CircuitBreaker {
    fn default() -> Self {
        Self {
            threshold: 6,
            cooldown_ms: 5 * 60 * 1000,
            failures: HashMap::new(),
            open_until_ms: HashMap::new(),
            trial_in_flight: std::collections::HashSet::new(),
        }
    }
}

impl CircuitBreaker {
    pub fn new(threshold: usize, cooldown_ms: u128) -> Self {
        Self { threshold: threshold.max(1), cooldown_ms, ..Default::default() }
    }
    pub fn allow(&mut self, host: &str, now_ms: u128) -> Result<(), String> {
        let key = domain_key(host);
        if self.trial_in_flight.contains(&key) {
            return Err(format!(
                "fetcher: circuit open for {key} (half-open trial in flight)"
            ));
        }
        if let Some(until) = self.open_until_ms.get(&key) {
            if now_ms < *until {
                return Err(format!(
                    "fetcher: circuit open for {key} (cooldown {}ms)",
                    until - now_ms
                ));
            }
            self.open_until_ms.remove(&key); // half-open trial
            self.failures.insert(key.clone(), self.threshold.saturating_sub(1));
            self.trial_in_flight.insert(key);
        }
        Ok(())
    }
    /// Release a half-open trial without a verdict (caller deferred
    /// for an unrelated reason, e.g. the rate limiter).
    pub fn release_trial(&mut self, host: &str) {
        self.trial_in_flight.remove(&domain_key(host));
    }
    pub fn record_failure(&mut self, host: &str, now_ms: u128) {
        let key = domain_key(host);
        self.trial_in_flight.remove(&key);
        let n = self.failures.entry(key.clone()).or_insert(0);
        *n += 1;
        if *n >= self.threshold {
            self.open_until_ms.insert(key, now_ms + self.cooldown_ms);
        }
    }
    pub fn record_success(&mut self, host: &str) {
        let key = domain_key(host);
        self.trial_in_flight.remove(&key);
        self.failures.remove(&key);
        self.open_until_ms.remove(&key);
    }
    pub fn is_open(&self, host: &str, now_ms: u128) -> bool {
        self.open_until_ms.get(&domain_key(host)).map(|u| now_ms < *u).unwrap_or(false)
    }
    /// Consecutive failures recorded for this host's domain (monitor
    /// detail for breaker gate/trip events).
    pub fn failure_count(&self, host: &str) -> usize {
        self.failures.get(&domain_key(host)).copied().unwrap_or(0)
    }
    /// Milliseconds until the breaker half-opens, when open.
    pub fn cooldown_remaining_ms(&self, host: &str, now_ms: u128) -> Option<u128> {
        self.open_until_ms
            .get(&domain_key(host))
            .filter(|until| now_ms < **until)
            .map(|until| until - now_ms)
    }
}

/// Per-domain request-rate window (Go §150: 30/min default). Pure
/// check with injected time; the caller sleeps or defers the feed.
#[derive(Debug, Clone)]
pub struct DomainRateLimiter {
    pub per_minute: usize,
    window: HashMap<String, Vec<u128>>,
}

impl Default for DomainRateLimiter {
    fn default() -> Self {
        Self { per_minute: 30, window: HashMap::new() }
    }
}

impl DomainRateLimiter {
    pub fn new(per_minute: usize) -> Self {
        Self { per_minute: per_minute.max(1), window: HashMap::new() }
    }
    /// Ok = slot taken; Err(wait_ms) = defer this domain that long.
    pub fn try_acquire(&mut self, host: &str, now_ms: u128) -> Result<(), u128> {
        // Bound memory under adversarial host churn: drop windows
        // that have fully expired once the map grows large.
        if self.window.len() > 4096 {
            self.window
                .retain(|_, times| times.iter().any(|t| now_ms.saturating_sub(*t) < 60_000));
        }
        let key = domain_key(host);
        let times = self.window.entry(key).or_default();
        times.retain(|t| now_ms.saturating_sub(*t) < 60_000);
        if times.len() >= self.per_minute {
            return Err(60_000 - now_ms.saturating_sub(times[0]));
        }
        times.push(now_ms);
        Ok(())
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn ssrf_blocks_private_and_metadata() {
        for url in [
            "http://127.0.0.1/feed",
            "http://10.0.0.5/feed",
            "http://172.16.1.1/feed",
            "http://192.168.1.1/feed",
            "http://169.254.169.254/latest/meta-data/",
            "http://100.64.0.1/feed",
            "http://[::1]/feed",
            "http://[fd00:ec2::254]/feed",
            "http://[::ffff:127.0.0.1]/feed",
            "http://localhost/feed",
            "http://metadata.google.internal/feed",
            "http://printer.local/feed",
            "http://db.internal/feed",
            "http://example.com:22/feed",
            "http://example.com:6379/feed",
            "gopher://example.com/feed",
        ] {
            assert!(check_url(url, false).is_err(), "{url} must be blocked");
        }
        for url in [
            "https://www.ariananews.af/fa/feed/",
            "http://example.com:8080/feed",
            "https://8.8.8.8/feed",
        ] {
            assert!(check_url(url, false).is_ok(), "{url} must pass");
        }
        // Test escape hatch only.
        assert!(check_url("http://127.0.0.1:9999/feed", true).is_ok());
        // https private is blocked by SSRF before any TLS handshake.
        let err = fetch_url("https://127.0.0.1/feed", &FetchOptions::default()).unwrap_err();
        assert!(err.contains("ssrf"), "{err}");
        // https is a supported scheme now (rustls); a public https URL
        // passes URL checks. Live https fetch is proven separately,
        // not in unit tests (no network dependence here).
        assert!(check_url("https://example.com/feed", false).is_ok());
    }

    #[test]
    fn feed_url_fragment_rejected() {
        // A fragment is never sent to the server; silently dropping
        // it would fetch a different URL than the one registered
        // (same rule as the proxy URL). Percent-encoded # is data.
        for url in [
            "https://example.com/feed#section",
            "https://example.com/feed?x=1#frag",
            "https://example.com#@127.0.0.1/feed",
            "https://example.com/feed#",
        ] {
            assert!(check_url(url, false).is_err(), "{url} must be refused");
            assert!(check_url(url, true).is_err(), "{url} must be refused");
        }
        assert!(check_url("https://example.com/feed%23x", false).is_ok());
        // A redirect Location fragment is stripped instead (the
        // server chose it; clients never send it back).
        let base = parse_url("https://example.com/old").unwrap();
        assert_eq!(
            resolve_redirect(&base, "/feed#section"),
            "https://example.com/feed"
        );
        assert_eq!(
            resolve_redirect(&base, "https://other.example/feed#x"),
            "https://other.example/feed"
        );
    }

    #[test]
    fn wave14_fake_ip_proxy_dns_allowed_narrowly() {
        let sa = |s: &str| s.parse::<SocketAddr>().unwrap();
        // Fake-IP proxy signature: a DNS name whose every answer is
        // in 198.18.0.0/15 (live wave-14 evidence: BBC feeds here).
        assert!(validate_resolved(true, &[sa("198.18.141.171:443")]).is_ok());
        assert!(validate_resolved(true,
            &[sa("198.18.0.1:443"), sa("198.19.255.254:443")]).is_ok());
        // IP-literal host: never (check_url refuses it earlier too).
        assert!(validate_resolved(false, &[sa("198.18.141.171:443")]).is_err());
        assert!(check_url("https://198.18.141.171/feed", false).is_err());
        assert!(check_ip("198.18.141.171".parse().unwrap()).is_err());
        // Mixed answers refuse: fake-IP cannot launder a private or
        // public+fake rebinding answer.
        assert!(validate_resolved(true,
            &[sa("198.18.0.1:443"), sa("192.168.1.1:443")]).is_err());
        assert!(validate_resolved(true,
            &[sa("198.18.0.1:443"), sa("8.8.8.8:443")]).is_err());
        assert!(validate_resolved(true, &[sa("169.254.169.254:80")]).is_err());
        assert!(validate_resolved(true, &[sa("10.0.0.5:80")]).is_err());
        // Ordinary public answers still pass; boundaries of the pool.
        assert!(validate_resolved(true, &[sa("8.8.8.8:443")]).is_ok());
        assert!(!is_fake_ip_proxy_addr("198.17.255.255".parse().unwrap()));
        assert!(!is_fake_ip_proxy_addr("198.20.0.1".parse().unwrap()));
        assert!(is_fake_ip_proxy_addr("198.19.0.1".parse().unwrap()));
    }

    #[test]
    fn wave21_proxy_ssrf_validation() {
        // Local/LAN proxies stay legal; metadata/link-local never.
        assert!(validate_proxy_url("http://127.0.0.1:7890").is_ok());
        assert!(validate_proxy_url("http://192.168.1.1:3128").is_ok());
        assert!(validate_proxy_url("http://[::1]:3128").is_ok());
        for bad in [
            "http://169.254.169.254:80",
            "http://2852039166:80",            // numeric metadata IP
            "http://metadata.google.internal:80",
            "http://[fd00:ec2::254]:80",
            "http://[fe80::1]:3128",
            "http://127.0.0.1:3128/path",      // path silently ignored before
            "http://127.0.0.1:3128?x=1",
            "http://127.0.0.1:3128#frag",
            "http://user name@127.0.0.1:3128",
            "http://:pass@127.0.0.1:3128",
            "http://bad_host:3128",
            "http://127.0.0.1:0",
            "socks5://127.0.0.1:1080",
        ] {
            assert!(validate_proxy_url(bad).is_err(), "{bad} must be refused");
        }
        assert!(validate_proxy_url("http://127.0.0.1:3128/").is_ok());
        // Target verdict through a proxy: a name resolving private
        // is blocked exactly like the direct path; fake-IP proxy
        // DNS and unresolvable-locally names still pass.
        let private: Vec<SocketAddr> = vec!["127.0.0.1:443".parse().unwrap()];
        assert!(proxy_target_verdict(true, Some(&private)).is_err());
        let mixed: Vec<SocketAddr> =
            vec!["93.184.216.34:443".parse().unwrap(), "10.0.0.5:443".parse().unwrap()];
        assert!(proxy_target_verdict(true, Some(&mixed)).is_err());
        let fake_ip: Vec<SocketAddr> = vec!["198.18.0.7:443".parse().unwrap()];
        assert!(proxy_target_verdict(true, Some(&fake_ip)).is_ok());
        assert!(proxy_target_verdict(true, None).is_ok());
        let public: Vec<SocketAddr> = vec!["93.184.216.34:443".parse().unwrap()];
        assert!(proxy_target_verdict(true, Some(&public)).is_ok());
    }

    #[test]
    fn wave14_proxy_parse_no_proxy_and_connect() {
        // Parsing + credential redaction.
        let p = parse_proxy("http://user:s3cret@127.0.0.1:3128").unwrap();
        assert_eq!((p.host.as_str(), p.port), ("127.0.0.1", 3128));
        assert_eq!(p.auth_b64.as_deref(), Some(base64_encode(b"user:s3cret").as_str()));
        assert!(!format!("{p:?}").contains("s3cret"));
        assert!(parse_proxy("https://127.0.0.1:3128").is_err());
        assert!(parse_proxy("http://:3128").is_err());
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        // no_proxy semantics.
        assert!(no_proxy_matches("feeds.bbci.co.uk", "localhost,bbci.co.uk"));
        assert!(no_proxy_matches("bbci.co.uk", ".bbci.co.uk"));
        assert!(!no_proxy_matches("evilbbci.co.uk", "bbci.co.uk"));
        assert!(no_proxy_matches("anything.example", "*"));
        assert!(no_proxy_matches("127.0.0.1", "127.0.0.1:3128"));
        assert!(!no_proxy_matches("example.com", "localhost,127.0.0.1"));

        // End-to-end proxy fixture (plain HTTP = absolute-URI form):
        // proxy records the request and serves the feed.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let proxy_addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut raw = Vec::new();
            let mut buf = [0u8; 2048];
            while !raw.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = stream.read(&mut buf).unwrap();
                assert!(n > 0, "proxy fixture: client closed early");
                raw.extend_from_slice(&buf[..n]);
            }
            let head = String::from_utf8_lossy(&raw).into_owned();
            assert!(head.starts_with(
                "GET http://feeds.example.com:80/feed HTTP/1.1"), "{head}");
            assert!(head.contains("Host: feeds.example.com"), "{head}");
            assert!(head.contains(&format!(
                "Proxy-Authorization: Basic {}", base64_encode(b"user:s3cret"))), "{head}");
            let body = "<?xml version=\"1.0\"?><rss version=\"2.0\"><channel>\
                <title>via proxy</title></channel></rss>";
            stream.write_all(format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/rss+xml\r\n\
                 Content-Length: {}\r\n\r\n{body}", body.len()).as_bytes()).unwrap();
        });
        let opts = FetchOptions {
            proxy: Some(format!("http://user:s3cret@{proxy_addr}")),
            env_proxy: false,
            ..Default::default()
        };
        let resp = fetch_url("http://feeds.example.com/feed", &opts).unwrap();
        assert_eq!(resp.status, 200);
        assert!(resp.body.contains("via proxy"), "{}", resp.body);
        server.join().unwrap();

        // Refused CONNECT (https target): status only, credentials
        // never echoed.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let proxy_addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf);
            stream.write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\n\
                Content-Length: 0\r\n\r\n").unwrap();
        });
        let opts = FetchOptions {
            proxy: Some(format!("http://user:s3cret@{proxy_addr}")),
            env_proxy: false,
            ..Default::default()
        };
        let err = fetch_url("https://feeds.example.com/feed", &opts).unwrap_err();
        assert!(err.contains("407"), "{err}");
        assert!(!err.contains("s3cret"), "{err}");
        server.join().unwrap();
    }

    /// Local fixture server: /feed (ETag), /redir -> /feed, /chunked, /html.
    fn fixture_server(requests: usize) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for _ in 0..requests {
                let Ok((mut stream, _)) = listener.accept() else { break };
                let mut req = [0u8; 4096];
                let n = stream.read(&mut req).unwrap_or(0);
                let req = String::from_utf8_lossy(&req[..n]).into_owned();
                let path = req.split_whitespace().nth(1).unwrap_or("/").to_string();
                let resp = if path == "/redir" {
                    "HTTP/1.1 302 Found\r\nLocation: /feed\r\nContent-Length: 0\r\n\r\n".to_string()
                } else if path == "/html" {
                    let body = "<!DOCTYPE html><html><body>hi</body></html>";
                    format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\r\n{body}", body.len())
                } else if req.to_lowercase().contains("if-none-match: \"v1\"") {
                    "HTTP/1.1 304 Not Modified\r\nETag: \"v1\"\r\nContent-Length: 0\r\n\r\n".to_string()
                } else if path == "/chunked" {
                    let body = "<rss><channel><item><title>Chunked story here</title><link>https://e.af/1</link></item></channel></rss>";
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/rss+xml\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{body}\r\n0\r\n\r\n",
                        body.len()
                    )
                } else {
                    let body = "<rss><channel><item><title>Fixture story one</title><link>https://e.af/1</link></item></channel></rss>";
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/rss+xml\r\nETag: \"v1\"\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    )
                };
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        format!("http://{addr}")
    }

    #[test]
    fn fetch_local_fixture_redirect_etag_chunked_html() {
        let base = fixture_server(6);
        let opts = FetchOptions { allow_private: true, ..Default::default() };

        let resp = fetch_url(&format!("{base}/feed"), &opts).unwrap();
        assert_eq!(resp.status, 200);
        assert!(resp.body.contains("Fixture story one"));
        assert_eq!(resp.etag.as_deref(), Some("\"v1\""));

        let resp = fetch_url(&format!("{base}/redir"), &opts).unwrap();
        assert!(resp.final_url.ends_with("/feed"));
        assert!(resp.body.contains("Fixture story one"));

        let conditional = FetchOptions {
            etag: Some("\"v1\"".into()),
            ..opts.clone()
        };
        let resp = fetch_url(&format!("{base}/feed"), &conditional).unwrap();
        assert!(resp.not_modified);

        let resp = fetch_url(&format!("{base}/chunked"), &opts).unwrap();
        assert!(resp.body.contains("Chunked story here"));

        let err = fetch_url(&format!("{base}/html"), &opts).unwrap_err();
        assert!(err.contains("unexpected content type"), "{err}");

        // Without the test hatch the same local server is SSRF-blocked.
        let err = fetch_url(&format!("{base}/feed"), &FetchOptions::default()).unwrap_err();
        assert!(err.contains("ssrf") || err.contains("blocked"), "{err}");
    }
    #[test]
    fn retry_only_transient_with_backoff_and_retry_after() {
        let ok_resp = || FetchResponse {
            status: 200, not_modified: false, body: "<rss/>".into(), etag: None,
            last_modified: None, content_type: "application/rss+xml".into(),
            final_url: "https://e.af/feed".into(), duration: Duration::ZERO,
        };
        // 503, 503, then success: 3 attempts, growing delays.
        let mut calls = 0;
        let out = fetch_with_retry_using(
            &RetryPolicy::default(),
            || { calls += 1; if calls < 3 { Err("fetcher: http status 503".into()) } else { Ok(ok_resp()) } },
            |_| {},
        );
        assert!(out.result.is_ok());
        assert_eq!(out.attempts, 3);
        assert_eq!(out.delays.len(), 2);
        assert!(out.delays[1] > out.delays[0], "{:?}", out.delays);

        // SSRF / 404 / oversize: never retried.
        for err in ["fetcher: target blocked: ssrf: address 127.0.0.1 is not permitted",
                    "fetcher: http status 404", "fetcher: response too large"] {
            let out = fetch_with_retry_using(&RetryPolicy::default(), || Err(err.into()), |_| {});
            assert_eq!(out.attempts, 1, "{err}");
            assert!(out.delays.is_empty());
        }
        // Retry-After wins over exponential, capped by max_delay.
        let out = fetch_with_retry_using(
            &RetryPolicy { max_attempts: 2, ..Default::default() },
            || Err("fetcher: http status 429 retry-after=3600".into()),
            |_| {},
        );
        assert_eq!(out.attempts, 2);
        assert_eq!(out.delays, vec![Duration::from_secs(30)]);
        assert_eq!(parse_retry_after("120", 0), Some(Duration::from_secs(120)));
        assert_eq!(error_status("fetcher: http status 503 retry-after=5"), Some(503));
        assert!(is_retryable_error("fetcher: timeout"));
        assert!(!is_retryable_error("fetcher: circuit open for e.af (cooldown 5m)"));
    }

    #[test]
    fn breaker_and_rate_limiter_per_domain() {
        assert_eq!(domain_key("Feeds.Example.AF."), "example.af");
        assert_eq!(domain_key("127.0.0.1"), "127.0.0.1");
        let mut breaker = CircuitBreaker::new(3, 300_000);
        for i in 0..3 {
            assert!(breaker.allow("www.example.af", i).is_ok());
            breaker.record_failure("feeds.example.af", i);
        }
        // Same registrable domain: open for both subdomains.
        assert!(breaker.is_open("www.example.af", 1000));
        assert!(breaker.allow("www.example.af", 1000).unwrap_err().contains("circuit open"));
        assert!(breaker.allow("other.af", 1000).is_ok());
        // After cooldown: half-open trial; failure re-opens at once.
        assert!(breaker.allow("www.example.af", 400_000).is_ok());
        breaker.record_failure("www.example.af", 400_000);
        assert!(breaker.is_open("www.example.af", 400_001));
        assert!(breaker.allow("www.example.af", 800_000).is_ok());
        breaker.record_success("www.example.af");
        assert!(!breaker.is_open("www.example.af", 800_001));

        let mut limiter = DomainRateLimiter::new(2);
        assert!(limiter.try_acquire("a.example.af", 0).is_ok());
        assert!(limiter.try_acquire("b.example.af", 1000).is_ok());
        assert_eq!(limiter.try_acquire("example.af", 2000), Err(58_000));
        assert!(limiter.try_acquire("example.af", 61_000).is_ok());
        assert!(limiter.try_acquire("other.af", 2000).is_ok());
    }

    #[test]
    fn monitor_records_ssrf_and_bad_url_exactly_without_secrets() {
        use crate::monitor::test_support::{find, read_events, temp_monitor};
        let (monitor, path) = temp_monitor("ssrf");
        // Bad feed URL: private target + a token in the query. The
        // guard must block it and the bug file must show the exact
        // SSRF cause, host only, never the query/token.
        let err = fetch_url_with_monitor(
            "http://127.0.0.1/feed?token=sekret-value",
            &FetchOptions::default(),
            &monitor,
        )
        .unwrap_err();
        assert!(err.contains("ssrf"), "{err}");
        // Unparseable URL whose raw text carries a secret.
        let err = fetch_url_with_monitor("feed.example.af/rss?token=sekret-value", &FetchOptions::default(), &monitor)
            .unwrap_err();
        assert!(err.contains("missing scheme"), "{err}");

        let events = read_events(&path);
        let ssrf = find(&events, "ssrf_guard");
        assert_eq!(ssrf["section"], "news");
        assert_eq!(ssrf["phase"], "error");
        assert_eq!(ssrf["outcome"], "refused");
        assert_eq!(ssrf["site"], "127.0.0.1");
        assert_eq!(ssrf["cause"]["code"], "NEWS_SSRF_TARGET_BLOCKED");
        assert_eq!(ssrf["cause"]["retryable"], false);
        assert!(ssrf["next_step"]["fa"].is_null() && ssrf["next_step"]["en"].as_str().is_some_and(|t| !t.is_empty()), "next step must be English-only");
        assert!(!ssrf["next_step"]["en"].as_str().unwrap().is_empty());
        assert!(ssrf["details"]["feed_url"]["sha256_16"].is_string());
        let bad = find(&events, "feed_fetch");
        assert_eq!(bad["cause"]["code"], "NEWS_FEED_URL_INVALID");
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("sekret-value"), "secret leaked into bug file: {raw}");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn monitor_records_retry_particles_and_exhaustion() {
        use crate::monitor::test_support::{find, read_events, temp_monitor};
        fn ok_resp() -> FetchResponse {
            FetchResponse {
                status: 200, not_modified: false, body: "<rss/>".into(),
                etag: None, last_modified: None, content_type: "application/rss+xml".into(),
                final_url: "https://example.af/feed".into(), duration: Duration::ZERO,
            }
        }
        let (monitor, path) = temp_monitor("retry");
        let policy = RetryPolicy {
            max_attempts: 3,
            base_delay: Duration::from_millis(10),
            max_delay: Duration::from_millis(100),
            jitter_seed: 0,
        };
        // Injected fault: 503 twice, then success.
        let out = fetch_with_retry_using_with_monitor(
            &policy,
            "https://example.af/feed",
            &monitor,
            |attempt| {
                if attempt < 3 {
                    Err("fetcher: http status 503".into())
                } else {
                    Ok(ok_resp())
                }
            },
            |_| {},
        );
        assert!(out.result.is_ok());
        assert_eq!(out.attempts, 3);
        // Injected fault: timeout on every attempt, retries exhausted.
        let out = fetch_with_retry_using_with_monitor(
            &RetryPolicy { max_attempts: 2, ..policy.clone() },
            "https://example.af/feed",
            &monitor,
            |_| Err("fetcher: timeout".into()),
            |_| {},
        );
        assert!(out.result.is_err());

        let events = read_events(&path);
        let retries: Vec<_> = events.iter().filter(|e| e["operation"] == "feed_retry").collect();
        assert_eq!(retries.len(), 3, "{events:?}");
        assert_eq!(retries[0]["cause"]["code"], "NEWS_FEED_HTTP_503");
        assert_eq!(retries[0]["cause"]["http_status"], 503);
        assert_eq!(retries[0]["attempt"], 1);
        assert_eq!(retries[0]["details"]["will_retry"], true);
        assert_eq!(retries[0]["details"]["delay_ms"], 10);
        assert_eq!(retries[1]["attempt"], 2);
        let exhausted = find(&events, "feed_retry_exhausted");
        assert_eq!(exhausted["cause"]["code"], "NEWS_FEED_TIMEOUT");
        assert_eq!(exhausted["outcome"], "timeout");
        assert_eq!(exhausted["details"]["attempts"], 2);
        assert!(exhausted["next_step"]["fa"].is_null() && exhausted["next_step"]["en"].as_str().is_some_and(|t| !t.is_empty()), "next step must be English-only");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn ssrf_alternate_ip_spellings_and_embedded_v4() {
        for url in [
            "http://2130706433/feed",       // 127.0.0.1 as one integer
            "http://0x7f000001/feed",
            "http://0177.0.0.1/feed",       // octal
            "http://127.1/feed",            // short form
            "http://0x7f.1/feed",
            "http://3232235521/feed",       // 192.168.0.1
            "http://[64:ff9b::7f00:1]/feed", // NAT64 embedding 127.0.0.1
            "http://[2002:7f00:1::]/feed",  // 6to4 embedding 127.0.0.1
            "http://[::ffff:0:7f00:1]/feed", // v4-translated
            "http://[2001:db8::1]/feed",    // documentation range
            "http://[fe80::1%25eth0]/feed", // zone id
            "http://999.1.1.1/feed",        // numeric-looking, invalid
        ] {
            assert!(check_url(url, false).is_err(), "{url} must be blocked");
        }
        assert_eq!(
            parse_numeric_ipv4("127.1"),
            Some(std::net::Ipv4Addr::new(127, 0, 0, 1))
        );
        assert_eq!(parse_numeric_ipv4("example.af"), None);
        // A public numeric spelling is still allowed.
        assert!(check_url("http://134744072/feed", false).is_ok()); // 8.8.8.8
    }

    #[test]
    fn wave16_ssrf_special_ranges_and_hostname_shape() {
        for url in [
            // Special-purpose IPv4 (IANA registry, never a publisher).
            "http://192.31.196.1/feed",   // AS112-v4
            "http://192.52.193.1/feed",   // AMT
            "http://192.88.99.1/feed",    // deprecated 6to4 relay
            "http://192.175.48.1/feed",   // direct-delegation AS112
            // IPv6 special-purpose / embedded forms.
            "http://[::7f00:1]/feed",           // v4-compatible 127.0.0.1
            "http://[::a00:5]/feed",            // v4-compatible 10.0.0.5
            "http://[64:ff9b:1::7f00:1]/feed",  // NAT64 local-use
            "http://[3fff::1]/feed",            // documentation /20
            "http://[5f00::1]/feed",            // SRv6 SIDs
            "http://[2001:1::1]/feed",          // port-control anycast
            "http://[2001:3::1]/feed",          // AMT
            "http://[2001:4:112::1]/feed",      // AS112-v6
            "http://[2001:20::1]/feed",         // ORCHIDv2
            // Hostname shape: intranet / reserved / confusion forms.
            "http://intranet/feed",             // single label
            "http://router/feed",
            "https://feeds.example.onion/feed",
            "https://feeds.example.alt/feed",
            "https://x.example/feed",
            "https://x.invalid/feed",
            "https://x.test/feed",
            "https://_dmarc.example.com/feed",  // service label
            "https://-bad.example.com/feed",
            "https://bad-.example.com/feed",
            "https://example.123/feed",         // all-numeric TLD
            "https://host.in-addr.arpa/feed",
        ] {
            assert!(check_url(url, false).is_err(), "{url} must be blocked");
        }
        // Ordinary public FQDNs and public literals still pass,
        // including punycode and a trailing-dot FQDN.
        for url in [
            "https://feeds.bbci.co.uk/persian/rss.xml",
            "https://xn--nxasmq6b.example.com/feed",
            "https://example.com./feed",
            "https://8.8.4.4/feed",
            "http://[2606:4700:4700::1111]/feed",
            "http://[64:ff9b::808:808]/feed", // NAT64 embedding 8.8.8.8
        ] {
            assert!(check_url(url, false).is_ok(), "{url} must pass");
        }
        // Resolved answers in the new ranges refuse too (rebinding).
        for ip in ["192.31.196.1", "::7f00:1", "3fff::1", "2001:20::1"] {
            assert!(check_ip(ip.parse().unwrap()).is_err(), "{ip}");
        }
    }

    #[test]
    fn domain_key_two_level_suffix_and_breaker_single_trial() {
        assert_eq!(domain_key("feeds.bbc.co.uk"), "bbc.co.uk");
        assert_eq!(domain_key("www.example.com.af"), "example.com.af");
        assert_eq!(domain_key("feeds.example.af"), "example.af");
        assert_ne!(domain_key("a.co.uk"), domain_key("b.co.uk"));

        let mut breaker = CircuitBreaker::new(1, 1000);
        breaker.record_failure("example.af", 0);
        assert!(breaker.allow("example.af", 500).is_err());
        // Cooldown over: exactly one half-open trial.
        assert!(breaker.allow("example.af", 1500).is_ok());
        assert!(breaker.allow("www.example.af", 1500).is_err(), "second trial must wait");
        breaker.record_success("example.af");
        assert!(breaker.allow("example.af", 1500).is_ok());
    }

    #[test]
    fn fetch_gzip_charset_truncated_and_redirect_loop() {
        use std::io::{Read as _, Write as _};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut req = [0u8; 4096];
                let n = stream.read(&mut req).unwrap_or(0);
                let req = String::from_utf8_lossy(&req[..n]).into_owned();
                let path = req.split_whitespace().nth(1).unwrap_or("/").to_string();
                let resp: Vec<u8> = if path == "/gzip" {
                    let gz: Vec<u8> = (0.."1f8b08000000000002033d8d490a80300c00bfd21718bc4ac855bf5124b5c16ea4b9d8d78b0a5e676006b577c23dfa5238118a712634b1c4b40e69ae5bd5cb05add96dacde103e8949ca49d1acf50580271fe01833c28b11be0efc5d783637e2ec38126c000000".len())
                        .step_by(2)
                        .map(|i| u8::from_str_radix(&"1f8b08000000000002033d8d490a80300c00bfd21718bc4ac855bf5124b5c16ea4b9d8d78b0a5e676006b577c23dfa5238118a712634b1c4b40e69ae5bd5cb05add96dacde103e8949ca49d1acf50580271fe01833c28b11be0efc5d783637e2ec38126c000000"[i..i + 2], 16).unwrap())
                        .collect();
                    let mut r = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/rss+xml\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\n\r\n",
                        gz.len()
                    )
                    .into_bytes();
                    r.extend_from_slice(&gz);
                    r
                } else if path == "/cp1256" {
                    let body: Vec<u8> = vec![
                        0xd3, 0xed, 0xe1, 0xc7, 0xc8, 0x20, 0xcf, 0xd1, 0x20, 0xe5, 0xd1, 0xc7,
                        0xca,
                    ];
                    let mut r = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=windows-1256\r\nContent-Length: {}\r\n\r\n",
                        body.len()
                    )
                    .into_bytes();
                    r.extend_from_slice(&body);
                    r
                } else if path == "/truncated" {
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/rss+xml\r\nContent-Length: 5000\r\n\r\n<rss><channel>"
                        .to_vec()
                } else if path == "/loop-a" {
                    b"HTTP/1.1 302 Found\r\nLocation: /loop-b\r\nContent-Length: 0\r\n\r\n".to_vec()
                } else if path == "/loop-b" {
                    b"HTTP/1.1 302 Found\r\nLocation: /loop-a\r\nContent-Length: 0\r\n\r\n".to_vec()
                } else if path == "/badchunk" {
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/rss+xml\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\nhello\r\n0\r\n\r\n"
                        .to_vec()
                } else {
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_vec()
                };
                let _ = stream.write_all(&resp);
            }
        });
        let base = format!("http://{addr}");
        let opts = FetchOptions { allow_private: true, ..Default::default() };

        let resp = fetch_url(&format!("{base}/gzip"), &opts).unwrap();
        assert!(resp.body.contains("Gzip story from Herat"), "{}", resp.body);

        let html_opts = FetchOptions { allow_html: true, ..opts.clone() };
        let resp = fetch_url(&format!("{base}/cp1256"), &html_opts).unwrap();
        assert!(resp.body.contains('\u{633}'), "cp1256 decoded: {}", resp.body);
        assert!(!resp.body.contains('\u{fffd}'));

        let err = fetch_url(&format!("{base}/truncated"), &opts).unwrap_err();
        assert!(err.contains("truncated"), "{err}");
        assert!(is_retryable_error(&err));

        let err = fetch_url(&format!("{base}/loop-a"), &opts).unwrap_err();
        assert!(err.contains("redirect loop"), "{err}");
        assert!(!is_retryable_error(&err));

        let err = fetch_url(&format!("{base}/badchunk"), &opts).unwrap_err();
        assert!(err.contains("malformed chunked"), "{err}");

        // Header injection via a stored validator is refused.
        let evil = FetchOptions {
            etag: Some("\"x\"\r\nInjected: 1".into()),
            ..opts.clone()
        };
        let err = fetch_url(&format!("{base}/gzip"), &evil).unwrap_err();
        assert!(err.contains("invalid if-none-match"), "{err}");
    }

    #[test]
    fn slow_drip_cannot_outlive_overall_deadline() {
        use std::io::{Read as _, Write as _};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut req = [0u8; 4096];
                let _ = stream.read(&mut req);
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/rss+xml\r\n\r\n<rss>",
                );
                // Drip one byte every 150ms; per-read timeouts alone
                // would let this run for minutes.
                for _ in 0..40 {
                    std::thread::sleep(Duration::from_millis(150));
                    if stream.write_all(b"x").is_err() {
                        break;
                    }
                }
            }
        });
        let opts = FetchOptions {
            allow_private: true,
            timeout: Duration::from_millis(700),
            ..Default::default()
        };
        let started = std::time::Instant::now();
        let err = fetch_url(&format!("http://{addr}/feed"), &opts).unwrap_err();
        assert!(err.contains("timeout"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
    }
}
