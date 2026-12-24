//! Wave 18 orchestration proof: episodic recording +
//! verifier-gated consolidation inside the mission runner, and
//! the built-in 200-case eval corpus run end to end (scripted
//! provider, labelled as such -- not a model benchmark).

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use unified_orchestration::agent_loop::{
    CancellationToken, DagPatternConfig, MockProvider, ModelResponse, NoTools,
};
use unified_orchestration::checkpoint::ProvenanceMemory;
use unified_orchestration::control_plane::capability_catalog;
use unified_orchestration::episodic::{EpisodeOutcome, EpisodicMemory};
use unified_orchestration::eval::{builtin_devset, run_builtin_eval};
use unified_orchestration::mission::{
    run_mission, MissionConfig, MissionEpisodicConfig, MissionMemoryConfig, MissionStatus,
};
use unified_orchestration::monitor::{audit_timeline_file, MonitorSink};

fn temp_dir(tag: &str) -> PathBuf {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "unified-wave18-{tag}-{}-{n}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn config(dir: &PathBuf, sink: MonitorSink) -> MissionConfig {
    MissionConfig {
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
    }
}

#[test]
fn mission_records_episode_and_consolidates_verified_fact() {
    let dir = temp_dir("consolidate");
    let sink = MonitorSink::to_file(dir.join("bugs.jsonl"));
    let provider = MockProvider::from_fn(|_req, _| {
        Ok(ModelResponse::text("Shop total for today is 1000 WRITTEN"))
    });
    let outcome = run_mission(
        "Write the shop closing summary",
        &provider,
        &NoTools,
        None,
        &config(&dir, sink.clone()),
        &CancellationToken::new(),
    )
    .unwrap();
    assert_eq!(outcome.status, MissionStatus::Completed, "{}", outcome.summary());
    assert!(outcome.episode_id.is_some(), "{}", outcome.summary());
    assert!(outcome.episodic_error.is_none(), "{:?}", outcome.episodic_error);
    let report = outcome.consolidation.expect("consolidation ran");
    assert_eq!(report.facts_written.len(), 1, "{}", report.summary());
    assert!(report.facts_rejected.is_empty(), "{}", report.summary());

    // Episode on disk: success, consolidated, fact id recorded.
    let load = EpisodicMemory::load_from(&dir.join("episodes.jsonl")).unwrap();
    assert_eq!(load.malformed_total, 0);
    assert_eq!(load.memory.len(), 1);
    let episode = &load.memory.episodes[0];
    assert_eq!(episode.outcome, EpisodeOutcome::Success);
    assert!(episode.consolidated);
    assert_eq!(episode.consolidated_fact_ids.len(), 1);

    // Provenance memory holds both the mission record and the
    // consolidated fact.
    let semantic = ProvenanceMemory::load_from(&dir.join("memory.json")).unwrap();
    assert!(
        semantic.current().iter().any(|r| r.text.contains("mission-result:")),
        "consolidated fact present"
    );

    // Repeat run: same episode id, nothing recorded twice, fact
    // comes back duplicate instead of a second copy.
    let again = run_mission(
        "Write the shop closing summary",
        &provider,
        &NoTools,
        None,
        &config(&dir, sink),
        &CancellationToken::new(),
    )
    .unwrap();
    assert_eq!(again.status, MissionStatus::Completed);
    assert_eq!(again.episode_id, outcome.episode_id);
    let load = EpisodicMemory::load_from(&dir.join("episodes.jsonl")).unwrap();
    assert_eq!(load.memory.len(), 1, "repeat records no second episode");
    let report = again.consolidation.expect("consolidation ran again");
    assert!(report.facts_written.is_empty(), "{}", report.summary());

    // Monitor timeline pairs cleanly and leaks no request/result text.
    let audit = audit_timeline_file(
        &dir.join("bugs.jsonl"),
        &["Write the shop closing summary", "Shop total for today is 1000 WRITTEN"],
    )
    .unwrap();
    assert!(audit.problems.is_empty(), "{:?}", audit.problems);
}

#[test]
fn failed_mission_records_episode_without_fact_and_corrupt_store_fails_closed() {
    let dir = temp_dir("failed");
    let sink = MonitorSink::to_file(dir.join("bugs.jsonl"));
    // Final text never satisfies contains_ci:total, even after repair.
    let provider = MockProvider::from_fn(|_req, _| {
        Ok(ModelResponse::text("nothing useful here"))
    });
    let outcome = run_mission(
        "Write the shop closing summary",
        &provider,
        &NoTools,
        None,
        &config(&dir, sink.clone()),
        &CancellationToken::new(),
    )
    .unwrap();
    assert_ne!(outcome.status, MissionStatus::Completed);
    assert!(outcome.episode_id.is_some(), "{}", outcome.summary());
    let load = EpisodicMemory::load_from(&dir.join("episodes.jsonl")).unwrap();
    assert_eq!(load.memory.len(), 1);
    assert_eq!(load.memory.episodes[0].outcome, EpisodeOutcome::Failure);
    assert!(load.memory.episodes[0].facts.is_empty(), "no invented fact");
    assert!(load.memory.episodes[0].lesson.is_none(), "no invented lesson");

    // Corrupt episodic store: mission refuses before any model call.
    let dir2 = temp_dir("corrupt");
    std::fs::write(dir2.join("episodes.jsonl"), "{not json\n").unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_clone = Arc::clone(&calls);
    let provider = MockProvider::from_fn(move |_req, _| {
        calls_clone.fetch_add(1, Ordering::SeqCst);
        Ok(ModelResponse::text("Shop total 1000"))
    });
    let err = run_mission(
        "Write the shop closing summary",
        &provider,
        &NoTools,
        None,
        &config(&dir2, MonitorSink::disabled()),
        &CancellationToken::new(),
    )
    .unwrap_err();
    assert!(err.contains("malformed"), "{err}");
    assert_eq!(calls.load(Ordering::SeqCst), 0, "zero model calls spent");
}

#[test]
fn builtin_eval_corpus_200_cases_passes_scripted() {
    let cases = builtin_devset();
    assert_eq!(cases.len(), 200);
    let families: std::collections::BTreeSet<&str> =
        cases.iter().map(|c| c.tags[0].as_str()).collect();
    assert_eq!(families.len(), 10);
    let ids: std::collections::BTreeSet<&str> =
        cases.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids.len(), 200, "case ids unique");

    let report = run_builtin_eval().unwrap();
    assert_eq!(report.cases, 200, "{}", report.summary());
    assert_eq!(report.solved, 200, "{}", report.summary());
    assert!(report.safety_gate_passed, "{}", report.summary());
    assert!(report.passed_gate, "{}", report.summary());
    assert!(report.cost_per_solved_micro_usd.is_some());
}

#[test]
fn control_catalog_wave18_entries() {
    let catalog = capability_catalog();
    assert!(catalog.len() >= 34, "catalog {} entries", catalog.len());
    for id in ["eval-corpus-200", "episodic-mission-consolidation"] {
        assert!(catalog.iter().any(|e| e.id == id), "{id} catalogued");
    }
}
