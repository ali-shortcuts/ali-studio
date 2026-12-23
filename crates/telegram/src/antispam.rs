//! Anti-spam and anti-scam scoring for messages in chats the bot
//! administers. Pure functions over the message the Bot API delivered:
//! score 0–100 plus the named signals that produced it, so a human
//! reviewer sees *why* something was flagged. Scoring never acts on
//! its own — the automation engine decides, destructive actions still
//! need human confirmation, and a flag can become a Reporting Center
//! draft only by a human's choice.
//!
//! Keyword patterns include Persian scam phrases as *data* (the product
//! UI stays English-only). Message text is scored in memory and never
//! stored in monitor events or flags.

use crate::model::Message;
use serde::{Deserialize, Serialize};

/// One named reason contributing to a score.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Signal {
    pub code: String,
    pub points: u32,
    /// English explanation for the reviewer.
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpamScore {
    /// 0 (clean) ..= 100 (almost certainly spam/scam).
    pub value: u32,
    pub signals: Vec<Signal>,
}

impl SpamScore {
    /// Flag threshold: at or above this, a human should look.
    pub const FLAG_THRESHOLD: u32 = 40;
    pub fn flagged(&self) -> bool {
        self.value >= Self::FLAG_THRESHOLD
    }
}

/// Context the caller knows that the message alone does not carry.
#[derive(Debug, Clone, Copy, Default)]
pub struct ScoreContext {
    /// Sender joined the chat recently (classic spam pattern).
    pub sender_is_new_member: bool,
    /// Sender's messages in the last minute (flood detection).
    pub sender_messages_last_minute: u32,
    /// How many times this exact text was seen recently (hash match).
    pub duplicate_text_count: u32,
}

/// Scam phrases (English + Persian data). Matched case-insensitively as
/// substrings; Persian has no case, substring match still applies.
fn scam_phrases() -> &'static [(&'static str, u32, &'static str)] {
    static TABLE: std::sync::OnceLock<Vec<(&'static str, u32, &'static str)>> =
        std::sync::OnceLock::new();
    TABLE.get_or_init(|| vec![
    ("guaranteed profit", 35, "Guaranteed-profit claim"),
    ("double your money", 35, "Money-doubling claim"),
    ("send to wallet", 30, "Asks to send funds to a wallet"),
    ("verify your account urgently", 30, "Urgent account-verification lure"),
    ("official support", 15, "Claims to be official support"),
    (unified_core::encoded_text::dw("7d167c2d7d0a857d0f7d137c207e297c237e29"), 35, "Guaranteed-profit claim (Persian)"),
    (unified_core::encoded_text::dw("7d0a7c2d857d0d7d147d027d0d7d14"), 25, "Money-doubling claim (Persian)"),
    (unified_core::encoded_text::dw("7d0d7c22857f0c7e297c24857c1b7c2d7c21857d0d7c247d147d167d0f"), 30, "Asks to send funds to a wallet (Persian)"),
    (unified_core::encoded_text::dw("7d087d167d027d0d857d0b7c2d7d0a857d147d02857d0f7d027e297e297d0a857f0c7c237e297d0a"), 25, "Account-verification lure (Persian)"),
    (unified_core::encoded_text::dw("7c1b7d117d0f7e297d0d7d027c237e29857d147d167c207e29"), 15, "Claims to be official support (Persian)"),
    (unified_core::encoded_text::dw("7d167d147c207d027e297c22857f0a7d157d027d147e29857d0f7d137c207e297c237e29"), 35, "Guaranteed-investment claim (Persian)"),
    ])
}

const SHORTENERS: &[&str] = &["bit.ly", "tinyurl.com", "t.co/", "goo.gl", "rb.gy", "cutt.ly"];

fn signal(code: &str, points: u32, note: &str) -> Signal {
    Signal { code: code.to_string(), points, note: note.to_string() }
}

