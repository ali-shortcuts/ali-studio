//! Website account slots (MaxRouter accounts 1-5 role), native Rust.
//!
//! Each registered site may hold up to [`MAX_ACCOUNTS_PER_SITE`] account
//! slots. Every slot gets its own isolated browser profile directory, so
//! cookies and sign-in state for one account can never leak into another
//! account or another site. Slots can be enabled/disabled, and at most one
//! enabled slot per site is the active selection.
//!
//! The store persists as JSON (labels and selection only — never cookie
//! values or credentials). Cookie import is validation-only here: imported
//! cookies must belong to the target site itself, and Google cookies are
//! always rejected, so a Google sign-in session can never be transplanted
//! into a website profile through this path. Anything unrecognised fails
//! closed with an error instead of being silently dropped or accepted.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Hard cap on account slots per site (accounts 1-5).
pub const MAX_ACCOUNTS_PER_SITE: usize = 5;
/// Current on-disk JSON schema version.
pub const ACCOUNT_STORE_VERSION: u32 = 1;
/// Upper bound on cookies accepted in one import batch.
pub const MAX_COOKIES_PER_IMPORT: usize = 200;
const MAX_LABEL_CHARS: usize = 64;
const MAX_COOKIE_NAME_CHARS: usize = 128;
const MAX_COOKIE_VALUE_CHARS: usize = 8192;

/// One account slot on one site. `slot` is always in `1..=5`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountSlot {
    pub slot: u8,
    pub label: String,
    pub enabled: bool,
}

/// All account slots for one site plus the active selection.
/// Invariant: `active_slot`, when set, names an existing enabled slot.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteAccounts {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_slot: Option<u8>,
    #[serde(default)]
    pub slots: Vec<AccountSlot>,
}

impl SiteAccounts {
    fn get(&self, slot: u8) -> Option<&AccountSlot> {
        self.slots.iter().find(|a| a.slot == slot)
    }

    fn lowest_enabled(&self) -> Option<u8> {
        self.slots.iter().filter(|a| a.enabled).map(|a| a.slot).min()
    }
}

/// The whole account store: site id -> that site's slots.
/// Serializes deterministically (BTreeMap key order, slots sorted by number).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountStore {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub sites: BTreeMap<String, SiteAccounts>,
}

fn default_version() -> u32 {
    ACCOUNT_STORE_VERSION
}

impl Default for AccountStore {
    fn default() -> Self {
        Self { version: ACCOUNT_STORE_VERSION, sites: BTreeMap::new() }
    }
}

/// Host part of a registered site's URL (e.g. `chat.deepseek.com`).
fn site_host(site_id: &str) -> Result<String, String> {
    let site = crate::sites()
        .into_iter()
        .find(|s| s.id == site_id)
        .ok_or_else(|| format!("unknown site: {site_id}"))?;
    let rest = site.url.strip_prefix("https://").unwrap_or(site.url);
    let host = rest.split('/').next().unwrap_or("");
    if host.is_empty() {
        return Err(format!("site {site_id} has no host in its URL"));
    }
    Ok(host.to_ascii_lowercase())
}

fn validate_site_id(site_id: &str) -> Result<(), String> {
    site_host(site_id).map(|_| ())
}

fn validate_slot_number(slot: u8) -> Result<(), String> {
    if (1..=MAX_ACCOUNTS_PER_SITE as u8).contains(&slot) {
        Ok(())
    } else {
        Err(format!(
            "account slot must be 1..={MAX_ACCOUNTS_PER_SITE}, got {slot}"
        ))
    }
}

fn clean_label(label: &str) -> Result<String, String> {
    let label = label.trim();
    if label.is_empty() {
        return Err("account label must not be empty".into());
    }
    if label.chars().count() > MAX_LABEL_CHARS {
        return Err(format!("account label exceeds {MAX_LABEL_CHARS} characters"));
    }
    if label.chars().any(|c| c.is_control()) {
        return Err("account label must not contain control characters".into());
    }
    Ok(label.to_string())
}

/// Isolated profile directory for one account slot:
/// `<base>/website-profiles/<site_id>/account-<slot>`.
///
/// `site_id` must be a registered site and `slot` must be in `1..=5`, so no
/// caller-supplied path segment can escape `base` (no `..`, no separators).
pub fn profile_dir_path(base: &Path, site_id: &str, slot: u8) -> Result<PathBuf, String> {
    validate_site_id(site_id)?;
    validate_slot_number(slot)?;
    if base.as_os_str().is_empty() {
        return Err("profile base directory must not be empty".into());
    }
    Ok(base
        .join("website-profiles")
        .join(site_id)
        .join(format!("account-{slot}")))
}

impl AccountStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add an account to a site, taking the lowest free slot number.
    /// The new slot is enabled; it becomes active if the site has no
    /// active selection yet. Fails when the site already has 5 accounts.
    pub fn add_account(&mut self, site_id: &str, label: &str) -> Result<u8, String> {
        validate_site_id(site_id)?;
        let label = clean_label(label)?;
        if let Some(existing) = self.sites.get(site_id) {
            if existing.slots.len() >= MAX_ACCOUNTS_PER_SITE {
                return Err(format!(
                    "site {site_id} already has the maximum of \
                     {MAX_ACCOUNTS_PER_SITE} accounts"
                ));
            }
            if existing
                .slots
                .iter()
                .any(|a| a.label.eq_ignore_ascii_case(&label))
            {
                return Err(format!(
                    "site {site_id} already has an account labelled {label:?}"
                ));
            }
        }
        let entry = self.sites.entry(site_id.to_string()).or_default();
        let slot = (1..=MAX_ACCOUNTS_PER_SITE as u8)
            .find(|n| entry.get(*n).is_none())
            .ok_or_else(|| format!("site {site_id} has no free account slot"))?;
        entry.slots.push(AccountSlot { slot, label, enabled: true });
        entry.slots.sort_by_key(|a| a.slot);
        if entry.active_slot.is_none() {
            entry.active_slot = Some(slot);
        }
        Ok(slot)
    }

    /// Remove an account slot. If it was active, the lowest-numbered
    /// remaining enabled slot becomes active (or none, if there is none).
    pub fn remove_account(&mut self, site_id: &str, slot: u8) -> Result<AccountSlot, String> {
        validate_site_id(site_id)?;
        validate_slot_number(slot)?;
        let removed = {
            let entry = self
                .sites
                .get_mut(site_id)
                .ok_or_else(|| format!("site {site_id} has no accounts"))?;
            let pos = entry
                .slots
                .iter()
                .position(|a| a.slot == slot)
                .ok_or_else(|| format!("site {site_id} has no account in slot {slot}"))?;
            let removed = entry.slots.remove(pos);
            if entry.active_slot == Some(slot) {
                entry.active_slot = entry.lowest_enabled();
            }
            removed
        };
        if self.sites.get(site_id).is_some_and(|e| e.slots.is_empty()) {
            self.sites.remove(site_id);
        }
        Ok(removed)
    }

    /// Rename an account slot's label.
    pub fn rename_account(&mut self, site_id: &str, slot: u8, label: &str) -> Result<(), String> {
        validate_site_id(site_id)?;
        validate_slot_number(slot)?;
        let label = clean_label(label)?;
        let entry = self
            .sites
            .get_mut(site_id)
            .ok_or_else(|| format!("site {site_id} has no accounts"))?;
        if entry
            .slots
            .iter()
            .any(|a| a.slot != slot && a.label.eq_ignore_ascii_case(&label))
        {
            return Err(format!(
                "site {site_id} already has an account labelled {label:?}"
            ));
        }
        let account = entry
            .slots
            .iter_mut()
            .find(|a| a.slot == slot)
            .ok_or_else(|| format!("site {site_id} has no account in slot {slot}"))?;
        account.label = label;
        Ok(())
    }

    /// Enable or disable a slot. Disabling the active slot moves the
    /// active selection to the lowest-numbered remaining enabled slot
    /// (or clears it). Enabling a slot while nothing is active makes it
    /// the active selection.
    pub fn set_enabled(&mut self, site_id: &str, slot: u8, enabled: bool) -> Result<(), String> {
        validate_site_id(site_id)?;
        validate_slot_number(slot)?;
        let entry = self
            .sites
            .get_mut(site_id)
            .ok_or_else(|| format!("site {site_id} has no accounts"))?;
        {
            let account = entry
                .slots
                .iter_mut()
                .find(|a| a.slot == slot)
                .ok_or_else(|| format!("site {site_id} has no account in slot {slot}"))?;
            account.enabled = enabled;
        }
        if enabled && entry.active_slot.is_none() {
            entry.active_slot = Some(slot);
        }
        if !enabled && entry.active_slot == Some(slot) {
            entry.active_slot = entry.lowest_enabled();
        }
        Ok(())
    }

    pub fn enable_account(&mut self, site_id: &str, slot: u8) -> Result<(), String> {
        self.set_enabled(site_id, slot, true)
    }

    pub fn disable_account(&mut self, site_id: &str, slot: u8) -> Result<(), String> {
        self.set_enabled(site_id, slot, false)
    }

    /// Make an existing enabled slot the active selection for its site.
    /// A disabled slot can never be active.
    pub fn set_active(&mut self, site_id: &str, slot: u8) -> Result<(), String> {
        validate_site_id(site_id)?;
        validate_slot_number(slot)?;
        let entry = self
            .sites
            .get_mut(site_id)
            .ok_or_else(|| format!("site {site_id} has no accounts"))?;
        let account = entry
            .get(slot)
            .ok_or_else(|| format!("site {site_id} has no account in slot {slot}"))?;
        if !account.enabled {
            return Err(format!(
                "ACCOUNT_DISABLED: site {site_id} slot {slot} is disabled and \
                 cannot be the active account"
            ));
        }
        entry.active_slot = Some(slot);
        Ok(())
    }

    /// All slots for a site, sorted by slot number (empty if none yet).
    pub fn accounts(&self, site_id: &str) -> Result<&[AccountSlot], String> {
        validate_site_id(site_id)?;
        Ok(self
            .sites
            .get(site_id)
            .map(|e| e.slots.as_slice())
            .unwrap_or(&[]))
    }

    /// One slot by number, if it exists.
    pub fn account(&self, site_id: &str, slot: u8) -> Result<Option<&AccountSlot>, String> {
        validate_site_id(site_id)?;
        validate_slot_number(slot)?;
        Ok(self.sites.get(site_id).and_then(|e| e.get(slot)))
    }

    /// The active (selected, enabled) account for a site, if any.
    pub fn active_account(&self, site_id: &str) -> Result<Option<&AccountSlot>, String> {
        validate_site_id(site_id)?;
        Ok(self.sites.get(site_id).and_then(|e| {
            e.active_slot
                .and_then(|slot| e.get(slot))
                .filter(|a| a.enabled)
        }))
    }

    /// Isolated profile directory for an existing slot (enabled or not —
    /// a disabled account keeps its profile, it just cannot be used).
    pub fn profile_dir(&self, base: &Path, site_id: &str, slot: u8) -> Result<PathBuf, String> {
        if self.account(site_id, slot)?.is_none() {
            return Err(format!("site {site_id} has no account in slot {slot}"));
        }
        profile_dir_path(base, site_id, slot)
    }

    /// Profile directory of the site's active account.
    pub fn active_profile_dir(&self, base: &Path, site_id: &str) -> Result<PathBuf, String> {
        let active = self
            .active_account(site_id)?
            .ok_or_else(|| format!("NO_ACTIVE_ACCOUNT: site {site_id} has no active account"))?;
        profile_dir_path(base, site_id, active.slot)
    }

    /// Create (if needed) and return the isolated profile directory for a
    /// slot, ready to hand to the browser as its user-data directory.
    pub fn ensure_profile_dir(
        &self,
        base: &Path,
        site_id: &str,
        slot: u8,
    ) -> Result<PathBuf, String> {
        let dir = self.profile_dir(base, site_id, slot)?;
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("create profile dir {}: {e}", dir.display()))?;
        Ok(dir)
    }

    /// Check every store invariant. Called on load and before saving, so
    /// a hand-edited or corrupted JSON file fails closed.
    pub fn validate(&self) -> Result<(), String> {
        if self.version != ACCOUNT_STORE_VERSION {
            return Err(format!(
                "unsupported account store version {} (expected {ACCOUNT_STORE_VERSION})",
                self.version
            ));
        }
        for (site_id, entry) in &self.sites {
            validate_site_id(site_id)
                .map_err(|e| format!("account store: {e}"))?;
            if entry.slots.len() > MAX_ACCOUNTS_PER_SITE {
                return Err(format!(
                    "site {site_id} has {} accounts; at most \
                     {MAX_ACCOUNTS_PER_SITE} are allowed",
                    entry.slots.len()
                ));
            }
            let mut seen_slots = BTreeSet::new();
            let mut seen_labels = BTreeSet::new();
            for account in &entry.slots {
                validate_slot_number(account.slot)
                    .map_err(|e| format!("site {site_id}: {e}"))?;
                if !seen_slots.insert(account.slot) {
                    return Err(format!(
                        "site {site_id} has duplicate account slot {}",
                        account.slot
                    ));
                }
                let label = clean_label(&account.label)
                    .map_err(|e| format!("site {site_id} slot {}: {e}", account.slot))?;
                if label != account.label {
                    return Err(format!(
                        "site {site_id} slot {}: label is not trimmed",
                        account.slot
                    ));
                }
                if !seen_labels.insert(label.to_ascii_lowercase()) {
                    return Err(format!(
                        "site {site_id} has duplicate account label {label:?}"
                    ));
                }
            }
            if let Some(active) = entry.active_slot {
                validate_slot_number(active)
                    .map_err(|e| format!("site {site_id}: {e}"))?;
                match entry.get(active) {
                    None => {
                        return Err(format!(
                            "site {site_id} active slot {active} does not exist"
                        ));
                    }
                    Some(account) if !account.enabled => {
                        return Err(format!(
                            "site {site_id} active slot {active} is disabled"
                        ));
                    }
                    Some(_) => {}
                }
            }
        }
        Ok(())
    }

    /// Serialize to pretty JSON (labels/selection only, no secrets).
    pub fn to_json(&self) -> Result<String, String> {
        self.validate()?;
        serde_json::to_string_pretty(self).map_err(|e| e.to_string())
    }

    /// Parse and validate a store from JSON. Slots are sorted by number
    /// and empty site entries are dropped.
    pub fn from_json(text: &str) -> Result<Self, String> {
        let mut store: AccountStore =
            serde_json::from_str(text).map_err(|e| format!("account store JSON: {e}"))?;
        for entry in store.sites.values_mut() {
            entry.slots.sort_by_key(|a| a.slot);
        }
        // Empty entries are dropped, but one carrying an active
        // slot is corrupt state and must fail validation below,
        // not vanish silently.
        store
            .sites
            .retain(|_, entry| !entry.slots.is_empty() || entry.active_slot.is_some());
        store.validate()?;
        Ok(store)
    }

    /// Persist atomically: write a sibling temp file, then rename over
    /// `path`, so a crash mid-write cannot corrupt the previous store.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let json = self.to_json()?;
        if path.file_name().is_none() {
            return Err(format!("account store path {} has no file name", path.display()));
        }
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("create {}: {e}", parent.display()))?;
            }
        }
        let tmp = PathBuf::from(format!("{}.tmp", path.display()));
        std::fs::write(&tmp, json)
            .map_err(|e| format!("write {}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("rename {} -> {}: {e}", tmp.display(), path.display())
        })
    }

    /// Load a store from `path`. A missing or invalid file is an error.
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("read {}: {e}", path.display()))?;
        Self::from_json(&text)
    }

    /// Load a store from `path`, or start empty if the file does not
    /// exist yet. An existing but invalid file is still an error.
    pub fn load_or_default(path: &Path) -> Result<Self, String> {
        if path.exists() {
            Self::load(path)
        } else {
            Ok(Self::default())
        }
    }

    /// Validate a cookie import destined for one specific account slot.
    /// The slot must exist and be enabled; the cookies themselves must
    /// pass [`validate_cookie_import`] for the site.
    pub fn validate_cookie_import_for_account(
        &self,
        site_id: &str,
        slot: u8,
        cookies: &[ImportedCookie],
    ) -> Result<Vec<ImportedCookie>, String> {
        let account = self
            .account(site_id, slot)?
            .ok_or_else(|| format!("site {site_id} has no account in slot {slot}"))?;
        if !account.enabled {
            return Err(format!(
                "ACCOUNT_DISABLED: site {site_id} slot {slot} is disabled; \
                 refusing cookie import"
            ));
        }
        validate_cookie_import(site_id, cookies)
    }
}

