//! Continuous watching of the user's OWN hosts (research backlog #2/#3,
//! `docs/research/news-scanner-patterns.md` §3.2/§3.4): TLS certificate
//! expiry + issuer/SAN change watch, and uptime monitors (HTTP status +
//! keyword, TCP connect, DNS answer) with heartbeat history (JSONL) and
//! flap suppression.
//!
//! Guardrails: only explicitly named targets the user owns/authorizes,
//! capped target count, polite minimum interval, one bounded request per
//! check, no credential guessing, no exploitation. Alerts are English
//! values the caller can render/send; confirmed transitions and
//! certificate alerts also record one particle each into the unified bug
//! monitor. Individual failed heartbeats are NOT monitor events — only
//! the flap-suppressed state transition is, so a flapping host cannot
//! flood the bug file.
//!
//! Honest limits: this crate has no TLS client stack (see [`crate::tls`]),
//! so the HTTP keyword check is plain HTTP only; watch an HTTPS site with
//! the TCP check plus the certificate watch. Certificate inspection
//! reuses the existing std-only TLS parser and never verifies the chain
//! of trust (`chain_trust_verified` stays false there).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use unified_core::bug_monitor::{BugMonitor, CauseCategory, NextStep, Outcome};

use crate::dns::RecordType;
use crate::timeutil::{now_unix, unix_to_iso8601};
use crate::tls::{cert_validity, CertValidity, CertificateInfo, TlsInspection};

/// Hard cap on watched targets per run (own-network list, not a scan).
pub const MAX_WATCH_TARGETS: usize = 64;
/// Minimum polite interval between scheduled runs of one target.
pub const MIN_INTERVAL_SECS: u64 = 30;
/// Expiry alert thresholds in days, strictest last.
pub const EXPIRY_THRESHOLDS_DAYS: [i64; 3] = [30, 14, 3];
/// Hard cap on heartbeat lines returned by one history read.
pub const MAX_HISTORY_LINES: usize = 10_000;
/// Hard cap on bytes read for one HTTP keyword check.
pub const MAX_WATCH_HTTP_BYTES: usize = 262_144;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AlertSeverity {
    Info,
    Warning,
    Critical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WatchAlertKind {
    CertExpiring,
    CertExpired,
    CertNotYetValid,
    CertIssuerChanged,
    CertSanChanged,
    CertRenewed,
    CertSelfSignedAppeared,
    CertHostnameMismatch,
    CertCheckFailed,
    UptimeDown,
    UptimeRecovered,
}

/// One watch alert. `code` is the stable monitor cause code; `en` is
/// the English message, ready to show or send as-is. (Old persisted
/// alerts carrying a legacy `fa` field still deserialize: unknown
/// fields are ignored, and new alerts never emit it.)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WatchAlert {
    pub kind: WatchAlertKind,
    pub severity: AlertSeverity,
    pub code: String,
    /// Host or target name the alert is about.
    pub target: String,
    pub en: String,
    pub at_unix: i64,
    /// Expiry threshold (30/14/3/0) for certificate expiry alerts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threshold_days: Option<i64>,
    /// Days remaining at alert time, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub days_remaining: Option<i64>,
}

impl WatchAlert {
    fn new(
        kind: WatchAlertKind,
        severity: AlertSeverity,
        code: &str,
        target: &str,
        en: String,
        at_unix: i64,
    ) -> Self {
        WatchAlert {
            kind,
            severity,
            code: code.to_string(),
            target: target.to_string(),
            en,
            at_unix,
            threshold_days: None,
            days_remaining: None,
        }
    }

    /// Render one alert line (English product surface).
    pub fn render(&self) -> String {
        format!("[{}] {}", severity_label_en(self.severity), self.en)
    }
}

fn severity_label_en(s: AlertSeverity) -> &'static str {
    match s {
        AlertSeverity::Info => "info",
        AlertSeverity::Warning => "warning",
        AlertSeverity::Critical => "critical",
    }
}

// ---------------------------------------------------------------------------
// Certificate watch
// ---------------------------------------------------------------------------

/// Persistable snapshot of the leaf certificate a host presented.
/// Built from the existing TLS parser's [`CertificateInfo`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CertSnapshot {
    pub host: String,
    pub port: u16,
    pub subject_cn: Option<String>,
    pub issuer_cn: Option<String>,
    pub issuer_org: Option<String>,
    pub serial_hex: String,
    pub san_dns: Vec<String>,
    pub san_ips: Vec<String>,
    pub not_before_unix: i64,
    pub not_after_unix: i64,
    pub self_signed: bool,
    pub hostname_matches: bool,
    pub checked_at_unix: i64,
}

impl CertSnapshot {
    pub fn from_certificate(
        host: &str,
        port: u16,
        cert: &CertificateInfo,
        hostname_matches: bool,
        checked_at_unix: i64,
    ) -> Self {
        let mut san_dns = cert.san_dns.clone();
        san_dns.sort();
        san_dns.dedup();
        let mut san_ips = cert.san_ips.clone();
        san_ips.sort();
        san_ips.dedup();
        CertSnapshot {
            host: host.to_string(),
            port,
            subject_cn: cert.subject_cn.clone(),
            issuer_cn: cert.issuer_cn.clone(),
            issuer_org: cert.issuer_org.clone(),
            serial_hex: cert.serial_hex.clone(),
            san_dns,
            san_ips,
            not_before_unix: cert.not_before_unix,
            not_after_unix: cert.not_after_unix,
            self_signed: cert.self_signed,
            hostname_matches,
            checked_at_unix,
        }
    }

    /// `None` when the inspection got no parseable certificate.
    pub fn from_inspection(inspection: &TlsInspection, checked_at_unix: i64) -> Option<Self> {
        let cert = inspection.certificate.as_ref()?;
        Some(Self::from_certificate(
            &inspection.host,
            inspection.port,
            cert,
            inspection.hostname_matches.unwrap_or(false),
            checked_at_unix,
        ))
    }

    pub fn days_remaining(&self, now: i64) -> i64 {
        (self.not_after_unix - now).div_euclid(86_400)
    }

    fn issuer_label(&self) -> String {
        match (&self.issuer_cn, &self.issuer_org) {
            (Some(cn), Some(org)) if cn != org => format!("{cn} ({org})"),
            (Some(cn), _) => cn.clone(),
            (None, Some(org)) => org.clone(),
            (None, None) => "(unknown issuer)".to_string(),
        }
    }
}

/// Strictest expiry threshold crossed at `days_remaining`, if any:
/// `Some(3)` at ≤3 days, `Some(14)` at ≤14, `Some(30)` at ≤30.
pub fn expiry_threshold(days_remaining: i64) -> Option<i64> {
    EXPIRY_THRESHOLDS_DAYS
        .iter()
        .copied()
        .filter(|t| days_remaining <= *t)
        .min()
}

fn expiry_alert(snapshot: &CertSnapshot, now: i64) -> Option<WatchAlert> {
    let days = snapshot.days_remaining(now);
    let host = &snapshot.host;
    if now < snapshot.not_before_unix {
        let mut a = WatchAlert::new(
            WatchAlertKind::CertNotYetValid,
            AlertSeverity::Critical,
            "SCANNER_TLS_CERT_NOT_YET_VALID",
            host,
            format!(
                "TLS certificate for {host} is not valid yet (from {}); check the server clock and certificate start date.",
                unix_to_iso8601(snapshot.not_before_unix)
            ),
            now,
        );
        a.days_remaining = Some(days);
        return Some(a);
    }
    if now > snapshot.not_after_unix {
        let mut a = WatchAlert::new(
            WatchAlertKind::CertExpired,
            AlertSeverity::Critical,
            "SCANNER_TLS_CERT_EXPIRED",
            host,
            format!(
                "TLS certificate for {host} has expired ({}, {} days ago); renew it now.",
                unix_to_iso8601(snapshot.not_after_unix),
                -days
            ),
            now,
        );
        a.threshold_days = Some(0);
        a.days_remaining = Some(days);
        return Some(a);
    }
    let threshold = expiry_threshold(days)?;
    let severity = if threshold <= 3 {
        AlertSeverity::Critical
    } else {
        AlertSeverity::Warning
    };
    let mut a = WatchAlert::new(
        WatchAlertKind::CertExpiring,
        severity,
        &format!("SCANNER_TLS_CERT_EXPIRING_{threshold}D"),
        host,
        format!(
            "TLS certificate for {host} expires in {days} days ({}); start the renewal.",
            unix_to_iso8601(snapshot.not_after_unix)
        ),
        now,
    );
    a.threshold_days = Some(threshold);
    a.days_remaining = Some(days);
    Some(a)
}

