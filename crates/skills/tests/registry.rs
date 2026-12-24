//! Integration proof for the native skill registry: honest counts,
//! every tested skill actually executes, every templated variant
//! produces a distinct output, pipelines validate/compose/run with
//! exactly-once dispatch, and engine seeds refuse until bound.

use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use unified_skills::seed::{default_registry, make_video_pipeline, registry_with_adapters, Adapters, MEDIA_TOOLS};
use unified_skills::{
    dry_run, run_pipeline, validate_pipeline, ClosureAdapter, ClosureSkill, EngineSkill,
    ExecutionKind,
    Pipeline, PipelineEdge, PipelineNode, Port, PortType, Registry, SearchFilter,
    SkillDescriptor, VecSink, SKILLS_VERSION,
};

#[test]
fn counts_are_honest_and_split_native_vs_engine() {
    let registry = default_registry();
    let report = registry.count_report();
    assert_eq!(report.total, report.native + report.engine_driven);
    assert_eq!(report.total, report.executable + report.descriptor_only);
    assert_eq!(report.total, report.tested + report.untested);
    // Every native skill is tested here; no engine seed is.
    assert_eq!(report.native, report.native_tested);
    assert_eq!(report.tested, report.native);
    assert_eq!(report.untested, report.engine_driven);
    // Wave 18: every seed converted; nothing descriptor-only.
    assert_eq!(report.descriptor_only, 0);
    assert_eq!(report.engine_driven, 0);
    assert!(report.by_engine.is_empty());
    assert_eq!(report.executable, report.native);
    // Media catalogue seed is the real 179 + ingest + subtitle-pipeline.
    assert_eq!(MEDIA_TOOLS.len(), 179);
    let media: usize = report
        .by_category
        .iter()
        .filter(|(c, _)| c.starts_with("media/"))
        .map(|(_, n)| n)
        .sum();
    assert!(media > 179, "media category includes native variants too: {media}");
    // Thousands of native skills, and variants are broken out.
    assert!(report.native >= 3000, "native count {}", report.native);
    let variant_total: usize = report.by_variant_family.values().sum();
    assert!(variant_total >= 3000);
    assert!(report.native > variant_total, "hand-written native skills exist too");
    for line in report.summary_lines() {
        assert!(line.is_ascii(), "shipped strings are English/ASCII: {line}");
    }
}

#[test]
fn every_tested_skill_executes_with_its_example_input() {
    let registry = default_registry();
    let mut executed = 0;
    for skill in registry.skills() {
        let d = skill.descriptor();
        if !d.tested {
            assert!(d.example_input.is_none(), "untested {} must not claim an example", d.id);
            continue;
        }
        assert!(skill.executable(), "tested {} must be executable", d.id);
        assert_eq!(d.version, SKILLS_VERSION);
        let example = d.example_input.clone().expect("tested skill carries example input");
        let output = skill
            .execute(&example)
            .unwrap_or_else(|e| panic!("tested skill {} failed on its example: {e}", d.id));
        for port in &d.outputs {
            assert!(output.get(&port.name).is_some(), "{} missing output {}", d.id, port.name);
        }
        executed += 1;
    }
    assert_eq!(executed, registry.count_report().tested);
}

#[test]
fn every_variant_family_produces_distinct_outputs() {
    let registry = default_registry();
    let mut by_family: HashMap<String, Vec<String>> = HashMap::new();
    for skill in registry.skills() {
        let d = skill.descriptor();
        let Some(family) = &d.variant_family else { continue };
        let output = skill
            .execute(d.example_input.as_ref().unwrap())
            .unwrap_or_else(|e| panic!("variant {} failed: {e}", d.id));
        by_family.entry(family.clone()).or_default().push(output.to_string());
    }
    assert!(by_family.len() >= 10, "families: {:?}", by_family.keys().collect::<Vec<_>>());
    for (family, outputs) in &by_family {
        let distinct: HashSet<&String> = outputs.iter().collect();
        assert_eq!(
            distinct.len(),
            outputs.len(),
            "family {family} has duplicate outputs ({} of {})",
            outputs.len() - distinct.len(),
            outputs.len()
        );
    }
}

