//! Regression tests from the 2026-12-26 bug-hunt cycle
//! (orchestration monitor timeline audit).

use unified_orchestration::monitor::audit_timeline_text;

fn problems(text: &str) -> Vec<String> {
    audit_timeline_text(text, &[]).problems
}

#[test]
fn audit_start_without_correlation_id_is_not_silent() {
    // A start event with no correlation_id used to be ignored
    // entirely: not counted, no problem, audit clean.
    let text = "{\"seq\":1,\"section\":\"orchestration\",\"operation\":\"dag-run\",\"phase\":\"start\"}\n";
    let audit = audit_timeline_text(text, &[]);
    assert!(!audit.is_clean(), "{:?}", audit.problems);
    assert!(
        audit.problems.iter().any(|p| p.contains("correlation")),
        "{:?}",
        audit.problems
    );
}

#[test]
fn audit_unknown_phase_without_correlation_id_is_not_silent() {
    let text = "{\"seq\":1,\"section\":\"orchestration\",\"operation\":\"x\",\"phase\":\"bogus\"}\n";
    assert!(!problems(text).is_empty());
}

#[test]
fn audit_cause_and_top_level_code_must_agree_both_ways() {
    // Cause without the duplicated top-level code (and the
    // reverse) used to pass: agreement was only checked when
    // both were present.
    let cause_only = "{\"seq\":1,\"section\":\"orchestration\",\"operation\":\"x\",\"phase\":\"finish\",\"cause\":{\"code\":\"TASK_CANCELLED\"}}\n";
    assert!(!problems(cause_only).is_empty(), "cause without top code");
    let top_only = "{\"seq\":1,\"section\":\"orchestration\",\"operation\":\"x\",\"phase\":\"finish\",\"code\":\"TASK_CANCELLED\"}\n";
    assert!(!problems(top_only).is_empty(), "top code without cause");
    let both = "{\"seq\":1,\"section\":\"orchestration\",\"operation\":\"x\",\"phase\":\"finish\",\"code\":\"TASK_CANCELLED\",\"cause\":{\"code\":\"TASK_CANCELLED\"}}\n";
    assert!(problems(both).is_empty(), "{:?}", problems(both));
    // Real monitor files always carry a top-level code: the cause
    // code, or the operation when there is no cause. That shape
    // must stay clean.
    let operation_code = "{\"seq\":1,\"section\":\"orchestration\",\"operation\":\"x\",\"phase\":\"finish\",\"code\":\"x\"}\n";
    assert!(problems(operation_code).is_empty(), "{:?}", problems(operation_code));
}

#[test]
fn audit_seq_at_u64_max_does_not_panic() {
    // `prev + 1` overflowed (panic in debug) on a crafted file.
    let text = concat!(
        "{\"seq\":18446744073709551615,\"section\":\"orchestration\",\"operation\":\"x\",\"phase\":\"finish\"}\n",
        "{\"seq\":18446744073709551615,\"section\":\"orchestration\",\"operation\":\"x\",\"phase\":\"finish\"}\n",
    );
    let audit = audit_timeline_text(text, &[]);
    assert!(!audit.is_clean());
    assert!(
        audit.problems.iter().any(|p| p.contains("sequence break")),
        "{:?}",
        audit.problems
    );
}

#[test]
fn audit_close_before_start_and_operation_mismatch_are_problems() {
    // Pairing was set-based: a close preceding its start, or a
    // close naming a different operation, audited clean.
    let reordered = concat!(
        "{\"seq\":1,\"section\":\"orchestration\",\"operation\":\"dag-run\",\"phase\":\"finish\",\"correlation_id\":\"a\"}\n",
        "{\"seq\":2,\"section\":\"orchestration\",\"operation\":\"dag-run\",\"phase\":\"start\",\"correlation_id\":\"a\"}\n",
    );
    assert!(
        problems(reordered).iter().any(|p| p.contains("before")),
        "{:?}",
        problems(reordered)
    );
    let mismatched = concat!(
        "{\"seq\":1,\"section\":\"orchestration\",\"operation\":\"dag-run\",\"phase\":\"start\",\"correlation_id\":\"a\"}\n",
        "{\"seq\":2,\"section\":\"orchestration\",\"operation\":\"agent-run\",\"phase\":\"finish\",\"correlation_id\":\"a\"}\n",
    );
    assert!(
        problems(mismatched).iter().any(|p| p.contains("operation")),
        "{:?}",
        problems(mismatched)
    );
    let self_parent = concat!(
        "{\"seq\":1,\"section\":\"orchestration\",\"operation\":\"dag-run\",\"phase\":\"start\",\"correlation_id\":\"a\",\"parent_correlation_id\":\"a\"}\n",
        "{\"seq\":2,\"section\":\"orchestration\",\"operation\":\"dag-run\",\"phase\":\"finish\",\"correlation_id\":\"a\"}\n",
    );
    assert!(
        problems(self_parent).iter().any(|p| p.contains("parent")),
        "{:?}",
        problems(self_parent)
    );
}

#[test]
fn audit_forbidden_text_cannot_hide_behind_json_escapes() {
    // The raw-text contains() check missed a leaked secret stored
    // with JSON \u escapes, which parses back to the secret.
    let text = "{\"seq\":1,\"section\":\"orchestration\",\"operation\":\"x\",\"phase\":\"finish\",\"details\":{\"note\":\"SECRET\\u005fTEXT\"}}\n";
    let audit = audit_timeline_text(text, &["SECRET_TEXT"]);
    assert!(
        audit.problems.iter().any(|p| p.contains("forbidden text #0")),
        "{:?}",
        audit.problems
    );
    assert!(!audit.require_clean().unwrap_err().contains("SECRET_TEXT"));
}

#[test]
fn audit_point_events_without_correlation_stay_clean() {
    // Legitimate point events (finish/error with parent only)
    // must not become false problems.
    let text = concat!(
        "{\"seq\":1,\"section\":\"orchestration\",\"operation\":\"dag-run\",\"phase\":\"start\",\"correlation_id\":\"a\"}\n",
        "{\"seq\":2,\"section\":\"orchestration\",\"operation\":\"dag-node\",\"phase\":\"finish\",\"parent_correlation_id\":\"a\"}\n",
        "{\"seq\":3,\"section\":\"orchestration\",\"operation\":\"dag-run\",\"phase\":\"finish\",\"correlation_id\":\"a\"}\n",
    );
    let audit = audit_timeline_text(text, &[]);
    assert!(audit.is_clean(), "{:?}", audit.problems);
}