/// Change alerts between two snapshots of the same host (pure). The
/// first sighting (`prev == None`) is a baseline: no change alerts, but
/// a hostname mismatch is always reported. Expiry is handled separately
/// by [`CertWatchState`] so each threshold alerts once, not every run.
pub fn cert_change_alerts(
    prev: Option<&CertSnapshot>,
    cur: &CertSnapshot,
    now: i64,
) -> Vec<WatchAlert> {
    let mut alerts = Vec::new();
    let host = &cur.host;
    if !cur.hostname_matches && prev.map(|p| p.hostname_matches).unwrap_or(true) {
        alerts.push(WatchAlert::new(
            WatchAlertKind::CertHostnameMismatch,
            AlertSeverity::Critical,
            "SCANNER_TLS_CERT_HOSTNAME_MISMATCH",
            host,
            format!(
                "The current TLS certificate does not cover {host} (name not in SANs); install a certificate for this name."
            ),
            now,
        ));
    }
    let Some(prev) = prev else { return alerts };
    if prev.issuer_cn != cur.issuer_cn || prev.issuer_org != cur.issuer_org {
        alerts.push(WatchAlert::new(
            WatchAlertKind::CertIssuerChanged,
            AlertSeverity::Warning,
            "SCANNER_TLS_CERT_ISSUER_CHANGED",
            host,
            format!(
                "Certificate issuer for {host} changed: {} -> {}; if you did not renew it yourself, investigate.",
                prev.issuer_label(),
                cur.issuer_label()
            ),
            now,
        ));
    }
    if prev.san_dns != cur.san_dns || prev.san_ips != cur.san_ips {
        let added: Vec<&str> = cur
            .san_dns
            .iter()
            .chain(cur.san_ips.iter())
            .filter(|s| !prev.san_dns.contains(s) && !prev.san_ips.contains(s))
            .map(String::as_str)
            .collect();
        let removed: Vec<&str> = prev
            .san_dns
            .iter()
            .chain(prev.san_ips.iter())
            .filter(|s| !cur.san_dns.contains(s) && !cur.san_ips.contains(s))
            .map(String::as_str)
            .collect();
        alerts.push(WatchAlert::new(
            WatchAlertKind::CertSanChanged,
            AlertSeverity::Warning,
            "SCANNER_TLS_CERT_SAN_CHANGED",
            host,
            format!(
                "Certificate SANs for {host} changed; added: [{}], removed: [{}]. If you did not change this, investigate.",
                added.join(", "),
                removed.join(", ")
            ),
            now,
        ));
    }
    if cur.self_signed && !prev.self_signed {
        alerts.push(WatchAlert::new(
            WatchAlertKind::CertSelfSignedAppeared,
            AlertSeverity::Warning,
            "SCANNER_TLS_CERT_SELF_SIGNED_APPEARED",
            host,
            format!(
                "The certificate for {host} is now self-signed (previously CA-issued); if you did not install it, investigate."
            ),
            now,
        ));
    }
    // Serial-only change with same issuer/SANs = ordinary renewal.
    if prev.serial_hex != cur.serial_hex
        && prev.issuer_cn == cur.issuer_cn
        && prev.issuer_org == cur.issuer_org
        && prev.san_dns == cur.san_dns
        && prev.san_ips == cur.san_ips
    {
        alerts.push(WatchAlert::new(
            WatchAlertKind::CertRenewed,
            AlertSeverity::Info,
            "SCANNER_TLS_CERT_RENEWED",
            host,
            format!(
                "Certificate for {host} was renewed; new expiry {} ({} days).",
                unix_to_iso8601(cur.not_after_unix),
                cur.days_remaining(now)
            ),
            now,
        ));
    }
    alerts
}

/// Stateful certificate watcher for one host: remembers the last
/// snapshot and which expiry threshold already alerted, so 30/14/3-day
/// alerts fire once per crossing (and again after a renewal that is
/// itself close to expiry), never on every scheduled run.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CertWatchState {
    pub snapshot: Option<CertSnapshot>,
    /// Strictest threshold already alerted (30/14/3, 0 = expired).
    pub alerted_threshold: Option<i64>,
    /// Serial already alerted as not-yet-valid.
    pub alerted_not_yet_valid_serial: Option<String>,
}

impl CertWatchState {
    /// Feed one fresh snapshot; returns the alerts to send now.
    pub fn observe(&mut self, cur: CertSnapshot, now: i64) -> Vec<WatchAlert> {
        let mut alerts = cert_change_alerts(self.snapshot.as_ref(), &cur, now);
        let renewed = self
            .snapshot
            .as_ref()
            .map(|p| p.serial_hex != cur.serial_hex)
            .unwrap_or(false);
        if renewed {
            self.alerted_threshold = None;
            self.alerted_not_yet_valid_serial = None;
        }
        if let Some(alert) = expiry_alert(&cur, now) {
            let fire = match alert.kind {
                WatchAlertKind::CertNotYetValid => {
                    self.alerted_not_yet_valid_serial.as_deref() != Some(cur.serial_hex.as_str())
                }
                _ => {
                    let threshold = alert.threshold_days.unwrap_or(0);
                    self.alerted_threshold.map(|t| threshold < t).unwrap_or(true)
                }
            };
            if fire {
                match alert.kind {
                    WatchAlertKind::CertNotYetValid => {
                        self.alerted_not_yet_valid_serial = Some(cur.serial_hex.clone());
                    }
                    _ => self.alerted_threshold = alert.threshold_days,
                }
                alerts.push(alert);
            }
        } else if cur.days_remaining(now) > 30 {
            // Comfortably valid again: re-arm all thresholds.
            self.alerted_threshold = None;
            self.alerted_not_yet_valid_serial = None;
        }
        self.snapshot = Some(cur);
        alerts
    }
}

// ---------------------------------------------------------------------------
// Uptime monitors
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum DnsRecordKind {
    A,
    Aaaa,
}

impl DnsRecordKind {
    fn record_type(self) -> RecordType {
        match self {
            DnsRecordKind::A => RecordType::A,
            DnsRecordKind::Aaaa => RecordType::Aaaa,
        }
    }
    fn label(self) -> &'static str {
        match self {
            DnsRecordKind::A => "A",
            DnsRecordKind::Aaaa => "AAAA",
        }
    }
}

/// What a DNS check expects. `Equals` is exact set equality (hijack /
/// accidental-edit detection); `Contains` only requires the listed
/// addresses to be present (CDN-friendly).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "mode", content = "addresses")]
pub enum DnsExpectation {
    Any,
    Equals(Vec<String>),
    Contains(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum TargetKind {
    /// Plain HTTP GET of `path`; up when the status is expected and the
    /// keyword (when set) appears in the bounded body. Redirects are
    /// recorded as their status, never followed.
    Http {
        host: String,
        port: u16,
        path: String,
        /// Empty = accept 200..=399.
        expected_statuses: Vec<u16>,
        keyword: Option<String>,
    },
    /// TCP connect only; no banner read, no payload.
    Tcp { host: String, port: u16 },
    /// DNS answer check. `resolver: None` uses the system resolver;
    /// `Some(ip)` queries that explicit resolver (IP literal, optional
    /// `:port` for a local resolver).
    Dns {
        host: String,
        record: DnsRecordKind,
        expectation: DnsExpectation,
        resolver: Option<String>,
    },
}

impl TargetKind {
    pub fn host(&self) -> &str {
        match self {
            TargetKind::Http { host, .. }
            | TargetKind::Tcp { host, .. }
            | TargetKind::Dns { host, .. } => host,
        }
    }
    pub fn label(&self) -> &'static str {
        match self {
            TargetKind::Http { .. } => "http",
            TargetKind::Tcp { .. } => "tcp",
            TargetKind::Dns { .. } => "dns",
        }
    }
}

/// One uptime monitor definition (own host only).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UptimeTarget {
    pub name: String,
    pub kind: TargetKind,
    pub timeout_ms: u64,
    /// Immediate retries inside one check before it counts as failed.
    pub attempts: u32,
    /// Consecutive failed checks before a Down alert (flap suppression).
    pub failure_threshold: u32,
    /// Consecutive successful checks before a Recovered alert.
    pub success_threshold: u32,
    /// Scheduling hint for the caller; validated polite, not enforced here.
    pub interval_secs: u64,
    /// Maintenance windows `(start_unix, end_unix)`; checks are skipped
    /// (no heartbeat, no alert, state untouched) inside them.
    pub maintenance_windows: Vec<(i64, i64)>,
}

impl UptimeTarget {
    fn base(name: &str, kind: TargetKind) -> Self {
        UptimeTarget {
            name: name.to_string(),
            kind,
            timeout_ms: 5_000,
            attempts: 1,
            failure_threshold: 3,
            success_threshold: 1,
            interval_secs: 60,
            maintenance_windows: Vec::new(),
        }
    }

    pub fn http(name: &str, host: &str, port: u16, path: &str, keyword: Option<&str>) -> Self {
        Self::base(
            name,
            TargetKind::Http {
                host: host.to_string(),
                port,
                path: path.to_string(),
                expected_statuses: Vec::new(),
                keyword: keyword.map(str::to_string),
            },
        )
    }

    pub fn tcp(name: &str, host: &str, port: u16) -> Self {
        Self::base(name, TargetKind::Tcp { host: host.to_string(), port })
    }

    pub fn dns(name: &str, host: &str, expectation: DnsExpectation) -> Self {
        Self::base(
            name,
            TargetKind::Dns {
                host: host.to_string(),
                record: DnsRecordKind::A,
                expectation,
                resolver: None,
            },
        )
    }

