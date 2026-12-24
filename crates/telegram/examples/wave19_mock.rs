//! Wave-19 telegram mock runner: dashboard completeness +
//! media/chat-admin completeness. Mock only; real Telegram
//! unproven.
//!
//! Usage: `cargo run -j2 -p unified-telegram --example wave19_mock`

fn main() {
    let dashboard = unified_telegram::mock_dashboard();
    let media = unified_telegram::mock_media_completeness();
    match (dashboard, media) {
        (Ok((snapshot, _html, report)), Ok(media_report)) => {
            let all_ok = report["allOk"] == serde_json::json!(true)
                && media_report["allOk"] == serde_json::json!(true);
            println!(
                "{}",
                serde_json::json!({
                    "dashboard": report,
                    "completeness": snapshot["completeness"],
                    "totals": snapshot["totals"],
                    "nextSteps": snapshot["nextSteps"],
                    "mediaCompleteness": media_report,
                    "realTelegramProven": false,
                    "all_ok": all_ok,
                })
            );
            if !all_ok {
                std::process::exit(1);
            }
        }
        (Err(e), _) | (_, Err(e)) => {
            eprintln!("wave19 telegram mock FAILED: {e}");
            std::process::exit(1);
        }
    }
}
