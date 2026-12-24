//! Wave 19 behavior-spine tests: goal decomposition, triad
//! state machine, budgets, progress/loop detection, retry and
//! replan policy (including no uncertain resend), human
//! handoff, typed workflow blocks, extraction schemas, and
//! deterministic serialization.

use std::collections::BTreeMap;
use unified_orchestration::agent_core::GoalSpec;
use unified_orchestration::behavior::*;

fn goal() -> Goal {
    Goal {
        id: "goal-1".into(),
        title: "Collect prices".into(),
        objective: "Collect the listed prices and report them".into(),
        completion: CompletionCriteria::all(vec![Criterion::AllSubgoalsComplete]),
        termination: vec![
            TerminationCriterion::StepBudgetExhausted,
            TerminationCriterion::NoProgress { window: 3 },
        ],
        constraints: vec!["read only".into()],
        parameters: vec![],
    }
}

fn task() -> Task {
    let mut open = Subgoal::new(
        "open",
        "Open listing",
        "Open the listing page",
        CompletionCriteria::all(vec![Criterion::ObservationContains {
            needle: "listing".into(),
        }]),
    );
    open.outputs = vec![OutputSpec::required("url", ValueType::Text)];
    let mut extract = Subgoal::new(
        "extract",
        "Extract prices",
        "Extract prices into structured data",
        CompletionCriteria::all(vec![Criterion::OutputPresent { output: "prices".into() }]),
    );
    extract.depends_on = vec!["open".into()];
    extract.outputs = vec![OutputSpec::required("prices", ValueType::Object)];
    Task {
        id: "task-1".into(),
        goal_id: "goal-1".into(),
        title: "Collect prices".into(),
        subgoals: vec![open, extract],
        parameters: vec![],
    }
}

fn plan(version: u32) -> WorkflowPlan {
    let mut nav = BehaviorNode::new(
        "nav",
        "Open listing",
        BlockConfig::Navigation {
            url: "https://example.com/listing".into(),
            instruction: "open it".into(),
        },
    );
    nav.subgoal_id = Some("open".into());
    let mut extract = BehaviorNode::new(
        "extract",
        "Extract prices",
        BlockConfig::Extraction {
            instruction: "read prices".into(),
            schema_id: "prices-schema".into(),
        },
    );
    extract.depends_on = vec!["nav".into()];
    extract.subgoal_id = Some("extract".into());
    extract.outputs = vec![OutputSpec::required("prices", ValueType::Object)];
    WorkflowPlan { id: "plan-1".into(), goal_id: "goal-1".into(), version, nodes: vec![nav, extract] }
}

fn run() -> BehaviorRun {
    let mut r = BehaviorRun::new(goal(), Some(task()), StepBudget::default(), ReplanPolicy::default())
        .unwrap();
    r.accept_goal().unwrap();
    r.submit_plan(plan(1)).unwrap();
    r
}

fn obs(summary: &str) -> Observation {
    Observation::new(0, None, summary)
}

#[test]
fn decomposition_validates_and_orders() {
    let t = task();
    t.validate().unwrap();
    assert_eq!(t.levels().unwrap(), vec![vec!["open"], vec!["extract"]]);
    assert_eq!(t.ready(), vec!["open".to_string()]);

    // No completion criteria = invalid, never vacuously done.
    let mut bad = task();
    bad.subgoals[0].completion = CompletionCriteria::default();
    assert_eq!(bad.validate().unwrap_err().code, "SUBGOAL_NO_COMPLETION_CRITERIA");

    // Cycle and unknown dependency rejected.
    let mut cyclic = task();
    cyclic.subgoals[0].depends_on = vec!["extract".into()];
    assert_eq!(cyclic.validate().unwrap_err().code, "SUBGOAL_CYCLE");
    let mut unknown = task();
    unknown.subgoals[1].depends_on = vec!["ghost".into()];
    assert_eq!(unknown.validate().unwrap_err().code, "SUBGOAL_UNKNOWN_DEPENDENCY");

    // Judged criteria stay Unknown; empty criteria never pass.
    let evidence = Evidence::default();
    assert!(!CompletionCriteria::default().is_satisfied(&evidence));
    let judged = CompletionCriteria::all(vec![Criterion::Judged {
        description: "looks right".into(),
    }]);
    assert!(!judged.is_satisfied(&evidence));
}

