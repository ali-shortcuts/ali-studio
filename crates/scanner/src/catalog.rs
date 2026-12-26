//! Unified check catalog + calibrated findings + English reporting.
//!
//! One registry for every desktop check this crate can actually run
//! (headers, TLS, DNS, ports, cookies), each with a default severity, a
//! base confidence, English title and remediation, and the
//! mr-scanner plugin it corresponds to (when one exists). Collectors fold
//! the existing section reports ([`HeaderAudit`], [`HttpAudit`],
//! [`TlsInspection`], [`DnsConsistency`], [`PortScanReport`],
//! [`HostAudit`]) into one deduped, severity-calibrated finding list that
//! renders as an English summary and as redacted JSON/CSV.
//!
//! Calibration is deliberately conservative: a finding observed with low
//! confidence, or only on loopback, is downgraded rather than shouted;
//! session-like cookies and cleartext admin/database ports are upgraded.
//! Nothing here contacts a host except the localhost live-proof test.

use serde::Serialize;
use std::collections::BTreeMap;

use crate::audit::HostAudit;
use crate::checks::{DnsTransportCheck, HeaderAudit, Severity};
use crate::dns::{DnsConsistency, EmailAuthAudit};
use crate::export::RedactionLevel;
use crate::http::{CookieFinding, HttpAudit};
use crate::portscan::{PortScanReport, PortState};
use crate::tls::{CertValidity, TlsInspection};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum Category {
    Headers,
    Tls,
    Dns,
    Ports,
    Cookies,
    Watch,
}

impl Category {
    pub const ALL: [Category; 6] = [
        Category::Headers, Category::Tls, Category::Dns,
        Category::Ports, Category::Cookies, Category::Watch,
    ];
}

impl Category {
    pub fn label_en(self) -> &'static str {
        match self {
            Category::Headers => "headers",
            Category::Tls => "tls",
            Category::Dns => "dns",
            Category::Ports => "ports",
            Category::Cookies => "cookies",
            Category::Watch => "watch",
        }
    }
}

impl Severity {
    pub fn rank(self) -> u8 {
        match self {
            Severity::Info => 0,
            Severity::Low => 1,
            Severity::Medium => 2,
            Severity::High => 3,
        }
    }
    pub fn from_rank(rank: u8) -> Severity {
        match rank {
            0 => Severity::Info,
            1 => Severity::Low,
            2 => Severity::Medium,
            _ => Severity::High,
        }
    }
    pub fn label_en(self) -> &'static str {
        match self {
            Severity::Info => "info",
            Severity::Low => "low",
            Severity::Medium => "medium",
            Severity::High => "high",
        }
    }
    /// Risk weight before confidence scaling.
    pub fn weight(self) -> f64 {
        match self {
            Severity::Info => 0.5,
            Severity::Low => 2.0,
            Severity::Medium => 6.0,
            Severity::High => 14.0,
        }
    }
}

/// Where the target sits; loopback-only exposure is less urgent.
/// `Private` (RFC1918 / ULA / link-local / CGNAT literal) is reachable
/// from the local network, so it is *not* downgraded like loopback —
/// but it is labelled honestly instead of being called public, and a
/// private target resolving to private addresses is not a finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exposure {
    Public,
    Private,
    Loopback,
}

impl Exposure {
    pub fn of_host(host: &str) -> Exposure {
        let h = host.trim().trim_end_matches('.').to_ascii_lowercase();
        if h == "localhost" {
            return Exposure::Loopback;
        }
        // Hostnames cannot prove locality (DNS is not trusted for that),
        // so only IP literals classify as loopback/private.
        match h.parse::<std::net::IpAddr>() {
            Ok(std::net::IpAddr::V4(v4)) if v4.is_loopback() => Exposure::Loopback,
            Ok(std::net::IpAddr::V6(v6)) if v6.is_loopback() => Exposure::Loopback,
            Ok(std::net::IpAddr::V4(v4))
                if v4.is_private() || v4.is_link_local()
                    || (v4.octets()[0] == 100 && (64..=127).contains(&v4.octets()[1])) =>
            {
                Exposure::Private
            }
            Ok(std::net::IpAddr::V6(v6)) if v6.is_unique_local() => Exposure::Private,
            _ => Exposure::Public,
        }
    }

    pub fn label_en(self) -> &'static str {
        match self {
            Exposure::Public => "public",
            Exposure::Private => "private-network",
            Exposure::Loopback => "loopback",
        }
    }
}

/// Calibrate a raw severity by observation confidence and exposure.
/// Confidence < 0.40 downgrades one step, < 0.20 two steps; loopback
/// downgrades port/cookie findings one step (not reachable remotely).
/// Never upgrades here — upgrades happen at collection time where the
/// reason (session cookie, cleartext admin port) is known.
pub fn calibrate(raw: Severity, confidence: f64, category: Category, exposure: Exposure) -> Severity {
    // A non-finite confidence is no confidence, never full confidence.
    let confidence = if confidence.is_finite() { confidence } else { 0.0 };
    let mut rank = raw.rank() as i16;
    if confidence < 0.20 {
        rank -= 2;
    } else if confidence < 0.40 {
        rank -= 1;
    }
    if exposure == Exposure::Loopback && matches!(category, Category::Ports | Category::Cookies) {
        rank -= 1;
    }
    Severity::from_rank(rank.clamp(0, 3) as u8)
}

#[derive(Debug, Clone, Copy)]
pub struct CheckDef {
    pub id: &'static str,
    pub category: Category,
    pub default_severity: Severity,
    /// 0..1 confidence a positive observation of this check carries.
    pub base_confidence: f64,
    pub title_en: &'static str,
    pub remediation_en: &'static str,
    /// mr-scanner plugin id this corresponds to, if any.
    pub mr_scanner_plugin: Option<&'static str>,
}

macro_rules! check {
    ($id:expr, $cat:expr, $sev:expr, $conf:expr, $en:expr, $ren:expr, $plugin:expr) => {
        CheckDef {
            id: $id,
            category: $cat,
            default_severity: $sev,
            base_confidence: $conf,
            title_en: $en,
            remediation_en: $ren,
            mr_scanner_plugin: $plugin,
        }
    };
}

use Category as C;
use Severity as S;

/// Every check the collectors below can emit. Keep in sync: a test asserts
/// every emitted finding id exists here and ids are unique.
pub const CATALOG: &[CheckDef] = &[
    // Headers (checks::audit_http_headers + audit_extra_headers here)
    check!("headers.hsts", C::Headers, S::High, 0.95, "Missing/weak Strict-Transport-Security", "Send HSTS with max-age >= 31536000 and includeSubDomains on HTTPS.", Some("securityheader")),
    check!("headers.csp", C::Headers, S::High, 0.95, "Missing/weak Content-Security-Policy", "Add a CSP without 'unsafe-inline'/'unsafe-eval' or wildcard script sources.", Some("securityheader")),
    check!("headers.x-content-type-options", C::Headers, S::Medium, 0.95, "Missing X-Content-Type-Options: nosniff", "Send X-Content-Type-Options: nosniff.", Some("securityheader")),
    check!("headers.framing", C::Headers, S::Medium, 0.95, "No framing protection (clickjacking)", "Send X-Frame-Options DENY/SAMEORIGIN or CSP frame-ancestors.", Some("securityheader")),
    check!("headers.referrer-policy", C::Headers, S::Low, 0.95, "Missing/unsafe Referrer-Policy", "Send Referrer-Policy: strict-origin-when-cross-origin or stricter.", Some("securityheader")),
    check!("headers.permissions-policy", C::Headers, S::Low, 0.95, "Missing Permissions-Policy", "Restrict camera/microphone/geolocation via Permissions-Policy.", Some("securityheader")),
    check!("headers.coop", C::Headers, S::Low, 0.95, "Missing Cross-Origin-Opener-Policy", "Send Cross-Origin-Opener-Policy: same-origin.", Some("securityheader")),
    check!("headers.coep-corp", C::Headers, S::Low, 0.9, "Missing COEP/CORP cross-origin isolation", "Consider Cross-Origin-Embedder-Policy and Cross-Origin-Resource-Policy.", Some("securityheader")),
    check!("headers.cors-wildcard", C::Headers, S::Medium, 0.9, "CORS allows any origin (*)", "Reflect only trusted origins instead of Access-Control-Allow-Origin: *.", Some("header")),
    check!("headers.cors-wildcard-credentials", C::Headers, S::High, 0.9, "CORS wildcard combined with credentials", "Never combine Allow-Origin: * (or reflected origin) with Allow-Credentials: true for untrusted origins.", Some("header")),
    check!("headers.server-disclosure", C::Headers, S::Low, 0.85, "Server/X-Powered-By version disclosure", "Remove version numbers and X-Powered-By.", Some("server")),
    check!("headers.no-status", C::Headers, S::Medium, 0.6, "No parseable HTTP status line", "Verify the service really speaks HTTP on this port.", Some("http")),
    check!("headers.other", C::Headers, S::Low, 0.8, "Other header finding", "Review the header finding.", Some("securityheader")),
    // TLS (tls::inspect_tls)
    check!("tls.expired", C::Tls, S::High, 0.98, "Certificate expired", "Renew the certificate and automate renewal.", Some("certificate")),
    check!("tls.not-yet-valid", C::Tls, S::High, 0.98, "Certificate not yet valid", "Check server clock and certificate start date.", Some("certificate")),
    check!("tls.expiring-soon", C::Tls, S::Medium, 0.98, "Certificate expires within 30 days", "Renew before expiry; enable auto-renewal alerts.", Some("certificate")),
    check!("tls.san-mismatch", C::Tls, S::High, 0.95, "Certificate does not cover this host (SAN mismatch)", "Install a certificate whose SAN covers this hostname.", Some("plugin.host.snisan")),
    check!("tls.self-signed", C::Tls, S::Medium, 0.7, "Self-signed certificate (issuer == subject heuristic)", "Use a CA-issued certificate for public services.", Some("certificate")),
    check!("tls.no-certificate", C::Tls, S::Medium, 0.6, "No certificate obtained from TLS probe", "Verify TLS is really served on this port.", Some("tls")),
    check!("tls.no-tls13", C::Tls, S::Low, 0.75, "TLS 1.3 not offered", "Enable TLS 1.3 on the server.", Some("tls")),
    check!("tls.weak-cipher", C::Tls, S::High, 0.9, "Weak cipher suite negotiated (RC4/DES/NULL/EXPORT)", "Disable RC4/DES/3DES/NULL/EXPORT cipher suites.", Some("tlsfingerprint")),
    check!("tls.chain-unverified", C::Tls, S::Info, 1.0, "Chain of trust not verified by this scanner", "Verify the chain with a full TLS client before trusting it.", Some("certificate")),
    check!("tls.chain-broken", C::Tls, S::High, 0.95, "Presented certificate chain is broken (issuer does not match next subject, duplicate, or unparseable entry)", "Serve the full chain in leaf-to-root order with each issuer matching the next subject.", Some("certificate")),
    check!("tls.chain-incomplete", C::Tls, S::Medium, 0.9, "Presented chain is incomplete (issuing CA not included)", "Include the intermediate CA certificates so clients can build the path.", Some("certificate")),
    check!("tls.intermediate-not-ca", C::Tls, S::High, 0.95, "Issuer certificate is not a CA (missing CA=true or keyCertSign, or path length exceeded)", "Use a proper CA intermediate with BasicConstraints CA=true and keyCertSign.", Some("certificate")),
    // DNS (dns::dns_consistency + checks::check_dns_transports)
    check!("dns.divergent", C::Dns, S::Medium, 0.85, "Resolvers disagree on addresses (possible filtering/spoofing)", "Compare answers per resolver; investigate divergent addresses.", Some("plugin.host.dnsconsistency")),
    check!("dns.single-resolver", C::Dns, S::Low, 0.5, "Only one resolver answered; consistency unproven", "Re-run with more reachable resolvers.", Some("dnsmulti")),
    check!("dns.no-answer", C::Dns, S::Medium, 0.7, "No resolver returned an address", "Check hostname spelling and resolver reachability.", Some("dns")),
    check!("dns.transport-unreachable", C::Dns, S::Low, 0.6, "DoH/DoT TCP port unreachable (protocol not verified)", "Check whether encrypted DNS is blocked on this network.", Some("plugin.host.dnstransport")),
    // Ports (portscan::scan_ports)
    check!("ports.sensitive-open", C::Ports, S::High, 0.95, "Sensitive service port open", "Close it, bind to loopback, or put it behind VPN/firewall.", Some("tcpconnect")),
    check!("ports.open", C::Ports, S::Info, 0.95, "Port open and reachable", "Confirm this service is intended to be reachable.", Some("tcpconnect")),
    check!("ports.filtered-ambiguous", C::Ports, S::Info, 0.35, "Port filtered/timeout (cannot distinguish filtered from down)", "Re-probe from another network to disambiguate.", Some("tcpconnect")),
    check!("ports.version-disclosure", C::Ports, S::Low, 0.8, "Banner discloses product/version", "Suppress version banners where possible.", Some("banner")),
    // Cookies (http::audit_cookies)
    check!("cookies.missing-secure", C::Cookies, S::Medium, 0.95, "Cookie missing Secure", "Set Secure so the cookie only travels over HTTPS.", Some("cookie")),
    check!("cookies.missing-httponly", C::Cookies, S::Medium, 0.95, "Cookie missing HttpOnly", "Set HttpOnly unless JavaScript must read it.", Some("cookie")),
    check!("cookies.missing-samesite", C::Cookies, S::Low, 0.95, "Cookie missing SameSite", "Set SameSite=Lax or Strict.", Some("cookie")),
    check!("cookies.samesite-none-insecure", C::Cookies, S::Medium, 0.95, "SameSite=None without Secure (rejected by browsers)", "Add Secure or use SameSite=Lax.", Some("cookie")),
    check!("cookies.prefix-violation", C::Cookies, S::Medium, 0.9, "__Host-/__Secure- cookie prefix rules violated", "__Secure- needs Secure; __Host- also needs Path=/ and no Domain.", Some("cookie")),
    // Wave 9 depth: headers
    check!("headers.cleartext-http", C::Headers, S::Medium, 0.9, "Plain HTTP serves content without redirecting to HTTPS", "Redirect HTTP to HTTPS (301/308) and enable HSTS.", Some("http")),
    check!("headers.redirect-downgrade", C::Headers, S::Medium, 0.9, "Redirect goes to plain http:// (downgrade)", "Redirect only to https:// URLs.", Some("redirect")),
    check!("headers.csp-report-only", C::Headers, S::Medium, 0.95, "CSP is report-only (not enforced)", "Move the policy to Content-Security-Policy once violations are clean.", Some("securityheader")),
    check!("headers.duplicate-security-header", C::Headers, S::Low, 0.9, "Duplicate/conflicting security header sent", "Send each security header exactly once with one value.", Some("header")),
    check!("headers.cache-control-missing", C::Headers, S::Info, 0.7, "No Cache-Control on response (caching policy unstated)", "State an explicit Cache-Control; use no-store for sensitive pages.", Some("header")),
    // Wave 9 depth: TLS
    check!("tls.old-protocol", C::Tls, S::High, 0.95, "Old TLS protocol negotiated (SSL/TLS 1.0/1.1)", "Disable SSLv3/TLS 1.0/1.1; require TLS 1.2+.", Some("tls")),
    check!("tls.no-forward-secrecy", C::Tls, S::Medium, 0.9, "Cipher without forward secrecy (static RSA key exchange)", "Prefer ECDHE/DHE cipher suites.", Some("tlsfingerprint")),
    check!("tls.weak-signature", C::Tls, S::High, 0.95, "Certificate signed with weak hash (MD5/SHA-1)", "Reissue with SHA-256 or stronger signature.", Some("certificate")),
    check!("tls.long-validity", C::Tls, S::Low, 0.9, "Certificate validity over 398 days", "Use shorter-lived certificates (<=398 days) with auto-renewal.", Some("certificate")),
    check!("tls.wildcard", C::Tls, S::Info, 0.95, "Wildcard certificate in use", "Confirm every subdomain sharing this key is equally trusted.", Some("certificate")),
    check!("tls.ca-leaf", C::Tls, S::Medium, 0.6, "Presented leaf certificate has CA flag set", "Serve a normal end-entity leaf; keep CA keys offline.", Some("certificate")),
    // Wave 9 depth: DNS / email auth
    check!("dns.private-address", C::Dns, S::Medium, 0.8, "Public hostname resolves to private/loopback address", "Investigate filtering, rebinding or split-horizon misconfiguration.", Some("plugin.host.dnsconsistency")),
    check!("dns.partial-resolver-failure", C::Dns, S::Low, 0.85, "Some resolvers failed while others answered", "Check whether specific resolvers are blocked on this network.", Some("dnsmulti")),
    check!("dns.spf-missing", C::Dns, S::Medium, 0.9, "No SPF record (anyone can spoof mail from this domain)", "Publish v=spf1 with your senders and -all.", Some("dns")),
    check!("dns.spf-weak", C::Dns, S::Medium, 0.9, "SPF ends with +all/?all or multiple SPF records", "End SPF with -all (or ~all) and keep exactly one SPF record.", Some("dns")),
    check!("dns.dmarc-missing", C::Dns, S::Medium, 0.9, "No DMARC record at _dmarc", "Publish v=DMARC1; p=quarantine or reject with reporting.", Some("dns")),
    check!("dns.dmarc-none", C::Dns, S::Low, 0.9, "DMARC policy is p=none (monitoring only, no protection)", "Move to p=quarantine then p=reject after reviewing reports.", Some("dns")),
    check!("dns.email-auth-unproven", C::Dns, S::Info, 0.5, "SPF/DMARC could not be proven (resolver query failed)", "Re-run with a reachable resolver before concluding records are missing.", Some("dns")),
    // Wave 9 depth: ports / cookies / watch
    check!("ports.many-open", C::Ports, S::Low, 0.95, "Many open ports (large attack surface)", "Close everything not intentionally public; firewall the rest.", Some("tcpconnect")),
    check!("cookies.long-lived", C::Cookies, S::Low, 0.9, "Cookie lives over 400 days (or session cookie over 30 days)", "Shorten Max-Age; rotate session identifiers.", Some("cookie")),
    check!("watch.uptime-down", C::Watch, S::High, 0.95, "Watched target confirmed DOWN", "Check the service, port and network path.", None),
    check!("watch.uptime-recovered", C::Watch, S::Info, 0.95, "Watched target recovered (UP again)", "No action; confirm the outage cause is understood.", None),
    check!("watch.cert-check-failed", C::Watch, S::Medium, 0.7, "Certificate watch check failed", "Verify TLS is served and reachable on the watched port.", None),
    check!("watch.cert-changed", C::Watch, S::Medium, 0.9, "Certificate issuer/SAN changed unexpectedly", "If you did not renew/change it, investigate the server immediately.", None),
    // Wave 11 depth: headers
    check!("headers.csp-incomplete-directives", C::Headers, S::Low, 0.9, "CSP lacks object-src/base-uri hardening", "Add object-src 'none' and base-uri 'self' (base-uri has no default-src fallback).", Some("securityheader")),
    check!("headers.cache-control-sensitive", C::Headers, S::Medium, 0.9, "Response sets a cookie but allows shared/public caching", "Use Cache-Control: private, no-store on responses that set cookies or carry account data.", Some("header")),
    check!("headers.content-type-missing", C::Headers, S::Low, 0.9, "Successful response has no Content-Type", "Send an explicit Content-Type so browsers do not sniff the body type.", Some("header")),
    // Wave 11 depth: TLS chain / key / usage
    check!("tls.no-san", C::Tls, S::Medium, 0.95, "Certificate has no Subject Alternative Name (CN-only)", "Reissue with SAN entries; browsers ignore the CN and reject CN-only certificates.", Some("certificate")),
    check!("tls.weak-key", C::Tls, S::High, 0.95, "Weak public key (RSA/DSA under 2048 bits or EC under P-256)", "Reissue with RSA-2048+ or EC P-256+ keys.", Some("certificate")),
    check!("tls.eku-not-serverauth", C::Tls, S::High, 0.95, "ExtendedKeyUsage present without serverAuth", "Reissue for TLS server authentication (EKU serverAuth) or remove the EKU extension.", Some("certificate")),
    check!("tls.chain-cert-expired", C::Tls, S::High, 0.95, "Intermediate/root certificate in the presented chain is expired or not yet valid", "Serve a chain whose every certificate is inside its validity window; renew the issuing CA path.", Some("certificate")),
    // Wave 11 depth: DNS / email auth
    check!("dns.reserved-address", C::Dns, S::Medium, 0.85, "Public hostname resolves to a reserved/documentation/CGNAT address", "Investigate filtering or a bogus answer; real services do not live on reserved ranges.", Some("plugin.host.dnsconsistency")),
    check!("dns.spf-lookup-limit", C::Dns, S::Medium, 0.9, "SPF needs more than 10 DNS lookups (permerror, SPF fails open)", "Flatten includes and remove ptr/a/mx mechanisms until lookups are 10 or fewer.", Some("dns")),
    check!("dns.dmarc-multiple", C::Dns, S::Medium, 0.9, "Multiple DMARC records (receivers ignore DMARC entirely)", "Keep exactly one v=DMARC1 TXT record at _dmarc.", Some("dns")),
    check!("dns.dmarc-partial", C::Dns, S::Low, 0.9, "DMARC only partially enforced (pct below 100 or weaker subdomain policy)", "Raise pct to 100 and set sp to match p once reports are clean.", Some("dns")),
    // Wave 11 depth: ports
    check!("ports.database-open", C::Ports, S::High, 0.9, "Database port open", "Bind the database to loopback/private interfaces or put it behind VPN/firewall with authentication.", Some("tcpconnect")),
    check!("ports.remote-access-open", C::Ports, S::High, 0.9, "Remote-access/admin port open (Telnet/RDP/VNC/SMB/WinRM class)", "Close it to untrusted networks; require VPN plus strong authentication.", Some("tcpconnect")),
    check!("ports.banner-mismatch", C::Ports, S::Low, 0.8, "Banner identifies a different service than the port implies", "Confirm what really runs here; unexpected services on standard ports hide misconfiguration.", Some("banner")),
    // Wave 11 depth: cookies
    check!("cookies.samesite-invalid", C::Cookies, S::Low, 0.95, "SameSite value is not Lax/Strict/None (browsers ignore it)", "Set SameSite=Lax, Strict, or None with Secure.", Some("cookie")),
    check!("cookies.duplicate-name", C::Cookies, S::Low, 0.9, "Same cookie name set more than once in one response", "Set each cookie once; duplicates with different Path/Domain confuse sessions.", Some("cookie")),
    // Wave 12 depth: headers / cookies
    check!("headers.vary-origin-missing", C::Headers, S::Medium, 0.85, "CORS origin-specific response without Vary: Origin (cache poisoning risk)", "Send Vary: Origin whenever Access-Control-Allow-Origin depends on the request Origin.", Some("header")),
    check!("headers.hsts-preload-ineligible", C::Headers, S::Low, 0.95, "HSTS preload token present but preload requirements not met", "For preload eligibility send max-age >= 31536000, includeSubDomains and preload together.", Some("securityheader")),
    check!("cookies.partitioned-without-secure", C::Cookies, S::Medium, 0.95, "Partitioned cookie without Secure (browsers reject it)", "Add Secure (and SameSite=None) to Partitioned cookies, or drop Partitioned.", Some("cookie")),
    // Wave 13 depth: headers / cookies / DNS
    check!("headers.set-cookie-cleartext", C::Headers, S::High, 0.95, "Cookie set over plain HTTP (session injection/hijack surface)", "Serve cookies only over HTTPS with Secure; redirect HTTP before setting any cookie.", Some("cookie")),
    check!("headers.cors-credentialed-wildcard-preflight", C::Headers, S::Low, 0.9, "Credentialed CORS preflight uses wildcard Allow-Methods/Allow-Headers (browsers treat * literally)", "List explicit methods and headers when Access-Control-Allow-Credentials is true.", Some("header")),
    check!("headers.legacy-xss-protection", C::Headers, S::Low, 0.9, "Legacy X-XSS-Protection auditor enabled (can introduce XSS in old browsers)", "Send X-XSS-Protection: 0 and rely on Content-Security-Policy.", Some("securityheader")),
    check!("cookies.partitioned-without-samesite-none", C::Cookies, S::Medium, 0.95, "Partitioned cookie without SameSite=None (browsers reject it)", "Set SameSite=None with Secure on Partitioned cookies, or drop Partitioned.", Some("cookie")),
    check!("dns.dmarc-no-reporting", C::Dns, S::Low, 0.9, "DMARC record has no rua reporting address (spoofing stays invisible)", "Add rua=mailto:dmarc@example.com to receive aggregate DMARC reports.", Some("dns")),
    // Wave 16 depth: headers (smuggling ambiguity, cleartext auth, CSP/CORS gaps)
    check!("headers.basic-auth-cleartext", C::Headers, S::High, 0.95, "HTTP Basic authentication offered over plain HTTP (credentials are base64, not encrypted)", "Serve authentication only over HTTPS; Basic over plain HTTP exposes reusable passwords to the network.", Some("http")),
    check!("headers.duplicate-content-length", C::Headers, S::Medium, 0.95, "Duplicate Content-Length headers (request/response smuggling ambiguity)", "Send exactly one Content-Length; intermediaries disagree on duplicates and that disagreement is smuggling surface.", Some("header")),
    check!("headers.te-and-content-length", C::Headers, S::Medium, 0.9, "Transfer-Encoding and Content-Length both present (smuggling ambiguity)", "Send one body-framing header only; when both appear, different hops frame the body differently.", Some("header")),
    check!("headers.csp-form-action-missing", C::Headers, S::Low, 0.9, "CSP has no form-action directive (forms can submit to any origin)", "Add form-action 'self' (it has no default-src fallback) so injected forms cannot exfiltrate to attacker origins.", Some("securityheader")),
    check!("headers.csp-report-cleartext", C::Headers, S::Low, 0.95, "CSP violation reports are sent to a plain http:// endpoint", "Use an https:// report-uri endpoint; cleartext reports leak URLs and can be forged or suppressed.", Some("securityheader")),
    check!("headers.cors-allow-private-network", C::Headers, S::Low, 0.9, "CORS allows private-network access (Access-Control-Allow-Private-Network: true)", "Only opt in to private-network access for origins that must reach local devices; it lets public sites probe the LAN.", Some("header")),
    check!("headers.allow-trace-method", C::Headers, S::Medium, 0.7, "TRACE/TRACK method advertised in Allow (cross-site tracing surface)", "Disable TRACE/TRACK on the server and stop advertising it; it can echo credential headers back to scripts.", Some("http")),
    // Wave 16 depth: cookies / DNS / TLS / ports
    check!("cookies.domain-attribute", C::Cookies, S::Info, 0.95, "Cookie Domain attribute shares it with every subdomain", "Omit Domain for host-only cookies; set it only when subdomains genuinely must share the cookie.", Some("cookie")),
    check!("dns.spf-broad-sender", C::Dns, S::High, 0.95, "SPF authorizes a /0 network (every host on the internet may send as this domain)", "Remove ip4:0.0.0.0/0 / ip6:::/0 mechanisms; list only real sending networks and end with -all.", Some("dns")),
    check!("dns.dmarc-policy-invalid", C::Dns, S::Medium, 0.95, "DMARC p= policy is missing or not none/quarantine/reject (receivers ignore the record)", "Set exactly p=none, p=quarantine or p=reject; any other value disables DMARC protection.", Some("dns")),
    check!("dns.dmarc-invalid-reporting", C::Dns, S::Low, 0.9, "DMARC rua reporting address is not a mailto: URI (reports never arrive)", "Use rua=mailto:dmarc@example.com; non-mailto reporting addresses receive no aggregate reports.", Some("dns")),
    check!("tls.key-usage-not-server", C::Tls, S::High, 0.95, "KeyUsage extension permits neither digitalSignature nor RSA keyEncipherment (browsers reject this leaf for TLS)", "Reissue the leaf with KeyUsage digitalSignature (plus keyEncipherment for RSA key exchange), or omit KeyUsage.", Some("certificate")),
    check!("ports.cleartext-protocol-open", C::Ports, S::Medium, 0.9, "Cleartext credential protocol open (FTP/Telnet/POP3/IMAP/LDAP class)", "Replace with the encrypted variant (SFTP/SSH/POP3S/IMAPS/LDAPS) or restrict to trusted networks; passwords cross in clear.", Some("tcpconnect")),
];

