//! Wave 20 lane G: Matrix 2,314 inventory coverage.
use unified_skills::matrix_coverage::{
    coverage_report, execute_equivalent, matrix_skill_ids, resolve, validate_manifest,
    CoverageClass, CoverageGate, SkillStatus, MATRIX_SKILL_COUNT,
};
use unified_skills::seed::default_registry;

#[test]
fn all_2314_ids_unique_mapped_and_executable_except_proposed() {
    let ids = matrix_skill_ids();
    assert_eq!(ids.len(), MATRIX_SKILL_COUNT);
    let registry = default_registry();
    let report = coverage_report(&registry);
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
    assert_eq!(report.total, 2314);
    assert_eq!(report.unique, 2314);
    assert_eq!(report.unmapped, 0, "{report:?}");
    assert_eq!(report.manual_proposed, 4);
    assert_eq!(report.dropped_by_design, 4); // documented, not a deletion blocker
    assert_eq!(report.executable_equivalents, 2310);
    assert_eq!(report.strong_token + report.domain_equivalent, 2310);
    assert_eq!(report.by_source_prefix["skills/intake/sagargupta"], 2020);
    assert_eq!(report.by_source_prefix["skills/intake/scientific"], 125);
    assert_eq!(report.by_source_prefix["skills/intake/marketingskills"], 53);
    // Every row validates under the restored manifest contract.
    for id in &ids {
        let m = resolve(&registry, id).unwrap();
        assert!(validate_manifest(&m).is_empty(), "{id}: {:?}", validate_manifest(&m));
        assert!(!m.permissions.iter().any(|p| p.contains("publish")));
    }
}

#[test]
fn execute_equivalent_runs_native_skill_across_domains() {
    let registry = default_registry();
    let gate = CoverageGate::default();
    for id in [
        "skills/specialist-roles/planner",
        "skills/security/secret-scanner",
        "skills/quality/test-plan",
        "skills/orchestration/dag-optimizer",
        "skills/intake/marketingskills/offers",
        "skills/intake/scientific/protein-structure-prediction",
        "skills/intake/sagargupta/terraform-test",
        "skills/intake/sagargupta/ai-promo-video-maker",
        "skills/repo/repo-search",
        "skills/proof/proof-plan",
    ] {
        // Skip ids not in the inventoried set rather than inventing.
        if !matrix_skill_ids().contains(&id) { continue; }
        let out = execute_equivalent(&registry, &gate, id, &serde_json::json!({})).unwrap();
        assert_eq!(out["matrix_id"], id);
        assert!(out["equivalent_id"].as_str().is_some());
        assert!(out.get("output").is_some());
    }
}

#[test]
fn proposed_specs_and_disabled_skills_refuse_execution() {
    let registry = default_registry();
    let mut gate = CoverageGate::default();
    for id in ["skills/proposed/sirena", "skills/proposed/context-haft",
               "skills/proposed/punytail", "skills/proposed/cloud-code"] {
        let m = resolve(&registry, id).unwrap();
        assert_eq!(m.coverage, CoverageClass::ManualProposed);
        assert_eq!(m.status, SkillStatus::SpecificationPending);
        assert!(execute_equivalent(&registry, &gate, id, &serde_json::json!({})).is_err());
    }
    gate.disable("skills/security/secret-scanner");
    assert!(execute_equivalent(&registry, &gate, "skills/security/secret-scanner",
        &serde_json::json!({})).is_err());
    gate.enable("skills/security/secret-scanner");
    assert!(execute_equivalent(&registry, &gate, "skills/security/secret-scanner",
        &serde_json::json!({})).is_ok());
    assert!(resolve(&registry, "skills/not-a-real-skill").is_none());
}
