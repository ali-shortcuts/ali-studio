//! One-browser architecture (wave 3, lane 1): exactly ONE browser,
//! one tab per site, one persistent profile/session that is never
//! reset between connects.
//!
//! Why: Ali's real-machine testing proved that opening a second
//! Chrome triggers Security Verification, and that pasting cookies
//! did not work for any site. The preferred path is therefore the
//! existing logged-in tab session inside the same already-open
//! browser. This module enforces that shape in code:
//!
//! - [`OneBrowser::ensure_browser`] first attaches to an
//!   already-running Chrome/Chromium/Edge via its CDP HTTP endpoint
//!   (`/json/version` on the configured loopback port). Only when no
//!   endpoint answers does it launch exactly one instance, with a
//!   persistent `--user-data-dir` profile. A launch lock plus the
//!   already-launched child handle make a second spawn impossible
//!   from this process, and a concurrent launcher is waited on
//!   instead of raced.
//! - [`OneBrowser::connect_site`] is idempotent: it finds the site's
//!   existing tab (by remembered target id first, then by site
//!   origin) and reuses it; a tab is created only when absent. Tabs
//!   are never closed, navigated away, or reset by connect or
//!   disconnect, and profile markers are never cleared.
//! - Login / security-verification / CAPTCHA states are only
//!   *detected* from page signals ([`classify_page`]) and returned
//!   as a structured [`PageAssessment`] Ali can act on in that same
//!   tab. Nothing here bypasses verification, solves a CAPTCHA, or
//!   automates sign-in: there is deliberately no click/type/login
//!   code path in this module.
//! - The profile directory and the per-site tab registry persist on
//!   disk as JSON ([`TabRegistry`]) and are restored across restarts,
//!   so a reconnect finds the same tab/session again.
//!
//! Companion extension: a Chrome that Ali already opened normally
//! (default profile, no `--remote-debugging-port`) cannot be attached
//! to over CDP — the debugging port must be present at launch, and
//! current Chrome ignores it for the default profile directory. The
//! `companion/` extension skeleton at the repo root covers that
//! already-open Chrome for tab listing/opening/state reporting over
//! localhost; the CDP path here, with its dedicated persistent
//! profile launched once, is the driving path. See
//! `companion/README-FA.md` for the exact Windows launch command and
//! the honest proven/unproven split.
//!
//! Cookie import is deprecated in favour of the tab session (see
//! [`COOKIE_IMPORT_DEPRECATED_FA`]); the validation in
//! [`crate::accounts`] is retained and pinned per site by tests in
//! this module, but no new flow should ask Ali to paste cookies.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
#[cfg(test)]
use std::io::Read;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Default CDP debugging port (loopback only).
pub const DEFAULT_DEBUG_PORT: u16 = 9222;
/// Localhost port the companion extension polls/reports on. The HTTP
/// server is [`crate::companion_server`] with mandatory pairing-code
/// auth ([`crate::companion_auth`]); the wire types are defined here
/// ([`CompanionCommand`], [`CompanionReport`]).
pub const COMPANION_PORT: u16 = 17321;
/// On-disk tab-registry schema version.
pub const TAB_REGISTRY_VERSION: u32 = 1;
/// Marker file written once inside the persistent profile directory.
/// It is created if absent and never overwritten or cleared.
pub const PROFILE_MARKER_FILE: &str = "one-browser-profile.json";

/// Why cookie paste is no longer a connect path (Ali, real machine).
/// Legacy name kept for API compatibility; English-only text.
pub const COOKIE_IMPORT_DEPRECATED_FA: &str =
    "Pasting cookies worked on no site; the correct path is the \
     signed-in session of the existing tab in the one open browser. \
     Cookie validation is kept only for compatibility and cookies \
     must never be requested from the user.";

// ---------------------------------------------------------------------
// URL / origin helpers
// ---------------------------------------------------------------------

/// Host part of an `http(s)://` URL, lowercased, without port.
pub fn url_host(url: &str) -> Option<String> {
    let rest = url.split("://").nth(1)?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let authority = authority.rsplit('@').next()?;
    let host = authority.split(':').next()?.trim().to_ascii_lowercase();
    if host.is_empty() {
        None
    } else {
        Some(host)
    }
}

/// Origin (`scheme://host[:port]`) of a URL, if it has one.
pub fn url_origin(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    let authority = authority.rsplit('@').next()?;
    if authority.is_empty() {
        return None;
    }
    Some(format!("{scheme}://{}", authority.to_ascii_lowercase()))
}

/// Strip query/fragment and any userinfo credentials before a URL
/// is shown or persisted (wave 12: `https://user:pass@host/path`
/// previously kept the password).
pub fn sanitize_url(url: &str) -> String {
    // Control/whitespace characters never ride into evidence,
    // registry, or monitor lines (wave 16), and the result is
    // length-bounded.
    let cleaned: String = url
        .chars()
        .filter(|c| !c.is_control() && !c.is_whitespace())
        .take(2048)
        .collect();
    let cut = cleaned.find(['?', '#']).unwrap_or(cleaned.len());
    let url = &cleaned[..cut];
    if let Some((scheme, rest)) = url.split_once("://") {
        let authority_end = rest.find('/').unwrap_or(rest.len());
        let authority = &rest[..authority_end];
        if let Some(at) = authority.rfind('@') {
            return format!("{scheme}://{}{}", &authority[at + 1..], &rest[authority_end..]);
        }
    }
    url.to_string()
}

fn site_by_id(site_id: &str) -> Result<crate::Site, String> {
    crate::sites()
        .into_iter()
        .find(|s| s.id == site_id)
        .ok_or_else(|| format!("unknown site: {site_id}"))
}

/// Does a tab URL belong to this site? True for the site's exact host
/// and for subdomains of it (e.g. a site moving its app surface to a
/// subdomain). Suffix look-alikes (`evilduck.ai`,
/// `duck.ai.evil.com`) never match.
pub fn tab_matches_site(tab_url: &str, site_id: &str) -> bool {
    let Ok(site) = site_by_id(site_id) else { return false };
    // Only the site's real https surface counts (wave 11): an
    // http downgrade tab, a non-web scheme, userinfo in the
    // authority, or a non-standard port is a different surface
    // and must never receive a typed prompt as "the site tab".
    // Scheme is case-insensitive (wave 15): `Https://duck.ai/`
    // is the same surface; missing it would create a duplicate
    // tab for the site instead of reusing its one tab.
    // Wave 16: the authority must be exactly `host` or
    // `host:443` with a DNS-shaped host. `duck.ai:443:443`,
    // `duck.ai ` (trailing space trimmed by url_host), and
    // backslash/control smuggling previously matched.
    if tab_url.chars().any(|c| c.is_control() || c.is_whitespace() || c == '\\') {
        return false;
    }
    let Some(rest) = tab_url
        .get(..8)
        .filter(|scheme| scheme.eq_ignore_ascii_case("https://"))
        .map(|_| &tab_url[8..])
    else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') || authority.is_empty() {
        return false;
    }
    let host = match authority.split_once(':') {
        Some((host, "443")) => host,
        Some(_) => return false,
        None => authority,
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty()
        || host.starts_with(['.', '-'])
        || host.ends_with('-')
        || host.contains("..")
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
    {
        return false;
    }
    let Some(site_host) = url_host(site.url) else { return false };
    host == site_host || host.ends_with(&format!(".{site_host}"))
}

/// Path segments of a URL (query/fragment/host never consulted),
/// lowercased. Gate markers match whole segments only, so
/// `/authors`, `/verify-email` or `?next=/login` cannot wall a
/// usable tab (wave 11).
fn url_path_segments(url: &str) -> Vec<String> {
    let rest = url.split("://").nth(1).unwrap_or(url);
    let path = match rest.find('/') {
        Some(i) => &rest[i..],
        None => return Vec::new(),
    };
    let path = path.split(['?', '#']).next().unwrap_or(path);
    path.split('/')
        .filter(|seg| !seg.is_empty())
        .map(|seg| seg.to_ascii_lowercase())
        .collect()
}

// ---------------------------------------------------------------------
// Tabs: discovery, planning (reuse vs create), registry persistence
// ---------------------------------------------------------------------

/// One CDP target from `/json/list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabTarget {
    pub id: String,
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub url: String,
    #[serde(rename = "webSocketDebuggerUrl", default, skip_serializing_if = "Option::is_none")]
    pub web_socket_debugger_url: Option<String>,
}

impl TabTarget {
    pub fn is_page(&self) -> bool {
        self.kind == "page"
    }
}

/// Parse a `/json/list` payload. Non-page targets are kept in the
/// list; planning ignores them.
pub fn parse_tab_list(json: &str) -> Result<Vec<TabTarget>, String> {
    if json.len() > 4 * 1024 * 1024 {
        return Err("CDP /json/list parse: payload too large".into());
    }
    let tabs: Vec<TabTarget> =
        serde_json::from_str(json).map_err(|e| format!("CDP /json/list parse: {e}"))?;
    // Bounded, unambiguous targets (wave 11): a flood or duplicate
    // target ids would make tab planning guess which tab is the
    // site's one tab.
    if tabs.len() > 512 {
        return Err("CDP /json/list parse: too many targets".into());
    }
    for (i, tab) in tabs.iter().enumerate() {
        if tab.id.is_empty()
            || tab.id.len() > 256
            || tab.url.len() > 8192
            || tab.title.len() > 1024
            // The CDP websocket URL is dialled later (wave 15):
            // bound it and keep control/whitespace smuggling out
            // of the tab list itself, not only at connect time.
            || tab.web_socket_debugger_url.as_ref().is_some_and(|ws| {
                ws.len() > 2048 || ws.chars().any(|c| c.is_control() || c.is_whitespace())
            })
            || tabs[..i].iter().any(|t| t.id == tab.id)
        {
            return Err("CDP /json/list parse: invalid or duplicate target".into());
        }
    }
    Ok(tabs)
}

/// The site's existing page tab in the ONE browser, if any (wave 7:
/// read-only snapshot reuses it without navigating; a tab is only
/// created when this returns `None`). Exact-host tabs win over
/// subdomain tabs; non-page targets never match.
pub fn pick_site_tab<'a>(tabs: &'a [TabTarget], site_id: &str) -> Option<&'a TabTarget> {
    // Same preference as plan_tab_detailed (wave 15): drivable
    // (CDP websocket present) before undrivable, exact host
    // before subdomain, stable first on ties. The old
    // max_by_key picked the LAST exact-host tab, which could be
    // an undrivable duplicate while a drivable one sat earlier.
    tabs.iter()
        .filter(|t| t.is_page() && tab_matches_site(&t.url, site_id))
        .min_by_key(|t| tab_preference(t, site_id))
}

/// What connect should do for a site: reuse the existing tab, or
/// create the site's one tab because none exists yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TabPlan {
    Reuse(TabTarget),
    Create { site_id: String, url: String },
}

/// Pure tab planning. Order: (1) the remembered target id from the
/// persisted registry — this still finds the tab after it navigated
/// to a login host such as `accounts.google.com`; (2) any page tab
/// on the site's origin/host. Only when neither exists is a new tab
/// created. Existing tabs are never closed or navigated by a plan.
pub fn plan_tab(
    tabs: &[TabTarget],
    site_id: &str,
    known_target_id: Option<&str>,
) -> Result<TabPlan, String> {
    Ok(plan_tab_detailed(tabs, site_id, known_target_id)?.plan)
}

/// Why an existing tab was chosen for reuse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReuseReason {
    /// The persisted target id still exists (even on a login host).
    RememberedId,
    /// A live tab on the site's host/subdomain.
    SiteOrigin,
    /// The remembered id is stale (tab closed/recreated by the
    /// browser) but a live site tab exists in the SAME browser, so
    /// we rebind to it instead of creating a duplicate tab.
    RecoveredAfterStaleId,
    /// The remembered tab still exists on-site but has no CDP
    /// websocket URL (stale/unusable target); a live site tab with
    /// one exists in the SAME browser, so we rebind to it. An
    /// off-site remembered tab (sign-in host) is never rebound
    /// around — it stays the site's tab for manual sign-in.
    RecoveredUnusableTab,
}

/// Tab plan plus the resilience facts a caller/monitor needs:
/// whether the remembered id went stale and which duplicate site
/// tabs were left untouched (never closed by us).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabPlanDetail {
    pub plan: TabPlan,
    pub reuse_reason: Option<ReuseReason>,
    pub stale_known_id: bool,
    /// Other live page tabs for the same site, left exactly as-is.
    pub duplicate_tab_ids: Vec<String>,
}

fn tab_preference(tab: &TabTarget, site_id: &str) -> (u8, u8, u8) {
    // Lower is better: drivable (has CDP websocket) before not,
    // exact host before subdomain, https before http.
    let unusable = u8::from(tab.web_socket_debugger_url.is_none());
    let exact = site_by_id(site_id)
        .ok()
        .and_then(|site| url_host(site.url))
        .zip(url_host(&tab.url))
        .map(|(site_host, tab_host)| {
            u8::from(site_host != tab_host.trim_end_matches('.'))
        })
        .unwrap_or(1);
    let insecure = u8::from(!tab.url.to_ascii_lowercase().starts_with("https://"));
    (unusable, exact, insecure)
}

