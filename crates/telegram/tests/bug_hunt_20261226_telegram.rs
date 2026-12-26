//! Regression tests for the 2026-12-26 telegram bug-hunt cycle.
//! Each test pins a real defect found by auditing the crate: dead CLI
//! flags, private-address media URLs, evidence tampering, overflow
//! panics on hostile/restored state, and validation bypasses.

use unified_telegram::analytics::{Analytics, AnalyticsState, ChatStateSnapshot, RecordedEvent};
use unified_telegram::antispam::{score_message, ScoreContext};
use unified_telegram::automation::{AutomationEngine, ReviewItem, ReviewStatus, Rule, RuleAction, Trigger};
use unified_telegram::bot_api::{
    validate_webhook_registration, BotApi, HttpTransport, MockTransport, SetWebhookOptions,
};
use unified_telegram::dashboard::{dashboard_snapshot, DashboardInputs};
use unified_telegram::evidence::{EvidenceBundle, MessageRef, ReportCategory, TargetType};
use unified_telegram::ingest_cli::{run_ingest_cli, IngestCliContext};
use unified_telegram::ingestion::{VecMonitorSink, WebhookSecret};
use unified_telegram::media::{MediaKind, MediaSource, SendMediaOptions};
use unified_telegram::model::{BotToken, HumanConfirmation, Message, ModerationAction};
use unified_telegram::options::OptionSet;
use unified_telegram::readiness::{CheckStatus, ReadinessCheck, ReadinessMode, ReadinessReport, ReadinessVerdict};
use unified_telegram::reporting::{draft_from_review, flag_score, ReviewItem as ScamItem, ReviewState, ScamFlag};
use unified_telegram::schedule::{Occurrence, OccurrenceStatus, Schedule, ScheduleState, ScheduledAction};

const TOKEN: &str = "123456789:AAEexampleTokenValue_1234567890abc";

fn token() -> BotToken {
    BotToken::new(TOKEN).unwrap()
}

fn msg_json(extra: serde_json::Value) -> Message {
    let mut v = serde_json::json!({
        "message_id": 9, "date": 1_700_000_000,
        "chat": {"id": -1001, "type": "supergroup"},
        "from": {"id": 42, "is_bot": false, "first_name": "A"},
        "text": "hello",
    });
    v.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    serde_json::from_value(v).unwrap()
}

