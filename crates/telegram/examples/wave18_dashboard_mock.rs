//! Wave-18 telegram dashboard + media-send mock runner.
//!
//! Usage: `cargo run -j2 -p unified-telegram --example wave18_dashboard_mock`
//! Prints the mock report JSON. Mock only; real Telegram unproven.

fn main() {
    match unified_telegram::mock_dashboard() {
        Ok((_snapshot, _html, report)) => {
            println!("{}", serde_json::to_string_pretty(&report).unwrap_or_default());
            if report["allOk"] != serde_json::json!(true) {
                std::process::exit(1);
            }
        }
        Err(e) => {
            eprintln!("wave18 dashboard mock FAILED: {e}");
            std::process::exit(1);
        }
    }
}
