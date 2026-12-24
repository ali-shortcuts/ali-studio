//! Wave 18 depth: the code-owned gaps from the wave-17 traceability
//! matrix, filled as native equivalents (exact where the source
//! semantics are known, summarized better/stronger where a native
//! shape is safer). Everything here is fixture-proven only:
//! `live_verified` stays false for every site, login/CAPTCHA is
//! detected and handed to the human (never bypassed, never a fake
//! account), the one already-open browser is the only browser, and
//! every refusal is fail-closed with zero dispatch.
//!
//! Filled missing rows: forget/profile deletion, inspect-arena
//! label inventory, turn-pair proof, confirmation page, tool-result
//! chunking/spill, compaction rollover, arena lifecycle, stable
//! account ids/leases/legacy migration. Filled partial halves:
//! doctor browser probe, bugs-export file write, window
//! planner/eviction/switch queue, config trust inspection,
//! catalogue completeness, agent guards, durable checkpoint store,
//! model-test probe runner, preflight/pacing/deadline, navigation
//! codes, structural fingerprint/locator proposals, harness
//! connections registry, account routing/pacing, MCP service layer,
//! conversation close registry, stall resume planning, read-only
//! inspect loop. Browser-use integration: perceptions feed the
//! arena inventory/fingerprint/locator validation, and
//! [`browser_use_site_policy`] derives a fail-closed browser-use
//! policy per site (read-only unless the dispatch gate passes).

use crate::accounts::{profile_dir_path, AccountStore};
use crate::browser_use::{ApprovalMode, BrowserUsePolicy, Perception};
use crate::drivers::{
    classify_agent_reply, descriptor, dispatch_gate, AgentLoopSnapshot, AgentReply,
    AgentSiteStop, AgentToolDef, ArenaSection, PickerKind, AGENT_LEGACY_TOOL_CALL_OPEN, AGENT_TOOL_CALL_CLOSE, AGENT_TOOL_CALL_OPEN,
};
use crate::identity::{ModelTestClaim, TierStatus, KNOWN_SITE_IDS};
use crate::model_display::DiscoveryReport;
use crate::one_browser::{tab_matches_site, url_host, BrowserInfo, PageState, TabTarget};
use crate::ops::{doctor_report, resolve_mcp_tool, site_status, BugSummary, MCP_TOOLS};
use crate::snapshot::WebsiteSnapshot;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

// --- shared helpers ---------------------------------------------------

/// 128-bit FNV-1a style digest (two seeds). Evidence hashing only;
/// never a credential or security boundary.
pub fn evidence_hash(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(32);
    for seed in [0xcbf2_9ce4_8422_2325u64, 0x8422_2325_cbf2_9ce4] {
        let mut hash = seed;
        for byte in bytes {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            hash ^= hash >> 29;
        }
        out.push_str(&format!("{hash:016x}"));
    }
    out
}

pub fn is_uuid_v4(value: &str) -> bool {
    let parts: Vec<&str> = value.split('-').collect();
    parts.len() == 5
        && [8, 4, 4, 4, 12].iter().zip(&parts).all(|(len, part)| {
            part.len() == *len
                && part.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        })
        && parts[2].starts_with('4')
        && matches!(parts[3].chars().next(), Some('8' | '9' | 'a' | 'b'))
}

fn checked_site(site_id: &str) -> Result<(), String> {
    if KNOWN_SITE_IDS.contains(&site_id) {
        Ok(())
    } else {
        Err(format!("UNKNOWN_SITE: {site_id}"))
    }
}

/// Atomic private file write: temp file in the same directory,
/// fsync-free rename over the target, 0600 on Unix. Refuses a
/// symlinked target or parent so a planted link cannot redirect a
/// checkpoint/export write outside the chosen directory.
pub fn atomic_write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if bytes.len() > 4 * 1024 * 1024 {
        return Err("WRITE_TOO_LARGE: bounded at 4 MiB".into());
    }
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).ok_or("WRITE_NO_PARENT")?;
    std::fs::create_dir_all(parent).map_err(|e| format!("WRITE_PARENT: {e}"))?;
    if std::fs::symlink_metadata(parent).map(|m| m.file_type().is_symlink()).unwrap_or(false) {
        return Err("WRITE_PARENT_SYMLINK_REFUSED".into());
    }
    if std::fs::symlink_metadata(path).map(|m| m.file_type().is_symlink()).unwrap_or(false) {
        return Err("WRITE_TARGET_SYMLINK_REFUSED".into());
    }
    let tmp = parent.join(format!(
        ".tmp-{}-{}",
        std::process::id(),
        &evidence_hash(bytes)[..12]
    ));
    std::fs::write(&tmp, bytes).map_err(|e| format!("WRITE_TMP: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("WRITE_RENAME: {e}")
    })
}

fn html_escape(text: &str) -> String {
    text.chars()
        .flat_map(|c| match c {
            '&' => "&amp;".chars().collect::<Vec<_>>(),
            '<' => "&lt;".chars().collect(),
            '>' => "&gt;".chars().collect(),
            '"' => "&quot;".chars().collect(),
            '\'' => "&#39;".chars().collect(),
            _ => vec![c],
        })
        .collect()
}

// --- forget / profile deletion (missing rows) -------------------------

pub const PROFILE_MARKER: &str = "website-profile.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileMarker {
    pub version: u32,
    pub site: String,
    /// Stable account/profile UUID, or `mapping` for the preserved
    /// selector-mapping profile.
    pub profile_id: String,
    pub kind: String, // "account" | "mapping"
}

fn profile_dir(base: &Path, site_id: &str, profile_id: &str) -> Result<PathBuf, String> {
    checked_site(site_id)?;
    if profile_id != "mapping" && !is_uuid_v4(profile_id) {
        return Err("FORGET_INVALID_PROFILE_ID: expected a lowercase uuid v4".into());
    }
    if base.as_os_str().is_empty() {
        return Err("FORGET_EMPTY_BASE".into());
    }
    Ok(base.join("website-profiles").join(site_id).join(profile_id))
}

