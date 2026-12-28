//! Regression tests for the 2026-12-26 bug-hunt cycle (skills crate).

use serde_json::json;
use std::sync::Arc;
use unified_skills::matrix_coverage::{execute_equivalent, resolve, CoverageGate};
use unified_skills::seed::default_registry;
use unified_skills::{
    search_synonyms, ClosureSkill, ExecutionKind, Port, PortType, Registry, Skill,
    SkillDescriptor,
};

fn call(id: &str, input: serde_json::Value) -> serde_json::Value {
    default_registry().call(id, &input).unwrap()
}

#[test]
fn count_occurrences_overlapping_multibyte_does_not_panic() {
    // Overlapping advance was `at + 1` byte, landing inside a
    // multibyte char and panicking on the next slice.
    let out = call(
        "text.count-occurrences",
        json!({"text": "ééé", "needle": "éé", "overlapping": true}),
    );
    assert_eq!(out["result"]["count"], 2);
    assert_eq!(out["result"]["positions"], json!([0, 2]));
}

#[test]
fn count_occurrences_case_insensitive_positions_are_original_offsets() {
    // Lowercasing changes byte length: U+0130 (2 bytes) expands to
    // "i\u{307}" (3 bytes) and U+212A KELVIN SIGN (3 bytes) shrinks
    // to "k" (1 byte). Positions must be byte offsets into the
    // original text, not into the lowercased haystack.
    // Expanding: second match starts at original byte 2, not 3.
    let out = call(
        "text.count-occurrences",
        json!({"text": "\u{130}\u{130}", "needle": "i", "case_insensitive": true}),
    );
    assert_eq!(out["result"]["count"], 2);
    assert_eq!(out["result"]["positions"], json!([0, 2]));
    // Shrinking: the plain "k" sits at original byte 3, not 1.
    let out = call(
        "text.count-occurrences",
        json!({"text": "\u{212a}kK", "needle": "k", "case_insensitive": true}),
    );
    assert_eq!(out["result"]["count"], 3);
    assert_eq!(out["result"]["positions"], json!([0, 3, 4]));
    // Mixed prefix before the match, overlapping mode.
    let out = call(
        "text.count-occurrences",
        json!({"text": "x\u{130}I", "needle": "i", "case_insensitive": true, "overlapping": true}),
    );
    assert_eq!(out["result"]["positions"], json!([1, 3]));
    // Case-sensitive positions are unchanged.
    let out = call(
        "text.count-occurrences",
        json!({"text": "\u{212a}kK", "needle": "k"}),
    );
    assert_eq!(out["result"]["positions"], json!([3]));
}

#[test]
fn glob_double_star_crosses_directories_at_end_and_alone() {
    for (pattern, path, want) in [
        ("src/**", "src/media/render.rs", true),
        ("src/**", "src/top.rs", true),
        ("src/**", "other/top.rs", false),
        ("**", "a/b/c.txt", true),
        ("src/**/*.rs", "src/media/render.rs", true),
        ("src/*.rs", "src/media/render.rs", false),
        ("src/*.rs", "src/top.rs", true),
    ] {
        let out = call("code.glob-match", json!({"pattern": pattern, "path": path}));
        assert_eq!(out["result"]["matches"], want, "{pattern} vs {path}");
    }
}

#[test]
fn glob_many_stars_stays_fast() {
    // Unmemoized recursion is exponential on patterns like this.
    let pattern = "*a*a*a*a*a*a*a*a*b";
    let path = "a".repeat(40);
    let out = call("code.glob-match", json!({"pattern": pattern, "path": path}));
    assert_eq!(out["result"]["matches"], false);
}

#[test]
fn search_synonyms_are_case_insensitive() {
    assert!(search_synonyms("Databases").contains(&"table"));
    assert!(search_synonyms("MOVIE").contains(&"video"));
    assert!(search_synonyms("unrelatedword").is_empty());
}

fn native_skill(id: &str, name: &str, tags: &[&str]) -> Arc<dyn Skill> {
    Arc::new(ClosureSkill::new(
        SkillDescriptor {
            id: id.into(),
            name: name.into(),
            category: "test".into(),
            description: "test skill".into(),
            inputs: vec![Port::opt("args", PortType::Json, "args")],
            outputs: vec![Port::req("result", PortType::Json, "result")],
            tags: tags.iter().map(|t| t.to_string()).collect(),
            version: "0.1".into(),
            execution: ExecutionKind::Native,
            tested: true,
            variant_family: None,
            example_input: Some(json!({})),
        },
        |_| Ok(json!({"result": {}})),
    ))
}

#[test]
fn matrix_resolve_tie_break_is_deterministic_first_registered() {
    // Two native skills tie on token score for a Matrix id; the
    // winner must not depend on HashMap iteration order.
    let mut registry = Registry::new();
    registry
        .register(native_skill("test.secret-scanner", "Secret scanner", &["secret", "scanner"]))
        .unwrap();
    registry
        .register(native_skill("test.scanner-secret", "Scanner secret", &["scanner", "secret"]))
        .unwrap();
    for _ in 0..50 {
        let m = resolve(&registry, "skills/security/secret-scanner").unwrap();
        assert_eq!(m.equivalent_id.as_deref(), Some("test.secret-scanner"));
    }
}

#[test]
fn matrix_resolve_does_not_reuse_stale_index_for_new_registry() {
    // A dropped registry and a new one of the same length must not
    // share the cached descriptor index (pointer-reuse hazard).
    {
        let mut a = Registry::new();
        a.register(native_skill("test.secret-scanner", "Secret scanner", &["secret", "scanner"]))
            .unwrap();
        let m = resolve(&a, "skills/security/secret-scanner").unwrap();
        assert_eq!(m.equivalent_id.as_deref(), Some("test.secret-scanner"));
    }
    let mut b = Registry::new();
    b.register(native_skill("test.other-thing", "Other thing", &["other"])).unwrap();
    let m = resolve(&b, "skills/security/secret-scanner").unwrap();
    assert_ne!(m.equivalent_id.as_deref(), Some("test.secret-scanner"));
}

#[test]
fn execute_equivalent_rejects_non_object_input() {
    // A non-object caller input was silently ignored and the
    // example input ran instead, pretending the caller's data ran.
    let registry = default_registry();
    let gate = CoverageGate::default();
    let err = execute_equivalent(
        &registry,
        &gate,
        "skills/security/secret-scanner",
        &json!("not an object"),
    )
    .unwrap_err();
    assert_eq!(err.kind, "invalid_input");
}
