//! Core model: Bot API types, managed-chat registry, the redacted bot
//! token, the human-confirmation gate, and monitor events for the ONE
//! unified `bugs.jsonl`.
//!
//! Privacy rules enforced here by construction:
//! - [`BotToken`] never prints its value (`Debug`/`Display` are redacted)
//!   and is only ever read from the environment / secure config.
//! - Monitor events carry ids, counts and stable codes only — never the
//!   token, never message text (Persian/Pashto content stays data in the
//!   chat, it is not copied into logs).

use serde::{Deserialize, Serialize};
use unified_core::bug_monitor::{BugEvent, Cause, EventKind, NextStep, Outcome, Phase, Section};

/// Environment variable the bot token is read from. The token must never
/// be passed on a command line, written to a config file in plain text,
/// or logged.
pub const TOKEN_ENV: &str = "UNIFIED_TELEGRAM_BOT_TOKEN";

/// A Telegram bot token. Opaque and redacted in every rendering.
#[derive(Clone, PartialEq, Eq)]
pub struct BotToken(String);

impl BotToken {
    /// Wrap a token obtained from secure config. Only the real
    /// BotFather shape is accepted — `<digits>:<20+ token chars>` —
    /// so a malformed or crafted value can never inject path
    /// segments, a query string or headers into the request line
    /// the token is embedded in.
    pub fn new(raw: impl Into<String>) -> Result<BotToken, String> {
        let raw = raw.into();
        let valid = match raw.split_once(':') {
            Some((id, secret)) => {
                id.len() >= 5
                    && id.chars().all(|c| c.is_ascii_digit())
                    && secret.chars().count() >= 20
                    && secret
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            }
            None => false,
        };
        if !valid {
            return Err("bot token is missing or malformed".to_string());
        }
        Ok(BotToken(raw))
    }

    /// Read the token from [`TOKEN_ENV`]. The error names the variable,
    /// never any value.
    pub fn from_env() -> Result<BotToken, String> {
        match std::env::var(TOKEN_ENV) {
            Ok(v) => BotToken::new(v),
            Err(_) => Err(format!("{TOKEN_ENV} is not set")),
        }
    }

    /// The raw value, for building the Bot API request path only.
    /// Callers must not log, store or embed it in errors.
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }

    /// Remove every occurrence of this token from `text` (defense in
    /// depth for error strings coming back from transports).
    pub fn redact(&self, text: &str) -> String {
        if self.0.is_empty() {
            text.to_string()
        } else {
            text.replace(&self.0, "<redacted-token>")
        }
    }
}

impl std::fmt::Debug for BotToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BotToken(<redacted>)")
    }
}

impl std::fmt::Display for BotToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<redacted-token>")
    }
}

/// Scrub anything that looks like a bot token (`<digits>:<35 chars>`)
/// out of arbitrary text before it reaches a log or monitor event.
pub fn redact_token_like(text: &str) -> String {
    // Single left-to-right scan. (The previous version rescanned the
    // digit run from every position: quadratic on a long digit string
    // in an attacker-controlled title/note.)
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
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
                    && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'-' || bytes[j] == b'_')
                {
                    j += 1;
                }
                if j - (i + 1) >= 20 {
                    out.push_str("<redacted-token>");
                    i = j;
                    continue;
                }
            }
            out.push_str(&text[start..i]);
            continue;
        }
        let ch_len = text[i..].chars().next().map_or(1, |c| c.len_utf8());
        out.push_str(&text[i..i + ch_len]);
        i += ch_len;
    }
    out
}