pub fn lookup(id: &str) -> Option<&'static CheckDef> {
    CATALOG.iter().find(|c| c.id == id)
}

pub fn by_category(category: Category) -> Vec<&'static CheckDef> {
    CATALOG.iter().filter(|c| c.category == category).collect()
}

/// Catalog self-check: unique ids, sane confidence, English text present.
/// A failure is an internal invariant break and records one
/// `catalog_validate` particle in the bug monitor.
pub fn validate_catalog() -> Result<(), String> {
    validate_catalog_monitored(crate::monitor::default_monitor().as_ref())
}

/// [`validate_catalog`] recording into an explicit monitor.
pub fn validate_catalog_with_monitor(
    monitor: &unified_core::bug_monitor::BugMonitor,
) -> Result<(), String> {
    validate_catalog_monitored(Some(monitor))
}

fn validate_catalog_monitored(
    monitor: Option<&unified_core::bug_monitor::BugMonitor>,
) -> Result<(), String> {
    let result = validate_catalog_inner();
    if let Err(e) = &result {
        let f = crate::monitor::failure(
            "SCANNER_CATALOG_INTERNAL_ERROR",
            unified_core::bug_monitor::CauseCategory::Internal,
            false,
            unified_core::bug_monitor::Outcome::Failed,
            Some(e.clone()),
            unified_core::bug_monitor::NextStep::english(
                "The check catalog is broken (internal invariant); send this bug file back so it can be fixed.",
            ),
        );
        crate::monitor::record_failure(monitor, None, "catalog_validate", None, &f, |ev| ev);
    }
    result
}

fn validate_catalog_inner() -> Result<(), String> {
    let mut seen = std::collections::BTreeSet::new();
    for def in CATALOG {
        if !seen.insert(def.id) {
            return Err(format!("catalog: duplicate id {}", def.id));
        }
        if !(0.0..=1.0).contains(&def.base_confidence) {
            return Err(format!("catalog: {} confidence out of range", def.id));
        }
        if def.title_en.is_empty() || def.remediation_en.is_empty() {
            return Err(format!("catalog: {} missing English text", def.id));
        }
        // Product surface is English only: catalog text must be ASCII.
        if !def.title_en.is_ascii() || !def.remediation_en.is_ascii() {
            return Err(format!("catalog: {} en text is not ASCII", def.id));
        }
        if !def.id.starts_with(def.category.label_en()) {
            return Err(format!("catalog: {} id/category mismatch", def.id));
        }
        if !def.id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-') {
            return Err(format!("catalog: {} id charset", def.id));
        }
        if def.base_confidence < 0.30 {
            return Err(format!("catalog: {} base confidence too low to calibrate", def.id));
        }
        if def.title_en.len() < 12 || def.remediation_en.len() < 20 {
            return Err(format!("catalog: {} English text too thin to act on", def.id));
        }
    }
    for category in Category::ALL {
        if by_category(category).is_empty() {
            return Err(format!("catalog: empty category {}", category.label_en()));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Finding {
    pub check_id: String,
    pub category: Category,
    /// Severity after calibration (what reports sort/show).
    pub severity: Severity,
    pub raw_severity: Severity,
    /// 0..1 observation confidence.
    pub confidence: f64,
    pub evidence: String,
    pub title_en: String,
    pub remediation_en: String,
}

/// Evidence is attacker-influenced (banners, header values, DNS text):
/// strip control characters so a banner cannot forge report lines or
/// break CSV/JSON structure, and cap length so one value cannot flood
/// the report. Applied to every finding at construction time.
pub fn sanitize_evidence(text: &str) -> String {
    let mut out = String::with_capacity(text.len().min(256));
    let mut last_space = false;
    let mut kept = 0usize;
    for ch in text.chars() {
        let ch = if ch.is_control() { ' ' } else { ch };
        if ch == ' ' && last_space {
            continue;
        }
        last_space = ch == ' ';
        if kept >= 240 {
            out.push_str("...");
            break;
        }
        kept += 1;
        out.push(ch);
    }
    out.trim().to_string()
}

fn make_finding(
    id: &str,
    raw: Severity,
    confidence: f64,
    evidence: impl Into<String>,
    exposure: Exposure,
) -> Finding {
    let def = lookup(id).unwrap_or_else(|| lookup("headers.other").expect("catalog"));
    let confidence = if confidence.is_finite() { confidence.clamp(0.0, 1.0) } else { 0.0 };
    Finding {
        check_id: def.id.to_string(),
        category: def.category,
        severity: calibrate(raw, confidence, def.category, exposure),
        raw_severity: raw,
        confidence,
        evidence: sanitize_evidence(&evidence.into()),
        title_en: def.title_en.to_string(),
        remediation_en: def.remediation_en.to_string(),
    }
}

/// Dedupe identical (check, evidence) pairs and sort worst-first,
/// then by confidence, then id — stable report order.
pub fn finalize(mut findings: Vec<Finding>) -> Vec<Finding> {
    findings.sort_by(|a, b| {
        b.severity
            .rank()
            .cmp(&a.severity.rank())
            .then(b.confidence.partial_cmp(&a.confidence).unwrap_or(std::cmp::Ordering::Equal))
            .then(a.check_id.cmp(&b.check_id))
            .then(a.evidence.cmp(&b.evidence))
    });
    findings.dedup_by(|a, b| a.check_id == b.check_id && a.evidence == b.evidence);
    findings
}

/// Saturating 0..100 risk: many small findings cannot exceed a few
/// certain High ones, and the score never claims more than 100.
/// Wave-11 accuracy: repeats of the *same* check (twenty cookies
/// missing HttpOnly) count with diminishing returns (full, 1/2, 1/4,
/// ... within the check) instead of linearly, so repetition of one
/// defect cannot outrank distinct severe defects. Non-finite
/// confidences contribute nothing.
pub fn risk_score(findings: &[Finding]) -> u8 {
    let mut by_check: BTreeMap<&str, Vec<f64>> = BTreeMap::new();
    for f in findings {
        let conf = if f.confidence.is_finite() { f.confidence.clamp(0.0, 1.0) } else { 0.0 };
        by_check.entry(f.check_id.as_str()).or_default()
            .push(f.severity.weight() * conf);
    }
    let mut load = 0.0f64;
    for weights in by_check.values_mut() {
        weights.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
        for (i, w) in weights.iter().enumerate() {
            load += w * 0.5f64.powi(i.min(10) as i32);
        }
    }
    (100.0 * (1.0 - (-load / 25.0).exp())).round().clamp(0.0, 100.0) as u8
}

/// Median finding confidence (0 when none); complements the mean, which
/// a few certain findings can pull up over many guesses.
pub fn confidence_median(findings: &[Finding]) -> f64 {
    let mut values: Vec<f64> = findings.iter()
        .map(|f| if f.confidence.is_finite() { f.confidence.clamp(0.0, 1.0) } else { 0.0 })
        .collect();
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mid = values.len() / 2;
    if values.len() % 2 == 1 { values[mid] } else { (values[mid - 1] + values[mid]) / 2.0 }
}

/// Plain-English confidence band for report readers.
pub fn confidence_band(mean: f64) -> &'static str {
    if !mean.is_finite() || mean < 0.40 {
        "low"
    } else if mean < 0.70 {
        "moderate"
    } else if mean < 0.90 {
        "high"
    } else {
        "very high"
    }
}

/// Deduplicated remediation steps for the worst actionable findings,
/// in report order — the "fix these first" list.
pub fn fix_first(findings: &[Finding], limit: usize) -> Vec<String> {
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for f in findings.iter().filter(|f| f.severity.rank() >= S::Low.rank()) {
        if seen.insert(f.check_id.clone()) {
            out.push(format!("[{}] {}: {}", f.severity.label_en(), f.title_en, f.remediation_en));
            if out.len() >= limit {
                break;
            }
        }
    }
    out
}

pub fn counts_by_category(findings: &[Finding]) -> BTreeMap<&'static str, usize> {
    let mut counts = BTreeMap::new();
    for cat in Category::ALL {
        counts.insert(cat.label_en(), findings.iter().filter(|f| f.category == cat).count());
    }
    counts
}

/// (mean, min, low-confidence count <0.40) over findings; (0,0,0) if none.
pub fn confidence_stats(findings: &[Finding]) -> (f64, f64, usize) {
    if findings.is_empty() { return (0.0, 0.0, 0); }
    let clean = |f: &Finding| if f.confidence.is_finite() { f.confidence.clamp(0.0, 1.0) } else { 0.0 };
    let mean = findings.iter().map(clean).sum::<f64>() / findings.len() as f64;
    let min = findings.iter().map(clean).fold(1.0f64, f64::min);
    let low = findings.iter().filter(|f| clean(f) < 0.40).count();
    (mean, min, low)
}

pub fn counts_by_severity(findings: &[Finding]) -> BTreeMap<&'static str, usize> {
    let mut counts = BTreeMap::new();
    for sev in [S::High, S::Medium, S::Low, S::Info] {
        counts.insert(sev.label_en(), findings.iter().filter(|f| f.severity == sev).count());
    }
    counts
}

// ---------------------------------------------------------------------------
// Collectors
// ---------------------------------------------------------------------------

fn header_check_id(header: &str) -> &'static str {
    match header {
        "Strict-Transport-Security" => "headers.hsts",
        "Content-Security-Policy" => "headers.csp",
        "X-Content-Type-Options" => "headers.x-content-type-options",
        "X-Frame-Options" => "headers.framing",
        "Referrer-Policy" => "headers.referrer-policy",
        "Permissions-Policy" => "headers.permissions-policy",
        "Cross-Origin-Opener-Policy" => "headers.coop",
        "Server" | "X-Powered-By" => "headers.server-disclosure",
        "Status-Line" => "headers.no-status",
        _ => "headers.other",
    }
}

pub fn findings_from_headers(audit: &HeaderAudit, exposure: Exposure) -> Vec<Finding> {
    audit
        .findings
        .iter()
        .map(|f| {
            let id = header_check_id(&f.header);
            let conf = lookup(id).map(|d| d.base_confidence).unwrap_or(0.8);
            make_finding(id, f.severity, conf, format!("{}: {}", f.header, f.message), exposure)
        })
        .collect()
}

/// Extra header checks the base audit does not cover: CORS, COEP/CORP.
/// Works on a raw response; header block only, body never inspected.
pub fn audit_extra_headers(raw: &str, exposure: Exposure) -> Vec<Finding> {
    // Interim-only capture: no final response, so no header
    // findings at all (missing COEP/CORP/Cache-Control against a
    // 103 Early Hints block would be invented evidence).
    if crate::checks::skip_interim_blocks_str(raw).1.is_some() {
        return Vec::new();
    }
    // Final response status (interim 1xx blocks skipped).
    let status = crate::checks::audit_http_headers(raw).status;
    audit_extra_header_pairs_status(&crate::http::sanitized_headers(raw), status, exposure)
}

