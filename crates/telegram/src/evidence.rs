//! Evidence bundles for the Telegram Reporting Center (wave 10, lane 16).
//!
//! Lawful, evidence-based reporting only (see
//! `tma-platform/docs/DECISION-0.1.md`, read-only source of the boundary):
//! a bundle records message references the reporter legitimately saw in a
//! chat the bot serves, timestamps, content hashes and reporter notes, and
//! exports as JSON for submission through Telegram's official routes.
//! It never sends a report by itself, and mass/fake reporting, spam,
//! forced member adding and artificial engagement are out of scope by
//! design — there is no API here for any of them.
//!
//! Dependencies: `serde`/`serde_json` only (already workspace-available).
//! `sha2` is NOT in the workspace, so SHA-256 is implemented below in pure
//! std (FIPS 180-4) and pinned by known-answer tests; swap it for the
//! `sha2` crate if the coordinator later adds it workspace-wide.
//!
//! UI language is English-only; message text is data and is preserved
//! verbatim (Persian/Pashto included). Bot tokens must never enter a
//! bundle or a log: token-shaped substrings are redacted on ingestion.

use serde::{Deserialize, Serialize};

pub const SCHEMA_VERSION: u32 = 1;
/// Hard caps so a bundle stays a reviewable evidence packet, not a dump.
pub const MAX_ITEMS: usize = 200;
pub const MAX_TEXT_CHARS: usize = 4096;
pub const MAX_NOTE_CHARS: usize = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportCategory {
    ScamFraud,
    Impersonation,
    Spam,
    Harassment,
    Violence,
    Pornography,
    Copyright,
    /// Any other genuine category; name it exactly in `exact_category`.
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetType { Username, Link, Chat, User, Bot, Channel }

/// Normalize a report target for duplicate detection: strip t.me prefix
/// and leading @, lowercase. No private data is derived or scraped.
pub fn normalize_target(raw: &str) -> String {
    let mut t = raw.trim().to_lowercase();
    for prefix in [
        "https://t.me/", "http://t.me/", "https://telegram.me/",
        "http://telegram.me/", "https://www.t.me/", "t.me/", "telegram.me/",
    ] {
        if let Some(rest) = t.strip_prefix(prefix) { t = rest.to_string(); break; }
    }
    // Query/fragment are not part of the target identity.
    if let Some(i) = t.find(['?', '#']) { t.truncate(i); }
    t.trim_start_matches('@').trim_end_matches('/').to_string()
}

/// True only for a real `https://t.me/...` permalink (exact host),
/// not any string that merely contains `t.me/`.
fn is_t_me_permalink(link: &str) -> bool {
    link.strip_prefix("https://t.me/")
        .map(|rest| {
            !rest.is_empty()
                && !rest.chars().any(|c| c.is_control() || c.is_whitespace() || c == '\\')
        })
        .unwrap_or(false)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceKind { MessageLink, #[default] Quote, Note, Timestamp }

/// One message the reporter saw, referenced — not scraped. `text` is the
/// message content as data (any language); `text_hash` is SHA-256 of the
/// redacted text actually stored, so later edits are detectable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageRef {
    pub chat_id: i64,
    pub message_id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_username: Option<String>,
    /// Unix seconds, as reported by the Bot API update.
    pub timestamp_unix: i64,
    pub text: String,
    pub text_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permalink: Option<String>,
    #[serde(default)]
    pub kind: EvidenceKind,
    /// When the reporter observed it (unix seconds), if different.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_at_unix: Option<i64>,
}

impl MessageRef {
    pub fn new(
        chat_id: i64,
        message_id: i64,
        sender_id: Option<i64>,
        sender_username: Option<String>,
        timestamp_unix: i64,
        text: &str,
        permalink: Option<String>,
    ) -> Result<Self, EvidenceError> {
        if timestamp_unix <= 0 {
            return Err(EvidenceError::InvalidTimestamp(timestamp_unix));
        }
        if chat_id == 0 || message_id <= 0 || sender_id.map(|id| id <= 0).unwrap_or(false) {
            return Err(EvidenceError::InvalidTimestamp(timestamp_unix));
        }
        if sender_username.as_deref().map(|u| u.chars().count() > 64).unwrap_or(false) {
            return Err(EvidenceError::TextTooLong);
        }
        if let Some(link) = &permalink {
            if !is_t_me_permalink(link) {
                return Err(EvidenceError::HashMismatch);
            }
        }
        if text.chars().count() > MAX_TEXT_CHARS {
            return Err(EvidenceError::TextTooLong);
        }
        let text = redact_tokens(text);
        let text_hash = sha256_hex(text.as_bytes());
        Ok(Self {
            chat_id,
            message_id,
            sender_id,
            sender_username: sender_username.map(|u| redact_tokens(&u)),
            timestamp_unix,
            text,
            text_hash,
            permalink: permalink.map(|l| redact_tokens(&l)),
            kind: EvidenceKind::Quote,
            observed_at_unix: None,
        })
    }

    /// Identity of the referenced message, for dedup/duplicate detection.
    pub fn key(&self) -> (i64, i64) {
        (self.chat_id, self.message_id)
    }

}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceBundle {
    pub schema_version: u32,
    pub case_id: String,
    pub category: ReportCategory,
    pub created_unix: i64,
    /// Reporter's own words (any language, stored as data, token-redacted).
    pub reporter_note: String,
    pub target_type: TargetType,
    /// Normalized via [`normalize_target`].
    pub target_value: String,
    pub title: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exact_category: Option<String>,
    pub items: Vec<MessageRef>,
    /// SHA-256 over the canonical, sorted item lines + category + case_id.
    /// Recomputable via [`EvidenceBundle::verify`]; any tampering breaks it.
    pub bundle_hash: String,
}

impl EvidenceBundle {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        case_id: &str,
        category: ReportCategory,
        created_unix: i64,
        reporter_note: &str,
        target_type: TargetType,
        target_value: &str,
        title: &str,
        description: &str,
        exact_category: Option<String>,
        mut items: Vec<MessageRef>,
    ) -> Result<Self, EvidenceError> {
        if case_id.trim().is_empty() {
            return Err(EvidenceError::EmptyCaseId);
        }
        if created_unix <= 0 {
            return Err(EvidenceError::InvalidTimestamp(created_unix));
        }
        if reporter_note.chars().count() > MAX_NOTE_CHARS {
            return Err(EvidenceError::NoteTooLong);
        }
        if items.len() > MAX_ITEMS {
            return Err(EvidenceError::TooManyItems(items.len()));
        }
        if case_id.chars().count() > 128
            || title.chars().count() > 500
            || description.chars().count() > 10_000
            || target_value.chars().count() > 512
            || exact_category.as_deref().map(|c| c.chars().count() > 200).unwrap_or(false)
        {
            return Err(EvidenceError::TextTooLong);
        }
        // Canonical order + dedup identical message references. The
        // same message with different text is a conflict, never a
        // silent drop (merge() already refuses it; construction must
        // not be the weaker path).
        items.sort_by_key(|i| i.key());
        for pair in items.windows(2) {
            if pair[0].key() == pair[1].key() && pair[0].text_hash != pair[1].text_hash {
                return Err(EvidenceError::DuplicateItem(pair[0].chat_id, pair[0].message_id));
            }
        }
        items.dedup_by_key(|i| i.key());
        let mut bundle = Self {
            schema_version: SCHEMA_VERSION,
            case_id: redact_tokens(case_id),
            category,
            created_unix,
            reporter_note: redact_tokens(reporter_note),
            target_type,
            target_value: normalize_target(&redact_tokens(target_value)),
            title: redact_tokens(title),
            description: redact_tokens(description),
            exact_category: exact_category.map(|c| redact_tokens(&c)),
            items,
            bundle_hash: String::new(),
        };
        bundle.bundle_hash = bundle.compute_hash();
        Ok(bundle)
    }

    fn compute_hash(&self) -> String {
        // Cover every bundle and item field, length-prefixed so field
        // boundaries cannot be smuggled. (The previous hash covered
        // only case/category/item lines: a bundle could be retargeted
        // at a different person, or its description rewritten, and
        // still "verify".) Note: bundles hashed by older builds fail
        // verification under this material and must be re-created.
        fn field(material: &mut String, value: &str) {
            material.push_str(&value.len().to_string());
            material.push(':');
            material.push_str(value);
            material.push('\n');
        }
        let mut material = String::new();
        field(&mut material, &format!("v{}", self.schema_version));
        field(&mut material, &self.case_id);
        field(&mut material, &format!("{:?}", self.category));
        field(&mut material, &self.created_unix.to_string());
        field(&mut material, &self.reporter_note);
        field(&mut material, &format!("{:?}", self.target_type));
        field(&mut material, &self.target_value);
        field(&mut material, &self.title);
        field(&mut material, &self.description);
        field(&mut material, self.exact_category.as_deref().unwrap_or(""));
        let mut items: Vec<&MessageRef> = self.items.iter().collect();
        items.sort_by_key(|i| i.key());
        for i in items {
            field(&mut material, &i.chat_id.to_string());
            field(&mut material, &i.message_id.to_string());
            field(&mut material, &i.sender_id.map(|v| v.to_string()).unwrap_or_default());
            field(&mut material, i.sender_username.as_deref().unwrap_or(""));
            field(&mut material, &i.timestamp_unix.to_string());
            field(&mut material, &i.text);
            field(&mut material, &i.text_hash);
            field(&mut material, i.permalink.as_deref().unwrap_or(""));
            field(&mut material, &format!("{:?}", i.kind));
            field(&mut material, &i.observed_at_unix.map(|v| v.to_string()).unwrap_or_default());
        }
        sha256_hex(material.as_bytes())
    }

    /// True only if every stored text still matches its hash and the
    /// bundle hash recomputes. Call before marking a case ready/submitted.
    pub fn verify(&self) -> bool {
        self.items
            .iter()
            .all(|i| sha256_hex(i.text.as_bytes()) == i.text_hash)
            && self.compute_hash() == self.bundle_hash
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Wave-21 readiness wording: a description is the reporter's
    /// account, not evidence. A bundle with zero items is a draft
    /// that is not ready to submit, however detailed the
    /// description — the wording says exactly what to add next.
    pub fn readiness_en(&self) -> String {
        let completeness = self.completeness();
        if self.items.is_empty() {
            return "Draft only: 0 evidence items. The description is your \
                    account, not evidence, so this case is not ready to \
                    submit. Add at least one referenced message (chat id + \
                    message id, quote or t.me permalink) before submitting \
                    through Telegram's official flow."
                .to_string();
        }
        if completeness.ready_to_submit {
            format!(
                "Ready to submit through Telegram's official flow: {} evidence \
                 item(s), completeness {}%. Telegram decides the outcome; \
                 no ban is guaranteed.",
                self.items.len(),
                completeness.score_pct
            )
        } else {
            format!(
                "Not ready yet: {} evidence item(s), completeness {}%. \
                 Missing: {}",
                self.items.len(),
                completeness.score_pct,
                completeness.missing_en.join(" ")
            )
        }
    }

    /// Machine-readable evidence summary for case listings, so
    /// `evidence_items: 0` always travels with its meaning.
    pub fn evidence_summary(&self) -> serde_json::Value {
        let completeness = self.completeness();
        serde_json::json!({
            "evidence_items": self.items.len(),
            "ready_to_submit": completeness.ready_to_submit,
            "completeness_pct": completeness.score_pct,
            "missing_en": completeness.missing_en,
            "readiness_en": self.readiness_en(),
        })
    }

    /// Fingerprint for duplicate-case detection: same category + same set
    /// of referenced messages, regardless of case_id or note wording.
    pub fn fingerprint(&self) -> String {
        let mut keys: Vec<String> = self
            .items
            .iter()
            .map(|i| format!("{}:{}", i.chat_id, i.message_id))
            .collect();
        keys.sort();
        sha256_hex(format!("{:?}|{}", self.category, keys.join(",")).as_bytes())
    }

    pub fn export_json(&self) -> Result<String, EvidenceError> {
        serde_json::to_string_pretty(self).map_err(|e| EvidenceError::Export(e.to_string()))
    }

    /// Human-readable bundle for the official in-app Report flow /
    /// official abuse channels. Guidance is explicit: Telegram decides,
    /// no ban is guaranteed, never mass/fake-report.
    pub fn export_markdown(&self) -> String {
        // Every reporter/evidence field is data: flatten line breaks
        // and escape HTML/Markdown structure so a crafted title or
        // quote cannot forge sections (e.g. a second, fake
        // "Submission guidance") or inject markup into a renderer.
        fn esc(text: &str) -> String {
            let mut out = String::with_capacity(text.len());
            for c in text.chars() {
                match c {
                    '\n' | '\r' => out.push(' '),
                    '<' => out.push_str("&lt;"),
                    '>' => out.push_str("&gt;"),
                    '&' => out.push_str("&amp;"),
                    '#' | '`' | '[' | ']' | '(' | ')' | '|' => {
                        out.push('\\');
                        out.push(c);
                    }
                    _ => out.push(c),
                }
            }
            out
        }
        let mut out = format!(
            "# Telegram report evidence\n\n- Case: {}\n- Category: {:?}{}\n- Target: {:?} {}\n- Title: {}\n- Bundle hash (SHA-256): {}\n\n## Description\n{}\n\n## Reporter note\n{}\n\n## Evidence\n",
            esc(&self.case_id), self.category,
            self.exact_category.as_deref().map(|c| format!(" ({})", esc(c))).unwrap_or_default(),
            self.target_type, esc(&self.target_value), esc(&self.title), esc(&self.bundle_hash),
            esc(&self.description), esc(&self.reporter_note));
        if self.items.is_empty() {
            out.push_str(
                "> Draft only: 0 evidence items. The description above is \
                 not evidence; add at least one referenced message before \
                 submitting.\n\n",
            );
        }
        for i in &self.items {
            out.push_str(&format!(
                "- [{:?}] chat {} message {} at {} hash {}{}\n  > {}\n",
                i.kind, i.chat_id, i.message_id, i.timestamp_unix, esc(&i.text_hash),
                i.permalink.as_deref().map(|l| format!(" link {}", esc(l))).unwrap_or_default(),
                esc(&i.text)));
        }
        out.push_str("\n## Submission guidance\nSubmit once, truthfully, through Telegram's official in-app Report flow or official abuse channels. Telegram decides the outcome; no ban is guaranteed. Never mass-report or submit fake/duplicate reports.\n");
        out
    }

    pub fn import_json(json: &str) -> Result<Self, EvidenceError> {
        if json.len() > 4 * 1024 * 1024 {
            return Err(EvidenceError::TextTooLong);
        }
        let mut bundle: Self =
            serde_json::from_str(json).map_err(|e| EvidenceError::Export(e.to_string()))?;
        if bundle.schema_version != SCHEMA_VERSION {
            return Err(EvidenceError::UnsupportedSchema(bundle.schema_version));
        }
        if bundle.created_unix <= 0 {
            return Err(EvidenceError::InvalidTimestamp(bundle.created_unix));
        }
        // Title/description/note/target sit outside the bundle hash,
        // so hash verification alone cannot stop a crafted import
        // smuggling a bot token into storage and later exports.
        // Reject token-shaped text in every string field, exactly as
        // the constructor redacts it on the way in.
        let token_free = |s: &str| redact_tokens(s) == s;
        if !token_free(&bundle.case_id)
            || !token_free(&bundle.reporter_note)
            || !token_free(&bundle.target_value)
            || !token_free(&bundle.title)
            || !token_free(&bundle.description)
            || bundle.exact_category.as_deref().map(token_free) == Some(false)
            || bundle.items.iter().any(|i| {
                !token_free(&i.text)
                    || i.sender_username.as_deref().map(token_free) == Some(false)
                    || i.permalink.as_deref().map(token_free) == Some(false)
            })
        {
            return Err(EvidenceError::HashMismatch);
        }
        bundle.target_value = normalize_target(&bundle.target_value);
        // Wave 13: import must not bypass the constructor's caps —
        // a crafted bundle cannot smuggle oversized or duplicate
        // evidence past storage limits.
        if bundle.case_id.trim().is_empty() {
            return Err(EvidenceError::EmptyCaseId);
        }
        if bundle.items.len() > MAX_ITEMS {
            return Err(EvidenceError::TooManyItems(bundle.items.len()));
        }
        if bundle.reporter_note.chars().count() > MAX_NOTE_CHARS {
            return Err(EvidenceError::NoteTooLong);
        }
        if bundle.case_id.chars().count() > 128
            || bundle.title.chars().count() > 500
            || bundle.description.chars().count() > 10_000
            || bundle.target_value.chars().count() > 512
            || bundle.exact_category.as_deref().map(|c| c.chars().count() > 200).unwrap_or(false)
        {
            return Err(EvidenceError::TextTooLong);
        }
        let mut keys = std::collections::HashSet::new();
        for item in &bundle.items {
            if item.text.chars().count() > MAX_TEXT_CHARS {
                return Err(EvidenceError::TextTooLong);
            }
            if item.timestamp_unix <= 0 {
                return Err(EvidenceError::InvalidTimestamp(item.timestamp_unix));
            }
            if item.chat_id == 0
                || item.message_id <= 0
                || item.sender_id.map(|id| id <= 0).unwrap_or(false)
                || item.sender_username.as_deref().map(|u| u.chars().count() > 64).unwrap_or(false)
                || item.permalink.as_deref().map(|l| !is_t_me_permalink(l)).unwrap_or(false)
                || item.observed_at_unix.map(|t| t <= 0).unwrap_or(false)
            {
                return Err(EvidenceError::HashMismatch);
            }
            if !keys.insert(item.key()) {
                return Err(EvidenceError::DuplicateItem(item.chat_id, item.message_id));
            }
        }
        if !bundle.verify() {
            return Err(EvidenceError::HashMismatch);
        }
        Ok(bundle)
    }

    /// Completeness assessment (wave 13): what a human reviewer /
    /// Telegram's official flow needs, itemized in English.
    /// `ready_to_submit` requires every hard check; the score and
    /// `missing` list guide strengthening a weak bundle. This never
    /// submits anything and never promises an outcome: a ban is
    /// Telegram's decision.
    pub fn completeness(&self) -> CompletenessReport {
        let mut checks: Vec<CompletenessCheck> = Vec::new();
        let mut check = |name: &'static str, hard: bool, ok: bool, detail: &str| {
            checks.push(CompletenessCheck {
                name: name.to_string(),
                hard,
                ok,
                detail_en: detail.to_string(),
            });
        };
        check("evidence_items", true, !self.items.is_empty(),
              "At least one referenced message is required.");
        check("hash_verified", true, self.verify(),
              "Bundle and item hashes must recompute (tamper check).");
        check("target_identified", true, !self.target_value.trim().is_empty(),
              "Report target (username/link/chat/user) must be named.");
        check("exact_category", true,
              self.category != ReportCategory::Other
                  || self.exact_category.as_deref().map(|c| !c.trim().is_empty()).unwrap_or(false),
              "Category Other must name the exact genuine category.");
        let located = self.items.iter().any(|i| {
            (i.chat_id != 0 && i.message_id > 0)
                || i.permalink.as_deref().map(is_t_me_permalink).unwrap_or(false)
        });
        check("message_located", true, located,
              "At least one item needs real chat/message ids or a t.me permalink.");
        let sender_known = !self.items.is_empty()
            && self.items.iter().all(|i| {
                i.sender_id.is_some()
                    || i.sender_username.as_deref().map(|u| !u.trim().is_empty()).unwrap_or(false)
            });
        check("sender_identified", false, sender_known,
              "Every item should identify its sender (id or username).");
        check("multiple_items", false, self.items.len() >= 2,
              "Two or more messages show a pattern better than one.");
        check("permalink", false,
              self.items.iter().any(|i| i.permalink.is_some()),
              "A message permalink helps Telegram locate the evidence.");
        check("title", false, self.title.trim().chars().count() >= 4,
              "A short descriptive title.");
        check("description", false, self.description.trim().chars().count() >= 20,
              "Description of what happened (20+ characters).");
        check("reporter_note", false, !self.reporter_note.trim().is_empty(),
              "Reporter's own note: what was asked, when, any loss.");
        let times_ok = self.items.iter().all(|i| i.timestamp_unix <= self.created_unix.saturating_add(86_400));
        check("timestamps_plausible", false, times_ok,
              "Evidence timestamps should not be after the case was created.");
        match self.category {
            ReportCategory::ScamFraud => check(
                "scam_ask_described", false,
                self.description.trim().chars().count() >= 20
                    || self.reporter_note.trim().chars().count() >= 20,
                "Describe the fraudulent ask (money, codes, guaranteed profit)."),
            ReportCategory::Impersonation => check(
                "impersonated_identity", false,
                matches!(self.target_type, TargetType::Username | TargetType::Link | TargetType::Bot),
                "Impersonation reports should target the fake username/link/bot."),
            ReportCategory::Copyright => check(
                "copyright_link", false,
                self.items.iter().any(|i| i.permalink.is_some()),
                "Copyright reports should link the infringing message."),
            _ => {}
        }
        let total = checks.len() as u32;
        let passed = checks.iter().filter(|c| c.ok).count() as u32;
        let ready = checks.iter().filter(|c| c.hard).all(|c| c.ok);
        CompletenessReport {
            score_pct: if total == 0 { 0 } else { passed * 100 / total },
            ready_to_submit: ready,
            missing_en: checks
                .iter()
                .filter(|c| !c.ok)
                .map(|c| c.detail_en.clone())
                .collect(),
            checks,
        }
    }

    /// Merge another bundle for the same target+category (wave 13):
    /// items dedup by message key, conflicting text for the same
    /// message is rejected rather than silently overwritten, and the
    /// merged bundle is rehashed. Different target/category refuses.
    pub fn merge(&self, other: &EvidenceBundle) -> Result<EvidenceBundle, EvidenceError> {
        // Never rehash tampered evidence into a clean bundle, and
        // never merge across target types (same string, different
        // person/chat/channel).
        if !self.verify() || !other.verify() {
            return Err(EvidenceError::HashMismatch);
        }
        if self.target_value != other.target_value
            || self.target_type != other.target_type
            || self.category != other.category
        {
            return Err(EvidenceError::MergeMismatch);
        }
        let mut items = self.items.clone();
        for item in &other.items {
            match items.iter().find(|i| i.key() == item.key()) {
                Some(existing) if existing.text_hash != item.text_hash => {
                    return Err(EvidenceError::DuplicateItem(item.chat_id, item.message_id));
                }
                Some(_) => {}
                None => items.push(item.clone()),
            }
        }
        EvidenceBundle::new(
            &self.case_id,
            self.category,
            self.created_unix.max(other.created_unix),
            &self.reporter_note,
            self.target_type,
            &self.target_value,
            &self.title,
            &self.description,
            self.exact_category.clone(),
            items,
        )
    }

    /// Strict validation findings (English) beyond hash verification:
    /// empty texts, zero ids, token-shaped leftovers, future items.
    pub fn validate_strict(&self) -> Vec<String> {
        let mut findings = Vec::new();
        if self.target_value.trim().is_empty() {
            findings.push("target is empty".to_string());
        }
        for item in &self.items {
            if item.text.trim().is_empty() {
                findings.push(format!("item {}:{} has empty text", item.chat_id, item.message_id));
            }
            if item.chat_id == 0 || item.message_id <= 0 {
                findings.push(format!(
                    "item {}:{} has no real message location",
                    item.chat_id, item.message_id
                ));
            }
            if redact_tokens(&item.text) != item.text {
                findings.push("item text still contains a token-shaped string".to_string());
            }
            if item.timestamp_unix > self.created_unix.saturating_add(86_400) {
                findings.push(format!(
                    "item {}:{} is timestamped after case creation",
                    item.chat_id, item.message_id
                ));
            }
            if let Some(link) = &item.permalink {
                if !is_t_me_permalink(link) {
                    findings.push(format!("permalink is not an https://t.me/ link: {link}"));
                }
            }
        }
        findings
    }
}

/// One completeness check (English detail for the reviewer).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompletenessCheck {
    pub name: String,
    pub hard: bool,
    pub ok: bool,
    pub detail_en: String,
}

