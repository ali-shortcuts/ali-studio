//! Wave-11 Telegram ingestion mock proof.
//!
//! A local mock Bot API server (loopback HTTP) feeds scripted updates
//! through the real `HttpTransport` long-polling path; the ingestor is
//! then dropped, reopened from its file journal, polled again and fed
//! webhook replays. `run.sh` runs this binary twice against the same
//! journal directory: the second run must be a no-op (exactly-once).
//!
//! Fake token/secret come from the environment (the production route);
//! neither is ever printed, journaled or monitored. No real Telegram.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use unified_telegram::automation::{AutomationEngine, Rule, RuleAction, Trigger};
use unified_telegram::ingestion::{
    FileStore, IngestConfig, Ingestor, VecMonitorSink, WebhookReceiver,
};
use unified_telegram::{BotApi, BotToken, HttpTransport};

const CHAT: i64 = -1001;
const NOW: i64 = 1_760_000_000;

fn scripted_updates() -> Vec<Value> {
    // Persian guaranteed-profit phrase as data (unicode escapes keep
    // this source English-only; the content itself is message data).
    let fa_scam = "\u{633}\u{648}\u{62f} \u{62a}\u{636}\u{645}\u{6cc}\u{646}\u{6cc}";
    vec![
        json!({"update_id": 101, "message": {"message_id": 10, "date": NOW,
            "chat": {"id": CHAT, "type": "supergroup", "title": "Own group"},
            "from": {"id": 42, "is_bot": false, "first_name": "Member"},
            "text": "hello everyone, meeting at ten", "entities": []}}),
        json!({"update_id": 102, "message": {"message_id": 11, "date": NOW + 10,
            "chat": {"id": CHAT, "type": "supergroup", "title": "Own group"},
            "new_chat_members": [{"id": 50, "is_bot": false, "first_name": "New"}]}}),
        json!({"update_id": 103, "message": {"message_id": 12, "date": NOW + 20,
            "chat": {"id": CHAT, "type": "supergroup", "title": "Own group"},
            "from": {"id": 50, "is_bot": false, "first_name": "New"},
            "text": "win now https://bit.ly/a https://bit.ly/b https://bit.ly/c",
            "entities": []}}),
        json!({"update_id": 104, "message": {"message_id": 13, "date": NOW + 30,
            "chat": {"id": CHAT, "type": "supergroup", "title": "Own group"},
            "from": {"id": 99, "is_bot": false, "first_name": "Suspect"},
            "text": format!("{fa_scam} guaranteed profit, double your money, send to wallet https://bit.ly/x"),
            "entities": []}}),
        json!({"update_id": 105, "chat_join_request": {
            "chat": {"id": CHAT, "type": "supergroup", "title": "Own group"},
            "from": {"id": 60, "is_bot": false, "first_name": "Ask"}, "date": NOW + 40}}),
    ]
}

fn webhook_update() -> Value {
    json!({"update_id": 107, "message": {"message_id": 14, "date": NOW + 50,
        "chat": {"id": CHAT, "type": "supergroup", "title": "Own group"},
        "from": {"id": 42, "is_bot": false, "first_name": "Member"},
        "text": "webhook hello", "entities": []}})
}

/// Mock Bot API: `getMe` + `getUpdates` with real offset semantics
/// (returns scripted updates with id >= offset). Records offsets seen;
/// never logs the request path (it carries the token).
fn spawn_mock() -> (u16, Arc<Mutex<Vec<i64>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let offsets = Arc::new(Mutex::new(Vec::new()));
    let seen = offsets.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { break };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request_line = String::new();
            if reader.read_line(&mut request_line).is_err() {
                continue;
            }
            let method = request_line
                .split_whitespace()
                .nth(1)
                .unwrap_or("")
                .rsplit('/')
                .next()
                .unwrap_or("")
                .to_string();
            let mut content_length = 0usize;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() || line == "\r\n" || line.is_empty() {
                    break;
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    content_length = v.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0u8; content_length];
            let _ = reader.read_exact(&mut body);
            let params: Value = serde_json::from_slice(&body).unwrap_or(json!({}));
            let result = match method.as_str() {
                "getMe" => json!({"id": 777, "is_bot": true, "first_name": "Guard",
                                  "username": "guard_bot"}),
                "getUpdates" => {
                    let offset = params["offset"].as_i64().unwrap_or(0);
                    seen.lock().unwrap().push(offset);
                    Value::Array(
                        scripted_updates()
                            .into_iter()
                            .filter(|u| u["update_id"].as_i64().unwrap_or(0) >= offset)
                            .collect(),
                    )
                }
                _ => Value::Null,
            };
            let payload = json!({"ok": true, "result": result}).to_string();
            let mut stream = stream;
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                payload.len(),
                payload
            );
        }
    });
    (port, offsets)
}

