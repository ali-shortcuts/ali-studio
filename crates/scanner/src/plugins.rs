//! Informational mr-scanner plugin equivalents (wave 17).
//!
//! The catalog in [`crate::catalog`] covers the defensive *findings*
//! plugins. This module covers the remaining informational plugins
//! whose output is a fact, not a finding — `ipv4`, `ipv6`,
//! `compression`, `httpversion`, `cdnwaf`, `fingerprint`, `serviceid`,
//! `plugin.host.timeconsistency`, `robots` and `sitemap` — as pure
//! functions over data the audit already collected (resolved
//! addresses, sanitized response headers, a robots.txt body the
//! caller fetched from its own host). No new network traffic is
//! generated here, nothing is probed, and no bypass, fragmentation,
//! SNI-spoofing, injection or zero-rating behaviour is reproduced:
//! those plugins stay excluded by design (see
//! `docs/traceability-scanner-telegram.md`).
//!
//! Every result names its evidence (the header or address family it
//! came from) and stays conservative: an absent header is reported
//! as absent, never guessed.

use serde::Serialize;
use std::collections::BTreeSet;
use std::net::IpAddr;

use crate::timeutil::days_from_civil;

// ---------------------------------------------------------------------------
// ipv4 / ipv6 plugins: address-family facts about a resolution result
// ---------------------------------------------------------------------------

/// Address-family summary of a set of resolved addresses
/// (mr-scanner `ipv4` + `ipv6` plugins, combined and strengthened
/// with a dual-stack flag and an unparseable count instead of two
/// separate abstaining signals).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AddressFamilies {
    pub ipv4: Vec<String>,
    pub ipv6: Vec<String>,
    /// Entries that are not IP literals at all (never silently
    /// counted as either family).
    pub unparseable: usize,
    /// Both families present.
    pub dual_stack: bool,
}

pub fn address_families(addresses: &[String]) -> AddressFamilies {
    let mut v4 = BTreeSet::new();
    let mut v6 = BTreeSet::new();
    let mut unparseable = 0usize;
    for a in addresses {
        match a.trim().parse::<IpAddr>() {
            Ok(IpAddr::V4(ip)) => {
                v4.insert(ip.to_string());
            }
            Ok(IpAddr::V6(ip)) => {
                v6.insert(ip.to_string());
            }
            Err(_) => unparseable += 1,
        }
    }
    let dual_stack = !v4.is_empty() && !v6.is_empty();
    AddressFamilies {
        ipv4: v4.into_iter().collect(),
        ipv6: v6.into_iter().collect(),
        unparseable,
        dual_stack,
    }
}

// ---------------------------------------------------------------------------
// compression / httpversion / cdnwaf / fingerprint / serviceid plugins:
// facts read from one already-captured response
// ---------------------------------------------------------------------------

/// Informational fingerprint of one captured HTTP response
/// (mr-scanner `compression`, `httpversion`, `cdnwaf`,
/// `fingerprint` and the header side of `serviceid`, combined).
/// Identification only: tags come from response headers the server
/// itself sent, each tag naming the header that proved it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HeaderFingerprint {
    /// `HTTP/1.1`, `HTTP/2`, … from the status line, when present.
    pub http_version: Option<String>,
    /// `Content-Encoding` value (`gzip`, `br`, …), when present.
    /// Absent means identity encoding was used, not an error.
    pub content_encoding: Option<String>,
    /// CDN/WAF tags (`cloudflare`, `cloudfront`, `fastly`,
    /// `akamai`, `sucuri`, `incapsula`, `azure-front-door`),
    /// sorted and deduplicated.
    pub cdn_waf_tags: Vec<String>,
    /// Header names that produced the tags (evidence, no values).
    pub evidence_headers: Vec<String>,
    /// `Alt-Svc` advertises HTTP/3 (`h3`) — the header half of the
    /// mr-scanner QUIC plugin. This does **not** prove a QUIC path
    /// works; no UDP probe is sent.
    pub alt_svc_h3: bool,
    /// `Upgrade: websocket` / `Connection: Upgrade` seen — the
    /// header half of the mr-scanner WebSocket plugin. No upgrade
    /// handshake is attempted.
    pub websocket_upgrade_advertised: bool,
}