/// Extra checks over sanitized header pairs (the live-audit path: CORS,
/// COEP/CORP, CSP report-only, duplicate security headers, cache policy).
pub fn audit_extra_header_pairs(headers: &[(String, String)], exposure: Exposure) -> Vec<Finding> {
    audit_extra_header_pairs_status(headers, None, exposure)
}

fn audit_extra_header_pairs_status(
    headers: &[(String, String)],
    status: Option<u16>,
    exposure: Exposure,
) -> Vec<Finding> {
    let headers: Vec<(String, String)> = headers.to_vec();
    let get = |name: &str| headers.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str());
    let mut out = Vec::new();
    if let Some(acao) = get("access-control-allow-origin") {
        let credentials = get("access-control-allow-credentials")
            .map(|v| v.trim().eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        // Origin-specific ACAO without Vary: Origin lets a shared
        // cache replay one origin's CORS grant to another.
        let acao_trimmed = acao.trim();
        if acao_trimmed != "*" {
            let vary_ok = headers.iter()
                .filter(|(n, _)| n == "vary")
                .any(|(_, v)| {
                    v.split(',').any(|t| {
                        let t = t.trim();
                        t.eq_ignore_ascii_case("origin") || t == "*"
                    })
                });
            if !vary_ok {
                out.push(make_finding("headers.vary-origin-missing", S::Medium, 0.85,
                    format!("Access-Control-Allow-Origin: {acao_trimmed} without Vary: Origin"),
                    exposure));
            }
        }
        if acao.trim() == "*" && credentials {
            out.push(make_finding("headers.cors-wildcard-credentials", S::High, 0.9,
                "Access-Control-Allow-Origin: * with Allow-Credentials: true", exposure));
        } else if acao.trim() == "*" {
            out.push(make_finding("headers.cors-wildcard", S::Medium, 0.9,
                "Access-Control-Allow-Origin: *", exposure));
        } else if credentials && acao.trim().eq_ignore_ascii_case("null") {
            out.push(make_finding("headers.cors-wildcard-credentials", S::High, 0.85,
                "Access-Control-Allow-Origin: null with Allow-Credentials: true", exposure));
        }
    }
    // Credentialed preflight wildcards (wave 13): with credentials,
    // browsers treat Allow-Methods/Allow-Headers "*" as a literal
    // method/header name, so the intended grant silently fails (and
    // the configuration misleads operators). Without credentials a
    // wildcard preflight is a legitimate public-API shape.
    {
        let credentials = get("access-control-allow-credentials")
            .map(|v| v.trim().eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        if credentials {
            let wild: Vec<&str> = ["access-control-allow-methods", "access-control-allow-headers"]
                .into_iter()
                .filter(|name| {
                    headers.iter().filter(|(n, _)| n == name)
                        .any(|(_, v)| v.split(',').any(|t| t.trim() == "*"))
                })
                .collect();
            if !wild.is_empty() {
                out.push(make_finding("headers.cors-credentialed-wildcard-preflight",
                    S::Low, 0.9,
                    format!("{}: * with Allow-Credentials: true", wild.join(", ")),
                    exposure));
            }
        }
    }
    // Legacy XSS auditor enabled (wave 13). "0" (disabled) and an
    // absent header are the safe shapes and never flag.
    if let Some(v) = get("x-xss-protection") {
        if v.trim().starts_with('1') {
            out.push(make_finding("headers.legacy-xss-protection", S::Low, 0.9,
                format!("X-XSS-Protection: {}", v.trim()), exposure));
        }
    }
    let mut missing_iso = Vec::new();
    // Value-aware (wave 12): COEP unsafe-none and CORP
    // cross-origin are the defaults and isolate nothing.
    let coep_ok = get("cross-origin-embedder-policy")
        .map(|v| v.trim().to_ascii_lowercase())
        .is_some_and(|v| v.starts_with("require-corp") || v.starts_with("credentialless"));
    if !coep_ok {
        missing_iso.push("Cross-Origin-Embedder-Policy (require-corp/credentialless)");
    }
    let corp_ok = get("cross-origin-resource-policy")
        .map(|v| v.trim().to_ascii_lowercase())
        .is_some_and(|v| v == "same-origin" || v == "same-site");
    if !corp_ok {
        missing_iso.push("Cross-Origin-Resource-Policy (same-origin/same-site)");
    }
    if !missing_iso.is_empty() {
        out.push(make_finding("headers.coep-corp", S::Low, 0.9,
            format!("missing {}", missing_iso.join(", ")), exposure));
    }
    if get("content-security-policy").is_none()
        && get("content-security-policy-report-only").is_some()
    {
        out.push(make_finding("headers.csp-report-only", S::Medium, 0.95,
            "Content-Security-Policy-Report-Only present, enforcing CSP absent", exposure));
    }
    for name in ["strict-transport-security", "content-security-policy",
                 "x-frame-options", "x-content-type-options", "referrer-policy",
                 "permissions-policy", "cross-origin-opener-policy",
                 "cross-origin-embedder-policy", "cross-origin-resource-policy",
                 "access-control-allow-origin", "cache-control"] {
        let values: Vec<&str> = headers.iter()
            .filter(|(n, _)| n == name).map(|(_, v)| v.as_str()).collect();
        if values.len() > 1 {
            let conflicting = values.windows(2).any(|w| w[0] != w[1]);
            out.push(make_finding("headers.duplicate-security-header",
                if conflicting { S::Medium } else { S::Low }, 0.9,
                format!("{name} sent {} times{}", values.len(),
                    if conflicting { " with conflicting values" } else { "" }), exposure));
        }
    }
    if get("cache-control").is_none() {
        out.push(make_finding("headers.cache-control-missing", S::Info, 0.7,
            "no Cache-Control header", exposure));
    }
    // Shared-cacheable response that sets a cookie: a CDN/proxy may
    // store and replay one user's response (and Set-Cookie) to others.
    if let Some(cc) = get("cache-control") {
        let cc = cc.to_ascii_lowercase();
        let directives: Vec<&str> = cc.split(',').map(|d| d.trim()).collect();
        // no-store/private win over public for shared caches;
        // s-maxage=0 means immediately stale, not shared-cacheable.
        let shared = !directives.iter().any(|d| *d == "no-store" || *d == "private")
            && directives.iter().any(|d| {
                *d == "public"
                    || d.strip_prefix("s-maxage=")
                        .and_then(|n| n.parse::<u64>().ok())
                        .is_some_and(|n| n > 0)
            });
        if shared && get("set-cookie").is_some() {
            out.push(make_finding("headers.cache-control-sensitive", S::Medium, 0.9,
                format!("Cache-Control: {} on a response that sets a cookie", cc.trim()),
                exposure));
        }
    }
    // CSP hardening directives with no useful fallback: base-uri never
    // falls back to default-src; object-src only falls back when a
    // default-src exists at all.
    if let Some(csp) = get("content-security-policy") {
        let directives: Vec<Vec<&str>> = csp.split(';')
            .map(|d| d.split_whitespace().collect())
            .filter(|d: &Vec<&str>| !d.is_empty())
            .collect();
        let has = |name: &str| {
            directives.iter().any(|d| d[0].eq_ignore_ascii_case(name))
        };
        // Present-but-wildcard is not hardening (wave 12).
        let wildcard_directive = |name: &str| {
            directives.iter().any(|d| {
                d[0].eq_ignore_ascii_case(name)
                    && d[1..].iter().any(|t| *t == "*" || t.eq_ignore_ascii_case("https:"))
            })
        };
        let mut missing = Vec::new();
        if !has("base-uri") || wildcard_directive("base-uri") {
            missing.push("base-uri (absent or wildcard)");
        }
        if (!has("object-src") && !has("default-src"))
            || wildcard_directive("object-src")
        {
            missing.push("object-src (absent without default-src fallback, or wildcard)");
        }
        if !missing.is_empty() {
            out.push(make_finding("headers.csp-incomplete-directives", S::Low, 0.9,
                format!("CSP missing {}", missing.join(", ")), exposure));
        }
    }
    // HSTS preload token without the preload requirements: the
    // submission is rejected and the token misleads operators.
    if let Some(hsts) = get("strict-transport-security") {
        let lower = hsts.to_ascii_lowercase();
        let parts: Vec<&str> = lower.split(';').map(|p| p.trim()).collect();
        if parts.contains(&"preload") {
            let max_age = parts.iter().find_map(|p| {
                p.strip_prefix("max-age=")
                    .and_then(|n| n.trim().parse::<u64>().ok())
            });
            let eligible = max_age.is_some_and(|age| age >= 31_536_000)
                && parts.contains(&"includesubdomains");
            if !eligible {
                out.push(make_finding("headers.hsts-preload-ineligible", S::Low, 0.95,
                    format!("Strict-Transport-Security: {} claims preload without max-age >= 31536000 and includeSubDomains", hsts.trim()),
                    exposure));
            }
        }
    }
    // 2xx with a body but no Content-Type invites MIME sniffing.
    // 204 has no body by definition; status unknown (pairs-only path)
    // is not claimed either way.
    if matches!(status, Some(200..=299)) && status != Some(204)
        && get("content-type").is_none()
    {
        out.push(make_finding("headers.content-type-missing", S::Low, 0.9,
            format!("HTTP {} response has no Content-Type", status.unwrap_or(0)), exposure));
    }
    // Wave 16: body-framing ambiguity (smuggling surface). Multiple
    // Content-Length header lines, or one line combining differing
    // values, leave hops disagreeing about where the body ends. A
    // single line repeating the identical value ("2, 2") is the
    // RFC 9112 combined form and is not flagged.
    {
        let cl_values: Vec<&str> = headers.iter()
            .filter(|(n, _)| n == "content-length").map(|(_, v)| v.as_str()).collect();
        let distinct: std::collections::BTreeSet<&str> = cl_values.iter()
            .flat_map(|v| v.split(',').map(str::trim)).collect();
        if cl_values.len() > 1 || distinct.len() > 1 {
            out.push(make_finding("headers.duplicate-content-length",
                if distinct.len() > 1 { S::High } else { S::Medium }, 0.95,
                format!("Content-Length sent {} time(s) with value(s) {:?}",
                    cl_values.len(), distinct),
                exposure));
        }
        // Transfer-Encoding (other than identity) plus Content-Length:
        // RFC 9112 says Content-Length is ignored, but not every hop
        // agrees, which is exactly the smuggling disagreement.
        let te_active = headers.iter()
            .filter(|(n, _)| n == "transfer-encoding")
            .any(|(_, v)| v.split(',').any(|t| {
                let t = t.trim().to_ascii_lowercase();
                !t.is_empty() && t != "identity"
            }));
        if te_active && !cl_values.is_empty() {
            out.push(make_finding("headers.te-and-content-length", S::Medium, 0.9,
                format!("Transfer-Encoding: {} together with Content-Length: {}",
                    get("transfer-encoding").unwrap_or(""), cl_values[0]),
                exposure));
        }
    }
    // Wave 16: CSP form-action has no default-src fallback, and a
    // cleartext report-uri leaks/forges violation reports. Only an
    // enforcing CSP is judged; report-only has its own check.
    if let Some(csp) = get("content-security-policy") {
        let directives: Vec<Vec<&str>> = csp.split(';')
            .map(|d| d.split_whitespace().collect())
            .filter(|d: &Vec<&str>| !d.is_empty())
            .collect();
        if !directives.iter().any(|d| d[0].eq_ignore_ascii_case("form-action")) {
            out.push(make_finding("headers.csp-form-action-missing", S::Low, 0.9,
                "CSP has no form-action directive; forms may submit to any origin",
                exposure));
        }
        let cleartext_report: Vec<&str> = directives.iter()
            .filter(|d| d[0].eq_ignore_ascii_case("report-uri"))
            .flat_map(|d| d[1..].iter().copied())
            .filter(|t| t.to_ascii_lowercase().starts_with("http://"))
            .collect();
        if !cleartext_report.is_empty() {
            out.push(make_finding("headers.csp-report-cleartext", S::Low, 0.95,
                format!("CSP report-uri {} is plain http://", cleartext_report.join(", ")),
                exposure));
        }
    }
    // Wave 16: private-network access opt-in. Only an explicit true
    // counts; absent/false is the safe default and never flags.
    if get("access-control-allow-private-network")
        .map(|v| v.trim().eq_ignore_ascii_case("true")).unwrap_or(false)
    {
        out.push(make_finding("headers.cors-allow-private-network", S::Low, 0.9,
            "Access-Control-Allow-Private-Network: true lets public origins reach private-network targets",
            exposure));
    }
    // Wave 16: TRACE/TRACK advertised. Advertisement is not proof the
    // method is enabled, hence Medium severity at 0.7 confidence;
    // a method list without TRACE/TRACK never flags.
    {
        let advertised: Vec<String> = ["allow", "access-control-allow-methods"].iter()
            .flat_map(|name| headers.iter().filter(move |(n, _)| n == name))
            .flat_map(|(_, v)| v.split(',').map(|t| t.trim().to_ascii_uppercase())
                .collect::<Vec<_>>())
            .filter(|m| m == "TRACE" || m == "TRACK")
            .collect();
        if !advertised.is_empty() {
            out.push(make_finding("headers.allow-trace-method", S::Medium, 0.7,
                format!("Allow advertises {} (verify TRACE is disabled on the server)",
                    advertised.join(", ")),
                exposure));
        }
    }
    out
}

fn is_session_like(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    ["sess", "auth", "token", "jwt", "login", "sid"].iter().any(|k| n.contains(k))
}

pub fn findings_from_cookies(cookies: &[CookieFinding], exposure: Exposure) -> Vec<Finding> {
    let mut out = Vec::new();
    for cookie in cookies {
        // Session-like cookies carry account access: upgrade one step.
        let bump = if is_session_like(&cookie.name) { 1 } else { 0 };
        let sev = |base: Severity| Severity::from_rank((base.rank() + bump).min(3));
        if !cookie.secure {
            out.push(make_finding("cookies.missing-secure", sev(S::Medium), 0.95,
                format!("cookie {} has no Secure", cookie.name), exposure));
        }
        if !cookie.http_only {
            out.push(make_finding("cookies.missing-httponly", sev(S::Medium), 0.95,
                format!("cookie {} has no HttpOnly", cookie.name), exposure));
        }
        if cookie.partitioned && !cookie.secure {
            out.push(make_finding("cookies.partitioned-without-secure", sev(S::Medium), 0.95,
                format!("cookie {} is Partitioned without Secure; browsers reject it", cookie.name), exposure));
        }
        if cookie.partitioned && cookie.same_site.as_deref() != Some("none") {
            out.push(make_finding("cookies.partitioned-without-samesite-none", sev(S::Medium), 0.95,
                format!("cookie {} is Partitioned without SameSite=None; browsers reject it", cookie.name), exposure));
        }
        // Wave 16: Domain widens a host-only cookie to every
        // subdomain, so any compromised subdomain can read/overwrite
        // it. Info by default; session-like names upgrade one step.
        // (A __Host- cookie with Domain also trips prefix-violation.)
        if cookie.domain_present && !cookie.name.starts_with("__Host-") {
            out.push(make_finding("cookies.domain-attribute", sev(S::Info), 0.95,
                format!("cookie {} sets Domain, sharing it with all subdomains", cookie.name),
                exposure));
        }
        match cookie.same_site.as_deref() {
            None => out.push(make_finding("cookies.missing-samesite", sev(S::Low), 0.95,
                format!("cookie {} has no SameSite", cookie.name), exposure)),
            Some("none") if !cookie.secure => out.push(make_finding(
                "cookies.samesite-none-insecure", sev(S::Medium), 0.95,
                format!("cookie {} SameSite=None without Secure", cookie.name), exposure)),
            Some(v) if !matches!(v, "lax" | "strict" | "none") => out.push(make_finding(
                "cookies.samesite-invalid", sev(S::Low), 0.95,
                format!("cookie {} SameSite={v} is not Lax/Strict/None", cookie.name), exposure)),
            _ => {}
        }
        // Full prefix rules now that Path/Domain are captured.
        if cookie.name.starts_with("__Secure-") && !cookie.secure {
            out.push(make_finding("cookies.prefix-violation", S::Medium, 0.9,
                format!("cookie {} uses __Secure- without Secure", cookie.name), exposure));
        }
        if cookie.name.starts_with("__Host-")
            && (!cookie.secure || cookie.path.as_deref() != Some("/") || cookie.domain_present)
        {
            out.push(make_finding("cookies.prefix-violation", S::Medium, 0.9,
                format!("cookie {} __Host- needs Secure, Path=/ and no Domain (secure={} path={:?} domain={})",
                    cookie.name, cookie.secure, cookie.path, cookie.domain_present), exposure));
        }
        if let Some(age) = cookie.max_age_secs {
            let limit = if is_session_like(&cookie.name) { 30 * 86_400 } else { 400 * 86_400 };
            if age > limit {
                out.push(make_finding("cookies.long-lived", sev(S::Low), 0.9,
                    format!("cookie {} Max-Age {age}s exceeds {limit}s", cookie.name), exposure));
            }
        }
    }
    // Same name set repeatedly: later Path/Domain variants shadow the
    // first in some clients, a classic session-confusion source.
    let mut name_counts: BTreeMap<&str, usize> = BTreeMap::new();
    for cookie in cookies {
        if !cookie.name.is_empty() {
            *name_counts.entry(cookie.name.as_str()).or_default() += 1;
        }
    }
    for (name, count) in name_counts.iter().filter(|(_, c)| **c > 1) {
        out.push(make_finding("cookies.duplicate-name", S::Low, 0.9,
            format!("cookie {name} set {count} times in one response"), exposure));
    }
    out
}

pub fn findings_from_http(audit: &HttpAudit, exposure: Exposure) -> Vec<Finding> {
    // Wave 21: no response = no header evidence. A refused/timed-out
    // HTTP probe used to emit the full missing-header catalogue
    // (HSTS, CSP, COEP/CORP, cache-control, ...) against a port
    // where nothing answered — false findings that also inflated
    // the risk score. The failure itself is represented in the
    // audit summaries/monitor, not as header findings.
    if let Some(error) = &audit.error {
        // A reply that is not HTTP at all is evidence for exactly
        // one finding (no status line) — not for the missing-header
        // catalogue. Refused/timeout/DNS errors emit nothing.
        let lower = error.to_ascii_lowercase();
        if lower.contains("not http") || lower.contains("not parseable http") {
            return vec![make_finding(
                "headers.no-status",
                S::Medium,
                0.9,
                format!("{}:{} replied with a non-HTTP response", audit.host, audit.port),
                exposure,
            )];
        }
        return Vec::new();
    }
    let mut out = findings_from_headers(&audit.header_audit, exposure);
    out.extend(audit_extra_header_pairs_status(&audit.headers, audit.status, exposure));
    out.extend(findings_from_cookies(&audit.cookies, exposure));
    // Cookie set over plain HTTP (wave 13): even on an HTTPS
    // redirect, a cleartext Set-Cookie can be injected/overwritten
    // by a network attacker. Session-like names upgrade severity.
    if audit.port == 80 && !audit.cookies.is_empty() {
        let session_like = audit.cookies.iter().any(|c| is_session_like(&c.name));
        let names: Vec<&str> = audit.cookies.iter().map(|c| c.name.as_str()).collect();
        out.push(make_finding("headers.set-cookie-cleartext",
            if session_like { S::High } else { S::Medium }, 0.95,
            format!("{}:80 sets cookie(s) {} over plain HTTP",
                audit.host, names.join(", ")), exposure));
    }
    // Basic auth over this plain-HTTP audit (wave 16): the collector
    // only ever speaks plain HTTP, so a Basic challenge here means
    // reusable passwords would cross the network base64-encoded, on
    // any port. Only a challenge whose first token is the Basic
    // scheme counts (one header per scheme is the common shape);
    // Digest/Bearer challenges never flag. Raw HTTPS captures go
    // through audit_extra_headers, which deliberately lacks this
    // check, so Basic-over-HTTPS is never flagged.
    for (name, value) in &audit.headers {
        if name == "www-authenticate"
            && value.split_whitespace().next()
                .map(|s| s.eq_ignore_ascii_case("basic")).unwrap_or(false)
        {
            out.push(make_finding("headers.basic-auth-cleartext", S::High, 0.95,
                format!("{}:{} offers WWW-Authenticate: Basic over plain HTTP",
                    audit.host, audit.port),
                exposure));
            break;
        }
    }
    if let Some(location) = &audit.redirect_location {
        if location.to_ascii_lowercase().starts_with("http://") {
            out.push(make_finding("headers.redirect-downgrade", S::Medium, 0.9,
                format!("{}:{} redirects to {location}", audit.host, audit.port), exposure));
        }
    } else if audit.port == 80 && matches!(audit.status, Some(200..=299)) {
        out.push(make_finding("headers.cleartext-http", S::Medium, 0.9,
            format!("{}:80 serves {} over plain HTTP with no HTTPS redirect",
                audit.host, audit.status.unwrap_or(0)), exposure));
    }
    out
}

pub fn findings_from_tls(tls: &TlsInspection, exposure: Exposure) -> Vec<Finding> {
    // Wave 21: an unreachable TLS endpoint (refused/timeout/DNS)
    // is not a certificate finding. It used to emit
    // tls.no-certificate (Medium) for every closed 443, including
    // audits where the user never asked for that port. Only a
    // server that actually answered can produce TLS findings.
    if !tls.reachable && tls.certificate.is_none() {
        return Vec::new();
    }
    let mut out = Vec::new();
    match tls.validity {
        Some(CertValidity::Expired) => out.push(make_finding("tls.expired", S::High, 0.98,
            format!("{}:{} days_remaining={:?}", tls.host, tls.port, tls.days_remaining), exposure)),
        Some(CertValidity::NotYetValid) => out.push(make_finding("tls.not-yet-valid", S::High, 0.98,
            format!("{}:{}", tls.host, tls.port), exposure)),
        Some(CertValidity::Valid) => {
            if let Some(days) = tls.days_remaining {
                if days <= 30 {
                    // A week or less is an outage in progress, not a
                    // reminder: same check, severity follows urgency.
                    let sev = if days <= 7 { S::High } else { S::Medium };
                    out.push(make_finding("tls.expiring-soon", sev, 0.98,
                        format!("{}:{} expires in {days} days", tls.host, tls.port), exposure));
                }
            }
        }
        None => {}
    }
    if tls.hostname_matches == Some(false) {
        out.push(make_finding("tls.san-mismatch", S::High, 0.95,
            format!("SAN does not cover {}", tls.host), exposure));
    }
    if let Some(cert) = &tls.certificate {
        if cert.self_signed {
            // Wave 21 evidence: name both sides, the SANs and the
            // validity window, and say what was NOT verified
            // (signature/root trust) so the finding can be checked
            // against the certificate instead of trusted blindly.
            out.push(make_finding("tls.self-signed", S::Medium, 0.7,
                format!(
                    "{}:{} issuer == subject (subject cn={:?} org={:?}, issuer cn={:?} org={:?}, \
                     serial={}, SAN dns={:?} ip={:?}, valid {}..{}, chain_len={}; \
                     name equality observed locally, signature/root trust not verified)",
                    tls.host, tls.port, cert.subject_cn, cert.subject_org,
                    cert.issuer_cn, cert.issuer_org, cert.serial_hex,
                    cert.san_dns, cert.san_ips,
                    cert.not_before_iso, cert.not_after_iso, tls.chain_len),
                exposure));
        }
    } else if tls.reachable && tls.protocol_version.is_some() {
        // A TLS ServerHello arrived but no Certificate followed.
        // (Reachable-with-error alone — e.g. a plain-HTTP reply to
        // a ClientHello — is not evidence about certificates.)
        out.push(make_finding("tls.no-certificate", S::Medium, 0.6,
            tls.error.clone().unwrap_or_else(|| "no certificate".into()), exposure));
    }
    if tls.tls13_supported == Some(false)
        && (tls.certificate.is_some() || tls.protocol_version.is_some())
    {
        out.push(make_finding("tls.no-tls13", S::Low, 0.75,
            format!("{}:{} protocol={:?}", tls.host, tls.port, tls.protocol_version), exposure));
    }
    if let Some(cipher) = &tls.cipher_suite {
        let upper = cipher.to_ascii_uppercase();
        if ["RC4", "DES", "NULL", "EXPORT", "MD5"].iter().any(|w| upper.contains(w)) {
            out.push(make_finding("tls.weak-cipher", S::High, 0.9,
                format!("cipher {cipher}"), exposure));
        }
    }
    if let Some(proto) = &tls.protocol_version {
        let p = proto.to_ascii_uppercase();
        if p.contains("SSL") || p.contains("TLS 1.0") || p.contains("TLS 1.1") || p == "TLS1" {
            out.push(make_finding("tls.old-protocol", S::High, 0.95,
                format!("{}:{} negotiated {proto}", tls.host, tls.port), exposure));
        }
    }
    if let Some(cipher) = &tls.cipher_suite {
        let upper = cipher.to_ascii_uppercase();
        if upper.starts_with("TLS_RSA_WITH") { // ECDHE_RSA/DHE_RSA keep forward secrecy
            out.push(make_finding("tls.no-forward-secrecy", S::Medium, 0.9,
                format!("cipher {cipher} uses static RSA key exchange"), exposure));
        }
        if upper.contains("ADH") || upper.contains("AECDH") || upper.contains("ANON") {
            out.push(make_finding("tls.weak-cipher", S::High, 0.9,
                format!("anonymous cipher {cipher}"), exposure));
        }
    }
    if let Some(cert) = &tls.certificate {
        // MD5/SHA-1 signature OIDs (RSA + ECDSA families).
        if ["1.2.840.113549.1.1.4", "1.2.840.113549.1.1.5", "1.2.840.10045.4.1",
            "1.3.14.3.2.29"].contains(&cert.signature_algorithm_oid.as_str()) {
            out.push(make_finding("tls.weak-signature", S::High, 0.95,
                format!("signature algorithm OID {}", cert.signature_algorithm_oid), exposure));
        }
        let validity_days = cert.not_after_unix.saturating_sub(cert.not_before_unix) / 86_400;
        if validity_days > 398 {
            out.push(make_finding("tls.long-validity", S::Low, 0.9,
                format!("certificate validity {validity_days} days"), exposure));
        }
        if cert.san_dns.iter().any(|n| n.starts_with("*.")) {
            out.push(make_finding("tls.wildcard", S::Info, 0.95,
                format!("wildcard SANs {:?}", cert.san_dns), exposure));
        }
        if cert.is_ca == Some(true) && !cert.self_signed {
            out.push(make_finding("tls.ca-leaf", S::Medium, 0.6,
                "leaf BasicConstraints CA=true (heuristic; chain position unverified)", exposure));
        }
        if cert.san_dns.is_empty() && cert.san_ips.is_empty() {
            let sev = if cert.subject_cn.is_some() { S::Medium } else { S::High };
            out.push(make_finding("tls.no-san", sev, 0.95,
                format!("no SAN entries (cn={:?}); browsers ignore CN-only certificates",
                    cert.subject_cn), exposure));
        }
        if let Some(bits) = cert.key_bits {
            let ec = cert.public_key_algorithm_oid == "1.2.840.10045.2.1";
            let weak = if ec { bits < 256 } else { bits < 2048 };
            if weak {
                let sev = if (ec && bits < 224) || (!ec && bits < 1024) { S::High } else { S::Medium };
                out.push(make_finding("tls.weak-key", sev, 0.95,
                    format!("{} key is {bits} bits{}",
                        if ec { "EC" } else { "RSA/DSA" },
                        cert.key_curve_oid.as_deref()
                            .map(|c| format!(" (curve OID {c})")).unwrap_or_default()),
                    exposure));
            }
        }
        if !cert.ext_key_usage_oids.is_empty()
            && !cert.ext_key_usage_oids.iter().any(|o| o == "1.3.6.1.5.5.7.3.1" || o == "2.5.29.37.0")
        {
            out.push(make_finding("tls.eku-not-serverauth", S::High, 0.95,
                format!("EKU {:?} has no serverAuth (1.3.6.1.5.5.7.3.1)",
                    cert.ext_key_usage_oids), exposure));
        }
        // KeyUsage present but permits no TLS server operation
        // (wave 16): ECDHE/EdDSA/ECDSA handshakes need
        // digitalSignature; static RSA key exchange needs
        // keyEncipherment. Absent KeyUsage means any usage and is
        // never flagged; either permitted bit clears the check.
        if cert.key_usage_digital_signature == Some(false)
            && cert.key_usage_key_encipherment == Some(false)
        {
            out.push(make_finding("tls.key-usage-not-server", S::High, 0.95,
                "KeyUsage has neither digitalSignature nor keyEncipherment; browsers reject this leaf for TLS",
                exposure));
        }
    }
    if let Some(report) = &tls.chain_report {
        for issue in &report.issues {
            let (id, sev) = match issue.code.as_str() {
                "issuer_mismatch" | "duplicate_certificate" | "unparseable_certificate" =>
                    ("tls.chain-broken", S::High),
                "incomplete_chain" => ("tls.chain-incomplete", S::Medium),
                "intermediate_not_ca" | "intermediate_no_cert_sign" | "path_len_exceeded" =>
                    ("tls.intermediate-not-ca", S::High),
                // Leaf expiry/weak-signature have their own checks; an
                // expired or weakly-signed *issuer* was previously
                // dropped here, hiding a broken path behind a valid leaf.
                "expired" | "not_yet_valid" if issue.cert_index > 0 =>
                    ("tls.chain-cert-expired", S::High),
                "weak_signature" if issue.cert_index > 0 =>
                    ("tls.weak-signature", S::High),
                _ => continue,
            };
            out.push(make_finding(id, sev, 0.95,
                format!("chain[{}] {}: {}", issue.cert_index, issue.code, issue.detail),
                exposure));
        }
    }
    if tls.certificate.is_some() && !tls.chain_trust_verified {
        out.push(make_finding("tls.chain-unverified", S::Info, 1.0,
            "chain structure validated locally; signatures/roots not verified", exposure));
    }
    out
}

/// Reserved / non-routable ranges a real public service cannot live on
/// (documentation TEST-NETs, CGNAT shared space, benchmarking,
/// multicast, unspecified, 240/4). Private/loopback/link-local are
/// reported by `dns.private-address` instead, never double-counted.
pub fn reserved_address_label(ip: std::net::IpAddr) -> Option<&'static str> {
    match ip {
        std::net::IpAddr::V4(v4) => {
            let o = v4.octets();
            if v4.is_unspecified() {
                Some("unspecified")
            } else if v4.is_multicast() {
                Some("multicast")
            } else if v4.is_broadcast() {
                Some("broadcast")
            } else if (o[0], o[1], o[2]) == (192, 0, 2)
                || (o[0], o[1], o[2]) == (198, 51, 100)
                || (o[0], o[1], o[2]) == (203, 0, 113)
            {
                Some("documentation TEST-NET")
            } else if o[0] == 100 && (64..=127).contains(&o[1]) {
                Some("CGNAT shared address space")
            } else if o[0] == 198 && (18..=19).contains(&o[1]) {
                Some("benchmarking range")
            } else if o[0] >= 240 {
                Some("reserved 240/4")
            } else {
                None
            }
        }
        std::net::IpAddr::V6(v6) => {
            let seg = v6.segments();
            if v6.is_unspecified() {
                Some("unspecified")
            } else if v6.is_multicast() {
                Some("multicast")
            } else if seg[0] == 0x2001 && seg[1] == 0x0db8 {
                Some("documentation range")
            } else {
                None
            }
        }
    }
}