/// One cookie offered for import (browser cookie-export shape).
/// The value is a secret: `Debug` redacts it, and it is never persisted
/// in the account store.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct ImportedCookie {
    pub name: String,
    pub value: String,
    #[serde(alias = "host")]
    pub domain: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default)]
    pub secure: bool,
    #[serde(default, alias = "httpOnly")]
    pub http_only: bool,
    /// Unix expiry seconds (accepts the `expirationDate`/`expires`
    /// spellings used by cookie-export tools, fractional allowed).
    #[serde(
        default,
        alias = "expirationDate",
        alias = "expires",
        skip_serializing_if = "Option::is_none"
    )]
    pub expires_unix: Option<f64>,
}

impl std::fmt::Debug for ImportedCookie {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImportedCookie")
            .field("name", &self.name)
            .field("value", &"<redacted>")
            .field("domain", &self.domain)
            .field("path", &self.path)
            .field("secure", &self.secure)
            .field("http_only", &self.http_only)
            .field("expires_unix", &self.expires_unix)
            .finish()
    }
}

/// Cookie names that belong to Google sign-in/session infrastructure.
/// Rejected on any domain, so renaming the domain cannot smuggle them in.
const GOOGLE_COOKIE_NAMES: &[&str] = &[
    "sid",
    "hsid",
    "ssid",
    "apisid",
    "sapisid",
    "lsid",
    "gaps",
    "__host-gaps",
    "__secure-1psid",
    "__secure-3psid",
    "__secure-1papisid",
    "__secure-3papisid",
    "__secure-1psidts",
    "__secure-3psidts",
    "__secure-1psidcc",
    "__secure-3psidcc",
    "__secure-enid",
    "nid",
    "1p_jar",
    "aec",
    "socs",
    "dv",
    "otz",
    "accountchooser",
];

/// Google-owned domains (and their subdomains) whose cookies are rejected.
const GOOGLE_COOKIE_DOMAINS: &[&str] = &[
    "google.com",
    "gstatic.com",
    "googleapis.com",
    "googleusercontent.com",
    "googlesyndication.com",
    "googletagmanager.com",
    "youtube.com",
    "youtu.be",
    "ytimg.com",
    "ggpht.com",
    "doubleclick.net",
];

fn is_google_cookie(name: &str, domain: &str) -> bool {
    if GOOGLE_COOKIE_NAMES.contains(&name.to_ascii_lowercase().as_str()) {
        return true;
    }
    // Any `google` DNS label (google.com, accounts.google.co.uk, ...)
    // or a known Google-owned domain / subdomain of one.
    if domain.split('.').any(|label| label == "google") {
        return true;
    }
    GOOGLE_COOKIE_DOMAINS
        .iter()
        .any(|d| domain == *d || domain.ends_with(&format!(".{d}")))
}

/// Normalize a cookie domain: lowercase, strip leading/trailing dots.
/// Rejects URLs, ports, paths, wildcards, and anything that is not a
/// plain multi-label DNS name (punycode expected for IDN).
fn normalize_domain(raw: &str) -> Result<String, String> {
    let domain = raw
        .trim()
        .to_ascii_lowercase()
        .trim_start_matches('.')
        .trim_end_matches('.')
        .to_string();
    if domain.is_empty() {
        return Err("cookie domain must not be empty".into());
    }
    if domain.contains("://")
        || domain.chars().any(|c| {
            c.is_control()
                || c.is_whitespace()
                || matches!(c, '/' | '\\' | '@' | ':' | '*' | '_' | '?' | '#')
        })
        || !domain.is_ascii()
    {
        return Err(format!("cookie domain {raw:?} is not a plain DNS name"));
    }
    let labels: Vec<&str> = domain.split('.').collect();
    if labels.len() < 2 {
        return Err(format!(
            "cookie domain {raw:?} must have at least two labels"
        ));
    }
    for label in &labels {
        if label.is_empty()
            || label.starts_with('-')
            || label.ends_with('-')
            || !label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            return Err(format!("cookie domain {raw:?} has an invalid label"));
        }
    }
    Ok(domain)
}

/// Does `domain` belong to the site whose host is `host`? True for the
/// host itself, a subdomain of the host, or the host's parent domain
/// when that parent still has at least two labels (e.g. `deepseek.com`
/// cookies for `chat.deepseek.com`). Suffix look-alikes such as
/// `evilduck.ai` or `duck.ai.evil.com` never match.
fn domain_belongs_to_site(domain: &str, host: &str) -> bool {
    domain == host
        || domain.ends_with(&format!(".{host}"))
        || (host.ends_with(&format!(".{domain}")) && domain.contains('.'))
}

fn validate_cookie_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.chars().count() > MAX_COOKIE_NAME_CHARS {
        return Err(format!(
            "cookie name must be 1..={MAX_COOKIE_NAME_CHARS} characters"
        ));
    }
    // RFC 6265 cookie-name is an RFC 7230 token.
    let ok = name.chars().all(|c| {
        c.is_ascii_alphanumeric()
            || matches!(
                c,
                '!' | '#'
                    | '$'
                    | '%'
                    | '&'
                    | '\''
                    | '*'
                    | '+'
                    | '-'
                    | '.'
                    | '^'
                    | '_'
                    | '`'
                    | '|'
                    | '~'
            )
    });
    if !ok {
        return Err(format!("cookie name {name:?} contains invalid characters"));
    }
    Ok(())
}

