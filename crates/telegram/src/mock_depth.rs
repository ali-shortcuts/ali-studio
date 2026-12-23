//! Wave-16 mock end-to-end depth scenario (mock-proven only).
//!
//! One deterministic run over a real file journal proving the wave-16
//! analytics/automation/ingestion depth together: fail-safe rule
//! validation (an invalid `LinkCount(0)` delete rule placed first
//! never fires), pure rule explanation with no mutation, warn
//! escalation proposing (never applying) a restriction for human
//! review exactly once per threshold crossing, duplicate-proposal
//! suppression that surfaces the existing pending item, a 14-day
//! analytics trend with a figure-backed spike anomaly, a multi-chat
//! rollup flagging the shrinking/link-heavy chat, ingestion
//! health/pending aging, human approval of the escalation, and a
//! compact + restart replay that rebuilds identical trend/stats —
//! with a fake bot-token sentinel and a message-text marker scanned
//! for leaks across journal, snapshot, monitor and report.
//!
//! Mock only: no network, no real token, `real_telegram_proven`
//! stays false. Lawful Bot-API-only boundaries are unchanged: no
//! spam, forced adding, mass/fake reporting, artificial engagement,
//! scraping or unban bypass; a ban/restriction is a human-approved
//! proposal here and Telegram's decision in reality.

use crate::analytics::TrendDirection;
use crate::antispam::ScoreContext;
use crate::automation::{AutomationEngine, Decision, Rule, RuleAction, Trigger};
use crate::ingestion::{
    AutomationApproval, FileStore, IngestConfig, IngestSource, Ingestor, VecMonitorSink,
};
use crate::model::Update;
use serde_json::{json, Value};
use std::path::Path;

/// Fake bot-token sentinel planted by the scenario (not a credential).
pub const FAKE_TOKEN_SENTINEL: &str = "999000111:AAFakeSentinelWave16TokenValueXYZabc";
const TEXT_MARKER: &str = "WAVE16TEXTMARKER";
const CHAT: i64 = -1001;
const CHAT2: i64 = -1002;
const DAY: i64 = 86_400;
/// A UTC day start, so trend windows are exact.
const NOW: i64 = 20_370 * DAY;

fn check(cond: bool, label: &str) -> Result<(), String> {
    if cond {
        Ok(())
    } else {
        Err(format!("mock-depth invariant failed: {label}"))
    }
}

fn clean(surface: &str) -> bool {
    !surface.contains(FAKE_TOKEN_SENTINEL) && !surface.contains(TEXT_MARKER)
}

fn scam_text() -> String {
    format!(
        "{} guaranteed profit, double your money, send to wallet https://bit.ly/x token {FAKE_TOKEN_SENTINEL}",
        unified_core::encoded_text::dw("7d167c2d7d0a857d0f7d137c207e297c237e29")
    )
}

fn message(update_id: i64, chat: i64, sender: i64, text: &str, date: i64) -> Update {
    // Real Telegram marks links with url entities; mirror that so
    // link analytics see what a real delivery would carry.
    let entities: Vec<Value> = match text.find("https://") {
        Some(start) => {
            let len = text[start..].split_whitespace().next().map_or(0, |u| u.len());
            vec![json!({"type": "url", "offset": start, "length": len})]
        }
        None => Vec::new(),
    };
    serde_json::from_value(json!({
        "update_id": update_id,
        "message": {
            "message_id": update_id, "date": date,
            "chat": {"id": chat, "type": "supergroup", "title": "Own group"},
            "from": {"id": sender, "is_bot": false, "first_name": "Member"},
            "text": text, "entities": entities
        }
    }))
    .expect("fixture update parses")
}

fn engine() -> AutomationEngine {
    let mut engine = AutomationEngine::new(
        vec![
            // Invalid on purpose, first on purpose: LinkCount(0)
            // would match every message. Wave-16 validation must
            // skip it instead of deleting everything.
            Rule {
                id: "broken-delete-all".into(),
                chat_id: CHAT,
                trigger: Trigger::LinkCount(0),
                action: RuleAction::Delete,
                enabled: true,
            },
            Rule {
                id: "prize-warn".into(),
                chat_id: CHAT,
                trigger: Trigger::Keyword(vec!["prize-claim".into()]),
                action: RuleAction::Warn,
                enabled: true,
            },
            Rule {
                id: "spam-propose-restrict".into(),
                chat_id: CHAT,
                trigger: Trigger::SpamScoreAtLeast(40),
                action: RuleAction::ProposeRestrict,
                enabled: true,
            },
        ],
        false,
    );
    engine.warn_escalation_threshold = 2;
    engine
}

