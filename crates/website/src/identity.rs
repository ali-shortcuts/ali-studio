//! Scoped model identity, tiered model-test claims, and owner tool
//! opt-ins (wave 17 parity fill).
//!
//! Mirrors MaxRouter `src/browser/model-identity.mjs` and the pure
//! claim/opt-in logic of `src/browser/model-tests.mjs`:
//! - Identity v2 is `ui2-<sha256(canonical tuple)[:32]>` over
//!   `[2, site, mode, modality, provider, uiValue]` JSON-encoded, so
//!   the same UI value in Arena Chat vs Code (or under two G4F
//!   providers) is two identities, never one. Arena scope is a closed
//!   taxonomy (Chat+Text/Code/Web Search, Side-by-Side+Text; Battle,
//!   Agent, Auto, Image, Video never mint), DeepSeek identity is the
//!   four reviewed toggle combinations only, and a provider-less G4F
//!   identity never mints.
//! - Router labels (Arena `MaxRouter`, `-max`, `Auto`, any
//!   `...Router`) are flagged `kind: "router"` and can never be
//!   claimed as a named backend model. A visible label never proves
//!   a backend model (`backend_model_known` is always false).
//! - Legacy `ui-<digest>` ids migrate only through an exact,
//!   unique catalogue match; ambiguity or mismatch fails closed with
//!   no substitution.
//! - Model-test tiers L0..L5 cannot be skipped, expire (L0/L1 24 h,
//!   L2..L5 7 d, hard cap 30 d), a fail deletes that tier and above,
//!   blocked changes nothing, and `tool_call` is claimed only at a
//!   validated L4+. Discovery alone claims no tier.
//! - An owner tool opt-in is risk acceptance, never evidence: exact
//!   `ui2-`/`ui3-` identity, exact acknowledgement, bounded window,
//!   duplicates/revoked/expired all read as tools-off. It never
//!   changes a tier or a tested flag.
//!
//! Pure logic only: no browser, no I/O, no dispatch. Live proof
//! remains a separate tier (`live_verified` stays false everywhere).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const MODEL_IDENTITY_VERSION: u32 = 2;
pub const KNOWN_SITE_IDS: [&str; 8] = [
    "duckai", "g4f", "askai", "t3-chat", "gemma", "infinall", "arena", "deepseek",
];
const MAX_VALUE_CHARS: usize = 256;
const MAX_NAME_CHARS: usize = 1024;
const MAX_STORED_NAME_CHARS: usize = 512;

