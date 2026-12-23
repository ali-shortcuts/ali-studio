//! Wave-15 live mock harness for the Telegram CLI ingestion surface
//! ([`crate::ingest_cli`], mock-proven only).
//!
//! One deterministic run through the exact command entry point the
//! unified binary wires to HTTPS, here wired to
//! [`crate::bot_api::MockTransport`]. Every command reopens the file
//! journal, so the run also proves restart semantics between CLI
//! invocations: polling with in-batch and cross-round duplicates, a
//! webhook redelivery of an already-polled update (exactly-once
//! across delivery modes), wrong-secret webhook rejection before
//! parsing, the human review queue (approve-without-execute records
//! nothing; approve+execute acts exactly once; scam confirm sends no
//! report; join approve calls the Bot API exactly once), webhook
//! info/set/delete, analytics and compaction — with a fake bot-token
//! sentinel, the webhook secret and a message-text marker scanned
//! for leaks across every command output, the journal, the snapshot
//! and the monitor events.
//!
//! Mock only: no network, no real token, `real_telegram_proven`
//! stays false. Lawful Bot-API-only boundaries are unchanged.

use crate::bot_api::{BotApi, MockTransport};
use crate::ingest_cli::{run_ingest_cli, IngestCliContext};
use crate::ingestion::{VecMonitorSink, WebhookSecret};
use crate::model::BotToken;
use serde_json::{json, Value};
use std::path::Path;

/// Fake bot-token sentinel planted by the scenario (not a credential).
pub const FAKE_TOKEN_SENTINEL: &str = "999000111:AAFakeSentinelWave15TokenValueXYZabc";
const WEBHOOK_SECRET_VALUE: &str = "wave15-webhook-secret-value";
const WRONG_PRESENTED: &str = "wave15-wrong-presented-value";
const TEXT_MARKER: &str = "WAVE15TEXTMARKER";
const CHAT: i64 = -1001;
const NOW: i64 = 1_760_000_000;