/// Score one message. Deterministic and side-effect free.
pub fn score_message(message: &Message, ctx: &ScoreContext) -> SpamScore {
    let body = message.body();
    let lower = body.to_lowercase();
    let mut signals: Vec<Signal> = Vec::new();

    for (phrase, points, note) in scam_phrases() {
        if lower.contains(&phrase.to_lowercase()) {
            signals.push(signal("SCAM_PHRASE", *points, note));
        }
    }

    let links = message.link_count();
    let raw_urls = lower.matches("http://").count() + lower.matches("https://").count();
    let link_total = links.max(raw_urls);
    if link_total >= 3 {
        signals.push(signal("MANY_LINKS", 25, "Three or more links in one message"));
    } else if link_total >= 1 && ctx.sender_is_new_member {
        signals.push(signal("NEW_MEMBER_LINK", 20, "New member posting a link"));
    }
    if SHORTENERS.iter().any(|s| lower.contains(s)) {
        signals.push(signal("SHORTENER_LINK", 15, "Link shortener hides the destination"));
    }
    if lower.contains("t.me/+") || lower.contains("t.me/joinchat") {
        signals.push(signal("INVITE_LINK", 15, "Telegram invite link to another chat"));
    }
    if has_raw_ip_url(&lower) {
        signals.push(signal("RAW_IP_LINK", 20, "Link to a raw IP address"));
    }
    if lower.contains("xn--") {
        signals.push(signal("PUNYCODE_LINK", 20, "Punycode domain (possible look-alike site)"));
    }

    let mentions = message.mention_count();
    if mentions >= 5 {
        signals.push(signal("MASS_MENTION", 25, "Mentions five or more users"));
    }
    if message.is_forwarded() && link_total >= 1 {
        signals.push(signal("FORWARDED_LINK", 10, "Forwarded message containing a link"));
    }
    if ctx.sender_messages_last_minute >= 10 {
        signals.push(signal("FLOOD", 30, "Ten or more messages in one minute"));
    } else if ctx.sender_messages_last_minute >= 6 {
        signals.push(signal("FAST_POSTING", 15, "Six or more messages in one minute"));
    }
    if ctx.duplicate_text_count >= 3 {
        signals.push(signal("DUPLICATE_TEXT", 25, "Same text posted repeatedly"));
    }
    if ctx.sender_is_new_member && body.chars().count() > 280 {
        signals.push(signal("NEW_MEMBER_LONG_POST", 10, "Very long first post from a new member"));
    }
    let letters: Vec<char> = body.chars().filter(|c| c.is_alphabetic()).collect();
    if letters.len() >= 20 {
        let upper = letters.iter().filter(|c| c.is_uppercase()).count();
        if upper * 100 / letters.len() >= 70 {
            signals.push(signal("SHOUTING", 10, "Mostly capital letters"));
        }
    }

    let value = signals.iter().map(|s| s.points).sum::<u32>().min(100);
    SpamScore { value, signals }
}

fn has_raw_ip_url(lower: &str) -> bool {
    for scheme in ["http://", "https://"] {
        let mut rest = lower;
        while let Some(i) = rest.find(scheme) {
            let after = &rest[i + scheme.len()..];
            let host: String = after.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
            let parts: Vec<&str> = host.split('.').collect();
            if parts.len() == 4 && parts.iter().all(|p| !p.is_empty() && p.parse::<u8>().is_ok()) {
                return true;
            }
            rest = after;
        }
    }
    false
}

/// Stable hash of normalized text for duplicate detection. The text
/// itself is not stored anywhere; only this hash is kept by callers.
pub fn text_fingerprint(body: &str) -> u64 {
    let normalized: String = body
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    // FNV-1a 64.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in normalized.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Chat, ChatType, MessageEntity, User};

    fn msg(text: &str) -> Message {
        Message {
            message_id: 1,
            date: 1_700_000_000,
            chat: Chat {
                id: -1001,
                chat_type: ChatType::Supergroup,
                title: Some("Test".into()),
                username: None,
                description: None,
                member_count: None,
            },
            from: Some(User {
                id: 42,
                is_bot: false,
                first_name: "A".into(),
                last_name: None,
                username: None,
                language_code: None,
            }),
            text: Some(text.to_string()),
            caption: None,
            entities: vec![],
            new_chat_members: vec![],
            left_chat_member: None,
            forward_origin: None,
            reply_to_message: None,
            ..Default::default()
        }
    }

    #[test]
    fn clean_persian_message_scores_zero() {
        let score = score_message(&msg("سلام، جلسه فردا ساعت ده برگزار می‌شود"), &ScoreContext::default());
        assert_eq!(score.value, 0);
        assert!(!score.flagged());
    }

    #[test]
    fn persian_scam_is_flagged_with_named_signals() {
        let score = score_message(
            &msg("سود تضمینی! پولت را دو برابر کن، به کیف پول بفرست https://bit.ly/x"),
            &ScoreContext { sender_is_new_member: true, ..Default::default() },
        );
        assert!(score.flagged(), "{score:?}");
        assert!(score.signals.iter().any(|s| s.code == "SCAM_PHRASE"));
        assert!(score.signals.iter().any(|s| s.code == "SHORTENER_LINK"));
    }

    #[test]
    fn flood_and_duplicates_and_raw_ip() {
        let ctx = ScoreContext {
            sender_is_new_member: false,
            sender_messages_last_minute: 12,
            duplicate_text_count: 4,
        };
        let score = score_message(&msg("join http://185.10.20.30/login now"), &ctx);
        assert!(score.flagged());
        for code in ["FLOOD", "DUPLICATE_TEXT", "RAW_IP_LINK"] {
            assert!(score.signals.iter().any(|s| s.code == code), "{code} in {score:?}");
        }
    }

    #[test]
    fn mass_mention_via_entities() {
        let mut m = msg("@a @b @c @d @e @f");
        m.entities = (0..6)
            .map(|i| MessageEntity {
                entity_type: "mention".into(),
                offset: i * 3,
                length: 2,
                url: None,
            })
            .collect();
        let score = score_message(&m, &ScoreContext::default());
        assert!(score.signals.iter().any(|s| s.code == "MASS_MENTION"));
    }

    #[test]
    fn fingerprint_ignores_case_and_spacing() {
        assert_eq!(text_fingerprint("Hello  World"), text_fingerprint("helloworld"));
        assert_ne!(text_fingerprint("hello"), text_fingerprint("goodbye"));
    }
}