/// Resilient tab planning: remembered id first; if that id is stale,
/// rebind to the best live site tab in the same browser (exact host
/// over subdomain, https over http, stable order otherwise); create
/// only when no live site tab exists at all. Duplicates are reported,
/// never closed, navigated, or merged.
pub fn plan_tab_detailed(
    tabs: &[TabTarget],
    site_id: &str,
    known_target_id: Option<&str>,
) -> Result<TabPlanDetail, String> {
    let site = site_by_id(site_id)?;
    let site_tabs: Vec<&TabTarget> = tabs
        .iter()
        .filter(|t| t.is_page() && tab_matches_site(&t.url, site_id))
        .collect();
    if let Some(known) = known_target_id {
        if let Some(tab) = tabs.iter().find(|t| t.is_page() && t.id == known) {
            // Remembered tab downgraded to http on the site host
            // (wave 11): not a sign-in wall to preserve and never a
            // surface to type into. Fall through to rebind/create
            // the https tab in the SAME browser.
            let downgraded = !tab_matches_site(&tab.url, site_id)
                && tab.url.to_ascii_lowercase().starts_with("http://")
                && url_host(&tab.url).is_some_and(|h| {
                    let h = h.trim_end_matches('.').to_string();
                    url_host(site.url).is_some_and(|sh| h == sh || h.ends_with(&format!(".{sh}")))
                });
            if !downgraded {
            // Remembered tab on-site but undrivable (no CDP
            // websocket) while another live site tab in the SAME
            // browser is drivable: rebind instead of failing or
            // creating a duplicate. Off-site remembered tabs are
            // never rebound around (sign-in wall stays put).
            if tab.web_socket_debugger_url.is_none()
                && tab_matches_site(&tab.url, site_id)
            {
                if let Some(best) = site_tabs
                    .iter()
                    .filter(|t| t.id != tab.id && t.web_socket_debugger_url.is_some())
                    .min_by_key(|t| tab_preference(t, site_id))
                {
                    let duplicate_tab_ids = site_tabs
                        .iter()
                        .filter(|t| t.id != best.id)
                        .map(|t| t.id.clone())
                        .collect();
                    return Ok(TabPlanDetail {
                        plan: TabPlan::Reuse((*best).clone()),
                        reuse_reason: Some(ReuseReason::RecoveredUnusableTab),
                        stale_known_id: true,
                        duplicate_tab_ids,
                    });
                }
            }
            let duplicate_tab_ids = site_tabs
                .iter()
                .filter(|t| t.id != tab.id)
                .map(|t| t.id.clone())
                .collect();
            return Ok(TabPlanDetail {
                plan: TabPlan::Reuse(tab.clone()),
                reuse_reason: Some(ReuseReason::RememberedId),
                stale_known_id: false,
                duplicate_tab_ids,
            });
            }
        }
    }
    let stale_known_id = known_target_id.is_some();
    if let Some(best) = site_tabs
        .iter()
        .min_by_key(|t| tab_preference(t, site_id))
    {
        let duplicate_tab_ids = site_tabs
            .iter()
            .filter(|t| t.id != best.id)
            .map(|t| t.id.clone())
            .collect();
        return Ok(TabPlanDetail {
            plan: TabPlan::Reuse((*best).clone()),
            reuse_reason: Some(if stale_known_id {
                ReuseReason::RecoveredAfterStaleId
            } else {
                ReuseReason::SiteOrigin
            }),
            stale_known_id,
            duplicate_tab_ids,
        });
    }
    Ok(TabPlanDetail {
        plan: TabPlan::Create { site_id: site.id.to_string(), url: site.url.to_string() },
        reuse_reason: None,
        stale_known_id,
        duplicate_tab_ids: Vec::new(),
    })
}

/// Remembered tab for one site (persisted across restarts).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabRecord {
    pub target_id: String,
    /// Sanitized URL last seen for the tab (no query/fragment).
    pub url: String,
    pub origin: String,
    pub last_seen_unix: u64,
}

/// Persisted one-browser state: the persistent profile directory,
/// the CDP port, and the per-site tab registry. Holds no cookies,
/// credentials, or page text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabRegistry {
    #[serde(default = "default_registry_version")]
    pub version: u32,
    pub profile_dir: String,
    pub debug_port: u16,
    #[serde(default)]
    pub tabs: BTreeMap<String, TabRecord>,
}

/// Outcome of [`TabRegistry::reconcile`]; site ids only, no page text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReconcileReport {
    /// Remembered tab still live; url/origin/last-seen refreshed.
    pub refreshed: Vec<String>,
    /// Remembered id was stale; rebound to a live tab in the same browser.
    pub rebound: Vec<String>,
    /// No live tab for the site; record kept, next connect creates one
    /// tab in the same browser (never a second browser).
    pub stale: Vec<String>,
    /// Corrupt/duplicate/unknown records removed during reconcile.
    pub dropped_records: Vec<String>,
}

impl ReconcileReport {
    pub fn is_clean(&self) -> bool {
        self.rebound.is_empty() && self.stale.is_empty() && self.dropped_records.is_empty()
    }
}

/// Result of [`TabRegistry::load_or_recover`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryLoad {
    pub registry: TabRegistry,
    /// Set when a corrupt registry file was quarantined to this path
    /// and a fresh registry (same profile/port) started instead. The
    /// browser profile/session is untouched; live tabs are rediscovered
    /// by origin on the next connect.
    pub quarantined_corrupt_file: Option<PathBuf>,
}

fn default_registry_version() -> u32 {
    TAB_REGISTRY_VERSION
}

impl TabRegistry {
    pub fn new(profile_dir: &Path, debug_port: u16) -> Self {
        Self {
            version: TAB_REGISTRY_VERSION,
            profile_dir: profile_dir.display().to_string(),
            debug_port,
            tabs: BTreeMap::new(),
        }
    }

    pub fn known_target_id(&self, site_id: &str) -> Option<&str> {
        self.tabs.get(site_id).map(|r| r.target_id.as_str())
    }

    /// Remember (or refresh) a site's tab. Recording never removes
    /// other sites' tabs.
    pub fn record_tab(&mut self, site_id: &str, tab: &TabTarget, now_unix: u64) {
        let origin = url_origin(&tab.url)
            .or_else(|| site_by_id(site_id).ok().and_then(|s| url_origin(s.url)))
            .unwrap_or_default();
        self.tabs.insert(
            site_id.to_string(),
            TabRecord {
                target_id: tab.id.clone(),
                url: sanitize_url(&tab.url),
                origin,
                last_seen_unix: now_unix,
            },
        );
    }

    /// Age of a site's remembered tab, if any (clock skew clamps to 0).
    pub fn record_age_secs(&self, site_id: &str, now_unix: u64) -> Option<u64> {
        self.tabs
            .get(site_id)
            .map(|r| now_unix.saturating_sub(r.last_seen_unix))
    }

    pub fn is_stale(&self, site_id: &str, now_unix: u64, max_age_secs: u64) -> bool {
        self.record_age_secs(site_id, now_unix)
            .map(|age| age > max_age_secs)
            .unwrap_or(true)
    }

    /// Reconcile the persisted registry against the live tab list of
    /// the SAME browser. Live remembered tabs are refreshed; a stale
    /// id rebinds to a live site tab when one exists; a site with no
    /// live tab keeps its record (reported stale) so the next connect
    /// creates exactly one tab in this browser. Records for unknown
    /// sites / empty ids / a target claimed by an earlier site are
    /// dropped and reported. Nothing is closed or navigated.
    pub fn reconcile(&mut self, live_tabs: &[TabTarget], now_unix: u64) -> ReconcileReport {
        let mut report = ReconcileReport::default();
        let site_ids: Vec<String> = self.tabs.keys().cloned().collect();
        // Pre-claim every live remembered tab (wave 13): a stale
        // site processed first must never rebind onto a tab that is
        // another site's live remembered tab (e.g. it navigated to
        // this site's host during sign-in), which then dropped the
        // rightful owner's record as a duplicate claim.
        let mut claimed: Vec<String> = self
            .tabs
            .values()
            .filter(|r| {
                live_tabs.iter().any(|t| t.is_page() && t.id == r.target_id)
            })
            .map(|r| r.target_id.clone())
            .collect();
        // Duplicate remembered claims are judged separately from
        // the pre-claim set above (which contains each live tab's
        // own rightful claim).
        let mut seen_records: Vec<String> = Vec::new();
        for site_id in site_ids {
            let record = self.tabs[&site_id].clone();
            if site_by_id(&site_id).is_err() || record.target_id.trim().is_empty() {
                self.tabs.remove(&site_id);
                report.dropped_records.push(site_id);
                continue;
            }
            if seen_records.contains(&record.target_id) {
                self.tabs.remove(&site_id);
                report.dropped_records.push(site_id);
                continue;
            }
            seen_records.push(record.target_id.clone());
            if let Some(tab) = live_tabs.iter().find(|t| t.is_page() && t.id == record.target_id) {
                if !claimed.contains(&tab.id) {
                    claimed.push(tab.id.clone());
                }
                self.record_tab(&site_id, tab, now_unix);
                report.refreshed.push(site_id);
                continue;
            }
            // Stale id: rebind inside the same browser if possible.
            match plan_tab_detailed(live_tabs, &site_id, Some(&record.target_id)) {
                Ok(detail) => match detail.plan {
                    TabPlan::Reuse(tab) if !claimed.contains(&tab.id) => {
                        claimed.push(tab.id.clone());
                        self.record_tab(&site_id, &tab, now_unix);
                        report.rebound.push(site_id);
                    }
                    _ => report.stale.push(site_id),
                },
                Err(_) => report.stale.push(site_id),
            }
        }
        report
    }

    /// Disconnect is a no-op for persisted state by design: the
    /// registry, the profile, and every tab/session survive it.
    /// Only an explicit user action outside connect/disconnect may
    /// forget a tab.
    pub fn disconnect_preserving(&self) {}

    pub fn validate(&self) -> Result<(), String> {
        if self.version != TAB_REGISTRY_VERSION {
            return Err(format!(
                "unsupported tab registry version {} (expected {TAB_REGISTRY_VERSION})",
                self.version
            ));
        }
        if self.debug_port == 0 {
            return Err("tab registry debug_port must not be 0".into());
        }
        if self.profile_dir.trim().is_empty()
            || self.profile_dir.len() > 4096
            || self.profile_dir.chars().any(|c| c.is_control())
        {
            return Err("tab registry profile_dir must be a bounded plain path".into());
        }
        if self.tabs.len() > 64 {
            return Err("tab registry has implausibly many site records".into());
        }
        let mut seen_targets: BTreeMap<&str, &str> = BTreeMap::new();
        for (site_id, record) in &self.tabs {
            site_by_id(site_id).map_err(|e| format!("tab registry: {e}"))?;
            if record.target_id.trim().is_empty()
                || record.target_id.trim() != record.target_id
                || record.target_id.len() > 256
                || record.target_id.chars().any(|c| c.is_control() || c.is_whitespace())
            {
                return Err(format!("tab registry: site {site_id} has an invalid target id"));
            }
            // One physical tab can never be two sites' remembered tab.
            if let Some(other) = seen_targets.insert(&record.target_id, site_id) {
                return Err(format!(
                    "tab registry: target {} claimed by both {other} and {site_id}",
                    record.target_id
                ));
            }
            // Persisted URLs are sanitized on record; a query/fragment
            // here means hand-edited or corrupt state that could carry
            // a token — refuse it instead of persisting it further.
            if record.url.contains(['?', '#'])
                || record.url.len() > 8192
                || record.url.chars().any(|c| c.is_control())
                // Userinfo credentials must never persist either
                // (wave 13: sanitize_url strips them on record, so
                // their presence means hand-edited state).
                || sanitize_url(&record.url) != record.url
            {
                return Err(format!(
                    "tab registry: site {site_id} url must be sanitized (no query/fragment/credentials)"
                ));
            }
            if record.origin.len() > 512
                || record.origin.chars().any(|c| c.is_control())
                || record.origin.contains(['?', '#', '@'])
                || (!record.origin.is_empty() && url_origin(&record.origin).as_deref() != Some(record.origin.as_str()))
            {
                return Err(format!(
                    "tab registry: site {site_id} origin is not a plain origin"
                ));
            }
        }
        Ok(())
    }

    pub fn to_json(&self) -> Result<String, String> {
        self.validate()?;
        serde_json::to_string_pretty(self).map_err(|e| e.to_string())
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        let registry: TabRegistry =
            serde_json::from_str(text).map_err(|e| format!("tab registry JSON: {e}"))?;
        registry.validate()?;
        Ok(registry)
    }

    /// Persist atomically (temp file + rename), like the account store.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let json = self.to_json()?;
        if path.file_name().is_none() {
            return Err(format!("tab registry path {} has no file name", path.display()));
        }
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("create {}: {e}", parent.display()))?;
            }
        }
        let tmp = PathBuf::from(format!("{}.tmp", path.display()));
        std::fs::write(&tmp, json).map_err(|e| format!("write {}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("rename {} -> {}: {e}", tmp.display(), path.display())
        })
    }

    /// Load the registry, or start a fresh one bound to
    /// `profile_dir`/`debug_port` if the file does not exist yet.
    /// An existing but invalid file fails closed.
    pub fn load_or_default(
        path: &Path,
        profile_dir: &Path,
        debug_port: u16,
    ) -> Result<Self, String> {
        if path.exists() {
            let text = std::fs::read_to_string(path)
                .map_err(|e| format!("read {}: {e}", path.display()))?;
            Self::from_json(&text)
        } else {
            Ok(Self::new(profile_dir, debug_port))
        }
    }
}

impl TabRegistry {
    /// Like [`TabRegistry::load_or_default`], but a corrupt/invalid
    /// registry file no longer bricks connect: it is quarantined
    /// verbatim to `<path>.corrupt-<unix>` (never deleted, so the
    /// evidence survives for the bug monitor) and a fresh registry
    /// bound to the same profile/port is returned. This cannot open a
    /// second browser or lose the session — tabs are rediscovered by
    /// origin in the already-running browser.
    pub fn load_or_recover(
        path: &Path,
        profile_dir: &Path,
        debug_port: u16,
    ) -> Result<RegistryLoad, String> {
        if !path.exists() {
            return Ok(RegistryLoad {
                registry: Self::new(profile_dir, debug_port),
                quarantined_corrupt_file: None,
            });
        }
        // Read first (wave 13): an unreadable file (permissions,
        // transient I/O) is not proven corrupt and must not be
        // quarantined away; only content that fails to parse or
        // validate is. Quarantine names never overwrite an earlier
        // quarantine from the same second.
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("read {}: {e}", path.display()))?;
        match Self::from_json(&text) {
            Ok(registry) => Ok(RegistryLoad { registry, quarantined_corrupt_file: None }),
            Err(_) => {
                let base = format!("{}.corrupt-{}", path.display(), now_unix());
                let mut quarantine = PathBuf::from(&base);
                let mut suffix = 1u32;
                while quarantine.exists() {
                    quarantine = PathBuf::from(format!("{base}-{suffix}"));
                    suffix += 1;
                }
                std::fs::rename(path, &quarantine).map_err(|e| {
                    format!(
                        "tab registry {} is corrupt and could not be quarantined to {}: {e}",
                        path.display(),
                        quarantine.display()
                    )
                })?;
                Ok(RegistryLoad {
                    registry: Self::new(profile_dir, debug_port),
                    quarantined_corrupt_file: Some(quarantine),
                })
            }
        }
    }
}

fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Create the persistent profile directory if needed and drop the
/// one-time marker inside it. An existing marker (and everything
/// else in the profile — cookies, sessions, tabs) is left exactly
/// as found: connect never resets the profile.
pub fn ensure_profile_dir(profile_dir: &Path) -> Result<PathBuf, String> {
    if profile_dir.as_os_str().is_empty() {
        return Err("one-browser profile directory must not be empty".into());
    }
    std::fs::create_dir_all(profile_dir)
        .map_err(|e| format!("create profile dir {}: {e}", profile_dir.display()))?;
    let marker = profile_dir.join(PROFILE_MARKER_FILE);
    // create_new: write the marker exactly once, never overwrite it.
    match std::fs::OpenOptions::new().write(true).create_new(true).open(&marker) {
        Ok(mut file) => {
            let body = serde_json::json!({
                "version": 1,
                "kind": "unified-one-browser-profile",
                "created_unix": now_unix(),
                "note": "persistent profile for the single unified browser; never reset on connect",
            });
            let _ = file.write_all(body.to_string().as_bytes());
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(format!("write profile marker {}: {e}", marker.display())),
    }
    Ok(marker)
}

// ---------------------------------------------------------------------
// Configuration, launch decision, launch arguments
// ---------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct OneBrowserConfig {
    /// Loopback CDP port to attach to / launch with.
    pub debug_port: u16,
    /// Persistent profile directory (the browser's `--user-data-dir`).
    /// Must be a dedicated directory, not Chrome's default profile:
    /// current Chrome ignores `--remote-debugging-port` for the
    /// default profile, and a dedicated dir is what keeps this one
    /// browser's session stable across restarts.
    pub profile_dir: PathBuf,
    /// Where the tab registry JSON persists.
    pub state_path: PathBuf,
    /// Explicit browser executable; discovered when `None`.
    pub browser_executable: Option<PathBuf>,
    pub launch_timeout: Duration,
}

impl OneBrowserConfig {
    /// Defaults under an app data base directory:
    /// `<base>/one-browser/profile` + `<base>/one-browser/tabs.json`.
    pub fn default_for(base: &Path) -> Self {
        let root = base.join("one-browser");
        Self {
            debug_port: DEFAULT_DEBUG_PORT,
            profile_dir: root.join("profile"),
            state_path: root.join("tabs.json"),
            browser_executable: None,
            launch_timeout: Duration::from_secs(30),
        }
    }
}

/// Parse a configured debug port (e.g. from
/// `UNIFIED_BROWSER_DEBUG_PORT`); invalid values fall back to the
/// default instead of breaking connect.
pub fn debug_port_from_value(value: Option<&str>) -> u16 {
    value
        .and_then(|v| v.trim().parse::<u16>().ok())
        .filter(|p| *p != 0)
        .unwrap_or(DEFAULT_DEBUG_PORT)
}

/// Pure launch decision — the heart of "never a second browser".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchDecision {
    /// A CDP endpoint already answers: attach to that browser.
    Attach,
    /// We (or a concurrent launcher) already started the one
    /// browser; wait for its endpoint instead of spawning another.
    WaitForExisting,
    /// Nothing is running: launch the single instance.
    Launch,
}

pub fn decide_launch(
    endpoint_alive: bool,
    child_alive: Option<bool>,
    launch_lock_held: bool,
) -> LaunchDecision {
    if endpoint_alive {
        LaunchDecision::Attach
    } else if child_alive == Some(true) || launch_lock_held {
        LaunchDecision::WaitForExisting
    } else {
        LaunchDecision::Launch
    }
}

/// Arguments for the single launched instance. Deliberately boring:
/// loopback debugging, the persistent profile, no first-run nags,
/// and no flags that weaken the browser's own checks (no
/// `--disable-web-security`, no automation-hiding switches — the
/// sites' verification is Ali's to clear in the tab, never evaded).
pub fn launch_args(config: &OneBrowserConfig) -> Vec<String> {
    vec![
        format!("--remote-debugging-port={}", config.debug_port),
        "--remote-debugging-address=127.0.0.1".to_string(),
        format!("--user-data-dir={}", config.profile_dir.display()),
        "--no-first-run".to_string(),
        "--no-default-browser-check".to_string(),
        "about:blank".to_string(),
    ]
}

/// Exact Windows command/shortcut target for launching the one
/// dedicated-profile Chrome by hand (see companion/README-FA.md).
/// The profile path is the caller's; `%LOCALAPPDATA%` is the
/// documented default location.
pub fn windows_launch_command(profile_dir: &str, debug_port: u16) -> String {
    format!(
        "\"C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe\" \
         --remote-debugging-port={debug_port} \
         --remote-debugging-address=127.0.0.1 \
         --user-data-dir=\"{profile_dir}\" \
         --no-first-run --no-default-browser-check about:blank"
    )
}

/// Candidate browser executables per platform (Chrome, then Edge,
/// then Chromium). Discovery only; an explicit config value wins.
pub fn browser_candidates() -> Vec<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        vec![
            PathBuf::from(r"C:\Program Files\Google\Chrome\Application\chrome.exe"),
            PathBuf::from(r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe"),
            PathBuf::from(r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"),
            PathBuf::from(r"C:\Program Files\Microsoft\Edge\Application\msedge.exe"),
        ]
    }
    #[cfg(target_os = "macos")]
    {
        vec![
            PathBuf::from("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"),
            PathBuf::from("/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge"),
            PathBuf::from("/Applications/Chromium.app/Contents/MacOS/Chromium"),
        ]
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        vec![
            PathBuf::from("/usr/bin/google-chrome"),
            PathBuf::from("/usr/bin/google-chrome-stable"),
            PathBuf::from("/usr/bin/microsoft-edge"),
            PathBuf::from("/usr/bin/chromium"),
            PathBuf::from("/usr/bin/chromium-browser"),
        ]
    }
}

pub fn find_browser_executable(configured: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = configured {
        return Some(path.to_path_buf());
    }
    if let Ok(env_path) = std::env::var("UNIFIED_BROWSER_EXECUTABLE") {
        if !env_path.trim().is_empty() {
            return Some(PathBuf::from(env_path.trim()));
        }
    }
    browser_candidates().into_iter().find(|p| p.exists())
}

// ---------------------------------------------------------------------
// CDP HTTP endpoint (loopback): version, list, new, activate.
// There is intentionally no close/reset call anywhere in this module.
// ---------------------------------------------------------------------

/// Identity of the attached browser from `/json/version`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserInfo {
    #[serde(rename = "Browser", default)]
    pub browser: String,
    #[serde(rename = "webSocketDebuggerUrl", default, skip_serializing_if = "Option::is_none")]
    pub web_socket_debugger_url: Option<String>,
}

/// Parse `/json/version`, refusing anything that is not recognisably
/// a Chromium-family browser (so a random local service on the port
/// is never mistaken for Ali's browser).
pub fn parse_browser_version(json: &str) -> Result<BrowserInfo, String> {
    if json.len() > 64 * 1024 {
        return Err("CDP /json/version parse: payload too large".into());
    }
    let info: BrowserInfo =
        serde_json::from_str(json).map_err(|e| format!("CDP /json/version parse: {e}"))?;
    // Recognisable Chromium-family identity only (wave 16): a
    // substring check let a local service call itself
    // "NotChromeEvil/1.0" and be mistaken for Ali's browser.
    let name = info.browser.trim().to_ascii_lowercase();
    let recognised = [
        "chrome/", "chromium/", "headlesschrome/", "edg/", "microsoft edge",
    ]
    .iter()
    .any(|prefix| name.starts_with(prefix));
    if !recognised || info.browser.len() > 256 {
        return Err(format!(
            "BROWSER_UNAVAILABLE: endpoint is not a Chromium-family browser ({:?})",
            info.browser.chars().take(80).collect::<String>()
        ));
    }
    if let Some(ws) = &info.web_socket_debugger_url {
        crate::validate_cdp_ws_url(ws)?;
    }
    Ok(info)
}

/// Minimal framed HTTP/1.1 request to the loopback CDP
/// endpoint, parsed by the strict shared parser in
/// [`crate::cdp_wire`] (wave 16). Chromium keeps the socket
/// open after the body, so completion is judged by
/// Content-Length / chunked framing, never by EOF.
fn cdp_http(port: u16, method: &str, path: &str) -> Result<(u16, String), String> {
    // Method/path are internal constants plus url_encode()d
    // values; refuse anything that could smuggle a second
    // request line regardless.
    if !matches!(method, "GET" | "PUT")
        || !path.starts_with('/')
        || path.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err("CDP HTTP request shape is invalid".into());
    }
    let hostport = format!("127.0.0.1:{port}");
    let mut stream = TcpStream::connect(&hostport)
        .map_err(|e| format!("BROWSER_UNAVAILABLE: no browser debugging endpoint on {port} ({e})"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {hostport}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
    );
    stream.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    crate::cdp_wire::read_http_response(&mut stream)
}

fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Probe the already-running browser on `port`, if any.
pub fn probe_browser(port: u16) -> Result<BrowserInfo, String> {
    let (status, payload) = cdp_http(port, "GET", "/json/version")?;
    if status != 200 {
        return Err(format!("BROWSER_UNAVAILABLE: /json/version HTTP {status}"));
    }
    parse_browser_version(&payload)
}

pub fn list_tabs(port: u16) -> Result<Vec<TabTarget>, String> {
    let (status, payload) = cdp_http(port, "GET", "/json/list")?;
    if status != 200 {
        return Err(format!("BROWSER_UNAVAILABLE: /json/list HTTP {status}"));
    }
    parse_tab_list(&payload)
}

/// Create the site's one tab. Current Chrome requires PUT on
/// `/json/new`; older builds accept GET, used only as a fallback
/// when PUT is refused as a method (404/405/501) — wave 16:
/// falling back on *any* non-200 could create a second tab if
/// the PUT actually created one but answered an error status.
/// Only a reviewed site URL may be created (never an arbitrary
/// `javascript:`/`file:`/off-site URL), and the returned target
/// is validated to the same bounds as a tab-list entry.
pub fn create_tab(port: u16, url: &str) -> Result<TabTarget, String> {
    if !crate::sites().iter().any(|site| site.url == url) {
        return Err(format!(
            "BROWSER_TAB_CREATE_FAILED: {url:?} is not a reviewed site URL; refusing to create a tab for it"
        ));
    }
    let path = format!("/json/new?{}", url_encode(url));
    let (status, payload) = cdp_http(port, "PUT", &path)?;
    let (status, payload) = if matches!(status, 404 | 405 | 501) {
        cdp_http(port, "GET", &path)?
    } else {
        (status, payload)
    };
    if status != 200 {
        return Err(format!(
            "BROWSER_TAB_CREATE_FAILED: /json/new HTTP {status}: {}",
            payload.chars().take(300).collect::<String>()
        ));
    }
    let tab: TabTarget =
        serde_json::from_str(&payload).map_err(|e| format!("CDP /json/new parse: {e}"))?;
    if tab.id.is_empty()
        || tab.id.len() > 256
        || tab.url.len() > 8192
        || tab.title.len() > 1024
        || (!tab.kind.is_empty() && tab.kind != "page")
    {
        return Err("CDP /json/new parse: invalid created target".into());
    }
    if let Some(ws) = &tab.web_socket_debugger_url {
        crate::validate_cdp_ws_url(ws)?;
    }
    Ok(tab)
}

/// Bring an existing tab to the front. Never navigates it.
pub fn activate_tab(port: u16, target_id: &str) -> Result<(), String> {
    let (status, _) = cdp_http(port, "GET", &format!("/json/activate/{}", url_encode(target_id)))?;
    if status != 200 {
        return Err(format!("BROWSER_TAB_ACTIVATE_FAILED: HTTP {status}"));
    }
    Ok(())
}

// ---------------------------------------------------------------------
// Page-state detection: verification / login / CAPTCHA / ready.
// Detection only — the human acts in the same tab; nothing is
// bypassed, solved, clicked, or signed into by this code.
// ---------------------------------------------------------------------

/// Signals read from a tab (over CDP, or reported by the companion
/// extension). `visible_text` is a bounded snippet used only for
/// classification; it is never persisted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageSignals {
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub visible_text: String,
    /// A visible chat composer (textarea / contenteditable) exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub composer_visible: Option<bool>,
    /// A visible log-in / sign-up control exists. Guest pages often
    /// show one in the header, so this alone never means "login wall".
    #[serde(default)]
    pub login_control_visible: bool,
    /// A CAPTCHA iframe/widget (hCaptcha, reCAPTCHA, Turnstile, …).
    #[serde(default)]
    pub captcha_frame_present: bool,
    /// Text of the site's reviewed error element / structural
    /// banner near the composer (wave 9), when read. Unlike the
    /// body snippet this is structural evidence, so quota/login/
    /// verification wording here classifies even with a usable
    /// composer. Bounded by the classifier; never persisted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_text: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PageState {
    /// On the site with a usable composer and no wall.
    Ready,
    /// The site wants a manual sign-in in this tab.
    LoginRequired,
    /// A security-verification / human-check interstitial.
    SecurityVerification,
    /// A CAPTCHA challenge.
    Captcha,
    /// Guest/usage quota exhausted (structural banner/error text).
    QuotaExhausted,
    /// Rate limited by the site (structural banner/error text).
    RateLimited,
    /// The tab is not on the site (and not on a known login host).
    OffSite,
    /// Not enough signal to judge; never guessed as ready/cleared.
    Unknown,
}

