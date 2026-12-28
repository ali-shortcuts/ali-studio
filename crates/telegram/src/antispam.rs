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
    /// Plain band name for UI/CLI wording (wave 21): a bare number
    /// told reviewers neither how serious it was nor what happens
    /// next.
    pub fn band(&self) -> &'static str {
        match self.value {
            0 => "clean",
            1..=39 => "low",
            40..=69 => "review",
            _ => "high",
        }
    }
    /// One-line English explanation: score, band, threshold, the
    /// signals that produced it, and the honest next step. A clean
    /// score is never worded as proof of safety.
    pub fn summary_en(&self) -> String {
        if self.signals.is_empty() {
            return format!(
                "spam score {}/100 (clean; flag threshold {}): no spam signals \
                 matched — that is not proof the message is safe, and no action was taken",
                self.value,
                Self::FLAG_THRESHOLD
            );
        }
        let signals: Vec<String> = self
            .signals
            .iter()
            .map(|s| format!("{} +{} ({})", s.code, s.points, s.note))
            .collect();
        let next = if self.flagged() {
            "at/above the flag threshold, so a human should review it; nothing was auto-applied"
        } else {
            "below the flag threshold, so it is not queued by score alone; no action was taken"
        };
        format!(
            "spam score {}/100 ({}; flag threshold {}): {}; {next}",
            self.value,
            self.band(),
            Self::FLAG_THRESHOLD,
            signals.join("; ")
        )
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
    // Wave 21: common spam/scam shapes the live audit scored 0.
    ("buy followers", 30, "Sells followers"),
    ("buy subscribers", 30, "Sells subscribers"),
    ("free crypto", 30, "Free-crypto lure"),
    ("crypto giveaway", 35, "Crypto giveaway lure"),
    ("earn money fast", 30, "Fast-earnings claim"),
    ("guaranteed income", 35, "Guaranteed-income claim"),
    ("claim your prize", 30, "Prize-claim lure"),
    ("you have won", 25, "Fake prize claim"),
    ("free money", 30, "Free-money lure"),
    ("trading signals", 20, "Paid trading-signals pitch"),
    ("send the code", 35, "Asks for a verification code"),
    ("send me the code", 40, "Asks for a verification code"),
    ("seed phrase", 40, "Mentions a wallet seed phrase"),
    ("send your private key", 40, "Asks for a private key"),
    ("account will be suspended", 30, "Account-suspension threat"),
    ("verify now", 20, "Urgent verification lure"),
    (unified_core::encoded_text::dw("7d167c2d7d0a857d0f7d137c207e297c237e29"), 35, "Guaranteed-profit claim (Persian)"),
    (unified_core::encoded_text::dw("7d0a7c2d857d0d7d147d027d0d7d14"), 25, "Money-doubling claim (Persian)"),
    (unified_core::encoded_text::dw("7d0d7c22857f0c7e297c24857c1b7c2d7c21857d0d7c247d147d167d0f"), 30, "Asks to send funds to a wallet (Persian)"),
    (unified_core::encoded_text::dw("7d087d167d027d0d857d0b7c2d7d0a857d147d02857d0f7d027e297e297d0a857f0c7c237e297d0a"), 25, "Account-verification lure (Persian)"),
    (unified_core::encoded_text::dw("7c1b7d117d0f7e297d0d7d027c237e29857d147d167c207e29"), 15, "Claims to be official support (Persian)"),
    (unified_core::encoded_text::dw("7d167d147c207d027e297c22857f0a7d157d027d147e29857d0f7d137c207e297c237e29"), 35, "Guaranteed-investment claim (Persian)"),
    ])
}

pub(crate) const SHORTENERS: &[&str] = &["bit.ly", "tinyurl.com", "t.co/", "goo.gl", "rb.gy", "cutt.ly"];

fn signal(code: &str, points: u32, note: &str) -> Signal {
    Signal { code: code.to_string(), points, note: note.to_string() }
}