pub fn findings_from_dns(dns: &DnsConsistency, exposure: Exposure) -> Vec<Finding> {
    let mut out = Vec::new();
    if dns.answering_resolvers == 0 {
        out.push(make_finding("dns.no-answer", S::Medium, 0.7,
            format!("{}: 0 of {} resolvers answered", dns.host, dns.answers.len()), exposure));
    } else if !dns.divergent.is_empty() {
        // More answering resolvers = stronger divergence evidence.
        let conf = (0.6 + 0.1 * dns.answering_resolvers as f64).min(0.95);
        out.push(make_finding("dns.divergent", S::Medium, conf,
            format!("divergent={:?} answering={}", dns.divergent, dns.answering_resolvers), exposure));
    } else if dns.answering_resolvers == 1 {
        out.push(make_finding("dns.single-resolver", S::Low, 0.5,
            format!("{}: only 1 resolver answered", dns.host), exposure));
    }
    // Public name -> private/loopback answer: filtering/rebinding signal.
    // Skipped on loopback exposure (the target is local by construction).
    if exposure == Exposure::Public {
        let private: Vec<&String> = dns.union.iter().filter(|a| {
            a.parse::<std::net::IpAddr>().map(|ip| match ip {
                std::net::IpAddr::V4(v4) => v4.is_private() || v4.is_loopback() || v4.is_link_local(),
                std::net::IpAddr::V6(v6) => v6.is_loopback() || v6.is_unique_local(),
            }).unwrap_or(false)
        }).collect();
        if !private.is_empty() {
            out.push(make_finding("dns.private-address", S::Medium, 0.8,
                format!("{} resolves to private/loopback {:?}", dns.host, private), exposure));
        }
        let reserved: Vec<String> = dns.union.iter().filter_map(|a| {
            a.parse::<std::net::IpAddr>().ok()
                .and_then(reserved_address_label)
                .map(|label| format!("{a} ({label})"))
        }).collect();
        if !reserved.is_empty() {
            out.push(make_finding("dns.reserved-address", S::Medium, 0.85,
                format!("{} resolves to reserved address(es) {:?}", dns.host, reserved), exposure));
        }
    }
    let failed = dns.answers.iter().filter(|a| a.error.is_some() && a.addresses.is_empty()).count();
    if failed > 0 && dns.answering_resolvers >= 2 {
        out.push(make_finding("dns.partial-resolver-failure", S::Low, 0.85,
            format!("{failed} of {} resolvers failed", dns.answers.len()), exposure));
    }
    out
}

/// SPF/DMARC findings. Absence is claimed ONLY when queries answered.
pub fn findings_from_email_auth(auth: &EmailAuthAudit, exposure: Exposure) -> Vec<Finding> {
    let mut out = Vec::new();
    if !auth.queries_answered {
        out.push(make_finding("dns.email-auth-unproven", S::Info, 0.5,
            format!("{}: {}", auth.host, auth.errors.join("; ")), exposure));
        return out;
    }
    if auth.spf_record.is_none() {
        out.push(make_finding("dns.spf-missing", S::Medium, 0.9,
            format!("{} has no v=spf1 TXT record", auth.host), exposure));
    } else if auth.spf_record_count > 1
        || matches!(auth.spf_all.as_deref(), Some("+all") | Some("?all") | None)
    {
        out.push(make_finding("dns.spf-weak", S::Medium, 0.9,
            format!("{} spf_records={} all={:?}", auth.host, auth.spf_record_count, auth.spf_all),
            exposure));
    }
    if let Some(spf) = &auth.spf_record {
        let lookups = crate::dns::spf_dns_lookup_count(spf);
        if lookups > 10 {
            out.push(make_finding("dns.spf-lookup-limit", S::Medium, 0.9,
                format!("{} SPF needs {lookups} DNS lookups (limit 10)", auth.host), exposure));
        }
        // /0 sender network (wave 16): +all in disguise.
        if let Some(mech) = crate::dns::spf_broad_sender_mechanism(spf) {
            out.push(make_finding("dns.spf-broad-sender", S::High, 0.95,
                format!("{} SPF mechanism {mech} authorizes every host to send as this domain",
                    auth.host),
                exposure));
        }
    }
    if auth.dmarc_record_count > 1 {
        out.push(make_finding("dns.dmarc-multiple", S::Medium, 0.9,
            format!("_dmarc.{} has {} DMARC records", auth.host, auth.dmarc_record_count),
            exposure));
    }
    if auth.dmarc_record.is_none() {
        out.push(make_finding("dns.dmarc-missing", S::Medium, 0.9,
            format!("_dmarc.{} has no v=DMARC1 TXT record", auth.host), exposure));
    }
    // Reporting visibility (wave 13): any DMARC policy without a
    // rua address leaves spoofing invisible to the owner. Only
    // claimed when a record exists (absence has its own check).
    if let Some(record) = &auth.dmarc_record {
        let rua = crate::dns::dmarc_tag(record, "rua");
        if rua.as_deref().map(|v| v.trim().is_empty()).unwrap_or(true) {
            out.push(make_finding("dns.dmarc-no-reporting", S::Low, 0.9,
                format!("_dmarc.{} has no rua reporting address", auth.host), exposure));
        } else if let Some(rua) = &rua {
            // Present but unusable (wave 16): not double-counted with
            // no-reporting, which is reserved for absent/empty rua.
            if !crate::dns::dmarc_rua_has_mailto(rua) {
                out.push(make_finding("dns.dmarc-invalid-reporting", S::Low, 0.9,
                    format!("_dmarc.{} rua={rua} has no mailto: reporting URI", auth.host),
                    exposure));
            }
        }
        // Invalid/missing p= (wave 16): receivers must ignore the
        // whole record, so this is not "partial" enforcement.
        if !matches!(auth.dmarc_policy.as_deref(),
            Some("none") | Some("quarantine") | Some("reject"))
        {
            out.push(make_finding("dns.dmarc-policy-invalid", S::Medium, 0.95,
                format!("_dmarc.{} p={:?} is not none/quarantine/reject; DMARC is ignored",
                    auth.host, auth.dmarc_policy),
                exposure));
        }
    }
    if auth.dmarc_record.is_none() {
        // Already reported above as dmarc-missing.
    } else if auth.dmarc_policy.as_deref() == Some("none") {
        out.push(make_finding("dns.dmarc-none", S::Low, 0.9,
            format!("_dmarc.{} p=none", auth.host), exposure));
    } else if let Some(record) = &auth.dmarc_record {
        // Enforcement with holes: pct samples only part of the mail,
        // and a weaker sp leaves subdomains spoofable.
        let pct = crate::dns::dmarc_tag(record, "pct")
            .and_then(|v| v.parse::<u32>().ok());
        let rank = |p: Option<&str>| match p {
            Some("reject") => 2,
            Some("quarantine") => 1,
            _ => 0,
        };
        let sp = crate::dns::dmarc_tag(record, "sp");
        let weaker_sp = sp.is_some()
            && rank(sp.as_deref()) < rank(auth.dmarc_policy.as_deref());
        // Invalid p= has its own check above; never also "partial".
        let enforcing = matches!(auth.dmarc_policy.as_deref(),
            Some("quarantine") | Some("reject"));
        if enforcing && (pct.map(|p| p < 100).unwrap_or(false) || weaker_sp) {
            out.push(make_finding("dns.dmarc-partial", S::Low, 0.9,
                format!("_dmarc.{} p={:?} pct={:?} sp={:?}",
                    auth.host, auth.dmarc_policy, pct, sp), exposure));
        }
    }
    out
}

