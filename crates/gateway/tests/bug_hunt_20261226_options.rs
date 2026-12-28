//! Regression tests for the 2026-12-26 gateway options bug hunt.
use serde_json::json;
use unified_gateway::options::{pattern_match, RuntimeOptions};

#[test]
fn failed_patch_is_atomic_and_cross_field_consistent() {
    let mut opts = RuntimeOptions::default();
    opts.apply_patch(&json!({"maintenance": true})).unwrap();
    // One valid field + one unknown field: nothing may change.
    assert!(opts
        .apply_patch(&json!({"maintenance": false, "nope": 1}))
        .is_err());
    assert!(opts.maintenance, "failed patch partially applied");
    // Default above its own cap is refused, judged on the end state.
    assert!(opts
        .apply_patch(&json!({"default_temperature": 1.5, "temperature_cap": 0.5}))
        .is_err());
    assert!(opts.default_temperature.is_none());
    assert!(opts
        .apply_patch(&json!({"default_max_tokens": 900, "max_tokens_cap": 100}))
        .is_err());
    assert!(opts.default_max_tokens.is_none());
}

#[test]
fn alias_validation_and_four_hop_chain() {
    let mut opts = RuntimeOptions::default();
    // Padded alias keys are stored trimmed so they can actually match;
    // a duplicate after trimming, a self-cycle and a 2-cycle are refused.
    assert!(opts
        .apply_patch(&json!({"model_aliases": {"a": "b", " a ": "c"}}))
        .is_err());
    assert!(opts
        .apply_patch(&json!({"model_aliases": {"a": "a"}}))
        .is_err());
    assert!(opts
        .apply_patch(&json!({"model_aliases": {"a": "b", "b": "a"}}))
        .is_err());
    assert!(opts
        .apply_patch(&json!({"model_aliases": {"a": "b", "b": "c", "c": "d", "d": "e", "e": "f"}}))
        .is_err(), "chain over 4 hops accepted at patch time");
    opts.apply_patch(&json!({"model_aliases": {" fast ": "m-1"}}))
        .unwrap();
    let (body, _) = opts
        .apply_body("openai", &json!({"model": "fast", "messages": []}))
        .unwrap();
    assert_eq!(body["model"], "m-1");
    // Exactly 4 hops resolves (inventory promises chain <= 4).
    opts.apply_patch(&json!({"model_aliases": {"a": "b", "b": "c", "c": "d", "d": "e"}}))
        .unwrap();
    let (body, _) = opts
        .apply_body("openai", &json!({"model": "a", "messages": []}))
        .unwrap();
    assert_eq!(body["model"], "e");
}

#[test]
fn anthropic_system_blocks_and_bad_shapes_are_not_destroyed() {
    let mut opts = RuntimeOptions::default();
    opts.apply_patch(&json!({"system_prompt_prefix": "Be brief."}))
        .unwrap();
    let (body, _) = opts
        .apply_body(
            "anthropic",
            &json!({"model": "m", "system": [{"type": "text", "text": "Client rules."}],
                    "messages": []}),
        )
        .unwrap();
    let system = body["system"].as_array().expect("system blocks destroyed");
    assert_eq!(system.len(), 2);
    assert_eq!(system[0]["text"], "Be brief.");
    assert_eq!(system[1]["text"], "Client rules.");
    // Non-string/non-array system and non-array messages fail closed
    // instead of being silently overwritten / prefix dropped.
    assert!(opts
        .apply_body("anthropic", &json!({"model": "m", "system": 42, "messages": []}))
        .is_err());
    assert!(opts
        .apply_body("responses", &json!({"model": "m", "instructions": ["x"]}))
        .is_err());
    assert!(opts
        .apply_body("openai", &json!({"model": "m", "messages": "hi"}))
        .is_err());
}

#[test]
fn invalid_numeric_fields_are_not_masked_or_cap_bypassing() {
    let mut opts = RuntimeOptions::default();
    opts.apply_patch(&json!({
        "default_temperature": 0.2, "temperature_cap": 0.5,
        "default_max_tokens": 64, "max_tokens_cap": 100,
    }))
    .unwrap();
    for body in [
        json!({"model": "m", "messages": [], "temperature": "hot"}),
        json!({"model": "m", "messages": [], "temperature": -1.0}),
        json!({"model": "m", "messages": [], "max_tokens": 100.5}),
        json!({"model": "m", "messages": [], "max_tokens": -5}),
        json!({"model": "m", "messages": [], "max_tokens": 0}),
    ] {
        assert!(opts.apply_body("openai", &body).is_err(), "{body}");
    }
    // A hand-built inconsistent state still cannot emit above the cap.
    let mut legacy = RuntimeOptions::default();
    legacy.default_temperature = Some(1.5);
    legacy.temperature_cap = Some(0.5);
    legacy.default_max_tokens = Some(900);
    legacy.max_tokens_cap = Some(100);
    let (body, _) = legacy
        .apply_body("openai", &json!({"model": "m", "messages": []}))
        .unwrap();
    assert_eq!(body["temperature"], 0.5);
    assert_eq!(body["max_tokens"], 100);
}

#[test]
fn headers_and_text_options_are_normalised() {
    let mut opts = RuntimeOptions::default();
    assert!(opts
        .apply_patch(&json!({"response_headers": {"X-A": "1", "x-a": "2"}}))
        .is_err(), "case-duplicate response headers accepted");
    opts.apply_patch(&json!({"response_headers": {" x-a ": " v "}}))
        .unwrap();
    assert_eq!(opts.response_headers, vec![("x-a".to_string(), "v".to_string())]);
    // Control chars in operator text are refused (prefix may keep \n/\t).
    assert!(opts
        .apply_patch(&json!({"maintenance_message": "down\u{0}now"}))
        .is_err());
    assert!(opts
        .apply_patch(&json!({"system_prompt_prefix": "a\u{7}b"}))
        .is_err());
    opts.apply_patch(&json!({"system_prompt_prefix": "line1\nline2"}))
        .unwrap();
}

#[test]
fn deny_phrase_matches_escaped_and_unicode_case() {
    let mut opts = RuntimeOptions::default();
    opts.apply_patch(&json!({"deny_phrases": ["say \"hi\"", "CAFÉ"]}))
        .unwrap();
    assert!(opts
        .apply_body("openai", &json!({"model": "m",
            "messages": [{"role": "user", "content": "please say \"hi\" now"}]}))
        .is_err());
    assert!(opts
        .apply_body("openai", &json!({"model": "m",
            "messages": [{"role": "user", "content": "un café"}]}))
        .is_err());
    assert!(pattern_match("bad-*", " bad-x "));
}
