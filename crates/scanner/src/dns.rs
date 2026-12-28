//! Multi-resolver DNS consistency (mr-scanner `MultiResolverDns` +
//! `DnsConsistencyPlugin` parity, desktop-feasible subset).
//!
//! Queries go to the system resolver plus explicit UDP resolvers (IP
//! literals only — a resolver is never itself resolved, and only the host
//! the caller explicitly named is queried). A/AAAA answers are compared as
//! sets: intersection, union and the divergent remainder, exactly like the
//! Kotlin plugin. Note honestly: large CDNs legitimately return different
//! address sets per resolver, so divergence is a *signal to look*, not proof
//! of poisoning; the reason string says so.
//!
//! DoH JSON queries from the Kotlin core need an HTTPS client, which this
//! crate deliberately does not carry; DoH/DoT port reachability stays in
//! [`crate::checks`] with `protocol_verified: false`.

use serde::Serialize;
use std::collections::BTreeSet;
use std::net::{IpAddr, UdpSocket};
use std::time::{Duration, Instant};

use crate::confidence::{EvidenceClass, Signal, SignalPolarity};

/// Default explicit UDP resolvers (mr-scanner global list).
pub const DEFAULT_RESOLVERS: &[&str] = &["1.1.1.1", "8.8.8.8", "9.9.9.9", "1.0.0.1"];
/// Hard cap on explicit resolvers per query.
pub const MAX_RESOLVERS: usize = 16;
/// Hard cap on concurrent resolver threads.
pub const MAX_DNS_CONCURRENCY: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum RecordType {
    A,
    Aaaa,
    /// TXT (SPF/DMARC records); values returned as text strings.
    Txt,
    /// MX; values returned as "<preference> <host>".
    Mx,
    /// CNAME; values returned as target hostnames.
    Cname,
    /// HTTPS (SVCB service binding, RFC 9460); parsed in `tls_depth`.
    Https,
    /// SVCB (generic service binding, RFC 9460).
    Svcb,
    /// NS (wave 19 dnsx-style suite); values are nameserver hostnames.
    Ns,
    /// SOA; value is "mname rname serial refresh retry expire minimum".
    Soa,
    /// SRV; value is "priority weight port target".
    Srv,
    /// CAA; value is "<flags> <tag> <value>".
    Caa,
}

impl RecordType {
    fn code(self) -> u16 {
        match self {
            RecordType::A => 1,
            RecordType::Aaaa => 28,
            RecordType::Txt => 16,
            RecordType::Mx => 15,
            RecordType::Cname => 5,
            RecordType::Https => 65,
            RecordType::Svcb => 64,
            RecordType::Ns => 2,
            RecordType::Soa => 6,
            RecordType::Srv => 33,
            RecordType::Caa => 257,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            RecordType::A => "A",
            RecordType::Aaaa => "AAAA",
            RecordType::Txt => "TXT",
            RecordType::Mx => "MX",
            RecordType::Cname => "CNAME",
            RecordType::Https => "HTTPS",
            RecordType::Svcb => "SVCB",
            RecordType::Ns => "NS",
            RecordType::Soa => "SOA",
            RecordType::Srv => "SRV",
            RecordType::Caa => "CAA",
        }
    }
}

/// Decode a (possibly compressed) DNS name at `pos`; bounded jumps so a
/// malicious packet cannot loop the parser.
pub(crate) fn decode_name(data: &[u8], pos: usize) -> Result<String, String> {
    decode_name_bounded(data, pos, None)
}

/// [`decode_name`] where the uncompressed wire form must fit before
/// `end` (the rdata boundary): a name may not borrow bytes from the
/// following record. A compression pointer itself must fit before
/// `end`, but its target may live anywhere in the packet.
pub(crate) fn decode_name_bounded(
    data: &[u8],
    mut pos: usize,
    end: Option<usize>,
) -> Result<String, String> {
    let mut labels = Vec::new();
    let mut jumps = 0usize;
    // Bound applies until the first compression jump.
    let mut bound = end;
    loop {
        if let Some(end) = bound {
            if pos >= end { return Err("dns: name overruns rdata".into()); }
        }
        let len = *data.get(pos).ok_or("dns: truncated name")? as usize;
        if len == 0 { break; }
        if len & 0xC0 == 0xC0 {
            if let Some(end) = bound {
                if pos + 2 > end { return Err("dns: name overruns rdata".into()); }
            }
            let b = *data.get(pos + 1).ok_or("dns: truncated compression pointer")? as usize;
            jumps += 1;
            if jumps > 16 { return Err("dns: compression pointer loop".into()); }
            pos = ((len & 0x3F) << 8) | b;
            bound = None;
            continue;
        }
        if len & 0xC0 != 0 || pos + 1 + len > data.len()
            || bound.map(|end| pos + 1 + len > end).unwrap_or(false)
        {
            return Err("dns: invalid label".into());
        }
        // Presentation-format escaping: a label byte '.' or a control
        // byte must not decode into a string indistinguishable from
        // extra labels or a forged log line.
        let mut label = String::new();
        for &byte in &data[pos + 1..pos + 1 + len] {
            match byte {
                b'.' | b'\\' => { label.push('\\'); label.push(byte as char); }
                0x21..=0x7E => label.push(byte as char),
                _ => label.push_str(&format!("\\{byte:03}")),
            }
        }
        labels.push(label);
        if labels.len() > 32 { return Err("dns: too many labels".into()); }
        pos += 1 + len;
    }
    Ok(labels.join("."))
}

