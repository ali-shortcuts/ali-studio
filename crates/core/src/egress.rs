//! Egress address classification and DNS pinning (wave 21).
//!
//! Two traps this module closes for every caller that dials a
//! user- or model-supplied host:
//!
//! 1. **IPv4-in-IPv6 spellings.** `::ffff:127.0.0.1` (v4-mapped),
//!    `::127.0.0.1` (v4-compatible), `64:ff9b::7f00:1` (NAT64),
//!    `2002:7f00:1::` (6to4) and Teredo all *route to* an IPv4
//!    address, but `Ipv6Addr::is_loopback` / `is_unique_local`
//!    report false for the mapped forms — a deny-private /
//!    deny-loopback egress policy written against the std
//!    predicates is bypassed by respelling the target.
//!    [`classify_ip`] unwraps the embedded IPv4 first, so policy
//!    sees the address that will actually be dialed.
//!
//! 2. **DNS check/dial races.** A process-global pin map keyed by
//!    `host:port` lets concurrent callers (different gateways,
//!    different policies) overwrite each other's pins between
//!    validation and dial. [`PinnedAddrs`] is an owned value:
//!    resolve once, validate *every* answer against the caller's
//!    policy (a mixed public+private answer set is refused whole,
//!    never filtered down to the public half), then dial only the
//!    pinned addresses. No shared mutable state exists to race.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};

/// Reachability class of an address, after unwrapping any
/// embedded IPv4 form. Policies match on this, not on the raw
/// std predicates of the spelled form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpClass {
    Public,
    Loopback,
    /// RFC1918 + IPv6 unique-local (`fc00::/7`).
    Private,
    /// 169.254.0.0/16 (cloud metadata lives here) + `fe80::/10`.
    LinkLocal,
    /// 100.64.0.0/10 shared address space (CGNAT; some cloud
    /// metadata endpoints live inside it).
    Shared,
    Multicast,
    /// TEST-NET / benchmarking / documentation ranges: never a
    /// real destination, a classic SSRF-filter probe spelling.
    Documentation,
    Unspecified,
    /// 0.0.0.0/8 "this host", 192.0.0.0/24, 240.0.0.0/4,
    /// broadcast, and the IPv6 equivalents.
    Reserved,
}

fn low32(s: [u16; 8]) -> Ipv4Addr {
    Ipv4Addr::new((s[6] >> 8) as u8, s[6] as u8, (s[7] >> 8) as u8, s[7] as u8)
}

/// Every IPv4 an IPv6 spelling may route to. Most embeddings
/// carry exactly one; two are ambiguous from the address alone
/// and yield several candidates, all of which policy must
/// consider:
///
/// - Teredo `2001:0000::/32`: traffic is encapsulated to the
///   *server* IPv4 (segments 2–3) for delivery to the *client*
///   IPv4 (low 32 bits, XOR-obfuscated). Either may be the
///   private/loopback target, so both are candidates.
/// - Local-use NAT64 `64:ff9b:1::/48` (RFC 8215): the operator
///   prefix inside the block may be /48, /56, /64 or /96
///   (RFC 6052), each placing the IPv4 at different bit
///   positions split around the zero "u" octet (bits 64–71).
///   Reading only the low 32 bits (the /96 reading) classified
///   a /64-encoded 127.0.0.1 as 1.0.0.0 Public.
fn embedded_candidates(v6: Ipv6Addr) -> Vec<Ipv4Addr> {
    if let Some(v4) = v6.to_ipv4_mapped() {
        return vec![v4];
    }
    let s = v6.segments();
    // V4-compatible ::a.b.c.d (deprecated, still routed by some
    // stacks). :: and ::1 are not embeddings.
    if s[..6] == [0; 6] && !(s[6] == 0 && s[7] <= 1) {
        return vec![low32(s)];
    }
    // V4-translated ::ffff:0:0/96 (SIIT): routes to the low 32
    // bits, exactly like the mapped form.
    if s[..4] == [0; 4] && s[4] == 0xffff && s[5] == 0 {
        return vec![low32(s)];
    }
    // NAT64 well-known 64:ff9b::/96: exact prefix, IPv4 low.
    if s[..6] == [0x0064, 0xff9b, 0, 0, 0, 0] {
        return vec![low32(s)];
    }
    // NAT64 local-use 64:ff9b:1::/48: one candidate per RFC 6052
    // prefix length an operator may run inside the block. The
    // /48, /56 and /64 readings require the u octet (high byte
    // of segment 4) to be zero; a non-zero u octet leaves only
    // the /96 reading.
    if s[0] == 0x0064 && s[1] == 0xff9b && s[2] == 1 {
        let mut out = vec![low32(s)]; // /96: bits 96-127
        if s[4] >> 8 == 0 {
            // /48: bits 48-63 + 72-87
            out.push(Ipv4Addr::new(
                (s[3] >> 8) as u8,
                s[3] as u8,
                s[4] as u8,
                (s[5] >> 8) as u8,
            ));
            // /56: bits 56-63 + 72-95
            out.push(Ipv4Addr::new(
                s[3] as u8,
                s[4] as u8,
                (s[5] >> 8) as u8,
                s[5] as u8,
            ));
            // /64: bits 72-103
            out.push(Ipv4Addr::new(
                s[4] as u8,
                (s[5] >> 8) as u8,
                s[5] as u8,
                (s[6] >> 8) as u8,
            ));
        }
        return out;
    }
    // 6to4: 2002:<v4>::/48.
    if s[0] == 0x2002 {
        return vec![Ipv4Addr::new(
            (s[1] >> 8) as u8,
            s[1] as u8,
            (s[2] >> 8) as u8,
            s[2] as u8,
        )];
    }
    // Teredo: 2001:0000:<server v4>:…:<client v4 XOR ffffffff>.
    if s[0] == 0x2001 && s[1] == 0x0000 {
        let server = Ipv4Addr::new(
            (s[2] >> 8) as u8,
            s[2] as u8,
            (s[3] >> 8) as u8,
            s[3] as u8,
        );
        let client = Ipv4Addr::from(!u32::from(low32(s)));
        return vec![server, client];
    }
    Vec::new()
}

