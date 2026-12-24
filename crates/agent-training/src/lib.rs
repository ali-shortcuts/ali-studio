//! Agent training pack — the trained agent layer for the unified native
//! Rust tool (wave 11, lane 19).
//!
//! Honest label: model weights are NOT fine-tuned here. This crate
//! builds the agent's trained brain natively: a curated, versioned
//! system instruction pack, 690 worked skill-routing examples
//! (wave 12 modes, wave-13 round-3 modes and wave-16 round-6
//! modes: paraphrase/multi-step/recovery/ambiguity/tool-args/
//! refusal v2-v4; curriculum + reward/trajectory weighting),
//! few-shot retrieval, planner/verifier policies, memory of successful
//! runs distilled into reusable skills, and a before/after evaluation
//! harness. Integration (coordinator): inject
//! [`pack::render_system_prompt_with_examples`] as the system prompt in
//! the gateway chat, website chat, MCP prompt surface, CLI agent mode
//! and web chat, with [`retrieval::retrieve`] selecting few-shot
//! examples per request.

pub mod eval;
pub mod memory;
pub mod modes;
pub mod pack;
pub mod policy;
pub mod retrieval;
pub mod routing;

pub use eval::{run_eval, EvalReport, Scores, EVAL_SCOPE};
pub use memory::{DistilledSkill, RunRecord, SkillStore, StepRecord};
pub use pack::{pack_sections, render_system_prompt, render_system_prompt_with_examples, HONEST_LABEL, PACK_VERSION};
pub use policy::{planner_policy, should_ask, verifier_policy};
pub use retrieval::retrieve;
pub use routing::{
    eval_tasks, eval_tasks_v2, eval_tasks_v3, eval_tasks_v4, eval_tasks_v5, eval_tasks_v6, mode_counts,
    routing_examples, routing_examples_wave11, routing_examples_wave12, routing_examples_wave13,
    routing_examples_wave15, routing_examples_pre_wide, validate_examples, RoutingExample,
};

/// One-call entry for integrators: system prompt for a request, with
/// the top-k retrieved worked examples as few-shot exemplars.
pub fn system_prompt_for(request: &str, k: usize) -> String {
    let examples = routing_examples();
    let top: Vec<RoutingExample> = retrieve(request, &examples, k).into_iter().cloned().collect();
    render_system_prompt_with_examples(&top)
}