fn hex32(data: &[u8]) -> String {
    crate::companion_auth::sha256(data)[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn has_control(s: &str) -> bool {
    s.chars().any(|c| {
        (c as u32) < 0x20
            || c as u32 == 0x7f
            || ('\u{202a}'..='\u{202e}').contains(&c)
            || ('\u{2066}'..='\u{2069}').contains(&c)
    })
}

/// Canonical comparison key for visible labels: case, spacing, NBSP,
/// zero-width and bidi decoration do not make two labels distinct.
pub fn canonical_label_key(label: &str) -> String {
    label
        .chars()
        .filter(|c| {
            !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

const PLACEHOLDER_LABELS: &[&str] = &[
    "model", "models", "select model", "select a model", "choose model",
    "choose a model", "pick model", "pick a model", "no model",
    "no model selected", "model not selected", "unknown", "unknown model",
    "model unknown", "loading", "loading model", "loading models", "none", "n/a",
];

/// Placeholder trigger/menu text is the absence of a selection,
/// never a model label.
pub fn is_placeholder_label(label: &str) -> bool {
    let key = canonical_label_key(label);
    if key.is_empty() || !key.chars().any(|c| c.is_alphanumeric()) {
        return true;
    }
    let trimmed = key.trim_end_matches(['.', '…', ':', ';', '!']).trim();
    PLACEHOLDER_LABELS.contains(&trimmed)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelKind {
    Named,
    Router,
}

/// Router/orchestrator-chosen label classification (the one
/// classifier; detection only adds an honesty flag). The `-max` /
/// `Auto` conventions are Arena's: an explicit non-Arena site
/// context disables them.
pub fn classify_label(site: Option<&str>, label: &str) -> ModelKind {
    let arena_rules = match site {
        None => true,
        Some(s) => s.trim().eq_ignore_ascii_case("arena"),
    };
    let t = label.trim();
    let lower = t.to_lowercase();
    let word = |w: &str| {
        lower
            .split(|c: char| !c.is_alphanumeric())
            .any(|part| part == w)
    };
    if word("maxrouter") || word("router") || word("routers") {
        return ModelKind::Router;
    }
    // Camel-case "...Router" suffix (MaxRouter), word boundary after.
    if let Some(pos) = t.find("Router") {
        let before_ok = pos > 0 && t[..pos].chars().last().is_some_and(|c| c.is_ascii_lowercase());
        let after = &t[pos + 6..];
        if before_ok && after.chars().next().is_none_or(|c| !c.is_alphanumeric()) {
            return ModelKind::Router;
        }
    }
    if arena_rules {
        if lower == "auto" {
            return ModelKind::Router;
        }
        // Arena "-max" router-tier suffix: kimi-...-max / Model Max.
        let core = lower.trim_end_matches([')', ']', '.', ',', ';', ':']);
        if let Some(stem) = core.strip_suffix("max") {
            let stem = stem.trim_end_matches([' ', '_', '-']);
            if stem.len() < core.len() - 3
                && stem.chars().last().is_some_and(|c| c.is_alphanumeric())
            {
                return ModelKind::Router;
            }
        }
    }
    ModelKind::Named
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelIdentity {
    pub version: u32,
    pub id: String,
    pub site: String,
    pub mode: Option<String>,
    pub modality: Option<String>,
    pub provider: Option<String>,
    pub value: String,
    pub name: Option<String>,
    pub kind: ModelKind,
    pub orchestrator_chosen: bool,
    /// Always false: a visible UI label never proves a backend model.
    pub backend_model_known: bool,
}

#[derive(Debug, Clone, Default)]
pub struct IdentityScope<'a> {
    pub site: &'a str,
    pub mode: Option<&'a str>,
    pub modality: Option<&'a str>,
    pub provider: Option<&'a str>,
    pub value: &'a str,
    pub name: Option<&'a str>,
    /// Explicit kind claim; claiming `Named` for a router label fails.
    pub claimed_kind: Option<ModelKind>,
}

fn normalize_label_field(v: Option<&str>, field: &str) -> Result<Option<String>, String> {
    let Some(v) = v else { return Ok(None) };
    if has_control(v) {
        return Err(format!("INVALID_MODEL_IDENTITY: {field} contains control characters"));
    }
    let normalized = v
        .trim()
        .replace(['-', '_'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    if normalized.is_empty() {
        return Ok(None);
    }
    if normalized.chars().count() > 64 {
        return Err(format!("INVALID_MODEL_IDENTITY: {field} is too long"));
    }
    Ok(Some(normalized))
}

const DEEPSEEK_VALUES: [&str; 4] = [
    "deepseek-chat:search-on+deepthink-off",
    "deepseek-chat:search-on+deepthink-on",
    "deepseek-chat:search-off+deepthink-on",
    "deepseek-chat:search-off+deepthink-off",
];

/// Mint a scoped identity, or fail closed. Never invents scope.
pub fn create_model_identity(scope: &IdentityScope<'_>) -> Result<ModelIdentity, String> {
    let site = scope.site.trim().to_lowercase();
    if !KNOWN_SITE_IDS.contains(&site.as_str()) {
        return Err("INVALID_MODEL_IDENTITY: site must be one of the eight reviewed sites".into());
    }
    let mode = normalize_label_field(scope.mode, "mode")?;
    let modality = normalize_label_field(scope.modality, "modality")?;
    if site == "arena" && mode.as_deref() == Some("battle") {
        return Err(
            "INVALID_MODEL_IDENTITY: the Arena compare surface is Side-by-Side, not Battle"
                .into(),
        );
    }
    if site == "arena" {
        let valid = (mode.as_deref() == Some("chat")
            && matches!(modality.as_deref(), Some("text" | "code" | "web search")))
            || (mode.as_deref() == Some("side by side") && modality.as_deref() == Some("text"));
        if !valid {
            return Err("INVALID_MODEL_IDENTITY: Arena identity requires an explicit taxonomy \
                        scope: Chat+Text, Chat+Code, Chat+Web Search or Side-by-Side+Text"
                .into());
        }
    }
    let provider = match scope.provider {
        None => None,
        Some(p) => {
            if has_control(p) {
                return Err("INVALID_MODEL_IDENTITY: provider contains control characters".into());
            }
            let normalized = p.split_whitespace().collect::<Vec<_>>().join(" ");
            if normalized.is_empty() {
                None
            } else if normalized.chars().count() > 128 {
                return Err("INVALID_MODEL_IDENTITY: provider is too long".into());
            } else {
                Some(normalized)
            }
        }
    };
    if site == "deepseek" {
        if mode.as_deref() != Some("chat") || modality.is_some() || provider.is_some() {
            return Err("INVALID_MODEL_IDENTITY: DeepSeek identity requires mode chat with no \
                        modality or provider (toggle combinations only)"
                .into());
        }
        if !DEEPSEEK_VALUES.contains(&scope.value) {
            return Err("INVALID_MODEL_IDENTITY: DeepSeek identity value must be one of the \
                        four reviewed toggle combinations"
                .into());
        }
    }
    if site == "g4f" && provider.is_none() {
        return Err("INVALID_MODEL_IDENTITY: G4F identity requires the provider dimension".into());
    }
    let value = scope.value;
    if value.trim().is_empty() {
        return Err("INVALID_MODEL_IDENTITY: a non-empty UI value is required".into());
    }
    if value.chars().count() > MAX_VALUE_CHARS || has_control(value) {
        return Err("INVALID_MODEL_IDENTITY: UI value is too long or contains controls".into());
    }
    // Placeholder trigger text is the absence of a selection;
    // it must never mint a model identity.
    if is_placeholder_label(value) {
        return Err(
            "INVALID_MODEL_IDENTITY: UI value is placeholder text, not a model".into(),
        );
    }
    let name = match scope.name {
        None => None,
        Some(n) => {
            if has_control(n) {
                return Err("INVALID_MODEL_IDENTITY: name contains control characters".into());
            }
            let normalized = n.split_whitespace().collect::<Vec<_>>().join(" ");
            if normalized.is_empty() {
                None
            } else if normalized.chars().count() > MAX_NAME_CHARS {
                return Err("INVALID_MODEL_IDENTITY: name is too long".into());
            } else {
                Some(normalized)
            }
        }
    };
    let detected = [name.as_deref(), Some(value)]
        .into_iter()
        .flatten()
        .map(|label| classify_label(Some(&site), label))
        .find(|k| *k == ModelKind::Router)
        .unwrap_or(ModelKind::Named);
    if scope.claimed_kind == Some(ModelKind::Named) && detected == ModelKind::Router {
        return Err(
            "INVALID_MODEL_IDENTITY: a router label cannot be claimed as a named backend model"
                .into(),
        );
    }
    let kind = if site == "deepseek"
        || scope.claimed_kind == Some(ModelKind::Router)
        || detected == ModelKind::Router
    {
        ModelKind::Router
    } else {
        ModelKind::Named
    };
    let canonical = serde_json::json!([
        MODEL_IDENTITY_VERSION, site, mode, modality, provider, value
    ])
    .to_string();
    Ok(ModelIdentity {
        version: MODEL_IDENTITY_VERSION,
        id: format!("ui2-{}", hex32(canonical.as_bytes())),
        site,
        mode,
        modality,
        provider,
        value: value.to_string(),
        name: name.filter(|n| n.chars().count() <= MAX_STORED_NAME_CHARS),
        kind,
        orchestrator_chosen: kind == ModelKind::Router,
        backend_model_known: false,
    })
}

/// Round-trip validation: the id must recompute exactly from scope.
pub fn validate_model_identity(identity: &ModelIdentity) -> bool {
    if identity.version != MODEL_IDENTITY_VERSION || identity.backend_model_known {
        return false;
    }
    let Ok(recomputed) = create_model_identity(&IdentityScope {
        site: &identity.site,
        mode: identity.mode.as_deref(),
        modality: identity.modality.as_deref(),
        provider: identity.provider.as_deref(),
        value: &identity.value,
        name: identity.name.as_deref(),
        claimed_kind: Some(identity.kind),
    }) else {
        return false;
    };
    recomputed == *identity
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelIdClass {
    ScopedV2,
    AccountV3,
    LegacyV1,
    Invalid,
}

pub fn classify_model_id(id: &str) -> ModelIdClass {
    let digest_ok = |s: &str| {
        s.len() == 32 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    };
    if let Some(d) = id.strip_prefix("ui2-") {
        if digest_ok(d) {
            return ModelIdClass::ScopedV2;
        }
    }
    if let Some(d) = id.strip_prefix("ui3-") {
        if digest_ok(d) {
            return ModelIdClass::AccountV3;
        }
    }
    if let Some(d) = id.strip_prefix("ui-") {
        if digest_ok(d) {
            return ModelIdClass::LegacyV1;
        }
    }
    ModelIdClass::Invalid
}

/// Pre-v2 id, reproduced only so stored selections can be matched
/// once and migrated explicitly. Never mint for new listings.
pub fn legacy_model_id(value: &str) -> Result<String, String> {
    if value.trim().is_empty() || value.chars().count() > MAX_VALUE_CHARS || has_control(value) {
        return Err("INVALID_MODEL_IDENTITY: a non-empty UI value is required".into());
    }
    Ok(format!("ui-{}", hex32(value.as_bytes())))
}

/// Migrate a legacy id through a catalogue of scoped identities:
/// exactly one exact UI-value match migrates; zero or several fail
/// closed with no substitution.
pub fn migrate_legacy_unique(
    legacy_id: &str,
    catalogue: &[ModelIdentity],
) -> Result<String, String> {
    if classify_model_id(legacy_id) != ModelIdClass::LegacyV1 {
        return Err("LEGACY_MODEL_ID_MISMATCH: not a legacy ui- id".into());
    }
    let mut matches = catalogue
        .iter()
        .filter(|identity| legacy_model_id(&identity.value).ok().as_deref() == Some(legacy_id));
    match (matches.next(), matches.next()) {
        (Some(only), None) => Ok(only.id.clone()),
        (None, _) => Err("LEGACY_MODEL_ID_MISMATCH: no catalogue row encodes this value".into()),
        (Some(_), Some(_)) => {
            Err("LEGACY_MODEL_ID_AMBIGUOUS: several scoped rows share this legacy value".into())
        }
    }
}

/// Only Arena Chat+Text/Code named identities may carry a tool
/// claim/opt-in; non-Arena identities are unaffected.
pub fn arena_tool_claim_eligible(identity: &ModelIdentity) -> bool {
    if identity.site != "arena" {
        return KNOWN_SITE_IDS.contains(&identity.site.as_str());
    }
    identity.mode.as_deref() == Some("chat")
        && matches!(identity.modality.as_deref(), Some("text" | "code"))
        && identity.kind == ModelKind::Named
}

// --- Tiered model-test claims (L0..L5) -------------------------------

pub const MODEL_TEST_TIERS: [(u8, &str, &str); 6] = [
    (0, "listed", "Listed"),
    (1, "selectable", "Selectable"),
    (2, "answers", "Answers"),
    (3, "continues", "Continues"),
    (4, "tool-marker", "Tool marker"),
    (5, "coding-loop", "Coding loop"),
];
const HOUR_MS: i64 = 3_600_000;
pub const CLAIM_TTL_MS: [i64; 6] = [
    24 * HOUR_MS,
    24 * HOUR_MS,
    7 * 24 * HOUR_MS,
    7 * 24 * HOUR_MS,
    7 * 24 * HOUR_MS,
    7 * 24 * HOUR_MS,
];
pub const MAX_CLAIM_TTL_MS: i64 = 30 * 24 * HOUR_MS;
pub const CLAIM_CLOCK_SKEW_MS: i64 = 5 * 60_000;
const MAX_CLAIM_HISTORY: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TierStatus {
    Pass,
    Fail,
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TierRecord {
    pub at_ms: i64,
    pub expires_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClaimHistoryEntry {
    pub at_ms: i64,
    pub level: u8,
    pub status: TierStatus,
    pub code: Option<String>,
    pub from_level: i8,
    pub to_level: i8,
}

/// One exact identity's tier claim. Hash/count evidence only; never
/// prompt/reply content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelTestClaim {
    pub model_id: String,
    pub tiers: BTreeMap<u8, TierRecord>,
    pub history: Vec<ClaimHistoryEntry>,
    pub updated_at_ms: i64,
}

impl ModelTestClaim {
    pub fn new(model_id: &str) -> Result<Self, String> {
        if !matches!(
            classify_model_id(model_id),
            ModelIdClass::ScopedV2 | ModelIdClass::AccountV3
        ) {
            return Err("MODEL_TEST_CLAIM_INVALID: claim needs an exact ui2-/ui3- identity".into());
        }
        Ok(Self {
            model_id: model_id.to_string(),
            tiers: BTreeMap::new(),
            history: Vec::new(),
            updated_at_ms: 0,
        })
    }

    /// Highest contiguous unexpired tier; -1 = no tier claimed.
    /// A forged over-long or far-future record reads as expired.
    pub fn effective_level(&self, now_ms: i64) -> i8 {
        let mut level: i8 = -1;
        for tier in 0..=5u8 {
            let Some(record) = self.tiers.get(&tier) else { break };
            // Checked arithmetic: a forged record spanning the
            // whole i64 range must read as expired, not wrap
            // into a sane-looking window.
            let sane = record
                .expires_at_ms
                .checked_sub(record.at_ms)
                .is_some_and(|span| span > 0 && span <= MAX_CLAIM_TTL_MS)
                && record.at_ms <= now_ms.saturating_add(CLAIM_CLOCK_SKEW_MS);
            if !sane || record.expires_at_ms <= now_ms {
                break;
            }
            level = tier as i8;
        }
        level
    }

    /// Re-running a proven tier and running the next are allowed;
    /// skipping ahead never is.
    pub fn can_run_tier(&self, level: u8, now_ms: i64) -> Result<(), String> {
        if level > 5 {
            return Err("MODEL_TEST_TIER_INVALID".into());
        }
        if i16::from(level) > i16::from(self.effective_level(now_ms)) + 1 {
            return Err("MODEL_TEST_TIER_SKIP_FORBIDDEN".into());
        }
        Ok(())
    }

    /// Pure transition: pass records the tier (higher tiers survive
    /// a lower refresh), fail deletes it and everything above,
    /// blocked (challenge/login/rate limit) changes no tier and is
    /// never a pass.
    pub fn apply_tier_result(
        &mut self,
        level: u8,
        status: TierStatus,
        code: Option<&str>,
        now_ms: i64,
    ) -> Result<i8, String> {
        self.can_run_tier(level, now_ms)?;
        if let Some(code) = code {
            let ok = code.len() >= 3
                && code.len() <= 64
                && code.bytes().next().is_some_and(|b| b.is_ascii_uppercase())
                && code
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
            if !ok {
                return Err("MODEL_TEST_CLAIM_INVALID: result code is invalid".into());
            }
        }
        let from_level = self.effective_level(now_ms);
        match status {
            TierStatus::Pass => {
                self.tiers.insert(
                    level,
                    TierRecord {
                        at_ms: now_ms,
                        expires_at_ms: now_ms
                            .saturating_add(CLAIM_TTL_MS[level as usize]),
                    },
                );
            }
            TierStatus::Fail => {
                for tier in level..=5 {
                    self.tiers.remove(&tier);
                }
            }
            TierStatus::Blocked => {}
        }
        let to_level = self.effective_level(now_ms);
        self.history.push(ClaimHistoryEntry {
            at_ms: now_ms,
            level,
            status,
            code: code.map(str::to_string),
            from_level,
            to_level,
        });
        if self.history.len() > MAX_CLAIM_HISTORY {
            let excess = self.history.len() - MAX_CLAIM_HISTORY;
            self.history.drain(..excess);
        }
        self.updated_at_ms = now_ms;
        Ok(to_level)
    }

    /// Catalogue drift voids the whole claim.
    pub fn apply_catalogue_drift(&mut self, now_ms: i64) {
        self.tiers.clear();
        self.updated_at_ms = now_ms;
    }

    /// Host capability flags from proven tiers only. `tool_call`
    /// is claimed only at validated L4+, coding only at L5.
    pub fn capability_flags(&self, now_ms: i64) -> serde_json::Value {
        let level = self.effective_level(now_ms);
        serde_json::json!({
            "level": level,
            "listed": level >= 0,
            "selectable": level >= 1,
            "answers": level >= 2,
            "continues": level >= 3,
            "tool_marker": level >= 4,
            "coding_loop": level >= 5,
            "tool_call": level >= 4,
            "coding_agent": level >= 5,
            "expires_at_ms": if level >= 0 {
                self.tiers.get(&(level as u8)).map(|r| r.expires_at_ms)
            } else { None },
        })
    }
}

// --- Owner tool opt-in (untested) ------------------------------------

pub const TOOL_OPT_IN_ACK: &str = "enable tools (untested)";
pub const TOOL_OPT_IN_SUFFIX: &str = " · tools untested (owner enabled)";
pub const DEFAULT_TOOL_OPT_IN_TTL_MS: i64 = 7 * 24 * HOUR_MS;
pub const MAX_TOOL_OPT_IN_TTL_MS: i64 = MAX_CLAIM_TTL_MS;
const MAX_TOOL_OPT_INS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolOptIn {
    pub model_id: String,
    pub acknowledged: Option<String>,
    pub issued_at_ms: Option<i64>,
    pub expires_at_ms: Option<i64>,
    pub revoked: bool,
}

/// Strict structural validation of an opt-in list (config load).
/// Expired-but-well-formed entries pass; duplicates fail closed.
pub fn normalize_tool_opt_ins(raw: &serde_json::Value) -> Result<Vec<ToolOptIn>, String> {
    let invalid = |detail: &str| format!("BROWSER_TOOL_OPT_IN_INVALID: {detail}");
    let entries = raw
        .as_array()
        .filter(|a| a.len() <= MAX_TOOL_OPT_INS)
        .ok_or_else(|| invalid("toolOptIns must be a bounded array"))?;
    let mut seen: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for entry in entries {
        let obj = entry
            .as_object()
            .ok_or_else(|| invalid("opt-in entry must be an object"))?;
        for key in obj.keys() {
            if !matches!(
                key.as_str(),
                "modelId" | "acknowledged" | "issuedAt" | "expiresAt" | "revoked"
            ) {
                return Err(invalid("unknown opt-in field"));
            }
        }
        let model_id = obj
            .get("modelId")
            .and_then(|v| v.as_str())
            .filter(|id| {
                matches!(
                    classify_model_id(id),
                    ModelIdClass::ScopedV2 | ModelIdClass::AccountV3
                )
            })
            .ok_or_else(|| invalid("opt-in modelId must be an exact scoped ui2-/ui3- identity"))?
            .to_string();
        if seen.contains(&model_id) {
            return Err(invalid("duplicate opt-in identity"));
        }
        seen.push(model_id.clone());
        let revoked = match obj.get("revoked") {
            None => false,
            Some(v) => v
                .as_bool()
                .ok_or_else(|| invalid("opt-in revoked must be boolean"))?,
        };
        if revoked {
            if obj.len() != 2 {
                return Err(invalid("revoked opt-in carries no other fields"));
            }
            out.push(ToolOptIn {
                model_id,
                acknowledged: None,
                issued_at_ms: None,
                expires_at_ms: None,
                revoked: true,
            });
            continue;
        }
        if obj.get("acknowledged").and_then(|v| v.as_str()) != Some(TOOL_OPT_IN_ACK) {
            return Err(invalid("opt-in acknowledgement must be exact"));
        }
        let issued = obj.get("issuedAt").and_then(|v| v.as_i64());
        let expires = obj.get("expiresAt").and_then(|v| v.as_i64());
        let (Some(issued), Some(expires)) = (issued, expires) else {
            return Err(invalid("opt-in window must be bounded epoch milliseconds"));
        };
        // Checked: issued=i64::MIN, expires=i64::MAX used to wrap
        // the span negative and pass as a bounded window.
        let bounded = expires
            .checked_sub(issued)
            .is_some_and(|span| span > 0 && span <= MAX_TOOL_OPT_IN_TTL_MS);
        if !bounded {
            return Err(invalid("opt-in window must be bounded epoch milliseconds"));
        }
        out.push(ToolOptIn {
            model_id,
            acknowledged: Some(TOOL_OPT_IN_ACK.to_string()),
            issued_at_ms: Some(issued),
            expires_at_ms: Some(expires),
            revoked: false,
        });
    }
    Ok(out)
}

/// The live opt-in for one exact identity, or `None`. Every doubt
/// (malformed, duplicate, revoked, future beyond skew, expired)
/// reads as no opt-in: tools stay off.
pub fn active_tool_opt_in(
    raw: &serde_json::Value,
    model_id: &str,
    now_ms: i64,
) -> Option<ToolOptIn> {
    if !matches!(
        classify_model_id(model_id),
        ModelIdClass::ScopedV2 | ModelIdClass::AccountV3
    ) {
        return None;
    }
    let opt_ins = normalize_tool_opt_ins(raw).ok()?;
    let entry = opt_ins.into_iter().find(|e| e.model_id == model_id)?;
    if entry.revoked
        || entry.issued_at_ms? > now_ms.saturating_add(CLAIM_CLOCK_SKEW_MS)
        || entry.expires_at_ms? <= now_ms
    {
        return None;
    }
    Some(entry)
}

#[cfg(test)]
mod wave17_tests {
    use super::*;

    fn scope<'a>(site: &'a str, value: &'a str) -> IdentityScope<'a> {
        IdentityScope { site, value, ..Default::default() }
    }

    #[test]
    fn wave17_identity_scope_separates_same_value() {
        let mut text = scope("arena", "Some Model");
        text.mode = Some("Chat");
        text.modality = Some("Text");
        let mut code = text.clone();
        code.modality = Some("Code");
        let a = create_model_identity(&text).unwrap();
        let b = create_model_identity(&code).unwrap();
        assert_ne!(a.id, b.id);
        assert_eq!(classify_model_id(&a.id), ModelIdClass::ScopedV2);
        assert!(validate_model_identity(&a));
        // Unscoped / Battle / Agent Arena identities never mint.
        assert!(create_model_identity(&scope("arena", "X")).is_err());
        let mut battle = text.clone();
        battle.mode = Some("Battle");
        assert!(create_model_identity(&battle).is_err());
        // Provider-less G4F never mints; with provider it does.
        assert!(create_model_identity(&scope("g4f", "m")).is_err());
        let mut g4f = scope("g4f", "m");
        g4f.provider = Some("Auto");
        assert!(create_model_identity(&g4f).is_ok());
        // DeepSeek: only the four toggle combinations, kind router.
        let mut ds = scope("deepseek", DEEPSEEK_VALUES[1]);
        ds.mode = Some("chat");
        let ds = create_model_identity(&ds).unwrap();
        assert_eq!(ds.kind, ModelKind::Router);
        assert!(!ds.backend_model_known);
        let mut forged = scope("deepseek", "deepseek-v9");
        forged.mode = Some("chat");
        assert!(create_model_identity(&forged).is_err());
    }

    #[test]
    fn wave17_router_labels_never_named() {
        assert_eq!(classify_label(Some("arena"), "MaxRouter"), ModelKind::Router);
        assert_eq!(classify_label(Some("arena"), "kimi-k2-max"), ModelKind::Router);
        assert_eq!(classify_label(Some("arena"), "Auto"), ModelKind::Router);
        assert_eq!(classify_label(Some("gemma"), "Auto"), ModelKind::Named);
        assert_eq!(classify_label(Some("duckai"), "GPT-5"), ModelKind::Named);
        let mut s = scope("duckai", "MaxRouter");
        s.claimed_kind = Some(ModelKind::Named);
        assert!(create_model_identity(&s).is_err());
        assert!(is_placeholder_label("Select a model"));
        assert!(!is_placeholder_label("Gemma 3"));
    }

    #[test]
    fn wave17_legacy_migration_unique_only() {
        let one = create_model_identity(&scope("duckai", "gpt-x")).unwrap();
        let legacy = legacy_model_id("gpt-x").unwrap();
        assert_eq!(migrate_legacy_unique(&legacy, &[one.clone()]).unwrap(), one.id);
        let mut arena = scope("arena", "gpt-x");
        arena.mode = Some("Chat");
        arena.modality = Some("Text");
        let two = create_model_identity(&arena).unwrap();
        assert!(migrate_legacy_unique(&legacy, &[one, two]).is_err());
        assert!(migrate_legacy_unique(&legacy, &[]).is_err());
    }

    #[test]
    fn wave17_claim_tiers_no_skip_expire_fail_blocked() {
        let id = create_model_identity(&scope("gemma", "gemma-3")).unwrap().id;
        let mut claim = ModelTestClaim::new(&id).unwrap();
        assert_eq!(claim.effective_level(0), -1);
        assert_eq!(claim.capability_flags(0)["tool_call"], false);
        assert!(claim.apply_tier_result(2, TierStatus::Pass, None, 0).is_err());
        for level in 0..=4u8 {
            claim.apply_tier_result(level, TierStatus::Pass, None, 0).unwrap();
        }
        assert_eq!(claim.effective_level(0), 4);
        assert_eq!(claim.capability_flags(0)["tool_call"], true);
        // Blocked changes nothing; fail at L2 deletes L2..L5.
        claim
            .apply_tier_result(5, TierStatus::Blocked, Some("BROWSER_CAPTCHA_REQUIRED"), 0)
            .unwrap();
        assert_eq!(claim.effective_level(0), 4);
        claim.apply_tier_result(2, TierStatus::Fail, None, 0).unwrap();
        assert_eq!(claim.effective_level(0), 1);
        // L0/L1 expire after 24 h.
        assert_eq!(claim.effective_level(25 * HOUR_MS), -1);
        claim.apply_catalogue_drift(0);
        assert_eq!(claim.effective_level(0), -1);
    }

    #[test]
    fn wave17_opt_in_exact_bounded_revokable() {
        let id = create_model_identity(&scope("gemma", "gemma-3")).unwrap().id;
        let raw = serde_json::json!([{
            "modelId": id, "acknowledged": TOOL_OPT_IN_ACK,
            "issuedAt": 0, "expiresAt": DEFAULT_TOOL_OPT_IN_TTL_MS
        }]);
        assert!(active_tool_opt_in(&raw, &id, 1000).is_some());
        assert!(active_tool_opt_in(&raw, &id, DEFAULT_TOOL_OPT_IN_TTL_MS + 1).is_none());
        let wrong_ack = serde_json::json!([{
            "modelId": id, "acknowledged": "yes", "issuedAt": 0, "expiresAt": 1000
        }]);
        assert!(normalize_tool_opt_ins(&wrong_ack).is_err());
        let dup = serde_json::json!([
            {"modelId": id, "acknowledged": TOOL_OPT_IN_ACK, "issuedAt": 0, "expiresAt": 1000},
            {"modelId": id, "revoked": true}
        ]);
        assert!(active_tool_opt_in(&dup, &id, 10).is_none());
    }
}