#[test]
fn search_and_filter_rank_and_narrow() {
    let registry = default_registry();
    let all = SearchFilter::default();
    let hits = registry.search("caption bottom-center yellow", &all);
    assert!(!hits.is_empty());
    assert!(hits.iter().all(|d| d.id.contains("bottom-center") && d.id.contains("yellow")));
    // Exact id ranks first.
    let exact = registry.search("text.slugify", &all);
    assert_eq!(exact[0].id, "text.slugify");
    // Filters.
    let native = registry.search("", &SearchFilter { native_only: Some(true), ..Default::default() });
    assert!(native.iter().all(|d| d.execution.is_native()));
    let engine = registry.search("", &SearchFilter { native_only: Some(false), ..Default::default() });
    assert!(engine.iter().all(|d| !d.execution.is_native()));
    let captions = registry.search(
        "",
        &SearchFilter { category_prefix: Some("media/speech-captions".into()), ..Default::default() },
    );
    assert!(captions.len() > 2000);
    assert!(captions.iter().all(|d| d.category == "media/speech-captions"));
    let tagged = registry.search("loudnorm", &SearchFilter { tag: Some("ffmpeg".into()), ..Default::default() });
    assert!(!tagged.is_empty());
    // MCP shape alignment.
    let tool = registry.get("caption.style.arial-bottom-center-48-yellow-on-black")
        .expect("variant exists").descriptor().to_mcp_tool();
    assert_eq!(tool["inputSchema"]["type"], "object");
    assert_eq!(tool["x-skill"]["execution"], "native");
    assert_eq!(tool["x-skill"]["tested"], json!(true));
}

#[test]
fn registration_rejects_duplicates_and_bad_ids() {
    let mut registry = Registry::new();
    let make = |id: &str| {
        Arc::new(ClosureSkill::new(
            SkillDescriptor {
                id: id.into(),
                name: "Test".into(),
                category: "test".into(),
                description: "Test skill".into(),
                inputs: vec![],
                outputs: vec![Port::req("out", PortType::Text, "out")],
                tags: vec![],
                version: SKILLS_VERSION.into(),
                execution: ExecutionKind::Native,
                tested: false,
                variant_family: None,
                example_input: None,
            },
            |_| Ok(json!({"out": "ok"})),
        )) as Arc<dyn unified_skills::Skill>
    };
    assert!(registry.register(make("test.one")).is_ok());
    assert!(registry.register(make("test.one")).is_err());
    assert!(registry.register(make("Bad Id!")).is_err());
}

#[test]
fn make_video_pipeline_plans_and_runs_native_end_to_end() {
    let registry = default_registry();
    let pipeline = make_video_pipeline();
    let runtime = json!({
        "script": {"topic": "building a shop database in Excel",
                   "points": ["plan the tables", "enter products", "record sales"],
                   "target_seconds": 240},
        "publish": {"topic": "building a shop database in Excel",
                    "points": ["plan the tables", "enter products", "record sales"]}
    });
    let plan = validate_pipeline(&registry, &pipeline, &runtime).expect("valid pipeline");
    assert_eq!(plan.steps.len(), 9);
    assert_eq!(plan.native_steps, 9);
    assert_eq!(plan.engine_driven_steps, 0);
    assert_eq!(plan.descriptor_only_steps, 0);
    // Bare dry-run honestly reports the missing runtime topic.
    assert!(dry_run(&registry, &pipeline).is_err());

    let mut sink = VecSink::default();
    let run = run_pipeline(&registry, &pipeline, &runtime, &mut sink).expect("pipeline runs");
    assert_eq!(run.outputs.len(), 9);
    assert_eq!(sink.events.len(), run.events.len());
    let scenes = run.outputs["scenes"]["scenes"].as_array().unwrap();
    assert!(scenes.len() >= 5, "scenes: {}", scenes.len());
    let cues = run.outputs["captions"]["cues"].as_array().unwrap();
    assert_eq!(cues.len(), scenes.len());
    assert!(run.outputs["captions"]["caption_track"]["ass"]
        .as_str()
        .unwrap()
        .contains("Dialogue:"));
    let manifest = &run.outputs["manifest"]["render_manifest"];
    assert_eq!(manifest["rendered"], json!(false), "never claims rendered");
    assert_eq!(run.outputs["qc"]["qc"]["passed"], run.outputs["qc"]["qc"]["total"]);
    assert!(run.outputs["publish"]["metadata"]["title_options"].as_array().unwrap().len() >= 3);
    assert!(run.outputs["storyboard"]["svg"].as_str().unwrap().starts_with("<svg"));
    // Monitor events: operation codes only, no topic text leaked.
    let events_json = serde_json::to_string(&run.events).unwrap();
    assert!(!events_json.contains("shop database"), "events must not carry input values");
    assert!(run.events.iter().all(|e| e.section == "skills"));
}

