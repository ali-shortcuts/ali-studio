//! Wave-16 Telegram depth mock runner.
//!
//! Usage: `cargo run -j2 -p unified-telegram --example wave16_depth_mock -- <out-dir>`
//!
//! Deterministic mock scenario over a real file journal: rule
//! validation/explain, warn escalation, duplicate-proposal
//! suppression, analytics trend/rollup, ingestion health/aging,
//! human approval, compact+restart replay and a token/text leak
//! scan. Writes `report.json` into `<out-dir>`, journal under
//! `<out-dir>/state/`. Mock only; `real_telegram_proven` stays false.

use std::path::PathBuf;

fn main() {
    let out = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("evidence/wave16-telegram-depth"));
    let state = out.join("state");
    let _ = std::fs::remove_dir_all(&state);
    if let Err(e) = std::fs::create_dir_all(&out) {
        eprintln!("wave16 depth mock: cannot create {}: {e}", out.display());
        std::process::exit(1);
    }
    match unified_telegram::mock_depth::run_mock_depth(&state) {
        Ok(report) => {
            let text = serde_json::to_string_pretty(&report).unwrap_or_default();
            if let Err(e) = std::fs::write(out.join("report.json"), &text) {
                eprintln!("wave16 depth mock: cannot write report.json: {e}");
                std::process::exit(1);
            }
            println!("wave16 telegram depth mock: all steps ok (mock only, real Telegram unproven)");
            println!("report: {}", out.join("report.json").display());
        }
        Err(e) => {
            eprintln!("wave16 telegram depth mock FAILED: {e}");
            std::process::exit(1);
        }
    }
}