/// Validate a batch of cookies for import into a site's profile.
///
/// Own-site only: every cookie's domain must belong to the site (see
/// [`domain_belongs_to_site`]). Google cookies are rejected outright,
/// by name and by domain, before the own-site check. The batch is
/// all-or-nothing — one bad cookie rejects the whole import — and the
/// returned cookies are normalized (lowercase domain without leading
/// dot, path defaulted to `/`).
pub fn validate_cookie_import(
    site_id: &str,
    cookies: &[ImportedCookie],
) -> Result<Vec<ImportedCookie>, String> {
    let host = site_host(site_id)?;
    if cookies.is_empty() {
        return Err("cookie import is empty".into());
    }
    if cookies.len() > MAX_COOKIES_PER_IMPORT {
        return Err(format!(
            "cookie import has {} cookies; at most {MAX_COOKIES_PER_IMPORT} allowed",
            cookies.len()
        ));
    }
    let mut seen: BTreeSet<(String, String, String)> = BTreeSet::new();
    let mut normalized = Vec::with_capacity(cookies.len());
    for cookie in cookies {
        validate_cookie_name(&cookie.name)?;
        if cookie.value.is_empty()
            || cookie.value.chars().count() > MAX_COOKIE_VALUE_CHARS
            || cookie
                .value
                .chars()
                .any(|c| c.is_control() || c == ';' || c.is_whitespace())
        {
            return Err(format!(
                "cookie {:?} has an empty, oversized, or invalid value",
                cookie.name
            ));
        }
        let domain = normalize_domain(&cookie.domain)
            .map_err(|e| format!("cookie {:?}: {e}", cookie.name))?;
        if is_google_cookie(&cookie.name, &domain) {
            return Err(format!(
                "GOOGLE_COOKIE_REJECTED: cookie {:?} on {domain} is a Google \
                 cookie; Google cookies are never imported",
                cookie.name
            ));
        }
        if !domain_belongs_to_site(&domain, &host) {
            return Err(format!(
                "COOKIE_DOMAIN_MISMATCH: cookie {:?} belongs to {domain}, \
                 not to site {site_id} ({host}); only the site's own \
                 cookies may be imported",
                cookie.name
            ));
        }
        let path = cookie.path.clone().unwrap_or_else(|| "/".to_string());
        if !path.starts_with('/')
            || path.len() > 1024
            || path.chars().any(|c| c.is_control() || c.is_whitespace() || c == ';')
        {
            return Err(format!("cookie {:?} has an invalid path", cookie.name));
        }
        // Wave 12: every registered site is https-only, so an
        // imported cookie without Secure would also travel over
        // plain HTTP to any subdomain — refuse the downgrade.
        if !cookie.secure {
            return Err(format!(
                "cookie {:?} is not Secure; refusing to import a \
                 cookie that would leak over plain HTTP",
                cookie.name
            ));
        }
        // Expiry: export tools spell session cookies as -1/0 (treat
        // as session, not a batch failure); an already-expired
        // cookie would silently delete the live session cookie of
        // the same name on import, and absurd expiries overflow
        // downstream CDP timestamps — both refuse closed.
        let expires_unix = match cookie.expires_unix {
            Some(expires) if !expires.is_finite() => {
                return Err(format!("cookie {:?} has an invalid expiry", cookie.name));
            }
            Some(expires) if expires <= 0.0 => None,
            Some(expires) => {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs() as f64)
                    .unwrap_or(0.0);
                if expires <= now {
                    return Err(format!(
                        "cookie {:?} is already expired; importing it \
                         would delete the live cookie of that name",
                        cookie.name
                    ));
                }
                if expires > now + 400.0 * 86_400.0 {
                    return Err(format!(
                        "cookie {:?} expiry is over 400 days out \
                         (the browser cap); refusing an absurd expiry",
                        cookie.name
                    ));
                }
                Some(expires)
            }
            None => None,
        };
        let lower_name = cookie.name.to_ascii_lowercase();
        if lower_name.starts_with("__secure-") && !cookie.secure {
            return Err(format!(
                "cookie {:?} uses the __Secure- prefix but is not Secure",
                cookie.name
            ));
        }
        if lower_name.starts_with("__host-")
            && (!cookie.secure || path != "/" || domain != host)
        {
            return Err(format!(
                "cookie {:?} uses the __Host- prefix but is not a Secure, \
                 host-only, path=/ cookie for {host}",
                cookie.name
            ));
        }
        if !seen.insert((cookie.name.clone(), domain.clone(), path.clone())) {
            return Err(format!(
                "duplicate cookie {:?} for {domain}{path} in import",
                cookie.name
            ));
        }
        normalized.push(ImportedCookie {
            name: cookie.name.clone(),
            value: cookie.value.clone(),
            domain,
            path: Some(path),
            secure: cookie.secure,
            http_only: cookie.http_only,
            expires_unix,
        });
    }
    Ok(normalized)
}