/// Evidence-bundle completeness (see [`EvidenceBundle::completeness`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompletenessReport {
    pub score_pct: u32,
    pub ready_to_submit: bool,
    pub missing_en: Vec<String>,
    pub checks: Vec<CompletenessCheck>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvidenceError {
    EmptyCaseId,
    InvalidTimestamp(i64),
    TextTooLong,
    NoteTooLong,
    TooManyItems(usize),
    UnsupportedSchema(u32),
    HashMismatch,
    DuplicateItem(i64, i64),
    MergeMismatch,
    /// A report draft was requested from a flag a human has not confirmed.
    NotConfirmed,
    Export(String),
}

impl std::fmt::Display for EvidenceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for EvidenceError {}

/// Redact bot-token-shaped substrings (`<digits>:<35 url-safe chars>`)
/// so a token pasted into a message or note can never reach storage/logs.
pub fn redact_tokens(s: &str) -> String {
    // Single left-to-right scan (the previous version rescanned the
    // digit run from every position: quadratic on long digit strings).
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i - start >= 5 && i < bytes.len() && bytes[i] == b':' {
                let mut j = i + 1;
                while j < bytes.len()
                    && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_' || bytes[j] == b'-')
                {
                    j += 1;
                }
                if j - (i + 1) >= 20 {
                    out.push_str("[REDACTED-TOKEN]");
                    i = j;
                    continue;
                }
            }
            out.push_str(&s[start..i]);
            continue;
        }
        let ch_len = utf8_len(bytes[i]);
        out.push_str(&s[i..i + ch_len]);
        i += ch_len;
    }
    out
}