/// Normalize text for scam-phrase matching (wave 21, hardened):
/// lowercase, zero-width/bidi/combining marks removed, common
/// leetspeak and symbol substitutions folded, Cyrillic/Greek/
/// fullwidth/accented look-alikes folded to the Latin letter they
/// imitate, Arabic-script letter variants folded to the Persian
/// forms the phrase table uses, and everything else
/// non-alphanumeric dropped. So a hyphenated, letter-spaced,
/// leetspeak, look-alike or Arabic-variant spelling all match the
/// same phrase. Used only for phrase matching; link and mention
/// signals keep reading the original text.
pub fn normalize_scam_text(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    for (i, raw) in chars.iter().enumerate() {
        // Symbol leetspeak (prof!t, s<euro>nd) counts only between
        // letters/digits: a trailing "!" is punctuation, and
        // folding it would change duplicate fingerprints for the
        // same repeated text with/without an exclamation mark.
        let symbol_leet = matches!(raw, '!' | '|' | '+' | '\u{20ac}' | '\u{00a3}' | '\u{00a5}')
            && i > 0
            && chars[i - 1].is_alphanumeric()
            && chars.get(i + 1).map(|c| c.is_alphanumeric()).unwrap_or(false);
        for c in raw.to_lowercase() {
            match fold_scam_char(c, symbol_leet) {
                Some(Fold::Text(t)) => out.push_str(t),
                Some(Fold::Char(c)) => out.push(c),
                None => {}
            }
        }
    }
    out
}

