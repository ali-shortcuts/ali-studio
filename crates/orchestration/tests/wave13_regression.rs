//! Wave 13 adversarial regression tests (orchestration). Written
//! against correct behaviour before the fixes; see
//! docs/gateway-orchestration-wave13.md.

use unified_orchestration::checkpoint::Checkpoint;
use unified_orchestration::episodic::EpisodicMemory;
use unified_orchestration::templates::{builtin_templates, validate_templates};
use unified_orchestration::{Dag, TaskStatus};

#[test]
fn dag_terminal_states_are_exactly_once() {
    let mut dag = Dag::default();
    dag.add("a", "A", vec![]).unwrap();
    dag.add("b", "B", vec![]).unwrap();
    dag.fail("a", "boom");
    // A late completion must not resurrect a failed task (dependents
    // were already blocked on the failure).
    dag.complete("a", "late success");
    assert_eq!(dag.tasks["a"].status, TaskStatus::Failed);
    dag.complete("b", "done");
    // A late failure must not flip a completed task either.
    dag.fail("b", "late failure");
    assert_eq!(dag.tasks["b"].status, TaskStatus::Done);
    assert_eq!(dag.tasks["b"].result.as_deref(), Some("done"));
}

#[test]
fn episodic_load_malformed_report_is_bounded() {
    let content = "not json\n".repeat(300_000);
    let load = EpisodicMemory::from_jsonl(&content);
    assert!(
        load.malformed_lines.len() <= 1024,
        "malformed report grew to {} entries",
        load.malformed_lines.len()
    );
    assert_eq!(load.malformed_total, 300_000);
}

#[test]
fn template_catalog_is_bounded() {
    let base = builtin_templates()[0].clone();
    let mut many = Vec::new();
    for i in 0..5000 {
        let mut t = base.clone();
        t.id = format!("tpl-{i}");
        many.push(t);
    }
    assert!(validate_templates(&many).is_err(), "unbounded catalog accepted");
}

#[test]
fn checkpoint_load_rejects_oversized_file_before_parsing() {
    let dir = std::env::temp_dir().join(format!("wave13-cp-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("checkpoint.json");
    // 20 MiB of whitespace: over the load cap, must fail on size
    // (bounded memory), not after reading it all into a String.
    std::fs::write(&path, " ".repeat(20 * 1024 * 1024)).unwrap();
    let err = Checkpoint::load_from(&path).unwrap_err();
    assert!(err.contains("too large"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}