fn utf8_len(b: u8) -> usize {
    if b < 0x80 { 1 } else if b >> 5 == 0b110 { 2 } else if b >> 4 == 0b1110 { 3 } else { 4 }
}

/// Pure-std SHA-256 (FIPS 180-4). `sha2` is not workspace-available;
/// known-answer tests below pin correctness.
pub fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[i * 4], chunk[i * 4 + 1], chunk[i * 4 + 2], chunk[i * 4 + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g; g = f; f = e; e = d.wrapping_add(t1);
            d = c; c = b; b = a; a = t1.wrapping_add(t2);
        }
        for (hi, v) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *hi = hi.wrapping_add(v);
        }
    }
    h.iter().map(|v| format!("{v:08x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(chat: i64, msg: i64, text: &str) -> MessageRef {
        MessageRef::new(chat, msg, Some(42), Some("suspect".into()), 1_760_000_000, text, None)
            .unwrap()
    }

    #[test]
    fn sha256_known_answers() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        // 56-byte padding boundary vector.
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn bundle_roundtrip_and_tamper_detection() {
        let b = EvidenceBundle::new(
            "case-1",
            ReportCategory::ScamFraud,
            1_760_000_100,
            "سود تضمینی خواست", // Persian data preserved
            TargetType::Username, "https://t.me/Suspect", "Guaranteed-profit scam", "Asked for money", None,
            vec![item(-100, 7, "send money"), item(-100, 7, "send money"), item(-100, 8, "now")],
        )
        .unwrap();
        assert_eq!(b.items.len(), 2, "duplicate refs deduped");
        // Same message, different text is a conflict, not a dedup.
        assert!(EvidenceBundle::new(
            "case-2", ReportCategory::ScamFraud, 1_760_000_100, "note",
            TargetType::Username, "@suspect", "t", "d", None,
            vec![item(-100, 7, "send money"), item(-100, 7, "different")],
        ).is_err());
        assert!(b.verify());
        let json = b.export_json().unwrap();
        assert!(json.contains("سود تضمینی"));
        assert_eq!(EvidenceBundle::import_json(&json).unwrap(), b);
        let tampered = json.replace("send money", "send mon3y");
        assert_eq!(EvidenceBundle::import_json(&tampered), Err(EvidenceError::HashMismatch));
    }

    #[test]
    fn token_redaction_and_validation() {
        let fake = "123456789:AAEabcdefghijklmnopqrstuvwxyz0123456789";
        let m = item(-100, 1, &format!("token {fake} leaked"));
        assert!(!m.text.contains(fake));
        assert!(m.text.contains("[REDACTED-TOKEN]"));
        assert!(MessageRef::new(-1, 1, None, None, 0, "x", None).is_err());
        assert!(EvidenceBundle::new(" ", ReportCategory::Other, 1, "", TargetType::User, "x", "t", "d", Some("other-genuine".into()), vec![]).is_err());
    }
    #[test]
    fn import_rejects_token_shaped_fields_and_bad_created() {
        let b = EvidenceBundle::new(
            "case-1", ReportCategory::ScamFraud, 1_760_000_100, "note",
            TargetType::Username, "@suspect", "title here", "description here", None,
            vec![item(-100, 7, "send money")],
        )
        .unwrap();
        // Description/title are outside the bundle hash, so a crafted
        // import could otherwise smuggle a bot token into storage.
        let fake = "123456789:AAEabcdefghijklmnopqrstuvwxyz0123456789";
        let mut value: serde_json::Value =
            serde_json::from_str(&b.export_json().unwrap()).unwrap();
        value["description"] = serde_json::json!(format!("leak {fake}"));
        assert!(EvidenceBundle::import_json(&value.to_string()).is_err());
        let mut value: serde_json::Value =
            serde_json::from_str(&b.export_json().unwrap()).unwrap();
        value["created_unix"] = serde_json::json!(-5);
        assert!(EvidenceBundle::import_json(&value.to_string()).is_err());
        // Import normalizes the target like the constructor does.
        let mut value: serde_json::Value =
            serde_json::from_str(&b.export_json().unwrap()).unwrap();
        value["target_value"] = serde_json::json!("https://t.me/Suspect/");
        assert_eq!(
            EvidenceBundle::import_json(&value.to_string()).unwrap().target_value,
            "suspect"
        );
    }

    #[test]
    fn wave13_completeness_merge_and_strict_import() {
        let weak = EvidenceBundle::new(
            "case-weak", ReportCategory::ScamFraud, 1_760_000_100, "",
            TargetType::Username, "@suspect", "t", "d", None,
            vec![item(-100, 7, "send money")],
        )
        .unwrap();
        let report = weak.completeness();
        assert!(report.ready_to_submit, "hard checks pass: {:?}", report.missing_en);
        assert!(report.score_pct < 100);
        assert!(report.missing_en.iter().any(|m| m.contains("permalink")));

        let empty = EvidenceBundle::new(
            "case-empty", ReportCategory::Other, 1_760_000_100, "",
            TargetType::User, "", "t", "d", None, vec![],
        )
        .unwrap();
        assert!(!empty.completeness().ready_to_submit);
        assert!(!empty.validate_strict().is_empty());

        // Merge same target/category dedups; conflict and mismatch refuse.
        let more = EvidenceBundle::new(
            "case-2", ReportCategory::ScamFraud, 1_760_000_200, "note",
            TargetType::Username, "https://t.me/Suspect", "t2", "d2", None,
            vec![item(-100, 7, "send money"), item(-100, 9, "more")],
        )
        .unwrap();
        let merged = weak.merge(&more).unwrap();
        assert_eq!(merged.items.len(), 2);
        assert!(merged.verify());
        let conflict = EvidenceBundle::new(
            "case-3", ReportCategory::ScamFraud, 1_760_000_200, "",
            TargetType::Username, "@suspect", "t", "d", None,
            vec![item(-100, 7, "different text")],
        )
        .unwrap();
        assert!(matches!(
            weak.merge(&conflict),
            Err(EvidenceError::DuplicateItem(-100, 7))
        ));
        let other = EvidenceBundle::new(
            "case-4", ReportCategory::Spam, 1_760_000_200, "",
            TargetType::Username, "@suspect", "t", "d", None, vec![],
        )
        .unwrap();
        assert_eq!(weak.merge(&other), Err(EvidenceError::MergeMismatch));

        // Strict import: duplicate items smuggled past the constructor.
        let mut value: serde_json::Value =
            serde_json::from_str(&merged.export_json().unwrap()).unwrap();
        let dup = value["items"][0].clone();
        value["items"].as_array_mut().unwrap().push(dup);
        assert!(matches!(
            EvidenceBundle::import_json(&value.to_string()),
            Err(EvidenceError::DuplicateItem(..))
        ));
    }
}