#[test]
fn pipeline_validation_collects_typed_errors() {
    let registry = default_registry();
    // Type mismatch: script (Script) into cues (Cues).
    let bad = Pipeline::new("bad")
        .node(PipelineNode::new("a", "pipeline.script-outline")
            .with_static(json!({"topic": "x"})))
        .node(PipelineNode::new("b", "subtitle.srt-format"))
        .edge(PipelineEdge::new("a", "script", "b", "cues"));
    let errors = validate_pipeline(&registry, &bad, &json!({})).unwrap_err();
    assert!(errors.iter().any(|e| e.contains("type mismatch")), "{errors:?}");

    // Cycle + unknown skill + unfed required input, all reported.
    let cyclic = Pipeline::new("cyclic")
        .node(PipelineNode::new("a", "text.slugify"))
        .node(PipelineNode::new("b", "no.such.skill"))
        .edge(PipelineEdge::new("a", "slug", "a", "text"));
    let errors = validate_pipeline(&registry, &cyclic, &json!({})).unwrap_err();
    assert!(errors.iter().any(|e| e.contains("cycle")), "{errors:?}");
    assert!(errors.iter().any(|e| e.contains("unknown skill")), "{errors:?}");
}

#[test]
fn runner_dispatches_each_node_exactly_once_in_a_diamond() {
    let calls = Arc::new(AtomicUsize::new(0));
    let make = |id: &str, calls: Arc<AtomicUsize>| {
        Arc::new(ClosureSkill::new(
            SkillDescriptor {
                id: id.into(),
                name: id.into(),
                category: "test".into(),
                description: "Counting test skill".into(),
                inputs: vec![Port::opt("text", PortType::Text, "in")],
                outputs: vec![Port::req("text", PortType::Text, "out")],
                tags: vec![],
                version: SKILLS_VERSION.into(),
                execution: ExecutionKind::Native,
                tested: false,
                variant_family: None,
                example_input: None,
            },
            move |input: &Value| {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(json!({"text": input.get("text").and_then(Value::as_str).unwrap_or("seed")}))
            },
        )) as Arc<dyn unified_skills::Skill>
    };
    let mut registry = Registry::new();
    registry.register(make("test.count", calls.clone())).unwrap();
    // Diamond: a -> b, a -> c, b -> d (c also feeds nothing else).
    let pipeline = Pipeline::new("diamond")
        .node(PipelineNode::new("a", "test.count").with_static(json!({"text": "seed"})))
        .node(PipelineNode::new("b", "test.count"))
        .node(PipelineNode::new("c", "test.count"))
        .node(PipelineNode::new("d", "test.count"))
        .edge(PipelineEdge::new("a", "text", "b", "text"))
        .edge(PipelineEdge::new("a", "text", "c", "text"))
        .edge(PipelineEdge::new("b", "text", "d", "text"));
    let mut sink = VecSink::default();
    let run = run_pipeline(&registry, &pipeline, &json!({}), &mut sink).unwrap();
    assert_eq!(run.outputs.len(), 4);
    assert_eq!(calls.load(Ordering::SeqCst), 4, "exactly once per node");
}

#[test]
fn runner_stops_at_failure_without_dispatching_downstream() {
    let registry = default_registry();
    let pipeline = Pipeline::new("fail-fast")
        .node(PipelineNode::new("parse", "data.json-minify")
            .with_static(json!({"text": "{not json"})))
        .node(PipelineNode::new("slug", "text.slugify"))
        .edge(PipelineEdge::new("parse", "text", "slug", "text"));
    let mut sink = VecSink::default();
    let failure = run_pipeline(&registry, &pipeline, &json!({}), &mut sink).unwrap_err();
    assert_eq!(failure.failed_node, "parse");
    assert!(failure.completed.is_empty());
    assert!(failure.outputs.is_empty());
    assert!(failure.events.iter().any(|e| e.outcome == "failed" && e.cause.as_deref() == Some("parse")));
}

