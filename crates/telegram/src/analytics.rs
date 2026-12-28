//! Member analytics within Bot API limits (wave 13 depth).
//!
//! The Bot API does not provide a member list, phone numbers or online
//! status, and this module never pretends otherwise. What it aggregates
//! is exactly what the bot legitimately observes in chats it
//! administers: member-count snapshots (with history), join/leave
//! events, join requests, message activity by UTC day/hour, media /
//! link / forward mix, bot-vs-human-vs-anonymous sender mix, reaction
//! counts, callback-query and poll activity. Counts and ids only —
//! message text, poll questions and callback data are never stored.
//!
//! Retention is bounded: daily buckets and per-sender day sets keep
//! the last [`DAILY_RETENTION_DAYS`] days relative to the newest event,
//! member-count history keeps [`MAX_MEMBER_HISTORY`] snapshots,
//! tracked polls keep [`MAX_TRACKED_POLLS`] entries, per-sender maps
//! keep [`MAX_TRACKED_SENDERS_PER_CHAT`] senders per chat, and at
//! most [`MAX_TRACKED_CHATS`] chats are tracked.

use crate::model::Update;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

pub const DAILY_RETENTION_DAYS: i64 = 180;
pub const MAX_MEMBER_HISTORY: usize = 512;
pub const MAX_TRACKED_POLLS: usize = 512;
/// Most distinct senders tracked per chat (per-user counts, first
/// day, active days, daily active sets). A flood of distinct
/// sender ids must not grow these maps without bound; message
/// totals still count, only new-sender tracking stops at the cap.
pub const MAX_TRACKED_SENDERS_PER_CHAT: usize = 10_000;
/// Most chats tracked at once, for the same reason.
pub const MAX_TRACKED_CHATS: usize = 4_096;
const DAY: i64 = 86_400;

fn day_start(at: i64) -> i64 {
    // Saturating: a hostile timestamp near i64::MIN must not
    // overflow-panic the bucket math.
    at.div_euclid(DAY).saturating_mul(DAY)
}

fn sat_add(a: u64, b: u64) -> u64 { a.saturating_add(b) }

/// One UTC day of observed activity in one chat (counts only).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DayBucket {
    pub day_start_unix: i64,
    pub messages: u64,
    pub joins: u64,
    pub leaves: u64,
    pub join_requests: u64,
    pub edited_messages: u64,
    pub channel_posts: u64,
    pub reactions_added: u64,
    pub link_messages: u64,
    pub forwarded_messages: u64,
    pub active_users: u64,
}

/// Aggregated activity for one chat over the observed window.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ChatAnalytics {
    pub chat_id: i64,
    /// Last known member count (snapshot from the Bot API).
    pub member_count: i64,
    pub joins: u64,
    pub leaves: u64,
    pub join_requests: u64,
    pub messages: u64,
    pub edited_messages: u64,
    pub channel_posts: u64,
    pub forwarded_messages: u64,
    pub messages_with_links: u64,
    /// Distinct senders observed.
    pub active_users: u64,
    /// Messages per UTC hour of day (index 0..24).
    pub messages_by_hour: [u64; 24],
    /// Top senders by message count: (user_id, messages). Ids only.
    pub top_talkers: Vec<(i64, u64)>,
    pub first_event_at: Option<i64>,
    pub last_event_at: Option<i64>,
    // --- wave 13 (serde default: wave-12 snapshots still load) ---
    #[serde(default)]
    pub edited_channel_posts: u64,
    #[serde(default)]
    pub service_events: u64,
    #[serde(default)]
    pub media_messages: u64,
    #[serde(default)]
    pub bot_messages: u64,
    #[serde(default)]
    pub human_messages: u64,
    #[serde(default)]
    pub anonymous_messages: u64,
    #[serde(default)]
    pub reactions_added: u64,
    #[serde(default)]
    pub reactions_removed: u64,
    #[serde(default)]
    pub reaction_count_updates: u64,
    #[serde(default)]
    pub callback_queries: u64,
    #[serde(default)]
    pub polls_seen: u64,
    #[serde(default)]
    pub poll_votes: u64,
    /// Sum of latest known voter totals across tracked polls.
    #[serde(default)]
    pub poll_total_voters: u64,
    /// Daily buckets, oldest first, bounded retention.
    #[serde(default)]
    pub daily: Vec<DayBucket>,
    /// (at_unix, member_count) snapshots, oldest first, bounded.
    #[serde(default)]
    pub member_count_history: Vec<(i64, i64)>,
    /// UTC hour (0..24) with most messages, if any.
    #[serde(default)]
    pub peak_hour_utc: Option<u32>,
    /// Share of all messages from the single top sender, percent.
    #[serde(default)]
    pub top_sender_share_pct: f64,
}

impl ChatAnalytics {
    /// Net member change from observed join/leave events.
    pub fn net_member_change(&self) -> i64 {
        (self.joins.min(i64::MAX as u64) as i64)
            .saturating_sub(self.leaves.min(i64::MAX as u64) as i64)
    }
    /// English one-line summary for the dashboard.
    pub fn summary_en(&self) -> String {
        format!(
            "{} members, {} joins, {} leaves, {} messages from {} active users",
            self.member_count, self.joins, self.leaves, self.messages, self.active_users
        )
    }
}

/// Windowed, honestly-labelled insights. Every figure derives only
/// from updates the bot observed; `limits_en` states what the Bot API
/// cannot tell us so the UI never over-claims.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ChatInsights {
    pub chat_id: i64,
    pub member_count: i64,
    pub messages_7d: u64,
    pub messages_30d: u64,
    pub joins_7d: u64,
    pub leaves_7d: u64,
    pub net_7d: i64,
    pub joins_30d: u64,
    pub leaves_30d: u64,
    pub net_30d: i64,
    /// Member-count change over the retained history window.
    pub member_count_delta_history: i64,
    /// Growth percent over history window (0 when unknown).
    pub growth_pct_history: f64,
    /// Leaves in 30d as percent of current member count.
    pub churn_pct_30d: f64,
    pub active_users_7d: u64,
    /// Active senders in 7d as percent of member count.
    pub active_ratio_pct_7d: f64,
    /// Senders active in both the last 7d and the prior 7d, as a
    /// percent of prior-7d senders (observed-sender retention proxy,
    /// not member retention: silent members are invisible to bots).
    pub sender_retention_pct: f64,
    pub new_senders_7d: u64,
    pub returning_senders_7d: u64,
    pub peak_hour_utc: Option<u32>,
    pub busiest_day_start_unix: Option<i64>,
    pub link_ratio_pct: f64,
    pub forward_ratio_pct: f64,
    pub edit_ratio_pct: f64,
    pub limits_en: Vec<String>,
}


/// Direction of message activity, current 7 UTC days vs prior 7.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrendDirection { Rising, Falling, Steady, NoData }

/// Wave-16 trend view: current vs prior 7-day windows, explainable
/// anomaly notes and hour shape. Counts/ids only; every note names
/// the observed figures it came from, nothing is estimated.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ChatTrend {
    pub chat_id: i64,
    pub messages_current_7d: u64,
    pub messages_prior_7d: u64,
    /// Percent change; `None` when the prior window had no messages
    /// (a percentage against zero would be invented).
    pub messages_change_pct: Option<f64>,
    pub joins_current_7d: u64,
    pub joins_prior_7d: u64,
    pub leaves_current_7d: u64,
    pub leaves_prior_7d: u64,
    pub net_current_7d: i64,
    pub net_prior_7d: i64,
    pub active_senders_current_7d: u64,
    pub active_senders_prior_7d: u64,
    pub direction: TrendDirection,
    /// English, figure-backed notes (spikes, link-heavy days,
    /// single-sender dominance). Empty means nothing unusual in the
    /// observed data, not a guarantee about the chat.
    pub anomalies_en: Vec<String>,
    /// UTC hours with observed messages, busiest first (max 3).
    pub busiest_hours_utc: Vec<u32>,
    /// UTC hours with no observed messages at all.
    pub quiet_hours_utc: Vec<u32>,
    pub summary_en: String,
}
impl Default for TrendDirection { fn default() -> Self { TrendDirection::NoData } }