/// True when `host` (a URL authority host, brackets already stripped)
/// is not a plain public host: localhost spellings, private /
/// loopback / link-local / multicast / documentation / CGNAT IPs,
/// IPv4-mapped IPv6, and non-canonical numeric IP spellings
/// (`2130706433`, `0x7f000001`, `0177.0.0.1`, `127.1`) that URL
/// parsers resolve to an address while a naive `IpAddr` parse sees
/// a hostname. Percent-encoded and zone-id hosts are also refused.
pub(crate) fn host_is_nonpublic(host: &str) -> bool {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty()
        || host.contains('%')
        || host == "localhost"
        || host.ends_with(".localhost")
    {
        return true;
    }
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        return ip_is_nonpublic(ip);
    }
    // Numeric-IP shape in a non-canonical spelling: every label is a
    // decimal/octal/hex number. Only a canonical dotted quad (which
    // the IpAddr parse above already handled) may pass.
    let labels: Vec<&str> = host.split('.').collect();
    let numeric_label = |l: &str| {
        !l.is_empty()
            && (l.chars().all(|c| c.is_ascii_digit())
                || l.strip_prefix("0x")
                    .map(|h| !h.is_empty() && h.chars().all(|c| c.is_ascii_hexdigit()))
                    .unwrap_or(false))
    };
    if labels.len() <= 4 && labels.iter().all(|l| numeric_label(l)) {
        return true;
    }
    // A public host must be a fully-qualified domain name: a
    // single label (`intranet`, `com`) can resolve through search
    // domains or a LAN resolver to a non-public machine Telegram
    // would then fetch, and a numeric/one-letter TLD is not a real
    // public suffix (`example.123`, `example.c`).
    if host.len() > 253 || labels.len() < 2 {
        return true;
    }
    let tld = labels[labels.len() - 1];
    if tld.len() < 2
        || !(tld.chars().all(|c| c.is_ascii_alphabetic()) || tld.starts_with("xn--"))
    {
        return true;
    }
    // Plain hostname: LDH labels only.
    host.split('.').any(|label| {
        label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || !label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    })
}

fn ip_is_nonpublic(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_multicast()
                || v4.is_broadcast()
                || o[0] == 0
                || o[0] >= 240
                || (o[0] == 100 && (64..128).contains(&o[1]))
                || (o[0] == 192 && o[1] == 0 && o[2] == 2)
                || (o[0] == 198 && o[1] == 51 && o[2] == 100)
                || (o[0] == 203 && o[1] == 0 && o[2] == 113)
        }
        std::net::IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return ip_is_nonpublic(std::net::IpAddr::V4(v4));
            }
            let seg = v6.segments();
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_unique_local()
                || v6.is_multicast()
                || (seg[0] & 0xffc0) == 0xfe80
                || (seg[0] & 0xe000) != 0x2000
                || (seg[0] == 0x2001 && seg[1] == 0x0db8)
        }
    }
}

