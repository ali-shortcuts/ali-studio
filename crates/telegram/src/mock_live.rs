//! Wave-14 live mock end-to-end scenario (mock-proven only).
//!
//! One deterministic run through the real library paths the unified
//! binary links: polling + webhook ingestion into anti-spam/anti-scam
//! flagging, the human review queues, human-approved automation and
//! scheduled automation, and an evidence report bundle — with fault
//! injection (duplicate and out-of-order updates across both delivery
//! modes, a malformed batch element, a sender flood, Telegram 429
//! flood control, a restart with replay, and a fake bot-token sentinel
//! planted in message text, reviewer labels, evidence fields and
//! outgoing text to prove it never reaches the journal, snapshot,
//! monitor events, evidence exports or the Bot API).
//!
//! This proves the mock paths only. Real Telegram stays unproven
//! until the owner's bot and test group are connected through the
//! secure token route; `real_telegram_proven` is always false here.
//! Lawful Bot-API-only boundaries are unchanged: nothing here spams,
//! force-adds, mass/fake-reports, scrapes private data or bypasses
//! limits, and a ban remains Telegram's decision. UI/report strings
//! are English; Persian appears only as message/evidence data.

use crate::automation::{AutomationEngine, Rule, RuleAction, Trigger};
use crate::bot_api::{BotApi, MockTransport};
use crate::evidence::TargetType;
use crate::ingestion::{
    AutomationApproval, FileStore, IngestConfig, IngestSource, Ingestor, VecMonitorSink,
    WebhookReceiver, WebhookSecret,
};
use crate::model::{BotToken, HumanConfirmation, ModerationAction, Update};
use crate::reporting::{draft_from_review, CaseStatus, ReviewState};
use crate::schedule::{ExecuteOutcome, Recurrence, Schedule, ScheduleRule, ScheduledAction};
use serde_json::{json, Value};
use std::path::Path;
use std::time::Duration;

/// Fake bot-token sentinel planted by the scenario. It is not a real
/// credential; it exists so every surface can be scanned for leaks.
pub const FAKE_TOKEN_SENTINEL: &str = "999000111:AAFakeSentinelWave14TokenValueXYZabc";
const WEBHOOK_SECRET: &str = "wave14-mock-webhook-secret";
const CHAT: i64 = -1001;
const NOW: i64 = 1_760_000_000;

/// Scenario output: the JSON report (ids/counts/booleans only, never
/// message text or the sentinel) plus the evidence bundle exports.
#[derive(Debug, Clone)]
pub struct MockLiveOutcome {
    pub report: Value,
    pub bundle_json: String,
    pub bundle_markdown: String,
}

fn check(cond: bool, label: &str) -> Result<(), String> {
    if cond {
        Ok(())
    } else {
        Err(format!("mock-live invariant failed: {label}"))
    }
}

fn clean(surface: &str) -> bool {
    !surface.contains(FAKE_TOKEN_SENTINEL)
        && !surface
            .to_lowercase()
            .contains(&FAKE_TOKEN_SENTINEL.to_lowercase())
}

fn scam_text() -> String {
    // Persian guaranteed-profit phrase as encoded data (english-gate),
    // plus English scam markers and the planted token sentinel.
    format!(
        "{} guaranteed profit, double your money, send to wallet https://bit.ly/x token {FAKE_TOKEN_SENTINEL}",
        unified_core::encoded_text::dw("7d167c2d7d0a857d0f7d137c207e297c237e29")
    )
}

fn message_json(update_id: i64, message_id: i64, sender: i64, text: &str, date: i64) -> Value {
    json!({
        "update_id": update_id,
        "message": {
            "message_id": message_id, "date": date,
            "chat": {"id": CHAT, "type": "supergroup", "title": "Own group"},
            "from": {"id": sender, "is_bot": false, "first_name": "Member"},
            "text": text, "entities": []
        }
    })
}