/// Fingerprint from a raw response capture (status line + headers).
/// Only the header block is read; a body that contains
/// `Name: value` lines is never treated as headers.
pub fn fingerprint_response(raw: &str) -> HeaderFingerprint {
    let mut lines = raw.lines();
    let first = lines.next().unwrap_or("").trim();
    let http_version = parse_http_version(first);
    let header_lines: Vec<&str> = if http_version.is_some() || first.to_ascii_lowercase().starts_with("http/") {
        lines.take_while(|l| !l.trim().is_empty()).collect()
    } else {
        raw.lines().take_while(|l| !l.trim().is_empty()).collect()
    };
    let headers: Vec<(String, String)> = header_lines
        .iter()
        .filter(|l| !l.starts_with([' ', '\t']))
        .filter_map(|l| l.split_once(':'))
        .map(|(n, v)| (n.trim().to_ascii_lowercase(), v.trim().to_string()))
        .filter(|(n, _)| !n.is_empty())
        .collect();
    fingerprint_headers(http_version, &headers)
}

/// Fingerprint from already-sanitized header pairs (the form
/// [`crate::http::HttpAudit`] retains), with the HTTP version when
/// the caller knows it.
pub fn fingerprint_headers(
    http_version: Option<String>,
    headers: &[(String, String)],
) -> HeaderFingerprint {
    let get = |name: &str| -> Option<&str> {
        headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    };
    let has = |name: &str| get(name).is_some();
    let value_contains = |name: &str, needle: &str| {
        get(name)
            .map(|v| v.to_ascii_lowercase().contains(needle))
            .unwrap_or(false)
    };

    let mut tags: BTreeSet<&'static str> = BTreeSet::new();
    let mut evidence: BTreeSet<&'static str> = BTreeSet::new();
    let mut tag = |t: &'static str, header: &'static str| {
        tags.insert(t);
        evidence.insert(header);
    };
    if has("cf-ray") || has("cf-cache-status") || value_contains("server", "cloudflare") {
        tag("cloudflare", if has("cf-ray") { "cf-ray" } else { "server" });
    }
    if has("x-amz-cf-id") || has("x-amz-cf-pop") || value_contains("via", "cloudfront") {
        tag("cloudfront", "x-amz-cf-id");
    }
    if has("x-served-by") && (value_contains("x-served-by", "cache-") || has("x-cache-hits")) {
        tag("fastly", "x-served-by");
    }
    if has("x-akamai-transformed") || value_contains("server", "akamaighost") {
        tag("akamai", "x-akamai-transformed");
    }
    if has("x-sucuri-id") || has("x-sucuri-cache") {
        tag("sucuri", "x-sucuri-id");
    }
    if value_contains("x-cdn", "incapsula") || has("x-iinfo") {
        tag("incapsula", "x-iinfo");
    }
    if has("x-azure-ref") || value_contains("x-cache", "tcp_") && has("x-azure-ref") {
        tag("azure-front-door", "x-azure-ref");
    }

    let alt_svc_h3 = get("alt-svc")
        .map(|v| {
            v.split(',')
                .any(|part| part.trim().to_ascii_lowercase().starts_with("h3"))
        })
        .unwrap_or(false);
    let websocket_upgrade_advertised = value_contains("upgrade", "websocket")
        || (value_contains("connection", "upgrade") && has("sec-websocket-accept"));

    HeaderFingerprint {
        http_version,
        content_encoding: get("content-encoding").map(|v| v.to_string()),
        cdn_waf_tags: tags.into_iter().map(str::to_string).collect(),
        evidence_headers: evidence.into_iter().map(str::to_string).collect(),
        alt_svc_h3,
        websocket_upgrade_advertised,
    }
}

fn parse_http_version(status_line: &str) -> Option<String> {
    let token = status_line.split_whitespace().next()?;
    let rest = token.to_ascii_lowercase();
    let version = rest.strip_prefix("http/")?;
    // `1.1`, `2`, `3` — digits with at most one dot, nothing else.
    if version.is_empty()
        || version.matches('.').count() > 1
        || !version.bytes().all(|b| b.is_ascii_digit() || b == b'.')
    {
        return None;
    }
    Some(format!("HTTP/{version}"))
}

// ---------------------------------------------------------------------------
// plugin.host.timeconsistency: server Date header vs local clock
// ---------------------------------------------------------------------------