/// Create/register an isolated profile directory with its marker.
/// Idempotent for the same site/id/kind; a mismatched existing
/// marker refuses instead of adopting a foreign directory.
pub fn register_profile(
    base: &Path,
    site_id: &str,
    profile_id: &str,
    kind: &str,
) -> Result<PathBuf, String> {
    if !matches!(kind, "account" | "mapping") || (kind == "mapping") != (profile_id == "mapping") {
        return Err("PROFILE_KIND_MISMATCH".into());
    }
    let dir = profile_dir(base, site_id, profile_id)?;
    if std::fs::symlink_metadata(&dir).map(|m| m.file_type().is_symlink()).unwrap_or(false) {
        return Err("PROFILE_SYMLINK_REFUSED".into());
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("PROFILE_CREATE: {e}"))?;
    let marker = ProfileMarker {
        version: 1,
        site: site_id.to_string(),
        profile_id: profile_id.to_string(),
        kind: kind.to_string(),
    };
    let marker_path = dir.join(PROFILE_MARKER);
    if marker_path.exists() {
        let existing: ProfileMarker = serde_json::from_str(
            &std::fs::read_to_string(&marker_path).map_err(|e| format!("PROFILE_MARKER: {e}"))?,
        )
        .map_err(|_| "PROFILE_MARKER_CORRUPT: refusing to adopt".to_string())?;
        if existing != marker {
            return Err("PROFILE_MARKER_MISMATCH: refusing to adopt".into());
        }
    } else {
        atomic_write_private(
            &marker_path,
            serde_json::to_string_pretty(&marker).unwrap().as_bytes(),
        )?;
    }
    Ok(dir)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ForgetReport {
    pub site: String,
    pub profile_id: String,
    pub removed: bool,
    pub already_absent: bool,
}

fn forget_dir(base: &Path, site_id: &str, profile_id: &str, confirm: bool) -> Result<ForgetReport, String> {
    if !confirm {
        return Err("FORGET_CONFIRM_REQUIRED: deletion needs explicit --confirm".into());
    }
    let dir = profile_dir(base, site_id, profile_id)?;
    let report = |removed, already_absent| ForgetReport {
        site: site_id.to_string(),
        profile_id: profile_id.to_string(),
        removed,
        already_absent,
    };
    let meta = match std::fs::symlink_metadata(&dir) {
        Ok(m) => m,
        Err(_) => return Ok(report(false, true)),
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err("FORGET_REFUSED: profile path is not a plain directory".into());
    }
    // Containment: canonical dir must stay under canonical base.
    let canon_base = base.canonicalize().map_err(|e| format!("FORGET_BASE: {e}"))?;
    let canon_dir = dir.canonicalize().map_err(|e| format!("FORGET_DIR: {e}"))?;
    if !canon_dir.starts_with(&canon_base) || canon_dir == canon_base {
        return Err("FORGET_REFUSED: profile escapes the profile base".into());
    }
    // Marker must prove this is our profile for this site/id; an
    // unmarked directory is never recursively deleted.
    let marker: ProfileMarker = serde_json::from_str(
        &std::fs::read_to_string(dir.join(PROFILE_MARKER))
            .map_err(|_| "FORGET_REFUSED: no profile marker; not deleting".to_string())?,
    )
    .map_err(|_| "FORGET_REFUSED: corrupt profile marker; not deleting".to_string())?;
    if marker.site != site_id || marker.profile_id != profile_id || marker.version != 1 {
        return Err("FORGET_REFUSED: marker does not match site/profile".into());
    }
    std::fs::remove_dir_all(&dir).map_err(|e| format!("FORGET_REMOVE: {e}"))?;
    Ok(report(true, false))
}

/// `forget <site> <uuid> --confirm`: delete exactly that isolated
/// profile. Never touches other sites/accounts or the one browser.
pub fn forget_profile(base: &Path, site_id: &str, uuid: &str, confirm: bool) -> Result<ForgetReport, String> {
    forget_dir(base, site_id, uuid, confirm)
}

/// `forget <site> --mapping-profile --confirm`.
pub fn forget_mapping_profile(base: &Path, site_id: &str, confirm: bool) -> Result<ForgetReport, String> {
    forget_dir(base, site_id, "mapping", confirm)
}

/// `accounts remove --keep-profile|--delete-profile` disposition for
/// the slot profile directory (`account-<slot>` layout). Delete
/// requires the same marker proof; keep is a reported no-op.
pub fn account_profile_disposition(
    base: &Path,
    site_id: &str,
    slot: u8,
    delete: bool,
    confirm: bool,
) -> Result<ForgetReport, String> {
    let dir = profile_dir_path(base, site_id, slot)?;
    if !delete {
        return Ok(ForgetReport {
            site: site_id.into(),
            profile_id: format!("account-{slot}"),
            removed: false,
            already_absent: !dir.exists(),
        });
    }
    if !confirm {
        return Err("FORGET_CONFIRM_REQUIRED: deletion needs explicit --confirm".into());
    }
    if !dir.exists() {
        return Ok(ForgetReport {
            site: site_id.into(),
            profile_id: format!("account-{slot}"),
            removed: false,
            already_absent: true,
        });
    }
    if std::fs::symlink_metadata(&dir).map(|m| m.file_type().is_symlink()).unwrap_or(true) {
        return Err("FORGET_REFUSED: profile path is a symlink".into());
    }
    let canon_base = base.canonicalize().map_err(|e| format!("FORGET_BASE: {e}"))?;
    if !dir.canonicalize().map_err(|e| format!("FORGET_DIR: {e}"))?.starts_with(&canon_base) {
        return Err("FORGET_REFUSED: profile escapes the profile base".into());
    }
    // Slot dirs may predate markers; require either our marker or
    // the one-browser profile marker before recursive deletion.
    let marked = dir.join(PROFILE_MARKER).exists()
        || dir.join(crate::one_browser::PROFILE_MARKER_FILE).exists();
    if !marked {
        return Err("FORGET_REFUSED: unmarked slot profile; not deleting".into());
    }
    std::fs::remove_dir_all(&dir).map_err(|e| format!("FORGET_REMOVE: {e}"))?;
    Ok(ForgetReport {
        site: site_id.into(),
        profile_id: format!("account-{slot}"),
        removed: true,
        already_absent: false,
    })
}

// --- stable account ids, leases, legacy migration (missing row) -------

/// Deterministic UUID-v4-shaped stable id for a legacy slot. Stable
/// across migration re-runs and restarts; derived from site+slot+
/// creation stamp only (never label/email/credential), so renaming
/// an account never changes its identity. Not a secret.
pub fn stable_account_id(site_id: &str, slot: u8, created_ms: i64) -> Result<String, String> {
    checked_site(site_id)?;
    if !(1..=5).contains(&slot) || created_ms < 0 {
        return Err("STABLE_ID_INVALID_INPUT".into());
    }
    let h = evidence_hash(format!("maxrouter-account-v1|{site_id}|{slot}|{created_ms}").as_bytes());
    let variant = ["8", "9", "a", "b"][(u8::from_str_radix(&h[16..17], 16).unwrap_or(0) % 4) as usize];
    Ok(format!(
        "{}-{}-4{}-{}{}-{}",
        &h[0..8],
        &h[8..12],
        &h[13..16],
        variant,
        &h[17..20],
        &h[20..32]
    ))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StableAccount {
    pub id: String,
    pub site: String,
    pub slot: u8,
    pub label: String,
    pub enabled: bool,
    pub active: bool,
}

/// Migrate the legacy slot store to stable ids. Idempotent for the
/// same creation stamp; duplicate derived ids fail closed.
pub fn migrate_legacy_accounts(
    store: &AccountStore,
    created_ms: i64,
) -> Result<Vec<StableAccount>, String> {
    let mut out = Vec::new();
    for site in KNOWN_SITE_IDS {
        let slots = store.accounts(site).unwrap_or(&[]);
        let active = store.active_account(site).ok().flatten().map(|a| a.slot);
        for slot in slots {
            let id = stable_account_id(site, slot.slot, created_ms)?;
            if out.iter().any(|a: &StableAccount| a.id == id) {
                return Err("LEGACY_MIGRATION_DUPLICATE_ID".into());
            }
            out.push(StableAccount {
                id,
                site: site.to_string(),
                slot: slot.slot,
                label: slot.label.clone(),
                enabled: slot.enabled,
                active: active == Some(slot.slot),
            });
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AccountLease {
    pub account_id: String,
    pub holder_hash: String,
    pub acquired_ms: i64,
    pub expires_ms: i64,
}

/// One holder per account at a time (one tab, one turn). Expired
/// leases may be taken over; a live lease held by someone else is
/// a refusal, never a silent steal or account switch.
#[derive(Debug, Default)]
pub struct LeaseManager {
    leases: BTreeMap<String, AccountLease>,
}

impl LeaseManager {
    pub fn acquire(
        &mut self,
        account_id: &str,
        holder: &str,
        now_ms: i64,
        ttl_ms: i64,
    ) -> Result<AccountLease, String> {
        if !is_uuid_v4(account_id) || holder.is_empty() || holder.len() > 128 {
            return Err("LEASE_INVALID_INPUT".into());
        }
        if !(1_000..=3_600_000).contains(&ttl_ms) {
            return Err("LEASE_TTL_OUT_OF_BOUNDS".into());
        }
        let holder_hash = evidence_hash(holder.as_bytes());
        if let Some(existing) = self.leases.get(account_id) {
            if existing.expires_ms > now_ms && existing.holder_hash != holder_hash {
                return Err("LEASE_HELD: account is in use by another holder; not switching".into());
            }
        }
        let lease = AccountLease {
            account_id: account_id.to_string(),
            holder_hash,
            acquired_ms: now_ms,
            expires_ms: now_ms + ttl_ms,
        };
        self.leases.insert(account_id.to_string(), lease.clone());
        Ok(lease)
    }

    pub fn release(&mut self, account_id: &str, holder: &str) -> bool {
        let holder_hash = evidence_hash(holder.as_bytes());
        if self.leases.get(account_id).is_some_and(|l| l.holder_hash == holder_hash) {
            self.leases.remove(account_id);
            true
        } else {
            false
        }
    }

    pub fn is_held(&self, account_id: &str, now_ms: i64) -> bool {
        self.leases.get(account_id).is_some_and(|l| l.expires_ms > now_ms)
    }
}

// --- account routing / pacing (partial) --------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "decision", rename_all = "kebab-case")]
pub enum RouteDecision {
    Select { account_id: String, slot: u8 },
    /// Pacing window not yet open; wait, do not switch accounts.
    WaitPacing { retry_after_ms: i64 },
    /// Active account blocked; switching needs an explicit owner
    /// choice naming the target. Candidates are listed, none chosen.
    NeedsExplicitSwitch { blocked_code: String, candidates: Vec<String> },
    Blocked { code: String },
}

/// Route to the active enabled account only. A blocked/disabled/
/// leased active account never auto-failovers (rejected by design);
/// pacing waits instead of rotating accounts to evade limits.
pub fn route_account(
    accounts: &[StableAccount],
    site_id: &str,
    blocked_code: Option<&str>,
    leased_ids: &[String],
    last_dispatch_ms: Option<i64>,
    now_ms: i64,
    min_interval_ms: i64,
) -> RouteDecision {
    let site_accounts: Vec<&StableAccount> =
        accounts.iter().filter(|a| a.site == site_id).collect();
    if let Some(code) = blocked_code {
        let candidates = site_accounts
            .iter()
            .filter(|a| a.enabled && !a.active && !leased_ids.contains(&a.id))
            .map(|a| a.id.clone())
            .collect();
        return RouteDecision::NeedsExplicitSwitch {
            blocked_code: code.to_string(),
            candidates,
        };
    }
    let Some(active) = site_accounts.iter().find(|a| a.active) else {
        return RouteDecision::Blocked { code: "NO_ACTIVE_ACCOUNT".into() };
    };
    if !active.enabled {
        return RouteDecision::Blocked { code: "ACTIVE_ACCOUNT_DISABLED".into() };
    }
    if leased_ids.contains(&active.id) {
        return RouteDecision::Blocked { code: "LEASE_HELD".into() };
    }
    if let Some(last) = last_dispatch_ms {
        let wait = last + min_interval_ms.clamp(0, 600_000) - now_ms;
        if wait > 0 {
            return RouteDecision::WaitPacing { retry_after_ms: wait };
        }
    }
    RouteDecision::Select { account_id: active.id.clone(), slot: active.slot }
}

// --- inspect-arena inventory + arena lifecycle (missing rows) ----------

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ArenaInventory {
    pub perception_id: String,
    pub sections_seen: Vec<String>,
    pub menu_labels: Vec<String>,
    pub model_labels: Vec<String>,
    pub terms_visible: bool,
    pub side_by_side_visible: bool,
    pub login_visible: bool,
    pub captcha_visible: bool,
    pub composer_visible: bool,
    /// Read-only inventory: nothing was clicked, dispatch stays off.
    pub dispatch_allowed: bool,
    pub live_verified: bool,
}

fn label_has(name: &str, words: &[&str]) -> bool {
    let lower = name.to_ascii_lowercase();
    words.iter().any(|w| lower.contains(w))
}

/// Read-only label inventory from a browser-use perception
/// (`inspect-arena` equivalent, stronger: structured, bounded,
/// sensitive values already redacted by perception sanitizing,
/// and it can never click/clear/dispatch).
pub fn inspect_arena_perception(perception: &Perception) -> ArenaInventory {
    let mut inv = ArenaInventory {
        perception_id: perception.perception_id.clone(),
        dispatch_allowed: false,
        live_verified: false,
        ..Default::default()
    };
    for el in &perception.elements {
        if !el.visible {
            continue;
        }
        let name = el.name.trim();
        if name.is_empty() || el.is_sensitive() {
            continue;
        }
        if let Some(section) = ArenaSection::parse(name) {
            let id = section.id().to_string();
            if !inv.sections_seen.contains(&id) {
                inv.sections_seen.push(id);
            }
        }
        if matches!(el.role.as_str(), "menu" | "menubar" | "menuitem" | "listbox" | "option" | "combobox")
            && inv.menu_labels.len() < 128
            && !inv.menu_labels.iter().any(|l| l == name)
        {
            inv.menu_labels.push(name.chars().take(120).collect());
        }
        if el.role == "option" && inv.model_labels.len() < 512 {
            inv.model_labels.push(name.chars().take(120).collect());
        }
        inv.terms_visible |= label_has(name, &["terms of service", "terms and conditions", "accept terms"]);
        inv.side_by_side_visible |= label_has(name, &["side by side", "side-by-side"]);
        inv.login_visible |= label_has(name, &["sign in", "log in", "continue with google"]);
        inv.captcha_visible |= label_has(name, &["captcha", "verify you are human", "security verification"]);
        inv.composer_visible |= el.editable
            && matches!(el.role.as_str(), "textbox" | "searchbox")
            && label_has(name, &["message", "prompt", "ask", "chat"]);
    }
    inv.sections_seen.sort();
    inv
}

/// Same inventory from an accessibility snapshot (host path).
pub fn inspect_arena_snapshot(snapshot: &WebsiteSnapshot) -> ArenaInventory {
    let mut inv = ArenaInventory {
        perception_id: snapshot.snapshot_id.clone(),
        dispatch_allowed: false,
        live_verified: false,
        ..Default::default()
    };
    for node in &snapshot.nodes {
        let name = node.name.trim();
        if name.is_empty() {
            continue;
        }
        if let Some(section) = ArenaSection::parse(name) {
            let id = section.id().to_string();
            if !inv.sections_seen.contains(&id) {
                inv.sections_seen.push(id);
            }
        }
        if matches!(node.role.as_str(), "menu" | "menuitem" | "listbox" | "option" | "combobox")
            && inv.menu_labels.len() < 128
        {
            inv.menu_labels.push(name.chars().take(120).collect());
        }
        if node.role == "option" && inv.model_labels.len() < 512 {
            inv.model_labels.push(name.chars().take(120).collect());
        }
        inv.terms_visible |= label_has(name, &["terms of service", "accept terms"]);
        inv.side_by_side_visible |= label_has(name, &["side by side", "side-by-side"]);
        inv.login_visible |= label_has(name, &["sign in", "log in", "continue with google"]);
        inv.captcha_visible |= label_has(name, &["captcha", "verify you are human"]);
        inv.composer_visible |= matches!(node.role.as_str(), "textbox" | "searchbox")
            && label_has(name, &["message", "prompt", "ask", "chat"]);
    }
    inv.sections_seen.sort();
    inv
}

/// `inspect-arena clear` equivalent: a plan only. Clearing menu
/// state is a mutating click sequence, so it requires explicit
/// human confirmation in the one tab; this never executes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ArenaClearPlan {
    pub steps: Vec<String>,
    pub requires_human_confirm: bool,
    pub executed: bool,
}

pub fn arena_clear_plan(inventory: &ArenaInventory) -> ArenaClearPlan {
    ArenaClearPlan {
        steps: vec![
            format!("re-perceive arena tab (inventory {})", inventory.perception_id),
            "human confirms clearing open menu state in the same tab".into(),
            "press Escape once; re-perceive; never click sign-in/terms/vote controls".into(),
        ],
        requires_human_confirm: true,
        executed: false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum ArenaLifecycle {
    /// Candidate surface observed; dispatch still refused until
    /// live locator validation after Ali's manual sign-in.
    CandidateObserved { section: String, resume_token: String, expires_ms: i64 },
    WaitHuman { code: String, human_action: String },
    FailClosed { code: String },
}

/// Evaluate/resume arena lifecycle from an inventory. Resume tokens
/// bind section+perception+expiry; a stale or mismatched token
/// fails closed. No state here enables dispatch.
pub fn evaluate_arena_lifecycle(
    inventory: &ArenaInventory,
    wanted_section: ArenaSection,
    now_ms: i64,
) -> ArenaLifecycle {
    if inventory.captcha_visible {
        return ArenaLifecycle::WaitHuman {
            code: "BROWSER_CAPTCHA_REQUIRED".into(),
            human_action: "Ali solves the human check himself in the one arena tab".into(),
        };
    }
    if inventory.terms_visible {
        return ArenaLifecycle::WaitHuman {
            code: "BROWSER_TERMS_GATE".into(),
            human_action: "Ali reviews/accepts Terms himself; never automated".into(),
        };
    }
    if inventory.login_visible && !inventory.composer_visible {
        return ArenaLifecycle::WaitHuman {
            code: "LOGIN_GATED_MANUAL_SIGNIN_REQUIRED".into(),
            human_action: "Ali signs in manually in the one arena tab".into(),
        };
    }
    if !wanted_section.is_agent_candidate() {
        return ArenaLifecycle::FailClosed { code: "ARENA_SECTION_NOT_AGENT_CANDIDATE".into() };
    }
    if !inventory.sections_seen.iter().any(|s| s == wanted_section.id()) {
        return ArenaLifecycle::FailClosed { code: "ARENA_SECTION_NOT_OBSERVED".into() };
    }
    if !inventory.composer_visible {
        return ArenaLifecycle::FailClosed { code: "ARENA_COMPOSER_NOT_OBSERVED".into() };
    }
    let expires_ms = now_ms + 10 * 60_000;
    let resume_token = evidence_hash(
        format!("arena-resume|{}|{}|{expires_ms}", wanted_section.id(), inventory.perception_id)
            .as_bytes(),
    );
    ArenaLifecycle::CandidateObserved {
        section: wanted_section.id().to_string(),
        resume_token,
        expires_ms,
    }
}

pub fn verify_arena_resume(
    inventory: &ArenaInventory,
    section: ArenaSection,
    token: &str,
    expires_ms: i64,
    now_ms: i64,
) -> Result<(), String> {
    if now_ms >= expires_ms {
        return Err("ARENA_RESUME_EXPIRED: re-observe the tab".into());
    }
    let expected = evidence_hash(
        format!("arena-resume|{}|{}|{expires_ms}", section.id(), inventory.perception_id)
            .as_bytes(),
    );
    if token != expected {
        return Err("ARENA_RESUME_MISMATCH: surface changed; re-observe, zero dispatch".into());
    }
    Ok(())
}

// --- turn-pair proof (missing row) --------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct TurnPairProof {
    pub user_turns: usize,
    pub assistant_turns: usize,
    pub last_user_hash: Option<String>,
    pub last_assistant_hash: Option<String>,
}

/// Opt-in alternation proof: exactly one new user turn and one new
/// assistant turn, in order, with changed hashes. Anything else
/// (duplicate delivery, stale tab, extra assistant bubble) fails.
pub fn prove_turn_pair(
    before: &TurnPairProof,
    after: &TurnPairProof,
    sent_text: &str,
    reply_text: &str,
) -> Result<TurnPairProof, String> {
    if sent_text.trim().is_empty() || reply_text.trim().is_empty() {
        return Err("TURN_PAIR_EMPTY: sent/reply text must be non-empty".into());
    }
    if after.user_turns != before.user_turns + 1
        || after.assistant_turns != before.assistant_turns + 1
    {
        return Err(format!(
            "TURN_PAIR_ALTERNATION_FAILED: user {}->{}, assistant {}->{}",
            before.user_turns, after.user_turns, before.assistant_turns, after.assistant_turns
        ));
    }
    let user_hash = evidence_hash(sent_text.as_bytes());
    let assistant_hash = evidence_hash(reply_text.as_bytes());
    if after.last_user_hash.as_deref() != Some(&user_hash) {
        return Err("TURN_PAIR_USER_MISMATCH: last user turn is not the sent text".into());
    }
    if after.last_assistant_hash.as_deref() != Some(&assistant_hash) {
        return Err("TURN_PAIR_ASSISTANT_MISMATCH: last assistant turn is not the reply".into());
    }
    if before.last_assistant_hash.as_deref() == Some(&assistant_hash) {
        return Err("TURN_PAIR_DUPLICATE_REPLY: assistant turn did not change".into());
    }
    Ok(after.clone())
}

pub fn turn_pair_snapshot(user_texts: &[&str], assistant_texts: &[&str]) -> TurnPairProof {
    TurnPairProof {
        user_turns: user_texts.len(),
        assistant_turns: assistant_texts.len(),
        last_user_hash: user_texts.last().map(|t| evidence_hash(t.as_bytes())),
        last_assistant_hash: assistant_texts.last().map(|t| evidence_hash(t.as_bytes())),
    }
}

// --- confirmation page (missing row) ------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConfirmationState {
    Pending,
    Confirmed,
    Cancelled,
    Expired,
}

/// Connect-callback confirmation: one-time, expiring, token-bound.
/// The rendered page never contains the token, credentials, or any
/// sign-in form; confirming records consent for the already-open
/// tab only and performs no login.
#[derive(Debug, Clone)]
pub struct ConfirmationSession {
    pub site: String,
    pub account_slot: Option<u8>,
    token_hash: String,
    pub expires_ms: i64,
    pub state: ConfirmationState,
}

impl ConfirmationSession {
    pub fn new(site_id: &str, account_slot: Option<u8>, token: &str, now_ms: i64, ttl_ms: i64) -> Result<Self, String> {
        checked_site(site_id)?;
        if token.len() < 16 || token.len() > 256 || !(10_000..=1_800_000).contains(&ttl_ms) {
            return Err("CONFIRMATION_INVALID_INPUT".into());
        }
        if account_slot.is_some_and(|s| !(1..=5).contains(&s)) {
            return Err("CONFIRMATION_INVALID_SLOT".into());
        }
        Ok(Self {
            site: site_id.to_string(),
            account_slot,
            token_hash: evidence_hash(token.as_bytes()),
            expires_ms: now_ms + ttl_ms,
            state: ConfirmationState::Pending,
        })
    }

    pub fn render_html(&self) -> String {
        let label = descriptor(&self.site).map(|d| d.label).unwrap_or("website");
        let slot = self.account_slot.map(|s| format!(" account slot {s}")).unwrap_or_default();
        format!(
            "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
             <title>Confirm connection</title></head><body>\
             <h1>Confirm connection to {}</h1>\
             <p>Confirm using the already-open browser tab for {}{}. \
             No password is asked here and no new browser is opened. \
             Sign-in, if needed, stays manual in that tab.</p>\
             <form method=\"post\" action=\"/confirm\">\
             <button type=\"submit\" name=\"decision\" value=\"confirm\">Confirm</button>\
             <button type=\"submit\" name=\"decision\" value=\"cancel\">Cancel</button>\
             </form></body></html>",
            html_escape(label),
            html_escape(label),
            html_escape(&slot),
        )
    }

    pub fn decide(&mut self, token: &str, confirm: bool, now_ms: i64) -> Result<ConfirmationState, String> {
        if self.state != ConfirmationState::Pending {
            return Err("CONFIRMATION_ALREADY_DECIDED: one-time only".into());
        }
        if now_ms >= self.expires_ms {
            self.state = ConfirmationState::Expired;
            return Err("CONFIRMATION_EXPIRED".into());
        }
        if evidence_hash(token.as_bytes()) != self.token_hash {
            return Err("CONFIRMATION_TOKEN_MISMATCH".into());
        }
        self.state = if confirm {
            ConfirmationState::Confirmed
        } else {
            ConfirmationState::Cancelled
        };
        Ok(self.state.clone())
    }
}

// --- tool-result chunking / spill (missing row) -------------------------

pub const MAX_CHUNK_BYTES: usize = 16_000;
pub const MAX_SPILL_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResultChunk {
    pub index: usize,
    pub total: usize,
    pub hash: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SpillDescriptor {
    pub call_id: String,
    pub total_bytes: usize,
    pub total_chunks: usize,
    pub whole_hash: String,
    /// Inline delivery is refused above the inline bound; the model
    /// receives this descriptor plus chunks it explicitly acks.
    pub inline: bool,
}

pub fn chunk_tool_result(
    call_id: &str,
    text: &str,
    chunk_bytes: usize,
) -> Result<(SpillDescriptor, Vec<ResultChunk>), String> {
    if call_id.is_empty() || call_id.len() > 128 {
        return Err("CHUNK_INVALID_CALL_ID".into());
    }
    if text.len() > MAX_SPILL_BYTES {
        return Err("TOOL_RESULT_TOO_LARGE: spill bound exceeded; refusing, not truncating".into());
    }
    let size = chunk_bytes.clamp(256, MAX_CHUNK_BYTES);
    // Split on char boundaries only.
    let mut pieces: Vec<String> = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        if current.len() + ch.len_utf8() > size && !current.is_empty() {
            pieces.push(std::mem::take(&mut current));
        }
        current.push(ch);
    }
    if !current.is_empty() || pieces.is_empty() {
        pieces.push(current);
    }
    let total = pieces.len();
    let chunks = pieces
        .into_iter()
        .enumerate()
        .map(|(index, text)| ResultChunk {
            index,
            total,
            hash: evidence_hash(text.as_bytes()),
            text,
        })
        .collect();
    Ok((
        SpillDescriptor {
            call_id: call_id.to_string(),
            total_bytes: text.len(),
            total_chunks: total,
            whole_hash: evidence_hash(text.as_bytes()),
            inline: total == 1,
        },
        chunks,
    ))
}

/// Reassembly with explicit acks: duplicates with identical hash
/// are idempotent, conflicting/out-of-range chunks refuse, and the
/// whole-result hash must match before anything is delivered.
#[derive(Debug)]
pub struct ChunkAssembler {
    descriptor: SpillDescriptor,
    received: BTreeMap<usize, String>,
}

impl ChunkAssembler {
    pub fn new(descriptor: SpillDescriptor) -> Self {
        Self { descriptor, received: BTreeMap::new() }
    }

    pub fn ack(&mut self, chunk: &ResultChunk) -> Result<usize, String> {
        if chunk.total != self.descriptor.total_chunks || chunk.index >= chunk.total {
            return Err("CHUNK_OUT_OF_RANGE".into());
        }
        if evidence_hash(chunk.text.as_bytes()) != chunk.hash {
            return Err("CHUNK_HASH_MISMATCH".into());
        }
        if let Some(existing) = self.received.get(&chunk.index) {
            if existing != &chunk.text {
                return Err("CHUNK_CONFLICT: same index, different content".into());
            }
        } else {
            self.received.insert(chunk.index, chunk.text.clone());
        }
        Ok(self.descriptor.total_chunks - self.received.len())
    }

    pub fn finish(&self) -> Result<String, String> {
        if self.received.len() != self.descriptor.total_chunks {
            return Err(format!(
                "CHUNK_INCOMPLETE: {}/{} chunks acked",
                self.received.len(),
                self.descriptor.total_chunks
            ));
        }
        let whole: String = (0..self.descriptor.total_chunks)
            .map(|i| self.received[&i].as_str())
            .collect();
        if evidence_hash(whole.as_bytes()) != self.descriptor.whole_hash
            || whole.len() != self.descriptor.total_bytes
        {
            return Err("CHUNK_WHOLE_HASH_MISMATCH".into());
        }
        Ok(whole)
    }
}

// --- compaction rollover (missing row) ----------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CompactionPlan {
    pub covered_turns: usize,
    pub kept_turns: usize,
    pub covered_hash: String,
    pub explicit: bool,
}

/// Explicit-only rollover plan: never automatic, never drops the
/// kept tail, and the covered prefix is hash-bound so the summary
/// can be verified against exactly what it replaces.
pub fn plan_compaction(
    turn_hashes: &[String],
    keep_recent: usize,
    explicit_owner_request: bool,
) -> Result<CompactionPlan, String> {
    if !explicit_owner_request {
        return Err("COMPACTION_EXPLICIT_ONLY: automatic rollover refused".into());
    }
    if turn_hashes.len() > 10_000 || keep_recent == 0 || keep_recent >= turn_hashes.len() {
        return Err("COMPACTION_INVALID_BOUNDS".into());
    }
    let covered = turn_hashes.len() - keep_recent;
    Ok(CompactionPlan {
        covered_turns: covered,
        kept_turns: keep_recent,
        covered_hash: evidence_hash(turn_hashes[..covered].join("|").as_bytes()),
        explicit: true,
    })
}

pub fn verify_compaction_rollover(
    plan: &CompactionPlan,
    summary_text: &str,
    covered_turns_claimed: usize,
    kept_tail_hashes: &[String],
    original_turn_hashes: &[String],
) -> Result<String, String> {
    if summary_text.trim().is_empty() || summary_text.len() > 64_000 {
        return Err("COMPACTION_SUMMARY_INVALID".into());
    }
    if covered_turns_claimed != plan.covered_turns {
        return Err("COMPACTION_COVERAGE_MISMATCH".into());
    }
    if kept_tail_hashes.len() != plan.kept_turns
        || original_turn_hashes.len() != plan.covered_turns + plan.kept_turns
        || kept_tail_hashes != &original_turn_hashes[plan.covered_turns..]
    {
        return Err("COMPACTION_TAIL_CHANGED: kept turns must survive verbatim".into());
    }
    if evidence_hash(original_turn_hashes[..plan.covered_turns].join("|").as_bytes())
        != plan.covered_hash
    {
        return Err("COMPACTION_COVERED_HASH_MISMATCH".into());
    }
    Ok(evidence_hash(summary_text.as_bytes()))
}

// --- agent guards (partial) ----------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GuardFinding {
    pub code: String,
    pub detail: String,
}

/// Prose-claim, marker-drift and schema audit. A reply that claims
/// a tool ran without a valid marker envelope, near-miss markers,
/// or a broken tool schema are findings — never dispatched.
pub fn audit_agent_reply(text: &str, tools: &[AgentToolDef]) -> Vec<GuardFinding> {
    let mut findings = Vec::new();
    let lower = text.to_ascii_lowercase();
    let has_marker = text.contains(AGENT_TOOL_CALL_OPEN) || text.contains(AGENT_LEGACY_TOOL_CALL_OPEN);
    let prose_claims = [
        "i ran the tool", "i executed", "tool result shows", "the command output was",
        "i have edited the file", "tests passed", "i searched the codebase",
    ];
    if !has_marker && prose_claims.iter().any(|p| lower.contains(p)) {
        findings.push(GuardFinding {
            code: "AGENT_PROSE_TOOL_CLAIM".into(),
            detail: "reply claims tool execution without a marker envelope".into(),
        });
    }
    let drift = [
        "[[maxrouter_tool_call]]", "[[ maxrouter_tool_call ]]", "[maxrouter_tool_call]",
        "[[tool_call]]", "```tool_call", "<tool_call>",
    ];
    if !has_marker && drift.iter().any(|d| lower.contains(d)) {
        findings.push(GuardFinding {
            code: "AGENT_MARKER_DRIFT".into(),
            detail: "near-miss tool marker; repair with the exact envelope, never guess".into(),
        });
    }
    if text.contains(AGENT_TOOL_CALL_OPEN) && !text.contains(AGENT_TOOL_CALL_CLOSE) {
        findings.push(GuardFinding {
            code: "AGENT_MARKER_UNCLOSED".into(),
            detail: "tool-call envelope opened but never closed".into(),
        });
    }
    if has_marker {
        if let AgentReply::Repair(repair) = classify_agent_reply(text, tools, false, None) {
            findings.push(GuardFinding {
                code: repair.code.to_string(),
                detail: format!("marker reply failed validation: {}", repair.reason),
            });
        }
    }
    findings
}

pub fn audit_tool_schema(tools: &[AgentToolDef]) -> Vec<GuardFinding> {
    let mut findings = Vec::new();
    let mut names: Vec<&str> = Vec::new();
    for tool in tools {
        if names.contains(&tool.name.as_str()) {
            findings.push(GuardFinding {
                code: "TOOL_SCHEMA_DUPLICATE".into(),
                detail: format!("duplicate tool {}", tool.name),
            });
        }
        names.push(&tool.name);
        for required in &tool.required_fields {
            if !tool.fields.iter().any(|f| &f.name == required) {
                findings.push(GuardFinding {
                    code: "TOOL_SCHEMA_REQUIRED_UNDECLARED".into(),
                    detail: format!("{}.{} required but not declared", tool.name, required),
                });
            }
        }
        let mut fields: Vec<&str> = Vec::new();
        for field in &tool.fields {
            if fields.contains(&field.name.as_str()) {
                findings.push(GuardFinding {
                    code: "TOOL_SCHEMA_DUPLICATE_FIELD".into(),
                    detail: format!("{}.{} declared twice", tool.name, field.name),
                });
            }
            fields.push(&field.name);
        }
    }
    findings
}

// --- durable checkpoint store (partial) -----------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CheckpointFile {
    version: u32,
    saved_ms: i64,
    snapshot: serde_json::Value,
    checksum: String,
}

/// Hash-only durable checkpoint: the loop snapshot already carries
/// hashes, not prompt/reply text. Atomic private write; load
/// verifies checksum + site/conversation/tools binding, so a
/// tampered or foreign checkpoint refuses resume.
pub fn save_checkpoint(
    dir: &Path,
    snapshot: &AgentLoopSnapshot,
    now_ms: i64,
) -> Result<PathBuf, String> {
    checked_site(&snapshot.site)?;
    let value = serde_json::to_value(snapshot).map_err(|e| e.to_string())?;
    let checksum = evidence_hash(serde_json::to_string(&value).unwrap().as_bytes());
    let file = CheckpointFile { version: 1, saved_ms: now_ms, snapshot: value, checksum };
    let path = dir.join(format!("checkpoint-{}.json", evidence_hash(snapshot.conversation_id.as_bytes())));
    atomic_write_private(&path, serde_json::to_string_pretty(&file).unwrap().as_bytes())?;
    Ok(path)
}

pub fn load_checkpoint(
    path: &Path,
    expected_site: &str,
    expected_conversation: &str,
    expected_tools_hash: &str,
) -> Result<serde_json::Value, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("CHECKPOINT_READ: {e}"))?;
    if text.len() > 1024 * 1024 {
        return Err("CHECKPOINT_TOO_LARGE".into());
    }
    let file: CheckpointFile =
        serde_json::from_str(&text).map_err(|_| "CHECKPOINT_CORRUPT".to_string())?;
    if file.version != 1
        || evidence_hash(serde_json::to_string(&file.snapshot).unwrap().as_bytes()) != file.checksum
    {
        return Err("CHECKPOINT_CHECKSUM_MISMATCH: refusing resume".into());
    }
    let snap = &file.snapshot;
    if snap["site"].as_str() != Some(expected_site)
        || snap["conversation_id"].as_str() != Some(expected_conversation)
        || snap["tools_hash"].as_str() != Some(expected_tools_hash)
    {
        return Err("CHECKPOINT_BINDING_MISMATCH: foreign checkpoint; refusing resume".into());
    }
    // Hash-only invariant: no prompt/reply-shaped keys may persist.
    let raw = serde_json::to_string(snap).unwrap();
    for forbidden in ["\"prompt\"", "\"reply\"", "\"cookie\"", "\"password\""] {
        if raw.contains(forbidden) {
            return Err("CHECKPOINT_CONTAINS_CONTENT: refusing resume".into());
        }
    }
    Ok(file.snapshot)
}

