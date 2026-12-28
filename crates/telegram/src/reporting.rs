//! Reporting Center workflow + anti-scam flagging (wave 10, lane 16).
//!
//! Boundaries (DECISION-0.1 + HANDOFF-TO-ALI-STUDIO, read-only specs):
//! lawful Bot-API-only, own administered chats, evidence-based genuine
//! reports submitted once through Telegram's official routes. Excluded by
//! design — no API exists for: mass/fake reporting, spam, forced member
//! adding, artificial engagement, private-data scraping, unban/limit
//! bypass. A ban is Telegram's decision; nothing here guarantees one.
//! Flagging never auto-reports and never stores full message text
//! (rule names + score + chat/message ids only); a human reviews every
//! flag and alone decides to open a draft case. No token in logs/events.

use crate::evidence::{normalize_target, redact_tokens, EvidenceBundle, MessageRef, ReportCategory, TargetType};
use serde::{Deserialize, Serialize};

/// Official submission guidance shown in UI/CLI/MCP (English-only UI).
pub const OFFICIAL_ROUTE_GUIDANCE: &str = "Submit once, truthfully, through Telegram's official in-app Report flow (long-press the message/profile -> Report) or Telegram's official abuse channels, attaching this evidence bundle. Telegram decides the outcome; no ban is guaranteed. Never mass-report, never submit fake or duplicate reports, and never pay anyone claiming they can ban or unban an account.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaseStatus {
    Draft,
    Ready,
    Submitted,
    /// Telegram acknowledged / is reviewing (handoff: under_review).
    UnderReview,
    /// Telegram acted (handoff: action_taken). Terminal.
    ActionTaken,
    Rejected,
}

