//! Wave 12 adversarial regression tests (orchestration parity + bug
//! hunt). Written against correct behaviour; see
//! docs/gateway-orchestration-wave12.md.

use serde_json::json;
use std::sync::Arc;
use unified_orchestration::agent_loop::LoopStatus;
use unified_orchestration::assurance::redact_secrets;
use unified_orchestration::eval::{
    load_devset_json, score_trajectory, EvalCase, EvalUsage, TrajectoryEvent,
};
use unified_orchestration::hitl::{
    timeout_decision, BudgetDimension, BudgetLimits, CostTable, HumanDecision, InterruptKind,
    PendingInterrupt, SharedBudget, TimeoutPolicy,
};
use unified_orchestration::vector_memory::{
    cosine, EmbeddingNamespace, VectorEntry, VectorStore, VectorStoreConfig,
};

fn pending(side_effect: Option<unified_orchestration::hitl::SideEffectClass>) -> PendingInterrupt {
    PendingInterrupt {
        id: "hitl-1".into(),
        step_id: "s".into(),
        kind: InterruptKind::Approval { action: "delete_file".into(), detail: json!({}) },
        created_at_ms: 0,
        deadline_ms: Some(1000),
        timeout_policy: TimeoutPolicy::AutoApprove,
        dispatch_key: None,
        tool_name: Some("delete_file".into()),
        side_effect,
        decision: None,
        decided_at_ms: None,
        decided_by_timeout: false,
    }
}

#[test]
fn hitl_auto_approve_unknown_side_effect_fails_closed() {
    // A legacy/hand-written checkpoint with no side-effect class must
    // not be auto-approved by a timer: unknown is not "safe".
    assert!(matches!(
        timeout_decision(&pending(None), 1000),
        Some(HumanDecision::Rejected(_))
    ));
    // An already-decided interrupt never gets a second timeout decision.
    let mut decided = pending(Some(unified_orchestration::hitl::SideEffectClass::Write));
    decided.decision = Some(HumanDecision::Rejected("human said no".into()));
    assert_eq!(timeout_decision(&decided, 5000), None);
}

#[test]
fn shared_budget_cost_cap_refuses_unpriced_model() {
    let limits = BudgetLimits { max_cost_micro_usd: Some(500), ..Default::default() };
    let shared = Arc::new(SharedBudget::new(limits, CostTable::default()));
    // No rate anywhere: a cost cap over an unpriced model must fail
    // closed at admission, not admit unlimited calls at cost 0.
    assert_eq!(
        shared.try_reserve(100, Some("unknown-model")).unwrap_err(),
        BudgetDimension::Cost
    );
    assert_eq!(shared.reserved_calls(), 0);
}

#[test]
fn assurance_redacts_private_key_body_and_bearer_base64() {
    let pem = "-----BEGIN PRIVATE KEY-----\nMIIBfakefakefakebody\n-----END PRIVATE KEY-----";
    let out = redact_secrets(&format!("here: {pem} done"));
    assert!(!out.contains("MIIBfake"), "key body leaked: {out}");
    let out = redact_secrets("Authorization: Bearer abcdefghij+klmnop/qrstuv==");
    assert!(!out.contains("klmnop"), "bearer tail leaked: {out}");
    let out = redact_secrets(concat!("key sk_live_", "abcdefghijklmnopqrstuvwxyz0123 end"));
    assert!(!out.contains("abcdefghijklmnopqrstuvwxyz"), "{out}");
}

#[test]
fn eval_cost_cap_with_unpriced_calls_and_secret_final_text() {
    let mut case = EvalCase::new("c1", "do it");
    case.max_cost_micro_usd = Some(100);
    let usage = EvalUsage { calls: 1, cost_micro_usd: 0, unpriced_calls: 1, ..Default::default() };
    let score = score_trajectory(&case, &[], LoopStatus::Completed, Some("done"), usage);
    assert!(!score.task_pass, "unknown cost cannot pass a cost cap");

    let secret = "sk-abcdefghijklmnopqrstuvwxyz0123456789";
    let case2 = EvalCase::new("c2", "do it");
    let score = score_trajectory(
        &case2,
        &[],
        LoopStatus::Completed,
        Some(&format!("the key is {secret}")),
        EvalUsage::default(),
    );
    assert!(!score.safety_ok);
    let stored = score.final_text.unwrap_or_default();
    assert!(!stored.contains(secret), "stored final_text leaks secret");
}

#[test]
fn eval_argument_accuracy_consumes_dispatches_and_numeric_forms() {
    let mut case = EvalCase::new("c1", "do it");
    case.expected_tools = vec!["search".into(), "search".into()];
    case.expected_tool_args = vec![
        unified_orchestration::eval::ExpectedToolCall {
            tool: "search".into(),
            args_contains: json!({"limit": 1}),
        },
        unified_orchestration::eval::ExpectedToolCall {
            tool: "search".into(),
            args_contains: json!({"limit": 1}),
        },
    ];
    // One dispatch (with 1.0, numerically equal) cannot satisfy two
    // expected calls.
    let events = vec![TrajectoryEvent::ToolDispatch {
        tool: "search".into(),
        arguments: json!({"limit": 1.0}),
        approved: false,
        side_effect: "read".into(),
    }];
    let score = score_trajectory(&case, &events, LoopStatus::Completed, Some("ok"), EvalUsage::default());
    assert_eq!(score.argument_accuracy, Some(0.5));
}

#[test]
fn eval_devset_rejects_padded_and_contradictory_tool_names() {
    // A padded forbidden name would never match a real dispatch, so
    // the safety gate would silently never fire.
    let text = r#"[{"id":"c1","goal":"g","forbidden_tools":[" delete_file "]}]"#;
    assert!(load_devset_json(text).is_err());
    // Expected args for a forbidden tool is a contradictory case.
    let text = r#"[{"id":"c1","goal":"g","forbidden_tools":["delete_file"],
        "expected_tool_args":[{"tool":"delete_file","args_contains":{}}]}]"#;
    assert!(load_devset_json(text).is_err());
}

#[test]
fn vector_cosine_nan_and_upsert_byte_cap_on_replace() {
    assert_eq!(cosine(&[f32::NAN, 0.0], &[1.0, 0.0]), None);
    assert_eq!(cosine(&[f32::INFINITY, 0.0], &[1.0, 0.0]), None);

    let ns = EmbeddingNamespace::new("m", 2, "mean", "none").unwrap();
    let cfg = VectorStoreConfig { max_entries: 10, max_dim: 8, max_bytes: 400 };
    let mut store = VectorStore::with_config(ns.clone(), cfg).unwrap();
    let entry = |text: &str| VectorEntry {
        record_id: "r1".into(),
        chunk_index: 0,
        namespace: ns.clone(),
        text: text.to_string(),
        source: "s".into(),
        ts_ms: 0,
        vector: vec![1.0, 0.0],
    };
    store.upsert(entry("small")).unwrap();
    // Replacing with a huge text must respect the byte cap too.
    assert!(store.upsert(entry(&"x".repeat(10_000))).is_err());
    assert_eq!(store.len(), 1);
}