/// Structured, actionable result for Ali.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageAssessment {
    pub site_id: String,
    pub state: PageState,
    /// Sanitized tab URL (no query/fragment).
    pub url: String,
    pub title: String,
    /// Names of the markers that matched (from our fixed lists,
    /// never page text).
    pub matched_markers: Vec<String>,
    /// True when Ali must do something himself in this same tab.
    pub requires_human_action: bool,
    pub action_fa: String,
    pub action_en: String,
}

const CAPTCHA_TEXT_MARKERS: &[&str] = &[
    "captcha",
    "hcaptcha",
    "recaptcha",
    "turnstile",
    "i'm not a robot",
    "i am not a robot",
];
const SECURITY_TEXT_MARKERS: &[&str] = &[
    "security verification",
    "verify you are human",
    "verify you're human",
    "just a moment",
    "checking your browser",
    "attention required",
    "are you a robot",
    // Wave 20: Duck.ai live-observed challenge wording.
    "complete the following challenge",
    "made by a human",
    "select all squares",
    "unusual traffic",
    "verify it's you",
    "verify it is you",
    "confirm your identity",
    "identity verification",
    "two-step verification",
    "verification code",
];
const SECURITY_URL_MARKERS: &[&str] = &[
    "challenge",
    "captcha",
    "verify",
    "checkpoint",
    "security-check",
    "/cdn-cgi/challenge",
];
const QUOTA_TEXT_MARKERS: &[&str] = &[
    "guest quota exceeded",
    "quota exceeded",
    "quota exhausted",
    "out of messages",
    "out of free messages",
    "out of credits",
    "daily limit reached",
    "message limit reached",
    "usage limit reached",
];
const RATE_TEXT_MARKERS: &[&str] = &[
    "rate limit",
    "too many requests",
    "too many messages",
];
const LOGIN_URL_MARKERS: &[&str] = &["/login", "/signin", "/sign-in", "/sign_in", "/auth", "accounts.google."];
const LOGIN_TEXT_MARKERS: &[&str] = &[
    "sign in to continue",
    "log in to continue",
    "please log in",
    "please sign in",
    "continue with google",
    "you need to sign in",
    "you must be logged in",
];

fn action_for(state: PageState) -> (bool, &'static str, &'static str) {
    match state {
        PageState::Ready => (
            false,
            "Tab is ready; the same tab and session will be used.",
            "Tab is ready; the same tab and session will be used.",
        ),
        PageState::LoginRequired => (
            true,
            "Sign in yourself in this same open tab; do not open a new browser or tab, then connect again.",
            "Sign in yourself in this same open tab; do not open a new browser or tab, then connect again.",
        ),
        PageState::SecurityVerification => (
            true,
            "Security verification is showing in this same tab; complete it yourself there. The tool never bypasses it and never opens a second browser.",
            "Security verification is showing in this same tab; complete it yourself there. The tool never bypasses it and never opens a second browser.",
        ),
        PageState::Captcha => (
            true,
            "A CAPTCHA is showing in this same tab; solve it yourself there. The tool never solves CAPTCHAs.",
            "A CAPTCHA is showing in this same tab; solve it yourself there. The tool never solves CAPTCHAs.",
        ),
        PageState::QuotaExhausted => (
            true,
            "The site quota is exhausted; wait, or sign in yourself in this same tab. The tool never switches accounts/sites to evade quota.",
            "The site quota is exhausted; wait, or sign in yourself in this same tab. The tool never switches accounts/sites to evade quota.",
        ),
        PageState::RateLimited => (
            true,
            "The site rate-limited this tab; wait in the same tab/conversation. No retry storm is made.",
            "The site rate-limited this tab; wait in the same tab/conversation. No retry storm is made.",
        ),
        PageState::OffSite => (
            true,
            "This tab is not on the site; open the site tab in the same browser and connect again.",
            "This tab is not on the site; open the site tab in the same browser and connect again.",
        ),
        PageState::Unknown => (
            true,
            "Tab state is unclear; look at that same tab, let it finish loading, and connect again.",
            "Tab state is unclear; look at that same tab, let it finish loading, and connect again.",
        ),
    }
}

/// Classify a tab's state from page signals. Precedence: CAPTCHA,
/// then security verification, then login wall, then ready. A
/// visible composer with no wall is Ready even if a header log-in
/// button exists (guest sites); a login wall needs a login URL,
/// strong login text, or a login control with no composer. Unknown
/// is never reported as cleared/ready.
pub fn classify_page(site_id: &str, signals: &PageSignals) -> PageAssessment {
    // Bounded scan (wave 11): companion-reported text is untrusted
    // input; markers live in the first screenful, and an unbounded
    // haystack/title must not be copied into assessments/monitors.
    let bounded_title: String = signals
        .title
        .chars()
        .filter(|c| !c.is_control())
        .take(300)
        .collect();
    let bounded_text: String = signals.visible_text.chars().take(8192).collect();
    let haystack = format!("{bounded_title}\n{bounded_text}").to_ascii_lowercase();
    let segments = url_path_segments(&signals.url);
    let segment_is = |names: &[&str]| segments.iter().any(|seg| names.contains(&seg.as_str()));
    let mut markers: Vec<String> = Vec::new();
    let note = |kind: &str, marker: &str, markers: &mut Vec<String>| {
        markers.push(format!("{kind}:{marker}"));
    };

    let captcha_text = CAPTCHA_TEXT_MARKERS.iter().find(|m| haystack.contains(**m));
    if signals.captcha_frame_present {
        note("frame", "captcha-widget", &mut markers);
    }
    if let Some(m) = captcha_text {
        note("text", m, &mut markers);
    }
    let security_text = SECURITY_TEXT_MARKERS.iter().find(|m| haystack.contains(**m));
    if let Some(m) = security_text {
        note("text", m, &mut markers);
    }
    let security_url = SECURITY_URL_MARKERS
        .iter()
        .find(|m| segment_is(&[m.trim_start_matches('/')]))
        .or_else(|| {
            segments
                .windows(2)
                .any(|w| w[0] == "cdn-cgi" && w[1] == "challenge")
                .then_some(&"/cdn-cgi/challenge")
        });
    if let Some(m) = security_url {
        note("url", m, &mut markers);
    }
    let login_url = LOGIN_URL_MARKERS
        .iter()
        .find(|m| segment_is(&[m.trim_start_matches('/')]));
    if let Some(m) = login_url {
        note("url", m, &mut markers);
    }
    let login_text = LOGIN_TEXT_MARKERS.iter().find(|m| haystack.contains(**m));
    if let Some(m) = login_text {
        note("text", m, &mut markers);
    }
    if signals.login_control_visible {
        note("control", "login", &mut markers);
    }

    // Quota/rate only from structural error/banner text, or from
    // body text when no usable composer contradicts it (a chat
    // quoting "quota exceeded" beside a working composer is not a
    // gate). Precedence: verification > quota > rate > login.
    // Structural error text only counts when short: a long blob is
    // whole-panel/conversation text quoting a prompt, never a gate
    // (wave 9 semantics, re-pinned in wave 13).
    let error_haystack = signals
        .error_text
        .as_deref()
        .filter(|t| t.chars().count() <= 220)
        .map(|t| t.to_ascii_lowercase());
    let quota_marker = QUOTA_TEXT_MARKERS.iter().find(|m| {
        error_haystack.as_deref().is_some_and(|h| h.contains(**m))
    });
    let rate_marker = RATE_TEXT_MARKERS.iter().find(|m| {
        error_haystack.as_deref().is_some_and(|h| h.contains(**m))
    });
    if let Some(m) = quota_marker {
        note("error", m, &mut markers);
    }
    if let Some(m) = rate_marker {
        note("error", m, &mut markers);
    }
    let on_site = tab_matches_site(&signals.url, site_id);
    let on_google_login = url_host(&signals.url)
        .map(|h| h == "accounts.google.com" || h.starts_with("accounts.google."))
        .unwrap_or(false);

    // A visible composer on the site itself is strong evidence the
    // page is usable: mere *text* mentions of captcha/security/login
    // (chat content, footer links, header buttons) must not wall it.
    // Hard signals still win: a CAPTCHA widget frame, a challenge /
    // login URL, or the Google sign-in host.
    let usable_composer = on_site && signals.composer_visible == Some(true);
    let state = if signals.captcha_frame_present || (captcha_text.is_some() && !usable_composer) {
        PageState::Captcha
    } else if security_url.is_some() || (security_text.is_some() && !usable_composer) {
        PageState::SecurityVerification
    } else if quota_marker.is_some() {
        PageState::QuotaExhausted
    } else if rate_marker.is_some() {
        PageState::RateLimited
    } else if on_google_login || login_url.is_some() || (login_text.is_some() && !usable_composer) {
        PageState::LoginRequired
    } else if !on_site {
        // Includes an http downgrade of the site host: not the
        // site's https surface, never Ready (wave 11).
        PageState::OffSite
    } else if signals.composer_visible == Some(true) {
        PageState::Ready
    } else if signals.login_control_visible && signals.composer_visible == Some(false) {
        PageState::LoginRequired
    } else {
        PageState::Unknown
    };

    let (requires_human_action, action_fa, action_en) = action_for(state);
    PageAssessment {
        site_id: site_id
            .chars()
            .filter(|c| !c.is_control() && !c.is_whitespace())
            .take(64)
            .collect(),
        state,
        url: sanitize_url(&signals.url),
        title: bounded_title,
        matched_markers: markers,
        requires_human_action,
        action_fa: action_fa.to_string(),
        action_en: action_en.to_string(),
    }
}

impl PageState {
    /// Stable machine code for UI/monitor (never page text).
    pub fn code(&self) -> &'static str {
        match self {
            PageState::Ready => "ready",
            PageState::LoginRequired => "login-required",
            PageState::SecurityVerification => "security-verification",
            PageState::Captcha => "captcha",
            PageState::QuotaExhausted => "quota-exhausted",
            PageState::RateLimited => "rate-limited",
            PageState::OffSite => "off-site",
            PageState::Unknown => "unknown",
        }
    }

    /// A wall Ali must clear himself in the same tab.
    pub fn is_blocking(&self) -> bool {
        matches!(
            self,
            PageState::LoginRequired
                | PageState::SecurityVerification
                | PageState::Captcha
                | PageState::QuotaExhausted
                | PageState::RateLimited
        )
    }

    pub fn requires_human_action(&self) -> bool {
        !matches!(self, PageState::Ready)
    }
}

/// One observed state change (or steady state) with the exact English
/// next step. `cleared` = a wall gave way to Ready (proceed in the
/// same tab/session); `regressed` = Ready fell back behind a wall
/// (stop, hand the same tab to Ali, never open a second browser).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateTransition {
    pub from: Option<PageState>,
    pub to: PageState,
    pub changed: bool,
    pub cleared: bool,
    pub regressed: bool,
    pub requires_human_action: bool,
    pub next_step_fa: String,
    pub next_step_en: String,
}

/// Pure transition judgement from the previously observed state to a
/// fresh assessment. Notable paths get specific guidance; everything
/// else falls back to the state's own action.
pub fn state_transition(previous: Option<PageState>, assessment: &PageAssessment) -> StateTransition {
    let to = assessment.state;
    let changed = previous.map(|p| p != to).unwrap_or(true);
    let cleared = previous.map(|p| p.is_blocking()).unwrap_or(false) && to == PageState::Ready;
    let regressed = previous == Some(PageState::Ready) && to.is_blocking();
    let (fa, en): (&str, &str) = match (previous, to) {
        (Some(p), PageState::Ready) if p.is_blocking() => (
            "The wall cleared; the same tab and session are ready and work continues.",
            "The wall cleared; the same tab and session are ready and work continues.",
        ),
        (Some(PageState::Ready), PageState::Captcha)
        | (Some(PageState::Ready), PageState::SecurityVerification) => (
            "The site challenged the session mid-work; complete it yourself in the same tab. Do not open a second browser/tab or clear the session.",
            "The site challenged the session mid-work; complete it yourself in the same tab. Do not open a second browser/tab or clear the session.",
        ),
        (Some(PageState::Ready), PageState::LoginRequired) => (
            "The session signed out; sign in again in the same tab, then connect.",
            "The session signed out; sign in again in the same tab, then connect.",
        ),
        (Some(PageState::SecurityVerification), PageState::LoginRequired)
        | (Some(PageState::Captcha), PageState::LoginRequired) => (
            "Verification is done and sign-in is next; sign in in the same tab.",
            "Verification is done and sign-in is next; sign in in the same tab.",
        ),
        (Some(PageState::LoginRequired), PageState::Captcha)
        | (Some(PageState::LoginRequired), PageState::SecurityVerification) => (
            "After sign-in the site asked for verification; complete it yourself in the same tab.",
            "After sign-in the site asked for verification; complete it yourself in the same tab.",
        ),
        (Some(p), t) if p == t && t.is_blocking() => (
            "The same wall is still in the same tab; clear it there, then connect again. No rapid automatic retries are made.",
            "The same wall is still in the same tab; clear it there, then connect again. No rapid automatic retries are made.",
        ),
        _ => (assessment.action_fa.as_str(), assessment.action_en.as_str()),
    };
    StateTransition {
        from: previous,
        to,
        changed,
        cleared,
        regressed,
        requires_human_action: to.requires_human_action(),
        next_step_fa: fa.to_string(),
        next_step_en: en.to_string(),
    }
}

/// Bounded re-check policy while Ali clears a wall in the same tab:
/// how long to wait before re-assessing, or `None` to stop polling
/// (Ready, OffSite, or attempts exhausted). Walls poll slowly — the
/// human is acting; hammering a challenged page helps nobody and can
/// re-trigger verification. Unknown (still loading) polls faster.
pub fn next_poll_delay(state: PageState, attempt: u32) -> Option<Duration> {
    const MAX_ATTEMPTS: u32 = 40;
    if attempt >= MAX_ATTEMPTS {
        return None;
    }
    match state {
        PageState::Ready | PageState::OffSite => None,
        PageState::Unknown => Some(Duration::from_millis(750u64 << attempt.min(3))),
        PageState::LoginRequired
        | PageState::SecurityVerification
        | PageState::Captcha
        | PageState::QuotaExhausted
        | PageState::RateLimited => {
            Some(Duration::from_secs(3 + u64::from(attempt.min(9)) * 2))
        }
    }
}

