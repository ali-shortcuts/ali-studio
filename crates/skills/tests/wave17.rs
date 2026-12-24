//! Wave 17 traceability proof: the count report names every
//! descriptor-only skill and separates converted seeds from
//! originally hand-written native skills, and registration refuses
//! dishonest `tested` / variant-family claims instead of letting
//! the counts lie. Wave 18 converted the last 18 descriptor-only
//! seeds, so the count assertions below carry the wave-18 totals
//! (the wave-17 shape assertions are unchanged).

use serde_json::json;
use std::collections::HashSet;
use std::sync::Arc;
use unified_skills::depth17::CONVERTED_TO_NATIVE_WAVE17;
use unified_skills::seed::default_registry;
use unified_skills::{
    ClosureSkill, EngineSkill, ExecutionKind, Registry, SkillDescriptor, SKILLS_VERSION,
};

#[test]
fn count_report_names_descriptor_only_and_converted() {
    let registry = default_registry();
    let report = registry.count_report();
    // Wave 17: 15 conversions; wave 18: last 18. Total unchanged.
    assert_eq!(report.total, 12_227 + 6); // + wave 19 behavior
    assert_eq!(report.native, 12_194 + 15 + 18 + 6);
    assert_eq!(report.handwritten_native, 423 + 15 + 18 + 6);
    assert_eq!(report.variant_native, 11_771);
    assert_eq!(report.descriptor_only, 33 - 15 - 18);
    // Converted seeds: 29 (w12) + 24 (w13) + 31 (w14) + 45 (w15)
    // + 40 (w16) + 15 (w17) + 18 (w18), subset of hand-written.
    assert_eq!(report.converted_native, 29 + 24 + 31 + 45 + 40 + 15 + 18);
    assert!(report.converted_native <= report.handwritten_native);
    // Every descriptor-only skill is named, exactly once, and the
    // named set is precisely the non-executable set.
    assert_eq!(report.descriptor_only_ids.len(), report.descriptor_only);
    let named: HashSet<&str> = report
        .descriptor_only_ids
        .iter()
        .map(String::as_str)
        .collect();
    assert_eq!(named.len(), report.descriptor_only_ids.len());
    for skill in registry.skills() {
        let d = skill.descriptor();
        assert_eq!(
            named.contains(d.id.as_str()),
            !skill.executable(),
            "{} descriptor-only naming",
            d.id
        );
        if named.contains(d.id.as_str()) {
            assert!(!d.execution.is_native(), "{} stays engine-driven", d.id);
            assert!(!d.tested, "{} must not claim tested here", d.id);
        }
    }
    // Wave 18: no descriptor-only skill remains to name.
    assert!(named.is_empty());
    // Summary lines stay English/ASCII and carry the new split.
    let lines = report.summary_lines();
    assert!(lines.iter().all(|l| l.is_ascii()));
    assert!(lines
        .iter()
        .any(|l| l == "converted-native (subset of hand-written): 202"));
}

fn descriptor(execution: ExecutionKind, tested: bool, example: bool) -> SkillDescriptor {
    SkillDescriptor {
        id: "test.traceability".into(),
        name: "Traceability test".into(),
        category: "test".into(),
        description: "Registration honesty guard fixture.".into(),
        inputs: vec![],
        outputs: vec![],
        tags: vec![],
        version: SKILLS_VERSION.into(),
        execution,
        tested,
        variant_family: None,
        example_input: example.then(|| json!({})),
    }
}