/// Parse a cookie-export JSON document (a bare array of cookies, or an
/// object with a `cookies` array) and validate it for `site_id`.
pub fn parse_cookie_import_json(
    site_id: &str,
    text: &str,
) -> Result<Vec<ImportedCookie>, String> {
    // 200 cookies x 8 KiB values fit far inside 4 MiB; anything
    // larger is not a cookie export, refuse before parsing it.
    if text.len() > 4 * 1024 * 1024 {
        return Err("cookie import JSON is too large".into());
    }
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("cookie import JSON: {e}"))?;
    let cookies_value = if value.is_array() {
        value
    } else if let serde_json::Value::Object(mut map) = value {
        map.remove("cookies")
            .ok_or_else(|| "cookie import JSON object has no \"cookies\" array".to_string())?
    } else {
        return Err(
            "cookie import JSON must be an array or an object with \"cookies\"".into(),
        );
    };
    let cookies: Vec<ImportedCookie> =
        serde_json::from_value(cookies_value).map_err(|e| format!("cookie import JSON: {e}"))?;
    validate_cookie_import(site_id, &cookies)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cookie(name: &str, domain: &str) -> ImportedCookie {
        ImportedCookie {
            name: name.to_string(),
            value: "secret-value".to_string(),
            domain: domain.to_string(),
            path: None,
            secure: true,
            http_only: true,
            expires_unix: None,
        }
    }

    #[test]
    fn up_to_five_accounts_per_site() {
        let mut store = AccountStore::new();
        for i in 1..=5 {
            let slot = store.add_account("duckai", &format!("Account {i}")).unwrap();
            assert_eq!(slot, i);
        }
        let err = store.add_account("duckai", "Account 6").unwrap_err();
        assert!(err.contains("maximum of 5"), "{err}");
        // A different site has its own five slots.
        assert_eq!(store.add_account("gemma", "Account 1").unwrap(), 1);
        assert_eq!(store.accounts("duckai").unwrap().len(), 5);
    }

    #[test]
    fn freed_slot_is_reused_lowest_first() {
        let mut store = AccountStore::new();
        store.add_account("arena", "one").unwrap();
        store.add_account("arena", "two").unwrap();
        store.add_account("arena", "three").unwrap();
        store.remove_account("arena", 2).unwrap();
        assert_eq!(store.add_account("arena", "two again").unwrap(), 2);
    }

    #[test]
    fn unknown_site_and_duplicate_label_rejected() {
        let mut store = AccountStore::new();
        assert!(store.add_account("nope", "x").unwrap_err().contains("unknown site"));
        store.add_account("t3-chat", "Main").unwrap();
        assert!(store
            .add_account("t3-chat", "main")
            .unwrap_err()
            .contains("already has an account labelled"));
        assert!(store.add_account("t3-chat", "  ").is_err());
        assert!(store.accounts("nope").is_err());
    }

    #[test]
    fn active_selection_and_enable_disable() {
        let mut store = AccountStore::new();
        store.add_account("gemma", "first").unwrap();
        store.add_account("gemma", "second").unwrap();
        // First account added becomes active automatically.
        assert_eq!(store.active_account("gemma").unwrap().unwrap().slot, 1);
        store.set_active("gemma", 2).unwrap();
        assert_eq!(store.active_account("gemma").unwrap().unwrap().slot, 2);
        // Disabling the active slot falls back to the lowest enabled one.
        store.disable_account("gemma", 2).unwrap();
        assert_eq!(store.active_account("gemma").unwrap().unwrap().slot, 1);
        // A disabled slot cannot be made active.
        let err = store.set_active("gemma", 2).unwrap_err();
        assert!(err.contains("ACCOUNT_DISABLED"), "{err}");
        // Disabling everything clears the selection; re-enabling one
        // slot makes it active again.
        store.disable_account("gemma", 1).unwrap();
        assert!(store.active_account("gemma").unwrap().is_none());
        store.enable_account("gemma", 2).unwrap();
        assert_eq!(store.active_account("gemma").unwrap().unwrap().slot, 2);
    }

    #[test]
    fn removing_active_falls_back() {
        let mut store = AccountStore::new();
        store.add_account("infinall", "a").unwrap();
        store.add_account("infinall", "b").unwrap();
        store.add_account("infinall", "c").unwrap();
        store.set_active("infinall", 3).unwrap();
        store.remove_account("infinall", 3).unwrap();
        assert_eq!(store.active_account("infinall").unwrap().unwrap().slot, 1);
        assert!(store.remove_account("infinall", 3).is_err());
        assert!(store.remove_account("infinall", 9).is_err());
    }

    #[test]
    fn profile_dirs_are_isolated_per_site_and_slot() {
        let base = Path::new("/data/app");
        let a1 = profile_dir_path(base, "duckai", 1).unwrap();
        let a2 = profile_dir_path(base, "duckai", 2).unwrap();
        let b1 = profile_dir_path(base, "gemma", 1).unwrap();
        assert_ne!(a1, a2);
        assert_ne!(a1, b1);
        assert_eq!(
            a1,
            PathBuf::from("/data/app/website-profiles/duckai/account-1")
        );
        // No traversal or out-of-range slots.
        assert!(profile_dir_path(base, "../etc", 1).is_err());
        assert!(profile_dir_path(base, "duckai", 0).is_err());
        assert!(profile_dir_path(base, "duckai", 6).is_err());
        assert!(profile_dir_path(Path::new(""), "duckai", 1).is_err());
    }

    #[test]
    fn store_profile_dir_requires_existing_slot() {
        let mut store = AccountStore::new();
        let base = Path::new("/data/app");
        assert!(store.profile_dir(base, "duckai", 1).is_err());
        assert!(store.active_profile_dir(base, "duckai").is_err());
        store.add_account("duckai", "main").unwrap();
        assert_eq!(
            store.active_profile_dir(base, "duckai").unwrap(),
            PathBuf::from("/data/app/website-profiles/duckai/account-1")
        );
    }

    #[test]
    fn json_round_trip_and_persistence() {
        let mut store = AccountStore::new();
        store.add_account("duckai", "main").unwrap();
        store.add_account("duckai", "backup").unwrap();
        store.set_active("duckai", 2).unwrap();
        store.disable_account("duckai", 1).unwrap();
        store.add_account("arena", "only").unwrap();

        let json = store.to_json().unwrap();
        assert_eq!(AccountStore::from_json(&json).unwrap(), store);

        let dir = std::env::temp_dir().join(format!(
            "unified-accounts-test-{}-persistence",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("nested").join("accounts.json");
        // Missing file loads as an empty store.
        assert_eq!(AccountStore::load_or_default(&path).unwrap(), AccountStore::new());
        store.save(&path).unwrap();
        assert_eq!(AccountStore::load(&path).unwrap(), store);
        assert_eq!(AccountStore::load_or_default(&path).unwrap(), store);
        // No temp file is left behind after the atomic rename.
        assert!(!PathBuf::from(format!("{}.tmp", path.display())).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_store_json_fails_closed() {
        // Active slot disabled.
        let bad = r#"{"version":1,"sites":{"duckai":{"active_slot":1,
            "slots":[{"slot":1,"label":"A","enabled":false}]}}}"#;
        assert!(AccountStore::from_json(bad).unwrap_err().contains("disabled"));
        // Unknown site.
        let bad = r#"{"version":1,"sites":{"nope":{"active_slot":1,
            "slots":[{"slot":1,"label":"A","enabled":true}]}}}"#;
        assert!(AccountStore::from_json(bad).unwrap_err().contains("unknown site"));
        // Unsupported version.
        assert!(AccountStore::from_json(r#"{"version":99,"sites":{}}"#).is_err());
        // More than five slots (constructed directly, bypassing add_account).
        let mut store = AccountStore::new();
        store.sites.insert(
            "duckai".to_string(),
            SiteAccounts {
                active_slot: Some(1),
                slots: (1..=6u8)
                    .map(|slot| AccountSlot {
                        slot,
                        label: format!("a{slot}"),
                        enabled: true,
                    })
                    .collect(),
            },
        );
        assert!(store.validate().unwrap_err().contains("at most 5"));
    }

    #[test]
    fn own_site_cookies_accepted_and_normalized() {
        let cookies = vec![
            cookie("session", ".duck.ai"),
            cookie("prefs", "APP.Duck.AI"),
        ];
        let ok = validate_cookie_import("duckai", &cookies).unwrap();
        assert_eq!(ok[0].domain, "duck.ai");
        assert_eq!(ok[0].path.as_deref(), Some("/"));
        assert_eq!(ok[1].domain, "app.duck.ai");
        // Parent-domain cookie for a subdomain site (chat.deepseek.com).
        let ok = validate_cookie_import(
            "deepseek",
            &[cookie("ds_session", ".deepseek.com")],
        )
        .unwrap();
        assert_eq!(ok[0].domain, "deepseek.com");
    }

    #[test]
    fn other_site_cookies_rejected() {
        for domain in [
            "gemmaai.online",    // another registered site (gemma)
            "evilduck.ai",       // suffix look-alike
            "duck.ai.evil.com",  // site as a subdomain of an attacker domain
            "example.com",       // unrelated
            "ai",                // bare TLD
            "https://duck.ai",   // URL, not a domain
            "duck.ai:443",       // port not allowed
        ] {
            let err = validate_cookie_import("duckai", &[cookie("session", domain)])
                .unwrap_err();
            assert!(
                err.contains("COOKIE_DOMAIN_MISMATCH") || err.contains("cookie"),
                "{domain}: {err}"
            );
        }
        // One bad cookie rejects the whole batch.
        let batch = vec![cookie("ok", "duck.ai"), cookie("bad", "gemmaai.online")];
        assert!(validate_cookie_import("duckai", &batch).is_err());
        assert!(validate_cookie_import("duckai", &[]).is_err());
        assert!(validate_cookie_import("nope", &[cookie("s", "duck.ai")]).is_err());
    }

    #[test]
    fn google_cookies_always_rejected() {
        for (name, domain) in [
            ("SID", "google.com"),
            ("session", "accounts.google.com"),
            ("session", "accounts.google.co.uk"),
            ("session", "www.gstatic.com"),
            ("__Secure-1PSID", "duck.ai"), // Google name on the site's own domain
            ("SAPISID", "duck.ai"),
        ] {
            let err = validate_cookie_import("duckai", &[cookie(name, domain)]).unwrap_err();
            assert!(err.contains("GOOGLE_COOKIE_REJECTED"), "{name}@{domain}: {err}");
        }
    }

    #[test]
    fn cookie_import_json_shapes_and_duplicates() {
        let expiry = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as f64
            + 30.0 * 86_400.0
            + 0.5;
        let text = format!(
            r#"[{{"name":"session","value":"abc","domain":".duck.ai",
            "path":"/","secure":true,"httpOnly":true,
            "expirationDate":{expiry}}}]"#
        );
        let ok = parse_cookie_import_json("duckai", &text).unwrap();
        assert_eq!(ok.len(), 1);
        assert!(ok[0].http_only);
        assert_eq!(ok[0].expires_unix, Some(expiry));

        let wrapped = r#"{"cookies":[{"name":"session","value":"abc",
            "domain":"duck.ai","secure":true}]}"#;
        assert_eq!(parse_cookie_import_json("duckai", wrapped).unwrap().len(), 1);
        assert!(parse_cookie_import_json("duckai", r#"{"nope":[]}"#).is_err());
        assert!(parse_cookie_import_json("duckai", "not json").is_err());

        let dup = vec![cookie("session", "duck.ai"), cookie("session", ".duck.ai")];
        assert!(validate_cookie_import("duckai", &dup)
            .unwrap_err()
            .contains("duplicate"));
    }

    #[test]
    fn cookie_import_requires_enabled_existing_account() {
        let mut store = AccountStore::new();
        let cookies = vec![cookie("session", "duck.ai")];
        assert!(store
            .validate_cookie_import_for_account("duckai", 1, &cookies)
            .is_err());
        store.add_account("duckai", "main").unwrap();
        assert!(store
            .validate_cookie_import_for_account("duckai", 1, &cookies)
            .is_ok());
        store.disable_account("duckai", 1).unwrap();
        let err = store
            .validate_cookie_import_for_account("duckai", 1, &cookies)
            .unwrap_err();
        assert!(err.contains("ACCOUNT_DISABLED"), "{err}");
    }

    #[test]
    fn cookie_value_never_in_debug_output() {
        let debug = format!("{:?}", cookie("session", "duck.ai"));
        assert!(!debug.contains("secret-value"), "{debug}");
        assert!(debug.contains("<redacted>"), "{debug}");
    }
}

// ---------------------------------------------------------------------
// Wave 4 lane 9: account slot state machine + quota/gate banner
// classification. Semantics mirror MaxRouter: the Gemma guest-quota
// banner is structural (exact text + Continue-with-Google action in a
// short container near the composer, `ui.mjs hasGemmaQuotaGate`), the
// signed-in limit shape is classified structurally and never claimed
// as observed wording, an unreadable gate is "unknown" (never clear),
// and quota/challenge/login blocks never switch accounts or retry
// automatically (`account-routing.mjs decideBlockedDispatch`).
// Nothing here creates accounts, signs in, or bypasses verification.
// ---------------------------------------------------------------------

/// Version of the persisted [`SlotStateMachine`] shape.
pub const SLOT_STATE_VERSION: u32 = 1;
/// Exact live-observed Gemma guest-quota banner (MaxRouter, 2026-12-20).
pub const GEMMA_GUEST_QUOTA_BANNER: &str =
    "Guest quota exceeded. Please sign in to continue.";
/// A quota banner container is short; longer text is a conversation
/// quoting the phrase, never a banner (MaxRouter bound).
pub const MAX_BANNER_CHARS: usize = 220;

/// Which quota gate a banner represents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum QuotaKind {
    /// Guest allowance exhausted; continuing needs manual sign-in.
    Guest,
    /// Signed-in usage/rate limit reached; wait for reset or upgrade
    /// manually. Structural shape only — wording unobserved live.
    Limit,
}

/// Result of classifying one banner observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum QuotaClassification {
    /// Proven clear: no structural quota banner.
    Clear,
    Guest,
    Limit,
    /// The gate could not be read (read failure / no composer anchor).
    /// Never conflated with clear: dispatch fails closed.
    Unknown,
}

impl QuotaClassification {
    pub fn kind(self) -> Option<QuotaKind> {
        match self {
            Self::Guest => Some(QuotaKind::Guest),
            Self::Limit => Some(QuotaKind::Limit),
            Self::Clear | Self::Unknown => None,
        }
    }
    pub fn is_blocking(self) -> bool {
        self != Self::Clear
    }
}

/// Structural evidence for one possible banner, gathered by the
/// browser layer. Text alone never classifies: geometry and the
/// action control are required, exactly as in MaxRouter, so a quoted
/// phrase in a chat message or a distant promo cannot block chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BannerEvidence {
    /// Visible text of the short container holding the action.
    pub text: String,
    /// Accessible names / visible labels of action controls inside it.
    pub action_labels: Vec<String>,
    /// At least one matching action is enabled (limit shape requires
    /// an enabled Upgrade/Sign-in action; MaxRouter skips disabled).
    #[serde(default = "default_true")]
    pub action_enabled: bool,
    /// Banner sits in the composer neighbourhood (above/overlapping).
    pub near_composer: bool,
    /// A visible composer anchor existed to measure geometry against.
    #[serde(default = "default_true")]
    pub composer_anchor_present: bool,
    /// The DOM read itself succeeded.
    #[serde(default = "default_true")]
    pub read_ok: bool,
    /// Container is inside a dialog/header/nav/aside (promo/dialog
    /// shapes never count as a limit banner).
    #[serde(default)]
    pub inside_dialog_or_nav: bool,
    /// Container also contains the composer (whole-panel shape).
    #[serde(default)]
    pub contains_composer: bool,
}

fn default_true() -> bool {
    true
}

impl BannerEvidence {
    pub fn new(text: impl Into<String>, action_labels: Vec<String>) -> Self {
        Self {
            text: text.into(),
            action_labels,
            action_enabled: true,
            near_composer: true,
            composer_anchor_present: true,
            read_ok: true,
            inside_dialog_or_nav: false,
            contains_composer: false,
        }
    }
}