/// Wire end (exclusive) of the name at `pos`, which must fit before
/// `end`; a compression pointer ends the name in two bytes.
fn name_wire_end(data: &[u8], mut pos: usize, end: usize) -> Result<usize, String> {
    loop {
        if pos >= end { return Err("dns: name overruns rdata".into()); }
        let len = *data.get(pos).ok_or("dns: truncated name")? as usize;
        if len == 0 { return Ok(pos + 1); }
        if len & 0xC0 == 0xC0 {
            if pos + 2 > end { return Err("dns: name overruns rdata".into()); }
            return Ok(pos + 2);
        }
        if len & 0xC0 != 0 || pos + 1 + len > end {
            return Err("dns: invalid label".into());
        }
        pos += 1 + len;
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ResolverAnswer {
    /// `system` or `udp:<ip>`.
    pub resolver_id: String,
    /// `system` or `udp`.
    pub source: String,
    pub addresses: Vec<String>,
    pub rtt_ms: u128,
    #[serde(default)]
    pub rtt_us: u128,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DnsConsistency {
    pub host: String,
    pub answers: Vec<ResolverAnswer>,
    /// Resolvers that returned at least one address.
    pub answering_resolvers: usize,
    /// Addresses every answering resolver agreed on.
    pub intersection: Vec<String>,
    pub union: Vec<String>,
    /// Union minus intersection: addresses only some resolvers returned.
    pub divergent: Vec<String>,
    /// True when at least two resolvers answered and all sets are identical.
    pub consistent: bool,
    pub signal: Signal,
}

pub fn validate_hostname(host: &str) -> Result<String, String> {
    let host = host.trim();
    // One trailing root dot is fine; ".." hides an empty label.
    let host = host.strip_suffix('.').unwrap_or(host);
    if host.is_empty() || host.len() > 253 || host.ends_with('.') {
        return Err(format!("dns: invalid hostname {host:?}"));
    }
    if host.parse::<IpAddr>().is_ok() {
        return Err(format!("dns: {host} is an IP literal, not a hostname"));
    }
    if crate::is_invalid_ip_literal(host) {
        return Err(format!(
            "invalid IP literal {host:?}: dotted numeric address is not a valid IPv4 address"
        ));
    }
    // An all-numeric final label is an IP shorthand attempt
    // ("12345", "example.123"), never a hostname TLD.
    if host.rsplit('.').next().map(|t| t.bytes().all(|b| b.is_ascii_digit())).unwrap_or(false) {
        return Err(format!("dns: invalid hostname {host:?} (numeric final label)"));
    }
    for label in host.split('.') {
        if label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || !label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(format!("dns: invalid hostname label {label:?} in {host:?}"));
        }
    }
    Ok(host.to_ascii_lowercase())
}

/// Build a one-question DNS wire query (recursion desired).
pub fn build_query(host: &str, record: RecordType, id: u16) -> Result<Vec<u8>, String> {
    let host = validate_hostname(host)?;
    let mut packet = Vec::with_capacity(64);
    packet.extend_from_slice(&id.to_be_bytes());
    packet.extend_from_slice(&0x0100u16.to_be_bytes());
    packet.extend_from_slice(&1u16.to_be_bytes());
    packet.extend_from_slice(&[0; 6]);
    for label in host.split('.') {
        packet.push(label.len() as u8);
        packet.extend_from_slice(label.as_bytes());
    }
    packet.push(0);
    packet.extend_from_slice(&record.code().to_be_bytes());
    packet.extend_from_slice(&1u16.to_be_bytes()); // IN
    Ok(packet)
}

pub(crate) fn skip_name(data: &[u8], mut pos: usize) -> Result<usize, String> {
    loop {
        let len = *data.get(pos).ok_or("dns: truncated name")? as usize;
        if len == 0 {
            return Ok(pos + 1);
        }
        if len & 0xC0 == 0xC0 {
            // Compression pointer: two bytes, name ends here.
            if pos + 1 >= data.len() {
                return Err("dns: truncated compression pointer".into());
            }
            return Ok(pos + 2);
        }
        if len & 0xC0 != 0 {
            return Err("dns: invalid label type".into());
        }
        pos += 1 + len;
        if pos > data.len() {
            return Err("dns: label overruns packet".into());
        }
    }
}

/// Parse A/AAAA answers from a DNS response, validating the transaction id.
/// Returns (addresses, truncated flag). CNAMEs are skipped; the A/AAAA
/// records that follow them in the answer section are still collected.
pub fn parse_answers(
    data: &[u8],
    expected_id: u16,
    record: RecordType,
) -> Result<(Vec<String>, bool), String> {
    if data.len() < 12 {
        return Err("dns: response shorter than header".into());
    }
    let u16_at = |i: usize| u16::from_be_bytes([data[i], data[i + 1]]);
    if u16_at(0) != expected_id {
        return Err("dns: transaction id mismatch".into());
    }
    let flags = u16_at(2);
    if flags & 0x8000 == 0 {
        return Err("dns: packet is a query, not a response".into());
    }
    let rcode = flags & 0x000F;
    if rcode != 0 {
        return Err(format!("dns: rcode {rcode}"));
    }
    let truncated = flags & 0x0200 != 0;
    let qd = u16_at(4) as usize;
    let an = u16_at(6) as usize;
    let mut pos = 12usize;
    for _ in 0..qd {
        pos = skip_name(data, pos)?;
        pos = pos.checked_add(4).filter(|p| *p <= data.len()).ok_or("dns: truncated question")?;
    }
    let mut addresses = Vec::new();
    for _ in 0..an {
        pos = skip_name(data, pos)?;
        if pos + 10 > data.len() {
            return Err("dns: truncated answer header".into());
        }
        let rtype = u16_at(pos);
        let rclass = u16_at(pos + 2);
        let rdlen = u16_at(pos + 8) as usize;
        let rdata = pos + 10;
        if rdata + rdlen > data.len() {
            return Err("dns: truncated rdata".into());
        }
        if rclass != 1 {
            // Not an IN record: never collect it as one.
            pos = rdata + rdlen;
            continue;
        }
        let rend = rdata + rdlen;
        match (record, rtype, rdlen) {
            (RecordType::A, 1, 4) => addresses.push(format!(
                "{}.{}.{}.{}",
                data[rdata],
                data[rdata + 1],
                data[rdata + 2],
                data[rdata + 3]
            )),
            (RecordType::Aaaa, 28, 16) => {
                let mut octets = [0u8; 16];
                octets.copy_from_slice(&data[rdata..rdata + 16]);
                addresses.push(std::net::Ipv6Addr::from(octets).to_string());
            }
            (RecordType::Txt, 16, _) if rdlen >= 1 => {
                // One or more length-prefixed character-strings, joined.
                let mut text = String::new();
                let mut at = rdata;
                let end = rdata + rdlen;
                while at < end {
                    let n = data[at] as usize;
                    if at + 1 + n > end { return Err("dns: truncated TXT string".into()); }
                    text.push_str(&String::from_utf8_lossy(&data[at + 1..at + 1 + n]));
                    at += 1 + n;
                }
                if !text.is_empty() { addresses.push(text.chars().take(1024).collect()); }
            }
            (RecordType::Mx, 15, _) if rdlen >= 3 => {
                let pref = u16::from_be_bytes([data[rdata], data[rdata + 1]]);
                if name_wire_end(data, rdata + 2, rend)? != rend {
                    return Err("dns: malformed MX rdata".into());
                }
                addresses.push(format!(
                    "{pref} {}", decode_name_bounded(data, rdata + 2, Some(rend))?));
            }
            (RecordType::Cname, 5, _) if rdlen >= 1 => {
                if name_wire_end(data, rdata, rend)? != rend {
                    return Err("dns: malformed CNAME rdata".into());
                }
                addresses.push(decode_name_bounded(data, rdata, Some(rend))?);
            }
            (RecordType::Ns, 2, _) if rdlen >= 1 => {
                if name_wire_end(data, rdata, rend)? != rend {
                    return Err("dns: malformed NS rdata".into());
                }
                addresses.push(decode_name_bounded(data, rdata, Some(rend))?);
            }
            (RecordType::Soa, 6, _) if rdlen >= 22 => {
                let mname = decode_name_bounded(data, rdata, Some(rend))?;
                let at = name_wire_end(data, rdata, rend)?;
                let rname = decode_name_bounded(data, at, Some(rend))?;
                let nums_at = name_wire_end(data, at, rend)?;
                if nums_at + 20 != rend {
                    return Err("dns: truncated SOA numbers".into());
                }
                let num = |i: usize| u32::from_be_bytes([
                    data[nums_at + i * 4], data[nums_at + i * 4 + 1],
                    data[nums_at + i * 4 + 2], data[nums_at + i * 4 + 3]]);
                addresses.push(format!(
                    "{mname} {rname} {} {} {} {} {}",
                    num(0), num(1), num(2), num(3), num(4)));
            }
            (RecordType::Srv, 33, _) if rdlen >= 7 => {
                let u16at = |i: usize| u16::from_be_bytes([data[rdata + i], data[rdata + i + 1]]);
                if name_wire_end(data, rdata + 6, rend)? != rend {
                    return Err("dns: malformed SRV rdata".into());
                }
                addresses.push(format!(
                    "{} {} {} {}",
                    u16at(0), u16at(2), u16at(4),
                    decode_name_bounded(data, rdata + 6, Some(rend))?));
            }
            (RecordType::Caa, 257, _) if rdlen >= 2 => {
                let flags = data[rdata];
                let tag_len = data[rdata + 1] as usize;
                if tag_len == 0 || rdata + 2 + tag_len > rend
                    || !data[rdata + 2..rdata + 2 + tag_len]
                        .iter().all(|b| b.is_ascii_alphanumeric())
                {
                    return Err("dns: malformed CAA tag".into());
                }
                let tag = String::from_utf8_lossy(&data[rdata + 2..rdata + 2 + tag_len]);
                let value = String::from_utf8_lossy(
                    &data[rdata + 2 + tag_len..rdata + rdlen]);
                addresses.push(format!("{flags} {tag} {value}"));
            }
            // The requested type with an impossible rdlen is a
            // malformed answer, not an empty one.
            _ if rtype == record.code() => {
                return Err(format!(
                    "dns: malformed {} rdata (rdlen {rdlen})", record.label()));
            }
            _ => {}
        }
        pos = rdata + rdlen;
    }
    addresses.sort();
    addresses.dedup();
    Ok((addresses, truncated))
}

pub(crate) fn query_id() -> u16 {
    // No RNG dependency: mix time and pid. The id only has to match the
    // response on this socket, it is not a security token.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    ((nanos ^ (std::process::id() << 7)) & 0xFFFF) as u16
}

/// One UDP query to an explicit resolver IP literal (port 53 unless the
/// caller passes `ip:port`, which tests use for local fake resolvers).
pub fn udp_query(
    host: &str,
    resolver: &str,
    record: RecordType,
    timeout: Duration,
) -> ResolverAnswer {
    udp_query_monitored(
        host, resolver, record, timeout, crate::monitor::default_monitor().as_ref(), None,
    )
}

/// [`udp_query`] recording into an explicit monitor: one
/// `dns_udp_query` particle per resolver failure (invalid resolver/
/// hostname, bind/connect/send, recv timeout, malformed/rcode
/// response), and an observed particle for a truncated (TC) answer.
pub fn udp_query_with_monitor(
    host: &str,
    resolver: &str,
    record: RecordType,
    timeout: Duration,
    monitor: &unified_core::bug_monitor::BugMonitor,
) -> ResolverAnswer {
    udp_query_monitored(host, resolver, record, timeout, Some(monitor), None)
}

pub(crate) fn udp_query_monitored(
    host: &str,
    resolver: &str,
    record: RecordType,
    timeout: Duration,
    monitor: Option<&unified_core::bug_monitor::BugMonitor>,
    parent_correlation_id: Option<&str>,
) -> ResolverAnswer {
    let started = Instant::now();
    let resolver_id = format!("udp:{resolver}");
    let record_label = record.label();
    let fail = |error: String| {
        crate::monitor::record_error(
            monitor, parent_correlation_id, "dns_udp_query", Some(host), &error,
            |ev| {
                ev.detail_text("resolver", resolver)
                    .detail_text("record_type", record_label)
                    .detail_int("timeout_ms", timeout.as_millis() as i64)
                    .detail_int("rtt_us", started.elapsed().as_micros() as i64)
            },
        );
        ResolverAnswer {
            resolver_id: resolver_id.clone(),
            source: "udp".into(),
            addresses: Vec::new(),
            rtt_ms: crate::latency_pair(started).0,
            rtt_us: crate::latency_pair(started).1,
            error: Some(error),
        }
    };
    // Accept `ip`, `ip:port` (tests/local resolvers) and bare IPv6.
    let target: std::net::SocketAddr = if let Ok(addr) = resolver.parse::<std::net::SocketAddr>() {
        addr
    } else {
        match resolver.parse::<IpAddr>() {
            Ok(ip) => (ip, 53).into(),
            Err(_) => return fail(format!("resolver {resolver:?} is not an IP literal")),
        }
    };
    let id = query_id();
    let packet = match build_query(host, record, id) {
        Ok(p) => p,
        Err(e) => return fail(e),
    };
    let bind: std::net::SocketAddr = if target.is_ipv6() {
        "[::]:0".parse().unwrap()
    } else {
        "0.0.0.0:0".parse().unwrap()
    };
    let socket = match UdpSocket::bind(bind) {
        Ok(s) => s,
        Err(e) => return fail(format!("bind: {e}")),
    };
    if let Err(e) = socket.set_read_timeout(Some(timeout.clamp(Duration::from_millis(50), Duration::from_secs(10)))) {
        return fail(format!("timeout: {e}"));
    }
    if let Err(e) = socket.connect(target) {
        return fail(format!("connect {target}: {e}"));
    }
    if let Err(e) = socket.send(&packet) {
        return fail(format!("send {target}: {e}"));
    }
    let mut buf = [0u8; 2048];
    // A stray packet (wrong id / a query) must not kill the query:
    // keep waiting for the real response until the deadline.
    let deadline = Instant::now()
        + timeout.clamp(Duration::from_millis(50), Duration::from_secs(10));
    let received = loop {
        let Some(left) = deadline.checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
        else {
            break Err("recv: timed out waiting for matching response".to_string());
        };
        let _ = socket.set_read_timeout(Some(left));
        match socket.recv(&mut buf) {
            Ok(n) => match parse_answers(&buf[..n], id, record) {
                Err(e) if e.contains("transaction id mismatch")
                    || e.contains("packet is a query") =>
                {
                    continue;
                }
                other => break other.map(|parsed| (n, parsed)),
            },
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => break Err(format!("recv {target}: {e}")),
        }
    };
    match received {
        Ok((_n, parsed)) => match Ok::<_, String>(parsed) {
            Ok((addresses, truncated)) => {
                if truncated {
                    let f = crate::monitor::classify_scanner_error(
                        "dns: response truncated (TC bit)",
                    );
                    crate::monitor::record_observed(
                        monitor, parent_correlation_id, "dns_udp_query", Some(host), &f,
                        |ev| {
                            ev.detail_text("resolver", resolver)
                                .detail_text("record_type", record_label)
                                .detail_int("addresses", addresses.len() as i64)
                        },
                    );
                }
                ResolverAnswer {
                    resolver_id,
                    source: "udp".into(),
                    addresses,
                    rtt_ms: crate::latency_pair(started).0,
            rtt_us: crate::latency_pair(started).1,
                    error: truncated.then(|| "response truncated (TC bit); UDP answer may be partial".to_string()),
                }
            }
            Err(e) => fail(e),
        },
        Err(e) => fail(e),
    }
}

fn system_answer(
    host: &str,
    monitor: Option<&unified_core::bug_monitor::BugMonitor>,
    parent_correlation_id: Option<&str>,
) -> ResolverAnswer {
    let started = Instant::now();
    match crate::resolve_monitored(host, monitor, parent_correlation_id, "dns_system_resolver") {
        Ok(mut addresses) => {
            addresses.sort();
            addresses.dedup();
            ResolverAnswer {
                resolver_id: "system".into(),
                source: "system".into(),
                addresses,
                rtt_ms: crate::latency_pair(started).0,
            rtt_us: crate::latency_pair(started).1,
                error: None,
            }
        }
        Err(e) => ResolverAnswer {
            resolver_id: "system".into(),
            source: "system".into(),
            addresses: Vec::new(),
            rtt_ms: crate::latency_pair(started).0,
            rtt_us: crate::latency_pair(started).1,
            error: Some(e),
        },
    }
}

/// Pure set comparison over already-collected answers (mr-scanner
/// DnsConsistencyPlugin semantics).
pub fn analyze_consistency(host: &str, answers: Vec<ResolverAnswer>) -> DnsConsistency {
    // The same resolver listed twice is still one resolver: it
    // cannot corroborate itself into "consistent".
    let mut seen_resolvers = BTreeSet::new();
    let sets: Vec<BTreeSet<&str>> = answers
        .iter()
        .filter(|a| !a.addresses.is_empty())
        .filter(|a| seen_resolvers.insert(a.resolver_id.as_str()))
        .map(|a| a.addresses.iter().map(String::as_str).collect())
        .collect();
    let answering = sets.len();
    let (intersection, union): (BTreeSet<&str>, BTreeSet<&str>) = if sets.is_empty() {
        (BTreeSet::new(), BTreeSet::new())
    } else {
        (
            sets.iter().skip(1).fold(sets[0].clone(), |acc, s| acc.intersection(s).copied().collect()),
            sets.iter().fold(BTreeSet::new(), |acc, s| acc.union(s).copied().collect()),
        )
    };
    let divergent: Vec<String> = union.difference(&intersection).map(|s| s.to_string()).collect();
    let consistent = answering >= 2 && divergent.is_empty();
    // Deviation from mr-scanner, deliberately: the Kotlin plugin emits a
    // MODERATE refute even when only one resolver answered ("consistent
    // across 1 resolvers"). One answer proves nothing about consistency,
    // so here fewer than two answering resolvers abstains.
    let signal = if answering < 2 {
        Signal::abstain(
            "plugin.host.dnsconsistency",
            EvidenceClass::Strong,
            format!("only {answering} resolver(s) answered; consistency unproven"),
        )
    } else if !divergent.is_empty() {
        Signal::new(
            "plugin.host.dnsconsistency",
            SignalPolarity::Supports,
            EvidenceClass::Strong,
            format!(
                "cross-resolver divergence={} across {} resolvers (CDN anycast can also cause this)",
                divergent.len(),
                answering
            ),
        )
    } else {
        Signal::new(
            "plugin.host.dnsconsistency",
            SignalPolarity::Refutes,
            EvidenceClass::Moderate,
            format!("consistent across {answering} resolvers"),
        )
    };
    let intersection: Vec<String> = intersection.into_iter().map(str::to_string).collect();
    let union: Vec<String> = union.into_iter().map(str::to_string).collect();
    DnsConsistency {
        host: host.to_string(),
        answers,
        answering_resolvers: answering,
        intersection,
        union,
        divergent,
        consistent,
        signal,
    }
}

/// Query the system resolver plus `resolvers` (explicit IP literals, capped
/// at [`MAX_RESOLVERS`], at most [`MAX_DNS_CONCURRENCY`] in flight) for A
/// records of `host`, then compare. Only `host` is ever queried.
pub fn dns_consistency(
    host: &str,
    resolvers: &[&str],
    timeout: Duration,
) -> Result<DnsConsistency, String> {
    dns_consistency_monitored(
        host, resolvers, timeout, crate::monitor::default_monitor().as_ref(), None,
    )
}

/// [`dns_consistency`] recording into an explicit monitor.
pub fn dns_consistency_with_monitor(
    host: &str,
    resolvers: &[&str],
    timeout: Duration,
    monitor: &unified_core::bug_monitor::BugMonitor,
) -> Result<DnsConsistency, String> {
    dns_consistency_monitored(host, resolvers, timeout, Some(monitor), None)
}

pub(crate) fn dns_consistency_monitored(
    host: &str,
    resolvers: &[&str],
    timeout: Duration,
    monitor: Option<&unified_core::bug_monitor::BugMonitor>,
    parent_correlation_id: Option<&str>,
) -> Result<DnsConsistency, String> {
    let host = match validate_hostname(host) {
        Ok(h) => h,
        Err(e) => {
            crate::monitor::record_error(
                monitor, parent_correlation_id, "dns_consistency", Some(host), &e, |ev| ev,
            );
            return Err(e);
        }
    };
    if resolvers.len() > MAX_RESOLVERS {
        let e = format!("dns: {} resolvers exceeds cap of {MAX_RESOLVERS}", resolvers.len());
        crate::monitor::record_error(
            monitor, parent_correlation_id, "dns_consistency", Some(&host), &e,
            |ev| ev.detail_int("resolvers", resolvers.len() as i64),
        );
        return Err(e);
    }
    let mut answers = vec![system_answer(&host, monitor, parent_correlation_id)];
    // Query each distinct resolver once ("1.1.1.1" == "1.1.1.1:53").
    let mut seen = BTreeSet::new();
    let resolvers: Vec<&str> = resolvers.iter().copied().filter(|r| {
        let key = if let Ok(addr) = r.parse::<std::net::SocketAddr>() {
            addr.to_string()
        } else if let Ok(ip) = r.parse::<IpAddr>() {
            std::net::SocketAddr::new(ip, 53).to_string()
        } else {
            r.trim().to_ascii_lowercase()
        };
        seen.insert(key)
    }).collect();
    for chunk in resolvers.chunks(MAX_DNS_CONCURRENCY) {
        let chunk_answers: Vec<ResolverAnswer> = std::thread::scope(|s| {
            let handles: Vec<_> = chunk
                .iter()
                .map(|r| {
                    s.spawn(|| {
                        udp_query_monitored(
                            &host, r, RecordType::A, timeout, monitor, parent_correlation_id,
                        )
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        answers.extend(chunk_answers);
    }
    Ok(analyze_consistency(&host, answers))
}

// ---------------------------------------------------------------------------
// Email authentication records (SPF / DMARC), pure analysis + one-resolver
// query. Only the explicitly named host and its _dmarc subdomain are asked.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct EmailAuthAudit {
    pub host: String,
    /// The v=spf1 TXT record, when exactly the record set contains one.
    pub spf_record: Option<String>,
    pub spf_record_count: usize,
    /// Qualifier of the terminal `all` mechanism: "-all"/"~all"/"?all"/"+all".
    pub spf_all: Option<String>,
    pub dmarc_record: Option<String>,
    /// Number of v=DMARC1 TXT records at _dmarc (more than one is
    /// invalid: receivers must ignore DMARC entirely, RFC 7489 6.6.3).
    #[serde(default)]
    pub dmarc_record_count: usize,
    /// DMARC p= policy: none/quarantine/reject.
    pub dmarc_policy: Option<String>,
    /// Resolver errors, kept so "missing" is never claimed on a failed query.
    pub errors: Vec<String>,
    /// True only when both queries actually answered (even if empty).
    pub queries_answered: bool,
}

/// Pure SPF/DMARC analysis over TXT record sets (fixture-testable).
pub fn analyze_email_auth(
    host: &str,
    txt_records: &[String],
    dmarc_records: &[String],
    errors: Vec<String>,
    queries_answered: bool,
) -> EmailAuthAudit {
    // Version token must end at whitespace/end (wave 16): a TXT
    // record "v=spf10 ..." is not SPF and must not suppress the
    // spf-missing finding or be judged as an SPF policy.
    let versioned = |r: &str, version: &str, semicolon_ok: bool| {
        let lower = r.trim().to_ascii_lowercase();
        lower.strip_prefix(version)
            .map(|rest| {
                rest.is_empty()
                    || rest.starts_with([' ', '\t'])
                    || (semicolon_ok && rest.starts_with(';'))
            })
            .unwrap_or(false)
    };
    let spf: Vec<&String> = txt_records.iter()
        .filter(|r| versioned(r, "v=spf1", false))
        .collect();
    let spf_record = spf.first().map(|r| (*r).clone());
    let spf_all = spf_record.as_deref().and_then(|r| {
        r.split_whitespace().find_map(|tok| {
            let t = tok.to_ascii_lowercase();
            ["-all", "~all", "?all", "+all", "all"].contains(&t.as_str())
                .then(|| if t == "all" { "+all".to_string() } else { t })
        })
    });
    let dmarc: Vec<&String> = dmarc_records.iter()
        .filter(|r| versioned(r, "v=dmarc1", true))
        .collect();
    let dmarc_record = dmarc.first().map(|r| (*r).clone());
    let dmarc_policy = dmarc_record.as_deref().and_then(|r| dmarc_tag(r, "p"));
    EmailAuthAudit {
        host: host.to_string(),
        spf_record_count: spf.len(),
        spf_record,
        spf_all,
        dmarc_record_count: dmarc.len(),
        dmarc_record,
        dmarc_policy,
        errors,
        queries_answered,
    }
}

/// Count SPF mechanisms/modifiers that cost a DNS lookup (RFC 7208
/// 4.6.4: more than 10 is a permerror and SPF fails open). `include`,
/// `a`, `mx`, `ptr`, `exists` and the `redirect=` modifier count;
/// `ip4`/`ip6`/`all`/`exp=` do not. Qualifiers (+ - ~ ?) are ignored.
pub fn spf_dns_lookup_count(record: &str) -> usize {
    record.split_whitespace().skip(1).filter(|tok| {
        let t = tok.trim_start_matches(['+', '-', '~', '?']).to_ascii_lowercase();
        let name = t.split([':', '/', '=']).next().unwrap_or("");
        matches!(name, "include" | "a" | "mx" | "ptr" | "exists" | "redirect")
    }).count()
}

/// One DMARC tag value (`p`, `sp`, `pct`, ...), lowercased, when present.
pub fn dmarc_tag(record: &str, tag: &str) -> Option<String> {
    record.split(';').find_map(|part| {
        let (k, v) = part.trim().split_once('=')?;
        k.trim().eq_ignore_ascii_case(tag).then(|| v.trim().to_ascii_lowercase())
    })
}

/// The SPF mechanism authorizing a /0 network, when present (wave 16):
/// `ip4:0.0.0.0/0` / `ip6:::/0` with a pass qualifier (+ or none) lets
/// every host send as the domain, equivalent to +all but easier to
/// miss in review. Deny/softfail/neutral /0 mechanisms do not count.
pub fn spf_broad_sender_mechanism(record: &str) -> Option<String> {
    record.split_whitespace().skip(1).find_map(|tok| {
        let lower = tok.to_ascii_lowercase();
        let (qualifier, mech) = match lower.chars().next() {
            Some(q @ ('+' | '-' | '~' | '?')) => (Some(q), &lower[1..]),
            _ => (None, lower.as_str()),
        };
        if matches!(qualifier, Some('-' | '~' | '?')) {
            return None;
        }
        let (name, rest) = mech.split_once(':')?;
        if !matches!(name, "ip4" | "ip6") {
            return None;
        }
        // Address part must be a real IP and the prefix length zero;
        // "ip4:0.0.0.0/00" is still /0, "ip4:0.0.0.0" alone is /32.
        let (addr, prefix) = rest.split_once('/')?;
        // Family must match the mechanism: ip4:::/0 is not a
        // broad sender, it is an invalid mechanism.
        let family_ok = matches!(
            (name, addr.parse::<std::net::IpAddr>()),
            ("ip4", Ok(std::net::IpAddr::V4(_))) | ("ip6", Ok(std::net::IpAddr::V6(_)))
        );
        if !family_ok {
            return None;
        }
        (prefix.parse::<u32>().ok() == Some(0)).then(|| tok.to_string())
    })
}

/// True when a DMARC `rua` value carries at least one usable
/// reporting URI (wave 16): `mailto:` with an address, optionally
/// followed by the `!size` suffix. Anything else (https:, bare
/// address, empty) receives no aggregate reports.
pub fn dmarc_rua_has_mailto(rua: &str) -> bool {
    rua.split(',').any(|uri| {
        let uri = uri.trim().split('!').next().unwrap_or("").trim();
        uri.to_ascii_lowercase().strip_prefix("mailto:")
            .map(|addr| {
                let addr = addr.trim();
                addr.contains('@')
                    && !addr.starts_with('@')
                    && !addr.ends_with('@')
                    && !addr.chars().any(|c| c.is_whitespace() || c.is_control())
            })
            .unwrap_or(false)
    })
}

/// Query SPF (TXT at host) + DMARC (TXT at _dmarc.host) from ONE explicit
/// resolver IP literal. A failed query is recorded in `errors` and
/// `queries_answered=false` — absence is never claimed from silence.
pub fn audit_email_auth(host: &str, resolver: &str, timeout: Duration) -> EmailAuthAudit {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    let spf = udp_query(&host, resolver, RecordType::Txt, timeout);
    let dmarc = udp_query(&format!("_dmarc.{host}"), resolver, RecordType::Txt, timeout);
    // rcode 3 (NXDOMAIN) is an answer: the record genuinely does not exist.
    let answered = |a: &ResolverAnswer| {
        a.error.as_deref().map(|e| e.contains("rcode 3")).unwrap_or(true)
    };
    let mut errors = Vec::new();
    if let Some(e) = &spf.error { if !e.contains("rcode 3") { errors.push(format!("spf: {e}")); } }
    if let Some(e) = &dmarc.error { if !e.contains("rcode 3") { errors.push(format!("dmarc: {e}")); } }
    analyze_email_auth(&host, &spf.addresses, &dmarc.addresses, errors,
        answered(&spf) && answered(&dmarc))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(id: &str, addrs: &[&str]) -> ResolverAnswer {
        ResolverAnswer {
            resolver_id: id.into(),
            source: "udp".into(),
            addresses: addrs.iter().map(|s| s.to_string()).collect(),
            rtt_ms: 1,
        rtt_us: 1000,
            error: None,
        }
    }

    #[test]
    fn hostname_validation() {
        assert_eq!(validate_hostname("Example.COM.").unwrap(), "example.com");
        assert!(validate_hostname("127.0.0.1").is_err());
        assert!(validate_hostname("-bad.example").is_err());
        assert!(validate_hostname("bad..example").is_err());
        assert!(validate_hostname("").is_err());
    }

    #[test]
    fn consistency_sets_and_signal() {
        let c = analyze_consistency(
            "example.test",
            vec![
                answer("system", &["192.0.2.1", "192.0.2.2"]),
                answer("udp:1.1.1.1", &["192.0.2.1", "192.0.2.2"]),
            ],
        );
        assert!(c.consistent);
        assert_eq!(c.signal.polarity, SignalPolarity::Refutes);

        let c = analyze_consistency(
            "example.test",
            vec![
                answer("system", &["192.0.2.1"]),
                answer("udp:1.1.1.1", &["192.0.2.9"]),
                answer("udp:8.8.8.8", &[]),
            ],
        );
        assert!(!c.consistent);
        assert_eq!(c.divergent, vec!["192.0.2.1", "192.0.2.9"]);
        assert!(c.intersection.is_empty());
        assert_eq!(c.signal.polarity, SignalPolarity::Supports);
        assert_eq!(c.signal.evidence_class, EvidenceClass::Strong);

        let c = analyze_consistency("example.test", vec![answer("system", &[])]);
        assert_eq!(c.signal.polarity, SignalPolarity::Abstain);
    }

    /// Build a response echoing the query question, with A answers behind a
    /// compression pointer, like a real resolver.
    fn fake_response(query: &[u8], ips: &[[u8; 4]]) -> Vec<u8> {
        let mut resp = Vec::new();
        resp.extend_from_slice(&query[0..2]);
        resp.extend_from_slice(&0x8180u16.to_be_bytes());
        resp.extend_from_slice(&1u16.to_be_bytes());
        resp.extend_from_slice(&(ips.len() as u16).to_be_bytes());
        resp.extend_from_slice(&[0; 4]);
        resp.extend_from_slice(&query[12..]); // question
        for ip in ips {
            resp.extend_from_slice(&[0xC0, 0x0C]);
            resp.extend_from_slice(&1u16.to_be_bytes());
            resp.extend_from_slice(&1u16.to_be_bytes());
            resp.extend_from_slice(&300u32.to_be_bytes());
            resp.extend_from_slice(&4u16.to_be_bytes());
            resp.extend_from_slice(ip);
        }
        resp
    }

    #[test]
    fn wire_parse_and_id_validation() {
        let query = build_query("example.test", RecordType::A, 0x1234).unwrap();
        let resp = fake_response(&query, &[[192, 0, 2, 1], [192, 0, 2, 2]]);
        let (addrs, truncated) = parse_answers(&resp, 0x1234, RecordType::A).unwrap();
        assert_eq!(addrs, vec!["192.0.2.1", "192.0.2.2"]);
        assert!(!truncated);
        assert!(parse_answers(&resp, 0x9999, RecordType::A).is_err());
        assert!(parse_answers(&resp[..8], 0x1234, RecordType::A).is_err());
    }

    #[test]
    fn udp_query_against_local_fake_resolver() {
        // Some sandboxes forbid UDP send entirely (even on localhost,
        // EPERM). Probe first and skip honestly there; the wire build/parse
        // is covered by wire_parse_and_id_validation regardless.
        let probe = UdpSocket::bind("127.0.0.1:0").unwrap();
        if let Err(e) = probe.send_to(b"probe", "127.0.0.1:9") {
            eprintln!("skipping UDP fake-resolver test: UDP send unavailable ({e})");
            return;
        }
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = server.local_addr().unwrap().to_string();
        std::thread::spawn(move || {
            let mut buf = [0u8; 512];
            if let Ok((n, peer)) = server.recv_from(&mut buf) {
                let resp = fake_response(&buf[..n], &[[203, 0, 113, 7]]);
                let _ = server.send_to(&resp, peer);
            }
        });
        let answer = udp_query("example.test", &addr, RecordType::A, Duration::from_secs(2));
        assert_eq!(answer.addresses, vec!["203.0.113.7"], "error: {:?}", answer.error);
        assert!(answer.error.is_none());
    }

    #[test]
    fn resolver_must_be_ip_literal_and_capped() {
        let answer = udp_query("example.test", "dns.example", RecordType::A, Duration::from_millis(100));
        assert!(answer.error.is_some());
        let many: Vec<&str> = vec!["1.1.1.1"; MAX_RESOLVERS + 1];
        assert!(dns_consistency("example.test", &many, Duration::from_millis(100)).is_err());
    }

    #[test]
    fn monitor_records_udp_timeout_and_invalid_resolver() {
        use crate::monitor::test_support::{find, read_events, temp_monitor};
        let (monitor, path) = temp_monitor("dns-timeout");
        // Invalid resolver: exact config cause, no network needed.
        let answer = udp_query_with_monitor(
            "example.test", "dns.example", RecordType::A, Duration::from_millis(100), &monitor,
        );
        assert!(answer.error.is_some());
        // Silent resolver: bound UDP socket that never replies ->
        // recv timeout particle (skip honestly if UDP is unavailable).
        let probe = UdpSocket::bind("127.0.0.1:0").unwrap();
        if probe.send_to(b"probe", "127.0.0.1:9").is_ok() {
            let silent = UdpSocket::bind("127.0.0.1:0").unwrap();
            let addr = silent.local_addr().unwrap().to_string();
            let answer = udp_query_with_monitor(
                "example.test", &addr, RecordType::A, Duration::from_millis(150), &monitor,
            );
            assert!(answer.error.is_some(), "{answer:?}");
            let events = read_events(&path);
            let timeouts: Vec<_> = events.iter()
                .filter(|e| e["cause"]["code"] == "SCANNER_CONNECT_TIMEOUT").collect();
            assert_eq!(timeouts.len(), 1, "{events:?}");
            assert_eq!(timeouts[0]["operation"], "dns_udp_query");
            assert_eq!(timeouts[0]["outcome"], "timeout");
            assert_eq!(timeouts[0]["site"], "example.test");
            assert!(timeouts[0]["next_step"]["fa"].is_null() || timeouts[0]["next_step"]["fa"] == timeouts[0]["next_step"]["en"], "next step English-only");
        }
        let events = read_events(&path);
        let e = find(&events, "dns_udp_query");
        assert_eq!(e["cause"]["code"], "SCANNER_BAD_ADDRESS_INVALID");
        let _ = std::fs::remove_file(&path);
    }
    #[test]
    fn txt_mx_cname_parse_and_email_auth() {
        // Hand-built response: qd=1 an=1, answer name = pointer to question.
        let build = |rtype: u16, rdata: &[u8]| -> Vec<u8> {
            let mut pkt = Vec::new();
            pkt.extend_from_slice(&7u16.to_be_bytes());      // id
            pkt.extend_from_slice(&0x8180u16.to_be_bytes()); // response, no error
            pkt.extend_from_slice(&1u16.to_be_bytes());      // qd
            pkt.extend_from_slice(&1u16.to_be_bytes());      // an
            pkt.extend_from_slice(&[0, 0, 0, 0]);
            pkt.extend_from_slice(&[7]); pkt.extend_from_slice(b"example");
            pkt.extend_from_slice(&[4]); pkt.extend_from_slice(b"test");
            pkt.push(0);
            pkt.extend_from_slice(&rtype.to_be_bytes());
            pkt.extend_from_slice(&1u16.to_be_bytes());
            pkt.extend_from_slice(&[0xC0, 0x0C]);           // name pointer
            pkt.extend_from_slice(&rtype.to_be_bytes());
            pkt.extend_from_slice(&1u16.to_be_bytes());
            pkt.extend_from_slice(&300u32.to_be_bytes());
            pkt.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
            pkt.extend_from_slice(rdata);
            pkt
        };
        let txt = b"v=spf1 -all";
        let mut rdata = vec![txt.len() as u8]; rdata.extend_from_slice(txt);
        let (vals, _) = parse_answers(&build(16, &rdata), 7, RecordType::Txt).unwrap();
        assert_eq!(vals, vec!["v=spf1 -all".to_string()]);
        let mut mx = vec![0u8, 10, 4]; mx.extend_from_slice(b"mail");
        mx.extend_from_slice(&[0xC0, 0x0C]);
        let (vals, _) = parse_answers(&build(15, &mx), 7, RecordType::Mx).unwrap();
        assert_eq!(vals, vec!["10 mail.example.test".to_string()]);
        let mut cn = vec![5]; cn.extend_from_slice(b"alias");
        cn.extend_from_slice(&[0xC0, 0x0C]);
        let (vals, _) = parse_answers(&build(5, &cn), 7, RecordType::Cname).unwrap();
        assert_eq!(vals, vec!["alias.example.test".to_string()]);
        // Compression loop is rejected, not hung.
        let looped = build(5, &[0xC0, 0x0C]);
        let mut bad = looped.clone();
        let n = bad.len();
        bad[n - 1] = (n - 2) as u8; // point at itself-ish region
        let _ = parse_answers(&bad, 7, RecordType::Cname); // must return, any verdict
        let auth = analyze_email_auth("example.test",
            &["v=spf1 include:_spf.example.test -all".into()],
            &["v=DMARC1; p=reject; rua=mailto:dmarc@example.test".into()], vec![], true);
        assert_eq!(auth.spf_all.as_deref(), Some("-all"));
        assert_eq!(auth.dmarc_policy.as_deref(), Some("reject"));
        assert_eq!(RecordType::Txt.label(), "TXT");
        // Query building for _dmarc works (underscore label).
        assert!(build_query("_dmarc.example.test", RecordType::Txt, 1).is_ok());
    }

    #[test]
    fn wave11_spf_dmarc_helpers_and_malformed_packets() {
        assert_eq!(spf_dns_lookup_count("v=spf1 ip4:192.0.2.0/24 -all"), 0);
        assert_eq!(spf_dns_lookup_count(
            "v=spf1 include:a.example ~include:b.example a mx ptr exists:c.example \
             redirect=d.example exp=e.example -all"), 7);
        assert_eq!(dmarc_tag("v=DMARC1; p=reject; pct=50; sp=none", "pct").as_deref(),
            Some("50"));
        assert_eq!(dmarc_tag("v=DMARC1; p=reject", "sp"), None);
        // Absurd answer count with a short packet: error, no hang/alloc.
        let mut pkt = build_query("example.test", RecordType::A, 9).unwrap();
        pkt[2] = 0x81; pkt[3] = 0x80; // response flags
        pkt[6] = 0xFF; pkt[7] = 0xFF; // an = 65535
        assert!(parse_answers(&pkt, 9, RecordType::A).is_err());
        // Compression pointer loop: CNAME rdata points at itself.
        let mut pkt = build_query("example.test", RecordType::Cname, 9).unwrap();
        pkt[2] = 0x81; pkt[3] = 0x80;
        pkt[6] = 0; pkt[7] = 1;
        pkt.extend_from_slice(&[0xC0, 0x0C]); // answer name -> question
        pkt.extend_from_slice(&[0, 5, 0, 1, 0, 0, 1, 44, 0, 2]); // CNAME, rdlen 2
        let rdata_at = pkt.len();
        pkt.extend_from_slice(&[0xC0 | ((rdata_at >> 8) as u8), rdata_at as u8]);
        assert!(parse_answers(&pkt, 9, RecordType::Cname).is_err());
        // Truncated rdata.
        let mut pkt = build_query("example.test", RecordType::Txt, 9).unwrap();
        pkt[2] = 0x81; pkt[3] = 0x80;
        pkt[6] = 0; pkt[7] = 1;
        pkt.extend_from_slice(&[0xC0, 0x0C, 0, 16, 0, 1, 0, 0, 1, 44, 0, 50, 5, b'a']);
        assert!(parse_answers(&pkt, 9, RecordType::Txt).is_err());
    }


    #[test]
    fn wave16_spf_broad_sender_and_dmarc_rua() {
        assert_eq!(spf_broad_sender_mechanism("v=spf1 ip4:0.0.0.0/0 -all").as_deref(),
            Some("ip4:0.0.0.0/0"));
        assert!(spf_broad_sender_mechanism("v=spf1 +ip6:::/0 -all").is_some());
        // Deny/softfail /0, host routes and normal networks are clean.
        for record in ["v=spf1 -ip4:0.0.0.0/0 -all", "v=spf1 ~ip4:0.0.0.0/0 -all",
                       "v=spf1 ip4:0.0.0.0 -all", "v=spf1 ip4:93.184.216.0/24 -all",
                       "v=spf1 ip4:not-an-ip/0 -all"] {
            assert!(spf_broad_sender_mechanism(record).is_none(), "{record}");
        }
        assert!(dmarc_rua_has_mailto("mailto:dmarc@example.test"));
        assert!(dmarc_rua_has_mailto("mailto:dmarc@example.test!10m"));
        assert!(dmarc_rua_has_mailto("https://example.test/x, mailto:d@example.test"));
        for rua in ["https://example.test/x", "dmarc@example.test", "mailto:",
                    "mailto:@example.test", ""] {
            assert!(!dmarc_rua_has_mailto(rua), "{rua}");
        }
    }
}