    pub fn validate(&self) -> Result<(), String> {
        let bad = |msg: &str| Err(format!("watch target {:?}: {msg}", self.name));
        if self.name.trim().is_empty() || self.name.len() > 64 {
            return bad("name must be 1..=64 chars");
        }
        let host = self.kind.host();
        if host.trim().is_empty()
            || host.len() > 253
            || host.contains(char::is_whitespace)
            || host.contains("://")
        {
            return bad("host must be a bare hostname/IP, no scheme or spaces");
        }
        match &self.kind {
            TargetKind::Http { port, path, keyword, expected_statuses, .. } => {
                if *port == 0 {
                    return bad("port must not be 0");
                }
                if !path.starts_with('/')
                    || path.len() > 512
                    || path.contains(char::is_whitespace)
                    || path.contains('\r')
                    || path.contains('\n')
                {
                    return bad("path must start with / and contain no spaces/CRLF");
                }
                if let Some(k) = keyword {
                    if k.is_empty() || k.len() > 256 || k.contains('\r') || k.contains('\n') {
                        return bad("keyword must be 1..=256 chars, no CRLF");
                    }
                }
                if expected_statuses.len() > 16
                    || expected_statuses.iter().any(|s| !(100..=599).contains(s))
                {
                    return bad("expected_statuses must be <=16 codes in 100..=599");
                }
            }
            TargetKind::Tcp { port, .. } => {
                if *port == 0 {
                    return bad("port must not be 0");
                }
            }
            TargetKind::Dns { expectation, resolver, .. } => {
                let addresses = match expectation {
                    DnsExpectation::Any => &[][..],
                    DnsExpectation::Equals(a) | DnsExpectation::Contains(a) => &a[..],
                };
                if addresses.len() > 32
                    || addresses.iter().any(|a| a.parse::<std::net::IpAddr>().is_err())
                {
                    return bad("expected DNS addresses must be <=32 IP literals");
                }
                if let Some(r) = resolver {
                    let ok = r.parse::<std::net::SocketAddr>().is_ok()
                        || r.parse::<std::net::IpAddr>().is_ok();
                    if !ok {
                        return bad("resolver must be an IP literal (optional :port)");
                    }
                }
            }
        }
        if !(1..=5).contains(&self.attempts) {
            return bad("attempts must be 1..=5");
        }
        if !(1..=10).contains(&self.failure_threshold)
            || !(1..=10).contains(&self.success_threshold)
        {
            return bad("flap thresholds must be 1..=10");
        }
        if self.interval_secs < MIN_INTERVAL_SECS {
            return bad("interval_secs below polite minimum");
        }
        if self.maintenance_windows.len() > 32
            || self.maintenance_windows.iter().any(|(s, e)| s >= e)
        {
            return bad("maintenance windows must be <=32 with start < end");
        }
        Ok(())
    }

    pub fn in_maintenance(&self, now: i64) -> bool {
        self.maintenance_windows.iter().any(|(s, e)| now >= *s && now < *e)
    }

    fn timeout(&self) -> Duration {
        Duration::from_millis(self.timeout_ms.clamp(100, 15_000))
    }
}

/// One recorded check result (one JSONL line in the history file).
/// `detail` is a short safe reason — never a response body or banner.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Heartbeat {
    pub target: String,
    pub kind: String,
    pub at_unix: i64,
    pub up: bool,
    pub latency_ms: u128,
    pub status: Option<u16>,
    pub detail: String,
    pub attempts: u32,
}

fn heartbeat(
    target: &UptimeTarget,
    now: i64,
    up: bool,
    started: Instant,
    status: Option<u16>,
    detail: String,
    attempts: u32,
) -> Heartbeat {
    Heartbeat {
        target: target.name.clone(),
        kind: target.kind.label().to_string(),
        at_unix: now,
        up,
        latency_ms: started.elapsed().as_millis(),
        status,
        detail,
        attempts,
    }
}

/// How one probed address answered, for merging the per-address
/// results of one check into its single heartbeat (schema
/// unchanged). Rank order for the representative failure: an HTTP
/// answer (even a failing one) is the most concrete evidence,
/// filtered/timeout dominates a refused/closed answer (the
/// filtered path may still hide a listener, so reporting plain
/// closed would overclaim), and a success on any address wins
/// outright over every failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum AddrOutcome {
    Closed,
    Filtered,
    Answered,
    Up,
}

fn connect_outcome(err: &std::io::Error) -> AddrOutcome {
    if unified_core::net::classify_io_error(err)
        == unified_core::net::NetErrorClass::Refused
    {
        AddrOutcome::Closed
    } else {
        AddrOutcome::Filtered
    }
}

/// Merge per-address heartbeats into one. The first up address
/// wins; otherwise every probed address is named in `detail`
/// (highest-ranked failure first, so filtered/timeout is never
/// hidden behind a closed answer) and the representative
/// status comes from the highest-ranked failure. A
/// single-address result is returned exactly as probed.
fn merge_addr_heartbeats(
    target: &UptimeTarget,
    now: i64,
    started: Instant,
    attempts: u32,
    mut results: Vec<(std::net::SocketAddr, Heartbeat, AddrOutcome)>,
) -> Heartbeat {
    if results.is_empty() {
        return heartbeat(target, now, false, started, None, "dns: no addresses".into(), attempts);
    }
    if results.len() == 1 {
        return results.into_iter().next().unwrap().1;
    }
    if let Some((_, up, _)) = results.iter().find(|(_, hb, _)| hb.up) {
        let mut up = up.clone();
        up.latency_ms = started.elapsed().as_millis();
        return up;
    }
    // Stable sort: highest outcome rank first, resolved order
    // kept inside one rank.
    results.sort_by(|a, b| b.2.cmp(&a.2));
    let status = results.iter().find_map(|(_, hb, _)| hb.status);
    let detail = results
        .iter()
        .map(|(addr, hb, _)| format!("{addr}: {}", hb.detail))
        .collect::<Vec<_>>()
        .join("; ");
    heartbeat(target, now, false, started, status, detail, attempts)
}

/// Resolve `host:port` to the bounded, deduplicated address list
/// a check probes (never only the first address: `localhost`
/// commonly resolves ::1 first while the service listens only
/// on 127.0.0.1, and first-address-only checks reported it down).
fn resolve_watch_addrs(
    host: &str,
    port: u16,
) -> Result<Vec<std::net::SocketAddr>, String> {
    let addrs: Vec<std::net::SocketAddr> =
        std::net::ToSocketAddrs::to_socket_addrs(&(host, port))
            .map_err(|e| format!("dns {host}: {e}"))?
            .collect();
    let bounded = crate::bounded_addresses(&addrs);
    if bounded.is_empty() {
        return Err(format!("dns {host}: no addresses"));
    }
    Ok(bounded)
}

fn check_http_once(
    target: &UptimeTarget,
    host: &str,
    port: u16,
    path: &str,
    expected_statuses: &[u16],
    keyword: Option<&str>,
    now: i64,
    attempts: u32,
) -> Heartbeat {
    let started = Instant::now();
    let addrs = match resolve_watch_addrs(host, port) {
        Ok(addrs) => addrs,
        Err(detail) => return heartbeat(target, now, false, started, None, detail, attempts),
    };
    check_http_on_addresses(
        target, &addrs, host, port, path, expected_statuses, keyword, now, attempts, started,
    )
}

/// Probe every address in `addrs` (already bounded) until one
/// answers up; that first up answer wins. All addresses are
/// probed when none is up, so the merged failure is honest
/// about filtered/timeout versus closed per address.
#[allow(clippy::too_many_arguments)]
fn check_http_on_addresses(
    target: &UptimeTarget,
    addrs: &[std::net::SocketAddr],
    host: &str,
    port: u16,
    path: &str,
    expected_statuses: &[u16],
    keyword: Option<&str>,
    now: i64,
    attempts: u32,
    started: Instant,
) -> Heartbeat {
    let mut results = Vec::with_capacity(addrs.len());
    for &addr in addrs {
        let (hb, outcome) = check_http_on_address(
            target, addr, host, port, path, expected_statuses, keyword, now, attempts, started,
        );
        let up = hb.up;
        results.push((addr, hb, outcome));
        if up {
            break;
        }
    }
    merge_addr_heartbeats(target, now, started, attempts, results)
}