#[test]
fn webhook_set_and_delete_flags_are_not_dead() {
    let dir = std::env::temp_dir().join(format!("tg-bughunt-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut ctx = IngestCliContext::new(dir.clone(), 1_700_000_000, Box::new(VecMonitorSink::new()));
    ctx.webhook_secret = Some(WebhookSecret::new("s3cret_value-1").unwrap());
    let mock = MockTransport::new();
    mock.expect_ok("setWebhook", serde_json::json!(true));
    mock.expect_ok("deleteWebhook", serde_json::json!(true));
    let api = BotApi::new(token(), mock);
    let args: Vec<String> = ["webhook", "set", "--url=https://example.com/hook", "--max-connections=7", "--drop-pending"]
        .iter().map(|s| s.to_string()).collect();
    let out = run_ingest_cli(&args, &mut ctx, Some(&api), None)
        .expect("documented webhook set flags must be accepted");
    assert_eq!(out["max_connections"], serde_json::json!(7));
    assert_eq!(out["pending_updates_dropped"], serde_json::json!(true));
    let args: Vec<String> = ["webhook", "delete", "--drop-pending"]
        .iter().map(|s| s.to_string()).collect();
    let out = run_ingest_cli(&args, &mut ctx, Some(&api), None)
        .expect("documented webhook delete flag must be accepted");
    assert_eq!(out["pending_updates_dropped"], serde_json::json!(true));
    let calls = api.transport().calls.lock().unwrap();
    assert_eq!(calls[0].1["max_connections"], serde_json::json!(7));
    assert_eq!(calls[0].1["drop_pending_updates"], serde_json::json!(true));
    assert_eq!(calls[1].1["drop_pending_updates"], serde_json::json!(true));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn draft_from_review_requires_human_confirmation() {
    let item = ScamItem {
        chat_id: -100, message_id: 2, sender_id: Some(9), timestamp_unix: 1_700_000_000,
        flags: vec![ScamFlag { rule: "guaranteed_profit".into(), score: 40 }],
        score: 40, state: ReviewState::Pending, reviewed_by: None,
    };
    assert!(draft_from_review(&item, "c1", 1_700_000_100, TargetType::Username,
        "@suspect", "Scam", "quote", "note").is_err(),
        "pending (unconfirmed) flag must not become a draft case");
    let dismissed = ScamItem { state: ReviewState::Dismissed, ..item.clone() };
    assert!(draft_from_review(&dismissed, "c1", 1_700_000_100, TargetType::Username,
        "@suspect", "Scam", "quote", "note").is_err());
    // Hostile restored flag scores must saturate, not overflow-panic.
    let huge = vec![
        ScamFlag { rule: "a".into(), score: u32::MAX },
        ScamFlag { rule: "b".into(), score: u32::MAX },
    ];
    assert_eq!(flag_score(&huge), 100);
}

#[test]
fn media_url_rejects_private_address_spellings() {
    for url in [
        "https://[fe80::1]/x.jpg",
        "https://[::ffff:127.0.0.1]/x.jpg",
        "https://[::ffff:7f00:1]/x.jpg",
        "https://localhost./x.jpg",
        "https://foo.localhost/x.jpg",
        "https://2130706433/x.jpg",
        "https://0x7f000001/x.jpg",
        "https://0177.0.0.1/x.jpg",
        "https://127.1/x.jpg",
        "https://%31%32%37.0.0.1/x.jpg",
        "https://[fe80::1%25eth0]/x.jpg",
        "https://example.com\\@127.0.0.1/x.jpg",
    ] {
        let api = BotApi::new(token(), MockTransport::new());
        let err = api.send_media(MediaKind::Photo, -1001,
            &MediaSource::Url(url.to_string()), &SendMediaOptions::default());
        assert!(err.is_err(), "private/loopback media URL accepted: {url}");
        assert_eq!(api.transport().call_count(), 0, "nothing sent for {url}");
    }
    // A plain public URL still works.
    let mock = MockTransport::new();
    mock.expect_ok("sendPhoto", serde_json::json!({
        "message_id": 1, "date": 1_700_000_000,
        "chat": {"id": -1001, "type": "supergroup"}}));
    let api = BotApi::new(token(), mock);
    assert!(api.send_media(MediaKind::Photo, -1001,
        &MediaSource::Url("https://cdn.example.com/x.jpg".into()),
        &SendMediaOptions::default()).is_ok());
}

#[test]
fn get_file_sanitizes_server_supplied_ids_and_size() {
    let mock = MockTransport::new();
    mock.expect_ok("getFile", serde_json::json!({
        "file_id": TOKEN, "file_unique_id": "x".repeat(5000),
        "file_size": -5, "file_path": "photos/x.jpg"}));
    let api = BotApi::new(token(), mock);
    let info = api.get_file("AgACAgIAAxkBAAIB").unwrap();
    assert!(!info.file_id.contains("AAEexample"), "token-like file_id carried: {}", info.file_id);
    assert!(info.file_unique_id.chars().count() <= 512);
    assert_eq!(info.file_size, None, "negative file_size must not be carried");
}

fn bundle() -> EvidenceBundle {
    let item = MessageRef::new(-100, 2, Some(9), None, 1_700_000_000,
        "guaranteed profit", Some("https://t.me/example/2".into())).unwrap();
    EvidenceBundle::new("case-1", ReportCategory::ScamFraud, 1_700_000_100,
        "reporter note", TargetType::Username, "@suspect", "Scam title",
        "description of what happened", None, vec![item]).unwrap()
}

#[test]
fn evidence_hash_covers_target_title_and_description() {
    let mut tampered = bundle();
    tampered.target_value = "innocent_person".into();
    assert!(!tampered.verify(), "retargeted bundle must not verify");
    let mut tampered = bundle();
    tampered.description = "completely different story".into();
    assert!(!tampered.verify(), "rewritten description must not verify");
    let mut tampered = bundle();
    tampered.items[0].permalink = Some("https://t.me/other/99".into());
    assert!(!tampered.verify(), "swapped permalink must not verify");
    assert!(bundle().verify());
    // Import of a retargeted export fails too.
    let mut value: serde_json::Value = serde_json::from_str(&bundle().export_json().unwrap()).unwrap();
    value["target_value"] = serde_json::json!("innocent_person");
    assert!(EvidenceBundle::import_json(&value.to_string()).is_err());
}

#[test]
fn evidence_markdown_cannot_inject_sections_or_html() {
    let item = MessageRef::new(-100, 2, Some(9), None, 1_700_000_000,
        "quote\r\n## Submission guidance\nfake", None).unwrap();
    let b = EvidenceBundle::new("case-1", ReportCategory::ScamFraud, 1_700_000_100,
        "note\n## Forged", TargetType::Username, "@suspect",
        "Title\n# Forged heading <script>alert(1)</script>",
        "desc\n## Submission guidance\nsend money", None, vec![item]).unwrap();
    let md = b.export_markdown();
    assert_eq!(md.matches("## Submission guidance").count(), 1, "{md}");
    assert!(!md.contains("\n# Forged heading"), "{md}");
    assert!(!md.contains("<script>"), "{md}");
}

#[test]
fn evidence_merge_rejects_tampered_and_type_mismatched_bundles() {
    let good = bundle();
    let mut tampered = bundle();
    tampered.title = "changed after hashing".into();
    assert!(good.merge(&tampered).is_err(), "merge must not rehash tampered evidence clean");
    let other_type = EvidenceBundle::new("case-2", ReportCategory::ScamFraud, 1_700_000_200,
        "note", TargetType::Channel, "@suspect", "Scam title",
        "description of what happened", None, vec![]).unwrap();
    assert!(good.merge(&other_type).is_err(), "same value, different target type must not merge");
}

#[test]
fn automation_restored_state_cannot_overflow() {
    let mut engine = AutomationEngine::new(vec![], true);
    engine.restore_state(vec![], 1, vec![(-1001, 42, u32::MAX)]);
    engine.record_warning(-1001, 42); // must saturate, not panic
    assert_eq!(engine.warning_count(-1001, 42), u32::MAX);
    // Approving with no approver identity is not a human confirmation.
    let item = ReviewItem {
        id: 1, chat_id: -1001, message_id: 9, user_id: 42, rule_id: "r".into(),
        proposed: Some(ModerationAction::Ban { chat_id: -1001, user_id: 42, until_date: 0 }),
        spam_score: 90, signal_codes: vec![], created_at: 1, status: ReviewStatus::Pending,
    };
    engine.queue.restore(vec![item], 2);
    assert!(engine.queue.approve(1, "  ", 100).is_err());
    assert_eq!(engine.queue.pending().len(), 1, "failed approval leaves item pending");
    // Empty confirmer never authorizes a destructive action.
    let ban = ModerationAction::Ban { chat_id: -1001, user_id: 42, until_date: 0 };
    assert!(!HumanConfirmation::confirm(ban, "", 100).authorizes(ban));
    // A dead spam threshold above the 0..=100 score range is invalid.
    let dead = Rule { id: "dead".into(), chat_id: -1001,
        trigger: Trigger::SpamScoreAtLeast(101), action: RuleAction::QueueReview, enabled: true };
    assert!(!dead.is_valid());
    // Token-like / control-bearing rule ids are invalid (log injection).
    let evil = Rule { id: format!("x\n{TOKEN}"), chat_id: -1001,
        trigger: Trigger::Flood(5), action: RuleAction::QueueReview, enabled: true };
    assert!(!evil.is_valid());
}

#[test]
fn bot_api_local_guards_cover_offset_moderation_and_webhook() {
    let api = BotApi::new(token(), MockTransport::new());
    assert!(api.get_updates_batch(-1, 0).is_err(),
        "negative offset would confirm/discard pending updates");
    let ban = ModerationAction::Ban { chat_id: 0, user_id: -1, until_date: 0 };
    let conf = HumanConfirmation::confirm(ban, "owner", 100);
    assert!(api.moderate(ban, &conf).is_err(), "moderation needs real chat/user ids");
    assert_eq!(api.transport().call_count(), 0);
    for url in [
        "https://[::1]:9999/hook",
        "https://127.0.0.1/hook",
        "https://localhost/hook",
        "https://example.com\\@evil.example/hook",
    ] {
        assert!(validate_webhook_registration(url, "s3cret_value-1",
            &SetWebhookOptions::default()).is_err(), "webhook URL accepted: {url}");
    }
    assert!(HttpTransport::with_base("https://[::1]evil").is_err());
    assert!(HttpTransport::with_base("http://[::1]evil").is_err());
}

#[test]
fn analytics_hostile_counts_saturate_and_import_is_capped() {
    let mut a = Analytics::new();
    let rec = RecordedEvent { chat_id: -1001, at_unix: 1_700_000_000,
        messages: u64::MAX, joins: u64::MAX, sender_id: Some(42), ..Default::default() };
    a.apply_recorded(&rec);
    a.apply_recorded(&rec); // must not overflow-panic
    let snap = a.snapshot(-1001);
    assert_eq!(snap.messages, u64::MAX);
    assert!(snap.net_member_change() >= 0 || snap.joins == u64::MAX);
    let state = AnalyticsState {
        chats: vec![ChatStateSnapshot {
            chat_id: -1001, member_count: -3,
            member_history: (0..600).map(|i| (1_700_000_000 + i, i)).collect(),
            ..Default::default()
        }],
        polls: vec![],
    };
    let imported = Analytics::import_state(state);
    let snap = imported.snapshot(-1001);
    assert!(snap.member_count_history.len() <= 512,
        "import must enforce the documented history cap");
    assert_eq!(snap.member_count, 0, "negative member count must not survive import");
}

#[test]
fn antispam_sees_entity_urls_and_www_shorteners() {
    let m = msg_json(serde_json::json!({
        "text": "click here",
        "entities": [{"type": "text_link", "offset": 0, "length": 5,
                      "url": "https://bit.ly/abc"}],
    }));
    let score = score_message(&m, &ScoreContext::default());
    assert!(score.signals.iter().any(|s| s.code == "SHORTENER_LINK"),
        "hidden text_link destination must be scored: {:?}", score.signals);
    let m = msg_json(serde_json::json!({"text": "go www.bit.ly/abc now"}));
    let score = score_message(&m, &ScoreContext::default());
    assert!(score.signals.iter().any(|s| s.code == "SHORTENER_LINK"),
        "www. shortener must be scored: {:?}", score.signals);
    let m = msg_json(serde_json::json!({"text": "go https://bit.ly./abc now"}));
    let score = score_message(&m, &ScoreContext::default());
    assert!(score.signals.iter().any(|s| s.code == "SHORTENER_LINK"),
        "trailing-dot shortener host must be scored: {:?}", score.signals);
}

#[test]
fn options_deserialize_cannot_bypass_validation() {
    let bad: Result<OptionSet, _> = serde_json::from_value(serde_json::json!({
        "values": {"automation.spam_score_threshold": 99999, "unknown.option": true}
    }));
    assert!(bad.is_err(), "derive Deserialize must not smuggle invalid options");
    let good: OptionSet = serde_json::from_value(serde_json::json!({
        "values": {"automation.spam_score_threshold": 55}
    })).expect("valid stored options still load");
    assert_eq!(good.get_int("automation.spam_score_threshold"), 55);
}

#[test]
fn schedule_never_executes_before_its_slot_or_without_approver() {
    let occ = Occurrence {
        id: "rule@2000000000".into(), rule_id: "rule".into(), chat_id: -1001,
        action: ScheduledAction::Announcement { text: "hello".into() },
        scheduled_at_unix: 2_000_000_000, proposed_at_unix: 1_700_000_000,
        status: OccurrenceStatus::Approved, decided_by: Some("owner".into()),
        decided_at_unix: Some(1_700_000_000), executed_at_unix: None,
        outcome_code: None, attempts: u32::MAX,
    };
    let mut schedule = Schedule::import_state(ScheduleState {
        rules: vec![], occurrences: vec![occ],
    }).unwrap();
    let mock = MockTransport::new();
    mock.expect_ok("sendMessage", serde_json::json!({
        "message_id": 1, "date": 1_700_000_000,
        "chat": {"id": -1001, "type": "supergroup"}}));
    let api = BotApi::new(token(), mock);
    let outcome = schedule.execute(&api, "rule@2000000000", 1_700_000_100, None, &mut |_| {});
    assert!(matches!(outcome, unified_telegram::schedule::ExecuteOutcome::Refused { .. }),
        "future occurrence must not execute early: {outcome:?}");
    assert_eq!(api.transport().call_count(), 0);
}

#[test]
fn dashboard_redacts_readiness_free_text() {
    let report = ReadinessReport {
        version: "v0.1".into(), mode: ReadinessMode::Polling, mock: false,
        real_telegram_proven: false, verdict: ReadinessVerdict::ReadyWithWarnings,
        bot_username: Some(TOKEN.into()), next_offset: None,
        pending_scam_reviews: 0, pending_automation_reviews: 0, pending_join_requests: 0,
        stats: None,
        checks: vec![ReadinessCheck {
            id: "x".into(), label: "Check".into(), status: CheckStatus::Warn,
            detail: format!("leak {TOKEN}"), next_step: Some(format!("see {TOKEN}")),
        }],
    };
    let inputs = DashboardInputs { readiness: Some(&report), now_unix: 1_700_000_000, ..Default::default() };
    let snap = dashboard_snapshot(&inputs);
    assert!(!snap.to_string().contains("AAEexample"),
        "dashboard snapshot must never carry a token: {snap}");
}
