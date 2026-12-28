//! Wave 21: spam score wording/coverage, dry-run queue wording,
//! health operation naming/status, evidence readiness wording.

use unified_telegram::automation::{AutomationEngine, Decision, Rule, RuleAction, Trigger};
use unified_telegram::evidence::{EvidenceBundle, MessageRef, ReportCategory, TargetType};
use unified_telegram::ingestion::IngestHealth;
use unified_telegram::model::Message;
use unified_telegram::{
    flag_message, flag_score, score_message, telegram_cli_operation_name, ScoreContext,
    TELEGRAM_CLI_SUBCOMMANDS,
};

fn msg(text: &str) -> Message {
    serde_json::from_value(serde_json::json!({
        "message_id": 9,
        "date": 1_700_000_000,
        "chat": {"id": -1001, "type": "supergroup"},
        "from": {"id": 42, "is_bot": false, "first_name": "A"},
        "text": text,
    }))
    .unwrap()
}

#[test]
fn wave21_spam_score_coverage_and_wording() {
    for text in [
        "Buy followers cheap!",
        "Crypto giveaway, free crypto inside",
        "gu4ranteed pr0fit, double your money",
    ] {
        let score = score_message(&msg(text), &ScoreContext::default());
        assert!(score.value > 0, "{text} scored 0");
        assert!(score.summary_en().contains("flag threshold 40"));
        // The reporting flagger agrees it is scam-shaped.
        assert!(flag_score(&flag_message(text)) > 0, "{text} not flagged");
    }
    let clean = score_message(&msg("see you at the meeting"), &ScoreContext::default());
    assert_eq!(clean.band(), "clean");
    assert!(clean.summary_en().contains("not proof"));
}

#[test]
fn wave21_dry_run_preview_queues_nothing_and_says_so() {
    let rule = Rule {
        id: "keyword-review".into(),
        chat_id: -1001,
        trigger: Trigger::Keyword(vec!["crypto".into()]),
        action: RuleAction::QueueReview,
        enabled: true,
    };
    let engine = AutomationEngine::new(vec![rule], true);
    let message = msg("crypto profit for everyone");

    let (decision, _score) = engine.preview(&message, &ScoreContext::default(), 1_700_000_100);
    assert!(matches!(decision, Decision::WouldQueueForReview { .. }), "{decision:?}");
    assert!(decision.would_queue() && !decision.is_queued());
    assert!(decision.summary_en(true).contains("review list will not show it"));
    // Preview mutated nothing.
    assert_eq!(engine.queue.pending().len(), 0);

    let json = engine.preview_json(&message, &ScoreContext::default(), 1_700_000_100);
    assert_eq!(json["applied"], false);
    assert_eq!(json["queued"], false);
    assert_eq!(json["would_queue"], true);
    assert_eq!(json["review_queue_pending"], 0);
    assert!(json["note"].as_str().unwrap().contains("review list will not show"));
    assert!(json["spam_summary_en"].as_str().unwrap().contains("spam score"));

    // A live evaluate still really queues (ingestion semantics).
    let mut live = engine.clone();
    let (decision, _) = live.evaluate(&message, &ScoreContext::default(), 1_700_000_100);
    assert!(decision.is_queued());
    assert_eq!(live.queue.pending().len(), 1);
    assert!(decision.summary_en(true).contains("queued review item"));
}

#[test]
fn wave21_health_operation_name_and_status_wording() {
    assert_eq!(telegram_cli_operation_name("health"), "telegram_cli_health");
    assert_eq!(telegram_cli_operation_name("scam-review"), "telegram_cli_scam_review");
    assert_eq!(telegram_cli_operation_name("bogus"), "telegram_cli_unknown");
    assert!(TELEGRAM_CLI_SUBCOMMANDS.contains(&"health"));

    let mut health = IngestHealth {
        summary_en: "0 updates processed exactly once, 0 duplicates ignored, offset 0; \
                     0 automation, 0 scam and 0 join item(s) wait for a human."
            .into(),
        ..Default::default()
    };
    assert!(health.status_en().starts_with("ok:"));
    health.pending.scam_pending = 2;
    assert!(health.status_en().starts_with("waiting: 2 item(s)"));
    health.pending.pending_over_24h = 1;
    health.warnings_en.push("1 item waited over 24 hours.".into());
    assert!(health.status_en().starts_with("attention:"));
}

#[test]
fn wave21_evidence_zero_items_is_draft_not_ready() {
    let bundle = EvidenceBundle::new(
        "case-wave21",
        ReportCategory::ScamFraud,
        1_700_000_000,
        "reporter note",
        TargetType::Username,
        "@suspect",
        "Scam account",
        "A detailed description of the fraudulent ask and what happened.",
        None,
        vec![],
    )
    .unwrap();
    let readiness = bundle.readiness_en();
    assert!(readiness.contains("Draft only: 0 evidence items"), "{readiness}");
    assert!(readiness.contains("not evidence"), "{readiness}");
    assert!(readiness.contains("not ready to submit"), "{readiness}");
    let summary = bundle.evidence_summary();
    assert_eq!(summary["evidence_items"], 0);
    assert_eq!(summary["ready_to_submit"], false);
    assert!(bundle.export_markdown().contains("Draft only: 0 evidence items"));

    // With a referenced message the wording flips to ready.
    let item = MessageRef::new(
        -1001,
        9,
        Some(42),
        None,
        1_699_999_000,
        "guaranteed profit, send to wallet",
        Some("https://t.me/example/9".into()),
    )
    .unwrap();
    let ready = EvidenceBundle::new(
        "case-wave21",
        ReportCategory::ScamFraud,
        1_700_000_000,
        "reporter note",
        TargetType::Username,
        "@suspect",
        "Scam account",
        "A detailed description of the fraudulent ask and what happened.",
        None,
        vec![item],
    )
    .unwrap();
    assert!(ready.readiness_en().contains("Ready to submit"), "{}", ready.readiness_en());
    assert_eq!(ready.evidence_summary()["evidence_items"], 1);
}
