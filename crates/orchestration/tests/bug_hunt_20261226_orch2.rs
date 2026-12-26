//! Regression tests from the 2026-12-26 bug-hunt cycle
//! (orchestration checkpoint event log + resume).

use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use unified_orchestration::checkpoint::{remaining, resume_dag, EventLog};
use unified_orchestration::{Dag, TaskStatus};

fn temp_dir(tag: &str) -> PathBuf {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "unified-orch-bughunt2-{tag}-{}-{n}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn append_after_torn_final_line_does_not_corrupt_log() {
    // Crash mid-append leaves a torn final line (no newline). The
    // next append used to glue its JSON onto the torn bytes, making
    // the whole log unreadable ("corrupt line") forever.
    let dir = temp_dir("torn-append");
    let log = EventLog::new(dir.join("events.jsonl"));
    log.append("task_started", Some("a"), "attempt 1").unwrap();
    {
        let mut f = std::fs::OpenOptions::new().append(true).open(&log.path).unwrap();
        write!(f, "{{\"ts_ms\":1,\"kind\":\"task_do").unwrap();
    }
    log.append("task_done", Some("a"), "ok").unwrap();
    let events = log.read_all().unwrap();
    assert_eq!(events.len(), 2, "{events:?}");
    assert_eq!(events[0].kind, "task_started");
    assert_eq!(events[1].kind, "task_done");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn append_after_valid_line_without_trailing_newline_keeps_both() {
    let dir = temp_dir("no-newline");
    let log = EventLog::new(dir.join("events.jsonl"));
    std::fs::write(
        &log.path,
        "{\"ts_ms\":1,\"kind\":\"first\",\"detail\":\"x\"}",
    )
    .unwrap();
    log.append("second", None, "y").unwrap();
    let events = log.read_all().unwrap();
    assert_eq!(events.len(), 2, "{events:?}");
    assert_eq!(events[0].kind, "first");
    assert_eq!(events[1].kind, "second");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn compact_can_recover_oversized_log() {
    // read_all refuses logs over the cap and tells the caller to
    // compact, but compact itself went through read_all, so an
    // oversized log could never be compacted: a dead end.
    let dir = temp_dir("oversized");
    let log = EventLog::new(dir.join("events.jsonl"));
    let detail = "x".repeat(1024 * 1024);
    let mut text = String::new();
    for i in 0..70 {
        text.push_str(&format!(
            "{{\"ts_ms\":{i},\"kind\":\"k{i}\",\"detail\":\"{detail}\"}}\n"
        ));
    }
    std::fs::write(&log.path, text).unwrap();
    assert!(log.read_all().is_err(), "over the 64 MiB cap");
    let pruned = log.compact(2).unwrap();
    assert_eq!(pruned, 68);
    let events = log.read_all().unwrap();
    assert_eq!(events.len(), 3, "marker + newest 2");
    assert_eq!(events[0].kind, "log_compacted");
    assert_eq!(events[1].kind, "k68");
    assert_eq!(events[2].kind, "k69");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn resume_covers_tasks_missing_from_order_and_dedups_order() {
    // A hand-built DAG whose `order` forgot a task (Checkpoint::
    // from_parts explicitly preserves such tasks): resume used to
    // leave it Running forever and `remaining` hid it entirely.
    // Duplicate ids in `order` were reported twice (requeued AND
    // pending).
    let mut dag = Dag::default();
    dag.add("a", "first", vec![]).unwrap();
    dag.add("b", "second", vec!["a".into()]).unwrap();
    dag.add("c", "third", vec![]).unwrap();
    dag.tasks.get_mut("a").unwrap().status = TaskStatus::Running;
    dag.tasks.get_mut("b").unwrap().status = TaskStatus::Running;
    dag.order = vec!["a".into(), "a".into(), "c".into()]; // b forgotten, a duplicated
    let report = resume_dag(&mut dag);
    assert_eq!(dag.tasks["b"].status, TaskStatus::Pending, "b requeued");
    assert_eq!(report.requeued, vec!["a", "b"]);
    assert_eq!(report.pending, vec!["c"]);
    assert_eq!(remaining(&dag), vec!["a", "c", "b"]);
}

use unified_orchestration::checkpoint::ProvenanceMemory;
use unified_orchestration::episodic::{
    consolidate, CandidateFact, ConsolidationPolicy, ContradictionVerifier, Episode,
    EpisodeOutcome, EpisodicMemory, RecallScope, RecallWeights,
};
use unified_orchestration::vector_memory::{
    EmbeddingNamespace, HybridWeights, RecallQuery, VectorEntry, VectorStore, VectorStoreConfig,
};

fn ns() -> EmbeddingNamespace {
    EmbeddingNamespace::new("m", 2, "mean", "none").unwrap()
}

#[test]
fn vector_byte_cap_counts_source_and_namespace() {
    // est_bytes ignored `source` (and the per-entry namespace
    // strings), so a huge source sailed under a tiny byte cap.
    let config = VectorStoreConfig { max_entries: 10, max_dim: 8, max_bytes: 1_000 };
    let mut store = VectorStore::with_config(ns(), config).unwrap();
    let entry = VectorEntry {
        record_id: "r".into(),
        chunk_index: 0,
        namespace: ns(),
        text: "x".into(),
        source: "s".repeat(100_000),
        ts_ms: 0,
        vector: vec![1.0, 0.0],
    };
    assert!(store.upsert(entry).is_err(), "huge source must hit the byte cap");
    assert_eq!(store.len(), 0);
}

#[test]
fn hybrid_weights_do_not_overflow_to_zero() {
    // 1e308 + 1e308 = inf, and each weight / inf = 0: ranking
    // silently collapsed to all-zero scores.
    let mut store = VectorStore::with_config(ns(), VectorStoreConfig::default()).unwrap();
    store
        .upsert(VectorEntry {
            record_id: "r".into(),
            chunk_index: 0,
            namespace: ns(),
            text: "hello world".into(),
            source: "s".into(),
            ts_ms: 1_000,
            vector: vec![1.0, 0.0],
        })
        .unwrap();
    let report = store
        .recall(&RecallQuery {
            vector: Some(vec![1.0, 0.0]),
            text: "hello".into(),
            k: 5,
            weights: HybridWeights { vector: 1e308, keyword: 1e308, recency: 0.0 },
            recency_half_life_ms: 1_000_000,
            now_ms: 1_000,
            min_score: 0.1,
            filters: Default::default(),
            max_per_record: None,
        })
        .unwrap();
    assert_eq!(report.hits.len(), 1, "min_score must not filter a perfect hit");
    assert!(report.hits[0].score.fused > 0.4, "{:?}", report.hits[0].score);
}

#[test]
fn vector_loads_are_size_bounded() {
    // load_jsonl/load_binary read the whole file unbounded before
    // any cap check, unlike the episodic loader.
    let dir = temp_dir("vector-load-cap");
    let config = VectorStoreConfig { max_entries: 10, max_dim: 8, max_bytes: 1_000 };
    let junk = vec![b'x'; 20 * 1024 * 1024];
    let jsonl = dir.join("vectors.jsonl");
    std::fs::write(&jsonl, &junk).unwrap();
    let err = match VectorStore::load_jsonl(&jsonl, ns(), config.clone()) { Ok(_) => panic!("oversized jsonl loaded"), Err(e) => e };
    assert!(err.contains("too large"), "{err}");
    let bin = dir.join("vectors.uvec");
    std::fs::write(&bin, &junk).unwrap();
    let err = match VectorStore::load_binary(&bin, ns(), config) { Ok(_) => panic!("oversized binary loaded"), Err(e) => e };
    assert!(err.contains("too large"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn episode_fact_text_is_capped_and_save_never_writes_unloadable_file() {
    let mut mem = EpisodicMemory::new();
    let mut ep = Episode::new("e1", 0, "sec", "goal", EpisodeOutcome::Failure);
    ep.facts.push(CandidateFact::new("k", &"x".repeat(100_000)));
    assert!(mem.add(ep).is_err(), "uncapped fact text accepted");

    // Even hand-built episodes bypassing add(): save_to must refuse
    // to write a file load_from would reject as too large, and must
    // leave any previous good file untouched.
    let dir = temp_dir("episodic-save-cap");
    let path = dir.join("episodes.jsonl");
    std::fs::write(&path, "previous-good").unwrap();
    let mut big = EpisodicMemory::new();
    for i in 0..40 {
        let mut ep = Episode::new(&format!("e{i}"), 0, "sec", "goal", EpisodeOutcome::Success);
        ep.lesson = Some("y".repeat(8_000));
        ep.facts.push(CandidateFact::new("k", &"z".repeat(900_000)));
        big.episodes.push(ep);
    }
    assert!(big.save_to(&path).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "previous-good");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn recall_stopword_only_query_returns_nothing() {
    // "the and" tokenizes to nothing and used to behave like an
    // empty query, injecting unrelated lessons.
    let mut mem = EpisodicMemory::new();
    mem.add(
        Episode::new("e1", 1_000, "sec", "fix the parser", EpisodeOutcome::Failure)
            .with_lesson("check bounds"),
    )
    .unwrap();
    let hits = mem.recall("the and", &RecallScope::All, 2_000, 5, RecallWeights::default());
    assert!(hits.is_empty(), "{hits:?}");
    assert!(mem.lessons_for("the and", "sec", 2_000, 5, 500).is_empty());
    // A truly empty query still ranks by recency/importance.
    assert_eq!(
        mem.recall("", &RecallScope::All, 2_000, 5, RecallWeights::default()).len(),
        1
    );
    // Huge finite weights must not overflow the normalisation.
    let hits = mem.recall(
        "parser",
        &RecallScope::All,
        2_000,
        5,
        RecallWeights { relevance: 1e308, recency: 1e308, importance: 0.0, recency_half_life_ms: 1_000_000 },
    );
    assert_eq!(hits.len(), 1);
    assert!(hits[0].score > 0.2, "{}", hits[0].score);
}

#[test]
fn consolidate_revalidates_episodes() {
    // Documented "validated again at consolidation" never happened:
    // a hand-built/deserialized episode with confidence 5.0 (or an
    // empty key/text) reached provenance memory.
    let mut episodic = EpisodicMemory::new();
    let mut ep = Episode::new("e1", 0, "sec", "goal", EpisodeOutcome::Success);
    ep.facts.push(CandidateFact::new("", "").with_confidence(0.9));
    episodic.episodes.push(ep); // bypass add(), like deserialize
    let mut semantic = ProvenanceMemory::new();
    let report = consolidate(
        &mut episodic,
        &mut semantic,
        &ContradictionVerifier,
        &ConsolidationPolicy::default(),
        1_000,
    );
    assert!(report.facts_written.is_empty(), "{report:?}");
    assert_eq!(report.facts_rejected.len(), 1, "{report:?}");
    assert!(semantic.records.is_empty());
    assert!(!episodic.episodes[0].consolidated);
}