/// One chat flagged in the rollup, with figure-backed reasons.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ChatAttention {
    pub chat_id: i64,
    pub reasons_en: Vec<String>,
}

/// Wave-16 multi-chat rollup for the dashboard: totals across every
/// observed chat plus the chats that need a human look, and why.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AnalyticsRollup {
    pub chats: u64,
    pub total_members: i64,
    pub messages_7d: u64,
    pub joins_7d: u64,
    pub leaves_7d: u64,
    pub net_7d: i64,
    pub busiest_chat_id: Option<i64>,
    pub attention: Vec<ChatAttention>,
    pub summary_en: String,
}

#[derive(Default, Clone)]
struct DayState {
    bucket: DayBucket,
    users: HashSet<i64>,
}

#[derive(Default)]
struct ChatState {
    member_count: i64,
    joins: u64,
    leaves: u64,
    join_requests: u64,
    messages: u64,
    edited_messages: u64,
    channel_posts: u64,
    forwarded_messages: u64,
    messages_with_links: u64,
    messages_by_hour: [u64; 24],
    per_user: HashMap<i64, u64>,
    first_event_at: Option<i64>,
    last_event_at: Option<i64>,
    edited_channel_posts: u64,
    service_events: u64,
    media_messages: u64,
    bot_messages: u64,
    human_messages: u64,
    anonymous_messages: u64,
    reactions_added: u64,
    reactions_removed: u64,
    reaction_count_updates: u64,
    callback_queries: u64,
    polls_seen: u64,
    poll_votes: u64,
    daily: BTreeMap<i64, DayState>,
    member_history: Vec<(i64, i64)>,
    sender_first_day: HashMap<i64, i64>,
    sender_days: HashMap<i64, BTreeSet<i64>>,
}

impl ChatState {
    fn touch(&mut self, at: i64) {
        if at > 0 {
            self.first_event_at = Some(self.first_event_at.map_or(at, |f| f.min(at)));
            self.last_event_at = Some(self.last_event_at.map_or(at, |l| l.max(at)));
        }
    }
    fn day(&mut self, at: i64) -> &mut DayState {
        let d = day_start(at);
        self.daily.entry(d).or_insert_with(|| DayState {
            bucket: DayBucket { day_start_unix: d, ..Default::default() },
            users: HashSet::new(),
        })
    }
    fn prune(&mut self) {
        if let Some(latest) = self.daily.keys().next_back().copied() {
            let cutoff = latest.saturating_sub((DAILY_RETENTION_DAYS - 1) * DAY);
            self.daily.retain(|d, _| *d >= cutoff);
            if self.sender_days.len() > 4_096 {
                self.sender_days.retain(|_, days| {
                    days.retain(|d| *d >= cutoff);
                    !days.is_empty()
                });
            }
        }
        if self.member_history.len() > MAX_MEMBER_HISTORY {
            let drop = self.member_history.len() - MAX_MEMBER_HISTORY;
            self.member_history.drain(..drop);
        }
    }
}

/// Streaming aggregator: feed every update, snapshot per chat.
#[derive(Default)]
pub struct Analytics {
    chats: HashMap<i64, ChatState>,
    /// poll_id -> (chat_id, latest total voters), insertion-ordered.
    polls: Vec<(String, i64, i64)>,
}

impl Analytics {
    pub fn new() -> Analytics {
        Analytics::default()
    }

    /// Record a member-count snapshot (`getChatMemberCount`).
    pub fn set_member_count(&mut self, chat_id: i64, count: i64) {
        if !self.chats.contains_key(&chat_id) && self.chats.len() >= MAX_TRACKED_CHATS {
            return;
        }
        self.chats.entry(chat_id).or_default().member_count = count.max(0);
    }

    /// Record a timestamped member-count snapshot (history/growth).
    /// Out-of-order timestamps are kept sorted; a same-timestamp
    /// snapshot replaces the previous one.
    pub fn set_member_count_at(&mut self, chat_id: i64, count: i64, at_unix: i64) {
        if !self.chats.contains_key(&chat_id) && self.chats.len() >= MAX_TRACKED_CHATS {
            return;
        }
        let st = self.chats.entry(chat_id).or_default();
        // Only the newest snapshot is the current count: a
        // late-arriving older snapshot joins the history but must
        // not rewind the present.
        let newest = st.member_history.last().map(|e| e.0).unwrap_or(i64::MIN);
        if at_unix >= newest {
            st.member_count = count.max(0);
        }
        if at_unix > 0 {
            match st.member_history.binary_search_by_key(&at_unix, |e| e.0) {
                Ok(i) => st.member_history[i].1 = count.max(0),
                Err(i) => st.member_history.insert(i, (at_unix, count.max(0))),
            }
            st.prune();
        }
    }

    /// Chat a tracked poll belongs to (for attributing poll answers,
    /// which carry no chat in the Bot API).
    pub fn poll_chat(&self, poll_id: &str) -> Option<i64> {
        self.polls.iter().find(|(id, _, _)| id == poll_id).map(|(_, c, _)| *c)
    }

    fn track_poll(&mut self, poll_id: &str, chat_id: i64, total_voters: i64) {
        if poll_id.is_empty() || poll_id.len() > 256 {
            return;
        }
        if let Some(entry) = self.polls.iter_mut().find(|(id, _, _)| id == poll_id) {
            entry.1 = chat_id;
            entry.2 = entry.2.max(total_voters.max(0));
            return;
        }
        self.polls.push((poll_id.to_string(), chat_id, total_voters.max(0)));
        if self.polls.len() > MAX_TRACKED_POLLS {
            self.polls.drain(..self.polls.len() - MAX_TRACKED_POLLS);
        }
    }