fn normalize_banner_text(text: &str) -> String {
    // fa/ar letter variants, ZWNJ and curly quotes normalise to one
    // spelling so phrase matching covers both renderings. Wave 12:
    // zero-width/format/tag characters are stripped and fullwidth
    // lookalikes fold to ASCII, so a wall cannot evade the gate by
    // rendering "cap<ZWSP>tcha" or fullwidth "ｓｉｇｎ ｉｎ" — the
    // same spoofing fold model_display already applies to names.
    let mapped: String = text
        .chars()
        .filter_map(|c| match c {
            '\u{200b}' | '\u{200d}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2064}'
            | '\u{feff}'
            | '\u{00ad}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{e0020}'..='\u{e007f}'
            // Combining marks: "cap\u{301}tcha" is the same wall.
            | '\u{300}'..='\u{36f}'
            | '\u{20d0}'..='\u{20ff}' => None,
            '\u{ff01}'..='\u{ff5e}' => {
                char::from_u32(c as u32 - 0xfee0)
            }
            '\u{3000}' => Some(' '),
            '\u{64a}' => Some('\u{6cc}'),
            '\u{643}' => Some('\u{6a9}'),
            '\u{629}' => Some('\u{647}'),
            '\u{200c}' => Some(' '),
            '’' => Some('\''),
            other => Some(other),
        })
        .collect();
    mapped
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

/// Quota/usage-limit wording: a quota term and exceeded/reached
/// within a short token window (either order, MaxRouter regex shape),
/// or the Arena out-of-messages/credits shape.
fn has_limit_phrase(normalized: &str) -> bool {
    for phrase in [
        "out of messages",
        "out of free messages",
        "out of credits",
        "out of free credits",
        "limit reached",
        "reached your limit",
        "reached the limit",
        "exceeded your limit",
        "used all your free messages",
        "free messages exhausted",
        "credits exhausted",
        "insufficient credits",
        "limit will reset",
    ] {
        if normalized.contains(phrase) {
            return true;
        }
    }
    let tokens: Vec<&str> = normalized
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect();
    let term_at = |i: usize| -> bool {
        tokens[i] == "quota"
            || (matches!(tokens[i], "usage" | "daily" | "rate" | "message")
                && tokens.get(i + 1) == Some(&"limit"))
    };
    for i in 0..tokens.len() {
        if !term_at(i) {
            continue;
        }
        let lo = i.saturating_sub(6);
        let hi = (i + 10).min(tokens.len());
        if tokens[lo..hi]
            .iter()
            .any(|t| matches!(*t, "exceeded" | "reached"))
        {
            return true;
        }
    }
    false
}

/// Classify a possible quota banner for `site_id`.
///
/// Guest kind is Gemma-only and exact (live-observed banner plus a
/// Continue-with-Google action). Limit kind is the structural
/// signed-in shape. Unreadable evidence is [`QuotaClassification::Unknown`],
/// long/distant/quoted text is proven clear.
pub fn classify_quota_banner(
    site_id: &str,
    evidence: &BannerEvidence,
) -> Result<QuotaClassification, String> {
    validate_site_id(site_id)?;
    if !evidence.read_ok || !evidence.composer_anchor_present {
        return Ok(QuotaClassification::Unknown);
    }
    // Wave 12: a whole-panel container that contains the composer
    // can quote our own typed prompt, so it is never gate evidence
    // (the lib banner path already excluded it; the classifier now
    // enforces it for every caller).
    // Byte-length shortcut (wave 16): >220 chars is at most
    // 880 UTF-8 bytes, so a longer text is long without
    // counting a hostile megabyte first.
    if evidence.text.len() > MAX_BANNER_CHARS * 4
        || evidence.text.chars().count() > MAX_BANNER_CHARS
        || !evidence.near_composer
        || evidence.contains_composer
    {
        return Ok(QuotaClassification::Clear);
    }
    // Bounded action evidence: first 16 labels, each capped
    // before normalization (a label flood is not gate evidence).
    let actions: Vec<String> = evidence
        .action_labels
        .iter()
        .take(16)
        .map(|a| normalize_banner_text(&a.chars().take(200).collect::<String>()))
        .collect();
    let normalized_text = normalize_banner_text(&evidence.text);
    // "Quota not exceeded" is a clear state, not a wall — but the
    // negation suppresses only its own phrase: strip negated
    // phrases and judge any remaining limit wording on its own
    // ("quota not exceeded, but message limit reached" still walls).
    let mut quota_text = normalized_text.clone();
    for phrase in [
        "quota is not exceeded",
        "quota is not reached",
        "not exceeded",
        "not reached",
        "quota is not",
    ] {
        quota_text = quota_text.replace(phrase, " ");
    }
    let exact_guest_text = normalized_text
        .contains(&normalize_banner_text(GEMMA_GUEST_QUOTA_BANNER));
    // Action labels match by contained phrase, not only prefix:
    // "Please sign in" is the same control as "Sign in"; a disabled
    // action never counts. (English-only shipped product: no
    // Arabic-script label list is compiled in.)
    let limit_action = evidence.action_enabled
        && actions.iter().any(|a| {
            [
                "upgrade",
                "sign in",
                "log in",
                "login",
                "continue with google",
                "subscribe",
                "get more",
            ]
            .iter()
            .any(|phrase| a.contains(phrase))
        });
    if site_id == "gemma"
        && exact_guest_text
        && (actions.iter().any(|a| a.contains("continue with google")) || limit_action)
    {
        return Ok(QuotaClassification::Guest);
    }
    // The exact guest banner with a sign-in action instead of
    // Google is still a quota wall — it must never fall through to
    // Clear just because the shape drifted. (The reviewed exact
    // shape on a non-Gemma site stays Clear: guest kind is
    // Gemma-only and is not invented elsewhere.)
    let reviewed_guest_shape_elsewhere = exact_guest_text
        && site_id != "gemma"
        && actions.iter().any(|a| a.contains("continue with google"));
    if limit_action
        && !reviewed_guest_shape_elsewhere
        && !evidence.inside_dialog_or_nav
        && !evidence.contains_composer
        && has_limit_phrase(&quota_text)
    {
        return Ok(QuotaClassification::Limit);
    }
    Ok(QuotaClassification::Clear)
}

/// Combined gate classification for one banner observation.
/// Precedence: verification > quota > login (quota outranks the
/// login code it rides with, per MaxRouter's bug-monitor taxonomy).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GateClassification {
    Clear,
    VerificationNeeded,
    GuestQuota,
    LimitQuota,
    LoginRequired,
    /// Terms-of-service gate: explicit owner decision, manual entry.
    TermsGate,
    Unknown,
}

pub fn classify_gate_banner(
    site_id: &str,
    evidence: &BannerEvidence,
) -> Result<GateClassification, String> {
    validate_site_id(site_id)?;
    if !evidence.read_ok || !evidence.composer_anchor_present {
        return Ok(GateClassification::Unknown);
    }
    // Whole-panel containers quote our own prompt: never evidence.
    let short_near = evidence.text.len() <= MAX_BANNER_CHARS * 4
        && evidence.text.chars().count() <= MAX_BANNER_CHARS
        && evidence.near_composer
        && !evidence.contains_composer;
    if short_near {
        let text = normalize_banner_text(&evidence.text);
        // Wave 12: a negation suppresses only its own gate. Before,
        // any "not required" phrase cleared the whole banner, so
        // "No captcha required. Please sign in to continue" was
        // judged Clear and the prompt could be typed at a login wall.
        let verification_negated = [
            "no captcha",
            "captcha not required",
            "captcha-free",
            "captcha free",
            "verification not required",
            "no verification required",
            "no human verification",
        ]
        .iter()
        .any(|p| text.contains(p));
        // A "no captcha" claim suppresses only captcha-word
        // evidence, never an independent verification wall in the
        // same banner ("No captcha required. Security
        // verification in progress." still gates).
        let captcha_evidence = [
            "complete the captcha",
            "solve the captcha",
            "enter the captcha",
            "captcha",
            "hcaptcha",
            "recaptcha",
        ]
        .iter()
        .any(|p| text.contains(p));
        let other_verification = [
            "verify you are human",
            "verify you're human",
            "checking your browser",
            "security verification",
            "human verification",
            "verify your identity",
            "identity verification",
            "are you a robot",
            "verify you are not a robot",
            // Wave 20: Duck.ai live-observed challenge wording.
            "complete the following challenge",
            "made by a human",
            "select all squares",
            "bots use duckduckgo",
        ]
        .iter()
        .any(|p| text.contains(p))
            || (text.contains("cloudflare") && text.contains("verif"));
        let verification =
            other_verification || (captcha_evidence && !verification_negated);
        // An explicit instruction to solve a challenge outranks a
        // contradictory "no captcha" claim in the same banner.
        let strong_verification = [
            "verify you are human",
            "verify you're human",
            "complete the captcha",
            "solve the captcha",
            "enter the captcha",
            "checking your browser",
            "are you a robot",
            "complete the following challenge",
            "made by a human",
            "select all squares",
        ]
        .iter()
        .any(|p| text.contains(p));
        if strong_verification || verification {
            return Ok(GateClassification::VerificationNeeded);
        }
        if [
            "terms of service",
            "accept the terms",
            "agree to the terms",
        ]
        .iter()
        .any(|p| text.contains(p))
        {
            return Ok(GateClassification::TermsGate);
        }
    }
    match classify_quota_banner(site_id, evidence)? {
        QuotaClassification::Guest => return Ok(GateClassification::GuestQuota),
        QuotaClassification::Limit => return Ok(GateClassification::LimitQuota),
        QuotaClassification::Unknown => return Ok(GateClassification::Unknown),
        QuotaClassification::Clear => {}
    }
    if short_near {
        let text = normalize_banner_text(&evidence.text);
        let login_negated = [
            "no sign in required",
            "sign in not required",
            "no login required",
            "login not required",
            "not signed out",
            "not logged out",
            "never signed out",
        ]
        .iter()
        .any(|p| text.contains(p));
        let login = [
            "sign in to continue",
            "log in to continue",
            "please sign in",
            "please log in",
            "login required",
            "sign-in required",
            "sign in required",
            "session expired",
            "you have been signed out",
            "signed out",
            "logged out",
        ]
        .iter()
        .any(|p| text.contains(p));
        // An explicit instruction to sign in outranks a
        // contradictory "no login required" claim, exactly as a
        // solve instruction outranks "no captcha".
        let strong_login = [
            "please sign in",
            "please log in",
            "sign in to continue",
            "log in to continue",
            "session expired",
        ]
        .iter()
        .any(|p| text.contains(p));
        if strong_login || (login && !login_negated) {
            return Ok(GateClassification::LoginRequired);
        }
    }
    Ok(GateClassification::Clear)
}

/// Lifecycle state of one account slot. `Guest` and `Connected` are
/// the only dispatchable states; every other state is a terminal
/// stop for automation until a human handles it in the browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SlotState {
    Guest,
    Connected,
    QuotaExhausted,
    VerificationNeeded,
    LoginRequired,
    TermsGate,
}