/// The single IPv4 address an IPv6 spelling routes to, when it
/// carries exactly one: v4-mapped (`::ffff:a.b.c.d`),
/// v4-compatible (`::a.b.c.d`, excluding `::`/`::1`),
/// v4-translated (`::ffff:0:a.b.c.d`), NAT64 well-known
/// `64:ff9b::/96`, and 6to4 `2002::/16`. Ambiguous forms
/// (Teredo, local-use NAT64) return `None` — policy must use
/// [`classify_ip`] / [`is_loopback_ip`] / [`is_metadata_ip`],
/// which consider every candidate reading.
pub fn embedded_ipv4(v6: Ipv6Addr) -> Option<Ipv4Addr> {
    let candidates = embedded_candidates(v6);
    if candidates.len() == 1 {
        candidates.into_iter().next()
    } else {
        None
    }
}

fn classify_v4(v4: Ipv4Addr) -> IpClass {
    let o = v4.octets();
    if v4.is_unspecified() {
        return IpClass::Unspecified;
    }
    if v4.is_loopback() {
        return IpClass::Loopback;
    }
    if v4.is_private() {
        return IpClass::Private;
    }
    if v4.is_link_local() {
        return IpClass::LinkLocal;
    }
    if v4.is_multicast() {
        return IpClass::Multicast;
    }
    if o[0] == 100 && (64..=127).contains(&o[1]) {
        return IpClass::Shared;
    }
    // Documentation / benchmarking: 192.0.2.0/24, 198.51.100.0/24,
    // 203.0.113.0/24, 198.18.0.0/15.
    if (o[0] == 192 && o[1] == 0 && o[2] == 2)
        || (o[0] == 198 && o[1] == 51 && o[2] == 100)
        || (o[0] == 203 && o[1] == 0 && o[2] == 113)
        || (o[0] == 198 && (o[1] == 18 || o[1] == 19))
    {
        return IpClass::Documentation;
    }
    // 0.0.0.0/8 ("this host" — the OS routes it to localhost),
    // 192.0.0.0/24 (IETF protocol assignments), 192.88.99.0/24
    // (6to4 relay anycast, deprecated), 240.0.0.0/4 + broadcast.
    if o[0] == 0
        || (o[0] == 192 && o[1] == 0 && o[2] == 0)
        || (o[0] == 192 && o[1] == 88 && o[2] == 99)
        || o[0] >= 240
    {
        return IpClass::Reserved;
    }
    IpClass::Public
}