#[test]
fn goal_from_agent_core_spec_maps_acceptance() {
    let dir = std::env::temp_dir().join(format!("wave19-spec-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut spec = GoalSpec::intake("Collect the listed prices online", &dir, &dir).unwrap();
    spec.acceptance = vec!["contains:prices".into(), "min_len:10".into()];
    let g = Goal::from_goal_spec("goal-x", &spec);
    g.validate().unwrap();
    assert!(matches!(
        g.completion.all_of[0],
        Criterion::ObservationContains { .. }
    ));
    assert!(matches!(g.completion.all_of[1], Criterion::Judged { .. }));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn triad_happy_path_to_completion() {
    let mut r = run();
    assert_eq!(r.phase, Phase::Planned);
    assert_eq!(r.phase.owner(), Role::Actor);

    // Dependency gate: extract cannot run before nav completes.
    assert_eq!(
        r.begin_action("extract", "read", 1, None).unwrap_err().code,
        "NODE_DEPENDENCY_INCOMPLETE"
    );

    r.begin_action("nav", "open listing", 1, None).unwrap();
    assert_eq!(r.phase, Phase::Acting);
    // Actor cannot validate its own step.
    let early = ValidationRecord {
        step: 1,
        node_id: "nav".into(),
        verdict: Verdict::Pass,
        criteria_results: vec![],
        evidence_artifacts: vec![],
        notes: String::new(),
    };
    assert_eq!(r.record_validation(early).unwrap_err().code, "INVALID_TRANSITION");

    r.settle_action(ActionStatus::Completed).unwrap();
    r.record_observation(obs("listing page loaded with prices")).unwrap();
    assert_eq!(r.phase, Phase::Validating);
    assert_eq!(r.phase.owner(), Role::Validator);
    let verdict = r
        .record_validation(ValidationRecord {
            step: 1,
            node_id: "nav".into(),
            verdict: Verdict::Pass,
            criteria_results: vec![CriterionResult {
                criterion: Criterion::ObservationContains { needle: "listing".into() },
                outcome: CriterionOutcome::Satisfied,
            }],
            evidence_artifacts: vec![],
            notes: String::new(),
        })
        .unwrap();
    assert_eq!(verdict, Verdict::Pass);
    assert!(r.completed_nodes.contains("nav"));

    // Subgoal completion is atomic and evidence-checked.
    let mut out = BTreeMap::new();
    out.insert("url".to_string(), serde_json::json!("https://example.com/listing"));
    r.complete_subgoal("open", out).unwrap();
    assert_eq!(r.task.as_ref().unwrap().ready(), vec!["extract".to_string()]);

    // Finish refused while a subgoal is incomplete.
    assert_eq!(r.finish().unwrap_err().code, "GOAL_SUBGOALS_INCOMPLETE");

    let mut out = BTreeMap::new();
    out.insert("prices".to_string(), serde_json::json!({"apple": 3}));
    r.complete_subgoal("extract", out).unwrap();
    r.finish().unwrap();
    assert_eq!(r.phase, Phase::Completed);
}

#[test]
fn validation_pass_contradicted_by_criteria_is_rejected() {
    let mut r = run();
    r.begin_action("nav", "open", 1, None).unwrap();
    r.record_observation(obs("listing")).unwrap();
    let bad = ValidationRecord {
        step: 1,
        node_id: "nav".into(),
        verdict: Verdict::Pass,
        criteria_results: vec![CriterionResult {
            criterion: Criterion::OutputPresent { output: "prices".into() },
            outcome: CriterionOutcome::Unsatisfied,
        }],
        evidence_artifacts: vec![],
        notes: String::new(),
    };
    assert_eq!(r.record_validation(bad).unwrap_err().code, "VALIDATION_PASS_CONTRADICTED");
    assert_eq!(r.phase, Phase::Validating, "rejected verdict changes nothing");
}

#[test]
fn subgoal_completion_requires_outputs_and_criteria() {
    let mut r = run();
    // Missing required output.
    assert_eq!(
        r.complete_subgoal("open", BTreeMap::new()).unwrap_err().code,
        "SUBGOAL_OUTPUT_MISSING"
    );
    // Output present but observation criterion unmet: atomic no-op.
    let mut out = BTreeMap::new();
    out.insert("url".to_string(), serde_json::json!("https://example.com"));
    assert_eq!(
        r.complete_subgoal("open", out).unwrap_err().code,
        "SUBGOAL_CRITERIA_NOT_MET"
    );
    assert!(r.outputs.is_empty(), "failed completion records nothing");
    // Dependency order enforced.
    let mut out = BTreeMap::new();
    out.insert("prices".to_string(), serde_json::json!({}));
    assert_eq!(
        r.complete_subgoal("extract", out).unwrap_err().code,
        "SUBGOAL_DEPENDENCY_INCOMPLETE"
    );
}

#[test]
fn human_blocks_and_signals_open_handoffs() {
    // Login block: begin_action parks the run instead of acting.
    let mut p = plan(1);
    p.nodes.push(BehaviorNode::new(
        "login",
        "Sign in",
        BlockConfig::Login { provider_label: "Example".into(), credential_ref: Some("vault-ref-1".into()) },
    ));
    let mut r = BehaviorRun::new(goal(), Some(task()), StepBudget::default(), ReplanPolicy::default())
        .unwrap();
    r.accept_goal().unwrap();
    r.submit_plan(p).unwrap();
    assert_eq!(r.begin_action("login", "sign in", 1, None).unwrap_err().code, "HANDOFF_REQUIRED");
    assert_eq!(r.phase, Phase::AwaitingHuman);
    let handoff = r.handoff.clone().unwrap();
    assert_eq!(handoff.reason, HandoffReason::LoginRequired);

    // Wrong resolution id refused; correct one resumes with
    // the re-observation gate set.
    let wrong = HandoffResolution {
        request_id: "handoff-99".into(),
        outcome: HandoffOutcome::Resolved { note: "done".into() },
        resolved_by: "human".into(),
    };
    assert_eq!(r.resolve_handoff(wrong).unwrap_err().code, "HANDOFF_ID_MISMATCH");
    r.resolve_handoff(HandoffResolution {
        request_id: handoff.id.clone(),
        outcome: HandoffOutcome::Resolved { note: "signed in".into() },
        resolved_by: "human".into(),
    })
    .unwrap();
    assert_eq!(r.phase, Phase::Planned);
    assert_eq!(
        r.begin_action("nav", "open", 1, None).unwrap_err().code,
        "REOBSERVATION_REQUIRED"
    );
    r.record_observation(obs("listing after login")).unwrap();
    r.begin_action("nav", "open", 1, None).unwrap();

    // CAPTCHA signal in an observation hands off automatically.
    let mut captcha = obs("challenge shown");
    captcha.signals = vec![Signal::CaptchaPresent];
    r.record_observation(captcha).unwrap();
    assert_eq!(r.phase, Phase::AwaitingHuman);
    assert_eq!(r.handoff.as_ref().unwrap().reason, HandoffReason::CaptchaPresent);

    // Declined routes to replan, never to silent approval.
    let id = r.handoff.as_ref().unwrap().id.clone();
    r.resolve_handoff(HandoffResolution {
        request_id: id,
        outcome: HandoffOutcome::Declined { note: "not now".into() },
        resolved_by: "human".into(),
    })
    .unwrap();
    assert_eq!(r.phase, Phase::Replanning);
    // Stale plan version refused; newer accepted.
    assert_eq!(r.submit_plan(plan(1)).unwrap_err().code, "PLAN_VERSION_NOT_NEWER");
    r.submit_plan(plan(2)).unwrap();
    assert_eq!(r.phase, Phase::Planned);
}

#[test]
fn uncertain_non_idempotent_action_never_resent() {
    // Policy level.
    let retry = RetryPolicy::default();
    let replan = ReplanPolicy::default();
    let decision = decide_failure(
        &retry,
        &replan,
        FailureClass::UncertainOutcome,
        EffectClass::NonIdempotent,
        1,
        0,
        true, // even continue-on-failure must not swallow this
    );
    assert_eq!(
        decision,
        FailureDecision::Handoff { reason: HandoffReason::ConfirmationRequired }
    );
    // Idempotent effect may proceed through normal policy.
    let decision = decide_failure(
        &retry,
        &replan,
        FailureClass::UncertainOutcome,
        EffectClass::IdempotentWrite,
        1,
        0,
        true,
    );
    assert_eq!(decision, FailureDecision::ContinueOnFailure);
    // A plan asking for uncertain resend is invalid data.
    let mut bad = RetryPolicy::default();
    bad.allow_uncertain_resend = true;
    assert_eq!(bad.validate().unwrap_err().code, "UNCERTAIN_RESEND_FORBIDDEN");
    let mut bad = RetryPolicy::default();
    bad.retryable.push(FailureClass::Captcha);
    assert_eq!(bad.validate().unwrap_err().code, "RETRY_CLASS_FORBIDDEN");

    // Run level: settling uncertain parks the run for a human.
    let mut p = plan(1);
    p.nodes[0].effect = EffectClass::NonIdempotent;
    let mut r = BehaviorRun::new(goal(), Some(task()), StepBudget::default(), ReplanPolicy::default())
        .unwrap();
    r.accept_goal().unwrap();
    r.submit_plan(p).unwrap();
    r.begin_action("nav", "submit form", 1, None).unwrap();
    r.settle_action(ActionStatus::Uncertain).unwrap();
    assert_eq!(r.phase, Phase::AwaitingHuman);
    assert_eq!(
        r.handoff.as_ref().unwrap().reason,
        HandoffReason::ConfirmationRequired
    );

    // With an idempotency key actually sent, uncertain is safe.
    let mut p = plan(1);
    p.nodes[0].effect = EffectClass::NonIdempotent;
    let mut r = BehaviorRun::new(goal(), Some(task()), StepBudget::default(), ReplanPolicy::default())
        .unwrap();
    r.accept_goal().unwrap();
    r.submit_plan(p).unwrap();
    r.begin_action("nav", "submit form", 1, Some("key-123".into())).unwrap();
    r.settle_action(ActionStatus::Uncertain).unwrap();
    assert_eq!(r.phase, Phase::Acting);
}

#[test]
fn retry_replan_bounds_and_backoff() {
    let retry = RetryPolicy::default(); // 3 attempts
    let replan = ReplanPolicy::default(); // 3 replans
    match decide_failure(&retry, &replan, FailureClass::TransientNetwork, EffectClass::ReadOnly, 1, 0, false) {
        FailureDecision::Retry { next_attempt, delay_ms } => {
            assert_eq!(next_attempt, 2);
            assert!(delay_ms >= 500);
        }
        other => panic!("expected retry, got {other:?}"),
    }
    // Attempts exhausted, class not a replan trigger: fail.
    assert!(matches!(
        decide_failure(&retry, &replan, FailureClass::TransientNetwork, EffectClass::ReadOnly, 3, 0, false),
        FailureDecision::Fail { .. }
    ));
    // ElementNotFound replans, bounded by replans_used.
    assert!(matches!(
        decide_failure(&retry, &replan, FailureClass::ElementNotFound, EffectClass::ReadOnly, 3, 0, false),
        FailureDecision::Replan { .. }
    ));
    assert!(matches!(
        decide_failure(&retry, &replan, FailureClass::ElementNotFound, EffectClass::ReadOnly, 3, 3, false),
        FailureDecision::Fail { .. }
    ));
    // Human classes and fatal override everything.
    assert_eq!(
        decide_failure(&retry, &replan, FailureClass::AuthRequired, EffectClass::ReadOnly, 1, 0, true),
        FailureDecision::Handoff { reason: HandoffReason::LoginRequired }
    );
    assert!(matches!(
        decide_failure(&retry, &replan, FailureClass::Fatal, EffectClass::ReadOnly, 1, 0, true),
        FailureDecision::Fail { .. }
    ));
    // Deterministic jitter: same seed, same delay; capped.
    let backoff = Backoff { base_ms: 100, multiplier_x100: 200, max_ms: 1_000, jitter_seed: 42 };
    assert_eq!(backoff.delay_for_attempt(3), backoff.delay_for_attempt(3));
    assert!(backoff.delay_for_attempt(20) <= 1_250);
    assert!(RetryPolicy { max_attempts: 99, ..RetryPolicy::default() }.validate().is_err());
}

#[test]
fn budget_exhaustion_terminates() {
    let budget = StepBudget { max_steps: 1, max_actions: 1, ..StepBudget::default() };
    let mut r = BehaviorRun::new(goal(), Some(task()), budget, ReplanPolicy::default()).unwrap();
    r.accept_goal().unwrap();
    r.submit_plan(plan(1)).unwrap();
    r.begin_action("nav", "open", 1, None).unwrap();
    r.record_observation(obs("listing")).unwrap();
    r.record_validation(ValidationRecord {
        step: 1,
        node_id: "nav".into(),
        verdict: Verdict::Pass,
        criteria_results: vec![],
        evidence_artifacts: vec![],
        notes: String::new(),
    })
    .unwrap();
    assert_eq!(r.begin_action("extract", "read", 1, None).unwrap_err().code, "BUDGET_EXHAUSTED");
    assert_eq!(r.phase, Phase::Terminated);
    assert_eq!(r.usage.remaining_steps(&r.budget), 0);
    assert!(matches!(
        r.termination_met(),
        Some(TerminationCriterion::StepBudgetExhausted)
    ));
}

#[test]
fn progress_and_loop_detection() {
    let mut tracker = ProgressTracker::new(ProgressConfig {
        no_progress_window: 3,
        loop_repetitions: 3,
    });
    assert_eq!(tracker.record("a", 0), ProgressAssessment::Progressing);
    assert_eq!(tracker.record("a", 0), ProgressAssessment::Progressing);
    assert_eq!(
        tracker.record("a", 0),
        ProgressAssessment::NoProgress { streak: 3 }
    );
    // Real progress resets the streak.
    assert_eq!(tracker.record("b", 10), ProgressAssessment::Progressing);
    assert_eq!(tracker.no_progress_streak, 0);

    // A-B cycle repeated 3 times is a loop, even though the
    // observation keeps "changing".
    let mut tracker = ProgressTracker::new(ProgressConfig {
        no_progress_window: 100,
        loop_repetitions: 3,
    });
    let mut last = ProgressAssessment::Progressing;
    for fp in ["a", "b", "a", "b", "a", "b"] {
        last = tracker.record(fp, 0);
    }
    assert_eq!(last, ProgressAssessment::LoopDetected { period: 2, repetitions: 3 });
}

#[test]
fn all_block_kinds_validate_and_route() {
    assert_eq!(BlockKind::all().len(), 15);
    let configs = vec![
        BlockConfig::Navigation { url: "https://example.com".into(), instruction: String::new() },
        BlockConfig::Action { instruction: "click Save".into(), target_label: Some("Save".into()) },
        BlockConfig::Extraction { instruction: "read".into(), schema_id: "s1".into() },
        BlockConfig::Login { provider_label: "Example".into(), credential_ref: None },
        BlockConfig::Goto { target_node: "nav".into() },
        BlockConfig::Wait { millis: 1_000, until_signal: None },
        BlockConfig::Human { reason: HandoffReason::Watch, prompt: "watch this".into() },
        BlockConfig::Validation {
            criteria: vec![Criterion::OutputPresent { output: "x".into() }],
        },
        BlockConfig::Conditional {
            condition: ConditionExpr::Always,
            then_node: "nav".into(),
            else_node: None,
        },
        BlockConfig::Loop { body_nodes: vec!["nav".into()], max_iterations: 5, until: None },
        BlockConfig::Http {
            method: HttpMethod::Get,
            url: "https://api.example.com/items".into(),
            headers: BTreeMap::new(),
            secret_ref: None,
            body_template: None,
        },
        BlockConfig::File { op: FileOp::Write, path: "out/report.txt".into() },
        BlockConfig::Code { language: "python".into(), entry: "main.py".into(), sandboxed: true },
        BlockConfig::Email {
            recipients: vec!["ops@example.com".into()],
            subject_template: "Report".into(),
            body_template: "See attached.".into(),
        },
        BlockConfig::Trigger { kind: TriggerKind::Schedule, expression: "daily 09:00".into() },
    ];
    let kinds: Vec<BlockKind> = configs.iter().map(|c| c.kind()).collect();
    assert_eq!(kinds, BlockKind::all().to_vec());
    for config in &configs {
        config.validate().unwrap();
        assert!(!config.kind().connector_id().is_empty());
    }

    // Unsafe configs are invalid data.
    let bad = [
        BlockConfig::Navigation { url: "http://example.com".into(), instruction: String::new() },
        BlockConfig::Navigation { url: "https://user:pass@example.com".into(), instruction: String::new() },
        BlockConfig::Wait { millis: MAX_WAIT_MS + 1, until_signal: None },
        BlockConfig::Loop { body_nodes: vec!["x".into()], max_iterations: 0, until: None },
        BlockConfig::File { op: FileOp::Read, path: "../secret.txt".into() },
        BlockConfig::File { op: FileOp::Read, path: "/etc/passwd".into() },
        BlockConfig::Code { language: "python".into(), entry: "x.py".into(), sandboxed: false },
        BlockConfig::Email {
            recipients: vec!["ops@example.com".into()],
            subject_template: "Hi\r\nBcc: evil@example.com".into(),
            body_template: "x".into(),
        },
        BlockConfig::Login {
            provider_label: "Example".into(),
            credential_ref: Some("password=hunter2".into()),
        },
    ];
    for config in &bad {
        assert!(config.validate().is_err(), "{config:?} must be invalid");
    }
    let mut headers = BTreeMap::new();
    headers.insert("Authorization".to_string(), "Bearer inline".to_string());
    assert!(BlockConfig::Http {
        method: HttpMethod::Get,
        url: "https://api.example.com".into(),
        headers,
        secret_ref: None,
        body_template: None,
    }
    .validate()
    .is_err());
}

#[test]
fn plan_graph_validation_and_agent_core_bridge() {
    let p = plan(1);
    p.validate().unwrap();
    assert_eq!(p.levels().unwrap().len(), 2);
    let counts = plan_block_counts(&p);
    assert_eq!(counts["navigation"], 1);
    assert_eq!(counts["extraction"], 1);

    // Structural bridge: same shape, connector-routed so
    // agent-core fails closed instead of simulating.
    let core = p.to_agent_core_nodes();
    assert_eq!(core.len(), 2);
    assert_eq!(core[1].depends_on, vec!["nav".to_string()]);
    assert!(matches!(
        &core[0].action,
        unified_orchestration::agent_core::Action::Connector { connector, .. }
            if connector == "browser"
    ));

    // Unknown finally / branch references rejected.
    let mut bad = plan(1);
    bad.nodes[0].finally = vec!["ghost".into()];
    assert_eq!(bad.validate().unwrap_err().code, "NODE_UNKNOWN_FINALLY");
    let mut bad = plan(1);
    bad.nodes.push(BehaviorNode::new(
        "branch",
        "Branch",
        BlockConfig::Conditional {
            condition: ConditionExpr::Always,
            then_node: "ghost".into(),
            else_node: None,
        },
    ));
    assert_eq!(bad.validate().unwrap_err().code, "NODE_UNKNOWN_REFERENCE");
    // Human-only effect may not be weakened.
    let mut bad = plan(1);
    let mut login = BehaviorNode::new(
        "login",
        "Sign in",
        BlockConfig::Login { provider_label: "Example".into(), credential_ref: None },
    );
    login.effect = EffectClass::ReadOnly;
    bad.nodes.push(login);
    assert_eq!(bad.validate().unwrap_err().code, "EFFECT_WEAKENED");
}

#[test]
fn finally_nodes_become_due() {
    let mut p = plan(1);
    p.nodes[0].finally = vec!["extract".into()];
    let mut r = BehaviorRun::new(goal(), Some(task()), StepBudget::default(), ReplanPolicy::default())
        .unwrap();
    r.accept_goal().unwrap();
    r.submit_plan(p).unwrap();
    assert!(r.pending_finally().is_empty());
    r.begin_action("nav", "open", 1, None).unwrap();
    r.record_observation(obs("listing")).unwrap();
    r.record_validation(ValidationRecord {
        step: 1,
        node_id: "nav".into(),
        verdict: Verdict::Pass,
        criteria_results: vec![],
        evidence_artifacts: vec![],
        notes: String::new(),
    })
    .unwrap();
    assert_eq!(r.pending_finally(), vec!["extract".to_string()]);
}

fn prices_schema() -> ExtractionSchema {
    let mut price = FieldSchema::required("price", FieldType::Number);
    price.minimum = Some(0.0);
    let mut currency = FieldSchema::required("currency", FieldType::Text);
    currency.enum_values = vec![serde_json::json!("USD"), serde_json::json!("EUR")];
    ExtractionSchema {
        id: "prices-schema".into(),
        allow_additional: false,
        fields: vec![
            FieldSchema::required("title", FieldType::Text),
            price,
            currency,
            FieldSchema {
                required: false,
                ..FieldSchema::required(
                    "tags",
                    FieldType::Array { items: Box::new(FieldType::Text) },
                )
            },
        ],
    }
}

#[test]
fn extraction_schema_validation() {
    let schema = prices_schema();
    schema.validate_schema().unwrap();
    assert!(schema.is_valid(&serde_json::json!({
        "title": "Apple", "price": 3.5, "currency": "USD", "tags": ["fresh"]
    })));

    let violations = schema.validate_value(&serde_json::json!({
        "price": -1, "currency": "BTC", "tags": ["ok", 7], "hallucinated": true
    }));
    let codes: Vec<(&str, &str)> =
        violations.iter().map(|v| (v.path.as_str(), v.code.as_str())).collect();
    assert!(codes.contains(&("title", "MISSING_REQUIRED")), "{codes:?}");
    assert!(codes.contains(&("price", "BELOW_MINIMUM")), "{codes:?}");
    assert!(codes.contains(&("currency", "ENUM_MISMATCH")), "{codes:?}");
    assert!(codes.contains(&("tags[1]", "TYPE_MISMATCH")), "{codes:?}");
    assert!(codes.contains(&("hallucinated", "ADDITIONAL_FIELD")), "{codes:?}");

    // Registry: extraction blocks must name a registered schema.
    let mut registry = SchemaRegistry::default();
    assert_eq!(
        registry.check_plan(&plan(1)).unwrap_err().code,
        "EXTRACTION_SCHEMA_UNKNOWN"
    );
    registry.register(schema).unwrap();
    registry.check_plan(&plan(1)).unwrap();
    assert!(registry.register(prices_schema()).is_err(), "duplicate id refused");
}

#[test]
fn record_extraction_is_atomic() {
    let mut r = run();
    let schema = prices_schema();
    let bad = serde_json::json!({"title": "Apple", "price": -2, "currency": "USD"});
    assert_eq!(
        r.record_extraction("extract", &schema, bad).unwrap_err().code,
        "EXTRACTION_INVALID"
    );
    assert!(r.outputs.is_empty());
    let good = serde_json::json!({"title": "Apple", "price": 2, "currency": "EUR"});
    let name = r.record_extraction("extract", &schema, good).unwrap();
    assert_eq!(name, "prices");
    assert!(r.outputs.contains_key("prices"));
    // Wrong node kind refused.
    assert_eq!(
        r.record_extraction("nav", &schema, serde_json::json!({})).unwrap_err().code,
        "NOT_EXTRACTION_NODE"
    );
}

#[test]
fn parameters_bind_and_render() {
    let specs = vec![
        Parameter::required("city", ValueType::Text),
        Parameter::optional("limit", ValueType::Integer, serde_json::json!(10)),
    ];
    let mut supplied = BTreeMap::new();
    supplied.insert("city".to_string(), serde_json::json!("Kabul"));
    let bound = bind_parameters(&specs, &supplied).unwrap();
    assert_eq!(bound["limit"], serde_json::json!(10));
    assert_eq!(
        render_template("Prices in {{city}} (max {{ limit }})", &bound).unwrap(),
        "Prices in Kabul (max 10)"
    );
    assert!(render_template("{{missing}}", &bound).is_err());
    assert!(render_template("{{city}", &bound).is_err());

    let mut wrong_type = BTreeMap::new();
    wrong_type.insert("city".to_string(), serde_json::json!(5));
    assert_eq!(bind_parameters(&specs, &wrong_type).unwrap_err().code, "PARAMETER_TYPE");
    assert_eq!(
        bind_parameters(&specs, &BTreeMap::new()).unwrap_err().code,
        "MISSING_PARAMETER"
    );
    let mut unknown = BTreeMap::new();
    unknown.insert("city".to_string(), serde_json::json!("Kabul"));
    unknown.insert("extra".to_string(), serde_json::json!(1));
    assert_eq!(bind_parameters(&specs, &unknown).unwrap_err().code, "UNKNOWN_PARAMETER");
}

#[test]
fn artifact_refs_reject_credentials_and_bad_hashes() {
    let ok = ArtifactRef {
        id: "shot-1".into(),
        kind: ArtifactKind::Screenshot,
        uri: "artifacts/shot-1.png".into(),
        sha256: Some("a".repeat(64)),
        bytes: Some(1234),
        step: 1,
        node_id: Some("nav".into()),
    };
    ok.validate().unwrap();
    let mut bad = ok.clone();
    bad.uri = "https://user:pass@example.com/shot.png".into();
    assert_eq!(bad.validate().unwrap_err().code, "ARTIFACT_URI_CREDENTIALS");
    let mut bad = ok;
    bad.sha256 = Some("xyz".into());
    assert_eq!(bad.validate().unwrap_err().code, "ARTIFACT_SHA256");
}

#[test]
fn deterministic_serialization_round_trip() {
    // Canonical JSON sorts keys at every depth.
    let value = serde_json::json!({"b": {"d": 1, "c": 2}, "a": [3, {"z": 1, "y": 2}]});
    assert_eq!(canonical_json(&value), "{\"a\":[3,{\"y\":2,\"z\":1}],\"b\":{\"c\":2,\"d\":1}}");

    let mut r = run();
    r.begin_action("nav", "open", 1, None).unwrap();
    let mut observation = obs("listing loaded");
    observation.artifact_refs = vec![ArtifactRef {
        id: "shot-1".into(),
        kind: ArtifactKind::Screenshot,
        uri: "artifacts/shot-1.png".into(),
        sha256: None,
        bytes: None,
        step: 1,
        node_id: Some("nav".into()),
    }];
    r.record_observation(observation).unwrap();
    let json = r.to_canonical_json().unwrap();
    let restored = BehaviorRun::from_json(&json).unwrap();
    assert_eq!(restored, r);
    assert_eq!(restored.to_canonical_json().unwrap(), json, "byte-identical round trip");
    assert_eq!(restored.fingerprint().unwrap(), r.fingerprint().unwrap());
    // Plan canonical form is stable too.
    assert_eq!(
        plan(1).to_canonical_json().unwrap(),
        plan(1).to_canonical_json().unwrap()
    );
}