// ---------------------------------------------------------------------------
// Bot API object model (subset this section uses)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct User {
    pub id: i64,
    pub is_bot: bool,
    pub first_name: String,
    #[serde(default)]
    pub last_name: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub language_code: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatType {
    #[default]
    Private,
    Group,
    Supergroup,
    Channel,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Chat {
    pub id: i64,
    #[serde(rename = "type")]
    pub chat_type: ChatType,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub member_count: Option<i64>,
}

/// Permissions the bot itself holds in a chat (from its ChatMember).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotPermissions {
    #[serde(default)]
    pub can_delete_messages: bool,
    #[serde(default)]
    pub can_restrict_members: bool,
    #[serde(default)]
    pub can_invite_users: bool,
    #[serde(default)]
    pub can_pin_messages: bool,
    #[serde(default)]
    pub can_manage_chat: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatMember {
    pub user: User,
    /// creator | administrator | member | restricted | left | kicked
    pub status: String,
    #[serde(default)]
    pub can_delete_messages: Option<bool>,
    #[serde(default)]
    pub can_restrict_members: Option<bool>,
    #[serde(default)]
    pub can_invite_users: Option<bool>,
    #[serde(default)]
    pub can_pin_messages: Option<bool>,
    #[serde(default)]
    pub can_manage_chat: Option<bool>,
    #[serde(default)]
    pub is_member: Option<bool>,
}

impl ChatMember {
    pub fn is_admin(&self) -> bool {
        self.status == "creator" || self.status == "administrator"
    }
    /// True when this member is actually in the chat. A `restricted`
    /// user with `is_member=false` is banned-from-joining, not a
    /// member: counting them as in fabricates joins and hides leaves.
    pub fn is_in_chat(&self) -> bool {
        match self.status.as_str() {
            "creator" | "administrator" | "member" => true,
            "restricted" => self.is_member.unwrap_or(true),
            _ => false,
        }
    }
    pub fn permissions(&self) -> BotPermissions {
        BotPermissions {
            can_delete_messages: self.can_delete_messages.unwrap_or(false),
            can_restrict_members: self.can_restrict_members.unwrap_or(false),
            can_invite_users: self.can_invite_users.unwrap_or(false),
            can_pin_messages: self.can_pin_messages.unwrap_or(false),
            can_manage_chat: self.can_manage_chat.unwrap_or(false),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MessageEntity {
    #[serde(rename = "type")]
    pub entity_type: String,
    pub offset: i64,
    pub length: i64,
    #[serde(default)]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub message_id: i64,
    pub date: i64,
    pub chat: Chat,
    #[serde(default)]
    pub from: Option<User>,
    /// Message text is data (any language); it is processed in memory
    /// for rules/scoring and never written to monitor events.
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub caption: Option<String>,
    #[serde(default)]
    pub entities: Vec<MessageEntity>,
    /// Entities inside `caption` (media messages): links/mentions
    /// there count exactly like text entities.
    #[serde(default)]
    pub caption_entities: Vec<MessageEntity>,
    #[serde(default)]
    pub new_chat_members: Vec<User>,
    #[serde(default)]
    pub left_chat_member: Option<User>,
    #[serde(default)]
    pub forward_origin: Option<serde_json::Value>,
    #[serde(default)]
    pub reply_to_message: Option<Box<Message>>,
    /// Anonymous admin / channel identity when `from` is absent.
    #[serde(default)]
    pub sender_chat: Option<Chat>,
    #[serde(default)]
    pub via_bot: Option<User>,
    #[serde(default)]
    pub edit_date: Option<i64>,
    // Media presence only (file ids are never stored by analytics).
    #[serde(default)]
    pub photo: Option<serde_json::Value>,
    #[serde(default)]
    pub video: Option<serde_json::Value>,
    #[serde(default)]
    pub document: Option<serde_json::Value>,
    #[serde(default)]
    pub sticker: Option<serde_json::Value>,
    #[serde(default)]
    pub voice: Option<serde_json::Value>,
    #[serde(default)]
    pub audio: Option<serde_json::Value>,
    #[serde(default)]
    pub animation: Option<serde_json::Value>,
    #[serde(default)]
    pub video_note: Option<serde_json::Value>,
    #[serde(default)]
    pub poll: Option<Poll>,
    #[serde(default)]
    pub location: Option<serde_json::Value>,
    #[serde(default)]
    pub contact: Option<serde_json::Value>,
    #[serde(default)]
    pub dice: Option<serde_json::Value>,
    // Service-message fields (wave 13): these are Telegram-generated
    // notices, not member content; they must not be spam-scored or
    // counted as messages.
    #[serde(default)]
    pub pinned_message: Option<Box<Message>>,
    #[serde(default)]
    pub new_chat_title: Option<String>,
    #[serde(default)]
    pub new_chat_photo: Option<serde_json::Value>,
    #[serde(default)]
    pub delete_chat_photo: Option<bool>,
    #[serde(default)]
    pub group_chat_created: Option<bool>,
    #[serde(default)]
    pub supergroup_chat_created: Option<bool>,
    #[serde(default)]
    pub channel_chat_created: Option<bool>,
    #[serde(default)]
    pub migrate_to_chat_id: Option<i64>,
    #[serde(default)]
    pub migrate_from_chat_id: Option<i64>,
    #[serde(default)]
    pub message_auto_delete_timer_changed: Option<serde_json::Value>,
    #[serde(default)]
    pub forum_topic_created: Option<serde_json::Value>,
    #[serde(default)]
    pub forum_topic_closed: Option<serde_json::Value>,
    #[serde(default)]
    pub forum_topic_reopened: Option<serde_json::Value>,
}

impl Message {
    pub fn body(&self) -> &str {
        self.text.as_deref().or(self.caption.as_deref()).unwrap_or("")
    }
    pub fn is_forwarded(&self) -> bool {
        self.forward_origin.is_some()
    }
    pub fn link_count(&self) -> usize {
        self.entities
            .iter()
            .chain(self.caption_entities.iter())
            .filter(|e| e.entity_type == "url" || e.entity_type == "text_link")
            .count()
    }
    /// True for Telegram service notices (pin/title/photo/migration/
    /// topic/auto-delete) and join/leave notices.
    pub fn is_service(&self) -> bool {
        !self.new_chat_members.is_empty()
            || self.left_chat_member.is_some()
            || self.pinned_message.is_some()
            || self.new_chat_title.is_some()
            || self.new_chat_photo.is_some()
            || self.delete_chat_photo == Some(true)
            || self.group_chat_created == Some(true)
            || self.supergroup_chat_created == Some(true)
            || self.channel_chat_created == Some(true)
            || self.migrate_to_chat_id.is_some()
            || self.migrate_from_chat_id.is_some()
            || self.message_auto_delete_timer_changed.is_some()
            || self.forum_topic_created.is_some()
            || self.forum_topic_closed.is_some()
            || self.forum_topic_reopened.is_some()
    }
    /// Coarse media kind for counts only; never file ids or content.
    pub fn media_kind(&self) -> Option<&'static str> {
        if self.photo.is_some() { Some("photo") }
        else if self.video.is_some() { Some("video") }
        else if self.document.is_some() { Some("document") }
        else if self.sticker.is_some() { Some("sticker") }
        else if self.voice.is_some() { Some("voice") }
        else if self.audio.is_some() { Some("audio") }
        else if self.animation.is_some() { Some("animation") }
        else if self.video_note.is_some() { Some("video_note") }
        else if self.poll.is_some() { Some("poll") }
        else if self.location.is_some() { Some("location") }
        else if self.contact.is_some() { Some("contact") }
        else if self.dice.is_some() { Some("dice") }
        else { None }
    }
    pub fn mention_count(&self) -> usize {
        self.entities
            .iter()
            .chain(self.caption_entities.iter())
            .filter(|e| e.entity_type == "mention" || e.entity_type == "text_mention")
            .count()
    }
}

/// One reaction type. Emoji/custom-emoji ids are data; analytics
/// counts reactions only and never creates artificial engagement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReactionType {
    #[serde(rename = "type")]
    pub reaction_type: String,
    #[serde(default)]
    pub emoji: Option<String>,
    #[serde(default)]
    pub custom_emoji_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MessageReactionUpdated {
    pub chat: Chat,
    pub message_id: i64,
    #[serde(default)]
    pub user: Option<User>,
    #[serde(default)]
    pub actor_chat: Option<Chat>,
    pub date: i64,
    #[serde(default)]
    pub old_reaction: Vec<ReactionType>,
    #[serde(default)]
    pub new_reaction: Vec<ReactionType>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReactionCount {
    #[serde(rename = "type")]
    pub reaction: ReactionType,
    pub total_count: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MessageReactionCountUpdated {
    pub chat: Chat,
    pub message_id: i64,
    pub date: i64,
    #[serde(default)]
    pub reactions: Vec<ReactionCount>,
}

/// Inline-button press. `data` is untrusted payload: it is never
/// journaled, logged or stored by ingestion (counts/ids only).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CallbackQuery {
    pub id: String,
    pub from: User,
    #[serde(default)]
    pub message: Option<Message>,
    #[serde(default)]
    pub inline_message_id: Option<String>,
    #[serde(default)]
    pub chat_instance: Option<String>,
    #[serde(default)]
    pub data: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PollOption {
    pub text: String,
    #[serde(default)]
    pub voter_count: i64,
}

/// A poll in a chat the bot serves. Question/option text is data;
/// analytics stores voter totals only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Poll {
    pub id: String,
    #[serde(default)]
    pub question: String,
    #[serde(default)]
    pub options: Vec<PollOption>,
    #[serde(default)]
    pub total_voter_count: i64,
    #[serde(default)]
    pub is_closed: bool,
    #[serde(default)]
    pub is_anonymous: bool,
    #[serde(rename = "type", default)]
    pub poll_type: Option<String>,
    #[serde(default)]
    pub allows_multiple_answers: bool,
}

/// A vote in a non-anonymous poll the bot sent. Option choices are
/// counted in aggregate only; no voter profiling is built.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PollAnswer {
    pub poll_id: String,
    #[serde(default)]
    pub user: Option<User>,
    #[serde(default)]
    pub voter_chat: Option<Chat>,
    #[serde(default)]
    pub option_ids: Vec<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatMemberUpdated {
    pub chat: Chat,
    pub from: User,
    pub date: i64,
    pub old_chat_member: ChatMember,
    pub new_chat_member: ChatMember,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatJoinRequest {
    pub chat: Chat,
    pub from: User,
    pub date: i64,
}

/// One Bot API update, from long polling (`getUpdates`) or a webhook POST.
/// Unknown update kinds deserialize into `other` so a new Telegram field
/// never breaks ingestion.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Update {
    pub update_id: i64,
    #[serde(default)]
    pub message: Option<Message>,
    #[serde(default)]
    pub edited_message: Option<Message>,
    #[serde(default)]
    pub channel_post: Option<Message>,
    #[serde(default)]
    pub edited_channel_post: Option<Message>,
    #[serde(default)]
    pub message_reaction: Option<MessageReactionUpdated>,
    #[serde(default)]
    pub message_reaction_count: Option<MessageReactionCountUpdated>,
    #[serde(default)]
    pub callback_query: Option<CallbackQuery>,
    #[serde(default)]
    pub poll: Option<Poll>,
    #[serde(default)]
    pub poll_answer: Option<PollAnswer>,
    #[serde(default)]
    pub chat_member: Option<ChatMemberUpdated>,
    #[serde(default)]
    pub my_chat_member: Option<ChatMemberUpdated>,
    #[serde(default)]
    pub chat_join_request: Option<ChatJoinRequest>,
}

impl Update {
    /// Parse one webhook body / polling element.
    pub fn parse_json(text: &str) -> Result<Update, String> {
        serde_json::from_str(text).map_err(|e| format!("invalid update JSON: {e}"))
    }
    pub fn chat_id(&self) -> Option<i64> {
        if let Some(m) = &self.message {
            Some(m.chat.id)
        } else if let Some(m) = &self.edited_message {
            Some(m.chat.id)
        } else if let Some(m) = &self.channel_post {
            Some(m.chat.id)
        } else if let Some(m) = &self.edited_channel_post {
            Some(m.chat.id)
        } else if let Some(r) = &self.message_reaction {
            Some(r.chat.id)
        } else if let Some(r) = &self.message_reaction_count {
            Some(r.chat.id)
        } else if let Some(q) = &self.callback_query {
            q.message.as_ref().map(|m| m.chat.id)
        } else if let Some(c) = &self.chat_member {
            Some(c.chat.id)
        } else if let Some(c) = &self.my_chat_member {
            Some(c.chat.id)
        } else {
            self.chat_join_request.as_ref().map(|r| r.chat.id)
        }
    }
}

// ---------------------------------------------------------------------------
// Managed-chat registry (group management model)
// ---------------------------------------------------------------------------

/// A group/channel the owner registered for management. Only chats where
/// the bot is an administrator can actually be managed; `permissions`
/// records what Telegram granted so the UI can say exactly what is and
/// is not possible instead of failing later.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ManagedChat {
    pub chat_id: i64,
    pub chat_type: ChatType,
    pub title: String,
    #[serde(default)]
    pub username: Option<String>,
    pub member_count: i64,
    pub permissions: BotPermissions,
    /// Automation master switch for this chat (default off: registering
    /// a chat never silently starts moderating it).
    pub automation_enabled: bool,
    /// Dry-run: rules evaluate and queue, nothing is applied.
    pub dry_run: bool,
    pub registered_at: i64,
}

impl ManagedChat {
    pub fn from_api(chat: &Chat, member_count: i64, permissions: BotPermissions, now: i64) -> Self {
        ManagedChat {
            chat_id: chat.id,
            chat_type: chat.chat_type,
            title: chat.title.clone().unwrap_or_default(),
            username: chat.username.clone(),
            member_count,
            permissions,
            automation_enabled: false,
            dry_run: true,
            registered_at: now,
        }
    }
    /// English, user-facing capability summary.
    pub fn capability_notes(&self) -> Vec<&'static str> {
        let mut notes = Vec::new();
        if !self.permissions.can_delete_messages {
            notes.push("Bot cannot delete messages in this chat (grant 'Delete messages').");
        }
        if !self.permissions.can_restrict_members {
            notes.push("Bot cannot restrict or ban members in this chat (grant 'Ban users').");
        }
        if notes.is_empty() {
            notes.push("Bot has the permissions needed for moderation in this chat.");
        }
        notes
    }
}

// ---------------------------------------------------------------------------
// Human-confirmation gate for destructive moderation
// ---------------------------------------------------------------------------

/// A destructive moderation action. Restrict/ban/unban always require a
/// [`HumanConfirmation`] bound to this exact action; automation can only
/// *propose* these into the review queue, never execute them alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModerationAction {
    Restrict { chat_id: i64, user_id: i64, until_date: i64 },
    Ban { chat_id: i64, user_id: i64, until_date: i64 },
    Unban { chat_id: i64, user_id: i64 },
}

impl ModerationAction {
    pub fn chat_id(&self) -> i64 {
        match *self {
            ModerationAction::Restrict { chat_id, .. }
            | ModerationAction::Ban { chat_id, .. }
            | ModerationAction::Unban { chat_id, .. } => chat_id,
        }
    }
    pub fn user_id(&self) -> i64 {
        match *self {
            ModerationAction::Restrict { user_id, .. }
            | ModerationAction::Ban { user_id, .. }
            | ModerationAction::Unban { user_id, .. } => user_id,
        }
    }
    pub fn name(&self) -> &'static str {
        match self {
            ModerationAction::Restrict { .. } => "restrict",
            ModerationAction::Ban { .. } => "ban",
            ModerationAction::Unban { .. } => "unban",
        }
    }
}