fn engine() -> AutomationEngine {
    AutomationEngine::new(
        vec![Rule {
            id: "spam-review".to_string(),
            chat_id: CHAT,
            trigger: Trigger::SpamScoreAtLeast(40),
            action: RuleAction::QueueReview,
            enabled: true,
        }],
        true, // dry-run: proposals only, nothing executed
    )
}

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let out = root.join("out");
    let state = out.join("state");
    std::fs::create_dir_all(&out).unwrap();
    let repeat_run = state.join("journal.jsonl").exists();

    let token = BotToken::from_env().expect("fake token via env route (run.sh sets it)");
    let receiver = WebhookReceiver::from_env().expect("fake webhook secret via env route");
    let secret = receiver.secret().expose_for_set_webhook().to_string();

    let (port, offsets) = spawn_mock();
    let api = BotApi::new(
        token,
        HttpTransport::with_base(format!("http://127.0.0.1:{port}")).unwrap(),
    );
    let me = api.get_me().unwrap();
    assert_eq!(me.id, 777);
    println!("PASS mock Bot API getMe id=777 (token from env, never printed)");

    let sink = VecMonitorSink::new();
    let mut checks: Vec<String> = Vec::new();
    let mut check = |name: &str, ok: bool| {
        assert!(ok, "CHECK FAILED: {name}");
        checks.push(name.to_string());
        println!("PASS {name}");
    };

    // Phase 1: long polling from the persisted offset.
    let mut ing = Ingestor::open(
        FileStore::open(&state).unwrap(),
        engine(),
        IngestConfig::default(),
        Box::new(sink.clone()),
    )
    .unwrap();
    let start_offset = ing.next_offset();
    let round = ing.poll_once(&api, NOW).unwrap();
    let outcomes_json = serde_json::to_value(&round.outcomes).unwrap();
    if repeat_run {
        check("repeat run: poll from persisted offset receives nothing", round.received == 0);
        check("repeat run: offset unchanged", ing.next_offset() == 108);
    } else {
        check("poll received 5 scripted updates", round.received == 5 && round.processed == 5);
        check("offset advanced to 106", ing.next_offset() == 106);
        let spam = &round.outcomes[2];
        check(
            "spam update queued for automation review only",
            spam.automation_review_id.is_some() && !spam.scam_flagged,
        );
        let scam = &round.outcomes[3];
        check(
            "scam update flagged to scam + automation review queues",
            scam.scam_flagged && scam.automation_review_id.is_some(),
        );
        check("join counted", round.outcomes[1].joins == 1);
        check("join request queued for human", round.outcomes[4].join_request_queued);
    }
    drop(ing);

    // Phase 2: restart from journal, poll again, webhook replays.
    let mut ing = Ingestor::open(
        FileStore::open(&state).unwrap(),
        engine(),
        IngestConfig::default(),
        Box::new(sink.clone()),
    )
    .unwrap();
    let round2 = ing.poll_once(&api, NOW).unwrap();
    check("after restart poll receives nothing new", round2.received == 0);

    let scam_body = serde_json::to_vec(&scripted_updates()[3]).unwrap();
    let rejected = ing.handle_webhook(&receiver, Some("wrong-secret"), &scam_body, NOW);
    check(
        "webhook wrong secret rejected (401)",
        rejected.as_ref().unwrap_err().webhook_http_status() == 401,
    );
    let dup = ing
        .handle_webhook(&receiver, Some(&secret), &scam_body, NOW)
        .unwrap();
    check("webhook replay of scam update deduped", dup.duplicate && !dup.scam_flagged);

    let wh_body = serde_json::to_vec(&webhook_update()).unwrap();
    let wh = ing
        .handle_webhook(&receiver, Some(&secret), &wh_body, NOW)
        .unwrap();
    if repeat_run {
        check("repeat run: webhook update deduped", wh.duplicate);
    } else {
        check("webhook new update processed, offset 108", !wh.duplicate && ing.next_offset() == 108);
    }

    // Reality, after everything: exactly-once queues and analytics.
    let snap = ing.analytics().snapshot(CHAT);
    check("analytics messages == 4 exactly once", snap.messages == 4);
    check("analytics joins == 1, join_requests == 1", snap.joins == 1 && snap.join_requests == 1);
    check("scam review queue pending == 1", ing.scam_queue().pending().len() == 1);
    check("automation review queue pending == 2", ing.engine().queue.pending().len() == 2);
    check("join requests pending == 1", ing.pending_join_requests().len() == 1);
    check("stats processed == 6 exactly once", ing.stats().processed == 6);

    // Monitor-cycle: monitor events vs reality.
    let events = sink.events();
    let count = |op: &str| events.iter().filter(|e| e.operation == op).count();
    let expected_processed = if repeat_run { 0 } else { 6 };
    check(
        "monitor ingest_update count matches processed updates",
        count("telegram_ingest_update") == expected_processed,
    );
    check(
        "monitor duplicate + webhook-rejected events present",
        count("telegram_ingest_duplicate") >= 1 && count("telegram_webhook_rejected") == 1,
    );
    if !repeat_run {
        check(
            "monitor scam-flag and join-request particles present",
            count("telegram_scam_flag_raised") == 1
                && count("telegram_join_request_queued") == 1,
        );
    }
    let monitor_json: Vec<Value> = events
        .iter()
        .map(|e| {
            json!({
                "operation": e.operation,
                "outcome": e.outcome.map(|o| o.as_str()),
                "details": e.details(),
            })
        })
        .collect();
    let monitor_text = serde_json::to_string(&monitor_json).unwrap();
    let journal = std::fs::read_to_string(state.join("journal.jsonl")).unwrap();
    for (label, text) in [("monitor", &monitor_text), ("journal", &journal)] {
        check(
            &format!("{label} carries no token, secret or message text"),
            !text.contains("AAEexample")
                && !text.contains(&secret)
                && !text.contains("guaranteed profit")
                && !text.contains("hello everyone"),
        );
    }

    let evidence = json!({
        "run": if repeat_run { "repeat" } else { "first" },
        "real_telegram_proven": false,
        "start_offset": start_offset,
        "final_offset": ing.next_offset(),
        "mock_getupdates_offsets_seen": *offsets.lock().unwrap(),
        "poll_outcomes": outcomes_json,
        "stats": serde_json::to_value(ing.stats()).unwrap(),
        "analytics": serde_json::to_value(&snap).unwrap(),
        "scam_review_pending": serde_json::to_value(ing.scam_queue().pending()).unwrap(),
        "automation_review_pending": serde_json::to_value(ing.engine().queue.pending()).unwrap(),
        "join_requests_pending": ing.pending_join_requests(),
        "monitor_operation_counts": {
            "telegram_ingest_update": count("telegram_ingest_update"),
            "telegram_ingest_duplicate": count("telegram_ingest_duplicate"),
            "telegram_webhook_rejected": count("telegram_webhook_rejected"),
            "telegram_scam_flag_raised": count("telegram_scam_flag_raised"),
            "telegram_join_request_queued": count("telegram_join_request_queued"),
        },
        "checks_passed": checks,
    });
    let evidence_name = if repeat_run { "evidence-repeat.json" } else { "evidence.json" };
    std::fs::write(
        out.join(evidence_name),
        serde_json::to_string_pretty(&evidence).unwrap(),
    )
    .unwrap();
    if !repeat_run {
        std::fs::write(
            out.join("monitor-events.json"),
            serde_json::to_string_pretty(&monitor_json).unwrap(),
        )
        .unwrap();
    }
    println!(
        "ALL PASS wave11-telegram {} run: offset={} processed={} scam_pending={} automation_pending={}",
        if repeat_run { "repeat" } else { "first" },
        ing.next_offset(),
        ing.stats().processed,
        ing.scam_queue().pending().len(),
        ing.engine().queue.pending().len()
    );
}
