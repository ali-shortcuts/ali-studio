//! Wave-15 CLI ingestion surface tests: the full mock scenario
//! through the real command entry point, plus a second run over a
//! fresh journal proving determinism (same steps, same call order).

use std::path::PathBuf;
use unified_telegram::mock_cli::{run_mock_cli, FAKE_TOKEN_SENTINEL};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "unified-telegram-wave15-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn wave15_cli_ingestion_mock_end_to_end() {
    let dir = temp_dir("e2e");
    let report = run_mock_cli(&dir.join("state")).expect("mock cli scenario");
    assert_eq!(report["real_telegram_proven"], serde_json::json!(false));
    assert_eq!(report["transport"], serde_json::json!("mock"));
    let steps = report["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 12, "{steps:?}");
    assert!(steps.iter().all(|s| s["ok"] == serde_json::json!(true)));
    assert!(!report.to_string().contains(FAKE_TOKEN_SENTINEL));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn wave15_cli_ingestion_mock_is_deterministic() {
    let a = temp_dir("det-a");
    let b = temp_dir("det-b");
    let ra = run_mock_cli(&a.join("state")).expect("first run");
    let rb = run_mock_cli(&b.join("state")).expect("second run");
    assert_eq!(ra["steps"], rb["steps"]);
    assert_eq!(ra["bot_api_calls"], rb["bot_api_calls"]);
    let _ = std::fs::remove_dir_all(&a);
    let _ = std::fs::remove_dir_all(&b);
}
