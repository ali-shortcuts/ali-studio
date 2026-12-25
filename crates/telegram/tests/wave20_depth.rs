//! Wave-20 integration: deeper mock/webhook/media-send/dashboard
//! equivalent. Mock-proven only; real Telegram unproven.

#[test]
fn wave20_mock_end_to_end() {
    let report = unified_telegram::run_mock_wave20().unwrap();
    assert_eq!(report["allOk"], serde_json::json!(true));
    assert_eq!(report["mock"], serde_json::json!(true));
    assert_eq!(report["realTelegramProven"], serde_json::json!(false));
    assert_eq!(report["receiverExactlyOnce"], serde_json::json!(true));
    assert_eq!(report["leakFree"], serde_json::json!(true));
}

#[test]
fn wave20_mock_is_deterministic() {
    let a = unified_telegram::run_mock_wave20().unwrap();
    let b = unified_telegram::run_mock_wave20().unwrap();
    assert_eq!(a, b);
}
