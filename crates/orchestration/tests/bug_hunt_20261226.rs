//! Regression tests from the 2026-12-26 bug-hunt cycle
//! (control-plane command/catalog, role templates, mission config).

use unified_orchestration::agent_loop::{CancellationToken, MockProvider, NoTools};
use unified_orchestration::control_plane::{
    capability_catalog, run_control_command, validate_catalog,
};
use unified_orchestration::mission::{
    run_mission, MissionConfig, MissionEpisodicConfig, MissionMemoryConfig,
};
use unified_orchestration::templates::builtin_templates;

fn cmd(args: &[&str]) -> unified_orchestration::control_plane::ControlCommandOutput {
    let owned: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    run_control_command(&owned)
}

#[test]
fn control_help_does_not_mask_unknown_args_and_area_is_not_last_wins() {
    // --help used to return success immediately, silently ignoring
    // every argument after it (fail-open for a typo'd flag).
    assert_eq!(cmd(&["--help", "--bogus"]).exit_code, 2);
    assert_eq!(cmd(&["--json", "--help"]).exit_code, 2);
    assert_eq!(cmd(&["--help"]).exit_code, 0);
    // A repeated --area silently kept the last value.
    assert_eq!(cmd(&["--area", "memory", "--area", "verifier"]).exit_code, 2);
    assert_eq!(cmd(&["--area=memory", "--area=verifier"]).exit_code, 2);
    assert_eq!(cmd(&["--area="]).exit_code, 2);
    assert_eq!(cmd(&["--area", "memory"]).exit_code, 0);
}

#[test]
fn catalog_validation_rejects_malformed_ids_and_unknown_areas() {
    for bad_id in ["-leading", "trailing-", "double--hyphen", ""] {
        let mut catalog = capability_catalog();
        catalog[0].id = bad_id.to_string();
        assert!(
            !validate_catalog(&catalog).is_empty(),
            "id {bad_id:?} must be rejected"
        );
    }
    for bad_area in ["", "no-such-area", "Memory", " memory"] {
        let mut catalog = capability_catalog();
        catalog[0].area = bad_area.to_string();
        assert!(
            !validate_catalog(&catalog).is_empty(),
            "area {bad_area:?} must be rejected"
        );
    }
    // Control characters in a summary would corrupt text output.
    let mut catalog = capability_catalog();
    catalog[0].summary = "line one\nline two".to_string();
    assert!(!validate_catalog(&catalog).is_empty());
}

#[test]
fn template_validation_rejects_punctuation_ids_and_unbounded_text() {
    for bad_id in ["-", "_", "-planner", "planner-", "_planner"] {
        let mut t = builtin_templates()[0].clone();
        t.id = bad_id.to_string();
        assert!(t.validate().is_err(), "id {bad_id:?} must be rejected");
    }
    let mut t = builtin_templates()[0].clone();
    t.title = "Planner\nInjected line".to_string();
    assert!(t.validate().is_err(), "control chars in title");
    let mut t = builtin_templates()[0].clone();
    t.description = "x".repeat(5_000);
    assert!(t.validate().is_err(), "unbounded description");
    let mut t = builtin_templates()[0].clone();
    t.title = "x".repeat(500);
    assert!(t.validate().is_err(), "unbounded title");
}

#[test]
fn mission_rejects_invalid_memory_and_episodic_config_before_any_model_call() {
    // Invalid confidence/category/section used to surface only after
    // the DAG had spent its budget (memory_error on a Completed run,
    // or an episodic_error), contradicting the Err-is-config contract.
    let provider = MockProvider::scripted(vec![]);
    let dir = std::env::temp_dir().join(format!("unified-bughunt-mission-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);

    let mut memory = MissionMemoryConfig::new(dir.join("mem.json"));
    memory.confidence = f32::NAN;
    let config = MissionConfig {
        memory: Some(memory),
        ..Default::default()
    };
    let err = run_mission(
        "write a summary",
        &provider,
        &NoTools,
        None,
        &config,
        &CancellationToken::new(),
    )
    .unwrap_err();
    assert!(err.contains("confidence"), "{err}");

    let mut memory = MissionMemoryConfig::new(dir.join("mem.json"));
    memory.category = "  ".to_string();
    let config = MissionConfig {
        memory: Some(memory),
        ..Default::default()
    };
    assert!(run_mission(
        "write a summary",
        &provider,
        &NoTools,
        None,
        &config,
        &CancellationToken::new(),
    )
    .is_err());

    let mut episodic = MissionEpisodicConfig::new(dir.join("ep.jsonl"));
    episodic.section = String::new();
    let config = MissionConfig {
        episodic: Some(episodic),
        ..Default::default()
    };
    assert!(run_mission(
        "write a summary",
        &provider,
        &NoTools,
        None,
        &config,
        &CancellationToken::new(),
    )
    .is_err());
}
