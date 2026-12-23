//! Wave-16 depth tests: the full mock scenario over a file journal,
//! plus a second fresh run proving determinism.

use std::path::PathBuf;
use unified_telegram::mock_depth::{run_mock_depth, FAKE_TOKEN_SENTINEL};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "unified-telegram-wave16-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn wave16_depth_mock_end_to_end() {
    let dir = temp_dir("e2e");
    let report = run_mock_depth(&dir.join("state")).expect("mock depth scenario");
    assert_eq!(report["real_telegram_proven"], serde_json::json!(false));
    assert_eq!(report["mode"], serde_json::json!("mock"));
    let steps = report["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 9, "{steps:?}");
    assert!(steps.iter().all(|s| s["ok"] == serde_json::json!(true)));
    assert_eq!(report["stats"]["escalation_proposals"], serde_json::json!(1));
    assert_eq!(
        report["stats"]["automation_suppressed_duplicates"],
        serde_json::json!(1)
    );
    assert!(!report.to_string().contains(FAKE_TOKEN_SENTINEL));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn wave16_depth_mock_is_deterministic() {
    let a = temp_dir("det-a");
    let b = temp_dir("det-b");
    let ra = run_mock_depth(&a.join("state")).expect("first run");
    let rb = run_mock_depth(&b.join("state")).expect("second run");
    assert_eq!(ra["steps"], rb["steps"]);
    assert_eq!(ra["stats"], rb["stats"]);
    let _ = std::fs::remove_dir_all(&a);
    let _ = std::fs::remove_dir_all(&b);
}