impl SlotState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Guest => "guest",
            Self::Connected => "connected",
            Self::QuotaExhausted => "quota-exhausted",
            Self::VerificationNeeded => "verification-needed",
            Self::LoginRequired => "login-required",
            Self::TermsGate => "terms-gate",
        }
    }
    pub fn is_dispatchable(self) -> bool {
        matches!(self, Self::Guest | Self::Connected)
    }
}

/// One observed fact fed to the state machine. Observations are
/// evidence from the page/human, never actions the machine performs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotObservation {
    GuestSurface,
    SignedInSurface,
    SignedOut,
    LoginWall,
    SessionExpired,
    Quota(QuotaKind),
    /// Quota gate unreadable: blocks dispatch, changes no state.
    QuotaUnknown,
    /// Quota gate proven clear: clears only the uncertain block.
    QuotaClear,
    VerificationChallenge,
    /// Terms-of-service gate appeared; owner decision, manual entry.
    TermsGate,
    /// Human handled the Terms gate manually in the browser.
    HumanHandledTerms { resume: SlotState },
    /// Human completed verification; `resume` must match the state
    /// stored when the challenge appeared.
    HumanClearedVerification { resume: SlotState },
    /// Human handled quota (signed in / waited for reset / upgraded).
    HumanHandledQuota { resume: SlotState },
    /// Any attempt to solve verification automatically. Always refused.
    AutomatedVerificationSolve,
}

/// A completed transition (state may be unchanged for stays/blocks).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SlotTransition {
    pub from: SlotState,
    pub to: SlotState,
    pub changed: bool,
}

/// A blocked-dispatch decision. It names no target account and no
/// fallback model: continuing elsewhere is only the user's explicit
/// choice (MaxRouter `decideBlockedDispatch`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BlockedDecision {
    pub state: SlotState,
    pub code: String,
    pub automatic_retry: bool,
    pub account_switch: &'static str,
    pub requires_explicit_choice: bool,
    pub options: Vec<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum DispatchDecision {
    Allowed { state: SlotState },
    Blocked(BlockedDecision),
}

impl DispatchDecision {
    pub fn is_allowed(&self) -> bool {
        matches!(self, Self::Allowed { .. })
    }
}

/// Persistable slot state machine. Holds no credentials, cookies, or
/// account identity — only the lifecycle state and counters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotStateMachine {
    #[serde(default = "default_slot_state_version")]
    pub version: u32,
    pub state: SlotState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota_kind: Option<QuotaKind>,
    /// State to resume after human verification clearance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_state: Option<SlotState>,
    /// Quota gate unreadable: dispatch blocked until proven clear.
    #[serde(default)]
    pub uncertain_block: bool,
    #[serde(default)]
    pub transitions: u64,
    #[serde(default)]
    pub blocked_observations: u64,
}

fn default_slot_state_version() -> u32 {
    SLOT_STATE_VERSION
}

impl Default for SlotStateMachine {
    fn default() -> Self {
        Self {
            version: SLOT_STATE_VERSION,
            state: SlotState::Guest,
            quota_kind: None,
            resume_state: None,
            uncertain_block: false,
            transitions: 0,
            blocked_observations: 0,
        }
    }
}

impl SlotStateMachine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.version != SLOT_STATE_VERSION {
            return Err(format!(
                "unsupported slot state version {} (expected {SLOT_STATE_VERSION})",
                self.version
            ));
        }
        let quota_held = self.state == SlotState::QuotaExhausted
            || (self.state == SlotState::VerificationNeeded
                && self.resume_state == Some(SlotState::QuotaExhausted));
        if quota_held != self.quota_kind.is_some() {
            return Err("slot state: quota_kind inconsistent with state".into());
        }
        match self.state {
            SlotState::VerificationNeeded => match self.resume_state {
                Some(SlotState::Guest | SlotState::Connected | SlotState::QuotaExhausted) => {}
                _ => return Err("slot state: verification needs a valid resume state".into()),
            },
            _ if self.resume_state.is_some() => {
                return Err("slot state: resume_state only while verification-needed".into());
            }
            _ => {}
        }
        Ok(())
    }

    fn go(&mut self, from: SlotState, to: SlotState) -> SlotTransition {
        self.state = to;
        if from != to {
            self.transitions = self.transitions.saturating_add(1);
        }
        SlotTransition { from, to, changed: from != to }
    }

    fn illegal(&self, obs: &str) -> String {
        format!(
            "SLOT_STATE_ILLEGAL: observation {obs} is not valid from state {}; \
             state unchanged, dispatch stays fail-closed",
            self.state.as_str()
        )
    }

    /// Feed one observation. Illegal transitions fail closed: an
    /// error is returned and the machine is left exactly as it was.
    pub fn observe(&mut self, obs: SlotObservation) -> Result<SlotTransition, String> {
        self.validate()?;
        let from = self.state;
        match obs {
            SlotObservation::AutomatedVerificationSolve => Err(
                "VERIFICATION_BYPASS_FORBIDDEN: verification is completed by the \
                 human in the browser, never solved or bypassed automatically"
                    .into(),
            ),
            SlotObservation::QuotaUnknown => {
                self.uncertain_block = true;
                self.blocked_observations = self.blocked_observations.saturating_add(1);
                Ok(SlotTransition { from, to: from, changed: false })
            }
            SlotObservation::QuotaClear => {
                // Proven-clear clears uncertainty only; leaving
                // quota-exhausted still needs explicit human handling.
                self.uncertain_block = false;
                Ok(SlotTransition { from, to: from, changed: false })
            }
            SlotObservation::VerificationChallenge => match from {
                SlotState::VerificationNeeded => {
                    self.blocked_observations = self.blocked_observations.saturating_add(1);
                    Ok(SlotTransition { from, to: from, changed: false })
                }
                SlotState::Guest
                | SlotState::Connected
                | SlotState::LoginRequired
                | SlotState::TermsGate
                | SlotState::QuotaExhausted => {
                    self.resume_state = Some(if matches!(
                        from,
                        SlotState::LoginRequired | SlotState::TermsGate
                    ) {
                        SlotState::Guest
                    } else {
                        from
                    });
                    self.blocked_observations = self.blocked_observations.saturating_add(1);
                    Ok(self.go(from, SlotState::VerificationNeeded))
                }
            },
            SlotObservation::HumanClearedVerification { resume } => {
                if from != SlotState::VerificationNeeded {
                    return Err(self.illegal("human-cleared-verification"));
                }
                if self.resume_state != Some(resume) {
                    return Err(format!(
                        "SLOT_STATE_ILLEGAL: verification resume must be {}, got {}; \
                         state unchanged",
                        self.resume_state.map(|s| s.as_str()).unwrap_or("none"),
                        resume.as_str()
                    ));
                }
                self.resume_state = None;
                if resume != SlotState::QuotaExhausted {
                    self.quota_kind = None;
                }
                self.uncertain_block = false;
                Ok(self.go(from, resume))
            }
            SlotObservation::TermsGate => match from {
                SlotState::TermsGate => {
                    self.blocked_observations = self.blocked_observations.saturating_add(1);
                    Ok(SlotTransition { from, to: from, changed: false })
                }
                SlotState::VerificationNeeded => Err(self.illegal("terms-gate")),
                // Quota outranks the Terms gate it rides with; the
                // gate is re-observed after quota is handled.
                SlotState::QuotaExhausted => {
                    self.blocked_observations = self.blocked_observations.saturating_add(1);
                    Ok(SlotTransition { from, to: from, changed: false })
                }
                _ => {
                    self.blocked_observations = self.blocked_observations.saturating_add(1);
                    Ok(self.go(from, SlotState::TermsGate))
                }
            },
            SlotObservation::HumanHandledTerms { resume } => {
                if from != SlotState::TermsGate {
                    return Err(self.illegal("human-handled-terms"));
                }
                if !resume.is_dispatchable() {
                    return Err(self.illegal("human-handled-terms-resume"));
                }
                self.uncertain_block = false;
                Ok(self.go(from, resume))
            }
            SlotObservation::HumanHandledQuota { resume } => {
                if from != SlotState::QuotaExhausted {
                    return Err(self.illegal("human-handled-quota"));
                }
                if !resume.is_dispatchable() {
                    return Err(self.illegal("human-handled-quota-resume"));
                }
                self.quota_kind = None;
                self.uncertain_block = false;
                Ok(self.go(from, resume))
            }
            SlotObservation::Quota(kind) => match from {
                SlotState::VerificationNeeded => Err(self.illegal("quota")),
                SlotState::QuotaExhausted => {
                    // First kind wins; repeats never escalate or switch.
                    self.blocked_observations = self.blocked_observations.saturating_add(1);
                    Ok(SlotTransition { from, to: from, changed: false })
                }
                _ => {
                    self.quota_kind = Some(kind);
                    self.blocked_observations = self.blocked_observations.saturating_add(1);
                    Ok(self.go(from, SlotState::QuotaExhausted))
                }
            },
            SlotObservation::GuestSurface | SlotObservation::SignedOut => match from {
                SlotState::Guest | SlotState::Connected | SlotState::LoginRequired => {
                    self.uncertain_block = false;
                    Ok(self.go(from, SlotState::Guest))
                }
                _ => Err(self.illegal("guest-surface")),
            },
            SlotObservation::SignedInSurface => match from {
                SlotState::Guest | SlotState::Connected | SlotState::LoginRequired => {
                    self.uncertain_block = false;
                    Ok(self.go(from, SlotState::Connected))
                }
                // A signed-in surface alone never clears quota or
                // verification: explicit human handling is required.
                _ => Err(self.illegal("signed-in-surface")),
            },
            SlotObservation::LoginWall | SlotObservation::SessionExpired => match from {
                SlotState::Guest | SlotState::Connected | SlotState::LoginRequired => {
                    self.blocked_observations = self.blocked_observations.saturating_add(1);
                    Ok(self.go(from, SlotState::LoginRequired))
                }
                // Quota outranks the login wall it rides with.
                SlotState::QuotaExhausted => {
                    self.blocked_observations = self.blocked_observations.saturating_add(1);
                    Ok(SlotTransition { from, to: from, changed: false })
                }
                SlotState::VerificationNeeded => Err(self.illegal("login-wall")),
                // Terms gate stays until the owner decides; a login
                // wall behind it is re-observed afterwards.
                SlotState::TermsGate => {
                    self.blocked_observations = self.blocked_observations.saturating_add(1);
                    Ok(SlotTransition { from, to: from, changed: false })
                }
            },
        }
    }

    /// Classify a banner and feed the result into the machine.
    pub fn observe_banner(
        &mut self,
        site_id: &str,
        evidence: &BannerEvidence,
    ) -> Result<(GateClassification, SlotTransition), String> {
        let gate = classify_gate_banner(site_id, evidence)?;
        let obs = match gate {
            GateClassification::Clear => SlotObservation::QuotaClear,
            GateClassification::VerificationNeeded => SlotObservation::VerificationChallenge,
            GateClassification::GuestQuota => SlotObservation::Quota(QuotaKind::Guest),
            GateClassification::LimitQuota => SlotObservation::Quota(QuotaKind::Limit),
            GateClassification::LoginRequired => SlotObservation::LoginWall,
            GateClassification::TermsGate => SlotObservation::TermsGate,
            GateClassification::Unknown => SlotObservation::QuotaUnknown,
        };
        // A quota banner seen during verification keeps the
        // verification stop (the stricter human gate) instead of
        // erroring the whole observation away.
        if self.state == SlotState::VerificationNeeded
            && matches!(obs, SlotObservation::Quota(_))
        {
            self.blocked_observations = self.blocked_observations.saturating_add(1);
            let s = self.state;
            return Ok((gate, SlotTransition { from: s, to: s, changed: false }));
        }
        Ok((gate, self.observe(obs)?))
    }

    /// Dispatch decision for this slot alone (store enabled/exists
    /// checks live in [`AccountStore::dispatch_gate`]).
    pub fn dispatch_decision(&self) -> DispatchDecision {
        if self.state.is_dispatchable() && !self.uncertain_block {
            return DispatchDecision::Allowed { state: self.state };
        }
        let code = if self.uncertain_block && self.state.is_dispatchable() {
            "QUOTA_STATE_UNKNOWN"
        } else {
            match self.state {
                SlotState::QuotaExhausted => "QUOTA_EXHAUSTED",
                SlotState::VerificationNeeded => "VERIFICATION_REQUIRED",
                SlotState::LoginRequired => "LOGIN_REQUIRED",
                SlotState::TermsGate => "TERMS_GATE",
                SlotState::Guest | SlotState::Connected => "QUOTA_STATE_UNKNOWN",
            }
        };
        DispatchDecision::Blocked(BlockedDecision {
            state: self.state,
            code: code.to_string(),
            automatic_retry: false,
            account_switch: "never-automatic",
            requires_explicit_choice: true,
            options: vec![
                "wait",
                "handle-in-browser",
                "explicit-account-switch-with-checkpoint",
                "stop",
            ],
        })
    }

    pub fn to_json(&self) -> Result<String, String> {
        self.validate()?;
        serde_json::to_string_pretty(self).map_err(|e| e.to_string())
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        let machine: SlotStateMachine =
            serde_json::from_str(text).map_err(|e| format!("slot state JSON: {e}"))?;
        machine.validate()?;
        Ok(machine)
    }
}

