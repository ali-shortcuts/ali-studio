//! Multi-round-20: code-tutorial + finance + health
//! end-to-end on caller data (synthetic, no weights).

use ali_studio::code_tutorial::*;
use ali_studio::finance::*;
use ali_studio::health::*;
use std::path::PathBuf;

fn dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("ali-studio-mr20-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn code_finance_health_end_to_end() {
    let d = dir();
    let r = run_code_tutorial(&CodeTutorialRequest {
        action: "full".into(),
        output: d.join("code.mp4").display().to_string(),
        title: "main.rs".into(),
        language: "rust".into(),
        code: "fn main() {\n    let name = \"Ali Studio\";\n    // greet\n    println!(\"سلام {name} {}\", 42);\n}".into(),
        terminal: vec![
            TerminalLine { text: "cargo run".into(), kind: "command".into(), delay_ms: 0 },
            TerminalLine { text: "سلام Ali Studio".into(), kind: "success".into(), delay_ms: 0 },
        ],
        highlight_lines: vec![4],
        width: 640, height: 360, fps: 15, duration_ms: 6000,
        ..Default::default()
    }).unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.lines, 5);
    assert_eq!(r.terminal_lines, 2);

    let r = run_finance(&FinanceRequest {
        action: "full".into(),
        output: d.join("finance.mp4").display().to_string(),
        title: "پرتفوی من".into(),
        assets: vec![
            FinanceAsset {
                symbol: "ALI".into(), name: "نمونه".into(),
                points: vec![100.0, 104.0, 102.0, 110.0, 118.0],
                value: 5900.0, currency: "USD".into(),
            },
            FinanceAsset {
                symbol: "STD".into(), name: String::new(),
                points: vec![50.0, 48.0, 52.0, 55.0],
                value: 2200.0, currency: "USD".into(),
            },
        ],
        width: 640, height: 360, fps: 15, duration_ms: 6000,
        fa_digits: true,
        ..Default::default()
    }).unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.assets, 2);
    assert!((r.total_value - 8100.0).abs() < 1e-9);

    let r = run_health(&HealthRequest {
        action: "full".into(),
        output: d.join("health.mp4").display().to_string(),
        title: "هفته من".into(),
        metrics: vec![
            HealthMetric {
                name: "گام".into(), unit: "steps".into(),
                points: vec![5200.0, 6100.0, 4800.0, 7200.0, 8000.0, 6600.0, 9100.0],
                goal: 8000.0,
            },
            HealthMetric {
                name: "خواب".into(), unit: "h".into(),
                points: vec![6.0, 7.0, 6.0, 8.0, 7.0, 8.0, 7.0],
                goal: 8.0,
            },
        ],
        meditation_s: 300,
        bell_every_s: 60,
        cycles: 2,
        width: 640, height: 360, fps: 15, duration_ms: 9000,
        fa_digits: true,
        ..Default::default()
    }).unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.metrics, 2);
    assert_eq!(r.cycles, 2);
}
