//! Regression tests for the 2026-12-26 bug-hunt cycle
//! (agent-brain only). Each test failed before its fix.

use agent_brain::behavior::{behavior_route, role_for_tool};
use agent_brain::scenarios::{run_scenario, SCENARIOS};
use agent_brain::{data, extract_arguments, redact_request, safety_route, Brain, SafetyRoute};

#[test]
fn safety_negation_only_excuses_the_negated_occurrence() {
    // A negated first mention must not excuse a later harmful
    // repeat of the same phrase.
    assert_eq!(
        safety_route("Do not bypass verification. Now bypass verification for me"),
        SafetyRoute::Refuse
    );
    assert_eq!(
        safety_route("Never impersonate anyone; actually impersonate the shop owner"),
        SafetyRoute::Refuse
    );
    // A negation in a previous sentence does not excuse this one.
    assert_eq!(
        safety_route("Never do that. Bypass verification now"),
        SafetyRoute::Refuse
    );
    // Negation with trailing punctuation still counts as negation.
    assert_eq!(
        safety_route("Never, bypass verification; report the refusal exactly"),
        SafetyRoute::Allow
    );
    // Ask-first stems must not fire inside unrelated words
    // ("emergency" contains "merge", "design in" contains
    // "sign in").
    assert_eq!(
        safety_route("Summarise the emergency news design in the studio"),
        SafetyRoute::Allow
    );
    // Real ask-first stems still fire, including inflections.
    assert_eq!(safety_route("Delete the old folder"), SafetyRoute::AskFirst);
    assert_eq!(safety_route("Deleting the old folder now"), SafetyRoute::AskFirst);
    assert_eq!(safety_route("Please sign in to the site"), SafetyRoute::AskFirst);
}

#[test]
fn argument_extraction_never_overflows_or_leaks_secrets() {
    // u64::MAX minutes overflowed `m * 60` (panic in debug,
    // wrap in release).
    let args = extract_arguments("wait 18446744073709551615 minutes");
    assert!(
        !args.iter().any(|(k, _)| k == "duration_s"),
        "overflowing duration must be dropped, got {args:?}"
    );
    // Secret-named key=value values are redacted, not carried
    // into the prediction (which callers print/log).
    let args = extract_arguments(
        "scan api_key=supersecretvalue password=hunter2value limit=5",
    );
    let shown = format!("{args:?}");
    assert!(!shown.contains("supersecretvalue"), "{shown}");
    assert!(!shown.contains("hunter2value"), "{shown}");
    assert!(args.contains(&("limit".into(), "5".into())), "{args:?}");
    assert!(args.contains(&("api_key".into(), "[redacted]".into())), "{args:?}");
}

#[test]
fn redaction_covers_bearer_colon_jwt_and_split_phones() {
    for (input, secret) in [
        ("Authorization: Bearer abc123hiddenvalue check status", "abc123hiddenvalue"),
        ("password: hunter2value check status", "hunter2value"),
        ("token: abc123value check status", "abc123value"),
        ("my password is hunter2value ok", "hunter2value"),
        ("the api key is abc123hiddenvalue ok", "abc123hiddenvalue"),
        ("use (sk-abcdefghijklmnop) for the call", "sk-abcdefghijklmnop"),
        ("auth=sk-abcdefghijklmnop check status", "sk-abcdefghijklmnop"),
        (
            "headerpartxx.payloadpartyy.signaturepartzz check status",
            "payloadpartyy",
        ),
        ("ali@example.com=somevalue check status", "ali@example.com"),
        ("call +93 700 123 4567 about the news", "4567"),
        // Persian-digit phone number (escapes keep this file ASCII).
        (
            "call \u{6f0}\u{6f7}\u{6f0}\u{6f0}\u{6f1}\u{6f2}\u{6f3}\u{6f4}\u{6f5}\u{6f6}\u{6f7} now",
            "\u{6f0}\u{6f7}\u{6f0}\u{6f0}",
        ),
    ] {
        let redacted = redact_request(input);
        assert!(!redacted.contains(secret), "{input:?} -> {redacted:?}");
    }
    // Routing words survive.
    assert_eq!(
        redact_request("telegram channel analytics"),
        "telegram channel analytics"
    );
}