    pub fn ingest(&mut self, update: &Update) {
        // Direct path mirrors ingestion::classify counting; the test
        // suite proves both paths agree on the same update stream.
        let mut recorded: Option<RecordedEvent> = None;
        fn ensure<'a>(
            recorded: &'a mut Option<RecordedEvent>,
            chat_id: i64,
            at: i64,
        ) -> &'a mut RecordedEvent {
            recorded.get_or_insert_with(|| RecordedEvent {
                chat_id,
                at_unix: at,
                ..Default::default()
            })
        }
        macro_rules! ensure {
            ($chat:expr, $at:expr) => {
                ensure(&mut recorded, $chat, $at)
            };
        }
        if let Some(m) = &update.message {
            let r = ensure!(m.chat.id, m.date);
            if !m.new_chat_members.is_empty() {
                r.joins += m.new_chat_members.len() as u64;
                r.service_events += 1;
            } else if m.left_chat_member.is_some() {
                r.leaves += 1;
                r.service_events += 1;
            } else if m.is_service() {
                r.service_events += 1;
            } else {
                r.messages += 1;
                r.forwarded_messages += u64::from(m.is_forwarded());
                r.messages_with_links += u64::from(m.link_count() > 0);
                r.media_messages += u64::from(m.media_kind().is_some());
                r.sender_id = m.from.as_ref().map(|u| u.id);
                r.sender_is_bot = m.from.as_ref().map(|u| u.is_bot).unwrap_or(false);
                r.sender_is_anonymous = m.from.is_none() && m.sender_chat.is_some();
                if let Some(poll) = &m.poll {
                    r.polls_seen += 1;
                    r.poll_id = Some(poll.id.clone());
                    r.poll_total_voters = poll.total_voter_count;
                }
            }
        }
        if let Some(m) = &update.edited_message {
            ensure!(m.chat.id, m.date).edited_messages += 1;
        }
        if let Some(m) = &update.channel_post {
            let r = ensure!(m.chat.id, m.date);
            if m.is_service() {
                r.service_events += 1;
            } else {
                r.channel_posts += 1;
                r.media_messages += u64::from(m.media_kind().is_some());
                if let Some(poll) = &m.poll {
                    r.polls_seen += 1;
                    r.poll_id = Some(poll.id.clone());
                    r.poll_total_voters = poll.total_voter_count;
                }
            }
        }
        if let Some(m) = &update.edited_channel_post {
            ensure!(m.chat.id, m.date).edited_channel_posts += 1;
        }
        if let Some(re) = &update.message_reaction {
            let r = ensure!(re.chat.id, re.date);
            r.reactions_added += re.new_reaction.len() as u64;
            r.reactions_removed += re.old_reaction.len() as u64;
        }
        if let Some(rc) = &update.message_reaction_count {
            ensure!(rc.chat.id, rc.date).reaction_count_updates += 1;
        }
        if let Some(q) = &update.callback_query {
            if let Some(m) = &q.message {
                ensure!(m.chat.id, m.date).callback_queries += 1;
            }
        }
        if let Some(c) = &update.chat_member {
            let r = ensure!(c.chat.id, c.date);
            let was_in = c.old_chat_member.is_in_chat();
            let is_in = c.new_chat_member.is_in_chat();
            if !was_in && is_in {
                r.joins += 1;
            } else if was_in && !is_in {
                r.leaves += 1;
            }
        }
        if let Some(req) = &update.chat_join_request {
            ensure!(req.chat.id, req.date).join_requests += 1;
        }
        if let Some(poll) = &update.poll {
            if let Some(chat_id) = self.poll_chat(&poll.id) {
                let r = ensure!(chat_id, 0);
                r.poll_id = Some(poll.id.clone());
                r.poll_total_voters = poll.total_voter_count;
            }
        }
        if let Some(ans) = &update.poll_answer {
            if let Some(chat_id) = self.poll_chat(&ans.poll_id) {
                let r = ensure!(chat_id, 0);
                // Empty option_ids is a retracted vote, not a vote.
                r.poll_votes += u64::from(!ans.option_ids.is_empty());
                r.poll_id = Some(ans.poll_id.clone());
            }
        }
        if let Some(r) = recorded {
            self.apply_recorded(&r);
        }
    }

    pub fn snapshot(&self, chat_id: i64) -> ChatAnalytics {
        let Some(st) = self.chats.get(&chat_id) else {
            return ChatAnalytics { chat_id, ..Default::default() };
        };
        let mut top: Vec<(i64, u64)> = st.per_user.iter().map(|(id, n)| (*id, *n)).collect();
        top.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        top.truncate(10);
        let peak = st
            .messages_by_hour
            .iter()
            .enumerate()
            .filter(|(_, n)| **n > 0)
            .fold(None::<(usize, u64)>, |best, (h, n)| match best {
                Some((_, bn)) if bn >= *n => best,
                _ => Some((h, *n)),
            })
            .map(|(h, _)| h as u32);
        let top_share = if st.messages > 0 {
            top.first().map(|(_, n)| *n as f64 * 100.0 / st.messages as f64).unwrap_or(0.0)
        } else {
            0.0
        };
        ChatAnalytics {
            chat_id,
            member_count: st.member_count,
            joins: st.joins,
            leaves: st.leaves,
            join_requests: st.join_requests,
            messages: st.messages,
            edited_messages: st.edited_messages,
            channel_posts: st.channel_posts,
            forwarded_messages: st.forwarded_messages,
            messages_with_links: st.messages_with_links,
            active_users: st.per_user.len() as u64,
            messages_by_hour: st.messages_by_hour,
            top_talkers: top,
            first_event_at: st.first_event_at,
            last_event_at: st.last_event_at,
            edited_channel_posts: st.edited_channel_posts,
            service_events: st.service_events,
            media_messages: st.media_messages,
            bot_messages: st.bot_messages,
            human_messages: st.human_messages,
            anonymous_messages: st.anonymous_messages,
            reactions_added: st.reactions_added,
            reactions_removed: st.reactions_removed,
            reaction_count_updates: st.reaction_count_updates,
            callback_queries: st.callback_queries,
            polls_seen: st.polls_seen,
            poll_votes: st.poll_votes,
            poll_total_voters: self
                .polls
                .iter()
                .filter(|(_, c, _)| *c == chat_id)
                .map(|(_, _, v)| (*v).max(0) as u64)
                .fold(0u64, |a, n| a.saturating_add(n)),
            daily: st
                .daily
                .values()
                .map(|d| DayBucket { active_users: d.users.len() as u64, ..d.bucket.clone() })
                .collect(),
            member_count_history: st.member_history.clone(),
            peak_hour_utc: peak,
            top_sender_share_pct: top_share,
        }
    }

    pub fn chat_ids(&self) -> Vec<i64> {
        let mut ids: Vec<i64> = self.chats.keys().copied().collect();
        ids.sort_unstable();
        ids
    }

    /// Windowed insights for one chat at `now_unix` (UTC days).
    pub fn insights(&self, chat_id: i64, now_unix: i64) -> ChatInsights {
        let snap = self.snapshot(chat_id);
        let mut out = ChatInsights {
            chat_id,
            member_count: snap.member_count,
            peak_hour_utc: snap.peak_hour_utc,
            limits_en: vec![
                "Bot API provides no member list, phone numbers or online status; none are estimated here.".to_string(),
                "Only activity the bot observed in chats it administers is counted; silent members are invisible.".to_string(),
                "Sender retention is an observed-sender proxy, not member retention.".to_string(),
            ],
            ..Default::default()
        };
        let today = day_start(now_unix.max(0));
        let (mut active7, mut prior7) = (HashSet::new(), HashSet::new());
        if let Some(st) = self.chats.get(&chat_id) {
            for (d, ds) in &st.daily {
                let age_days = today.saturating_sub(*d) / DAY;
                if (0..7).contains(&age_days) {
                    out.messages_7d = sat_add(out.messages_7d, ds.bucket.messages);
                    out.joins_7d = sat_add(out.joins_7d, ds.bucket.joins);
                    out.leaves_7d = sat_add(out.leaves_7d, ds.bucket.leaves);
                    active7.extend(ds.users.iter().copied());
                }
                if (0..30).contains(&age_days) {
                    out.messages_30d = sat_add(out.messages_30d, ds.bucket.messages);
                    out.joins_30d = sat_add(out.joins_30d, ds.bucket.joins);
                    out.leaves_30d = sat_add(out.leaves_30d, ds.bucket.leaves);
                }
                if (7..14).contains(&age_days) {
                    prior7.extend(ds.users.iter().copied());
                }
            }
            out.busiest_day_start_unix = st
                .daily
                .values()
                .filter(|d| d.bucket.messages > 0)
                .max_by_key(|d| d.bucket.messages)
                .map(|d| d.bucket.day_start_unix);
            let week_start = today.saturating_sub(6 * DAY);
            for user in &active7 {
                match st.sender_first_day.get(user) {
                    Some(first) if *first >= week_start => out.new_senders_7d += 1,
                    _ => out.returning_senders_7d += 1,
                }
            }
        }
        out.net_7d = (out.joins_7d.min(i64::MAX as u64) as i64).saturating_sub(out.leaves_7d.min(i64::MAX as u64) as i64);
        out.net_30d = (out.joins_30d.min(i64::MAX as u64) as i64).saturating_sub(out.leaves_30d.min(i64::MAX as u64) as i64);
        out.active_users_7d = active7.len() as u64;
        if let (Some(first), Some(last)) =
            (snap.member_count_history.first(), snap.member_count_history.last())
        {
            out.member_count_delta_history = last.1.saturating_sub(first.1);
            if first.1 > 0 {
                out.growth_pct_history =
                    last.1.saturating_sub(first.1) as f64 * 100.0 / first.1 as f64;
            }
        }
        if snap.member_count > 0 {
            out.churn_pct_30d = out.leaves_30d as f64 * 100.0 / snap.member_count as f64;
            out.active_ratio_pct_7d =
                out.active_users_7d as f64 * 100.0 / snap.member_count as f64;
        }
        if !prior7.is_empty() {
            let kept = prior7.intersection(&active7).count();
            out.sender_retention_pct = kept as f64 * 100.0 / prior7.len() as f64;
        }
        if snap.messages > 0 {
            out.link_ratio_pct =
                snap.messages_with_links as f64 * 100.0 / snap.messages as f64;
            out.forward_ratio_pct =
                snap.forwarded_messages as f64 * 100.0 / snap.messages as f64;
            out.edit_ratio_pct =
                snap.edited_messages as f64 * 100.0 / snap.messages as f64;
        }
        out
    }


    /// Wave-16 trend: current 7 UTC days against the prior 7, with
    /// anomaly notes derived only from observed buckets.
    pub fn trend(&self, chat_id: i64, now_unix: i64) -> ChatTrend {
        let today = day_start(now_unix.max(0));
        let mut t = ChatTrend { chat_id, ..Default::default() };
        let (mut cur_users, mut prior_users) = (HashSet::new(), HashSet::new());
        let mut today_messages = 0u64;
        let mut today_joins = 0u64;
        let (mut prior_day_messages, mut prior_day_joins) = (Vec::new(), Vec::new());
        if let Some(st) = self.chats.get(&chat_id) {
            for (d, ds) in &st.daily {
                let age = today.saturating_sub(*d) / DAY;
                if (0..7).contains(&age) {
                    t.messages_current_7d = sat_add(t.messages_current_7d, ds.bucket.messages);
                    t.joins_current_7d = sat_add(t.joins_current_7d, ds.bucket.joins);
                    t.leaves_current_7d = sat_add(t.leaves_current_7d, ds.bucket.leaves);
                    cur_users.extend(ds.users.iter().copied());
                }
                if (7..14).contains(&age) {
                    t.messages_prior_7d = sat_add(t.messages_prior_7d, ds.bucket.messages);
                    t.joins_prior_7d = sat_add(t.joins_prior_7d, ds.bucket.joins);
                    t.leaves_prior_7d = sat_add(t.leaves_prior_7d, ds.bucket.leaves);
                    prior_users.extend(ds.users.iter().copied());
                }
                if age == 0 {
                    today_messages = ds.bucket.messages;
                    today_joins = ds.bucket.joins;
                }
                if (1..8).contains(&age) {
                    prior_day_messages.push(ds.bucket.messages);
                    prior_day_joins.push(ds.bucket.joins);
                }
            }
        }
        t.net_current_7d = (t.joins_current_7d.min(i64::MAX as u64) as i64).saturating_sub(t.leaves_current_7d.min(i64::MAX as u64) as i64);
        t.net_prior_7d = (t.joins_prior_7d.min(i64::MAX as u64) as i64).saturating_sub(t.leaves_prior_7d.min(i64::MAX as u64) as i64);
        t.active_senders_current_7d = cur_users.len() as u64;
        t.active_senders_prior_7d = prior_users.len() as u64;
        if t.messages_prior_7d > 0 {
            t.messages_change_pct = Some(
                (t.messages_current_7d as f64 - t.messages_prior_7d as f64) * 100.0
                    / t.messages_prior_7d as f64,
            );
        }
        t.direction = match t.messages_change_pct {
            None if t.messages_current_7d == 0 => TrendDirection::NoData,
            None => TrendDirection::Rising,
            Some(p) if p >= 20.0 => TrendDirection::Rising,
            Some(p) if p <= -20.0 => TrendDirection::Falling,
            Some(_) => TrendDirection::Steady,
        };
        // Anomaly notes: today against the mean of the previous
        // observed days, with absolute floors so tiny chats do not
        // flag noise. Figures are named so a human can judge.
        let mean = |v: &[u64]| if v.is_empty() { 0.0 } else { v.iter().fold(0u64, |a, n| a.saturating_add(*n)) as f64 / v.len() as f64 };
        let (mm, jm) = (mean(&prior_day_messages), mean(&prior_day_joins));
        if today_messages >= 20 && mm > 0.0 && today_messages as f64 >= 3.0 * mm {
            t.anomalies_en.push(format!(
                "Message spike today: {today_messages} messages vs a {mm:.1}/day average over the previous {} observed days.",
                prior_day_messages.len()));
        }
        if today_joins >= 10 && jm > 0.0 && today_joins as f64 >= 3.0 * jm {
            t.anomalies_en.push(format!(
                "Join spike today: {today_joins} joins vs a {jm:.1}/day average over the previous {} observed days. Check the review queues before approving anything in bulk.",
                prior_day_joins.len()));
        }
        let snap = self.snapshot(chat_id);
        if snap.messages >= 20 && snap.top_sender_share_pct >= 50.0 {
            t.anomalies_en.push(format!(
                "One sender produced {:.0}% of all {} observed messages; check whether that is expected.",
                snap.top_sender_share_pct, snap.messages));
        }
        if snap.messages >= 20 {
            let link_pct = snap.messages_with_links as f64 * 100.0 / snap.messages as f64;
            if link_pct >= 30.0 {
                t.anomalies_en.push(format!(
                    "{link_pct:.0}% of observed messages contain links; review the anti-spam queue."));
            }
        }
        let mut hours: Vec<(u32, u64)> = snap.messages_by_hour.iter().enumerate()
            .filter(|(_, n)| **n > 0).map(|(h, n)| (h as u32, *n)).collect();
        hours.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        t.busiest_hours_utc = hours.iter().take(3).map(|(h, _)| *h).collect();
        t.quiet_hours_utc = snap.messages_by_hour.iter().enumerate()
            .filter(|(_, n)| **n == 0).map(|(h, _)| h as u32).collect();
        t.summary_en = match t.messages_change_pct {
            Some(p) => format!(
                "{} messages in the last 7 days vs {} in the prior 7 ({p:+.0}%), net {:+} members.",
                t.messages_current_7d, t.messages_prior_7d, t.net_current_7d),
            None => format!(
                "{} messages in the last 7 days (no prior-week baseline), net {:+} members.",
                t.messages_current_7d, t.net_current_7d),
        };
        t
    }

    /// Wave-16 rollup across all observed chats. Attention reasons
    /// are threshold rules over observed figures, named in English;
    /// this never acts on a chat, it only points a human at one.
    pub fn rollup(&self, now_unix: i64) -> AnalyticsRollup {
        let mut r = AnalyticsRollup::default();
        let mut busiest: Option<(i64, u64)> = None;
        for chat_id in self.chat_ids() {
            let ins = self.insights(chat_id, now_unix);
            let snap = self.snapshot(chat_id);
            r.chats += 1;
            r.total_members = r.total_members.saturating_add(snap.member_count.max(0));
            r.messages_7d = sat_add(r.messages_7d, ins.messages_7d);
            r.joins_7d = sat_add(r.joins_7d, ins.joins_7d);
            r.leaves_7d = sat_add(r.leaves_7d, ins.leaves_7d);
            if ins.messages_7d > 0 && busiest.map_or(true, |(_, n)| ins.messages_7d > n) {
                busiest = Some((chat_id, ins.messages_7d));
            }
            let mut reasons = Vec::new();
            if ins.net_7d < 0 {
                reasons.push(format!(
                    "Shrinking: net {:+} members in 7 days ({} joins, {} leaves).",
                    ins.net_7d, ins.joins_7d, ins.leaves_7d));
            }
            if ins.churn_pct_30d >= 10.0 {
                reasons.push(format!(
                    "High churn: {:.0}% of members left in 30 days.", ins.churn_pct_30d));
            }
            if snap.messages >= 20 && ins.link_ratio_pct >= 30.0 {
                reasons.push(format!(
                    "Link-heavy: {:.0}% of observed messages contain links.",
                    ins.link_ratio_pct));
            }
            if snap.messages >= 20 && snap.top_sender_share_pct >= 50.0 {
                reasons.push(format!(
                    "Single-sender dominance: {:.0}% of messages from one sender.",
                    snap.top_sender_share_pct));
            }
            if !reasons.is_empty() {
                r.attention.push(ChatAttention { chat_id, reasons_en: reasons });
            }
        }
        r.net_7d = (r.joins_7d.min(i64::MAX as u64) as i64).saturating_sub(r.leaves_7d.min(i64::MAX as u64) as i64);
        r.busiest_chat_id = busiest.map(|(id, _)| id);
        r.summary_en = format!(
            "{} chats, {} members, {} messages and net {:+} members in the last 7 days; {} chat(s) need a human look.",
            r.chats, r.total_members, r.messages_7d, r.net_7d, r.attention.len());
        r
    }

    /// Daily CSV export (counts only, English header).
    pub fn export_daily_csv(&self, chat_id: i64) -> String {
        let mut out = String::from(
            "day_start_unix,messages,joins,leaves,join_requests,edited_messages,channel_posts,reactions_added,link_messages,forwarded_messages,active_users\n",
        );
        for d in self.snapshot(chat_id).daily {
            out.push_str(&format!(
                "{},{},{},{},{},{},{},{},{},{},{}\n",
                d.day_start_unix, d.messages, d.joins, d.leaves, d.join_requests,
                d.edited_messages, d.channel_posts, d.reactions_added, d.link_messages,
                d.forwarded_messages, d.active_users
            ));
        }
        out
    }

    /// Apply one already-classified event (wave 11 ingestion journal
    /// replay). The ingestion layer classifies an update exactly once,
    /// journals this summary (ids/counts only, never text), and both the
    /// live path and crash-recovery replay apply the same summary, so
    /// live analytics and rebuilt analytics cannot drift apart.
    pub fn apply_recorded(&mut self, r: &RecordedEvent) {
        if let Some(poll_id) = &r.poll_id {
            self.track_poll(poll_id, r.chat_id, r.poll_total_voters);
        }
        if !self.chats.contains_key(&r.chat_id) && self.chats.len() >= MAX_TRACKED_CHATS {
            return;
        }
        let st = self.chats.entry(r.chat_id).or_default();
        st.touch(r.at_unix);
        st.joins = sat_add(st.joins, r.joins);
        st.leaves = sat_add(st.leaves, r.leaves);
        st.join_requests = sat_add(st.join_requests, r.join_requests);
        st.messages = sat_add(st.messages, r.messages);
        st.edited_messages = sat_add(st.edited_messages, r.edited_messages);
        st.channel_posts = sat_add(st.channel_posts, r.channel_posts);
        st.forwarded_messages = sat_add(st.forwarded_messages, r.forwarded_messages);
        st.messages_with_links = sat_add(st.messages_with_links, r.messages_with_links);
        st.edited_channel_posts = sat_add(st.edited_channel_posts, r.edited_channel_posts);
        st.service_events = sat_add(st.service_events, r.service_events);
        st.media_messages = sat_add(st.media_messages, r.media_messages);
        st.reactions_added = sat_add(st.reactions_added, r.reactions_added);
        st.reactions_removed = sat_add(st.reactions_removed, r.reactions_removed);
        st.reaction_count_updates = sat_add(st.reaction_count_updates, r.reaction_count_updates);
        st.callback_queries = sat_add(st.callback_queries, r.callback_queries);
        st.polls_seen = sat_add(st.polls_seen, r.polls_seen);
        st.poll_votes = sat_add(st.poll_votes, r.poll_votes);
        if r.messages > 0 {
            if r.sender_is_bot {
                st.bot_messages = sat_add(st.bot_messages, r.messages);
            } else if r.sender_is_anonymous {
                st.anonymous_messages = sat_add(st.anonymous_messages, r.messages);
            } else if r.sender_id.is_some() {
                st.human_messages = sat_add(st.human_messages, r.messages);
            }
            if r.at_unix > 0 {
                let hour = ((r.at_unix.rem_euclid(DAY)) / 3_600) as usize;
                st.messages_by_hour[hour] = sat_add(st.messages_by_hour[hour], r.messages);
            }
            if let Some(sender) = r.sender_id {
                // Bounded per-sender tracking: a sender already
                // tracked always updates; a new sender is tracked
                // only below the cap (totals above still count).
                let tracked = st.per_user.contains_key(&sender)
                    || st.per_user.len() < MAX_TRACKED_SENDERS_PER_CHAT;
                if tracked {
                    let e = st.per_user.entry(sender).or_default();
                    *e = sat_add(*e, r.messages);
                    if r.at_unix > 0 {
                        let d = day_start(r.at_unix);
                        st.sender_first_day
                            .entry(sender)
                            .and_modify(|f| *f = (*f).min(d))
                            .or_insert(d);
                        let days = st.sender_days.entry(sender).or_default();
                        days.insert(d);
                        // Keep only the retention window for this
                        // sender, not just when the whole map is
                        // large: one long-lived sender must not
                        // accumulate a day set forever.
                        let cutoff = d.saturating_sub((DAILY_RETENTION_DAYS - 1) * DAY);
                        days.retain(|day| *day >= cutoff);
                    }
                }
            }
        }
        let daily_relevant = r.messages
            .saturating_add(r.joins)
            .saturating_add(r.leaves)
            .saturating_add(r.join_requests)
            .saturating_add(r.edited_messages)
            .saturating_add(r.channel_posts)
            .saturating_add(r.reactions_added)
            > 0;
        if r.at_unix > 0 && daily_relevant {
            let sender = r.sender_id;
            let ds = st.day(r.at_unix);
            ds.bucket.messages = sat_add(ds.bucket.messages, r.messages);
            ds.bucket.joins = sat_add(ds.bucket.joins, r.joins);
            ds.bucket.leaves = sat_add(ds.bucket.leaves, r.leaves);
            ds.bucket.join_requests = sat_add(ds.bucket.join_requests, r.join_requests);
            ds.bucket.edited_messages = sat_add(ds.bucket.edited_messages, r.edited_messages);
            ds.bucket.channel_posts = sat_add(ds.bucket.channel_posts, r.channel_posts);
            ds.bucket.reactions_added = sat_add(ds.bucket.reactions_added, r.reactions_added);
            ds.bucket.link_messages = sat_add(ds.bucket.link_messages, r.messages_with_links);
            ds.bucket.forwarded_messages = sat_add(ds.bucket.forwarded_messages, r.forwarded_messages);
            if r.messages > 0 {
                if let Some(sender) = sender {
                    if ds.users.contains(&sender)
                        || ds.users.len() < MAX_TRACKED_SENDERS_PER_CHAT
                    {
                        ds.users.insert(sender);
                    }
                }
            }
            st.prune();
        }
    }

    /// Serializable aggregate state for ingestion snapshot compaction.
    pub fn export_state(&self) -> AnalyticsState {
        let mut chats: Vec<ChatStateSnapshot> = self
            .chats
            .iter()
            .map(|(chat_id, st)| ChatStateSnapshot {
                chat_id: *chat_id,
                member_count: st.member_count,
                joins: st.joins,
                leaves: st.leaves,
                join_requests: st.join_requests,
                messages: st.messages,
                edited_messages: st.edited_messages,
                channel_posts: st.channel_posts,
                forwarded_messages: st.forwarded_messages,
                messages_with_links: st.messages_with_links,
                messages_by_hour: st.messages_by_hour,
                per_user: st.per_user.iter().map(|(id, n)| (*id, *n)).collect(),
                first_event_at: st.first_event_at,
                last_event_at: st.last_event_at,
                edited_channel_posts: st.edited_channel_posts,
                service_events: st.service_events,
                media_messages: st.media_messages,
                bot_messages: st.bot_messages,
                human_messages: st.human_messages,
                anonymous_messages: st.anonymous_messages,
                reactions_added: st.reactions_added,
                reactions_removed: st.reactions_removed,
                reaction_count_updates: st.reaction_count_updates,
                callback_queries: st.callback_queries,
                polls_seen: st.polls_seen,
                poll_votes: st.poll_votes,
                daily: st
                    .daily
                    .values()
                    .map(|d| DayStateSnapshot {
                        bucket: DayBucket {
                            active_users: d.users.len() as u64,
                            ..d.bucket.clone()
                        },
                        users: d.users.iter().copied().collect(),
                    })
                    .collect(),
                member_history: st.member_history.clone(),
                sender_first_day: st.sender_first_day.iter().map(|(k, v)| (*k, *v)).collect(),
                sender_days: st
                    .sender_days
                    .iter()
                    .map(|(k, v)| (*k, v.iter().copied().collect()))
                    .collect(),
            })
            .collect();
        chats.sort_by_key(|c| c.chat_id);
        AnalyticsState { chats, polls: self.polls.clone() }
    }

    pub fn import_state(state: AnalyticsState) -> Analytics {
        // Saved state is untrusted input: enforce the same caps the
        // live path enforces, or a crafted snapshot bypasses every
        // retention bound and resurrects negative counts.
        let mut analytics = Analytics::new();
        let mut polls: Vec<(String, i64, i64)> = Vec::new();
        for (id, chat_id, voters) in state.polls {
            if id.is_empty() || id.len() > 256 {
                continue;
            }
            if let Some(entry) = polls.iter_mut().find(|(p, _, _)| *p == id) {
                entry.1 = chat_id;
                entry.2 = entry.2.max(voters.max(0));
            } else {
                polls.push((id, chat_id, voters.max(0)));
            }
        }
        if polls.len() > MAX_TRACKED_POLLS {
            polls.drain(..polls.len() - MAX_TRACKED_POLLS);
        }
        analytics.polls = polls;
        for c in state.chats.into_iter().take(MAX_TRACKED_CHATS) {
            let mut member_history: Vec<(i64, i64)> = c
                .member_history
                .into_iter()
                .filter(|(at, _)| *at > 0)
                .map(|(at, n)| (at, n.max(0)))
                .collect();
            member_history.sort_by_key(|e| e.0);
            member_history.dedup_by_key(|e| e.0);
            if member_history.len() > MAX_MEMBER_HISTORY {
                member_history.drain(..member_history.len() - MAX_MEMBER_HISTORY);
            }
            let mut daily: BTreeMap<i64, DayState> = c
                .daily
                .into_iter()
                .map(|d| {
                    (
                        d.bucket.day_start_unix,
                        DayState { bucket: d.bucket, users: d.users.into_iter().collect() },
                    )
                })
                .collect();
            if let Some(latest) = daily.keys().next_back().copied() {
                let cutoff = latest.saturating_sub((DAILY_RETENTION_DAYS - 1) * DAY);
                daily.retain(|d, _| *d >= cutoff);
            }
            // Hostile keys need not be day starts, so the window
            // retain alone does not bound the bucket count.
            while daily.len() > DAILY_RETENTION_DAYS as usize {
                let oldest = *daily.keys().next().unwrap();
                daily.remove(&oldest);
            }
            for ds in daily.values_mut() {
                if ds.users.len() > MAX_TRACKED_SENDERS_PER_CHAT {
                    let mut users: Vec<i64> = ds.users.iter().copied().collect();
                    users.sort_unstable();
                    users.truncate(MAX_TRACKED_SENDERS_PER_CHAT);
                    ds.users = users.into_iter().collect();
                }
            }
            // Per-sender maps: keep the highest-count senders.
            let mut per_user = c.per_user;
            per_user.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            per_user.dedup_by_key(|e| e.0);
            per_user.truncate(MAX_TRACKED_SENDERS_PER_CHAT);
            let tracked: std::collections::HashSet<i64> =
                per_user.iter().map(|(id, _)| *id).collect();
            let mut sender_first_day: Vec<(i64, i64)> = c
                .sender_first_day
                .into_iter()
                .filter(|(id, _)| tracked.is_empty() || tracked.contains(id))
                .collect();
            sender_first_day.sort_unstable();
            sender_first_day.dedup_by_key(|e| e.0);
            sender_first_day.truncate(MAX_TRACKED_SENDERS_PER_CHAT);
            let mut sender_days: Vec<(i64, Vec<i64>)> = c
                .sender_days
                .into_iter()
                .filter(|(id, _)| tracked.is_empty() || tracked.contains(id))
                .map(|(id, mut days)| {
                    days.sort_unstable();
                    days.dedup();
                    if days.len() > DAILY_RETENTION_DAYS as usize {
                        days.drain(..days.len() - DAILY_RETENTION_DAYS as usize);
                    }
                    (id, days)
                })
                .collect();
            sender_days.sort_unstable_by_key(|e| e.0);
            sender_days.dedup_by_key(|e| e.0);
            sender_days.truncate(MAX_TRACKED_SENDERS_PER_CHAT);
            analytics.chats.insert(
                c.chat_id,
                ChatState {
                    member_count: c.member_count.max(0),
                    joins: c.joins,
                    leaves: c.leaves,
                    join_requests: c.join_requests,
                    messages: c.messages,
                    edited_messages: c.edited_messages,
                    channel_posts: c.channel_posts,
                    forwarded_messages: c.forwarded_messages,
                    messages_with_links: c.messages_with_links,
                    messages_by_hour: c.messages_by_hour,
                    per_user: per_user.into_iter().collect(),
                    first_event_at: c.first_event_at.filter(|t| *t > 0),
                    last_event_at: c.last_event_at.filter(|t| *t > 0),
                    edited_channel_posts: c.edited_channel_posts,
                    service_events: c.service_events,
                    media_messages: c.media_messages,
                    bot_messages: c.bot_messages,
                    human_messages: c.human_messages,
                    anonymous_messages: c.anonymous_messages,
                    reactions_added: c.reactions_added,
                    reactions_removed: c.reactions_removed,
                    reaction_count_updates: c.reaction_count_updates,
                    callback_queries: c.callback_queries,
                    polls_seen: c.polls_seen,
                    poll_votes: c.poll_votes,
                    daily,
                    member_history,
                    sender_first_day: sender_first_day.into_iter().collect(),
                    sender_days: sender_days
                        .into_iter()
                        .map(|(k, v)| (k, v.into_iter().collect()))
                        .collect(),
                },
            );
        }
        analytics
    }
}