/// JS that reads only classification signals from the tab: URL,
/// title, a bounded visible-text snippet, composer/login-control
/// presence, and visible CAPTCHA-widget presence (a hidden
/// reCAPTCHA iframe is not a wall, wave 13). It clicks nothing,
/// types nothing, and reads no cookies or storage.
pub fn page_signals_expr() -> &'static str {
    r#"(()=>{const visible=(el)=>{const r=el.getBoundingClientRect();if(r.width<=0||r.height<=0)return false;const s=getComputedStyle(el);return s.display!=="none"&&s.visibility!=="hidden"&&Number(s.opacity)!==0;};
const composer=[...document.querySelectorAll('textarea,[contenteditable="true"]')].some(visible);
const loginLabels=['log in','sign in','sign up','continue with google'];
const login=[...document.querySelectorAll('button,a,[role="button"]')].some((el)=>visible(el)&&loginLabels.includes((el.getAttribute('aria-label')||el.innerText||'').trim().toLowerCase()));
const captcha=[...document.querySelectorAll('iframe')].some((f)=>visible(f)&&/hcaptcha|recaptcha|turnstile|challenges\.cloudflare\.com|captcha/i.test((f.src||'')+' '+(f.title||'')));
return JSON.stringify({url:location.href,title:document.title,visible_text:(document.body?document.body.innerText:'').slice(0,6000),composer_visible:composer,login_control_visible:login,captcha_frame_present:captcha});})()"#
}

/// Read page signals from a tab over its CDP WebSocket and classify
/// them. Any failure is an `Unknown` assessment, never a guess.
pub fn assess_tab(site_id: &str, tab: &TabTarget) -> PageAssessment {
    let unknown = |markers: Vec<String>| {
        let (requires, fa, en) = action_for(PageState::Unknown);
        PageAssessment {
            site_id: site_id.to_string(),
            state: PageState::Unknown,
            url: sanitize_url(&tab.url),
            title: tab.title.clone(),
            matched_markers: markers,
            requires_human_action: requires,
            action_fa: fa.to_string(),
            action_en: en.to_string(),
        }
    };
    let Some(ws_url) = &tab.web_socket_debugger_url else {
        return unknown(vec!["cdp:no-websocket-url".to_string()]);
    };
    let Ok(mut cdp) = crate::WsClient::connect(ws_url) else {
        return unknown(vec!["cdp:connect-failed".to_string()]);
    };
    let result = cdp.call(
        "Runtime.evaluate",
        serde_json::json!({"expression": page_signals_expr(), "returnByValue": true}),
    );
    let Ok(result) = result else {
        return unknown(vec!["cdp:evaluate-failed".to_string()]);
    };
    let Some(text) = result["result"]["value"].as_str() else {
        return unknown(vec!["cdp:no-signals".to_string()]);
    };
    match serde_json::from_str::<PageSignals>(text) {
        Ok(signals) => classify_page(site_id, &signals),
        Err(_) => unknown(vec!["cdp:signals-parse-failed".to_string()]),
    }
}

// ---------------------------------------------------------------------
// Companion extension protocol (already-open Chrome, localhost only)
// ---------------------------------------------------------------------

/// Command the local tool hands the companion extension on poll.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompanionCommand {
    /// `"list"` (report tabs) or `"open"` (reuse-or-create site tab).
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