/// Server-clock consistency from the `Date` response header
/// (mr-scanner `plugin.host.timeconsistency`). A large skew breaks
/// cookie expiry, cache freshness and TLS validity checks on the
/// client side, so it is reported as a fact with its magnitude;
/// the caller decides the threshold. `None` fields mean the
/// header was absent or unparseable — never a guessed skew.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TimeConsistency {
    /// Parsed `Date` header as Unix seconds (UTC).
    pub server_unix: Option<i64>,
    /// `server - local` in seconds (positive: server ahead).
    pub skew_secs: Option<i64>,
    /// `|skew| <= 300s` when a skew could be measured.
    pub within_five_minutes: Option<bool>,
}

pub fn time_consistency(headers: &[(String, String)], now_unix: i64) -> TimeConsistency {
    let server_unix = headers
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case("date"))
        .and_then(|(_, v)| parse_http_date(v));
    let skew_secs = server_unix.map(|s| s - now_unix);
    TimeConsistency {
        server_unix,
        skew_secs,
        within_five_minutes: skew_secs.map(|s| s.abs() <= 300),
    }
}

/// Parse an IMF-fixdate (`Sun, 06 Nov 1994 08:49:37 GMT`), the only
/// Date format servers are required to generate (RFC 9110).
/// Anything else returns `None` rather than a misread instant.
pub fn parse_http_date(value: &str) -> Option<i64> {
    let value = value.trim();
    // Drop the weekday prefix when present.
    let rest = match value.split_once(", ") {
        Some((weekday, rest))
            if weekday.len() == 3 && weekday.bytes().all(|b| b.is_ascii_alphabetic()) =>
        {
            rest
        }
        _ => value,
    };
    let mut parts = rest.split_whitespace();
    let day: u32 = parts.next()?.parse().ok()?;
    let month = match parts.next()? {
        "Jan" => 1,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        _ => return None,
    };
    let year: i64 = parts.next()?.parse().ok()?;
    let hms: Vec<&str> = parts.next()?.split(':').collect();
    if hms.len() != 3 {
        return None;
    }
    let (h, mi, s): (i64, i64, i64) = (
        hms[0].parse().ok()?,
        hms[1].parse().ok()?,
        hms[2].parse().ok()?,
    );
    if parts.next() != Some("GMT") || parts.next().is_some() {
        return None;
    }
    if !(1..=31).contains(&day) || h > 23 || mi > 59 || s > 60 || !(1970..=9999).contains(&year) {
        return None;
    }
    Some(days_from_civil(year, month, day) * 86_400 + h * 3600 + mi * 60 + s)
}

// ---------------------------------------------------------------------------
// robots / sitemap plugins: parse a body the caller already fetched
// ---------------------------------------------------------------------------

/// Summary of a `robots.txt` body (mr-scanner `robots` +
/// `sitemap` plugins, parse side only). Fetching stays the
/// caller's explicit choice on its own host; this function does
/// no I/O. Counts are capped so a hostile body cannot inflate
/// the report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RobotsSummary {
    /// `User-agent: *` group disallows everything (`Disallow: /`).
    pub disallow_all_for_star: bool,
    /// Number of `Sitemap:` lines (capped at 100).
    pub sitemap_count: usize,
    /// First sitemap URL, when present (truncated to 256 chars).
    pub first_sitemap: Option<String>,
    /// Any `Crawl-delay:` directive present.
    pub crawl_delay_present: bool,
    /// Number of `User-agent:` groups (capped at 100).
    pub user_agent_groups: usize,
}

pub fn parse_robots_txt(body: &str) -> RobotsSummary {
    let mut summary = RobotsSummary {
        disallow_all_for_star: false,
        sitemap_count: 0,
        first_sitemap: None,
        crawl_delay_present: false,
        user_agent_groups: 0,
    };
    // Track whether the current group applies to `*`. Consecutive
    // User-agent lines form one group; a directive ends the
    // agent-list part of the group.
    let mut group_is_star = false;
    let mut in_agent_list = false;
    for line in body.lines().take(10_000) {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            group_is_star = false;
            in_agent_list = false;
            continue;
        }
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim().to_ascii_lowercase();
        let value = value.trim();
        match name.as_str() {
            "user-agent" => {
                if !in_agent_list {
                    group_is_star = false;
                    summary.user_agent_groups = (summary.user_agent_groups + 1).min(100);
                    in_agent_list = true;
                }
                if value == "*" {
                    group_is_star = true;
                }
            }
            "disallow" => {
                in_agent_list = false;
                if group_is_star && value == "/" {
                    summary.disallow_all_for_star = true;
                }
            }
            "sitemap" => {
                summary.sitemap_count = (summary.sitemap_count + 1).min(100);
                if summary.first_sitemap.is_none() && !value.is_empty() {
                    summary.first_sitemap = Some(value.chars().take(256).collect());
                }
            }
            "crawl-delay" => {
                in_agent_list = false;
                summary.crawl_delay_present = true;
            }
            _ => {
                in_agent_list = false;
            }
        }
    }
    summary
}

