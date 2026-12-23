//! Wave-14 Telegram live mock runner.
//!
//! Usage: `cargo run -j1 -p unified-telegram --example wave14_mock_live -- <out-dir>`
//!
//! Runs the deterministic mock end-to-end scenario (polling +
//! webhook ingestion, anti-scam flag, human review, approved
//! automation, scheduled automation, evidence bundle, fault
//! injection, token-leak scan) and writes `report.json`,
//! `evidence-bundle.json` and `evidence-bundle.md` into `<out-dir>`,
//! with the ingestion journal under `<out-dir>/state/`. Mock only:
//! no network, no real token, `real_telegram_proven` stays false.

use std::path::PathBuf;

fn main() {
    let out = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("evidence/wave14-telegram"));
    let state = out.join("state");
    // Fresh journal per run so the evidence is reproducible.
    let _ = std::fs::remove_dir_all(&state);
    if let Err(e) = std::fs::create_dir_all(&out) {
        eprintln!("wave14 mock live: cannot create {}: {e}", out.display());
        std::process::exit(1);
    }
    match unified_telegram::mock_live::run_mock_live(&state) {
        Ok(outcome) => {
            let report = serde_json::to_string_pretty(&outcome.report).unwrap_or_default();
            for (name, text) in [
                ("report.json", report.as_str()),
                ("evidence-bundle.json", outcome.bundle_json.as_str()),
                ("evidence-bundle.md", outcome.bundle_markdown.as_str()),
            ] {
                if let Err(e) = std::fs::write(out.join(name), text) {
                    eprintln!("wave14 mock live: cannot write {name}: {e}");
                    std::process::exit(1);
                }
            }
            println!("wave14 telegram mock live: all steps ok (mock only, real Telegram unproven)");
            println!("report: {}", out.join("report.json").display());
        }
        Err(e) => {
            eprintln!("wave14 telegram mock live FAILED: {e}");
            std::process::exit(1);
        }
    }
}
