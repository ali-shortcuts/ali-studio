//! Wave-15 Telegram CLI ingestion live mock runner.
//!
//! Usage: `cargo run -j2 -p unified-telegram --example wave15_ingest_cli_mock -- <out-dir>`
//!
//! Runs the deterministic mock scenario through the real CLI command
//! entry point (`telegram ingest|webhook|review ...` over a scripted
//! Bot API transport): polling + webhook exactly-once across
//! restarts, wrong-secret rejection, human review queue decisions,
//! webhook info/set/delete, analytics, compaction and a
//! token/secret/message-text leak scan. Writes `report.json` into
//! `<out-dir>` with the ingestion journal under `<out-dir>/state/`.
//! Mock only: no network, no real token, `real_telegram_proven`
//! stays false.

use std::path::PathBuf;

fn main() {
    let out = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("evidence/wave15-telegram-cli"));
    let state = out.join("state");
    // Fresh journal per run so the evidence is reproducible.
    let _ = std::fs::remove_dir_all(&state);
    if let Err(e) = std::fs::create_dir_all(&out) {
        eprintln!("wave15 ingest cli mock: cannot create {}: {e}", out.display());
        std::process::exit(1);
    }
    match unified_telegram::mock_cli::run_mock_cli(&state) {
        Ok(report) => {
            let text = serde_json::to_string_pretty(&report).unwrap_or_default();
            if let Err(e) = std::fs::write(out.join("report.json"), &text) {
                eprintln!("wave15 ingest cli mock: cannot write report.json: {e}");
                std::process::exit(1);
            }
            println!("wave15 telegram CLI ingestion mock: all steps ok (mock only, real Telegram unproven)");
            println!("report: {}", out.join("report.json").display());
        }
        Err(e) => {
            eprintln!("wave15 telegram CLI ingestion mock FAILED: {e}");
            std::process::exit(1);
        }
    }
}