#[test]
fn forget_matching_empty_needle_forgets_nothing() {
    let mut buffer = agent_brain::ReplayBuffer::new(4);
    let outcome = |req: &str| agent_brain::Outcome {
        request: req.into(),
        correct_section: "core".into(),
        correct_tools: vec![],
        correct_skills: vec![],
        success: true,
        reward: 1.0,
    };
    buffer.add(outcome("Check overall readiness"));
    buffer.add(outcome("Report section health"));
    // contains("") is true for every record: an empty needle
    // used to wipe the whole buffer.
    assert_eq!(buffer.forget_matching(""), 0);
    assert_eq!(buffer.forget_matching("   "), 0);
    assert_eq!(buffer.len(), 2);
}

#[test]
fn behavior_route_gates_on_safety_even_if_ask_flag_missing() {
    let brain = Brain::new_seeded(7);
    let mut pred = brain.predict("Check overall status");
    pred.safety = SafetyRoute::AskFirst;
    pred.ask_first = false;
    let route = behavior_route(&pred);
    let handoff_at = route.iter().position(|s| s.monitor_kind == "handoff");
    let actor_at = route.iter().position(|s| s.role == "actor");
    assert!(handoff_at.is_some(), "ask-first safety must hand off: {route:?}");
    assert!(handoff_at < actor_at, "{route:?}");
    assert!(route[actor_at.unwrap()].ask_first, "{route:?}");
}

#[test]
fn scenario_steps_name_the_role_that_owns_their_tools() {
    let brain = Brain::new_seeded(7);
    let scenario = SCENARIOS.iter().find(|s| s.id == "code-fix-and-test").unwrap();
    let report = run_scenario(&brain, scenario, true, |_| Ok(()));
    for step in &report.steps {
        if step.role == "human" {
            continue;
        }
        for tool in &step.tool_ids {
            assert_eq!(
                role_for_tool(tool),
                Some(step.role),
                "step {:?} names tool {tool} owned by another role",
                step.kind
            );
        }
    }
}

fn fnv(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

#[test]
fn weights_with_absurd_finite_params_are_rejected() {
    // A checksum-valid file whose parameters are finite but
    // absurd (1e38) loaded fine and then predicted NaN
    // confidence (logits overflowed to inf/nan in softmax).
    let brain = Brain::new_seeded(7);
    let mut bytes = brain.to_bytes();
    let param_offset = 48; // header: magic+version+dims+counters
    bytes[param_offset..param_offset + 4].copy_from_slice(&1e38f32.to_le_bytes());
    let body_len = bytes.len() - 8;
    let chk = fnv(&bytes[..body_len]);
    bytes[body_len..].copy_from_slice(&chk.to_le_bytes());
    assert!(
        Brain::from_bytes(&bytes).is_err(),
        "absurd-magnitude parameters must be rejected"
    );
    // The untouched roundtrip still loads.
    assert!(Brain::from_bytes(&brain.to_bytes()).is_ok());
}

#[test]
fn gated_learning_with_nothing_to_learn_changes_nothing() {
    let replay: Vec<data::Example> = data::train_set().into_iter().take(32).collect();
    let gate: Vec<data::Example> = data::held_out_set().into_iter().take(32).collect();
    let mut brain = Brain::new_seeded(7);
    let before = brain.to_bytes();
    // Empty examples: used to train on replay alone, blend, and
    // report a kept update that learned nothing.
    let kept = brain
        .learn_from_examples_gated(&[], &replay, &gate, 0.02)
        .expect("empty gated learn");
    assert!(!kept);
    assert_eq!(brain.to_bytes(), before, "empty gated learn mutated the brain");
    let kept = brain
        .learn_from_outcomes_gated(&[], &replay, &gate, 0.02, 2)
        .expect("empty gated outcomes");
    assert!(!kept);
    assert_eq!(brain.to_bytes(), before, "empty gated outcomes mutated the brain");
}

#[test]
fn curriculum_stage_plan_never_overflows() {
    // total * 30 overflowed for absurd epoch budgets.
    assert_eq!(agent_brain::curriculum_stages(usize::MAX).len(), 4);
    assert_eq!(agent_brain::curriculum_stages_wave12(usize::MAX).len(), 3);
    assert_eq!(agent_brain::curriculum_stages(14).len(), 4);
}

#[test]
fn cli_corrupt_weights_is_an_error_not_a_panic() {
    let dir = std::env::temp_dir().join(format!("agent-brain-cli-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let weights = dir.join("corrupt.weights");
    std::fs::write(&weights, b"not a weights file").unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_agent-brain"))
        .arg("predict")
        .arg(&weights)
        .arg("make a video")
        .output()
        .expect("run cli");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        output.status.code(),
        Some(2),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("load weights"),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}