enum Fold {
    Text(&'static str),
    Char(char),
}

/// Fold one already-lowercased character for phrase matching.
/// `None` drops it (separators, marks, controls). Non-ASCII
/// look-alikes are named by codepoint so this file stays
/// English-only; Persian phrase data stays encoded as before.
fn fold_scam_char(c: char, symbol_leet: bool) -> Option<Fold> {
    let cp = c as u32;
    // Zero-width, bidi controls, soft hyphen, combining marks and
    // Arabic vowel marks/tatweel: invisible insertions must not
    // split a keyword.
    if matches!(cp,
        0x00ad | 0x0300..=0x036f | 0x0640 | 0x064b..=0x065f | 0x0670
        | 0x200b..=0x200f | 0x202a..=0x202e | 0x2060..=0x2064 | 0xfeff)
    {
        return None;
    }
    // Fullwidth ASCII look-alikes.
    let c = match cp {
        0xff01..=0xff5e => char::from_u32(cp - 0xfee0).unwrap_or(c),
        _ => c,
    };
    let cp = c as u32;
    // Digit leetspeak, ASCII and Arabic-Indic/Persian digits alike.
    let digit = match cp {
        0x30..=0x39 => Some(cp - 0x30),
        0x0660..=0x0669 => Some(cp - 0x0660),
        0x06f0..=0x06f9 => Some(cp - 0x06f0),
        _ => None,
    };
    if let Some(d) = digit {
        return Some(Fold::Text(["o", "i", "z", "e", "a", "s", "g", "t", "b", "g"][d as usize]));
    }
    let text = match cp {
        // Look-alike letters folded to the Latin letter imitated.
        0x03bf | 0x043e | 0x00f2..=0x00f6 | 0x00f8 | 0x014d | 0x014f | 0x0151 => "o",
        0x03b9 | 0x0456 | 0x0457 | 0x00ec..=0x00ef | 0x012b | 0x012d | 0x012f | 0x0131 => "i",
        0x017e | 0x017a | 0x017c => "z",
        0x03b5 | 0x0435 | 0x00e8..=0x00eb | 0x0113 | 0x0115 | 0x0117 | 0x0119 | 0x011b => "e",
        0x03b1 | 0x0430 | 0x00e0..=0x00e5 | 0x0101 | 0x0103 | 0x0105 => "a",
        0x00e6 => "ae",
        0x0455 | 0x015b | 0x015d | 0x015f | 0x0161 => "s",
        0x00df => "ss",
        0x011f | 0x011d | 0x0121 | 0x0123 => "g",
        0x03c4 | 0x0442 | 0x0163 | 0x0165 | 0x0167 => "t",
        0x03b2 | 0x0432 => "b",
        0x0441 | 0x00e7 | 0x0107 | 0x0109 | 0x010b | 0x010d => "c",
        0x0501 | 0x010f | 0x0111 => "d",
        0x04bb | 0x0125 | 0x0127 => "h",
        0x0458 | 0x0135 => "j",
        0x043a | 0x03ba | 0x0137 => "k",
        0x0142 | 0x013a | 0x013c | 0x013e | 0x0140 => "l",
        0x043c | 0x03bc => "m",
        0x03b7 | 0x00f1 | 0x0144 | 0x0146 | 0x0148 | 0x014b => "n",
        0x03c1 | 0x0440 => "p",
        0x0155 | 0x0157 | 0x0159 => "r",
        0x03c5 | 0x00f9..=0x00fc | 0x016b | 0x016d | 0x016f | 0x0171 | 0x0173 => "u",
        0x03bd => "v",
        0x03c9 => "w",
        0x03c7 | 0x0445 => "x",
        0x03b3 | 0x0443 | 0x00fd | 0x00ff | 0x0177 => "y",
        0x0040 => "a", // @
        0x0024 => "s", // $
        0x0021 | 0x007c if symbol_leet => "i", // ! |
        0x002b if symbol_leet => "t",          // +
        0x20ac if symbol_leet => "e",          // euro sign
        0x00a3 if symbol_leet => "l",          // pound sign
        0x00a5 if symbol_leet => "y",          // yen sign
        _ => {
            // Arabic-script variants folded to the Persian forms
            // the phrase table uses (same folding on both sides).
            let folded = match cp {
                0x064a | 0x0649 | 0x0626 => Some('\u{06cc}'),
                0x0643 => Some('\u{06a9}'),
                0x0629 | 0x06c0 => Some('\u{0647}'),
                0x0624 => Some('\u{0648}'),
                0x0625 | 0x0623 | 0x0622 => Some('\u{0627}'),
                _ => None,
            };
            if let Some(f) = folded {
                return Some(Fold::Char(f));
            }
            // Any other letter/digit (Persian text, other scripts)
            // passes through unchanged; separators drop.
            return if c.is_alphanumeric() { Some(Fold::Char(c)) } else { None };
        }
    };
    Some(Fold::Text(text))
}

/// Collapse every run of the same character to one. Phrase
/// matching also runs on this form (both sides collapsed), so
/// letter-stretching (guaranteeeed, freeee money) cannot evade a
/// keyword; the uncollapsed form stays authoritative for
/// duplicate fingerprints, where hello/helo must differ.
pub(crate) fn collapse_repeats(normalized: &str) -> String {
    let mut out = String::with_capacity(normalized.len());
    let mut prev: Option<char> = None;
    for c in normalized.chars() {
        if prev != Some(c) {
            out.push(c);
            prev = Some(c);
        }
    }
    out
}

/// True when `phrase` matches already-normalized text, allowing
/// letter-stretching on either side.
pub(crate) fn scam_phrase_matches(normalized: &str, collapsed: &str, phrase: &str) -> bool {
    let needle = normalize_scam_text(phrase);
    !needle.is_empty()
        && (normalized.contains(&needle) || collapsed.contains(&collapse_repeats(&needle)))
}

/// Score one message. Deterministic and side-effect free.
pub fn score_message(message: &Message, ctx: &ScoreContext) -> SpamScore {
    let body = message.body();
    let lower = body.to_lowercase();
    let normalized = normalize_scam_text(body);
    let collapsed = collapse_repeats(&normalized);
    let mut signals: Vec<Signal> = Vec::new();

    for (phrase, points, note) in scam_phrases() {
        if scam_phrase_matches(&normalized, &collapsed, phrase) {
            signals.push(signal("SCAM_PHRASE", *points, note));
        }
    }

    // Hidden destinations count too: a text_link entity's URL is
    // where the tap actually goes, so shortener/IP/punycode/invite
    // checks must see it, not only the visible text.
    let entity_urls: Vec<String> = message
        .entities
        .iter()
        .chain(message.caption_entities.iter())
        .filter_map(|e| e.url.as_deref())
        .map(|u| u.to_lowercase())
        .collect();
    let link_text = if entity_urls.is_empty() {
        lower.clone()
    } else {
        format!("{lower} {}", entity_urls.join(" "))
    };
    let links = message.link_count();
    let raw_urls = lower.matches("http://").count() + lower.matches("https://").count();
    let link_total = links.max(raw_urls);
    if link_total >= 3 {
        signals.push(signal("MANY_LINKS", 25, "Three or more links in one message"));
    } else if link_total >= 1 && ctx.sender_is_new_member {
        signals.push(signal("NEW_MEMBER_LINK", 20, "New member posting a link"));
    }
    if SHORTENERS.iter().any(|s| contains_host_token(&link_text, s)) {
        signals.push(signal("SHORTENER_LINK", 15, "Link shortener hides the destination"));
    }
    if contains_host_token(&link_text, "t.me/+") || contains_host_token(&link_text, "t.me/joinchat") {
        signals.push(signal("INVITE_LINK", 15, "Telegram invite link to another chat"));
    }
    if has_raw_ip_url(&link_text) {
        signals.push(signal("RAW_IP_LINK", 20, "Link to a raw IP address"));
    }
    if link_text.contains("xn--") {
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

    let value = signals.iter().fold(0u32, |a, s| a.saturating_add(s.points)).min(100);
    SpamScore { value, signals }
}

/// True when `token` (a host or host+path prefix) occurs at a host
/// boundary: not glued inside a longer host name on either side.
/// Plain substring matching flagged `rabbit.ly` as the `bit.ly`
/// shortener and `bit.ly.evil.example` as a shortener link, while
/// the real destination was a different host entirely.
pub(crate) fn contains_host_token(lower: &str, token: &str) -> bool {
    let hostish = |c: char| c.is_alphanumeric() || c == '.' || c == '-';
    let mut rest = lower;
    while let Some(i) = rest.find(token) {
        // `www.bit.ly` is the same shortener; `rabbit.ly` is not.
        let before_ok = rest[..i].chars().next_back().map(|c| !hostish(c)).unwrap_or(true)
            || rest[..i].ends_with("www.");
        // A token containing '/' already pins the host's end; what
        // follows is path (invite hash, shortener slug). A trailing
        // root dot (`bit.ly.`) is still the same host.
        let after = &rest[i + token.len()..];
        let after_ok = token.contains('/')
            || after.chars().next().map(|c| !hostish(c)).unwrap_or(true)
            || (after.starts_with('.')
                && after[1..].chars().next().map(|c| !hostish(c)).unwrap_or(true));
        if before_ok && after_ok {
            return true;
        }
        rest = &rest[i + token.len()..];
    }
    false
}

fn has_raw_ip_url(lower: &str) -> bool {
    for scheme in ["http://", "https://"] {
        let mut rest = lower;
        while let Some(i) = rest.find(scheme) {
            let after = &rest[i + scheme.len()..];
            // Authority ends at the first path/query/fragment or
            // whitespace; userinfo (`user@host`) is not the host —
            // `http://example.com@185.10.20.30/` really goes to the
            // raw IP and must be flagged as such.
            let authority: &str = after
                .split(|c: char| matches!(c, '/' | '?' | '#') || c.is_whitespace())
                .next()
                .unwrap_or("");
            let host_port = authority.rsplit('@').next().unwrap_or("");
            let is_ip = if let Some(v6) = host_port.strip_prefix('[') {
                v6.split(']')
                    .next()
                    .map(|h| h.parse::<std::net::Ipv6Addr>().is_ok())
                    .unwrap_or(false)
            } else {
                let host = host_port.split(':').next().unwrap_or("").trim_end_matches('.');
                let parts: Vec<&str> = host.split('.').collect();
                parts.len() == 4
                    && parts.iter().all(|p| !p.is_empty() && p.parse::<u8>().is_ok())
            };
            if is_ip {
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
    // Same normalization as scam-phrase matching: punctuation,
    // zero-width characters and leetspeak must not mint a "new"
    // fingerprint for the same repeated spam text, or duplicate
    // detection is trivially evaded. (Hashes stored by older
    // builds simply stop matching; counts rebuild from new posts.)
    let normalized = normalize_scam_text(body);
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
    fn wave21_common_spam_scores_and_wording() {
        // Shapes that scored 0 in the wave-21 live audit.
        for text in [
            "Buy followers cheap, best price!",
            "Crypto giveaway: free crypto for everyone",
            "Earn money fast from home, guaranteed income",
            "You have won! Claim your prize now",
        ] {
            let score = score_message(&msg(text), &ScoreContext::default());
            assert!(score.value > 0, "{text} scored 0");
            assert!(score.signals.iter().any(|s| s.code == "SCAM_PHRASE"), "{text}: {score:?}");
        }
        // Obfuscation: separators, spacing and leetspeak still match.
        for text in [
            "guaranteed-profit for you",
            "g u a r a n t e e d profit",
            "gu4ranteed pr0fit",
            "double\u{200b} your money",
        ] {
            let score = score_message(&msg(text), &ScoreContext::default());
            assert!(score.value >= 35, "{text}: {score:?}");
        }
        // Wording: band, threshold, signals, honest next step.
        let clean = score_message(&msg("hello everyone"), &ScoreContext::default());
        assert_eq!(clean.band(), "clean");
        assert!(clean.summary_en().contains("not proof the message is safe"));
        let flagged = score_message(
            &msg("guaranteed profit, double your money"),
            &ScoreContext::default(),
        );
        assert!(flagged.flagged());
        assert!(matches!(flagged.band(), "review" | "high"));
        let summary = flagged.summary_en();
        assert!(summary.contains("flag threshold 40"), "{summary}");
        assert!(summary.contains("SCAM_PHRASE"), "{summary}");
        assert!(summary.contains("human should review"), "{summary}");
    }

    #[test]
    fn fingerprint_ignores_case_and_spacing() {
        assert_eq!(text_fingerprint("Hello  World"), text_fingerprint("helloworld"));
        assert_ne!(text_fingerprint("hello"), text_fingerprint("goodbye"));
    }

    #[test]
    fn fingerprint_resists_trivial_duplicate_evasion() {
        // Duplicate spam that only adds punctuation, zero-width
        // characters or leetspeak must keep the same fingerprint;
        // otherwise duplicate_text_count never reaches the threshold.
        let base = text_fingerprint("join my channel now");
        assert_eq!(base, text_fingerprint("join my channel now!!!"));
        assert_eq!(base, text_fingerprint("join\u{200b} my channel\u{200c} now"));
        assert_eq!(base, text_fingerprint("j0in my ch4nnel n0w"));
        assert_ne!(base, text_fingerprint("join my channel later"));
    }

    #[test]
    fn link_signals_need_a_real_host_boundary() {
        // A shortener name glued inside another host is not a
        // shortener link, and a shortener used as a subdomain label
        // of another host does not hide that host.
        for text in [
            "see https://rabbit.ly/page",
            "see https://bit.ly.evil.example/page",
            "see https://notbit.ly/page",
        ] {
            let score = score_message(&msg(text), &ScoreContext::default());
            assert!(
                !score.signals.iter().any(|s| s.code == "SHORTENER_LINK"),
                "{text}: {score:?}"
            );
        }
        let score = score_message(&msg("see https://bit.ly/abc"), &ScoreContext::default());
        assert!(score.signals.iter().any(|s| s.code == "SHORTENER_LINK"));
        // Raw-IP links behind userinfo or as IPv6 literals are still
        // raw-IP links; a look-alike hostname is not.
        for text in [
            "login http://example.com@185.10.20.30/login",
            "login http://[2001:db8::1]/login",
            "login https://185.10.20.30:8443/login",
        ] {
            let score = score_message(&msg(text), &ScoreContext::default());
            assert!(
                score.signals.iter().any(|s| s.code == "RAW_IP_LINK"),
                "{text}: {score:?}"
            );
        }
        let score = score_message(
            &msg("login http://185.10.20.30.evil.example/login"),
            &ScoreContext::default(),
        );
        assert!(!score.signals.iter().any(|s| s.code == "RAW_IP_LINK"), "{score:?}");
    }

    #[test]
    fn keyword_matching_resists_lookalikes_and_stretching() {
        // Cyrillic/Greek/fullwidth/accented look-alikes, symbol
        // leetspeak and letter-stretching must not evade a phrase.
        for text in [
            "guaranteed pr\u{043e}fit for you",
            "gu\u{03b1}ranteed profit",
            "\u{ff47}uaranteed profit",
            "gu\u{00e0}ranteed pr\u{00f3}fit",
            "guaranteed prof!t",
            "guaranteeeed profiiiit",
            "freeee moneyyy",
            "s\u{20ac}nd me the code",
            "guaranteed\u{202e} profit",
            "guaran\u{0301}teed profit",
        ] {
            let score = score_message(&msg(text), &ScoreContext::default());
            assert!(
                score.signals.iter().any(|s| s.code == "SCAM_PHRASE"),
                "{text:?} evaded phrase matching: {score:?}"
            );
        }
        // Clean text stays clean, and a trailing exclamation mark
        // does not mint a new duplicate fingerprint.
        assert_eq!(score_message(&msg("hello everyone!"), &ScoreContext::default()).value, 0);
        assert_eq!(text_fingerprint("join now!"), text_fingerprint("join now"));
        assert_ne!(text_fingerprint("hello"), text_fingerprint("helo"));
    }
}