impl AccountStore {
    /// Full dispatch gate for one slot: it must exist, be enabled,
    /// and its state machine must allow dispatch. A block never
    /// names another account to switch to.
    pub fn dispatch_gate(
        &self,
        site_id: &str,
        slot: u8,
        machine: &SlotStateMachine,
    ) -> Result<DispatchDecision, String> {
        let account = self
            .account(site_id, slot)?
            .ok_or_else(|| format!("site {site_id} has no account in slot {slot}"))?;
        machine.validate()?;
        if !account.enabled {
            return Ok(DispatchDecision::Blocked(BlockedDecision {
                state: machine.state,
                code: "ACCOUNT_DISABLED".to_string(),
                automatic_retry: false,
                account_switch: "never-automatic",
                requires_explicit_choice: true,
                options: vec!["enable-account", "explicit-account-switch-with-checkpoint", "stop"],
            }));
        }
        Ok(machine.dispatch_decision())
    }
}

#[cfg(test)]
mod state_machine_tests {
    use super::*;

    fn ev(text: &str, actions: &[&str]) -> BannerEvidence {
        BannerEvidence::new(text, actions.iter().map(|s| s.to_string()).collect())
    }

    #[test]
    fn gemma_guest_quota_banner_exact_structural() {
        let banner = ev(
            "Guest quota exceeded. Please sign in to continue. Continue with Google",
            &["Continue with Google"],
        );
        assert_eq!(classify_quota_banner("gemma", &banner).unwrap(), QuotaClassification::Guest);
        // Exact text without the Google action is not the banner.
        let no_action = ev(GEMMA_GUEST_QUOTA_BANNER, &["Dismiss"]);
        assert_eq!(classify_quota_banner("gemma", &no_action).unwrap(), QuotaClassification::Clear);
        // Guest kind is Gemma-only; elsewhere it is not invented.
        assert_eq!(classify_quota_banner("duckai", &banner).unwrap(), QuotaClassification::Clear);
    }

    #[test]
    fn quoted_or_distant_quota_text_is_clear() {
        let quoted = ev(
            &format!("{} {}", GEMMA_GUEST_QUOTA_BANNER, "x".repeat(300)),
            &["Continue with Google"],
        );
        assert_eq!(classify_quota_banner("gemma", &quoted).unwrap(), QuotaClassification::Clear);
        let mut distant = ev(GEMMA_GUEST_QUOTA_BANNER, &["Continue with Google"]);
        distant.near_composer = false;
        assert_eq!(classify_quota_banner("gemma", &distant).unwrap(), QuotaClassification::Clear);
    }

    #[test]
    fn limit_banner_structural_shape() {
        let limit = ev("Daily limit reached. Upgrade to continue.", &["Upgrade"]);
        assert_eq!(classify_quota_banner("gemma", &limit).unwrap(), QuotaClassification::Limit);
        let reversed = ev("You have exceeded your usage limit", &["Sign in"]);
        assert_eq!(classify_quota_banner("arena", &reversed).unwrap(), QuotaClassification::Limit);
        let out = ev("Out of free messages for today", &["Subscribe"]);
        assert_eq!(classify_quota_banner("arena", &out).unwrap(), QuotaClassification::Limit);
        // Promo in nav/dialog, disabled action, or no action: clear.
        let mut promo = limit.clone();
        promo.inside_dialog_or_nav = true;
        assert_eq!(classify_quota_banner("gemma", &promo).unwrap(), QuotaClassification::Clear);
        let mut disabled = limit.clone();
        disabled.action_enabled = false;
        assert_eq!(classify_quota_banner("gemma", &disabled).unwrap(), QuotaClassification::Clear);
        let no_action = ev("Daily limit reached.", &["Dismiss"]);
        assert_eq!(classify_quota_banner("gemma", &no_action).unwrap(), QuotaClassification::Clear);
    }

    #[test]
    fn unreadable_gate_is_unknown_never_clear() {
        let mut e = ev("hello", &[]);
        e.read_ok = false;
        assert_eq!(classify_quota_banner("gemma", &e).unwrap(), QuotaClassification::Unknown);
        let mut e2 = ev("hello", &[]);
        e2.composer_anchor_present = false;
        assert_eq!(classify_gate_banner("gemma", &e2).unwrap(), GateClassification::Unknown);
        assert!(classify_quota_banner("nope", &e).is_err());
    }

    #[test]
    fn gate_precedence_verification_then_quota_then_login() {
        let v = ev("Please verify you are human to continue", &["Verify"]);
        assert_eq!(classify_gate_banner("t3-chat", &v).unwrap(), GateClassification::VerificationNeeded);
        let guest = ev(
            "Guest quota exceeded. Please sign in to continue. Continue with Google",
            &["Continue with Google"],
        );
        // Contains "sign in to continue" but quota outranks login.
        assert_eq!(classify_gate_banner("gemma", &guest).unwrap(), GateClassification::GuestQuota);
        let login = ev("Session expired. Please sign in to continue.", &["Sign in"]);
        assert_eq!(classify_gate_banner("deepseek", &login).unwrap(), GateClassification::LoginRequired);
        assert_eq!(classify_gate_banner("duckai", &ev("Welcome back", &[])).unwrap(), GateClassification::Clear);
        // Wave 20 monitor cycle: exact Duck.ai challenge from live
        // evidence, no verify/continue action (image squares only).
        let duck = ev(
            "Unfortunately, bots use DuckDuckGo too. Please complete the following challenge to confirm this prompt was made by a human. Select all squares",
            &[],
        );
        assert_eq!(classify_gate_banner("duckai", &duck).unwrap(), GateClassification::VerificationNeeded);
    }

    #[test]
    fn guest_connected_quota_human_resume_flow() {
        let mut m = SlotStateMachine::new();
        assert!(m.dispatch_decision().is_allowed());
        m.observe(SlotObservation::SignedInSurface).unwrap();
        assert_eq!(m.state, SlotState::Connected);
        m.observe(SlotObservation::Quota(QuotaKind::Limit)).unwrap();
        assert_eq!(m.state, SlotState::QuotaExhausted);
        match m.dispatch_decision() {
            DispatchDecision::Blocked(b) => {
                assert_eq!(b.code, "QUOTA_EXHAUSTED");
                assert!(!b.automatic_retry);
                assert_eq!(b.account_switch, "never-automatic");
                assert!(b.requires_explicit_choice);
            }
            other => panic!("expected blocked, got {other:?}"),
        }
        // Surface alone never clears quota; human handling does.
        assert!(m.observe(SlotObservation::SignedInSurface).is_err());
        assert_eq!(m.state, SlotState::QuotaExhausted);
        m.observe(SlotObservation::HumanHandledQuota { resume: SlotState::Connected }).unwrap();
        assert!(m.dispatch_decision().is_allowed());
        m.observe(SlotObservation::SignedOut).unwrap();
        assert_eq!(m.state, SlotState::Guest);
    }

    #[test]
    fn verification_resume_must_match_and_bypass_forbidden() {
        let mut m = SlotStateMachine::new();
        m.observe(SlotObservation::SignedInSurface).unwrap();
        m.observe(SlotObservation::VerificationChallenge).unwrap();
        assert_eq!(m.state, SlotState::VerificationNeeded);
        let err = m.observe(SlotObservation::AutomatedVerificationSolve).unwrap_err();
        assert!(err.contains("VERIFICATION_BYPASS_FORBIDDEN"), "{err}");
        assert!(m
            .observe(SlotObservation::HumanClearedVerification { resume: SlotState::Guest })
            .is_err());
        assert_eq!(m.state, SlotState::VerificationNeeded);
        m.observe(SlotObservation::HumanClearedVerification { resume: SlotState::Connected })
            .unwrap();
        assert_eq!(m.state, SlotState::Connected);
    }

    #[test]
    fn quota_then_verification_resumes_into_quota() {
        let mut m = SlotStateMachine::new();
        m.observe(SlotObservation::Quota(QuotaKind::Guest)).unwrap();
        m.observe(SlotObservation::VerificationChallenge).unwrap();
        m.observe(SlotObservation::HumanClearedVerification {
            resume: SlotState::QuotaExhausted,
        })
        .unwrap();
        assert_eq!(m.state, SlotState::QuotaExhausted);
        assert_eq!(m.quota_kind, Some(QuotaKind::Guest));
        assert!(!m.dispatch_decision().is_allowed());
    }