// --- conversation registry / close, stall resume (partials) --------------

#[derive(Debug, Default)]
pub struct ConversationRegistry {
    open: BTreeMap<String, String>, // conversation_id -> site
    closed: Vec<String>,
}

impl ConversationRegistry {
    pub fn register(&mut self, site_id: &str, conversation_id: &str) -> Result<(), String> {
        checked_site(site_id)?;
        if conversation_id.is_empty() || conversation_id.len() > 256 {
            return Err("CONVERSATION_ID_INVALID".into());
        }
        if self.closed.iter().any(|c| c == conversation_id) {
            return Err("CONVERSATION_ALREADY_CLOSED: ids are never reused".into());
        }
        match self.open.get(conversation_id) {
            Some(existing) if existing != site_id => {
                Err("CONVERSATION_SITE_MISMATCH: headers/scope disagree".into())
            }
            _ => {
                self.open.insert(conversation_id.to_string(), site_id.to_string());
                Ok(())
            }
        }
    }

    /// Close is registry-only: it never closes the site's one tab
    /// or session. Second close reports already-closed.
    pub fn close(&mut self, conversation_id: &str) -> Result<bool, String> {
        if self.open.remove(conversation_id).is_some() {
            self.closed.push(conversation_id.to_string());
            Ok(true)
        } else if self.closed.iter().any(|c| c == conversation_id) {
            Ok(false)
        } else {
            Err("CONVERSATION_UNKNOWN".into())
        }
    }

    pub fn is_open(&self, conversation_id: &str) -> bool {
        self.open.contains_key(conversation_id)
    }
}

/// Headers/scope agreement for a conversation turn.
pub fn conversation_scope_agrees(
    header_site: &str,
    header_conversation: &str,
    body_site: &str,
    body_conversation: &str,
) -> bool {
    header_site == body_site
        && header_conversation == body_conversation
        && KNOWN_SITE_IDS.contains(&header_site)
        && !header_conversation.is_empty()
        && header_conversation.len() <= 256
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StallResumePlan {
    pub code: String,
    pub resumable: bool,
    pub human_action: String,
    /// Provider switch only when the owner explicitly named the
    /// target; never automatic failover/substitution.
    pub switch_to: Option<String>,
    pub auto_retry: bool,
}

pub fn plan_stall_resume(stop: AgentSiteStop, explicit_switch_to: Option<&str>) -> StallResumePlan {
    let switch_to = explicit_switch_to
        .filter(|s| KNOWN_SITE_IDS.contains(s))
        .map(str::to_string);
    StallResumePlan {
        code: stop.code().to_string(),
        resumable: !matches!(stop, AgentSiteStop::TermsGate),
        human_action: stop.human_action().to_string(),
        switch_to,
        auto_retry: false,
    }
}

// --- config trust (partial) -----------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConfigTrust {
    pub trusted: bool,
    pub codes: Vec<String>,
}

/// Pure trust assessment from metadata facts (fixture-testable on
/// every platform). Symlink, world-writable, group-writable config
/// and foreign owner all refuse: config can name an executable, so
/// a planted config must never be honoured.
pub fn assess_config_trust(
    is_symlink: bool,
    mode: u32,
    owner_uid: Option<u32>,
    current_uid: Option<u32>,
) -> ConfigTrust {
    let mut codes = Vec::new();
    if is_symlink {
        codes.push("CONFIG_SYMLINK_REFUSED".to_string());
    }
    if mode & 0o002 != 0 {
        codes.push("CONFIG_WORLD_WRITABLE_REFUSED".to_string());
    }
    if mode & 0o020 != 0 {
        codes.push("CONFIG_GROUP_WRITABLE_REFUSED".to_string());
    }
    if let (Some(owner), Some(current)) = (owner_uid, current_uid) {
        if owner != current {
            codes.push("CONFIG_FOREIGN_OWNER_REFUSED".to_string());
        }
    }
    ConfigTrust { trusted: codes.is_empty(), codes }
}

pub fn inspect_config_trust(path: &Path) -> Result<ConfigTrust, String> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| format!("CONFIG_STAT: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // Current uid from /proc/self status (no libc dependency).
        let current_uid = std::fs::read_to_string("/proc/self/status").ok().and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("Uid:"))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|v| v.parse::<u32>().ok())
        });
        Ok(assess_config_trust(
            meta.file_type().is_symlink(),
            meta.mode(),
            Some(meta.uid()),
            current_uid,
        ))
    }
    #[cfg(not(unix))]
    {
        Ok(assess_config_trust(meta.file_type().is_symlink(), 0o600, None, None))
    }
}

/// Read config text only when trusted and bounded.
pub fn read_trusted_config(path: &Path) -> Result<String, String> {
    let trust = inspect_config_trust(path)?;
    if !trust.trusted {
        return Err(format!("CONFIG_UNTRUSTED: {}", trust.codes.join(",")));
    }
    let text = std::fs::read_to_string(path).map_err(|e| format!("CONFIG_READ: {e}"))?;
    if text.len() > 256 * 1024 {
        return Err("CONFIG_TOO_LARGE".into());
    }
    Ok(text)
}

// --- catalogue completeness (partial) -------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum CatalogueVerdict {
    Complete,
    Incomplete,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CatalogueAssessment {
    pub verdict: CatalogueVerdict,
    pub selectable: usize,
    pub excluded: usize,
    pub reasons: Vec<String>,
}

/// Completeness is claimed only when the picker was opened, fully
/// scrolled, nothing truncated, and every row had an honest name.
/// Otherwise the verdict is incomplete/unknown — never a guess
/// that an unseen model does not exist.
pub fn assess_catalogue_completeness(
    report: &DiscoveryReport,
    picker_opened: bool,
    scroll_complete: bool,
) -> CatalogueAssessment {
    let mut reasons = Vec::new();
    if !picker_opened {
        reasons.push("picker was not opened".into());
    }
    if !scroll_complete {
        reasons.push("picker scroll did not reach the end".into());
    }
    if report.rows_truncated > 0 {
        reasons.push(format!("{} rows truncated at the catalogue bound", report.rows_truncated));
    }
    if report.unnamed_rows > 0 {
        reasons.push(format!("{} rows had no honest visible name", report.unnamed_rows));
    }
    let verdict = if !picker_opened {
        CatalogueVerdict::Unknown
    } else if reasons.is_empty() && !report.selectable.is_empty() {
        CatalogueVerdict::Complete
    } else {
        if report.selectable.is_empty() {
            reasons.push("no selectable models observed".into());
        }
        CatalogueVerdict::Incomplete
    };
    CatalogueAssessment {
        verdict,
        selectable: report.selectable.len(),
        excluded: report.excluded.len(),
        reasons,
    }
}