fn check(cond: bool, label: &str) -> Result<(), String> {
    if cond {
        Ok(())
    } else {
        Err(format!("mock-cli invariant failed: {label}"))
    }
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

/// Run the scenario against a journal under `work_dir` (created if
/// needed; expected to start empty). Returns the JSON report
/// (ids/counts/booleans only). Any invariant breach is an `Err`
/// naming the step, never echoing message text or a secret.
pub fn run_mock_cli(work_dir: &Path) -> Result<Value, String> {
    let mut steps: Vec<Value> = Vec::new();
    let mut surfaces: Vec<String> = Vec::new();
    let sink = VecMonitorSink::new();
    let mut ctx = IngestCliContext::new(
        work_dir.join("telegram-ingest"),
        NOW,
        Box::new(sink.clone()),
    );
    ctx.registered_chats = vec![CHAT];
    ctx.token_configured = true;
    ctx.transport_label = "mock";
    ctx.webhook_secret = Some(WebhookSecret::new(WEBHOOK_SECRET_VALUE).map_err(|e| e)?);
    ctx.sleep = Box::new(|_| {});

    let mock = MockTransport::new();
    // Poll round 1: out of order, one in-batch duplicate, one scam
    // message carrying the token sentinel, one join request.
    mock.expect_ok(
        "getUpdates",
        json!([
            message_json(103, 13, 99, &scam_text(), NOW + 20),
            message_json(101, 11, 42, &format!("hello {TEXT_MARKER}"), NOW),
            {"update_id": 102, "chat_join_request": {
                "chat": {"id": CHAT, "type": "supergroup"},
                "from": {"id": 60, "is_bot": false, "first_name": "Ask"},
                "date": NOW + 10}},
            message_json(101, 11, 42, &format!("hello {TEXT_MARKER}"), NOW)
        ]),
    );
    // Poll round 2: Telegram redelivers already-committed updates.
    mock.expect_ok(
        "getUpdates",
        json!([
            message_json(101, 11, 42, &format!("hello {TEXT_MARKER}"), NOW),
            message_json(103, 13, 99, &scam_text(), NOW + 20)
        ]),
    );
    mock.expect_ok("restrictChatMember", json!(true));
    mock.expect_ok("approveChatJoinRequest", json!(true));
    mock.expect_ok(
        "getWebhookInfo",
        json!({"url": "", "pending_update_count": 0, "allowed_updates": ["message"]}),
    );
    mock.expect_ok("setWebhook", json!(true));
    mock.expect_ok("deleteWebhook", json!(true));
    let api = BotApi::new(
        BotToken::new(FAKE_TOKEN_SENTINEL).map_err(|e| e)?,
        mock,
    );

    // Command runner: records every output/error surface for the
    // final leak scan. Each call reopens the journal (restart).
    macro_rules! run {
        ($argv:expr) => {{
            let argv: Vec<String> = $argv.iter().map(|s: &&str| s.to_string()).collect();
            let result = run_ingest_cli(&argv, &mut ctx, Some(&api), None);
            match &result {
                Ok(v) => surfaces.push(v.to_string()),
                Err((_, m)) => surfaces.push(m.clone()),
            }
            result
        }};
        ($argv:expr, $body:expr) => {{
            let argv: Vec<String> = $argv.iter().map(|s: &&str| s.to_string()).collect();
            let result = run_ingest_cli(&argv, &mut ctx, Some(&api), Some($body));
            match &result {
                Ok(v) => surfaces.push(v.to_string()),
                Err((_, m)) => surfaces.push(m.clone()),
            }
            result
        }};
    }
    macro_rules! step {
        ($name:expr, $detail:expr) => {
            steps.push(json!({"step": $name, "ok": true, "detail": $detail}))
        };
    }

    // 1) Empty status, offline.
    let v = run!(["ingest", "status", "--json"]).map_err(|e| e.1)?;
    check(v["next_offset"] == json!(0), "empty offset")?;
    check(v["pending"]["automation_pending"] == json!(0), "empty queues")?;
    step!("ingest_status_empty", json!({"next_offset": 0}));

    // 2) Wrong-secret webhook delivery: rejected before parsing,
    //    nothing journaled, secret values never echoed.
    ctx.presented_secret = Some(WRONG_PRESENTED.to_string());
    let scam_body = message_json(103, 13, 99, &scam_text(), NOW + 20).to_string();
    let err = run!(["webhook", "ingest"], scam_body.as_bytes()).unwrap_err();
    check(err.0 == 1 && err.1.contains("401"), "wrong secret rejected 401")?;
    let v = run!(["ingest", "status"]).map_err(|e| e.1)?;
    check(v["stats"]["processed"] == json!(0), "rejected delivery stored nothing")?;
    step!("webhook_wrong_secret_rejected", json!({"http_status": 401, "processed": 0}));

    // 3) Poll two rounds: exactly-once across in-batch and
    //    cross-round duplicates; one proposal, one scam flag, one
    //    join request queued for a human; nothing auto-applied.
    let v = run!(["ingest", "poll", "--rounds=2", "--propose-restrict", "--json"])
        .map_err(|e| e.1)?;
    check(v["received"] == json!(6), "poll received")?;
    check(v["processed"] == json!(3), "poll processed exactly once")?;
    check(v["duplicates"] == json!(3), "poll duplicates counted")?;
    check(v["next_offset"] == json!(104), "poll offset")?;
    check(v["pending"]["automation_pending"] == json!(1), "one proposal queued")?;
    check(v["pending"]["scam_pending"] == json!(1), "one scam flag queued")?;
    check(v["pending"]["join_requests_pending"] == json!(1), "one join queued")?;
    check(api.transport().call_count() == 2, "only getUpdates called")?;
    step!(
        "poll_exactly_once",
        json!({"received": 6, "processed": 3, "duplicates": 3, "next_offset": 104})
    );

    // 4) Webhook redelivery of a polled update: duplicate across
    //    delivery modes. A fresh webhook update processes once.
    ctx.presented_secret = Some(WEBHOOK_SECRET_VALUE.to_string());
    let v = run!(["webhook", "ingest"], scam_body.as_bytes()).map_err(|e| e.1)?;
    check(v["accepted"] == json!(true), "webhook accepted")?;
    check(v["outcome"]["duplicate"] == json!(true), "cross-mode duplicate")?;
    check(v["pending"]["scam_pending"] == json!(1), "still one scam flag")?;
    let fresh = message_json(105, 15, 42, &format!("again {TEXT_MARKER}"), NOW + 40).to_string();
    let v = run!(["webhook", "ingest"], fresh.as_bytes()).map_err(|e| e.1)?;
    check(v["outcome"]["duplicate"] == json!(false), "fresh webhook processed")?;
    check(v["outcome"]["next_offset"] == json!(106), "offset after webhook")?;
    step!("webhook_cross_mode_exactly_once", json!({"duplicate": true, "next_offset": 106}));

    // 5) Human review queue listing: ids/scores only.
    let v = run!(["review", "list", "--json"]).map_err(|e| e.1)?;
    let automation = v["automation"].as_array().cloned().unwrap_or_default();
    check(automation.len() == 1, "review list automation")?;
    check(v["scam_flags"].as_array().map(|a| a.len()) == Some(1), "review list scam")?;
    check(v["join_requests"].as_array().map(|a| a.len()) == Some(1), "review list join")?;
    let review_id = automation[0]["id"].as_u64().ok_or("review id missing")?;
    check(
        automation[0]["proposed"]["restrict"]["user_id"] == json!(99),
        "restrict proposed for scam sender",
    )?;
    step!("review_list", json!({"review_id": review_id, "pending_total": 3}));

    // 6) Approve without --execute: nothing recorded, still pending,
    //    no Bot API call. The decision cannot be consumed silently.
    let id = review_id.to_string();
    let v = run!(["review", "approve-automation", id.as_str()]).map_err(|e| e.1)?;
    check(v["approved"] == json!(false), "approve without execute records nothing")?;
    check(v["pending"]["automation_pending"] == json!(1), "still pending")?;
    check(api.transport().call_count() == 2, "no moderation call yet")?;
    step!("approve_without_execute_noop", json!({"approved": false}));

    // 7) Approve + execute: exactly one restrict call; a second
    //    approve is not-pending and calls nothing.
    let v = run!(["review", "approve-automation", id.as_str(), "--execute", "--by=owner"])
        .map_err(|e| e.1)?;
    check(v["approved"] == json!(true) && v["executed"] == json!(true), "approved+executed")?;
    check(api.transport().call_count() == 3, "one restrict call")?;
    let err = run!(["review", "approve-automation", id.as_str(), "--execute"]).unwrap_err();
    check(err.0 == 1, "second approve refused")?;
    check(api.transport().call_count() == 3, "no second restrict call")?;
    step!("approve_execute_exactly_once", json!({"action": "restrict", "calls": 3}));

    // 8) Confirm scam flag (reviewer label carries the token
    //    sentinel to prove journal redaction): marks only, no
    //    report sent, second confirm refused.
    let by = format!("--by={FAKE_TOKEN_SENTINEL}");
    let v = run!(["review", "confirm-scam", "-1001", "13", by.as_str()]).map_err(|e| e.1)?;
    check(v["state"] == json!("confirmed"), "scam confirmed")?;
    check(v["report_sent"] == json!(false), "no report sent")?;
    check(api.transport().call_count() == 3, "confirm made no API call")?;
    let err = run!(["review", "confirm-scam", "-1001", "13"]).unwrap_err();
    check(err.0 == 1, "second confirm refused")?;
    step!("confirm_scam_marks_only", json!({"report_sent": false}));

    // 9) Join approve: one Bot API call, resolved exactly once.
    let v = run!(["review", "join-approve", "-1001", "60"]).map_err(|e| e.1)?;
    check(v["resolved"] == json!(true), "join resolved")?;
    check(api.transport().call_count() == 4, "one join approve call")?;
    let err = run!(["review", "join-approve", "-1001", "60"]).unwrap_err();
    check(err.0 == 1, "second join approve refused")?;
    check(api.transport().call_count() == 4, "no second join call")?;
    step!("join_approve_exactly_once", json!({"calls": 4}));

    // 10) Webhook info/set/delete: URL path never echoed, secret
    //     reaches only the setWebhook API params.
    let v = run!(["webhook", "info"]).map_err(|e| e.1)?;
    check(v["webhook_active"] == json!(false), "webhook inactive")?;
    let v = run!(["webhook", "set", "--url=https://hooks.example.com/wave15pathsegment"])
        .map_err(|e| e.1)?;
    check(v["webhook_active"] == json!(true), "webhook set")?;
    check(v["url_host"] == json!("hooks.example.com"), "host only echoed")?;
    check(
        !v.to_string().contains("wave15pathsegment"),
        "url path not echoed",
    )?;
    let v = run!(["webhook", "delete"]).map_err(|e| e.1)?;
    check(v["webhook_active"] == json!(false), "webhook deleted")?;
    check(v["pending_updates_dropped"] == json!(false), "pending kept")?;
    step!("webhook_info_set_delete", json!({"calls": api.transport().call_count()}));

    // 11) Analytics from ingested events, compaction, final status:
    //     offset and decided history survive.
    let v = run!(["ingest", "analytics", "--chat-id=-1001"]).map_err(|e| e.1)?;
    let rows = v["chats"].as_array().cloned().unwrap_or_default();
    check(rows.len() == 1, "analytics one chat")?;
    check(
        rows[0]["analytics"]["messages"].as_u64().unwrap_or(0) >= 3,
        "analytics counted ingested messages",
    )?;
    let v = run!(["ingest", "compact"]).map_err(|e| e.1)?;
    check(v["next_offset"] == json!(106), "compact keeps offset")?;
    let v = run!(["ingest", "status"]).map_err(|e| e.1)?;
    check(v["next_offset"] == json!(106), "status offset after compact")?;
    check(v["pending"]["automation_pending"] == json!(0), "queues drained")?;
    check(v["pending"]["scam_pending"] == json!(0), "scam drained")?;
    check(v["pending"]["join_requests_pending"] == json!(0), "joins drained")?;
    let v = run!(["review", "list", "--all"]).map_err(|e| e.1)?;
    check(
        v["automation"].as_array().map(|a| a.len()) == Some(1),
        "decided automation kept for audit",
    )?;
    step!("analytics_compact_status", json!({"next_offset": 106}));

    // 12) Leak scan: token sentinel, webhook secret, wrong presented
    //     value and message text appear in no output, journal,
    //     snapshot or monitor event. The secret may appear only in
    //     the setWebhook API params (its one legitimate destination).
    let state_dir = work_dir.join("telegram-ingest");
    for name in ["journal.jsonl", "snapshot.json"] {
        if let Ok(text) = std::fs::read_to_string(state_dir.join(name)) {
            surfaces.push(text);
        }
    }
    surfaces.push(format!("{:?}", sink.events()));
    let joined = surfaces.join("\n");
    for needle in [
        FAKE_TOKEN_SENTINEL,
        WEBHOOK_SECRET_VALUE,
        WRONG_PRESENTED,
        TEXT_MARKER,
        "guaranteed profit",
    ] {
        check(!joined.contains(needle), "leak scan clean")?;
    }
    let calls = api.transport().calls.lock().unwrap().clone();
    let methods: Vec<&str> = calls.iter().map(|(m, _)| m.as_str()).collect();
    check(
        methods
            == [
                "getUpdates",
                "getUpdates",
                "restrictChatMember",
                "approveChatJoinRequest",
                "getWebhookInfo",
                "setWebhook",
                "deleteWebhook",
            ],
        "exact Bot API call sequence",
    )?;
    for (method, params) in &calls {
        let text = params.to_string();
        check(!text.contains(FAKE_TOKEN_SENTINEL), "token never in API params")?;
        if method != "setWebhook" {
            check(!text.contains(WEBHOOK_SECRET_VALUE), "secret only in setWebhook")?;
        }
    }
    step!(
        "leak_scan",
        json!({"surfaces": surfaces.len(), "monitor_events": sink.events().len()})
    );

    Ok(json!({
        "scenario": "wave15 telegram CLI ingestion mock",
        "transport": "mock",
        "real_telegram_proven": false,
        "steps": steps,
        "bot_api_calls": methods,
        "note": "mock-proven only; real Telegram needs the owner's bot and test \
                 group with the token in the environment",
    }))
}