    #[test]
    fn login_required_and_quota_outranks_login_wall() {
        let mut m = SlotStateMachine::new();
        m.observe(SlotObservation::LoginWall).unwrap();
        assert_eq!(m.state, SlotState::LoginRequired);
        m.observe(SlotObservation::SignedInSurface).unwrap();
        m.observe(SlotObservation::SessionExpired).unwrap();
        assert_eq!(m.state, SlotState::LoginRequired);
        let mut q = SlotStateMachine::new();
        q.observe(SlotObservation::Quota(QuotaKind::Guest)).unwrap();
        q.observe(SlotObservation::LoginWall).unwrap();
        assert_eq!(q.state, SlotState::QuotaExhausted);
    }

    #[test]
    fn unknown_quota_blocks_until_proven_clear() {
        let mut m = SlotStateMachine::new();
        m.observe(SlotObservation::QuotaUnknown).unwrap();
        assert_eq!(m.state, SlotState::Guest);
        match m.dispatch_decision() {
            DispatchDecision::Blocked(b) => assert_eq!(b.code, "QUOTA_STATE_UNKNOWN"),
            other => panic!("expected blocked, got {other:?}"),
        }
        m.observe(SlotObservation::QuotaClear).unwrap();
        assert!(m.dispatch_decision().is_allowed());
    }

    #[test]
    fn observe_banner_drives_machine() {
        let mut m = SlotStateMachine::new();
        let guest = ev(
            "Guest quota exceeded. Please sign in to continue. Continue with Google",
            &["Continue with Google"],
        );
        let (gate, t) = m.observe_banner("gemma", &guest).unwrap();
        assert_eq!(gate, GateClassification::GuestQuota);
        assert!(t.changed);
        assert_eq!(m.state, SlotState::QuotaExhausted);
        assert_eq!(m.quota_kind, Some(QuotaKind::Guest));
    }

    #[test]
    fn store_dispatch_gate_disabled_and_missing() {
        let mut store = AccountStore::new();
        store.add_account("gemma", "main").unwrap();
        let m = SlotStateMachine::new();
        assert!(store.dispatch_gate("gemma", 1, &m).unwrap().is_allowed());
        store.disable_account("gemma", 1).unwrap();
        match store.dispatch_gate("gemma", 1, &m).unwrap() {
            DispatchDecision::Blocked(b) => assert_eq!(b.code, "ACCOUNT_DISABLED"),
            other => panic!("expected blocked, got {other:?}"),
        }
        assert!(store.dispatch_gate("gemma", 2, &m).is_err());
    }

    #[test]
    fn state_machine_json_round_trip_and_tamper_fails_closed() {
        let mut m = SlotStateMachine::new();
        m.observe(SlotObservation::Quota(QuotaKind::Limit)).unwrap();
        let json = m.to_json().unwrap();
        assert_eq!(SlotStateMachine::from_json(&json).unwrap(), m);
        // Quota state without kind, and unknown version: rejected.
        assert!(SlotStateMachine::from_json(
            r#"{"version":1,"state":"quota-exhausted"}"#
        )
        .is_err());
        assert!(SlotStateMachine::from_json(
            r#"{"version":99,"state":"guest"}"#
        )
        .is_err());
        assert!(SlotStateMachine::from_json(
            r#"{"version":1,"state":"verification-needed"}"#
        )
        .is_err());
    }
}

#[cfg(test)]
mod wave10_tests {
    use super::*;

    fn ev(text: &str, actions: &[&str]) -> BannerEvidence {
        BannerEvidence::new(text, actions.iter().map(|s| s.to_string()).collect())
    }

    #[test]
    fn wave10_quota_banner_shape_drift_never_clear() {
        // Exact guest banner with a sign-in action (not Google).
        let e = ev(GEMMA_GUEST_QUOTA_BANNER, &["Sign in"]);
        assert_eq!(classify_quota_banner("gemma", &e).unwrap(), QuotaClassification::Guest);
        // Same banner on another site is a limit wall, not Clear.
        assert_eq!(classify_quota_banner("duckai", &e).unwrap(), QuotaClassification::Limit);
        // "Please sign in" action label + reset wording.
        let e = ev(
            "You have reached your daily limit. It will reset tomorrow.",
            &["Please sign in"],
        );
        assert_eq!(classify_quota_banner("duckai", &e).unwrap(), QuotaClassification::Limit);
        // Limit banner + sign-in action.
        let e = ev("Your quota is exhausted: limit reached. Sign in to continue", &["Sign in"]);
        assert_eq!(classify_quota_banner("gemma", &e).unwrap(), QuotaClassification::Limit);
        // Disabled action never counts; long quoted text stays clear.
        let mut e = ev("Usage limit reached", &["Upgrade"]);
        e.action_enabled = false;
        assert_eq!(classify_quota_banner("duckai", &e).unwrap(), QuotaClassification::Clear);
        let long = format!("{} usage limit reached", "chat ".repeat(60));
        let e = ev(&long, &["Upgrade"]);
        assert_eq!(classify_quota_banner("duckai", &e).unwrap(), QuotaClassification::Clear);
    }

    #[test]
    fn wave10_gate_banner_verification_terms_login_negation() {
        for (text, want) in [
            ("Security verification required", GateClassification::VerificationNeeded),
            ("Enter the captcha code", GateClassification::VerificationNeeded),
            ("Identity verification required", GateClassification::VerificationNeeded),
            ("Accept the terms of service to continue", GateClassification::TermsGate),
            ("Please accept the terms", GateClassification::TermsGate),
            ("Sign in required", GateClassification::LoginRequired),
            ("Please sign in to continue", GateClassification::LoginRequired),
            ("No login required", GateClassification::Clear),
            ("Login not required", GateClassification::Clear),
        ] {
            let e = ev(text, &["Continue"]);
            assert_eq!(classify_gate_banner("gemma", &e).unwrap(), want, "{text}");
        }
    }

    #[test]
    fn wave10_terms_gate_slot_state_machine() {
        let mut machine = SlotStateMachine::new();
        let e = ev("Accept the terms of service to continue", &["Accept"]);
        let (gate, _) = machine.observe_banner("arena", &e).unwrap();
        assert_eq!(gate, GateClassification::TermsGate);
        assert_eq!(machine.state, SlotState::TermsGate);
        match machine.dispatch_decision() {
            DispatchDecision::Blocked(b) => assert_eq!(b.code, "TERMS_GATE"),
            other => panic!("{other:?}"),
        }
        // A guest surface alone never clears the Terms gate.
        assert!(machine.observe(SlotObservation::GuestSurface).is_err());
        machine
            .observe(SlotObservation::HumanHandledTerms { resume: SlotState::Guest })
            .unwrap();
        assert!(machine.dispatch_decision().is_allowed());
    }

    #[test]
    fn wave12_negation_suppresses_only_its_own_gate() {
        // Before wave 12 the first banner judged Clear overall.
        let e = ev("No captcha required. Please sign in to continue.", &["Sign in"]);
        assert_eq!(classify_gate_banner("duckai", &e).unwrap(), GateClassification::LoginRequired);
        let e = ev("No login required. Complete the captcha to continue.", &["Verify"]);
        assert_eq!(classify_gate_banner("duckai", &e).unwrap(), GateClassification::VerificationNeeded);
        // Pure negations stay clear; explicit instruction beats a
        // contradictory negation claim.
        let e = ev("No captcha required, no login required.", &["Continue"]);
        assert_eq!(classify_gate_banner("duckai", &e).unwrap(), GateClassification::Clear);
        let e = ev("No captcha. Solve the captcha below.", &["Verify"]);
        assert_eq!(classify_gate_banner("duckai", &e).unwrap(), GateClassification::VerificationNeeded);
        let e = ev("You are not signed out. Welcome back.", &["Continue"]);
        assert_eq!(classify_gate_banner("duckai", &e).unwrap(), GateClassification::Clear);
    }

    #[test]
    fn wave12_gate_evasion_spellings_and_whole_panel() {
        // Zero-width and fullwidth renderings of a wall still gate.
        let e = ev("Please verify you are hu\u{200b}man", &["Verify"]);
        assert_eq!(classify_gate_banner("duckai", &e).unwrap(), GateClassification::VerificationNeeded);
        let e = ev("Ｐｌｅａｓｅ ｓｉｇｎ ｉｎ ｔｏ ｃｏｎｔｉｎｕｅ", &["Sign in"]);
        assert_eq!(classify_gate_banner("duckai", &e).unwrap(), GateClassification::LoginRequired);
        let e = ev("Daily limit reached. Upgrade.", &["Ｕｐｇｒａｄｅ"]);
        assert_eq!(classify_quota_banner("duckai", &e).unwrap(), QuotaClassification::Limit);
        // Whole-panel container quoting our prompt: never evidence,
        // for quota, verification, terms and login alike.
        for text in [
            "Daily limit reached. Upgrade.",
            "Complete the captcha",
            "Accept the terms of service",
            "Please sign in to continue",
        ] {
            let mut e = ev(text, &["Upgrade", "Sign in"]);
            e.contains_composer = true;
            assert_eq!(classify_gate_banner("duckai", &e).unwrap(), GateClassification::Clear, "{text}");
        }
        // Negated quota is clear.
        let e = ev("Your quota is not exceeded. Upgrade anytime.", &["Upgrade"]);
        assert_eq!(classify_quota_banner("duckai", &e).unwrap(), QuotaClassification::Clear);
    }

    #[test]
    fn wave12_cookie_import_expiry_and_secure_rules() {
        fn cookie(name: &str, domain: &str) -> ImportedCookie {
            ImportedCookie {
                name: name.to_string(),
                value: "secret-value".to_string(),
                domain: domain.to_string(),
                path: None,
                secure: true,
                http_only: true,
                expires_unix: None,
            }
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as f64;
        let mut expired = cookie("session", "duck.ai");
        expired.expires_unix = Some(now - 60.0);
        assert!(validate_cookie_import("duckai", &[expired])
            .unwrap_err()
            .contains("already expired"));
        let mut absurd = cookie("session", "duck.ai");
        absurd.expires_unix = Some(now + 10.0 * 365.0 * 86_400.0);
        assert!(validate_cookie_import("duckai", &[absurd]).is_err());
        // Session-cookie export spelling (-1) imports as session.
        let mut session = cookie("session", "duck.ai");
        session.expires_unix = Some(-1.0);
        let ok = validate_cookie_import("duckai", &[session]).unwrap();
        assert_eq!(ok[0].expires_unix, None);
        // Non-Secure cookie for an https site refuses.
        let mut insecure = cookie("session", "duck.ai");
        insecure.secure = false;
        assert!(validate_cookie_import("duckai", &[insecure])
            .unwrap_err()
            .contains("not Secure"));
        // Oversized import document refuses before parsing.
        assert!(parse_cookie_import_json("duckai", &" ".repeat(4 * 1024 * 1024 + 1)).is_err());
    }
}