// ---------------------------------------------------------------------------
// favicon plugin: Shodan-compatible favicon hash (pure, no fetch)
// ---------------------------------------------------------------------------

/// Shodan-compatible favicon hash of icon bytes the caller already
/// fetched from its own host (mr-scanner `favicon` plugin):
/// Python-`base64.encodebytes` wrapping (76-char lines, trailing
/// newline), then MurmurHash3 x86_32 seed 0 as a signed 32-bit
/// int — the same value as Shodan's `http.favicon.hash`, so the
/// two can be compared directly. Fetching stays the caller's
/// explicit choice; this function does no I/O.
pub fn favicon_hash(icon_bytes: &[u8]) -> i32 {
    murmur3_x86_32(python_style_base64(icon_bytes).as_bytes(), 0)
}

fn python_style_base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut raw = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0] as u32,
            *chunk.get(1).unwrap_or(&0) as u32,
            *chunk.get(2).unwrap_or(&0) as u32,
        ];
        let n = (b[0] << 16) | (b[1] << 8) | b[2];
        raw.push(ALPHABET[(n >> 18) as usize & 63] as char);
        raw.push(ALPHABET[(n >> 12) as usize & 63] as char);
        raw.push(if chunk.len() > 1 {
            ALPHABET[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        raw.push(if chunk.len() > 2 {
            ALPHABET[n as usize & 63] as char
        } else {
            '='
        });
    }
    // encodebytes(): newline every 76 chars and a trailing newline
    // (empty input encodes to just "\n").
    let mut out = String::with_capacity(raw.len() + raw.len() / 76 + 1);
    let mut rest = raw.as_str();
    while rest.len() > 76 {
        out.push_str(&rest[..76]);
        out.push('\n');
        rest = &rest[76..];
    }
    out.push_str(rest);
    out.push('\n');
    out
}

/// MurmurHash3 x86_32 (Austin Appleby, public domain algorithm).
pub fn murmur3_x86_32(data: &[u8], seed: u32) -> i32 {
    const C1: u32 = 0xcc9e_2d51;
    const C2: u32 = 0x1b87_3593;
    let mut h = seed;
    let mut chunks = data.chunks_exact(4);
    for chunk in &mut chunks {
        let mut k = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        k = k.wrapping_mul(C1);
        k = k.rotate_left(15);
        k = k.wrapping_mul(C2);
        h ^= k;
        h = h.rotate_left(13);
        h = h.wrapping_mul(5).wrapping_add(0xe654_6b64);
    }
    let tail = chunks.remainder();
    let mut k: u32 = 0;
    if tail.len() == 3 {
        k ^= (tail[2] as u32) << 16;
    }
    if tail.len() >= 2 {
        k ^= (tail[1] as u32) << 8;
    }
    if !tail.is_empty() {
        k ^= tail[0] as u32;
        k = k.wrapping_mul(C1);
        k = k.rotate_left(15);
        k = k.wrapping_mul(C2);
        h ^= k;
    }
    h ^= data.len() as u32;
    // fmix32
    h ^= h >> 16;
    h = h.wrapping_mul(0x85eb_ca6b);
    h ^= h >> 13;
    h = h.wrapping_mul(0xc2b2_ae35);
    h ^= h >> 16;
    h as i32
}

// ---------------------------------------------------------------------------
// cveaudit plugin: end-of-life software identification (summarized)
// ---------------------------------------------------------------------------

/// End-of-life software tags identified from a `Server` /
/// `X-Powered-By` banner (mr-scanner `cveaudit`, summarized
/// equivalent). This is deliberately **not** a CVE database: a
/// bundled CVE table goes stale silently and would overclaim.
/// It flags only long-EOL major versions whose banner the server
/// itself disclosed; absence of a tag proves nothing. Pair with
/// the catalog's `headers.server-disclosure` /
/// `ports.version-disclosure` findings.
pub fn eol_software_tags(banner: &str) -> Vec<String> {
    let lower = banner.to_ascii_lowercase();
    // (needle, tag) — needles include the version boundary so
    // e.g. `php/8` or `iis/10` never match the EOL rule.
    const RULES: &[(&str, &str)] = &[
        ("microsoft-iis/6.", "iis-6-eol"),
        ("microsoft-iis/7.", "iis-7-eol"),
        ("apache/2.2.", "apache-2.2-eol"),
        ("apache/2.0.", "apache-2.0-eol"),
        ("nginx/1.1", "nginx-1.1x-eol"),
        ("php/5.", "php-5-eol"),
        ("php/7.0", "php-7.0-eol"),
        ("php/7.1", "php-7.1-eol"),
        ("php/7.2", "php-7.2-eol"),
        ("openssl/1.0.", "openssl-1.0-eol"),
        ("openssl/0.", "openssl-0.x-eol"),
        ("tomcat/7.", "tomcat-7-eol"),
        ("tomcat/8.0", "tomcat-8.0-eol"),
    ];
    let mut tags: BTreeSet<&'static str> = BTreeSet::new();
    for (needle, tag) in RULES {
        if lower.contains(needle) {
            // nginx/1.1 must not match nginx/1.19+ (supported line
            // at the time of the rule table's sources is 1.2x; the
            // EOL branch is 1.1x where x is a single digit followed
            // by a dot). Require `nginx/1.1.` shape via digit check.
            if *needle == "nginx/1.1" {
                let pos = lower.find(needle).unwrap();
                let after = &lower[pos + needle.len()..];
                if !after.starts_with('.') {
                    continue;
                }
            }
            tags.insert(tag);
        }
    }
    tags.into_iter().map(str::to_string).collect()
}

// ---------------------------------------------------------------------------
// plugin.host.cdnedge (wave 19): CDN edge mapping from already-collected
// DNS + header facts. Pure function, no new traffic: the caller supplies
// the CNAME chain (dns::RecordType::Cname answers), the resolved edge
// addresses (dns consistency union) and sanitized response headers.
// Provider identification is evidence-based (CNAME suffix or header
// tag); an unknown chain stays unknown, never guessed. Edge addresses
// are grouped, not geolocated — no GeoIP database is bundled, so no
// city/PoP claim is made beyond what headers themselves disclose.
// ---------------------------------------------------------------------------

/// Known CDN CNAME suffixes -> provider tag. Suffix match only on a
/// label boundary, so `evilcloudfront.net.example` never matches.
const CDN_CNAME_SUFFIXES: &[(&str, &str)] = &[
    ("cloudfront.net", "cloudfront"),
    ("akamaiedge.net", "akamai"),
    ("akamaized.net", "akamai"),
    ("edgekey.net", "akamai"),
    ("edgesuite.net", "akamai"),
    ("fastly.net", "fastly"),
    ("cdn.cloudflare.net", "cloudflare"),
    ("cloudflare.net", "cloudflare"),
    ("azureedge.net", "azure-front-door"),
    ("trafficmanager.net", "azure-front-door"),
    ("incapdns.net", "incapsula"),
    ("sucuri.net", "sucuri"),
    ("cdn77.org", "cdn77"),
    ("bunnycdn.com", "bunnycdn"),
    ("keycdn.com", "keycdn"),
    ("stackpathdns.com", "stackpath"),
    ("limelight.com", "limelight"),
    ("llnwd.net", "limelight"),
    ("googlehosted.com", "google"),
    ("ghs.googlehosted.com", "google"),
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CdnEdgeMapping {
    pub host: String,
    /// Provider tags from CNAME suffixes and/or header evidence,
    /// sorted and deduplicated. Empty = no CDN evidence.
    pub providers: Vec<String>,
    /// Evidence strings (`cname:<target>`, `header:<name>`).
    pub evidence: Vec<String>,
    /// The CNAME chain as supplied (normalized, capped).
    pub cname_chain: Vec<String>,
    pub edge_ipv4: Vec<String>,
    pub edge_ipv6: Vec<String>,
    pub unparseable_addresses: usize,
    /// More than one edge address, or dual-stack: consistent with
    /// anycast/load-balanced edge serving (a hint, not proof).
    pub anycast_hint: bool,
    /// PoP/colo code the CDN itself disclosed in a header
    /// (`cf-ray` suffix, `x-amz-cf-pop`), when present.
    pub disclosed_pop: Option<String>,
    /// `high` (CNAME + header agree), `medium` (one source),
    /// `none` (no CDN evidence).
    pub confidence: String,
    pub summary: String,
}

fn cname_provider(target: &str) -> Option<&'static str> {
    let host = target.trim().trim_end_matches('.').to_ascii_lowercase();
    CDN_CNAME_SUFFIXES.iter().find_map(|(suffix, provider)| {
        (host == *suffix || host.ends_with(&format!(".{suffix}"))).then_some(*provider)
    })
}

/// Map CDN edge serving for one host from collected facts.
pub fn cdn_edge_mapping(
    host: &str,
    cname_chain: &[String],
    addresses: &[String],
    headers: &[(String, String)],
) -> CdnEdgeMapping {
    let mut providers: BTreeSet<String> = BTreeSet::new();
    let mut evidence: BTreeSet<String> = BTreeSet::new();
    let chain: Vec<String> = cname_chain
        .iter()
        .take(16)
        .map(|c| c.trim().trim_end_matches('.').to_ascii_lowercase())
        .filter(|c| !c.is_empty() && c.len() <= 253)
        .collect();
    let mut cname_providers: BTreeSet<String> = BTreeSet::new();
    for target in &chain {
        if let Some(provider) = cname_provider(target) {
            cname_providers.insert(provider.to_string());
            providers.insert(provider.to_string());
            evidence.insert(format!("cname:{target}"));
        }
    }
    let fingerprint = fingerprint_headers(None, headers);
    let mut header_providers: BTreeSet<String> = BTreeSet::new();
    for tag in &fingerprint.cdn_waf_tags {
        header_providers.insert(tag.clone());
        providers.insert(tag.clone());
    }
    for header in &fingerprint.evidence_headers {
        evidence.insert(format!("header:{header}"));
    }
    // PoP disclosure: cf-ray ends with -<POP>, x-amz-cf-pop is the PoP.
    let get = |name: &str| {
        headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.trim().to_string())
    };
    let disclosed_pop = get("x-amz-cf-pop")
        .filter(|v| !v.is_empty() && v.len() <= 16)
        .or_else(|| {
            get("cf-ray").and_then(|ray| {
                ray.rsplit('-')
                    .next()
                    .filter(|pop| {
                        (2..=8).contains(&pop.len())
                            && pop.chars().all(|c| c.is_ascii_alphanumeric())
                    })
                    .map(str::to_string)
            })
        });
    let families = address_families(addresses);
    let edge_count = families.ipv4.len() + families.ipv6.len();
    let anycast_hint = edge_count > 1 || families.dual_stack;
    let agree = cname_providers.intersection(&header_providers).next().is_some();
    let confidence = if providers.is_empty() {
        "none"
    } else if agree {
        "high"
    } else {
        "medium"
    }
    .to_string();
    let summary = if providers.is_empty() {
        format!(
            "{host}: no CDN evidence in CNAME chain or headers; {edge_count} edge address(es) mapped"
        )
    } else {
        format!(
            "{host}: CDN {} ({confidence} confidence), {edge_count} edge address(es){}{}",
            providers.iter().cloned().collect::<Vec<_>>().join(", "),
            if anycast_hint { ", anycast/load-balanced hint" } else { "" },
            disclosed_pop
                .as_ref()
                .map(|pop| format!(", disclosed PoP {pop}"))
                .unwrap_or_default(),
        )
    };
    CdnEdgeMapping {
        host: host.trim().trim_end_matches('.').to_ascii_lowercase(),
        providers: providers.into_iter().collect(),
        evidence: evidence.into_iter().collect(),
        cname_chain: chain,
        edge_ipv4: families.ipv4,
        edge_ipv6: families.ipv6,
        unparseable_addresses: families.unparseable,
        anycast_hint,
        disclosed_pop,
        confidence,
        summary,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(raw: &[(&str, &str)]) -> Vec<(String, String)> {
        raw.iter()
            .map(|(n, v)| (n.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn address_families_dual_stack_and_garbage() {
        let f = address_families(&[
            "93.184.216.34".into(),
            "2606:2800:220:1:248:1893:25c8:1946".into(),
            "93.184.216.34".into(),
            "not-an-ip".into(),
        ]);
        assert_eq!(f.ipv4, vec!["93.184.216.34"]);
        assert_eq!(f.ipv6.len(), 1);
        assert!(f.dual_stack);
        assert_eq!(f.unparseable, 1);
        let v4_only = address_families(&["127.0.0.1".into()]);
        assert!(!v4_only.dual_stack && v4_only.ipv6.is_empty());
        let empty = address_families(&[]);
        assert!(!empty.dual_stack && empty.unparseable == 0);
    }

    #[test]
    fn fingerprint_cloudflare_h3_websocket_and_body_is_not_headers() {
        let raw = "HTTP/1.1 200 OK\r\nServer: cloudflare\r\nCf-Ray: abc-KBL\r\n\
                   Content-Encoding: br\r\nAlt-Svc: h3=\":443\"; ma=86400\r\n\
                   Upgrade: websocket\r\n\r\nX-Sucuri-Id: forged-in-body\r\n";
        let fp = fingerprint_response(raw);
        assert_eq!(fp.http_version.as_deref(), Some("HTTP/1.1"));
        assert_eq!(fp.content_encoding.as_deref(), Some("br"));
        assert_eq!(fp.cdn_waf_tags, vec!["cloudflare"]);
        assert!(fp.alt_svc_h3);
        assert!(fp.websocket_upgrade_advertised);
        // Bare hardened response: no tags invented.
        let clean = fingerprint_response("HTTP/2 200\r\nContent-Type: text/html\r\n\r\n");
        assert_eq!(clean.http_version.as_deref(), Some("HTTP/2"));
        assert!(clean.cdn_waf_tags.is_empty() && !clean.alt_svc_h3);
        assert_eq!(clean.content_encoding, None);
        // Header-pairs form (HttpAudit sanitized headers).
        let fp2 = fingerprint_headers(
            None,
            &pairs(&[("x-amz-cf-id", "xyz"), ("x-cache", "Hit from cloudfront")]),
        );
        assert_eq!(fp2.cdn_waf_tags, vec!["cloudfront"]);
    }

    #[test]
    fn time_consistency_known_date_and_absent_header() {
        // RFC 9110 example instant.
        assert_eq!(
            parse_http_date("Sun, 06 Nov 1994 08:49:37 GMT"),
            Some(784_111_777)
        );
        let headers = pairs(&[("date", "Sun, 06 Nov 1994 08:49:37 GMT")]);
        let ok = time_consistency(&headers, 784_111_777 + 120);
        assert_eq!(ok.skew_secs, Some(-120));
        assert_eq!(ok.within_five_minutes, Some(true));
        let skewed = time_consistency(&headers, 784_111_777 - 3600);
        assert_eq!(skewed.within_five_minutes, Some(false));
        let absent = time_consistency(&pairs(&[("server", "x")]), 0);
        assert_eq!(absent.server_unix, None);
        assert_eq!(absent.within_five_minutes, None);
        assert_eq!(parse_http_date("06 Nov 1994 08:49:37 PST"), None);
        assert_eq!(parse_http_date("Sun, 06 Foo 1994 08:49:37 GMT"), None);
    }

    #[test]
    fn favicon_hash_matches_mmh3_reference_vectors() {
        // Cross-checked against Python's reference mmh3 package
        // (same vectors as mr-scanner's FaviconHasherTest).
        assert_eq!(murmur3_x86_32(b"", 0), 0);
        assert_eq!(murmur3_x86_32(b"a", 0), 1_009_084_850);
        assert_eq!(murmur3_x86_32(b"abc", 0), -1_277_324_294);
        assert_eq!(murmur3_x86_32(b"hello", 0), 613_153_351);
        assert_eq!(python_style_base64(b""), "\n");
        let wrapped = python_style_base64(&[b'A'; 60]);
        assert_eq!(wrapped.lines().next().unwrap().len(), 76);
        assert!(wrapped.ends_with('\n'));
    }

    #[test]
    fn eol_tags_flag_only_disclosed_eol_versions() {
        assert_eq!(
            eol_software_tags("Apache/2.2.34 (Unix) PHP/5.6.40"),
            vec!["apache-2.2-eol", "php-5-eol"]
        );
        assert_eq!(
            eol_software_tags("Microsoft-IIS/6.0"),
            vec!["iis-6-eol"]
        );
        // Supported versions and bare product names stay clean.
        assert!(eol_software_tags("Apache/2.4.58 PHP/8.3").is_empty());
        assert!(eol_software_tags("nginx/1.25.3").is_empty());
        assert!(eol_software_tags("cloudflare").is_empty());
        assert_eq!(eol_software_tags("nginx/1.1.19"), vec!["nginx-1.1x-eol"]);
    }

    #[test]
    fn robots_summary_groups_sitemaps_and_disallow_all() {
        let body = "User-agent: *\nDisallow: /private\nCrawl-delay: 10\n\n\
                    User-agent: BadBot\nDisallow: /\n\n\
                    Sitemap: https://example.com/sitemap.xml\n\
                    Sitemap: https://example.com/news.xml\n";
        let s = parse_robots_txt(body);
        assert!(!s.disallow_all_for_star, "only BadBot is disallowed all");
        assert_eq!(s.sitemap_count, 2);
        assert_eq!(
            s.first_sitemap.as_deref(),
            Some("https://example.com/sitemap.xml")
        );
        assert!(s.crawl_delay_present);
        assert_eq!(s.user_agent_groups, 2);
        let closed = parse_robots_txt("User-agent: *\nDisallow: /\n");
        assert!(closed.disallow_all_for_star);
        let empty = parse_robots_txt("");
        assert_eq!(empty.sitemap_count, 0);
        assert!(!empty.disallow_all_for_star);
    }

    #[test]
    fn cdn_edge_mapping_cname_header_agree_and_negatives() {
        // CNAME + header agree: high confidence, PoP disclosed.
        let mapping = cdn_edge_mapping(
            "www.example.com",
            &["d111111abcdef8.cloudfront.net.".into()],
            &["203.0.113.10".into(), "203.0.113.11".into(), "2001:db8::1".into()],
            &pairs(&[("x-amz-cf-id", "xyz"), ("x-amz-cf-pop", "KBL50-P1")]),
        );
        assert_eq!(mapping.providers, vec!["cloudfront"]);
        assert_eq!(mapping.confidence, "high");
        assert_eq!(mapping.edge_ipv4.len(), 2);
        assert_eq!(mapping.edge_ipv6.len(), 1);
        assert!(mapping.anycast_hint);
        assert_eq!(mapping.disclosed_pop.as_deref(), Some("KBL50-P1"));
        assert!(mapping.evidence.iter().any(|e| e.starts_with("cname:")));
        assert!(mapping.summary.contains("cloudfront"));

        // Header only (Cloudflare, no CNAME): medium, cf-ray PoP.
        let mapping = cdn_edge_mapping(
            "example.com",
            &[],
            &["104.16.0.1".into()],
            &pairs(&[("server", "cloudflare"), ("cf-ray", "8abc123-KBL")]),
        );
        assert_eq!(mapping.providers, vec!["cloudflare"]);
        assert_eq!(mapping.confidence, "medium");
        assert_eq!(mapping.disclosed_pop.as_deref(), Some("KBL"));
        assert!(!mapping.anycast_hint);

        // Lookalike suffix and plain origin: no provider invented.
        let mapping = cdn_edge_mapping(
            "example.com",
            &["evilcloudfront.net.attacker.example".into(), "origin.example.com".into()],
            &["192.0.2.1".into(), "garbage".into()],
            &pairs(&[("server", "nginx")]),
        );
        assert!(mapping.providers.is_empty(), "{mapping:?}");
        assert_eq!(mapping.confidence, "none");
        assert_eq!(mapping.unparseable_addresses, 1);
        assert_eq!(mapping.disclosed_pop, None);
    }

    #[test]
    fn cdn_edge_mapping_over_loopback_http() {
        // Real-host loopback proof: a local HTTP server disclosing
        // CDN headers, audited through the production http path,
        // then edge-mapped from the collected facts.
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nServer: cloudflare\r\nCf-Ray: 8abc123-KBL\r\n\
                      Content-Encoding: br\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                );
            }
        });
        let audit = crate::http::audit_http(
            "127.0.0.1",
            port,
            std::time::Duration::from_secs(3),
        );
        let _ = server.join();
        assert_eq!(audit.status, Some(200), "{audit:?}");
        let mapping = cdn_edge_mapping(
            "127.0.0.1",
            &[],
            &["127.0.0.1".to_string()],
            &audit.headers,
        );
        assert_eq!(mapping.providers, vec!["cloudflare"]);
        assert_eq!(mapping.disclosed_pop.as_deref(), Some("KBL"));
        let fingerprint = fingerprint_headers(None, &audit.headers);
        assert_eq!(fingerprint.content_encoding.as_deref(), Some("br"));
    }
}