/// Classify an address by where it actually routes, unwrapping
/// IPv4-in-IPv6 spellings first (wave 21 P2-6: `::ffff:10.0.0.1`
/// is Private, `::ffff:127.0.0.1` is Loopback).
pub fn classify_ip(ip: IpAddr) -> IpClass {
    match ip {
        IpAddr::V4(v4) => classify_v4(v4),
        IpAddr::V6(v6) => {
            let candidates = embedded_candidates(v6);
            if !candidates.is_empty() {
                // Unambiguous embeddings classify as their IPv4.
                // Ambiguous ones (Teredo server vs client,
                // local-use NAT64 prefix lengths) classify as
                // the shared class when every reading agrees,
                // else Reserved: never Public on a guess.
                let first = classify_v4(candidates[0]);
                if candidates.iter().all(|v4| classify_v4(*v4) == first) {
                    return first;
                }
                return IpClass::Reserved;
            }
            let s = v6.segments();
            if v6.is_unspecified() {
                return IpClass::Unspecified;
            }
            if v6.is_loopback() {
                return IpClass::Loopback;
            }
            if v6.is_multicast() {
                return IpClass::Multicast;
            }
            if (s[0] & 0xffc0) == 0xfe80 {
                return IpClass::LinkLocal; // fe80::/10
            }
            if (s[0] & 0xfe00) == 0xfc00 {
                // fc00::/7 unique-local; fd00:ec2::254 is the AWS
                // IMDS IPv6 address and classifies Private here —
                // callers that must refuse metadata specifically
                // use `is_metadata_ip`.
                return IpClass::Private;
            }
            if (s[0] == 0x2001 && s[1] == 0x0db8) || (s[0] & 0xfff0) == 0x3ff0 {
                return IpClass::Documentation; // 2001:db8::/32, 3fff::/20
            }
            // 100::/64 discard-only, 2001::/23 IETF special
            // (minus the globally reachable anycast exceptions
            // 2001:1::1 / 2001:1::2), fec0::/10 site-local
            // (deprecated), 5f00::/16 SRv6 SIDs, and the
            // unallocated space around the NAT64 prefixes
            // (64:ff9b with neither the /96 nor the local-use
            // /48 shape) — the news guard already refused these
            // while core classified them Public.
            if (s[0] == 0x0100 && s[1] == 0 && s[2] == 0 && s[3] == 0)
                || (s[0] == 0x2001 && s[1] < 0x0200 && s[1] != 0x0001)
                || (s[0] == 0x2001
                    && s[1] == 0x0001
                    && !(s[2..7] == [0; 5] && (s[7] == 1 || s[7] == 2)))
                || (s[0] & 0xffc0) == 0xfec0
                || s[0] == 0x5f00
                || (s[0] == 0x0064 && s[1] == 0xff9b)
            {
                return IpClass::Reserved;
            }
            IpClass::Public
        }
    }
}

/// True for loopback in any spelling (`127.0.0.1`, `::1`,
/// `::ffff:127.0.0.1`, …). Ambiguous embeddings count when
/// *any* candidate reading is loopback, even though
/// [`classify_ip`] reports the mixed form as Reserved.
pub fn is_loopback_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || embedded_candidates(v6)
                    .iter()
                    .any(|v4| classify_v4(*v4) == IpClass::Loopback)
        }
        IpAddr::V4(_) => classify_ip(ip) == IpClass::Loopback,
    }
}

/// True when the address is a known cloud metadata endpoint or
/// in the link-local range metadata services live in, in any
/// spelling (mapped/compatible/NAT64/6to4 included).
pub fn is_metadata_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V6(v6) => {
            if v6.segments() == [0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x254] {
                return true; // AWS IMDS over IPv6
            }
            // Any candidate reading may be the metadata target
            // (ambiguous Teredo / local-use NAT64 included).
            embedded_candidates(v6)
                .iter()
                .any(|v4| is_metadata_ip(IpAddr::V4(*v4)))
                || classify_ip(ip) == IpClass::LinkLocal
        }
        IpAddr::V4(v4) => {
            classify_v4(v4) == IpClass::LinkLocal
                // Alibaba Cloud metadata inside CGNAT space.
                || v4.octets() == [100, 100, 100, 200]
        }
    }
}

/// True when core must never dial this address whatever the
/// configured URL says: metadata / link-local / unspecified /
/// multicast / reserved "this host" forms, in any spelling.
/// Loopback and RFC1918 stay legal for core's own client (the
/// local gateway and LAN webhooks are first-class callers);
/// stricter egress policies compose [`classify_ip`] themselves.
pub fn is_blocked_dial_ip(ip: IpAddr) -> bool {
    is_metadata_ip(ip)
        || matches!(
            classify_ip(ip),
            IpClass::Unspecified | IpClass::Multicast | IpClass::Reserved
        )
}