/// One classified update's analytics contribution (ids/counts only).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RecordedEvent {
    pub chat_id: i64,
    pub at_unix: i64,
    pub joins: u64,
    pub leaves: u64,
    pub join_requests: u64,
    pub messages: u64,
    pub edited_messages: u64,
    pub channel_posts: u64,
    pub forwarded_messages: u64,
    pub messages_with_links: u64,
    pub sender_id: Option<i64>,
    // --- wave 13 (serde default: wave-11/12 journals still replay) ---
    #[serde(default)]
    pub edited_channel_posts: u64,
    #[serde(default)]
    pub service_events: u64,
    #[serde(default)]
    pub media_messages: u64,
    #[serde(default)]
    pub sender_is_bot: bool,
    #[serde(default)]
    pub sender_is_anonymous: bool,
    #[serde(default)]
    pub reactions_added: u64,
    #[serde(default)]
    pub reactions_removed: u64,
    #[serde(default)]
    pub reaction_count_updates: u64,
    #[serde(default)]
    pub callback_queries: u64,
    #[serde(default)]
    pub polls_seen: u64,
    #[serde(default)]
    pub poll_votes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll_id: Option<String>,
    #[serde(default)]
    pub poll_total_voters: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AnalyticsState {
    pub chats: Vec<ChatStateSnapshot>,
    #[serde(default)]
    pub polls: Vec<(String, i64, i64)>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DayStateSnapshot {
    pub bucket: DayBucket,
    #[serde(default)]
    pub users: Vec<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ChatStateSnapshot {
    pub chat_id: i64,
    pub member_count: i64,
    pub joins: u64,
    pub leaves: u64,
    pub join_requests: u64,
    pub messages: u64,
    pub edited_messages: u64,
    pub channel_posts: u64,
    pub forwarded_messages: u64,
    pub messages_with_links: u64,
    pub messages_by_hour: [u64; 24],
    pub per_user: Vec<(i64, u64)>,
    pub first_event_at: Option<i64>,
    pub last_event_at: Option<i64>,
    #[serde(default)]
    pub edited_channel_posts: u64,
    #[serde(default)]
    pub service_events: u64,
    #[serde(default)]
    pub media_messages: u64,
    #[serde(default)]
    pub bot_messages: u64,
    #[serde(default)]
    pub human_messages: u64,
    #[serde(default)]
    pub anonymous_messages: u64,
    #[serde(default)]
    pub reactions_added: u64,
    #[serde(default)]
    pub reactions_removed: u64,
    #[serde(default)]
    pub reaction_count_updates: u64,
    #[serde(default)]
    pub callback_queries: u64,
    #[serde(default)]
    pub polls_seen: u64,
    #[serde(default)]
    pub poll_votes: u64,
    #[serde(default)]
    pub daily: Vec<DayStateSnapshot>,
    #[serde(default)]
    pub member_history: Vec<(i64, i64)>,
    #[serde(default)]
    pub sender_first_day: Vec<(i64, i64)>,
    #[serde(default)]
    pub sender_days: Vec<(i64, Vec<i64>)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn update(json: &str) -> Update {
        Update::parse_json(json).unwrap()
    }

    #[test]
    fn aggregates_joins_leaves_messages_without_storing_text() {
        let mut a = Analytics::new();
        a.set_member_count(-1001, 128);
        a.ingest(&update(r#"{"update_id":1,"message":{"message_id":1,"date":1700000000,
            "chat":{"id":-1001,"type":"supergroup"},
            "new_chat_members":[{"id":50,"is_bot":false,"first_name":"New"}]}}"#));
        a.ingest(&update(r#"{"update_id":2,"message":{"message_id":2,"date":1700003600,
            "chat":{"id":-1001,"type":"supergroup"},
            "from":{"id":42,"is_bot":false,"first_name":"Ali"},
            "text":"سلام secret-text-marker",
            "entities":[{"type":"url","offset":0,"length":4}]}}"#));
        a.ingest(&update(r#"{"update_id":3,"chat_member":{"chat":{"id":-1001,"type":"supergroup"},
            "from":{"id":42,"is_bot":false,"first_name":"Ali"},"date":1700007200,
            "old_chat_member":{"user":{"id":51,"is_bot":false,"first_name":"Gone"},"status":"member"},
            "new_chat_member":{"user":{"id":51,"is_bot":false,"first_name":"Gone"},"status":"left"}}}"#));
        a.ingest(&update(r#"{"update_id":4,"chat_join_request":{"chat":{"id":-1001,"type":"supergroup"},
            "from":{"id":52,"is_bot":false,"first_name":"Ask"},"date":1700010800}}"#));

        let snap = a.snapshot(-1001);
        assert_eq!(snap.member_count, 128);
        assert_eq!((snap.joins, snap.leaves, snap.join_requests), (1, 1, 1));
        assert_eq!(snap.net_member_change(), 0);
        assert_eq!(snap.messages, 1);
        assert_eq!(snap.messages_with_links, 1);
        assert_eq!(snap.active_users, 1);
        assert_eq!(snap.top_talkers, vec![(42, 1)]);
        assert_eq!(snap.messages_by_hour.iter().sum::<u64>(), 1);
        // The snapshot must not carry message text anywhere.
        let json = serde_json::to_string(&snap).unwrap();
        assert!(!json.contains("secret-text-marker"));
        assert!(snap.summary_en().contains("128 members"));
    }

    #[test]
    fn unknown_chat_snapshots_empty() {
        let a = Analytics::new();
        assert_eq!(a.snapshot(-5).messages, 0);
        assert!(a.chat_ids().is_empty());
    }

    #[test]
    fn wave13_daily_insights_history_and_csv() {
        // Day 0 = 1699920000 (2023-11-14T00:00Z). Sender 42 active in
        // prior week and this week; sender 43 only this week.
        let mut a = Analytics::new();
        let msg = |id: i64, at: i64, from: i64| {
            update(&format!(
                r#"{{"update_id":{id},"message":{{"message_id":{id},"date":{at},
                "chat":{{"id":-1001,"type":"supergroup"}},
                "from":{{"id":{from},"is_bot":false,"first_name":"U"}},"text":"x"}}}}"#
            ))
        };
        a.set_member_count_at(-1001, 100, 1699920000);
        a.set_member_count_at(-1001, 125, 1700524800); // +7d, out-of-order next
        a.set_member_count_at(-1001, 110, 1700006400);
        a.ingest(&msg(1, 1699923600, 42)); // prior week (relative to now below)
        a.ingest(&msg(2, 1700528400, 42)); // this week
        a.ingest(&msg(3, 1700528500, 43));
        a.ingest(&msg(4, 1700528600, 43));
        let now = 1700524800 + 3600;
        let ins = a.insights(-1001, now);
        assert_eq!(ins.messages_7d, 3);
        assert_eq!(ins.active_users_7d, 2);
        assert_eq!(ins.new_senders_7d, 1);
        assert_eq!(ins.returning_senders_7d, 1);
        assert_eq!(ins.sender_retention_pct, 100.0);
        assert_eq!(ins.member_count_delta_history, 25);
        assert_eq!(ins.growth_pct_history, 25.0);
        assert!(ins.limits_en.iter().any(|l| l.contains("no member list")));
        let snap = a.snapshot(-1001);
        assert_eq!(snap.daily.len(), 2);
        assert_eq!(snap.top_sender_share_pct, 50.0);
        let csv = a.export_daily_csv(-1001);
        assert!(csv.starts_with("day_start_unix,messages,"));
        assert_eq!(csv.lines().count(), 3);
        // State round-trip preserves daily/history.
        let b = Analytics::import_state(a.export_state());
        assert_eq!(b.snapshot(-1001), snap);
        // Wave-12 state JSON (no wave-13 fields) still loads.
        let old: AnalyticsState = serde_json::from_str(
            r#"{"chats":[{"chat_id":-1,"member_count":5,"joins":0,"leaves":0,
            "join_requests":0,"messages":2,"edited_messages":0,"channel_posts":0,
            "forwarded_messages":0,"messages_with_links":0,
            "messages_by_hour":[0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0],
            "per_user":[],"first_event_at":null,"last_event_at":null}]}"#,
        )
        .unwrap();
        assert_eq!(Analytics::import_state(old).snapshot(-1).messages, 2);
    }

    #[test]
    fn wave13_service_media_reaction_poll_callback_counts() {
        let mut a = Analytics::new();
        // Pinned service notice: not a message.
        a.ingest(&update(r#"{"update_id":1,"message":{"message_id":9,"date":1700000000,
            "chat":{"id":-1001,"type":"supergroup"},
            "from":{"id":42,"is_bot":false,"first_name":"A"},
            "pinned_message":{"message_id":1,"date":1699990000,
              "chat":{"id":-1001,"type":"supergroup"},"text":"rules"}}}"#));
        // Bot media message with a poll.
        a.ingest(&update(r#"{"update_id":2,"message":{"message_id":10,"date":1700000100,
            "chat":{"id":-1001,"type":"supergroup"},
            "from":{"id":777,"is_bot":true,"first_name":"Guard"},
            "poll":{"id":"p1","question":"secret-question","options":[{"text":"yes","voter_count":3}],
              "total_voter_count":3,"is_anonymous":false}}}"#));
        a.ingest(&update(r#"{"update_id":3,"poll_answer":{"poll_id":"p1",
            "user":{"id":42,"is_bot":false,"first_name":"A"},"option_ids":[0]}}"#));
        a.ingest(&update(r#"{"update_id":4,"message_reaction":{"chat":{"id":-1001,"type":"supergroup"},
            "message_id":10,"user":{"id":42,"is_bot":false,"first_name":"A"},"date":1700000200,
            "old_reaction":[],"new_reaction":[{"type":"emoji","emoji":"x"}]}}"#));
        a.ingest(&update(r#"{"update_id":5,"callback_query":{"id":"q1",
            "from":{"id":42,"is_bot":false,"first_name":"A"},
            "message":{"message_id":10,"date":1700000100,"chat":{"id":-1001,"type":"supergroup"}},
            "data":"secret-callback-data"}}"#));
        let snap = a.snapshot(-1001);
        assert_eq!(snap.service_events, 1);
        assert_eq!(snap.messages, 1);
        assert_eq!(snap.bot_messages, 1);
        assert_eq!(snap.media_messages, 1);
        assert_eq!(snap.polls_seen, 1);
        assert_eq!(snap.poll_votes, 1);
        assert_eq!(snap.poll_total_voters, 3);
        assert_eq!(snap.reactions_added, 1);
        assert_eq!(snap.callback_queries, 1);
        let json = serde_json::to_string(&a.export_state()).unwrap();
        assert!(!json.contains("secret-question") && !json.contains("secret-callback"));
    }

    #[test]
    fn wave16_trend_rollup_and_no_baseline() {
        let day = 86_400i64;
        let now = 20_370 * day;
        let mut a = Analytics::new();
        let msg = |id: i64, chat: i64, at: i64, from: i64, text: &str| {
            update(&format!(
                r#"{{"update_id":{id},"message":{{"message_id":{id},"date":{at},"chat":{{"id":{chat},"type":"supergroup"}},"from":{{"id":{from},"is_bot":false,"first_name":"U"}},"text":"{text}"}}}}"#
            ))
        };
        // Unknown chat: no data, no invented percentage.
        let empty = a.trend(-9, now);
        assert_eq!(empty.direction, TrendDirection::NoData);
        assert_eq!(empty.messages_change_pct, None);
        // Prior week 10, current week 5 => falling -50%.
        a.set_member_count_at(-1001, 200, now);
        for i in 0..10 {
            a.ingest(&msg(100 + i, -1001, now - 10 * day + i * 60, 42, "old"));
        }
        for i in 0..5 {
            a.ingest(&msg(200 + i, -1001, now + i * 60, 43, "new"));
        }
        let t = a.trend(-1001, now + 3_600);
        assert_eq!((t.messages_current_7d, t.messages_prior_7d), (5, 10));
        assert_eq!(t.messages_change_pct, Some(-50.0));
        assert_eq!(t.direction, TrendDirection::Falling);
        assert!(t.summary_en.contains("-50%"), "{}", t.summary_en);
        assert_eq!(t.busiest_hours_utc, vec![0]);
        assert_eq!(t.quiet_hours_utc.len(), 23);
        // Rollup across both chats.
        a.set_member_count_at(-1002, 10, now);
        a.ingest(&msg(300, -1002, now, 44, "hi"));
        let r = a.rollup(now + 3_600);
        assert_eq!(r.chats, 2);
        assert_eq!(r.total_members, 210);
        assert_eq!(r.messages_7d, 6);
        assert_eq!(r.busiest_chat_id, Some(-1001));
        assert!(r.summary_en.contains("2 chats"), "{}", r.summary_en);
    }

    #[test]
    fn member_count_restricted_and_retracted_vote_edges() {
        let mut a = Analytics::new();
        // A late-arriving older snapshot must not rewind the
        // current member count.
        a.set_member_count_at(-1001, 200, 1_700_100_000);
        a.set_member_count_at(-1001, 150, 1_700_000_000);
        assert_eq!(a.snapshot(-1001).member_count, 200);
        // Restricted but not a member (is_member=false) is not a join;
        // restricted member leaving to that state is a leave.
        let member = |id: i64, old: &str, old_in: bool, new: &str, new_in: bool| {
            update(&format!(
                r#"{{"update_id":{id},"chat_member":{{"chat":{{"id":-1001,"type":"supergroup"}},
                "from":{{"id":1,"is_bot":true,"first_name":"B"}},"date":1700100000,
                "old_chat_member":{{"user":{{"id":50,"is_bot":false,"first_name":"U"}},"status":"{old}","is_member":{old_in}}},
                "new_chat_member":{{"user":{{"id":50,"is_bot":false,"first_name":"U"}},"status":"{new}","is_member":{new_in}}}}}}}"#
            ))
        };
        a.ingest(&member(1, "left", false, "restricted", false));
        assert_eq!(a.snapshot(-1001).joins, 0);
        a.ingest(&member(2, "restricted", true, "restricted", false));
        assert_eq!(a.snapshot(-1001).leaves, 1);
        // A retracted poll vote (empty option_ids) is not a vote.
        a.ingest(&update(r#"{"update_id":3,"message":{"message_id":9,"date":1700100000,
            "chat":{"id":-1001,"type":"supergroup"},
            "from":{"id":7,"is_bot":true,"first_name":"B"},
            "poll":{"id":"p9","question":"q","options":[],"total_voter_count":1}}}"#));
        a.ingest(&update(r#"{"update_id":4,"poll_answer":{"poll_id":"p9",
            "user":{"id":42,"is_bot":false,"first_name":"U"},"option_ids":[]}}"#));
        assert_eq!(a.snapshot(-1001).poll_votes, 0);
    }

    #[test]
    fn per_sender_maps_are_capped() {
        let mut a = Analytics::new();
        for sender in 0..(MAX_TRACKED_SENDERS_PER_CHAT as i64 + 5) {
            a.apply_recorded(&RecordedEvent {
                chat_id: -1001,
                at_unix: 1_700_000_000,
                messages: 1,
                sender_id: Some(sender),
                ..Default::default()
            });
        }
        let snap = a.snapshot(-1001);
        assert_eq!(snap.messages, MAX_TRACKED_SENDERS_PER_CHAT as u64 + 5,
            "totals still count past the sender cap");
        assert_eq!(snap.active_users, MAX_TRACKED_SENDERS_PER_CHAT as u64);
        assert!(snap.daily[0].active_users <= MAX_TRACKED_SENDERS_PER_CHAT as u64);
        // Import enforces the same caps on hostile saved state.
        let state = AnalyticsState {
            chats: vec![ChatStateSnapshot {
                chat_id: -1001,
                per_user: (0..(MAX_TRACKED_SENDERS_PER_CHAT as i64 + 5))
                    .map(|id| (id, 1)).collect(),
                sender_days: vec![(1, (0..400).collect())],
                ..Default::default()
            }],
            polls: vec![],
        };
        let imported = Analytics::import_state(state);
        assert_eq!(imported.snapshot(-1001).active_users,
            MAX_TRACKED_SENDERS_PER_CHAT as u64);
    }
}