#[test]
fn registration_refuses_dishonest_tested_claims() {
    // Tested without an example input: the suite could not execute
    // it, so the claim is refused at registration.
    let mut reg = Registry::new();
    let skill = ClosureSkill::new(descriptor(ExecutionKind::Native, true, false), |_| {
        Ok(json!({}))
    });
    let err = reg.register(Arc::new(skill)).unwrap_err();
    assert!(err.contains("claims tested"), "{err}");

    // Engine-driven claiming tested in this crate: refused even
    // with an example (the owning section proves it, not here).
    let mut reg = Registry::new();
    let skill = EngineSkill::new(
        descriptor(
            ExecutionKind::EngineDriven {
                engine: "test".into(),
            },
            true,
            true,
        ),
        "test_tool",
        None,
    );
    let err = reg.register(Arc::new(skill)).unwrap_err();
    assert!(err.contains("cannot claim tested"), "{err}");

    // Engine-driven claiming a templated variant family: refused,
    // or variant_native would count non-native skills.
    let mut reg = Registry::new();
    let mut d = descriptor(
        ExecutionKind::EngineDriven {
            engine: "test".into(),
        },
        false,
        false,
    );
    d.variant_family = Some("test-family".into());
    let skill = EngineSkill::new(d, "test_tool", None);
    let err = reg.register(Arc::new(skill)).unwrap_err();
    assert!(err.contains("variant family"), "{err}");

    // Honest shapes still register: native tested with example,
    // and engine-driven untested descriptor-only.
    let mut reg = Registry::new();
    let skill = ClosureSkill::new(descriptor(ExecutionKind::Native, true, true), |_| {
        Ok(json!({}))
    });
    reg.register(Arc::new(skill)).unwrap();
    let mut d = descriptor(
        ExecutionKind::EngineDriven {
            engine: "test".into(),
        },
        false,
        false,
    );
    d.id = "test.engine".into();
    reg.register(Arc::new(EngineSkill::new(d, "test_tool", None)))
        .unwrap();
    let report = reg.count_report();
    assert_eq!(report.descriptor_only_ids, vec!["test.engine".to_string()]);
    assert_eq!(report.converted_native, 0);
}

#[test]
fn wave17_converted_equivalents_are_native_and_honest() {
    let registry = default_registry();
    assert_eq!(CONVERTED_TO_NATIVE_WAVE17.len(), 15);
    for id in CONVERTED_TO_NATIVE_WAVE17 {
        let skill = registry.get(id).unwrap_or_else(|| panic!("{id} missing"));
        let d = skill.descriptor();
        assert!(d.execution.is_native(), "{id} native equivalent");
        assert!(d.tested && skill.executable(), "{id} tested/executable");
        assert!(d.tags.iter().any(|t| t == "converted-native"), "{id} labelled");
        assert!(d.description.is_ascii(), "{id} English/ASCII");
        let example = d.example_input.clone().expect("example input");
        let output = skill.execute(&example)
            .unwrap_or_else(|e| panic!("{id} failed on example: {e}"));
        assert_eq!(output["result"]["rendered"], json!(false), "{id}");
        assert_eq!(output["result"]["launched"], json!(false), "{id}");
    }
    // Spot checks with known answers.
    let avid = registry.call("media.avid", &json!({"args": {"fps": 25, "clips": [
        {"name": "A", "source": "a.mp4", "start_s": 2, "end_s": 6}]}})).unwrap();
    assert_eq!(avid["result"]["sequence"]["total_s"], json!(4.0));
    assert!(avid["result"]["edl"].as_str().unwrap().contains("TITLE"));
    let ox = registry.call("media.oxframe", &json!({"args": {"fps": 25, "clips": [
        {"name": "A", "source": "a.mp4", "start_s": 1, "end_s": 3}]}})).unwrap();
    assert_eq!(ox["result"]["total_frames"], json!(50));
    assert_eq!(ox["result"]["cuts"][0]["source_in_frame"], json!(25));
    let lottie = registry.call("media.lottie-render", &json!({"args":
        {"fps": 30, "keyframes": [[0, 0], [60, 40]]}})).unwrap();
    assert_eq!(lottie["result"]["lottie"]["op"], json!(60.0));
    assert_eq!(lottie["result"]["duration_s"], json!(2.0));
    let bad_rive = registry.call("media.rive", &json!({"args":
        {"states": ["idle"], "inputs": [],
         "transitions": [{"from": "idle", "to": "nope", "condition": ""}]}}));
    assert!(bad_rive.is_err(), "unknown rive state refused");
    let eyes = registry.call("media.eyes-index", &json!({"args":
        {"min_confidence": 0.6, "detections": [
            {"t_s": 1, "x": 0, "y": 0, "w": 10, "h": 10, "confidence": 0.9},
            {"t_s": 2, "x": 0, "y": 0, "w": 10, "h": 10, "confidence": 0.2}]}})).unwrap();
    assert_eq!(eyes["result"]["kept"], json!(1));
    assert_eq!(eyes["result"]["detected"], json!(false));
    // Wave 18: speech/render/licence/network seeds are native
    // cores now; empty args fail as invalid input (missing
    // supplied data), never as descriptor-only, and no live step
    // is claimed (full flag proof in tests/wave18.rs).
    for id in ["media.transcribe-cpp", "media.whisperx", "media.kokoro-tts",
               "media.musetalk", "media.render", "media.remotion-render",
               "media.ingest"] {
        let err = registry.call(id, &json!({"args": {}})).unwrap_err();
        assert_eq!(err.kind, "invalid_input", "{id}");
    }
}