/// A resolved, policy-validated set of dial targets for one
/// host. Owned by the caller — deliberately *not* a process
/// global — so concurrent gateways/policies cannot overwrite
/// each other's pins between check and dial (wave 21 P2-6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedAddrs {
    pub host: String,
    pub port: u16,
    pub addrs: Vec<SocketAddr>,
}

/// Validate an already-resolved answer set against `allow` and
/// pin it. Every answer must pass: a mixed public+blocked set
/// is refused whole (filtering it would let a rebinding answer
/// choose which half the dialer sees on the next lookup).
pub fn pin_addrs(
    host: &str,
    port: u16,
    addrs: impl IntoIterator<Item = SocketAddr>,
    allow: impl Fn(IpAddr) -> bool,
) -> Result<PinnedAddrs, String> {
    let mut pinned: Vec<SocketAddr> = Vec::new();
    for addr in addrs {
        if addr.port() != port {
            return Err(format!(
                "resolved address for {host} carries port {}, expected {port}",
                addr.port()
            ));
        }
        if !allow(addr.ip()) {
            return Err(format!(
                "refused: {host} resolves to a blocked address ({:?})",
                classify_ip(addr.ip())
            ));
        }
        if !pinned.contains(&addr) {
            pinned.push(addr);
        }
    }
    if pinned.is_empty() {
        return Err(format!("resolve host {host}: no addresses"));
    }
    Ok(PinnedAddrs {
        host: host.to_string(),
        port,
        addrs: pinned,
    })
}