impl CaseStatus {
    pub fn allowed_next(self) -> &'static [CaseStatus] {
        use CaseStatus::*;
        match self {
            Draft => &[Ready],
            Ready => &[Draft, Submitted],
            Submitted => &[UnderReview],
            UnderReview => &[ActionTaken, Rejected],
            ActionTaken | Rejected => &[],
        }
    }
    pub fn is_terminal(self) -> bool {
        self.allowed_next().is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transition {
    pub from: CaseStatus,
    pub to: CaseStatus,
    pub at_unix: i64,
    /// Human actor label (never a token/secret).
    pub actor: String,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReportCase {
    pub bundle: EvidenceBundle,
    pub status: CaseStatus,
    pub history: Vec<Transition>,
    /// Which official route was used, recorded at submission.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submission_route: Option<String>,
}

impl ReportCase {
    pub fn new(bundle: EvidenceBundle) -> Self {
        Self { bundle, status: CaseStatus::Draft, history: Vec::new(), submission_route: None }
    }

    /// The only way status changes. Illegal transitions are rejected;
    /// `Ready` requires non-empty, hash-verified evidence; `Submitted`
    /// requires naming the official route used. Every change is audited
    /// in `history` (caller persists + emits monitor event).
    pub fn transition(
        &mut self,
        to: CaseStatus,
        at_unix: i64,
        actor: &str,
        note: &str,
        official_route: Option<&str>,
    ) -> Result<MonitorEvent, ReportingError> {
        if !self.status.allowed_next().contains(&to) {
            return Err(ReportingError::IllegalTransition { from: self.status, to });
        }
        // Audit integrity: a transition needs a named human actor, a
        // plausible non-decreasing timestamp, and bounded free text.
        if actor.trim().is_empty()
            || actor.chars().count() > 128
            || note.chars().count() > 2000
            || at_unix <= 0
            || self.history.last().map(|h| at_unix < h.at_unix).unwrap_or(false)
        {
            return Err(ReportingError::IllegalTransition { from: self.status, to });
        }
        // Wave 13: Ready requires the hard completeness checks
        // (evidence present, hash-verified, target named, message
        // located, exact category when Other) — not merely non-empty.
        if to == CaseStatus::Ready && !self.bundle.completeness().ready_to_submit {
            return Err(ReportingError::EvidenceNotReady);
        }
        if to == CaseStatus::Submitted {
            match official_route {
                Some(r) if !r.trim().is_empty() && r.chars().count() <= 200 => {
                    self.submission_route = Some(crate::evidence::redact_tokens(r))
                }
                _ => return Err(ReportingError::MissingOfficialRoute),
            }
        }
        let from = self.status;
        self.status = to;
        self.history.push(Transition {
            from,
            to,
            at_unix,
            actor: redact_tokens(actor),
            note: crate::evidence::redact_tokens(note),
        });
        Ok(MonitorEvent::CaseTransition {
            case_id: self.bundle.case_id.clone(),
            from,
            to,
            at_unix,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReportingError {
    IllegalTransition { from: CaseStatus, to: CaseStatus },
    EvidenceNotReady,
    MissingOfficialRoute,
}
impl std::fmt::Display for ReportingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for ReportingError {}

/// Duplicate detection: same normalized target, or same evidence
/// fingerprint, or overlapping referenced messages. Returns case ids to
/// warn about before submitting — warning only, human decides.
pub fn find_duplicates<'a>(existing: &'a [ReportCase], candidate: &EvidenceBundle) -> Vec<&'a str> {
    let cand_keys: std::collections::HashSet<(i64, i64)> =
        candidate.items.iter().map(|i| i.key()).collect();
    let cand_target = normalize_target(&candidate.target_value);
    existing
        .iter()
        .filter(|c| c.bundle.case_id != candidate.case_id)
        .filter(|c| {
            // An empty target or empty evidence set is not an
            // identity: unrelated drafts must not warn as duplicates.
            (!cand_target.is_empty()
                && normalize_target(&c.bundle.target_value) == cand_target)
                || (!candidate.items.is_empty()
                    && c.bundle.fingerprint() == candidate.fingerprint())
                || c.bundle.items.iter().any(|i| cand_keys.contains(&i.key()))
        })
        .map(|c| c.bundle.case_id.as_str())
        .collect()
}

// ---------- Anti-scam flagging (own chats, human review, never auto) ----------

pub const FLAG_THRESHOLD: u32 = 40;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScamFlag {
    pub rule: String,
    pub score: u32,
}

/// Score one message the bot legitimately saw in an administered chat.
/// Pure function; Persian keywords are data patterns, not UI text.
/// Returns flags only — caller stores rule/score/ids, NOT the text.
pub fn flag_message(text: &str) -> Vec<ScamFlag> {
    let t = text.to_lowercase();
    // Wave 21: phrase needles also match through the antispam
    // normalization (separators/zero-width/leetspeak), so the two
    // scorers cannot disagree on an obfuscated scam phrase.
    let normalized = crate::antispam::normalize_scam_text(text);
    let collapsed = crate::antispam::collapse_repeats(&normalized);
    let mut flags = Vec::new();
    let mut add = |rule: &str, score: u32, needles: &[&str]| {
        if needles.iter().any(|n| {
            // A single short ASCII word (e.g. "otp") must match as a
            // whole token: substring matching flags "footprint".
            // Leet-folded and letter-spaced forms still count.
            if !n.is_empty()
                && n.chars().all(|c| c.is_ascii_alphanumeric())
                && n.chars().count() <= 4
            {
                let tokens: Vec<String> = t
                    .split(|c: char| !c.is_alphanumeric())
                    .filter(|w| !w.is_empty())
                    .map(crate::antispam::normalize_scam_text)
                    .collect();
                let joined: String = tokens
                    .iter()
                    .filter(|w| w.chars().count() == 1)
                    .cloned()
                    .collect();
                return tokens.iter().any(|w| w == n) || joined.contains(n);
            }
            t.contains(n)
                || crate::antispam::scam_phrase_matches(&normalized, &collapsed, n)
        }) {
            flags.push(ScamFlag { rule: rule.into(), score });
        }
    };
    add("guaranteed_profit", 40, &["guaranteed profit", unified_core::encoded_text::dw("7d167c2d7d0a857d0f7d137c207e297c237e29"), unified_core::encoded_text::dw("7f0e7c197c22857d0f7d137c207e297c237c2f")]);
    add("money_doubling", 40, &["double your money", unified_core::encoded_text::dw("7d0a7c2d857d0d7d147d027d0d7d14"), unified_core::encoded_text::dw("7c1b7e297d167e35857d0a7c2d7c22857f237c237d0a7c22")]);
    add("asks_secret_code", 50, &[
        "send me the code", "verification code", "otp", "seed phrase", unified_core::encoded_text::dw("7d147c207d17857e297f0c7d0d7d027d14857c207d107d147c24"),
        unified_core::encoded_text::dw("7f0c7d0a857d0f7d067e297e297d0a857d147d02857d0d7c247d147d167d0f"), unified_core::encoded_text::dw("7c1b7d167c2d7d147d0a7d0f857d147d02857d0d7c247d147d167d0f"),
    ]);
    add("send_to_wallet", 30, &["send to wallet", unified_core::encoded_text::dw("7d0d7c22857f0c7e297c24857c1b7c2d7c21857d0d7c247d147d167d0f"), "wallet address"]);
    add("urgent_verification", 30, &[
        "account will be suspended", "verify now", unified_core::encoded_text::dw("7d087d167d027d0d7d0f857c207d167d0a7c2d7d0a857c207e294725297d117c2d7d0a"), unified_core::encoded_text::dw("7c227c207e297c23857d087d027c217d02857d0f7d067e297e297d0a857f0c7c23"),
    ]);
    add("impersonation_support", 30, &[
        "official support", "telegram support team", unified_core::encoded_text::dw("7c1b7d117d0f7e297d0d7d027c237e29857d147d167c207e29857d0f7c217f0a7d147d027c20"), unified_core::encoded_text::dw("7d0f7e297c20857c1b7d117d0f7e297d0d7d027c237e29"),
    ]);
    add("gift_card_payment", 30, &["gift card", unified_core::encoded_text::dw("7f0c7d027d147d0f857c227d0a7e297c22")]);
    // Wave 21: common shapes that previously scored 0 here too.
    add("buy_followers", 30, &["buy followers", "buy subscribers"]);
    add("crypto_giveaway", 35, &["crypto giveaway", "free crypto"]);
    add("fast_earnings", 30, &["earn money fast", "guaranteed income", "free money"]);
    add("prize_lure", 30, &["claim your prize", "you have won"]);
    // Suspicious link shapes: shortener / punycode / raw-IP / login
    // lure. A bare shortener host with no scheme is still a link a
    // reader can tap/copy, and a shortener name glued inside a
    // longer host (rabbit.ly, bit.ly.evil.example) is not one:
    // same host-boundary rule as antispam, so the two scorers agree.
    let shortener = crate::antispam::SHORTENERS
        .iter()
        .any(|host| crate::antispam::contains_host_token(&t, host));
    let has_link = t.contains("http://")
        || t.contains("https://")
        || crate::antispam::contains_host_token(&t, "t.me/")
        || shortener;
    if shortener
        || (has_link
            && ["xn--", "login", unified_core::encoded_text::dw("7c2d7d147c2d7d0a857d0d7c22857d087d167d027d0d")]
                .iter()
                .any(|n| t.contains(n)))
    {
        flags.push(ScamFlag { rule: "suspicious_link".into(), score: 30 });
    }
    if has_link && t.split_whitespace().any(|w| {
        // Authority only: strip scheme, path/query/fragment, userinfo
        // and port, and surrounding punctuation, then require four
        // real octets (a version string like 999.999.999.999 is not
        // an IP link; 185.220.1.9:8443/login. is).
        let w = w.trim_matches(|c| matches!(c, '<' | '>' | '(' | ')' | '[' | ']' | '{' | '}' | '"' | '\'' | ',' | ';' | '!' | '?' | '.'));
        let rest = w
            .strip_prefix("https://")
            .or_else(|| w.strip_prefix("http://"))
            .unwrap_or(w);
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        let hostport = authority.rsplit('@').next().unwrap_or(authority);
        let host = match hostport.rsplit_once(':') {
            Some((h, p)) if !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()) => h,
            _ => hostport,
        };
        let octets: Vec<&str> = host.split('.').collect();
        octets.len() == 4
            && octets.iter().all(|p| {
                !p.is_empty()
                    && p.chars().all(|c| c.is_ascii_digit())
                    && p.parse::<u32>().map(|v| v <= 255).unwrap_or(false)
            })
    }) {
        flags.push(ScamFlag { rule: "raw_ip_link".into(), score: 30 });
    }
    flags
}

pub fn flag_score(flags: &[ScamFlag]) -> u32 {
    // Saturating: restored/hostile flag scores must not overflow.
    flags.iter().fold(0u32, |acc, f| acc.saturating_add(f.score)).min(100)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewState {
    Pending,
    Confirmed,
    Dismissed,
}

/// Human-review queue entry. Deliberately has NO message-text field:
/// only ids, rule names and score are stored (data minimization).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReviewItem {
    pub chat_id: i64,
    pub message_id: i64,
    pub sender_id: Option<i64>,
    pub timestamp_unix: i64,
    pub flags: Vec<ScamFlag>,
    pub score: u32,
    pub state: ReviewState,
    pub reviewed_by: Option<String>,
}

#[derive(Debug, Default, Clone)]
pub struct ReviewQueue {
    pub items: Vec<ReviewItem>,
}

impl ReviewQueue {
    /// Ingest one observed message. Below threshold: nothing stored.
    /// At/above: queued for a human. Never reports, never acts.
    pub fn ingest(&mut self, msg: &MessageRef) -> Option<MonitorEvent> {
        let flags = flag_message(&msg.text);
        let score = flag_score(&flags);
        if score < FLAG_THRESHOLD {
            return None;
        }
        if self.items.iter().any(|i| i.chat_id == msg.chat_id && i.message_id == msg.message_id) {
            return None; // already queued
        }
        self.items.push(ReviewItem {
            chat_id: msg.chat_id,
            message_id: msg.message_id,
            sender_id: msg.sender_id,
            timestamp_unix: msg.timestamp_unix,
            flags,
            score,
            state: ReviewState::Pending,
            reviewed_by: None,
        });
        Some(MonitorEvent::ScamFlagRaised {
            chat_id: msg.chat_id,
            message_id: msg.message_id,
            score,
        })
    }

    pub fn pending(&self) -> Vec<&ReviewItem> {
        self.items.iter().filter(|i| i.state == ReviewState::Pending).collect()
    }

    /// Insert one already-journaled flag during ingestion apply/replay.
    /// Returns false when this chat/message is already queued (the
    /// human already has it; never a second entry for one message).
    pub fn restore_item(&mut self, item: ReviewItem) -> bool {
        if self.items.iter().any(|i| i.chat_id == item.chat_id && i.message_id == item.message_id) {
            return false;
        }
        self.items.push(item);
        true
    }

    /// Human decision. Confirming only marks the item; turning it into a
    /// report draft is a separate explicit step ([`draft_from_review`])
    /// where the human supplies the quote/note. No auto-report path exists.
    pub fn decide(&mut self, chat_id: i64, message_id: i64, confirm: bool, reviewer: &str) -> bool {
        if reviewer.trim().is_empty() || reviewer.chars().count() > 128 {
            return false;
        }
        if let Some(item) = self
            .items
            .iter_mut()
            .find(|i| i.chat_id == chat_id && i.message_id == message_id && i.state == ReviewState::Pending)
        {
            item.state = if confirm { ReviewState::Confirmed } else { ReviewState::Dismissed };
            item.reviewed_by = Some(redact_tokens(reviewer));
            true
        } else {
            false
        }
    }
}

/// Prefilled DRAFT case from a human-confirmed flag. The human supplies
/// the evidence quote they saw; status starts at Draft like any case.
#[allow(clippy::too_many_arguments)]
pub fn draft_from_review(
    item: &ReviewItem,
    case_id: &str,
    created_unix: i64,
    target_type: TargetType,
    target_value: &str,
    title: &str,
    human_quote: &str,
    reporter_note: &str,
) -> Result<ReportCase, crate::evidence::EvidenceError> {
    // Only a human-confirmed flag may become a draft case; a pending
    // or dismissed flag must never be drafted as if confirmed.
    if item.state != ReviewState::Confirmed {
        return Err(crate::evidence::EvidenceError::NotConfirmed);
    }
    let evidence = MessageRef::new(
        item.chat_id,
        item.message_id,
        item.sender_id,
        None,
        item.timestamp_unix,
        human_quote,
        None,
    )?;
    let bundle = EvidenceBundle::new(
        case_id,
        ReportCategory::ScamFraud,
        created_unix,
        reporter_note,
        target_type,
        target_value,
        title,
        &format!(
            "Flagged in own chat (score {}, rules: {}); confirmed by human reviewer {}.",
            item.score,
            item.flags.iter().map(|f| f.rule.as_str()).collect::<Vec<_>>().join(", "),
            item.reviewed_by.as_deref().unwrap_or("unknown")
        ),
        None,
        vec![evidence],
    )?;
    Ok(ReportCase::new(bundle))
}

/// Unified-monitor events (one monitor file for all sections). Carry ids,
/// scores and statuses only — never tokens, never full message text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum MonitorEvent {
    #[serde(rename = "telegram.scam_flag.raised")]
    ScamFlagRaised { chat_id: i64, message_id: i64, score: u32 },
    #[serde(rename = "telegram.case.transition")]
    CaseTransition { case_id: String, from: CaseStatus, to: CaseStatus, at_unix: i64 },
    #[serde(rename = "telegram.case.duplicate_warned")]
    DuplicateWarned { case_id: String, duplicates: Vec<String> },
    #[serde(rename = "telegram.bundle.exported")]
    BundleExported { case_id: String, format: String },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::evidence::TargetType;

    fn bundle(case: &str, target: &str, msg: i64) -> EvidenceBundle {
        EvidenceBundle::new(
            case, ReportCategory::ScamFraud, 1_760_000_100, "note",
            TargetType::Username, target, "t", "d", None,
            vec![MessageRef::new(-100, msg, Some(9), None, 1_760_000_000, "سود تضمینی", None).unwrap()],
        ).unwrap()
    }

    #[test]
    fn state_machine_legal_and_illegal() {
        let mut c = ReportCase::new(bundle("c1", "@Suspect", 1));
        assert_eq!(c.bundle.target_value, "suspect");
        // Illegal: draft -> submitted, draft -> action_taken.
        assert!(matches!(
            c.transition(CaseStatus::Submitted, 1, "ali", "", Some("in-app")),
            Err(ReportingError::IllegalTransition { .. })));
        assert!(c.transition(CaseStatus::ActionTaken, 1, "ali", "", None).is_err());
        c.transition(CaseStatus::Ready, 2, "ali", "", None).unwrap();
        c.transition(CaseStatus::Draft, 3, "ali", "edit", None).unwrap(); // ready->draft
        c.transition(CaseStatus::Ready, 4, "ali", "", None).unwrap();
        // Submitted needs the official route named.
        assert_eq!(c.transition(CaseStatus::Submitted, 5, "ali", "", None),
                   Err(ReportingError::MissingOfficialRoute));
        c.transition(CaseStatus::Submitted, 5, "ali", "", Some("official in-app Report")).unwrap();
        c.transition(CaseStatus::UnderReview, 6, "ali", "", None).unwrap();
        c.transition(CaseStatus::ActionTaken, 7, "ali", "", None).unwrap();
        assert!(c.status.is_terminal());
        assert!(c.transition(CaseStatus::Draft, 8, "ali", "", None).is_err());
        assert_eq!(c.history.len(), 6);
    }

    #[test]
    fn empty_evidence_cannot_be_ready() {
        let b = EvidenceBundle::new("c2", ReportCategory::Other, 1_760_000_100, "",
            TargetType::User, "x", "t", "d", Some("other-genuine".into()), vec![]).unwrap();
        let mut c = ReportCase::new(b);
        assert_eq!(c.transition(CaseStatus::Ready, 1, "ali", "", None),
                   Err(ReportingError::EvidenceNotReady));
    }

    #[test]
    fn flagging_threshold_and_human_review_only() {
        let mut q = ReviewQueue::default();
        let benign = MessageRef::new(-100, 1, Some(1), None, 1_760_000_000, "سلام، جلسه فردا است", None).unwrap();
        assert!(q.ingest(&benign).is_none());
        let scam = MessageRef::new(-100, 2, Some(9), None, 1_760_000_000,
            "سود تضمینی! پولت دو برابر می‌شود، رمز یکبار مصرف را بفرست", None).unwrap();
        let ev = q.ingest(&scam).expect("flagged");
        assert!(matches!(ev, MonitorEvent::ScamFlagRaised { score, .. } if score >= FLAG_THRESHOLD));
        assert_eq!(q.pending().len(), 1);
        // Stored item carries no message text.
        let json = serde_json::to_string(&q.items[0]).unwrap();
        assert!(!json.contains("سود تضمینی"));
        assert!(q.decide(-100, 2, true, "ali"));
        assert!(!q.decide(-100, 2, true, "ali"), "already decided");
        let draft = draft_from_review(&q.items[0], "c3", 1_760_000_200,
            TargetType::Username, "@suspect", "Scam", "سود تضمینی", "seen in own group").unwrap();
        assert_eq!(draft.status, CaseStatus::Draft, "human-confirmed flag = draft only, never auto-report");
    }

    #[test]
    fn flagging_word_boundaries_and_raw_ip_shapes() {
        // "otp" inside another word is not a secret-code ask.
        assert!(flag_message("the footprint photo is ready").is_empty());
        assert!(flag_message("send the otp now")
            .iter()
            .any(|f| f.rule == "asks_secret_code"));
        // Raw-IP link with a port and trailing punctuation still flags;
        // an out-of-range dotted quad is not an IP link.
        assert!(flag_message("open https://185.220.1.9:8443/login.")
            .iter()
            .any(|f| f.rule == "raw_ip_link"));
        assert!(!flag_message("version 999.999.999.999 notes https://example.com")
            .iter()
            .any(|f| f.rule == "raw_ip_link"));
        // Empty target / empty evidence must not make unrelated
        // draft cases look like duplicates of each other.
        let empty = |case: &str| {
            EvidenceBundle::new(case, ReportCategory::ScamFraud, 1_760_000_100, "",
                TargetType::User, "", "t", "d", None, vec![]).unwrap()
        };
        let existing = vec![ReportCase::new(empty("e1"))];
        assert!(find_duplicates(&existing, &empty("e2")).is_empty());
    }

    #[test]
    fn duplicates_by_target_and_overlap() {
        let existing = vec![ReportCase::new(bundle("c1", "https://t.me/Suspect", 1))];
        assert_eq!(find_duplicates(&existing, &bundle("c2", "@SUSPECT", 99)), vec!["c1"]);
        assert_eq!(find_duplicates(&existing, &bundle("c3", "@other", 1)), vec!["c1"], "overlap");
        assert!(find_duplicates(&existing, &bundle("c4", "@other", 55)).is_empty());
    }

    #[test]
    fn flagging_resists_keyword_evasion_and_bare_shorteners() {
        // Look-alike / stretched scam phrases flag here too, so the
        // reporting scorer cannot disagree with antispam.
        for text in [
            "guaranteed pr\u{043e}fit",
            "guaranteeeed profit",
            "s\u{20ac}nd me the code",
        ] {
            assert!(!flag_message(text).is_empty(), "{text:?} evaded flagging");
        }
        // Bare shortener (no scheme) is a suspicious link; a
        // shortener name inside a longer host is not.
        assert!(flag_message("open bit.ly/abc now")
            .iter().any(|f| f.rule == "suspicious_link"));
        assert!(!flag_message("see https://rabbit.ly/page")
            .iter().any(|f| f.rule == "suspicious_link"));
        assert!(!flag_message("see https://bit.ly.evil.example/page")
            .iter().any(|f| f.rule == "suspicious_link"));
    }
}