pub fn findings_from_dns_transports(checks: &[DnsTransportCheck], exposure: Exposure) -> Vec<Finding> {
    checks
        .iter()
        .filter(|c| !c.open)
        .map(|c| make_finding("dns.transport-unreachable", S::Low, 0.6,
            format!("{} {}:{} unreachable (protocol_verified=false)",
                c.transport.label(), c.target, c.port), exposure))
        .collect()
}

/// Cleartext admin / database / remote-access ports: (port, service, severity).
pub const SENSITIVE_PORTS: &[(u16, &str, Severity)] = &[
    (21, "FTP", S::Medium), (23, "Telnet", S::High), (25, "SMTP", S::Low),
    (53, "DNS", S::Low), (135, "MS-RPC", S::High), (139, "NetBIOS", S::High),
    (445, "SMB", S::High), (1433, "MSSQL", S::High), (3306, "MySQL", S::High),
    (3389, "RDP", S::High), (5432, "PostgreSQL", S::High), (5900, "VNC", S::High),
    (6379, "Redis", S::High), (9200, "Elasticsearch", S::High),
    (11211, "Memcached", S::High), (27017, "MongoDB", S::High),
    (111, "rpcbind", S::Medium), (873, "rsync", S::Medium),
    (1883, "MQTT", S::Medium), (2049, "NFS", S::High),
    (2181, "ZooKeeper", S::High), (2375, "Docker API (cleartext)", S::High),
    (2379, "etcd", S::High), (4222, "NATS", S::Medium),
    (5060, "SIP", S::Low), (5672, "RabbitMQ AMQP", S::Medium),
    (5984, "CouchDB", S::High), (6443, "Kubernetes API", S::Medium),
    (7001, "WebLogic", S::High), (8086, "InfluxDB", S::Medium),
    (9000, "admin/dev service", S::Low), (9042, "Cassandra", S::High),
    (9092, "Kafka", S::Medium), (15672, "RabbitMQ management", S::High),
    // Wave 11 additions.
    (69, "TFTP", S::Medium), (161, "SNMP", S::Medium),
    (389, "LDAP", S::Medium), (514, "rsh/shell", S::High),
    (1080, "SOCKS proxy", S::High), (1521, "Oracle DB", S::High),
    (5601, "Kibana", S::Medium), (5985, "WinRM", S::High),
    (5986, "WinRM (TLS)", S::Medium), (8500, "Consul", S::High),
    (9418, "git daemon", S::Medium), (10000, "Webmin", S::High),
    // Wave 16 additions.
    (110, "POP3", S::Medium), (143, "IMAP", S::Medium),
    (3128, "HTTP proxy", S::High), (10250, "Kubernetes kubelet", S::High),
];

/// Cleartext credential protocols (wave 16): passwords cross the
/// network unencrypted. Routed to `ports.cleartext-protocol-open`
/// in addition to the sensitive/remote-access finding, because the
/// remediation (encrypted variant) is distinct from closing the port.
pub const CLEARTEXT_PROTOCOL_PORTS: &[(u16, &str)] = &[
    (21, "FTP"), (23, "Telnet"), (110, "POP3"), (143, "IMAP"),
    (389, "LDAP"),
];

/// Sensitive ports that are databases/datastores (routed to
/// `ports.database-open` so reports name the actual risk class).
pub const DATABASE_PORTS: &[u16] = &[
    1433, 1521, 2181, 2379, 3306, 5432, 5984, 6379, 8086, 9042, 9200,
    11211, 27017,
];

/// Sensitive ports that are remote-access/admin surfaces (routed to
/// `ports.remote-access-open`).
pub const REMOTE_ACCESS_PORTS: &[u16] = &[
    23, 135, 139, 445, 514, 3389, 5900, 5985, 10000,
];

fn services_compatible(
    expected: crate::checks::ServiceKind,
    observed: crate::checks::ServiceKind,
) -> bool {
    use crate::checks::ServiceKind as K;
    expected == observed
        || matches!((expected, observed),
            (K::Https, K::Tls) | (K::Tls, K::Https) | (K::Dot, K::Tls))
}

pub fn findings_from_ports(report: &PortScanReport, exposure: Exposure) -> Vec<Finding> {
    let mut out = Vec::new();
    for port in &report.ports {
        match port.state {
            PortState::Open => {
                // Confidence accuracy: "port open" is certain, but the
                // *service identity* is only a port-number guess until
                // a banner confirms it. A contradicting banner lowers
                // confidence and is reported as its own finding.
                let expected = crate::checks::port_hint(port.port);
                let fp = port.fingerprint.as_ref();
                let banner_identified = fp
                    .map(|f| f.service != crate::checks::ServiceKind::Unknown
                        && f.confidence >= 0.75)
                    .unwrap_or(false);
                let mismatch = banner_identified
                    && expected.map(|e| !services_compatible(e, fp.unwrap().service))
                        .unwrap_or(false);
                if let Some((_, service, sev)) =
                    SENSITIVE_PORTS.iter().find(|(p, _, _)| *p == port.port)
                {
                    let id = if DATABASE_PORTS.contains(&port.port) {
                        "ports.database-open"
                    } else if REMOTE_ACCESS_PORTS.contains(&port.port) {
                        "ports.remote-access-open"
                    } else {
                        "ports.sensitive-open"
                    };
                    let (conf, note) = if mismatch {
                        (0.60, "; banner identifies a different service, identity unconfirmed")
                    } else if banner_identified {
                        (0.97, "; banner confirms the service")
                    } else {
                        (0.90, "; service assumed from port number, banner did not confirm")
                    };
                    out.push(make_finding(id, *sev, conf,
                        format!("{service} port {} open on {}{note}", port.port, report.host),
                        exposure));
                } else {
                    out.push(make_finding("ports.open", S::Info, 0.95,
                        format!("port {} open on {}", port.port, report.host), exposure));
                }
                if let Some((_, service)) =
                    CLEARTEXT_PROTOCOL_PORTS.iter().find(|(p, _)| *p == port.port)
                {
                    out.push(make_finding("ports.cleartext-protocol-open", S::Medium, 0.9,
                        format!("{service} port {} open on {}; credentials cross in cleartext",
                            port.port, report.host),
                        exposure));
                }
                if mismatch {
                    let fp = fp.unwrap();
                    out.push(make_finding("ports.banner-mismatch", S::Low, fp.confidence,
                        format!("port {} usually serves {:?} but banner identifies {:?}: {}",
                            port.port, expected.unwrap(), fp.service, fp.evidence),
                        exposure));
                }
                if let Some(fp) = fp {
                    if fp.version.is_some() {
                        out.push(make_finding("ports.version-disclosure", S::Low, fp.confidence,
                            format!("port {} banner: {}", port.port, fp.evidence), exposure));
                    }
                }
            }
            PortState::FilteredOrTimeout => out.push(make_finding(
                "ports.filtered-ambiguous", S::Info, 0.35,
                format!("port {} filtered/timeout on {}", port.port, report.host), exposure)),
            PortState::Closed => {}
        }
    }
    if report.open_ports.len() > 10 {
        out.push(make_finding("ports.many-open", S::Low, 0.95,
            format!("{} open ports on {}: {:?}", report.open_ports.len(), report.host, report.open_ports),
            exposure));
    }
    out
}

/// Watch alerts -> calibrated findings (uptime/cert wiring into reports).
pub fn findings_from_watch(
    alerts: &[crate::watch::WatchAlert],
    exposure: Exposure,
) -> Vec<Finding> {
    use crate::watch::WatchAlertKind as K;
    alerts.iter().filter_map(|a| {
        let (id, sev) = match a.kind {
            K::UptimeDown => ("watch.uptime-down", S::High),
            K::UptimeRecovered => ("watch.uptime-recovered", S::Info),
            K::CertCheckFailed => ("watch.cert-check-failed", S::Medium),
            K::CertIssuerChanged | K::CertSanChanged | K::CertSelfSignedAppeared =>
                ("watch.cert-changed", S::Medium),
            K::CertExpired | K::CertNotYetValid => ("tls.expired", S::High),
            K::CertExpiring => ("tls.expiring-soon", S::Medium),
            K::CertHostnameMismatch => ("tls.san-mismatch", S::High),
            K::CertRenewed => return None,
        };
        let conf = lookup(id).map(|d| d.base_confidence).unwrap_or(0.8);
        Some(make_finding(id, sev, conf, format!("{}: {}", a.target, a.en), exposure))
    }).collect()
}

/// Fold a whole host audit into calibrated findings (deduped, sorted).
pub fn findings_from_audit(audit: &HostAudit) -> Vec<Finding> {
    let exposure = Exposure::of_host(&audit.host);
    let mut out = Vec::new();
    if let Some(dns) = &audit.dns {
        out.extend(findings_from_dns(dns, exposure));
    }
    if let Some(ports) = &audit.ports {
        out.extend(findings_from_ports(ports, exposure));
    }
    if let Some(tls) = &audit.tls {
        out.extend(findings_from_tls(tls, exposure));
    }
    if let Some(http) = &audit.http {
        out.extend(findings_from_http(http, exposure));
    }
    if let Some(auth) = &audit.email_auth {
        out.extend(findings_from_email_auth(auth, exposure));
    }
    finalize(out)
}

// ---------------------------------------------------------------------------
// Reporting: English summary, redacted JSON/CSV
// ---------------------------------------------------------------------------

fn top_lines(findings: &[Finding], limit: usize) -> Vec<String> {
    findings
        .iter()
        .filter(|f| f.severity.rank() >= S::Low.rank())
        .take(limit)
        .map(|f| format!("- [{}] {} — {}", f.severity.label_en(), f.title_en, f.remediation_en))
        .collect()
}

pub fn summary_en(host: &str, findings: &[Finding]) -> String {
    let c = counts_by_severity(findings);
    let mut out = format!(
        "Scan summary for {host}: risk {}/100; {} findings (high {}, medium {}, low {}, info {}).",
        risk_score(findings), findings.len(), c["high"], c["medium"], c["low"], c["info"]
    );
    let top = top_lines(findings, 5);
    if top.is_empty() {
        out.push_str("\nNo actionable findings.");
    } else {
        out.push_str("\nTop findings:\n");
        out.push_str(&top.join("\n"));
    }
    let cats = counts_by_category(findings);
    let (mean, _min, low) = confidence_stats(findings);
    out.push_str(&format!(
        "\nBy category: headers {}, tls {}, dns {}, ports {}, cookies {}, watch {}. Confidence {} (mean {:.2}, median {:.2}); {} low-confidence finding(s) downgraded.",
        cats["headers"], cats["tls"], cats["dns"], cats["ports"], cats["cookies"], cats["watch"],
        confidence_band(mean), mean, confidence_median(findings), low));
    let fixes = fix_first(findings, 3);
    if !fixes.is_empty() {
        out.push_str("\nFix first:\n");
        out.push_str(&fixes.iter().map(|f| format!("- {f}")).collect::<Vec<_>>().join("\n"));
    }
    out.push_str("\nUnproven: TLS signatures/root trust, live HTTPS headers, cellular/zero-rating (Android-only).");
    out
}


/// Scrub secrets and private identifiers from evidence text before export.
/// Standard: secret values, private/loopback IPs, local paths, emails.
/// Strict: additionally every IP literal. Hostnames in evidence are kept
/// at Standard (the report is about that host) — use export::Strict,
/// which hashes the input host, when the host itself is sensitive.
pub fn redact_evidence(text: &str, level: RedactionLevel) -> String {
    if level == RedactionLevel::None {
        return text.to_string();
    }
    // Secret scrubbing is the core bug-monitor redactor's job: it is
    // stateful across tokens, so spaced forms (`Authorization:
    // Bearer <v>`, `Cookie: session=<v>; …`, `x-api-key: <v>`,
    // `"api_key": "<v>"`) are caught. The token-local pass below
    // only adds scanner-specific IP/email/path handling; on its own
    // it leaked every spaced secret value (only the label token was
    // redacted, the credential after it survived verbatim).
    let scrubbed = unified_core::bug_monitor::redact_text_uncapped(text);
    let mut out = String::with_capacity(scrubbed.len());
    for token in scrubbed.split_inclusive(char::is_whitespace) {
        let trimmed = token.trim_end();
        let suffix = &token[trimmed.len()..];
        out.push_str(&redact_token(trimmed, level));
        out.push_str(suffix);
    }
    out
}

fn redact_token(token: &str, level: RedactionLevel) -> String {
    let lower = token.to_ascii_lowercase();
    for key in ["token=", "password=", "passwd=", "api_key=", "apikey=", "secret=",
                "authorization:", "bearer", "set-cookie:"] {
        // Attached-value forms only (`token=<v>`, `;token=<v>`,
        // `Bearer<v>`): the cut is the end of the matched ASCII key
        // in `lower` (same byte layout as `token`), never a guessed
        // offset — the old `key.len()` fallback sliced inside a
        // multibyte character before `;bearer…` and panicked. A bare
        // label (`Authorization:`) carries no value in this token;
        // the core pass already redacted the following credential.
        let pos = if lower.starts_with(key) {
            Some(0)
        } else {
            lower.find(&format!(";{key}")).map(|i| i + 1)
        };
        if let Some(pos) = pos {
            let cut = pos + key.len();
            if cut < token.len() {
                return format!("{}<redacted>", &token[..cut]);
            }
        }
    }
    if token.contains('@') && token.rsplit('@').next().is_some_and(|d| d.contains('.')) {
        return "<email>".to_string();
    }
    if token.starts_with("/home/") || token.starts_with("/data/") || token.starts_with("/storage/") {
        return "<path>".to_string();
    }
    // IP literal possibly wrapped in punctuation / host:port.
    let core = token.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '.' && c != ':');
    if let Ok(ip) = core.parse::<std::net::IpAddr>() {
        let private = match ip {
            std::net::IpAddr::V4(v4) => {
                v4.is_private() || v4.is_loopback() || v4.is_link_local() || v4.is_unspecified()
            }
            std::net::IpAddr::V6(v6) => v6.is_loopback() || v6.is_unspecified(),
        };
        if private || level == RedactionLevel::Strict {
            return token.replacen(core, "x.x.x.x", 1);
        }
    }
    token.to_string()
}

fn redacted(findings: &[Finding], level: RedactionLevel) -> Vec<Finding> {
    findings
        .iter()
        .map(|f| Finding { evidence: redact_evidence(&f.evidence, level), ..f.clone() })
        .collect()
}

pub fn findings_json(host: &str, findings: &[Finding], level: RedactionLevel) -> Result<String, String> {
    let host = if level == RedactionLevel::Strict {
        format!("h:{}", &crate::export::sha256_hex(host.as_bytes())[..12])
    } else {
        host.to_string()
    };
    let doc = serde_json::json!({
        "schema_version": 1,
        "host": host,
        "risk_score": risk_score(findings),
        "catalog_checks": CATALOG.len(),
        "counts": counts_by_severity(findings),
        "counts_by_category": counts_by_category(findings),
        "confidence": {
            "mean": confidence_stats(findings).0,
            "median": confidence_median(findings),
            "band": confidence_band(confidence_stats(findings).0),
            "min": confidence_stats(findings).1,
            "low_confidence_findings": confidence_stats(findings).2,
        },
        "catalog_by_category": Category::ALL.iter()
            .map(|c| (c.label_en(), by_category(*c).len()))
            .collect::<BTreeMap<_, _>>(),
        "fix_first": fix_first(findings, 5),
        "summary_en": summary_en(&host, findings),
        "findings": redacted(findings, level),
    });
    serde_json::to_string_pretty(&doc).map_err(|e| format!("catalog json: {e}"))
}

fn csv_field(field: &str) -> String {
    // Spreadsheet formula-injection guard, then RFC 4180 quoting.
    let guarded = if field.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{field}")
    } else {
        field.to_string()
    };
    if guarded.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", guarded.replace('"', "\"\""))
    } else {
        guarded
    }
}