/// Resolve `host` exactly once and pin the validated answers.
/// IP literals (bracketed IPv6 included) are validated, never
/// returned unchecked. The caller dials `pinned.addrs` and
/// sends the original `host` as Host/SNI — no second lookup
/// exists for a rebinding answer to exploit.
pub fn resolve_pinned(
    host: &str,
    port: u16,
    allow: impl Fn(IpAddr) -> bool,
) -> Result<PinnedAddrs, String> {
    let bare = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    if let Ok(ip) = bare.parse::<IpAddr>() {
        return pin_addrs(host, port, [SocketAddr::new(ip, port)], allow);
    }
    let addrs: Vec<SocketAddr> = (bare, port)
        .to_socket_addrs()
        .map_err(|e| format!("resolve host: {e}"))?
        .collect();
    pin_addrs(host, port, addrs, allow)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn mapped_and_embedded_forms_classify_as_the_ipv4_they_route_to() {
        for (spelled, class) in [
            ("::ffff:127.0.0.1", IpClass::Loopback),
            ("::ffff:10.0.0.1", IpClass::Private),
            ("::ffff:192.168.1.1", IpClass::Private),
            ("::ffff:169.254.169.254", IpClass::LinkLocal),
            ("::ffff:8.8.8.8", IpClass::Public),
            ("::127.0.0.1", IpClass::Loopback),
            ("::10.0.0.1", IpClass::Private),
            ("64:ff9b::7f00:1", IpClass::Loopback),
            ("64:ff9b::a9fe:a9fe", IpClass::LinkLocal),
            // Local-use NAT64 block: the operator prefix inside
            // 64:ff9b:1::/48 may be /48, /56, /64 or /96, so the
            // embedded IPv4 is ambiguous from the address alone;
            // mixed readings classify Reserved, never Public.
            ("64:ff9b:1::a00:1", IpClass::Reserved),
            ("2002:7f00:1::", IpClass::Loopback),
            ("2002:a00:1::", IpClass::Private),
            // Teredo: server 127.0.0.1, client 255.255.255.255 —
            // mixed, so Reserved (is_loopback still true below).
            ("2001:0:7f00:1::", IpClass::Reserved),
            // IPv4-translated ::ffff:0:0/96 routes to the IPv4.
            ("::ffff:0:127.0.0.1", IpClass::Loopback),
            ("::ffff:0:a9fe:a9fe", IpClass::LinkLocal),
            // Special-purpose IPv6 the news guard already blocks:
            // documentation 3fff::/20, SRv6 SIDs 5f00::/16, and
            // unallocated space around the NAT64 prefixes.
            ("3fff::1", IpClass::Documentation),
            ("5f00::1", IpClass::Reserved),
            ("64:ff9b:2::808:808", IpClass::Reserved),
            ("64:ff9b:0:1::808:808", IpClass::Reserved),
            ("127.0.0.1", IpClass::Loopback),
            ("::1", IpClass::Loopback),
            ("fe80::1", IpClass::LinkLocal),
            ("fd00::1", IpClass::Private),
            ("ff02::1", IpClass::Multicast),
            ("::ffff:224.0.0.1", IpClass::Multicast),
            ("2001:db8::1", IpClass::Documentation),
            ("192.0.2.1", IpClass::Documentation),
            ("198.18.0.1", IpClass::Documentation),
            ("100.64.0.1", IpClass::Shared),
            ("0.0.0.0", IpClass::Unspecified),
            ("::", IpClass::Unspecified),
            ("0.1.2.3", IpClass::Reserved),
            ("255.255.255.255", IpClass::Reserved),
            ("8.8.8.8", IpClass::Public),
            ("2606:4700:4700::1111", IpClass::Public),
        ] {
            assert_eq!(classify_ip(ip(spelled)), class, "{spelled}");
        }
        assert!(is_loopback_ip(ip("::ffff:127.0.0.1")));
        assert!(is_metadata_ip(ip("::ffff:169.254.169.254")));
        assert!(is_metadata_ip(ip("64:ff9b::a9fe:a9fe")));
        assert!(is_metadata_ip(ip("::ffff:0:a9fe:a9fe")));
        assert!(is_blocked_dial_ip(ip("::ffff:0:a9fe:a9fe")));
        // Local-use NAT64 with a /64 operator prefix encoding
        // 127.0.0.1 (bits 72-103): the /96 reading is 1.0.0.0
        // Public, so a low-32-only unwrap waved it through.
        let local64 = ip("64:ff9b:1:0:7f:0:100:0");
        assert_ne!(classify_ip(local64), IpClass::Public);
        assert!(is_loopback_ip(local64));
        assert!(is_blocked_dial_ip(local64));
        assert!(is_loopback_ip(ip("64:ff9b:1::7f00:1")));
        // Teredo with a public server but a loopback client
        // (client IPv4 XOR-obfuscated in the low 32 bits).
        let teredo = ip("2001:0:808:808::80ff:fffe");
        assert_ne!(classify_ip(teredo), IpClass::Public);
        assert!(is_loopback_ip(teredo));
        assert!(is_loopback_ip(ip("2001:0:7f00:1::")));
        assert!(is_metadata_ip(ip("fd00:ec2::254")));
        assert!(is_blocked_dial_ip(ip("::169.254.169.254")));
        assert!(!is_blocked_dial_ip(ip("::ffff:127.0.0.1")));
        assert!(!is_blocked_dial_ip(ip("192.168.1.1")));
    }

    #[test]
    fn pin_refuses_mixed_answers_and_literals_are_validated() {
        let public: SocketAddr = "8.8.8.8:443".parse().unwrap();
        let mapped_private: SocketAddr = "[::ffff:10.0.0.1]:443".parse().unwrap();
        // Mixed answer set: refused whole, not filtered.
        assert!(pin_addrs("h.example", 443, [public, mapped_private], |ip| {
            classify_ip(ip) == IpClass::Public
        })
        .is_err());
        // IP literal in mapped form gets the same policy.
        assert!(resolve_pinned("::ffff:127.0.0.1", 80, |ip| {
            classify_ip(ip) == IpClass::Public
        })
        .is_err());
        assert!(resolve_pinned("[::ffff:127.0.0.1]", 80, |ip| {
            classify_ip(ip) == IpClass::Public
        })
        .is_err());
        // Two concurrent policies pin independently (no global).
        let strict = resolve_pinned("127.0.0.1", 80, |ip| is_loopback_ip(ip)).unwrap();
        let lax = resolve_pinned("8.8.8.8", 80, |_| true).unwrap();
        assert_eq!(strict.addrs[0].ip(), ip("127.0.0.1"));
        assert_eq!(lax.addrs[0].ip(), ip("8.8.8.8"));
        // Wrong-port answers and empty sets refuse.
        assert!(pin_addrs("h", 80, [public], |_| true).is_err());
        assert!(pin_addrs("h", 80, [], |_| true).is_err());
        // Duplicates collapse, order kept.
        let pinned = pin_addrs("h", 443, [public, public], |_| true).unwrap();
        assert_eq!(pinned.addrs.len(), 1);
    }
}