#[allow(clippy::too_many_arguments)]
fn check_http_on_address(
    target: &UptimeTarget,
    addr: std::net::SocketAddr,
    host: &str,
    port: u16,
    path: &str,
    expected_statuses: &[u16],
    keyword: Option<&str>,
    now: i64,
    attempts: u32,
    started: Instant,
) -> (Heartbeat, AddrOutcome) {
    let fail = |detail: String, status: Option<u16>, outcome: AddrOutcome| {
        (heartbeat(target, now, false, started, status, detail, attempts), outcome)
    };
    let timeout = target.timeout();
    let mut stream = match unified_core::net::connect_timeout(&addr, timeout) {
        Ok(s) => s,
        Err(e) => {
            let outcome = connect_outcome(&e);
            return fail(format!("connect {addr}: {e}"), None, outcome);
        }
    };
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    let host_header = if port == 80 { host.to_string() } else { format!("{host}:{port}") };
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {host_header}\r\nUser-Agent: unified-scanner-watch/0.1\r\nAccept: */*\r\nConnection: close\r\n\r\n"
    );
    if let Err(e) = stream.write_all(request.as_bytes()) {
        return fail(format!("send request: {e}"), None, AddrOutcome::Answered);
    }
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() >= MAX_WATCH_HTTP_BYTES {
                    buf.truncate(MAX_WATCH_HTTP_BYTES);
                    break;
                }
            }
            Err(e) if buf.is_empty() => {
                return fail(format!("read response: {e}"), None, AddrOutcome::Answered)
            }
            Err(_) => break,
        }
    }
    if buf.is_empty() {
        return fail("empty response".into(), None, AddrOutcome::Answered);
    }
    let raw = String::from_utf8_lossy(&buf).into_owned();
    if !raw.to_ascii_lowercase().starts_with("http/") {
        return fail("response is not HTTP".into(), None, AddrOutcome::Answered);
    }
    // Interim 1xx blocks (103 Early Hints, except 101) are not
    // the final response: judge status/keyword on the final block,
    // and an interim-only reply is a failure with no status.
    let (final_raw, interim_only) = crate::checks::skip_interim_blocks_str(&raw);
    if let Some(code) = interim_only {
        return fail(
            format!("only interim HTTP {code} response received; no final response"),
            None,
            AddrOutcome::Answered,
        );
    }
    let status: Option<u16> = final_raw
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok());
    let Some(status) = status else {
        return fail("unparseable HTTP status line".into(), None, AddrOutcome::Answered);
    };
    let status_ok = if expected_statuses.is_empty() {
        (200..=399).contains(&status)
    } else {
        expected_statuses.contains(&status)
    };
    if !status_ok {
        return fail(
            format!("unexpected HTTP status {status}"),
            Some(status),
            AddrOutcome::Answered,
        );
    }
    if let Some(keyword) = keyword {
        // Search the body only (after the header block), so a keyword
        // that merely appears in a header does not count as content.
        let body = final_raw
            .split_once("\r\n\r\n")
            .or_else(|| final_raw.split_once("\n\n"))
            .map(|(_, b)| b)
            .unwrap_or("");
        if !body.contains(keyword) {
            return fail(
                "keyword missing from response body".into(),
                Some(status),
                AddrOutcome::Answered,
            );
        }
    }
    (
        heartbeat(target, now, true, started, Some(status), format!("HTTP {status}"), attempts),
        AddrOutcome::Up,
    )
}

fn check_tcp_once(target: &UptimeTarget, host: &str, port: u16, now: i64, attempts: u32) -> Heartbeat {
    let started = Instant::now();
    let addrs = match resolve_watch_addrs(host, port) {
        Ok(addrs) => addrs,
        Err(detail) => return heartbeat(target, now, false, started, None, detail, attempts),
    };
    check_tcp_on_addresses(target, &addrs, now, attempts, started)
}

/// TCP connect on every address in `addrs` (already bounded)
/// until one opens; that first open wins. All addresses are
/// probed when none opens, so filtered/timeout on one address
/// is never hidden behind a refused answer from another.
fn check_tcp_on_addresses(
    target: &UptimeTarget,
    addrs: &[std::net::SocketAddr],
    now: i64,
    attempts: u32,
    started: Instant,
) -> Heartbeat {
    let mut results = Vec::with_capacity(addrs.len());
    for &addr in addrs {
        let (hb, outcome) = match unified_core::net::connect_timeout(&addr, target.timeout()) {
            Ok(_) => (
                heartbeat(
                    target, now, true, started, None,
                    format!("tcp {addr} open"), attempts,
                ),
                AddrOutcome::Up,
            ),
            Err(e) => {
                let outcome = connect_outcome(&e);
                (
                    heartbeat(
                        target, now, false, started, None,
                        format!("connect {addr}: {e}"), attempts,
                    ),
                    outcome,
                )
            }
        };
        let up = hb.up;
        results.push((addr, hb, outcome));
        if up {
            break;
        }
    }
    merge_addr_heartbeats(target, now, started, attempts, results)
}

fn check_dns_once(
    target: &UptimeTarget,
    host: &str,
    record: DnsRecordKind,
    expectation: &DnsExpectation,
    resolver: Option<&str>,
    now: i64,
    attempts: u32,
) -> Heartbeat {
    let started = Instant::now();
    // Inner unmonitored paths: a failed heartbeat is history, not a bug
    // particle; only the confirmed Down transition records (see module).
    let (mut addresses, error) = match resolver {
        Some(resolver) => {
            let answer = crate::dns::udp_query_monitored(
                host,
                resolver,
                record.record_type(),
                target.timeout(),
                None,
                None,
            );
            (answer.addresses, answer.error)
        }
        None => match crate::resolve_inner(host) {
            Ok(addrs) => {
                let filtered: Vec<String> = addrs
                    .into_iter()
                    .filter(|a| match (record, a.parse::<std::net::IpAddr>()) {
                        (DnsRecordKind::A, Ok(std::net::IpAddr::V4(_))) => true,
                        (DnsRecordKind::Aaaa, Ok(std::net::IpAddr::V6(_))) => true,
                        _ => false,
                    })
                    .collect();
                (filtered, None)
            }
            Err(e) => (Vec::new(), Some(e)),
        },
    };
    addresses.sort();
    addresses.dedup();
    if let Some(error) = error {
        if addresses.is_empty() {
            return heartbeat(target, now, false, started, None, error, attempts);
        }
    }
    if addresses.is_empty() {
        return heartbeat(
            target, now, false, started, None,
            format!("dns {} {host}: no addresses", record.label()), attempts,
        );
    }
    let (up, detail) = match expectation {
        DnsExpectation::Any => (true, format!("dns {} -> {}", record.label(), addresses.join(", "))),
        DnsExpectation::Equals(expected) => {
            let mut expected = expected.clone();
            expected.sort();
            expected.dedup();
            if addresses == expected {
                (true, format!("dns {} equals expected [{}]", record.label(), addresses.join(", ")))
            } else {
                (
                    false,
                    format!(
                        "dns {} changed: got [{}], expected [{}]",
                        record.label(),
                        addresses.join(", "),
                        expected.join(", ")
                    ),
                )
            }
        }
        DnsExpectation::Contains(expected) => {
            let missing: Vec<&str> = expected
                .iter()
                .filter(|e| !addresses.contains(e))
                .map(String::as_str)
                .collect();
            if missing.is_empty() {
                (true, format!("dns {} contains expected", record.label()))
            } else {
                (
                    false,
                    format!("dns {} missing [{}], got [{}]", record.label(), missing.join(", "), addresses.join(", ")),
                )
            }
        }
    };
    heartbeat(target, now, up, started, None, detail, attempts)
}

/// Run one check (with its immediate retries). Pure I/O, no state, no
/// monitor event: flap suppression and alerting live in [`WatchEngine`].
pub fn run_check(target: &UptimeTarget, now: i64) -> Result<Heartbeat, String> {
    target.validate()?;
    let attempts = target.attempts.clamp(1, 5);
    let mut last: Option<Heartbeat> = None;
    for attempt in 1..=attempts {
        let hb = match &target.kind {
            TargetKind::Http { host, port, path, expected_statuses, keyword } => check_http_once(
                target, host, *port, path, expected_statuses, keyword.as_deref(), now, attempt,
            ),
            TargetKind::Tcp { host, port } => check_tcp_once(target, host, *port, now, attempt),
            TargetKind::Dns { host, record, expectation, resolver } => check_dns_once(
                target, host, *record, expectation, resolver.as_deref(), now, attempt,
            ),
        };
        if hb.up {
            return Ok(hb);
        }
        last = Some(hb);
    }
    Ok(last.expect("attempts >= 1"))
}

// ---------------------------------------------------------------------------
// Flap suppression + engine
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConfirmedState {
    Unknown,
    Up,
    Down,
}

/// Per-target flap-suppression state: a Down alert needs
/// `failure_threshold` consecutive failures, recovery needs
/// `success_threshold` consecutive successes. One blip alerts nobody.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FlapState {
    pub confirmed: ConfirmedState,
    pub consecutive_failures: u32,
    pub consecutive_successes: u32,
    pub last_change_unix: Option<i64>,
}

impl Default for FlapState {
    fn default() -> Self {
        FlapState {
            confirmed: ConfirmedState::Unknown,
            consecutive_failures: 0,
            consecutive_successes: 0,
            last_change_unix: None,
        }
    }
}

impl FlapState {
    /// Observe one heartbeat; returns `Some(true)` on a confirmed Down
    /// transition, `Some(false)` on a confirmed recovery, else `None`.
    /// Unknown -> Up is a silent baseline, not a "recovery".
    pub fn observe(&mut self, up: bool, failure_threshold: u32, success_threshold: u32, now: i64) -> Option<bool> {
        if up {
            self.consecutive_successes += 1;
            self.consecutive_failures = 0;
            if self.confirmed != ConfirmedState::Up
                && self.consecutive_successes >= success_threshold.max(1)
            {
                let was_down = self.confirmed == ConfirmedState::Down;
                self.confirmed = ConfirmedState::Up;
                self.last_change_unix = Some(now);
                return was_down.then_some(false);
            }
        } else {
            self.consecutive_failures += 1;
            self.consecutive_successes = 0;
            if self.confirmed != ConfirmedState::Down
                && self.consecutive_failures >= failure_threshold.max(1)
            {
                self.confirmed = ConfirmedState::Down;
                self.last_change_unix = Some(now);
                return Some(true);
            }
        }
        None
    }
}

/// Result of one engine run over the uptime targets.
#[derive(Debug, Clone, Default, Serialize)]
pub struct WatchRunReport {
    pub heartbeats: Vec<Heartbeat>,
    pub alerts: Vec<WatchAlert>,
    /// Target names skipped because of a maintenance window.
    pub skipped_maintenance: Vec<String>,
    /// Target names rejected by validation, with the reason.
    pub invalid: Vec<String>,
}

/// Stateful watcher: certificate states + flap states, serializable so
/// the caller can persist it between scheduled runs (JSON).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WatchEngine {
    pub cert_states: BTreeMap<String, CertWatchState>,
    pub flap_states: BTreeMap<String, FlapState>,
}

impl WatchEngine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string(self).map_err(|e| format!("watch state encode: {e}"))
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        serde_json::from_str(text).map_err(|e| format!("watch state decode: {e}"))
    }

    /// Feed a certificate snapshot (keyed by `host:port`).
    pub fn observe_cert(&mut self, snapshot: CertSnapshot, now: i64) -> Vec<WatchAlert> {
        let key = format!("{}:{}", snapshot.host, snapshot.port);
        self.cert_states.entry(key).or_default().observe(snapshot, now)
    }

    /// Live certificate watch for one own host: inspect via the existing
    /// TLS parser, snapshot, diff against the remembered state. An
    /// unreachable / certificate-less host yields one `CertCheckFailed`
    /// alert (the inspection itself records its exact monitor particle;
    /// this layer does not double-record that failure).
    pub fn check_cert(
        &mut self,
        host: &str,
        port: u16,
        timeout: Duration,
        now: i64,
        monitor: Option<&BugMonitor>,
    ) -> (TlsInspection, Vec<WatchAlert>) {
        let inspection =
            crate::tls::inspect_tls_at_monitored(host, port, timeout, now, monitor, None);
        let alerts = match CertSnapshot::from_inspection(&inspection, now) {
            Some(snapshot) => {
                let alerts = self.observe_cert(snapshot, now);
                record_alerts(monitor, &alerts);
                alerts
            }
            None => vec![WatchAlert::new(
                WatchAlertKind::CertCheckFailed,
                AlertSeverity::Warning,
                "SCANNER_TLS_CERT_CHECK_FAILED",
                host,
                format!(
                    "TLS certificate check for {host}:{port} failed: {}",
                    inspection
                        .error
                        .clone()
                        .unwrap_or_else(|| "no parseable certificate received".into())
                ),
                now,
            )],
        };
        (inspection, alerts)
    }

    /// [`Self::check_cert`] recording into the process-wide monitor.
    pub fn check_cert_live(&mut self, host: &str, port: u16, timeout: Duration) -> (TlsInspection, Vec<WatchAlert>) {
        let monitor = crate::monitor::default_monitor();
        self.check_cert(host, port, timeout, now_unix(), monitor.as_ref())
    }

    /// Feed one heartbeat through flap suppression; returns a Down /
    /// Recovered alert on a confirmed transition only.
    pub fn observe_heartbeat(&mut self, target: &UptimeTarget, hb: &Heartbeat) -> Vec<WatchAlert> {
        let state = self.flap_states.entry(target.name.clone()).or_default();
        match state.observe(hb.up, target.failure_threshold, target.success_threshold, hb.at_unix) {
            Some(true) => vec![WatchAlert::new(
                WatchAlertKind::UptimeDown,
                AlertSeverity::Critical,
                "SCANNER_UPTIME_DOWN",
                &target.name,
                format!(
                    "\"{}\" ({}) is DOWN; {} consecutive checks failed. Last error: {}",
                    target.name,
                    target.kind.host(),
                    target.failure_threshold,
                    hb.detail
                ),
                hb.at_unix,
            )],
            Some(false) => vec![WatchAlert::new(
                WatchAlertKind::UptimeRecovered,
                AlertSeverity::Info,
                "SCANNER_UPTIME_RECOVERED",
                &target.name,
                format!(
                    "\"{}\" ({}) is UP again; answered in {} ms. {}",
                    target.name,
                    target.kind.host(),
                    hb.latency_ms,
                    hb.detail
                ),
                hb.at_unix,
            )],
            None => Vec::new(),
        }
    }

    /// One scheduled run over all targets: bounded parallelism (≤8 in
    /// flight, like the port scan), maintenance windows skipped,
    /// heartbeats + flap-suppressed alerts returned, transition alerts
    /// recorded into `monitor` when given.
    pub fn run_uptime(
        &mut self,
        targets: &[UptimeTarget],
        now: i64,
        monitor: Option<&BugMonitor>,
    ) -> WatchRunReport {
        let mut report = WatchRunReport::default();
        if targets.len() > MAX_WATCH_TARGETS {
            report.invalid.push(format!(
                "{} targets exceeds cap of {MAX_WATCH_TARGETS}",
                targets.len()
            ));
            return report;
        }
        let mut runnable: Vec<&UptimeTarget> = Vec::new();
        for target in targets {
            match target.validate() {
                Err(e) => report.invalid.push(e),
                Ok(()) if target.in_maintenance(now) => {
                    report.skipped_maintenance.push(target.name.clone())
                }
                Ok(()) => runnable.push(target),
            }
        }
        let mut heartbeats: Vec<Heartbeat> = Vec::new();
        for chunk in runnable.chunks(8) {
            let chunk_results: Vec<Heartbeat> = std::thread::scope(|s| {
                let handles: Vec<_> = chunk
                    .iter()
                    .map(|t| {
                        s.spawn(|| {
                            run_check(t, now).unwrap_or_else(|e| Heartbeat {
                                target: t.name.clone(),
                                kind: t.kind.label().to_string(),
                                at_unix: now,
                                up: false,
                                latency_ms: 0,
                                status: None,
                                detail: e,
                                attempts: 0,
                            })
                        })
                    })
                    .collect();
                handles.into_iter().map(|h| h.join().unwrap()).collect()
            });
            heartbeats.extend(chunk_results);
        }
        for (target, hb) in runnable.iter().zip(heartbeats.iter()) {
            let alerts = self.observe_heartbeat(target, hb);
            record_alerts(monitor, &alerts);
            report.alerts.extend(alerts);
        }
        report.heartbeats = heartbeats;
        report
    }

    /// [`Self::run_uptime`] recording into the process-wide monitor.
    pub fn run_uptime_live(&mut self, targets: &[UptimeTarget]) -> WatchRunReport {
        let monitor = crate::monitor::default_monitor();
        self.run_uptime(targets, now_unix(), monitor.as_ref())
    }

    /// One full watch cycle: uptime targets + certificate targets
    /// (host, port) in a single scheduled run, alerts merged and a
    /// English summary attached. Caps apply to the combined list;
    /// certificate checks run sequentially (one bounded TLS probe each)
    /// so a cycle never opens a burst of connections.
    pub fn run_cycle(
        &mut self,
        uptime_targets: &[UptimeTarget],
        cert_targets: &[(String, u16)],
        timeout: Duration,
        now: i64,
        monitor: Option<&BugMonitor>,
    ) -> WatchCycleReport {
        let mut report = WatchCycleReport::default();
        if uptime_targets.len() + cert_targets.len() > MAX_WATCH_TARGETS {
            report.invalid.push(format!(
                "{} combined targets exceeds cap of {MAX_WATCH_TARGETS}",
                uptime_targets.len() + cert_targets.len()));
            return report;
        }
        let uptime = self.run_uptime(uptime_targets, now, monitor);
        report.heartbeats = uptime.heartbeats;
        report.skipped_maintenance = uptime.skipped_maintenance;
        report.invalid = uptime.invalid;
        report.alerts = uptime.alerts;
        for (host, port) in cert_targets {
            let (_inspection, alerts) = self.check_cert(host, *port, timeout, now, monitor);
            report.cert_checked.push(format!("{host}:{port}"));
            report.alerts.extend(alerts);
        }
        report.summary_en = cycle_summary(&report);
        report
    }

    /// [`Self::run_cycle`] recording into the process-wide monitor.
    pub fn run_cycle_live(
        &mut self,
        uptime_targets: &[UptimeTarget],
        cert_targets: &[(String, u16)],
        timeout: Duration,
    ) -> WatchCycleReport {
        let monitor = crate::monitor::default_monitor();
        self.run_cycle(uptime_targets, cert_targets, timeout, now_unix(), monitor.as_ref())
    }
}

/// Result of one combined uptime + certificate watch cycle.
#[derive(Debug, Clone, Default, Serialize)]
pub struct WatchCycleReport {
    pub heartbeats: Vec<Heartbeat>,
    pub cert_checked: Vec<String>,
    pub alerts: Vec<WatchAlert>,
    pub skipped_maintenance: Vec<String>,
    pub invalid: Vec<String>,
    pub summary_en: String,
}

fn cycle_summary(report: &WatchCycleReport) -> String {
    let up = report.heartbeats.iter().filter(|h| h.up).count();
    let down = report.heartbeats.len() - up;
    format!("Watch cycle: {} uptime ({} up, {} down), {} certificates, {} alerts, {} skipped.",
        report.heartbeats.len(), up, down, report.cert_checked.len(),
        report.alerts.len(), report.skipped_maintenance.len() + report.invalid.len())
}

/// Record watch alerts as monitor particles: Critical/Warning as
/// failures, Info (renewed/recovered) as observed. Details are counts
/// and thresholds only — never bodies, banners, or keywords.
pub fn record_alerts(monitor: Option<&BugMonitor>, alerts: &[WatchAlert]) {
    for alert in alerts {
        let (category, retryable, outcome) = match alert.kind {
            WatchAlertKind::UptimeDown => (CauseCategory::Network, true, Outcome::Failed),
            WatchAlertKind::CertCheckFailed => (CauseCategory::Network, true, Outcome::Failed),
            WatchAlertKind::CertExpired
            | WatchAlertKind::CertNotYetValid
            | WatchAlertKind::CertHostnameMismatch => {
                (CauseCategory::Config, false, Outcome::Refused)
            }
            _ => (CauseCategory::Config, false, Outcome::Observed),
        };
        let next_step = match alert.kind {
            WatchAlertKind::UptimeDown => NextStep::english(
                "Check your own service: that it is running, the port, and the network path; a successful check then records the recovery.",
            ),
            WatchAlertKind::CertExpiring | WatchAlertKind::CertExpired => NextStep::english(
                "Renew the TLS certificate; after installing it, the watcher should see the new expiry.",
            ),
            WatchAlertKind::CertIssuerChanged
            | WatchAlertKind::CertSanChanged
            | WatchAlertKind::CertSelfSignedAppeared => NextStep::english(
                "If you did not change the certificate yourself, check the server and its access immediately.",
            ),
            _ => NextStep::english(
                "Read the alert detail and check your own host's state.",
            ),
        };
        let failure = crate::monitor::failure(
            alert.code.clone(),
            category,
            retryable,
            outcome,
            Some(alert.en.chars().take(300).collect()),
            next_step,
        );
        let operation = match alert.kind {
            WatchAlertKind::UptimeDown | WatchAlertKind::UptimeRecovered => "uptime_watch",
            _ => "tls_watch",
        };
        let extra = |ev: unified_core::bug_monitor::BugEvent| {
            let mut ev = ev.detail_text("severity", severity_label_en(alert.severity));
            if let Some(t) = alert.threshold_days {
                ev = ev.detail_int("threshold_days", t);
            }
            if let Some(d) = alert.days_remaining {
                ev = ev.detail_int("days_remaining", d);
            }
            ev
        };
        if alert.severity == AlertSeverity::Info {
            crate::monitor::record_observed(
                monitor, None, operation, Some(&alert.target), &failure, extra,
            );
        } else {
            crate::monitor::record_failure(
                monitor, None, operation, Some(&alert.target), &failure, extra,
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Heartbeat history (JSONL)
// ---------------------------------------------------------------------------

/// Append heartbeats as JSON lines, creating parent directories.
pub fn append_heartbeats(path: &Path, heartbeats: &[Heartbeat]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("heartbeat history dir {}: {e}", parent.display()))?;
        }
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| format!("heartbeat history {}: {e}", path.display()))?;
    for hb in heartbeats {
        let line = serde_json::to_string(hb)
            .map_err(|e| format!("heartbeat encode: {e}"))?;
        writeln!(file, "{line}")
            .map_err(|e| format!("heartbeat history {}: {e}", path.display()))?;
    }
    Ok(())
}

/// Read the newest `max_lines` (capped) heartbeats; malformed lines are
/// counted and skipped, never fatal. Missing file = empty history.
pub fn read_heartbeats(path: &Path, max_lines: usize) -> Result<(Vec<Heartbeat>, usize), String> {
    let max_lines = max_lines.clamp(1, MAX_HISTORY_LINES);
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((Vec::new(), 0)),
        Err(e) => return Err(format!("heartbeat history {}: {e}", path.display())),
    };
    let mut kept: Vec<Heartbeat> = Vec::new();
    let mut skipped = 0usize;
    for line in BufReader::new(file).lines() {
        let line = line.map_err(|e| format!("heartbeat history {}: {e}", path.display()))?;
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<Heartbeat>(&line) {
            Ok(hb) => {
                kept.push(hb);
                if kept.len() > max_lines {
                    kept.drain(..kept.len() - max_lines);
                }
            }
            Err(_) => skipped += 1,
        }
    }
    Ok((kept, skipped))
}

/// Uptime percentage for one target over `(now - window, now]`;
/// `None` when the window holds no heartbeats for it.
pub fn uptime_percent(
    heartbeats: &[Heartbeat],
    target: &str,
    window_secs: i64,
    now: i64,
) -> Option<f64> {
    let in_window: Vec<&Heartbeat> = heartbeats
        .iter()
        .filter(|h| h.target == target && h.at_unix > now - window_secs && h.at_unix <= now)
        .collect();
    if in_window.is_empty() {
        return None;
    }
    let up = in_window.iter().filter(|h| h.up).count();
    Some(up as f64 * 100.0 / in_window.len() as f64)
}

/// Mean latency of successful checks for one target in the window.
pub fn avg_latency_ms(
    heartbeats: &[Heartbeat],
    target: &str,
    window_secs: i64,
    now: i64,
) -> Option<f64> {
    let latencies: Vec<u128> = heartbeats
        .iter()
        .filter(|h| {
            h.target == target && h.up && h.at_unix > now - window_secs && h.at_unix <= now
        })
        .map(|h| h.latency_ms)
        .collect();
    if latencies.is_empty() {
        return None;
    }
    Some(latencies.iter().sum::<u128>() as f64 / latencies.len() as f64)
}

/// English one-line summary of a run, for CLI/status surfaces.
pub fn summarize_run(report: &WatchRunReport) -> String {
    let up = report.heartbeats.iter().filter(|h| h.up).count();
    let down = report.heartbeats.len() - up;
    format!(
        "{} checks: {} up, {} down, {} alerts, {} skipped (maintenance).",
        report.heartbeats.len(),
        up,
        down,
        report.alerts.len(),
        report.skipped_maintenance.len()
    )
}

/// Validity helper re-exported for callers building snapshots by hand.
pub fn snapshot_validity(snapshot: &CertSnapshot, now: i64) -> (CertValidity, i64) {
    let cert = CertificateInfo {
        subject_cn: snapshot.subject_cn.clone(),
        subject_org: None,
        issuer_cn: snapshot.issuer_cn.clone(),
        issuer_org: snapshot.issuer_org.clone(),
        serial_hex: snapshot.serial_hex.clone(),
        not_before_unix: snapshot.not_before_unix,
        not_before_iso: unix_to_iso8601(snapshot.not_before_unix),
        not_after_unix: snapshot.not_after_unix,
        not_after_iso: unix_to_iso8601(snapshot.not_after_unix),
        san_dns: snapshot.san_dns.clone(),
        san_ips: snapshot.san_ips.clone(),
        is_ca: None,
        self_signed: snapshot.self_signed,
        signature_algorithm_oid: String::new(),
        public_key_algorithm_oid: String::new(),
        subject_name_hex: String::new(),
        issuer_name_hex: String::new(),
        path_len_constraint: None,
        key_usage_cert_sign: None, key_usage_digital_signature: None,
            key_usage_key_encipherment: None,
        key_bits: None,
        key_curve_oid: None,
        ext_key_usage_oids: Vec::new(),
    };
    cert_validity(&cert, now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    const DAY: i64 = 86_400;
    const NOW: i64 = 1_800_000_000;

    fn snapshot(days_left: i64, serial: &str) -> CertSnapshot {
        CertSnapshot {
            host: "example.test".into(),
            port: 443,
            subject_cn: Some("example.test".into()),
            issuer_cn: Some("Test CA".into()),
            issuer_org: Some("Test Org".into()),
            serial_hex: serial.into(),
            san_dns: vec!["example.test".into()],
            san_ips: vec![],
            not_before_unix: NOW - 10 * DAY,
            not_after_unix: NOW + days_left * DAY,
            self_signed: false,
            hostname_matches: true,
            checked_at_unix: NOW,
        }
    }

    #[test]
    fn expiry_thresholds_30_14_3_fire_once_each() {
        let mut state = CertWatchState::default();
        // 60 days: baseline, silent.
        assert!(state.observe(snapshot(60, "AA"), NOW).is_empty());
        // Crossing 30 fires once; same level again is silent.
        let alerts = state.observe(snapshot(29, "AA"), NOW);
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].code, "SCANNER_TLS_CERT_EXPIRING_30D");
        assert_eq!(alerts[0].severity, AlertSeverity::Warning);
        assert!(!alerts[0].en.is_empty());
        assert!(state.observe(snapshot(28, "AA"), NOW).is_empty());
        // 14 then 3 (critical), then expired — each exactly once.
        let alerts = state.observe(snapshot(14, "AA"), NOW);
        assert_eq!(alerts[0].code, "SCANNER_TLS_CERT_EXPIRING_14D");
        let alerts = state.observe(snapshot(3, "AA"), NOW);
        assert_eq!(alerts[0].code, "SCANNER_TLS_CERT_EXPIRING_3D");
        assert_eq!(alerts[0].severity, AlertSeverity::Critical);
        assert!(state.observe(snapshot(2, "AA"), NOW).is_empty());
        let alerts = state.observe(snapshot(-1, "AA"), NOW);
        assert_eq!(alerts[0].kind, WatchAlertKind::CertExpired);
        assert!(state.observe(snapshot(-2, "AA"), NOW).is_empty());
        // Renewal re-arms: info alert, then a short-lived new cert
        // alerts at its own threshold again.
        let alerts = state.observe(snapshot(90, "BB"), NOW);
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].kind, WatchAlertKind::CertRenewed);
        let alerts = state.observe(snapshot(10, "CC"), NOW);
        assert!(alerts.iter().any(|a| a.code == "SCANNER_TLS_CERT_EXPIRING_14D"));
        // Jumping straight past thresholds fires only the strictest.
        let mut fresh = CertWatchState::default();
        let alerts = fresh.observe(snapshot(2, "DD"), NOW);
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].code, "SCANNER_TLS_CERT_EXPIRING_3D");
        assert_eq!(expiry_threshold(31), None);
        assert_eq!(expiry_threshold(30), Some(30));
        assert_eq!(expiry_threshold(0), Some(3));
    }

    #[test]
    fn cert_change_detection_issuer_san_self_signed_mismatch() {
        let mut state = CertWatchState::default();
        assert!(state.observe(snapshot(90, "AA"), NOW).is_empty());
        // Issuer change.
        let mut changed = snapshot(90, "BB");
        changed.issuer_cn = Some("Other CA".into());
        let alerts = state.observe(changed.clone(), NOW);
        assert!(alerts.iter().any(|a| a.kind == WatchAlertKind::CertIssuerChanged));
        // SAN change (added + removed named).
        let mut san = changed.clone();
        san.serial_hex = "CC".into();
        san.san_dns = vec!["example.test".into(), "www.example.test".into()];
        let alerts = state.observe(san.clone(), NOW);
        let san_alert = alerts.iter().find(|a| a.kind == WatchAlertKind::CertSanChanged).unwrap();
        assert!(san_alert.en.contains("www.example.test"));
        assert!(san_alert.en.contains("www.example.test"));
        // Self-signed appearance.
        let mut ss = san.clone();
        ss.serial_hex = "DD".into();
        ss.self_signed = true;
        ss.issuer_cn = Some("example.test".into());
        let alerts = state.observe(ss.clone(), NOW);
        assert!(alerts.iter().any(|a| a.kind == WatchAlertKind::CertSelfSignedAppeared));
        // Hostname mismatch appearance fires once, not every run.
        let mut mm = ss.clone();
        mm.hostname_matches = false;
        let alerts = state.observe(mm.clone(), NOW);
        assert!(alerts.iter().any(|a| a.kind == WatchAlertKind::CertHostnameMismatch));
        let alerts = state.observe(mm, NOW);
        assert!(!alerts.iter().any(|a| a.kind == WatchAlertKind::CertHostnameMismatch));
        // Not-yet-valid fires once per serial.
        let mut future = snapshot(90, "EE");
        future.not_before_unix = NOW + DAY;
        let mut state = CertWatchState::default();
        let alerts = state.observe(future.clone(), NOW);
        assert_eq!(alerts[0].kind, WatchAlertKind::CertNotYetValid);
        assert!(state.observe(future, NOW).is_empty());
    }

    #[test]
    fn flap_suppression_down_and_recovery() {
        let mut flap = FlapState::default();
        // Unknown -> Up: silent baseline.
        assert_eq!(flap.observe(true, 3, 1, NOW), None);
        // Two failures below threshold: silent. Third: Down.
        assert_eq!(flap.observe(false, 3, 1, NOW), None);
        assert_eq!(flap.observe(false, 3, 1, NOW), None);
        assert_eq!(flap.observe(false, 3, 1, NOW), Some(true));
        // Still down: no repeat. One success (threshold 1): Recovered.
        assert_eq!(flap.observe(false, 3, 1, NOW), None);
        assert_eq!(flap.observe(true, 3, 1, NOW), Some(false));
        // A single blip never alerts.
        assert_eq!(flap.observe(false, 3, 1, NOW), None);
        assert_eq!(flap.observe(true, 3, 1, NOW), None);
        assert_eq!(flap.confirmed, ConfirmedState::Up);
        // Success threshold 2: first success while down is silent.
        let mut flap = FlapState::default();
        assert_eq!(flap.observe(false, 1, 2, NOW), Some(true));
        assert_eq!(flap.observe(true, 1, 2, NOW), None);
        assert_eq!(flap.observe(true, 1, 2, NOW), Some(false));
    }

    fn spawn_http_server(body: &'static str, status: &'static str) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf);
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        port
    }

    #[test]
    fn http_keyword_tcp_and_dns_checks_localhost() {
        // Persian page *content* (data, not product UI) via escapes so the
        // shipped source stays English-only; keyword match must still work.
        let port = spawn_http_server("<html>\u{633}\u{644}\u{627}\u{645} \u{62f}\u{646}\u{6cc}\u{627} — service ok</html>", "200 OK");
        let target = UptimeTarget::http("site", "127.0.0.1", port, "/", Some("\u{633}\u{644}\u{627}\u{645} \u{62f}\u{646}\u{6cc}\u{627}"));
        let hb = run_check(&target, NOW).unwrap();
        assert!(hb.up, "{hb:?}");
        assert_eq!(hb.status, Some(200));
        // Missing keyword = down even with 200.
        let target = UptimeTarget::http("site", "127.0.0.1", port, "/", Some("not present"));
        let hb = run_check(&target, NOW).unwrap();
        assert!(!hb.up && hb.detail.contains("keyword"));
        // Unexpected status = down.
        let err_port = spawn_http_server("boom", "500 Internal Server Error");
        let target = UptimeTarget::http("site", "127.0.0.1", err_port, "/", None);
        let hb = run_check(&target, NOW).unwrap();
        assert!(!hb.up && hb.status == Some(500));
        // TCP open vs closed.
        let target = UptimeTarget::tcp("tcp", "127.0.0.1", port);
        assert!(run_check(&target, NOW).unwrap().up);
        let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let mut target = UptimeTarget::tcp("tcp", "127.0.0.1", closed);
        target.timeout_ms = 500;
        let hb = run_check(&target, NOW).unwrap();
        assert!(!hb.up, "{hb:?}");
        // DNS: localhost via system resolver, equals/contains/any.
        let target = UptimeTarget::dns("dns", "localhost", DnsExpectation::Any);
        let hb = run_check(&target, NOW).unwrap();
        assert!(hb.up, "{hb:?}");
        let target = UptimeTarget::dns(
            "dns",
            "localhost",
            DnsExpectation::Contains(vec!["127.0.0.1".into()]),
        );
        assert!(run_check(&target, NOW).unwrap().up);
        let target = UptimeTarget::dns(
            "dns",
            "localhost",
            DnsExpectation::Equals(vec!["192.0.2.99".into()]),
        );
        let hb = run_check(&target, NOW).unwrap();
        assert!(!hb.up && hb.detail.contains("changed"), "{hb:?}");
    }

    #[test]
    fn engine_run_maintenance_invalid_and_monitor_events() {
        use crate::monitor::test_support::{read_events, temp_monitor};
        let (monitor, path) = temp_monitor("watch-engine");
        let port = spawn_http_server("ok", "200 OK");
        let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let mut down_target = UptimeTarget::tcp("down-svc", "127.0.0.1", closed);
        down_target.failure_threshold = 2;
        down_target.timeout_ms = 500;
        let mut maint = UptimeTarget::tcp("maint", "127.0.0.1", port);
        maint.maintenance_windows = vec![(NOW - 10, NOW + 10)];
        let mut invalid = UptimeTarget::tcp("bad", "127.0.0.1", port);
        invalid.interval_secs = 5; // below polite minimum
        let targets = vec![
            UptimeTarget::http("site", "127.0.0.1", port, "/", Some("ok")),
            down_target,
            maint,
            invalid,
        ];
        let mut engine = WatchEngine::new();
        // Run 1: one failure below threshold -> no alert, no monitor event.
        let report = engine.run_uptime(&targets, NOW, Some(&monitor));
        assert_eq!(report.heartbeats.len(), 2);
        assert!(report.alerts.is_empty(), "{:?}", report.alerts);
        assert_eq!(report.skipped_maintenance, vec!["maint"]);
        assert_eq!(report.invalid.len(), 1);
        assert!(read_events(&path).is_empty());
        // Run 2: second consecutive failure -> Down alert + one particle.
        let report = engine.run_uptime(&targets, NOW + 60, Some(&monitor));
        assert_eq!(report.alerts.len(), 1);
        assert_eq!(report.alerts[0].kind, WatchAlertKind::UptimeDown);
        assert!(!report.alerts[0].en.is_empty());
        let events = read_events(&path);
        assert_eq!(events.len(), 1, "{events:?}");
        assert_eq!(events[0]["operation"], "uptime_watch");
        assert_eq!(events[0]["cause"]["code"], "SCANNER_UPTIME_DOWN");
        assert!(events[0]["next_step"]["fa"].is_null() || events[0]["next_step"]["fa"] == events[0]["next_step"]["en"], "next step English-only");
        // Cert alert particle via observe + record.
        let alerts = engine.observe_cert(snapshot(2, "AA"), NOW);
        record_alerts(Some(&monitor), &alerts);
        let events = read_events(&path);
        assert!(events.iter().any(|e| e["operation"] == "tls_watch"
            && e["cause"]["code"] == "SCANNER_TLS_CERT_EXPIRING_3D"
            && e["details"]["threshold_days"] == 3));
        // State survives a JSON round-trip (persist between runs).
        let restored = WatchEngine::from_json(&engine.to_json().unwrap()).unwrap();
        assert_eq!(restored, engine);
        assert!(summarize_run(&report).contains("alerts"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn heartbeat_history_jsonl_and_uptime_percent() {
        let dir = std::env::temp_dir().join(format!("unified-watch-test-{}", std::process::id()));
        let path = dir.join("heartbeats.jsonl");
        let _ = std::fs::remove_dir_all(&dir);
        let mk = |at: i64, up: bool| Heartbeat {
            target: "site".into(),
            kind: "http".into(),
            at_unix: at,
            up,
            latency_ms: 10,
            status: Some(200),
            detail: "HTTP 200".into(),
            attempts: 1,
        };
        append_heartbeats(&path, &[mk(NOW - 100, true), mk(NOW - 50, false), mk(NOW, true)])
            .unwrap();
        // A malformed line is skipped and counted, not fatal.
        std::fs::write(
            &path,
            format!("{}\nnot json\n", std::fs::read_to_string(&path).unwrap()),
        )
        .unwrap();
        let (history, skipped) = read_heartbeats(&path, 100).unwrap();
        assert_eq!(history.len(), 3);
        assert_eq!(skipped, 1);
        assert_eq!(uptime_percent(&history, "site", 3600, NOW), Some(200.0 / 3.0));
        assert_eq!(uptime_percent(&history, "site", 60, NOW), Some(50.0));
        assert_eq!(uptime_percent(&history, "other", 3600, NOW), None);
        assert_eq!(avg_latency_ms(&history, "site", 3600, NOW), Some(10.0));
        // Cap keeps only the newest lines.
        let (history, _) = read_heartbeats(&path, 2).unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].at_unix, NOW - 50);
        // Missing file = empty, not an error.
        let (history, skipped) = read_heartbeats(&dir.join("nope.jsonl"), 10).unwrap();
        assert!(history.is_empty() && skipped == 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn target_validation_caps() {
        assert!(UptimeTarget::http("a", "example.test", 80, "/", None).validate().is_ok());
        assert!(UptimeTarget::http("a", "https://example.test", 80, "/", None).validate().is_err());
        assert!(UptimeTarget::http("a", "example.test", 0, "/", None).validate().is_err());
        assert!(UptimeTarget::http("a", "example.test", 80, "no-slash", None).validate().is_err());
        assert!(UptimeTarget::dns("a", "example.test", DnsExpectation::Equals(vec!["nope".into()]))
            .validate()
            .is_err());
        let mut t = UptimeTarget::tcp("a", "example.test", 443);
        t.failure_threshold = 0;
        assert!(t.validate().is_err());
        // Engine refuses an over-cap target list instead of scanning.
        let many: Vec<UptimeTarget> = (0..=MAX_WATCH_TARGETS)
            .map(|i| UptimeTarget::tcp(&format!("t{i}"), "127.0.0.1", 80))
            .collect();
        let mut engine = WatchEngine::new();
        let report = engine.run_uptime(&many, NOW, None);
        assert!(report.heartbeats.is_empty() && report.invalid.len() == 1);
    }

    #[test]
    fn http_and_tcp_checks_probe_every_address_not_only_first() {
        // Service listens only on IPv4 loopback; the address list
        // puts ::1 first (as `localhost` commonly resolves).
        // First-address-only checks reported this live service down.
        let port = spawn_http_server("service ok", "200 OK");
        let addrs: Vec<std::net::SocketAddr> = vec![
            format!("[::1]:{port}").parse().unwrap(),
            format!("127.0.0.1:{port}").parse().unwrap(),
        ];
        let target = UptimeTarget::http("site", "localhost", port, "/", Some("service ok"));
        let hb = check_http_on_addresses(
            &target, &addrs, "localhost", port, "/", &[], Some("service ok"),
            NOW, 1, Instant::now(),
        );
        assert!(hb.up, "{hb:?}");
        assert_eq!(hb.status, Some(200));
        let target = UptimeTarget::tcp("tcp", "localhost", port);
        let hb = check_tcp_on_addresses(&target, &addrs, NOW, 1, Instant::now());
        assert!(hb.up, "{hb:?}");
        assert!(hb.detail.contains("127.0.0.1"), "{hb:?}");
        // Public path: `localhost` itself, whichever order the
        // resolver returns, must find the IPv4-only service.
        let target = UptimeTarget::tcp("tcp", "localhost", port);
        let hb = run_check(&target, NOW).unwrap();
        assert!(hb.up, "{hb:?}");
    }

    #[test]
    fn merged_failure_names_every_address_filtered_first() {
        let target = UptimeTarget::tcp("tcp", "localhost", 9);
        let mk = |addr: &str, detail: &str, outcome: AddrOutcome| {
            (
                addr.parse::<std::net::SocketAddr>().unwrap(),
                heartbeat(&target, NOW, false, Instant::now(), None, detail.into(), 1),
                outcome,
            )
        };
        // Closed first in resolved order, filtered second: the
        // merged detail must lead with the filtered address, not
        // read as plain closed.
        let hb = merge_addr_heartbeats(
            &target, NOW, Instant::now(), 1,
            vec![
                mk("127.0.0.1:9", "connect 127.0.0.1:9: connection refused", AddrOutcome::Closed),
                mk("[::1]:9", "connect [::1]:9: timed out", AddrOutcome::Filtered),
            ],
        );
        assert!(!hb.up);
        assert!(hb.detail.starts_with("[::1]:9:"), "{hb:?}");
        assert!(hb.detail.contains("127.0.0.1:9:"), "{hb:?}");
        // An HTTP answer outranks filtered and keeps its status.
        let mut answered = mk("127.0.0.1:9", "unexpected HTTP status 500", AddrOutcome::Answered);
        answered.1.status = Some(500);
        let hb = merge_addr_heartbeats(
            &target, NOW, Instant::now(), 1,
            vec![mk("[::1]:9", "connect [::1]:9: timed out", AddrOutcome::Filtered), answered],
        );
        assert!(!hb.up && hb.status == Some(500), "{hb:?}");
        assert!(hb.detail.contains("timed out"), "{hb:?}");
    }

    /// Live proof (ignored by default): localhost HTTP/TCP/DNS plus,
    /// when `WATCH_LIVE_HOST` is set, a public host's TCP/DNS/HTTP and
    /// TLS certificate watch. Run:
    /// `WATCH_LIVE_HOST=example.com cargo test -p unified-scanner watch::tests::live_proof -- --ignored --nocapture`
    #[test]
    #[ignore = "live network proof; run explicitly"]
    fn live_proof_localhost_and_public() {
        let now = now_unix();
        let port = spawn_http_server("live keyword present", "200 OK");
        let targets = vec![
            UptimeTarget::http("local-http", "127.0.0.1", port, "/", Some("live keyword")),
            UptimeTarget::tcp("local-tcp", "127.0.0.1", port),
            UptimeTarget::dns("local-dns", "localhost", DnsExpectation::Any),
        ];
        let mut engine = WatchEngine::new();
        let report = engine.run_uptime(&targets, now, None);
        for hb in &report.heartbeats {
            println!("LIVE localhost {} up={} {}ms {}", hb.target, hb.up, hb.latency_ms, hb.detail);
            assert!(hb.up, "{hb:?}");
        }
        if let Ok(host) = std::env::var("WATCH_LIVE_HOST") {
            let targets = vec![
                UptimeTarget::tcp("public-tcp", &host, 443),
                UptimeTarget::dns("public-dns", &host, DnsExpectation::Any),
                UptimeTarget::http("public-http", &host, 80, "/", None),
            ];
            let report = engine.run_uptime(&targets, now, None);
            for hb in &report.heartbeats {
                println!("LIVE public {} up={} {}ms {}", hb.target, hb.up, hb.latency_ms, hb.detail);
            }
            let (inspection, alerts) =
                engine.check_cert(&host, 443, Duration::from_secs(8), now, None);
            println!(
                "LIVE cert {} reachable={} days_remaining={:?} issuer={:?} san={:?} alerts={} error={:?}",
                host,
                inspection.reachable,
                inspection.days_remaining,
                inspection.certificate.as_ref().and_then(|c| c.issuer_cn.clone()),
                inspection.certificate.as_ref().map(|c| c.san_dns.clone()),
                alerts.len(),
                inspection.error
            );
            if inspection.certificate.is_some() {
                // Second observation of the same cert: no repeat alerts.
                let (_, alerts2) =
                    engine.check_cert(&host, 443, Duration::from_secs(8), now, None);
                println!("LIVE cert second-run alerts={}", alerts2.len());
                assert!(alerts2.is_empty(), "{alerts2:?}");
            } else {
                // Honest branch for proxy-only sandboxes where direct
                // TCP is intercepted: the watcher must report the
                // failure as an alert, never a false OK.
                println!("LIVE public cert UNPROVEN in this environment (direct TCP intercepted)");
                assert_eq!(alerts.len(), 1, "{alerts:?}");
                assert_eq!(alerts[0].kind, WatchAlertKind::CertCheckFailed);
            }
        } else {
            println!("LIVE public host skipped: WATCH_LIVE_HOST not set");
        }
    }
    #[test]
    fn run_cycle_combines_uptime_and_cert_localhost() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for _ in 0..4 {
                let Ok((mut stream, _)) = listener.accept() else { return };
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
            }
        });
        let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let mut engine = WatchEngine::new();
        let targets = vec![UptimeTarget::http("local", "127.0.0.1", port, "/", Some("ok"))];
        let report = engine.run_cycle(&targets, &[("127.0.0.1".into(), closed)],
            Duration::from_secs(2), NOW, None);
        assert_eq!(report.heartbeats.len(), 1);
        assert!(report.heartbeats[0].up, "{:?}", report.heartbeats[0]);
        assert_eq!(report.cert_checked, vec![format!("127.0.0.1:{closed}")]);
        // Plain-HTTP/closed cert target fails honestly as an alert.
        assert!(report.alerts.iter().any(|a| a.kind == WatchAlertKind::CertCheckFailed));
        assert!(report.summary_en.contains("Watch cycle"), "{}", report.summary_en);
        // Combined cap enforced before any check runs.
        let many: Vec<UptimeTarget> = (0..65)
            .map(|i| UptimeTarget::tcp(&format!("t{i}"), "127.0.0.1", port)).collect();
        let report = engine.run_cycle(&many, &[], Duration::from_secs(1), NOW, None);
        assert!(report.heartbeats.is_empty() && !report.invalid.is_empty());
    }
}