// --- model-test probe runner (partial) ------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeEvidence {
    pub listed_label: Option<String>,
    pub selected_label: Option<String>,
    pub answer_text: Option<String>,
    pub followup_text: Option<String>,
    pub tool_marker_text: Option<String>,
    pub coding_steps: u32,
    /// Site gate code when blocked (captcha/login/quota...).
    pub blocked_code: Option<String>,
}

pub trait ProbeTransport {
    /// `live` transports touch the real tab; fixture transports
    /// must say so and their passes are labelled fixture-only.
    fn is_live(&self) -> bool;
    fn probe(&mut self, site_id: &str, level: u8) -> Result<ProbeEvidence, String>;
}

pub struct ScriptedProbe {
    pub evidence: ProbeEvidence,
    pub calls: usize,
}

impl ProbeTransport for ScriptedProbe {
    fn is_live(&self) -> bool {
        false
    }
    fn probe(&mut self, _site_id: &str, _level: u8) -> Result<ProbeEvidence, String> {
        self.calls += 1;
        Ok(self.evidence.clone())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProbeOutcome {
    pub level: u8,
    pub status: String,
    pub effective_level: i8,
    pub fixture_only: bool,
    pub live_verified: bool,
}

/// Run one L0-L5 tier against evidence. Tier skipping is refused
/// by the claim; a live transport on a fail-closed site is refused
/// BEFORE any probe call (zero dispatch); blocked evidence records
/// Blocked, never Pass; each tier needs its own evidence shape.
pub fn run_model_test_probe<T: ProbeTransport>(
    claim: &mut ModelTestClaim,
    site_id: &str,
    expected_label: &str,
    level: u8,
    transport: &mut T,
    now_ms: i64,
) -> Result<ProbeOutcome, String> {
    checked_site(site_id)?;
    claim.can_run_tier(level, now_ms)?;
    if transport.is_live() {
        dispatch_gate(site_id, false).map_err(|r| format!("{}: {}", r.code, r.reason))?;
    }
    let evidence = transport.probe(site_id, level)?;
    let label_ok = |value: &Option<String>| {
        value.as_deref().map(str::trim) == Some(expected_label.trim())
    };
    let (status, code): (TierStatus, Option<&str>) = if let Some(blocked) = &evidence.blocked_code {
        let _ = blocked;
        (TierStatus::Blocked, Some("BROWSER_GATE_BLOCKED"))
    } else {
        let pass = match level {
            0 => label_ok(&evidence.listed_label),
            1 => label_ok(&evidence.selected_label),
            2 => evidence.answer_text.as_deref().is_some_and(|t| !t.trim().is_empty()),
            3 => evidence.followup_text.as_deref().is_some_and(|t| !t.trim().is_empty()),
            4 => evidence
                .tool_marker_text
                .as_deref()
                .is_some_and(|t| t.contains(AGENT_TOOL_CALL_OPEN) && t.contains(AGENT_TOOL_CALL_CLOSE)),
            5 => evidence.coding_steps >= 3,
            _ => false,
        };
        if pass {
            (TierStatus::Pass, None)
        } else {
            (TierStatus::Fail, Some("MODEL_TEST_EVIDENCE_MISSING"))
        }
    };
    let effective = claim.apply_tier_result(level, status, code, now_ms)?;
    Ok(ProbeOutcome {
        level,
        status: format!("{status:?}").to_ascii_lowercase(),
        effective_level: effective,
        fixture_only: !transport.is_live(),
        live_verified: false,
    })
}

// --- ops depth: doctor probe, bugs export, connections, MCP service ------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BrowserProbe {
    pub browser: String,
    pub page_tabs: usize,
    pub site_tabs: BTreeMap<String, usize>,
    pub duplicate_site_tabs: Vec<String>,
    pub one_browser: bool,
}

/// Classify a probe of the already-open browser (fixture-fed here;
/// the live call is `one_browser::probe_browser`/`list_tabs`).
/// Duplicate tabs for one site are reported, never closed.
pub fn classify_browser_probe(info: &BrowserInfo, tabs: &[TabTarget]) -> BrowserProbe {
    let mut site_tabs: BTreeMap<String, usize> = BTreeMap::new();
    for site in KNOWN_SITE_IDS {
        let count = tabs.iter().filter(|t| t.is_page() && tab_matches_site(&t.url, site)).count();
        if count > 0 {
            site_tabs.insert(site.to_string(), count);
        }
    }
    let duplicate_site_tabs = site_tabs
        .iter()
        .filter(|(_, count)| **count > 1)
        .map(|(site, _)| site.clone())
        .collect();
    BrowserProbe {
        browser: info.browser.clone(),
        page_tabs: tabs.iter().filter(|t| t.is_page()).count(),
        site_tabs,
        duplicate_site_tabs,
        one_browser: true,
    }
}

pub fn doctor_report_with_probe(
    config_error: Option<&str>,
    accounts: Option<&AccountStore>,
    bugs: Option<&BugSummary>,
    probe: Option<&BrowserProbe>,
) -> serde_json::Value {
    let mut report = doctor_report(config_error, accounts, bugs);
    report["browser_probe"] = match probe {
        Some(p) => serde_json::to_value(p).unwrap_or(serde_json::Value::Null),
        None => serde_json::json!({
            "probed": false,
            "note": "offline doctor: no browser opened; probe attaches to the already-open browser only",
        }),
    };
    report
}

/// `bugs export`: write the sanitized summary (allowlist fields
/// only, already enforced by `summarize_bug_jsonl`) atomically.
pub fn export_bugs_to_file(summary: &BugSummary, path: &Path) -> Result<PathBuf, String> {
    let text = serde_json::to_string_pretty(&summary.to_json()).unwrap();
    atomic_write_private(path, text.as_bytes())?;
    Ok(path.to_path_buf())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionRecord {
    pub site: String,
    pub account_id: Option<String>,
    pub state: String, // guest | signed-in-manual | blocked | unknown
    pub updated_ms: i64,
}

/// Harness connections registry file: site/account/state only —
/// never cookies, tokens, or page text. Unknown sites/states and
/// secret-shaped fields refuse on load.
pub fn save_connections(path: &Path, records: &[ConnectionRecord]) -> Result<(), String> {
    if records.len() > 64 {
        return Err("CONNECTIONS_TOO_MANY".into());
    }
    for record in records {
        checked_site(&record.site)?;
        if !matches!(record.state.as_str(), "guest" | "signed-in-manual" | "blocked" | "unknown") {
            return Err("CONNECTIONS_BAD_STATE".into());
        }
        if record.account_id.as_deref().is_some_and(|id| !is_uuid_v4(id)) {
            return Err("CONNECTIONS_BAD_ACCOUNT_ID".into());
        }
    }
    atomic_write_private(
        path,
        serde_json::to_string_pretty(&serde_json::json!({"version": 1, "connections": records}))
            .unwrap()
            .as_bytes(),
    )
}

pub fn load_connections(path: &Path) -> Result<Vec<ConnectionRecord>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("CONNECTIONS_READ: {e}"))?;
    if text.len() > 256 * 1024 {
        return Err("CONNECTIONS_TOO_LARGE".into());
    }
    let raw: serde_json::Value =
        serde_json::from_str(&text).map_err(|_| "CONNECTIONS_CORRUPT".to_string())?;
    let raw_text = raw.to_string();
    for forbidden in ["cookie", "password", "token", "authorization"] {
        if raw_text.to_ascii_lowercase().contains(forbidden) {
            return Err("CONNECTIONS_CONTAINS_SECRET_FIELD: refusing".into());
        }
    }
    if raw["version"].as_u64() != Some(1) {
        return Err("CONNECTIONS_BAD_VERSION".into());
    }
    let records: Vec<ConnectionRecord> = serde_json::from_value(raw["connections"].clone())
        .map_err(|_| "CONNECTIONS_CORRUPT".to_string())?;
    // Re-validate through the save rules.
    let tmp = path.with_extension("validate.tmp");
    save_connections(&tmp, &records)?;
    let _ = std::fs::remove_file(&tmp);
    Ok(records)
}

/// MCP service layer (transport stays host lane): read tools answer
/// offline; chat/model-test on fail-closed sites refuse with zero
/// dispatch; destructive accounts actions need explicit confirm.
pub fn dispatch_mcp_tool(
    name: &str,
    args: &serde_json::Value,
    accounts: Option<&AccountStore>,
    registry: &mut ConversationRegistry,
) -> Result<serde_json::Value, String> {
    let tool = resolve_mcp_tool(name).ok_or_else(|| format!("MCP_UNKNOWN_TOOL: {name}"))?;
    for required in tool.required {
        if args.get(required).is_none() {
            return Err(format!("MCP_MISSING_ARGUMENT: {required}"));
        }
    }
    let site = args["site"].as_str().unwrap_or("");
    match tool.name {
        "maxrouter_sites" => Ok(doctor_report(None, accounts, None)["sites"].clone()),
        "maxrouter_status" => {
            site_status(site).ok_or_else(|| format!("UNKNOWN_SITE: {site}"))
        }
        "maxrouter_models" => {
            let d = descriptor(site).ok_or_else(|| format!("UNKNOWN_SITE: {site}"))?;
            Ok(serde_json::json!({
                "site": site, "mapped": d.is_mapped(), "live_verified": false,
                "models": [],
                "note": "offline service layer: live picker read happens in the one tab; no model is invented",
            }))
        }
        "maxrouter_accounts" => {
            let action = args["action"].as_str().unwrap_or("");
            match action {
                "list" => Ok(serde_json::json!({
                    "accounts": accounts.map(|store| {
                        KNOWN_SITE_IDS.iter().filter_map(|s| {
                            store.accounts(s).ok().filter(|slots| !slots.is_empty()).map(|slots| {
                                serde_json::json!({"site": s, "slots": slots.iter().map(|a| {
                                    serde_json::json!({"slot": a.slot, "label": a.label, "enabled": a.enabled})
                                }).collect::<Vec<_>>()})
                            })
                        }).collect::<Vec<_>>()
                    }).unwrap_or_default(),
                })),
                "remove" | "forget" => Err(
                    "MCP_DESTRUCTIVE_CONFIRM_REQUIRED: use the CLI forget/accounts remove --confirm path"
                        .into(),
                ),
                _ => Err(format!("MCP_UNKNOWN_ACCOUNTS_ACTION: {action}")),
            }
        }
        "maxrouter_close_conversation" => {
            let id = args["conversationId"].as_str().unwrap_or("");
            match registry.close(id) {
                Ok(closed) => Ok(serde_json::json!({
                    "conversationId": id, "closed": closed, "tab_closed": false,
                    "note": "registry close only; the site tab/session is preserved",
                })),
                Err(e) => Err(e),
            }
        }
        "maxrouter_chat" | "maxrouter_model_test" => {
            // Fail-closed sites refuse here; guest sites still need
            // the host's live tab turn, which this layer never fakes.
            match dispatch_gate(site, false) {
                Err(refusal) => Err(format!(
                    "{}: {} (not_dispatched=true)",
                    refusal.code, refusal.reason
                )),
                Ok(_) => Err(
                    "MCP_LIVE_TURN_HOST_LANE: guest site is dispatchable only via the host live tab turn; nothing dispatched here"
                        .into(),
                ),
            }
        }
        _ => Err(format!("MCP_UNIMPLEMENTED: {}", tool.name)),
    }
}

// --- window planner / eviction / switch queue (partial) -------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WindowTab {
    pub site: String,
    pub target_id: String,
    pub last_used_ms: i64,
    pub busy: bool,
    pub login_gated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WindowPlan {
    pub keep: Vec<String>,
    /// Eviction candidates (LRU idle first). A plan only: closing
    /// a tab is a human/host action, never done by planning.
    pub evict_candidates: Vec<String>,
    pub over_budget: bool,
}

/// Tab budget planner for the one browser: active/busy/login-gated
/// tabs are never eviction candidates (session preservation beats
/// budget); idle tabs evict LRU-first until within budget.
pub fn plan_window(tabs: &[WindowTab], budget: usize, active_site: &str) -> WindowPlan {
    let budget = budget.clamp(1, 32);
    let mut idle: Vec<&WindowTab> = tabs
        .iter()
        .filter(|t| t.site != active_site && !t.busy && !t.login_gated)
        .collect();
    idle.sort_by_key(|t| t.last_used_ms);
    let excess = tabs.len().saturating_sub(budget);
    let evict: Vec<String> = idle.iter().take(excess).map(|t| t.target_id.clone()).collect();
    WindowPlan {
        keep: tabs
            .iter()
            .filter(|t| !evict.contains(&t.target_id))
            .map(|t| t.target_id.clone())
            .collect(),
        over_budget: tabs.len() - evict.len() > budget,
        evict_candidates: evict,
    }
}

/// Bounded dedup switch queue: first request wins order, repeats
/// collapse, overflow refuses instead of dropping silently.
#[derive(Debug, Default)]
pub struct SwitchQueue {
    queue: Vec<String>,
}

impl SwitchQueue {
    pub fn enqueue(&mut self, site_id: &str) -> Result<usize, String> {
        checked_site(site_id)?;
        if let Some(pos) = self.queue.iter().position(|s| s == site_id) {
            return Ok(pos);
        }
        if self.queue.len() >= 8 {
            return Err("SWITCH_QUEUE_FULL".into());
        }
        self.queue.push(site_id.to_string());
        Ok(self.queue.len() - 1)
    }
    pub fn next(&mut self) -> Option<String> {
        if self.queue.is_empty() {
            None
        } else {
            Some(self.queue.remove(0))
        }
    }
}

// --- preflight / pacing / deadline (partials) ------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "decision", rename_all = "kebab-case")]
pub enum PreflightDecision {
    Dispatch,
    WaitPacing { retry_after_ms: i64 },
    WaitHuman { code: String },
    Refuse { code: String },
}

/// Pre-dispatch gate: dispatch gate + page state + pacing + queue
/// bound, in that order. Login/captcha/quota wait for the human;
/// pacing waits; nothing retries or switches automatically.
pub fn preflight_dispatch(
    site_id: &str,
    page_state: PageState,
    last_dispatch_ms: Option<i64>,
    now_ms: i64,
    min_interval_ms: i64,
    queue_len: usize,
) -> PreflightDecision {
    if let Err(refusal) = dispatch_gate(site_id, false) {
        return PreflightDecision::Refuse { code: refusal.code.to_string() };
    }
    match page_state {
        PageState::Ready => {}
        PageState::LoginRequired => {
            return PreflightDecision::WaitHuman { code: "LOGIN_GATED_MANUAL_SIGNIN_REQUIRED".into() }
        }
        PageState::Captcha | PageState::SecurityVerification => {
            return PreflightDecision::WaitHuman { code: "BROWSER_CAPTCHA_REQUIRED".into() }
        }
        PageState::QuotaExhausted => {
            return PreflightDecision::WaitHuman { code: "BROWSER_QUOTA_EXHAUSTED".into() }
        }
        PageState::RateLimited => {
            return PreflightDecision::WaitPacing { retry_after_ms: 60_000 }
        }
        PageState::OffSite | PageState::Unknown => {
            return PreflightDecision::Refuse { code: "PAGE_STATE_NOT_READY".into() }
        }
    }
    if queue_len > 16 {
        return PreflightDecision::Refuse { code: "DISPATCH_QUEUE_FULL".into() };
    }
    if let Some(last) = last_dispatch_ms {
        let wait = last + min_interval_ms.clamp(0, 600_000) - now_ms;
        if wait > 0 {
            return PreflightDecision::WaitPacing { retry_after_ms: wait };
        }
    }
    PreflightDecision::Dispatch
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DeadlineBudget {
    pub turn_deadline_ms: i64,
    pub queue_timeout_ms: i64,
    pub captcha_credit_ms: i64,
}

/// Turn deadline with queue timeout and capped human-check credit:
/// time Ali spends solving a check extends the deadline (capped),
/// it never triggers a resend of an uncertain turn.
pub fn turn_deadline_budget(
    base_ms: i64,
    queued_ms: i64,
    captcha_pause_ms: i64,
) -> Result<DeadlineBudget, String> {
    if !(5_000..=1_800_000).contains(&base_ms) || queued_ms < 0 || captcha_pause_ms < 0 {
        return Err("DEADLINE_INVALID_INPUT".into());
    }
    let captcha_credit_ms = captcha_pause_ms.min(600_000);
    Ok(DeadlineBudget {
        turn_deadline_ms: base_ms + captcha_credit_ms,
        queue_timeout_ms: (base_ms / 2).max(5_000),
        captcha_credit_ms,
    })
    .map(|budget| {
        let _ = queued_ms;
        budget
    })
}

// --- navigation codes (partial) ---------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum NavigationVerdict {
    AllowedSite,
    AllowedLoginHost,
    OffSiteRefused,
    DowngradeRefused,
}