impl CompanionCommand {
    pub fn list() -> Self {
        Self { action: "list".to_string(), site_id: None, url: None }
    }
    /// Open = focus the site's existing tab, creating it only if
    /// absent. The extension must never navigate an existing tab.
    pub fn open_site(site_id: &str) -> Result<Self, String> {
        let site = site_by_id(site_id)?;
        Ok(Self {
            action: "open".to_string(),
            site_id: Some(site.id.to_string()),
            url: Some(site.url.to_string()),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompanionTab {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub active: bool,
}

/// Report the extension POSTs back: the tab list plus, for an
/// `open`, the site tab's page signals for classification.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompanionReport {
    #[serde(default)]
    pub tabs: Vec<CompanionTab>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signals: Option<PageSignals>,
}

impl CompanionReport {
    /// The site's existing tab in Ali's already-open Chrome, if any.
    pub fn tab_for_site(&self, site_id: &str) -> Option<&CompanionTab> {
        self.tabs.iter().find(|t| tab_matches_site(&t.url, site_id))
    }

    /// Classify the reported site tab, if signals were included.
    pub fn assessment(&self) -> Option<PageAssessment> {
        match (&self.site_id, &self.signals) {
            (Some(site_id), Some(signals)) => Some(classify_page(site_id, signals)),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------
// The manager: attach-or-launch exactly one browser; connect sites.
// ---------------------------------------------------------------------

/// Outcome of one idempotent connect.
#[derive(Debug, Clone, Serialize)]
pub struct ConnectOutcome {
    pub site_id: String,
    pub browser: BrowserInfo,
    pub tab: TabTarget,
    /// True when the existing logged-in tab was reused.
    pub reused_existing_tab: bool,
    pub assessment: PageAssessment,
}

pub struct OneBrowser {
    config: OneBrowserConfig,
    registry: TabRegistry,
    child: Option<Child>,
    launched: bool,
}

impl OneBrowser {
    /// Load (or start) the persisted registry. Touches no browser.
    pub fn new(config: OneBrowserConfig) -> Result<Self, String> {
        let registry =
            TabRegistry::load_or_default(&config.state_path, &config.profile_dir, config.debug_port)?;
        Ok(Self { config, registry, child: None, launched: false })
    }

    pub fn config(&self) -> &OneBrowserConfig {
        &self.config
    }

    pub fn registry(&self) -> &TabRegistry {
        &self.registry
    }

    fn child_alive(&mut self) -> Option<bool> {
        match &mut self.child {
            None => None,
            Some(child) => match child.try_wait() {
                Ok(None) => Some(true),
                Ok(Some(_)) => Some(false),
                Err(_) => Some(true), // unknown: assume alive, never spawn a second
            },
        }
    }

    fn launch_lock_path(&self) -> PathBuf {
        let parent = self
            .config
            .state_path
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        parent.join("one-browser.launch.lock")
    }

    fn launch_lock_held(&self) -> bool {
        let lock = self.launch_lock_path();
        let Ok(meta) = std::fs::metadata(&lock) else { return false };
        // A lock older than the launch timeout is stale (its owner
        // died before the endpoint came up); it no longer blocks the
        // single launch. A fresh lock always blocks a second spawn.
        match meta.modified() {
            Ok(modified) => modified
                .elapsed()
                .map(|age| age < self.config.launch_timeout)
                .unwrap_or(true),
            Err(_) => true,
        }
    }

    fn wait_for_endpoint(&self) -> Result<BrowserInfo, String> {
        let deadline = std::time::Instant::now() + self.config.launch_timeout;
        loop {
            if let Ok(info) = probe_browser(self.config.debug_port) {
                return Ok(info);
            }
            if std::time::Instant::now() >= deadline {
                return Err(format!(
                    "BROWSER_UNAVAILABLE: the one browser was started/expected on port {} \
                     but its debugging endpoint did not answer within {:?}; no second \
                     browser was opened. Check that same browser window, then connect again.",
                    self.config.debug_port, self.config.launch_timeout
                ));
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    /// Attach to the already-running browser, or launch exactly one
    /// instance with the persistent profile if none is running.
    /// Idempotent: repeat calls attach to the same browser.
    pub fn ensure_browser(&mut self) -> Result<BrowserInfo, String> {
        if let Ok(info) = probe_browser(self.config.debug_port) {
            return Ok(info); // attach: never spawn when one is open
        }
        let child_alive = self.child_alive();
        match decide_launch(false, child_alive, self.launch_lock_held()) {
            LaunchDecision::Attach => unreachable!("endpoint probe just failed"),
            LaunchDecision::WaitForExisting => self.wait_for_endpoint(),
            LaunchDecision::Launch => {
                // A previously launched browser that has exited may
                // be relaunched with the SAME persistent profile —
                // that is still one browser, never a concurrent second.
                self.child = None;
                let executable =
                    find_browser_executable(self.config.browser_executable.as_deref())
                        .ok_or_else(|| {
                            format!(
                                "BROWSER_UNAVAILABLE: no Chrome/Edge/Chromium executable found. \
                                 On Windows, launch the one dedicated-profile browser once with: {}",
                                windows_launch_command(
                                    &self.config.profile_dir.display().to_string(),
                                    self.config.debug_port
                                )
                            )
                        })?;
                ensure_profile_dir(&self.config.profile_dir)?;
                // Claim the launch lock before spawning so a racing
                // process waits instead of opening a second browser.
                let lock = self.launch_lock_path();
                if let Some(parent) = lock.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let mut lock_file = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&lock)
                    .map_err(|_| {
                        "BROWSER_LAUNCH_IN_PROGRESS: another process is already opening \
                         the one browser; wait for it and connect again (no second \
                         browser was opened)"
                            .to_string()
                    })?;
                let _ = writeln!(lock_file, "{}", std::process::id());
                drop(lock_file);

                let spawned = Command::new(&executable)
                    .args(launch_args(&self.config))
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn();
                let result = match spawned {
                    Ok(child) => {
                        self.child = Some(child);
                        self.launched = true;
                        self.wait_for_endpoint()
                    }
                    Err(e) => Err(format!(
                        "BROWSER_UNAVAILABLE: could not launch {}: {e}",
                        executable.display()
                    )),
                };
                let _ = std::fs::remove_file(&lock);
                result
            }
        }
    }

    /// Connect one site: ensure the one browser, reuse its existing
    /// tab (creating it only if absent), focus it without navigating
    /// it, persist the registry, and report the tab's state.
    /// Idempotent — a second connect reuses the same tab/session.
    pub fn connect_site(&mut self, site_id: &str) -> Result<ConnectOutcome, String> {
        site_by_id(site_id)?; // fail before touching any browser
        let browser = self.ensure_browser()?;
        // At most two passes, always inside the SAME browser: if the
        // chosen tab vanishes between list and activate (Ali closed
        // it, the browser recreated it), or a create response is lost,
        // re-list once and re-plan — reusing whatever live site tab
        // now exists instead of creating a duplicate or, worse,
        // opening a second browser.
        let mut last_error: Option<String> = None;
        for attempt in 0..2 {
            let tabs = list_tabs(self.config.debug_port)?;
            let _report = self.registry.reconcile(&tabs, now_unix());
            let detail = plan_tab_detailed(&tabs, site_id, self.registry.known_target_id(site_id))?;
            let (tab, reused) = match detail.plan {
                TabPlan::Reuse(tab) => (tab, true),
                TabPlan::Create { url, .. } => match create_tab(self.config.debug_port, &url) {
                    Ok(tab) => (tab, false),
                    Err(e) if attempt == 0 => {
                        // The tab may exist despite the lost response;
                        // the next pass re-lists and reuses it.
                        last_error = Some(e);
                        continue;
                    }
                    Err(e) => return Err(e),
                },
            };
            // Focus only; a reused tab is never navigated or reloaded,
            // so its logged-in session and any half-cleared
            // verification stay exactly as Ali left them.
            // Focus is best-effort: if the tab survived the recovery
            // pass but activation still refuses, the tab/session is
            // usable — never fail connect for it.
            let activated = activate_tab(self.config.debug_port, &tab.id);
            match activated {
                Ok(()) => {
                    self.registry.profile_dir = self.config.profile_dir.display().to_string();
                    self.registry.debug_port = self.config.debug_port;
                    self.registry.record_tab(site_id, &tab, now_unix());
                    self.registry.save(&self.config.state_path)?;
                    let assessment = assess_tab(site_id, &tab);
                    return Ok(ConnectOutcome {
                        site_id: site_id.to_string(),
                        browser,
                        tab,
                        reused_existing_tab: reused,
                        assessment,
                    });
                }
                Err(e) if attempt == 0 => {
                    last_error = Some(e);
                    continue;
                }
                Err(_) => {
                    self.registry.profile_dir = self.config.profile_dir.display().to_string();
                    self.registry.debug_port = self.config.debug_port;
                    self.registry.record_tab(site_id, &tab, now_unix());
                    self.registry.save(&self.config.state_path)?;
                    let assessment = assess_tab(site_id, &tab);
                    return Ok(ConnectOutcome {
                        site_id: site_id.to_string(),
                        browser,
                        tab,
                        reused_existing_tab: reused,
                        assessment,
                    });
                }
            }
        }
        Err(last_error.unwrap_or_else(|| {
            "BROWSER_TAB_RECOVERY_FAILED: tab kept vanishing in the same browser;              no second browser was opened"
                .to_string()
        }))
    }

    /// Disconnect from the browser without closing it, closing any
    /// tab, or touching the profile/registry. If this process
    /// launched the browser it stays open with its session intact;
    /// the next connect re-attaches to the same one.
    pub fn disconnect(&mut self) {
        self.registry.disconnect_preserving();
        // Dropping the Child handle does not kill the browser.
        self.child = None;
    }

    pub fn launched_by_us(&self) -> bool {
        self.launched
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    fn tab(id: &str, url: &str) -> TabTarget {
        TabTarget {
            id: id.to_string(),
            kind: "page".to_string(),
            title: String::new(),
            url: url.to_string(),
            web_socket_debugger_url: None,
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .join(format!("unified-one-browser-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn origin_and_site_matching_reject_lookalikes() {
        assert_eq!(url_origin("https://duck.ai/chat?x=1").as_deref(), Some("https://duck.ai"));
        assert_eq!(url_host("https://chat.deepseek.com/").as_deref(), Some("chat.deepseek.com"));
        assert!(tab_matches_site("https://duck.ai/", "duckai"));
        assert!(tab_matches_site("https://app.duck.ai/x", "duckai"));
        assert!(!tab_matches_site("https://evilduck.ai/", "duckai"));
        assert!(!tab_matches_site("https://duck.ai.evil.com/", "duckai"));
        assert!(!tab_matches_site("https://accounts.google.com/", "arena"));
        assert!(!tab_matches_site("about:blank", "duckai"));
        // pick_site_tab: exact host wins, non-pages and other sites
        // never match, absent site tab is None (caller may create
        // the site's one tab in the same browser).
        let mut worker = tab("w", "https://gemmaai.online/chat");
        worker.kind = "service_worker".to_string();
        let tabs = vec![
            tab("sub", "https://app.gemmaai.online/chat"),
            worker,
            tab("exact", "https://gemmaai.online/chat"),
            tab("other", "https://duck.ai/"),
        ];
        assert_eq!(pick_site_tab(&tabs, "gemma").map(|t| t.id.as_str()), Some("exact"));
        assert_eq!(pick_site_tab(&tabs, "duckai").map(|t| t.id.as_str()), Some("other"));
        assert!(pick_site_tab(&tabs, "arena").is_none());
        // Every registered site matches its own documented URL.
        for site in crate::sites() {
            assert!(tab_matches_site(site.url, site.id), "{}", site.id);
        }
    }

    #[test]
    fn plan_reuses_existing_tab_and_creates_only_when_absent() {
        let tabs = vec![tab("t1", "https://duck.ai/"), tab("t2", "https://example.com/")];
        match plan_tab(&tabs, "duckai", None).unwrap() {
            TabPlan::Reuse(t) => assert_eq!(t.id, "t1"),
            other => panic!("expected reuse, got {other:?}"),
        }
        match plan_tab(&tabs, "gemma", None).unwrap() {
            TabPlan::Create { site_id, url } => {
                assert_eq!(site_id, "gemma");
                assert_eq!(url, "https://gemmaai.online/chat");
            }
            other => panic!("expected create, got {other:?}"),
        }
        assert!(plan_tab(&tabs, "nope", None).is_err());
        // Non-page targets never count as the site tab.
        let mut worker = tab("w1", "https://duck.ai/");
        worker.kind = "service_worker".to_string();
        assert!(matches!(plan_tab(&[worker], "duckai", None).unwrap(), TabPlan::Create { .. }));
    }

    #[test]
    fn plan_finds_tab_by_remembered_id_after_login_redirect() {
        // The arena tab navigated to Google sign-in: origin matching
        // alone would create a second tab; the remembered id reuses it.
        let tabs = vec![tab("t9", "https://accounts.google.com/signin")];
        match plan_tab(&tabs, "arena", Some("t9")).unwrap() {
            TabPlan::Reuse(t) => assert_eq!(t.id, "t9"),
            other => panic!("expected reuse by id, got {other:?}"),
        }
        // A stale remembered id falls back to origin, then create.
        assert!(matches!(
            plan_tab(&tabs, "arena", Some("gone")).unwrap(),
            TabPlan::Create { .. }
        ));
    }

    #[test]
    fn launch_decision_never_spawns_a_second_browser() {
        assert_eq!(decide_launch(true, None, false), LaunchDecision::Attach);
        assert_eq!(decide_launch(true, Some(true), true), LaunchDecision::Attach);
        assert_eq!(decide_launch(false, Some(true), false), LaunchDecision::WaitForExisting);
        assert_eq!(decide_launch(false, None, true), LaunchDecision::WaitForExisting);
        assert_eq!(decide_launch(false, Some(false), false), LaunchDecision::Launch);
        assert_eq!(decide_launch(false, None, false), LaunchDecision::Launch);
    }

    #[test]
    fn launch_args_pin_persistent_profile_and_loopback_only() {
        let config = OneBrowserConfig::default_for(Path::new("/data/app"));
        let args = launch_args(&config);
        assert!(args.contains(&"--remote-debugging-port=9222".to_string()));
        assert!(args.contains(&"--remote-debugging-address=127.0.0.1".to_string()));
        // Build the expected argument from path components: on
        // Windows `display()` renders separators as backslashes
        // (`\data\app\one-browser\profile`), so a hard-coded
        // forward-slash string only matches on Unix.
        let expected_profile = Path::new("/data/app").join("one-browser").join("profile");
        assert_eq!(config.profile_dir, expected_profile);
        let user_data_dirs: Vec<&String> = args
            .iter()
            .filter(|a| a.starts_with("--user-data-dir="))
            .collect();
        assert_eq!(
            user_data_dirs,
            vec![&format!("--user-data-dir={}", expected_profile.display())]
        );
        // No profile reset, no incognito, no check-weakening flags.
        for forbidden in ["--incognito", "--disable-web-security", "--remote-debugging-address=0.0.0.0"] {
            assert!(!args.iter().any(|a| a.contains(forbidden)), "{forbidden}");
        }
        let win = windows_launch_command(r"%LOCALAPPDATA%\Unified\one-browser-profile", 9222);
        assert!(win.contains("chrome.exe"));
        assert!(win.contains("--remote-debugging-port=9222"));
        assert!(win.contains(r#"--user-data-dir="%LOCALAPPDATA%\Unified\one-browser-profile""#));
        assert_eq!(debug_port_from_value(Some("9333")), 9333);
        assert_eq!(debug_port_from_value(Some("junk")), DEFAULT_DEBUG_PORT);
        assert_eq!(debug_port_from_value(Some("0")), DEFAULT_DEBUG_PORT);
        assert_eq!(debug_port_from_value(None), DEFAULT_DEBUG_PORT);
    }

    #[test]
    fn registry_persists_and_disconnect_preserves_everything() {
        let dir = temp_dir("registry");
        let profile = dir.join("profile");
        let state = dir.join("tabs.json");
        let mut registry = TabRegistry::new(&profile, 9222);
        registry.record_tab("duckai", &tab("t1", "https://duck.ai/?token=secret"), 100);
        registry.record_tab("arena", &tab("t2", "https://arena.ai/"), 101);
        registry.save(&state).unwrap();

        let loaded = TabRegistry::load_or_default(&state, &profile, 9222).unwrap();
        assert_eq!(loaded, registry);
        assert_eq!(loaded.known_target_id("duckai"), Some("t1"));
        // Query strings (possible tokens) are never persisted.
        assert_eq!(loaded.tabs["duckai"].url, "https://duck.ai/");
        assert!(!std::fs::read_to_string(&state).unwrap().contains("secret"));

        // Disconnect preserves; re-recording one site keeps the other.
        loaded.disconnect_preserving();
        let mut again = loaded.clone();
        again.record_tab("duckai", &tab("t1", "https://duck.ai/"), 200);
        assert_eq!(again.tabs.len(), 2);
        assert_eq!(again.known_target_id("arena"), Some("t2"));

        // Invalid persisted state fails closed.
        assert!(TabRegistry::from_json(r#"{"version":99,"profile_dir":"/p","debug_port":9222}"#).is_err());
        assert!(TabRegistry::from_json(
            r#"{"version":1,"profile_dir":"/p","debug_port":9222,"tabs":{"nope":{"target_id":"x","url":"https://x/","origin":"https://x","last_seen_unix":1}}}"#
        )
        .is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn profile_marker_is_written_once_and_never_reset() {
        let dir = temp_dir("profile");
        let profile = dir.join("profile");
        let marker = ensure_profile_dir(&profile).unwrap();
        let first = std::fs::read_to_string(&marker).unwrap();
        // Simulate a live session file next to the marker.
        std::fs::write(profile.join("Cookies"), b"session-bytes").unwrap();
        let marker2 = ensure_profile_dir(&profile).unwrap();
        assert_eq!(marker, marker2);
        assert_eq!(std::fs::read_to_string(&marker).unwrap(), first);
        assert_eq!(std::fs::read(profile.join("Cookies")).unwrap(), b"session-bytes");
        assert!(ensure_profile_dir(Path::new("")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn signals(url: &str, text: &str) -> PageSignals {
        PageSignals { url: url.to_string(), visible_text: text.to_string(), ..Default::default() }
    }

    #[test]
    fn classify_security_verification_and_captcha_for_human_action() {
        let a = classify_page("arena", &signals("https://arena.ai/", "Security Verification"));
        assert_eq!(a.state, PageState::SecurityVerification);
        assert!(a.requires_human_action);
        assert!(a.action_fa.contains("same tab"));
        assert!(a.matched_markers.iter().any(|m| m.contains("security verification")));

        let a = classify_page(
            "arena",
            &PageSignals {
                title: "Just a moment...".to_string(),
                ..signals("https://arena.ai/", "")
            },
        );
        assert_eq!(a.state, PageState::SecurityVerification);

        let mut s = signals("https://t3.chat/", "Verify you are human");
        s.captcha_frame_present = true;
        let a = classify_page("t3-chat", &s);
        assert_eq!(a.state, PageState::Captcha);
        assert!(a.requires_human_action);

        let a = classify_page("g4f", &signals("https://g4f.dev/chat/", "Security verification"));
        assert_eq!(a.state, PageState::SecurityVerification);
    }

    #[test]
    fn classify_login_ready_offsite_and_unknown_honestly() {
        // Login wall by URL and by Google sign-in host.
        assert_eq!(
            classify_page("deepseek", &signals("https://chat.deepseek.com/sign_in", "")).state,
            PageState::LoginRequired
        );
        assert_eq!(
            classify_page("deepseek", &signals("https://chat.deepseek.com/login", "")).state,
            PageState::LoginRequired
        );
        assert_eq!(
            classify_page("arena", &signals("https://accounts.google.com/signin", "")).state,
            PageState::LoginRequired
        );
        // Login control + no composer = login wall; header login
        // button + composer = ready guest page.
        let mut s = signals("https://arena.ai/", "");
        s.login_control_visible = true;
        s.composer_visible = Some(false);
        assert_eq!(classify_page("arena", &s).state, PageState::LoginRequired);
        s.composer_visible = Some(true);
        let ready = classify_page("arena", &s);
        assert_eq!(ready.state, PageState::Ready);
        assert!(!ready.requires_human_action);
        // Off-site and no-signal are never reported as ready.
        assert_eq!(
            classify_page("duckai", &signals("https://example.com/", "")).state,
            PageState::OffSite
        );
        assert_eq!(
            classify_page("duckai", &signals("https://duck.ai/", "")).state,
            PageState::Unknown
        );
        // Query strings are stripped from the reported URL.
        let a = classify_page("duckai", &signals("https://duck.ai/?token=secret", ""));
        assert!(!a.url.contains("secret"));
    }

    #[test]
    fn wave9_quota_and_rate_from_structural_error_text_only() {
        // Quota banner with a usable composer is still a wall:
        // structural error text outranks Ready and the login
        // wording riding with it.
        let mut s = signals(
            "https://gemmaai.online/chat",
            "Guest quota exceeded. Please sign in to continue.",
        );
        s.composer_visible = Some(true);
        s.error_text = Some("Guest quota exceeded. Please sign in to continue.".into());
        let a = classify_page("gemma", &s);
        assert_eq!(a.state, PageState::QuotaExhausted);
        assert!(a.state.is_blocking() && a.requires_human_action);
        assert_eq!(a.state.code(), "quota-exhausted");
        // Same phrase only in body text beside a working composer:
        // a quoted message, not a gate.
        s.error_text = None;
        assert_eq!(classify_page("gemma", &s).state, PageState::Ready);
        // Rate limit structural text; verification still outranks.
        s.error_text = Some("Rate limit reached".into());
        assert_eq!(classify_page("gemma", &s).state, PageState::RateLimited);
        s.captcha_frame_present = true;
        assert_eq!(classify_page("gemma", &s).state, PageState::Captcha);
        // Long error text is conversation, never a gate.
        s.captcha_frame_present = false;
        s.error_text = Some(format!("quota exceeded {}", "x".repeat(300)));
        assert_eq!(classify_page("gemma", &s).state, PageState::Ready);
    }

    #[test]
    fn wave9_unusable_remembered_tab_rebinds_in_same_browser() {
        let mut live = tab("live", "https://gemmaai.online/chat");
        live.web_socket_debugger_url = Some("ws://127.0.0.1/devtools/page/live".into());
        let tabs = vec![tab("stale", "https://gemmaai.online/chat"), live];
        let detail = plan_tab_detailed(&tabs, "gemma", Some("stale")).unwrap();
        assert_eq!(detail.reuse_reason, Some(ReuseReason::RecoveredUnusableTab));
        assert!(detail.stale_known_id);
        match detail.plan {
            TabPlan::Reuse(t) => assert_eq!(t.id, "live"),
            other => panic!("expected rebind reuse, got {other:?}"),
        }
        // Off-site remembered tab (sign-in host) is never rebound
        // around, even when a drivable site tab also exists.
        let tabs = vec![
            tab("login", "https://accounts.google.com/signin"),
            {
                let mut t = tab("live2", "https://gemmaai.online/chat");
                t.web_socket_debugger_url = Some("ws://127.0.0.1/devtools/page/live2".into());
                t
            },
        ];
        let detail = plan_tab_detailed(&tabs, "gemma", Some("login")).unwrap();
        assert_eq!(detail.reuse_reason, Some(ReuseReason::RememberedId));
        match detail.plan {
            TabPlan::Reuse(t) => assert_eq!(t.id, "login"),
            other => panic!("expected remembered login tab, got {other:?}"),
        }
        // No remembered id: drivable tab preferred over undrivable.
        let tabs = vec![
            tab("a", "https://gemmaai.online/chat"),
            {
                let mut t = tab("b", "https://gemmaai.online/chat");
                t.web_socket_debugger_url = Some("ws://127.0.0.1/devtools/page/b".into());
                t
            },
        ];
        match plan_tab(&tabs, "gemma", None).unwrap() {
            TabPlan::Reuse(t) => assert_eq!(t.id, "b"),
            other => panic!("expected drivable reuse, got {other:?}"),
        }
    }

    #[test]
    fn browser_version_refuses_non_browser_endpoints() {
        let ok = parse_browser_version(r#"{"Browser":"Chrome/140.0.0.0","webSocketDebuggerUrl":"ws://127.0.0.1:9222/devtools/browser/x"}"#).unwrap();
        assert_eq!(ok.browser, "Chrome/140.0.0.0");
        assert!(parse_browser_version(r#"{"Browser":"Edg/140.0.0.0"}"#).is_ok()); // Edge brand string
        assert!(parse_browser_version(r#"{"Browser":"Microsoft Edge/140"}"#).is_ok());
        assert!(parse_browser_version(r#"{"hello":"world"}"#).is_err());
        assert!(parse_browser_version("not json").is_err());
    }

    /// Fake CDP HTTP endpoint: counts /json/new calls, serves a
    /// stateful tab list. Proves attach + reuse + create-once
    /// without a real browser.
    fn fake_cdp(initial_tabs: Vec<TabTarget>) -> (u16, Arc<AtomicUsize>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let tabs = Arc::new(Mutex::new(initial_tabs));
        let new_calls = Arc::new(AtomicUsize::new(0));
        let (tabs2, new2) = (tabs.clone(), new_calls.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = request.split_whitespace().nth(1).unwrap_or("").to_string();
                let body = if path.starts_with("/json/version") {
                    r#"{"Browser":"Chrome/140.0.0.0","webSocketDebuggerUrl":"ws://127.0.0.1/devtools/browser/x"}"#.to_string()
                } else if path.starts_with("/json/list") {
                    serde_json::to_string(&*tabs2.lock().unwrap()).unwrap()
                } else if path.starts_with("/json/new") {
                    new2.fetch_add(1, Ordering::SeqCst);
                    let created = tab("created-1", "https://gemmaai.online/chat");
                    tabs2.lock().unwrap().push(created.clone());
                    serde_json::to_string(&created).unwrap()
                } else if path.starts_with("/json/activate/") {
                    "Target activated".to_string()
                } else {
                    "{}".to_string()
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        (port, new_calls)
    }

    #[test]
    fn connect_attaches_and_reuses_tab_without_launching_or_creating() {
        let (port, new_calls) = fake_cdp(vec![tab("t1", "https://duck.ai/")]);
        let dir = temp_dir("attach");
        let mut config = OneBrowserConfig::default_for(&dir);
        config.debug_port = port;
        // A nonexistent executable proves attach never spawns.
        config.browser_executable = Some(PathBuf::from("/nonexistent/chrome-xyz"));
        let mut browser = OneBrowser::new(config).unwrap();
        let first = browser.connect_site("duckai").unwrap();
        assert!(first.reused_existing_tab);
        assert_eq!(first.tab.id, "t1");
        assert!(!browser.launched_by_us());
        // Idempotent: second connect reuses the same tab/session.
        let second = browser.connect_site("duckai").unwrap();
        assert!(second.reused_existing_tab);
        assert_eq!(second.tab.id, "t1");
        assert_eq!(new_calls.load(Ordering::SeqCst), 0);
        // Registry persisted and restored by a fresh manager.
        browser.disconnect();
        let mut config2 = OneBrowserConfig::default_for(&dir);
        config2.debug_port = port;
        let restored = OneBrowser::new(config2).unwrap();
        assert_eq!(restored.registry().known_target_id("duckai"), Some("t1"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn connect_creates_site_tab_once_then_reuses_it() {
        let (port, new_calls) = fake_cdp(vec![tab("t0", "about:blank")]);
        let dir = temp_dir("create");
        let mut config = OneBrowserConfig::default_for(&dir);
        config.debug_port = port;
        config.browser_executable = Some(PathBuf::from("/nonexistent/chrome-xyz"));
        let mut browser = OneBrowser::new(config).unwrap();
        let first = browser.connect_site("gemma").unwrap();
        assert!(!first.reused_existing_tab);
        assert_eq!(new_calls.load(Ordering::SeqCst), 1);
        let second = browser.connect_site("gemma").unwrap();
        assert!(second.reused_existing_tab);
        assert_eq!(second.tab.id, first.tab.id);
        assert_eq!(new_calls.load(Ordering::SeqCst), 1, "tab created exactly once");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn companion_protocol_round_trip_and_classification() {
        let cmd = CompanionCommand::open_site("arena").unwrap();
        assert_eq!(cmd.action, "open");
        assert_eq!(cmd.url.as_deref(), Some("https://arena.ai/"));
        assert!(CompanionCommand::open_site("nope").is_err());
        let json = serde_json::to_string(&cmd).unwrap();
        assert_eq!(serde_json::from_str::<CompanionCommand>(&json).unwrap(), cmd);

        let report: CompanionReport = serde_json::from_str(
            r#"{"tabs":[{"id":7,"url":"https://arena.ai/","title":"Arena","active":true},
                        {"id":8,"url":"https://example.com/","title":"x","active":false}],
                "site_id":"arena",
                "signals":{"url":"https://arena.ai/","title":"Arena","visible_text":"Security Verification","composer_visible":false,"login_control_visible":false,"captcha_frame_present":false}}"#,
        )
        .unwrap();
        assert_eq!(report.tab_for_site("arena").unwrap().id, Some(7));
        assert!(report.tab_for_site("duckai").is_none());
        assert_eq!(report.assessment().unwrap().state, PageState::SecurityVerification);
    }

    /// Cookie import is deprecated (paste worked for no site), but
    /// the retained validation must stay pinned per site domain:
    /// each site accepts only its own cookies, rejects every other
    /// site's, and always rejects Google cookies.
    #[test]
    fn cookie_validation_pinned_per_site_domain_while_deprecated() {
        assert!(COOKIE_IMPORT_DEPRECATED_FA.contains("cookies"));
        let hosts = [
            ("duckai", "duck.ai"),
            ("gemma", "gemmaai.online"),
            ("deepseek", "chat.deepseek.com"),
            ("g4f", "g4f.dev"),
            ("askai", "askai.free"),
            ("t3-chat", "t3.chat"),
            ("infinall", "app.infinall.ai"),
            ("arena", "arena.ai"),
        ];
        let cookie = |domain: &str| crate::accounts::ImportedCookie {
            name: "session".to_string(),
            value: "value".to_string(),
            domain: domain.to_string(),
            path: None,
            secure: true,
            http_only: true,
            expires_unix: None,
        };
        for (site_id, host) in hosts {
            // Own domain (and leading-dot form) accepted.
            assert!(
                crate::accounts::validate_cookie_import(site_id, &[cookie(host)]).is_ok(),
                "{site_id} own domain"
            );
            assert!(
                crate::accounts::validate_cookie_import(site_id, &[cookie(&format!(".{host}"))])
                    .is_ok(),
                "{site_id} leading-dot domain"
            );
            // Every other site's domain rejected.
            for (other_id, other_host) in hosts {
                if other_id != site_id {
                    assert!(
                        crate::accounts::validate_cookie_import(site_id, &[cookie(other_host)])
                            .is_err(),
                        "{site_id} must reject {other_id} cookies"
                    );
                }
            }
            // Google cookies rejected for every site.
            let err = crate::accounts::validate_cookie_import(
                site_id,
                &[cookie("accounts.google.com")],
            )
            .unwrap_err();
            assert!(err.contains("GOOGLE_COOKIE_REJECTED"), "{site_id}: {err}");
        }
    }

    #[test]
    fn stale_remembered_id_rebinds_in_same_browser_without_create() {
        // Remembered tab closed; another arena tab is live (plus a
        // subdomain duplicate). Rebind to exact host, report duplicate,
        // never plan a create while a live site tab exists.
        let tabs = vec![
            tab("dup", "https://app.arena.ai/"),
            tab("live", "https://arena.ai/"),
        ];
        let detail = plan_tab_detailed(&tabs, "arena", Some("gone")).unwrap();
        assert!(detail.stale_known_id);
        assert_eq!(detail.reuse_reason, Some(ReuseReason::RecoveredAfterStaleId));
        match detail.plan {
            TabPlan::Reuse(t) => assert_eq!(t.id, "live"),
            other => panic!("expected rebind reuse, got {other:?}"),
        }
        assert_eq!(detail.duplicate_tab_ids, ["dup"]);
        // No live tab at all: create in the same browser, stale flagged.
        let detail = plan_tab_detailed(&[tab("x", "https://example.com/")], "arena", Some("gone")).unwrap();
        assert!(detail.stale_known_id);
        assert!(matches!(detail.plan, TabPlan::Create { .. }));
    }

    #[test]
    fn registry_reconcile_refreshes_rebinds_and_reports_stale() {
        let mut registry = TabRegistry::new(Path::new("/p"), 9222);
        registry.record_tab("duckai", &tab("t1", "https://duck.ai/"), 10);
        registry.record_tab("arena", &tab("gone", "https://arena.ai/"), 10);
        registry.record_tab("gemma", &tab("gone2", "https://gemmaai.online/chat"), 10);
        let live = vec![tab("t1", "https://duck.ai/chat"), tab("a9", "https://arena.ai/")];
        let report = registry.reconcile(&live, 100);
        assert_eq!(report.refreshed, ["duckai"]);
        assert_eq!(report.rebound, ["arena"]);
        assert_eq!(report.stale, ["gemma"]);
        assert!(!report.is_clean());
        assert_eq!(registry.known_target_id("arena"), Some("a9"));
        // Stale record kept for one-create-in-same-browser recovery.
        assert_eq!(registry.known_target_id("gemma"), Some("gone2"));
        assert_eq!(registry.record_age_secs("duckai", 160), Some(60));
        assert!(registry.is_stale("duckai", 1000, 60));
        assert!(!registry.is_stale("duckai", 120, 60));
        // Duplicate target claimed by two sites fails validation and
        // reconcile drops the second claim instead of bricking.
        registry.record_tab("gemma", &tab("t1", "https://gemmaai.online/chat"), 100);
        assert!(registry.validate().is_err());
        let report = registry.reconcile(&live, 200);
        assert_eq!(report.dropped_records, ["gemma"]);
        assert!(registry.validate().is_ok());
        // Persisted query strings are refused.
        let bad = r#"{"version":1,"profile_dir":"/p","debug_port":9222,"tabs":{"duckai":{"target_id":"t","url":"https://duck.ai/?token=x","origin":"https://duck.ai","last_seen_unix":1}}}"#;
        assert!(TabRegistry::from_json(bad).is_err());
    }

    #[test]
    fn corrupt_registry_is_quarantined_not_bricking_connect() {
        let dir = temp_dir("corrupt");
        let profile = dir.join("profile");
        let state = dir.join("tabs.json");
        std::fs::write(&state, "{not json").unwrap();
        assert!(TabRegistry::load_or_default(&state, &profile, 9222).is_err());
        let load = TabRegistry::load_or_recover(&state, &profile, 9222).unwrap();
        let quarantined = load.quarantined_corrupt_file.expect("quarantine path");
        assert_eq!(std::fs::read_to_string(&quarantined).unwrap(), "{not json");
        assert_eq!(load.registry.profile_dir, profile.display().to_string());
        assert!(load.registry.tabs.is_empty());
        // Healthy file loads untouched.
        load.registry.save(&state).unwrap();
        let again = TabRegistry::load_or_recover(&state, &profile, 9222).unwrap();
        assert!(again.quarantined_corrupt_file.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn text_mentions_do_not_wall_a_usable_composer_but_hard_signals_do() {
        // Chat discussing captcha/login with a live composer = Ready.
        let mut s = signals("https://arena.ai/", "how do I solve a captcha? please sign in to continue reading");
        s.composer_visible = Some(true);
        assert_eq!(classify_page("arena", &s).state, PageState::Ready);
        // Same text without composer = wall.
        s.composer_visible = Some(false);
        assert_eq!(classify_page("arena", &s).state, PageState::Captcha);
        // Widget frame / challenge URL / login URL always win.
        s.composer_visible = Some(true);
        s.captcha_frame_present = true;
        assert_eq!(classify_page("arena", &s).state, PageState::Captcha);
        let mut s = signals("https://arena.ai/cdn-cgi/challenge", "");
        s.composer_visible = Some(true);
        assert_eq!(classify_page("arena", &s).state, PageState::SecurityVerification);
        // English markers.
        assert_eq!(
            classify_page("arena", &signals("https://arena.ai/", "Identity verification required")).state,
            PageState::SecurityVerification
        );
        assert_eq!(
            classify_page("arena", &signals("https://arena.ai/", "You must sign in to continue")).state,
            PageState::LoginRequired
        );
    }

    #[test]
    fn state_transitions_give_english_next_steps_and_bounded_polling() {
        let ready = classify_page("arena", &{
            let mut s = signals("https://arena.ai/", "");
            s.composer_visible = Some(true);
            s
        });
        let t = state_transition(Some(PageState::Captcha), &ready);
        assert!(t.changed && t.cleared && !t.regressed && !t.requires_human_action);
        assert!(t.next_step_fa.contains("same tab"));
        assert!(!t.next_step_en.is_empty());

        let captcha = classify_page("arena", &signals("https://arena.ai/", "captcha"));
        let t = state_transition(Some(PageState::Ready), &captcha);
        assert!(t.regressed && t.requires_human_action);
        assert!(t.next_step_fa.contains("Do not open a second browser/tab"));

        let login = classify_page("arena", &signals("https://arena.ai/login", ""));
        let t = state_transition(Some(PageState::SecurityVerification), &login);
        assert!(t.next_step_fa.contains("sign-in is next"));
        let steady = state_transition(Some(PageState::LoginRequired), &login);
        assert!(!steady.changed);
        assert!(steady.next_step_en.contains("same tab"));

        assert_eq!(PageState::Captcha.code(), "captcha");
        assert!(PageState::LoginRequired.is_blocking());
        assert!(!PageState::Unknown.is_blocking());
        // Poll policy: ready/off-site stop, walls slow, unknown faster, bounded.
        assert_eq!(next_poll_delay(PageState::Ready, 0), None);
        assert_eq!(next_poll_delay(PageState::OffSite, 0), None);
        assert!(next_poll_delay(PageState::Captcha, 0) > next_poll_delay(PageState::Unknown, 0));
        assert_eq!(next_poll_delay(PageState::Captcha, 40), None);
        assert!(next_poll_delay(PageState::Unknown, 39).is_some());
    }

    #[test]
    fn connect_recovers_when_tab_vanishes_between_list_and_activate() {
        // First list shows the remembered tab, activation fails (it
        // vanished), second list shows its replacement in the SAME
        // browser: connect must rebind, never create, never relaunch.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let lists = Arc::new(AtomicUsize::new(0));
        let news = Arc::new(AtomicUsize::new(0));
        let (lists2, news2) = (lists.clone(), news.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = request.split_whitespace().nth(1).unwrap_or("").to_string();
                let (status, body) = if path.starts_with("/json/version") {
                    (200, r#"{"Browser":"Chrome/140.0.0.0"}"#.to_string())
                } else if path.starts_with("/json/list") {
                    let nth = lists2.fetch_add(1, Ordering::SeqCst);
                    let tabs = if nth == 0 {
                        vec![tab("old", "https://duck.ai/")]
                    } else {
                        vec![tab("new", "https://duck.ai/")]
                    };
                    (200, serde_json::to_string(&tabs).unwrap())
                } else if path.starts_with("/json/new") {
                    news2.fetch_add(1, Ordering::SeqCst);
                    (200, serde_json::to_string(&tab("created", "https://duck.ai/")).unwrap())
                } else if path.starts_with("/json/activate/old") {
                    (404, "no such target".to_string())
                } else {
                    (200, "Target activated".to_string())
                };
                let resp = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        let dir = temp_dir("vanish");
        let mut config = OneBrowserConfig::default_for(&dir);
        config.debug_port = port;
        config.browser_executable = Some(PathBuf::from("/nonexistent/chrome-xyz"));
        let mut browser = OneBrowser::new(config).unwrap();
        let outcome = browser.connect_site("duckai").unwrap();
        assert_eq!(outcome.tab.id, "new");
        assert!(outcome.reused_existing_tab);
        assert!(!browser.launched_by_us());
        assert_eq!(news.load(Ordering::SeqCst), 0, "no duplicate tab created");
        assert_eq!(browser.registry().known_target_id("duckai"), Some("new"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod wave11_tests {
    use super::*;

    fn tab(id: &str, url: &str) -> TabTarget {
        TabTarget {
            id: id.to_string(),
            kind: "page".to_string(),
            title: String::new(),
            url: url.to_string(),
            web_socket_debugger_url: Some("ws://127.0.0.1:9222/devtools/page/x".to_string()),
        }
    }
    fn signals(url: &str, text: &str) -> PageSignals {
        PageSignals {
            url: url.to_string(),
            visible_text: text.to_string(),
            composer_visible: Some(true),
            ..Default::default()
        }
    }

    #[test]
    fn wave11_site_match_requires_real_https_surface() {
        assert!(tab_matches_site("https://duck.ai/", "duckai"));
        assert!(tab_matches_site("https://duck.ai./chat", "duckai"));
        assert!(tab_matches_site("https://app.duck.ai/chat", "duckai"));
        for bad in [
            "http://duck.ai/",
            "ftp://duck.ai/",
            "https://user@duck.ai/",
            "https://duck.ai:8443/",
            "https://duck.ai.evil.com/",
            "https://evilduck.ai/",
            "javascript://duck.ai/%0aalert(1)",
        ] {
            assert!(!tab_matches_site(bad, "duckai"), "{bad}");
        }
    }

    #[test]
    fn wave11_downgraded_remembered_tab_recovers_in_same_browser() {
        // Remembered tab downgraded to http; a live https tab in the
        // same browser is rebound, never a second browser.
        let tabs = vec![
            tab("old", "http://gemmaai.online/chat"),
            tab("live", "https://gemmaai.online/chat"),
        ];
        let detail = plan_tab_detailed(&tabs, "gemma", Some("old")).unwrap();
        match detail.plan {
            TabPlan::Reuse(t) => assert_eq!(t.id, "live"),
            other => panic!("expected reuse, got {other:?}"),
        }
        assert!(detail.stale_known_id);
        // No https tab: create the site's one https tab in the same
        // browser instead of typing into the http surface.
        let detail = plan_tab_detailed(&tabs[..1], "gemma", Some("old")).unwrap();
        assert!(matches!(detail.plan, TabPlan::Create { .. }));
        // A remembered sign-in tab is still preserved, never rebound.
        let tabs = vec![
            tab("login", "https://accounts.google.com/signin"),
            tab("live", "https://gemmaai.online/chat"),
        ];
        let detail = plan_tab_detailed(&tabs, "gemma", Some("login")).unwrap();
        match detail.plan {
            TabPlan::Reuse(t) => assert_eq!(t.id, "login"),
            other => panic!("expected login tab preserved, got {other:?}"),
        }
    }

    #[test]
    fn wave11_url_gate_markers_match_path_segments_only() {
        for url in [
            "https://arena.ai/authors",
            "https://arena.ai/verify-email",
            "https://arena.ai/chat?next=/login",
            "https://arena.ai/chat#challenge",
        ] {
            assert_eq!(classify_page("arena", &signals(url, "")).state, PageState::Ready, "{url}");
        }
        for (url, state) in [
            ("https://arena.ai/login", PageState::LoginRequired),
            ("https://arena.ai/auth/callback", PageState::LoginRequired),
            ("https://arena.ai/cdn-cgi/challenge", PageState::SecurityVerification),
            ("http://arena.ai/", PageState::OffSite),
        ] {
            assert_eq!(classify_page("arena", &signals(url, "")).state, state, "{url}");
        }
    }

    #[test]
    fn wave11_tab_list_flood_and_duplicates_refused() {
        let dup = r#"[{"id":"a","type":"page","url":"https://duck.ai/"},{"id":"a","type":"page","url":"https://duck.ai/"}]"#;
        assert!(parse_tab_list(dup).is_err());
        let flood: Vec<TabTarget> =
            (0..600).map(|i| tab(&format!("t{i}"), "https://duck.ai/")).collect();
        assert!(parse_tab_list(&serde_json::to_string(&flood).unwrap()).is_err());
        let ok = parse_tab_list(
            r#"[{"id":"a","type":"page","url":"https://duck.ai/","webSocketDebuggerUrl":"ws://127.0.0.1:9222/devtools/page/a"}]"#,
        )
        .unwrap();
        assert_eq!(ok.len(), 1);
    }

    #[test]
    fn wave11_classify_bounds_untrusted_text() {
        let mut s = signals("https://arena.ai/", &"x".repeat(1_000_000));
        s.title = "t".repeat(100_000);
        let a = classify_page("arena", &s);
        assert_eq!(a.state, PageState::Ready);
        assert!(a.title.chars().count() <= 300);
    }

    #[test]
    fn wave13_structural_banner_bound_and_hidden_captcha_frame() {
        // Short structural quota text gates beside a composer;
        // long panel text quoting the same phrase does not.
        let mut s = signals("https://arena.ai/", "");
        s.error_text = Some("Quota exceeded for guests today.".into());
        assert_eq!(classify_page("arena", &s).state, PageState::QuotaExhausted);
        s.error_text = Some(format!("quota exceeded {}", "x".repeat(300)));
        assert_eq!(classify_page("arena", &s).state, PageState::Ready);
        // The signal reader only counts a visible CAPTCHA frame.
        let expr = page_signals_expr();
        assert!(expr.contains("visible(f)&&"), "{expr}");
    }

    #[test]
    fn wave13_reconcile_never_steals_another_sites_live_tab() {
        // arena's remembered tab is gone; duckai's live remembered
        // tab currently sits on arena's host (sign-in navigation).
        // arena must report stale, not rebind onto duckai's tab and
        // get duckai's record dropped as a duplicate.
        let mut registry = TabRegistry::new(Path::new("/p"), 9222);
        registry.record_tab("arena", &tab("gone", "https://arena.ai/"), 10);
        registry.record_tab("duckai", &tab("t1", "https://duck.ai/"), 10);
        let live = vec![tab("t1", "https://arena.ai/login")];
        let report = registry.reconcile(&live, 100);
        assert_eq!(report.refreshed, ["duckai"], "{report:?}");
        assert_eq!(report.stale, ["arena"], "{report:?}");
        assert!(report.rebound.is_empty() && report.dropped_records.is_empty());
        assert_eq!(registry.known_target_id("duckai"), Some("t1"));
        assert_eq!(registry.known_target_id("arena"), Some("gone"));
    }

    #[test]
    fn wave13_registry_validation_and_quarantine_collision() {
        // Hand-edited credentials / junk origin / control target id
        // refuse instead of persisting further.
        for bad in [
            r#"{"version":1,"profile_dir":"/p","debug_port":9222,"tabs":{"duckai":{"target_id":"t","url":"https://user:secret@duck.ai/","origin":"https://duck.ai","last_seen_unix":1}}}"#,
            r#"{"version":1,"profile_dir":"/p","debug_port":9222,"tabs":{"duckai":{"target_id":"t","url":"https://duck.ai/","origin":"https://user@duck.ai","last_seen_unix":1}}}"#,
            "{\"version\":1,\"profile_dir\":\"/p\",\"debug_port\":9222,\"tabs\":{\"duckai\":{\"target_id\":\"t\\n1\",\"url\":\"https://duck.ai/\",\"origin\":\"https://duck.ai\",\"last_seen_unix\":1}}}",
        ] {
            assert!(TabRegistry::from_json(bad).is_err(), "{bad}");
        }
        // A recorded tab round-trips through validation.
        let mut registry = TabRegistry::new(Path::new("/p"), 9222);
        registry.record_tab("duckai", &tab("t1", "HTTPS://DUCK.AI/chat?x=1"), 10);
        assert!(registry.validate().is_ok(), "{registry:?}");
        // Two corrupt files in the same second keep both quarantines.
        let dir = std::env::temp_dir().join(format!(
            "unified-one-browser-{}-quarantine-collision", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let profile = dir.join("profile");
        let state = dir.join("tabs.json");
        std::fs::write(&state, "{first").unwrap();
        let first = TabRegistry::load_or_recover(&state, &profile, 9222).unwrap()
            .quarantined_corrupt_file.unwrap();
        std::fs::write(&state, "{second").unwrap();
        let second = TabRegistry::load_or_recover(&state, &profile, 9222).unwrap()
            .quarantined_corrupt_file.unwrap();
        assert_ne!(first, second);
        assert_eq!(std::fs::read_to_string(&first).unwrap(), "{first");
        assert_eq!(std::fs::read_to_string(&second).unwrap(), "{second");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod wave15_tests {
    use super::*;

    fn tab(id: &str, url: &str, ws: Option<&str>) -> TabTarget {
        TabTarget {
            id: id.into(),
            kind: "page".into(),
            title: String::new(),
            url: url.into(),
            web_socket_debugger_url: ws.map(str::to_string),
        }
    }

    #[test]
    fn wave15_scheme_case_and_drivable_tab_pick() {
        // Mixed-case scheme is the same https surface: reuse the
        // one tab instead of creating a duplicate.
        assert!(tab_matches_site("Https://duck.ai/", "duckai"));
        assert!(tab_matches_site("HTTPS://DUCK.AI:443/", "duckai"));
        assert!(!tab_matches_site("Https://duck.ai.evil.com/", "duckai"));
        assert!(!tab_matches_site("http://duck.ai/", "duckai"));
        // Drivable exact-host tab wins over a later undrivable
        // duplicate; duplicates are left untouched by planning.
        let tabs = vec![
            tab("drivable", "https://duck.ai/", Some("ws://127.0.0.1:9222/devtools/page/a")),
            tab("undrivable", "https://duck.ai/", None),
        ];
        assert_eq!(pick_site_tab(&tabs, "duckai").map(|t| t.id.as_str()),
            Some("drivable"));
        // Tab list rejects an over-long / smuggled websocket URL.
        let bad = format!(
            r#"[{{"id":"t1","type":"page","url":"https://duck.ai/","webSocketDebuggerUrl":"ws://127.0.0.1/{}"}}]"#,
            "x".repeat(3000)
        );
        assert!(parse_tab_list(&bad).is_err());
        let smuggled = "[{\"id\":\"t1\",\"type\":\"page\",\"url\":\"https://duck.ai/\",\"webSocketDebuggerUrl\":\"ws://127.0.0.1/x\\r\\nInjected: 1\"}]";
        assert!(parse_tab_list(smuggled).is_err());
    }
}

#[cfg(test)]
mod wave16_tests {
    use super::*;

    #[test]
    fn wave16_tab_authority_strict_and_sanitize_bounded() {
        assert!(tab_matches_site("https://duck.ai/", "duckai"));
        assert!(tab_matches_site("https://duck.ai:443/chat", "duckai"));
        assert!(tab_matches_site("https://app.duck.ai/chat", "duckai"));
        for bad in [
            "https://duck.ai:443:443/",
            "https://duck.ai:8443/",
            "https://duck.ai /",
            "https://duck.ai\\@evil.example/",
            "https://user@duck.ai/",
            "https://duck..ai/",
            "https://-duck.ai/",
            "https://duck_ai.example/",
            "http://duck.ai/",
        ] {
            assert!(!tab_matches_site(bad, "duckai"), "{bad}");
        }
        let dirty = sanitize_url("https://user:pass@duck.ai/chat?token=secret#x");
        assert_eq!(dirty, "https://duck.ai/chat");
        assert!(!sanitize_url("https://duck.ai/a\r\nInjected: x").contains('\n'));
        assert!(sanitize_url(&format!("https://duck.ai/{}", "a".repeat(5000))).len() <= 2048);
    }

    #[test]
    fn wave16_browser_identity_and_create_url_restricted() {
        assert!(parse_browser_version(r#"{"Browser":"Chrome/126.0"}"#).is_ok());
        assert!(parse_browser_version(r#"{"Browser":"HeadlessChrome/126.0"}"#).is_ok());
        assert!(parse_browser_version(r#"{"Browser":"Edg/126.0"}"#).is_ok());
        for bad in [
            r#"{"Browser":"NotChromeEvil/1.0"}"#,
            r#"{"Browser":"x chrome y"}"#,
            r#"{"Browser":"Chrome/126","webSocketDebuggerUrl":"ws://evil.example/devtools"}"#,
        ] {
            assert!(parse_browser_version(bad).is_err(), "{bad}");
        }
        // Only reviewed site URLs may be created as tabs; this
        // refuses before any network contact.
        for bad in ["javascript:alert(1)", "file:///etc/passwd", "https://evil.example/"] {
            let err = create_tab(9, bad).unwrap_err();
            assert!(err.contains("not a reviewed site URL"), "{bad}: {err}");
        }
    }
}