/// Proof a human approved one specific [`ModerationAction`]. Constructed
/// only through [`HumanConfirmation::confirm`] (the UI/CLI calls it after
/// showing the action to the owner); a confirmation for one action does
/// not authorize another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HumanConfirmation {
    action: ModerationAction,
    confirmed_by: String,
    confirmed_at: i64,
}

impl HumanConfirmation {
    pub fn confirm(action: ModerationAction, confirmed_by: impl Into<String>, now: i64) -> Self {
        HumanConfirmation { action, confirmed_by: redact_token_like(&confirmed_by.into()), confirmed_at: now }
    }
    pub fn action(&self) -> ModerationAction {
        self.action
    }
    pub fn confirmed_by(&self) -> &str {
        &self.confirmed_by
    }
    pub fn confirmed_at(&self) -> i64 {
        self.confirmed_at
    }
    /// Gate check used by the Bot API client before any destructive call.
    pub fn authorizes(&self, action: ModerationAction) -> bool {
        // An unnamed confirmation is not a human confirmation.
        self.action == action && !self.confirmed_by.trim().is_empty()
    }
}

// ---------------------------------------------------------------------------
// Monitor events (single bugs.jsonl, via unified-core)
// ---------------------------------------------------------------------------

/// Build a monitor event for the telegram section. `details` are numeric
/// only by design: no token, no message text, no usernames.
pub fn monitor_event(
    operation: &str,
    outcome: Outcome,
    code: Option<&str>,
    chat_id: Option<i64>,
    numbers: &[(&str, i64)],
) -> BugEvent {
    let mut event = BugEvent::new(
        Section::Telegram,
        if code.is_some() { EventKind::Error } else { EventKind::Lifecycle },
        operation.to_string(),
        if code.is_some() { Phase::Error } else { Phase::Finish },
    )
    .site("api.telegram.org")
    .outcome(outcome);
    if let Some(code) = code {
        event = event
            .cause(Cause::new(code.to_string()))
            .next_step(NextStep::english(
                "Check the bot token, the bot's admin permissions in the chat, and Telegram's error code; retry only when the cause is transient.",
            ));
    }
    if let Some(chat_id) = chat_id {
        event = event.detail_int("chat_id", chat_id);
    }
    for (key, value) in numbers {
        event = event.detail_int(key, *value);
    }
    event
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_is_redacted_everywhere() {
        let token = BotToken::new("123456789:AAEexampleTokenValue_1234567890abc").unwrap();
        assert!(!format!("{token:?}").contains("AAEexample"));
        assert!(!format!("{token}").contains("AAEexample"));
        assert_eq!(
            token.redact("failed for 123456789:AAEexampleTokenValue_1234567890abc retry"),
            "failed for <redacted-token> retry"
        );
        assert!(BotToken::new("").is_err());
        assert!(BotToken::new("no-colon-here").is_err());
        assert!(BotToken::new("123:abc def").is_err());
    }

    #[test]
    fn redact_token_like_scrubs_unknown_tokens_but_keeps_text() {
        let s = redact_token_like("سلام token=987654321:BBFexampleTokenValue_1234567890xyz پایان");
        assert!(!s.contains("BBFexample"), "{s}");
        assert!(s.contains("سلام") && s.contains("پایان"));
        // Short numbers / times are not tokens.
        assert_eq!(redact_token_like("at 12:30 count 12345: ok"), "at 12:30 count 12345: ok");
    }

    #[test]
    fn confirmation_is_bound_to_one_action() {
        let ban = ModerationAction::Ban { chat_id: -1001, user_id: 42, until_date: 0 };
        let other = ModerationAction::Ban { chat_id: -1001, user_id: 43, until_date: 0 };
        let conf = HumanConfirmation::confirm(ban, "owner", 100);
        assert!(conf.authorizes(ban));
        assert!(!conf.authorizes(other));
    }

    #[test]
    fn update_fixture_parses_persian_message() {
        let json = r#"{"update_id":9001,"message":{"message_id":5,"date":1700000000,
            "chat":{"id":-100123,"type":"supergroup","title":"گروه آزمایشی"},
            "from":{"id":42,"is_bot":false,"first_name":"علی"},
            "text":"سلام به همه","entities":[]}}"#;
        let update = Update::parse_json(json).unwrap();
        assert_eq!(update.chat_id(), Some(-100123));
        assert_eq!(update.message.unwrap().body(), "سلام به همه");
    }

    #[test]
    fn token_shape_and_caption_entities() {
        // Anything that is not <digits>:<token chars> is refused, so a
        // crafted value cannot inject path segments into the request.
        for bad in ["a:b", "123456:short", "123456:../../etc/passwd-1234567890",
                    "123456:AAEexampleTokenValue_1234567890abc/extra",
                    "123456:AAEexampleTokenValue_1234567890abc?x=1"] {
            assert!(BotToken::new(bad).is_err(), "{bad}");
        }
        // Links/mentions in a media caption count like text entities.
        let json = r#"{"update_id":1,"message":{"message_id":5,"date":1700000000,
            "chat":{"id":-100123,"type":"supergroup"},
            "caption":"see link @someone",
            "caption_entities":[{"type":"url","offset":4,"length":4},
                                {"type":"mention","offset":9,"length":8}],
            "photo":[{"file_id":"x"}]}}"#;
        let m = Update::parse_json(json).unwrap().message.unwrap();
        assert_eq!(m.link_count(), 1);
        assert_eq!(m.mention_count(), 1);
    }

    #[test]
    fn public_host_must_be_a_fully_qualified_domain_name() {
        for host in ["intranet", "com", "example.123", "example.c", "a..example.com"] {
            assert!(host_is_nonpublic(host), "single-label/non-FQDN host accepted: {host}");
        }
        for host in ["example.com", "hooks.example.co.uk", "xn--nxasmq6b.example", "example.xn--p1ai"] {
            assert!(!host_is_nonpublic(host), "real FQDN refused: {host}");
        }
    }
}