/// Allowed navigation inside the one tab: the site's https host
/// (or subdomain) and known manual-login hosts only.
pub fn classify_navigation(site_id: &str, url: &str) -> NavigationVerdict {
    if url.to_ascii_lowercase().starts_with("http://") {
        return NavigationVerdict::DowngradeRefused;
    }
    if tab_matches_site(url, site_id) {
        return NavigationVerdict::AllowedSite;
    }
    match url_host(url).as_deref() {
        Some("accounts.google.com") | Some("login.microsoftonline.com") => {
            NavigationVerdict::AllowedLoginHost
        }
        _ => NavigationVerdict::OffSiteRefused,
    }
}

pub fn navigation_failure_code(error_text: &str) -> &'static str {
    let lower = error_text.to_ascii_lowercase();
    if lower.contains("err_name_not_resolved") || lower.contains("dns") {
        "NAV_DNS_FAILED"
    } else if lower.contains("err_connection_timed_out") || lower.contains("timeout") {
        "NAV_TIMEOUT"
    } else if lower.contains("err_cert") || lower.contains("ssl") {
        "NAV_TLS_FAILED"
    } else if lower.contains("err_aborted") {
        "NAV_ABORTED"
    } else if lower.contains("418") {
        "BROWSER_HTTP_418"
    } else if lower.contains("429") {
        "BROWSER_HTTP_429"
    } else {
        "NAV_FAILED_UNKNOWN"
    }
}

// --- structural fingerprint / locator proposals (partial) -------------------

/// Value-free structural fingerprint of a perception: role/name/
/// state multiset. Drift in this hash means the surface changed;
/// typed values and page text never enter it.
pub fn structural_fingerprint(perception: &Perception) -> String {
    let mut parts: Vec<String> = perception
        .elements
        .iter()
        .map(|el| format!("{}|{}|{}|{}", el.role, el.name, el.visible, el.enabled))
        .collect();
    parts.sort();
    evidence_hash(parts.join("\n").as_bytes())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LocatorProposal {
    pub role: String,
    pub name: String,
}

/// A proposed locator is valid only if it matches exactly one
/// visible, enabled, non-sensitive element. Ambiguity refuses —
/// proposals are reviewed evidence, never guessed selectors.
pub fn validate_locator_proposal(
    perception: &Perception,
    proposal: &LocatorProposal,
) -> Result<String, String> {
    if proposal.role.is_empty() || proposal.name.trim().is_empty() || proposal.name.len() > 200 {
        return Err("LOCATOR_PROPOSAL_INVALID".into());
    }
    let matches: Vec<&str> = perception
        .elements
        .iter()
        .filter(|el| {
            el.visible
                && el.enabled
                && !el.is_sensitive()
                && el.role.eq_ignore_ascii_case(&proposal.role)
                && el.name.trim().eq_ignore_ascii_case(proposal.name.trim())
        })
        .map(|el| el.ref_id.as_str())
        .collect();
    match matches.as_slice() {
        [only] => Ok(only.to_string()),
        [] => Err("LOCATOR_PROPOSAL_NOT_FOUND".into()),
        _ => Err("LOCATOR_PROPOSAL_AMBIGUOUS: refusing to guess".into()),
    }
}

// --- browser-use integration -------------------------------------------------

/// Fail-closed browser-use policy for a website tab: read-only
/// unless the dispatch gate passes, host allowlist pinned to the
/// site, risky actions always need the human. Login-gated and
/// unmapped sites can be observed (mapping evidence) but never
/// acted on by browser-use.
pub fn browser_use_site_policy(site_id: &str) -> Result<BrowserUsePolicy, String> {
    let d = descriptor(site_id).ok_or_else(|| format!("UNKNOWN_SITE: {site_id}"))?;
    let host = url_host(d.documented_url).ok_or("SITE_HOST_MISSING")?;
    let dispatchable = dispatch_gate(site_id, false).is_ok();
    Ok(BrowserUsePolicy {
        approval_mode: if dispatchable {
            ApprovalMode::ConfirmRisky
        } else {
            ApprovalMode::ReadOnly
        },
        allowed_host_suffixes: vec![host],
        blocked_host_suffixes: Vec::new(),
        allow_http_loopback: false,
        max_steps: 50,
        max_retries_per_step: 0, // exactly-once: no blind action retry on site tabs
        max_consecutive_failures: 3,
        stuck_threshold: 3,
        screenshot_each_step: true,
        retry_delay_millis: 0,
    }
    .bounded())
}

/// Combined read-only inspection of a site perception: inventory
/// (arena-shaped for every site), fingerprint, gate verdict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SiteInspection {
    pub site: String,
    pub fingerprint: String,
    pub inventory: ArenaInventory,
    pub dispatch_allowed: bool,
    pub fail_closed_code: Option<String>,
    pub live_verified: bool,
}

pub fn inspect_site_perception(site_id: &str, perception: &Perception) -> Result<SiteInspection, String> {
    checked_site(site_id)?;
    let gate = dispatch_gate(site_id, false);
    Ok(SiteInspection {
        site: site_id.to_string(),
        fingerprint: structural_fingerprint(perception),
        inventory: inspect_arena_perception(perception),
        dispatch_allowed: gate.is_ok(),
        fail_closed_code: gate.err().map(|r| r.code.to_string()),
        live_verified: false,
    })
}

/// Read-only inspect loop (`inspect <site>`): observe -> inventory
/// -> propose -> human review. There is no act step by design.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum InspectStep {
    Observe,
    Inventory,
    Propose,
    HumanReview,
    Done,
}

#[derive(Debug)]
pub struct InspectSession {
    pub site: String,
    pub step: InspectStep,
    pub fingerprint: Option<String>,
}

impl InspectSession {
    pub fn new(site_id: &str) -> Result<Self, String> {
        checked_site(site_id)?;
        Ok(Self { site: site_id.to_string(), step: InspectStep::Observe, fingerprint: None })
    }

    pub fn advance(&mut self, perception: Option<&Perception>) -> Result<InspectStep, String> {
        self.step = match self.step {
            InspectStep::Observe => {
                let perception = perception.ok_or("INSPECT_NEEDS_PERCEPTION")?;
                self.fingerprint = Some(structural_fingerprint(perception));
                InspectStep::Inventory
            }
            InspectStep::Inventory => InspectStep::Propose,
            InspectStep::Propose => InspectStep::HumanReview,
            InspectStep::HumanReview => InspectStep::Done,
            InspectStep::Done => return Err("INSPECT_ALREADY_DONE".into()),
        };
        Ok(self.step)
    }
}

#[cfg(test)]
mod wave18_tests {
    use super::*;
    use crate::browser_use::{DomElement, Viewport};
    use crate::drivers::{AgentField, AgentFieldType};
    use crate::ops::summarize_bug_jsonl;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "unified-website-wave18-{tag}-{}-{}",
            std::process::id(),
            &evidence_hash(tag.as_bytes())[..8]
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn element(role: &str, name: &str) -> DomElement {
        DomElement {
            ref_id: "e0".into(),
            backend_node_id: None,
            role: role.into(),
            name: name.into(),
            tag: None,
            input_type: None,
            value: None,
            href: None,
            states: vec![],
            rect: None,
            visible: true,
            enabled: true,
            editable: role == "textbox",
            opens_new_tab: false,
            depth: 0,
        }
    }

    fn arena_perception() -> Perception {
        Perception::new(
            "https://arena.ai/",
            "Arena",
            Viewport::default(),
            (0.0, 0.0),
            None,
            vec![
                element("button", "Text"),
                element("button", "Code"),
                element("button", "Side by Side"),
                element("option", "Model Alpha"),
                element("option", "Model Beta"),
                element("textbox", "Message Arena"),
                element("button", "Sign in"),
            ],
            "",
        )
    }

