//! Wave 21: brain predict hang root cause + fix.
//!
//! Root cause (measured): first predict on a fresh data dir
//! trained the full curriculum inline - 37,740 examples over
//! cumulative stages = ~305k example-passes at ~0.71 ms/pass
//! (BTreeSet touched-set + string label scans + strided loops,
//! shipped at opt-level=1), i.e. minutes with no output.
//! Fix: hot-loop optimization (bitmap touched set, cached label
//! masks, contiguous rows, reused scratch) + budgeted curriculum
//! (proportional stratified rotating sample per stage epoch) +
//! progress callback + atomic load-or-train persistence.
//! Quality is asserted, not assumed: held-out accuracy must stay
//! at the pre-fix gates.

use agent_brain::{data, Brain, CURRICULUM_STAGE_CAP};

#[test]
fn budgeted_curriculum_is_fast_enough_and_keeps_quality() {
    let train = data::train_set();
    assert_eq!(train.len(), 37_740);
    let mut brain = Brain::new_seeded(11);
    let mut stages = Vec::new();
    let started = std::time::Instant::now();
    let report = brain.train_curriculum_budgeted(
        &train, 14, CURRICULUM_STAGE_CAP,
        &mut |stage, done, total| stages.push((stage, done, total)));
    let elapsed = started.elapsed();
    eprintln!("budgeted curriculum: {elapsed:?} steps={} loss={:.3}",
        report.steps, report.last_epoch_loss);
    assert_eq!(stages.len(), 4, "progress per stage: {stages:?}");
    assert_eq!(stages.last().unwrap().1, 14);
    // Stage-capped steps (4320/9000/9000/9000 per epoch), not ~9500.
    assert_eq!(report.steps, 3507);
    // Generous ceiling for shared CI machines; the pre-fix path
    // was ~5.4x the example-passes at a slower per-pass cost.
    assert!(elapsed.as_secs() < 600, "budgeted training took {elapsed:?}");

    let held = brain.evaluate(&data::held_out_set());
    let v6 = brain.evaluate(&data::held_out_v6_set());
    let v10 = brain.evaluate(&data::held_out_v10_set());
    eprintln!("held={:.3} v6={:.3} v10={:.3} tool_f1={:.3}",
        held.section_accuracy, v6.section_accuracy,
        v10.section_accuracy, held.tool_micro_f1);
    assert!(held.section_accuracy >= 0.90, "held {}", held.section_accuracy);
    assert!(v6.section_accuracy >= 0.88, "v6 {}", v6.section_accuracy);
    assert!(v10.section_accuracy >= 0.90, "v10 {}", v10.section_accuracy);
    assert!(held.tool_micro_f1 >= 0.60, "tool F1 {}", held.tool_micro_f1);

    let started = std::time::Instant::now();
    let pred = brain.predict("fix the bug in calc.py");
    assert_eq!(pred.section, "code");
    assert!(started.elapsed().as_millis() < 100,
        "predict itself must be instant: {:?}", started.elapsed());
}

#[test]
fn load_or_train_fast_persists_atomically_and_reloads() {
    let dir = std::env::temp_dir()
        .join(format!("wave21-brain-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("agent-brain.weights");
    // Small epoch budget here: this test proves the persistence
    // contract, the quality test above proves the full budget.
    let (brain, trained_now) = Brain::load_or_train_fast(
        &path, 11, 4, &mut |_, _, _| {});
    assert!(trained_now);
    assert!(path.is_file(), "weights persisted");
    assert!(!dir.join("agent-brain.weights.tmp").exists(),
        "tmp file renamed away, not left behind");
    let pred1 = brain.predict("fix the bug in calc.py");
    let (reloaded, trained_now) = Brain::load_or_train_fast(
        &path, 11, 4, &mut |_, _, _| {});
    assert!(!trained_now, "second call loads, never retrains");
    let pred2 = reloaded.predict("fix the bug in calc.py");
    assert_eq!(pred1.section, pred2.section);
    assert!((pred1.confidence - pred2.confidence).abs() < 1e-6);
    let _ = std::fs::remove_dir_all(&dir);
}
