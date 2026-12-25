//! Wave-20 telegram mock runner: webhook lifecycle, media album,
//! sanitized getFile, dashboard webhook/schedule/reporting sections.
//! Mock only; real Telegram unproven.
//!
//! Usage: `cargo run -j2 -p unified-telegram --example wave20_mock`

fn main() {
    match unified_telegram::run_mock_wave20() {
        Ok(report) => {
            println!("{report}");
            if report["allOk"] != serde_json::json!(true) {
                std::process::exit(1);
            }
        }
        Err(e) => {
            eprintln!("wave20 telegram mock FAILED: {e}");
            std::process::exit(1);
        }
    }
}