    #[test]
    fn wave18_forget_profile_and_mapping() {
        let base = temp_dir("forget");
        let uuid = stable_account_id("gemma", 1, 1_700_000_000_000).unwrap();
        let dir = register_profile(&base, "gemma", &uuid, "account").unwrap();
        std::fs::write(dir.join("Cookies"), b"fixture").unwrap();
        // No confirm, no deletion.
        assert!(forget_profile(&base, "gemma", &uuid, false).is_err());
        assert!(dir.exists());
        // Wrong site cannot delete it.
        assert!(forget_profile(&base, "duckai", &uuid, true).unwrap().already_absent);
        assert!(dir.exists());
        let report = forget_profile(&base, "gemma", &uuid, true).unwrap();
        assert!(report.removed && !dir.exists());
        assert!(forget_profile(&base, "gemma", &uuid, true).unwrap().already_absent);
        // Mapping profile + unmarked dir refusal.
        let mapping = register_profile(&base, "arena", "mapping", "mapping").unwrap();
        assert!(forget_mapping_profile(&base, "arena", true).unwrap().removed);
        assert!(!mapping.exists());
        let unmarked = base.join("website-profiles").join("gemma").join(&uuid);
        std::fs::create_dir_all(&unmarked).unwrap();
        assert!(forget_profile(&base, "gemma", &uuid, true).is_err());
        assert!(unmarked.exists(), "unmarked directory must survive");
        assert!(forget_profile(&base, "gemma", "../escape", true).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn wave18_stable_ids_leases_routing() {
        let mut store = AccountStore::new();
        store.add_account("gemma", "Main").unwrap();
        store.add_account("gemma", "Second").unwrap();
        let migrated = migrate_legacy_accounts(&store, 42).unwrap();
        assert_eq!(migrated.len(), 2);
        assert!(migrated.iter().all(|a| is_uuid_v4(&a.id)));
        assert_eq!(migrated, migrate_legacy_accounts(&store, 42).unwrap(), "idempotent");
        assert_ne!(migrated[0].id, migrated[1].id);
        let mut leases = LeaseManager::default();
        leases.acquire(&migrated[0].id, "holder-a", 1_000, 60_000).unwrap();
        assert!(leases.acquire(&migrated[0].id, "holder-b", 2_000, 60_000).is_err());
        assert!(leases.acquire(&migrated[0].id, "holder-b", 100_000, 60_000).is_ok(), "expired takeover");
        assert!(!leases.release(&migrated[0].id, "holder-a"));
        assert!(leases.release(&migrated[0].id, "holder-b"));
        // Routing: active only, pacing waits, blocked needs explicit switch.
        assert!(matches!(
            route_account(&migrated, "gemma", None, &[], None, 10_000, 1_000),
            RouteDecision::Select { slot: 1, .. }
        ));
        assert!(matches!(
            route_account(&migrated, "gemma", None, &[], Some(9_500), 10_000, 1_000),
            RouteDecision::WaitPacing { retry_after_ms: 500 }
        ));
        match route_account(&migrated, "gemma", Some("BROWSER_QUOTA_EXHAUSTED"), &[], None, 0, 0) {
            RouteDecision::NeedsExplicitSwitch { candidates, .. } => {
                assert_eq!(candidates, vec![migrated[1].id.clone()])
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn wave18_arena_inventory_lifecycle() {
        let perception = arena_perception();
        let inv = inspect_arena_perception(&perception);
        assert!(inv.sections_seen.contains(&"text".to_string()));
        assert!(inv.model_labels.contains(&"Model Alpha".to_string()));
        assert!(inv.composer_visible && inv.login_visible);
        assert!(!inv.dispatch_allowed && !inv.live_verified);
        let plan = arena_clear_plan(&inv);
        assert!(plan.requires_human_confirm && !plan.executed);
        match evaluate_arena_lifecycle(&inv, ArenaSection::Text, 1_000) {
            ArenaLifecycle::CandidateObserved { resume_token, expires_ms, .. } => {
                assert!(verify_arena_resume(&inv, ArenaSection::Text, &resume_token, expires_ms, 2_000).is_ok());
                assert!(verify_arena_resume(&inv, ArenaSection::Code, &resume_token, expires_ms, 2_000).is_err());
                assert!(verify_arena_resume(&inv, ArenaSection::Text, &resume_token, expires_ms, expires_ms + 1).is_err());
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            evaluate_arena_lifecycle(&inv, ArenaSection::SideBySide, 0),
            ArenaLifecycle::FailClosed { .. }
        ));
        let mut captcha = inv.clone();
        captcha.captcha_visible = true;
        assert!(matches!(
            evaluate_arena_lifecycle(&captcha, ArenaSection::Text, 0),
            ArenaLifecycle::WaitHuman { .. }
        ));
    }

    #[test]
    fn wave18_turn_pair_and_confirmation() {
        let before = turn_pair_snapshot(&["hi"], &["hello"]);
        let after = turn_pair_snapshot(&["hi", "again"], &["hello", "world"]);
        assert!(prove_turn_pair(&before, &after, "again", "world").is_ok());
        let dup = turn_pair_snapshot(&["hi", "again"], &["hello", "hello"]);
        assert!(prove_turn_pair(&before, &dup, "again", "hello").is_err());
        let extra = turn_pair_snapshot(&["hi", "again"], &["hello", "world", "extra"]);
        assert!(prove_turn_pair(&before, &extra, "again", "extra").is_err());

        let mut session =
            ConfirmationSession::new("arena", Some(2), "fixture-token-123456", 0, 60_000).unwrap();
        let html = session.render_html();
        assert!(html.contains("Arena") && !html.contains("fixture-token"));
        assert!(session.decide("wrong-token-123456", true, 1_000).is_err());
        assert_eq!(
            session.decide("fixture-token-123456", true, 1_000).unwrap(),
            ConfirmationState::Confirmed
        );
        assert!(session.decide("fixture-token-123456", true, 2_000).is_err(), "one-time");
    }

    #[test]
    fn wave18_chunking_spill_compaction() {
        let text = "x".repeat(5_000);
        let (descriptor, chunks) = chunk_tool_result("call-1", &text, 1_000).unwrap();
        assert_eq!(descriptor.total_chunks, 5);
        assert!(!descriptor.inline);
        let mut assembler = ChunkAssembler::new(descriptor.clone());
        for chunk in chunks.iter().rev() {
            assembler.ack(chunk).unwrap();
        }
        assert_eq!(assembler.finish().unwrap(), text);
        let mut partial = ChunkAssembler::new(descriptor);
        partial.ack(&chunks[0]).unwrap();
        assert!(partial.finish().is_err());
        let mut forged = chunks[1].clone();
        forged.text = "forged".into();
        assert!(partial.ack(&forged).is_err());

        let hashes: Vec<String> = (0..10).map(|i| evidence_hash(format!("turn{i}").as_bytes())).collect();
        assert!(plan_compaction(&hashes, 3, false).is_err(), "explicit only");
        let plan = plan_compaction(&hashes, 3, true).unwrap();
        assert!(verify_compaction_rollover(&plan, "summary", 7, &hashes[7..], &hashes).is_ok());
        assert!(verify_compaction_rollover(&plan, "summary", 6, &hashes[7..], &hashes).is_err());
        assert!(verify_compaction_rollover(&plan, "summary", 7, &hashes[6..9], &hashes).is_err());
    }

    #[test]
    fn wave18_guards_checkpoint_registry_stall() {
        let tools = vec![AgentToolDef::new(
            "read_file",
            &["path"],
            vec![AgentField::new("path", AgentFieldType::String)],
        )];
        assert!(audit_agent_reply("I ran the tool and tests passed.", &tools)
            .iter()
            .any(|f| f.code == "AGENT_PROSE_TOOL_CLAIM"));
        assert!(audit_agent_reply("[[tool_call]] {}", &tools)
            .iter()
            .any(|f| f.code == "AGENT_MARKER_DRIFT"));
        assert!(audit_agent_reply("Plain answer.", &tools).is_empty());
        let bad_schema = vec![AgentToolDef::new("x", &["missing"], vec![])];
        assert!(!audit_tool_schema(&bad_schema).is_empty());

        let snapshot = AgentLoopSnapshot {
            site: "gemma".into(),
            conversation_id: "conv-1".into(),
            tools_hash: "tools-hash".into(),
            expected_turn: 3,
            steps: 2,
            repairs_used: 0,
            state: "awaiting-reply".into(),
            pending: None,
            history_hashes: vec!["abc".into()],
            history_results: vec![],
            guidance_hash: None,
        };
        let dir = temp_dir("checkpoint");
        let path = save_checkpoint(&dir, &snapshot, 1_000).unwrap();
        assert!(load_checkpoint(&path, "gemma", "conv-1", "tools-hash").is_ok());
        assert!(load_checkpoint(&path, "duckai", "conv-1", "tools-hash").is_err());
        let raw = std::fs::read_to_string(&path).unwrap().replace("conv-1", "conv-2");
        std::fs::write(&path, raw).unwrap();
        assert!(load_checkpoint(&path, "gemma", "conv-2", "tools-hash").is_err(), "tamper");
        let _ = std::fs::remove_dir_all(&dir);

        let mut registry = ConversationRegistry::default();
        registry.register("gemma", "c1").unwrap();
        assert!(registry.register("duckai", "c1").is_err());
        assert!(registry.close("c1").unwrap());
        assert!(!registry.close("c1").unwrap());
        assert!(registry.register("gemma", "c1").is_err(), "no id reuse");
        assert!(conversation_scope_agrees("gemma", "c1", "gemma", "c1"));
        assert!(!conversation_scope_agrees("gemma", "c1", "duckai", "c1"));

        let stall = plan_stall_resume(AgentSiteStop::Challenge, None);
        assert!(stall.resumable && !stall.auto_retry && stall.switch_to.is_none());
        assert_eq!(
            plan_stall_resume(AgentSiteStop::Quota, Some("duckai")).switch_to.as_deref(),
            Some("duckai")
        );
    }

    #[test]
    fn wave18_config_trust_catalogue_probe() {
        assert!(assess_config_trust(false, 0o600, Some(1000), Some(1000)).trusted);
        assert!(!assess_config_trust(true, 0o600, None, None).trusted);
        assert!(!assess_config_trust(false, 0o666, None, None).trusted);
        assert!(!assess_config_trust(false, 0o600, Some(0), Some(1000)).trusted);
        let dir = temp_dir("config");
        let path = dir.join("browser.json");
        std::fs::write(&path, "{}").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        assert_eq!(read_trusted_config(&path).unwrap(), "{}");
        let _ = std::fs::remove_dir_all(&dir);

        let report = DiscoveryReport {
            selectable: vec!["Model Alpha".into()],
            ..Default::default()
        };
        assert_eq!(
            assess_catalogue_completeness(&report, true, true).verdict,
            CatalogueVerdict::Complete
        );
        assert_eq!(
            assess_catalogue_completeness(&report, true, false).verdict,
            CatalogueVerdict::Incomplete
        );
        assert_eq!(
            assess_catalogue_completeness(&report, false, false).verdict,
            CatalogueVerdict::Unknown
        );

        let mut claim =
            ModelTestClaim::new("ui2-0123456789abcdef0123456789abcdef").unwrap();
        let mut probe = ScriptedProbe {
            evidence: ProbeEvidence {
                listed_label: Some("Model Alpha".into()),
                selected_label: Some("Model Alpha".into()),
                answer_text: Some("answer".into()),
                followup_text: Some("followup".into()),
                tool_marker_text: Some(format!(
                    "{AGENT_TOOL_CALL_OPEN}{{}} {AGENT_TOOL_CALL_CLOSE}"
                )),
                coding_steps: 3,
                blocked_code: None,
            },
            calls: 0,
        };
        assert!(run_model_test_probe(&mut claim, "gemma", "Model Alpha", 1, &mut probe, 0).is_err(), "no skip");
        for level in 0..=5u8 {
            let outcome =
                run_model_test_probe(&mut claim, "gemma", "Model Alpha", level, &mut probe, 1_000)
                    .unwrap();
            assert!(outcome.fixture_only && !outcome.live_verified);
        }
        assert_eq!(claim.effective_level(2_000), 5);
        let mut blocked = ScriptedProbe {
            evidence: ProbeEvidence {
                listed_label: None,
                selected_label: None,
                answer_text: None,
                followup_text: None,
                tool_marker_text: None,
                coding_steps: 0,
                blocked_code: Some("BROWSER_CAPTCHA_REQUIRED".into()),
            },
            calls: 0,
        };
        let mut claim2 =
            ModelTestClaim::new("ui2-0123456789abcdef0123456789abcdef").unwrap();
        let outcome =
            run_model_test_probe(&mut claim2, "arena", "Model Alpha", 0, &mut blocked, 0).unwrap();
        assert_eq!(outcome.status, "blocked");
        assert_eq!(claim2.effective_level(0), -1, "blocked is never a pass");
    }

    #[test]
    fn wave18_ops_doctor_bugs_connections_mcp() {
        let info = BrowserInfo { browser: "Chrome/120".into(), web_socket_debugger_url: None };
        let tab = |id: &str, url: &str| TabTarget {
            id: id.into(),
            kind: "page".into(),
            title: String::new(),
            url: url.into(),
            web_socket_debugger_url: None,
        };
        let probe = classify_browser_probe(
            &info,
            &[tab("1", "https://duck.ai/"), tab("2", "https://duck.ai/chat"), tab("3", "https://gemmaai.online/chat")],
        );
        assert_eq!(probe.duplicate_site_tabs, vec!["duckai".to_string()]);
        let report = doctor_report_with_probe(None, None, None, Some(&probe));
        assert_eq!(report["browser_probe"]["one_browser"], true);
        assert!(doctor_report_with_probe(None, None, None, None)["browser_probe"]["probed"] == false);

        let dir = temp_dir("ops");
        let summary = summarize_bug_jsonl(
            "{\"site\":\"duckai\",\"operation\":\"chat\",\"outcome\":\"failure\",\"code\":\"BROWSER_HTTP_418\",\"prompt\":\"secret\"}\n",
        );
        let exported = export_bugs_to_file(&summary, &dir.join("bugs.json")).unwrap();
        let text = std::fs::read_to_string(&exported).unwrap();
        assert!(text.contains("BROWSER_HTTP_418") && !text.contains("secret"));

        let records = vec![ConnectionRecord {
            site: "gemma".into(),
            account_id: Some(stable_account_id("gemma", 1, 1).unwrap()),
            state: "guest".into(),
            updated_ms: 1,
        }];
        let path = dir.join("connections.json");
        save_connections(&path, &records).unwrap();
        assert_eq!(load_connections(&path).unwrap(), records);
        std::fs::write(&path, "{\"version\":1,\"connections\":[{\"site\":\"gemma\",\"account_id\":null,\"state\":\"guest\",\"updated_ms\":1,\"cookie\":\"x\"}]}").unwrap();
        assert!(load_connections(&path).is_err());
        let _ = std::fs::remove_dir_all(&dir);

        let mut registry = ConversationRegistry::default();
        registry.register("gemma", "c1").unwrap();
        let closed = dispatch_mcp_tool(
            "multiverse_close_conversation",
            &serde_json::json!({"site": "gemma", "conversationId": "c1", "agent": "a"}),
            None,
            &mut registry,
        )
        .unwrap();
        assert_eq!(closed["tab_closed"], false);
        assert!(dispatch_mcp_tool(
            "maxrouter_chat",
            &serde_json::json!({"site": "arena", "model": "m", "conversationId": "c2", "agent": "a", "messages": []}),
            None,
            &mut registry,
        )
        .is_err());
        assert!(dispatch_mcp_tool("maxrouter_shell", &serde_json::json!({}), None, &mut registry).is_err());
        assert_eq!(
            dispatch_mcp_tool("maxrouter_status", &serde_json::json!({"site": "arena"}), None, &mut registry)
                .unwrap()["live_verified"],
            false
        );
    }

    #[test]
    fn wave18_window_preflight_navigation_fingerprint_browser_use() {
        let tabs = vec![
            WindowTab { site: "gemma".into(), target_id: "t1".into(), last_used_ms: 100, busy: false, login_gated: false },
            WindowTab { site: "duckai".into(), target_id: "t2".into(), last_used_ms: 50, busy: false, login_gated: false },
            WindowTab { site: "arena".into(), target_id: "t3".into(), last_used_ms: 10, busy: false, login_gated: true },
            WindowTab { site: "deepseek".into(), target_id: "t4".into(), last_used_ms: 5, busy: true, login_gated: false },
        ];
        let plan = plan_window(&tabs, 3, "gemma");
        assert_eq!(plan.evict_candidates, vec!["t2".to_string()], "LRU idle only");
        assert!(!plan.over_budget);
        let mut queue = SwitchQueue::default();
        assert_eq!(queue.enqueue("gemma").unwrap(), 0);
        assert_eq!(queue.enqueue("gemma").unwrap(), 0, "dedup");
        assert_eq!(queue.next().as_deref(), Some("gemma"));

        assert_eq!(
            preflight_dispatch("gemma", PageState::Ready, None, 0, 0, 0),
            PreflightDecision::Dispatch
        );
        assert!(matches!(
            preflight_dispatch("arena", PageState::Ready, None, 0, 0, 0),
            PreflightDecision::Refuse { .. }
        ));
        assert!(matches!(
            preflight_dispatch("gemma", PageState::Captcha, None, 0, 0, 0),
            PreflightDecision::WaitHuman { .. }
        ));
        let budget = turn_deadline_budget(120_000, 5_000, 900_000).unwrap();
        assert_eq!(budget.captcha_credit_ms, 600_000, "capped credit");

        assert_eq!(classify_navigation("duckai", "https://duck.ai/chat"), NavigationVerdict::AllowedSite);
        assert_eq!(classify_navigation("duckai", "http://duck.ai/"), NavigationVerdict::DowngradeRefused);
        assert_eq!(
            classify_navigation("arena", "https://accounts.google.com/signin"),
            NavigationVerdict::AllowedLoginHost
        );
        assert_eq!(classify_navigation("duckai", "https://evil.example/"), NavigationVerdict::OffSiteRefused);
        assert_eq!(navigation_failure_code("net::ERR_NAME_NOT_RESOLVED"), "NAV_DNS_FAILED");
        assert_eq!(navigation_failure_code("HTTP 418"), "BROWSER_HTTP_418");

        let perception = arena_perception();
        let fingerprint = structural_fingerprint(&perception);
        assert_eq!(fingerprint, structural_fingerprint(&arena_perception()));
        assert!(validate_locator_proposal(
            &perception,
            &LocatorProposal { role: "option".into(), name: "Model Alpha".into() }
        )
        .is_ok());
        assert!(validate_locator_proposal(
            &perception,
            &LocatorProposal { role: "button".into(), name: "Missing".into() }
        )
        .is_err());

        // Browser-use integration: guest dispatchable, arena read-only.
        assert_eq!(browser_use_site_policy("gemma").unwrap().approval_mode, ApprovalMode::ConfirmRisky);
        let arena_policy = browser_use_site_policy("arena").unwrap();
        assert_eq!(arena_policy.approval_mode, ApprovalMode::ReadOnly);
        assert_eq!(arena_policy.allowed_host_suffixes, vec!["arena.ai".to_string()]);
        assert_eq!(arena_policy.max_retries_per_step, 0);
        let inspection = inspect_site_perception("arena", &perception).unwrap();
        assert!(!inspection.dispatch_allowed && !inspection.live_verified);
        assert!(inspection.fail_closed_code.is_some());

        let mut session = InspectSession::new("arena").unwrap();
        assert_eq!(session.advance(Some(&perception)).unwrap(), InspectStep::Inventory);
        assert_eq!(session.advance(None).unwrap(), InspectStep::Propose);
        assert_eq!(session.advance(None).unwrap(), InspectStep::HumanReview);
        assert_eq!(session.advance(None).unwrap(), InspectStep::Done);
        assert!(session.advance(None).is_err());
    }
}

// =====================================================================
// Wave 19 depth: partial halves fillable locally (fixture-proven).
//
// Picker select planning/verification, gate detection depth,
// locator-set validation, connect execution against a fixture
// transport, MCP JSON-RPC transport types + checkpoint-attributed
// status, isolated-profile launch planning, rename header/route
// compat, arena section-switch planning. One-browser rule
// throughout: a second browser identity refuses, login/CAPTCHA
// waits for the human, gated sites refuse before any transport
// call, and `live_verified` stays false everywhere — fixture
// execution is never a live turn.
// =====================================================================

// --- picker discovery / select plan / verify (partial) -----------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PickerOption {
    pub ref_id: String,
    pub label: String,
    pub selected: bool,
    pub disabled: bool,
}

/// Parse picker options from a perception: radio / menuitem /
/// option roles only, visible, non-sensitive, label-bounded.
/// Selected state comes from element states (`checked`/`selected`/
/// `aria-checked`/`aria-selected`), never guessed from styling.
pub fn parse_picker_options(perception: &Perception) -> Vec<PickerOption> {
    perception
        .elements
        .iter()
        .filter(|el| {
            el.visible
                && !el.is_sensitive()
                && matches!(
                    el.role.to_ascii_lowercase().as_str(),
                    "radio" | "menuitem" | "menuitemradio" | "option"
                )
                && !el.name.trim().is_empty()
                && el.name.len() <= 200
        })
        .map(|el| PickerOption {
            ref_id: el.ref_id.clone(),
            label: el.name.trim().to_string(),
            selected: el.states.iter().any(|s| {
                matches!(
                    s.to_ascii_lowercase().as_str(),
                    "checked" | "selected" | "aria-checked" | "aria-selected" | "true"
                )
            }),
            disabled: !el.enabled,
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PickerSelectPlan {
    pub site: String,
    pub picker_kind: String,
    pub exact_label: String,
    pub option_ref: String,
    pub already_selected: bool,
    pub steps: Vec<String>,
    pub live_verified: bool,
}

/// Plan selecting an exact model label in the site picker.
/// Fail-closed: gated/unmapped sites, unmapped picker kinds,
/// absent/ambiguous/disabled labels all refuse — a near-match is
/// never substituted for the requested model.
pub fn plan_picker_select(
    site_id: &str,
    perception: &Perception,
    exact_label: &str,
) -> Result<PickerSelectPlan, String> {
    let d = descriptor(site_id).ok_or_else(|| format!("UNKNOWN_SITE: {site_id}"))?;
    dispatch_gate(site_id, false)
        .map_err(|r| format!("{}: {} (not_dispatched=true)", r.code, r.reason))?;
    let picker_kind = match d.picker {
        PickerKind::Radio => "radio",
        PickerKind::CustomMenu => "custom-menu",
        PickerKind::ToggleModes => {
            return Err(
                "PICKER_TOGGLE_MODES: signed-in toggle combinations only; no picker select plan"
                    .into(),
            )
        }
        PickerKind::Unmapped => {
            return Err("PICKER_UNMAPPED: no reviewed picker; refusing to guess".into())
        }
    };
    if exact_label.trim().is_empty() || exact_label.len() > 200 {
        return Err("PICKER_LABEL_INVALID".into());
    }
    let options = parse_picker_options(perception);
    let matches: Vec<&PickerOption> =
        options.iter().filter(|o| o.label == exact_label.trim()).collect();
    let option = match matches.as_slice() {
        [only] => *only,
        [] => {
            return Err(format!(
                "PICKER_LABEL_NOT_FOUND: '{exact_label}' not among {} visible options; no substitution",
                options.len()
            ))
        }
        _ => return Err("PICKER_LABEL_AMBIGUOUS: refusing to guess".into()),
    };
    if option.disabled {
        return Err("PICKER_OPTION_DISABLED".into());
    }
    Ok(PickerSelectPlan {
        site: site_id.to_string(),
        picker_kind: picker_kind.into(),
        exact_label: exact_label.trim().to_string(),
        option_ref: option.ref_id.clone(),
        already_selected: option.selected,
        steps: vec![
            format!("open the {picker_kind} picker in the one already-open tab"),
            format!("click option ref {} labelled exactly '{exact_label}'", option.ref_id),
            "re-perceive and verify the selected label matches exactly before dispatch".into(),
            "on any mismatch stop: never send with a substituted model".into(),
        ],
        live_verified: false,
    })
}

/// Verify the picker now shows exactly the expected selected
/// label. Zero or multiple selected options refuse.
pub fn verify_picker_selection(
    perception: &Perception,
    expected_label: &str,
) -> Result<bool, String> {
    let selected: Vec<PickerOption> =
        parse_picker_options(perception).into_iter().filter(|o| o.selected).collect();
    match selected.as_slice() {
        [only] => Ok(only.label == expected_label.trim()),
        [] => Err("PICKER_NONE_SELECTED: cannot verify selection".into()),
        _ => Err("PICKER_MULTIPLE_SELECTED: refusing to guess which model is active".into()),
    }
}

// --- gate detection depth (partial) -------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum GateKind {
    None,
    Captcha,
    Login,
    Quota,
    RateLimited,
    SignupTrial,
    TermsVerification,
    HumanDialog,
    OwnerDecision,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GateVerdict {
    pub site: String,
    pub kind: GateKind,
    pub code: String,
    /// wait-human | refuse-owner-decision | proceed
    pub action: String,
    pub proceed_allowed: bool,
    /// Bounded matched signal names (never raw page text dumps).
    pub signals: Vec<String>,
    pub live_verified: bool,
}

/// Classify the gate on a perceived page from bounded structural
/// signals (element names + text excerpt keywords). Detection
/// only: CAPTCHA/login/quota wait for the human, signup/terms
/// entry gates need the owner's decision, nothing is bypassed.
pub fn classify_gate(site_id: &str, perception: &Perception) -> Result<GateVerdict, String> {
    checked_site(site_id)?;
    let mut haystack = perception.text_excerpt.to_ascii_lowercase();
    for el in &perception.elements {
        haystack.push('\n');
        haystack.push_str(&el.name.to_ascii_lowercase());
        haystack.push(' ');
        haystack.push_str(&el.role.to_ascii_lowercase());
    }
    let has = |needles: &[&str]| -> Vec<String> {
        needles
            .iter()
            .filter(|n| haystack.contains(**n))
            .map(|n| n.to_string())
            .collect()
    };
    let password_field = perception
        .elements
        .iter()
        .any(|el| el.input_type.as_deref() == Some("password") || el.role == "password");
    let captcha = has(&[
        "captcha",
        "hcaptcha",
        "recaptcha",
        "verify you are human",
        "security verification",
        "i'm not a robot",
        "im not a robot",
    ]);
    let login = has(&["sign in", "log in", "login required", "sign in to continue"]);
    let terms = has(&[
        "accept the terms",
        "agree to the terms",
        "verify your identity",
        "terms of service",
    ]);
    let signup = has(&["sign up", "start free trial", "start trial", "subscribe to continue"]);
    let quota = has(&["quota", "usage limit", "reached your limit", "limit reached", "out of credits"]);
    let rate = has(&["rate limit", "too many requests", "429", "slow down"]);
    let dialog = has(&["are you still there", "confirm you are human", "human verification"]);

    let (kind, code, action, signals) = if !captcha.is_empty() {
        (GateKind::Captcha, "BROWSER_CAPTCHA_REQUIRED", "wait-human", captcha)
    } else if password_field || !login.is_empty() && dispatch_gate(site_id, false).is_err() {
        let mut signals = login;
        if password_field {
            signals.push("password-field".into());
        }
        (GateKind::Login, "LOGIN_GATED_MANUAL_SIGNIN_REQUIRED", "wait-human", signals)
    } else if matches!(site_id, "askai" | "infinall") {
        (
            GateKind::OwnerDecision,
            "SITE_ENTRY_GATE_OWNER_DECISION",
            "refuse-owner-decision",
            vec!["site-entry-gate".into()],
        )
    } else if !terms.is_empty() && dispatch_gate(site_id, false).is_err() {
        (GateKind::TermsVerification, "SITE_TERMS_VERIFICATION_GATE", "refuse-owner-decision", terms)
    } else if !signup.is_empty() && dispatch_gate(site_id, false).is_err() {
        (GateKind::SignupTrial, "SITE_SIGNUP_TRIAL_GATE", "refuse-owner-decision", signup)
    } else if !quota.is_empty() {
        (GateKind::Quota, "BROWSER_QUOTA_EXHAUSTED", "wait-human", quota)
    } else if !rate.is_empty() {
        (GateKind::RateLimited, "BROWSER_RATE_LIMITED", "wait-human", rate)
    } else if !dialog.is_empty() {
        (GateKind::HumanDialog, "BROWSER_HUMAN_DIALOG_REQUIRED", "wait-human", dialog)
    } else if dispatch_gate(site_id, false).is_err() {
        // No page signal, but the site itself fails closed.
        (
            GateKind::OwnerDecision,
            "SITE_FAIL_CLOSED",
            "refuse-owner-decision",
            vec!["dispatch-gate-refusal".into()],
        )
    } else {
        (GateKind::None, "GATE_CLEAR", "proceed", Vec::new())
    };
    Ok(GateVerdict {
        site: site_id.to_string(),
        kind,
        code: code.into(),
        action: action.into(),
        proceed_allowed: kind == GateKind::None,
        signals,
        live_verified: false,
    })
}

// --- locator-set validation (partial: production locator gate) ----------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LocatorSetVerdict {
    pub site: String,
    pub fingerprint: String,
    pub refs: BTreeMap<String, String>,
    /// Validation is evidence, not dispatch permission: gated
    /// sites stay non-dispatchable even with a perfect locator set.
    pub dispatch_allowed: bool,
    pub fail_closed_code: Option<String>,
    pub live_verified: bool,
}

/// Validate a named set of locator proposals against one
/// perception, all-or-nothing, bound to the structural
/// fingerprint the proposals were made from (stale surface
/// refuses). Duplicate names/refs refuse.
pub fn validate_locator_set(
    site_id: &str,
    perception: &Perception,
    expected_fingerprint: &str,
    proposals: &[(String, LocatorProposal)],
) -> Result<LocatorSetVerdict, String> {
    checked_site(site_id)?;
    if proposals.is_empty() || proposals.len() > 64 {
        return Err("LOCATOR_SET_SIZE_INVALID".into());
    }
    let fingerprint = structural_fingerprint(perception);
    if fingerprint != expected_fingerprint {
        return Err(
            "LOCATOR_SET_STALE_SURFACE: fingerprint changed since proposals were made; re-map, never guess"
                .into(),
        );
    }
    let mut refs: BTreeMap<String, String> = BTreeMap::new();
    for (name, proposal) in proposals {
        if name.trim().is_empty() || refs.contains_key(name) {
            return Err(format!("LOCATOR_SET_DUPLICATE_NAME: {name}"));
        }
        let ref_id = validate_locator_proposal(perception, proposal)
            .map_err(|e| format!("{name}: {e}"))?;
        if refs.values().any(|r| r == &ref_id) {
            return Err(format!("LOCATOR_SET_DUPLICATE_REF: {name} -> {ref_id}"));
        }
        refs.insert(name.clone(), ref_id);
    }
    let gate = dispatch_gate(site_id, false);
    Ok(LocatorSetVerdict {
        site: site_id.to_string(),
        fingerprint,
        refs,
        dispatch_allowed: gate.is_ok(),
        fail_closed_code: gate.err().map(|r| r.code.to_string()),
        live_verified: false,
    })
}

// --- connect execution (fixture transport; live stays host lane) --------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConnectMode {
    Guest,
    GoogleManual,
    CookiesManual,
}

pub trait ConnectTransport {
    fn is_live(&self) -> bool;
    /// Identity of the one already-open browser. A mismatch with
    /// the expected id means a second browser: refuse.
    fn browser_id(&self) -> &str;
    /// Open-or-reuse the site tab; returns (target_id, reused).
    fn open_or_reuse_tab(&mut self, site_id: &str, url: &str) -> Result<(String, bool), String>;
    fn navigate(&mut self, target_id: &str, url: &str) -> Result<(), String>;
    fn page_state(&mut self, site_id: &str) -> Result<PageState, String>;
}

/// Scripted fixture transport: proves the connect state machine
/// locally. `is_live=false`, so every report is fixture-labelled.
pub struct FixtureConnectTransport {
    pub browser: String,
    pub existing_tabs: BTreeMap<String, String>,
    pub state: PageState,
    pub calls: Vec<String>,
}

impl ConnectTransport for FixtureConnectTransport {
    fn is_live(&self) -> bool {
        false
    }
    fn browser_id(&self) -> &str {
        &self.browser
    }
    fn open_or_reuse_tab(&mut self, site_id: &str, _url: &str) -> Result<(String, bool), String> {
        self.calls.push(format!("open_or_reuse:{site_id}"));
        if let Some(target) = self.existing_tabs.get(site_id) {
            return Ok((target.clone(), true));
        }
        let target = format!("fixture-tab-{site_id}");
        self.existing_tabs.insert(site_id.to_string(), target.clone());
        Ok((target, false))
    }
    fn navigate(&mut self, target_id: &str, url: &str) -> Result<(), String> {
        self.calls.push(format!("navigate:{target_id}:{url}"));
        Ok(())
    }
    fn page_state(&mut self, site_id: &str) -> Result<PageState, String> {
        self.calls.push(format!("page_state:{site_id}"));
        Ok(self.state)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConnectReport {
    pub site: String,
    pub mode: ConnectMode,
    /// connected-fixture | wait-human | manual-signin-required | refused
    pub outcome: String,
    pub code: Option<String>,
    pub tab_reused: bool,
    pub steps: Vec<String>,
    pub fixture_only: bool,
    pub live_verified: bool,
}

/// Execute the connect state machine against a transport.
/// Google/cookie modes are manual by design (transport untouched);
/// a live transport on a fail-closed site refuses before any
/// call; a second browser identity refuses; gate page states end
/// in wait-human, never in a claimed connection.
pub fn execute_connect<T: ConnectTransport>(
    site_id: &str,
    mode: ConnectMode,
    expected_browser_id: &str,
    transport: &mut T,
) -> Result<ConnectReport, String> {
    let d = descriptor(site_id).ok_or_else(|| format!("UNKNOWN_SITE: {site_id}"))?;
    let fixture_only = !transport.is_live();
    let base = |outcome: &str, code: Option<String>, steps: Vec<String>| ConnectReport {
        site: site_id.to_string(),
        mode,
        outcome: outcome.into(),
        code,
        tab_reused: false,
        steps,
        fixture_only,
        live_verified: false,
    };
    match mode {
        ConnectMode::GoogleManual => {
            return Ok(base(
                "manual-signin-required",
                Some("CONNECT_GOOGLE_MANUAL_ONLY".into()),
                vec![
                    "Ali signs in with Google manually in the one already-open tab".into(),
                    "sign-in is never automated; no credential is collected here".into(),
                ],
            ));
        }
        ConnectMode::CookiesManual => {
            return Ok(base(
                "manual-signin-required",
                Some("CONNECT_COOKIES_MANUAL_ONLY".into()),
                vec![
                    "own-site cookie import is validation-only (accounts::validate_cookie_import)"
                        .into(),
                    "Google cookies are refused; no cookie value is stored here".into(),
                ],
            ));
        }
        ConnectMode::Guest => {}
    }
    if transport.browser_id() != expected_browser_id {
        return Ok(base(
            "refused",
            Some("ONE_BROWSER_VIOLATION".into()),
            vec!["transport browser identity differs from the one already-open browser; refusing a second browser".into()],
        ));
    }
    if transport.is_live() {
        if let Err(refusal) = dispatch_gate(site_id, false) {
            return Ok(base(
                "refused",
                Some(refusal.code.to_string()),
                vec![format!(
                    "live connect refused before any transport call: {}",
                    refusal.reason
                )],
            ));
        }
    } else if dispatch_gate(site_id, false).is_err() {
        return Ok(base(
            "refused",
            Some("SITE_FAIL_CLOSED".into()),
            vec!["guest connect on a fail-closed site refuses even in fixture mode".into()],
        ));
    }
    let mut steps = Vec::new();
    let (target_id, reused) = transport.open_or_reuse_tab(site_id, d.documented_url)?;
    steps.push(if reused {
        format!("reused existing tab {target_id} (session preserved)")
    } else {
        format!("opened one tab {target_id} in the already-open browser")
    });
    match classify_navigation(site_id, d.documented_url) {
        NavigationVerdict::AllowedSite => {}
        _ => {
            return Ok(base(
                "refused",
                Some("CONNECT_NAVIGATION_REFUSED".into()),
                steps,
            ))
        }
    }
    transport.navigate(&target_id, d.documented_url)?;
    steps.push(format!("navigated to {}", d.documented_url));
    let state = transport.page_state(site_id)?;
    let (outcome, code) = match state {
        PageState::Ready => ("connected-fixture", None),
        PageState::LoginRequired => (
            "wait-human",
            Some("LOGIN_GATED_MANUAL_SIGNIN_REQUIRED".to_string()),
        ),
        PageState::Captcha | PageState::SecurityVerification => {
            ("wait-human", Some("BROWSER_CAPTCHA_REQUIRED".to_string()))
        }
        PageState::QuotaExhausted => ("wait-human", Some("BROWSER_QUOTA_EXHAUSTED".to_string())),
        PageState::RateLimited => ("wait-human", Some("BROWSER_RATE_LIMITED".to_string())),
        PageState::OffSite | PageState::Unknown => {
            ("refused", Some("PAGE_STATE_NOT_READY".to_string()))
        }
    };
    steps.push(format!("page state: {state:?}"));
    let mut report = base(outcome, code, steps);
    report.tab_reused = reused;
    Ok(report)
}

// --- MCP transport types (JSON-RPC 2.0, transport-agnostic) -------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpJsonRpcError {
    pub code: i64,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpJsonRpcResponse {
    pub jsonrpc: String,
    pub id: serde_json::Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<McpJsonRpcError>,
}

fn mcp_error(id: serde_json::Value, code: i64, message: &str) -> serde_json::Value {
    serde_json::to_value(McpJsonRpcResponse {
        jsonrpc: "2.0".into(),
        id,
        result: None,
        error: Some(McpJsonRpcError { code, message: message.into() }),
    })
    .unwrap_or(serde_json::Value::Null)
}

fn mcp_result(id: serde_json::Value, result: serde_json::Value) -> serde_json::Value {
    serde_json::to_value(McpJsonRpcResponse {
        jsonrpc: "2.0".into(),
        id,
        result: Some(result),
        error: None,
    })
    .unwrap_or(serde_json::Value::Null)
}

/// Handle one MCP JSON-RPC message over the service layer.
/// Transport (stdio/HTTP) stays host lane; this is the typed
/// message contract: initialize / ping / tools/list / tools/call,
/// notifications answered with silence, batches refused, ids
/// preserved, tool refusals surfaced as `isError` content (never
/// a fake success). `live_verified` is false in every result.
pub fn handle_mcp_jsonrpc(
    input: &serde_json::Value,
    accounts: Option<&AccountStore>,
    registry: &mut ConversationRegistry,
) -> Option<serde_json::Value> {
    if input.is_array() {
        return Some(mcp_error(
            serde_json::Value::Null,
            -32600,
            "batch requests are not supported",
        ));
    }
    let id = input.get("id").cloned();
    let method = input.get("method").and_then(serde_json::Value::as_str).unwrap_or("");
    if input.get("jsonrpc").and_then(serde_json::Value::as_str) != Some("2.0") || method.is_empty() {
        return id.map(|id| mcp_error(id, -32600, "invalid request: jsonrpc 2.0 + method required"));
    }
    // Notification: no id, no response (including initialized).
    let id = id?;
    let params = input.get("params").cloned().unwrap_or(serde_json::json!({}));
    match method {
        "initialize" => {
            let requested = params
                .get("protocolVersion")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            let protocol = if requested.len() <= 32 && !requested.is_empty() {
                requested.to_string()
            } else {
                "2024-11-05".to_string()
            };
            Some(mcp_result(
                id,
                serde_json::json!({
                    "protocolVersion": protocol,
                    "capabilities": {"tools": {"listChanged": false}},
                    "serverInfo": {"name": "maxrouter-website", "version": "v0.1"},
                    "live_verified": false,
                    "note": "transport-agnostic service layer; live turns stay in the one already-open browser",
                }),
            ))
        }
        "ping" => Some(mcp_result(id, serde_json::json!({}))),
        "tools/list" => Some(mcp_result(
            id,
            serde_json::json!({
                "tools": MCP_TOOLS.iter().map(|t| serde_json::json!({
                    "name": t.name,
                    "inputSchema": {
                        "type": "object",
                        "required": t.required,
                        "properties": t.required.iter()
                            .map(|r| (r.to_string(), serde_json::json!({})))
                            .collect::<BTreeMap<_, _>>(),
                    },
                    "annotations": {
                        "readOnlyHint": t.read_only,
                        "destructiveHint": t.destructive,
                        "openWorldHint": t.open_world,
                    },
                })).collect::<Vec<_>>(),
            }),
        )),
        "tools/call" => {
            let name = params.get("name").and_then(serde_json::Value::as_str).unwrap_or("");
            if name.is_empty() {
                return Some(mcp_error(id, -32602, "tools/call requires params.name"));
            }
            let args = params.get("arguments").cloned().unwrap_or(serde_json::json!({}));
            match dispatch_mcp_tool(name, &args, accounts, registry) {
                Ok(value) => Some(mcp_result(
                    id,
                    serde_json::json!({
                        "content": [{"type": "text", "text": value.to_string()}],
                        "structuredContent": value,
                        "isError": false,
                    }),
                )),
                Err(message) => Some(mcp_result(
                    id,
                    serde_json::json!({
                        "content": [{"type": "text", "text": message}],
                        "isError": true,
                    }),
                )),
            }
        }
        _ => Some(mcp_error(id, -32601, "method not found")),
    }
}

/// `maxrouter_status` with checkpoint attribution: which durable
/// hash-only checkpoint (site/conversation/tools binding, step
/// counters) backs the status, without exposing any content.
pub fn mcp_status_with_checkpoint(
    site_id: &str,
    checkpoint: Option<(&Path, &str, &str)>,
) -> Result<serde_json::Value, String> {
    let mut status = site_status(site_id).ok_or_else(|| format!("UNKNOWN_SITE: {site_id}"))?;
    status["checkpoint"] = match checkpoint {
        None => serde_json::json!({"present": false}),
        Some((path, conversation_id, tools_hash)) => {
            match load_checkpoint(path, site_id, conversation_id, tools_hash) {
                Ok(snapshot) => serde_json::json!({
                    "present": true,
                    "binding_verified": true,
                    "site": snapshot["site"],
                    "conversation_id": snapshot["conversation_id"],
                    "tools_hash": snapshot["tools_hash"],
                    "expected_turn": snapshot["expected_turn"],
                    "steps": snapshot["steps"],
                    "state": snapshot["state"],
                    "content_exposed": false,
                }),
                Err(code) => serde_json::json!({
                    "present": path.exists(),
                    "binding_verified": false,
                    "error": code,
                    "content_exposed": false,
                }),
            }
        }
    };
    status["live_verified"] = serde_json::json!(false);
    Ok(status)
}

// --- isolated-profile launch planning (partial) --------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum IsolatedProfilePurpose {
    /// Selector-mapping profile: separate user-data-dir, no login
    /// session claimed, never used for dispatch.
    MappingOnly,
    /// Per-account isolation: conflicts with the one-browser rule
    /// for website models, so execution refuses.
    AccountIsolation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IsolatedProfilePlan {
    pub site: String,
    pub profile_dir: PathBuf,
    pub purpose: IsolatedProfilePurpose,
    pub launch_args: Vec<String>,
    pub marker_required: bool,
    pub conflicts_one_browser: bool,
    pub execution: String,
    pub live_verified: bool,
}

/// Plan an isolated profile directory + launch args. Planning
/// only: account isolation would mean a second browser/profile
/// for website models and refuses execution under the one-browser
/// rule; mapping profiles are read-only evidence surfaces.
pub fn plan_isolated_profile(
    base: &Path,
    site_id: &str,
    slot: u8,
    purpose: IsolatedProfilePurpose,
) -> Result<IsolatedProfilePlan, String> {
    checked_site(site_id)?;
    let profile_dir = crate::accounts::profile_dir_path(base, site_id, slot)?;
    let conflicts = purpose == IsolatedProfilePurpose::AccountIsolation;
    Ok(IsolatedProfilePlan {
        site: site_id.to_string(),
        launch_args: vec![
            format!("--user-data-dir={}", profile_dir.display()),
            "--no-first-run".into(),
            "--no-default-browser-check".into(),
        ],
        profile_dir,
        purpose,
        marker_required: true,
        conflicts_one_browser: conflicts,
        execution: if conflicts {
            "refused: per-account isolated browsers violate the one-browser rule; use tabs in the one already-open browser".into()
        } else {
            "plan only: mapping profile for read-only selector evidence; never dispatch, never claim a login session".into()
        },
        live_verified: false,
    })
}

// --- rename compat: headers + routes (partial, host wires transport) ----

/// Legacy `multiverse` header names mapped to current names.
pub const LEGACY_HEADER_ALIASES: &[(&str, &str)] = &[
    ("x-multiverse-site", "x-maxrouter-site"),
    ("x-multiverse-model", "x-maxrouter-model"),
    ("x-multiverse-conversation", "x-maxrouter-conversation"),
    ("x-multiverse-agent", "x-maxrouter-agent"),
];

pub fn resolve_legacy_header(name: &str) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    LEGACY_HEADER_ALIASES
        .iter()
        .find(|(legacy, current)| *legacy == lower || *current == lower)
        .map(|(_, current)| *current)
}

/// Legacy route prefixes mapped to current routes; unknown
/// routes refuse (None) instead of falling through.
pub fn resolve_legacy_route(path: &str) -> Option<String> {
    if path.len() > 512 || path.contains("..") {
        return None;
    }
    for (legacy, current) in [
        ("/multiverse/", "/maxrouter/"),
        ("/api/multiverse/", "/api/maxrouter/"),
    ] {
        if let Some(rest) = path.strip_prefix(legacy) {
            return Some(format!("{current}{rest}"));
        }
    }
    if path.starts_with("/maxrouter/") || path.starts_with("/api/maxrouter/") {
        return Some(path.to_string());
    }
    None
}

// --- arena section-switch planning (partial) -----------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ArenaSwitchPlan {
    pub target_section: String,
    pub option_ref: String,
    pub steps: Vec<String>,
    pub executed: bool,
    pub dispatch_allowed: bool,
    pub live_verified: bool,
}

/// Plan an Arena section switch from a perception: the section
/// control must validate as exactly one visible enabled element.
/// Plan only — Arena stays read-only/fail-closed for dispatch
/// until sign-in + live locator validation by the human.
pub fn plan_arena_section_switch(
    perception: &Perception,
    target: ArenaSection,
) -> Result<ArenaSwitchPlan, String> {
    let labels: &[&str] = match target {
        ArenaSection::Text => &["Text", "Chat"],
        ArenaSection::Code => &["Code"],
        ArenaSection::SideBySide => &["Side by Side", "Side-by-Side", "Side By Side"],
        ArenaSection::Search => &["Web Search", "Search"],
        ArenaSection::Auto => &["Auto"],
    };
    let mut found: Option<String> = None;
    for label in labels {
        for role in ["button", "tab", "menuitem", "radio"] {
            if let Ok(ref_id) = validate_locator_proposal(
                perception,
                &LocatorProposal { role: role.into(), name: (*label).into() },
            ) {
                if found.is_some() {
                    return Err("ARENA_SWITCH_AMBIGUOUS: refusing to guess".into());
                }
                found = Some(ref_id);
            }
        }
    }
    let option_ref = found.ok_or_else(|| {
        format!("ARENA_SWITCH_CONTROL_NOT_FOUND: no unique control for section {}", target.id())
    })?;
    Ok(ArenaSwitchPlan {
        target_section: target.id().into(),
        option_ref,
        steps: vec![
            "Ali is signed in manually in the one already-open Arena tab".into(),
            format!("click the validated section control for '{}'", target.id()),
            "re-perceive and re-validate locators before any dispatch decision".into(),
        ],
        executed: false,
        dispatch_allowed: false,
        live_verified: false,
    })
}

#[cfg(test)]
mod wave19_tests {
    use super::*;
    use crate::browser_use::{DomElement, Viewport};

    fn element(role: &str, name: &str, ref_id: &str) -> DomElement {
        DomElement {
            ref_id: ref_id.into(),
            backend_node_id: None,
            role: role.into(),
            name: name.into(),
            tag: None,
            input_type: None,
            value: None,
            href: None,
            states: vec![],
            rect: None,
            visible: true,
            enabled: true,
            editable: role == "textbox",
            opens_new_tab: false,
            depth: 0,
        }
    }

    fn perception(url: &str, elements: Vec<DomElement>, text: &str) -> Perception {
        Perception::new(url, "Fixture", Viewport::default(), (0.0, 0.0), None, elements, text)
    }

    fn picker_perception() -> Perception {
        let mut selected = element("radio", "Model Alpha", "e1");
        selected.states = vec!["checked".into()];
        perception(
            "https://duck.ai/",
            vec![
                selected,
                element("radio", "Model Beta", "e2"),
                element("textbox", "Message", "e3"),
            ],
            "",
        )
    }

    #[test]
    fn wave19_picker_plan_verify_fail_closed() {
        let p = picker_perception();
        let plan = plan_picker_select("duckai", &p, "Model Beta").unwrap();
        assert_eq!(plan.option_ref, "e2");
        assert!(!plan.already_selected && !plan.live_verified);
        assert!(plan_picker_select("duckai", &p, "Model Alpha").unwrap().already_selected);
        // No substitution for absent labels; gated sites refuse.
        assert!(plan_picker_select("duckai", &p, "Model Gamma").is_err());
        assert!(plan_picker_select("arena", &p, "Model Beta").is_err());
        assert!(plan_picker_select("deepseek", &p, "Model Beta").is_err());
        assert!(verify_picker_selection(&p, "Model Alpha").unwrap());
        assert!(!verify_picker_selection(&p, "Model Beta").unwrap());
        let none = perception("https://duck.ai/", vec![element("radio", "Model Alpha", "e1")], "");
        assert!(verify_picker_selection(&none, "Model Alpha").is_err());
    }

    #[test]
    fn wave19_gate_classifier_depth() {
        let captcha = perception(
            "https://duck.ai/",
            vec![element("button", "Verify you are human", "e1")],
            "security verification",
        );
        let v = classify_gate("duckai", &captcha).unwrap();
        assert_eq!(v.kind, GateKind::Captcha);
        assert_eq!(v.action, "wait-human");
        assert!(!v.proceed_allowed);

        let ready = picker_perception();
        let v = classify_gate("duckai", &ready).unwrap();
        assert_eq!(v.kind, GateKind::None);
        assert!(v.proceed_allowed);

        // Entry-gate sites always need the owner decision.
        let v = classify_gate("askai", &ready).unwrap();
        assert_eq!(v.kind, GateKind::OwnerDecision);
        assert!(!v.proceed_allowed);

        let quota = perception("https://gemma.example/", vec![], "usage limit reached");
        assert_eq!(classify_gate("gemma", &quota).unwrap().kind, GateKind::Quota);

        let mut password = element("textbox", "Password", "e9");
        password.input_type = Some("password".into());
        let login = perception("https://arena.ai/", vec![password], "sign in");
        assert_eq!(classify_gate("arena", &login).unwrap().kind, GateKind::Login);
    }

    #[test]
    fn wave19_locator_set_validation() {
        let p = picker_perception();
        let fp = structural_fingerprint(&p);
        let proposals = vec![
            (
                "composer".to_string(),
                LocatorProposal { role: "textbox".into(), name: "Message".into() },
            ),
            (
                "model-beta".to_string(),
                LocatorProposal { role: "radio".into(), name: "Model Beta".into() },
            ),
        ];
        let verdict = validate_locator_set("duckai", &p, &fp, &proposals).unwrap();
        assert_eq!(verdict.refs.len(), 2);
        assert!(verdict.dispatch_allowed);
        // Same valid set on Arena: evidence only, dispatch stays closed.
        let arena = validate_locator_set("arena", &p, &fp, &proposals).unwrap();
        assert!(!arena.dispatch_allowed && arena.fail_closed_code.is_some());
        // Stale fingerprint refuses.
        assert!(validate_locator_set("duckai", &p, "stale", &proposals).is_err());
    }

    #[test]
    fn wave19_connect_execution_fixture() {
        let mut transport = FixtureConnectTransport {
            browser: "browser-1".into(),
            existing_tabs: BTreeMap::new(),
            state: PageState::Ready,
            calls: vec![],
        };
        let report =
            execute_connect("duckai", ConnectMode::Guest, "browser-1", &mut transport).unwrap();
        assert_eq!(report.outcome, "connected-fixture");
        assert!(report.fixture_only && !report.live_verified && !report.tab_reused);
        // Second connect reuses the tab (session preserved).
        let report =
            execute_connect("duckai", ConnectMode::Guest, "browser-1", &mut transport).unwrap();
        assert!(report.tab_reused);
        // Second browser identity refuses.
        let report =
            execute_connect("duckai", ConnectMode::Guest, "browser-2", &mut transport).unwrap();
        assert_eq!(report.code.as_deref(), Some("ONE_BROWSER_VIOLATION"));
        // Fail-closed site refuses guest connect.
        let report =
            execute_connect("arena", ConnectMode::Guest, "browser-1", &mut transport).unwrap();
        assert_eq!(report.outcome, "refused");
        // Google/cookies are manual; transport untouched.
        let calls_before = transport.calls.len();
        let report =
            execute_connect("deepseek", ConnectMode::GoogleManual, "browser-1", &mut transport)
                .unwrap();
        assert_eq!(report.outcome, "manual-signin-required");
        assert_eq!(transport.calls.len(), calls_before);
        // Captcha page state waits for the human.
        transport.state = PageState::Captcha;
        let report =
            execute_connect("gemma", ConnectMode::Guest, "browser-1", &mut transport).unwrap();
        assert_eq!(report.outcome, "wait-human");
    }

    #[test]
    fn wave19_mcp_jsonrpc_transport_types() {
        let mut registry = ConversationRegistry::default();
        let init = handle_mcp_jsonrpc(
            &serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                                "params": {"protocolVersion": "2024-11-05"}}),
            None,
            &mut registry,
        )
        .unwrap();
        assert_eq!(init["id"], 1);
        assert_eq!(init["result"]["live_verified"], false);
        // Notification: silence.
        assert!(handle_mcp_jsonrpc(
            &serde_json::json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            None,
            &mut registry,
        )
        .is_none());
        let list = handle_mcp_jsonrpc(
            &serde_json::json!({"jsonrpc": "2.0", "id": "a", "method": "tools/list"}),
            None,
            &mut registry,
        )
        .unwrap();
        assert_eq!(list["result"]["tools"].as_array().unwrap().len(), 7);
        // Fail-closed chat surfaces as isError, never fake success.
        let call = handle_mcp_jsonrpc(
            &serde_json::json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": {"name": "maxrouter_chat", "arguments": {
                    "site": "arena", "model": "m", "conversationId": "c",
                    "agent": "a", "messages": []}}}),
            None,
            &mut registry,
        )
        .unwrap();
        assert_eq!(call["result"]["isError"], true);
        // Unknown method + batch refusal.
        let unknown = handle_mcp_jsonrpc(
            &serde_json::json!({"jsonrpc": "2.0", "id": 3, "method": "nope"}),
            None,
            &mut registry,
        )
        .unwrap();
        assert_eq!(unknown["error"]["code"], -32601);
        let batch = handle_mcp_jsonrpc(&serde_json::json!([]), None, &mut registry).unwrap();
        assert_eq!(batch["error"]["code"], -32600);
        // Status with checkpoint attribution (absent checkpoint).
        let status = mcp_status_with_checkpoint("duckai", None).unwrap();
        assert_eq!(status["checkpoint"]["present"], false);
        assert_eq!(status["live_verified"], false);
    }

    #[test]
    fn wave19_isolated_profile_rename_arena_switch() {
        let base = Path::new("/tmp/unified-website-wave19");
        let mapping =
            plan_isolated_profile(base, "arena", 1, IsolatedProfilePurpose::MappingOnly).unwrap();
        assert!(!mapping.conflicts_one_browser);
        assert!(mapping.launch_args[0].starts_with("--user-data-dir="));
        let account =
            plan_isolated_profile(base, "duckai", 1, IsolatedProfilePurpose::AccountIsolation)
                .unwrap();
        assert!(account.conflicts_one_browser);
        assert!(account.execution.contains("refused"));

        assert_eq!(resolve_legacy_header("X-Multiverse-Site"), Some("x-maxrouter-site"));
        assert_eq!(resolve_legacy_header("x-unknown"), None);
        assert_eq!(
            resolve_legacy_route("/multiverse/chat").as_deref(),
            Some("/maxrouter/chat")
        );
        assert_eq!(resolve_legacy_route("/etc/passwd"), None);
        assert_eq!(resolve_legacy_route("/maxrouter/../secret"), None);

        let arena = perception(
            "https://arena.ai/",
            vec![
                element("button", "Text", "e1"),
                element("button", "Code", "e2"),
                element("button", "Side by Side", "e3"),
            ],
            "",
        );
        let plan = plan_arena_section_switch(&arena, ArenaSection::Code).unwrap();
        assert_eq!(plan.option_ref, "e2");
        assert!(!plan.executed && !plan.dispatch_allowed);
        assert!(plan_arena_section_switch(&arena, ArenaSection::Search).is_err());
    }
}