fn engine() -> AutomationEngine {
    AutomationEngine::new(
        vec![
            Rule {
                id: "spam-restrict".to_string(),
                chat_id: CHAT,
                trigger: Trigger::SpamScoreAtLeast(40),
                action: RuleAction::ProposeRestrict,
                enabled: true,
            },
            Rule {
                id: "flood-review".to_string(),
                chat_id: CHAT,
                trigger: Trigger::Flood(5),
                action: RuleAction::QueueReview,
                enabled: true,
            },
        ],
        true,
    )
}

/// Run the whole scenario against a file journal in `work_dir`
/// (created if needed; expected to start empty). Any invariant
/// breach is an `Err` naming the step, never echoing message text.
pub fn run_mock_live(work_dir: &Path) -> Result<MockLiveOutcome, String> {
    let mut steps: Vec<Value> = Vec::new();
    let mut step = |name: &str, detail: Value| {
        steps.push(json!({"step": name, "ok": true, "detail": detail}));
    };

    let sink = VecMonitorSink::new();
    let store = FileStore::open(work_dir).map_err(|e| e.to_string())?;
    let mut ing = Ingestor::open(
        store,
        engine(),
        IngestConfig::default(),
        Box::new(sink.clone()),
    )
    .map_err(|e| e.to_string())?;

    let mock = MockTransport::new();
    // 1) Polling batch: out of order, one duplicate, one malformed
    // element, one scam message carrying the token sentinel.
    mock.expect_ok(
        "getUpdates",
        json!([
            message_json(103, 13, 99, &scam_text(), NOW + 20),
            message_json(101, 11, 42, "hello everyone", NOW),
            {"update_id": 102, "message": {"message_id": 12, "date": NOW + 10,
                "chat": {"id": CHAT, "type": "supergroup"},
                "new_chat_members": [{"id": 50, "is_bot": false, "first_name": "New"}]}},
            message_json(101, 11, 42, "hello everyone", NOW),
            {"update_id": "not-a-number", "message": {}}
        ]),
    );
    // 2) Sender flood batch: 20 messages in one minute from user 77.
    let flood: Vec<Value> = (0..20)
        .map(|i| {
            message_json(
                110 + i,
                200 + i,
                77,
                &format!("buy now {i}"),
                NOW + 100 + i,
            )
        })
        .collect();
    mock.expect_ok("getUpdates", Value::Array(flood));
    // 3) Telegram 429 flood control, then an empty round.
    mock.expect_rate_limited("getUpdates", 7);
    mock.expect_ok("getUpdates", json!([]));
    // 4) Approved restrict + scheduled announcement sends.
    mock.expect_ok("restrictChatMember", json!(true));
    mock.expect_ok(
        "sendMessage",
        json!({"message_id": 900, "date": NOW, "chat": {"id": CHAT, "type": "supergroup"},
               "text": "Please read the group rules."}),
    );
    let api = BotApi::new(
        BotToken::new(FAKE_TOKEN_SENTINEL).map_err(|e| e)?,
        mock,
    );

    let round = ing.poll_once(&api, NOW + 30).map_err(|e| e.to_string())?;
    check(round.received == 5, "poll batch received count")?;
    check(round.processed == 3, "poll batch processed count")?;
    check(round.duplicates == 1, "poll batch duplicate count")?;
    check(round.invalid_skipped == 1, "poll batch malformed skipped")?;
    check(round.batch_disorder >= 1, "poll batch disorder measured")?;
    check(round.next_offset == 104, "offset after poll batch")?;
    check(ing.scam_queue().pending().len() == 1, "scam flag queued once")?;
    check(
        ing.engine().queue.pending().len() == 1,
        "restrict proposal queued once",
    )?;
    let scam_outcome = round
        .outcomes
        .iter()
        .find(|o| o.update_id == 103)
        .ok_or("scam outcome missing")?;
    check(scam_outcome.scam_flagged, "scam outcome flagged")?;
    check(
        scam_outcome.automation_review_id.is_some(),
        "scam outcome queued for human review",
    )?;
    let restrict_review_id = scam_outcome.automation_review_id.unwrap();
    step(
        "polling_ingestion",
        json!({"received": round.received, "processed": round.processed,
               "duplicates": round.duplicates, "invalid_skipped": round.invalid_skipped,
               "batch_disorder": round.batch_disorder, "next_offset": round.next_offset,
               "scam_score": scam_outcome.scam_score,
               "spam_score": scam_outcome.spam_score}),
    );

    // Webhook: wrong secret (the sentinel itself) is rejected before
    // parsing; correct secret ingests; redeliveries across both
    // delivery modes dedup exactly once.
    let receiver = WebhookReceiver::new(WebhookSecret::new(WEBHOOK_SECRET)?);
    let webhook_body = serde_json::to_vec(&message_json(105, 15, 42, "webhook hello", NOW + 40))
        .map_err(|e| e.to_string())?;
    let rejected = ing.handle_webhook(&receiver, Some(FAKE_TOKEN_SENTINEL), &webhook_body, NOW + 40);
    check(rejected.is_err(), "webhook wrong secret rejected")?;
    check(ing.next_offset() == 104, "webhook rejection changed no state")?;
    let wh = ing
        .handle_webhook(&receiver, Some(WEBHOOK_SECRET), &webhook_body, NOW + 40)
        .map_err(|e| e.to_string())?;
    check(!wh.duplicate && wh.next_offset == 106, "webhook update ingested")?;
    let wh_dup = ing
        .handle_webhook(&receiver, Some(WEBHOOK_SECRET), &webhook_body, NOW + 41)
        .map_err(|e| e.to_string())?;
    check(wh_dup.duplicate, "webhook redelivery deduped")?;
    let scam_body = serde_json::to_vec(&message_json(103, 13, 99, &scam_text(), NOW + 20))
        .map_err(|e| e.to_string())?;
    let cross_dup = ing
        .handle_webhook(&receiver, Some(WEBHOOK_SECRET), &scam_body, NOW + 42)
        .map_err(|e| e.to_string())?;
    check(cross_dup.duplicate, "polling update redelivered by webhook deduped")?;
    check(ing.scam_queue().pending().len() == 1, "no second scam flag")?;
    check(
        ing.engine().queue.pending().len() == 1,
        "no second automation proposal",
    )?;
    step(
        "webhook_ingestion",
        json!({"wrong_secret_rejected": true, "ingested_update_id": 105,
               "redelivery_duplicate": true, "cross_source_duplicate": true,
               "next_offset": ing.next_offset()}),
    );

    // Out-of-order late arrival below the offset: routed exactly
    // once, offset never rewinds.
    let late: Update = serde_json::from_value(message_json(100, 10, 42, "late hello", NOW - 10))
        .map_err(|e| e.to_string())?;
    let late_outcome = ing
        .ingest(&late, IngestSource::Webhook, NOW + 43)
        .map_err(|e| e.to_string())?;
    check(
        late_outcome.out_of_order && !late_outcome.duplicate,
        "late arrival processed once",
    )?;
    check(ing.next_offset() == 106, "offset never rewinds")?;
    step(
        "out_of_order_late_arrival",
        json!({"update_id": 100, "out_of_order": true, "next_offset": ing.next_offset()}),
    );

    // Sender flood: 20 messages, one human-review proposal for the
    // (chat, user, rule) already pending; the rest are suppressed
    // duplicates, still counted in analytics.
    let flood_round = ing.poll_once(&api, NOW + 200).map_err(|e| e.to_string())?;
    check(flood_round.processed == 20, "flood batch processed")?;
    let flood_queued = flood_round
        .outcomes
        .iter()
        .filter(|o| o.automation_review_id.is_some())
        .count();
    let flood_suppressed = flood_round
        .outcomes
        .iter()
        .filter(|o| o.automation_suppressed_duplicate)
        .count();
    check(flood_queued == 1, "flood queues exactly one review proposal")?;
    check(flood_suppressed >= 14, "flood proposals suppressed while pending")?;
    step(
        "sender_flood",
        json!({"messages": 20, "review_proposals_queued": flood_queued,
               "proposals_suppressed_duplicate": flood_suppressed}),
    );

    // Telegram 429: poll loop waits the full retry_after (injected
    // sleep records the chunks; nothing really sleeps).
    let mut slept: Vec<u64> = Vec::new();
    let loop_outcome = {
        let mut sleep = |d: Duration| slept.push(d.as_secs());
        ing.poll_loop(&api, 2, &|| NOW + 300, &|| false, &mut sleep)
            .map_err(|e| e.to_string())?
    };
    check(loop_outcome.rate_limited == 1, "429 round counted")?;
    check(slept.iter().sum::<u64>() == 7, "full retry_after waited")?;
    step(
        "poll_flood_control_429",
        json!({"rate_limited_rounds": loop_outcome.rate_limited,
               "backoff_secs_total": loop_outcome.backoff_secs_total,
               "sleep_chunks_secs": slept}),
    );

    // Human scam review: confirm (reviewer label adversarially
    // carries the sentinel), then draft the evidence case from the
    // confirmed flag with a quote that also carries it.
    let reviewer = format!("owner {FAKE_TOKEN_SENTINEL}");
    check(
        ing.decide_scam_review(CHAT, 13, true, &reviewer)
            .map_err(|e| e.to_string())?,
        "scam review confirmed by human",
    )?;
    let confirmed = ing
        .scam_queue()
        .items
        .iter()
        .find(|i| i.message_id == 13)
        .ok_or("confirmed scam item missing")?
        .clone();
    check(confirmed.state == ReviewState::Confirmed, "scam item confirmed")?;
    let mut case = draft_from_review(
        &confirmed,
        "wave14-mock-case-1",
        NOW + 400,
        TargetType::User,
        "99",
        "Guaranteed-profit scam in own group",
        &scam_text(),
        &format!("seen in own group; token planted for leak check {FAKE_TOKEN_SENTINEL}"),
    )
    .map_err(|e| e.to_string())?;
    check(case.bundle.verify(), "evidence bundle hash verifies")?;
    let completeness = case.bundle.completeness();
    check(completeness.ready_to_submit, "evidence bundle ready")?;
    case.transition(CaseStatus::Ready, NOW + 401, &reviewer, "ready", None)
        .map_err(|e| e.to_string())?;
    case.transition(
        CaseStatus::Submitted,
        NOW + 402,
        &reviewer,
        "submitted once via official flow",
        Some(&format!("telegram in-app report {FAKE_TOKEN_SENTINEL}")),
    )
    .map_err(|e| e.to_string())?;
    let bundle_json = case.bundle.export_json().map_err(|e| e.to_string())?;
    let bundle_markdown = case.bundle.export_markdown();
    let case_json = serde_json::to_string(&case).map_err(|e| e.to_string())?;
    step(
        "evidence_report_bundle",
        json!({"case_id": case.bundle.case_id, "status": "submitted",
               "bundle_hash": case.bundle.bundle_hash,
               "completeness_score_pct": completeness.score_pct,
               "ready_to_submit": completeness.ready_to_submit,
               "guidance": "official route only; Telegram decides; no ban guaranteed"}),
    );

    // Human-approved automation: approve the restrict proposal and
    // execute it through the Bot API; re-approval is a no-op and a
    // mismatched confirmation sends nothing.
    let approval = ing
        .approve_automation_review(restrict_review_id, &reviewer, NOW + 500)
        .map_err(|e| e.to_string())?;
    let (action, confirmation) = match approval {
        AutomationApproval::ApprovedAction { action, confirmation } => (action, confirmation),
        _ => return Err("restrict proposal was not approved with an action".to_string()),
    };
    check(
        matches!(action, ModerationAction::Restrict { chat_id: CHAT, user_id: 99, .. }),
        "approved action is the proposed restrict",
    )?;
    check(
        api.moderate(action, &confirmation).map_err(|e| e.to_string())?,
        "approved restrict executed via Bot API",
    )?;
    let calls_after_restrict = api.transport().call_count();
    let wrong = HumanConfirmation::confirm(
        ModerationAction::Ban { chat_id: CHAT, user_id: 99, until_date: 0 },
        "owner",
        NOW + 501,
    );
    check(api.moderate(action, &wrong).is_err(), "mismatched confirmation refused")?;
    check(
        api.transport().call_count() == calls_after_restrict,
        "refused moderation sent nothing",
    )?;
    check(
        matches!(
            ing.approve_automation_review(restrict_review_id, "owner", NOW + 502)
                .map_err(|e| e.to_string())?,
            AutomationApproval::NotPending
        ),
        "re-approval is a no-op",
    )?;
    step(
        "approved_automation",
        json!({"review_id": restrict_review_id, "action": "restrict",
               "executed": true, "mismatched_confirmation_refused": true,
               "reapproval_noop": true}),
    );

    // Scheduled automation: due slot only proposes; unapproved
    // execution sends nothing; approval executes exactly once; a
    // second approved send to the same chat is flood-guard deferred;
    // token-bearing announcement text is rejected outright.
    let mut schedule = Schedule::new();
    for (id, text) in [
        ("rules-reminder", "Please read the group rules."),
        ("second-note", "Second announcement."),
    ] {
        schedule
            .add_rule(ScheduleRule {
                id: id.to_string(),
                chat_id: CHAT,
                action: ScheduledAction::Announcement { text: text.to_string() },
                recurrence: Recurrence::Once { at_unix: NOW + 600 },
                enabled: true,
                expires_at_unix: 0,
                max_occurrences: 0,
                catch_up_once: false,
                created_at_unix: NOW,
            })
            .map_err(|e| e)?;
    }
    check(
        schedule
            .add_rule(ScheduleRule {
                id: "token-note".to_string(),
                chat_id: CHAT,
                action: ScheduledAction::Announcement {
                    text: format!("leak {FAKE_TOKEN_SENTINEL}"),
                },
                recurrence: Recurrence::Once { at_unix: NOW + 600 },
                enabled: true,
                expires_at_unix: 0,
                max_occurrences: 0,
                catch_up_once: false,
                created_at_unix: NOW,
            })
            .is_err(),
        "token-bearing announcement rejected",
    )?;
    let proposed = schedule.propose_due(NOW + 600);
    check(proposed.len() == 2, "due slots proposed for approval")?;
    check(
        schedule.propose_due(NOW + 601).is_empty(),
        "proposals exactly once",
    )?;
    let first_id = proposed[0].id.clone();
    let second_id = proposed[1].id.clone();
    let calls_before = api.transport().call_count();
    let mut no_sleep = |_: Duration| {};
    check(
        matches!(
            schedule.execute(&api, &first_id, NOW + 602, None, &mut no_sleep),
            ExecuteOutcome::Refused { code: "not_approved" }
        ),
        "unapproved occurrence refused",
    )?;
    check(
        api.transport().call_count() == calls_before,
        "unapproved occurrence sent nothing",
    )?;
    check(schedule.approve(&first_id, &reviewer, NOW + 603), "first approved")?;
    check(schedule.approve(&second_id, &reviewer, NOW + 603), "second approved")?;
    check(
        matches!(
            schedule.execute(&api, &first_id, NOW + 604, None, &mut no_sleep),
            ExecuteOutcome::Executed
        ),
        "approved announcement executed",
    )?;
    check(
        matches!(
            schedule.execute(&api, &first_id, NOW + 604, None, &mut no_sleep),
            ExecuteOutcome::Refused { code: "already_executed" }
        ),
        "execution exactly once",
    )?;
    check(
        matches!(
            schedule.execute(&api, &second_id, NOW + 604, None, &mut no_sleep),
            ExecuteOutcome::Deferred { .. }
        ),
        "second send flood-guard deferred",
    )?;
    // Direct send of token-bearing text is refused before any call.
    let calls_before = api.transport().call_count();
    check(
        api.send_message(CHAT, &format!("leak {FAKE_TOKEN_SENTINEL}")).is_err(),
        "direct token-bearing send refused",
    )?;
    check(
        api.transport().call_count() == calls_before,
        "refused send made no Bot API call",
    )?;
    let schedule_json =
        serde_json::to_string(&schedule.export_state()).map_err(|e| e.to_string())?;
    step(
        "scheduled_automation",
        json!({"proposed": 2, "unapproved_refused": true, "executed": 1,
               "reexecution_refused": true, "second_send_deferred": true,
               "token_announcement_rejected": true,
               "direct_token_send_refused": true}),
    );

    // Restart: compact, reopen over the same journal, replay the
    // scam and a flood update — duplicates, queues and decisions
    // preserved, offset preserved.
    ing.compact(NOW + 700).map_err(|e| e.to_string())?;
    let stats_before = ing.stats();
    let offset_before = ing.next_offset();
    drop(ing);
    let sink2 = VecMonitorSink::new();
    let mut ing2 = Ingestor::open(
        FileStore::open(work_dir).map_err(|e| e.to_string())?,
        engine(),
        IngestConfig::default(),
        Box::new(sink2.clone()),
    )
    .map_err(|e| e.to_string())?;
    check(ing2.next_offset() == offset_before, "offset survives restart")?;
    check(
        ing2.scam_queue()
            .items
            .iter()
            .any(|i| i.message_id == 13 && i.state == ReviewState::Confirmed),
        "confirmed scam decision survives restart",
    )?;
    check(
        ing2.engine().queue.pending().len() == 1,
        "flood proposal still pending after restart",
    )?;
    let replay: Update = serde_json::from_value(message_json(103, 13, 99, &scam_text(), NOW + 20))
        .map_err(|e| e.to_string())?;
    let replay_outcome = ing2
        .ingest(&replay, IngestSource::Replay, NOW + 701)
        .map_err(|e| e.to_string())?;
    check(replay_outcome.duplicate, "replay after restart deduped")?;
    check(ing2.stats().processed == stats_before.processed, "no double counting")?;
    step(
        "restart_replay",
        json!({"next_offset": ing2.next_offset(),
               "processed": ing2.stats().processed,
               "replay_duplicate": true}),
    );

    // Token-leak scan over every persisted/rendered surface.
    let journal = std::fs::read_to_string(work_dir.join("journal.jsonl")).unwrap_or_default();
    let snapshot = std::fs::read_to_string(work_dir.join("snapshot.json")).unwrap_or_default();
    let monitor = format!("{:?}", sink.events()) + &format!("{:?}", sink2.events());
    let calls = format!("{:?}", api.transport().calls.lock().unwrap());
    let leak_checks = json!({
        "journal_clean": clean(&journal),
        "snapshot_clean": clean(&snapshot),
        "monitor_events_clean": clean(&monitor),
        "evidence_bundle_json_clean": clean(&bundle_json),
        "evidence_bundle_markdown_clean": clean(&bundle_markdown),
        "report_case_clean": clean(&case_json),
        "schedule_state_clean": clean(&schedule_json),
        "bot_api_calls_clean": clean(&calls),
        "message_text_absent_from_journal": !journal.contains("guaranteed profit"),
        "message_text_absent_from_monitor": !monitor.contains("guaranteed profit"),
    });
    check(
        leak_checks
            .as_object()
            .map(|o| o.values().all(|v| v.as_bool() == Some(true)))
            .unwrap_or(false),
        "token-leak scan clean on every surface",
    )?;
    step("token_leak_scan", leak_checks.clone());

    let analytics = ing2.analytics().snapshot(CHAT);
    let report = json!({
        "scenario": "wave14_telegram_mock_live",
        "version": "v0.1",
        "mode": "mock",
        "real_telegram_proven": false,
        "steps": steps,
        "stats": serde_json::to_value(ing2.stats()).map_err(|e| e.to_string())?,
        "analytics": {"messages": analytics.messages, "joins": analytics.joins,
                      "active_users": analytics.active_users},
        "monitor_operations": sink.operations(),
        "leak_checks": leak_checks,
        "gaps": [
            "real Telegram unproven: needs the owner bot and test group via the secure token route",
            "binary CLI has no ingestion/schedule surface yet; this scenario drives the library paths the binary links"
        ],
    });
    check(clean(&report.to_string()), "report itself leak-free")?;
    Ok(MockLiveOutcome { report, bundle_json, bundle_markdown })
}