/// Run the scenario against a journal under `work_dir` (created if
/// needed; expected to start empty). Returns the JSON report
/// (ids/counts/booleans/English summaries only).
pub fn run_mock_depth(work_dir: &Path) -> Result<Value, String> {
    let mut steps: Vec<Value> = Vec::new();
    macro_rules! step {
        ($name:expr, $detail:expr) => {
            steps.push(json!({"step": $name, "ok": true, "detail": $detail}))
        };
    }

    // 1) Validation + pure explanation, before any ingestion.
    let probe_engine = engine();
    let problems = probe_engine.validate_rules();
    check(
        problems.iter().any(|p| p.contains("broken-delete-all")),
        "validation names the invalid rule",
    )?;
    let probe = message(900_001, CHAT, 99, "prize-claim for you", NOW);
    let explanation = probe_engine.explain(
        probe.message.as_ref().unwrap(),
        &ScoreContext::default(),
    );
    check(
        explanation.invalid_rule_ids == vec!["broken-delete-all".to_string()],
        "explain lists invalid rule as skipped",
    )?;
    check(
        explanation.chosen_rule_id.as_deref() == Some("prize-warn"),
        "explain chooses the warn rule, not the invalid delete rule",
    )?;
    check(
        probe_engine.queue.pending().is_empty()
            && probe_engine.warning_count(CHAT, 99) == 0,
        "explain mutates nothing",
    )?;
    step!(
        "rule_validation_and_explain",
        json!({"problems": problems.len(),
               "chosen": explanation.chosen_rule_id,
               "would_action_en": explanation.would_action_en})
    );

    let sink = VecMonitorSink::new();
    let mut ing = Ingestor::open(
        FileStore::open(work_dir).map_err(|e| e.to_string())?,
        engine(),
        IngestConfig::default(),
        Box::new(sink.clone()),
    )
    .map_err(|e| e.to_string())?;
    let mut next_id = 1i64;
    let mut send = |ing: &mut Ingestor<FileStore>,
                    chat: i64,
                    sender: i64,
                    text: &str,
                    date: i64|
     -> Result<crate::ingestion::IngestOutcome, String> {
        let update = message(next_id, chat, sender, text, date);
        next_id += 1;
        ing.ingest(&update, IngestSource::Polling, date)
            .map_err(|e| e.to_string())
    };

    ing.set_member_count_at(CHAT, 100, NOW - 13 * DAY)
        .map_err(|e| e.to_string())?;
    ing.set_member_count_at(CHAT, 130, NOW)
        .map_err(|e| e.to_string())?;
    ing.set_member_count_at(CHAT2, 50, NOW)
        .map_err(|e| e.to_string())?;

    // 2) Prior week: one quiet message a day. Today: a spike.
    for d in 0..7 {
        let at = NOW - (13 - d) * DAY + 3_600;
        send(&mut ing, CHAT, 42, &format!("quiet day {d} {TEXT_MARKER}"), at)?;
    }
    for i in 0..24 {
        let sender = 42 + (i % 8);
        send(
            &mut ing,
            CHAT,
            sender,
            &format!("busy today {i} {TEXT_MARKER}"),
            NOW + 3_600 + i * 60,
        )?;
    }
    let trend = ing.analytics().trend(CHAT, NOW + 7_200);
    check(trend.messages_prior_7d == 7, "trend prior week")?;
    check(trend.messages_current_7d == 24, "trend current week")?;
    check(trend.direction == TrendDirection::Rising, "trend rising")?;
    check(
        trend.anomalies_en.iter().any(|a| a.contains("Message spike today")),
        "trend spike anomaly named with figures",
    )?;
    step!(
        "analytics_trend",
        json!({"current_7d": trend.messages_current_7d,
               "prior_7d": trend.messages_prior_7d,
               "change_pct": trend.messages_change_pct,
               "anomalies_en": trend.anomalies_en,
               "summary_en": trend.summary_en})
    );

    // 3) Warn escalation: warnings 1..4 from one sender, threshold 2.
    //    The invalid delete rule must never fire; exactly one
    //    escalation proposal queues (2nd warning), the 4th crossing
    //    is suppressed by the still-pending proposal.
    let mut escalation_id = None;
    for i in 0..4 {
        let outcome = send(
            &mut ing,
            CHAT,
            99,
            &format!("prize-claim number {i} {TEXT_MARKER}"),
            NOW + 10_000 + i * 60,
        )?;
        check(
            matches!(outcome.automation_decision, Some(Decision::Warn { .. })),
            "warn decision, never the invalid delete rule",
        )?;
        if i == 1 {
            escalation_id = outcome.escalation_review_id;
        } else {
            check(outcome.escalation_review_id.is_none(), "escalation only on crossing")?;
        }
    }
    let escalation_id = escalation_id.ok_or("escalation proposal queued")?;
    check(ing.engine().warning_count(CHAT, 99) == 4, "four warnings counted")?;
    check(ing.stats().escalation_proposals == 1, "one escalation proposal")?;
    step!(
        "warn_escalation_proposes_once",
        json!({"warnings": 4, "escalation_review_id": escalation_id,
               "applied_automatically": false})
    );

    // 4) Scam flood from one sender: first proposal queues, second
    //    is suppressed and surfaces the existing pending item.
    let first = send(&mut ing, CHAT, 88, &scam_text(), NOW + 11_000)?;
    let second = send(&mut ing, CHAT, 88, &scam_text(), NOW + 11_060)?;
    check(first.automation_review_id.is_some(), "first scam proposal queued")?;
    check(second.automation_suppressed_duplicate, "second scam proposal suppressed")?;
    check(
        second.existing_pending_review_id == first.automation_review_id,
        "suppression surfaces the existing pending item",
    )?;
    check(second.scam_flagged, "second scam still flagged per message")?;
    check(
        ing.stats().automation_suppressed_duplicates == 1,
        "suppression counted",
    )?;
    step!(
        "duplicate_proposal_suppression",
        json!({"existing_pending_review_id": second.existing_pending_review_id,
               "suppressed_duplicates": ing.stats().automation_suppressed_duplicates})
    );

    // 5) Second chat: shrinking and link-heavy, for the rollup.
    for i in 0..20 {
        send(
            &mut ing,
            CHAT2,
            43 + (i % 5),
            &format!("see https://example.invalid/{i} {TEXT_MARKER}"),
            NOW + 12_000 + i * 60,
        )?;
    }
    for i in 0..3 {
        let update: Update = serde_json::from_value(json!({
            "update_id": next_id,
            "chat_member": {
                "chat": {"id": CHAT2, "type": "supergroup"},
                "from": {"id": 70 + i, "is_bot": false, "first_name": "Gone"},
                "date": NOW + 13_000 + i * 60,
                "old_chat_member": {"user": {"id": 70 + i, "is_bot": false, "first_name": "Gone"}, "status": "member"},
                "new_chat_member": {"user": {"id": 70 + i, "is_bot": false, "first_name": "Gone"}, "status": "left"}
            }
        }))
        .map_err(|e| e.to_string())?;
        next_id += 1;
        ing.ingest(&update, IngestSource::Polling, NOW + 13_000)
            .map_err(|e| e.to_string())?;
    }
    // One join request waiting for a human in the main chat.
    let join: Update = serde_json::from_value(json!({
        "update_id": next_id,
        "chat_join_request": {
            "chat": {"id": CHAT, "type": "supergroup"},
            "from": {"id": 60, "is_bot": false, "first_name": "Ask"},
            "date": NOW + 14_000
        }
    }))
    .map_err(|e| e.to_string())?;
    let join_outcome = ing
        .ingest(&join, IngestSource::Polling, NOW + 14_000)
        .map_err(|e| e.to_string())?;
    check(join_outcome.join_request_queued, "join request queued for human")?;

    let rollup = ing.analytics().rollup(NOW + 15_000);
    check(rollup.chats == 2, "rollup chats")?;
    check(rollup.busiest_chat_id == Some(CHAT), "rollup busiest chat")?;
    check(
        rollup.attention.iter().any(|a| a.chat_id == CHAT2
            && a.reasons_en.iter().any(|r| r.contains("Shrinking"))
            && a.reasons_en.iter().any(|r| r.contains("Link-heavy"))),
        "rollup flags shrinking link-heavy chat with reasons",
    )?;
    step!(
        "analytics_rollup",
        json!({"chats": rollup.chats, "total_members": rollup.total_members,
               "attention": serde_json::to_value(&rollup.attention).unwrap_or(Value::Null),
               "summary_en": rollup.summary_en})
    );

    // 6) Health + pending aging two days later.
    let health = ing.health(NOW + 2 * DAY);
    check(health.pending.automation_pending == 2, "health automation pending")?;
    check(health.pending.scam_pending == 2, "health scam pending")?;
    check(health.pending.join_requests_pending == 1, "health join pending")?;
    check(health.pending.pending_over_24h >= 5, "health overdue counted")?;
    check(
        health.warnings_en.iter().any(|w| w.contains("over 24 hours")),
        "health warning names overdue queue",
    )?;
    let queue_stats = ing.engine().queue.stats(NOW + 2 * DAY);
    check(queue_stats.pending_propose_restrict == 2, "queue stats by proposal kind")?;
    step!(
        "ingestion_health_and_aging",
        json!({"pending": serde_json::to_value(health.pending).unwrap_or(Value::Null),
               "warnings_en": health.warnings_en,
               "summary_en": health.summary_en})
    );

    // 7) Human approves the escalation: confirmation is bound to the
    //    proposed restriction; nothing was applied before this.
    match ing
        .approve_automation_review(escalation_id, "owner", NOW + 16_000)
        .map_err(|e| e.to_string())?
    {
        AutomationApproval::ApprovedAction { action, .. } => {
            check(
                matches!(action, crate::model::ModerationAction::Restrict { user_id: 99, .. }),
                "approved escalation is the proposed restriction",
            )?;
        }
        _ => return Err("escalation approval must return the action".into()),
    }
    step!(
        "human_approves_escalation",
        json!({"review_id": escalation_id, "action": "restrict", "user_id": 99})
    );

    // 8) Compact + restart: trend, stats, queues and the human
    //    decision rebuild identically; replay dedups.
    let trend_before = ing.analytics().trend(CHAT, NOW + 7_200);
    let stats_before = ing.stats();
    ing.compact(NOW + 17_000).map_err(|e| e.to_string())?;
    drop(ing);
    let sink2 = VecMonitorSink::new();
    let mut ing2 = Ingestor::open(
        FileStore::open(work_dir).map_err(|e| e.to_string())?,
        engine(),
        IngestConfig::default(),
        Box::new(sink2.clone()),
    )
    .map_err(|e| e.to_string())?;
    check(
        ing2.analytics().trend(CHAT, NOW + 7_200) == trend_before,
        "trend identical after restart",
    )?;
    check(ing2.stats().processed == stats_before.processed, "processed identical")?;
    check(
        ing2.stats().escalation_proposals == 1
            && ing2.stats().automation_suppressed_duplicates == 1,
        "wave-16 counters survive restart",
    )?;
    check(
        ing2.engine().queue.pending().len() == 1,
        "approved escalation no longer pending after restart",
    )?;
    check(ing2.engine().warning_count(CHAT, 99) == 4, "warnings survive restart")?;
    let replay = message(1, CHAT, 42, "quiet day 0", NOW - 13 * DAY + 3_600);
    let replay_outcome = ing2
        .ingest(&replay, IngestSource::Replay, NOW + 18_000)
        .map_err(|e| e.to_string())?;
    check(replay_outcome.duplicate, "replay after restart deduped")?;
    step!(
        "restart_replay_identical",
        json!({"processed": ing2.stats().processed,
               "next_offset": ing2.next_offset(),
               "replay_duplicate": true})
    );

    // 9) Leak scan over every persisted/rendered surface.
    let journal = std::fs::read_to_string(work_dir.join("journal.jsonl")).unwrap_or_default();
    let snapshot = std::fs::read_to_string(work_dir.join("snapshot.json")).unwrap_or_default();
    let monitor = format!("{:?}", sink.events()) + &format!("{:?}", sink2.events());
    let leak_checks = json!({
        "journal_clean": clean(&journal),
        "snapshot_clean": clean(&snapshot),
        "monitor_events_clean": clean(&monitor),
        "message_text_absent_from_journal": !journal.contains("guaranteed profit"),
        "keyword_absent_from_journal": !journal.contains("prize-claim"),
    });
    check(
        leak_checks
            .as_object()
            .map(|o| o.values().all(|v| v.as_bool() == Some(true)))
            .unwrap_or(false),
        "leak scan clean on every surface",
    )?;
    step!("token_and_text_leak_scan", leak_checks.clone());

    let report = json!({
        "scenario": "wave16_telegram_depth_mock",
        "version": "v0.1",
        "mode": "mock",
        "real_telegram_proven": false,
        "steps": steps,
        "stats": serde_json::to_value(ing2.stats()).map_err(|e| e.to_string())?,
        "trend_summary_en": trend_before.summary_en,
        "rollup_summary_en": rollup.summary_en,
        "health_summary_en": health.summary_en,
        "leak_checks": leak_checks,
        "gaps": [
            "real Telegram unproven: needs the owner bot and test group via the secure token route",
            "trend/rollup/health/explain are library surfaces; binary wiring is the coordinator lane"
        ],
    });
    check(clean(&report.to_string()), "report itself leak-free")?;
    Ok(report)
}
