//! Wave 18 live proof (brain/skills/orchestration lane): mission
//! with episodic recording + consolidation over real files, the
//! 200-case builtin eval corpus through the real agent loop
//! (scripted provider), and the control-plane catalog. No
//! external model, no network.
//!
//! Run: `cargo run -p unified-orchestration --example wave18_brain_skills_live`

use unified_orchestration::agent_loop::{
    CancellationToken, DagPatternConfig, MockProvider, ModelResponse, NoTools,
};
use unified_orchestration::control_plane::run_control_command;
use unified_orchestration::episodic::EpisodicMemory;
use unified_orchestration::eval::run_builtin_eval;
use unified_orchestration::mission::{
    run_mission, MissionConfig, MissionEpisodicConfig, MissionMemoryConfig, MissionStatus,
};
use unified_orchestration::monitor::{audit_timeline_file, MonitorSink};

fn main() {
    let dir = std::env::temp_dir().join(format!(
        "unified-wave18-brain-skills-live-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let sink = MonitorSink::to_file(dir.join("bugs.jsonl"));
    let provider = MockProvider::from_fn(|_req, _| {
        Ok(ModelResponse::text("Shop total for today is 1000 WRITTEN"))
    });
    let config = MissionConfig {
        dag: DagPatternConfig {
            max_parallel: 1,
            sleep_backoff: false,
            checkpoint_dir: Some(dir.join("checkpoints")),
            ..Default::default()
        },
        final_criteria: vec!["contains_ci:total".into()],
        memory: Some(MissionMemoryConfig::new(dir.join("memory.json"))),
        episodic: Some(MissionEpisodicConfig::new(dir.join("episodes.jsonl"))),
        bug_monitor: sink,
        ..Default::default()
    };
    let outcome = run_mission(
        "Write the shop closing summary",
        &provider,
        &NoTools,
        None,
        &config,
        &CancellationToken::new(),
    )
    .unwrap();
    assert_eq!(outcome.status, MissionStatus::Completed);
    println!("{}", outcome.summary());
    println!(
        "consolidation: {}",
        outcome.consolidation.as_ref().unwrap().summary()
    );
    let load = EpisodicMemory::load_from(&dir.join("episodes.jsonl")).unwrap();
    println!(
        "episodes on disk: {} (malformed {})",
        load.memory.len(),
        load.malformed_total
    );
    let audit = audit_timeline_file(
        &dir.join("bugs.jsonl"),
        &["Write the shop closing summary", "Shop total for today is 1000 WRITTEN"],
    )
    .unwrap();
    assert!(audit.problems.is_empty(), "{:?}", audit.problems);
    println!(
        "monitor audit clean: {} events, {} operations",
        audit.events, audit.operations_closed
    );

    let report = run_builtin_eval().unwrap();
    println!("builtin eval corpus: {}", report.summary());
    assert_eq!(report.cases, 200);
    assert!(report.passed_gate);

    let control = run_control_command(&["--json".to_string()]);
    assert_eq!(control.exit_code, 0, "{}", control.stderr);
    let value: serde_json::Value = serde_json::from_str(&control.stdout).unwrap();
    println!(
        "control-plane: {} capabilities catalogued",
        value["summary"]["capabilities"]
    );
    println!("wave18_brain_skills_live: mission episodic consolidation + 200-case eval proof passed");
}