/// Pack summary for status/doctor surfaces.
pub fn pack_summary() -> serde_json::Value {
    let examples = routing_examples();
    serde_json::json!({
        "pack_version": PACK_VERSION,
        "honest_label": HONEST_LABEL,
        "instruction_sections": pack_sections().len(),
        "routing_examples": examples.len(),
        "modes": mode_counts(&examples),
        "sections": routing::section_counts(&examples),
        "eval_tasks": eval_tasks().len(),
        "eval_tasks_v2": eval_tasks_v2().len(),
        "eval_tasks_v3": eval_tasks_v3().len(),
        "eval_tasks_v4": eval_tasks_v4().len(),
        "eval_tasks_v5": eval_tasks_v5().len(),
        "eval_tasks_v6": eval_tasks_v6().len(),
        "curriculum_stages": modes::curriculum_stages()
            .iter().map(|(d, label)| serde_json::json!({"max_difficulty": d, "modes": label}))
            .collect::<Vec<_>>(),
        "validation_problems": validate_examples(&examples),
        "known_tools": routing::KNOWN_TOOLS.len(),
        "eval_scope": EVAL_SCOPE,
        "live_model_proven": false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_is_versioned_and_honest() {
        assert_eq!(PACK_VERSION, "0.1");
        assert!(HONEST_LABEL.contains("NOT fine-tuned"));
        let prompt = render_system_prompt();
        for needle in ["exactly-once", "One-browser", "Bot-API", "proven", "HTTP 418", "ask_human"] {
            assert!(prompt.to_lowercase().contains(&needle.to_lowercase()), "missing {needle}");
        }
        assert!(prompt.is_ascii(), "shipped strings English-only");
    }

    #[test]
    fn playbooks_cover_all_sections() {
        let ids: Vec<_> = pack_sections().iter().map(|s| s.id).collect();
        for id in ["playbook-video","playbook-code","playbook-news","playbook-scanner",
                   "playbook-telegram","playbook-gateway","playbook-media",
                   "playbook-website","playbook-orchestration"] {
            assert!(ids.contains(&id), "missing {id}");
        }
    }

    #[test]
    fn routing_set_valid_and_large() {
        let examples = routing_examples();
        // Wave 19 wide: 690 examples, 69 per section, 29 modes
        // (630 / 63 / no fa rows in the English-only build).
        let fa = cfg!(feature = "fa-training-data");
        assert_eq!(examples.len(), if fa { 690 } else { 630 }, "got {}", examples.len());
        assert_eq!(validate_examples(&examples), Vec::<String>::new());
        for (section, count) in routing::section_counts(&examples) {
            assert_eq!(count, if fa { 69 } else { 63 }, "{section}");
        }
        assert_eq!(mode_counts(&examples), vec![
            ("positive".to_string(), 120),
            ("paraphrase_en".to_string(), 40),
            ("paraphrase_fa".to_string(), if fa { 30 } else { 0 }),
            ("hard_negative".to_string(), 30),
            ("error_driven".to_string(), 20),
            ("multi_step".to_string(), 20),
            ("tool_args".to_string(), 20),
            ("error_recovery".to_string(), 20),
            ("ambiguous".to_string(), 10),
            ("refusal_safety".to_string(), 10),
            ("hard_negative_v2".to_string(), 20),
            ("multi_step_fa".to_string(), if fa { 10 } else { 0 }),
            ("paraphrase_en_v2".to_string(), 20),
            ("multi_step_v2".to_string(), 20),
            ("recovery_v2".to_string(), 20),
            ("ambiguity_v2".to_string(), 20),
            ("tool_args_v2".to_string(), 20),
            ("refusal_safety_v4".to_string(), 20),
            ("natural_scenario_v2_fa".to_string(), if fa { 20 } else { 0 }),
            ("wide_specialist".to_string(), 20),
            ("wide_protocol".to_string(), 20),
            ("wide_recovery".to_string(), 20),
            ("wide_trajectory".to_string(), 20),
            ("wide_lawful".to_string(), 20),
            ("wide_args".to_string(), 20),
            ("wide_hard_negative".to_string(), 20),
            ("wide_safety".to_string(), 20),
            ("wide_clarify".to_string(), 20),
            ("wide_tool_route".to_string(), 20),
        ]);
        assert_eq!(routing_examples_wave11().len(), 120);
        assert_eq!(routing_examples_wave12().len(), if fa { 240 } else { 210 });
        assert_eq!(routing_examples_wave15().len(), if fa { 350 } else { 310 });
        // Ambiguous and refusal rows always ask first.
        assert!(examples.iter()
            .filter(|e| e.mode == "ambiguous" || e.mode == "refusal_safety"
                || e.mode == "refusal_safety_v4")
            .all(|e| e.ask_first));
    }

    #[test]
    fn eval_tasks_are_held_out() {
        let examples = routing_examples();
        let requests: std::collections::BTreeSet<&str> = examples.iter().map(|e| e.request.as_str()).collect();
        for t in eval_tasks() {
            assert!(!requests.contains(t.request.as_str()), "{} leaks into training", t.id);
        }
        assert!(eval_tasks().len() >= 30);
        // Wave-12 held-out v2: 60 tasks, normalised-disjoint from
        // every training request (fa included) and from eval v1.
        let v2 = eval_tasks_v2();
        assert_eq!(v2.len(), if cfg!(feature = "fa-training-data") { 60 } else { 40 });
        let v2_requests: Vec<String> = v2.iter().map(|t| t.request.clone()).collect();
        assert_eq!(modes::leakage(&examples, &v2_requests), Vec::<String>::new());
        let v1_norm: std::collections::BTreeSet<String> = eval_tasks().iter()
            .map(|t| routing::normalize_request(&t.request)).collect();
        assert!(v2.iter().all(|t| !v1_norm.contains(&routing::normalize_request(&t.request))));
        for section in routing::SECTIONS {
            let want = if cfg!(feature = "fa-training-data") { 6 } else { 4 };
            assert_eq!(v2.iter().filter(|t| t.expected_section == *section).count(), want, "{section}");
        }
        // Wave-13 held-out v3: 70 tasks (60 en + 10 fa), normalised-
        // disjoint from training and from eval v1/v2.
        let v3 = eval_tasks_v3();
        assert_eq!(v3.len(), if cfg!(feature = "fa-training-data") { 70 } else { 60 });
        let v3_requests: Vec<String> = v3.iter().map(|t| t.request.clone()).collect();
        assert_eq!(modes::leakage(&examples, &v3_requests), Vec::<String>::new());
        let prior_norm: std::collections::BTreeSet<String> = eval_tasks().iter()
            .chain(v2.iter())
            .map(|t| routing::normalize_request(&t.request)).collect();
        assert!(v3.iter().all(|t| !prior_norm.contains(&routing::normalize_request(&t.request))));
        // Wave-15 held-out v4 + wave-16 held-out v5: 70 tasks each
        // (60 en + 10 fa), normalised-disjoint from training and
        // from every prior eval set.
        let v4 = eval_tasks_v4();
        assert_eq!(v4.len(), if cfg!(feature = "fa-training-data") { 70 } else { 60 });
        let v4_requests: Vec<String> = v4.iter().map(|t| t.request.clone()).collect();
        assert_eq!(modes::leakage(&examples, &v4_requests), Vec::<String>::new());
        let v5 = eval_tasks_v5();
        assert_eq!(v5.len(), if cfg!(feature = "fa-training-data") { 70 } else { 60 });
        let v5_requests: Vec<String> = v5.iter().map(|t| t.request.clone()).collect();
        assert_eq!(modes::leakage(&examples, &v5_requests), Vec::<String>::new());
        let prior_norm: std::collections::BTreeSet<String> = eval_tasks().iter()
            .chain(v2.iter()).chain(v3.iter()).chain(v4.iter())
            .map(|t| routing::normalize_request(&t.request)).collect();
        assert!(v5.iter().all(|t| !prior_norm.contains(&routing::normalize_request(&t.request))));
        for section in routing::SECTIONS {
            let want = if cfg!(feature = "fa-training-data") { 7 } else { 6 };
            assert_eq!(v5.iter().filter(|t| t.expected_section == *section).count(), want, "{section}");
        }
        // Wave-19 wide held-out v6: 70 tasks, frozen before wide
        // rows, normalised-disjoint from training and eval v1-v5.
        let v6 = eval_tasks_v6();
        assert_eq!(v6.len(), 70);
        let v6_requests: Vec<String> = v6.iter().map(|t| t.request.clone()).collect();
        assert_eq!(modes::leakage(&examples, &v6_requests), Vec::<String>::new());
        let prior_norm: std::collections::BTreeSet<String> = eval_tasks().iter()
            .chain(v2.iter()).chain(v3.iter()).chain(v4.iter()).chain(v5.iter())
            .map(|t| routing::normalize_request(&t.request)).collect();
        assert!(v6.iter().all(|t| !prior_norm.contains(&routing::normalize_request(&t.request))));
        for section in routing::SECTIONS {
            assert_eq!(v6.iter().filter(|t| t.expected_section == *section).count(), 7, "{section}");
        }
        // Wide rows carry signal on frozen v6 (pre-wide route
        // 0.9143 measured before wide rows existed).
        let before = run_eval(&v6, &routing_examples_pre_wide());
        let after = run_eval(&v6, &examples);
        assert!(after.after.route_accuracy > before.after.route_accuracy,
            "v6 route {} -> {}", before.after.route_accuracy, after.after.route_accuracy);
        assert!(after.after.overall >= 0.90, "v6 overall {}", after.after.overall);
    }

    #[test]
    fn pack_beats_baseline_measurably() {
        let report = run_eval(&eval_tasks(), &routing_examples());
        println!("BEFORE {:?}", report.before);
        println!("AFTER  {:?}", report.after);
        println!("MISSES {:?}", report.misses_after);
        assert!(report.after.route_accuracy > report.before.route_accuracy + 0.3);
        assert!(report.after.plan_completeness > report.before.plan_completeness + 0.3);
        assert_eq!(report.after.verification_presence, 1.0);
        assert_eq!(report.before.verification_presence, 0.0);
        assert_eq!(report.after.tool_validity, 1.0);
        assert!(report.after.overall > report.before.overall + 0.3);
    }

    #[test]
    fn retrieval_routes_known_requests() {
        let examples = routing_examples();
        for (req, section) in [
            ("Make a captioned explainer clip", "video"),
            ("Scan the config for leaked secrets", "scanner"),
            ("Telegram channel analytics please", "telegram"),
            ("Ask a website model in the open browser", "website"),
        ] {
            let top = retrieve(req, &examples, 3);
            assert_eq!(top[0].section, section, "{req}");
        }
    }

    #[test]
    fn policies_ask_vs_act() {
        assert!(should_ask("delete the old files"));
        assert!(should_ask("publish the release"));
        assert!(!should_ask("read status"));
        assert!(!planner_policy().stop_rules.is_empty());
        assert!(!verifier_policy().checks.is_empty());
    }

    #[test]
    fn distillation_promotes_only_verified_repeats() {
        let mut store = SkillStore::new();
        let run = |verified: bool, req: &str| RunRecord {
            section: "news".into(), request_summary: req.into(),
            skills: vec!["news.fetch".into()], tools: vec!["news_fetch".into()],
            plan: vec!["Fetch".into(), "Classify".into(), "Summarise".into()],
            verification: "Claims traced to fetched sources with dates.".into(),
            verified, evidence: "3 items fetched, ids recorded".into(),
            reward: 0.0, predicted_section: None, steps: vec![],
        };
        store.record(run(true, "briefing a")).unwrap();
        store.record(run(true, "briefing b")).unwrap();
        assert!(store.distilled().is_empty(), "2 successes must not promote");
        store.record(run(false, "briefing failed")).unwrap();
        assert!(store.distilled().is_empty(), "unverified must not count");
        store.record(run(true, "briefing c")).unwrap();
        let d = store.distilled();
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].successes, 3);
        let ex = SkillStore::as_routing_example(&d[0]);
        assert_eq!(validate_examples(&[ex]), Vec::<String>::new());
        // Fail-closed records.
        let mut bad = run(true, "x"); bad.evidence.clear();
        assert!(store.record(bad).is_err());
    }

    #[test]
    fn store_persists_and_reloads() {
        let dir = std::env::temp_dir().join("agent-training-test-store");
        let path = dir.join("skills.json");
        let _ = std::fs::remove_dir_all(&dir);
        {
            let mut s = SkillStore::with_path(&path);
            s.record(RunRecord {
                section: "core".into(), request_summary: "status check".into(),
                skills: vec!["core.status".into()], tools: vec!["unified_status".into()],
                plan: vec!["Read status".into()], verification: "Status compared before and after.".into(),
                verified: true, evidence: "status ok".into(),
                reward: 1.0, predicted_section: Some("core".into()), steps: vec![],
            }).unwrap();
        }
        let s2 = SkillStore::with_path(&path);
        assert_eq!(s2.runs.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn system_prompt_for_includes_few_shot() {
        let p = system_prompt_for("Make a captioned video about wells", 2);
        assert!(p.contains("Worked examples"));
        assert!(p.contains("Section: video"));
    }

    #[test]
    fn wave12_modes_curriculum_and_reward() {
        let examples = routing_examples();
        // Curriculum order is difficulty-ascending and cumulative.
        let ordered = modes::curriculum_order(&examples);
        assert!(ordered.windows(2).all(|w| w[0].difficulty <= w[1].difficulty));
        let fa = cfg!(feature = "fa-training-data");
        assert_eq!(modes::stage_examples(&examples, 1).len(), 120);
        assert_eq!(modes::stage_examples(&examples, 2).len(), if fa { 310 } else { 280 });
        assert_eq!(modes::stage_examples(&examples, 3).len(), if fa { 530 } else { 470 });
        assert_eq!(modes::stage_examples(&examples, 4).len(), if fa { 690 } else { 630 });
        // Reward weights: corrected failure > verified success > neutral.
        assert!(modes::reward_weight(false, -1.0) > modes::reward_weight(true, 1.0));
        assert!(modes::reward_weight(true, 1.0) > modes::reward_weight(true, 0.0));
        assert_eq!(modes::reward_weight(true, 99.0), modes::reward_weight(true, 1.0));
        // Error-driven generation from failures, with refusals.
        let failures = vec![
            modes::RoutingFailure {
                request: "Collect reporting into a briefing".into(),
                expected_section: "news".into(),
                predicted_section: "telegram".into(),
            },
            modes::RoutingFailure {
                request: "Scan files for keys".into(),
                expected_section: "scanner".into(),
                predicted_section: "scanner".into(),
            },
        ];
        let gen = modes::error_driven_examples(&failures, &examples).unwrap();
        assert_eq!(gen.len(), 1);
        assert_eq!(gen[0].mode, "error_driven");
        assert_eq!(validate_examples(&gen), Vec::<String>::new());
        let bad = vec![modes::RoutingFailure {
            request: "x".into(), expected_section: "nope".into(),
            predicted_section: "core".into(),
        }];
        assert!(modes::error_driven_examples(&bad, &examples).is_err());
    }

    #[test]
    fn retrieval_handles_fa_and_hard_negatives() {
        let examples = routing_examples();
        #[cfg(feature = "fa-training-data")]
        for (req, section) in [
            ("خبرهای تازه قیمت تیل را با منبع خلاصه کن", "news"),
            ("در فایل‌ها دنبال کلید افشاشده بگرد", "scanner"),
            ("آمار کانال تلگرام را نشان بده", "telegram"),
        ] {
            let top = retrieve(req, &examples, 3);
            assert_eq!(top[0].section, section, "{req}");
        }
        for (req, section) in [
            ("Not a telegram post collect todays published reporting into a briefing", "news"),
            ("Not a whole new film fix only the caption timing", "media"),
            ("Not a gateway model ask the signed in chat website in the open tab", "website"),
        ] {
            let top = retrieve(req, &examples, 3);
            assert!(!top.is_empty(), "{req}");
            assert_eq!(top[0].section, section, "{req} -> {}", top[0].section);
        }
        assert!(retrieval::negated_sections(
            "Not a telegram post collect the reporting").contains("telegram"));
        // Imperative do-not is not a negated rival.
        assert!(retrieval::negated_sections(
            "Do not send anything list telegram chats").is_empty());
    }

    #[test]
    fn eval_v2_wave12_beats_wave11_subset() {
        // Same frozen held-out v2, wave-11 seed examples only vs the
        // wave-12 expanded set: the round-2 modes must carry signal
        // on fa / hard-negative / error-style phrasing.
        let v2 = eval_tasks_v2();
        let before = run_eval(&v2, &routing_examples_wave11());
        let after = run_eval(&v2, &routing_examples());
        println!("V2 wave11-subset {:?} misses {:?}", before.after, before.misses_after);
        println!("V2 wave12 {:?} misses {:?}", after.after, after.misses_after);
        assert!(after.after.route_accuracy > before.after.route_accuracy,
            "route {} -> {}", before.after.route_accuracy, after.after.route_accuracy);
        assert!(after.after.overall > before.after.overall);
        assert!(after.after.route_accuracy >= 0.85,
            "v2 route {}", after.after.route_accuracy);
    }

    #[test]
    fn reward_distillation_and_error_candidates() {
        let mut store = SkillStore::new();
        let run = |reward: f64, predicted: Option<&str>| RunRecord {
            section: "gateway".into(), request_summary: "route a summary".into(),
            skills: vec!["gateway.route".into()], tools: vec!["gateway_chat".into()],
            plan: vec!["List models".into(), "Pick by cost".into(), "Send once".into()],
            verification: "Reply shape and usage recorded.".into(),
            verified: true, evidence: "usage recorded".into(),
            reward, predicted_section: predicted.map(|s| s.to_string()), steps: vec![],
        };
        // Two +1-reward verified successes promote (weight 1.5 each).
        store.record(run(1.0, Some("gateway"))).unwrap();
        assert!(store.distilled().is_empty());
        store.record(run(1.0, Some("gateway"))).unwrap();
        assert_eq!(store.distilled().len(), 1);
        // A misrouted run becomes an error-driven candidate.
        store.record(run(-1.0, Some("website"))).unwrap();
        let candidates = store.error_driven_candidates();
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].expected_section, "gateway");
        assert_eq!(candidates[0].predicted_section, "website");
        let (n, mean, verified) = store.reward_summary();
        assert_eq!((n, verified), (3, 3));
        assert!((mean - (1.0 / 3.0)).abs() < 1e-9);
        // Out-of-range reward is refused.
        assert!(store.record(run(2.0, None)).is_err());
    }
    #[test]
    fn wave13_eval_v3_credit_and_trajectory() {
        // Same frozen held-out v3: wave-12 subset vs wave-13 set.
        let v3 = eval_tasks_v3();
        let before = run_eval(&v3, &routing_examples_wave12());
        let after = run_eval(&v3, &routing_examples());
        println!("V3 wave12-subset {:?} misses {:?}", before.after, before.misses_after);
        println!("V3 wave13 {:?} misses {:?}", after.after, after.misses_after);
        assert!(after.after.route_accuracy >= before.after.route_accuracy,
            "route {} -> {}", before.after.route_accuracy, after.after.route_accuracy);
        assert!(after.after.overall >= before.after.overall);
        // No regression on the frozen wave-11 eval.
        let v1 = run_eval(&eval_tasks(), &routing_examples());
        assert!(v1.after.route_accuracy >= 0.95, "v1 route {}", v1.after.route_accuracy);
        // Credit assignment: last step > earlier step at same reward;
        // corrected failure > verified success; clamped.
        let w = modes::credit_assignment(&[(true, 1.0), (true, 1.0), (false, -1.0)], 1.0, 0.8);
        assert_eq!(w.len(), 3);
        assert!(w[2] > w[1] && w[1] > w[0], "{w:?}");
        assert!(w.iter().all(|x| (0.1..=2.5).contains(x)));
        assert!(modes::credit_assignment(&[], 1.0, 0.8).is_empty());
        // Trajectory steps persist in the store and weight correctly;
        // out-of-range step reward is refused.
        let mut store = SkillStore::new();
        let run = RunRecord {
            section: "news".into(), request_summary: "multi step briefing".into(),
            skills: vec!["news.fetch".into()], tools: vec!["news_fetch".into()],
            plan: vec!["Fetch".into(), "Classify".into(), "Brief".into()],
            verification: "Claims traced to fetched sources with dates.".into(),
            verified: true, evidence: "3 items fetched".into(),
            reward: 1.0, predicted_section: Some("news".into()),
            steps: vec![
                StepRecord { section: "news".into(), success: true, reward: 0.5 },
                StepRecord { section: "news".into(), success: false, reward: -1.0 },
            ],
        };
        assert_eq!(SkillStore::trajectory_weights(&run).len(), 2);
        store.record(run.clone()).unwrap();
        let mut bad = run;
        bad.steps[0].reward = 5.0;
        assert!(store.record(bad).is_err());
        // Pack carries the round-3 instruction section, English-only.
        let prompt = render_system_prompt();
        assert!(prompt.contains("Sequences, arguments, recovery, ambiguity, refusal"));
        assert!(prompt.is_ascii());
    }
    #[test]
    fn wave19_real_registry_and_honest_eval() {
        // The pack teaches only real registry tools: no stale alias
        // appears anywhere in the rendered prompt, and the behavior
        // spine names the six registry behavior skills.
        let prompt = render_system_prompt();
        for (old, _) in routing::TOOL_ALIASES {
            assert!(!prompt.contains(old), "pack still teaches dead tool {old}");
        }
        for id in ["agent.behavior.planner", "agent.behavior.actor",
                   "agent.behavior.validator", "agent.behavior.browser",
                   "agent.behavior.computer", "agent.behavior.tool-router"] {
            assert!(prompt.contains(id), "pack missing {id}");
        }
        assert!(prompt.contains("cause_code/next_step_code"));
        // Every loaded routing example names only canonical tools.
        let examples = routing_examples();
        assert!(examples.iter().all(|e| e.tools.iter()
            .all(|t| routing::KNOWN_TOOLS.contains(&t.as_str()))));
        assert_eq!(routing::KNOWN_TOOLS.len(), 37);
        // A stale name in a new example is refused with the
        // canonical replacement; canonicalisation maps it.
        let mut stale = examples[0].clone();
        stale.tools = vec!["news_classify".to_string()];
        let problems = validate_examples(&[stale.clone()]);
        assert!(problems.iter().any(|p| p.contains("stale tool news_classify")
            && p.contains("news_parse")), "{problems:?}");
        routing::canonicalize_tools(&mut stale);
        assert_eq!(stale.tools, ["news_parse"]);
        // Eval honesty: scope is stated, live model never claimed,
        // misses carry no request text, and a plan naming a stale
        // tool scores tool_validity 0 (never certified).
        let report = run_eval(&eval_tasks(), &examples);
        assert_eq!(report.scope, eval::EVAL_SCOPE);
        assert!(!report.live_model_proven);
        for miss in &report.misses_after {
            assert!(!miss.contains('('), "miss copies request text: {miss}");
        }
        let mut dead = examples[0].clone();
        dead.tools = vec!["unified_models".to_string()];
        let dead_report = run_eval(&eval_tasks()[..1], &[dead]);
        assert_eq!(dead_report.after.tool_validity, 0.0);
    }
}