pub fn findings_csv(findings: &[Finding], level: RedactionLevel) -> String {
    let mut out = String::from(
        "check_id,category,severity,raw_severity,confidence,title_en,evidence,remediation_en\r\n",
    );
    for f in redacted(findings, level) {
        let row = [
            f.check_id,
            f.category.label_en().to_string(),
            f.severity.label_en().to_string(),
            f.raw_severity.label_en().to_string(),
            format!("{:.2}", f.confidence),
            f.title_en,
            f.evidence,
            f.remediation_en,
        ];
        out.push_str(&row.iter().map(|v| csv_field(v)).collect::<Vec<_>>().join(","));
        out.push_str("\r\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::audit_http_headers;
    use crate::http::audit_http_response;

    #[test]
    fn catalog_invariants_and_coverage() {
        validate_catalog().unwrap();
        assert!(CATALOG.len() >= 30, "catalog too small: {}", CATALOG.len());
        for cat in Category::ALL {
            assert!(by_category(cat).len() >= 3, "thin category {}", cat.label_en());
        }
        assert!(lookup("tls.expired").is_some());
        assert!(lookup("nope").is_none());
    }

    #[test]
    fn calibration_downgrades_low_confidence_and_loopback() {
        assert_eq!(calibrate(S::High, 0.95, C::Tls, Exposure::Public), S::High);
        assert_eq!(calibrate(S::High, 0.35, C::Tls, Exposure::Public), S::Medium);
        assert_eq!(calibrate(S::High, 0.10, C::Tls, Exposure::Public), S::Low);
        assert_eq!(calibrate(S::High, 0.95, C::Ports, Exposure::Loopback), S::Medium);
        assert_eq!(calibrate(S::High, 0.95, C::Tls, Exposure::Loopback), S::High);
        assert_eq!(Exposure::of_host("127.0.0.1"), Exposure::Loopback);
        assert_eq!(Exposure::of_host("example.test"), Exposure::Public);
    }

    #[test]
    fn header_and_cookie_findings_calibrated() {
        let raw = "HTTP/1.1 200 OK\r\nServer: nginx/1.25\r\n\
                   Set-Cookie: session_id=abc; Path=/\r\n\
                   Set-Cookie: __Host-prefs=1; Path=/\r\n\r\nok";
        let audit = audit_http_response("example.test", 80, raw, 1);
        let findings = finalize(findings_from_http(&audit, Exposure::Public));
        let ids: Vec<&str> = findings.iter().map(|f| f.check_id.as_str()).collect();
        for want in ["headers.hsts", "headers.csp", "headers.server-disclosure",
                     "cookies.missing-secure", "cookies.missing-httponly",
                     "cookies.missing-samesite", "cookies.prefix-violation"] {
            assert!(ids.contains(&want), "missing {want} in {ids:?}");
        }
        // Session cookie missing Secure is upgraded Medium -> High.
        let session = findings.iter()
            .find(|f| f.check_id == "cookies.missing-secure" && f.evidence.contains("session_id"))
            .unwrap();
        assert_eq!(session.severity, S::High);
        // Every emitted id is catalogued; sorted worst-first.
        assert!(findings.iter().all(|f| lookup(&f.check_id).is_some()));
        assert!(findings.windows(2).all(|w| w[0].severity.rank() >= w[1].severity.rank()));
        assert!(risk_score(&findings) > 50);
        assert_eq!(risk_score(&[]), 0);
    }

    #[test]
    fn extra_headers_cors_and_isolation() {
        let raw = "HTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: *\r\n\
                   Access-Control-Allow-Credentials: true\r\n\r\n";
        let findings = audit_extra_headers(raw, Exposure::Public);
        assert!(findings.iter().any(|f| f.check_id == "headers.cors-wildcard-credentials"
            && f.severity == S::High));
        assert!(findings.iter().any(|f| f.check_id == "headers.coep-corp"));
        let safe = "HTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: https://app.example\r\n\
                    Vary: Origin\r\n\
                    Cross-Origin-Embedder-Policy: require-corp\r\n\
                    Cross-Origin-Resource-Policy: same-origin\r\nCache-Control: no-store\r\n\
                    Content-Type: text/html\r\n\
                    Content-Security-Policy: default-src 'self'; object-src 'none'; base-uri 'self'; form-action 'self'\r\n\r\n";
        assert!(audit_extra_headers(safe, Exposure::Public).is_empty());
        // Body must never be audited as headers.
        let body = "HTTP/1.1 200 OK\r\n\r\nAccess-Control-Allow-Origin: *\r\n";
        assert!(!audit_extra_headers(body, Exposure::Public)
            .iter().any(|f| f.check_id.starts_with("headers.cors")));
    }

    #[test]
    fn tls_dns_port_collectors() {
        let tls = TlsInspection {
            host: "example.test".into(), port: 443, sni: None, reachable: true,
            protocol_version: Some("TLS 1.2".into()), tls13_supported: Some(false),
            cipher_suite: Some("TLS_RSA_WITH_RC4_128_SHA".into()), alpn: None,
            certificate: None, chain: vec![], chain_report: None, chain_len: 0, validity: Some(CertValidity::Expired),
            days_remaining: Some(-3), hostname_matches: Some(false),
            chain_trust_verified: false, findings: vec![], error: None, method: "test",
        };
        let ids: Vec<String> = findings_from_tls(&tls, Exposure::Public)
            .iter().map(|f| f.check_id.clone()).collect();
        for want in ["tls.expired", "tls.san-mismatch", "tls.weak-cipher", "tls.no-tls13"] {
            assert!(ids.iter().any(|i| i == want), "missing {want} in {ids:?}");
        }

        let dns = DnsConsistency {
            host: "example.test".into(), answers: vec![], answering_resolvers: 3,
            intersection: vec!["192.0.2.1".into()],
            union: vec!["192.0.2.1".into(), "198.51.100.9".into()],
            divergent: vec!["198.51.100.9".into()], consistent: false,
            signal: crate::confidence::Signal::abstain("x", crate::confidence::EvidenceClass::Weak, "t"),
        };
        let f = findings_from_dns(&dns, Exposure::Public);
        // Divergence plus the wave-11 reserved-address check (the
        // fixture answers are TEST-NET documentation addresses).
        assert_eq!(f.len(), 2, "{f:?}");
        let divergent = f.iter().find(|x| x.check_id == "dns.divergent").unwrap();
        assert!(divergent.confidence > 0.85, "3 resolvers strengthen divergence");
        assert!(f.iter().any(|x| x.check_id == "dns.reserved-address"));

        let report = PortScanReport {
            host: "example.test".into(), resolved: vec![], open_ports: vec![23, 443],
            concurrency: 8, rate_limit_per_sec: None, elapsed_ms: 1, elapsed_us: 1000,
            ports: vec![
                crate::portscan::PortScanResult { port: 23, state: PortState::Open, open: true,
                    banner: None, fingerprint: None, latency_ms: 1, latency_us: 1000, error: None },
                crate::portscan::PortScanResult { port: 443, state: PortState::Open, open: true,
                    banner: None, fingerprint: None, latency_ms: 1, latency_us: 1000, error: None },
                crate::portscan::PortScanResult { port: 22, state: PortState::FilteredOrTimeout,
                    open: false, banner: None, fingerprint: None, latency_ms: 1, latency_us: 1000, error: None },
            ],
        };
        let findings = findings_from_ports(&report, Exposure::Public);
        let telnet = findings.iter().find(|f| f.evidence.contains("Telnet")).unwrap();
        assert_eq!(telnet.severity, S::High);
        let filtered = findings.iter().find(|f| f.check_id == "ports.filtered-ambiguous").unwrap();
        assert_eq!(filtered.severity, S::Info);
        // Same telnet on loopback downgrades.
        let local = findings_from_ports(&report, Exposure::Loopback);
        assert_eq!(local.iter().find(|f| f.evidence.contains("Telnet")).unwrap().severity, S::Medium);
    }

    #[test]
    fn summary_en_and_redacted_exports() {
        let audit = audit_http_headers("HTTP/1.1 200 OK\r\n\r\n");
        let mut findings = findings_from_headers(&audit, Exposure::Public);
        findings.push(make_finding("ports.sensitive-open", S::High, 0.95,
            "Redis 6379 open on 192.168.1.5 token=supersecret user@example.test /home/ali/x.log",
            Exposure::Public));
        let findings = finalize(findings);

        let en = summary_en("example.test", &findings);
        assert!(en.contains("risk") && en.contains("Unproven"), "{en}");

        let json = findings_json("example.test", &findings, RedactionLevel::Standard).unwrap();
        for leak in ["supersecret", "192.168.1.5", "user@example.test", "/home/ali"] {
            assert!(!json.contains(leak), "leaked {leak}: {json}");
        }
        assert!(json.contains("summary_en") && !json.contains("summary_fa") && json.contains("x.x.x.x"));
        let strict = findings_json("example.test", &findings, RedactionLevel::Strict).unwrap();
        assert!(!strict.contains("\"host\": \"example.test\""), "{strict}");

        let csv = findings_csv(&findings, RedactionLevel::Standard);
        assert!(csv.starts_with("check_id,category,severity"));
        assert!(!csv.contains("supersecret") && !csv.contains("192.168.1.5"));
        // Formula injection + quoting guards.
        let evil = vec![make_finding("headers.other", S::Low, 0.8,
            "=cmd|calc, \"quoted\"", Exposure::Public)];
        let csv = findings_csv(&evil, RedactionLevel::None);
        assert!(csv.contains("'=cmd"), "{csv}");
        assert!(csv.contains("\"\"quoted\"\""), "{csv}");
    }

    #[test]
    fn redact_evidence_catches_spaced_secrets() {
        // Regression: the old token-local redactor only scrubbed the
        // label token, so the credential after it leaked verbatim
        // into exported evidence / scrubbed API strings.
        for (evidence, secret) in [
            ("Authorization: Bearer hunter2value end", "hunter2value"),
            ("Authorization: Basic dXNlcjpwYXNz end", "dXNlcjpwYXNz"),
            ("Cookie: session=hunter2value; theme=dark", "hunter2value"),
            ("Set-Cookie: sid=hunter2value; Path=/", "hunter2value"),
            ("x-api-key: hunter2value end", "hunter2value"),
            ("\"api_key\": \"hunter2value\"", "hunter2value"),
            ("token= hunter2value end", "hunter2value"),
            ("password: hunter2value end", "hunter2value"),
        ] {
            let out = redact_evidence(evidence, RedactionLevel::Standard);
            assert!(!out.contains(secret), "leaked {secret}: {out}");
        }
        // Multibyte text before an attached label must not panic
        // (old fallback sliced at a guessed byte offset).
        let out = redact_evidence("\u{1f600}\u{1f600};bearerhunter2value", RedactionLevel::Standard);
        assert!(!out.contains("hunter2value"), "{out}");
        // Long evidence keeps its tail: the core redactor's 512-char
        // cap must not truncate scanner exports.
        let long = format!("token=hunter2value {} tail-marker", "word ".repeat(200));
        let out = redact_evidence(&long, RedactionLevel::Standard);
        assert!(!out.contains("hunter2value") && out.contains("tail-marker"), "{out}");
        // Scanner-specific pass still applies after core scrubbing.
        let out = redact_evidence("host 192.168.1.5 mail user@example.test /home/ali/x",
            RedactionLevel::Standard);
        assert!(!out.contains("192.168.1.5") && !out.contains("/home/ali"), "{out}");
    }

    #[test]
    fn wave9_tls_dns_port_watch_collectors() {
        validate_catalog().unwrap();
        assert!(CATALOG.len() >= 55, "catalog {}", CATALOG.len());
        for cat in Category::ALL {
            assert!(by_category(cat).len() >= 3, "thin {}", cat.label_en());
        }
        let cert = crate::tls::CertificateInfo {
            subject_cn: Some("example.test".into()), subject_org: None,
            issuer_cn: Some("CA".into()), issuer_org: None, serial_hex: "01".into(),
            not_before_unix: 0, not_before_iso: String::new(),
            not_after_unix: 800 * 86_400, not_after_iso: String::new(),
            san_dns: vec!["*.example.test".into()], san_ips: vec![],
            is_ca: Some(true), self_signed: false,
            signature_algorithm_oid: "1.2.840.113549.1.1.5".into(),
            public_key_algorithm_oid: "1.2.840.113549.1.1.1".into(),
            subject_name_hex: String::new(), issuer_name_hex: String::new(),
            path_len_constraint: None, key_usage_cert_sign: None, key_usage_digital_signature: None,
            key_usage_key_encipherment: None,
            key_bits: None, key_curve_oid: None, ext_key_usage_oids: Vec::new(),
        };
        let tls = TlsInspection {
            host: "example.test".into(), port: 443, sni: None, reachable: true,
            protocol_version: Some("TLS 1.0".into()), tls13_supported: Some(false),
            cipher_suite: Some("TLS_RSA_WITH_AES_128_CBC_SHA".into()), alpn: None,
            certificate: Some(cert), chain: vec![], chain_report: None, chain_len: 1, validity: Some(CertValidity::Valid),
            days_remaining: Some(700), hostname_matches: Some(true),
            chain_trust_verified: false, findings: vec![], error: None, method: "test",
        };
        let ids: Vec<String> = findings_from_tls(&tls, Exposure::Public)
            .iter().map(|f| f.check_id.clone()).collect();
        for want in ["tls.old-protocol", "tls.no-forward-secrecy", "tls.weak-signature",
                     "tls.long-validity", "tls.wildcard", "tls.ca-leaf"] {
            assert!(ids.iter().any(|i| i == want), "missing {want} in {ids:?}");
        }
        let mut ecdhe = tls.clone();
        ecdhe.cipher_suite = Some("TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256".into());
        assert!(findings_from_tls(&ecdhe, Exposure::Public).iter()
            .all(|f| f.check_id != "tls.no-forward-secrecy"));
        // DNS: private answer + partial failure + email auth states.
        let dns = DnsConsistency {
            host: "example.test".into(),
            answers: vec![
                crate::dns::ResolverAnswer { resolver_id: "a".into(), source: "udp".into(),
                    addresses: vec!["192.168.1.5".into()], rtt_ms: 1, rtt_us: 1000, error: None },
                crate::dns::ResolverAnswer { resolver_id: "b".into(), source: "udp".into(),
                    addresses: vec!["192.168.1.5".into()], rtt_ms: 1, rtt_us: 1000, error: None },
                crate::dns::ResolverAnswer { resolver_id: "c".into(), source: "udp".into(),
                    addresses: vec![], rtt_ms: 1, rtt_us: 1000, error: Some("timeout".into()) },
            ],
            answering_resolvers: 2, intersection: vec!["192.168.1.5".into()],
            union: vec!["192.168.1.5".into()], divergent: vec![], consistent: true,
            signal: crate::confidence::Signal::abstain("x", crate::confidence::EvidenceClass::Weak, "t"),
        };
        let ids: Vec<String> = findings_from_dns(&dns, Exposure::Public)
            .iter().map(|f| f.check_id.clone()).collect();
        assert!(ids.iter().any(|i| i == "dns.private-address"), "{ids:?}");
        assert!(ids.iter().any(|i| i == "dns.partial-resolver-failure"), "{ids:?}");
        assert!(findings_from_dns(&dns, Exposure::Loopback).iter()
            .all(|f| f.check_id != "dns.private-address"));
        let auth = crate::dns::analyze_email_auth("example.test",
            &["v=spf1 +all".into()], &["v=DMARC1; p=none".into()], vec![], true);
        let ids: Vec<String> = findings_from_email_auth(&auth, Exposure::Public)
            .iter().map(|f| f.check_id.clone()).collect();
        assert!(ids.iter().any(|i| i == "dns.spf-weak") && ids.iter().any(|i| i == "dns.dmarc-none"), "{ids:?}");
        let missing = crate::dns::analyze_email_auth("example.test", &[], &[], vec![], true);
        let ids: Vec<String> = findings_from_email_auth(&missing, Exposure::Public)
            .iter().map(|f| f.check_id.clone()).collect();
        assert!(ids.iter().any(|i| i == "dns.spf-missing") && ids.iter().any(|i| i == "dns.dmarc-missing"));
        let unproven = crate::dns::analyze_email_auth("example.test", &[], &[],
            vec!["timeout".into()], false);
        let f = findings_from_email_auth(&unproven, Exposure::Public);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].check_id, "dns.email-auth-unproven");
        // Ports: new sensitive services + many-open aggregate.
        let mut ports: Vec<crate::portscan::PortScanResult> = (0..12u16).map(|i| {
            crate::portscan::PortScanResult { port: 9000 + i, state: PortState::Open, open: true,
                banner: None, fingerprint: None, latency_ms: 1, latency_us: 1000, error: None }
        }).collect();
        ports.push(crate::portscan::PortScanResult { port: 2375, state: PortState::Open, open: true,
            banner: None, fingerprint: None, latency_ms: 1, latency_us: 1000, error: None });
        let report = PortScanReport { host: "example.test".into(), resolved: vec![],
            open_ports: ports.iter().map(|p| p.port).collect(), concurrency: 8,
            rate_limit_per_sec: Some(20), elapsed_ms: 1, elapsed_us: 1000, ports };
        let findings = findings_from_ports(&report, Exposure::Public);
        assert!(findings.iter().any(|f| f.check_id == "ports.many-open"));
        assert!(findings.iter().any(|f| f.evidence.contains("Docker") && f.severity == S::High));
        // Watch alerts fold into findings.
        let alert = crate::watch::WatchAlert {
            kind: crate::watch::WatchAlertKind::UptimeDown,
            severity: crate::watch::AlertSeverity::Critical,
            code: "SCANNER_UPTIME_DOWN".into(), target: "site".into(),
            en: "is DOWN".into(), at_unix: 0,
            threshold_days: None, days_remaining: None,
        };
        let f = findings_from_watch(&[alert], Exposure::Public);
        assert_eq!(f[0].check_id, "watch.uptime-down");
        assert_eq!(f[0].severity, S::High);
        assert!(f[0].title_en.is_ascii() && f[0].remediation_en.is_ascii());
    }

    #[test]
    fn wave9_header_and_cookie_depth() {
        // Duplicate conflicting HSTS + report-only CSP + no cache policy.
        let raw = "HTTP/1.1 200 OK\r\nStrict-Transport-Security: max-age=1\r\n\
                   Strict-Transport-Security: max-age=31536000\r\n\
                   Content-Security-Policy-Report-Only: default-src 'self'\r\n\r\n";
        let findings = audit_extra_headers(raw, Exposure::Public);
        let dup = findings.iter().find(|f| f.check_id == "headers.duplicate-security-header").unwrap();
        assert_eq!(dup.severity, S::Medium);
        assert!(findings.iter().any(|f| f.check_id == "headers.csp-report-only"));
        assert!(findings.iter().any(|f| f.check_id == "headers.cache-control-missing"));
        // Cleartext + downgrade via HttpAudit.
        let audit = audit_http_response("example.test", 80,
            "HTTP/1.1 200 OK\r\nCache-Control: no-store\r\n\r\n", 1);
        assert!(findings_from_http(&audit, Exposure::Public).iter()
            .any(|f| f.check_id == "headers.cleartext-http"));
        let audit = audit_http_response("example.test", 443,
            "HTTP/1.1 302 Found\r\nLocation: http://example.test/\r\nCache-Control: no-store\r\n\r\n", 1);
        assert!(findings_from_http(&audit, Exposure::Public).iter()
            .any(|f| f.check_id == "headers.redirect-downgrade"));
        // __Host- full rules: Domain present violates even with Secure+Path=/.
        let audit = audit_http_response("example.test", 443,
            "HTTP/1.1 200 OK\r\nCache-Control: no-store\r\n\
             Set-Cookie: __Host-id=1; Secure; HttpOnly; SameSite=Lax; Path=/; Domain=example.test\r\n\r\n", 1);
        assert!(findings_from_http(&audit, Exposure::Public).iter()
            .any(|f| f.check_id == "cookies.prefix-violation"));
        // Confidence stats + category counts feed reporting.
        let findings = finalize(findings_from_http(&audit, Exposure::Public));
        let (mean, min, _low) = confidence_stats(&findings);
        assert!(mean > 0.0 && min > 0.0 && min <= mean);
        assert_eq!(counts_by_category(&findings)["watch"], 0);
    }

    #[test]
    fn wave21_refused_http_and_tls_produce_no_findings() {
        // Live localhost, both ports closed: header/TLS findings
        // would be fabricated evidence — there must be none.
        let closed_http = std::net::TcpListener::bind("127.0.0.1:0").unwrap()
            .local_addr().unwrap().port();
        let http = crate::http::audit_http(
            "127.0.0.1", closed_http, std::time::Duration::from_millis(500));
        assert!(http.status.is_none() && http.error.is_some());
        assert!(findings_from_http(&http, Exposure::Loopback).is_empty(),
            "refused HTTP emitted header findings");
        let closed_tls = std::net::TcpListener::bind("127.0.0.1:0").unwrap()
            .local_addr().unwrap().port();
        let tls = crate::tls::inspect_tls(
            "127.0.0.1", closed_tls, std::time::Duration::from_millis(500));
        assert!(!tls.reachable && tls.certificate.is_none());
        assert!(findings_from_tls(&tls, Exposure::Loopback).is_empty(),
            "refused TLS emitted certificate findings");
    }

    #[test]
    fn localhost_live_proof_end_to_end() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for _ in 0..2 {
                let Ok((mut s, _)) = listener.accept() else { return };
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf);
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nServer: fixture/2.0\r\n\
                    Access-Control-Allow-Origin: *\r\n\
                    Set-Cookie: auth_token=xyz; Path=/\r\nContent-Length: 2\r\n\r\nok");
            }
        });
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap()
            .local_addr().unwrap().port();
        let audit = crate::audit::audit_host("127.0.0.1", &crate::audit::AuditOptions {
            ports: vec![port], do_dns: false, tls_port: closed, http_port: port,
            timeout: std::time::Duration::from_secs(2), ..Default::default()
        });
        let findings = findings_from_audit(&audit);
        let ids: Vec<&str> = findings.iter().map(|f| f.check_id.as_str()).collect();
        for want in ["headers.hsts", "headers.server-disclosure",
                     "cookies.missing-secure", "ports.open"] {
            assert!(ids.contains(&want), "missing {want} in {ids:?}");
        }
        // Wave 21: the closed TLS port was not in --ports, so it is
        // neither probed nor reported as a certificate finding.
        assert!(!ids.contains(&"tls.no-certificate"), "{ids:?}");
        assert!(audit.tls.is_none(), "TLS outside --ports must be skipped: {:?}", audit.summaries);
        // auth_token on loopback: upgraded to High raw, loopback -> Medium.
        let cookie = findings.iter().find(|f| f.check_id == "cookies.missing-secure").unwrap();
        assert_eq!(cookie.raw_severity, S::High);
        assert_eq!(cookie.severity, S::Medium);
        let json = findings_json("127.0.0.1", &findings, RedactionLevel::Standard).unwrap();
        assert!(!json.contains("auth_token=xyz"), "cookie value must never appear: {json}");
    }

    #[test]
    fn chain_issues_become_catalog_findings() {
        use crate::tls::{ChainIssue, ChainReport};
        let tls = TlsInspection {
            host: "example.test".into(), port: 443, sni: None, reachable: true,
            protocol_version: Some("TLS 1.2".into()), tls13_supported: Some(true),
            cipher_suite: Some("TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256".into()), alpn: None,
            certificate: None, chain: vec![],
            chain_report: Some(ChainReport {
                cert_count: 2, structurally_complete: false,
                signature_verified: false, trust_verified: false,
                issues: vec![
                    ChainIssue { code: "issuer_mismatch".into(), cert_index: 0,
                                 detail: "issuer does not match".into() },
                    ChainIssue { code: "incomplete_chain".into(), cert_index: 1,
                                 detail: "issuing CA not presented".into() },
                    ChainIssue { code: "intermediate_not_ca".into(), cert_index: 1,
                                 detail: "CA=false".into() },
                    ChainIssue { code: "expired".into(), cert_index: 1,
                                 detail: "expired".into() },
                ],
            }),
            chain_len: 2, validity: Some(CertValidity::Valid),
            days_remaining: Some(100), hostname_matches: Some(true),
            chain_trust_verified: false, findings: vec![], error: None, method: "test",
        };
        let ids: Vec<String> = findings_from_tls(&tls, Exposure::Public)
            .iter().map(|f| f.check_id.clone()).collect();
        for want in ["tls.chain-broken", "tls.chain-incomplete", "tls.intermediate-not-ca"] {
            assert!(ids.iter().any(|i| i == want), "missing {want} in {ids:?}");
            assert!(lookup(want).is_some(), "{want} not in catalog");
        }
        // Catalog grew 59 -> 62 with the chain checks (wave 10) and
        // 62 -> 78 in wave 11; the intermediate-expired issue in this
        // fixture now surfaces instead of being dropped.
        assert!(ids.iter().any(|i| i == "tls.chain-cert-expired"), "{ids:?}");
        assert_eq!(CATALOG.len(), 99, "86 in wave 15, +13 in wave 16");
        validate_catalog().unwrap();
    }

    #[test]
    fn wave11_catalog_counts() {
        validate_catalog().unwrap();
        assert_eq!(CATALOG.len(), 99, "wave 15 had 86");
        // Wave 16: +7 headers, +1 tls, +3 dns, +1 ports, +1 cookies.
        assert_eq!(by_category(C::Headers).len(), 33);
        assert_eq!(by_category(C::Tls).len(), 23);
        assert_eq!(by_category(C::Dns).len(), 19);
        assert_eq!(by_category(C::Ports).len(), 9);
        assert_eq!(by_category(C::Cookies).len(), 11);
        assert_eq!(by_category(C::Watch).len(), 4);
        for id in ["headers.csp-incomplete-directives", "headers.cache-control-sensitive",
                   "headers.content-type-missing", "tls.no-san", "tls.weak-key",
                   "tls.eku-not-serverauth", "tls.chain-cert-expired",
                   "dns.reserved-address", "dns.spf-lookup-limit", "dns.dmarc-multiple",
                   "dns.dmarc-partial", "ports.database-open", "ports.remote-access-open",
                   "ports.banner-mismatch", "cookies.samesite-invalid",
                   "cookies.duplicate-name"] {
            assert!(lookup(id).is_some(), "{id} not catalogued");
        }
    }

    #[test]
    fn wave11_header_checks() {
        // CSP without base-uri; object-src covered by default-src.
        let raw = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nCache-Control: no-store\r\n\
                   Content-Security-Policy: default-src 'self'\r\n\r\n";
        let f = audit_extra_headers(raw, Exposure::Public);
        let csp = f.iter().find(|x| x.check_id == "headers.csp-incomplete-directives").unwrap();
        assert!(csp.evidence.contains("base-uri"), "{}", csp.evidence);
        assert!(!csp.evidence.contains("object-src"), "{}", csp.evidence);
        // No default-src either: both missing.
        let raw = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nCache-Control: no-store\r\n\
                   Content-Security-Policy: script-src 'self'\r\n\r\n";
        let f = audit_extra_headers(raw, Exposure::Public);
        let csp = f.iter().find(|x| x.check_id == "headers.csp-incomplete-directives").unwrap();
        assert!(csp.evidence.contains("object-src"), "{}", csp.evidence);
        // Complete CSP: no finding.
        let raw = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nCache-Control: no-store\r\n\
                   Content-Security-Policy: default-src 'self'; object-src 'none'; base-uri 'self'\r\n\r\n";
        assert!(audit_extra_headers(raw, Exposure::Public).iter()
            .all(|x| x.check_id != "headers.csp-incomplete-directives"));
        // Shared caching + Set-Cookie.
        let raw = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\
                   Cache-Control: public, max-age=3600\r\nSet-Cookie: prefs=dark; Secure\r\n\r\n";
        assert!(audit_extra_headers(raw, Exposure::Public).iter()
            .any(|x| x.check_id == "headers.cache-control-sensitive"));
        // Public caching without a cookie is fine; private with cookie is fine.
        let raw = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nCache-Control: public\r\n\r\n";
        assert!(audit_extra_headers(raw, Exposure::Public).iter()
            .all(|x| x.check_id != "headers.cache-control-sensitive"));
        let raw = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\
                   Cache-Control: private, no-store\r\nSet-Cookie: prefs=dark; Secure\r\n\r\n";
        assert!(audit_extra_headers(raw, Exposure::Public).iter()
            .all(|x| x.check_id != "headers.cache-control-sensitive"));
        // Content-Type: 200 without it flags; 204 exempt; unknown status unclaimed.
        let raw = "HTTP/1.1 200 OK\r\nCache-Control: no-store\r\n\r\n";
        assert!(audit_extra_headers(raw, Exposure::Public).iter()
            .any(|x| x.check_id == "headers.content-type-missing"));
        let raw = "HTTP/1.1 204 No Content\r\nCache-Control: no-store\r\n\r\n";
        assert!(audit_extra_headers(raw, Exposure::Public).iter()
            .all(|x| x.check_id != "headers.content-type-missing"));
        let pairs = vec![("cache-control".to_string(), "no-store".to_string())];
        assert!(audit_extra_header_pairs(&pairs, Exposure::Public).iter()
            .all(|x| x.check_id != "headers.content-type-missing"));
    }

    #[test]
    fn wave11_cookie_checks() {
        let audit = audit_http_response("example.test", 443,
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nCache-Control: no-store\r\n\
             Set-Cookie: a=1; Secure; HttpOnly; SameSite=Sometimes\r\n\
             Set-Cookie: dup=1; Secure; HttpOnly; SameSite=Lax; Path=/\r\n\
             Set-Cookie: dup=2; Secure; HttpOnly; SameSite=Lax; Path=/app\r\n\r\n", 1);
        let f = findings_from_http(&audit, Exposure::Public);
        assert!(f.iter().any(|x| x.check_id == "cookies.samesite-invalid"), "{f:?}");
        let dup = f.iter().find(|x| x.check_id == "cookies.duplicate-name").unwrap();
        assert!(dup.evidence.contains("dup") && dup.evidence.contains('2'));
        // Adversarial Max-Age saturates instead of failing to parse.
        let audit = audit_http_response("example.test", 443,
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nCache-Control: no-store\r\n\
             Set-Cookie: session_id=abc; Secure; HttpOnly; SameSite=Lax; \
             Max-Age=999999999999999999999999999999\r\n\r\n", 1);
        assert_eq!(audit.cookies[0].max_age_secs, Some(i64::MAX));
        assert!(findings_from_http(&audit, Exposure::Public).iter()
            .any(|x| x.check_id == "cookies.long-lived"));
    }

    #[test]
    fn wave11_tls_checks() {
        let cert = crate::tls::CertificateInfo {
            subject_cn: Some("example.test".into()), subject_org: None,
            issuer_cn: Some("CA".into()), issuer_org: None, serial_hex: "01".into(),
            not_before_unix: 0, not_before_iso: String::new(),
            not_after_unix: 300 * 86_400, not_after_iso: String::new(),
            san_dns: vec![], san_ips: vec![],
            is_ca: Some(false), self_signed: false,
            signature_algorithm_oid: "1.2.840.113549.1.1.11".into(),
            public_key_algorithm_oid: "1.2.840.113549.1.1.1".into(),
            subject_name_hex: String::new(), issuer_name_hex: String::new(),
            path_len_constraint: None, key_usage_cert_sign: None, key_usage_digital_signature: None,
            key_usage_key_encipherment: None,
            key_bits: Some(1024), key_curve_oid: None,
            ext_key_usage_oids: vec!["1.3.6.1.5.5.7.3.2".into()], // clientAuth only
        };
        let tls = TlsInspection {
            host: "example.test".into(), port: 443, sni: None, reachable: true,
            protocol_version: Some("TLS 1.2".into()), tls13_supported: Some(true),
            cipher_suite: Some("TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256".into()), alpn: None,
            certificate: Some(cert), chain: vec![], chain_report: None, chain_len: 1,
            validity: Some(CertValidity::Valid), days_remaining: Some(3),
            hostname_matches: Some(true), chain_trust_verified: false,
            findings: vec![], error: None, method: "test",
        };
        let f = findings_from_tls(&tls, Exposure::Public);
        let ids: Vec<&str> = f.iter().map(|x| x.check_id.as_str()).collect();
        for want in ["tls.no-san", "tls.weak-key", "tls.eku-not-serverauth"] {
            assert!(ids.contains(&want), "missing {want} in {ids:?}");
        }
        // 3 days left is High, not Medium.
        assert_eq!(f.iter().find(|x| x.check_id == "tls.expiring-soon").unwrap().severity, S::High);
        // Strong key + SAN + serverAuth: none of the three fire.
        let mut good = tls.clone();
        let cert = good.certificate.as_mut().unwrap();
        cert.san_dns = vec!["example.test".into()];
        cert.key_bits = Some(2048);
        cert.ext_key_usage_oids = vec!["1.3.6.1.5.5.7.3.1".into()];
        good.days_remaining = Some(200);
        let ids: Vec<String> = findings_from_tls(&good, Exposure::Public)
            .iter().map(|x| x.check_id.clone()).collect();
        for unwanted in ["tls.no-san", "tls.weak-key", "tls.eku-not-serverauth", "tls.expiring-soon"] {
            assert!(!ids.iter().any(|i| i == unwanted), "unexpected {unwanted} in {ids:?}");
        }
        // EC P-192 is weak (High); P-256 is not.
        let mut ec = good.clone();
        let cert = ec.certificate.as_mut().unwrap();
        cert.public_key_algorithm_oid = "1.2.840.10045.2.1".into();
        cert.key_bits = Some(192);
        cert.key_curve_oid = Some("1.2.840.10045.3.1.1".into());
        let f = findings_from_tls(&ec, Exposure::Public);
        assert_eq!(f.iter().find(|x| x.check_id == "tls.weak-key").unwrap().severity, S::High);
        ec.certificate.as_mut().unwrap().key_bits = Some(256);
        assert!(findings_from_tls(&ec, Exposure::Public).iter()
            .all(|x| x.check_id != "tls.weak-key"));
    }

    #[test]
    fn wave11_dns_email_checks() {
        // SPF lookup limit: 11 includes.
        let spf = format!("v=spf1 {} -all", vec!["include:_spf.example.test"; 11].join(" "));
        let auth = crate::dns::analyze_email_auth("example.test",
            &[spf], &["v=DMARC1; p=reject".into()], vec![], true);
        assert!(findings_from_email_auth(&auth, Exposure::Public).iter()
            .any(|x| x.check_id == "dns.spf-lookup-limit"));
        // Exactly 10 is allowed.
        let spf = format!("v=spf1 {} -all", vec!["include:_spf.example.test"; 10].join(" "));
        let auth = crate::dns::analyze_email_auth("example.test",
            &[spf], &["v=DMARC1; p=reject".into()], vec![], true);
        assert!(findings_from_email_auth(&auth, Exposure::Public).iter()
            .all(|x| x.check_id != "dns.spf-lookup-limit"));
        // Multiple DMARC records.
        let auth = crate::dns::analyze_email_auth("example.test",
            &["v=spf1 -all".into()],
            &["v=DMARC1; p=reject".into(), "v=DMARC1; p=none".into()], vec![], true);
        assert_eq!(auth.dmarc_record_count, 2);
        assert!(findings_from_email_auth(&auth, Exposure::Public).iter()
            .any(|x| x.check_id == "dns.dmarc-multiple"));
        // Partial enforcement: pct and weaker sp.
        for dmarc in ["v=DMARC1; p=reject; pct=50", "v=DMARC1; p=reject; sp=none"] {
            let auth = crate::dns::analyze_email_auth("example.test",
                &["v=spf1 -all".into()], &[dmarc.into()], vec![], true);
            assert!(findings_from_email_auth(&auth, Exposure::Public).iter()
                .any(|x| x.check_id == "dns.dmarc-partial"), "{dmarc}");
        }
        let auth = crate::dns::analyze_email_auth("example.test",
            &["v=spf1 -all".into()],
            &["v=DMARC1; p=reject; pct=100; sp=reject; rua=mailto:dmarc@example.test".into()],
            vec![], true);
        assert!(findings_from_email_auth(&auth, Exposure::Public).is_empty());
        // Reserved ranges; private stays private, public stays clean.
        for (ip, label) in [("192.0.2.9", "documentation"), ("100.64.1.2", "CGNAT"),
                            ("198.18.0.5", "benchmarking"), ("224.0.0.1", "multicast"),
                            ("0.0.0.0", "unspecified"), ("240.1.2.3", "reserved")] {
            let got = reserved_address_label(ip.parse().unwrap()).unwrap();
            assert!(got.contains(label), "{ip}: {got}");
        }
        assert!(reserved_address_label("192.168.1.1".parse().unwrap()).is_none());
        assert!(reserved_address_label("93.184.216.34".parse().unwrap()).is_none());
        assert!(reserved_address_label("2001:db8::1".parse().unwrap()).is_some());
    }

    #[test]
    fn wave11_port_routing_and_banner_confidence() {
        use crate::checks::{ServiceFingerprint, ServiceKind};
        let fp = |service, conf| Some(ServiceFingerprint {
            service, product: None, version: None, confidence: conf,
            evidence: "banner".into(),
        });
        let result = |port, fingerprint| crate::portscan::PortScanResult {
            port, state: PortState::Open, open: true, banner: None,
            fingerprint, latency_ms: 1, latency_us: 1000, error: None,
        };
        let report = PortScanReport {
            host: "example.test".into(), resolved: vec![],
            open_ports: vec![6379, 3389, 3306, 443], concurrency: 8,
            rate_limit_per_sec: None, elapsed_ms: 1, elapsed_us: 1000,
            ports: vec![
                result(6379, None),                                  // database, unconfirmed
                result(3389, None),                                  // remote access
                result(3306, fp(ServiceKind::Mysql, 0.85)),          // database, confirmed
                result(443, fp(ServiceKind::Ssh, 0.95)),             // mismatch
            ],
        };
        let f = findings_from_ports(&report, Exposure::Public);
        let redis = f.iter().find(|x| x.check_id == "ports.database-open"
            && x.evidence.contains("Redis")).unwrap();
        assert_eq!(redis.confidence, 0.90);
        assert!(redis.evidence.contains("assumed from port number"), "{}", redis.evidence);
        assert!(f.iter().any(|x| x.check_id == "ports.remote-access-open"
            && x.evidence.contains("RDP")));
        let mysql = f.iter().find(|x| x.check_id == "ports.database-open"
            && x.evidence.contains("MySQL")).unwrap();
        assert_eq!(mysql.confidence, 0.97);
        let mismatch = f.iter().find(|x| x.check_id == "ports.banner-mismatch").unwrap();
        assert!(mismatch.evidence.contains("443"), "{}", mismatch.evidence);
        // A port-number guess fingerprint (0.35) never claims mismatch.
        let report2 = PortScanReport {
            ports: vec![result(443, fp(ServiceKind::Https, 0.35))],
            open_ports: vec![443], ..report.clone()
        };
        assert!(findings_from_ports(&report2, Exposure::Public).iter()
            .all(|x| x.check_id != "ports.banner-mismatch"));
    }

    #[test]
    fn wave11_risk_diminishing_sanitize_and_exposure() {
        // Twenty repeats of one check < five distinct checks of same weight.
        let repeat: Vec<Finding> = (0..20).map(|i| make_finding(
            "cookies.missing-httponly", S::Medium, 0.95,
            format!("cookie c{i}"), Exposure::Public)).collect();
        let distinct_ids = ["cookies.missing-httponly", "cookies.missing-secure",
            "headers.hsts", "headers.csp", "tls.expired"];
        let distinct: Vec<Finding> = distinct_ids.iter().map(|id| make_finding(
            id, S::Medium, 0.95, "evidence", Exposure::Public)).collect();
        assert!(risk_score(&repeat) < risk_score(&distinct),
            "repeat {} vs distinct {}", risk_score(&repeat), risk_score(&distinct));
        // NaN confidence contributes nothing and never poisons the score.
        let mut nan = make_finding("tls.expired", S::High, f64::NAN, "x", Exposure::Public);
        assert_eq!(nan.confidence, 0.0);
        nan.confidence = f64::NAN; // hand-built finding bypassing make_finding
        assert_eq!(risk_score(&[nan.clone()]), 0);
        assert_eq!(confidence_stats(&[nan]).0, 0.0);
        assert_eq!(calibrate(S::High, f64::NAN, C::Tls, Exposure::Public), S::Low);
        // Evidence cannot forge report lines.
        let evil = make_finding("ports.version-disclosure", S::Low, 0.8,
            "banner\r\n- [high] forged finding\x07\x1b[31m", Exposure::Public);
        assert!(!evil.evidence.contains('\n') && !evil.evidence.contains('\x07'));
        assert!(sanitize_evidence(&"x".repeat(500)).chars().count() <= 243);
        // Exposure classes.
        assert_eq!(Exposure::of_host("192.168.1.5"), Exposure::Private);
        assert_eq!(Exposure::of_host("100.64.1.2"), Exposure::Private);
        assert_eq!(Exposure::of_host("fd00::1"), Exposure::Private);
        assert_eq!(Exposure::of_host("::1"), Exposure::Loopback);
        assert_eq!(Exposure::of_host("93.184.216.34"), Exposure::Public);
        // Private-network exposure is reachable: no loopback downgrade.
        assert_eq!(calibrate(S::High, 0.95, C::Ports, Exposure::Private), S::High);
        assert_eq!(confidence_band(0.95), "very high");
        assert_eq!(confidence_band(f64::NAN), "low");
    }

    #[test]
    fn wave12_new_checks_and_value_aware_extra_headers() {
        validate_catalog().unwrap();
        assert_eq!(CATALOG.len(), 99);
        for id in ["headers.vary-origin-missing",
                   "headers.hsts-preload-ineligible",
                   "cookies.partitioned-without-secure"] {
            assert!(lookup(id).is_some(), "{id}");
        }
        let has = |raw: &str, id: &str| {
            audit_extra_headers(raw, Exposure::Public)
                .iter().any(|f| f.check_id == id)
        };
        // Origin-specific CORS without Vary: Origin.
        let raw = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nCache-Control: no-store\r\nAccess-Control-Allow-Origin: https://app.example\r\nCross-Origin-Embedder-Policy: require-corp\r\nCross-Origin-Resource-Policy: same-origin\r\n\r\n";
        assert!(has(raw, "headers.vary-origin-missing"));
        let raw_vary = raw.replace("\r\n\r\n", "\r\nVary: Accept-Encoding, Origin\r\n\r\n");
        assert!(!has(&raw_vary, "headers.vary-origin-missing"));
        // COEP unsafe-none / CORP cross-origin isolate nothing.
        let raw = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nCache-Control: no-store\r\nCross-Origin-Embedder-Policy: unsafe-none\r\nCross-Origin-Resource-Policy: cross-origin\r\n\r\n";
        assert!(has(raw, "headers.coep-corp"));
        // no-store/private override public; s-maxage=0 is not shared.
        for cc in ["public, no-store", "public, private", "s-maxage=0"] {
            let raw = format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nCache-Control: {cc}\r\nSet-Cookie: a=b\r\nCross-Origin-Embedder-Policy: require-corp\r\nCross-Origin-Resource-Policy: same-origin\r\n\r\n");
            assert!(!has(&raw, "headers.cache-control-sensitive"), "{cc}");
        }
        // Wildcard base-uri is not hardening.
        let raw = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nCache-Control: no-store\r\nContent-Security-Policy: default-src 'self'; base-uri *; object-src 'none'\r\nCross-Origin-Embedder-Policy: require-corp\r\nCross-Origin-Resource-Policy: same-origin\r\n\r\n";
        assert!(has(raw, "headers.csp-incomplete-directives"));
        // HSTS preload token without requirements.
        let raw = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nCache-Control: no-store\r\nStrict-Transport-Security: max-age=86400; preload\r\nCross-Origin-Embedder-Policy: require-corp\r\nCross-Origin-Resource-Policy: same-origin\r\n\r\n";
        assert!(has(raw, "headers.hsts-preload-ineligible"));
        let raw = raw.replace("max-age=86400; preload",
            "max-age=31536000; includeSubDomains; preload");
        assert!(!has(&raw, "headers.hsts-preload-ineligible"));
        // Partitioned without Secure, via the cookie collector.
        let cookies = crate::http::audit_cookies(
            "HTTP/1.1 200 OK\r\nSet-Cookie: id=1; Partitioned; SameSite=None; HttpOnly\r\n\r\n");
        let findings = findings_from_cookies(&cookies, Exposure::Public);
        assert!(findings.iter().any(|f| f.check_id == "cookies.partitioned-without-secure"));
        // Bare header block: first header is not dropped.
        let bare = "Access-Control-Allow-Origin: https://app.example\r\nCache-Control: no-store\r\n\r\n";
        assert!(has(bare, "headers.vary-origin-missing"));
    }

    #[test]
    fn wave12_header_audit_value_aware() {
        let audit = |raw: &str| audit_http_headers(raw);
        let has_msg = |raw: &str, needle: &str| {
            audit(raw).findings.iter().any(|f| f.message.contains(needle))
        };
        // frame-ancestors * is not protection; report-uri word neither.
        let raw = "HTTP/1.1 200 OK\r\nContent-Security-Policy: default-src 'self'; frame-ancestors *\r\n\r\n";
        assert!(has_msg(raw, "frame-ancestors allows any origin"));
        let raw = "HTTP/1.1 200 OK\r\nContent-Security-Policy: default-src 'self'; report-uri /frame-ancestors\r\n\r\n";
        assert!(has_msg(raw, "no X-Frame-Options"));
        // Nonce makes 'unsafe-inline' inert for scripts; style-only
        // unsafe-inline is not script XSS.
        let raw = "HTTP/1.1 200 OK\r\nContent-Security-Policy: script-src 'nonce-abc' 'unsafe-inline'; style-src 'unsafe-inline'\r\n\r\n";
        assert!(!has_msg(raw, "unsafe-inline"));
        let raw = "HTTP/1.1 200 OK\r\nContent-Security-Policy: script-src https:\r\n\r\n";
        assert!(has_msg(raw, "wildcard/scheme-wide"));
        // Referrer fallback list: last recognized token wins.
        let raw = "HTTP/1.1 200 OK\r\nReferrer-Policy: unsafe-url, strict-origin\r\n\r\n";
        assert!(!has_msg(raw, "unsafe-url"));
        let raw = "HTTP/1.1 200 OK\r\nReferrer-Policy: banana\r\n\r\n";
        assert!(has_msg(raw, "not a recognized policy"));
        // COOP unsafe-none and Permissions wildcard.
        let raw = "HTTP/1.1 200 OK\r\nCross-Origin-Opener-Policy: unsafe-none\r\nPermissions-Policy: camera=*, microphone=()\r\n\r\n";
        assert!(has_msg(raw, "no opener isolation"));
        assert!(has_msg(raw, "sensitive feature"));
        // Interim 103 graded as the final 200; bogus status refused.
        let raw = "HTTP/1.1 103 Early Hints\r\nLink: </style.css>; rel=preload\r\n\r\nHTTP/1.1 200 OK\r\nContent-Security-Policy: default-src 'self'; frame-ancestors 'none'\r\n\r\n";
        let a = audit(raw);
        assert_eq!(a.status, Some(200));
        assert!(a.present.iter().any(|p| p == "Content-Security-Policy"));
        assert_eq!(audit("HTTP/1.1 2000 Weird\r\n\r\n").status, None);
    }

    #[test]
    fn interim_only_extra_headers_emit_no_findings() {
        let raw = "HTTP/1.1 103 Early Hints\r\nLink: </a.css>; rel=preload\r\n\r\n";
        assert!(audit_extra_headers(raw, Exposure::Public).is_empty());
        // Interim then final: extra checks run on the final block.
        let raw = "HTTP/1.1 103 Early Hints\r\n\r\nHTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: *\r\n\r\n";
        assert!(audit_extra_headers(raw, Exposure::Public)
            .iter()
            .any(|f| f.check_id == "headers.cors-wildcard"));
    }

    #[test]
    fn wave13_new_checks_with_false_positive_guards() {
        validate_catalog().unwrap();
        assert_eq!(CATALOG.len(), 99, "86 in wave 15, +13 in wave 16");
        for id in ["headers.set-cookie-cleartext",
                   "headers.cors-credentialed-wildcard-preflight",
                   "headers.legacy-xss-protection",
                   "cookies.partitioned-without-samesite-none",
                   "dns.dmarc-no-reporting"] {
            assert!(lookup(id).is_some(), "{id}");
        }
        let has = |raw: &str, id: &str| {
            audit_extra_headers(raw, Exposure::Public)
                .iter().any(|f| f.check_id == id)
        };
        let base = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nCache-Control: no-store\r\n\
                    Cross-Origin-Embedder-Policy: require-corp\r\n\
                    Cross-Origin-Resource-Policy: same-origin\r\n";
        // Credentialed wildcard preflight flags; public (no
        // credentials) wildcard and explicit lists do not.
        let raw = format!("{base}Access-Control-Allow-Origin: https://app.example\r\nVary: Origin\r\nAccess-Control-Allow-Credentials: true\r\nAccess-Control-Allow-Methods: *\r\n\r\n");
        assert!(has(&raw, "headers.cors-credentialed-wildcard-preflight"));
        let raw = format!("{base}Access-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: *\r\nAccess-Control-Allow-Headers: *\r\n\r\n");
        assert!(!has(&raw, "headers.cors-credentialed-wildcard-preflight"));
        let raw = format!("{base}Access-Control-Allow-Origin: https://app.example\r\nVary: Origin\r\nAccess-Control-Allow-Credentials: true\r\nAccess-Control-Allow-Methods: GET, POST\r\nAccess-Control-Allow-Headers: Content-Type\r\n\r\n");
        assert!(!has(&raw, "headers.cors-credentialed-wildcard-preflight"));
        // Legacy XSS auditor: enabled flags, disabled/absent do not.
        assert!(has(&format!("{base}X-XSS-Protection: 1; mode=block\r\n\r\n"),
            "headers.legacy-xss-protection"));
        assert!(!has(&format!("{base}X-XSS-Protection: 0\r\n\r\n"),
            "headers.legacy-xss-protection"));
        assert!(!has(&format!("{base}\r\n"), "headers.legacy-xss-protection"));
        // Partitioned needs SameSite=None as well as Secure.
        let cookies = crate::http::audit_cookies(
            "HTTP/1.1 200 OK\r\nSet-Cookie: id=1; Partitioned; Secure; SameSite=Lax; HttpOnly\r\n\r\n");
        let findings = findings_from_cookies(&cookies, Exposure::Public);
        assert!(findings.iter().any(|f| f.check_id == "cookies.partitioned-without-samesite-none"));
        assert!(!findings.iter().any(|f| f.check_id == "cookies.partitioned-without-secure"));
        let cookies = crate::http::audit_cookies(
            "HTTP/1.1 200 OK\r\nSet-Cookie: id=1; Partitioned; Secure; SameSite=None; HttpOnly\r\n\r\n");
        let findings = findings_from_cookies(&cookies, Exposure::Public);
        assert!(!findings.iter().any(|f| f.check_id.starts_with("cookies.partitioned")),
            "{findings:?}");
        // Cookie over plain HTTP flags (even on an HTTPS redirect);
        // the same cookie over HTTPS does not.
        let raw = "HTTP/1.1 302 Found\r\nLocation: https://example.com/\r\n\
                   Set-Cookie: session=abc; HttpOnly; SameSite=Lax\r\n\r\n";
        let audit = crate::http::audit_http_response("example.com", 80, raw, 1);
        let findings = findings_from_http(&audit, Exposure::Public);
        let f = findings.iter().find(|f| f.check_id == "headers.set-cookie-cleartext")
            .expect("cleartext session cookie");
        assert_eq!(f.raw_severity, S::High);
        let audit = crate::http::audit_http_response("example.com", 443, raw, 1);
        assert!(!findings_from_http(&audit, Exposure::Public)
            .iter().any(|f| f.check_id == "headers.set-cookie-cleartext"));
        // DMARC without rua flags; with rua, missing record, and
        // unanswered queries do not claim it.
        let auth = |record: Option<&str>, answered: bool| EmailAuthAudit {
            host: "example.com".into(),
            spf_record: Some("v=spf1 -all".into()),
            spf_record_count: 1,
            spf_all: Some("-all".into()),
            dmarc_record: record.map(|r| r.to_string()),
            dmarc_record_count: usize::from(record.is_some()),
            dmarc_policy: record.map(|_| "reject".to_string()),
            errors: vec![],
            queries_answered: answered,
        };
        let has_dns = |a: &EmailAuthAudit| findings_from_email_auth(a, Exposure::Public)
            .iter().any(|f| f.check_id == "dns.dmarc-no-reporting");
        assert!(has_dns(&auth(Some("v=DMARC1; p=reject"), true)));
        assert!(!has_dns(&auth(Some("v=DMARC1; p=reject; rua=mailto:dmarc@example.com"), true)));
        assert!(!has_dns(&auth(None, true)));
        assert!(!has_dns(&auth(Some("v=DMARC1; p=reject"), false)));
    }

    #[test]
    fn wave16_header_cookie_dns_tls_port_checks() {
        let has = |f: &[Finding], id: &str| f.iter().any(|x| x.check_id == id);
        // Smuggling ambiguity: duplicate/conflicting CL and TE+CL.
        let raw = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nCache-Control: no-store\r\nContent-Length: 2\r\nContent-Length: 5\r\nTransfer-Encoding: chunked\r\n\r\nok";
        let f = audit_extra_headers(raw, Exposure::Public);
        assert!(has(&f, "headers.duplicate-content-length"));
        assert_eq!(f.iter().find(|x| x.check_id == "headers.duplicate-content-length")
            .unwrap().raw_severity, S::High, "conflicting values are High");
        assert!(has(&f, "headers.te-and-content-length"));
        // Identical combined CL and TE identity are not findings.
        let raw = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nCache-Control: no-store\r\nContent-Length: 2, 2\r\nTransfer-Encoding: identity\r\n\r\nok";
        let f = audit_extra_headers(raw, Exposure::Public);
        assert!(!has(&f, "headers.duplicate-content-length"), "{f:?}");
        assert!(!has(&f, "headers.te-and-content-length"), "{f:?}");
        // CSP form-action / cleartext report-uri; hardened forms clean.
        let raw = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nCache-Control: no-store\r\nContent-Security-Policy: default-src 'self'; report-uri http://example.test/r\r\n\r\nok";
        let f = audit_extra_headers(raw, Exposure::Public);
        assert!(has(&f, "headers.csp-form-action-missing"));
        assert!(has(&f, "headers.csp-report-cleartext"));
        let raw = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nCache-Control: no-store\r\nContent-Security-Policy: default-src 'self'; form-action 'self'; report-uri https://example.test/r\r\nAccess-Control-Allow-Private-Network: false\r\nAllow: GET, HEAD\r\n\r\nok";
        let f = audit_extra_headers(raw, Exposure::Public);
        for id in ["headers.csp-form-action-missing", "headers.csp-report-cleartext",
                   "headers.cors-allow-private-network", "headers.allow-trace-method"] {
            assert!(!has(&f, id), "{id} false positive in {f:?}");
        }
        let raw = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nCache-Control: no-store\r\nAccess-Control-Allow-Private-Network: true\r\nAllow: GET, TRACE\r\n\r\nok";
        let f = audit_extra_headers(raw, Exposure::Public);
        assert!(has(&f, "headers.cors-allow-private-network"));
        assert!(has(&f, "headers.allow-trace-method"));
        // Basic auth: plain-HTTP collector flags it, Digest does not,
        // and the raw-capture extra-header path never does (HTTPS-safe).
        let raw = "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"admin\"\r\nContent-Length: 0\r\n\r\n";
        let audit = audit_http_response("example.test", 8080, raw, 1);
        assert!(has(&findings_from_http(&audit, Exposure::Public),
            "headers.basic-auth-cleartext"));
        assert!(!has(&audit_extra_headers(raw, Exposure::Public),
            "headers.basic-auth-cleartext"));
        let raw = "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Digest realm=\"admin\", nonce=\"abc\"\r\nContent-Length: 0\r\n\r\n";
        let audit = audit_http_response("example.test", 8080, raw, 1);
        assert!(!has(&findings_from_http(&audit, Exposure::Public),
            "headers.basic-auth-cleartext"));
        // Cookie Domain: shared cookie flags Info, host-only and
        // __Host- (prefix check owns it) do not double-report.
        let cookies = crate::http::audit_cookies(
            "HTTP/1.1 200 OK\r\nSet-Cookie: shared=1; Domain=example.test; Secure; HttpOnly; SameSite=Lax\r\nSet-Cookie: host=1; Secure; HttpOnly; SameSite=Lax\r\n\r\n");
        let f = findings_from_cookies(&cookies, Exposure::Public);
        let domain: Vec<_> = f.iter()
            .filter(|x| x.check_id == "cookies.domain-attribute").collect();
        assert_eq!(domain.len(), 1, "{f:?}");
        assert_eq!(domain[0].raw_severity, S::Info);
        // Email auth wave 16 + version-token boundary.
        let auth = crate::dns::analyze_email_auth("example.test",
            &["v=spf1 ip4:0.0.0.0/0 -all".to_string()],
            &["v=DMARC1; p=block; rua=https://example.test/d".to_string()],
            vec![], true);
        let f = findings_from_email_auth(&auth, Exposure::Public);
        for id in ["dns.spf-broad-sender", "dns.dmarc-policy-invalid",
                   "dns.dmarc-invalid-reporting"] {
            assert!(has(&f, id), "{id} missing in {f:?}");
        }
        assert!(!has(&f, "dns.dmarc-partial") && !has(&f, "dns.dmarc-no-reporting"));
        let auth = crate::dns::analyze_email_auth("example.test",
            &["v=spf10 ip4:0.0.0.0/0 -all".to_string()],
            &["v=DMARC10; p=reject".to_string()], vec![], true);
        let f = findings_from_email_auth(&auth, Exposure::Public);
        assert!(has(&f, "dns.spf-missing") && has(&f, "dns.dmarc-missing"), "{f:?}");
        assert!(!has(&f, "dns.spf-broad-sender"));
        // TLS KeyUsage: neither bit flags; either bit or absent clears.
        let mut cert = crate::tls::CertificateInfo {
            subject_cn: Some("example.test".into()), subject_org: None,
            issuer_cn: Some("CA".into()), issuer_org: None, serial_hex: "01".into(),
            not_before_unix: 0, not_before_iso: String::new(),
            not_after_unix: 90 * 86_400, not_after_iso: String::new(),
            san_dns: vec!["example.test".into()], san_ips: vec![],
            is_ca: Some(false), self_signed: false,
            signature_algorithm_oid: "1.2.840.113549.1.1.11".into(),
            public_key_algorithm_oid: "1.2.840.113549.1.1.1".into(),
            subject_name_hex: String::new(), issuer_name_hex: String::new(),
            path_len_constraint: None, key_usage_cert_sign: Some(true),
            key_usage_digital_signature: Some(false),
            key_usage_key_encipherment: Some(false),
            key_bits: Some(2048), key_curve_oid: None,
            ext_key_usage_oids: vec!["1.3.6.1.5.5.7.3.1".into()],
        };
        let tls = |cert: crate::tls::CertificateInfo| TlsInspection {
            host: "example.test".into(), port: 443, sni: None, reachable: true,
            protocol_version: Some("TLS 1.2".into()), tls13_supported: Some(true),
            cipher_suite: Some("TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256".into()),
            alpn: None, certificate: Some(cert), chain: vec![], chain_report: None,
            chain_len: 1, validity: Some(CertValidity::Valid), days_remaining: Some(90),
            hostname_matches: Some(true), chain_trust_verified: true,
            findings: vec![], error: None, method: "test",
        };
        assert!(has(&findings_from_tls(&tls(cert.clone()), Exposure::Public),
            "tls.key-usage-not-server"));
        cert.key_usage_digital_signature = Some(true);
        assert!(!has(&findings_from_tls(&tls(cert.clone()), Exposure::Public),
            "tls.key-usage-not-server"));
        cert.key_usage_digital_signature = None;
        cert.key_usage_key_encipherment = None;
        assert!(!has(&findings_from_tls(&tls(cert), Exposure::Public),
            "tls.key-usage-not-server"));
        // Cleartext protocol port routes distinctly; 993 does not.
        let report = |port: u16| PortScanReport {
            host: "example.test".into(), resolved: vec![], open_ports: vec![port],
            concurrency: 1, rate_limit_per_sec: None, elapsed_ms: 1, elapsed_us: 1000,
            ports: vec![crate::portscan::PortScanResult {
                port, state: PortState::Open, open: true,
                banner: None, fingerprint: None, latency_ms: 1, latency_us: 1000, error: None }],
        };
        let f = findings_from_ports(&report(143), Exposure::Public);
        assert!(has(&f, "ports.cleartext-protocol-open") && has(&f, "ports.sensitive-open"));
        let f = findings_from_ports(&report(993), Exposure::Public);
        assert!(!has(&f, "ports.cleartext-protocol-open"), "{f:?}");
        // Every wave-16 id is catalogued.
        for id in ["headers.basic-auth-cleartext", "headers.duplicate-content-length",
                   "headers.te-and-content-length", "headers.csp-form-action-missing",
                   "headers.csp-report-cleartext", "headers.cors-allow-private-network",
                   "headers.allow-trace-method", "cookies.domain-attribute",
                   "dns.spf-broad-sender", "dns.dmarc-policy-invalid",
                   "dns.dmarc-invalid-reporting", "tls.key-usage-not-server",
                   "ports.cleartext-protocol-open"] {
            assert!(lookup(id).is_some(), "{id} not catalogued");
        }
        assert_eq!(CATALOG.len(), 99);
    }
}