#[test]
fn engine_seeds_refuse_until_adapter_bound_then_route() {
    // Wave 18 converted every seed, so the default registry has
    // no descriptor-only skill and binding adapters changes no
    // count (converted ids are filtered out of the seed list).
    let registry = default_registry();
    assert!(registry.get("media.render").unwrap().executable());
    assert!(registry.get("gateway.chat").unwrap().executable());
    let adapters = Adapters {
        media: Some(Arc::new(ClosureAdapter::new("unified-media", |_, _| {
            Ok(json!({"status": "ok"}))
        }))),
        ..Default::default()
    };
    let bound = registry_with_adapters(&adapters);
    assert_eq!(bound.count_report().total, registry.count_report().total);
    assert_eq!(bound.count_report().descriptor_only, 0);

    // The adapter mechanism itself still refuses honestly for a
    // future engine seed: unbound = descriptor_only, bound routes
    // with the section tool name, section refusal = engine_refused.
    let descriptor = SkillDescriptor {
        id: "test.engine-seed".into(),
        name: "Engine seed fixture".into(),
        category: "test".into(),
        description: "Adapter mechanism fixture.".into(),
        inputs: vec![Port::req("args", PortType::Json, "args")],
        outputs: vec![Port::req("result", PortType::Json, "result")],
        tags: vec![],
        version: SKILLS_VERSION.into(),
        execution: ExecutionKind::EngineDriven { engine: "test".into() },
        tested: false,
        variant_family: None,
        example_input: None,
    };
    let mut unbound = Registry::new();
    unbound
        .register(Arc::new(EngineSkill::new(descriptor.clone(), "render", None)))
        .unwrap();
    let err = unbound
        .call("test.engine-seed", &json!({"args": {}}))
        .unwrap_err();
    assert_eq!(err.kind, "descriptor_only");

    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen_clone = seen.clone();
    let adapter = Arc::new(ClosureAdapter::new("test", move |tool, args| {
        seen_clone.lock().unwrap().push((tool.to_string(), args.clone()));
        if tool == "render" {
            Ok(json!({"status": "ok"}))
        } else {
            Err("missing ffmpeg".to_string())
        }
    }));
    let mut bound_reg = Registry::new();
    bound_reg
        .register(Arc::new(EngineSkill::new(
            descriptor.clone(),
            "render",
            Some(adapter.clone()),
        )))
        .unwrap();
    let out = bound_reg
        .call("test.engine-seed", &json!({"args": {"preset": "web"}}))
        .unwrap();
    assert_eq!(out["result"]["status"], "ok");
    assert_eq!(seen.lock().unwrap()[0].0, "render");
    // Binding an adapter never makes the seed "tested" here.
    assert!(!bound_reg.get("test.engine-seed").unwrap().descriptor().tested);

    let mut refusing = Registry::new();
    refusing
        .register(Arc::new(EngineSkill::new(descriptor, "ingest", Some(adapter))))
        .unwrap();
    let err = refusing
        .call("test.engine-seed", &json!({"args": {}}))
        .unwrap_err();
    assert_eq!(err.kind, "engine_refused");
    assert!(err.message.contains("missing ffmpeg"));
}

#[test]
fn native_skill_spot_checks_are_real() {
    let registry = default_registry();
    let slug = registry.call("text.slugify", &json!({"text": "My Video: Part 1!"})).unwrap();
    assert_eq!(slug["slug"], "my-video-part-1");
    let cues = registry
        .call("subtitle.srt-parse", &json!({"text": "1\n00:00:00,000 --> 00:00:02,000\nHi\n"}))
        .unwrap();
    assert_eq!(cues["cues"][0]["text"], "Hi");
    let plan = registry
        .call("video.render-plan", &json!({"input": "a b.mp4", "output": "out.mp4"}))
        .unwrap();
    assert_eq!(plan["render_plan"]["executed"], json!(false));
    assert!(plan["render_plan"]["command"].as_str().unwrap().contains("'a b.mp4'"));
    let tempo = registry.call("audio.atempo-chain", &json!({"factor": 3.0})).unwrap();
    assert_eq!(tempo["filter_graph"], "atempo=2.0,atempo=1.5");
    // Missing required input is a clear error.
    let err = registry.call("text.slugify", &json!({})).unwrap_err();
    assert_eq!(err.kind, "invalid_input");
}
