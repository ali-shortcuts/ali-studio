//! Wave-14 live mock end-to-end tests: the full scenario plus the
//! root-bug regressions it exposed (token redaction parity, reviewer
//! labels journaled raw, token-bearing sends, update_id overflow,
//! flood proposals flooding the human queue).

use std::path::PathBuf;
use unified_telegram::evidence::{redact_tokens, EvidenceBundle, MessageRef, ReportCategory, TargetType};
use unified_telegram::mock_live::{run_mock_live, FAKE_TOKEN_SENTINEL};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "unified-telegram-wave14-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn wave14_mock_live_end_to_end() {
    let dir = temp_dir("e2e");
    let outcome = run_mock_live(&dir.join("state")).expect("mock live scenario");
    let report = &outcome.report;
    assert_eq!(report["real_telegram_proven"], serde_json::json!(false));
    let steps = report["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 10, "{steps:?}");
    assert!(steps.iter().all(|s| s["ok"] == serde_json::json!(true)));
    assert!(!outcome.bundle_json.contains(FAKE_TOKEN_SENTINEL));
    assert!(!outcome.bundle_markdown.contains(FAKE_TOKEN_SENTINEL));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn evidence_redaction_matches_model_thresholds() {
    // 5-digit id + 20-char suffix: model::redact_token_like catches
    // this shape; evidence redaction must not be weaker.
    let short = "12345:AAEexampleTokenValue1";
    assert!(!redact_tokens(&format!("x {short} y")).contains(short));
    let m = MessageRef::new(-1001, 1, Some(9), Some(short.into()), 1_760_000_000,
        &format!("quote {short}"), Some(format!("https://t.me/x/{short}"))).unwrap();
    assert!(!format!("{m:?}").contains(short), "{m:?}");
    let bundle = EvidenceBundle::new(
        "case-1", ReportCategory::Other, 1_760_000_100, "note",
        TargetType::Username, short, "t", "d",
        Some(format!("exact {short}")), vec![m],
    )
    .unwrap();
    assert!(!bundle.export_json().unwrap().contains(short));
    assert!(!bundle.export_markdown().contains(short));
}

#[test]
fn max_update_id_does_not_overflow_offset() {
    use unified_telegram::automation::AutomationEngine;
    use unified_telegram::ingestion::{IngestConfig, IngestSource, Ingestor, MemoryStore, VecMonitorSink};
    use unified_telegram::model::Update;
    let mut ing = Ingestor::open(
        MemoryStore::new(),
        AutomationEngine::new(vec![], true),
        IngestConfig::default(),
        Box::new(VecMonitorSink::new()),
    )
    .unwrap();
    let update: Update = serde_json::from_value(serde_json::json!({
        "update_id": i64::MAX,
        "message": {"message_id": 1, "date": 1_760_000_000,
            "chat": {"id": -1001, "type": "supergroup"},
            "from": {"id": 42, "is_bot": false, "first_name": "M"},
            "text": "hello", "entities": []}
    }))
    .unwrap();
    let outcome = ing.ingest(&update, IngestSource::Polling, 1_760_000_000).unwrap();
    assert_eq!(outcome.next_offset, i64::MAX);
    assert!(ing.ingest(&update, IngestSource::Replay, 1_760_000_000).unwrap().duplicate);
}
